"""Immutable source baselines, resumable semantic reads and journaled note publication."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import tempfile
from urllib.parse import quote

from .ai_client import extract_style_guide
from .db import _asset_type, asset_path, dump
from .markdown_store import atomic_write_bytes, is_redirect, parse_markdown, safe_resolve, semantic_chunks, writer_lock
from .models import CloudError, now_ts, parse_pipe_strings, require, sha256_bytes, sha256_text, uid, unique
from .service import available_path, public_path

CHUNK_VERSION = 1


def digest_file(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def response_text(result, field):
    value = result.get(field) if isinstance(result, dict) else None
    return require(isinstance(value, str) and value.strip() and value, f"模型回复缺少 {field}", 502)


def rewrite_assets(doc, mapping):
    text = doc.lf_text
    for ref in reversed(doc.assets):
        if ref.src in mapping:
            text = text[:ref.path_start] + quote(mapping[ref.src], safe="/") + text[ref.path_end:]
    return text


def pack_chunks(chunks, target_chars=20000, max_chars=24000):
    """Pack adjacent short section chunks into budget-sized contiguous windows."""
    packed = []
    for c in chunks:
        if (
            packed
            and packed[-1]["raw_end"] == c["raw_start"]
            and not packed[-1].get("oversized")
            and not c.get("oversized")
            and len(packed[-1]["text"]) < target_chars
            and len(packed[-1]["text"]) + len(c["text"]) <= max_chars
        ):
            cur = packed[-1]
            cur["raw_end"] = c["raw_end"]
            cur["line_end"] = c["line_end"]
            cur["text"] += c["text"]
            cur["section_keys"].append(c["section_key"])
        else:
            packed.append(dict(c, section_keys=[c["section_key"]]))
    return packed


class MigrationService:
    def __init__(self, service, source=None):
        self.service = service
        self.db, self.root = service.db, service.root
        self.source = Path(source).absolute() if source is not None else None
        service.migration = self

    def active(self):
        return require(self.db.get_setting("migration_version"), "请先留存原稿", 404)

    def archive(self, version):
        require(isinstance(version, str) and len(version) == 64 and all(c in "0123456789abcdef" for c in version),
                "原稿版本无效")
        return safe_resolve(self.root, ".cloud/origins/" + version)

    def _baseline(self, version):
        row = self.service.one("SELECT payload FROM migrations WHERE migration_id=?", (version,), "原稿版本不存在")
        return json.loads(row["payload"])

    def verified_path(self, version, rel):
        root = self.archive(version)
        expected = self.expected_hash(version, rel)
        path = public_path(root, rel)
        require(expected and path.is_file() and digest_file(path) == expected, "原稿快照校验失败", 409)
        return path

    def expected_hash(self, version, rel):
        return require(self._baseline(version)["hashes"].get(rel), "文件不属于原稿快照", 404)

    def snapshot(self):
        src = self.source
        require(src and src.is_dir(), "旧稿目录不存在")
        safe_resolve(src, ".")
        require(not (src.resolve().is_relative_to(self.root.resolve()) or self.root.resolve().is_relative_to(src.resolve())),
                "工作区和旧稿目录必须相互独立")
        archive = safe_resolve(self.root, ".cloud/origins")
        archive.mkdir(exist_ok=True)
        def fail(error):
            raise error
        hashes = {}
        with writer_lock(self.root), tempfile.TemporaryDirectory(dir=archive) as scratch:
            tree = Path(scratch) / "files"
            tree.mkdir()
            for directory, dirs, files in os.walk(src, onerror=fail):
                folder = Path(directory)
                def visible(name):
                    path = folder / name
                    return not (name.startswith(".") or name == "__pycache__" or is_redirect(path)
                                or getattr(path.stat(), "st_file_attributes", 0) & 2)
                dirs[:] = sorted(d for d in dirs if visible(d))
                for name in sorted(files):
                    if not visible(name) or not (folder / name).is_file():
                        continue
                    rel = (folder / name).relative_to(src).as_posix()
                    dest = safe_resolve(tree, rel)
                    dest.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(safe_resolve(src, rel), dest)
                    hashes[rel] = digest_file(dest)
            notes = sorted(p for p in hashes if p.lower().endswith(".md"))
            require(notes, "旧稿目录没有 Markdown")
            version = sha256_text(dump(sorted(hashes.items())))
            dest = self.archive(version)
            if dest.exists():
                for p, h in hashes.items():
                    require(digest_file(safe_resolve(dest, p)) == h, "已有快照内容已变化", 409)
            else:
                tree.rename(dest)
            prior = self.db.get_setting("migration_version")
            with self.db.transaction() as con:
                exists = con.execute("SELECT 1 FROM migrations WHERE migration_id=?", (version,)).fetchone()
                if not exists:
                    con.execute("INSERT INTO migrations VALUES (?,'snapshot',?,?)", (version, now_ts(),
                                dump(dict(hashes=hashes, notes=notes, outline=""))))
                    if prior:
                        self._carry(con, prior, version, hashes)
                self.db.set_setting("migration_version", version)
        return version

    def _carry(self, con, prior, version, hashes):
        previous = self._baseline(prior)["hashes"]
        same = {p for p in hashes if hashes[p] == previous.get(p)}
        changed = (hashes.keys() | previous.keys()) - same
        for r in con.execute("SELECT * FROM migration_reads WHERE migration_id=?", (prior,)).fetchall():
            if r["rel_path"] in same:
                con.execute("INSERT INTO migration_reads VALUES (?,?,?,?,?)",
                            (uid("read"), version, r["rel_path"], r["content_sha256"], r["payload"]))
        for r in con.execute("SELECT * FROM migration_items WHERE migration_id=?", (prior,)).fetchall():
            p = json.loads(r["payload"])
            assets = [a["source"] for a in p["asset_map_json"] if a.get("source")]
            folders = tuple(Path(s).with_suffix(".assets").as_posix() + "/" for s in p["sources"])
            if (set(p["sources"]) <= same and all(previous.get(a) == hashes.get(a) for a in assets)
                    and not any(path.startswith(folders) for path in changed)
                    and not p.get("pending_commit_json")):
                con.execute("INSERT INTO migration_items VALUES (?,?,?,?,?)",
                            (uid("item"), version, r["rel_path"], r["status"], r["payload"]))

    def summary(self):
        version = self.db.get_setting("migration_version")
        if not version:
            return None
        r = self.service.one("""SELECT status,json_array_length(payload,'$.notes') notes,
            (SELECT count(*) FROM migration_items WHERE migration_id=?) items FROM migrations WHERE migration_id=?""",
            (version, version), "原稿版本不存在")
        return dict(version=version, **r)

    def _item(self, item_id, version=None):
        r = self.service.one("SELECT * FROM migration_items WHERE item_id=? AND migration_id=?",
                             (item_id, version or self.active()), "迁移项不存在")
        return dict(json.loads(r["payload"]), id=r["item_id"], status=r["status"], version=r["migration_id"])

    def _save(self, con, item):
        fields = {k:v for k, v in item.items() if k not in ("id", "status", "version")}
        con.execute("UPDATE migration_items SET payload=?,status=? WHERE item_id=?",
                    (dump(fields), item["status"], item["id"]))

    def get_migration_detail(self):
        version = self.db.get_setting("migration_version")
        if not version:
            return dict(version=None, notes=[], outline="", items=[], reads=[])
        base = self._baseline(version)
        items = [self._item(r["item_id"], version) for r in self.db.rows(
            "SELECT item_id FROM migration_items WHERE migration_id=? ORDER BY rowid", (version,))]
        return dict(version=version, notes=base["notes"], outline=base["outline"], items=items, reads=self._reads(version))

    def _reads(self, version):
        return [dict(json.loads(r["payload"]), path=r["rel_path"], content_sha256=r["content_sha256"])
                for r in self.db.rows("SELECT * FROM migration_reads WHERE migration_id=? ORDER BY rel_path,rowid", (version,))]

    def _doc(self, version, path):
        require(path.lower().endswith(".md"), "原稿需要 Markdown")
        data = self.verified_path(version, path).read_bytes()
        require(sha256_bytes(data) == self._baseline(version)["hashes"][path], "原稿快照校验失败", 409)
        return parse_markdown(path, data)

    def get_original(self, version, path):
        doc = self._doc(version, path)
        return dict(version=version, rel_path=path, text=doc.lf_text, assets=self.service.assets(
            "origin", version, self.archive(version), doc))

    def _asset_map(self, version, sources, target):
        taken = {}
        result = []
        root = self.archive(version)
        hashes = self._baseline(version)["hashes"]
        for source in sources:
            doc = self._doc(version, source)
            referenced = set()
            for src in unique(a.src for a in doc.assets):
                rel = None
                try:
                    path = asset_path(root, source, src)
                    rel = path.relative_to(root).as_posix()
                    self.verified_path(version, rel)
                    require(_asset_type(path), "原稿图片格式无效")
                    digest = digest_file(path)
                except CloudError as error:
                    if error.status == 409:
                        raise  # An altered baseline must never become a new plan.
                    result.append(dict(document=source, raw_src=src, source=rel, dest=None,
                                       status="missing", reason=str(error)))
                    continue
                referenced.add(rel)
                result.append(dict(document=source, raw_src=src, source=rel, sha256=digest, status="ok",
                                   dest=path.name))
            # Keep the note's companion files too, including editable figures not embedded in Markdown.
            prefix = Path(source).with_suffix(".assets").as_posix() + "/"
            for rel in hashes:
                if rel.startswith(prefix) and rel not in referenced:
                    result.append(dict(document=source, raw_src=None, source=rel, sha256=hashes[rel],
                                       status="companion", dest=rel.removeprefix(prefix)))
        for asset in result:
            if not asset["dest"]:
                continue
            path = Path(asset["dest"])
            name = path.as_posix()
            n = 1
            while name.casefold() in taken and taken[name.casefold()][1] != asset["sha256"]:
                n += 1
                name = path.with_name(f"{path.stem} ({n}){path.suffix}").as_posix()
            name, _ = taken.setdefault(name.casefold(), (name, asset["sha256"]))
            asset["dest"] = Path(target).stem + ".assets/" + name
        return result

    def analyze(self, ask, progress):
        version = self.active()
        base = self._baseline(version)
        if base["outline"]:
            return self.summary()
        reads = {(r["path"], r["raw_start"], r["raw_end"], r["chunk_version"], r["content_sha256"])
                 for r in self._reads(version)}
        for path in base["notes"]:
            doc = self._doc(version, path)
            chunks = pack_chunks(semantic_chunks(doc.lf_text, doc.sections, 20000, 24000), 20000, 24000) or [
                dict(raw_start=0, raw_end=0, section_key=doc.sections[0].section_key, text="")]
            for i, chunk in enumerate(chunks):
                a, b = chunk["raw_start"], chunk["raw_end"]
                digest = sha256_text(chunk["text"])
                if (path, a, b, CHUNK_VERSION, digest) in reads:
                    continue
                progress(f"精读 {path} · {i + 1}/{len(chunks)}")
                result = ask('精读本块的知识、条件和例子，返回 {"summary":"摘要","topics":["主题"]}。',
                             dict(path=path, part=i + 1, **chunk))
                entry = dict(raw_start=a, raw_end=b, chunk_version=CHUNK_VERSION, summary=response_text(result, "summary"),
                             topics=parse_pipe_strings(result.get("topics")))
                with self.db.transaction() as con:
                    require(self.active() == version, "基线已变化", 409)
                    key = sha256_text(dump([version, path, a, b, CHUNK_VERSION, digest]))
                    con.execute("INSERT OR IGNORE INTO migration_reads VALUES (?,?,?,?,?)", (key, version, path, digest, dump(entry)))
        progress("汇总全库精读结果")
        summaries = self._reads(version)
        plan = ask('依据全部原稿编排，返回 {"outline":"总纲","groups":[{"title":"","sources":["原稿相对路径"]}]}。',
                   dict(notes=base["notes"], reads=summaries, taxonomy=self.service.settings()["taxonomy"]))
        base["outline"] = response_text(plan, "outline")
        with self.db.transaction() as con:
            require(self.active() == version, "基线已变化", 409)
            covered, reserved = set(), []
            for r in con.execute("SELECT payload FROM migration_items WHERE migration_id=?", (version,)):
                existing = json.loads(r[0])
                covered.update(existing["sources"])
                reserved.append(existing["target_rel_path"])
            groups = plan.get("groups", [])
            require(isinstance(groups, list), "全库编排格式错误", 502)
            for group in [*groups, *(dict(sources=[p]) for p in base["notes"])]:
                if not isinstance(group, dict):
                    continue
                sources = unique(p for p in group.get("sources", []) if p in base["notes"] and p not in covered)
                if not sources:
                    continue
                target = available_path(self.root, Path(sources[0]).with_suffix(".md").as_posix(), reserved)
                item = dict(sources=sources, title=group.get("title") or Path(target).stem,
                            target_rel_path=target, draft="", edited=False, reason="",
                            topics=unique(t for r in summaries if r["path"] in sources for t in r["topics"]),
                            asset_map_json=self._asset_map(version, sources, target))
                con.execute("INSERT INTO migration_items VALUES (?,?,?,'pending',?)",
                            (uid("item"), version, sources[0], dump(item)))
                covered.update(sources)
                reserved.append(target)
            con.execute("UPDATE migrations SET payload=?,status='review' WHERE migration_id=?", (dump(base), version))
        return self.summary()

    def _sources(self, version, item):
        result = []
        for path in item["sources"]:
            doc = self._doc(version, path)
            mapping = {a["raw_src"]:a["dest"] for a in item["asset_map_json"] if a["document"] == path and a["dest"]}
            result.append(dict(source=path, text=rewrite_assets(doc, mapping)))
        return result

    def get_original_draft(self, version, item_id):
        sources = self._sources(version, self._item(item_id, version))
        return dict(version=version, item_id=item_id, body="\n\n".join(p["text"].rstrip() for p in sources), sources=sources)

    def draft_item(self, item_id, ask, progress):
        version = self.active()
        item = self._item(item_id, version)
        require(item["status"] != "applied" and not item.get("pending_commit_json"), "迁移项已经进入落盘阶段", 409)
        sources = self._sources(version, item)
        plan = item["title"], item["target_rel_path"]
        batches = [sources]
        if sum(len(s["text"]) for s in sources) > 24000:
            batches = []
            for s in sources:
                doc = parse_markdown(s["source"], s["text"].encode())
                for c in pack_chunks(semantic_chunks(doc.lf_text, doc.sections, 20000, 24000), 20000, 24000):
                    batches.append([dict(source=s["source"], **c)])
        style, outline = extract_style_guide(), self._baseline(version)["outline"]
        sections = []
        for i, batch in enumerate(batches):
            key = sha256_text(dump([style["sha256"], outline, item["title"], batch]))
            cached = item.get("draft_sections", {}).get(key)
            if cached is None:
                progress(f"分节起草 {i + 1}/{len(batches)}")
                result = ask('依据完整个人风格与编排起草本节，保留条件、算例和图片地址。返回 {"body":"Markdown 正文"}。',
                             dict(style=style, outline=outline, title=item["title"], sources=batch, part=i + 1, total=len(batches)))
                cached = response_text(result, "body")
                with self.db.transaction() as con:
                    item = self._item(item_id)
                    require(item["status"] != "applied" and not item.get("pending_commit_json"), "迁移项已进入落盘阶段", 409)
                    require((item["title"], item["target_rel_path"]) == plan, "起草期间迁移规划已变更", 409)
                    item.setdefault("draft_sections", {})[key] = cached
                    self._save(con, item)
            sections.append(cached)
        with self.db.transaction() as con:
            item = self._item(item_id)
            require(item["status"] != "applied" and not item.get("pending_commit_json"), "迁移项已进入落盘阶段", 409)
            require((item["title"], item["target_rel_path"]) == plan, "起草期间迁移规划已变更", 409)
            item["ai_draft" if item["edited"] else "draft"] = "\n\n".join(sections)
            self._save(con, item)
        return dict(item_id=item_id, sections=len(sections), edited_preserved=item["edited"])

    def _manifest(self, version, item, draft):
        for source in item["sources"]:
            self.verified_path(version, source)
        target = item["target_rel_path"]
        relative = Path(target).parent
        entries, names = {}, {}
        for a in item["asset_map_json"]:
            if not a["dest"]:
                names.setdefault(a["raw_src"], set()).add(None)
                continue
            src = self.verified_path(version, a["source"])
            require((a["status"] == "companion" or _asset_type(src)) and digest_file(src) == a["sha256"],
                    "原资产已变化", 409)
            rel = (relative / a["dest"]).as_posix()
            entries[rel] = dict(source=a["source"], rel_path=rel, sha256=a["sha256"])
            if a["raw_src"] is None and not _asset_type(src):
                continue
            names.setdefault(a["raw_src"], set()).add(a["dest"])
            names.setdefault(quote(a["dest"], safe="/"), set()).add(a["dest"])
            names.setdefault(a["dest"], set()).add(a["dest"])
        doc = parse_markdown(target, draft.encode())
        mapping = {}
        for ref in doc.assets:
            choices = names.get(ref.src, set())
            require(len(choices) == 1 and None not in choices, "图片出处缺失或不唯一，请使用原稿对照中的图片地址")
            mapping[ref.src] = next(iter(choices))
        body = rewrite_assets(doc, mapping)
        return dict(target_rel_path=target, body=body, sha256=sha256_text(body), assets=list(entries.values()))

    def _review_fields(self, item, payload):
        title = payload.get("title", item["title"])
        require(isinstance(title, str) and title.strip() and title.splitlines() == [title],
                "标题必须是非空单行文字")
        topics = payload.get("topics", item["topics"])
        require(isinstance(topics, str) or isinstance(topics, list) and all(isinstance(t, str) for t in topics),
                "分类需要文字或文字列表")
        target = payload.get("target_rel_path", item["target_rel_path"])
        require(isinstance(target, str) and target.endswith(".md"), "目标需要 .md 相对路径")
        target = public_path(self.root, target).relative_to(self.root).as_posix()
        return dict(title=title.strip(), topics=parse_pipe_strings(topics), target_rel_path=target)

    def _review(self, con, item, payload, action):
        fields = self._review_fields(item, payload)
        target = fields["target_rel_path"]
        status = item["status"] if action == "save_draft" else action
        if status != "excluded":
            reserved = con.execute("""SELECT json_extract(payload,'$.target_rel_path') FROM migration_items
                WHERE migration_id=? AND item_id!=? AND status!='excluded'""", (item["version"], item["id"]))
            require(all(path.casefold() != target.casefold() for (path,) in reserved),
                    "该版本已有迁移项使用相同目标路径", 409)
        if "draft" in payload:
            require(isinstance(payload["draft"], str), "审阅稿需要文字")
            item.update(draft=payload["draft"], edited=True)
        if target != item["target_rel_path"]:
            replacements = {}
            for asset in item["asset_map_json"]:
                old = asset["dest"]
                if old:
                    new = Path(target).stem + ".assets/" + old.split("/", 1)[1]
                    if new != old:
                        replacements[old] = replacements[quote(old, safe="/")] = new
                    asset["dest"] = new
            for field in ("draft", "ai_draft"):
                if replacements and item.get(field):
                    item[field] = rewrite_assets(parse_markdown(target, item[field].encode()), replacements)
        item.update(fields, reason=payload.get("reason", item["reason"]))

    def apply_decision(self, payload):
        version = self.active()
        require(payload.get("version", version) == version, "原稿基线已变化", 409)
        key = payload.get("item_id") or payload["id"]
        action = payload.get("decision") or payload.get("status") or payload.get("action")
        require(action in ("save_draft", "pending", "later", "excluded", "applied"), "未知迁移决定")
        with self.db.transaction() as con:
            require(self.active() == version, "原稿基线已变化", 409)
            item = self._item(key, version)
            if item["status"] == "applied" or item.get("pending_commit_json"):
                require(action == "applied", "已确认的迁移项不能撤回", 409)
                if payload.keys() & {"title", "topics", "target_rel_path"}:
                    fields = self._review_fields(item, payload)
                    require(all(item[k] == v for k, v in fields.items()), "已确认的迁移规划不能更改", 409)
                if item["status"] == "applied":
                    return dict(item_id=key, status="applied", rel_path=item["target_rel_path"])
            else:
                self._review(con, item, payload, action)
                if action == "applied":
                    draft = require(item["draft"].strip() and item["draft"], "请先审阅正文")
                    item["pending_commit_json"] = self._manifest(version, item, draft)
                elif action != "save_draft":
                    item["status"] = action
                self._save(con, item)
        if action == "applied":
            self._finish(version, key)
        return dict(item_id=key, status=self._item(key, version)["status"], rel_path=item["target_rel_path"])

    def _finish(self, version, key):
        with writer_lock(self.root):
            item = self._item(key, version)
            if item["status"] == "applied":
                return
            manifest = item["pending_commit_json"]
            for source in item["sources"]:
                self.verified_path(version, source)
            target = public_path(self.root, manifest["target_rel_path"])
            require(not target.exists() or target.is_file() and digest_file(target) == manifest["sha256"],
                    "目标已存在且内容有冲突", 409)
            for entry in [*manifest["assets"], dict(rel_path=manifest["target_rel_path"], sha256=manifest["sha256"])]:
                path = public_path(self.root, entry["rel_path"])
                if "source" in entry:
                    data = self.verified_path(version, entry["source"]).read_bytes()
                else:
                    data = manifest["body"].encode()
                require(sha256_bytes(data) == entry["sha256"], "清单摘要不匹配", 409)
                if not path.exists():
                    path.parent.mkdir(parents=True, exist_ok=True)
                    atomic_write_bytes(path, data, create_only=True)
                require(path.is_file() and digest_file(path) == entry["sha256"], "目标已存在且内容有冲突", 409)
            with self.db.transaction() as con:
                self.db.sync_workspace(force_hash=True)
                doc = require(con.execute("""SELECT doc_id FROM documents WHERE rel_path=? AND content_sha256=?
                    AND status='ok'""", (manifest["target_rel_path"], manifest["sha256"])).fetchone(),
                    "落盘稿件与清单不符", 409)
                node = con.execute("""SELECT n.node_id FROM nodes n JOIN anchors a ON a.anchor_id=n.origin_anchor_id
                    WHERE a.kind='doc' AND a.doc_id=? AND n.merged_into IS NULL""", (doc[0],)).fetchone()
                if node:
                    self.db.create_or_update_node(item["title"], node_id=node[0], topics=item["topics"])
                item.pop("pending_commit_json")
                item["status"] = "applied"
                self._save(con, item)

    def recover_pending_commits(self):
        recovered, faults = [], {}
        for row in self.db.rows("""SELECT item_id,migration_id FROM migration_items
            WHERE json_type(payload,'$.pending_commit_json')='object' ORDER BY rowid"""):
            try:
                self._finish(row["migration_id"], row["item_id"])
                recovered.append(row["item_id"])
            except (CloudError, OSError) as error:
                faults[row["item_id"]] = str(error)
        return dict(recovered=recovered, faults=faults)

