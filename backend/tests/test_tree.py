"""Page hierarchy, independent revisions, and recovery of new Markdown files."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from uuid import uuid4

from backend.database import DATABASE
from backend.storage import Problem, initialize, workspace


def change(store, action, **fields):
    return dict(library=store.library, base=store.notes()["treeVersion"],
                requestId=str(uuid4()), action=action, **fields)


def interrupt():
    _, root, phase, key = sys.argv
    replace = os.replace

    def interrupted_replace(src, dest):
        if phase == "after":
            replace(src, dest)
        os._exit(42)

    with workspace(Path(root)) as store, patch("backend.storage.os.replace", interrupted_replace):
        store.change_tree(change(store, "create", title="新页面", parent="a") | {"requestId": key})


class TreeTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / "library"
        initialize(self.root, "reader", "hashed", {"a": ("甲", "父页原文"), "b": ("乙", "另一页")})

    def test_reorder_reparent_and_rename_leave_descendants_and_text_intact(self):
        with workspace(self.root) as store:
            child = store.change_tree(change(store, "create", title="子", parent="a"))["id"]
            nested = store.change_tree(change(store, "create", title="孙", parent=child))["id"]
            move = change(store, "move", id=child, parent=None, before="b")
            store.save(child, dict(library=store.library, base=1, text="内容", requestId=str(uuid4())))
            receipt = store.change_tree(move)
            self.assertEqual(receipt["treeVersion"], 4)
            store.change_tree(change(store, "rename", id=child, title=" 独立主题 "))
            store.change_tree(change(store, "move", id="a", parent=None, before=None))
            self.assertEqual(store.change_tree(move), receipt)
            self.assertEqual(store.notes()["treeVersion"], 6)
        with workspace(self.root) as store:
            tree = store.notes()["notes"]
            self.assertEqual([(n["title"], n["parent"]) for n in tree],
                             [("独立主题", None), ("乙", None), ("甲", None), ("孙", child)])
            self.assertEqual(store.read(child)["revision"], 2)
            self.assertEqual(store.read(child)["text"], "内容")
            self.assertEqual(store.read(nested)["revision"], 1)
            self.assertEqual(store.read("a")["text"], "父页原文")
            self.assertEqual(store.operation(move["requestId"]), receipt)

    def test_conflicts_invalid_ids_and_illegal_positions_never_mutate_the_tree(self):
        with workspace(self.root) as store:
            child = store.change_tree(change(store, "create", parent="a", title="乙"))["id"]
            grandchild = store.change_tree(change(store, "create", parent=child, title="孙"))["id"]
            before = store.notes()
            create = change(store, "create", title="丙", parent=None)
            move = change(store, "move", id="a", parent=None, before=None)
            for invalid in (
                create | {"base": 1}, create | {"title": "  "}, create | {"title": " 甲 "},
                create | {"title": "a\nb"}, create | {"parent": "../outside"},
                create | {"library": str(uuid4())}, create | {"path": "../outside.md"},
                move | {"parent": "a"}, move | {"parent": grandchild}, move | {"parent": "absent"},
                move | {"before": "a"}, move | {"before": child}, move | {"id": child},
                change(store, "rename", id="b", title="甲"),
            ):
                with self.subTest(invalid=invalid), self.assertRaises(Problem):
                    store.change_tree(invalid)
            self.assertEqual(store.notes(), before)
            self.assertEqual(len(list((self.root / "notes").glob("*.md"))), 4)

    def test_request_identity_shared_by_tree_and_body_writes(self):
        with workspace(self.root) as store:
            create = change(store, "create", title="丙", parent=None)
            created = store.change_tree(create)
            edit = dict(library=store.library, requestId=str(uuid4()), base=1, text="原文修改")
            saved = store.save("a", edit)
            with self.assertRaises(Problem):
                store.change_tree(create | {"title": "另一页"})
            with self.assertRaises(Problem):
                store.save("b", edit | {"requestId": create["requestId"]})
            with self.assertRaises(Problem):
                store.change_tree(change(store, "rename", id="b", title="新名字") | {"requestId": edit["requestId"]})
            self.assertEqual(store.operation(create["requestId"]), created)
            self.assertEqual(store.operation(edit["requestId"]), saved)

    def test_same_tree_version_has_one_winner(self):
        with workspace(self.root) as store, ThreadPoolExecutor(max_workers=2) as pool:
            changes = [change(store, "create", parent=None, title=name) for name in ("丙", "丁")]

            def create(data):
                try:
                    store.change_tree(data)
                    return 200
                except Problem as exc:
                    return exc.status

            self.assertCountEqual(pool.map(create, changes), (200, 409))
            self.assertEqual(store.notes()["treeVersion"], 2)
            self.assertEqual(len(store.notes()["notes"]), 3)

    def crash(self, phase):
        key = str(uuid4())
        child = subprocess.run([sys.executable, "-B", "-c", "from backend.tests.test_tree import interrupt; interrupt()",
                                str(self.root), phase, key], cwd=Path(__file__).resolve().parents[2], timeout=15)
        self.assertEqual(child.returncode, 42)
        with closing(sqlite3.connect(self.root / DATABASE)) as db:
            library, version = db.execute("SELECT id,tree_version FROM library").fetchone()
            self.assertEqual(version, 1)
            self.assertEqual(db.execute("SELECT count(*) FROM notes").fetchone()[0], 2)
        return dict(library=library, base=1, requestId=key, action="create", title="新页面", parent="a")

    def recover(self, phase):
        original = self.crash(phase)
        with workspace(self.root) as store:
            receipt = store.operation(original["requestId"])
            self.assertEqual(store.change_tree(original), receipt)
            self.assertEqual(store.read(receipt["id"])["text"], "")
            self.assertEqual(store.notes()["treeVersion"], 2)
            self.assertEqual(len(store.notes()["notes"]), 3)

    def test_interrupted_before_creation_publish(self):
        self.recover("before")

    def test_interrupted_after_creation_publish(self):
        self.recover("after")

    def test_different_file_after_interrupted_create_is_preserved(self):
        self.crash("after")
        new_file, = (self.root / "notes").glob("n*.md")
        new_file.write_bytes(b"third")
        with self.assertRaises(Problem), workspace(self.root):
            self.fail()
        self.assertEqual(new_file.read_bytes(), b"third")
