"""SQLite is authoritative for personal records. Markdown owns document content."""

from bisect import bisect_left, bisect_right
from collections import Counter, defaultdict
from collections.abc import Iterator
from contextlib import closing, contextmanager
from dataclasses import dataclass
import json
import os
from pathlib import Path
import re
import sqlite3
import stat
import threading
import unicodedata
from urllib.parse import unquote

from .markdown_store import (
    HEADER, context_score, is_redirect, locate_quote_in_text, parse_markdown, safe_resolve, semantic_blocks,
)
from .models import (
    CloudError, ParsedDocument, ParsedSection, SearchHit, SearchResponse, SearchSnippet,
    normalize_search_text, now_ts, parse_pipe_strings, require, sha256_bytes, uid, unique,
)


SCHEMA = """
CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS documents(
    doc_id TEXT PRIMARY KEY, rel_path TEXT NOT NULL, explicit_key TEXT, kind TEXT, title TEXT,
    content_sha256 TEXT, revision INTEGER NOT NULL DEFAULT 0, mtime_ns INTEGER, file_size INTEGER,
    status TEXT NOT NULL, detail TEXT NOT NULL DEFAULT '', indexed_rel_path TEXT, indexed_key TEXT,
    last_good_raw BLOB, asset_refs TEXT NOT NULL DEFAULT '[]'
);
CREATE UNIQUE INDEX IF NOT EXISTS live_path ON documents(rel_path) WHERE status <> 'missing';
CREATE INDEX IF NOT EXISTS document_key ON documents(explicit_key);
CREATE TABLE IF NOT EXISTS anchors(
    anchor_id TEXT PRIMARY KEY, doc_id TEXT NOT NULL REFERENCES documents, kind TEXT NOT NULL,
    explicit_key TEXT, section_key TEXT NOT NULL, heading_path TEXT NOT NULL, body_sha256 TEXT NOT NULL,
    quote TEXT NOT NULL, prefix TEXT NOT NULL, suffix TEXT NOT NULL,
    raw_start INTEGER NOT NULL, raw_end INTEGER NOT NULL, revision INTEGER NOT NULL,
    status TEXT NOT NULL, candidates TEXT NOT NULL DEFAULT '[]'
);
CREATE INDEX IF NOT EXISTS anchor_doc ON anchors(doc_id);
CREATE TABLE IF NOT EXISTS nodes(
    node_id TEXT PRIMARY KEY, title TEXT NOT NULL, aliases TEXT NOT NULL DEFAULT '[]',
    topics TEXT NOT NULL DEFAULT '[]', old_questions TEXT NOT NULL DEFAULT '[]',
    context TEXT NOT NULL DEFAULT '', gray INTEGER NOT NULL DEFAULT 0,
    origin_anchor_id TEXT UNIQUE REFERENCES anchors, overrides TEXT NOT NULL DEFAULT '[]'
);
CREATE TABLE IF NOT EXISTS node_refs(
    node_id TEXT NOT NULL REFERENCES nodes, anchor_id TEXT NOT NULL REFERENCES anchors,
    PRIMARY KEY(node_id,anchor_id)
);
CREATE TABLE IF NOT EXISTS edges(
    edge_id TEXT PRIMARY KEY, source_id TEXT NOT NULL REFERENCES nodes,
    target_id TEXT NOT NULL REFERENCES nodes, question TEXT NOT NULL DEFAULT '',
    gray INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE IF NOT EXISTS edge_notes(
    edge_id TEXT NOT NULL REFERENCES edges, anchor_id TEXT NOT NULL REFERENCES anchors,
    PRIMARY KEY(edge_id,anchor_id)
);
CREATE TABLE IF NOT EXISTS runs(
    run_id TEXT PRIMARY KEY, kind TEXT NOT NULL, status TEXT NOT NULL, created_at TEXT NOT NULL,
    payload TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE IF NOT EXISTS findings(
    finding_id TEXT PRIMARY KEY, run_id TEXT REFERENCES runs, judgment TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'new', created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS finding_evidence(
    finding_id TEXT NOT NULL REFERENCES findings, anchor_id TEXT NOT NULL REFERENCES anchors,
    PRIMARY KEY(finding_id,anchor_id)
);
CREATE TABLE IF NOT EXISTS studies(
    study_id TEXT PRIMARY KEY, node_id TEXT REFERENCES nodes, created_at TEXT NOT NULL,
    payload TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE IF NOT EXISTS migrations(
    migration_id TEXT PRIMARY KEY, status TEXT NOT NULL, created_at TEXT NOT NULL,
    payload TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE IF NOT EXISTS migration_reads(
    read_id TEXT PRIMARY KEY, migration_id TEXT NOT NULL REFERENCES migrations,
    rel_path TEXT NOT NULL, content_sha256 TEXT NOT NULL, payload TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE IF NOT EXISTS migration_items(
    item_id TEXT PRIMARY KEY, migration_id TEXT NOT NULL REFERENCES migrations,
    rel_path TEXT NOT NULL, status TEXT NOT NULL, payload TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE IF NOT EXISTS assets_manifest(
    doc_id TEXT NOT NULL REFERENCES documents, rel_path TEXT NOT NULL, media_type TEXT NOT NULL,
    PRIMARY KEY(doc_id,rel_path)
);

CREATE TABLE IF NOT EXISTS sections_idx(
    section_rowid INTEGER PRIMARY KEY, section_uid TEXT NOT NULL UNIQUE,
    doc_id TEXT NOT NULL REFERENCES documents, section_key TEXT NOT NULL,
    role TEXT NOT NULL, title TEXT NOT NULL, heading_path TEXT NOT NULL, level INTEGER NOT NULL,
    raw_start INTEGER NOT NULL, raw_end INTEGER NOT NULL, line_start INTEGER NOT NULL, line_end INTEGER NOT NULL,
    body_start INTEGER NOT NULL, body_sha256 TEXT NOT NULL, explicit_key TEXT, topics TEXT NOT NULL,
    aliases TEXT NOT NULL, text TEXT NOT NULL, search_text TEXT NOT NULL, block_ends TEXT NOT NULL,
    UNIQUE(doc_id,section_key)
);
CREATE VIRTUAL TABLE IF NOT EXISTS fts_sections USING fts5(
    title, aliases, body, tokenize='trigram', detail='full'
);
CREATE TABLE IF NOT EXISTS shared_refs_idx(
    source_kind TEXT NOT NULL, source_key TEXT NOT NULL, citer_doc_id TEXT NOT NULL REFERENCES documents,
    section_uid TEXT NOT NULL REFERENCES sections_idx(section_uid), raw_start INTEGER NOT NULL,
    raw_end INTEGER NOT NULL, PRIMARY KEY(citer_doc_id,raw_start)
);
CREATE INDEX IF NOT EXISTS shared_source ON shared_refs_idx(source_kind,source_key);
CREATE VIEW IF NOT EXISTS shared_targets AS
    SELECT CASE WHEN d.kind='example' THEN 'example' ELSE 'source' END kind,
           d.explicit_key key,d.doc_id,s.section_key,1 whole_doc
    FROM documents d JOIN sections_idx s USING(doc_id)
    WHERE d.status='ok' AND d.explicit_key IS NOT NULL AND s.role='doc'
    UNION ALL
    SELECT 'source','@'||s.explicit_key,s.doc_id,s.section_key,0
    FROM sections_idx s JOIN documents d USING(doc_id)
    WHERE d.status='ok' AND s.role!='doc' AND s.explicit_key IS NOT NULL
    UNION ALL
    SELECT CASE WHEN a.kind='doc' AND d.kind='example' THEN 'example' ELSE 'source' END,
           CASE WHEN a.kind='doc' THEN a.anchor_id ELSE '@'||a.anchor_id END,
           a.doc_id,a.section_key,a.kind='doc'
    FROM anchors a JOIN documents d USING(doc_id)
    WHERE a.kind IN ('doc','section') AND a.status='ok' AND d.status='ok'
    AND coalesce(a.explicit_key,'')!=a.anchor_id;
CREATE TABLE IF NOT EXISTS index_meta(doc_id TEXT PRIMARY KEY REFERENCES documents, revision INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS evidence_meta(
    finding_id TEXT NOT NULL, anchor_id TEXT NOT NULL, quote TEXT NOT NULL DEFAULT '',
    context TEXT NOT NULL DEFAULT '', occurrence INTEGER NOT NULL DEFAULT 1,
    occurrence_count INTEGER NOT NULL DEFAULT 1, rank INTEGER NOT NULL DEFAULT 1,
    status TEXT NOT NULL DEFAULT 'ok', PRIMARY KEY(finding_id,anchor_id),
    FOREIGN KEY(finding_id,anchor_id) REFERENCES finding_evidence ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS captures(
    request_id TEXT PRIMARY KEY, target_id TEXT NOT NULL, rel_path TEXT NOT NULL,
    body_sha256 TEXT NOT NULL, result TEXT
);
CREATE TABLE IF NOT EXISTS merged_edges(
    edge_id TEXT PRIMARY KEY, node_id TEXT NOT NULL REFERENCES nodes
);
CREATE TABLE IF NOT EXISTS finding_node_links(
    finding_id TEXT NOT NULL REFERENCES findings, node_id TEXT NOT NULL REFERENCES nodes,
    PRIMARY KEY(finding_id,node_id)
);
"""

# Additive upgrades also open existing M1 databases. Four-column studies already
# accepts a NULL node_id. Edge targets live in its JSON payload.
UPGRADES = {
    "nodes": ["rusty INTEGER NOT NULL DEFAULT 0", "merged_into TEXT REFERENCES nodes",
              "alias_anchors TEXT NOT NULL DEFAULT '{}'"],
    "edges": ["mode TEXT NOT NULL DEFAULT 'guess' CHECK(mode IN ('guess','gap','known'))",
              "evidence_anchor_id TEXT REFERENCES anchors", "rusty INTEGER NOT NULL DEFAULT 0",
              "endpoints_json TEXT NOT NULL DEFAULT '{}'"],
    "findings": ["cause TEXT NOT NULL DEFAULT ''", "kind TEXT NOT NULL DEFAULT 'error'",
                 "advice TEXT NOT NULL DEFAULT ''", "reason TEXT NOT NULL DEFAULT ''",
                 "nodes_json TEXT NOT NULL DEFAULT '[]'", "updated_at TEXT NOT NULL DEFAULT ''"],
}


def dump(value) -> str:
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"))


@dataclass
class _File:
    path: str
    mtime: int | None
    size: int | None
    key: str | None = None
    digest: str | None = None
    raw: bytes | None = None
    error: str = ""


def _files(root: Path, by_path: dict, force: bool) -> Iterator[_File]:
    def fail(error):
        raise error  # An unreadable directory must not retire all of its documents.

    for base, dirs, names in os.walk(root, onerror=fail):
        folder = Path(base)
        dirs[:] = sorted(d for d in dirs if not d.startswith(".") and d != "__pycache__"
                         and not is_redirect(folder / d))
        for name in sorted(names):
            if name.startswith(".") or not name.lower().endswith(".md"):
                continue
            path = folder / name
            rel = path.relative_to(root).as_posix()
            old = by_path.get(rel)
            item = _File(rel, None, None)
            try:
                info = path.lstat()
                if is_redirect(path) or not stat.S_ISREG(info.st_mode):
                    continue
                safe_resolve(root, rel)
                item.mtime, item.size = info.st_mtime_ns, info.st_size
                if (old and not force and old["status"] == "ok" and
                    (item.mtime, item.size) == (old["mtime_ns"], old["file_size"])):
                    item.key, item.digest = old["explicit_key"], old["content_sha256"]
                else:
                    item.raw = path.read_bytes()
                    after = path.stat()
                    require((item.mtime, item.size) == (after.st_mtime_ns, after.st_size),
                            "扫描期间原稿已变化", 409)
                    item.digest = sha256_bytes(item.raw)
                    first = re.split(b"[\r\n]", item.raw, maxsplit=1)[0].decode("utf-8-sig")
                    header = HEADER.fullmatch(first)
                    item.key = header[2] if header else None
            except (OSError, UnicodeError, CloudError) as error:
                item.error = str(error)
                item.key = old["explicit_key"] if old else None
            yield item


def _identities(files: list[_File], old: list[sqlite3.Row]):
    """Plan the whole scan before mutating paths, including swaps and many-to-one conflicts."""
    assigned = {}
    reasons = {}
    used = set()
    keys, paths, digests = defaultdict(list), defaultdict(list), defaultdict(list)
    for row in old:
        # Only a successful revision establishes ownership. A duplicate observed on disk
        # cannot acquire an existing identity by outliving the first file.
        if row["indexed_key"]:
            keys[row["indexed_key"]].append(row)
        paths[row["rel_path"]].append(row)
        if row["content_sha256"]:
            digests[row["content_sha256"]].append(row)
    key_counts = Counter(f.key for f in files if f.key)
    present = {f.path for f in files}
    for f in files:
        candidates = keys.get(f.key, [])
        if f.key and key_counts[f.key] == 1 and len(candidates) == 1:
            assigned[f.path] = candidates[0]
            used.add(candidates[0]["doc_id"])
            reasons[f.path] = "explicit_key"
    for f in files:
        if f.path in assigned:
            continue
        candidates = [r for r in paths[f.path] if r["doc_id"] not in used]
        live = [r for r in candidates if r["status"] != "missing"]
        if live:
            candidates = live
        elif len(candidates) > 1:
            candidates = [r for r in candidates if r["content_sha256"] == f.digest or
                          (f.key and r["indexed_key"] == f.key)]
        if len(candidates) == 1:
            assigned[f.path] = candidates[0]
            used.add(candidates[0]["doc_id"])
            changed = candidates[0]["content_sha256"] != f.digest
            reasons[f.path] = "same_path_modified" if changed else "same_path"
    incoming = Counter(f.digest for f in files if f.path not in assigned)
    for f in files:
        if f.path in assigned:
            continue
        matches = [r for r in digests[f.digest] if r["doc_id"] not in used and r["rel_path"] not in present]
        if len(matches) == 1 and incoming[f.digest] == 1:
            assigned[f.path] = matches[0]
            used.add(matches[0]["doc_id"])
            reasons[f.path] = "unique_moved_hash"
        else:
            reasons[f.path] = ("ambiguous_move" if matches else
                               "independent_copy" if digests[f.digest] else "new")
    return assigned, reasons, key_counts


def asset_path(root, document_rel, src):
    relative = unquote(src.split("#", 1)[0].split("?", 1)[0]).replace("\\", "/")
    parts = list(Path(document_rel).parent.parts)
    for part in relative.split("/"):
        if part == "..":
            require(parts, "图片路径超出根目录")
            parts.pop()
        elif part != ".":
            require(part and not part.startswith("."), "图片路径无效")
            parts.append(part)
            safe_resolve(root, "/".join(parts))
    require(parts and all(not p.startswith(".") for p in parts), "图片路径无效")
    return safe_resolve(root, "/".join(parts))


def _asset_type(path: Path) -> str | None:
    if not path.is_file():
        return None
    with path.open("rb") as stream:
        header = stream.read(512)
    return image_type(path, header)


def image_type(path, header):
    ext = path.suffix.lower()
    if ext == ".png" and header.startswith(b"\x89PNG\r\n\x1a\n"):
        return "image/png"
    if ext in (".jpg", ".jpeg") and header.startswith(b"\xff\xd8\xff"):
        return "image/jpeg"
    if ext == ".gif" and header.startswith((b"GIF87a", b"GIF89a")):
        return "image/gif"
    if ext == ".webp" and header[:4] == b"RIFF" and header[8:12] == b"WEBP":
        return "image/webp"
    if ext == ".svg" and re.match(rb"(?:\xef\xbb\xbf)?\s*(?:<\?xml[^>]*>\s*)?(?:<!--(?:[^-]|-(?!-))*-->\s*)*"
                                  rb"<svg(?:\s|>)", header):
        return "image/svg+xml"
    return None


class Database:
    def __init__(self, workspace_root: Path):
        self.local = threading.local()
        self.root = Path(workspace_root).absolute()
        self.path = safe_resolve(self.root, ".cloud/knowledge.sqlite3")
        self.path.parent.mkdir(parents=True, exist_ok=True)
        with closing(self.connect()) as con:
            require(con.execute("PRAGMA journal_mode=WAL").fetchone()[0] == "wal", "需要 SQLite WAL", 500)
            try:
                con.execute("CREATE VIRTUAL TABLE temp.probe USING fts5(x, tokenize='trigram', detail='full')")
                con.execute("INSERT INTO probe VALUES ('甲监听端口乙')")
                probe = con.execute("SELECT highlight(probe,0,'[',']') FROM probe WHERE probe MATCH ?",
                                    ('"监听端口"',)).fetchone()
                require(probe and probe[0] == "甲[监听端口]乙", "trigram 探测失败", 500)
            except sqlite3.Error as error:
                raise CloudError("SQLite 需要支持 FTS5 trigram 与 detail=full", 500) from error
            con.executescript(SCHEMA)
            with con:
                con.execute("BEGIN IMMEDIATE")
                for table, definitions in UPGRADES.items():
                    names = {row["name"] for row in con.execute(f"PRAGMA table_info({table})")}
                    for definition in definitions:
                        if definition.split()[0] not in names:
                            con.execute(f"ALTER TABLE {table} ADD COLUMN {definition}")
                            if table == "edges" and definition.startswith("mode "):
                                con.execute("UPDATE edges SET mode='known' WHERE gray=0")
                            if table == "edges" and definition.startswith("evidence_anchor_id "):
                                con.execute("""UPDATE edges SET evidence_anchor_id=(SELECT anchor_id FROM edge_notes
                                               WHERE edge_id=edges.edge_id ORDER BY rowid LIMIT 1) WHERE gray=0""")
                            if table == "findings" and definition.startswith("updated_at "):
                                con.execute("UPDATE findings SET updated_at=created_at,status=CASE "
                                            "WHEN status='open' THEN 'new' ELSE status END")
                con.execute("""CREATE TRIGGER IF NOT EXISTS edge_mode_update AFTER UPDATE OF mode ON edges
                    WHEN new.gray!=(new.mode!='known') BEGIN UPDATE edges SET gray=(new.mode!='known')
                    WHERE edge_id=new.edge_id; END""")
                con.execute("""CREATE TRIGGER IF NOT EXISTS edge_gray_update AFTER UPDATE OF gray ON edges
                    WHEN new.gray!=(new.mode!='known') BEGIN UPDATE edges SET mode=CASE
                    WHEN new.gray=0 THEN 'known' ELSE 'guess' END WHERE edge_id=new.edge_id; END""")
                con.execute("""CREATE TRIGGER IF NOT EXISTS edge_mode_insert AFTER INSERT ON edges
                    WHEN new.gray!=(new.mode!='known') BEGIN UPDATE edges SET mode=CASE
                    WHEN new.mode='guess' AND new.gray=0 THEN 'known' ELSE new.mode END,
                    gray=CASE WHEN new.mode='guess' THEN new.gray ELSE (new.mode!='known') END
                    WHERE edge_id=new.edge_id; END""")
                # Older manifests omitted bare Markdown image destinations containing spaces.
                # Refresh the cached reference list once, using only the last successful revision.
                if con.execute("PRAGMA user_version").fetchone()[0] == 0:
                    for row in con.execute("""SELECT doc_id,indexed_rel_path,rel_path,status,last_good_raw FROM documents
                            WHERE instr(last_good_raw, CAST('![' AS BLOB)) > 0"""):
                        doc = parse_markdown(row["indexed_rel_path"], row["last_good_raw"])
                        refs = unique(a.src for a in doc.assets)
                        con.execute("UPDATE documents SET asset_refs=? WHERE doc_id=?", (dump(refs), row["doc_id"]))
                        if row["status"] in ("ok", "stale"):
                            self._assets(con, row["doc_id"], row["rel_path"], refs)
                    con.execute("PRAGMA user_version=1")

    def connect(self) -> sqlite3.Connection:
        con = sqlite3.connect(self.path, timeout=15, isolation_level=None)
        con.row_factory = sqlite3.Row
        con.execute("PRAGMA foreign_keys=ON")
        con.execute("PRAGMA busy_timeout=15000")
        return con

    def rows(self, sql, params=()):
        if con := getattr(self.local, "connection", None):
            return [dict(row) for row in con.execute(sql, params)]
        with closing(self.connect()) as con:
            return [dict(row) for row in con.execute(sql, params)]

    def snapshot(self):
        return self._session("BEGIN")

    def transaction(self):
        return self._session("BEGIN IMMEDIATE")

    @contextmanager
    def _session(self, begin):
        if con := getattr(self.local, "connection", None):
            yield con
            return
        with closing(self.connect()) as con, con:
            con.execute(begin)
            self.local.connection = con
            try:
                yield con
            finally:
                del self.local.connection

    def backup_to(self, dest: Path):
        dest = Path(dest)
        require(not dest.exists() or not dest.samefile(self.path), "备份目标与数据库相同")
        with closing(self.connect()) as source, closing(sqlite3.connect(dest)) as target:
            source.backup(target)

    def get_setting(self, key: str, default=None):
        rows = self.rows("SELECT value FROM settings WHERE key=?", (key,))
        return json.loads(rows[0]["value"]) if rows else default

    def set_setting(self, key: str, value):
        with self.transaction() as con:
            con.execute("INSERT INTO settings VALUES (?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                        (key, dump(value)))

    @staticmethod
    def _index(con, doc_id: str, revision: int, doc: ParsedDocument):
        con.execute("DELETE FROM shared_refs_idx WHERE citer_doc_id=?", (doc_id,))
        con.execute("DELETE FROM fts_sections WHERE rowid IN (SELECT rowid FROM sections_idx WHERE doc_id=?)",
                    (doc_id,))
        con.execute("DELETE FROM sections_idx WHERE doc_id=?", (doc_id,))
        starts = []
        for sec in doc.sections:
            section_uid = doc_id + ":" + sec.section_key
            source = doc.lf_text[sec.raw_start:sec.raw_end]
            title, aliases, body = map(normalize_search_text, (sec.title, "\n".join(sec.aliases), source))
            # Block ends use normalized positions, the same coordinate space used for ranking.
            ends = [b for _, b, _, _ in semantic_blocks(body)]
            search_text = "\n".join((title, aliases, body))
            cursor = con.execute("""
                INSERT INTO sections_idx VALUES (NULL,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
            """, (section_uid, doc_id, sec.section_key, sec.role, sec.title, dump(sec.heading_path),
                  sec.level, sec.raw_start, sec.raw_end, sec.line_start, sec.line_end, sec.body_start,
                  sec.body_sha256, sec.explicit_key, dump(sec.topics), dump(sec.aliases), source,
                  search_text, dump(ends)))
            con.execute("INSERT INTO fts_sections(rowid,title,aliases,body) VALUES (?,?,?,?)",
                        (cursor.lastrowid, title, aliases, body))
            starts.append(sec.raw_start)
        for ref in doc.transclusions:
            sec = doc.sections[bisect_right(starts, ref.raw_start) - 1]
            con.execute("INSERT INTO shared_refs_idx VALUES (?,?,?,?,?,?)",
                        (ref.kind, ref.key, doc_id, doc_id + ":" + sec.section_key, ref.raw_start, ref.raw_end))
        con.execute("INSERT OR REPLACE INTO index_meta VALUES (?,?)", (doc_id, revision))

    def _assets(self, con, doc_id, rel_path, sources):
        entries = set()
        for src in sources:
            try:
                path = asset_path(self.root, rel_path, src)
                media = _asset_type(path)
            except (OSError, CloudError):
                continue
            if media:
                entries.add((path.relative_to(self.root).as_posix(), media))
        old = {tuple(r) for r in con.execute("SELECT rel_path, media_type FROM assets_manifest WHERE doc_id=?",
                                             (doc_id,))}
        for path, _ in old - entries:
            con.execute("DELETE FROM assets_manifest WHERE doc_id=? AND rel_path=?", (doc_id, path))
        con.executemany("INSERT INTO assets_manifest VALUES (?,?,?)",
                        ((doc_id, path, media) for path, media in entries - old))

    def sync_workspace(self, force_hash: bool = False) -> dict:
        with self.transaction() as con:
            old = con.execute("""SELECT doc_id,rel_path,explicit_key,indexed_key,content_sha256,revision,
                                        mtime_ns,file_size,status,indexed_rel_path,asset_refs FROM documents""").fetchall()
            current = {r["rel_path"]: r for r in old if r["status"] != "missing"}
            files = list(_files(self.root, current, force_hash))
            assigned, reasons, key_counts = _identities(files, old)
            # Release old paths before publishing a rename cycle, all in the same transaction.
            staying = {r["doc_id"] for path, r in assigned.items() if path == r["rel_path"]}
            moving = {r["doc_id"] for r in assigned.values()}
            missing = []
            for row in old:
                doc_id = row["doc_id"]
                if doc_id not in staying and row["status"] != "missing":
                    con.execute("UPDATE documents SET status='missing',detail='path_absent' WHERE doc_id=?", (doc_id,))
                    if doc_id not in moving:
                        missing.append(doc_id)
                        con.execute("UPDATE anchors SET status='missing', candidates='[]' WHERE doc_id=?", (doc_id,))
                        con.execute("DELETE FROM assets_manifest WHERE doc_id=?", (doc_id,))
            report = dict(indexed=0, unchanged=0, missing=missing, faults={}, identities=reasons)
            changed_docs = {}
            for f in files:
                prev = assigned.get(f.path)
                doc_id = prev["doc_id"] if prev else uid("doc")
                if not prev:
                    con.execute("INSERT INTO documents(doc_id,rel_path,status) VALUES (?,?,'new')", (doc_id, f.path))
                changed = not prev or (f.digest, f.path, "ok") != (
                    prev["content_sha256"], prev["rel_path"], prev["status"])
                duplicate = f.key and key_counts[f.key] > 1
                error = f"重复显式标识 {f.key}" if duplicate else f.error
                doc = None
                if changed and not error:
                    try:
                        doc = parse_markdown(f.path, f.raw)
                    except (CloudError, UnicodeError) as exc:
                        error = str(exc)
                if error:
                    status = "duplicate" if duplicate else "stale" if prev and prev["revision"] else "fault"
                    con.execute("""UPDATE documents SET rel_path=?,explicit_key=?,mtime_ns=?,file_size=?,
                                   status=?,detail=? WHERE doc_id=?""",
                                (f.path, f.key, f.mtime, f.size, status, error, doc_id))
                    sources = json.loads(prev["asset_refs"]) if status == "stale" else []
                    self._assets(con, doc_id, f.path, sources)
                    report["faults"][f.path] = dict(status=status, message=error)
                    continue
                if doc:
                    revision = (prev["revision"] if prev else 0) + int(not prev or f.digest != prev["content_sha256"])
                    assets = unique(a.src for a in doc.assets)
                    con.execute("""UPDATE documents SET rel_path=?,indexed_rel_path=?,explicit_key=?,indexed_key=?,kind=?,
                                   title=?,content_sha256=?,revision=?,mtime_ns=?,file_size=?,status='ok',
                                   detail=?,last_good_raw=?,asset_refs=? WHERE doc_id=?""",
                                (f.path, f.path, doc.explicit_key, doc.explicit_key, doc.kind, doc.title, f.digest, revision,
                                 f.mtime, f.size, reasons[f.path], f.raw, dump(assets), doc_id))
                    self._index(con, doc_id, revision, doc)
                    changed_docs[doc_id] = (revision, doc)
                    report["indexed"] += 1
                else:
                    assets = json.loads(prev["asset_refs"])
                    if (prev["mtime_ns"], prev["file_size"]) != (f.mtime, f.size):
                        con.execute("UPDATE documents SET mtime_ns=?,file_size=? WHERE doc_id=?",
                                    (f.mtime, f.size, doc_id))
                    report["unchanged"] += 1
                self._assets(con, doc_id, f.path, assets)
            if changed_docs or missing:
                # Plan moves against the completed index, before local heuristics
                # can reassign an explicit anchor or create a second managed node.
                locations = con.execute("""SELECT s.explicit_key,s.doc_id,s.role,d.status,count(*) copies
                        FROM sections_idx s JOIN documents d USING(doc_id) WHERE s.role!='doc'
                        AND d.status!='missing' AND s.explicit_key IS NOT NULL GROUP BY s.explicit_key""").fetchall()
                duplicates = {r["explicit_key"] for r in locations if r["copies"] > 1}
                for dest in locations:
                    if dest["copies"] != 1 or dest["status"] != "ok":
                        continue
                    moved = con.execute("""UPDATE anchors SET doc_id=? WHERE explicit_key=?
                        AND doc_id!=? AND section_key LIKE '@%'""", (dest[1], dest[0], dest[1]))
                    if dest[1] in changed_docs:
                        continue
                    needs_point = dest["role"] == "point" and not con.execute("""SELECT 1 FROM anchors a
                        JOIN nodes n ON a.anchor_id=n.origin_anchor_id WHERE a.doc_id=? AND a.section_key=?
                        AND a.kind='section'""", (dest[1], "@" + dest[0])).fetchone()
                    if moved.rowcount or needs_point:
                        row = con.execute("SELECT * FROM documents WHERE doc_id=?", (dest[1],)).fetchone()
                        changed_docs[dest[1]] = row["revision"], parse_markdown(row["rel_path"], row["last_good_raw"])
                for doc_id, (revision, doc) in changed_docs.items():
                    self._relocate(con, doc_id, revision, doc)
                    self._defaults(con, doc_id, revision, doc, duplicates)
            return report

    def rebuild_derived_indexes(self) -> dict:
        # Replay last successful revisions so a bad external edit cannot destroy a good index.
        with self.transaction() as con:
            for table in ("shared_refs_idx", "fts_sections", "sections_idx", "index_meta"):
                con.execute(f"DELETE FROM {table}")
            count = 0
            for row in con.execute("""SELECT doc_id,revision,indexed_rel_path,last_good_raw FROM documents
                                      WHERE last_good_raw IS NOT NULL ORDER BY doc_id"""):
                doc = parse_markdown(row["indexed_rel_path"], row["last_good_raw"])
                self._index(con, row["doc_id"], row["revision"], doc)
                count += 1
            return {"indexed": count}

    @staticmethod
    def _anchor(con, doc_id, revision, sec, kind, start, end, quote, prefix, suffix):
        row = con.execute("""SELECT anchor_id FROM anchors WHERE doc_id=? AND kind=? AND section_key=?
                             AND raw_start=? AND raw_end=? AND status='ok'""",
                          (doc_id, kind, sec.section_key, start, end)).fetchone()
        if row:
            return row[0]
        anchor_id = uid("anchor")
        con.execute("""INSERT INTO anchors(anchor_id,doc_id,kind,explicit_key,section_key,heading_path,
                       body_sha256,quote,prefix,suffix,raw_start,raw_end,revision,status)
                       VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,'ok')""",
                    (anchor_id, doc_id, kind, sec.explicit_key, sec.section_key, dump(sec.heading_path),
                     sec.body_sha256, quote, prefix, suffix, start, end, revision))
        return anchor_id

    @staticmethod
    def _section_anchor(con, doc_id, revision, doc, sec):
        if sec.role == "doc":
            return Database._anchor(con, doc_id, revision, sec, "doc", 0, len(doc.lf_text), "", "", "")
        text = doc.lf_text
        body = text[sec.body_start:sec.raw_end]
        excerpt = body.lstrip()[:128].partition("\n")[0]
        start = sec.body_start + len(body) - len(body.lstrip())
        end = start + len(excerpt)
        return Database._anchor(con, doc_id, revision, sec, "section", sec.raw_start, sec.raw_end,
                                excerpt, text[max(0,start-48):start], text[end:end+48])

    def ensure_anchor(self, doc_id: str, section_key: str | None = None, *, quote: str = "",
                      prefix: str | None = None, suffix: str | None = None, occurrence: int | None = None,
                      raw_start: int | None = None, raw_end: int | None = None,
                      revision: int | None = None) -> str:
        """Create/reuse a document, section, or quote anchor from a successful source revision."""
        with self.transaction() as con:
            row = require(con.execute("SELECT * FROM documents WHERE doc_id=?", (doc_id,)).fetchone(),
                          "文档不存在", 404)
            require(row["status"] == "ok" and (revision is None or revision == row["revision"]),
                    "文档版本已变化或待复核", 409)
            doc = parse_markdown(row["indexed_rel_path"], row["last_good_raw"])
            sec = doc.sections[0] if section_key is None else require(
                next((s for s in doc.sections if s.section_key == section_key), None), "小节不存在", 404)
            text = doc.lf_text
            a, b = (0, len(text)) if sec.role == "doc" else (sec.raw_start, sec.raw_end)
            if raw_start is not None or raw_end is not None:
                require(raw_start is not None and raw_end is not None and a <= raw_start < raw_end <= b,
                        "选择范围超出小节")
                actual = text[raw_start:raw_end]
                require(not quote or actual == quote, "所选原文已变化", 409)
                quote = actual
            elif quote:
                status, matches = locate_quote_in_text(text[a:b], quote, prefix or "", suffix or "", occurrence)
                require(status == "ok", f"引句定位结果 {status}", 409)
                raw_start, raw_end = a + matches[0]["raw_start"], a + matches[0]["raw_end"]
            else:
                return self._section_anchor(con, doc_id, row["revision"], doc, sec)
            sec = doc.sections[bisect_right([s.raw_start for s in doc.sections], raw_start) - 1]
            return self._anchor(con, doc_id, row["revision"], sec, "quote", raw_start, raw_end,
                                quote, text[max(0, raw_start-48):raw_start] if prefix is None else prefix,
                                text[raw_end:raw_end+48] if suffix is None else suffix)

    @staticmethod
    def _relocate(con, doc_id, revision, doc):
        sections = doc.sections
        starts = [s.raw_start for s in sections]
        for anchor in con.execute("SELECT * FROM anchors WHERE doc_id=?", (doc_id,)).fetchall():
            candidates = _anchor_locations(anchor, doc, starts)
            if len(candidates) != 1:
                status = "ambiguous" if candidates else "missing"
                con.execute("UPDATE anchors SET status=?, candidates=? WHERE anchor_id=?",
                            (status, dump(candidates), anchor["anchor_id"]))
                continue
            location = candidates[0]
            sec = sections[location["section_index"]]
            con.execute("""UPDATE anchors SET raw_start=?,raw_end=?,section_key=?,explicit_key=?,
                           heading_path=?,body_sha256=?,revision=?,status='ok',candidates='[]' WHERE anchor_id=?""",
                        (location["raw_start"], location["raw_end"], sec.section_key, sec.explicit_key,
                         dump(sec.heading_path), sec.body_sha256, revision, anchor["anchor_id"]))

    @staticmethod
    def _defaults(con, doc_id, revision, doc, duplicates=()):
        for sec in doc.sections:
            if sec.role == "point" and sec.explicit_key in duplicates:
                continue
            if sec.role != "point" and not (sec.role == "doc" and doc.kind == "note"):
                continue
            kind = "doc" if sec.role == "doc" else "section"
            existing = con.execute("""SELECT n.* FROM nodes n JOIN anchors a ON a.anchor_id=n.origin_anchor_id
                     WHERE a.doc_id=? AND a.section_key=? AND a.kind=? AND a.status='ok'""",
                                   (doc_id, sec.section_key, kind)).fetchone()
            fields = dict(title=sec.title, topics=dump(sec.topics), aliases=dump(sec.aliases))
            if existing:
                for field in json.loads(existing["overrides"]):
                    fields.pop(field, None)
                if fields:
                    updates = ",".join(f"{field}=?" for field in fields)
                    con.execute(f"UPDATE nodes SET {updates} WHERE node_id=?", (*fields.values(), existing["node_id"]))
            else:
                anchor = Database._section_anchor(con, doc_id, revision, doc, sec)
                node_id = uid("node")
                con.execute("INSERT INTO nodes(node_id,origin_anchor_id,title,topics,aliases) VALUES (?,?,?,?,?)",
                            (node_id, anchor, *fields.values()))
                con.execute("INSERT INTO node_refs VALUES (?,?)", (node_id, anchor))

    def create_or_update_node(self, title: str | None = None, *, node_id: str | None = None,
                              aliases=None, topics=None, old_questions=None, context: str | None = None,
                              gray: bool | None = None, anchor_ids=None) -> str:
        """Omitted fields retain personal edits. Supplying anchor_ids replaces this node's references."""
        node_id = node_id or uid("node")
        with self.transaction() as con:
            row = con.execute("SELECT * FROM nodes WHERE node_id=?", (node_id,)).fetchone()
            if not row:
                require(title and title.strip(), "需要节点标题")
                con.execute("INSERT INTO nodes(node_id,title) VALUES (?,?)", (node_id, title))
            fields = {k: dump(parse_pipe_strings(v)) for k, v in (
                ("aliases", aliases), ("topics", topics), ("old_questions", old_questions)) if v is not None}
            fields.update({k: v for k, v in (("title", title), ("context", context), ("gray", gray)) if v is not None})
            overrides = json.loads(row["overrides"]) if row else []
            fields["overrides"] = dump(unique([*overrides, *fields]))
            updates = ",".join(f"{k}=?" for k in fields)
            con.execute(f"UPDATE nodes SET {updates} WHERE node_id=?", (*fields.values(), node_id))
            if anchor_ids is not None:
                con.execute("DELETE FROM node_refs WHERE node_id=?", (node_id,))
                con.executemany("INSERT INTO node_refs VALUES (?,?)", ((node_id, a) for a in unique(anchor_ids)))
        return node_id

    def create_or_update_edge(self, source_id: str | None = None, target_id: str | None = None, *,
                              edge_id: str | None = None, question: str | None = None,
                              gray: bool | None = None, anchor_ids=None) -> str:
        edge_id = edge_id or uid("edge")
        with self.transaction() as con:
            row = con.execute("SELECT * FROM edges WHERE edge_id=?", (edge_id,)).fetchone()
            if not row:
                require(source_id and target_id, "需要连线两端")
                con.execute("INSERT INTO edges(edge_id,source_id,target_id) VALUES (?,?,?)",
                            (edge_id, source_id, target_id))
            fields = {k: v for k, v in (("source_id", source_id), ("target_id", target_id),
                                        ("question", question), ("gray", gray)) if v is not None}
            if gray is not None:
                fields["mode"] = "guess" if gray else "known"
            if fields:
                updates = ",".join(f"{k}=?" for k in fields)
                con.execute(f"UPDATE edges SET {updates} WHERE edge_id=?", (*fields.values(), edge_id))
            if anchor_ids is not None:
                con.execute("DELETE FROM edge_notes WHERE edge_id=?", (edge_id,))
                con.executemany("INSERT INTO edge_notes VALUES (?,?)", ((edge_id, a) for a in unique(anchor_ids)))
        return edge_id

    def create_finding(self, judgment: str, anchor_ids, *, run_id: str | None = None) -> str:
        finding_id = uid("finding")
        with self.transaction() as con:
            stamp = now_ts()
            con.execute("""INSERT INTO findings(finding_id,run_id,judgment,status,created_at,updated_at)
                           VALUES (?,?,?,'new',?,?)""", (finding_id, run_id, judgment, stamp, stamp))
            con.executemany("INSERT INTO finding_evidence VALUES (?,?)",
                            ((finding_id, a) for a in unique(anchor_ids)))
        return finding_id


    def search(self, query: str, topic: str = "", limit: int = 50, offset: int = 0) -> SearchResponse:
        require("\0" not in query, "查询包含空字符")
        terms = unique(normalize_search_text(query).split())
        require(limit >= 0 and offset >= 0, "分页参数不能为负")
        if not terms:
            return SearchResponse()
        with closing(self.connect()) as con, con:
            con.execute("BEGIN")  # Graph IDs, revision numbers and snippets share a single WAL snapshot.
            scores = None
            short = []
            identifiers = [t for t in terms if t.isascii() and t.isalnum()]
            compounds = {t for t in terms if identifiers and re.fullmatch(r"[\u3400-\u9fff]{4}", t)}
            for term in terms:
                if len(term) < 3:
                    short.append(term)
                    continue
                literal = '"' + term.replace('"', '""') + '"'
                matches = dict(con.execute("""SELECT rowid,bm25(fts_sections,6,4,1) FROM fts_sections
                                              WHERE fts_sections MATCH ?""", (literal,)))
                if term in compounds:
                    # A command section may explain a four-character compound as two separate words.
                    for (rowid,) in con.execute("""SELECT rowid FROM sections_idx
                            WHERE EXISTS(SELECT 1 FROM json_each(?) WHERE instr(lower(title), value)>0)
                              AND instr(search_text,?)>0 AND instr(search_text,?)>0""",
                            (dump(identifiers), term[:2], term[2:])):
                        matches.setdefault(rowid, 0)
                scores = matches if scores is None else {
                    r: s + matches[r] for r, s in scores.items() if r in matches
                }
                if not scores:
                    break
            filters = ["d.status IN ('ok','stale')"]
            params = []
            if scores is not None:
                filters.append("s.rowid IN (SELECT value FROM json_each(?))")
                params.append(dump(list(scores)))
            if topic:
                filters.append("EXISTS(SELECT 1 FROM json_each(s.topics) WHERE value=?)")
                params.append(topic)
            if short:
                filters.append("NOT EXISTS(SELECT 1 FROM json_each(?) WHERE instr(s.search_text,value)=0)")
                params.append(dump(short))
            result = SearchResponse()
            result.node_ids, result.edge_ids = _graph_hits(con, terms, topic)
            hits = []
            counts = Counter()
            hit_terms = {}
            rows = con.execute(f"""SELECT s.rowid AS section_rowid,s.section_uid,s.title,s.aliases,s.text,s.block_ends,s.topics,s.raw_start
                                   FROM sections_idx s JOIN documents d USING(doc_id)
                                   WHERE {' AND '.join(filters)}""", params)
            for row in rows:
                labels = [normalize_search_text(x) for x in [row["title"], *json.loads(row["aliases"])]]
                body = normalize_search_text(row["text"])
                headed = any(_boundary(labels[0], p, t) for t in identifiers for p in _positions(labels[0], t))
                separated = {t for t in compounds if t not in body and not any(t in label for label in labels)}
                if separated and not headed:
                    continue
                words = unique(w for t in terms for w in ((t[:2], t[2:]) if t in separated else (t,)))
                hit_terms[row["section_uid"]] = words
                rank, window = _best_window(body, words, json.loads(row["block_ends"]))
                exact = " ".join(terms) in labels
                bm25 = scores[row["section_rowid"]] if scores else 0
                bounds = _source_bounds(row["text"], body, *window)
                hits.append(SearchHit(row["section_uid"], (not exact, not headed, *rank, bm25, row["section_uid"]), window,
                                      tuple(row["raw_start"] + x for x in bounds)))
                counts.update(json.loads(row["topics"]))
            hits.sort(key=lambda h: h.rank)
            result.total, result.topic_counts = len(hits), dict(counts)
            _map_section_hits(con, hits, query, result)
            for hit in hits[offset:offset+limit]:
                row = con.execute("""SELECT s.*,d.revision FROM sections_idx s JOIN documents d USING(doc_id)
                                     WHERE section_uid=?""", (hit.section_uid,)).fetchone()
                result.snippets.append(_snippet(row, hit.window, hit_terms[hit.section_uid]))
            return result


def _map_section_hits(con, hits, query, result):
    owners = defaultdict(list)
    for row in con.execute("""SELECT r.node_id,a.doc_id,a.kind,a.section_key,a.anchor_id,a.raw_start,a.raw_end
            FROM node_refs r JOIN anchors a USING(anchor_id) JOIN nodes n USING(node_id)
            JOIN documents d USING(doc_id) WHERE n.merged_into IS NULL AND a.status='ok'
            AND d.status IN ('ok','stale') ORDER BY a.kind='doc',r.rowid"""):
        owners[row["doc_id"], None if row["kind"] == "doc" else row["section_key"]].append(row)
    citers = defaultdict(list)
    for row in con.execute("""WITH targets AS (SELECT * FROM shared_targets GROUP BY kind,key HAVING count(*)=1)
            SELECT t.doc_id,t.section_key,t.whole_doc,s.doc_id citer,s.section_key cited_in,r.raw_start,r.raw_end
            FROM targets t JOIN shared_refs_idx r ON r.source_kind=t.kind AND r.source_key=t.key
            JOIN sections_idx s ON s.section_uid=r.section_uid ORDER BY s.section_uid,r.raw_start"""):
        citers[row["doc_id"], None if row["whole_doc"] else row["section_key"]].append(row)
    def add(doc, section, start, end):
        for owner in (*owners[doc, section], *owners[doc, None]):
            result.node_best_anchor.setdefault(owner["node_id"], dict(anchor_id=owner["anchor_id"],
                doc_id=doc, section_key=section, raw_start=start, raw_end=end, snippet_query=query))

    for hit in hits:
        doc, section = hit.section_uid.split(":", 1)
        add(doc, section, *hit.raw_window)
        for ref in (*citers[doc, section], *citers[doc, None]):
            add(ref["citer"], ref["cited_in"], ref["raw_start"], ref["raw_end"])
    result.node_ids = unique([*result.node_ids, *result.node_best_anchor])
    matched = set(result.node_ids)
    for group in owners.values():
        for r in group:
            if r["node_id"] in matched and r["node_id"] not in result.node_best_anchor:
                result.node_best_anchor[r["node_id"]] = dict(anchor_id=r["anchor_id"], doc_id=r["doc_id"],
                    section_key=r["section_key"], raw_start=r["raw_start"], raw_end=r["raw_end"], snippet_query=query)


def _positions(text, term):
    pos = text.find(term)
    while pos >= 0:
        yield pos
        pos = text.find(term, pos + 1)


def _word(char: str) -> bool:
    return char.isascii() and (char.isalnum() or char == "_")


def _boundary(text, pos, term):
    end = pos + len(term)
    return not (pos and _word(text[pos-1]) and _word(term[0]) or
                end < len(text) and _word(text[end]) and _word(term[-1]))


def _best_window(body, terms, block_ends):
    events = []
    present = boundaries = 0
    for term in terms:
        positions = list(_positions(body, term))
        if not positions:
            continue
        present += 1
        bounded = [p for p in positions if _boundary(body, p, term)]
        if bounded:
            boundaries += 1
        events.extend((p, term) for p in (bounded or positions))
    best = (True, float("inf"))
    window = (0, 0)
    # Sweeping backwards leaves the closest occurrence of each token to the right.
    nearest = {}
    for pos, term in sorted(events, reverse=True):
        nearest[term] = pos + len(term)
        if len(nearest) == present:
            end = max(nearest.values())
            cost = (bisect_right(block_ends, pos) != bisect_right(block_ends, end-1), end-pos)
            if cost <= best:
                best, window = cost, (pos, end)
    return (-boundaries, -present, *best), window


def _source_bounds(source, normalized, start, end):
    if source == normalized or source.isascii():
        return start, end
    # NFKC can expand a ligature or compose several code points. Include the entire
    # contributing source sequence on both sides of a normalized interval.
    indices = range(len(source) + 1)
    def length(i):
        return len(normalize_search_text(source[:i]))
    a = bisect_right(indices, start, key=length) - 1
    b = bisect_left(indices, end, key=length)
    if length(b) == end:
        b = bisect_right(indices, end, key=length) - 1
    # Canonical reordering can move an accent past another mark. A partial cluster
    # would highlight the wrong source glyph, even when the prefix lengths coincide.
    while 0 < a < len(source) and unicodedata.combining(source[a]):
        a -= 1
    while b < len(source) and unicodedata.combining(source[b]):
        b += 1
    return a, b


def _snippet(row, window, terms):
    text = row["text"]
    normalized = normalize_search_text(text)
    # For distant matches, show the passage completing the AND query. A preview
    # clipped at the heading would otherwise hide the command deep in its body.
    focus = window[1] - 160 if window[1] - window[0] > 320 else window[0]
    start = max(0, focus-64)
    end = min(len(normalized), max(start+200, min(window[1]+64, start+400)))
    a, b = _source_bounds(text, normalized, start, end)
    snippet = text[a:b]
    sample = normalize_search_text(snippet)
    ranges = sorted({_source_bounds(snippet, sample, p, p+len(term))
                     for term in terms for p in _positions(sample, term)})
    first_line = row["line_start"] + text.count("\n", 0, a)
    last_line = first_line + snippet.count("\n") + int(bool(snippet) and not snippet.endswith("\n"))
    return SearchSnippet(row["doc_id"], row["section_uid"], row["section_key"], row["revision"],
                         row["title"], json.loads(row["heading_path"]), snippet, ranges, first_line,
                         last_line, row["raw_start"]+a, row["raw_start"]+b)


def _graph_hits(con, terms, topic):
    def rank(labels, body, key):
        text = normalize_search_text("\n".join([*labels, body]))
        if all(t in text for t in terms):
            exact = any(normalize_search_text(x) == " ".join(terms) for x in labels)
            order, _ = _best_window(text, terms, [])
            return (not exact, *order, key)
        return None

    node_hits, edge_hits = [], []
    topics = {}
    for row in con.execute("SELECT * FROM nodes WHERE merged_into IS NULL"):
        node_id = row["node_id"]
        topics[node_id] = set(json.loads(row["topics"]))
        if topic and topic not in topics[node_id]:
            continue
        labels = [row["title"], *json.loads(row["aliases"])]
        body = "\n".join([row["context"], *json.loads(row["old_questions"])])
        if score := rank(labels, body, node_id):
            node_hits.append(score)
    evidence = defaultdict(list)
    evidence_topics = defaultdict(set)
    for row in con.execute("""SELECT e.edge_id,s.topics,
            CASE WHEN a.kind='quote' THEN a.quote ELSE s.text END AS explanation FROM edge_notes e
            JOIN anchors a USING(anchor_id) JOIN documents d USING(doc_id)
            JOIN sections_idx s ON s.doc_id=a.doc_id AND (a.kind='doc' OR s.section_key=a.section_key)
            WHERE a.status='ok' AND d.status IN ('ok','stale')"""):
        key = row["edge_id"]
        evidence[key].append(row["explanation"])
        evidence_topics[key].update(json.loads(row["topics"]))
    for row in con.execute("SELECT * FROM edges"):
        key = row["edge_id"]
        if topic and topic not in topics[row["source_id"]] | topics[row["target_id"]] | evidence_topics[key]:
            continue
        if score := rank([row["question"]], "\n".join(evidence[key]), key):
            edge_hits.append(score)
    return [s[-1] for s in sorted(node_hits)], [s[-1] for s in sorted(edge_hits)]


def _anchor_locations(anchor, doc, starts):
    sections, text = doc.sections, doc.lf_text

    def location(i, a, b):
        return dict(section_index=i, section_key=sections[i].section_key, raw_start=a, raw_end=b)

    if anchor["kind"] == "doc":
        return [location(0, 0, len(text))]
    is_section = anchor["kind"] == "section"
    # Ties stay in play until a stronger context signal distinguishes them.
    pool = list(range(1 if is_section else 0, len(sections)))
    if anchor["explicit_key"] and anchor["section_key"].startswith("@"):
        pool = [i for i in pool if sections[i].explicit_key == anchor["explicit_key"]]
        if not pool:
            return []
    narrowed = False
    for field, value in (("explicit_key", anchor["explicit_key"]), ("body_sha256", anchor["body_sha256"]),
                         ("heading_path", json.loads(anchor["heading_path"]))):
        if not value or (field == "body_sha256" and value == sha256_bytes(b"")):
            continue
        matched = [i for i in pool if getattr(sections[i], field) == value]
        if matched:
            pool = matched
            narrowed = True
            if is_section and len(pool) == 1:
                i = pool[0]
                return [location(i, sections[i].raw_start, sections[i].raw_end)]
    quote = anchor["quote"]
    # Evaluate each occurrence with its full document context, even across section boundaries.
    options = []
    pos = text.find(quote) if quote else -1
    while pos >= 0:
        i = bisect_right(starts, pos) - 1
        if not is_section or i > 0:
            options.append((i, pos))
        pos = text.find(quote, pos + 1)
    preferred = set(pool)
    subset = [(i, a) for i, a in options if i in preferred]
    if not subset and not (anchor["explicit_key"] and anchor["section_key"].startswith("@")):
        subset = options
    if not subset:
        return [location(i, sections[i].raw_start, sections[i].raw_end)
                for i in pool] if is_section and narrowed else []
    prefix, suffix = anchor["prefix"], anchor["suffix"]
    scored = []
    for i, a in subset:
        b = a + len(quote)
        score = context_score(text, a, b, prefix, suffix)
        scored.append((score, i, a, b))
    best = max(s[0] for s in scored)
    winners = [(i, a, b) for score, i, a, b in scored if score == best]
    if is_section:
        return [location(i, sections[i].raw_start, sections[i].raw_end) for i in unique(w[0] for w in winners)]
    return [location(i, a, b) for i, a, b in winners]


