"""Saved references use one disposable, content-addressed workspace per test."""
from hashlib import sha256
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from uuid import uuid4

from backend import anchors, references
from backend.database import Problem
from backend.references import backlinks, preview
from backend.storage import initialize, workspace


KEY = "b" * 32
IMAGE = b"GIF89a" + bytes(32)
NAME = sha256(IMAGE).hexdigest() + ".gif"
PICTURE = f"![图](assets/{NAME})"


def embed(page, anchor=""):
    suffix = f"#mc-{anchor}" if anchor else ""
    return f'[算例]({page}.md{suffix} "mc:embed")'


class ReferenceTests(unittest.TestCase):
    def library(self, **sources):
        directory = self.enterContext(TemporaryDirectory())
        self.root = Path(directory) / "library"
        notes = {key: (key.upper(), value) for key, value in sources.items()}
        initialize(self.root, "user", "hashed", notes, {NAME: IMAGE})
        self.store = self.enterContext(workspace(self.root))

    def save(self, note, text, **options):
        return self.store.save(note, dict(library=self.store.library, requestId=str(uuid4()),
                                          base=self.store.read(note)["revision"], text=text, **options))

    def inbound(self, note):
        with self.store._session() as db:
            return backlinks(self.store, db, note)

    def test_backlinks_are_occurrences_not_heuristic_mentions(self):
        link = "[条目](middle.md)"
        chosen = embed("middle", KEY)
        quoted = r"[带\[括号\]](middle.md)"
        self.library(middle="示例", source="\n".join([
            f"{link} 与 {quoted}", f"  {chosen} ", f"前缀 {chosen}",
            f"`{link}` 与 ``{link}``", f"<!-- {link} -->", "  <!--", chosen, "-->",
            "```md", link, chosen, "```", "    " + link, "$$", link, "$$",
            "\\" + link, "!" + link, "普通文字 middle.md", f"`{link}` {link}",
        ]))
        rows = self.inbound("middle")
        self.assertEqual([(r["line"], r["anchor"], r["embed"]) for r in rows],
                         [(0, None, False), (0, None, False), (1, KEY, True), (2, KEY, False), (19, None, False)])
        self.assertTrue(all((r["title"], r["id"], r["revision"]) == ("SOURCE", "source", 1) for r in rows))
        self.save("source", "已删除入口")
        self.assertEqual(self.inbound("middle"), [])
        self.assertEqual(self.store.read("middle")["text"], "示例")

    def test_corrupt_candidate_refuses_to_report_empty_backlinks(self):
        self.library(a="甲", b="乙")
        (self.root / "notes/b.md").write_text("第三种内容", encoding="utf-8")
        with self.assertRaises(Problem) as error:
            self.inbound("a")
        self.assertEqual(error.exception.status, 503)
        self.assertEqual(preview(self.store, "b")["state"], "incomplete")

    def test_nested_label_literal_math_and_link_titles(self):
        self.library(a='[数组 [0]](b.md "提示")\n$[x](b.md)$\n[数组 [1]](b.md "mc:embed")', b="内容")
        self.assertEqual([(r["line"], r["embed"]) for r in self.inbound("b")], [(0, False), (2, True)])
        self.assertEqual(preview(self.store, "a")["parts"][-1]["embed"]["id"], "b")

    def test_nested_branches_reuse_the_target_and_preserve_source_lines(self):
        source = "序言\r\n" + embed("b") + "\r\n" + embed("b") + "\r\n结尾\r\n"
        self.library(a=source, b="甲\n\n" + embed("c") + "\n乙", c="中点\n" + PICTURE)
        original = self.store.notes()
        root = preview(self.store, "a")
        self.assertEqual(root["state"], "ok")
        self.assertEqual([part["embed"]["id"] for part in root["parts"] if "embed" in part], ["b", "b"])
        result = preview(self.store, "a", detach=root["token"])
        block = "甲\n\n中点\n" + PICTURE + "\n乙"
        self.assertEqual(result["text"], f"序言\n{block}\n{block}\n结尾\n")
        self.assertEqual(self.store.notes(), original)
        self.assertEqual(self.store.read("a")["text"], source)
        self.assertEqual(self.store.image(NAME), IMAGE)

        self.save("c", "新版本")
        with self.assertRaises(Problem) as error:
            preview(self.store, "a", detach=root["token"])
        self.assertEqual(error.exception.status, 409)
        updated = preview(self.store, "a")
        self.assertEqual(preview(self.store, "a", detach=updated["token"])["text"].count("新版本"), 2)

    def test_anchor_resolves_only_its_own_revision_and_rejects_old_confirmation(self):
        self.library(a=embed("b", KEY), b="说明\n中点\n末尾\n" + embed("missing"))
        anchors.bind(self.store, "b", dict(library=self.store.library, anchor=KEY, base=1,
                                            kind="range", start=1, end=2))
        first = preview(self.store, "a")
        child = first["parts"][0]["embed"]
        self.assertEqual((child["start"], child["end"], child["parts"]), (1, 2, [{"text": "中点"}]))
        self.assertEqual(preview(self.store, "b", "f" * 32)["state"], "missing")
        self.save("b", "前言\n" + self.store.read("b")["text"],
                  edits=[{"from": 0, "to": 0, "insert": "前言\n"}])
        with self.assertRaises(Problem) as error:
            preview(self.store, "a", detach=first["token"])
        self.assertEqual(error.exception.status, 409)
        moved = preview(self.store, "b", KEY)
        self.assertEqual((moved["start"], moved["end"], moved["revision"]), (2, 3, 2))
        self.assertEqual(moved["parts"], [{"text": "中点"}])

    def test_missing_cycle_or_truncation_cannot_be_converted(self):
        self.library(a=embed("b") + "\n" + embed("c"), b=embed("a"), c="正文",
                     d=embed("lost"), e=" ", f=embed("c") + "\n" + embed("c"))
        root = preview(self.store, "a")
        self.assertEqual(root["state"], "incomplete")
        self.assertEqual(root["parts"][0]["embed"]["parts"][0]["embed"]["state"], "cycle")
        self.assertEqual(root["parts"][-1]["embed"]["state"], "ok")
        self.assertEqual(preview(self.store, "d")["parts"][0]["embed"]["state"], "missing")
        for note in ("a", "d", "e", "lost"):
            self.assertIsNone(preview(self.store, note)["token"])
            with self.assertRaises(Problem):
                preview(self.store, note, detach="not-confirmed")
        for limit, value in [("MAX_DEPTH", 1), ("MAX_NODES", 2), ("MAX_CHARS", 1)]:
            with self.subTest(limit=limit), patch.object(references, limit, value):
                limited = preview(self.store, "f")
                self.assertIsNone(limited["token"])
                with self.assertRaises(Problem):
                    preview(self.store, "f", detach="old")

    def test_removing_comment_boundaries_cannot_reactivate_embeds_or_unverified_images(self):
        source = f"<!--\n{embed('b')}\n{PICTURE}\n![未上传](assets/{'0' * 64}.png)\n-->"
        self.library(a=source, b="算例", c=embed("a", KEY))
        page = preview(self.store, "a")
        self.assertEqual(preview(self.store, "a", detach=page["token"])["text"], source)
        for line, key in enumerate((KEY, "d" * 32, "e" * 32), 1):
            anchors.bind(self.store, "a", dict(library=self.store.library, anchor=key, base=1,
                                                kind="range", start=line, end=line + 1))
            excerpt = preview(self.store, "a", key)
            self.assertEqual(excerpt["state"], "incomplete")
            self.assertIsNone(excerpt["token"])
            with self.assertRaises(Problem):
                preview(self.store, "a", key, detach=page["token"])
        self.assertEqual(preview(self.store, "c")["state"], "incomplete")
        self.assertIsNone(preview(self.store, "c")["token"])

    def test_assets_are_reverified_and_code_examples_remain_literal(self):
        external = "![图](../outside.png)"
        sample = f"```\n{external}\n{embed('a')}\n```\n`{external}`"
        self.library(a=PICTURE, b=embed("a"), c=external, d=sample)
        self.assertEqual(preview(self.store, "d")["parts"], [{"text": sample}])
        self.assertEqual(preview(self.store, "d")["state"], "ok")
        self.assertEqual(preview(self.store, "c")["state"], "incomplete")
        token = preview(self.store, "b")["token"]
        self.assertTrue(token)
        (self.root / "notes/assets" / NAME).write_bytes(b"unrelated")
        self.assertIsNone(preview(self.store, "b")["token"])
        with self.assertRaises(Problem) as error:
            preview(self.store, "b", detach=token)
        self.assertEqual(error.exception.status, 422)
