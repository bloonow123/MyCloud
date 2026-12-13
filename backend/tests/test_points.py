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

    def test_home_survives_removal_without_counting_as_evidence(self):
        preview = self.store.deletion_preview("b")
        source = self.add("问题", home="b")
        with self.assertRaises(Problem):
            self.add("问题", id=source, home="b", lit=True)
        delete = dict(library=self.store.library, requestId=str(uuid4()), base=1,
                      action="delete", id="b", parent=None, token=preview["token"], revision=1)
        with self.assertRaises(Problem):
            self.store.change_tree(delete)
        updated = self.store.deletion_preview("b")
        self.assertEqual(updated["backlinks"], [dict(id=source, title="问题", point=True, home=True, anchor=None)])
        self.store.change_tree(delete | dict(token=updated["token"]))
        with self.assertRaises(Problem):
            self.add("另一个问题", home="b")
        self.add("旧问题", id=source)
        self.assertEqual(self.read(source)["home"], "b")
        self.store.change_tree(dict(library=self.store.library, requestId=str(uuid4()), base=2,
                                    action="restore", id="b", parent=None, title="原分类"))
        self.assertEqual(self.read(source)["home"], "b")
        self.add("旧问题", id=source, home=None)
        self.assertIsNone(self.read(source)["home"])

    def test_reference_source_is_verified_and_cannot_be_unbound_silently(self):
        target = self.add("目标点")
        whole = dict(note="a", anchor=None)
        part = dict(note="a", anchor=SECTION["anchor"])
        refs = [dict(link(target, "相同理由"), evidence=item) for item in (part, whole)]
        with self.assertRaises(Problem):
            self.add("错误绑定", bindings=[SECTION], references=refs)
        with self.store._session() as db:
            self.assertIsNone(anchors.resolve(db, "a", SECTION["anchor"]))
        request = self.put("来源点", bindings=[WHOLE, SECTION], references=refs + [refs[0]])
        receipt = points.submit(self.store, request)
        self.assertEqual(points.submit(self.store, request), receipt)
        self.assertEqual(self.read(request["id"])["references"], refs)
        with self.assertRaises(Problem):
            points.submit(self.store, request | dict(home="a"))
        with self.assertRaises(Problem):
            self.add("来源点", id=request["id"], home=None, bindings=[WHOLE], references=refs)
        self.assertEqual(self.read(request["id"])["references"], refs)

    def test_legacy_put_cannot_strip_citation_locations_even_at_the_latest_version(self):
        target = self.add("目标")
        explanation = link(target, "同一说明")
        original = self.put("原名称", bindings=[WHOLE], references=[explanation])
        receipt = points.submit(self.store, original)
        key = original["id"]
        locations = [dict(explanation, evidence=dict(note="a", anchor=anchor))
                     for anchor in (None, SECTION["anchor"])]
        self.add("新名称", id=key, home=None, bindings=[WHOLE, SECTION], references=locations)
        before = points.snapshot(self.store)
        # The old saved request is still idempotent. A *new* request from an
        # old tab, even with a fresh base, would collapse both citations.
        self.assertEqual(points.submit(self.store, original), receipt)
        with self.assertRaisesRegex(Problem, "引用出处") as conflict:
            self.add("只想改名", id=key, bindings=[WHOLE, SECTION], references=[explanation, explanation])
        self.assertEqual(conflict.exception.status, 409)
        self.assertEqual(points.snapshot(self.store), before)
        self.add("主动清除", id=key, home=None, bindings=[WHOLE, SECTION], references=[explanation])
        self.assertEqual(self.read(key)["references"], [explanation])

    def test_changed_citation_with_same_count_invalidates_save_and_delete_review(self):
        target = self.add("目标")
        another = self.add("另一目标")
        evidence = dict(note="a", anchor=None)
        ref = dict(target=target, context="仅在知识点显示的说明", evidence=evidence)
        point = self.add("来源", bindings=[WHOLE], references=[ref])
        before = self.store.deletion_preview("a")
        clear = dict(library=self.store.library, requestId=str(uuid4()), base=1, text="")
        with self.assertRaises(anchors.Impact) as blocked:
            self.store.save("a", clear)
        impact, = blocked.exception.items
        self.assertEqual(impact["evidenceCount"], 1)
        self.assertNotIn(ref["context"], str(impact))
        self.add("来源", id=point, home=None, bindings=[WHOLE], references=[dict(ref, target=another)])
        with self.assertRaises(anchors.Impact) as changed:
            self.store.save("a", clear | dict(confirmation=blocked.exception.token))
        self.assertNotEqual(changed.exception.items[0]["evidenceDigest"], impact["evidenceDigest"])
        self.add("来源", id=point, home=None, bindings=[WHOLE], references=[dict(ref, context="新说明")])
        with self.assertRaises(Problem):
            self.store.change_tree(dict(library=self.store.library, requestId=str(uuid4()), action="delete",
                                        base=1, id="a", parent=None, revision=1, token=before["token"]))
        self.assertEqual(self.store.read("a")["text"], NOTE)

    def test_merge_preserves_multiple_outgoing_internal_and_incoming_locations(self):
        page = dict(note="a", anchor=None)
        section = dict(note="a", anchor=SECTION["anchor"])
        third = self.add("第三点")
        target = self.add("保留", home="a", bindings=[WHOLE],
                          references=[dict(link(third, "原理"), evidence=page)])
        source = self.add("并入", home="b", bindings=[SECTION],
                          references=[dict(link(third, "原理"), evidence=section),
                                      dict(link(target, "并入后内部"), evidence=section)])
        self.add("第三点", id=third, bindings=[WHOLE, SECTION],
                 references=[dict(link(target, "回引"), evidence=page),
                             dict(link(source, "回引"), evidence=section)])
        points.submit(self.store, self.merge(source, target))
        merged = self.read(target)
        self.assertEqual(merged["home"], "a")
        self.assertEqual(merged["references"], [
            dict(link(third, "原理"), evidence=page),
            dict(link(third, "原理"), evidence=section),
            dict(link(target, "并入后内部"), evidence=section),
        ])
        self.assertCountEqual(self.read(third)["references"],
                              [dict(link(target, "回引"), evidence=item) for item in (page, section)])
        self.add("保留", id=target, home="a", bindings=[WHOLE, SECTION], references=merged["references"])
        points.submit(self.store, self.merge(target, third))
        self.assertEqual(self.read(third)["home"], "a")
        with self.store._session() as db:
            database.inspect(db)

    def test_excerpt_rejects_unrelated_whole_page_and_missing_or_changed_text(self):
        point = self.add("依据", bindings=[SECTION])
        self.assertEqual(points.excerpt(self.store, point, "a", SECTION["anchor"], 1)["text"], NOTE)
        with self.assertRaises(Problem):
            points.excerpt(self.store, point, "a", None, 1)
        with self.assertRaises(Problem):
            points.excerpt(self.store, point, "b", SECTION["anchor"], 1)
        (self.root / "notes/a.md").write_text("第三种内容", encoding="utf-8")
        with self.assertRaises(Problem):
            points.excerpt(self.store, point, "a", SECTION["anchor"], 1)
        (self.root / "notes/a.md").write_bytes(NOTE.encode())
        plan = self.store.deletion_preview("a")
        self.store.change_tree(dict(library=self.store.library, requestId=str(uuid4()), action="delete",
                                    base=1, id="a", parent=None, revision=1, token=plan["token"]))
        with self.assertRaises(Problem):
            points.excerpt(self.store, point, "a", SECTION["anchor"], 1)


class MigrationTests(unittest.TestCase):
    def test_v7_upgrade_does_not_invent_locations_or_forget_a_confirmed_request(self):
        root = Path(self.enterContext(TemporaryDirectory())) / "legacy"
        point, other = str(uuid4()), str(uuid4())
        with patch.object(database, "VERSION", 7):
            storage.initialize(root, "reader", "hashed", {"a": ("讲解", NOTE)})
            with storage.workspace(root) as store, store._session(write=True) as db, db:
                request = dict(action="put", id=point, library=store.library, requestId=str(uuid4()),
                               name="早期概念", lit=False, aliases=[], question="", base=1,
                               references=[link(other, "线索")], bindings=[WHOLE])
                fingerprint = anchors.checksum(["points", request])
                db.executemany("INSERT INTO points VALUES (?,?,'',0,NULL)", [(point, "早期概念"), (other, "相关")])
                db.execute("INSERT INTO point_bindings VALUES (?,'a',NULL)", (point,))
                db.execute("INSERT INTO point_references VALUES (?,?,'线索')", (point, other))
                db.execute("UPDATE library SET point_version=2")
                db.execute("""INSERT INTO operations(request,fingerprint,action,point,point_version)
                              VALUES (?,?,'put',?,2)""", (request["requestId"], fingerprint, point))
        with storage.workspace(root) as store:
            self.assertEqual(points.submit(store, request), store.operation(request["requestId"]))
            snapshot = points.snapshot(store)
            self.assertEqual(snapshot["version"], 2)
            self.assertEqual(snapshot["points"][0]["references"], request["references"])
            self.assertIsNone(snapshot["points"][0]["home"])
            self.assertEqual(points.excerpt(store, point, "a", None, 1)["text"], NOTE)
        backup, = root.with_suffix(".backups").glob("before-v7-*.sqlite3")
        with database.connect(backup) as db:
            self.assertEqual(database.inspect(db)[0], 7)
            self.assertEqual(tuple(db.execute("SELECT * FROM point_references").fetchone()), (point, other, "线索"))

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
