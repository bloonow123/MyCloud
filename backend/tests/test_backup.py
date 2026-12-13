"""Exercise maintenance on disposable libraries, never a running personal workspace."""
from hashlib import sha256
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from uuid import uuid4

from backend import database, points, storage, visits
from backend.backup import MANIFEST, backup, restore, verify
from backend.database import DATABASE, Problem
from backend.storage import initialize, workspace


IMAGE = b"GIF89a" + bytes(32)
NAME = sha256(IMAGE).hexdigest() + ".gif"
TEXT = f"# 握手\r\n\r\n数字证书\r\n![图](assets/{NAME})"


class BackupTests(unittest.TestCase):
    def setUp(self):
        self.base = Path(self.enterContext(TemporaryDirectory()))
        self.source = self.base / "原库"
        self.snapshot = self.base / "快照"
        self.target = self.base / "还原"
        initialize(self.source, "reader", "hashed", {
            "a": ("讲解", TEXT), "b": ("引用", "[原文](a.md)"), "c": ("草稿", "不再展示"),
        }, {NAME: IMAGE})

    def test_restore_preserves_personal_data_and_rebuilds_only_derived_state(self):
        with workspace(self.source) as store:
            binding = dict(note="a", anchor="a" * 32, kind="section", start=0, end=4, revision=1)
            point = dict(library=store.library, action="put", base=1, id=str(uuid4()), requestId=str(uuid4()),
                         name="证书", question="", aliases=[], lit=True, bindings=[binding], references=[])
            points.submit(store, point)
            points.submit(store, point | dict(base=2, requestId=str(uuid4()), id=str(uuid4()), name="握手",
                                              bindings=[], lit=False, references=[dict(target=point["id"], context="核验")]))
            for kind, key in (("page", "a"), ("point", point["id"])):
                visits.record(store, dict(library=store.library, kind=kind, id=key, elapsedMs=1500,
                                          source=str(uuid4()), sequence=1))
            impact = store.deletion_preview("c")
            store.change_tree(dict(library=store.library, requestId=str(uuid4()), base=1, action="delete",
                                   id="c", parent=None, revision=1, token=impact["token"]))
            before = store.notes(), store.trash(), points.snapshot(store), visits.recent(store)

        original = (self.source / DATABASE).read_bytes()
        manifest = backup(self.source, self.snapshot)
        self.assertEqual((self.source / DATABASE).read_bytes(), original)
        self.assertNotIn("hashed", (self.snapshot / MANIFEST).read_text(encoding="utf-8"))
        self.assertFalse((self.snapshot / ".writer").exists())
        with self.assertRaises(Problem), workspace(self.snapshot):
            self.fail("A backup is not a writable workspace")
        self.assertEqual(restore(self.snapshot, self.target), manifest)
        self.assertEqual(verify(self.snapshot), manifest)
        with workspace(self.target) as restored:
            self.assertNotEqual(restored.library, store.library)
            self.assertEqual(restored.password_hash, store.password_hash)
            after = restored.notes(), restored.trash(), points.snapshot(restored), visits.recent(restored)
            self.assertEqual(after, tuple(item | dict(library=restored.library) for item in before))
            self.assertEqual(restored.read("a")["text"], TEXT)
            self.assertEqual(restored.read("b")["text"], "[原文](a.md)")
            self.assertEqual(restored.image(NAME), IMAGE)
            self.assertEqual(restored.search("数字证书")["results"][0]["id"], "a")
            self.assertFalse(restored.search("不再展示")["results"])
            self.assertEqual((self.target / "notes/c.md").read_bytes(), "不再展示".encode())
            with self.assertRaises(Problem):
                points.submit(restored, point)

    def test_rollback_to_pre_switch_snapshot_creates_another_generation(self):
        backup(self.source, self.snapshot)
        with workspace(self.source) as store:
            store.save("a", dict(library=store.library, base=1, requestId=str(uuid4()), text="切换前的新稿"))
        latest = self.base / "切换前"
        backup(self.source, latest)
        restore(self.snapshot, self.target)
        with workspace(self.target) as first:
            self.assertEqual(first.read("a")["text"], TEXT)
            self.assertEqual(first.image(NAME), IMAGE)
        rollback = self.base / "回退"
        restore(latest, rollback)
        with workspace(rollback) as current:
            self.assertEqual(current.read("a")["text"], "切换前的新稿")
            self.assertEqual(current.image(NAME), IMAGE)  # Registered, no longer referenced.
            self.assertEqual(len({store.library, first.library, current.library}), 3)
        with workspace(self.source) as untouched:
            self.assertEqual(untouched.library, store.library)
            self.assertEqual(untouched.read("a")["text"], "切换前的新稿")

    def test_running_and_unresolved_writes_block_backup_until_regular_recovery(self):
        with workspace(self.source) as store:
            with self.assertRaises(Problem):
                backup(self.source, self.snapshot)
            change = dict(library=store.library, base=1, requestId=str(uuid4()), text="待发布")
            with patch.object(store, "_finish", side_effect=OSError), self.assertRaises(OSError):
                store.save("b", change)
        with self.assertRaisesRegex(Problem, "未完成"):
            backup(self.source, self.snapshot)
        self.assertFalse(self.snapshot.exists())
        self.assertEqual((self.source / "notes/b.md").read_bytes(), "[原文](a.md)".encode())
        with workspace(self.source) as store:
            self.assertEqual(store.operation(change["requestId"])["revision"], 2)
        backup(self.source, self.snapshot)
        self.assertEqual((self.snapshot / "notes/b.md").read_bytes(), "待发布".encode())

    def test_failed_copy_or_index_never_publishes_or_overwrites(self):
        good = self.base / "previous"
        manifest = backup(self.source, good)
        with patch("backend.storage._write", side_effect=OSError), self.assertRaises(OSError):
            backup(self.source, self.snapshot)
        self.assertFalse(self.snapshot.exists())
        with patch("backend.backup.copyfileobj", side_effect=OSError), self.assertRaises(OSError):
            restore(good, self.target)
        with patch.object(storage.Store, "rebuild_search", return_value={"partial": True}), self.assertRaises(Problem):
            restore(good, self.target)
        self.assertFalse(self.target.exists())
        self.assertEqual(verify(good), manifest)
        self.assertEqual(set(self.base.iterdir()), {good, self.source})

    def test_mixed_batches_with_identical_markdown_are_rejected(self):
        backup(self.source, self.snapshot)
        with workspace(self.source) as store:
            store.change_tree(dict(library=store.library, base=1, requestId=str(uuid4()),
                                   action="rename", id="b", title="新标题"))
        newer = self.base / "another"
        backup(self.source, newer)
        (self.snapshot / DATABASE).write_bytes((newer / DATABASE).read_bytes())
        with self.assertRaisesRegex(Problem, "批次"):
            restore(self.snapshot, self.target)
        self.assertFalse(self.target.exists())

    def test_source_with_newer_files_is_not_confused_with_unaccepted_staging(self):
        extra = self.source / "notes/new.md"
        extra.write_bytes(b"not registered")
        with self.assertRaisesRegex(Problem, "未登记"):
            backup(self.source, self.snapshot)
        self.assertEqual(extra.read_bytes(), b"not registered")
        self.assertFalse(self.snapshot.exists())
        staged = extra.rename(extra.with_name(f".{uuid4().hex}-new.md"))
        backup(self.source, self.snapshot)
        self.assertTrue(staged.exists())
        self.assertFalse((self.snapshot / "notes" / staged.name).exists())

    def test_wrong_schema_and_partial_snapshot_do_not_trigger_upgrade_or_recovery(self):
        with patch.object(database, "VERSION", 7):
            initialize(self.target, "reader", "hashed", {"a": ("讲解", "旧版")})
        before = (self.target / DATABASE).read_bytes()
        with self.assertRaises(Problem):
            backup(self.target, self.snapshot)
        self.assertEqual((self.target / DATABASE).read_bytes(), before)
        self.assertFalse(self.target.with_suffix(".backups").exists())
        backup(self.source, self.snapshot)
        (self.snapshot / (DATABASE + "-journal")).touch()
        with self.assertRaises(Problem):
            verify(self.snapshot)

    def test_incomplete_tampered_and_unlisted_files(self):
        for index, key in enumerate(("notes/a.md", "notes/assets/" + NAME, MANIFEST, "notes/extra.md")):
            with self.subTest(key=key):
                directory = self.base / str(index)
                backup(self.source, directory)
                if key.startswith("notes/assets"):
                    (directory / key).unlink()
                else:
                    (directory / key).write_bytes(b"corrupted")
                with self.assertRaises((Problem, FileNotFoundError)):
                    restore(directory, self.target)
                self.assertFalse(self.target.exists())

    def test_nested_paths_existing_targets_and_hard_links_rejected(self):
        backup(self.source, self.snapshot)
        for dest in (self.source, self.snapshot, self.source / "notes/new", self.snapshot / "new"):
            with self.assertRaises(Problem):
                backup(self.source, dest)
            with self.assertRaises(Problem):
                restore(self.snapshot, dest)
        outside = self.base / "outside"
        outside.write_bytes(TEXT.encode())
        note = self.snapshot / "notes/a.md"
        note.unlink()
        note.hardlink_to(outside)
        with self.assertRaises(Problem):
            restore(self.snapshot, self.target)
        self.assertEqual(outside.read_bytes(), TEXT.encode())

    def test_manifest_is_not_authority_for_paths_and_bad_bindings_cannot_be_backed_up(self):
        manifest = backup(self.source, self.snapshot)
        manifest["files"]["../outside"] = "0" * 64
        (self.snapshot / MANIFEST).write_text(json.dumps(manifest), encoding="utf-8")
        with self.assertRaises(Problem):
            restore(self.snapshot, self.target)
        self.assertFalse((self.base / "outside").exists())
        with database.connect(self.source / DATABASE) as db, db:
            db.execute("INSERT INTO anchors VALUES (?,'a','range',80,81,1,'ok')", ("a" * 32,))
        with self.assertRaisesRegex(Problem, "锚点"):
            backup(self.source, self.target)
        self.assertFalse(self.target.exists())
