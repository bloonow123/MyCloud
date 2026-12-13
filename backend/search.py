"""Per-workspace, rebuildable section index. No search work runs on the save path."""
from dataclasses import dataclass
import re
import sqlite3
from threading import Lock

from .database import Problem


SHORT_SCAN_LIMIT = 25000
FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,}|\$\$\s*$)")
HEADING = re.compile(r"^ {0,3}#{1,6}[ \t]+(.+)")


def sections(text):
    """Return (one-based source line, heading, Markdown), including the preamble."""
    lines = text.replace("\r\n", "\n").replace("\r", "\n").split("\n")
    start, heading, fence = 0, "", ""
    for i, line in enumerate(lines):
        if fence:
            marker = line.strip()
            if marker == fence or (fence != "$$" and marker.startswith(fence) and not marker.strip(fence[0])):
                fence = ""
        elif opening := FENCE.match(line):
            fence = opening[1].strip()
        elif title := HEADING.match(line):
            if i > start:
                yield start + 1, heading, "\n".join(lines[start:i])
            start = i
            heading = re.sub(r"\s+#+\s*$", "", title[1]).strip()
    yield start + 1, heading, "\n".join(lines[start:])


@dataclass(frozen=True)
class Page:
    title: str
    revision: int
    first: int
    last: int


class SearchIndex:
    """All use of the in-memory connection is serialized, independently of Store.lock."""

    def __init__(self):
        self.lock = Lock()
        self.db = None
        self.pages = {}
        self.rebuilding = False

    def _reset(self):
        if self.db is not None:
            self.db.close()
            self.db = None
        self.pages.clear()

    def close(self):
        with self.lock:
            self._reset()

    def _sync(self, store):
        if self.db is None:
            db = sqlite3.connect(":memory:", check_same_thread=False)
            try:
                db.execute("""CREATE VIRTUAL TABLE sections USING fts5(
                    note UNINDEXED, line UNINDEXED, heading UNINDEXED, body, tokenize='trigram')""")
            except sqlite3.Error as exc:
                db.close()
                raise Problem(503, "无法启动检索，请检查 SQLite FTS5 trigram 支持") from exc
            self.db = db

        snapshot = {n["id"]: n for n in store.notes()["notes"]}
        # Remove older results even if the replacement file is missing or damaged.
        for note, page in list(self.pages.items()):
            n = snapshot.get(note)
            if n and (n["revision"], n["title"]) == (page.revision, page.title):
                continue
            with self.db:
                self.db.execute("DELETE FROM sections WHERE rowid BETWEEN ? AND ?", (page.first, page.last))
            del self.pages[note]

        last = max((p.last for p in self.pages.values()), default=0)
        for doc in store.index_sources(note for note in snapshot if note not in self.pages):
            note = doc["id"]
            n = snapshot[note]
            if doc["revision"] != n["revision"]:
                continue
            first = last + 1
            with self.db:
                for last, (line, heading, body) in enumerate(sections(doc["text"]), first):
                    self.db.execute("INSERT INTO sections(rowid,note,line,heading,body) VALUES (?,?,?,?,?)",
                                    (last, note, line, heading[:160], body))
            self.pages[note] = Page(n["title"], n["revision"], first, last)
        return len(self.pages) != len(snapshot)

    def rebuild(self, store):
        with self.lock:
            self.rebuilding = True
            try:
                self._reset()
                partial = self._sync(store)
                return dict(library=store.library, partial=partial, count=len(self.pages))
            finally:
                self.rebuilding = False

    def search(self, store, q, offset, limit):
        if (not isinstance(q, str) or not 1 <= len(q.strip()) <= 128 or not q.isprintable()
                or type(offset) is not int or not 0 <= offset < 2**63
                or type(limit) is not int or not 1 <= limit <= 50):
            raise Problem(400, "请输入 1 至 128 个可显示字符及有效分页参数")
        if self.rebuilding:
            return dict(library=store.library, results=[], next=None, partial=True)
        with self.lock:
            partial = self._sync(store)
            q = q.strip()
            pattern = re.compile(re.escape(q), re.IGNORECASE)
            self.db.create_function("matches", 1, lambda text: bool(pattern.search(text)))
            # Always cover all titles, including for short terms with a body scan cap.
            titles = [note for note, page in self.pages.items() if pattern.search(page.title)]
            titles.sort(key=lambda note: (self.pages[note].title.lower() != q.lower(), self.pages[note].title, note))
            results = [dict(id=note, title=self.pages[note].title, revision=self.pages[note].revision,
                            heading="", line=0, snippet=self.pages[note].title)
                       for note in titles[offset:offset + limit + 1]]
            if len(q) < 3:
                count = sum(page.last - page.first + 1 for page in self.pages.values())
                partial = partial or count > SHORT_SCAN_LIMIT
                where = "rowid IN (SELECT rowid FROM sections LIMIT ?)"
                term = SHORT_SCAN_LIMIT
            else:
                # A single quoted FTS phrase, never a user-supplied MATCH expression.
                where = "sections MATCH ?"
                term = '"' + q.replace('"', '""') + '"'
            if len(results) <= limit:
                # Round-robin by page. A repeated term in a very long document
                # must not hide the first hits from other documents.
                rows = self.db.execute(f"""
                    WITH hits AS (
                        SELECT rowid AS rid, note, line, matches(heading) AS priority
                        FROM sections WHERE {where} AND matches(body)
                    ), ranked AS (
                        SELECT rid, row_number() OVER (
                            PARTITION BY note ORDER BY priority DESC,line) AS ordinal, priority, note
                        FROM hits
                    )
                    SELECT s.note,s.line,s.heading,s.body FROM ranked r JOIN sections s ON s.rowid=r.rid
                    ORDER BY r.ordinal,r.priority DESC,r.note LIMIT ? OFFSET ?""",
                    (term, limit + 1 - len(results), max(0, offset - len(titles))))
                for note, line, heading, text in rows:
                    match = pattern.search(text)
                    line += text.count("\n", 0, match.start())
                    start, end = max(0, match.start() - 40), match.end() + 80
                    excerpt = text[start:end].replace("\n", " ").strip()
                    snippet = ("…" if start else "") + excerpt + ("…" if end < len(text) else "")
                    page = self.pages[note]
                    results.append(dict(id=note, title=page.title, revision=page.revision,
                                        heading=heading, line=line, snippet=snippet))
            return dict(library=store.library, results=results[:limit],
                        next=offset + limit if len(results) > limit else None, partial=partial)
