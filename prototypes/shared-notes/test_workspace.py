from pathlib import Path
from shutil import copytree
from tempfile import TemporaryDirectory
import unittest
from urllib.parse import unquote

from workspace import Workspace, WorkspaceError, parts


SAMPLES = Path(__file__).resolve().parent / "examples"


class SharedNotesTest(unittest.TestCase):
    def setUp(self):
        self.temp = TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name) / "samples"
        copytree(SAMPLES, self.root)
        self.workspace = Workspace(self.root)
        self.example_id = "binary32-midpoint"

    def get(self, key, kind):
        return self.workspace.resolve(self.workspace.scan(), key, kind)

    def read_example_from(self, workspace, key):
        docs = workspace.scan()
        note = workspace.resolve(docs, key, "note")
        refs = [value for kind, value in parts(note.body) if kind == "example"]
        self.assertEqual(refs, [self.example_id])
        return workspace.resolve(docs, refs[0], "example")

    def test_shared_and_local_edits_survive_reopen(self):
        first = self.get("ties-to-even", "note")
        other = self.get("precision", "note")
        example = self.read_example_from(self.workspace, first.key)
        self.workspace.save(example, "改名后的算例", "共享修订\n")
        self.workspace.save(first, first.title, first.body + "\n本篇的补充。\n")
        reopened = Workspace(self.root)
        for note in (first, other):
            shown = self.read_example_from(reopened, note.key)
            self.assertEqual((shown.title, shown.body), ("改名后的算例", "共享修订\n"))
        self.assertEqual(other.path.read_bytes(), other.raw)
        self.assertIn("本篇的补充", self.get(first.key, "note").body)

    def test_reference_tracks_moves_and_reports_absence(self):
        example = self.get(self.example_id, "example")
        folder = self.root / "改过的路径"
        folder.mkdir()
        moved = example.path.rename(folder / "改过的文件名.md")
        self.assertEqual(self.get(self.example_id, "example").path, moved)
        outside = moved.rename(self.root.parent / "暂存.md")
        # A different document can use exactly the old path and title.
        example.path.write_bytes(example.raw.replace(b"binary32-midpoint", b"other-id"))
        for note in ("precision", "ties-to-even"):
            with self.assertRaisesRegex(WorkspaceError, "找不到引用"):
                self.read_example_from(self.workspace, note)
        outside.rename(moved)
        self.assertEqual(self.read_example_from(self.workspace, "precision").path, moved)

    def test_stale_and_ambiguous_writes_preserve_current_text(self):
        base = self.get(self.example_id, "example")
        self.workspace.save(base, base.title, "先保存的修改")
        with self.assertRaisesRegex(WorkspaceError, "磁盘内容已变化"):
            self.workspace.save(base, base.title, "旧窗口的修改")
        saved = self.get(base.key, "example")
        self.assertEqual(saved.body, "先保存的修改\n")
        (self.root / "副本.md").write_bytes(saved.raw)
        with self.assertRaisesRegex(WorkspaceError, "重复"):
            self.workspace.save(saved, saved.title, "误写")
        self.assertEqual(saved.path.read_bytes(), saved.raw)

    def test_reference_in_fenced_markdown_stays_literal(self):
        body = "普通正文\n~~~text\n![[placeholder]]\n~~~\n![[binary32-midpoint]]\n尾段"
        self.assertEqual(list(parts(body)), [
            ("text", "普通正文\n~~~text\n![[placeholder]]\n~~~\n"),
            ("example", self.example_id), ("text", "尾段"),
        ])

    def test_external_links_follow_id_after_move_and_keep_other_text(self):
        first = self.get("ties-to-even", "note")
        self.assertEqual(self.workspace.linked_body(first, self.workspace.scan()), first.body)
        example = self.get(self.example_id, "example")
        folder = self.root / "资料 #1"
        folder.mkdir()
        example.path.rename(folder / "中点 (修订).md")
        updated = self.workspace.linked_body(first, self.workspace.scan())
        self.assertIn('[查看中点算例](资料 #1/中点 (修订).md "cloud:example binary32-midpoint")',
                      unquote(updated))
        self.assertNotIn("(资料 #", updated)
        self.assertEqual(list(parts(updated)), list(parts(first.body)))
        self.workspace.save(first, first.title, updated)
        reread = self.get(first.key, "note")
        self.assertEqual(self.workspace.linked_body(reread, self.workspace.scan()), reread.body)

    def test_legacy_reference_upgrade_is_explicit_and_limited_to_resolved_links(self):
        note = self.get("precision", "note")
        literal = "~~~md\n![[binary32-midpoint]]\n~~~\n    ![[binary32-midpoint]]\n"
        self.workspace.save(note, note.title, literal + "![[missing]]\n![[binary32-midpoint]]\n")
        base = self.get(note.key, "note")
        revised = self.workspace.linked_body(base, self.workspace.scan())
        self.assertTrue(revised.startswith(literal + "![[missing]]\n"))
        self.assertIn('[查看共享算例](算例/中点.md "cloud:example binary32-midpoint")', unquote(revised))
        self.assertEqual(base.path.read_bytes(), base.raw)

    def test_external_edits_reach_both_notes_and_ordinary_links_stay_links(self):
        example = self.get(self.example_id, "example")
        example.path.write_text(example.raw.decode("utf-8") + "\n在外部编辑器保存的修改。\n",
                                encoding="utf-8")
        for key in ("ties-to-even", "precision"):
            self.assertIn("在外部编辑器保存的修改", self.read_example_from(self.workspace, key).body)
        ordinary = "[阅读背景](另一篇.md)\n"
        self.assertEqual(list(parts(ordinary)), [("text", ordinary)])


if __name__ == "__main__":
    unittest.main()
