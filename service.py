"""Application operations shared by the local API and background workers."""
import base64
from collections import defaultdict
from dataclasses import asdict
import hmac
import json
import os
from pathlib import Path
import re
import secrets
import time
from urllib.parse import quote

from .db import Database, _asset_type, asset_path, dump, image_type
from .markdown_store import (atomic_write_bytes, parse_markdown, rewrite_transclusion_links,
                             safe_resolve, writer_lock)
from .models import CloudError, now_ts, require, sha256_bytes, sha256_text, uid, unique


def public_path(root, relative):
    path = safe_resolve(root, relative)
    require(all(not p.startswith(".") for p in path.relative_to(root).parts), "路径位于内部目录")
    return path


def available_path(root, relative, reserved=()):
    path = public_path(root, relative)
    taken = {p.casefold() for p in reserved}
    entries = {p.name.casefold() for p in path.parent.iterdir()} if path.parent.is_dir() else set()
    candidate = path
    number = 1
    while candidate.name.casefold() in entries or candidate.relative_to(root).as_posix().casefold() in taken:
        number += 1
        candidate = path.with_name(f"{path.stem} ({number}){path.suffix}")
    return candidate.relative_to(root).as_posix()


def encoded(data):
    return base64.urlsafe_b64encode(data).decode("ascii").rstrip("=")


def anchor_rows(db):
    return db.rows("""SELECT a.anchor_id,a.doc_id,a.section_key,a.kind,a.explicit_key,a.raw_start,a.raw_end,
               CASE WHEN d.status!='ok' THEN d.status ELSE a.status END status,d.rel_path,
               coalesce(s.title,d.title) title FROM anchors a JOIN documents d USING(doc_id)
               LEFT JOIN sections_idx s ON s.doc_id=a.doc_id AND s.section_key=a.section_key ORDER BY a.rowid""")


class KnowledgeService:
    def __init__(self, workspace_root):
        self.db = Database(Path(workspace_root))
        self.root = self.db.root
        self.asset_secret = secrets.token_bytes(32)
        self.jobs = self.migration = None

    def one(self, sql, params, message):
        rows = self.db.rows(sql, params)
        return require(rows, message, 404)[0]

    def sign_asset(self, scope: str, scope_key: str, rel_path: str, ttl: int = 3600) -> str:
        require(scope in ("workspace", "origin"), "未知图片范围")
        payload = encoded(dump(dict(scope=scope, scope_key=scope_key, rel_path=rel_path,
                                    exp=int(time.time()) + ttl)).encode())
        signature = hmac.digest(self.asset_secret, payload.encode(), "sha256")
        return payload + "." + encoded(signature)

    def _signed_path(self, token):
        payload, sep, signature = token.partition(".")
        require(sep and token.isascii() and len(token) <= 16384 and hmac.compare_digest(signature,
                encoded(hmac.digest(self.asset_secret, payload.encode(), "sha256"))), "无效图片签名", 403)
        data = json.loads(base64.urlsafe_b64decode(payload + "=" * (-len(payload) % 4)))
        require(data["exp"] > time.time(), "图片签名已过期", 403)
        key, rel = data["scope_key"], data["rel_path"]
        if data["scope"] == "origin":
            require(self.migration, "找不到原稿", 404)
            expected = self.migration.expected_hash(key, rel)
            path = public_path(self.migration.archive(key), rel)
        else:
            require(data["scope"] == "workspace" and self.db.rows("""SELECT 1 FROM assets_manifest
                    JOIN documents USING(doc_id) WHERE doc_id=? AND assets_manifest.rel_path=?
                    AND status IN ('ok','stale')""", (key, rel)), "图片未登记", 403)
            path = public_path(self.root, rel)
            expected = None
        return path, expected

    def resolve_signed_asset(self, token: str) -> tuple[Path, str]:
        path, expected = self._signed_path(token)
        if expected:
            require(path.is_file() and sha256_bytes(path.read_bytes()) == expected, "原稿图片校验失败", 409)
        return path, require(_asset_type(path), "图片格式无效", 415)

    def read_signed_asset(self, token):
        path, expected = self._signed_path(token)
        require(path.is_file(), "图片已移走", 404)
        with path.open("rb") as stream:
            safe_resolve(path.parent, path.name)
            require(os.path.samestat(os.fstat(stream.fileno()), path.stat()), "图片路径已变化", 409)
            data = stream.read()
        require(not expected or sha256_bytes(data) == expected, "原稿图片校验失败", 409)
        return data, require(image_type(path, data[:512]), "图片格式无效", 415)

    def assets(self, scope, key, root, doc, start=0, end=None):
        result = {}
        for ref in doc.assets:
            if ref.raw_start < start or (end is not None and ref.raw_start >= end) or ref.src in result:
                continue
            try:
                path = asset_path(root, doc.rel_path, ref.src)
                token = self.sign_asset(scope, key, path.relative_to(root).as_posix())
                _, media = self.resolve_signed_asset(token)
                result[ref.src] = dict(url="/api/asset?sig=" + token, status="ok", media_type=media)
            except (CloudError, OSError):
                result[ref.src] = dict(url=None, status="missing", media_type=None)
        return result

    def list_anchors(self) -> list[dict]:
        return anchor_rows(self.db)

    def get_state(self, sync: bool = True) -> dict:
        if sync:
            self.db.sync_workspace()
        with self.db.snapshot():
            return self._state()

    def _state(self):
        anchors = {a["anchor_id"]: a for a in self.list_anchors()}
        refs = defaultdict(list)
        for r in self.db.rows("SELECT * FROM node_refs ORDER BY rowid"):
            refs[r["node_id"]].append(anchors[r["anchor_id"]])
        counts = {r["doc_id"]: r["n"] for r in self.db.rows(
            "SELECT doc_id,count(*)-1 n FROM sections_idx GROUP BY doc_id")}
        nodes = []
        for r in self.db.rows("SELECT * FROM nodes WHERE merged_into IS NULL ORDER BY rowid"):
            items = refs[r["node_id"]]
            doc_id = next((a["doc_id"] for a in items if a["status"] == "ok"), None)
            nodes.append(dict(id=r["node_id"], title=r["title"], context=r["context"], gray=bool(r["gray"]),
                rusty=bool(r["rusty"]), refs=items, missing_refs=[a["anchor_id"] for a in items if a["status"] != "ok"],
                doc_id=doc_id, section_count=counts.get(doc_id, 0),
                **{k: json.loads(r[k]) for k in ("topics", "aliases", "alias_anchors", "old_questions")}))
        notes = defaultdict(list)
        for r in self.db.rows("SELECT * FROM edge_notes ORDER BY rowid"):
            notes[r["edge_id"]].append(r["anchor_id"])
        edges = [dict(id=r["edge_id"], a=r["source_id"], b=r["target_id"], question=r["question"],
                      mode=r["mode"], evidence=r["evidence_anchor_id"], notes=notes[r["edge_id"]],
                      rusty=bool(r["rusty"]), endpoints=json.loads(r["endpoints_json"]))
                 for r in self.db.rows("SELECT * FROM edges ORDER BY rowid")]
        structure = self.db.rows("""WITH owners AS (
             SELECT a.doc_id,a.section_key,a.kind,r.node_id FROM anchors a JOIN node_refs r USING(anchor_id)
             JOIN nodes n USING(node_id) JOIN documents d USING(doc_id)
             WHERE a.status='ok' AND n.merged_into IS NULL AND d.status='ok'
           ), targets AS (SELECT * FROM shared_targets GROUP BY kind,key HAVING count(*)=1)
           SELECT DISTINCT 'point' kind,d.node_id a,p.node_id b,d.doc_id source_doc_id,
             d.section_key source_section_key,p.doc_id citer_doc_id,p.section_key citer_section_key
             FROM owners d JOIN owners p USING(doc_id)
             WHERE d.kind='doc' AND p.kind='section' AND d.node_id!=p.node_id
           UNION SELECT 'shared',coalesce((SELECT o.node_id FROM owners o WHERE o.doc_id=t.doc_id
                AND o.section_key=t.section_key AND o.kind IN ('doc','section') LIMIT 1),
                (SELECT o.node_id FROM owners o WHERE o.doc_id=t.doc_id AND o.kind='doc' LIMIT 1),t.doc_id) a,
                coalesce(c.node_id,h.doc_id) b,t.doc_id,t.section_key,h.doc_id,h.section_key
             FROM targets t JOIN shared_refs_idx r
             ON r.source_kind=t.kind AND r.source_key=t.key JOIN sections_idx h ON h.section_uid=r.section_uid
             JOIN documents citer ON citer.doc_id=h.doc_id AND citer.status='ok'
             LEFT JOIN owners c ON c.doc_id=r.citer_doc_id AND (c.kind='doc' OR c.section_key=h.section_key)
             WHERE a!=b""")
        source = self.migration.source if self.migration else None
        return dict(workspace=str(self.root), source_name=source.name if source and source.is_dir() else "",
                    settings={**self.settings(), "mode": self.db.get_setting("mode", "")},
                    nodes=nodes, edges=edges, structure=structure,
                    findings_summary=self.findings_summary(), faults=self.db.rows(
                        "SELECT doc_id,rel_path,status,detail FROM documents WHERE status!='ok'"),
                    active_job=self.jobs.get_status() if self.jobs else None,
                    runs_recent=self.db.rows("""SELECT run_id id,kind,status,created_at,
                        json_extract(payload,'$.ended') ended FROM runs ORDER BY rowid DESC LIMIT 10"""),
                    migration_summary=self.migration.summary() if self.migration else None)

    def findings_summary(self):
        rows = self.db.rows("""SELECT f.finding_id id,kind,judgment summary,status,nodes_json,
            coalesce(nullif(updated_at,''),created_at) updated_at,count(e.anchor_id) evidence_count
            FROM findings f LEFT JOIN finding_evidence e USING(finding_id) GROUP BY f.finding_id
            ORDER BY updated_at DESC,f.rowid DESC""")
        for r in rows:
            r["nodes"] = json.loads(r.pop("nodes_json"))
            if r["status"] == "open":
                r["status"] = "new"
        return rows

    def search(self, query: str, topic: str = "", limit: int = 50, offset: int = 0) -> dict:
        return asdict(self.db.search(query, topic, limit, offset))

    def document(self, doc_id):
        r = self.one("SELECT * FROM documents WHERE doc_id=? AND status IN ('ok','stale')",
                     (doc_id,), "文档缺失或标识冲突")
        return r, parse_markdown(r["rel_path"], r["last_good_raw"])

    def _anchor(self, anchor_id):
        return self.one("""SELECT a.* FROM anchors a JOIN documents d USING(doc_id)
            WHERE anchor_id=? AND a.status='ok' AND d.status='ok'""", (anchor_id,), "锚点需要重新定位")

    def _targets(self):
        return {(r["kind"], r["key"]): r for r in self.db.rows("""SELECT t.*,d.rel_path FROM shared_targets t
            JOIN documents d USING(doc_id) GROUP BY t.kind,t.key HAVING count(*)=1""")}

    def read_target(self, anchor_id=None, doc_id=None, section_key=None):
        with self.db.snapshot():
            return self._read_target(anchor_id, doc_id, section_key)

    def _read_target(self, anchor_id, doc_id, section_key):
        section_requested = section_key is not None
        if anchor_id:
            a = self._anchor(anchor_id)
            doc_id = a["doc_id"]
            section_key = section_key or a["section_key"]
        else:
            a = None
        row, doc = self.document(doc_id)
        section = next((s for s in doc.sections if s.section_key == section_key), None)
        require(not section_key or section, "小节不存在", 404)
        target = section or doc.sections[0]
        if not anchor_id:
            matches = self.db.rows("""SELECT anchor_id FROM anchors WHERE doc_id=? AND section_key=?
                AND kind IN ('doc','section') AND status='ok' ORDER BY rowid LIMIT 1""", (doc_id, target.section_key))
            anchor_id = matches[0]["anchor_id"] if matches else None
        start, end = (section.raw_start, section.raw_end) if section and section.role != "doc" else (0, len(doc.lf_text))
        if a and a["kind"] == "quote" and not section_requested:
            start, end = a["raw_start"], a["raw_end"]
        owned = {r["section_key"]: r["node_id"] for r in self.db.rows("""SELECT section_key,node_id FROM anchors
            JOIN node_refs USING(anchor_id) JOIN nodes USING(node_id) WHERE doc_id=? AND status='ok'
            AND kind!='quote' AND merged_into IS NULL""", (doc_id,))}
        toc, parents = [], []
        for s in doc.sections:
            while len(parents) > 1 and parents[-1].level >= s.level:
                parents.pop()
            toc.append(dict(section_key=s.section_key, title=s.title, level=s.level, role=s.role,
                            parent_section_key=parents[-1].section_key if parents else None, heading_path=s.heading_path,
                            raw_start=s.raw_start, raw_end=s.raw_end, node_id=owned.get(s.section_key)))
            parents.append(s)
        parts, assets, comments = [], {}, {}
        targets = self._targets()
        def expand(key, parsed, lo, hi, role, stack, via, shared_section=None):
            local = self.assets("workspace", key, self.root, parsed, lo, hi)
            for src, info in local.items():
                assets.setdefault(src, info)
            for c in self.db.rows("""SELECT a.doc_id,a.anchor_id,a.raw_start,a.raw_end,a.quote,f.finding_id,
                    f.kind,f.judgment summary,f.status FROM finding_evidence e JOIN findings f USING(finding_id)
                    JOIN anchors a USING(anchor_id) WHERE a.doc_id=? AND a.status='ok' AND a.kind='quote'
                    AND f.status IN ('open','new','later','handled') AND a.raw_start>=? AND a.raw_end<=?""", (key, lo, hi)):
                c["line_start"] = parsed.lf_text.count("\n", 0, c["raw_start"])
                c["line_end"] = parsed.lf_text.count("\n", 0, max(c["raw_start"], c["raw_end"] - 1)) + 1
                comments[c["finding_id"], c["anchor_id"]] = c
            def part(x, y, kind, **extra):
                if x < y:
                    part_assets = {r.src: local[r.src] for r in parsed.assets if x <= r.raw_start < y}
                    if kind in ("example", "source"):
                        extra.update(title=shared_section.title, section_key=shared_section.section_key)
                    parts.append(dict(kind=kind, doc_id=key, rel_path=parsed.rel_path, raw_start=x, raw_end=y,
                        line_start=parsed.lf_text.count("\n", 0, x), line_end=parsed.lf_text.count("\n", 0, y - 1) + 1,
                        text=parsed.lf_text[x:y], assets=part_assets, via=via, **extra))
            pos = lo
            for ref in parsed.transclusions:
                if not lo <= ref.raw_start < hi or ref.raw_end > hi:
                    continue
                part(pos, ref.raw_start, role)
                match = targets.get((ref.kind, ref.key))
                identity = (ref.kind, ref.key)
                if not match or identity in stack:
                    part(ref.raw_start, ref.raw_end, "warning", warning="共享引用缺失、重复或循环", key=ref.key)
                else:
                    _, shared = self.document(match["doc_id"])
                    sec = next(s for s in shared.sections if s.section_key == match["section_key"])
                    expand(match["doc_id"], shared, sec.raw_start, len(shared.lf_text) if match["whole_doc"] else sec.raw_end,
                           ref.kind, stack | {identity}, [*via, dict(doc_id=key, raw_start=ref.raw_start,
                                                                   raw_end=ref.raw_end)], sec)
                pos = ref.raw_end
            part(pos, hi, role)
        expand(doc_id, doc, start, end, "text", set(), [])
        path = public_path(self.root, row["rel_path"])
        paths = self._link_paths(doc, targets)
        return dict(doc_id=doc_id, title=target.title, anchor_id=anchor_id, rel_path=row["rel_path"], revision=row["revision"], parts=parts,
                    assets=assets, toc=toc, comments=list(comments.values()),
                    needs_link_repair=rewrite_transclusion_links(doc.lf_text, path, paths) != doc.lf_text)

    def save_node(self, payload):
        p = payload
        with self.db.transaction() as con:
            key = p.get("id")
            old = self._node(key) if key else {}
            gray = bool(p.get("gray", old.get("gray", True)))
            refs = p.get("refs", p.get("anchor_ids"))
            current = self.db.rows("""SELECT r.anchor_id,a.status,d.status doc_status FROM node_refs r
                JOIN anchors a USING(anchor_id) JOIN documents d USING(doc_id) WHERE node_id=?""", (key,))
            valid = {r["anchor_id"] for r in current if r["status"] == r["doc_status"] == "ok"}
            if refs is not None:
                refs = unique(r["anchor_id"] if isinstance(r, dict) else r for r in refs)
                for ref in refs:
                    if ref not in {r["anchor_id"] for r in current}:
                        self._anchor(ref)
                        valid.add(ref)
                valid.intersection_update(refs)
            require(gray or valid, "非灰点需要关联有效正文")
            title = require(p.get("title", old.get("title", "")).strip(), "需要知识点标题")
            key = self.db.create_or_update_node(title if "title" in p or not old else None,
                node_id=key, gray=gray, anchor_ids=refs,
                **{k: p[k] for k in ("aliases", "topics", "context", "old_questions") if k in p})
            if "rusty" in p:
                con.execute("UPDATE nodes SET rusty=? WHERE node_id=?", (bool(p["rusty"]), key))
            return key

    def _node(self, key):
        return self.one("SELECT * FROM nodes WHERE node_id=? AND merged_into IS NULL", (key,), "知识点不存在")

    def promote_section(self, doc_id, section_key, title=None, topics=None):
        with self.db.transaction() as con:
            anchor = self.db.ensure_anchor(doc_id, section_key)
            old = con.execute("""SELECT n.node_id FROM node_refs r JOIN nodes n USING(node_id)
                WHERE anchor_id=? AND merged_into IS NULL""", (anchor,)).fetchone()
            if old:
                return old[0]
            sec = self.one("SELECT title,topics FROM sections_idx WHERE doc_id=? AND section_key=?",
                           (doc_id, section_key), "小节不存在")
            key = self.save_node(dict(title=title or sec["title"], topics=topics or json.loads(sec["topics"]),
                                      refs=[anchor], gray=False))
            con.execute("UPDATE nodes SET origin_anchor_id=? WHERE node_id=?", (anchor, key))
            return key

    def save_edge(self, payload):
        p = payload
        with self.db.transaction() as con:
            old = self.one("SELECT * FROM edges WHERE edge_id=?", (p["id"],), "连线不存在") if p.get("id") else {}
            a, b = p.get("a", old.get("source_id")), p.get("b", old.get("target_id"))
            require(a != b, "请选择两个不同的点")
            endpoints = {}
            for key in (a, b):
                n = self._node(key)
                endpoints[key] = dict(title=n["title"], topics=json.loads(n["topics"]), refs=[
                    r["anchor_id"] for r in self.db.rows("SELECT anchor_id FROM node_refs WHERE node_id=?", (key,))])
            mode = p.get("mode", old.get("mode", "guess"))
            require(mode in ("known", "guess", "gap"), "未知联系状态")
            evidence = p.get("evidence_anchor_id", p.get("evidence", old.get("evidence_anchor_id"))) or None
            if evidence:
                anchor = self._anchor(evidence)
            if mode == "known":
                require(evidence, "已知联系需要依据")
                _, doc = self.document(anchor["doc_id"])
                if anchor["kind"] == "quote":
                    body = anchor["quote"]
                else:
                    body = "\n".join(doc.lf_text[s.body_start:s.raw_end] for s in doc.sections
                                     if anchor["kind"] == "doc" or s.section_key == anchor["section_key"])
                require(re.sub(r"<!--[\s\S]*?-->", "", body).strip(), "依据没有正文")
            key = self.db.create_or_update_edge(a, b, edge_id=p.get("id"), question=p.get("question"), gray=mode != "known")
            con.execute("UPDATE edges SET mode=?,evidence_anchor_id=?,endpoints_json=?,rusty=? WHERE edge_id=?",
                        (mode, evidence, dump(endpoints), bool(p.get("rusty", old.get("rusty"))), key))
            if evidence:
                con.execute("INSERT OR IGNORE INTO edge_notes VALUES (?,?)", (key, evidence))
            return key

    def _write(self, row, doc, text):
        path = public_path(self.root, row["rel_path"])
        require(path.suffix.lower() == ".md" and row["status"] == "ok", "笔记不可写", 409)
        if text != doc.lf_text:
            data = text.replace("\n", "\r\n") if doc.has_crlf else text
            atomic_write_bytes(path, data.encode("utf-8-sig" if doc.has_bom else "utf-8"), row["last_good_raw"])
            self.db.sync_workspace(force_hash=True)

    def _pin(self, anchor_id):
        a = self._anchor(anchor_id)
        row, doc = self.document(a["doc_id"])
        sec = next(s for s in doc.sections if s.section_key == a["section_key"])
        key = sec.explicit_key
        if not key:
            key = self.db.ensure_anchor(a["doc_id"], sec.section_key)
            def section_marker(section):
                promoted = self.db.rows("""SELECT 1 FROM anchors a JOIN nodes n ON n.origin_anchor_id=a.anchor_id
                       WHERE a.doc_id=? AND a.section_key=? AND a.kind='section' AND n.merged_into IS NULL""",
                       (a["doc_id"], section.section_key))
                return "point" if promoted else "section"
            marker = "note" if sec.role == "doc" else section_marker(sec)
            pos = sec.raw_start
            body = doc.lf_text
            prefix = f"<!-- cloud:{marker} {key} -->\n"
            if marker == "note" and len(parse_markdown(row["rel_path"], (prefix + body).encode()).sections) < len(doc.sections):
                # A note header otherwise absorbs a lone H1 and retires its independent entrance.
                heading = next(s for s in doc.sections[1:] if s.level == 1)
                at = heading.raw_start
                body = body[:at] + f"<!-- cloud:{section_marker(heading)} {uid('ref')} -->\n" + body[at:]
            self._write(row, doc, body[:pos] + prefix + body[pos:])
        return dict(anchor_id=anchor_id, doc_id=a["doc_id"], key=key if sec.role == "doc" else "@" + key,
                    kind="example" if sec.role == "doc" and doc.kind == "example" else "source")

    def pin_anchor(self, anchor_id):
        with writer_lock(self.root):
            return self._pin(anchor_id)

    def _link(self, anchor_id, into_doc_id):
        anchor = self._anchor(anchor_id)
        require(anchor["doc_id"] != into_doc_id, "请选择另一篇笔记")
        _, source_doc = self.document(anchor["doc_id"])
        sec = next(s for s in source_doc.sections if s.section_key == anchor["section_key"])
        key = sec.explicit_key or self.db.ensure_anchor(anchor["doc_id"], sec.section_key)
        r = dict(doc_id=anchor["doc_id"], key=key if sec.role == "doc" else "@" + key,
                 kind="example" if sec.role == "doc" and source_doc.kind == "example" else "source")
        require((r["kind"], r["key"]) in self._targets(), "共享标识不能唯一定位", 409)
        dest, doc = self.document(into_doc_id)
        src = self.resolve_open_path(doc_id=r["doc_id"])
        path = public_path(self.root, dest["rel_path"])
        require(src != path, "请选择另一篇笔记")
        href = quote(Path(os.path.relpath(src, path.parent)).as_posix(), safe="/")
        return f'[查看共享正文]({href} "cloud:{r["kind"]} {r["key"]}")', r, dest, doc

    def reuse_anchor(self, anchor_id, into_doc_id):
        with writer_lock(self.root):
            link, r, dest, doc = self._link(anchor_id, into_doc_id)
            if not any(ref.kind == r["kind"] and ref.key == r["key"] for ref in doc.transclusions):
                self._write(dest, doc, doc.lf_text.rstrip() + "\n\n" + link + "\n")
            return into_doc_id

    def resolve_open_path(self, anchor_id=None, doc_id=None, repair=False):
        if anchor_id:
            doc_id = self._anchor(anchor_id)["doc_id"]
        row, doc = self.document(doc_id)
        path = public_path(self.root, row["rel_path"])
        require(path.is_file() and path.suffix.lower() == ".md", "需要工作区 Markdown 文件")
        if repair:
            paths = self._link_paths(doc, self._targets())
            with writer_lock(self.root):
                self._write(row, doc, rewrite_transclusion_links(doc.lf_text, path, paths))
        return path

    def _link_paths(self, doc, targets):
        keys = {(ref.kind, ref.key) for ref in doc.transclusions}
        return {k: public_path(self.root, targets[k]["rel_path"]) for k in keys if k in targets}

    def merge_nodes(self, from_id, into_id):
        require(from_id != into_id, "不能合并同一个点")
        with writer_lock(self.root), self.db.transaction() as con:
            old, dest = self._node(from_id), self._node(into_id)
            def refs(key):
                return [r[0] for r in con.execute("SELECT anchor_id FROM node_refs WHERE node_id=? ORDER BY rowid", (key,))]
            previous, keep = refs(from_id), refs(into_id)
            anchors = {a["anchor_id"]: a for a in anchor_rows(self.db) if a["status"] == "ok"}
            available = [anchors[key] for key in unique([dest["origin_anchor_id"], *keep]) if key in anchors]
            target = require(available, "目标点需要关联有效笔记")[0]["doc_id"]
            links = []
            for ref in previous:
                if self._anchor(ref)["doc_id"] != target:
                    links.append(self._link(ref, target)[0])
            row, doc = self.document(target)
            stamp = f"<!-- cloud:merged {from_id} -->"
            if stamp not in doc.lf_text:
                self._write(row, doc, "\n\n".join([doc.lf_text.rstrip(), stamp, *unique(links)]) + "\n")
            names = [old["title"], *json.loads(old["aliases"])]
            entrances = json.loads(old["alias_anchors"]) | json.loads(dest["alias_anchors"])
            if previous:
                for name in names:
                    entrances.setdefault(name, previous[0])
            questions = json.loads(dest["old_questions"]) + json.loads(old["old_questions"])
            studies = [from_id]
            for edge in con.execute("SELECT * FROM edges WHERE source_id=? OR target_id=?", (from_id, from_id)).fetchall():
                a, b = [into_id if edge[k] == from_id else edge[k] for k in ("source_id", "target_id")]
                key = edge["edge_id"]
                if a != b:
                    ep = json.loads(edge["endpoints_json"])
                    ep.pop(from_id, None)
                    ep[into_id] = dict(title=dest["title"], refs=unique(keep + previous), topics=json.loads(dest["topics"]))
                    con.execute("UPDATE edges SET source_id=?,target_id=?,endpoints_json=? WHERE edge_id=?", (a, b, dump(ep), key))
                    continue
                previous.extend(r[0] for r in con.execute("SELECT anchor_id FROM edge_notes WHERE edge_id=?", (key,)))
                if edge["question"]:
                    questions.append(edge["question"])
                    if edge["evidence_anchor_id"]:
                        entrances[edge["question"]] = edge["evidence_anchor_id"]
                studies.append(key)
                con.execute("INSERT INTO merged_edges VALUES (?,?)", (key, into_id))
                con.execute("DELETE FROM edge_notes WHERE edge_id=?", (key,))
                con.execute("DELETE FROM edges WHERE edge_id=?", (key,))
            self.db.create_or_update_node(node_id=into_id, aliases=unique(json.loads(dest["aliases"]) + names),
                 topics=unique(json.loads(dest["topics"]) + json.loads(old["topics"])), old_questions=unique(questions),
                 context="\n".join(unique(filter(None, (dest["context"], old["context"])))), gray=False,
                 anchor_ids=unique(keep + previous))
            con.execute("UPDATE nodes SET alias_anchors=? WHERE node_id=?", (dump(entrances), into_id))
            con.execute("UPDATE nodes SET merged_into=? WHERE node_id=?", (into_id, from_id))
            for key in studies:
                con.execute("""UPDATE studies SET node_id=?,payload=json_set(payload,'$.target_id',?)
                    WHERE node_id=? OR json_extract(payload,'$.target_id')=?""", (into_id, into_id, key, key))
            for f in self.findings_summary():
                if from_id in f["nodes"]:
                    owners = unique(into_id if n == from_id else n for n in f["nodes"])
                    con.execute("UPDATE findings SET nodes_json=? WHERE finding_id=?", (dump(owners), f["id"]))
            con.execute("""INSERT OR IGNORE INTO finding_node_links SELECT finding_id,? FROM finding_node_links
                           WHERE node_id=?""", (into_id, from_id))
            con.execute("DELETE FROM finding_node_links WHERE node_id=?", (from_id,))
            return into_id

    def capture_note(self, target_id, title, body, request_id, target_dir=""):
        require(request_id and body.strip() and title.strip(), "需要请求编号、标题和正文")
        name = re.sub(r'[<>:"/\\|?*\x00-\x1f]', "-", title.strip()).rstrip(". ")
        require(name and "\n" not in title and "\r" not in title, "标题无效")
        data = (f"<!-- cloud:note n-{sha256_text(request_id)[:32]} -->\n# {title.strip()}\n\n"
                + body.strip() + "\n").encode()
        digest = sha256_bytes(data)
        with writer_lock(self.root):
            with self.db.transaction() as con:
                old = con.execute("SELECT * FROM captures WHERE request_id=?", (request_id,)).fetchone()
                if old:
                    require((old["target_id"], old["body_sha256"]) == (target_id, digest), "请求编号已用于其他内容", 409)
                    if old["result"]:
                        return json.loads(old["result"])
                    rel = old["rel_path"]
                else:
                    reserved = [r[0] for r in con.execute("SELECT rel_path FROM captures WHERE result IS NULL")]
                    rel = available_path(self.root, f"{target_dir or '整理笔记'}/{name}.md", reserved)
                    con.execute("INSERT INTO captures VALUES (?,?,?,?,NULL)", (request_id, target_id, rel, digest))
                edge = con.execute("SELECT * FROM edges WHERE edge_id=?", (target_id,)).fetchone()
                if not edge:
                    self._node(target_id)
            path = public_path(self.root, rel)
            path.parent.mkdir(parents=True, exist_ok=True)
            if not old or not path.exists():
                atomic_write_bytes(path, data, create_only=True)
            require(sha256_bytes(path.read_bytes()) == digest, "目标内容已变化", 409)
            with self.db.transaction() as con:
                self.db.sync_workspace(force_hash=True)
                doc_id = self.one("""SELECT doc_id FROM documents WHERE rel_path=? AND status='ok'
                                     AND content_sha256=?""", (rel, digest), "新笔记未能按预期内容索引")["doc_id"]
                anchor = self.db.ensure_anchor(doc_id)
                if edge:
                    con.execute("INSERT OR IGNORE INTO edge_notes VALUES (?,?)", (target_id, anchor))
                    con.execute("UPDATE edges SET evidence_anchor_id=coalesce(evidence_anchor_id,?) WHERE edge_id=?", (anchor, target_id))
                else:
                    con.execute("INSERT OR IGNORE INTO node_refs VALUES (?,?)", (target_id, anchor))
                    con.execute("UPDATE nodes SET gray=0 WHERE node_id=?", (target_id,))
                    con.execute("UPDATE nodes SET merged_into=? WHERE origin_anchor_id=? AND node_id!=?", (target_id, anchor, target_id))
                result = dict(target_id=target_id, doc_id=doc_id, anchor_id=anchor, rel_path=rel)
                con.execute("UPDATE captures SET result=? WHERE request_id=?", (dump(result), request_id))
                return result

    def update_finding(self, finding_id, status, reason=""):
        require(status in ("new", "later", "hidden", "kept", "handled", "closed"), "未知巡查状态")
        with self.db.transaction() as con:
            require(con.execute("UPDATE findings SET status=?,reason=?,updated_at=? WHERE finding_id=?",
                                (status, reason, now_ts(), finding_id)).rowcount, "巡查提示不存在", 404)
        return finding_id

    def finding_to_gray_node(self, finding_id, title, context="", topics=None, mark_handled=True):
        with self.db.transaction() as con:
            f = self.one("SELECT * FROM findings WHERE finding_id=?", (finding_id,), "巡查提示不存在")
            node = self.save_node(dict(title=title, context=context or f["judgment"], topics=topics or [], gray=True))
            con.execute("INSERT INTO finding_node_links VALUES (?,?)", (finding_id, node))
            con.execute("UPDATE findings SET nodes_json=?,status=?,updated_at=? WHERE finding_id=?",
                        (dump(unique([*json.loads(f["nodes_json"]), node])), "handled" if mark_handled else f["status"],
                         now_ts(), finding_id))
            return dict(node_id=node, finding_id=finding_id)

    def settings(self):
        return dict(interval=self.db.get_setting("interval", 0), taxonomy=self.db.get_setting("taxonomy", "personal"))

    def update_settings(self, interval=None, taxonomy=None):
        if interval is not None:
            require(type(interval) is int and interval >= 0, "巡查周期需要非负整数天数")
        if taxonomy is not None:
            require(isinstance(taxonomy, str) and taxonomy.strip(), "分类不能为空")
        with self.db.transaction():
            for key, value in (("interval", interval), ("taxonomy", taxonomy)):
                if value is not None:
                    self.db.set_setting(key, value)
        return self.settings()

    def rebuild_indexes(self):
        return self.db.rebuild_derived_indexes()

