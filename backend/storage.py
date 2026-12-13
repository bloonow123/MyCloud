"""Single-writer Markdown workspace. Only the service publishes files in this tree."""
from base64 import b64decode
from collections import deque
from contextlib import contextmanager
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import sqlite3
from threading import Lock
from uuid import uuid4

from . import anchors, database, references, trash, tree
from .database import DATABASE, Problem, checked, connect, sync_dir
from .search import SearchIndex


REQUEST = re.compile(r"[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}")
IMAGE = re.compile(r"([0-9a-f]{64})\.(png|jpg|webp|gif)")
PROJECT = Path(__file__).resolve().parents[1]
EMPTY_DIGEST = sha256(b"").hexdigest()


def _root(path):
    root = Path(os.path.abspath(path))
    if root.drive.startswith("\\") or root.is_relative_to(PROJECT) or PROJECT.is_relative_to(root):
        raise Problem(409, "请选择仓库以外的独立本地工作区")
    for part in (*reversed(root.parents), root):
        if part.name and (part.name.rstrip(". ") != part.name or ":" in part.name):
            raise Problem(409, "工作区路径无效")
        checked(part, directory=True)
    resolved = root.resolve()
    if resolved.is_relative_to(PROJECT) or PROJECT.is_relative_to(resolved):
        raise Problem(409, "请选择仓库以外的独立本地工作区")
    return root


@contextmanager
def _writer(root, *, create=False):
    lock = checked(root / ".writer")
    if not create and not lock.is_file():
        raise Problem(409, "工作区未初始化或缺少锁文件")
    with lock.open("x+b" if create else "r+b") as handle:
        try:
            if os.name == "nt":
                import msvcrt
                msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
            else:
                import fcntl
                fcntl.flock(handle.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError as exc:
            raise Problem(409, "工作区已由另一实例使用") from exc
        yield  # Closing the descriptor releases the lock, also on exceptions.


def _write(path, body):
    with path.open("xb") as stream:
        stream.write(body)
        stream.flush()
        os.fsync(stream.fileno())


def _verify_image(name, data):
    match = IMAGE.fullmatch(name)
    if not match or sha256(data).hexdigest() != match[1]:
        raise Problem(400, "图片名称与内容不符")
    valid = {
        "png": data.startswith(b"\x89PNG\r\n\x1a\n"),
        "jpg": data.startswith(b"\xff\xd8\xff"),
        "gif": data.startswith((b"GIF87a", b"GIF89a")),
        "webp": data.startswith(b"RIFF") and data[8:12] == b"WEBP",
    }
    if not valid[match[2]]:
        raise Problem(400, "图片类型不符")


def initialize(root: Path, username: str, password_hash: str, notes: dict[str, tuple[str, str]],
               assets: dict[str, bytes] | None = None):
    """An explicit first install. Publish the database last, never adopt existing files."""
    root = _root(root)
    if root.exists() and any(root.iterdir()):
        raise Problem(409, "请使用空目录或新目录初始化")
    if not username or not password_hash:
        raise Problem(400, "账号信息不完整")
    assets = assets or {}
    for name, data in assets.items():
        _verify_image(name, data)
    for note, (_, text) in notes.items():
        tree.note_id(note)
        if references.image_names(text) - assets.keys():
            raise Problem(422, "初始笔记缺少图片")
    root.mkdir(parents=True, mode=0o700, exist_ok=True)
    with _writer(root, create=True):
        documents = root / "notes"
        images = documents / "assets"
        documents.mkdir(mode=0o700)
        images.mkdir(mode=0o700)
        for name, data in assets.items():
            _write(images / name, data)
        records = []
        for note, (title, text) in notes.items():
            data = text.encode()
            _write(documents / (note + ".md"), data)
            records.append((note, title, sha256(data).hexdigest()))
        sync_dir(images)
        sync_dir(documents)
        temp = root / (DATABASE + ".part")
        database.create_database(temp, username, password_hash, records, assets)
        temp.rename(root / DATABASE)
        sync_dir(root)
        sync_dir(root.parent)


@contextmanager
def workspace(root: Path):
    root = _root(root)
    with _writer(root):
        try:
            with connect(root / DATABASE) as db:
                version, identity = database.inspect(db)
                store = Store(root, identity)
                store._check_paths()
                # Old pending saves and creates must finish before the snapshot.
                # Pre-v6 workspaces had no trash; all their pages are active.
                if version < 6:
                    db.execute("CREATE TEMP VIEW active_notes AS SELECT * FROM main.notes")
                store._recover(db)
                if version < 6:
                    db.execute("DROP VIEW temp.active_notes")
                database.upgrade(root, db, version, identity)
        except (sqlite3.Error, OSError) as exc:
            raise Problem(503, "工作区打开或升级失败，未重新初始化") from exc
        try:
            yield store
        finally:
            # Do not release the process lock while a worker is still writing.
            with store.lock:
                store.closed = True
            store.index.close()


def _decode_assets(items):
    result = {}
    for item in items:
        if not isinstance(item, dict) or not isinstance(item.get("name"), str) or not isinstance(item.get("data"), str):
            raise Problem(400, "图片格式无效")
        try:
            content = b64decode(item["data"], validate=True)
        except ValueError as exc:
            raise Problem(400, "图片编码无效") from exc
        _verify_image(item["name"], content)
        result[item["name"]] = content
    return result


def _publication_stage(target, batch, expected, old=None):
    """Verify the published or staged bytes without changing either file."""
    current = sha256(target.read_bytes()).hexdigest() if checked(target).exists() else None
    if current == expected:
        return None
    staged = checked(target.with_name(f".{batch}-{target.name}"))
    if current != old or not staged.is_file() or sha256(staged.read_bytes()).hexdigest() != expected:
        raise Problem(503, "无法核实未完成的保存，文件已保留")
    return staged


def _publish(target, batch, expected, old=None):
    staged = _publication_stage(target, batch, expected, old)
    if staged is None:
        # A crash may have happened after the rename but before directory sync.
        if expected != old:
            sync_dir(target.parent)
        return
    checked(target)
    os.replace(staged, target)
    sync_dir(target.parent)
    if sha256(checked(target).read_bytes()).hexdigest() != expected:
        raise Problem(503, "文件发布校验失败")


def _fingerprint(note, base, digest, names, edits=None, confirmation=None):
    fields = [note, base, digest, sorted(names)]
    # Preserve request identity for pre-v5 drafts and their receipts.
    if edits is not None or confirmation is not None:
        fields.extend([edits, confirmation])
    return anchors.checksum(fields)


def _tree_fingerprint(change):
    return sha256(json.dumps(change, sort_keys=True).encode()).hexdigest()


def _created_id(fingerprint):
    # Reproduce the same page ID after interruption from the request digest
    # (including library + requestId), without accepting a client file name.
    return "n" + fingerprint[:32]


class Store:
    def __init__(self, root, identity):
        self.root = root
        self.library, self.username, self.password_hash = identity
        self.lock = Lock()
        self.index = SearchIndex()
        self.closed = False

    def _recover(self, db):
        for row in db.execute("SELECT * FROM operations WHERE pending IS NOT NULL").fetchall():
            # v1 and v2 have only save intents; settle them before schema upgrade.
            action = row["action"] if "action" in row.keys() else "save"
            if action == "create":
                self._finish_create(db, row)
            elif action == "extract":
                from . import extract
                extract.finish(self, db, row)
            elif action == "save":
                self._finish(db, row)
            else:
                raise Problem(503, "未完成操作的类型无效")

    def _check_paths(self):
        for folder in (self.root / "notes", self.root / "notes/assets"):
            if not checked(folder, directory=True).is_dir():
                raise Problem(503, "工作区目录不完整")

    @contextmanager
    def _connection(self):
        if self.closed:
            raise Problem(503, "工作区已关闭")
        _root(self.root)
        self._check_paths()
        with connect(self.root / DATABASE) as db:
            identity = db.execute("SELECT id FROM library WHERE singleton=1").fetchone()
            if not identity or identity["id"] != self.library:
                raise Problem(503, "工作区已切换，请重启服务")
            yield db

    @contextmanager
    def _session(self, *, write=False):
        if not write:
            # With SQLite's rollback journal, this read transaction prevents
            # a new publish intent from committing until the file is read.
            with self._connection() as db:
                db.execute("BEGIN")
                if not db.execute("SELECT 1 FROM operations WHERE pending IS NOT NULL LIMIT 1").fetchone():
                    yield db
                    return
        # Never hold a read transaction while waiting for the publishing writer.
        with self.lock, self._connection() as db:
            self._recover(db)
            yield db

    def _finish(self, db, row):
        try:
            plan = json.loads(row["pending"])
            if not isinstance(plan, dict):
                raise ValueError()
            note = tree.note_id(row["note"])
            base = db.execute("SELECT revision,digest FROM active_notes WHERE id=?", (note,)).fetchone()
            if db.execute("PRAGMA user_version").fetchone()[0] >= 5:
                # The edit text is deliberately not journaled. The seal covers
                # the derived coordinates needed even after the file was replaced.
                seal = plan.pop("seal")
                if seal != anchors.checksum([row["request"], row["fingerprint"], plan]):
                    raise Problem(503, "未完成的保存记录校验失败")
            if (not base or base["revision"] + 1 != row["revision"] or plan["old"] != base["digest"]
                    or not re.fullmatch("[0-9a-f]{32}", plan["batch"])
                    or not re.fullmatch("[0-9a-f]{64}", plan["new"])
                    or not isinstance(plan["images"], list)
                    or not all(IMAGE.fullmatch(name) for name in plan["images"])
                    or row["fingerprint"] != _fingerprint(note, base["revision"], plan["new"], plan["images"],
                                                         plan.get("edits"), plan.get("confirmation"))):
                raise Problem(503, "未完成的保存与原版本不符")
        except (Problem, KeyError, ValueError, TypeError, RecursionError) as exc:
            raise Problem(503, "未完成的保存记录无效") from exc
        for name in plan["images"]:
            _publish(self.root / "notes/assets" / name, plan["batch"], name.split(".")[0])
        _publish(self.root / "notes" / (note + ".md"), plan["batch"], plan["new"], plan["old"])
        with db:
            db.executemany("INSERT OR IGNORE INTO assets(name) VALUES (?)", [(n,) for n in plan["images"]])
            db.execute("UPDATE notes SET revision=?,digest=? WHERE id=?",
                       (row["revision"], plan["new"], note))
            anchors.apply(db, note, row["revision"], plan.get("anchors", []))
            db.execute("UPDATE operations SET pending=NULL WHERE request=?", (row["request"],))

    def notes(self):
        with self._session() as db:
            rows = db.execute("SELECT id,title,parent,position,revision FROM active_notes ORDER BY parent,position,id")
            return dict(library=self.library, treeVersion=tree.version(db), notes=[dict(row) for row in rows])

    def deletion_preview(self, note):
        with self._session() as db:
            return trash.preview(self, db, note)

    def trash(self):
        with self._session() as db:
            rows = db.execute("""SELECT id,title,parent,deleted_at AS deletedAt,revision FROM notes
                                 WHERE deleted_at IS NOT NULL ORDER BY deleted_at DESC,id""")
            return dict(library=self.library, treeVersion=tree.version(db), notes=[dict(row) for row in rows])

    def search(self, q, offset=0, limit=20):
        return self.index.search(self, q, offset, limit)

    def rebuild_search(self):
        return self.index.rebuild(self)

    def _verified_body(self, note, digest):
        body = checked(self.root / "notes" / (note + ".md")).read_bytes()
        if sha256(body).hexdigest() != digest:
            raise Problem(409, "笔记已被外部修改")
        return body

    def _current(self, db, note):
        row = db.execute("SELECT revision,digest FROM active_notes WHERE id=?", (tree.note_id(note),)).fetchone()
        if not row:
            raise Problem(404, "笔记不存在")
        return row, self._verified_body(note, row["digest"])

    def _document(self, db, note):
        row, body = self._current(db, note)
        return dict(id=note, library=self.library, revision=row["revision"], text=body.decode())

    def read(self, note):
        with self._session() as db:
            return self._document(db, note)

    def index_sources(self, ids):
        # Amortize connection and path checks, but never parse or index while
        # holding the main database's read lock. Unreadable pages stay missing.
        pending = deque(ids)
        while pending:
            batch = []
            size = 0
            with self._session() as db:
                for _ in range(min(16, len(pending))):
                    try:
                        doc = self._document(db, pending.popleft())
                    except (Problem, OSError, UnicodeError):
                        continue
                    batch.append(doc)
                    size += len(doc["text"])
                    if size >= 1_000_000:
                        break
            yield from batch

    def _image(self, db, name):
        if not isinstance(name, str) or not IMAGE.fullmatch(name) or not db.execute(
                "SELECT 1 FROM assets WHERE name=?", (name,)).fetchone():
            raise Problem(404, "图片不存在")
        path = checked(self.root / "notes/assets" / name)
        if not path.is_file():
            raise Problem(404, "图片不存在")
        body = path.read_bytes()
        if sha256(body).hexdigest() != name.split(".")[0]:
            raise Problem(409, "图片校验失败")
        return body

    def image(self, name):
        with self._session() as db:
            return self._image(db, name)

    def _receipt(self, row):
        if not row:
            raise Problem(404, "未查到操作凭据")
        if row["action"] in ("put", "merge"):
            return dict(id=row["point"], requestId=row["request"], library=self.library,
                        action=row["action"], version=row["point_version"])
        result = dict(id=row["note"], requestId=row["request"], library=self.library)
        if row["action"] == "save":
            return result | dict(revision=row["revision"])
        return result | dict(action=row["action"], treeVersion=row["tree_version"])

    def operation(self, request):
        with self._session() as db:
            return self._receipt(db.execute("SELECT * FROM operations WHERE request=?", (request,)).fetchone())

    def _request(self, payload):
        if not isinstance(payload, dict):
            raise Problem(400, "请求格式无效")
        request = payload.get("requestId")
        base = payload.get("base")
        if not isinstance(request, str) or not REQUEST.fullmatch(request) or type(base) is not int or base < 1:
            raise Problem(400, "操作标识或版本无效")
        if payload.get("library") != self.library:
            raise Problem(409, "知识库已变更，不能覆盖")
        return request, base

    def _previous(self, db, request, fingerprint):
        row = db.execute("SELECT * FROM operations WHERE request=?", (request,)).fetchone()
        if row and row["fingerprint"] != fingerprint:
            raise Problem(409, "同一操作不能用于不同的请求内容")
        return row

    def change_tree(self, change):
        if isinstance(change, dict) and change.get("action") == "extract":
            from . import extract
            return extract.submit(self, change)
        request, base = self._request(change)
        tree.validate(change)
        fingerprint = _tree_fingerprint(change)
        with self._session(write=True) as db:
            previous = self._previous(db, request, fingerprint)
            if previous:
                return self._receipt(previous)
            tree.check_target(db, change)
            creating = change["action"] == "create"
            pending = None
            if creating:
                note = _created_id(fingerprint)
                target = checked(self.root / "notes" / (note + ".md"))
                if target.exists() or db.execute("SELECT 1 FROM notes WHERE id=?", (note,)).fetchone():
                    raise Problem(409, "新页面路径已被占用")
                batch = uuid4().hex
                _write(target.with_name(f".{batch}-{target.name}"), b"")
                sync_dir(target.parent)
                pending = json.dumps(dict(batch=batch, change=change))
            with db:
                if not creating:
                    if change["action"] == "delete":
                        trash.delete(self, db, change)
                    elif change["action"] == "restore":
                        trash.restore(self, db, change)
                    else:
                        tree.edit_metadata(db, change)
                    db.execute("UPDATE library SET tree_version=?", (base + 1,))
                db.execute("""INSERT INTO operations(request,fingerprint,action,note,tree_version,pending)
                              VALUES (?,?,?,?,?,?)""",
                           (request, fingerprint, change["action"], change.get("id"), base + 1, pending))
            if creating:
                self._finish_create(db, self._previous(db, request, fingerprint))
            return self._receipt(self._previous(db, request, fingerprint))

    def _finish_create(self, db, row):
        try:
            plan = json.loads(row["pending"])
            change = plan["change"]
            request, base = self._request(change)
            tree.validate(change)
            if (request != row["request"] or change["action"] != "create"
                    or base + 1 != row["tree_version"] or _tree_fingerprint(change) != row["fingerprint"]
                    or not re.fullmatch("[0-9a-f]{32}", plan["batch"])):
                raise ValueError()
            tree.check_target(db, change)
        except (Problem, KeyError, ValueError, TypeError, RecursionError) as exc:
            raise Problem(503, "无法核实待完成的建页记录，文件已保留") from exc
        note = _created_id(row["fingerprint"])
        _publish(self.root / "notes" / (note + ".md"), plan["batch"], EMPTY_DIGEST)
        parent = change["parent"]
        with db:
            db.execute("""INSERT INTO notes(id,title,parent,position,revision,digest)
                          VALUES (?,?,?,?,1,?)""", (note, change["title"].strip(), parent,
                                                   tree.append_position(db, parent), EMPTY_DIGEST))
            db.execute("UPDATE library SET tree_version=?", (base + 1,))
            db.execute("UPDATE operations SET note=?,pending=NULL WHERE request=?", (note, request))

    def save(self, note, payload):
        tree.note_id(note)
        request, base = self._request(payload)
        text = payload.get("text")
        items = payload.get("assets", [])
        if not isinstance(text, str) or not isinstance(items, list):
            raise Problem(400, "保存参数无效")
        images = _decode_assets(items)
        try:
            body = text.encode()
        except UnicodeEncodeError as exc:
            raise Problem(400, "正文含无效字符") from exc
        digest = sha256(body).hexdigest()
        existing_images = references.image_names(text) - images.keys()
        edits = anchors.intent(payload)
        confirmation = payload.get("confirmation")
        fingerprint = _fingerprint(note, base, digest, images, edits, confirmation)
        with self._session(write=True) as db:
            previous = self._previous(db, request, fingerprint)
            if previous:
                return self._receipt(previous)
            if db.execute("SELECT 1 FROM notes WHERE id=? AND deleted_at IS NOT NULL", (note,)).fetchone():
                raise Problem(409, "页面已移入回收站，请保留草稿并核对后再保存")
            row, old = self._current(db, note)
            if base != row["revision"]:
                raise Problem(409, "服务器已有较新版本")
            intent = _fingerprint(note, base, digest, images, edits) if confirmation else fingerprint
            old_text = old.decode()
            references.check_new_links(db, old_text, text)
            bindings = anchors.plan(self, db, note, old_text, payload, intent)
            for name in existing_images:
                try:
                    self._image(db, name)
                except Problem as exc:
                    if exc.status == 404:
                        raise Problem(422, "图片尚未保存，请先保存来源或重新插入图片") from exc
                    raise
            batch = uuid4().hex
            assets = self.root / "notes/assets"
            for name, data in images.items():
                dest = checked(assets / name)
                if dest.is_file():
                    if dest.read_bytes() != data:
                        raise Problem(409, "图片路径已被占用")
                else:
                    _write(assets / f".{batch}-{name}", data)
            if images:
                sync_dir(assets)
            if digest != row["digest"]:
                _write(self.root / "notes" / f".{batch}-{note}.md", body)
            sync_dir(self.root / "notes")
            plan = dict(batch=batch, old=row["digest"], new=digest, images=sorted(images),
                        edits=edits, confirmation=confirmation, anchors=bindings)
            plan["seal"] = anchors.checksum([request, fingerprint, plan])
            # An uncertain commit must be reconciled from a new connection,
            # not guessed from the file or compensated by deleting staged data.
            with db:
                db.execute("INSERT INTO operations(request,fingerprint,note,revision,pending) VALUES (?,?,?,?,?)",
                           (request, fingerprint, note, base + 1, json.dumps(plan)))
            accepted = self._previous(db, request, fingerprint)
            self._finish(db, accepted)
            return self._receipt(accepted)
