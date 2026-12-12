"""Offline acceptance against read-only source files and disposable, independent libraries."""
from collections import Counter
from contextlib import closing, contextmanager
import hashlib
from http.client import HTTPConnection
import json
import os
from pathlib import Path
from queue import Queue
import re
import shutil
from statistics import median
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Thread
from time import perf_counter
import unittest
from unittest.mock import patch
from urllib.parse import unquote, urlencode, urlsplit

from MyCloud.demo import prepare_demo, prepare_trial
from MyCloud.markdown_store import semantic_chunks
from MyCloud.models import CloudError
from MyCloud.server import build_server
from MyCloud.service import KnowledgeService


CLOUD = Path(__file__).resolve().parents[1]
NOTES = CLOUD / "ExampleNotes"
# Independent inventory and counts of H1, H2, embedded images, display formulas and fenced blocks.
PROFILE = {
    "计算示例/数值方法样例.md": (4, 2, 6, 13, 2),
    "工具示例/系统入门样例.md": (11, 9, 11, 0, 46),
    "编程示例/并行示例/并行架构样例.md": (14, 29, 48, 0, 0),
    "算法示例/归约算法样例.md": (6, 5, 7, 35, 17),
}
SAMPLES = CLOUD / "samples"


def inventory():
    result = {}
    for rel in PROFILE:
        note = NOTES / rel
        for path in [note, *note.with_suffix(".assets").rglob("*")]:
            if path.is_file():
                with path.open("rb") as f:
                    digest = hashlib.file_digest(f, "sha256").hexdigest()
                result[path.relative_to(NOTES).as_posix()] = digest, path.stat().st_mtime_ns
    return result


def setUpModule():
    before = inventory()

    def verify_sources():
        unittest.TestCase().assertEqual(inventory(), before)
        print(f"原稿守卫 {len(before)}/{len(before)} 个文件 SHA-256 与 mtime_ns 一致")

    unittest.addModuleCleanup(verify_sources)


def request(address, path, token=None, payload=None):
    headers = {"X-Cloud-Key": token} if token else {}
    data = None
    if payload is not None:
        headers.update({"Origin": "http://" + address, "Content-Type": "application/json"})
        data = json.dumps(payload).encode()
    with closing(HTTPConnection(address, timeout=15)) as conn:
        conn.request("POST" if data is not None else "GET", path, body=data, headers=headers)
        response = conn.getresponse()
        return response.status, response.read()


def api(server, route, **query):
    status, data = request(server.address, "/api/" + route + "?" + urlencode(query), server.token)
    if status != 200:
        raise AssertionError((route, status, data.decode()))
    return json.loads(data)


@contextmanager
def serving(work, old, ask=None):
    def offline(*args):
        raise AssertionError("隔离验收不能调用外部模型")

    with build_server(work, old, ask=ask or offline) as server:
        thread = Thread(target=server.serve_forever, kwargs={"poll_interval": .02})
        thread.start()
        try:
            yield server
        finally:
            server.shutdown()
            thread.join()


def markdown_structure(case, text):
    # Scan the literal delimiters independently so parser and chunker cannot share a false positive.
    fence = ""
    formula = False
    formulas = fences = 0
    h1s = []
    for line in text.split("\n"):
        marker = re.fullmatch(r" {0,3}(\x60{3,}|~{3,})(.*)", line)
        if fence:
            if marker and marker[1].startswith(fence) and not marker[2].strip():
                fence = ""
        elif line.strip() == "$$":
            formulas += not formula
            formula = not formula
        elif not formula and marker:
            fences += 1
            fence = marker[1]
        elif not formula and line.startswith("# "):
            h1s.append(line[2:])
    case.assertEqual((fence, formula), ("", False), "代码或公式跨越分块边界")
    return h1s, formulas, fences


class TrialTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.area = Path(cls.enterClassContext(TemporaryDirectory()))
        cls.work, cls.old = prepare_trial(destination=cls.area / "试迁")

    def test_verified_whitelist_copies_snapshot_and_reuse(self):
        files = inventory()
        with serving(self.work, self.old) as server:
            state = api(server, "state")
            self.assertEqual(state["settings"]["mode"], "trial")
            self.assertEqual(state["faults"], [])
            self.assertEqual(state["runs_recent"], [])
            self.assertEqual(state["migration_summary"]["status"], "snapshot")
            self.assertEqual(api(server, "migration")["items"], [])
            self.assertFalse(self.old.is_relative_to(self.work) or self.work.is_relative_to(self.old))
            archive = server.migration.archive(state["migration_summary"]["version"])
            for root in (self.old, self.work, archive):
                actual = {p.relative_to(root).as_posix() for p in root.rglob("*")
                          if p.is_file() and ".cloud" not in p.relative_to(root).parts}
                self.assertEqual(actual, files.keys())
            for rel, (expected, _) in files.items():
                paths = [root / rel for root in (NOTES, self.old, self.work, archive)]
                self.assertEqual(len({(p.stat().st_dev, p.stat().st_ino) for p in paths}), len(paths))
                for p in paths[1:]:
                    self.assertEqual(hashlib.sha256(p.read_bytes()).hexdigest(), expected, p)
            gray, = [n for n in state["nodes"] if n["gray"]]
            self.assertEqual((gray["title"], gray["topics"]), ("在线 Softmax 与数值溢出", ["算法示例"]))
            nodes = {n["id"]: n["title"] for n in state["nodes"]}
            edge, = state["edges"]
            self.assertEqual({nodes[edge["a"]], nodes[edge["b"]]}, {"数值方法样例", "归约算法样例"})
            self.assertEqual((edge["mode"], edge["question"]),
                             ("gap", "FP32/低精度舍入误差如何影响 Flash Attention 的在线 Softmax 归约精度？"))
            with patch("MyCloud.demo._copy_trial", side_effect=AssertionError):
                self.assertEqual(prepare_trial(destination=self.work.parent), (self.work, self.old))
            self.assertEqual(api(server, "state")["nodes"], state["nodes"])

    def test_all_sections_and_semantic_chunks_lossless(self):
        service = KnowledgeService(self.work)
        rows = service.db.rows("SELECT doc_id,rel_path,title,status FROM documents")
        self.assertCountEqual([r["rel_path"] for r in rows], PROFILE)
        for row in rows:
            rel, key = row["rel_path"], row["doc_id"]
            with self.subTest(path=rel):
                self.assertEqual((row["status"], row["title"]), ("ok", Path(rel).stem))
                text = (self.old / rel).read_text("utf-8-sig")
                _, doc = service.document(key)
                indexed = service.db.rows("SELECT level,title,text FROM sections_idx WHERE doc_id=? ORDER BY rowid", (key,))
                self.assertEqual("".join(s["text"] for s in indexed), text)
                self.assertEqual(doc.lf_text, text)
                levels = Counter(s["level"] for s in indexed)
                image_count = service.db.rows("SELECT count(*) n FROM assets_manifest WHERE doc_id=?", (key,))[0]["n"]
                headings, formulas, fences = markdown_structure(self, text)
                self.assertEqual((levels[1], levels[2], image_count, formulas, fences), PROFILE[rel])
                self.assertEqual([s["title"] for s in indexed if s["level"] == 1], headings)
                chunks = semantic_chunks(text, doc.sections, target_chars=20000, max_chars=24000)
                self.assertEqual("".join(c["text"] for c in chunks), text)
                pos = formulas = fences = 0
                for c in chunks:
                    self.assertEqual((pos, c["text"]), (c["raw_start"], text[pos:c["raw_end"]]))
                    self.assertLessEqual(len(c["text"]), 24000)
                    _, f, b = markdown_structure(self, c["text"])
                    formulas += f
                    fences += b
                    pos = c["raw_end"]
                self.assertEqual((formulas, fences), PROFILE[rel][-2:])
                print(f"{row['title']} {len(text)} 字符，{len(chunks)} 块，最大 {max(len(c['text']) for c in chunks)} 字符")

    def test_search_ranking_latency_and_state_size(self):
        with serving(self.work, self.old) as server:
            code, data = request(server.address, "/api/state", server.token)
            self.assertEqual(code, 200)
            self.assertLess(len(data), 100_000)
            print(f"/api/state {len(data)} 字节")
            lookup = {n["doc_id"]: n["refs"][0]["rel_path"] for n in json.loads(data)["nodes"] if n["refs"]}
            for rel in PROFILE:
                original = (self.old / rel).read_text("utf-8-sig")
                self.assertNotIn(next(line for line in original.splitlines() if len(line) > 60), data.decode())
            for query, doc, title in [
                ("监听端口 ss", "系统入门样例", "ss（socket statistics）"),
                ("Welford", "归约算法样例", "Welford算法"),
                ("Tensor Memory Accelerator", "并行架构样例", "TMA"),
                ("E8M0", "数值方法样例", "数学原理与公式"),
                ("栈", None, None), ("ss", "系统入门样例", "ss（socket statistics）"),
            ]:
                with self.subTest(query=query):
                    timings = []
                    for _ in range(5):
                        start = perf_counter()
                        result = api(server, "search", query=query)
                        timings.append((perf_counter() - start) * 1000)
                    self.assertLess(max(timings), 1000, query)
                    hit = result["snippets"][0]
                    if doc:
                        self.assertEqual(Path(lookup[hit["doc_id"]]).stem, doc)
                        self.assertEqual(hit["title"], title)
                    else:
                        self.assertTrue(all("栈" in s["snippet"] for s in result["snippets"]))
                    src = (self.old / lookup[hit["doc_id"]]).read_text("utf-8-sig")
                    self.assertEqual(src[hit["raw_start"]:hit["raw_end"]], hit["snippet"])
                    words = {hit["snippet"][a:b].lower() for a, b in hit["match_ranges"]}
                    expected = ["监听", "端口", "ss"] if query == "监听端口 ss" else query.lower().split()
                    self.assertTrue(set(expected) <= words, words)
                    print(f"检索 {query} 5 次 HTTP 中位 {median(timings):.2f} ms，最大 {max(timings):.2f} ms，"
                          f"{result['total']} 个小节，首条 {hit['title']}")

    def test_http_images_match_every_source_byte(self):
        downloaded = 0
        with serving(self.work, self.old) as server:
            for r in server.service.db.rows("SELECT rel_path,doc_id FROM documents"):
                rel = r["rel_path"]
                read = api(server, "read", doc_id=r["doc_id"])
                original = (self.old / rel).read_text("utf-8-sig")
                self.assertEqual("".join(p["text"] for p in read["parts"]), original)
                self.assertEqual(len(read["assets"]), PROFILE[rel][2])
                images = re.findall(r'<img\b[^>]*?\bsrc="([^"]+)"|!\[[^\]\n]*\]\(([^)\n]+)\)', original)
                self.assertEqual(set(read["assets"]), {html or md for html, md in images})
                self.assertEqual([e["title"] for e in read["toc"] if e["level"] == 1],
                                 markdown_structure(self, original)[0])
                for src, info in read["assets"].items():
                    self.assertEqual(info["status"], "ok", src)
                    self.assertRegex(info["url"], r"^/api/asset\?sig=[\w-]+\.[\w-]+$")
                    status, body = request(server.address, info["url"])
                    self.assertEqual(status, 200, src)
                    self.assertEqual(body, (NOTES / rel).parent.joinpath(unquote(src)).read_bytes())
                    downloaded += 1
        self.assertEqual(downloaded, 72)

    def test_migration_review_apply_portable_assets_and_rebuild(self):
        work = self.area / "迁入空库"
        audit_quote = "要求量化系数是2的次幂（power-of-two）"

        def recorded(instruction, material):
            if "material" in material:
                findings = [dict(cause="量化系数边界", summary="复核系数的适用条件", kind="boundary",
                                 evidence=[dict(ref=p["ref"], quote=audit_quote)])
                            for p in material["material"] if audit_quote in p["text"]]
                return dict(findings=findings)
            if "reads" in material:
                return dict(outline="四篇分别审阅", groups=[])
            if "sources" in material:
                return dict(body="".join(p["text"] for p in material["sources"]))
            return dict(summary=material["title"], topics=["待审"])

        with serving(work, self.old, ask=recorded) as server:
            m, service = server.migration, server.service
            version = m.snapshot()
            m.analyze(recorded, lambda _: None)
            details = api(server, "migration")
            self.assertCountEqual(details["notes"], PROFILE)
            for rel in PROFILE:
                text = (self.old / rel).read_text("utf-8-sig")
                reads = sorted((r for r in details["reads"] if r["path"] == rel), key=lambda r: r["raw_start"])
                pos = 0
                for read in reads:
                    self.assertEqual(read["raw_start"], pos)
                    pos = read["raw_end"]
                    digest = hashlib.sha256(text[read["raw_start"]:pos].encode()).hexdigest()
                    self.assertEqual(read["content_sha256"], digest)
                self.assertEqual(pos, len(text))
            first, second, *_ = details["items"]
            def decide(item, action, **values):
                return request(server.address, "/api/action", server.token, dict(
                    op="apply_decision", item_id=item["id"], version=version, decision=action, **values))

            collision = second["target_rel_path"].replace("Flash", "FLASH").replace("Linux", "LINUX")
            self.assertEqual(decide(first, "save_draft", target_rel_path=collision)[0], 409)
            for item in details["items"]:
                rel, = item["sources"]
                name = Path(rel).stem + " 研读"
                target, title = "专题/" + name + ".md", Path(rel).stem + "审阅结论"
                m.draft_item(item["id"], recorded, lambda _: None)
                draft = m._item(item["id"])["draft"]
                code, _ = decide(item, "save_draft", title=title, target_rel_path=target.replace("/", "\\"),
                                 topics=" 交叉 | 审阅 | 交叉 ", draft=draft, reason="已逐图对照")
                self.assertEqual(code, 200)
                saved = next(s for s in api(server, "migration")["items"] if s["id"] == item["id"])
                self.assertEqual((saved["title"], saved["target_rel_path"], saved["topics"], saved["status"]),
                                 (title, target, ["交叉", "审阅"], "pending"))
                self.assertTrue(all(a["dest"].startswith(name + ".assets/") for a in saved["asset_map_json"]))
                self.assertFalse((work / target).exists())
                self.assertEqual(decide(item, "applied", title=title, topics=saved["topics"], target_rel_path=target,
                                        draft=saved["draft"])[0], 200)
                self.assertEqual((work / target).read_bytes(), saved["draft"].encode())
                before = (self.old / rel).with_suffix(".assets")
                after = (work / target).with_suffix(".assets")
                self.assertEqual({p.relative_to(before) for p in before.rglob("*") if p.is_file()},
                                 {p.relative_to(after) for p in after.rglob("*") if p.is_file()})
                for p in before.rglob("*"):
                    if p.is_file():
                        self.assertEqual((after / p.relative_to(before)).read_bytes(), p.read_bytes())
                node, = [n for n in api(server, "state")["nodes"] if n["title"] == title]
                self.assertEqual(node["topics"], saved["topics"])
                read = api(server, "read", doc_id=node["doc_id"])
                self.assertEqual(len(read["assets"]), PROFILE[rel][2])
                for src, a in read["assets"].items():
                    self.assertTrue(unquote(src).startswith(after.name + "/"), src)
                    self.assertEqual(request(server.address, a["url"]), (200, (before / Path(unquote(src)).name).read_bytes()))
            reviewed = api(server, "migration")["items"]
            self.assertTrue(all(i["status"] == "applied" and i["reason"] == "已逐图对照" for i in reviewed))
            hit = api(server, "search", query="E8M0")["snippets"][0]
            personal = service.promote_section(hit["doc_id"], hit["section_key"], title="量化系数的选取")
            gray = service.save_node(dict(title="还需核对的精度边界"))
            service.save_edge(dict(a=gray, b=personal, mode="gap", question="量化会影响哪一步？"))
            report = server.jobs.run_audit(lambda _: None)
            self.assertEqual((report["documents"], report["findings"], report["discarded"]), (4, 1, 0))
            finding, = api(server, "audit")
            service.update_finding(finding["id"], "kept", "已核对原文中的适用条件")
            comment = api(server, "audit", finding_id=finding["id"])
            self.assertEqual(comment["evidence"][0]["quote"], audit_quote)
            state = api(server, "state")
            self.assertEqual(service.rebuild_indexes(), {"indexed": 4})
            self.assertEqual(api(server, "state"), state)
            self.assertEqual(api(server, "migration")["items"], reviewed)
            self.assertEqual(api(server, "audit", finding_id=finding["id"]), comment)
            self.assertEqual(api(server, "search", query="E8M0")["snippets"][0], hit)

    def test_cli_modes_from_temporary_checkout(self):
        with TemporaryDirectory() as tmp:
            cloud = Path(tmp) / "MyCloud"
            cloud.mkdir()
            for module in CLOUD.glob("*.py"):
                shutil.copyfile(module, cloud / module.name)
            (cloud / "web").mkdir()
            shutil.copyfile(CLOUD / "web/index.html", cloud / "web/index.html")
            shutil.copytree(SAMPLES, cloud / "samples")
            shutil.copytree(self.old, cloud / "ExampleNotes")
            for mode, count in (("demo", 58), ("trial", 5)):
                with self.subTest(mode=mode), subprocess.Popen(
                    [sys.executable, "-B", "-m", "MyCloud", "--" + mode, "--no-browser"],
                    cwd=cloud.parent, env={**os.environ, "PYTHONIOENCODING": "utf-8"},
                    stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding="utf-8",
                ) as child:
                    lines = Queue()
                    def listen():
                        for line in child.stdout:
                            lines.put(line)
                        lines.put(None)

                    reader = Thread(target=listen)
                    reader.start()
                    try:
                        line = lines.get(timeout=30)
                        self.assertRegex(line or "", r"^知识云图 http://127\.0\.0\.1:\d+/", line)
                        address = urlsplit(line.split()[1]).netloc
                        status, index = request(address, "/")
                        self.assertEqual(status, 200)
                        key = re.search(rb'<meta name="cloud-key" content="([^"]+)"', index)[1].decode()
                        status, data = request(address, "/api/state", key)
                        self.assertEqual(status, 200)
                        state = json.loads(data)
                        self.assertEqual((state["settings"]["mode"], len(state["nodes"])), (mode, count))
                        self.assertEqual(Path(state["workspace"]), cloud / (".cloud-" + mode) / "工作区")
                    finally:
                        child.terminate()
                        child.wait(timeout=10)
                        reader.join()


class ReviewAndDemoTests(unittest.TestCase):
    def test_isolated_libraries_cannot_overwrite_inputs(self):
        with TemporaryDirectory() as tmp:
            project = Path(tmp) / "MyCloud"
            for folder in (project / "samples", project / "web/vendor", project / "ExampleNotes",
                           project / "ExampleNotes/新学科"):
                dest = folder / "copy"
                with self.subTest(folder=folder), self.assertRaisesRegex(CloudError, "隔离目录"):
                    prepare_demo(package_dir=project, destination=dest)
                with self.subTest(folder=folder), self.assertRaisesRegex(CloudError, "隔离目录"):
                    prepare_trial(repo_root=project, destination=dest)
                self.assertFalse(folder.exists())

    def test_reopen_cached_spaced_image_and_disable_trial_scheduler(self):
        with TemporaryDirectory() as tmp:
            work = Path(tmp)
            src = "图 1.png"
            (work / src).write_bytes(b"\x89PNG\r\n\x1a\n" + b"fixture")
            (work / "正文.md").write_text(f"![]({src})", encoding="utf-8")
            service = KnowledgeService(work)
            service.db.sync_workspace()
            with service.db.transaction() as con:
                con.execute("UPDATE documents SET asset_refs='[]'")
                con.execute("DELETE FROM assets_manifest")
                con.execute("PRAGMA user_version=0")
                service.db.set_setting("mode", "trial")
                service.db.set_setting("interval", 1)
            with serving(work, None) as server:
                server.jobs.scheduler.join(timeout=2)
                self.assertFalse(server.jobs.scheduler.is_alive())
                self.assertEqual(api(server, "runs"), [])
                key = api(server, "state")["nodes"][0]["doc_id"]
                info = api(server, "read", doc_id=key)["assets"][src]
                self.assertEqual(request(server.address, info["url"]), (200, (work / src).read_bytes()))

    def test_invalid_fields_rollback_collisions_and_disk_conflict(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            old, work = root / "旧稿", root / "工作区"
            old.mkdir()
            for name in ("Alpha", "Beta"):
                (old / (name + ".md")).write_text(name, "utf-8")
            with serving(work, old) as server:
                m = server.migration
                m.snapshot()
                m.analyze(lambda *_: dict(summary="精读", outline="编排"), lambda _: None)
                a, b = api(server, "migration")["items"]
                def edit(item, decision="save_draft", **values):
                    return m.apply_decision(dict(item_id=item["id"], decision=decision, **values))
                for field, values in {
                    "title": ["", "  ", None, [], "a\n", "a\rb", "a\u2028b"],
                    "target_rel_path": [None, 1, "", "../x.md", ".cloud/x.md", "d/.h/x.md", "D:/x.md",
                                        "/x.md", "//host/x.md", "d/*x.md", "a|b.md", "a?.md", "CON.md", "x.txt"],
                    "topics": [42, None, {"a": "b"}, ["ok", 3]],
                }.items():
                    for value in values:
                        with self.subTest(field=field, value=value), self.assertRaises(CloudError) as caught:
                            edit(a, draft="不能漏存", **{field: value})
                        self.assertEqual(caught.exception.status, 400)
                self.assertEqual(m._item(a["id"]), a)
                edit(b, "later", target_rel_path="新目录/Beta.md")
                with self.assertRaises(CloudError) as caught:
                    edit(a, target_rel_path="新目录/bETA.md")
                self.assertEqual(caught.exception.status, 409)
                edit(b, "excluded")
                edit(a, target_rel_path="新目录/bETA.md", title=" 新标题 ", topics=[" A ", "A"], draft="审阅稿")
                self.assertEqual(m._item(a["id"])["topics"], ["A"])
                self.assertEqual(m._item(a["id"])["title"], "新标题")
                with self.assertRaises(CloudError) as caught:
                    edit(b, "pending")
                self.assertEqual(caught.exception.status, 409)
                occupied = work / "新目录/bETA.md"
                occupied.parent.mkdir()
                occupied.write_text("本人已有文件", encoding="utf-8")
                code, _ = request(server.address, "/api/action", server.token,
                                  dict(op="apply_decision", item_id=a["id"], decision="applied"))
                self.assertEqual(code, 409)
                self.assertEqual(occupied.read_text("utf-8"), "本人已有文件")

    def test_atomic_build_failure_and_readonly_traversal_boundary(self):
        with TemporaryDirectory() as tmp:
            repo = Path(tmp) / "repo"
            dest = Path(tmp) / "trial"
            # Only the four specified companion directories may be walked on the source side.
            original_walk = os.walk
            folders = {(NOTES / p).with_suffix(".assets") for p in PROFILE}
            walked = set()
            def walk(root, *args, **kwargs):
                walked.add(Path(root))
                if Path(root).is_relative_to(NOTES):
                    self.assertIn(Path(root), folders)
                return original_walk(root, *args, **kwargs)
            with patch("os.walk", side_effect=walk):
                prepare_trial(destination=dest)
            self.assertTrue(folders <= walked)
            with self.assertRaises((CloudError, OSError)):
                prepare_trial(repo_root=repo, destination=Path(tmp) / "failed")
            self.assertEqual(list(Path(tmp).iterdir()), [dest])
            real_copy = shutil.copyfile
            def corrupt(src, dst):
                real_copy(src, dst)
                Path(dst).write_bytes(b"damaged copy")
            with patch("MyCloud.demo.shutil.copyfile", side_effect=corrupt), self.assertRaises(CloudError):
                prepare_trial(destination=Path(tmp) / "failed")
            self.assertEqual(list(Path(tmp).iterdir()), [dest])

    def test_demo_offline_anchors_study_review_and_progress(self):
        with TemporaryDirectory() as tmp:
            dest = Path(tmp) / "体验"
            work, old = prepare_demo(destination=dest)
            seed = json.loads((SAMPLES / "demo-reading.json").read_text("utf-8"))
            with serving(work, old) as server:
                state = api(server, "state")
                self.assertEqual((state["settings"]["mode"], state["faults"], len(state["nodes"])), ("demo", [], 58))
                nodes = {n["title"]: n for n in state["nodes"]}
                gray, = [n for n in nodes.values() if n["gray"]]
                self.assertEqual(gray["title"], "信任锚")
                edge, = state["edges"]
                self.assertEqual((edge["a"], edge["b"], edge["mode"]),
                                 (nodes["HTTPS"]["id"], nodes["数字证书"]["id"], "gap"))
                findings = api(server, "audit")
                self.assertCountEqual([f["id"] for f in findings], seed["findings"])
                for f in findings:
                    detail = api(server, "audit", finding_id=f["id"])
                    original = seed["findings"][f["id"]]
                    self.assertEqual((detail["summary"], detail["advice"]), (original["summary"], original["advice"]))
                    self.assertTrue(set(detail["nodes"]) <= {n["id"] for n in state["nodes"]})
                    self.assertEqual([e["quote"] for e in detail["evidence"]], [e["quote"] for e in original["evidence"]])
                    for e in detail["evidence"]:
                        self.assertEqual(e["status"], "ok")
                        self.assertIn(e["quote"], e["context"])
                        read = api(server, "read", doc_id=e["doc_id"])
                        self.assertIn((f["id"], e["anchor_id"]), [(c["finding_id"], c["anchor_id"]) for c in read["comments"]])
                        _, doc = server.service.document(e["doc_id"])
                        self.assertEqual(doc.lf_text[e["raw_start"]:e["raw_end"]], e["quote"])
                study, = api(server, "study", target_id=nodes["HTTPS"]["id"])
                for k, v in seed["studies"]["@https"][0].items():
                    self.assertEqual(study["created_at" if k == "at" else k], v)
                self.assertEqual(study["sources"], [nodes["HTTPS"]["refs"][0]["anchor_id"]])
                m = api(server, "migration")
                self.assertEqual(m["outline"], seed["outline"])
                self.assertCountEqual([r["path"] for r in m["reads"]], seed["read"])
                for r in m["reads"]:
                    raw = api(server, "original", version=m["version"], path=r["path"])["text"]
                    self.assertEqual(raw[r["raw_start"]:r["raw_end"]], raw)
                    self.assertEqual(hashlib.sha256(raw.encode()).hexdigest(), r["content_sha256"])
                item, = m["items"]
                saved, = seed["items"].values()
                for k in ("draft", "topics", "sources", "title", "status", "reason"):
                    self.assertEqual(item[k], saved[k])
                server.migration.apply_decision(dict(item_id=item["id"], decision="later", reason="留到下次"))
                server.service.update_finding(findings[0]["id"], "kept", "已对照")
            self.assertEqual(prepare_demo(destination=dest), (work, old))
            with self.assertRaises(CloudError) as caught:
                prepare_trial(destination=dest)
            self.assertEqual(caught.exception.status, 409)
            with serving(work, old) as server:
                self.assertEqual(api(server, "migration")["items"][0]["reason"], "留到下次")
                self.assertEqual(api(server, "audit", finding_id=findings[0]["id"])["reason"], "已对照")
