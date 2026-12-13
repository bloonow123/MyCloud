"""Only synthetic, disposable Markdown files are used by these tests."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Event
import unittest
from unittest.mock import patch
from uuid import uuid4

from backend.storage import Problem, initialize, workspace


class SearchTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / "library"
        initialize(self.root, "reader", "hash", {
            "a": ("命令速查", "# Linux\r\n## ss 与监听端口\r\n`ss -lnt`\r\n"
                  "```sh\n## 示例而非真标题\n```\n命中 `x_y%`，含 \"引号\"。\n"
                  "## C++\n在调用栈中查找。\n## 问题\nabc OR def\n## 问题\n另一个 abc"),
            "b": ("Linux", "abc\n"),
        })
        self.store = self.enterContext(workspace(self.root))

    def save(self, text):
        return self.store.save("a", dict(library=self.store.library, requestId=str(uuid4()), base=1, text=text))

    def test_literal_search_locates_sections_and_ignores_fenced_headings(self):
        store = self.store
        self.assertEqual([n["line"] for n in store.search("lINuX")["results"]], [0, 1])
        for query, line in [("监听端口", 2), ("ss", 2), ("-LNT", 3), ("x_y%", 7),
                            ('"引号"', 7), ("c++", 8), ("栈", 9), ("abc OR def", 11)]:
            with self.subTest(query=query):
                result = store.search(query)
                self.assertFalse(result["partial"])
                hit, = result["results"]
                self.assertEqual((hit["id"], hit["line"]), ("a", line))
                self.assertIn(query.lower(), hit["snippet"].lower())
                if line == 7:
                    self.assertEqual(hit["heading"], "ss 与监听端口")
        self.assertEqual(store.search("abc OR missing")["results"], [])

    def test_paging_with_repeated_headings_does_not_bury_other_pages(self):
        store = self.store
        first = store.search("abc", limit=2)
        self.assertEqual([n["id"] for n in first["results"]], ["a", "b"])
        second = store.search("abc", first["next"], 2)
        self.assertIsNone(second["next"])
        combined = first["results"] + second["results"]
        self.assertEqual(combined, store.search("abc")["results"])
        self.assertEqual([n["line"] for n in combined if n["id"] == "a"], [11, 13])

    def test_only_changed_pages_are_reread_and_rebuild_keeps_receipts(self):
        store = self.store
        store.search("监听端口")
        with patch.object(store, "_document", wraps=store._document) as read:
            store.search("linux")
            read.assert_not_called()
            receipt = self.save("# 更新\n最新内容")
            self.assertEqual(store.search("监听端口")["results"], [])
            self.assertEqual(store.search("最新内容")["results"][0]["revision"], 2)
            self.assertEqual([call.args[1] for call in read.call_args_list], ["a"])
        create = dict(library=store.library, requestId=str(uuid4()), base=1,
                      action="create", parent="a", title="空白页")
        child = store.change_tree(create)
        self.assertEqual(store.search("空白页")["results"][0]["id"], child["id"])
        rename = dict(library=store.library, requestId=str(uuid4()), base=2,
                      action="rename", id="a", title="新名称")
        store.change_tree(rename)
        self.assertEqual(store.search("命令速查")["results"], [])
        before = store.notes()
        self.assertEqual(store.rebuild_search(), dict(library=store.library, count=3, partial=False))
        self.assertEqual(store.search("新名称")["results"][0]["revision"], 2)
        self.assertEqual(store.notes(), before)
        for previous in (receipt, child):
            self.assertEqual(store.operation(previous["requestId"]), previous)

    def test_damaged_replacement_does_not_leave_stale_hits(self):
        store = self.store
        store.search("监听端口")
        self.save("最新内容")
        path = self.root / "notes/a.md"
        path.write_bytes(b"foreign")
        result = store.search("监听端口")
        self.assertTrue(result["partial"])
        self.assertEqual(result["results"], [])
        self.assertEqual(store.search("foreign")["results"], [])
        self.assertTrue(store.rebuild_search()["partial"])
        self.assertEqual(path.read_bytes(), b"foreign")
        path.write_bytes("最新内容".encode())
        result = store.search("最新内容")
        self.assertFalse(result["partial"])
        self.assertEqual(result["results"][0]["revision"], 2)

    def test_bound_short_scans_without_hiding_titles(self):
        with patch("backend.search.SHORT_SCAN_LIMIT", 1):
            self.assertTrue(self.store.search("栈")["partial"])
            self.assertEqual(self.store.search("Li")["results"][0]["title"], "Linux")
            self.assertFalse(self.store.search("调用栈")["partial"])
        for args in [("",), ("\x00",), ("a" * 129,), ("abc", -1), ("abc", 0, 51)]:
            with self.assertRaises(Problem):
                self.store.search(*args)

    def test_save_during_rebuild_does_not_wait_or_mix_revisions(self):
        store = self.store
        reading, release = Event(), Event()
        read = store.index_sources

        def blocked(ids):
            reading.set()
            release.wait(5)
            return read(ids)

        with patch.object(store, "index_sources", blocked), ThreadPoolExecutor() as pool:
            rebuild = pool.submit(store.rebuild_search)
            try:
                self.assertTrue(reading.wait(2))
                self.assertTrue(store.search("监听端口")["partial"])
                pool.submit(self.save, "最新内容").result(timeout=2)
            finally:
                release.set()
            self.assertTrue(rebuild.result()["partial"])
            self.assertEqual(pool.submit(store.search, "最新内容").result()["results"][0]["revision"], 2)
            self.assertEqual(store.search("监听端口")["results"], [])
