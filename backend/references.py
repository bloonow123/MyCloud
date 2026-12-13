"""Read saved Markdown links, expand embeds, and verify a detached copy."""
from collections import Counter, defaultdict
from dataclasses import dataclass
from hashlib import sha256
import json
import re

from . import anchors, blocks, tree
from .database import Problem


MAX_DEPTH = 8
MAX_NODES = 64
MAX_CHARS = 512_000
ANCHOR = re.compile(r"[0-9a-f]{32}")
TITLE = r"""(?:[ \t]+(?:"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\((?:\\.|[^)\\])*\)))?"""
TOKENS = re.compile(
    r"\\.|(?P<comment><!--)|(?P<ticks>`+)"
    r"|\$(?!\s)(?:\\.|[^\\$])+(?<!\s)\$(?!\d)"
    r"|(?P<open>!?\[)|(?P<html>(?i:<img\b))"
    r"|\]\([ \t]*(?:"
    rf"(?P<note>[a-z][a-z0-9_-]{{0,63}})\.md(?:#mc-(?P<anchor>{ANCHOR.pattern}))?"
    r"|assets/(?P<image>[0-9a-f]{64}\.(?:png|jpg|gif|webp))"
    rf")(?P<suffix>{TITLE}[ \t]*\))"
    r"|(?P<close>\])"
)
TICKS = re.compile(r"`+")


@dataclass(frozen=True)
class _Reference:
    line: int
    note: str | None = None
    anchor: str | None = None
    embed: bool = False
    image: str | None = None


def _lines(text):
    return text.replace("\r\n", "\n").replace("\r", "\n").split("\n")


def _tokens(lines):
    """Only our relative link grammar is active. Escaped '[' is literal."""
    comment = False
    for first, end, kind in blocks.spans(lines):
        if kind in ("code", "math", "broken", "indented"):
            continue
        for i in range(first, end):
            row = lines[i]
            pos = 0
            labels = []
            while pos < len(row):
                if comment:
                    close = row.find("-->", pos)
                    if close < 0:
                        break
                    comment = False
                    pos = close + 3
                match = TOKENS.search(row, pos)
                if not match:
                    break
                pos = match.end()
                if match["comment"]:
                    comment = True
                elif ticks := match["ticks"]:
                    # A run of a different length cannot close an inline code span.
                    for other in TICKS.finditer(row, pos):
                        if other.group() == ticks:
                            pos = other.end()
                            break
                elif match["open"]:
                    labels.append((match.start(), match["open"] == "!["))
                elif match["html"]:
                    yield _Reference(i)  # Not a managed Markdown image.
                elif labels and (match["close"] or match["suffix"]):
                    # A label may contain nested or escaped square brackets.
                    start, image = labels.pop()
                    if image:
                        yield _Reference(i, image=match["image"])
                    elif match["note"]:
                        embed = (match["suffix"] == ' "mc:embed")' and row[:start] in ("", " ", "  ", "   ")
                                 and not row[pos:].strip(" \t"))
                        yield _Reference(i, match["note"], match["anchor"], embed)


def image_names(text):
    """Only real Markdown images can introduce a managed file dependency."""
    if "![" not in text or "assets/" not in text:
        return set()
    return {link.image for link in _tokens(_lines(text)) if link.image}


def check_new_links(db, old, new):
    """A draft may predate deletion. Existing broken entries remain editable."""
    if ".md" not in new or new == old:
        return
    deleted = {row[0] for row in db.execute("SELECT id FROM notes WHERE deleted_at IS NOT NULL")}
    if not deleted:
        return

    def broken(text):
        return Counter((link.note, link.anchor, link.embed) for link in _tokens(_lines(text))
                       if link.note in deleted)

    incoming = broken(new)
    if incoming and incoming - broken(old):
        raise Problem(422, "新增的引用指向回收站中的页面，请先恢复来源或移除新引用")


def point_links(db, note):
    """Point evidence isn't a Markdown backlink. Include it in impact reviews only."""
    # Changing a target or explanation also invalidates an old confirmation,
    # even if the number of citations stays the same. Do not expose their text.
    citations = defaultdict(list)
    for source, anchor, target, context in db.execute(
            """SELECT source,anchor,target,context FROM point_references
               WHERE note=? ORDER BY source,anchor,target,context""", (note,)):
        citations[source, anchor].append((target, context))
    rows = db.execute("""SELECT p.id,p.name AS title,p.lit,b.anchor,a.start_line AS line,
                         a.state AS state,n.revision
                         FROM point_bindings b JOIN points p ON p.id=b.point
                         JOIN active_notes n ON n.id=b.note
                         LEFT JOIN anchors a ON a.anchor=b.anchor AND a.note=b.note
                         WHERE b.note=? AND p.merged_into IS NULL ORDER BY p.id,b.anchor""", (note,))
    result = []
    for row in rows:
        item = dict(row, point=True)
        links = citations.get((row["id"], row["anchor"]))
        if links:
            item.update(evidenceCount=len(links), evidenceDigest=anchors.checksum(links))
        result.append(item)
    return result


def backlinks(store, db, note):
    """Recheck against the caller's snapshot, including for destructive edits."""
    if not db.execute("SELECT 1 FROM active_notes WHERE id=?", (tree.note_id(note),)).fetchone():
        raise Problem(404, "页面不存在")
    result = []
    try:
        for row in db.execute("SELECT id,title,revision FROM active_notes ORDER BY id"):
            text = store._document(db, row["id"])["text"]
            if f"{note}.md" not in text:
                continue
            for link in _tokens(_lines(text)):
                if link.note == note:
                    result.append(dict(row, line=link.line, anchor=link.anchor, embed=link.embed))
    except (Problem, OSError, UnicodeError) as exc:
        raise Problem(503, "无法核实完整反链，请先检查工作区") from exc
    return result


class _Expansion:
    """Bound the whole expansion as well as each path. Siblings can reuse a source."""

    def __init__(self, store, db):
        self.store = store
        self.db = db
        self.nodes = MAX_NODES
        self.chars = MAX_CHARS
        self.images = set()

    def _image(self, name):
        # All pages live in notes/; a verified content-addressed path stays
        # valid in the copy with no file move, upload, or reference to the owner.
        if not name:
            return False
        if name not in self.images:
            try:
                self.store._image(self.db, name)
            except (Problem, OSError):
                return False
            self.images.add(name)
        return True

    def expand(self, note, anchor, path=()):
        row = self.db.execute("SELECT title,revision FROM active_notes WHERE id=?", (note,)).fetchone()
        result = dict(id=note, title=row["title"] if row else note, revision=row["revision"] if row else None,
                      anchor=anchor, start=None, end=None, state="ok", parts=[], token=None)
        self.nodes -= 1
        key = (note, anchor)
        if len(path) >= MAX_DEPTH or self.nodes < 0:
            result["state"] = "limit"
        elif key in path:
            result["state"] = "cycle"
        elif not row:
            result["state"] = "missing"
        if result["state"] != "ok":
            return result

        try:
            source = self.store._document(self.db, note)
        except (Problem, OSError, UnicodeError):
            result["state"] = "incomplete"
            return result

        lines = _lines(source["text"])
        start, end = 0, len(lines)
        if anchor:
            target = anchors.resolve(self.db, note, anchor)
            if not target or target["state"] != "ok":
                result["state"] = target["state"] if target else "missing"
                return result
            start, end = target["start"], target["end"]
            if target["revision"] != source["revision"] or not 0 <= start < end <= len(lines):
                result["state"] = "unresolved"
                return result

        result.update(start=start, end=end)
        self.chars -= sum(len(lines[i]) + 1 for i in range(start, end)) - 1
        if self.chars < 0:
            result["state"] = "limit"
            return result
        if not any(lines[i].strip() for i in range(start, end)):
            result["state"] = "incomplete"
            return result

        # Parse in the original context, not an isolated excerpt that could
        # reinterpret the inside of a comment as a new embed.
        cursor = start
        prefix = ""
        parts = result["parts"]
        for link in _tokens(lines):
            line = link.line
            if line < start:
                continue
            if line >= end:
                break
            if not link.note and not self._image(link.image):
                result["state"] = "incomplete"
            if not link.embed:
                continue
            if cursor < line:
                prefix += "\n".join(lines[cursor:line]) + "\n"
            if prefix:
                parts.append(dict(text=prefix))
            child = self.expand(link.note, link.anchor, (*path, key))
            parts.append(dict(embed=child))
            if child["state"] != "ok":
                result["state"] = "incomplete"
            if self.nodes < 0 or self.chars < 0:
                return result
            prefix = "\n"
            cursor = line + 1
        if cursor < end:
            parts.append(dict(text=prefix + "\n".join(lines[cursor:end])))
        return result


def _flatten(node):
    for part in node["parts"]:
        if "embed" in part:
            yield from _flatten(part["embed"])
        else:
            yield part["text"]


def _independent(text, images):
    # Selecting a range or joining nested excerpts can remove comment or
    # code delimiters. A literal example must not turn into a live dependency.
    for link in _tokens(_lines(text)):
        if link.embed or (not link.note and link.image not in images):
            return False
    return True


def preview(store, note, anchor=None, *, detach=None):
    """Recompute the whole preview before converting it. Never write the recipient."""
    tree.note_id(note)
    if anchor is not None and (not isinstance(anchor, str) or not ANCHOR.fullmatch(anchor)):
        raise Problem(400, "锚点标识无效")
    with store._session() as db:
        expansion = _Expansion(store, db)
        result = expansion.expand(note, anchor)
    result["library"] = store.library
    text = ""
    if result["state"] == "ok":
        text = "".join(_flatten(result))
        if (anchor or any("embed" in part for part in result["parts"])) and not _independent(text, expansion.images):
            result["state"] = "incomplete"
    if result["state"] == "ok":
        # Include nested identities and revisions, even when text happens to
        # be identical. File hashes are already present in validated image URLs.
        result["token"] = sha256(json.dumps(result, ensure_ascii=False, sort_keys=True).encode()).hexdigest()
    if detach is None:
        return result
    if not result["token"]:
        raise Problem(422, "预览或图片不完整，不能转为正文")
    if result["token"] != detach:
        raise Problem(409, "来源已变化，请重新预览后确认")
    return dict(library=store.library, text=text)
