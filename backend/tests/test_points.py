"""Knowledge judgments change only by explicit commands in an isolated workspace."""
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from uuid import uuid4

from backend import anchors, database, extract, points, references, storage
from backend.database import Problem


NOTE = "# 解释\n\n给出依据"
WHOLE = dict(note="a", anchor=None, revision=1)
SECTION = dict(note="a", anchor="a" * 32, kind="section", start=0, end=3, revision=1)


def link(target, context):
    return dict(target=target, context=context)


class PointTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(TemporaryDirectory())) / "library"
        storage.initialize(self.root, "reader", "hashed", {
            "a": ("讲解", NOTE), "b": ("线索", "[原文](a.md)"), "c": ("空白", "  \n"),
        })
        self.store = self.enterContext(storage.workspace(self.root))

    def put(self, name, **changes):
        return dict(action="put", name=name, id=str(uuid4()), requestId=str(uuid4()), library=self.store.library,
                    base=points.snapshot(self.store)["version"], question="", aliases=[],
                    references=[], bindings=[], lit=False) | changes

    def add(self, name, **fields):
        return points.submit(self.store, self.put(name, **fields))["id"]

    def merge(self, source, target):
        preview = points.preview_merge(self.store, source, target)
        return dict(action="merge", id=source, target=target, requestId=str(uuid4()), token=preview["token"],
                    library=self.store.library, base=preview["version"])

    def read(self, key):
        return next(p for p in points.snapshot(self.store)["points"] if p["id"] == key)

    def test_question_explicit_references_and_personal_confirmation(self):
        evidence = self.add("HTTPS", lit=True, bindings=[WHOLE])
        other = self.add("数字证书", bindings=[dict(note="b", anchor=None, revision=1)])
        self.assertFalse(self.read(other)["references"])  # b.md links to a.md
        refs = [link(evidence, "第一处线索"), link(evidence, "另一个上下文"), link(other, "相关概念")]
        key = self.add("握手", question="如何验证身份？", references=refs)
        with self.assertRaises(Problem):
            self.add("握手", id=key, lit=True, references=refs)
        self.assertFalse(self.read(key)["lit"])
        self.add("握手", id=key, lit=True, references=refs, bindings=[SECTION])
        self.assertEqual(self.read(key)["references"], refs)
        self.assertEqual(self.read(key)["bindings"], [SECTION | dict(title="讲解", state="ok")])
        self.assertEqual(self.store.read("a")["text"], NOTE)
        self.assertEqual(self.store.notes()["treeVersion"], 1)
        with self.assertRaises(Problem):
            self.add("握手", id=key, lit=True, bindings=[])
        self.add("握手", id=key, lit=True, bindings=[dict(WHOLE, anchor=SECTION["anchor"])])
        before = points.snapshot(self.store)
        self.store.rebuild_search()
        self.assertEqual(points.snapshot(self.store), before)
        self.assertEqual(len(before["points"]), 3)
        self.assertFalse(self.read(key)["references"])

    def test_request_identity_across_points_tree_and_page_writes(self):
        command = self.put("第一点")
        receipt = points.submit(self.store, command)
        self.assertEqual(receipt, self.store.operation(command["requestId"]))
        self.add("第二点")
        self.assertEqual(points.submit(self.store, command), receipt)
        for change in (dict(name="新内容"), dict(requestId=str(uuid4())), dict(library="another")):
            with self.subTest(change=change), self.assertRaises(Problem):
                points.submit(self.store, command | change)
        page = dict(library=self.store.library, requestId=command["requestId"], base=1)
        with self.assertRaises(Problem):
            self.store.save("a", page | dict(text="覆盖"))
        with self.assertRaises(Problem):
            self.store.change_tree(page | dict(action="create", title="同名操作", parent=None))
        page["requestId"] = str(uuid4())
        self.store.save("a", page | dict(text="新正文"))
        with self.assertRaises(Problem):
            points.submit(self.store, self.put("第三点", requestId=page["requestId"]))
        self.assertEqual(self.store.read("a")["text"], "新正文")
        self.assertEqual(points.snapshot(self.store)["version"], 3)

    def test_malformed_or_unverified_targets_never_create_a_point(self):
        for changes in (dict(name=""), dict(lit=1), dict(aliases=["\n"]),
                        dict(bindings=[WHOLE, WHOLE]), dict(references=[link(str(uuid4()), "未知")]),
                        dict(bindings=[dict(WHOLE, revision=True)]), dict(bindings=[dict(WHOLE, note="c")]),
                        dict(bindings=[dict(WHOLE, note="../a")]), dict(bindings=[dict(WHOLE, anchor="f" * 32)]),
                        dict(bindings=[dict(SECTION, start=-1)]), dict(bindings=[dict(SECTION, end=1)]),
                        dict(bindings=[dict(SECTION, revision=2)])):
            with self.subTest(changes=changes), self.assertRaises(Problem):
                points.submit(self.store, self.put("无效") | changes)
        self.assertEqual(points.snapshot(self.store)["points"], [])

    def test_failed_receipt_leaves_no_point_or_anchor(self):
        command = self.put("讲解", lit=True, bindings=[SECTION])
        with self.store._session(write=True) as db:
            db.execute("""CREATE TRIGGER reject BEFORE INSERT ON operations
                          BEGIN SELECT RAISE(ABORT, 'failed'); END""")
        with self.assertRaises(sqlite3.IntegrityError):
            points.submit(self.store, command)
        with self.store._session(write=True) as db:
            self.assertIsNone(anchors.resolve(db, "a", SECTION["anchor"]))
            db.execute("DROP TRIGGER reject")
        self.assertFalse(points.snapshot(self.store)["points"])
        self.assertEqual(points.submit(self.store, command)["version"], 2)

    def test_missing_evidence_does_not_undo_judgment_or_light_new_points(self):
        key = self.add("保留判断", lit=True, bindings=[WHOLE, SECTION])
        with patch.object(self.store, "_verified_body", wraps=self.store._verified_body) as read:
            self.assertTrue(self.read(key)["lit"])
            self.assertEqual([call.args[0] for call in read.call_args_list], ["a"])
        target = self.root / "notes/a.md"
        target.write_text("外部替换", encoding="utf-8")
        point = self.read(key)
        self.assertTrue(point["lit"])
        self.assertEqual([b["state"] for b in point["bindings"]], ["missing", "missing"])
        with self.assertRaises(Problem):
            self.add("新判断", lit=True, bindings=[WHOLE])
        target.write_bytes(NOTE.encode())
        preview = self.store.deletion_preview("a")
        self.store.change_tree(dict(library=self.store.library, action="delete", id="a", requestId=str(uuid4()),
                                    base=1, revision=1, token=preview["token"], parent=None))
        self.assertTrue(self.read(key)["lit"])
        self.assertEqual([b["state"] for b in self.read(key)["bindings"]], ["deleted", "deleted"])
        self.store.change_tree(dict(library=self.store.library, action="restore", id="a", requestId=str(uuid4()),
                                    base=2, parent=None, title="重新打开"))
        self.assertEqual([b["state"] for b in self.read(key)["bindings"]], ["ok", "ok"])
        with self.assertRaises(Problem):
            self.add("不接受旧修订", lit=True, bindings=[WHOLE])

    def test_merge_keeps_target_state_names_sources_and_distinct_contexts(self):
        third = self.add("共同目标")
        target = self.add("已有概念", aliases=["旧称"], references=[link(third, "共同上下文")])
        source = self.add("早期名称", aliases=["简称"], question="旧问题？", lit=True, bindings=[SECTION],
                          references=[link(third, "共同上下文"), link(target, "内部依据")])
        self.add("共同目标", id=third, references=[link(source, "引用"), link(target, "引用"), link(source, "另处")])
        preview = points.preview_merge(self.store, source, target)
        self.assertEqual(preview["collapsed"], ["内部依据"])
        merge = self.merge(source, target)
        receipt = points.submit(self.store, merge)
        self.assertEqual(receipt["id"], target)
        self.assertEqual(points.submit(self.store, merge), receipt)
        self.assertEqual(len(points.snapshot(self.store)["points"]), 2)
        merged = self.read(target)
        self.assertFalse(merged["lit"])
        self.assertCountEqual(merged["aliases"], ["旧称", "早期名称", "旧问题？", "简称"])
        self.assertEqual(merged["bindings"][0]["anchor"], SECTION["anchor"])
        self.assertEqual(merged["references"], [link(third, "共同上下文"), link(target, "内部依据")])
        self.assertCountEqual(self.read(third)["references"], [link(target, "引用"), link(target, "另处")])
        with self.assertRaises(Problem):
            self.add("复活", id=source)
        with self.assertRaises(Problem):
            self.add("已有概念", id=target, references=[link(target, "新自环")])
        self.add("已有概念", id=target, references=[link(target, "内部依据")])
        self.add("已有概念", id=target)
        self.assertFalse(self.read(target)["references"])

    def test_merge_rechecks_sources_and_rolls_back_failed_redirects(self):
        target = self.add("目标")
        source = self.add("来源", bindings=[WHOLE])
        merge = self.merge(source, target)
        self.store.save("a", dict(library=self.store.library, requestId=str(uuid4()), base=1, text="改变正文"))
        with self.assertRaises(Problem):
            points.submit(self.store, merge)
        before = points.snapshot(self.store)
        with patch("backend.visits.merge_points", side_effect=sqlite3.OperationalError), self.assertRaises(sqlite3.Error):
            points.submit(self.store, self.merge(source, target))
        self.assertEqual(points.snapshot(self.store), before)


class MigrationTests(unittest.TestCase):
    def test_v6_extraction_finishes_before_snapshot_and_v7_upgrade(self):
        root = Path(self.enterContext(TemporaryDirectory())) / "legacy"
        with patch.object(database, "VERSION", 6), patch.object(references, "point_links", return_value=[]):
            storage.initialize(root, "reader", "hashed", {"a": ("讲解", NOTE)})
            with storage.workspace(root) as store:
                preview = extract.preview(store, "a", 0)
                change = dict(action="extract", library=store.library, requestId=str(uuid4()), id="a",
                              title="子页", revision=1, base=1, start=0, token=preview["token"])
                with patch.object(extract, "finish", side_effect=OSError), self.assertRaises(OSError):
                    store.change_tree(change)
        with storage.workspace(root) as store:
            receipt = store.operation(change["requestId"])
            self.assertEqual(store.change_tree(change), receipt)
            self.assertEqual(store.read(receipt["id"])["text"], NOTE)
            self.assertEqual(points.snapshot(store), dict(library=store.library, version=1, points=[]))
        snapshot, = root.with_suffix(".backups").glob("before-v6-*.sqlite3")
        with database.connect(snapshot) as db:
            self.assertEqual(database.inspect(db)[0], 6)
            self.assertEqual(tuple(db.execute("SELECT note,pending FROM operations").fetchone()), (receipt["id"], None))
