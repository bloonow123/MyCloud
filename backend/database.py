"""Workspace identity, schema and upgrade snapshots. The writer lock is held by storage."""
from contextlib import closing, contextmanager
import os
from pathlib import Path
import sqlite3
import stat
from uuid import uuid4


class Problem(Exception):
    def __init__(self, status: int, message: str):
        self.status = status
        super().__init__(message)


DATABASE = "mycloud.sqlite3"
APPLICATION = 0x4D59434C  # MYCL
VERSION = 8


def checked(path: Path, *, directory=False) -> Path:
    """Reject existing redirects, hard-linked files and special devices, including broken links."""
    try:
        info = path.lstat()
    except FileNotFoundError:
        return path
    regular = stat.S_ISREG(info.st_mode) and info.st_nlink == 1
    if (getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
            or not (stat.S_ISDIR(info.st_mode) if directory else regular)):
        raise Problem(503, "工作区存在异常链接或文件类型")
    return path


def sync_dir(folder):
    if os.name == "posix":
        fd = os.open(folder, os.O_DIRECTORY)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)


@contextmanager
def connect(path, *, create=False, immutable=False):
    for suffix in ("", "-journal", "-wal", "-shm"):
        checked(path.with_name(path.name + suffix))
    if create:
        path.touch(mode=0o600, exist_ok=False)
    # Never recreate a missing database during startup or interrupted writes.
    # Only an offline snapshot with no sidecars may bypass locking and recovery.
    options = "?mode=ro&immutable=1" if immutable else "?mode=rw"
    with closing(sqlite3.connect(path.as_uri() + options, uri=True)) as db:
        db.row_factory = sqlite3.Row
        if db.execute("PRAGMA journal_mode").fetchone()[0] != "delete":
            raise Problem(503, "工作区必须使用 SQLite 默认回滚日志")
        db.execute("PRAGMA trusted_schema=OFF")
        db.execute("PRAGMA foreign_keys=ON")
        db.execute("PRAGMA synchronous=FULL")
        yield db


def _apply(db, version):
    # Each DDL step and its version must survive or roll back together.
    with db:
        db.execute("BEGIN IMMEDIATE")
        if version == 1:
            db.execute(f"PRAGMA application_id={APPLICATION}")
            db.execute("""CREATE TABLE library(
                singleton INTEGER PRIMARY KEY CHECK (singleton=1),
                id TEXT NOT NULL, username TEXT NOT NULL, password_hash TEXT NOT NULL
            )""")
            db.execute("""CREATE TABLE notes(
                id TEXT PRIMARY KEY NOT NULL, title TEXT NOT NULL,
                revision INTEGER NOT NULL CHECK (revision>0), digest TEXT NOT NULL
            )""")
            db.execute("CREATE TABLE assets(name TEXT PRIMARY KEY NOT NULL)")
            db.execute("""CREATE TABLE operations(
                request TEXT PRIMARY KEY NOT NULL, fingerprint TEXT NOT NULL,
                note TEXT NOT NULL REFERENCES notes(id), revision INTEGER NOT NULL,
                pending TEXT, UNIQUE(note,revision)
            )""")
        elif version == 2:
            db.execute("ALTER TABLE notes ADD COLUMN position INTEGER NOT NULL DEFAULT 0")
            db.execute("UPDATE notes SET position = rowid")
            db.execute("CREATE INDEX unfinished ON operations(request) WHERE pending IS NOT NULL")
        elif version == 3:
            db.execute("ALTER TABLE library ADD COLUMN tree_version INTEGER NOT NULL DEFAULT 1")
            db.execute("ALTER TABLE notes ADD COLUMN parent TEXT REFERENCES notes(id) CHECK(parent IS NOT id)")
            db.execute("CREATE INDEX children ON notes(parent,position)")
            db.execute("CREATE UNIQUE INDEX sibling_titles ON notes(ifnull(parent,''),title)")
            # One request namespace. A new page is not a member of the tree until
            # its creation intent has published the file and acquired a note FK.
            db.execute("""CREATE TABLE operations_v3(
                request TEXT PRIMARY KEY NOT NULL, fingerprint TEXT NOT NULL,
                action TEXT NOT NULL DEFAULT 'save' CHECK(action IN ('save','create','rename','move')),
                note TEXT REFERENCES notes(id), revision INTEGER, tree_version INTEGER UNIQUE,
                pending TEXT, UNIQUE(note,revision),
                CHECK ((action='save') = (revision IS NOT NULL)),
                CHECK ((action='save') = (tree_version IS NULL)),
                CHECK ((note IS NULL) = (action='create' AND pending IS NOT NULL))
            )""")
            db.execute("""INSERT INTO operations_v3(request,fingerprint,note,revision,pending)
                          SELECT request,fingerprint,note,revision,pending FROM operations""")
            db.execute("DROP TABLE operations")
            db.execute("ALTER TABLE operations_v3 RENAME TO operations")
            db.execute("CREATE INDEX unfinished ON operations(request) WHERE pending IS NOT NULL")
        elif version == 4:
            db.execute("""CREATE TABLE page_visits(
                note TEXT NOT NULL REFERENCES notes(id), day TEXT NOT NULL,
                first_ms INTEGER NOT NULL, last_ms INTEGER NOT NULL,
                entries INTEGER NOT NULL, duration_ms INTEGER NOT NULL,
                PRIMARY KEY(note,day)
            )""")
            # One short-lived high-water mark per browser document, not a click log.
            db.execute("""CREATE TABLE visit_sources(
                source TEXT PRIMARY KEY NOT NULL, sequence INTEGER NOT NULL, updated_ms INTEGER NOT NULL
            )""")
        elif version == 5:
            # A missing or ambiguous target keeps its last verified coordinates.
            db.execute("""CREATE TABLE anchors(
                anchor TEXT PRIMARY KEY NOT NULL, note TEXT NOT NULL REFERENCES notes(id),
                kind TEXT NOT NULL CHECK(kind IN ('section','element','range')),
                start_line INTEGER NOT NULL CHECK(start_line>=0),
                stop_line INTEGER NOT NULL CHECK(stop_line>start_line),
                revision INTEGER NOT NULL CHECK(revision>0),
                state TEXT NOT NULL CHECK(state IN ('ok','missing','unresolved'))
            )""")
            db.execute("CREATE INDEX anchor_source ON anchors(note,state)")
        elif version == 6:
            db.execute("ALTER TABLE notes ADD COLUMN deleted_at TEXT")
            db.execute("CREATE VIEW active_notes AS SELECT * FROM notes WHERE deleted_at IS NULL")
            db.execute("DROP INDEX sibling_titles")
            db.execute("""CREATE UNIQUE INDEX sibling_titles ON notes(ifnull(parent,''),title)
                          WHERE deleted_at IS NULL""")
            db.execute("""CREATE TABLE operations_v6(
                request TEXT PRIMARY KEY NOT NULL, fingerprint TEXT NOT NULL,
                action TEXT NOT NULL DEFAULT 'save' CHECK(
                    action IN ('save','create','rename','move','delete','restore','extract')),
                note TEXT REFERENCES notes(id), revision INTEGER, tree_version INTEGER UNIQUE,
                pending TEXT, UNIQUE(note,revision),
                CHECK ((action='save') = (revision IS NOT NULL)),
                CHECK ((action='save') = (tree_version IS NULL)),
                CHECK (pending IS NULL OR action IN ('save','create','extract')),
                CHECK ((note IS NULL) = (action IN ('create','extract') AND pending IS NOT NULL))
            )""")
            db.execute("""INSERT INTO operations_v6
                          SELECT request,fingerprint,action,note,revision,tree_version,pending FROM operations""")
            db.execute("DROP TABLE operations")
            db.execute("ALTER TABLE operations_v6 RENAME TO operations")
            db.execute("CREATE INDEX unfinished ON operations(request) WHERE pending IS NOT NULL")
        elif version == 7:
            db.execute("ALTER TABLE library ADD COLUMN point_version INTEGER NOT NULL DEFAULT 1")
            db.execute("""CREATE TABLE points(
                id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL, question TEXT NOT NULL,
                lit INTEGER NOT NULL CHECK(lit IN (0,1)),
                merged_into TEXT REFERENCES points(id) CHECK(merged_into IS NOT id)
            )""")
            db.execute("CREATE UNIQUE INDEX point_names ON points(name) WHERE merged_into IS NULL")
            db.execute("""CREATE TABLE point_aliases(
                point TEXT NOT NULL REFERENCES points(id), alias TEXT NOT NULL, PRIMARY KEY(point,alias)
            )""")
            # A null anchor binds the whole page. A partial binding can only
            # point to an anchor registered on this exact page.
            db.execute("CREATE UNIQUE INDEX anchor_identity ON anchors(note,anchor)")
            db.execute("""CREATE TABLE point_bindings(
                point TEXT NOT NULL REFERENCES points(id), note TEXT NOT NULL REFERENCES notes(id),
                anchor TEXT, FOREIGN KEY(note,anchor) REFERENCES anchors(note,anchor)
            )""")
            db.execute("CREATE UNIQUE INDEX point_binding_identity ON point_bindings(point,note,ifnull(anchor,''))")
            db.execute("CREATE INDEX points_for_note ON point_bindings(note,anchor)")
            db.execute("""CREATE TABLE point_references(
                source TEXT NOT NULL REFERENCES points(id), target TEXT NOT NULL REFERENCES points(id),
                context TEXT NOT NULL, PRIMARY KEY(source,target,context)
            )""")
            db.execute("CREATE INDEX points_to ON point_references(target)")
            db.execute("""CREATE TABLE point_visits(
                point TEXT NOT NULL REFERENCES points(id), day TEXT NOT NULL,
                first_ms INTEGER NOT NULL, last_ms INTEGER NOT NULL,
                entries INTEGER NOT NULL, duration_ms INTEGER NOT NULL,
                PRIMARY KEY(point,day)
            )""")
            # A single receipt namespace prevents an unknown request being
            # replayed as a different kind of write. Version clocks stay separate.
            db.execute("""CREATE TABLE operations_v7(
                request TEXT PRIMARY KEY NOT NULL, fingerprint TEXT NOT NULL,
                action TEXT NOT NULL DEFAULT 'save' CHECK(
                    action IN ('save','create','rename','move','delete','restore','extract','put','merge')),
                note TEXT REFERENCES notes(id), revision INTEGER, tree_version INTEGER UNIQUE,
                pending TEXT, point TEXT REFERENCES points(id), point_version INTEGER UNIQUE,
                UNIQUE(note,revision),
                CHECK ((action='save') = (revision IS NOT NULL)),
                CHECK ((action IN ('save','put','merge')) = (tree_version IS NULL)),
                CHECK ((action IN ('put','merge')) = (point IS NOT NULL)),
                CHECK ((point IS NULL) = (point_version IS NULL)),
                CHECK (pending IS NULL OR action IN ('save','create','extract')),
                CHECK ((note IS NULL) = (point IS NOT NULL OR (action IN ('create','extract') AND pending IS NOT NULL)))
            )""")
            db.execute("""INSERT INTO operations_v7(request,fingerprint,action,note,revision,tree_version,pending)
                          SELECT request,fingerprint,action,note,revision,tree_version,pending FROM operations""")
            db.execute("DROP TABLE operations")
            db.execute("ALTER TABLE operations_v7 RENAME TO operations")
            db.execute("CREATE INDEX unfinished ON operations(request) WHERE pending IS NOT NULL")
        elif version == 8:
            db.execute("ALTER TABLE points ADD COLUMN home TEXT REFERENCES notes(id)")
            db.execute("CREATE INDEX points_by_home ON points(home) WHERE merged_into IS NULL")
            # Old references carry an explanation but no chosen location. Do
            # not guess one based on the source point's current bindings.
            db.execute("""CREATE TABLE point_references_v8(
                source TEXT NOT NULL REFERENCES points(id), target TEXT NOT NULL REFERENCES points(id),
                context TEXT NOT NULL, note TEXT REFERENCES notes(id), anchor TEXT,
                CHECK(note IS NOT NULL OR anchor IS NULL),
                FOREIGN KEY(note,anchor) REFERENCES anchors(note,anchor)
            )""")
            db.execute("""INSERT INTO point_references_v8(source,target,context)
                          SELECT source,target,context FROM point_references ORDER BY rowid""")
            db.execute("DROP TABLE point_references")
            db.execute("ALTER TABLE point_references_v8 RENAME TO point_references")
            db.execute("""CREATE UNIQUE INDEX point_reference_identity
                          ON point_references(source,target,context,ifnull(note,''),ifnull(anchor,''))""")
            db.execute("CREATE INDEX points_to ON point_references(target)")
            db.execute("""CREATE INDEX point_citations ON point_references(note,source,anchor)
                          WHERE note IS NOT NULL""")
        else:
            raise Problem(503, "工作区升级步骤不存在")
        db.execute(f"PRAGMA user_version={version}")


def create_database(path, username, password_hash, records, assets):
    with connect(path, create=True) as db:
        _apply(db, 1)
        with db:
            db.execute("INSERT INTO library VALUES (1,?,?,?)", (str(uuid4()), username, password_hash))
            db.executemany("INSERT INTO notes VALUES (?,?,1,?)", records)
            db.executemany("INSERT INTO assets VALUES (?)", [(name,) for name in assets])
        for version in range(2, VERSION + 1):
            _apply(db, version)


def inspect(db, *, full=False):
    if db.execute("PRAGMA application_id").fetchone()[0] != APPLICATION:
        raise Problem(409, "不是 MyCloud 正式工作区")
    version = db.execute("PRAGMA user_version").fetchone()[0]
    if not 1 <= version <= VERSION:
        raise Problem(409, "不支持此工作区版本，请检查程序版本")
    identity = db.execute("SELECT id, username, password_hash FROM library WHERE singleton=1").fetchone()
    check = "PRAGMA integrity_check" if full else "PRAGMA quick_check"
    if (not identity or not all(identity) or db.execute(check).fetchone()[0] != "ok"
            or db.execute("PRAGMA foreign_key_check").fetchone()):
        raise Problem(503, "数据库完整性检查未通过")
    # Verify required columns before a migration or a recovery can write.
    db.execute("SELECT id,title,revision,digest FROM notes LIMIT 0")
    if version >= 2:
        db.execute("SELECT position FROM notes LIMIT 0")
    if version >= 3:
        db.execute("SELECT tree_version FROM library LIMIT 0")
        db.execute("SELECT action,tree_version FROM operations LIMIT 0")
        # The FK check catches missing parents. Disconnected cycles have no root.
        if db.execute("""WITH RECURSIVE reachable(id) AS (
                SELECT id FROM notes WHERE parent IS NULL
                UNION ALL SELECT n.id FROM notes n JOIN reachable r ON n.parent=r.id
            ) SELECT (SELECT count(*) FROM reachable) <> (SELECT count(*) FROM notes)""").fetchone()[0]:
            raise Problem(503, "页面树存在循环，已停止打开工作区")
    if version >= 4:
        db.execute("SELECT note,day,first_ms,last_ms,entries,duration_ms FROM page_visits LIMIT 0")
        db.execute("SELECT source,sequence,updated_ms FROM visit_sources LIMIT 0")
        db.execute("SELECT source,sequence,updated_ms FROM visit_sources LIMIT 0")
    if version >= 5:
        db.execute("SELECT anchor,note,kind,start_line,stop_line,revision,state FROM anchors LIMIT 0")
        if db.execute("""SELECT 1 FROM anchors a JOIN notes n ON n.id=a.note
                         WHERE a.state='ok' AND a.revision<>n.revision LIMIT 1""").fetchone():
            raise Problem(503, "锚点与正文版本不一致")
    if version >= 6:
        db.execute("SELECT deleted_at FROM active_notes LIMIT 0")
        if db.execute("""SELECT 1 FROM active_notes n JOIN notes p ON p.id=n.parent
                         WHERE p.deleted_at IS NOT NULL LIMIT 1""").fetchone():
            raise Problem(503, "页面树包含已移入回收站的父页")
    if version >= 7:
        db.execute("SELECT point_version FROM library LIMIT 0")
        db.execute("SELECT point,point_version FROM operations LIMIT 0")
        db.execute("SELECT id,name,question,lit,merged_into FROM points LIMIT 0")
        db.execute("SELECT point,alias FROM point_aliases LIMIT 0")
        db.execute("SELECT point,note,anchor FROM point_bindings LIMIT 0")
        db.execute("SELECT source,target,context FROM point_references LIMIT 0")
        db.execute("SELECT point,day,first_ms,last_ms,entries,duration_ms FROM point_visits LIMIT 0")
        if db.execute("""SELECT 1 FROM points p JOIN points t ON t.id=p.merged_into
                         WHERE t.merged_into IS NOT NULL LIMIT 1""").fetchone():
            raise Problem(503, "知识点合并关系异常")
    if version >= 8:
        db.execute("SELECT home FROM points LIMIT 0")
        if db.execute("""SELECT 1 FROM point_references r WHERE r.note IS NOT NULL AND NOT EXISTS (
                            SELECT 1 FROM point_bindings b WHERE b.point=r.source AND b.note=r.note
                                AND b.anchor IS r.anchor
                         ) LIMIT 1""").fetchone():
            raise Problem(503, "知识点引用与原文依据不一致")
    db.execute("SELECT request,fingerprint,note,revision,pending FROM operations LIMIT 0")
    db.execute("SELECT name FROM assets LIMIT 0")
    return version, tuple(identity)


def upgrade(root, db, version, identity):
    if version == VERSION:
        return
    # Only schema changes are allowed here; this is not a full library backup.
    folder = checked(root.with_name(root.name + ".backups"), directory=True)
    folder.mkdir(mode=0o700, exist_ok=True)
    name = f"before-v{version}-{uuid4().hex}"
    temp = folder / (name + ".part")
    with connect(temp, create=True) as backup:
        db.backup(backup)
        if inspect(backup) != (version, identity):
            raise Problem(503, "升级前的数据库快照校验失败")
    temp.rename(folder / (name + ".sqlite3"))
    sync_dir(folder)
    sync_dir(folder.parent)
    for step in range(version + 1, VERSION + 1):
        _apply(db, step)
