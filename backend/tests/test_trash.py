"""Soft deletion never moves files. Test only isolated, generated workspaces."""
from hashlib import sha256
import json
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from uuid import uuid4

from backend import anchors, database, references, storage, visits
from backend.database import DATABASE, Problem
from backend.storage import initialize, workspace


IMAGE = b"GIF89a" + bytes(32)
NAME = sha256(IMAGE).hexdigest() + ".gif"
SOURCE = f"示例正文\n[入口](b.md)\n![插图](assets/{NAME})"
KEY = "e" * 32
LINKS = f'[原文](a.md)\n[片段](a.md#mc-{KEY} "mc:embed")'


class TrashTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(TemporaryDirectory())) / "library"
        initialize(self.root, "reader", "hashed", {"a": ("甲", SOURCE), "b": ("乙", LINKS)}, {NAME: IMAGE})
        self.store = self.enterContext(workspace(self.root))

    def request(self, action, **fields):
        return dict(library=self.store.library, base=self.store.notes()["treeVersion"],
                    requestId=str(uuid4()), action=action, **fields)

    def create(self, title, parent):
        return self.store.change_tree(self.request("create", title=title, parent=parent))["id"]

    def removal(self, note="a", parent=None):
        impact = self.store.deletion_preview(note)
        return self.request("delete", id=note, parent=parent, revision=impact["revision"], token=impact["token"])

    def draft(self, text, base=1):
        return dict(library=self.store.library, base=base, requestId=str(uuid4()), text=text)

    def test_recycle_reuses_title_but_not_identity_and_keeps_files_anchors_and_visits(self):
        store = self.store
        anchors.bind(store, "a", dict(library=store.library, base=1, anchor=KEY, kind="range", start=0, end=1))
        visit = dict(library=store.library, id="a", elapsedMs=1000, sequence=1, source=str(uuid4()))
        visits.record(store, visit)
        self.assertEqual(store.search("示例正文")["results"][0]["id"], "a")
        removal = self.removal()
        receipt = store.change_tree(removal)
        self.assertEqual(store.change_tree(removal), receipt)
        self.assertEqual(store.operation(removal["requestId"]), receipt)
        self.assertEqual(store.notes()["treeVersion"], 2)
        self.assertEqual([n["id"] for n in store.notes()["notes"]], ["b"])
        item, = store.trash()["notes"]
        self.assertRegex(item.pop("deletedAt"), r"^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d{3}$")
        self.assertEqual(item, dict(id="a", title="甲", revision=1, parent=None))
        self.assertEqual((self.root / "notes/a.md").read_bytes(), SOURCE.encode())
        self.assertEqual(store.image(NAME), IMAGE)
        self.assertEqual(store.read("b")["text"], LINKS)
        self.assertEqual(store.search("示例正文")["results"], [])
        store.rebuild_search()
        self.assertEqual(store.search("示例正文")["results"], [])
        self.assertEqual(visits.recent(store)["results"], [])
        self.assertEqual(store.deletion_preview("b")["backlinks"], [])
        with self.assertRaises(Problem):
            visits.record(store, visit | {"sequence": 2})
        with self.assertRaises(Problem) as error:
            store.read("a")
        self.assertEqual(error.exception.status, 404)
        other = self.create("甲", None)
        self.assertNotEqual(other, "a")
        self.assertEqual(references.preview(store, "a", KEY)["state"], "missing")
        with self.assertRaises(Problem):
            store.change_tree(self.request("restore", id="a", parent=None, title="甲"))
        restore = self.request("restore", id="a", parent=None, title="修复")
        restored = store.change_tree(restore)
        self.assertEqual(store.change_tree(restore), restored)
        self.assertEqual(store.change_tree(removal), receipt)
        self.assertEqual(store.trash()["notes"], [])
        self.assertEqual(store.read("a")["text"], SOURCE)
        self.assertEqual(store.search("示例正文")["results"][0]["revision"], 2)
        self.assertEqual(visits.recent(store)["results"][0]["title"], "修复")
        self.assertEqual(references.preview(store, "a", KEY)["state"], "ok")
        with store._session() as db:
            self.assertEqual(database.inspect(db)[0], database.VERSION)

    def test_explicit_placement_preserves_subtrees_and_restores_only_the_removed_page(self):
        store = self.store
        first = self.create("甲", "a")
        second = self.create("乙", "a")
        nested = self.create("孙", first)
        existing = self.create("已有", "b")
        before = store.notes()
        self.assertEqual(store.deletion_preview("a")["children"],
                         [dict(id=first, title="甲"), dict(id=second, title="乙")])
        for parent in ("a", first, nested, None, "absent"):
            with self.subTest(parent=parent), self.assertRaises(Problem):
                store.change_tree(self.removal(parent=parent))
            self.assertEqual(store.notes(), before)
        store.change_tree(self.removal(parent="b"))
        store.change_tree(self.request("restore", id="a", parent=None, title="甲"))
        tree = store.notes()["notes"]
        self.assertEqual([n["id"] for n in tree if n["parent"] == "b"], [existing, first, second])
        self.assertEqual([n["id"] for n in tree if n["parent"] == first], [nested])
        self.assertEqual(store.deletion_preview("a")["children"], [])
        store.change_tree(self.removal(first))
        store.change_tree(self.removal("b"))
        with self.assertRaises(Problem):
            store.change_tree(self.request("restore", id=first, parent="b", title="原子页"))
        store.change_tree(self.request("restore", id=first, parent=None, title="原子页"))

    def test_confirmation_covers_tree_target_and_all_saved_occurrences(self):
        store = self.store
        links = store.deletion_preview("a")["backlinks"]
        self.assertEqual([(r["id"], r["revision"], r["line"], r["embed"], r["anchor"]) for r in links],
                         [("b", 1, 0, False, None), ("b", 1, 1, True, KEY)])
        unbound = self.removal()
        anchors.bind(store, "a", dict(library=store.library, base=1, anchor=KEY, kind="range", start=0, end=1))
        with self.assertRaises(Problem):
            store.change_tree(unbound)
        old = self.removal()
        store.save("b", self.draft(LINKS + "\n[新增](a.md)"))
        with self.assertRaises(Problem):
            store.change_tree(old)
        updated = self.removal()
        appended = SOURCE + "\n更新正文"
        edit = {"from": len(SOURCE), "to": len(SOURCE), "insert": "\n更新正文"}
        store.save("a", self.draft(appended) | dict(edits=[edit]))
        with self.assertRaises(Problem):
            store.change_tree(updated)
        after_save = self.removal()
        self.create("新增子页", "a")
        with self.assertRaises(Problem):
            store.change_tree(after_save)
        fresh = self.removal()
        (self.root / "notes/b.md").write_bytes(b"untrusted")
        with self.assertRaises(Problem) as error:
            store.change_tree(fresh)
        self.assertEqual(error.exception.status, 503)
        self.assertEqual(store.trash()["notes"], [])
        self.assertEqual(store.read("a")["text"], appended)

    def test_old_save_receipts_survive_but_stale_drafts_cannot_overwrite_or_add_broken_links(self):
        store = self.store
        save = self.draft("已提交")
        receipt = store.save("a", save)
        draft = self.draft("另一份未决草稿", base=2)
        store.change_tree(self.removal())
        self.assertEqual(store.save("a", save), receipt)
        with self.assertRaises(Problem) as error:
            store.save("a", draft)
        self.assertEqual(error.exception.status, 409)
        with self.assertRaises(Problem) as error:
            store.save("b", self.draft(LINKS + "\n[新增](a.md)"))
        self.assertEqual(error.exception.status, 422)
        store.save("b", self.draft("插入说明\n" + LINKS + "\n`[示例](a.md)`"))
        store.change_tree(self.request("restore", id="a", parent=None, title="甲"))
        self.assertEqual(store.save("a", save), receipt)
        with self.assertRaises(Problem) as error:
            store.save("a", draft)
        self.assertEqual(error.exception.status, 409)
        self.assertEqual(store.read("a")["text"], "已提交")

    def test_failed_receipt_write_rolls_back_child_placement_and_deletion(self):
        store = self.store
        self.create("子", "a")
        before = store.notes()
        request = self.removal()
        with store._session(write=True) as db, db:
            db.execute("""CREATE TRIGGER stop_receipt BEFORE INSERT ON operations
                          BEGIN SELECT RAISE(ABORT, 'unavailable'); END""")
        with self.assertRaises(sqlite3.IntegrityError):
            store.change_tree(request)
        self.assertEqual(store.notes(), before)
        self.assertEqual(store.trash()["notes"], [])
        with self.assertRaises(Problem):
            store.operation(request["requestId"])

    def test_changed_file_is_not_overwritten_or_restored(self):
        self.store.change_tree(self.removal())
        target = self.root / "notes/a.md"
        target.write_bytes(b"third party")
        with self.assertRaises(Problem):
            self.store.change_tree(self.request("restore", id="a", parent=None, title="甲"))
        self.assertEqual(target.read_bytes(), b"third party")
        self.assertEqual(len(self.store.trash()["notes"]), 1)


class MigrationTests(unittest.TestCase):
    def test_pending_v5_create_is_completed_before_the_snapshot_and_v6_migration(self):
        root = Path(self.enterContext(TemporaryDirectory())) / "legacy"
        with patch.object(database, "VERSION", 5):
            initialize(root, "reader", "hashed", {"a": ("甲", "原文")})
        with database.connect(root / DATABASE) as db, db:
            library = db.execute("SELECT id FROM library").fetchone()[0]
            request = dict(action="create", requestId=str(uuid4()), base=1, library=library, title="子", parent="a")
            fingerprint = storage._tree_fingerprint(request)
            note = storage._created_id(fingerprint)
            batch = uuid4().hex
            (root / "notes" / f".{batch}-{note}.md").write_bytes(b"")
            pending = json.dumps(dict(change=request, batch=batch))
            db.execute("""INSERT INTO operations(request,fingerprint,action,tree_version,pending)
                          VALUES (?,?,'create',2,?)""", (request["requestId"], fingerprint, pending))
        with workspace(root) as store:
            receipt = store.operation(request["requestId"])
            self.assertEqual(store.change_tree(request), receipt)
            self.assertEqual(store.read(note)["text"], "")
            self.assertEqual(store.deletion_preview("a")["children"], [dict(id=note, title="子")])
        snapshot, = root.with_suffix(".backups").glob("before-v5-*.sqlite3")
        with database.connect(snapshot) as db:
            self.assertEqual(database.inspect(db)[0], 5)
            self.assertEqual(tuple(db.execute("SELECT note,pending FROM operations").fetchone()), (note, None))
