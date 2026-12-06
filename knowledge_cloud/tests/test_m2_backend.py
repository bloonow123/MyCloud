"""M2 integration contracts. Every Markdown write goes to an isolated temporary tree."""
from contextlib import closing, redirect_stdout
from http.client import HTTPConnection
import json
import io
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import patch
from urllib.parse import urlencode

from knowledge_cloud.ai_client import AgyGeminiClient, extract_style_guide
from knowledge_cloud.cli import main
from knowledge_cloud.db import Database
from knowledge_cloud.jobs import JobManager
from knowledge_cloud.markdown_store import atomic_write_bytes
from knowledge_cloud.migration import MigrationService
from knowledge_cloud.models import CloudError, now_ts, sha256_bytes, sha256_text
from knowledge_cloud.server import build_server
from knowledge_cloud.service import KnowledgeService


PNG = b"\x89PNG\r\n\x1a\n"
SVG = b'<svg xmlns="http://www.w3.org/2000/svg"></svg>'
SECRET = "only-in-long-form-content"


def silent(message):
    pass


class Workspace(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name)
        self.root = self.base / "workspace"
        self.src = self.base / "original"
        self.src.mkdir()
        self.service = KnowledgeService(self.root)
        self.db = self.service.db
        self.mig = MigrationService(self.service, self.src)

    def write(self, name, content, *, source=False):
        path = (self.src if source else self.root) / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content.encode() if isinstance(content, str) else content)
        return path

    def doc(self, rel):
        return self.db.rows("SELECT doc_id FROM documents WHERE rel_path=? AND status='ok'", (rel,))[0]["doc_id"]

    def jobs(self, ask):
        manager = JobManager(self.service, self.mig, ask)
        self.addCleanup(manager.close)
        return manager

    def seed(self):
        self.write("a.md", "# 起点\n\n正文\n\n## 细节\n\n细节依据\n")
        self.write("b.md", "# 目标\n\n目标正文\n")
        state = self.service.get_state()
        nodes = {n["title"]:n for n in state["nodes"]}
        return nodes["a"], nodes["b"]


class ServiceTests(Workspace):
    def test_m1_database_upgrade_is_additive_and_repeatable(self):
        other = self.base / "old"
        folder = other / ".cloud"
        folder.mkdir(parents=True)
        with closing(sqlite3.connect(folder / "knowledge.sqlite3")) as con:
            con.executescript("""CREATE TABLE edges(edge_id TEXT PRIMARY KEY,source_id TEXT,target_id TEXT,
                question TEXT NOT NULL DEFAULT '',gray INTEGER NOT NULL DEFAULT 1);
                INSERT INTO edges VALUES ('edge','a','b','旧问题',0);""")
        db = Database(other)
        Database(other)
        edge = db.rows("SELECT * FROM edges")[0]
        self.assertEqual((edge["question"], edge["mode"], edge["gray"]), ("旧问题", "known", 0))

    def test_light_state_direct_and_shared_search_without_paging_loss(self):
        self.write("阅读.md", '<!-- cloud:note n -->\n# 阅读\n\n<!-- cloud:point p -->\n## 推导\n\n'
                   '[例](图例.md "cloud:example e")\n')
        self.write("图例.md", "<!-- cloud:example e -->\n# 数值\n\n" + SECRET)
        state = self.service.get_state()
        self.assertNotIn(SECRET, json.dumps(state))
        self.assertNotIn('"text"', json.dumps(state))
        hits = self.service.search(SECRET, limit=0)
        self.assertEqual(set(hits["node_ids"]), {n["id"] for n in state["nodes"]})
        self.assertEqual(hits["snippets"], [])
        self.assertEqual(hits["total"], 1)
        for n in state["nodes"]:
            loc = hits["node_best_anchor"][n["id"]]
            self.assertEqual(loc["doc_id"], n["doc_id"])
            self.assertEqual(loc["section_key"], "@p")
            self.assertEqual(loc["snippet_query"], SECRET)
            self.assertIn("cloud:example", (self.root / "阅读.md").read_text("utf-8")[loc["raw_start"]:loc["raw_end"]])
        doc = self.doc("图例.md")
        reading = self.service.read_target(doc_id=self.doc("阅读.md"), section_key="@p")
        self.assertEqual(reading["title"], "推导")
        self.assertEqual(self.service.read_target(anchor_id=reading["anchor_id"])["anchor_id"], reading["anchor_id"])
        example = next(p for p in reading["parts"] if p["kind"] == "example")
        self.assertEqual((example["title"], example["section_key"]), ("数值", "e"))
        for p in reading["parts"]:
            original = (self.root / p["rel_path"]).read_text("utf-8")
            self.assertEqual(p["line_start"], original.count("\n", 0, p["raw_start"]))
            self.assertEqual(p["line_end"], original.count("\n", 0, p["raw_end"] - 1) + 1)
        source = self.service.promote_section(doc, "e")
        state = self.service.get_state()
        self.assertEqual({(s["a"], s["b"]) for s in state["structure"] if s["kind"] == "shared"},
                         {(source, n["id"]) for n in state["nodes"] if n["id"] != source})

    def test_promote_merge_alias_question_self_loop_studies_and_stable_id(self):
        a, b = self.seed()
        sec = self.service.read_target(doc_id=a["doc_id"])["toc"][-1]
        promoted = self.service.promote_section(a["doc_id"], sec["section_key"], "用法")
        self.assertEqual(self.service.promote_section(a["doc_id"], sec["section_key"]), promoted)
        self.service.save_node(dict(id=promoted, aliases=["旧入口"], old_questions=["原来怎么用"]))
        ref = next(n["refs"][0]["anchor_id"] for n in self.service.get_state()["nodes"] if n["id"] == promoted)
        line = self.service.save_edge(dict(a=promoted, b=b["id"], mode="known", question="何时用", evidence_anchor_id=ref))
        other = self.service.save_edge(dict(a=promoted, b=a["id"], question="邻近问题"))
        manager = self.jobs(lambda i, m:dict(explanation="解答"))
        manager.run_study(dict(target_id=line, question="何时"), silent)
        self.service.merge_nodes(promoted, b["id"])
        state = self.service.get_state()
        self.assertNotIn(promoted, [n["id"] for n in state["nodes"]])
        target = next(n for n in state["nodes"] if n["id"] == b["id"])
        self.assertIn("用法", target["aliases"])
        self.assertEqual(target["alias_anchors"]["旧入口"], ref)
        self.assertEqual(set(target["old_questions"]), {"何时用", "原来怎么用"})
        self.assertEqual(manager.get_study_history(b["id"])[0]["explanation"], "解答")
        self.assertEqual([(e["id"], e["a"]) for e in state["edges"]], [(other, b["id"])])
        self.assertIn("cloud:merged", (self.root / "b.md").read_text("utf-8"))
        self.assertIn("cloud:source @", (self.root / "b.md").read_text("utf-8"))
        self.assertNotIn(promoted, self.service.search("细节依据")["node_ids"])
        self.assertIn(b["id"], self.service.search("原来怎么用")["node_ids"])

    def test_reuse_before_explicit_pin_keeps_source_bytes_and_anchor(self):
        raw = b"\xef\xbb\xbf# Original\r\n\r\nbody\r\n"
        path = self.write("source.md", raw)
        self.write("reader.md", "# Reader\n")
        self.db.sync_workspace()
        doc = self.doc("source.md")
        sec = self.service.read_target(doc_id=doc)["toc"][-1]
        point = self.service.promote_section(doc, sec["section_key"])
        anchor = self.db.ensure_anchor(doc, sec["section_key"])
        self.service.reuse_anchor(anchor, self.doc("reader.md"))
        self.assertEqual(path.read_bytes(), raw)
        self.service.pin_anchor(anchor)
        self.assertIn(f"<!-- cloud:point {anchor} -->\r\n".encode(), path.read_bytes())
        self.assertEqual(self.db.rows("SELECT origin_anchor_id FROM nodes WHERE node_id=?", (point,))[0]["origin_anchor_id"], anchor)
        self.service.pin_anchor(self.db.ensure_anchor(doc))
        self.assertTrue(path.read_bytes().startswith(b"\xef\xbb\xbf<!-- cloud:note "))
        parts = self.service.read_target(doc_id=self.doc("reader.md"))["parts"]
        self.assertTrue(any(p["kind"] == "source" and "body" in p["text"] and p["via"] for p in parts))

    def test_shared_repair_pin_and_explicit_move_across_two_scans(self):
        section = "<!-- cloud:point movable -->\n## 小节\n\n移动正文\n"
        a = self.write("a.md", "# A\n\n" + section)
        b = self.write("b.md", b"\xef\xbb\xbf# B\r\n\r\n")
        example = self.write("ex.md", "<!-- cloud:example ex -->\n# 示例\n\n例文")
        self.write("reader.md", "![[ex]]\n\n![[lost]]")
        nodes = self.service.get_state()["nodes"]
        point = next(n for n in nodes if n["title"] == "小节")
        anchor = point["refs"][0]["anchor_id"]
        self.service.reuse_anchor(anchor, self.doc("reader.md"))
        a.write_text("# A\n\n## 噪声\n\n移动正文\n", encoding="utf-8")
        self.db.sync_workspace(force_hash=True)
        b.write_bytes(b.read_bytes() + section.replace("\n", "\r\n").encode())
        example.rename(self.root / "example new.md")
        self.db.sync_workspace(force_hash=True)
        read = self.service.read_target(anchor_id=anchor)
        self.assertEqual(read["doc_id"], self.doc("b.md"))
        self.assertEqual(self.db.rows("SELECT node_id FROM nodes WHERE title='小节'"), [{"node_id":point["id"]}])
        reader = self.doc("reader.md")
        read = self.service.read_target(doc_id=reader)
        self.assertTrue(read["needs_link_repair"])
        self.assertTrue(any(p["kind"] == "warning" for p in read["parts"]))
        path = self.service.resolve_open_path(doc_id=reader, repair=True)
        self.assertIn("example%20new.md", path.read_text("utf-8"))
        self.assertFalse(self.service.read_target(doc_id=reader)["needs_link_repair"])

    def test_edge_validation_retargeting_and_node_requirements(self):
        a, b = self.seed()
        empty = self.write("empty.md", "<!-- cloud:note empty -->\n# 空\n\n")
        self.db.sync_workspace()
        blank = self.db.ensure_anchor(self.doc(empty.name))
        with self.assertRaises(CloudError):
            self.service.save_node(dict(title="缺依据", gray=False))
        gray = self.service.save_node(dict(title="疑问", gray=True))
        edge = self.service.save_edge(dict(a=gray, b=b["id"], mode="gap", question="原因"))
        with self.assertRaises(CloudError):
            self.service.save_edge(dict(id=edge, mode="known", evidence_anchor_id=blank))
        self.service.save_edge(dict(id=edge, a=a["id"], b=gray, rusty=True, mode="known",
                                    evidence_anchor_id=b["refs"][0]["anchor_id"]))
        row = self.db.rows("SELECT * FROM edges")[0]
        self.assertEqual((row["gray"], row["source_id"], row["target_id"], row["rusty"]), (0, a["id"], gray, 1))
        self.assertIn(edge, self.service.search("目标正文")["edge_ids"])
        self.service.update_settings(7, "clc")
        self.assertEqual(self.service.settings(), dict(interval=7, taxonomy="clc"))
        self.assertEqual(self.service.rebuild_indexes()["indexed"], 3)

    def test_explicit_move_with_intermediate_duplicate_keeps_one_point(self):
        section = "<!-- cloud:point port -->\n## 定位\n\n依据\n"
        source = self.write("a.md", section)
        self.write("b.md", "# B\n")
        state = self.service.get_state()
        original = next(n for n in state["nodes"] if n["title"] == "定位")
        self.write("b.md", "# B\n\n" + section)
        points = [n for n in self.service.get_state()["nodes"] if n["title"] == "定位"]
        self.assertEqual([n["id"] for n in points], [original["id"]])
        self.assertEqual(points[0]["doc_id"], self.doc("a.md"))
        source.unlink()
        points = [n for n in self.service.get_state()["nodes"] if n["title"] == "定位"]
        self.assertEqual([(n["id"], n["doc_id"]) for n in points], [(original["id"], self.doc("b.md"))])

    def test_study_gray_edge_capture_idempotency_and_natural_collision(self):
        a, b = self.seed()
        edge = self.service.save_edge(dict(a=a["id"], b=b["id"], mode="gap", question="联系"))
        def ask(instruction, m):
            self.assertIn("按对象类型与位置", m["style"]["text"])
            self.assertEqual(len(m["nodes"]), 2)
            self.assertTrue(m["notes"])
            return dict(explanation=SECRET, draft="整理结论")
        manager = self.jobs(ask)
        manager.run_study(dict(target_id=edge, question="为什么"), silent)
        self.assertEqual(manager.get_study_history(edge)[0]["explanation"], SECRET)
        self.assertNotIn(SECRET, json.dumps(self.service.get_state()))
        result = self.service.capture_note(edge, "自然名", "整理结论", "first")
        self.assertEqual(result["rel_path"], "整理笔记/自然名.md")
        self.assertEqual(self.service.capture_note(edge, "自然名", "整理结论", "first"), result)
        self.assertEqual(self.service.capture_note(edge, "自然名", "另一篇", "second")["rel_path"], "整理笔记/自然名 (2).md")
        with self.assertRaises(CloudError):
            self.service.capture_note(edge, "自然名", "重用编号", "first")
        self.assertIn(result["anchor_id"], self.service.get_state()["edges"][0]["notes"])
        captured = self.service.capture_note(a["id"], "指定目录", "正文", "third", "专题")
        self.assertEqual(captured["rel_path"], "专题/指定目录.md")

    def test_study_finishes_after_its_edge_was_merged(self):
        a, b = self.seed()
        edge = self.service.save_edge(dict(a=a["id"], b=b["id"], question="关联"))
        def answer(instruction, material):
            self.service.merge_nodes(a["id"], b["id"])
            return dict(explanation="学习期间合并了两端")
        jobs = self.jobs(answer)
        receipt = jobs.run_study(dict(target_id=edge, question="为什么"), silent)
        self.assertEqual(receipt["target_id"], b["id"])
        self.assertEqual(jobs.get_study_history(b["id"])[0]["id"], receipt["study_id"])


class AuditTests(Workspace):
    def test_group_discard_partial_close_and_user_decisions(self):
        error = "这里说错了"
        section = "<!-- cloud:point spot -->\n## 段落\n"
        file = self.write("审阅.md", section + "甲 " + error + "\n乙 " + error + "\n")
        def ask(instruction, m):
            sites = [dict(ref=p["ref"], quote=error) for p in m["material"] if error in p["text"]]
            reports = [dict(cause="同因", summary="核对结论", kind="error", evidence=[e]) for e in sites]
            reports.append(dict(cause="想象", summary="无依据", evidence=[dict(ref="bad", quote="编造")]))
            resolved = [dict(id=f["id"], ref=e["ref"], quote=e["quote"]) for f in m["prior"] for e in f["evidence"]]
            return dict(findings=reports, resolved=resolved)
        jobs = self.jobs(ask)
        first = jobs.run_audit(silent)
        self.assertEqual((first["findings"], first["discarded"]), (1, 1))
        key = jobs.get_audit_list()[0]["id"]
        first = jobs.get_audit_detail(key)
        self.assertEqual(len(first["evidence"]), 2)
        self.assertEqual(len(first["nodes"]), 2)
        read = self.service.read_target(doc_id=self.doc("审阅.md"))
        self.assertEqual(len(read["comments"]), 2)
        for c in read["comments"]:
            self.assertEqual(file.read_text("utf-8")[c["raw_start"]:c["raw_end"]], error)
            self.assertEqual(c["line_end"], c["line_start"] + 1)
        self.service.update_finding(key, "later", "待核对")
        file.write_text(section + "插入一行\n甲 修正\n乙 " + error + "\n", encoding="utf-8")
        jobs.run_audit(silent)
        detail = jobs.get_audit_detail(key)
        self.assertEqual(detail["status"], "later")
        self.assertEqual(len(detail["evidence"]), 1)
        self.assertIn("乙", detail["evidence"][0]["context"])
        linked = self.service.finding_to_gray_node(key, "学习疑问")
        self.assertIn(linked["node_id"], jobs.get_audit_detail(key)["nodes"])
        self.assertEqual(jobs.get_audit_detail(key)["status"], "handled")
        self.assertEqual([c["status"] for c in self.service.read_target(doc_id=self.doc("审阅.md"))["comments"]], ["handled"])
        file.write_text(section + "全部修正", encoding="utf-8")
        jobs.run_audit(silent)
        self.assertEqual(jobs.get_audit_detail(key)["status"], "closed")
        self.assertEqual(jobs.get_audit_detail(key)["evidence"][0]["status"], "resolved")

    def test_kept_fingerprint_and_fresh_site_of_same_cause(self):
        file = self.write("notes.md", "前缀 错句 行尾")
        seen = []
        def ask(i, m):
            seen.extend(m["author_reasons"])
            return dict(findings=[dict(key="cause", summary="结论", evidence=[
                dict(ref=p["ref"], quote="错句") for p in m["material"]])])
        jobs = self.jobs(ask)
        jobs.run_audit(silent)
        key = jobs.get_audit_list()[0]["id"]
        self.service.update_finding(key, "kept", "特定版本成立")
        file.write_text("新增前文\n前缀 错句 行尾\n另一处 错句 已变化", encoding="utf-8")
        jobs.run_audit(silent)
        self.assertEqual(seen[-1]["reason"], "特定版本成立")
        self.assertEqual(jobs.get_audit_detail(key)["reason"], "特定版本成立")
        new = jobs.get_audit_list("new")
        self.assertEqual(len(new), 1)
        self.assertEqual(jobs.get_audit_detail(new[0]["id"])["evidence"][0]["context"], "另一处 错句 已变化")
        self.assertEqual(len(self.service.read_target(doc_id=self.doc("notes.md"))["comments"]), 1)

    def test_all_chunks_must_confirm_and_changed_revision_cannot_close(self):
        # One section spans two indivisible paragraphs / requests.
        file = self.write("long.md", "X" * 15000 + "\n\n" + "Y" * 15000 + "\n旧错误")
        mode = "initial"
        def ask(i, m):
            part = m["material"][0]
            if mode == "initial":
                return dict(findings=([dict(key="m", summary="需改", evidence=[dict(ref=part["ref"], quote="旧错误")])]
                                     if "旧错误" in part["text"] else []))
            if mode == "race" and "Y" in part["text"]:
                file.write_text(file.read_text("utf-8") + "\n外部编辑", encoding="utf-8")
            return dict(findings=[], resolved=[dict(id=f["id"], ref=e["ref"], quote=e["quote"])
                        for f in m["prior"] for e in f["evidence"] if mode != "partial" or "X" in part["text"]])
        jobs = self.jobs(ask)
        self.assertGreater(jobs.run_audit(silent)["batches"], 1)
        key = jobs.get_audit_list()[0]["id"]
        file.write_text(file.read_text("utf-8").replace("旧错误", "已修正"), encoding="utf-8")
        for mode in ("partial", "race"):
            jobs.run_audit(silent)
            self.assertEqual(jobs.get_audit_detail(key)["status"], "new")
        mode = "complete"
        jobs.run_audit(silent)
        self.assertEqual(jobs.get_audit_detail(key)["status"], "closed")

    def test_process_lock_recovery_and_single_worker(self):
        a, _ = self.seed()
        with self.db.transaction() as con:
            con.execute("INSERT INTO runs VALUES ('crash','audit','running',?,'{}')", (now_ts(),))
        entered, release = threading.Event(), threading.Event()
        def ask(i, m):
            entered.set()
            release.wait(6)
            return dict(explanation="读完")
        jobs = self.jobs(ask)
        self.assertEqual(jobs.list_runs()[0]["status"], "interrupted")
        jobs.start("study", dict(id=a["id"], question="如何"))
        try:
            self.assertTrue(entered.wait(3))
            with self.assertRaises(CloudError):
                jobs.start("audit")
            code = ("from knowledge_cloud.service import KnowledgeService\nfrom knowledge_cloud.jobs import JobManager\n"
                  "from knowledge_cloud.models import CloudError\nimport sys\n"
                  "j=JobManager(KnowledgeService(sys.argv[1]))\ntry:\n j.start('audit')\nexcept CloudError as e:\n"
                  " print(e.status,j.get_status()['kind'])\nfinally:\n j.close()")
            process = subprocess.run([sys.executable, "-B", "-c", code, str(self.root)], text=True, capture_output=True, timeout=6)
            self.assertEqual(process.stdout.strip(), "409 study", process.stderr)
        finally:
            release.set()
        jobs.worker.join(5)
        self.assertEqual(jobs.list_runs()[0]["status"], "completed")

    def test_overdue_scheduler_runs_once_and_saves_attempt(self):
        self.seed()
        self.service.update_settings(interval=1)
        called = threading.Event()
        def ask(i, m):
            called.set()
            return dict(findings=[])
        jobs = self.jobs(ask)
        self.assertTrue(called.wait(4))
        jobs.worker.join(5)
        self.assertEqual([r["status"] for r in jobs.list_runs()], ["completed"])
        self.assertLess(abs(time.time() - self.db.get_setting("last_audit_attempt")), 10)
        with self.assertRaises(CloudError):
            jobs.start("audit", scheduled=True)


class MigrationTests(Workspace):
    def test_snapshot_isolation_and_baseline_incremental_copy(self):
        self.write("科目/a.md", "原稿", source=True)
        self.write("b.md", "也是原稿", source=True)
        self.write(".private/h.md", "隐私", source=True)
        self.write("附录.bin", b"123", source=True)
        version = self.mig.snapshot()
        base = self.mig._baseline(version)
        self.assertEqual(set(base["hashes"]), {"科目/a.md", "b.md", "附录.bin"})
        self.mig.analyze(lambda i, m:dict(summary="已读", topics=["科目"], outline="编排"), silent)
        before = self.mig.get_migration_detail()
        key = next(i["id"] for i in before["items"] if i["sources"] == ["科目/a.md"])
        self.mig.apply_decision(dict(id=key, status="later", reason="稍后"))
        self.write("b.md", "修订的原稿", source=True)
        newer = self.mig.snapshot()
        self.assertNotEqual(version, newer)
        copied = self.mig.get_migration_detail()
        self.assertEqual([r["path"] for r in copied["reads"]], ["科目/a.md"])
        self.assertEqual([i["status"] for i in copied["items"]], ["later"])
        self.assertEqual(self.mig.get_original(version, "b.md")["text"], "也是原稿")
        self.mig.archive(version).joinpath("b.md").write_text("篡改", encoding="utf-8")
        with self.assertRaises(CloudError):
            self.mig.get_original(version, "b.md")
        for source in (self.root, self.base, self.root / ".cloud"):
            with self.assertRaises(CloudError):
                MigrationService(self.service, source).snapshot()

    def test_snapshot_skips_redirect_and_disambiguates_natural_target(self):
        self.write("a.md", "不应覆盖")
        self.write("a.md", "旧稿正文", source=True)
        link = self.src / "redirect"
        if os.name == "nt":
            import _winapi
            _winapi.CreateJunction(str(self.root), str(link))
        else:
            link.symlink_to(self.root, target_is_directory=True)
        version = self.mig.snapshot()
        self.assertEqual(list(self.mig._baseline(version)["hashes"]), ["a.md"])
        self.mig.analyze(lambda i, m: dict(outline="编排", summary="摘要"), silent)
        self.assertEqual(self.mig.get_migration_detail()["items"][0]["target_rel_path"], "a (2).md")

    def test_semantic_read_draft_resume_preserves_manual_draft(self):
        # The oversized fenced block and formula must survive intact in both passes.
        fence = "\x60\x60\x60py\n" + "x" * 26000 + "\n\x60\x60\x60"
        formula = "$$\n" + "y" * 11000 + "\n$$"
        self.write("数值/分析.md", "# 标题\n\n" + fence + "\n\n" + formula, source=True)
        self.mig.snapshot()
        seen = []
        def read(i, m):
            if "reads" in m:
                return dict(outline="大纲", groups=[])
            seen.append(m["text"])
            if len(seen) == 2:
                raise RuntimeError("暂停")
            return dict(summary="摘要", topics=["数值"])
        with self.assertRaises(RuntimeError):
            self.mig.analyze(read, silent)
        self.assertEqual(len(self.mig.get_migration_detail()["reads"]), 1)
        self.mig.analyze(read, silent)
        self.assertEqual(seen.count(seen[0]), 1)
        self.assertTrue(any(fence in s for s in seen))
        self.assertTrue(any(formula in s for s in seen))
        detail = self.mig.get_migration_detail()
        item = detail["items"][0]
        self.assertEqual(item["target_rel_path"], "数值/分析.md")
        self.assertTrue(all(r["raw_end"] > r["raw_start"] and r["content_sha256"] for r in detail["reads"]))
        calls = []
        def draft(i, m):
            self.assertEqual(m["style"]["sha256"], extract_style_guide()["sha256"])
            calls.append(m["part"])
            if len(calls) == 2:
                raise RuntimeError("中断")
            return dict(body=m["sources"][0]["text"])
        with self.assertRaises(RuntimeError):
            self.mig.draft_item(item["id"], draft, silent)
        self.mig.apply_decision(dict(id=item["id"], status="save_draft", draft="本人改稿"))
        receipt = self.mig.draft_item(item["id"], draft, silent)
        self.assertTrue(receipt["edited_preserved"])
        self.assertGreater(receipt["sections"], 1)
        self.assertEqual(calls.count(1), 1)
        latest = self.mig.get_migration_detail()["items"][0]
        self.assertEqual(latest["draft"], "本人改稿")
        self.assertIn(formula, latest["ai_draft"])

    def plan_images(self):
        self.write("甲/文章.md", "![一](figures/图.png)\n", source=True)
        self.write("乙/文章.md", '<img alt="二" src="figures/图.png" style="zoom:50%">', source=True)
        self.write("甲/figures/图.png", PNG + b"A", source=True)
        self.write("乙/figures/图.png", PNG + b"B", source=True)
        version = self.mig.snapshot()
        def ask(i, m):
            if "reads" in m:
                return dict(outline="总纲", groups=[dict(sources=["甲/文章.md", "乙/文章.md"])])
            return dict(summary="图示", topics=["图"])
        self.mig.analyze(ask, silent)
        item = self.mig.get_migration_detail()["items"][0]
        return version, item

    def test_portable_assets_and_interrupted_two_phase_commit(self):
        version, item = self.plan_images()
        key = item["id"]
        original = self.mig.get_original(version, "乙/文章.md")
        sig = original["assets"]["figures/图.png"]["url"].split("=")[1]
        self.assertEqual(self.service.resolve_signed_asset(sig)[0].read_bytes(), PNG + b"B")
        draft = self.mig.get_original_draft(version, key)["body"]
        self.assertIn("zoom:50%", draft)
        self.mig.apply_decision(dict(id=key, status="save_draft", draft=draft))
        calls = []
        def interrupted(path, data, **kw):
            if calls:
                raise OSError("模拟断电")
            calls.append(path)
            atomic_write_bytes(path, data, **kw)
        with patch("knowledge_cloud.migration.atomic_write_bytes", side_effect=interrupted), self.assertRaises(OSError):
            self.mig.apply_decision(dict(id=key, status="applied"))
        pending = self.mig.get_migration_detail()["items"][0]["pending_commit_json"]
        self.assertEqual(len(pending["assets"]), 2)
        self.assertNotEqual(pending["assets"][0]["rel_path"], pending["assets"][1]["rel_path"])
        with build_server(self.root, self.src) as restarted:
            self.assertEqual(restarted.recovery, dict(recovered=[key], faults={}))
            m = restarted.migration
            self.assertEqual(m.apply_decision(dict(id=key, status="applied"))["status"], "applied")
            self.assertEqual(m.recover_pending_commits()["recovered"], [])
        for asset in pending["assets"]:
            self.assertTrue(asset["rel_path"].startswith("甲/文章.assets/"))
            self.assertEqual(sha256_bytes((self.root / asset["rel_path"]).read_bytes()), asset["sha256"])
        doc = self.service.read_target(doc_id=self.doc("甲/文章.md"))
        self.assertEqual(len(doc["assets"]), 2)
        self.assertTrue(all(r["status"] == "ok" for r in doc["assets"].values()))
        self.assertEqual(self.mig.get_migration_detail()["items"][0]["status"], "applied")

    def test_hash_and_conflicting_target_never_overwritten(self):
        version, item = self.plan_images()
        key = item["id"]
        draft = self.mig.get_original_draft(version, key)["body"]
        self.mig.apply_decision(dict(id=key, status="save_draft", draft=draft))
        source = self.mig.archive(version) / item["sources"][0]
        original = source.read_bytes()
        source.write_bytes(b"changed")
        with self.assertRaises(CloudError):
            self.mig.apply_decision(dict(id=key, status="applied"))
        self.assertNotIn("pending_commit_json", self.mig.get_migration_detail()["items"][0])
        source.write_bytes(original)
        conflict = self.write(item["target_rel_path"], "本人已有工作")
        with self.assertRaises(CloudError):
            self.mig.apply_decision(dict(id=key, status="applied"))
        self.assertIn(key, self.mig.recover_pending_commits()["faults"])
        self.assertEqual(conflict.read_text("utf-8"), "本人已有工作")


class TransportTests(unittest.TestCase):
    def test_cli_explicit_workspace_and_no_browser(self):
        with patch("knowledge_cloud.cli.build_server") as build, patch("knowledge_cloud.cli.webbrowser.open") as browser:
            server = build.return_value.__enter__.return_value
            server.address = "127.0.0.1:1234"
            with redirect_stdout(io.StringIO()):
                main(["--workspace", "独立工作区", "--source", "旧稿", "--port", "1234", "--no-browser"])
            build.assert_called_once_with(Path("独立工作区"), Path("旧稿"), 1234)
            server.serve_forever.assert_called_once()
            browser.assert_not_called()

    def test_actual_style_and_fallback(self):
        style = extract_style_guide()
        self.assertEqual(sha256_text(style["text"]), style["sha256"])
        expected = Path(style["source"]).read_text("utf-8").split("\n## 五、")[0].strip()
        self.assertEqual(style["text"], expected)
        for phrase in ("按对象类型与位置的选择对照表", "标志性词汇与衔接表达", "应避免的外部/AI 常见套话", "反过拟合提醒"):
            self.assertIn(phrase, style["text"])
        with tempfile.TemporaryDirectory() as empty:
            self.assertEqual(extract_style_guide(Path(empty))["source"], "builtin")

    @patch("knowledge_cloud.ai_client.shutil.which", return_value="agy")
    @patch("knowledge_cloud.ai_client.subprocess.Popen")
    def test_cli_material_envelope_quota_redaction_and_interrupt(self, popen, which):
        client = AgyGeminiClient()
        packet = dict(status="SUCCESS", response=json.dumps(dict(answer="完成")))
        process = popen.return_value.__enter__.return_value
        process.returncode = 0
        captured = []
        def receive(timeout):
            args, kw = popen.call_args
            folder = Path(kw["cwd"])
            self.assertIn("--mode", args[0])
            self.assertIn("material.json", args[0][-1])
            captured.append(folder)
            self.assertEqual(json.loads((folder / "material.json").read_text("utf-8"))["note"], "甲" * 31000)
            return json.dumps(packet), ""
        process.communicate.side_effect = receive
        self.assertEqual(client.ask("阅读", dict(note="甲" * 31000)), dict(answer="完成"))
        self.assertFalse(captured[0].exists())
        process.communicate.side_effect = None
        process.returncode = 1
        process.communicate.return_value = ("", "quota Bearer TOKEN-SECRET")
        with self.assertRaises(CloudError) as exc:
            client.ask("读", {})
        self.assertNotIn("TOKEN-SECRET", str(exc.exception))
        self.assertEqual(exc.exception.status, 429)
        process.returncode = 0
        process.communicate.return_value = (json.dumps(dict(response="{} trailing")), "")
        with self.assertRaises(CloudError):
            client.ask("读", {})
        stop = threading.Event()
        def canceled(timeout):
            stop.set()
            if timeout == 2:
                return "", ""
            raise subprocess.TimeoutExpired("agy", timeout)
        process.communicate.side_effect = canceled
        with self.assertRaises(CloudError):
            client.ask("读", {}, stop)
        process.terminate.assert_called_once()


class HttpTests(Workspace):
    def setUp(self):
        super().setUp()
        self.write("子目录/笔记.md", ("# 主标题\r\n\r\n## 正文\r\n" + SECRET + "\r\n"
                    "![图片](../images/a.png) ![矢量](figures/a.svg) ![假](figures/fake.png)\r\n"
                    "[例](../例.md \"cloud:example sample\")").encode())
        self.write("例.md", "<!-- cloud:example sample -->\n# 数值\n\n唯一算例命中")
        self.write("images/a.png", PNG + b"ok")
        self.write("子目录/figures/a.svg", SVG)
        self.write("子目录/figures/fake.png", b"MZ")
        self.write("旧稿.md", "![原图](images/旧.png)\n原文", source=True)
        self.write("images/旧.png", PNG + b"old", source=True)
        def ask(i, m):
            if "material" in m:
                p = next(p for p in m["material"] if SECRET in p["text"])
                return dict(findings=[dict(cause="核对", summary="审阅", evidence=[dict(ref=p["ref"], quote=SECRET)])])
            return dict(explanation="学习记录" + SECRET, summary="旧稿摘要", outline="总纲", body="迁移草稿" + SECRET)
        self.server = build_server(self.root, self.src, ask=ask)
        self.thread = threading.Thread(target=self.server.serve_forever, kwargs=dict(poll_interval=.02))
        self.thread.start()
        self.addCleanup(self.close_server)

    def close_server(self):
        self.server.shutdown()
        self.thread.join()
        self.server.server_close()

    def request(self, path, body=None, *, key=True, headers=None, raw=False):
        with closing(HTTPConnection("127.0.0.1", self.server.server_port, timeout=5)) as conn:
            h = {"Host":self.server.address}
            if key:
                h["X-Cloud-Key"] = self.server.token
            if body is not None:
                h["Origin"] = "http://" + self.server.address
                h["Content-Type"] = "application/json"
            h.update(headers or {})
            payload = body if isinstance(body, bytes) else json.dumps(body).encode() if body is not None else None
            conn.request("POST" if payload is not None else "GET", path, body=payload, headers=h)
            response = conn.getresponse()
            data = response.read()
            return response.status, dict(response.getheaders()), data if raw else json.loads(data)

    def api(self, route, **query):
        code, _, value = self.request("/api/" + route + ("?" + urlencode(query) if query else ""))
        self.assertEqual(code, 200, value)
        return value

    def action(self, op, **fields):
        code, _, value = self.request("/api/action", dict(op=op, **fields))
        self.assertEqual(code, 200, value)
        return value

    def job(self, kind, **fields):
        receipt = self.action("job", kind=kind, **fields)
        self.server.jobs.worker.join(5)
        run = next(r for r in self.api("runs") if r["id"] == receipt["id"])
        self.assertEqual(run["status"], "completed", run)
        return run

    def test_loopback_auth_static_headers_and_invalid_input(self):
        for route, h in (("/api/state", {"Host":"localhost"}), ("/api/state", {"Origin":"http://else.invalid"}),
                        ("/", {"Host":"invalid"})):
            self.assertEqual(self.request(route, headers=h)[0], 403)
        self.assertEqual(self.request("/api/state", key=False)[0], 403)
        self.assertEqual(self.request("/api/action", b"x" * 4_000_001)[0], 413)
        self.assertEqual(self.request("/api/action", {"op":"snapshot"}, headers={"Origin":"null"})[0], 403)
        self.assertEqual(self.request("/api/action", {"op":"snapshot"}, key=False)[0], 403)
        for body in (b"broken-json", [], {}, dict(op="unknown"), dict(op="promote_section")):
            code, _, error = self.request("/api/action", body)
            self.assertEqual(code, 400)
            self.assertIn("error", error)
        self.assertEqual(self.request("/api/search?limit=x")[0], 400)
        self.assertEqual(self.request("/missing.js", raw=True)[0], 404)
        for route, mime in (("/", "text/html; charset=utf-8"), ("/main.js", "text/javascript; charset=utf-8"),
                           ("/vendor/markdown-it.esm.min.mjs", "text/javascript; charset=utf-8"),
                           ("/vendor/katex/katex.min.css", "text/css; charset=utf-8"),
                           ("/vendor/katex/fonts/KaTeX_Main-Regular.woff2", "font/woff2")):
            code, h, data = self.request(route, key=False, raw=True)
            self.assertEqual((code, h["Content-Type"]), (200, mime))
            self.assertEqual(h["X-Content-Type-Options"], "nosniff")
            self.assertIn("frame-ancestors 'none'", h["Content-Security-Policy"])
            self.assertIn("style-src 'self'; style-src-attr 'unsafe-inline';", h["Content-Security-Policy"])
            if route == "/":
                self.assertIn(self.server.token.encode(), data)
                self.assertNotIn(b"{{token}}", data)

    def test_signed_images_tamper_expiry_mime_and_ownership(self):
        doc = self.doc("子目录/笔记.md")
        read = self.api("read", doc_id=doc)
        self.assertEqual(read["assets"]["figures/fake.png"]["status"], "missing")
        url = read["assets"]["../images/a.png"]["url"]
        self.assertNotIn(self.server.token, url)
        code, h, data = self.request(url, key=False, raw=True)
        self.assertEqual((code, data), (200, PNG + b"ok"))
        self.assertEqual(h["Content-Type"], "image/png")
        self.assertEqual(h["Cross-Origin-Resource-Policy"], "same-origin")
        svg = self.request(read["assets"]["figures/a.svg"]["url"], raw=True, key=False)
        self.assertEqual(svg[1]["Content-Security-Policy"], "default-src 'none'; sandbox")
        self.assertEqual(svg[1]["Content-Type"], "image/svg+xml")
        self.assertEqual(self.request(url[:-1] + ("x" if url[-1] != "x" else "y"), key=False)[0], 403)
        for owner, path, ttl in ((doc, "images/a.png", -1), (doc, "../images/a.png", 99),
                               (self.doc("例.md"), "images/a.png", 99), (doc, "子目录/figures/fake.png", 99)):
            sig = self.server.service.sign_asset("workspace", owner, path, ttl)
            self.assertNotEqual(self.request("/api/asset?sig=" + sig, key=False)[0], 200)
        (self.root / "images/a.png").write_bytes(b"forged")
        self.assertEqual(self.request(url, key=False)[0], 415)

    def test_signed_image_revoked_when_directory_becomes_redirect(self):
        doc = self.doc("子目录/笔记.md")
        url = self.api("read", doc_id=doc)["assets"]["../images/a.png"]["url"]
        images = self.root / "images"
        outside = self.base / "moved-images"
        images.rename(outside)
        if os.name == "nt":
            import _winapi
            _winapi.CreateJunction(str(outside), str(images))
        else:
            images.symlink_to(outside, target_is_directory=True)
        self.assertNotEqual(self.request(url, key=False)[0], 200)

    def test_api_read_search_edit_study_audit_and_migration(self):
        state = self.api("state")
        self.assertEqual((state["source_name"], state["settings"]["mode"]), (self.src.name, ""))
        self.db.set_setting("mode", "trial")
        self.assertEqual(self.api("state")["settings"]["mode"], "trial")
        self.assertNotIn(SECRET, json.dumps(state))
        doc = self.doc("子目录/笔记.md")
        reading = self.api("read", doc_id=doc)
        sec = next(s for s in reading["toc"] if s["title"] == "正文")
        point = self.action("promote_section", doc_id=doc, section_key=sec["section_key"])
        self.assertIn(point, self.api("search", q=SECRET)["node_ids"])
        hits = self.api("search", q="唯一算例命中", limit=0)
        self.assertIn(point, hits["node_best_anchor"])
        self.assertTrue(self.api("anchors"))
        gray = self.action("save_node", title="疑问", gray=True)
        line = self.action("save_edge", a=gray, b=point, mode="gap", question="原理")
        self.job("study", target_id=line, question="如何理解")
        self.assertIn(SECRET, self.api("study", target_id=line)[0]["explanation"])
        self.job("audit")
        finding = self.api("audit", status="new")[0]
        self.assertEqual(self.api("audit", finding_id=finding["id"])["evidence"][0]["quote"], SECRET)
        self.action("update_finding", finding_id=finding["id"], status="kept", reason="已决定")
        self.assertEqual(self.api("audit", status="kept")[0]["id"], finding["id"])
        version = self.action("snapshot")
        self.job("analyze")
        item = self.api("migration")["items"][0]
        self.job("draft", item_id=item["id"])
        orig = self.api("original", version=version, path="旧稿.md")
        self.assertEqual(self.request(orig["assets"]["images/旧.png"]["url"], key=False, raw=True)[2], PNG + b"old")
        self.assertIn("assets/", self.api("original-draft", version=version, item_id=item["id"])["body"])
        state = self.api("state")
        self.assertEqual(state["migration_summary"]["items"], 1)
        self.assertNotIn(SECRET, json.dumps(state))
        self.assertIsNone(self.api("job"))
        self.assertEqual(len(state["runs_recent"]), 4)
        self.assertEqual(self.action("apply_decision", id=item["id"], status="excluded")["status"], "excluded")


