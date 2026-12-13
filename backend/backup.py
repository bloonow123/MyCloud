"""Offline whole-library snapshots. Publish only a checked, independent directory."""
from contextlib import contextmanager
from datetime import datetime, timedelta, timezone
from hashlib import file_digest
import json
import os
from pathlib import Path
import re
from shutil import copyfileobj
from tempfile import TemporaryDirectory
from uuid import uuid4

from . import anchors, blocks, database, references, storage, tree
from .database import DATABASE, Problem, checked, connect, sync_dir


MANIFEST = "manifest.json"
FORMAT = 1


@contextmanager
def _destination(source, destination):
    target = storage._root(destination)
    if target.is_relative_to(source) or source.is_relative_to(target) or target.exists():
        raise Problem(409, "请指定与来源互不嵌套、尚不存在的新目录")
    for parent in target.parents:
        if (parent / ".writer").exists() or (parent / DATABASE).exists():
            raise Problem(409, "不能写入其他工作区或快照内部")
    for parent in reversed(target.parents):
        if not parent.exists():
            parent.mkdir(mode=0o700)
            sync_dir(parent.parent)
    # A crash can leave a private staging directory, never a half-published target.
    with TemporaryDirectory(prefix=".mycloud-", dir=target.parent) as folder:
        stage = Path(folder) / "data"
        stage.mkdir(mode=0o700)
        (stage / "notes/assets").mkdir(parents=True, mode=0o700)
        yield stage
        for directory in (stage / "notes/assets", stage / "notes", stage, stage.parent):
            sync_dir(directory)
        if target.exists():
            raise Problem(409, "目标目录已被占用")
        stage.rename(target)
        sync_dir(target.parent)


def _inspect(db):
    version, identity = database.inspect(db, full=True)
    if version != database.VERSION:
        raise Problem(409, "请用与工作区版本匹配的程序备份或还原")
    if db.execute("SELECT 1 FROM operations WHERE pending IS NOT NULL LIMIT 1").fetchone():
        raise Problem(409, "存在未完成的写入，请先正常启动原工作区核对，再停服备份")
    return identity


def _digest(path):
    with checked(path).open("rb") as stream:
        return file_digest(stream, "sha256").hexdigest()


def _files(root, db, identity, *, copy_to=None):
    """Only the database can name a file. Never traverse paths supplied by a manifest."""
    store = storage.Store(root, identity)
    store._check_paths()
    files = {}
    for (name,) in db.execute("SELECT name FROM assets"):
        if not isinstance(name, str) or not storage.IMAGE.fullmatch(name):
            raise Problem(503, "图片名称无效")
        key = "notes/assets/" + name
        data = checked(root / key).read_bytes()
        storage._verify_image(name, data)
        files[key] = name.split(".")[0]
        if copy_to:
            storage._write(copy_to / key, data)

    # Trash, unreferenced images and unresolved anchors are still personal data.
    for note, digest in db.execute("SELECT id,digest FROM notes"):
        key = "notes/" + tree.note_id(note) + ".md"
        body = store._verified_body(note, digest)
        text = body.decode()
        if any("notes/assets/" + name not in files for name in references.image_names(text)):
            raise Problem(503, "正文引用了未登记的图片")
        bindings = db.execute("SELECT * FROM anchors WHERE note=? AND state='ok'", (note,)).fetchall()
        if bindings:
            structure = blocks.Structure(anchors._lf(text))
            for binding in bindings:
                anchors.check_range(structure, binding)
        files[key] = digest
        if copy_to:
            storage._write(copy_to / key, body)
    # A database-only rollback can leave newer notes on disk. Never report
    # success while silently omitting them. Unaccepted publication stages are
    # different: no pending intent exists, so they cannot be committed content.
    for folder in (root / "notes", root / "notes/assets"):
        for entry in folder.iterdir():
            if entry == root / "notes/assets" or entry.relative_to(root).as_posix() in files:
                continue
            if copy_to and re.match(r"^\.[a-f0-9]{32}-", entry.name):
                checked(entry)
                continue
            raise Problem(409, "笔记目录包含未登记的文件，请核对数据库与文件是否同批")
    return files


def _manifest(library, created, checksum, files):
    return dict(format=FORMAT, version=database.VERSION, library=library,
                createdAt=created, files={DATABASE: checksum, **files})


def backup(workspace, snapshot):
    root = storage._root(workspace)
    # Unlike serve, maintenance never upgrades a library or settles pending writes.
    with storage._writer(root), connect(root / DATABASE) as db:
        identity = _inspect(db)
        with _destination(root, snapshot) as stage:
            with connect(stage / DATABASE, create=True) as saved:
                db.backup(saved)
                if database.inspect(saved) != (database.VERSION, identity):
                    raise Problem(503, "备份数据库身份不一致")
            files = _files(root, db, identity, copy_to=stage)
            created = datetime.now(timezone(timedelta(hours=8))).isoformat(" ", timespec="milliseconds")[:-6]
            manifest = _manifest(identity[0], created, _digest(stage / DATABASE), files)
            storage._write(stage / MANIFEST, json.dumps(manifest, indent=2, sort_keys=True).encode())
            verify(stage)
    return manifest


def verify(snapshot):
    root = storage._root(snapshot)
    if {p.name for p in root.iterdir()} != {DATABASE, MANIFEST, "notes"}:
        raise Problem(409, "快照目录不完整或包含额外文件")
    try:
        manifest = json.loads(checked(root / MANIFEST).read_bytes())
        created = manifest["createdAt"]
        datetime.strptime(created, "%Y-%m-%d %H:%M:%S.%f")
        checksum = manifest["files"][DATABASE]
    except (ValueError, KeyError, TypeError, RecursionError) as exc:
        raise Problem(409, "快照清单无效") from exc
    if _digest(root / DATABASE) != checksum:
        raise Problem(409, "快照批次或数据库摘要不匹配")
    with connect(root / DATABASE, immutable=True) as db:
        identity = _inspect(db)
        files = _files(root, db, identity)
    expected = _manifest(identity[0], created, checksum, files)
    if manifest != expected:
        raise Problem(409, "快照批次或摘要不匹配")
    return expected


def restore(snapshot, workspace):
    root = storage._root(snapshot)
    manifest = verify(root)
    with _destination(root, workspace) as stage:
        for name, digest in manifest["files"].items():
            target = stage / name
            with checked(root / name).open("rb") as src, target.open("xb") as dst:
                copyfileobj(src, dst)
                dst.flush()
                os.fsync(dst.fileno())
            if _digest(target) != digest:
                raise Problem(409, "还原时文件发生变化或复制不完整")

        # Request receipts and heartbeat cursors belong to the old generation.
        # Keep revisions, bindings, visit summaries and the account untouched.
        generation = str(uuid4())
        with connect(stage / DATABASE) as db, db:
            db.execute("UPDATE library SET id=? WHERE singleton=1", (generation,))
            db.execute("DELETE FROM operations")
            db.execute("DELETE FROM visit_sources")
        (stage / ".writer").touch(mode=0o600, exist_ok=False)
        with storage.workspace(stage) as store:
            if store.library != generation:
                raise Problem(503, "还原后的工作区代次不匹配")
            if store.rebuild_search()["partial"]:
                raise Problem(503, "还原后的正文索引不完整")
    return manifest
