"""Sidecar identity, impact confirmation and file/metadata crash recovery."""
from contextlib import closing
from hashlib import sha256
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from uuid import uuid4

from backend import anchors, blocks, database
from backend.storage import Problem, initialize, workspace


ANCHOR = "a" * 32
LINK = f'[算例](source.md#mc-{ANCHOR} "mc:embed")'


def splice(start, end, text):
    return {"from": start, "to": end, "insert": text}


def submission(store, text, **options):
    return dict(library=store.library, base=1, requestId=str(uuid4()), text=text) | options


def interrupted_save():
    _, folder, raw = sys.argv
    replace = os.replace

    def crash(before, after):
        replace(before, after)
        os._exit(42)

    with workspace(Path(folder)) as store, patch("backend.storage.os.replace", crash):
        store.save("source", json.loads(raw))


class AnchorTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / "library"

    def init(self, text, reader=""):
        initialize(self.root, "user", "hash", {
            "source": ("来源", text), "first": ("甲", reader), "second": ("乙", ""),
        })

    def bind(self, store, **options):
        data = dict(library=store.library, base=1, anchor=ANCHOR, kind="range", start=1, end=2)
        return anchors.bind(store, "source", data | options)

    def target(self, store, anchor=ANCHOR):
        with store._session() as db:
            return anchors.resolve(db, "source", anchor)

    def test_choices_and_expansion_skip_fake_headings_and_broken_blocks(self):
        text = ("# 主题\n## 同名\n```python\n# 假标题\n```\n$$\nx\n$$\n![示例](a.png)\n"
                "## 同名\n|a|b|\n|-|-|\n|1|2|\n\n# 后记\n~~~\n# 无效")
        choices = blocks.choices(text)
        self.assertEqual([(c["kind"], c["start"], c["end"]) for c in choices], [
            ("section", 0, 13), ("section", 1, 9), ("element", 2, 5), ("element", 5, 8),
            ("element", 8, 9), ("section", 9, 13), ("element", 10, 13),
        ])
        self.assertEqual(blocks.target(text, "range", 3, 7), (2, 8))
        self.assertEqual(blocks.target(text, "section", 9, 10), (9, 13))
        self.assertEqual(blocks.target(text, "element", 11, 12), (10, 13))
        for kind, line in (("range", 16), ("section", 3), ("section", 14), ("element", 1)):
            with self.assertRaises(ValueError):
                blocks.target(text, kind, line, line+1)

    def test_image_example_can_be_detached_and_saved_but_real_image_must_exist(self):
        from backend.references import preview
        image = "![" + r"例\[一\]" + "](assets/" + "a" * 64 + ".png)"
        plain = image.replace(r"例\[一\]", "示例")
        example = f"```markdown\n{plain}\n```\n`{plain}`"
        self.init(example)
        with workspace(self.root) as store:
            token = preview(store, "source")["token"]
            self.assertTrue(token)
            copy = preview(store, "source", detach=token)["text"]
            store.save("first", submission(store, copy))
            self.assertEqual(store.read("first")["text"], example)
            with self.assertRaises(Problem) as failure:
                store.save("second", submission(store, image))
            self.assertEqual(failure.exception.status, 422)

    def test_bind_is_idempotent_and_preserves_the_original_markdown_and_revision(self):
        self.init("前\n正文\n后")
        with workspace(self.root) as store:
            original = store.read("source")
            binding = self.bind(store)
            self.assertEqual(binding, self.bind(store))
            for invalid in (dict(base=2), dict(start=0), dict(repair=True, start=0),
                            dict(library="other"), dict(anchor="../outside"), dict(start=True)):
                with self.subTest(invalid=invalid), self.assertRaises(Problem):
                    self.bind(store, **invalid)
            self.assertEqual(store.read("source"), original)
            self.assertEqual(store.notes()["treeVersion"], 1)
            self.assertEqual(binding, dict(library=store.library, id="source", **self.target(store)))

    def test_utf16_trace_tracks_revised_line_without_absorbing_neighbours(self):
        self.init("😀\n原句\n后")
        with workspace(self.root) as store:
            self.bind(store)
            text = "😀\n相邻\n原文\n补充\n后"
            change = submission(store, text, edits=[
                splice(3, 3, "相邻\n"), splice(4, 5, "文"), splice(5, 5, "\n补充")])
            store.save("source", change)
            self.assertEqual(self.target(store),
                             dict(anchor=ANCHOR, kind="range", revision=2, start=2, end=3, state="ok"))

    def test_bad_edits_never_publish_or_advance_a_revision(self):
        self.init("😀\n正文\n后")
        with workspace(self.root) as store:
            self.bind(store)
            for invalid in ([splice(1, 1, "x")], [splice(0, 0, "伪造")],
                            [splice(3, 4, ""), splice(3, 3, "x")], [splice(0, 100, "")],
                            [splice(False, 0, "")], [{}], None):
                with self.subTest(invalid=invalid), self.assertRaises(Problem):
                    store.save("source", submission(store, "😀\n正文\n后", edits=invalid))
            self.assertEqual(self.target(store)["revision"], 1)
            self.assertEqual(store.read("source")["revision"], 1)
            self.assertEqual(list((self.root / "notes").glob(".*.md")), [])

    def test_structure_grows_but_split_boundaries_do_not_guess(self):
        original = "# 题\n## 章\n|列|值|\n|---|---|\n|a|1|\n\n## 尾\n末"
        self.init(original)
        element = uuid4().hex
        at = original.index("\n\n")
        extra = "\n|b|2|\n\n### 补充\n正文"
        newer = original[:at] + extra + original[at:]
        with workspace(self.root) as store:
            self.bind(store, kind="section")
            self.bind(store, kind="element", start=3, end=4, anchor=element)
            lines = uuid4().hex
            self.bind(store, kind="range", start=3, end=4, anchor=lines)
            store.save("source", submission(store, newer, edits=[splice(at, at, extra)]))
            self.assertEqual(self.target(store)["end"], 9)
            self.assertEqual(self.target(store, element)["end"], 6)
            self.assertEqual(self.target(store, lines)["end"], 6)
            cut = newer.index("###")
            store.save("source", submission(store, newer[:cut] + newer[cut+1:],
                                            base=2, edits=[splice(cut, cut+1, "")]))
            self.assertEqual(self.target(store)["state"], "unresolved")
            self.assertEqual(self.target(store, element)["state"], "ok")

    def test_identical_text_results_are_not_evidence_of_a_surviving_identity(self):
        self.init("前\nX\nX\n后")
        with workspace(self.root) as store:
            self.bind(store)
            second = uuid4().hex
            self.bind(store, anchor=second, start=2, end=3)
            change = submission(store, "前\nX\n后", edits=[splice(2, 4, "")])
            store.save("source", change)
            self.assertEqual(self.target(store)["state"], "unresolved")
            self.assertEqual(self.target(store, second)["start"], 1)
            with self.assertRaises(Problem):
                store.save("source", change | {"edits": [splice(4, 6, "")]})
            store.save("source", submission(store, "前\nX\nX\n后", base=2))
            self.assertEqual(self.target(store, second)["state"], "unresolved")

    def test_removed_target_requires_fresh_impact_and_manual_repair(self):
        self.init("前\n正文\n后", LINK)
        with workspace(self.root) as store:
            self.bind(store)
            change = submission(store, "前\n后", edits=[splice(2, 5, "")])
            with self.assertRaises(anchors.Impact) as first:
                store.save("source", change)
            self.assertEqual([i["id"] for i in first.exception.items], ["first"])
            store.save("second", submission(store, "另一个入口\n" + LINK))
            with self.assertRaises(anchors.Impact) as second:
                store.save("source", change | {"confirmation": first.exception.token})
            self.assertEqual([(i["id"], i["line"]) for i in second.exception.items], [("first", 0), ("second", 1)])
            self.assertNotEqual(first.exception.token, second.exception.token)
            self.assertEqual(store.read("source")["revision"], 1)
            confirmed = change | {"requestId": str(uuid4()), "confirmation": second.exception.token}
            store.save("source", confirmed)
            self.assertEqual(self.target(store)["state"], "missing")
            self.assertEqual(self.target(store)["revision"], 1)
            self.assertEqual(store.read("first")["text"], LINK)
            with self.assertRaises(Problem):
                self.bind(store, repair=True)
            fixed = self.bind(store, base=2, repair=True)
            self.assertEqual(fixed, self.bind(store, base=2, repair=True))
            self.assertEqual(self.target(store)["state"], "ok")
            self.assertEqual(store.read("source")["revision"], 2)
            self.assertEqual(store.save("source", confirmed)["revision"], 2)

    def test_unreadable_backlink_cannot_be_mistaken_for_no_impact(self):
        self.init("前\n正文\n后", LINK)
        with workspace(self.root) as store:
            self.bind(store)
            (self.root / "notes/first.md").write_text("unknown", encoding="utf-8")
            with self.assertRaises(Problem) as problem:
                store.save("source", submission(store, "前\n后"))
            self.assertEqual(problem.exception.status, 503)
            self.assertEqual(store.read("source")["revision"], 1)

    def crash(self):
        self.init("first\nsecond\nthird")
        with workspace(self.root) as store:
            self.bind(store)
            change = submission(store, "new\nfirst\nsecond\nthird", edits=[splice(0, 0, "new\n")])
        code = "from backend.tests.test_anchors import interrupted_save; interrupted_save()"
        child = subprocess.run([sys.executable, "-B", "-c", code, str(self.root), json.dumps(change)],
                               cwd=Path(__file__).resolve().parents[2], timeout=15)
        self.assertEqual(child.returncode, 42)
        return change

    def test_recovery_publishes_binding_revision_and_receipt_together(self):
        change = self.crash()
        with workspace(self.root) as store:
            self.assertEqual(self.target(store),
                             dict(anchor=ANCHOR, kind="range", start=2, end=3, state="ok", revision=2))
            self.assertEqual(store.operation(change["requestId"]), store.save("source", change))
            self.assertEqual(store.read("source")["revision"], 2)

    def test_corrupt_pending_plan_is_not_applied(self):
        self.crash()
        with closing(sqlite3.connect(self.root / database.DATABASE)) as db, db:
            plan = json.loads(db.execute("SELECT pending FROM operations").fetchone()[0])
            plan["anchors"][0][2] = 0
            db.execute("UPDATE operations SET pending=?", (json.dumps(plan),))
        with self.assertRaises(Problem), workspace(self.root):
            self.fail()

    def test_v4_migration_uses_the_same_verified_snapshot_protocol(self):
        with patch.object(database, "VERSION", 4):
            self.init("原文\n正文")
        with workspace(self.root) as store:
            self.bind(store)
            self.assertEqual(self.target(store)["state"], "ok")
            self.assertEqual(store.read("source")["revision"], 1)
        snapshot, = self.root.with_suffix(".backups").glob("before-v4-*.sqlite3")
        with database.connect(snapshot) as db:
            self.assertEqual(database.inspect(db)[0], 4)

    def test_interrupted_v4_publication_is_settled_before_migration(self):
        with patch.object(database, "VERSION", 4):
            self.init("old")
        request = str(uuid4())
        target = self.root / "notes/source.md"
        digest = sha256(b"new").hexdigest()
        plan = dict(batch=uuid4().hex, old=sha256(target.read_bytes()).hexdigest(), new=digest, images=[])
        fingerprint = sha256(json.dumps(["source", 1, digest, []]).encode()).hexdigest()
        with database.connect(self.root / database.DATABASE) as db, db:
            db.execute("""INSERT INTO operations(request,fingerprint,note,revision,pending)
                          VALUES (?,?,'source',2,?)""", (request, fingerprint, json.dumps(plan)))
        target.write_bytes(b"new")
        with workspace(self.root) as store:
            self.assertEqual(store.read("source")["revision"], 2)
            retry = submission(store, "new", requestId=request)
            self.assertEqual(store.operation(request), store.save("source", retry))
            self.assertEqual(self.bind(store, start=0, end=1, base=2)["state"], "ok")
