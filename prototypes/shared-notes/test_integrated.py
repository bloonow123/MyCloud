"""Integrated acceptance checks on disposable libraries, with a deterministic AI stand-in."""

from contextlib import contextmanager
import http.client
import json
from pathlib import Path
import re
import shutil
import tempfile
import threading
import time
import unittest
from urllib.parse import unquote, urlencode

from app import build_server
from assistant_jobs import Jobs
from demo import prepare
from library import Library
from migration import Migration
from workspace import WorkspaceError


def quiet(_progress):
    pass


def records_by_id(records):
    return {record["id"]: record for record in records}


def write_managed(root, key, title, body, *, kind="note"):
    path = root / (key + ".md")
    path.write_bytes(f"<!-- cloud:{kind} {key} -->\n\n# {title}\n\n{body}\n".encode())
    return path


def populate_dense(root):
    """A synthetic 120-section corpus for API and browser acceptance, without any user notes."""
    fields = [
        ("systems", "系统", "计算机 / 操作系统"),
        ("english", "英语", "语言 / 英语"),
        ("numeric", "计算", "数学 / 数值计算"),
        ("arts", "艺术", "人文 / 艺术"),
        ("science", "科学", "自然科学 / 观察"),
    ]
    for prefix, title, topic in fields:
        blocks = [f"<!-- cloud:topics {topic}|课程 / 综合练习 -->", "本篇为合成的联调资料。"]
        for i in range(24):
            body = f"这是{title}资料里的第 {i + 1} 段。"
            if (prefix, i) == ("systems", 7):
                body += " 要查监听端口时可以找 ss 的用法。"
            if (prefix, i) == ("english", 11):
                body += " 中文的监听端口问题也用来理解 listening socket 的搭配。"
            blocks += [f"<!-- cloud:point {prefix}-{i:02} -->", f"## {title}条目 {i + 1}", body]
        write_managed(root, prefix, title + "笔记", "\n\n".join(blocks))


@contextmanager
def serving(directory, source, ask):
    server = build_server(directory, source, ask=ask)
    thread = threading.Thread(target=server.serve_forever, args=(0.02,), daemon=True)
    thread.start()
    try:
        yield server
    finally:
        server.jobs.shutdown.set()
        server.shutdown()
        server.server_close()
        thread.join(5)


def request(server, method, path, payload=None, **headers):
    conn = http.client.HTTPConnection("127.0.0.1", server.server_port, timeout=5)
    try:
        body = None if payload is None else json.dumps(payload).encode()
        conn.request(method, path, body=body, headers={"Content-Type": "application/json", **headers})
        response = conn.getresponse()
        content = response.read().decode()
        parsed = (
            json.loads(content) if "application/json" in response.getheader("Content-Type") else content
        )
        return response.status, parsed
    finally:
        conn.close()


class IntegratedLibraryTests(unittest.TestCase):
    def setUp(self):
        area = tempfile.TemporaryDirectory()
        self.addCleanup(area.cleanup)
        self.root = Path(area.name) / "正式笔记"
        self.old = Path(area.name) / "历史材料"
        self.root.mkdir()
        self.old.mkdir()
        self.lib = Library(self.root)
        self.migration = Migration(self.lib, self.old)

    def test_study_from_a_gap_to_an_evidence_backed_line(self):
        write_managed(
            self.root, "network", "网络", "<!-- cloud:point https -->\n## HTTPS\n连接的身份有待弄清。"
        )
        gray = self.lib.edit("node", {"title": "证书", "context": "只听过这个名字。"})
        self.assertTrue(records_by_id(self.lib.snapshot()["nodes"])[gray]["gray"])
        relation = {"a": "@https", "b": gray, "mode": "gap", "question": "身份与证书怎样相关？"}
        edge = self.lib.edit("edge", relation)
        with self.assertRaises(WorkspaceError):
            self.lib.edit("edge", {**relation, "id": edge, "mode": "known"})
        calls = []

        def tutor(_instruction, material):
            calls.append(material)
            return {
                "recap": "回顾已有的 HTTPS 笔记。",
                "explanation": "从证书到当前连接还需要核对身份。",
                "materials": [{"title": "证书简介", "why": "接上原问题。", "url": ""}],
                "frontier": ["信任链是什么？"],
                "draft": "核对证书链和域名，再验证对端的握手签名。",
            }

        jobs = Jobs(self.lib, self.migration, tutor)
        jobs.study({"id": edge, "question": "从我已知的地方讲起。"}, quiet)
        jobs.study({"id": edge, "question": "继续讲签名。"}, quiet)
        self.assertIn("HTTPS", str(calls[0]["notes"]))
        self.assertIn("从我已知的地方讲起", str(calls[1]["history"]))
        state = self.lib.state()
        self.assertEqual(state["edges"][edge]["evidence"], "")
        self.assertEqual(state["edges"][edge]["mode"], "gap")
        self.assertEqual(len(list(self.root.glob("**/*.md"))), 1)

        capture = {
            "id": edge,
            "title": "验证的那一步",
            "body": state["studies"][edge][-1]["draft"],
            "request": "same-save",
        }
        self.lib.edit("capture", capture)
        self.lib.edit("capture", capture)
        staged = self.lib.state()["edges"][edge]
        self.assertEqual(staged["mode"], "gap")
        ref = staged["evidence"]
        self.assertIn("握手签名", self.lib.read(ref)["text"])
        self.assertEqual(len(list((self.root / "整理笔记").glob("*.md"))), 1)
        self.lib.edit("edge", {**relation, "id": edge, "evidence": ref, "mode": "known", "rusty": True})
        reopened = Library(self.root)
        preserved = reopened.state()["edges"][edge]
        self.assertTrue(preserved["rusty"])
        moved = reopened.source_path(ref).rename(self.root / "稍后调整的名称.md")
        self.assertEqual(reopened.source_path(ref), moved)
        reopened.edit("edge", {**preserved, "rusty": False})
        self.assertFalse(reopened.state()["edges"][edge]["rusty"])
        self.assertTrue(records_by_id(reopened.snapshot()["nodes"])[gray]["gray"])

    def test_supplementing_a_confirmed_line_preserves_its_original_explanation(self):
        write_managed(self.root, "first", "已有结论", "这是最初写下的推导。")
        write_managed(self.root, "second", "另一个知识点", "适用条件另列。")
        edge = self.lib.edit(
            "edge",
            {
                "a": "first",
                "b": "second",
                "mode": "known",
                "question": "推导怎样用到另一个点？",
                "evidence": "first",
            },
        )
        capture = {
            "id": edge,
            "title": "补充条件",
            "body": "边界上还得另外检查。",
            "request": "supplement",
        }
        self.lib.edit("capture", capture)
        self.lib.edit("capture", capture)
        reopened = Library(self.root)
        record = reopened.state()["edges"][edge]
        self.assertEqual((record["mode"], record["evidence"]), ("known", "first"))
        initial, extra = record["notes"]
        self.assertEqual(initial, "first")
        self.assertIn("另外检查", reopened.read(extra)["text"])
        reopened.edit("merge", {"from": "second", "into": "first"})
        point = records_by_id(reopened.snapshot()["nodes"])["first"]
        self.assertIn(extra, point["refs"])
        self.assertEqual(point["aliasRefs"][record["question"]], "first")

    def test_reused_paragraph_follows_its_anchor_across_documents(self):
        body = "<!-- cloud:point proof -->\n## 一个推导\n正文只维护这一份。"
        source = write_managed(self.root, "source", "来处", body)
        target = write_managed(self.root, "target", "目的篇", "先从上文讲起。")
        for _ in range(2):
            self.lib.edit("reuse", {"ref": "@proof", "into": "target"})
        self.assertEqual(target.read_text("utf-8").count("cloud:source @proof"), 1)
        write_managed(self.root, "source", "来处", "这段推导已移到另一篇。")
        moved = write_managed(self.root, "after", "新位置", body.replace("这一份", "新修订的一份"))
        reopened = Library(self.root)
        preview = reopened.read("target")
        self.assertTrue(preview["repair"])
        [embed] = [part for part in preview["parts"] if part["kind"] == "source"]
        self.assertIn("新修订", embed["text"])
        self.assertEqual(reopened.source_path("@proof"), moved)
        self.assertEqual(reopened.source_path("target", repair=True), target)
        self.assertIn("after.md", target.read_text("utf-8"))
        self.assertNotIn(source.name, target.read_text("utf-8"))
        moved.unlink()
        self.assertTrue(any(part["kind"] == "warning" for part in reopened.read("target")["parts"]))

    def test_acceptance_workspace_reopens_personal_edits_and_keeps_seed_files_intact(self):
        here = Path(__file__).resolve().parent
        demo_root = self.root.parent / "演示程序"
        demo_root.mkdir()
        for name in ("examples", "旧稿样例"):
            shutil.copytree(here / name, demo_root / name, ignore=shutil.ignore_patterns(".cloud"))
        for name in ("demo-reading.json", "demo-topics.json"):
            shutil.copyfile(here / name, demo_root / name)
        working, old = prepare(demo_root)
        demo = Library(working)
        snapshot = demo.snapshot()
        self.assertGreaterEqual(len(snapshot["nodes"]), 50)
        self.assertTrue(snapshot["findings"] and snapshot["studies"] and snapshot["migration"]["items"])
        self.assertTrue(snapshot["settings"]["demo"])
        personal = demo.edit("node", {"title": "只属于本次体验", "gray": True})
        self.assertEqual(prepare(demo_root), (working, old))
        self.assertIn(personal, records_by_id(Library(working).snapshot()["nodes"]))
        self.assertFalse((demo_root / "examples" / ".cloud").exists())
        self.assertFalse((demo_root / "旧稿样例" / ".cloud").exists())

    def test_dense_catalog_query_reuses_stable_sections_across_disciplines(self):
        populate_dense(self.root)
        edge = self.lib.edit(
            "edge",
            {
                "a": "@systems-07",
                "b": "@english-11",
                "mode": "gap",
                "question": "命令用法和英语里的 listening 怎样联系？",
            },
        )

        def check(library):
            snapshot = library.snapshot()
            self.assertEqual(len(snapshot["nodes"]), 125)
            nodes = records_by_id(snapshot["nodes"])
            matches = {
                key
                for key, node in nodes.items()
                if key.startswith("@") and "监听端口" in node["search"]
            }
            self.assertEqual(matches, {"@systems-07", "@english-11"})
            self.assertEqual(nodes["@systems-07"]["topics"], ["计算机 / 操作系统", "课程 / 综合练习"])
            self.assertIn("ss 的用法", library.read("@systems-07")["text"])
            self.assertIn("listening socket", library.read("@english-11")["text"])
            structure = {(e["a"], e["b"]) for e in snapshot["structure"]}
            self.assertEqual(len(structure), 120)
            self.assertIn(("systems", "@systems-07"), structure)
            relation = records_by_id(snapshot["edges"])[edge]
            self.assertEqual(
                (relation["a"], relation["b"], relation["mode"]), ("@systems-07", "@english-11", "gap")
            )
            return set(nodes), matches, structure

        baseline = check(self.lib)
        moved = (self.root / "systems.md").rename(self.root / "重命名后.md")
        reopened = Library(self.root)
        self.assertEqual(check(reopened), baseline)
        self.assertEqual(reopened.source_path("@systems-07"), moved)

    def test_shared_source_and_semantic_merge_preserve_other_entry_points(self):
        ref = '[共同算例](sample.md "cloud:example midpoint")'
        shared = write_managed(self.root, "midpoint", "中点", "原值。", kind="example")
        write_managed(self.root, "rule", "规则", ref + "\n\n规则自己的解释。")
        other = write_managed(self.root, "precision", "精度", ref + "\n\n精度自己的解释。")
        write_managed(self.root, "question", "旧问题怎样问？", "把这个例子归在规则下面。")
        self.lib.edit(
            "node",
            {
                "id": "question",
                "title": "旧问题怎样问？",
                "aliases": ["旧的问法"],
                "topics": ["课程 / 复习"],
            },
        )
        edge = self.lib.edit(
            "edge", {"a": "question", "b": "precision", "mode": "guess", "question": "有关吗？"}
        )
        before = self.lib.snapshot()
        self.assertTrue(any({e["a"], e["b"]} == {"precision", "rule"} for e in before["structure"]))
        self.assertFalse(any({e["a"], e["b"]} == {"precision", "rule"} for e in before["edges"]))
        other_bytes = other.read_bytes()
        shared.write_bytes(shared.read_bytes().replace("原值。".encode(), "外部保存的新值。".encode()))
        self.lib.edit("merge", {"from": "question", "into": "rule"})
        reopened = Library(self.root)
        snap = reopened.snapshot()
        nodes = records_by_id(snap["nodes"])
        self.assertNotIn("question", nodes)
        self.assertIn("旧的问法", nodes["rule"]["aliases"])
        self.assertIn("旧问题怎样问？", nodes["rule"]["aliases"])
        self.assertIn("question", nodes["rule"]["refs"])
        self.assertIn("课程 / 复习", nodes["rule"]["topics"])
        self.assertEqual(reopened.state()["edges"][edge]["a"], "rule")
        self.assertIn("归在规则下面", nodes["rule"]["search"])
        self.assertEqual(other.read_bytes(), other_bytes)
        for key in ("precision", "rule"):
            embeds = [p["text"] for p in reopened.read(key)["parts"] if p["kind"] == "example"]
            self.assertEqual(embeds, ["外部保存的新值。\n"])

    def test_snapshot_full_read_resume_and_human_migration_decisions(self):
        (self.old / "配图").mkdir()
        asset = self.old / "配图" / "a.svg"
        asset.write_text("<svg/>", encoding="utf-8")
        original = {
            "01.md": ("先讲定义。" * 3600) + "最后一个例子。",
            "02.md": "同一专题的另一种讲法。",
            "03.md": "另一份材料内的配图。\n\n![图](配图/a.svg)\n",
        }
        for name, text in original.items():
            (self.old / name).write_bytes(text.encode())
        version = self.migration.snapshot()
        self.assertEqual(self.migration.snapshot(), version)
        (self.old / "02.md").write_bytes("快照之后的外部修改。".encode())
        self.assertEqual(self.migration.original(version, "02.md"), original["02.md"])
        self.assertFalse(self.lib.snapshot()["nodes"])
        coverage = {}
        interrupt = True

        def planner(_instruction, material):
            nonlocal interrupt
            if isinstance(material, dict) and "path" in material:
                name = material["path"]
                if name == "02.md" and interrupt:
                    interrupt = False
                    raise WorkspaceError("模拟服务限额")
                position = (name, material["part"])
                self.assertNotIn(position, coverage, "恢复计划重复精读了已完成的片段")
                coverage[position] = material["text"]
                return {"summary": f"{name} 的第 {position[1]} 段", "topics": ["课程 / 复习"]}
            return {
                "outline": "先看定义，再回到例子。",
                "groups": [
                    {"title": "归并同题", "sources": ["01.md", "02.md"]},
                    {"title": "图示材料", "sources": ["03.md"]},
                ],
            }

        with self.assertRaisesRegex(WorkspaceError, "限额"):
            self.migration.analyze(planner, quiet)
        self.assertFalse(self.lib.state()["migration"]["items"])
        reopened = Library(self.root)
        migration = Migration(reopened, self.old)
        migration.analyze(planner, quiet)
        for name, expected in original.items():
            parts = [v for (p, _), v in sorted(coverage.items()) if p == name]
            self.assertEqual("".join(parts), expected)
        m = reopened.state()["migration"]
        items = {v["title"]: v for v in m["items"].values()}
        cross, figure = items["归并同题"], items["图示材料"]
        migration.decision(
            {"id": figure["id"], "version": version, "decision": "later", "reason": "稍后核图"}
        )
        migration.draft(cross["id"], lambda *_: {"body": "两篇合起来的草稿。"}, quiet)
        self.assertFalse(any(reopened.snapshot()["nodes"]))
        take = {
            "id": cross["id"],
            "version": version,
            "decision": "applied",
            "title": "本人整理的同题",
            "body": "只采用我认可的这一段。",
        }
        imported = migration.decision(take)
        self.assertEqual(migration.decision(take), imported)
        final = reopened.source_path(imported).read_text(encoding="utf-8")
        self.assertIn("只采用我认可的这一段", final)
        self.assertIn("01.md", final)
        self.assertIn("02.md", final)
        self.assertEqual(len(list((self.root / "整理笔记").glob("*.md"))), 1)
        migration.analyze(planner, quiet)
        m = reopened.state()["migration"]
        self.assertEqual(m["items"][cross["id"]]["status"], "applied")
        self.assertEqual(m["items"][figure["id"]]["reason"], "稍后核图")

        figure_id = migration.decision(
            {
                "id": figure["id"],
                "version": version,
                "decision": "applied",
                "title": "图示",
                "body": original["03.md"],
                "use_original": True,
            }
        )
        figure_path = reopened.source_path(figure_id)
        link = re.search(r"!\[图\]\(([^)]+)\)", figure_path.read_text(encoding="utf-8"))
        self.assertIsNotNone(link)
        self.assertEqual(
            (figure_path.parent / unquote(link[1])).resolve().read_bytes(), asset.read_bytes()
        )
        self.assertEqual((self.old / "02.md").read_text(encoding="utf-8"), "快照之后的外部修改。")

    def test_multi_source_originals_keep_both_figures_with_identical_relative_names(self):
        for name in ("课程", "推导"):
            part = self.old / name
            part.mkdir()
            (part / "notes.md").write_text(f"# {name}\n\n![图](diagram.png)", encoding="utf-8")
            (part / "diagram.png").write_bytes(name.encode())
        version = self.migration.snapshot()

        def planner(_instruction, material):
            if "part" in material:
                return {"summary": "带图的两份笔记。", "topics": []}
            return {
                "outline": "同题对照",
                "groups": [{"title": "对照", "sources": ["课程/notes.md", "推导/notes.md"]}],
            }

        self.migration.analyze(planner, quiet)
        item = next(iter(self.lib.state()["migration"]["items"].values()))
        original = self.migration.original_draft(version, item["id"])
        key = self.migration.decision(
            {
                "id": item["id"],
                "decision": "applied",
                "version": version,
                "body": original,
                "use_original": True,
            }
        )
        file = self.lib.source_path(key)
        targets = re.findall(r"!\[图\]\(([^)]+)\)", file.read_text("utf-8"))
        self.assertEqual(
            {(file.parent / unquote(p)).read_bytes() for p in targets},
            {"课程".encode(), "推导".encode()},
        )

    def test_merge_within_a_confirmed_relation_keeps_its_only_explanation_findable(self):
        write_managed(self.root, "rule", "规则", "规则本身。")
        write_managed(self.root, "example", "另记的例子", "另记的数字。")
        question = "为什么这个例子说明这条规则？"
        relation = {"a": "rule", "b": "example", "question": question, "mode": "gap"}
        edge = self.lib.edit("edge", relation)
        explanation = "这个例子用于说明中点两端距离恰好相等。"
        self.lib.edit("capture", {"id": edge, "title": "原先跨不过去的那一步", "body": explanation})
        evidence = self.lib.state()["edges"][edge]["evidence"]
        self.lib.edit("edge", {**relation, "id": edge, "evidence": evidence, "mode": "known"})
        self.lib.edit("merge", {"from": "example", "into": "rule"})
        kept = records_by_id(Library(self.root).snapshot()["nodes"])["rule"]
        self.assertIn(evidence, kept["refs"])
        self.assertIn(explanation, kept["search"])

    def test_audit_groups_rechecks_and_keeps_decisions_in_context(self):
        bad = "路径末尾的 / 是反斜杠。"
        good = "路径末尾的 / 是正斜杠。"
        files = [write_managed(self.root, k, "同步说明", bad) for k in ("left", "right")]
        jobs = Jobs(self.lib, self.migration)

        def reviewer(_instruction, packet):
            evidence = []
            resolved = []
            for chunk in packet["material"]:
                ref = chunk["ref"]
                if bad in chunk["text"]:
                    evidence.append({"ref": ref, "quote": bad})
                elif good in chunk["text"]:
                    resolved.append({"id": "slash", "ref": ref})
            # Rejection of an unattributable quote must leave the real issue intact.
            findings = [
                {
                    "key": "fake",
                    "summary": "无证据",
                    "kind": "error",
                    "evidence": [{"ref": "left", "quote": "凭空制造的引句。"}],
                }
            ]
            if evidence:
                findings.append(
                    {"key": "slash", "kind": "error", "summary": "斜杠名称待核。", "evidence": evidence}
                )
            return {"findings": findings, "resolved": resolved}

        jobs.ask = reviewer
        jobs.audit(quiet)
        first = self.lib.state()["findings"]
        self.assertEqual(set(first), {"slash"})
        self.assertEqual({e["ref"] for e in first["slash"]["evidence"]}, {"left", "right"})
        self.lib.edit("finding", {"id": "slash", "status": "later"})
        jobs.audit(quiet)
        self.assertEqual(self.lib.state()["findings"]["slash"]["status"], "later")
        files[0].write_bytes(files[0].read_bytes().replace(bad.encode(), good.encode()))
        jobs.audit(quiet)
        remaining = self.lib.state()["findings"]["slash"]["evidence"]
        self.assertEqual({e["ref"] for e in remaining}, {"right"})
        self.lib.edit("finding", {"id": "slash", "status": "kept", "reason": "保留此处的原引文。"})
        write_managed(self.root, "third", "新出现的段落", bad)
        jobs.audit(quiet)
        review = self.lib.state()["findings"]
        self.assertEqual(review["slash"]["status"], "kept")
        self.assertEqual(review["slash"]["reason"], "保留此处的原引文。")
        new = [v for v in review.values() if v["status"] == "new"]
        self.assertEqual(len(new), 1)
        self.assertEqual({e["ref"] for e in new[0]["evidence"]}, {"third"})
        self.assertEqual(
            self.lib.read("third")["text"].strip(),
            bad,
            "巡查或采纳处置改变了正式正文",
        )
        saved_state = self.lib.state()["findings"]

        def unavailable(*_):
            raise WorkspaceError("模拟限额")

        jobs.ask = unavailable
        with self.assertRaisesRegex(WorkspaceError, "限额"):
            jobs.audit(quiet)
        self.assertEqual(Library(self.root).state()["findings"], saved_state)

    def test_resolved_only_after_supported_recheck_and_missing_anchor_survives(self):
        path = write_managed(self.root, "host", "摘记", "<!-- cloud:section unit -->\n## 标题\n旧写法。")
        jobs = Jobs(self.lib, self.migration)
        findings = [
            {
                "key": "review",
                "kind": "error",
                "summary": "核对写法。",
                "evidence": [{"ref": "@unit", "quote": "旧写法。"}],
            }
        ]
        jobs.ask = lambda *_: {"findings": findings, "resolved": []}
        jobs.audit(quiet)
        self.lib.edit("finding", {"id": "review", "status": "handled"})
        old_bytes = path.read_bytes()
        path.write_bytes(old_bytes.replace(b"cloud:section unit", b"cloud:section different"))
        jobs.ask = lambda *_: {"findings": [], "resolved": [{"id": "review", "ref": "@unit"}]}
        jobs.audit(quiet)
        self.assertNotEqual(self.lib.state()["findings"]["review"]["status"], "closed")
        path.write_bytes(old_bytes.replace("旧写法。".encode(), "核实后的新写法。".encode()))
        jobs.ask = lambda *_: {"findings": [], "resolved": []}
        jobs.audit(quiet)
        self.assertNotEqual(self.lib.state()["findings"]["review"]["status"], "closed")
        jobs.ask = lambda *_: {"findings": [], "resolved": [{"id": "review", "ref": "@unit"}]}
        jobs.audit(quiet)
        self.assertEqual(self.lib.state()["findings"]["review"]["status"], "closed")

    def test_audit_does_not_drop_text_after_an_anchor_written_inside_an_example(self):
        tail = "应当被读到的末尾段落。"
        write_managed(
            self.root, "markup", "标记写法", "~~~html\n<!-- cloud:point example -->\n~~~\n" + tail
        )
        texts = []

        def read_only(_instruction, packet):
            texts.extend(chunk["text"] for chunk in packet["material"])
            return {"findings": [], "resolved": []}

        Jobs(self.lib, self.migration, read_only).audit(quiet)
        self.assertIn(tail, "".join(texts))
        self.assertNotIn("@example", self.lib.snapshot()["refs"])

    def test_markdown_examples_stay_literal_in_topics_points_reader_and_shared_links(self):
        example = (
            "    <!-- cloud:point indented -->\n"
            "    <!-- cloud:aliases 缩进例子 -->\n\n"
            "~~~~markdown\n~~~\n<!-- cloud:topics 其他 / 演示值 -->\n"
            "<!-- cloud:aliases 示例旧名 -->\n<!-- cloud:point in-fence -->\n"
            "<!-- cloud:merged sample -->\n![[missing-example]]\n~~~~"
        )
        body = (
            "<!-- cloud:topics 计算机 / 网络 -->\n<!-- cloud:aliases 真正旧名 -->\n"
            + example
            + "\n\n<!-- cloud:point real -->\n## 真正的段落\n"
            + example
        )
        path = write_managed(self.root, "markup", "标记写法", body)
        original = path.read_bytes()
        snapshot = self.lib.snapshot()
        node = records_by_id(snapshot["nodes"])["markup"]
        self.assertEqual(node["topics"], ["计算机 / 网络"])
        self.assertEqual(node["aliases"], ["真正旧名"])
        self.assertEqual(set(snapshot["refs"]), {"markup", "@real"})
        parent = self.lib.read("markup")
        child = self.lib.read("@real")
        self.assertEqual(child["text"], "## 真正的段落\n" + example)
        self.assertEqual(parent["text"], example + "\n\n" + child["text"])
        self.assertEqual(parent["text"][snapshot["refs"]["@real"]["start"] :], child["text"])
        self.assertEqual(parent["parts"], [{"kind": "text", "text": parent["text"]}])
        self.assertFalse(parent["repair"])
        self.assertEqual(self.lib.source_path("markup", repair=True).read_bytes(), original)
        reviewed = {}

        def collect_examples(_instruction, packet):
            reviewed.update((item["ref"], item["text"]) for item in packet["material"])
            return {"findings": [], "resolved": []}

        Jobs(self.lib, self.migration, collect_examples).audit(quiet)
        self.assertEqual(reviewed, {"markup": example, "@real": child["text"]})

    def test_local_http_start_read_write_run_and_workspace_isolation(self):
        write_managed(self.root, "linux", "Linux", "<!-- cloud:point ss -->\n## 监听端口\nss -lnt")
        arrived, release = threading.Event(), threading.Event()

        def slow_tutor(_instruction, _packet):
            arrived.set()
            if not release.wait(3):
                raise RuntimeError("测试未释放模型调用")
            return {"explanation": "解释示例", "draft": "草稿示例"}

        with serving(self.root, self.old, slow_tutor) as server:
            index_status, index = request(server, "GET", "/")
            self.assertEqual(index_status, 200)
            token = re.search(r'name="cloud-key" content="([^"]+)"', index)[1]
            auth = {"X-Cloud-Key": token}
            self.assertGreaterEqual(request(server, "GET", "/api/state")[0], 400)
            self.assertGreaterEqual(
                request(server, "GET", "/api/state", Host="another-host", **auth)[0], 400
            )
            status, state = request(server, "GET", "/api/state", **auth)
            self.assertEqual(status, 200)
            self.assertIn("ss -lnt", records_by_id(state["nodes"])["@ss"]["search"])
            status, passage = request(server, "GET", "/api/read?" + urlencode({"ref": "@ss"}), **auth)
            self.assertEqual(status, 200)
            self.assertEqual(passage["path"], "linux.md")
            add = {"op": "node", "title": "来自界面的灰点"}
            self.assertGreaterEqual(
                request(server, "POST", "/api/action", add, Origin="http://another-host", **auth)[0], 400
            )
            status, gray = request(server, "POST", "/api/action", add, **auth)
            self.assertEqual(status, 200)
            self.assertEqual(sum(n["title"] == add["title"] for n in self.lib.snapshot()["nodes"]), 1)
            start = {"op": "job", "kind": "study", "id": gray, "question": "它是什么意思？"}
            status, rid = request(server, "POST", "/api/action", start, **auth)
            self.assertEqual(status, 200)
            try:
                self.assertTrue(arrived.wait(3))
                self.assertIsNotNone(request(server, "GET", "/api/job", **auth)[1])
                self.assertGreaterEqual(request(server, "POST", "/api/action", start, **auth)[0], 400)
            finally:
                release.set()
            deadline = time.monotonic() + 4
            while server.jobs.status() and time.monotonic() < deadline:
                time.sleep(0.01)
            self.assertIsNone(server.jobs.status())
            complete = request(server, "GET", "/api/state", **auth)[1]
            self.assertIn(rid, [v["id"] for v in complete["runs"] if v["status"] == "ok"])
            self.assertFalse(any(self.old.iterdir()))
        other = self.old.parent / "另一份独立工作区"
        other.mkdir()
        self.assertFalse(Library(other).snapshot()["nodes"])
        self.assertTrue(records_by_id(Library(self.root).snapshot()["nodes"])[gray]["gray"])


if __name__ == "__main__":
    unittest.main()
