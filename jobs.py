"""Serialized local AI jobs, verified audit evidence, and study history."""
from collections import Counter, defaultdict
import json
import re
import threading
import time

from .ai_client import AgyGeminiClient, extract_style_guide
from .db import dump
from .markdown_store import parse_markdown, semantic_chunks, writer_lock
from .migration import response_text
from .models import CloudError, now_ts, require, uid, unique


def locations(text, quote):
    """Occurrence is section-relative. Context and rank distinguish repeated sentences."""
    matches = list(re.finditer(re.escape(quote), text))
    ranks = Counter()
    for index, m in enumerate(matches, 1):
        a, b = m.span()
        left = max(text.rfind("\n", 0, a) + 1, a - 48)
        right = text.find("\n", b)
        context = text[left:min(b + 48, right if right >= 0 else len(text))]
        ranks[context] += 1
        yield dict(raw_start=a, raw_end=b, quote=quote, context=context, occurrence=index,
                   occurrence_count=len(matches), rank=ranks[context])


class JobManager:
    def __init__(self, service, migration=None, ask=None):
        self.service, self.db = service, service.db
        self.migration = migration or service.migration
        self.client = ask or AgyGeminiClient()
        self.stop = threading.Event()
        self.guard = threading.Lock()
        self.worker = None
        service.jobs = self
        try:
            with writer_lock(service.root, ".ai.lock"):
                self._recover()
        except CloudError as error:
            if error.status != 409:
                raise
        self.scheduler = threading.Thread(target=self._schedule, name="cloud-scheduler", daemon=True)
        self.scheduler.start()

    def _recover(self):
        with self.db.transaction() as con:
            con.execute("""UPDATE runs SET status='interrupted',payload=json_set(payload,'$.ended',?)
                           WHERE status='running'""", (now_ts(),))

    def _ask(self, instruction, material):
        require(not self.stop.is_set(), "任务已中断", 409)
        if isinstance(self.client, AgyGeminiClient):
            result = self.client.ask(instruction, material, self.stop)
        else:
            result = getattr(self.client, "ask", self.client)(instruction, material)
        require(not self.stop.is_set(), "任务已中断", 409)
        require(isinstance(result, dict), "模型响应需要 JSON 对象", 502)
        return result

    def _schedule(self):
        if self.db.get_setting("mode") == "trial":
            return
        while not self.stop.is_set():
            try:
                days = self.service.settings()["interval"]
                last = self.db.get_setting("last_audit_attempt", 0)
                if days and time.time() - last >= days * 86400:
                    self.start("audit", scheduled=True)
            except CloudError:
                pass
            self.stop.wait(1)

    def close(self):
        self.stop.set()
        self.scheduler.join()
        with self.guard:
            worker = self.worker
        if worker:
            worker.join()

    def start(self, kind, payload=None, *, scheduled=False):
        payload = payload or {}
        require(kind in ("audit", "study", "analyze", "draft"), "未知 AI 任务")
        with self.guard:
            require(not self.stop.is_set() and not (self.worker and self.worker.is_alive()), "AI 正在运行或关闭", 409)
            lock = writer_lock(self.service.root, ".ai.lock")
            lock.__enter__()
            try:
                self._recover()
                with self.db.transaction() as con:
                    if kind == "audit":
                        if scheduled:
                            days = self.service.settings()["interval"]
                            require(days and time.time() - self.db.get_setting("last_audit_attempt", 0) >= days * 86400,
                                    "巡查尚未到期", 409)
                        self.db.set_setting("last_audit_attempt", time.time())
                    run = uid("run")
                    con.execute("INSERT INTO runs VALUES (?,?,'running',?,?)",
                                (run, kind, now_ts(), dump(dict(progress="正在启动"))))
                self.worker = threading.Thread(target=self._run, args=(run, kind, payload, lock), name="cloud-ai", daemon=True)
                self.worker.start()
            except BaseException:
                lock.__exit__(None, None, None)
                raise
            return dict(id=run, kind=kind, status="running")

    def _run(self, run, kind, payload, lock):
        def progress(message):
            require(not self.stop.is_set(), "任务已中断", 409)
            with self.db.transaction() as con:
                con.execute("UPDATE runs SET payload=json_set(payload,'$.progress',?) WHERE run_id=?", (message, run))
        try:
            if kind == "audit":
                result = self.run_audit(progress, run_id=run)
            elif kind == "study":
                result = self.run_study(payload, progress)
            elif kind == "analyze":
                result = self.migration.analyze(self._ask, progress)
            else:
                result = self.migration.draft_item(payload["item_id"], self._ask, progress)
            status, info = "completed", dict(result=result)
        except Exception as error:
            status = "interrupted" if self.stop.is_set() else "failed"
            info = dict(error=str(error) if isinstance(error, CloudError) else "任务未完成，请检查输入与文件状态。")
        finally:
            try:
                with self.db.transaction() as con:
                    con.execute("UPDATE runs SET status=?,payload=? WHERE run_id=?", (status, dump(dict(info, ended=now_ts())), run))
            finally:
                lock.__exit__(None, None, None)

    def get_status(self):
        rows = self.db.rows("""SELECT run_id id,kind,status,created_at,json_extract(payload,'$.progress') progress
            FROM runs WHERE status='running' ORDER BY rowid DESC LIMIT 1""")
        return rows[0] if rows else None

    def list_runs(self, limit=50):
        return [dict(id=r["run_id"], kind=r["kind"], status=r["status"], created_at=r["created_at"], **json.loads(r["payload"]))
                for r in self.db.rows("SELECT * FROM runs ORDER BY rowid DESC LIMIT ?", (limit,))]

    def get_audit_list(self, status="all"):
        return [f for f in self.service.findings_summary() if status == "all" or f["status"] == status]

    def get_audit_detail(self, finding_id):
        f = self.service.one("SELECT * FROM findings WHERE finding_id=?", (finding_id,), "巡查提示不存在")
        rows = self.db.rows("""SELECT a.anchor_id,a.doc_id,a.section_key,a.raw_start,a.raw_end,
             CASE WHEN m.status='resolved' THEN m.status ELSE a.status END status,
             coalesce(nullif(m.quote,''),a.quote) quote,coalesce(m.context,'') context,
             coalesce(m.occurrence,1) occurrence,coalesce(m.occurrence_count,1) occurrence_count,coalesce(m.rank,1) rank
             FROM finding_evidence e JOIN anchors a USING(anchor_id)
             LEFT JOIN evidence_meta m ON m.finding_id=e.finding_id AND m.anchor_id=e.anchor_id
             WHERE e.finding_id=? ORDER BY e.rowid""", (finding_id,))
        for r in rows:
            r["ref"] = r["doc_id"] + ":" + r["section_key"]
        return dict(id=finding_id, summary=f["judgment"], nodes=json.loads(f["nodes_json"]), evidence=rows,
                    **{k:f[k] for k in ("cause", "kind", "status", "advice", "reason", "updated_at")})

    def _audit_chunks(self):
        docs, parts, catalogue, sections = {}, [], [], {}
        self.db.sync_workspace(force_hash=True)
        for row in self.db.rows("SELECT * FROM documents WHERE status='ok' ORDER BY rel_path"):
            key = row["doc_id"]
            doc = parse_markdown(row["rel_path"], row["last_good_raw"])
            docs[key] = (row["revision"], doc)
            catalogue.append(dict(doc_id=key, title=doc.title, headings=[s.title for s in doc.sections]))
            for s in doc.sections:
                sections[key + ":" + s.section_key] = s
            chunks = semantic_chunks(doc.lf_text, doc.sections, 18000, 22000)
            covered = {c["section_key"] for c in chunks}
            # An emptied section still needs an explicit model verdict to close an old comment.
            chunks.extend(dict(section_key=s.section_key, title=s.title, raw_start=s.raw_start,
                               raw_end=s.raw_end, text="") for s in doc.sections if s.section_key not in covered)
            for c in sorted(chunks, key=lambda c: c["raw_start"]):
                parts.append(dict(c, doc_id=key, ref=key + ":" + c["section_key"]))
        return docs, parts, catalogue, sections

    def run_audit(self, progress, *, run_id=None):
        docs, parts, catalogue, sections = self._audit_chunks()
        require(parts, "工作区没有可巡查的正文")
        prior = [self.get_audit_detail(f["id"]) for f in self.get_audit_list() if f["status"] != "closed"]
        decisions = [dict(id=f["id"], summary=f["summary"], reason=f["reason"]) for f in prior if f["status"] == "kept"]
        groups, reviewed, confirmed = {}, defaultdict(set), defaultdict(set)
        discarded = 0
        # Multiple short sections share one request. A single indivisible oversized block travels alone.
        batches, size = [], 0
        for p in parts:
            if not batches or (batches[-1] and size + len(p["text"]) > 22000):
                batches.append([])
                size = 0
            batches[-1].append(p)
            size += len(p["text"])
        for i, batch in enumerate(batches):
            progress(f"巡查第 {i + 1}/{len(batches)} 批")
            keys = {p["doc_id"] for p in batch}
            refs = {p["ref"] for p in batch}
            visible = []
            for f in prior:
                sites = [e for e in f["evidence"] if e["ref"] in refs or
                         (e["ref"] not in sections and e["doc_id"] in keys)]
                if sites:
                    visible.append(dict(f, evidence=sites))
                    for e in sites:
                        reviewed[f["id"], e["anchor_id"]].add(i)
            neighbors = unique(catalogue[j]["doc_id"] for index, entry in enumerate(catalogue)
                               if entry["doc_id"] in keys for j in (index - 1, index + 1) if 0 <= j < len(catalogue))
            near = [dict(doc_id=key, title=docs[key][1].title, summary=docs[key][1].lf_text[:1200])
                    for key in neighbors]
            result = self._ask('巡查本批 material，按具体原因归并，沿用 prior 的 cause，尊重 kept 理由。'
                '每处必须提供本批 ref 和逐字 quote，可指定小节内 occurrence（1 起）。'
                '逐项复核 prior，确认本块已解决才给出 resolved，包括 id、ref、quote。'
                '返回 {"findings":[{"cause":"","kind":"error","summary":"","advice":"","evidence":[{"ref":"","quote":""}]}],'
                '"resolved":[{"id":"","ref":"","quote":""}]}。', dict(material=batch, catalogue=catalogue,
                related_material=near, prior=visible, author_reasons=decisions, previous_groups=[k[0] for k in groups]))
            proposals = result.get("findings")
            require(isinstance(proposals, list), "巡查结果缺少发现列表", 502)
            for proposal in proposals:
                if not isinstance(proposal, dict):
                    discarded += 1
                    continue
                cause = proposal.get("cause") or proposal.get("key")
                kind, summary = proposal.get("kind", "error"), proposal.get("summary")
                if not isinstance(cause, str) or not cause.strip() or not isinstance(summary, str) or not summary.strip() or kind not in (
                        "error", "boundary", "merge", "connection", "explore"):
                    discarded += 1
                    continue
                sites = []
                for e in proposal.get("evidence", []):
                    if not isinstance(e, dict) or not isinstance(e.get("quote"), str) or not e["quote"].strip():
                        discarded += 1
                        continue
                    found = False
                    for p in batch:
                        if e.get("ref") != p["ref"] and (e.get("doc_id"), e.get("section_key")) != (p["doc_id"], p["section_key"]):
                            continue
                        sec = sections[p["ref"]]
                        text = docs[p["doc_id"]][1].lf_text[sec.raw_start:sec.raw_end]
                        for loc in locations(text, e["quote"]):
                            a, b = sec.raw_start + loc["raw_start"], sec.raw_start + loc["raw_end"]
                            if p["raw_start"] <= a < b <= p["raw_end"] and e.get("occurrence", loc["occurrence"]) == loc["occurrence"]:
                                sites.append(dict(loc, doc_id=p["doc_id"], section_key=p["section_key"], raw_start=a, raw_end=b))
                                found = True
                    if not found:
                        discarded += 1
                if sites:
                    group = groups.setdefault((cause, kind), dict(summary=summary, advice=proposal.get("advice", ""), sites={}))
                    for e in sites:
                        group["sites"][e["doc_id"], e["raw_start"], e["raw_end"]] = e
                elif not proposal.get("evidence"):
                    discarded += 1
            for verdict in result.get("resolved", []):
                if not isinstance(verdict, dict):
                    continue
                for f in visible:
                    if verdict.get("id") != f["id"]:
                        continue
                    for e in f["evidence"]:
                        if verdict.get("ref") == e["ref"] and verdict.get("quote") == e["quote"]:
                            confirmed[f["id"], e["anchor_id"]].add(i)
        progress("核对磁盘修订及逐字依据")
        with self.db.transaction() as con:
            self.db.sync_workspace(force_hash=True)
            valid = {r["doc_id"] for r in self.db.rows("SELECT doc_id,revision FROM documents WHERE status='ok'")
                     if r["doc_id"] in docs and r["revision"] == docs[r["doc_id"]][0]}
            families = defaultdict(list)
            current = [self.get_audit_detail(f["id"]) for f in self.get_audit_list()]
            for f in current:
                families[f["cause"] or f["id"], f["kind"]].append(f)
            touched = set()
            for (cause, kind), g in groups.items():
                sites = [s for s in g["sites"].values() if s["doc_id"] in valid]
                def same_site(old, new):
                    return all(old[k] == new[k] for k in ("doc_id", "quote", "context", "rank"))
                # The model may return a prior id or paraphrase its grouping key.
                # Only verified context and an unchanged judgment can join two such families.
                prior_match = next((f for f in current if f["kind"] == kind and (f["id"] == cause
                    or (f["summary"] == g["summary"] and any(same_site(old, new)
                        for old in f["evidence"] for new in sites)))), None)
                if prior_match:
                    cause = prior_match["cause"] or prior_match["id"]
                family = families[cause, kind]
                def kept(site):
                    return any(same_site(e, site) for f in family if f["status"] == "kept" for e in f["evidence"])
                sites = [s for s in sites if not kept(s)]
                if not sites:
                    continue
                old = next((f for f in family if f["status"] not in ("kept", "closed")), None)
                key = old["id"] if old else uid("finding")
                stamp = now_ts()
                con.execute("""INSERT INTO findings(finding_id,run_id,judgment,status,created_at,updated_at,cause,kind,advice)
                    VALUES (?,?,?,'new',?,?,?,?,?) ON CONFLICT(finding_id) DO UPDATE SET
                    judgment=excluded.judgment,updated_at=excluded.updated_at,advice=excluded.advice,run_id=excluded.run_id""",
                    (key, run_id, g["summary"], stamp, stamp, cause, kind, g["advice"]))
                for s in sites:
                    anchor = self.db.ensure_anchor(s["doc_id"], s["section_key"], raw_start=s["raw_start"],
                                raw_end=s["raw_end"], quote=s["quote"], revision=docs[s["doc_id"]][0])
                    con.execute("INSERT OR IGNORE INTO finding_evidence VALUES (?,?)", (key, anchor))
                    con.execute("INSERT OR REPLACE INTO evidence_meta VALUES (?,?,?,?,?,?,?,'ok')",
                                (key, anchor, s["quote"], s["context"], s["occurrence"], s["occurrence_count"], s["rank"]))
                    touched.add((key, anchor))
            changed_findings = {key for key, _ in touched}
            for f in current:
                if f["status"] in ("kept", "closed"):
                    continue
                resolved = []
                for e in f["evidence"]:
                    site = (f["id"], e["anchor_id"])
                    if site in touched or e["doc_id"] not in valid:
                        continue
                    # A repeated quote can relocate onto its surviving sibling after an edit.
                    duplicate = any((f["id"], other["anchor_id"]) in touched and other["anchor_id"] != e["anchor_id"]
                                    and other["doc_id"] == e["doc_id"] and other["raw_start"] == e["raw_start"]
                                    for other in f["evidence"])
                    if duplicate or (e["status"] != "ok" and reviewed[site] and reviewed[site] <= confirmed[site]):
                        resolved.append(site)
                count = con.execute("SELECT count(*) FROM finding_evidence WHERE finding_id=?", (f["id"],)).fetchone()[0]
                if resolved and len(resolved) == count:
                    con.execute("UPDATE findings SET status='closed',updated_at=? WHERE finding_id=?", (now_ts(), f["id"]))
                    con.executemany("UPDATE evidence_meta SET status='resolved' WHERE finding_id=? AND anchor_id=?", resolved)
                elif resolved:
                    con.executemany("DELETE FROM finding_evidence WHERE finding_id=? AND anchor_id=?", resolved)
                    con.execute("UPDATE findings SET updated_at=? WHERE finding_id=?", (now_ts(), f["id"]))
                    changed_findings.add(f["id"])
            for key in changed_findings:
                nodes = [r[0] for r in con.execute("""SELECT DISTINCT r.node_id FROM finding_evidence e
                    JOIN anchors x ON x.anchor_id=e.anchor_id JOIN anchors a ON a.doc_id=x.doc_id
                    AND (a.kind='doc' OR a.section_key=x.section_key) JOIN node_refs r ON r.anchor_id=a.anchor_id
                    JOIN nodes n USING(node_id) WHERE e.finding_id=? AND n.merged_into IS NULL AND a.status='ok'
                    UNION SELECT node_id FROM finding_node_links WHERE finding_id=?""", (key, key))]
                con.execute("UPDATE findings SET nodes_json=? WHERE finding_id=?", (dump(nodes), key))
        return dict(documents=len(docs), passages=len(parts), batches=len(batches), findings=len({k for k, _ in touched}),
                    discarded=discarded, changed=len(docs) - len(valid))

    def run_study(self, payload, progress):
        key = payload.get("target_id") or payload["id"]
        question = require(payload["question"].strip(), "请填写学习问题")
        state = self.service.get_state()
        nodes = {n["id"]:n for n in state["nodes"]}
        edges = {e["id"]:e for e in state["edges"]}
        target = require(nodes.get(key) or edges.get(key), "学习对象不存在", 404)
        focus = {key} if key in nodes else {target["a"], target["b"]}
        near = [e for e in edges.values() if focus.intersection((e["a"], e["b"]))]
        subjects = unique([*focus, *(n for e in near for n in (e["a"], e["b"]))])
        refs = [r["anchor_id"] for n in subjects for r in nodes[n]["refs"] if r["status"] == "ok"]
        refs += [r for e in near for r in [*e["notes"], e["evidence"]] if r]
        progress("阅读相邻笔记并整理学习讲解")
        notes = []
        for ref in unique(refs):
            try:
                parts = self.service.read_target(anchor_id=ref)["parts"]
                notes.append(dict(anchor_id=ref, parts=[{k: part[k] for k in
                    ("doc_id", "kind", "raw_start", "raw_end", "text")} for part in parts]))
            except CloudError as error:
                if error.status != 404:
                    raise
        answer = self._ask('结合相邻点线与原文回答学习问题，按个人风格凝练入库草稿。'
            '返回 {"recap":"","explanation":"","materials":[],"draft":"","frontier":[]}。',
            dict(question=question, target=target, nodes=[nodes[n] for n in subjects], edges=near, notes=notes,
                 history=self.get_study_history(key)[-3:], style=extract_style_guide()))
        response_text(answer, "explanation")
        with self.db.transaction() as con:
            node_id = key if key in nodes else None
            if not node_id and not con.execute("SELECT 1 FROM edges WHERE edge_id=?", (key,)).fetchone():
                node_id = self.service.one("SELECT node_id FROM merged_edges WHERE edge_id=?", (key,), "连线缺失")["node_id"]
            if node_id:
                while dest := self.service.one("SELECT merged_into FROM nodes WHERE node_id=?",
                                               (node_id,), "知识点缺失")["merged_into"]:
                    node_id = dest
                key = node_id
            study = uid("study")
            con.execute("INSERT INTO studies VALUES (?,?,?,?)",
                        (study, node_id, now_ts(), dump(dict(answer, question=question, target_id=key, sources=unique(refs)))))
        return dict(study_id=study, target_id=key)

    def get_study_history(self, target_id):
        return [dict(json.loads(r["payload"]), id=r["study_id"], created_at=r["created_at"])
                for r in self.db.rows("""SELECT * FROM studies WHERE node_id=? OR json_extract(payload,'$.target_id')=?
                                          ORDER BY created_at,rowid""", (target_id, target_id))]

