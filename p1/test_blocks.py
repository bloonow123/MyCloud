import unittest

from blocks import plain_lines, target


class BlockTests(unittest.TestCase):
    def test_page_and_range_use_lf_and_exclusive_end(self):
        text = "甲\n𠀀\u2028乙\n丙\n"
        self.assertEqual(target(text, "page", 0, 0), (0, 4))
        self.assertEqual(target(text, "range", 1, 2), (1, 2))
        for kind, start, end in (("range", 2, 2), ("range", -1, 1), ("range", 0, 5),
                                 ("range", True, 2), ("other", 0, 1), ("section", 1, 2)):
            with self.subTest(kind=kind, start=start, end=end), self.assertRaises(ValueError):
                target(text, kind, start, end)

    def test_section_tracks_structure_not_the_first_matching_title(self):
        text = "# 入口\n## 示例\n第一段\n\n## 示例\n### 子节\n第二段\n\n# 结尾\n"
        self.assertEqual(target(text, "section", 1, 2), (1, 3))
        self.assertEqual(target(text, "section", 4, 5), (4, 7))
        self.assertEqual(target(text.replace("第二段", "第二段\n补写"), "section", 4, 7), (4, 8))
        self.assertEqual(target(text, "section", 8, 9), (8, 9))

    def test_literal_blocks_hide_titles_and_pseudo_references(self):
        text = ("# 标题\n````md\n# 伪标题\n```\n<!-- anchor -->\n`````\n"
                "$$\n# 公式内容\n[链接](doc.md)\n$$\n    <!-- 缩进 -->\n正文\n# 标题")
        self.assertEqual(plain_lines(text), {0, 11, 12})
        self.assertEqual(target(text, "section", 0, 1), (0, 12))
        self.assertEqual(target(text, "element", 3, 4), (1, 6))
        self.assertEqual(target(text, "element", 8, 9), (6, 10))
        self.assertEqual(target(text, "range", 4, 7), (1, 10))
        for start in (2, 7):
            with self.assertRaises(ValueError):
                target(text, "section", start, start + 1)

    def test_complete_elements_and_unchanged_neighbours(self):
        for source in ("~~~python\npass\n~~~", "$$x^2$$", "![示例](a(2).png)",
                       "|甲|乙|\n|:-|-:|\n|x|y|", "x \\| y | z\n---|---\n1|2\n3|4"):
            text = f"前\n{source}\n后"
            end = 1 + len(source.split("\n"))
            with self.subTest(source=source):
                self.assertEqual(target(text, "range", 0, 1), (0, 1))
                self.assertEqual(target(text, "range", end, end + 1), (end, end + 1))
                for i in range(1, end):
                    self.assertEqual(target(text, "element", i, i + 1), (1, end))
                    self.assertEqual(target(text, "range", i, i + 1), (1, end))

    def test_new_table_row_and_invalid_separator(self):
        table = "|列|值|\n|---|---|\n|a|1|"
        self.assertEqual(target(table, "element", 2, 3), (0, 3))
        self.assertEqual(target(table + "\n|b|2|", "element", 2, 3), (0, 4))
        with self.assertRaises(ValueError):
            target(table.replace("|---|---|", "|---|"), "element", 0, 1)

    def test_unclosed_fence_does_not_turn_examples_into_real_anchors(self):
        for mark in ("~~~", "```", "$$"):
            text = f"# 正文\n{mark}\n<!-- anchor -->\n# 假标题"
            self.assertEqual(plain_lines(text), {0})
            self.assertEqual(target(text, "range", 0, 1), (0, 1))
            for kind, start in (("section", 0), ("range", 2), ("element", 1)):
                with self.subTest(mark=mark, kind=kind), self.assertRaises(ValueError):
                    target(text, kind, start, start + 1)
