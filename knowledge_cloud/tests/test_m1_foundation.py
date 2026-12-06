import codecs
from contextlib import closing
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from knowledge_cloud.db import Database
from knowledge_cloud.markdown_store import (
    atomic_write_bytes, locate_quote_in_text, normalize_lf, parse_markdown,
    rewrite_transclusion_links, safe_resolve, scan_markdown_lines, semantic_chunks, writer_lock,
)
from knowledge_cloud.models import (
    CloudError, normalize_search_text, now_ts, parse_pipe_strings, require, sha256_bytes,
    sha256_text, uid, unique,
)


def raw_crlf(text):
    return codecs.BOM_UTF8 + text.replace("\n", "\r\n").encode()


class MarkdownTests(unittest.TestCase):
    def test_utilities_and_event_clock(self):
        zone = timezone(timedelta(hours=8))
        before = datetime.now(zone) - timedelta(milliseconds=1)
        stamp = now_ts()
        self.assertRegex(stamp, r"^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d{3}$")
        self.assertLessEqual(before, datetime.fromisoformat(stamp).replace(tzinfo=zone))
        self.assertLessEqual(datetime.fromisoformat(stamp).replace(tzinfo=zone), datetime.now(zone))
        self.assertNotEqual(uid("doc"), uid("doc"))
        self.assertEqual(sha256_bytes("栈".encode()), sha256_text("栈"))
        self.assertEqual(unique([2, 1, 2]), [2, 1])
        self.assertEqual(parse_pipe_strings(" A | | B | A"), ["A", "B"])
        self.assertEqual(normalize_search_text("Ｃ＋＋ --FLAG"), "c++ --flag")
        with self.assertRaises(CloudError) as exc:
            require(False, "冲突", 409)
        self.assertEqual(exc.exception.status, 409)

    def test_lf_coordinates_preserve_every_character(self):
        source = "\n# 🛰️\n注释\u2028仍在同一行\n\n###### 结尾"
        lf, bom, crlf = normalize_lf(raw_crlf(source))
        self.assertEqual((lf, bom, crlf), (source, True, True))
        self.assertEqual(normalize_lf(b"a\rb"), ("a\nb", False, False))
        doc = parse_markdown("样例.md", raw_crlf(source))
        lines = list(scan_markdown_lines(lf))
        self.assertEqual(len(lines), 5)
        self.assertEqual("".join(l.text for l in lines), source)
        for sec in doc.sections:
            self.assertEqual(source[sec.raw_start:sec.raw_end],
                             "".join(l.text for l in lines[sec.line_start:sec.line_end]))
        self.assertEqual(doc.sections[-1].heading_path, ["🛰️", "结尾"])
        self.assertEqual(doc.sections[-1].level, 6)
        self.assertEqual(doc.sections[1].body_sha256, sha256_text("注释\u2028仍在同一行"))

    def test_explicit_document_and_scoped_metadata(self):
        source = """<!-- cloud:note linux -->

# 手册

<!-- cloud:topics 系统 | 网络 -->
<!-- cloud:aliases 命令集 | 工具 -->

<!-- cloud:point port -->
## 端口
<!-- cloud:topics 运维 -->
<!-- cloud:aliases 套接字 -->
正文

### 详情
内容
<!-- cloud:section proof -->
## 核验
结束
"""
        doc = parse_markdown("other.md", source.encode())
        self.assertEqual((doc.kind, doc.explicit_key, doc.title), ("note", "linux", "手册"))
        self.assertEqual(doc.topics, ["系统", "网络"])
        self.assertEqual(doc.aliases, ["命令集", "工具"])
        self.assertEqual([s.role for s in doc.sections], ["doc", "point", "heading", "section"])
        _, point, child, sibling = doc.sections
        self.assertEqual((point.section_key, point.explicit_key, point.aliases), ("@port", "port", ["套接字"]))
        self.assertEqual((point.topics, child.topics, sibling.topics), (["运维"], ["运维"], ["系统", "网络"]))
        self.assertEqual(child.heading_path, ["手册", "端口", "详情"])
        self.assertEqual(sibling.section_key, "@proof")
        multi = parse_markdown("并列.md", source.replace("## 核验", "# 核验").encode())
        self.assertEqual(multi.title, "并列")
        self.assertEqual([s.title for s in multi.sections if s.level == 1], ["手册", "核验"])
        self.assertEqual(multi.topics, ["未归类"])
        example = parse_markdown("a.md", b"<!-- cloud:example x -->\n# Example")
        self.assertEqual((example.kind, example.title), ("example", "Example"))
        delayed = parse_markdown("a.md", b"<!-- cloud:note x -->\nprose\n# Example")
        self.assertEqual((delayed.title, delayed.sections[-1].title), ("a", "Example"))

    def test_ordinary_tree_and_scope_after_anchor(self):
        content = """<!-- cloud:topics 默认 -->
# 甲

<!-- cloud:point first -->
<!-- cloud:topics 子类 -->
<!-- cloud:aliases 甲别名 -->
正文
## 乙
<!-- cloud:topics 深层 -->
### 丙
## 丁
# 戊
"""
        path = "编程示例/并行示例/并行架构样例.md"
        doc = parse_markdown(path, content.encode())
        self.assertEqual((doc.kind, doc.explicit_key, doc.title), ("note", None, "并行架构样例"))
        self.assertEqual([s.topics for s in doc.sections],
                         [["默认"], ["子类"], ["深层"], ["深层"], ["子类"], ["默认"]])
        self.assertEqual(doc.sections[1].aliases, ["甲别名"])
        self.assertEqual(doc.sections[1].role, "point")
        self.assertEqual(doc.sections[3].heading_path, ["甲", "乙", "丙"])
        self.assertEqual(parse_markdown(path, b"# Test").topics, ["编程示例 / 并行示例"])
        self.assertEqual(parse_markdown("a.md", b"").sections[0].raw_end, 0)

    def test_fences_formulas_and_indents_are_literal(self):
        fake = '# 假标题\n<!-- cloud:point fake -->\n<!-- cloud:topics 错 -->\n![[bad]] ![x](bad.png)\n'
        fence = chr(96) * 4
        source = ("# 真标题\n正文\n   " + fence + "python\n" + fake + fence[:3] + "\n" + fake +
                  fence + " trailing\n" + fake + fence + "\n~~~\n" + fake + "~~~\n$$\n" + fake + "$$\n" +
                  "".join("    " + line for line in fake.splitlines(True)) +
                  "\t# 假标题\n" + chr(96) + "![[hidden]]" + chr(96) + "\n![[real]]\n")
        doc = parse_markdown("a.md", source.encode())
        self.assertEqual([s.title for s in doc.sections], ["a", "真标题"])
        self.assertEqual(doc.sections[-1].topics, ["未归类"])
        self.assertEqual([r.key for r in doc.transclusions], ["real"])
        self.assertEqual(doc.assets, [])
        self.assertEqual(doc.lf_text, source)
        self.assertEqual(list(scan_markdown_lines("~~~\n$$\n# hidden"))[-1].kind, "fence")

    def test_inline_links_assets_and_minimal_rewrite(self):
        source = ("🙂 [解释](<old name.md> 'cloud:source @proof') and ![[ex]]\n"
                  '[算例](ok.md "cloud:example ex")  [源文](old "cloud:source doc")\n'
                  '![图](<a.assets/a (1).png>) <img alt="src=x" data-src="bad" src="a.assets/z.jpg" />\n'
                  '![http](HTTPS://x/y) ![net](//x/y) ![d](data:a) ![abs](C:/secret)\n'
                  '~~~\n![[ex]]\n~~~\n')
        doc = parse_markdown("a.md", source.encode())
        self.assertEqual([(r.kind, r.key) for r in doc.transclusions],
                         [("source", "@proof"), ("example", "ex"), ("example", "ex"), ("source", "doc")])
        self.assertEqual([a.src for a in doc.assets], ["a.assets/a (1).png", "a.assets/z.jpg"])
        self.assertEqual(source[doc.transclusions[0].raw_start:doc.transclusions[0].raw_end],
                         "[解释](<old name.md> 'cloud:source @proof')")
        fixed = rewrite_transclusion_links(source, Path("notes/a.md"),
                                          {("source", "@proof"): Path("proof/a b.md"),
                                           ("example", "ex"): Path("notes/ok.md")})
        self.assertEqual(fixed, source.replace("<old name.md>", "../proof/a%20b.md")
                         .replace("and ![[ex]]", 'and [查看共享算例](ok.md "cloud:example ex")'))

    def test_chunks_cover_source_and_keep_atomic_blocks(self):
        blocks = ["~~~py\n" + "x\n"*40 + "~~~\n", "$$\n" + "秩\n"*50 + "$$\n",
                  "~~~\na\n~~~\n", "~~~\nb\n~~~\n"]
        text = "# 甲\n\n段落\n\n|a|b|\n|--|--|\n|1|2|\n" + "".join(blocks) + "# 乙\n结尾"
        doc = parse_markdown("test.md", text.encode())
        chunks = semantic_chunks(text, doc.sections, 18, 28)
        self.assertEqual("".join(c["text"] for c in chunks), text)
        self.assertEqual([c["text"] for c in chunks if c["oversized"]], blocks[:2])
        self.assertTrue(all(any(block in c["text"] for c in chunks) for block in blocks))
        self.assertTrue(any("|a|b|\n|--|--|\n|1|2|" in c["text"] for c in chunks))
        lines = text.splitlines(keepends=True)
        for c in chunks:
            self.assertEqual(text[c["raw_start"]:c["raw_end"]], c["text"])
            self.assertEqual("".join(lines[c["line_start"]:c["line_end"]]), c["text"])
        with self.assertRaises(CloudError):
            semantic_chunks(text, doc.sections, 30, 20)

    def test_quote_context_occurrence_and_overlaps(self):
        self.assertEqual(locate_quote_in_text("aaaa", "aaa")[0], "ambiguous")
        self.assertEqual(locate_quote_in_text("aaaa", "aaa", occurrence=1),
                         ("ok", [dict(raw_start=1, raw_end=4)]))
        self.assertEqual(locate_quote_in_text("abc axc", "c", prefix="ax")[1][0]["raw_start"], 6)
        self.assertEqual(locate_quote_in_text("x", "z"), ("missing", []))
        self.assertEqual(locate_quote_in_text("x", ""), ("missing", []))


PERSISTENT = ("settings", "documents", "anchors", "nodes", "node_refs", "edges", "edge_notes",
              "findings", "finding_evidence", "studies", "runs", "migrations", "migration_reads",
              "migration_items", "assets_manifest")


class DatabaseTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.db = Database(self.root)

    def write(self, path, data):
        path = self.root / path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data.encode() if isinstance(data, str) else data)
        return path

    def rows(self, query, *args):
        with closing(self.db.connect()) as con:
            return [dict(r) for r in con.execute(query, args)]

    def record(self, table, column, value):
        rows = self.rows(f"SELECT * FROM {table} WHERE {column}=?", value)
        self.assertEqual(len(rows), 1)
        return rows[0]

    def persistent(self):
        return {t: self.rows(f"SELECT * FROM {t} ORDER BY rowid") for t in PERSISTENT}

    def test_golden_chain_move_edit_rebuild_and_ambiguous_evidence(self):
        sentence = "先核对套接字归属。"
        command = "| 监听端口 | ss -lntp |"
        text = ("# 前言\n" + "这是一段独立生成的长文。🙂\n\n"*1400 +
                "# TCP 排查\n| 场景 | 命令 |\n|---|---|\n" + command +
                "\n\n- " + sentence + "\n- 查看输出中的进程号。\n\n$$\nA=B\n$$\n"
                "![输出](手册.assets/输出.png)\n# 附录\n索引结束。\n")
        raw = raw_crlf(text)
        path = self.write("手册.md", raw)
        image = self.write("手册.assets/输出.png", b"\x89PNG\r\n\x1a\nfixture")
        self.assertEqual(self.db.sync_workspace()["indexed"], 1)
        result = self.db.search("监听端口 ss")
        self.assertEqual(result.total, 1)
        hit = result.snippets[0]
        self.assertIn(command, hit.snippet)
        self.assertEqual(hit.heading_path, ["TCP 排查"])
        self.assertEqual(len(self.rows("SELECT * FROM nodes")), 1)
        doc_node = self.rows("SELECT node_id FROM nodes")[0]["node_id"]
        anchor = self.db.ensure_anchor(hit.doc_id, hit.section_key, quote=sentence, revision=hit.revision)
        self.assertEqual(self.db.ensure_anchor(hit.doc_id, hit.section_key, quote=sentence), anchor)
        sec_anchor = self.db.ensure_anchor(hit.doc_id, hit.section_key)
        point = self.db.create_or_update_node("判断谁在监听", anchor_ids=[sec_anchor, anchor])
        edge = self.db.create_or_update_edge(doc_node, point, question="如何验证进程？", gray=False,
                                            anchor_ids=[anchor])
        finding = self.db.create_finding("已实测，保留原判断。", [anchor])
        self.assertEqual(path.read_bytes(), raw)

        folder = self.root / "网络"
        folder.mkdir()
        moved = path.rename(folder / path.name)
        image.parent.rename(folder / image.parent.name)
        report = self.db.sync_workspace()
        self.assertEqual(report["identities"]["网络/手册.md"], "unique_moved_hash")
        self.assertEqual(moved.read_bytes(), raw)
        # The rename is observed before editing this unkeyed document.
        new_text = text.replace("# 前言\n", "# 前言\n" + sentence + "\n").replace("# TCP 排查", "# TCP 排查笔记")
        moved.write_bytes(raw_crlf(new_text))
        self.db.sync_workspace()
        self.assertEqual(self.db.search("监听端口 ss").snippets[0].doc_id, hit.doc_id)
        quote_anchor = self.record("anchors", "anchor_id", anchor)
        self.assertEqual((quote_anchor["status"], quote_anchor["raw_start"]), ("ok", new_text.rindex(sentence)))
        self.assertEqual(self.record("anchors", "anchor_id", sec_anchor)["status"], "ok")
        self.assertEqual(json.loads(quote_anchor["heading_path"]), ["TCP 排查笔记"])
        self.db.set_setting("核验", {"状态": True})
        with self.db.transaction() as con:
            stamp = now_ts()
            con.execute("INSERT INTO studies VALUES ('study',?,?, '{}')", (point, stamp))
            con.execute("INSERT INTO runs VALUES ('run','巡查','已完成',?,'{}')", (stamp,))
            con.execute("UPDATE findings SET run_id='run' WHERE finding_id=?", (finding,))
            con.execute("INSERT INTO migrations VALUES ('migration','待审',?,'{}')", (stamp,))
            con.execute("INSERT INTO migration_reads VALUES ('read','migration','样例.md',?,'{}')",
                        (sha256_bytes(raw),))
            con.execute("INSERT INTO migration_items VALUES ('item','migration','样例.md','已读','{}')")
        before = self.persistent()
        with self.db.transaction() as con:
            for table in ("shared_refs_idx", "fts_sections", "sections_idx", "index_meta"):
                con.execute(f"DELETE FROM {table}")
        self.assertEqual(self.db.search("监听端口 ss").total, 0)
        self.assertEqual(self.db.rebuild_derived_indexes(), {"indexed": 1})
        self.assertEqual(self.persistent(), before)
        rebuilt = self.db.search("监听端口 ss").snippets[0]
        self.assertEqual(rebuilt.doc_id, hit.doc_id)
        self.assertIn(command, rebuilt.snippet)
        self.assertEqual(new_text[rebuilt.raw_start:rebuilt.raw_end], rebuilt.snippet)
        self.assertEqual(self.record("finding_evidence", "finding_id", finding)["anchor_id"], anchor)
        self.assertEqual(self.record("edge_notes", "edge_id", edge)["anchor_id"], anchor)
        self.assertEqual(moved.read_bytes(), raw_crlf(new_text))

        # Clone both flanks verbatim in the same section, then remove all occurrences.
        pos = new_text.rindex(sentence)
        duplicate = new_text[pos-48:pos+len(sentence)+48]
        repeated = new_text.replace("# 附录", "\n" + duplicate + "\n# 附录")
        self.write(moved, raw_crlf(repeated))
        self.db.sync_workspace()
        unresolved = self.record("anchors", "anchor_id", anchor)
        self.assertEqual(unresolved["status"], "ambiguous")
        self.assertEqual(len(json.loads(unresolved["candidates"])), 2)
        self.assertEqual(moved.read_bytes(), raw_crlf(repeated))
        self.write(moved, raw_crlf(repeated.replace(sentence, "")))
        self.db.sync_workspace()
        self.assertEqual(self.record("anchors", "anchor_id", anchor)["status"], "missing")
        self.assertEqual(self.record("findings", "finding_id", finding)["judgment"], "已实测，保留原判断。")
        self.assertEqual(self.record("edges", "edge_id", edge)["gray"], 0)
        self.assertEqual(self.record("nodes", "node_id", point)["title"], "判断谁在监听")
        self.assertEqual(self.rows("PRAGMA foreign_key_check"), [])

    def test_hybrid_search_topics_graph_and_paging(self):
        source = """# 字母
class class class
# 命令
<!-- cloud:topics 网络 -->
监听端口
| 操作 | 命令 |
|----|----|
| 检查 | ss -ln |
第二个长词 Ｃ＋＋ --flag
# 数学
栈和秩属于两个概念。
# 另一段
第二个长词只在这里
"""
        self.write("混合.md", source)
        self.db.sync_workspace()
        for query, title in [("栈", "数学"), ("秩", "数学"), ("ss", "命令"), ("监听端口", "命令"),
                             ("监听端口 ss", "命令"), ("C++", "命令"), ("--flag", "命令"),
                             ("监听端口 第二个长词", "命令")]:
            with self.subTest(query=query):
                self.assertEqual(self.db.search(query).snippets[0].title, title)
        self.assertEqual(self.db.search("ss").total, 2)
        self.assertEqual(self.db.search("ss", "网络").total, 1)
        self.assertEqual(self.db.search("ss", "未归类").snippets[0].title, "字母")
        self.assertEqual(self.db.search("监听端口 秩").total, 0)
        hit = self.db.search("Ｃ＋＋").snippets[0]
        self.assertEqual([hit.snippet[a:b] for a,b in hit.match_ranges], ["Ｃ＋＋"])
        anchor = self.db.ensure_anchor(hit.doc_id, hit.section_key, quote="ss -ln")
        node = self.db.create_or_update_node("灰点", topics=["网络"], aliases=["旧别名"],
                                             old_questions=["当时的问题"], context="尚待验证", gray=True)
        other = self.db.create_or_update_node("另一点")
        edge = self.db.create_or_update_edge(node, other, question="灰线成因", anchor_ids=[anchor])
        for query in ("旧别名", "当时的问题", "尚待验证"):
            res = self.db.search(query, "网络", limit=0)
            self.assertEqual((res.node_ids, res.snippets), ([node], []))
        self.assertEqual(self.db.search("灰线成因").edge_ids, [edge])
        self.assertEqual(self.db.search("ss -ln", topic="网络").edge_ids, [edge])
        self.assertEqual(self.db.search("ss -ln", topic="别的主题").edge_ids, [])
        one_page = self.db.search("ss SS", limit=1, offset=1)
        self.assertEqual(one_page.total, 2)
        self.assertEqual(one_page.topic_counts, {"网络": 1, "未归类": 1})
        self.assertEqual(one_page.snippets[0].title, "字母")
        self.assertEqual(self.db.search("   ").total, 0)
        for literal in ('a"b', "((((", "NEAR(x)", "--", " OR "):
            self.db.search(literal)

    def test_ranking_exact_alias_block_distance_and_normalized_offsets(self):
        self.write("a.md", "# 一\n<!-- cloud:aliases 与众不同 -->\n"
                   "# 二\n与众不同\n# 三\nabcdef\n\nghijkl\n# 四\nabcdef ghijkl\n"
                   "# 五\nabcdef 二二二 ghijkl\n# 六\n前🙂e\u0301，ﬃ，a\u0315\u0300，终点\n")
        self.db.sync_workspace()
        self.assertEqual(self.db.search("与众不同").snippets[0].title, "一")
        self.assertEqual([s.title for s in self.db.search("abcdef ghijkl").snippets], ["四", "五", "三"])
        for q, raw in [("ffi", "ﬃ"), ("é", "e\u0301"), ("à", "a\u0315\u0300")]:
            hit = self.db.search(q).snippets[0]
            self.assertEqual([hit.snippet[a:b] for a,b in hit.match_ranges], [raw])

    def test_move_copy_and_competing_hashes(self):
        path = self.write("old.md", "# 相同\n内容")
        self.db.sync_workspace()
        original = self.rows("SELECT doc_id FROM documents")[0]["doc_id"]
        copy = self.write("copy.md", path.read_bytes())
        report = self.db.sync_workspace()
        self.assertEqual(report["identities"]["copy.md"], "independent_copy")
        copy_id = self.record("documents", "rel_path", "copy.md")["doc_id"]
        self.assertNotEqual(copy_id, original)
        path.rename(self.root / "moved.md")
        self.db.sync_workspace()
        self.assertEqual(self.record("documents", "doc_id", original)["rel_path"], "moved.md")
        copy.rename(self.root / "x.md")
        self.write("y.md", (self.root / "x.md").read_bytes())
        report = self.db.sync_workspace()
        self.assertEqual([report["identities"][p] for p in ("x.md","y.md")], ["ambiguous_move"]*2)
        self.assertEqual(self.record("documents", "doc_id", copy_id)["status"], "missing")
        self.assertEqual(len(self.rows("SELECT * FROM documents WHERE status='ok'")), 3)

    def test_replaced_path_and_changed_original_copy(self):
        file = self.write("a.md", "原始版本")
        self.db.sync_workspace()
        original = self.rows("SELECT doc_id FROM documents")[0]["doc_id"]
        self.write("b.md", file.read_bytes())
        self.write("a.md", "新的版本")
        report = self.db.sync_workspace()
        self.assertEqual(report["identities"], {"a.md":"same_path_modified", "b.md":"independent_copy"})
        self.assertEqual(self.db.search("新的版本").snippets[0].doc_id, original)
        self.assertNotEqual(self.db.search("原始版本").snippets[0].doc_id, original)

    def test_explicit_identity_swap_duplicate_and_recovery(self):
        a = self.write("a.md", "<!-- cloud:note a -->\n# A\n原始命令")
        b = self.write("b.md", "<!-- cloud:note b -->\n# B\n另外一篇")
        self.db.sync_workspace()
        original = self.record("documents", "explicit_key", "a")["doc_id"]
        x, y = a.read_bytes(), b.read_bytes()
        a.write_bytes(y)
        b.write_bytes(x + b"!")
        self.db.sync_workspace(force_hash=True)
        self.assertEqual(self.record("documents","doc_id",original)["rel_path"], "b.md")
        extra = self.write("dup.md", b.read_bytes())
        faults = self.db.sync_workspace()["faults"]
        self.assertEqual({p:v["status"] for p,v in faults.items()}, {"dup.md":"duplicate","b.md":"duplicate"})
        self.assertEqual(self.db.search("原始命令").total, 0)
        self.assertEqual(len(self.rows("SELECT * FROM nodes")), 2)
        extra.unlink()
        self.db.sync_workspace()
        self.assertEqual(self.db.search("原始命令").snippets[0].doc_id, original)

    def test_unique_survivor_recovers_established_key_after_duplicate(self):
        source = self.write("original.md", "<!-- cloud:note stable -->\n# A\n依据材料")
        self.db.sync_workspace()
        first = self.db.search("依据材料").snippets[0]
        anchor = self.db.ensure_anchor(first.doc_id, quote="依据材料")
        self.write("second.md", source.read_bytes())
        self.assertEqual(len(self.db.sync_workspace()["faults"]), 2)
        source.unlink()
        self.db.sync_workspace()
        self.assertEqual(self.db.search("依据材料").snippets[0].doc_id, first.doc_id)
        self.assertEqual(self.record("anchors", "anchor_id", anchor)["status"], "ok")
        self.assertEqual(self.record("documents", "doc_id", first.doc_id)["rel_path"], "second.md")

    def test_missing_then_edited_same_path_and_empty_section_anchor(self):
        file = self.write("file.md", "# 前言\n\n# 空小节\n")
        self.db.sync_workspace()
        hit = self.db.search("空小节").snippets[0]
        anchor = self.db.ensure_anchor(hit.doc_id, hit.section_key)
        file.unlink()
        self.db.sync_workspace()
        self.write("file.md", "# 前言\n新的修订\n")
        self.db.sync_workspace()
        self.assertEqual(self.db.search("新的修订").snippets[0].doc_id, hit.doc_id)
        self.assertEqual(self.record("anchors", "anchor_id", anchor)["status"], "missing")

    def test_distant_terms_preview_points_to_the_command(self):
        text = "# 监听端口\n" + "独立的前置说明。\n\n" * 150 + "| 命令 | ss -lnt |\n"
        self.write("port.md", text)
        self.db.sync_workspace()
        hit = self.db.search("监听端口 ss").snippets[0]
        self.assertIn("ss -lnt", hit.snippet)
        self.assertEqual(text[hit.raw_start:hit.raw_end], hit.snippet)
        self.assertEqual(hit.line_start, text[:hit.raw_start].count("\n"))

    def test_downtree_metadata_with_adjacent_headings(self):
        self.write("file.md", "# 第一章\n<!-- cloud:section chapter -->\n<!-- cloud:topics 内部 -->\n"
                   "## 子节\n内容\n# 第二章\n外部内容")
        self.db.sync_workspace()
        row = self.record("sections_idx", "section_key", "@chapter")
        self.assertEqual(row["title"], "第一章")
        self.assertEqual(json.loads(row["topics"]), ["内部"])
        self.assertEqual(self.db.search("内容", "内部").total, 1)
        self.assertEqual(self.db.search("内容", "未归类").snippets[0].title, "第二章")

    def test_stat_fast_path_forced_hash_fault_retention_and_recovery(self):
        file = self.write("a.md", "first text")
        self.db.sync_workspace()
        old = file.stat()
        file.write_bytes(b"other text")
        os.utime(file, ns=(old.st_atime_ns, old.st_mtime_ns))
        with patch.object(Path, "read_bytes", side_effect=AssertionError("unchanged stat read")):
            self.assertEqual(self.db.sync_workspace()["unchanged"], 1)
        self.assertEqual(self.db.search("first").total, 1)
        self.db.sync_workspace(force_hash=True)
        hit = self.db.search("other").snippets[0]
        self.assertEqual(hit.revision, 2)
        self.write("a.md", b"# Invalid\n\xff")
        self.write("bad.md", b"\xff")
        faults = self.db.sync_workspace()["faults"]
        self.assertEqual((faults["a.md"]["status"], faults["bad.md"]["status"]), ("stale","fault"))
        self.db.rebuild_derived_indexes()
        self.assertEqual(self.db.search("other").snippets[0], hit)
        self.write("a.md", "fixed")
        self.db.sync_workspace()
        self.assertEqual(self.db.search("other").total, 0)
        self.assertEqual(self.db.search("fixed").snippets[0].doc_id, hit.doc_id)
        file.unlink()
        self.db.sync_workspace()
        self.assertEqual(self.db.search("fixed").total, 0)
        self.assertEqual(self.record("anchors", "doc_id", hit.doc_id)["status"], "missing")

    def test_managed_nodes_personal_overrides_directed_refs(self):
        source = ('<!-- cloud:note a -->\n# Note\n<!-- cloud:point p -->\n## Port\n'
                  '![x](a.assets/x.png) [来源](b.md "cloud:source @s") ![[ex]]\n'
                  '<!-- cloud:section s -->\n## Shared\n说明')
        file = self.write("note.md", source)
        self.write("ex.md", "<!-- cloud:example ex -->\n# 示例\n内容")
        self.db.sync_workspace()
        self.assertEqual(len(self.rows("SELECT * FROM nodes")), 2)
        self.assertEqual(len(self.rows("SELECT * FROM shared_refs_idx")), 2)
        node = self.record("nodes", "title", "Port")
        self.db.create_or_update_node("个人标题", node_id=node["node_id"], aliases=["个人别名"], context="我的判断")
        file.write_text(source.replace("## Port", "## 套接字\n<!-- cloud:topics 网络 -->"), encoding="utf8")
        self.db.sync_workspace()
        row = self.record("nodes", "node_id", node["node_id"])
        self.assertEqual((row["title"], row["context"], json.loads(row["topics"])), ("个人标题","我的判断",["网络"]))
        self.assertEqual(self.db.search("个人别名").node_ids, [node["node_id"]])
        self.assertEqual(self.record("anchors","anchor_id",node["origin_anchor_id"])["explicit_key"], "p")
        self.assertEqual(len(self.rows("SELECT * FROM shared_refs_idx")), 2)

    def test_assets_manifest_revalidates_unchanged_markdown(self):
        self.write("assets.md", "![好](a.assets/图.png) ![假](a.assets/b.png) "
                   "<img src='a.assets/late.webp'> ![远](https://x/x.png) ![x](../outside.png)")
        good = self.write("a.assets/图.png", b"\x89PNG\r\n\x1a\nok")
        self.write("a.assets/b.png", b"MZ")
        self.write(".hidden/h.md", "不能摄入")
        self.write("__pycache__/h.md", "不能摄入")
        self.db.sync_workspace()
        self.assertEqual(self.rows("SELECT rel_path FROM assets_manifest"), [{"rel_path":"a.assets/图.png"}])
        self.assertEqual(self.rows("SELECT rel_path FROM documents"), [{"rel_path":"assets.md"}])
        good.write_bytes(b"spoof")
        self.write("a.assets/late.webp", b"RIFF....WEBP")
        self.db.sync_workspace()
        self.assertEqual(self.rows("SELECT media_type FROM assets_manifest"), [{"media_type":"image/webp"}])

    def test_atomic_rollback_and_hot_backup(self):
        self.write("a.md", "已索引全文")
        self.db.sync_workspace()
        self.db.set_setting("interval", 24)
        before = self.persistent()
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.create_or_update_node("回滚", anchor_ids=["missing"])
        self.assertEqual(self.persistent(), before)
        backup = self.root / "snapshot.sqlite3"
        with self.db.transaction() as con:
            self.assertEqual(con.execute("PRAGMA journal_mode").fetchone()[0], "wal")
            self.assertEqual(con.execute("PRAGMA foreign_keys").fetchone()[0], 1)
            self.assertEqual(con.execute("PRAGMA busy_timeout").fetchone()[0], 15000)
            con.execute("UPDATE settings SET value='25' WHERE key='interval'")
            self.db.backup_to(backup)
        self.assertEqual(self.db.get_setting("interval"), 25)
        with closing(sqlite3.connect(backup)) as con:
            self.assertEqual(con.execute("SELECT value FROM settings").fetchone()[0], "24")
            self.assertEqual(con.execute("PRAGMA integrity_check").fetchone()[0], "ok")
            self.assertEqual(con.execute("SELECT count(*) FROM fts_sections WHERE fts_sections MATCH '索引全文'")
                             .fetchone()[0], 1)


class FileSafetyTests(unittest.TestCase):
    def test_create_only_and_optimistic_conflict(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "a.md"
            atomic_write_bytes(p, b"first", create_only=True)
            with self.assertRaises(CloudError):
                atomic_write_bytes(p, b"clobber", create_only=True)
            atomic_write_bytes(p, b"second", expected_raw=b"first")
            p.write_bytes(b"external edit")
            with self.assertRaises(CloudError) as exc:
                atomic_write_bytes(p, b"clobber", expected_raw=b"second")
            self.assertEqual(exc.exception.status, 409)
            self.assertEqual(p.read_bytes(), b"external edit")
            self.assertEqual(list(Path(tmp).iterdir()), [p])
            p.unlink()
            with self.assertRaises(CloudError):
                atomic_write_bytes(p, b"clobber", expected_raw=b"second")

    def test_cross_process_writer_lock(self):
        with tempfile.TemporaryDirectory() as tmp:
            code = """from pathlib import Path
import sys
from knowledge_cloud.markdown_store import writer_lock, CloudError
try:
    with writer_lock(Path(sys.argv[1])):
        pass
except CloudError as e:
    sys.exit(9 if e.status == 409 else 1)
"""
            cmd = [sys.executable, "-B", "-c", code, tmp]
            with writer_lock(Path(tmp)):
                self.assertEqual(subprocess.run(cmd, timeout=10).returncode, 9)
            self.assertEqual(subprocess.run(cmd, timeout=10).returncode, 0)

    def test_path_validation_and_junction_or_symlink(self):
        with tempfile.TemporaryDirectory() as tmp, tempfile.TemporaryDirectory() as other:
            root = Path(tmp)
            for path in ("../bad", r"..\x", "/absolute", r"\\server\share", "C:relative",
                         "C:/full", "a:b", r"\\?\C:\x", "safe/.. /bad", "NUL.png", "x\0y"):
                with self.subTest(path=path), self.assertRaises(CloudError):
                    safe_resolve(root, path)
            self.assertEqual(safe_resolve(root, "a/./中.md"), root / "a" / "中.md")
            target = Path(other)
            (target / "secret.md").write_bytes(b"outside")
            link = root / "redirect"
            if os.name == "nt":
                import _winapi
                _winapi.CreateJunction(str(target), str(link))
            else:
                link.symlink_to(target, target_is_directory=True)
            with self.assertRaises(CloudError):
                safe_resolve(root, "redirect/secret.md")
            db = Database(root)
            self.assertEqual(db.sync_workspace()["indexed"], 0)


if __name__ == "__main__":
    unittest.main()
