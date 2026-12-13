"""Single-writer Markdown store for the isolated P1 editor experiment."""
from base64 import b64decode
from contextlib import closing, contextmanager
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import sqlite3
from threading import Lock
from uuid import uuid4


NOTE = re.compile(r"[a-z][a-z0-9_-]{0,63}")
REQUEST = re.compile(r"[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}")
IMAGE = re.compile(r"([0-9a-f]{64})\.(png|jpg|webp|gif)")
ATTACHED = re.compile(r"!\[[^\]\n]*\]\(assets/(" + IMAGE.pattern + r")\)")


class Problem(Exception):
    def __init__(self, status, message):
        self.status = status
        super().__init__(message)


def checked(path: Path):
    if path.is_symlink() or path.is_junction() or (path.is_file() and path.stat().st_nlink != 1):
        raise Problem(503, "试写目录内存在异常链接，已停止操作")
    return path


def flush_directory(folder):
    if os.name == "posix":
        fd = os.open(folder, os.O_DIRECTORY)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)


@contextmanager
def workspace(root: Path, fixtures):
    """Hold the workspace lock until the last request has joined."""
    root = root.absolute()
    project = Path(__file__).resolve().parents[1]
    protected = ("ExampleNotes", "ExamplePrompts", "samples", ".git", "p1/dist")
    resolved = root.resolve()
    if any(resolved.is_relative_to(project / folder) for folder in protected):
        raise Problem(409, "试写目录不能放在原稿、样例或发布目录中")
    for part in (*reversed(root.parents), root):
        checked(part)
    root.mkdir(parents=True, exist_ok=True)
    db = root / "p1.sqlite3"
    if not db.exists() and any(p.name != ".writer" for p in root.iterdir()):
        raise Problem(409, "请选择空目录或已有的 P1 试写目录")
    with checked(root / ".writer").open("a+b") as lock:
        try:
            if os.name == "nt":
                import msvcrt
                lock.seek(0)
                msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
            else:
                import fcntl
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError as exc:
            raise Problem(409, "此试写目录已有写入实例") from exc
        for path in root.iterdir():
            checked(path)
        if not db.exists():
            initialize(root, fixtures())
        store = Store(root)
        with store.session():
            pass  # Resolve any interrupted publication before serving requests.
        yield store


def initialize(root, notes):
    (root / "assets").mkdir()
    with closing(sqlite3.connect(root / "p1.sqlite3")) as db, db:
        db.executescript("""
            CREATE TABLE library(id TEXT PRIMARY KEY);
            CREATE TABLE notes(id TEXT PRIMARY KEY, title TEXT, revision INTEGER, digest TEXT);
            CREATE TABLE operations(request TEXT PRIMARY KEY, fingerprint TEXT, note TEXT,
                                    revision INTEGER, pending TEXT);
            CREATE INDEX unfinished ON operations(request) WHERE pending IS NOT NULL;
        """)
        db.execute("INSERT INTO library VALUES (?)", (str(uuid4()),))
        for note, (title, text) in notes.items():
            if not NOTE.fullmatch(note):
                raise ValueError("无效的样例标识")
            body = text.encode("utf-8")
            with (root / (note + ".md")).open("xb") as f:
                f.write(body)
                f.flush()
                os.fsync(f.fileno())
            db.execute("INSERT INTO notes VALUES (?,?,1,?)", (note, title, sha256(body).hexdigest()))


def decode_assets(items):
    result = {}
    for item in items:
        if not isinstance(item, dict) or not isinstance(item.get("name"), str) or not isinstance(item.get("data"), str):
            raise Problem(400, "图片格式无效")
        name = item["name"]
        match = IMAGE.fullmatch(name)
        try:
            content = b64decode(item["data"], validate=True)
        except ValueError as exc:
            raise Problem(400, "图片编码无效") from exc
        if not match or sha256(content).hexdigest() != match[1]:
            raise Problem(400, "图片名称与内容不符")
        valid = {
            "png": content.startswith(b"\x89PNG\r\n\x1a\n"),
            "jpg": content.startswith(b"\xff\xd8\xff"),
            "gif": content.startswith((b"GIF87a", b"GIF89a")),
            "webp": content.startswith(b"RIFF") and content[8:12] == b"WEBP",
        }
        if not valid[match[2]]:
            raise Problem(400, "图片类型不符")
        result[name] = content
    return result


def stage(folder, body):
    name = ".p1-" + uuid4().hex
    with (folder / name).open("xb") as f:
        f.write(body)
        f.flush()
        os.fsync(f.fileno())
    flush_directory(folder)
    return name


def publish(target, staged, expected, old=None):
    if not re.fullmatch(r"\.p1-[a-z0-9_]+", staged):
        raise Problem(503, "暂存记录无效，文件已保留")
    checked(target)
    current = sha256(target.read_bytes()).hexdigest() if target.exists() else None
    temp = checked(target.parent / staged)
    if current == expected:
        # The process may have stopped just after replace(). Only an accepted
        # operation can reach here; matching bytes alone are never a receipt.
        temp.unlink(missing_ok=True)
    else:
        if current != old or not temp.is_file() or sha256(temp.read_bytes()).hexdigest() != expected:
            raise Problem(503, "无法核实未完成的保存，文件已保留")
        os.replace(temp, target)
        flush_directory(target.parent)
        if sha256(target.read_bytes()).hexdigest() != expected:
            raise Problem(503, "保存结果校验失败")


class Store:
    def __init__(self, root):
        self.root = root
        self.lock = Lock()
        self.uri = (root / "p1.sqlite3").as_uri() + "?mode=rw"
        with closing(sqlite3.connect(self.uri, uri=True)) as db:
            self.library, = db.execute("SELECT id FROM library").fetchone()

    @contextmanager
    def session(self):
        # Reads share the publication barrier so a failed or still pending
        # operation cannot expose new Markdown with an old revision number.
        with self.lock, closing(sqlite3.connect(self.uri, uri=True)) as db:
            db.row_factory = sqlite3.Row
            for row in db.execute("SELECT * FROM operations WHERE pending IS NOT NULL").fetchall():
                self.finish(db, row)
            yield db

    def finish(self, db, row):
        try:
            plan = json.loads(row["pending"])
            note = row["note"]
            base = db.execute("SELECT revision,digest FROM notes WHERE id=?", (note,)).fetchone()
            if (not NOTE.fullmatch(note) or base is None or base["revision"] + 1 != row["revision"]
                    or plan["old"] != base["digest"] or not re.fullmatch("[a-f0-9]{64}", plan["new"])
                    or not isinstance(plan["images"], dict)
                    or not all(IMAGE.fullmatch(name) for name in plan["images"])):
                raise Problem(503, "未完成的保存记录与原文不符")
        except (KeyError, ValueError, TypeError) as exc:
            raise Problem(503, "未完成的保存记录无效") from exc
        for name, tmp in plan["images"].items():
            publish(checked(self.root / "assets") / name, tmp, name.split(".")[0])
        publish(self.root / (row["note"] + ".md"), plan["stage"], plan["new"], plan["old"])
        with db:
            db.execute("UPDATE notes SET revision=?,digest=? WHERE id=?",
                       (row["revision"], plan["new"], row["note"]))
            if "binding" in plan:
                # In the reference experiment, the file and its sidecar must
                # become readable at the same revision, including after restart.
                db.execute("INSERT OR REPLACE INTO bindings VALUES (?,?,?)",
                           (row["note"], row["revision"], json.dumps(plan["binding"])))
            db.execute("UPDATE operations SET pending=NULL WHERE request=?", (row["request"],))

    def notes(self):
        with self.session() as db:
            rows = db.execute("SELECT id,title,revision FROM notes ORDER BY rowid")
            return dict(library=self.library, notes=[dict(row) for row in rows])

    def read(self, note):
        with self.session() as db:
            return self.read_locked(db, note)

    def read_locked(self, db, note):
        row = db.execute("SELECT revision,digest FROM notes WHERE id=?", (note,)).fetchone()
        if not row or not NOTE.fullmatch(note):
            raise Problem(404, "样例不存在")
        body = checked(self.root / (note + ".md")).read_bytes()
        if sha256(body).hexdigest() != row["digest"]:
            raise Problem(409, "原文件已被外部修改")
        return dict(id=note, library=self.library, revision=row["revision"], text=body.decode())

    def image(self, name):
        if not IMAGE.fullmatch(name):
            raise Problem(404, "图片不存在")
        with self.session():
            path = checked(checked(self.root / "assets") / name)
            if not path.is_file():
                raise Problem(404, "图片不存在")
            body = path.read_bytes()
            if sha256(body).hexdigest() != name.split(".")[0]:
                raise Problem(409, "图片校验失败")
            return body

    def receipt(self, row):
        if row is None:
            raise Problem(404, "未查到保存凭据")
        return dict(id=row["note"], requestId=row["request"], library=self.library, revision=row["revision"])

    def operation(self, request):
        with self.session() as db:
            return self.receipt(db.execute("SELECT * FROM operations WHERE request=?", (request,)).fetchone())

    def save(self, note, payload):
        if not isinstance(payload, dict):
            raise Problem(400, "请求格式无效")
        request = payload.get("requestId")
        base = payload.get("base")
        text = payload.get("text")
        items = payload.get("assets", [])
        if (not isinstance(request, str) or not REQUEST.fullmatch(request) or type(base) is not int
                or not isinstance(text, str) or not isinstance(items, list)):
            raise Problem(400, "保存参数无效")
        if payload.get("library") != self.library:
            raise Problem(409, "试写库已切换，不能覆盖")
        images = decode_assets(items)
        body = text.encode()
        digest = sha256(body).hexdigest()
        fingerprint = sha256(json.dumps([note, base, digest, sorted(images)]).encode()).hexdigest()
        with self.session() as db:
            query = "SELECT * FROM operations WHERE request=?"
            previous = db.execute(query, (request,)).fetchone()
            if previous:
                if previous["fingerprint"] != fingerprint:
                    raise Problem(409, "同一操作不能用于不同的保存内容")
                return self.receipt(previous)
            row = db.execute("SELECT revision,digest FROM notes WHERE id=?", (note,)).fetchone()
            if row is None:
                raise Problem(404, "样例不存在")
            if base != row["revision"]:
                raise Problem(409, "服务器已有较新版本")
            current = checked(self.root / (note + ".md")).read_bytes()
            if sha256(current).hexdigest() != row["digest"]:
                raise Problem(409, "原文件已被外部修改")
            # Cutting a pending image between notes copies its link, not its bytes.
            for name in {m[1] for m in ATTACHED.finditer(text)} - images.keys():
                image = checked(checked(self.root / "assets") / name)
                if not image.is_file() or sha256(image.read_bytes()).hexdigest() != name.split(".")[0]:
                    raise Problem(422, "图片尚未保存或已损坏，请先保存来源笔记或重新插入图片")
            return self.publish_locked(db, note, request, fingerprint, base, row["digest"], body, images)

    def publish_locked(self, db, note, request, fingerprint, base, old, body, images, binding=None):
        plan = dict(old=old, new=sha256(body).hexdigest(), stage=stage(self.root, body),
                    images={name: stage(checked(self.root / "assets"), data) for name, data in images.items()})
        if binding is not None:
            plan["binding"] = binding
        # This first commit is the point of no cancellation. Keep staged
        # files on an uncertain SQLite error and consult a fresh session.
        with db:
            db.execute("INSERT INTO operations VALUES (?,?,?,?,?)",
                       (request, fingerprint, note, base + 1, json.dumps(plan)))
        accepted = db.execute("SELECT * FROM operations WHERE request=?", (request,)).fetchone()
        self.finish(db, accepted)
        return self.receipt(accepted)
