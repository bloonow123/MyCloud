"""Storage tests use disposable libraries. No server, browser or real notes required."""
from base64 import b64encode
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from hashlib import sha256
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from uuid import uuid4

from backend import database
from backend.storage import Problem, initialize, workspace


IMAGE = b"GIF89a" + bytes(32)
NAME = sha256(IMAGE).hexdigest() + ".gif"
ASSET = dict(name=NAME, data=b64encode(IMAGE).decode())
SAVED = f"修改稿\n\n![图](assets/{NAME})\n"


def request(store, **edits):
    return dict(library=store.library, requestId=str(uuid4()), base=1, text="修改稿\n") | edits


def interrupt():
    _, folder, phase, key = sys.argv
    replace = os.replace

    def interrupted_replace(src, dst):
        if dst.suffix == ".md" and phase == "before":
            os._exit(42)
        replace(src, dst)
        if dst.suffix == ".md":
            os._exit(42)

    with workspace(Path(folder)) as store, patch("backend.storage.os.replace", interrupted_replace):
        store.save("example", request(store, requestId=key, assets=[ASSET], text=SAVED))


class StorageTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / "library"
        self.db = self.root / database.DATABASE
        self.file = self.root / "notes/example.md"
        self.image = self.root / "notes/assets" / NAME

    def init(self):
        initialize(self.root, "reader", "hashed", {"example": ("示例", "原稿\n")})

    def test_no_automatic_initialization_or_overwriting(self):
        with self.assertRaises(Problem), workspace(self.root):
            self.fail()
        self.assertFalse(self.root.exists())
        self.root.mkdir()
        existing = self.root / "personal.md"
        existing.write_bytes(b"unchanged")
        with self.assertRaises(Problem):
            self.init()
        self.assertEqual(list(self.root.iterdir()), [existing])
        self.assertEqual(existing.read_bytes(), b"unchanged")
        with self.assertRaises(Problem):
            initialize(Path(__file__).parent / "reserved", "reader", "hash", {})

    def test_lock_and_lifetime(self):
        self.init()
        with workspace(self.root) as store:
            with self.assertRaises(Problem), workspace(self.root):
                self.fail()
            with self.assertRaises(Problem):
                self.init()
        with self.assertRaises(Problem):
            store.read("example")
        with workspace(self.root) as restarted:
            self.assertEqual(restarted.library, store.library)

    def test_newer_or_foreign_database_rejected_without_writing(self):
        self.init()
        for pragma in (f"user_version={database.VERSION+1}", "user_version=0", "application_id=42"):
            with closing(sqlite3.connect(self.db)) as db:
                db.execute(f"PRAGMA user_version={database.VERSION}")
                db.execute(f"PRAGMA {pragma}")
            before = self.db.read_bytes()
            with self.assertRaises(Problem), workspace(self.root):
                self.fail()
            self.assertEqual(before, self.db.read_bytes())
            self.assertFalse(self.root.with_suffix(".backups").exists())
        self.db.write_bytes(b"corrupt")
        with self.assertRaises(Problem), workspace(self.root):
            self.fail()
        self.assertEqual(self.db.read_bytes(), b"corrupt")

    def legacy(self, version=1):
        with patch.object(database, "VERSION", version):
            initialize(self.root, "reader", "hashed", {"example": ("示例", "修改稿\n")})
        key = str(uuid4())
        with closing(sqlite3.connect(self.db)) as db, db:
            library = db.execute("SELECT id FROM library").fetchone()[0]
            db.execute("UPDATE notes SET revision=2")
            db.execute("INSERT INTO operations VALUES (?,?,?,2,NULL)", (key, "legacy", "example"))
        return dict(library=library, id="example", requestId=key, revision=2)

    def test_upgrade_with_verified_snapshot_and_no_repeat(self):
        receipt = self.legacy()
        with workspace(self.root) as store:
            self.assertEqual(store.operation(receipt["requestId"]), receipt)
            self.assertEqual(store.notes()["notes"][0]["revision"], 2)
            self.assertEqual(store.read("example")["text"], "修改稿\n")
        folder = self.root.with_suffix(".backups")
        backup, = folder.glob("*.sqlite3")
        with closing(sqlite3.connect(backup)) as db:
            self.assertEqual(database.inspect(db), (1, (store.library, "reader", "hashed")))
        with workspace(self.root):
            pass
        self.assertEqual(list(folder.iterdir()), [backup])

    def test_v2_upgrade_preserves_existing_order_and_receipts(self):
        receipt = self.legacy(2)
        with workspace(self.root) as store:
            self.assertEqual(store.operation(receipt["requestId"]), receipt)
            self.assertEqual(store.notes()["treeVersion"], 1)
            self.assertEqual(store.notes()["notes"], [
                dict(id="example", title="示例", parent=None, position=1, revision=2)
            ])
            store.change_tree(dict(library=store.library, requestId=str(uuid4()), base=1,
                                   action="create", title="子页", parent="example"))
        backup, = self.root.with_suffix(".backups").glob("before-v2-*.sqlite3")
        with closing(sqlite3.connect(backup)) as db:
            self.assertEqual(database.inspect(db)[0], 2)
            self.assertEqual(db.execute("SELECT request FROM operations").fetchone()[0], receipt["requestId"])

    def test_failed_migration_rolls_back_ddl_and_version(self):
        self.legacy()
        with closing(sqlite3.connect(self.db)) as db:
            # Force the final CREATE INDEX to fail after ALTER TABLE.
            db.execute("CREATE INDEX unfinished ON operations(note)")
        with self.assertRaises(Problem), workspace(self.root):
            self.fail()
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(database.inspect(db)[0], 1)
            self.assertNotIn("position", [r[1] for r in db.execute("PRAGMA table_info(notes)")])
        self.assertEqual(self.file.read_bytes(), "修改稿\n".encode())

    def test_upgrade_never_runs_without_verified_backup(self):
        self.legacy()
        self.root.with_suffix(".backups").write_bytes(b"unrelated")
        before = self.db.read_bytes()
        with self.assertRaises(Problem), workspace(self.root):
            self.fail()
        self.assertEqual(self.db.read_bytes(), before)

    def crash(self, phase):
        self.init()
        key = str(uuid4())
        code = "from backend.tests.test_storage import interrupt; interrupt()"
        child = subprocess.run([sys.executable, "-B", "-c", code, str(self.root), phase, key],
                               cwd=Path(__file__).resolve().parents[2], timeout=15)
        self.assertEqual(child.returncode, 42)
        self.assertEqual(self.file.read_bytes(), ("原稿\n" if phase == "before" else SAVED).encode())
        return key

    def recover(self, phase):
        key = self.crash(phase)
        with workspace(self.root) as store:
            receipt = store.operation(key)
            self.assertEqual(receipt["revision"], 2)
            self.assertEqual(store.image(NAME), IMAGE)
            self.assertEqual(store.read("example")["text"], SAVED)
            again = request(store, requestId=key, assets=[ASSET], text=SAVED)
            self.assertEqual(receipt, store.save("example", again))
            with self.assertRaises(Problem):
                store.save("example", again | {"text": "复用请求"})
        self.assertEqual(self.file.read_bytes(), SAVED.encode())

    def test_interrupt_before_markdown_replace(self):
        self.recover("before")

    def test_interrupt_after_markdown_replace(self):
        self.recover("after")

    def test_recovery_cannot_acknowledge_before_directory_sync(self):
        key = self.crash("after")
        with patch("backend.storage.sync_dir", side_effect=OSError), self.assertRaises(Problem), workspace(self.root):
            self.fail()
        with workspace(self.root) as store:
            self.assertEqual(store.operation(key)["revision"], 2)

    def test_interrupted_save_preserves_third_content(self):
        self.crash("before")
        self.file.write_bytes(b"third")
        with self.assertRaises(Problem), workspace(self.root):
            self.fail()
        self.assertEqual(self.file.read_bytes(), b"third")
        pending, = self.file.parent.glob(".*-example.md")
        self.assertEqual(pending.read_bytes(), SAVED.encode())

    def test_old_tab_and_lost_receipt(self):
        self.init()
        with workspace(self.root) as store:
            first = request(store)
            old = store.save("example", first)
            store.save("example", request(store, base=2, text="另一个标签"))
            self.assertEqual(store.save("example", first), old)
            for body in (request(store), request(store, base=3, library=str(uuid4()))):
                with self.assertRaises(Problem) as problem:
                    store.save("example", body)
                self.assertEqual(problem.exception.status, 409)
            self.assertEqual(store.read("example")["text"], "另一个标签")

    def test_ordinary_read_does_not_queue_behind_save_preparation(self):
        self.init()
        with workspace(self.root) as store, ThreadPoolExecutor() as pool:
            with store.lock:
                read = pool.submit(store.read, "example")
                self.assertEqual(read.result(timeout=2)["text"], "原稿\n")

    def test_concurrent_saves_cannot_both_win(self):
        self.init()
        with workspace(self.root) as store:
            def save(text):
                try:
                    store.save("example", request(store, text=text))
                    return text
                except Problem as exc:
                    self.assertEqual(exc.status, 409)
                    return None
            with ThreadPoolExecutor(max_workers=2) as pool:
                winner, = filter(None, pool.map(save, ("甲", "乙")))
            self.assertEqual(store.read("example")["text"], winner)

    def test_unregistered_image_is_not_readable(self):
        self.init()
        self.image.write_bytes(IMAGE)
        with workspace(self.root) as store:
            with self.assertRaises(Problem):
                store.image(NAME)

    def test_missing_or_replaced_workspace_cannot_be_written(self):
        self.init()
        with workspace(self.root) as store:
            with closing(sqlite3.connect(self.db)) as db, db:
                db.execute("UPDATE library SET id=?", (str(uuid4()),))
            with self.assertRaises(Problem):
                store.save("example", request(store))
            self.assertEqual(self.file.read_bytes(), "原稿\n".encode())
        self.image.parent.rmdir()
        with self.assertRaises(Problem), workspace(self.root):
            self.fail()

    def test_publication_rejects_missing_or_invalid_attachment(self):
        self.init()
        with workspace(self.root) as store:
            with self.assertRaises(Problem):
                store.save("example", request(store, text=SAVED))
            with self.assertRaises(Problem):
                store.save("example", request(store, text=SAVED, assets=[ASSET | {"name": "../"+NAME}]))
            store.save("example", request(store, text=SAVED, assets=[ASSET]))
            self.assertEqual(store.image(NAME), IMAGE)
            self.image.write_bytes(b"changed")
            with self.assertRaises(Problem):
                store.image(NAME)

    def test_outside_files_are_not_sources_or_targets(self):
        self.init()
        outside = self.root.parent / "outside.md"
        outside.write_bytes(self.file.read_bytes())
        self.file.unlink()
        os.link(outside, self.file)
        with workspace(self.root) as store:
            for name in ["../outside", r"..\outside", "/outside", "con", "example"]:
                with self.assertRaises(Problem):
                    store.read(name)
                with self.assertRaises(Problem):
                    store.save(name, request(store))
            self.assertEqual(outside.read_bytes(), "原稿\n".encode())

    def test_linked_assets_directory_is_rejected(self):
        self.init()
        assets = self.image.parent
        assets.rmdir()
        outside = self.root.parent / "unrelated"
        outside.mkdir()
        if os.name == "nt":
            import _winapi
            _winapi.CreateJunction(str(outside), str(assets))
        else:
            assets.symlink_to(outside, target_is_directory=True)
        with self.assertRaises(Problem), workspace(self.root):
            self.fail()
        self.assertEqual(list(outside.iterdir()), [])
