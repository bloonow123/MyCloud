"""Saved-section extraction: preview scope, two-file publication and restart."""
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from uuid import uuid4

from backend import anchors, database, extract, references, storage
from backend.database import Problem


IMAGE = b"GIF89a..."
NAME = sha256(IMAGE).hexdigest() + ".gif"
PREFIX = "导言🎯\r\n\n"
SECTION = (f"## 示例 ##\r\n![图](assets/{NAME})\n### 子节\n```\n## 不是标题\n```\n"
           '[目的](target.md)\n[卡片](target.md "mc:embed")')
SUFFIX = "\r\n\n## 尾声\n余文\n"
SOURCE = PREFIX + SECTION + SUFFIX
ANCHOR = "a" * 32


def interrupt():
    _, folder, count, payload = sys.argv
    replace = os.replace
    remaining = int(count)

    def interrupted_replace(src, dest):
        nonlocal remaining
        if remaining:
            replace(src, dest)
            remaining -= 1
        if not remaining:
            os._exit(42)

    with storage.workspace(Path(folder)) as store, patch("backend.storage.os.replace", interrupted_replace):
        store.change_tree(json.loads(payload))


def request(store, start=2):
    info = extract.preview(store, "source", start)
    return dict(action="extract", id="source", start=start, requestId=str(uuid4()), library=store.library,
                title=info["label"], revision=info["revision"], base=info["treeVersion"], token=info["token"])


def save(store, note, text):
    store.save(note, dict(base=store.read(note)["revision"], library=store.library,
                          requestId=str(uuid4()), text=text))


def bind(store, start, kind="range"):
    anchors.bind(store, "source", dict(anchor=ANCHOR, base=1, library=store.library,
                                       start=start, end=start + 1, kind=kind))


class ExtractTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.library = Path(tmp.name) / "library"
        self.notes = self.library / "notes"
        storage.initialize(self.library, "reader", "hashed", {
            "source": ("来源", SOURCE), "target": ("目标", "卡片正文"),
            "reader": ("读者", '[整页](source.md "mc:embed")'),
        }, {NAME: IMAGE})

    def test_complete_section_moves_without_reencoding_or_moving_assets(self):
        with storage.workspace(self.library) as store:
            bind(store, 11, "section")
            info = extract.preview(store, "source", 2)
            self.assertEqual((info["start"], info["end"], info["label"], info["blocked"]), (2, 10, "示例", None))
            self.assertEqual(info["backlinks"], [dict(id="reader", title="读者", line=0,
                                                      embed=True, anchor=None, revision=1)])
            change = request(store) | {"title": " [新]*页* "}
            result = store.change_tree(change)
            child = result["id"]
            self.assertEqual(store.read(child)["text"], SECTION)
            self.assertEqual(store.read("source")["text"], PREFIX + rf"[\[新\]\*页\*]({child}.md)" + SUFFIX)
            self.assertEqual(store.notes()["notes"][-1]["parent"], "source")
            self.assertEqual(references.preview(store, child)["state"], "ok")
            self.assertEqual(store.image(NAME), IMAGE)
            with store._session() as db:
                binding = anchors.resolve(db, "source", ANCHOR)
                self.assertEqual((binding["revision"], binding["start"], binding["end"]), (2, 4, 6))
                self.assertEqual([ref["id"] for ref in references.backlinks(store, db, "target")], [child, child])
            self.assertEqual(store.change_tree(change), result)
            with self.assertRaisesRegex(Problem, "同一操作"):
                store.change_tree(change | {"title": "改名"})

    def test_preview_binds_tree_source_targets_and_incoming_links(self):
        with storage.workspace(self.library) as store:
            for note, text in (("reader", "[新入口](source.md)"), ("target", "新内容"), ("source", SOURCE + "\n")):
                with self.subTest(note=note):
                    old = request(store)
                    save(store, note, text)
                    with self.assertRaises(Problem) as caught:
                        store.change_tree(old)
                    self.assertEqual(caught.exception.status, 409)
            stale = request(store)
            store.change_tree(dict(action="create", parent="source", library=store.library,
                                   requestId=str(uuid4()), base=1, title="示例"))
            with self.assertRaisesRegex(Problem, "页面树"):
                store.change_tree(stale)
            with self.assertRaisesRegex(Problem, "同名"):
                store.change_tree(request(store))
            self.assertEqual(store.notes()["treeVersion"], 2)
            self.assertEqual(store.read("source")["text"], SOURCE + "\n")

    def test_invalid_or_unsafe_boundaries_leave_original_untouched(self):
        with storage.workspace(self.library) as store:
            for start in (True, -1, 0, 6):
                with self.assertRaises(Problem):
                    extract.preview(store, "source", start)
            for text in ('## 章节\n[嵌入](source.md "mc:embed")', "## 章节\n[入口](missing.md)",
                         "## 章节\n![图](unknown.png)", "<!--\n## 隐藏\n-->\n## 余文",
                         "## 章节\n<!--\n## 隐藏\n-->\n## 余文"):
                with self.subTest(text=text):
                    save(store, "source", text)
                    start = int(text.startswith("<!--"))
                    self.assertTrue(extract.preview(store, "source", start)["blocked"])
                    with self.assertRaises(Problem) as caught:
                        store.change_tree(request(store, start))
                    self.assertEqual(caught.exception.status, 422)
                    self.assertEqual(store.read("source")["text"], text)

    def test_protect_local_anchors_inside_and_just_before_section(self):
        with storage.workspace(self.library) as store:
            bind(store, 2, "section")
            save(store, "reader", f"[局部](source.md#mc-{ANCHOR})")
            for start in (2, 11):
                info = extract.preview(store, "source", start)
                self.assertIn("锚点", info["blocked"])
                self.assertEqual(info["backlinks"][0]["anchor"], ANCHOR)
                with self.assertRaises(Problem):
                    store.change_tree(request(store, start))
            self.assertEqual(store.read("source")["text"], SOURCE)

    def test_cannot_confirm_with_unverified_backlinks_or_missing_image(self):
        with storage.workspace(self.library) as store:
            change = request(store)
            image = self.notes / "assets" / NAME
            image.unlink()
            self.assertIn("图片", extract.preview(store, "source", 2)["blocked"])
            with self.assertRaises(Problem):
                store.change_tree(change)
            image.write_bytes(IMAGE)
            (self.notes / "reader.md").write_bytes(b"external")
            with self.assertRaisesRegex(Problem, "反链"):
                store.change_tree(change)
            self.assertEqual(store.read("source")["text"], SOURCE)

    def test_failed_staging_has_no_receipt_and_same_request_can_retry(self):
        write = storage._write

        def faulty_write(path, body):
            write(path, body[:-1] if path.name.endswith("-source.md") else body)

        with storage.workspace(self.library) as store:
            change = request(store)
            with patch("backend.storage._write", faulty_write), self.assertRaises(Problem):
                store.change_tree(change)
            with self.assertRaises(Problem) as caught:
                store.operation(change["requestId"])
            self.assertEqual(caught.exception.status, 404)
            self.assertEqual(store.read("source")["text"], SOURCE)
            result = store.change_tree(change)
            self.assertEqual(store.read(result["id"])["text"], SECTION)

    def crash(self, count):
        with storage.workspace(self.library) as store:
            bind(store, 11, "section")
            change = request(store)
        result = subprocess.run([sys.executable, "-X", "utf8", "-B", "-c",
                                 "from backend.tests.test_extract import interrupt; interrupt()",
                                 str(self.library), str(count), json.dumps(change)],
                                cwd=Path(__file__).resolve().parents[2], timeout=15)
        self.assertEqual(result.returncode, 42)
        with database.connect(self.library / database.DATABASE) as db:
            row = db.execute("SELECT * FROM operations WHERE request=?", (change["requestId"],)).fetchone()
            self.assertIsNotNone(row["pending"])
            self.assertIsNone(row["note"])
            self.assertEqual(db.execute("SELECT tree_version FROM library").fetchone()[0], 1)
            self.assertEqual(db.execute("SELECT revision FROM notes WHERE id='source'").fetchone()[0], 1)
            child = storage._created_id(row["fingerprint"])
            self.assertIsNone(db.execute("SELECT id FROM notes WHERE id=?", (child,)).fetchone())
        file = self.notes / f"{child}.md"
        self.assertEqual(file.exists(), count >= 1)
        if count >= 1:
            self.assertEqual(file.read_bytes(), SECTION.encode())
        revised = PREFIX + f"[示例]({child}.md)" + SUFFIX
        self.assertEqual((self.notes / "source.md").read_bytes(), (revised if count == 2 else SOURCE).encode())
        return change, child, revised

    def recover(self, count):
        change, child, revised = self.crash(count)
        with storage.workspace(self.library) as store:
            receipt = store.operation(change["requestId"])
            self.assertEqual(receipt, dict(id=child, action="extract", requestId=change["requestId"],
                                           treeVersion=2, library=store.library))
            self.assertEqual(store.change_tree(change), receipt)
            self.assertEqual(store.read(child)["text"], SECTION)
            self.assertEqual(store.read("source")["text"], revised)
            self.assertEqual(store.read("source")["revision"], 2)
            with store._session() as db:
                self.assertEqual(anchors.resolve(db, "source", ANCHOR)["start"], 4)
            self.assertEqual(len(store.notes()["notes"]), 4)
            self.assertFalse(list(self.notes.glob(".*.md")))

    def test_restart_before_first_publish(self):
        self.recover(0)

    def test_restart_between_child_and_source(self):
        self.recover(1)

    def test_restart_after_both_before_commit(self):
        self.recover(2)

    def assert_stopped(self):
        files = {file: file.read_bytes() for file in self.notes.glob("*.md")}
        with self.assertRaises(Problem) as caught, storage.workspace(self.library):
            self.fail("不应开放未核实的工作区")
        self.assertEqual(caught.exception.status, 503)
        self.assertEqual(files, {file: file.read_bytes() for file in self.notes.glob("*.md")})

    def test_third_content_and_missing_stage_preserve_every_other_file(self):
        _, child, _ = self.crash(0)
        for path in (self.notes / "source.md", self.notes / f"{child}.md"):
            path.write_bytes(b"external")
            self.assert_stopped()
            if path.name == "source.md":
                path.write_bytes(SOURCE.encode())
            else:
                path.unlink()
        next(self.notes.glob(".*-source.md")).unlink()
        self.assert_stopped()

    def test_corrupt_journal_after_child_keeps_source_and_stage(self):
        self.crash(1)
        with database.connect(self.library / database.DATABASE) as db, db:
            plan = json.loads(db.execute("SELECT pending FROM operations").fetchone()[0])
            plan["anchors"] = []
            db.execute("UPDATE operations SET pending=?", (json.dumps(plan),))
        self.assert_stopped()
