"""Markdown content and personal graph decisions for one local workspace."""

from contextlib import closing
from datetime import datetime, timezone, timedelta
import hashlib
import json
import os
from pathlib import Path
import re
import sqlite3
import tempfile
import uuid
from urllib.parse import quote

from workspace import TOKEN, Workspace, WorkspaceError, markdown_lines, parts, writer_lock


MARK = re.compile(rf"^<!-- cloud:(point|section) ({TOKEN}) -->$")
META = re.compile(r"^<!-- cloud:(topics|aliases) (.*?) -->$")


def now():
    return datetime.now(timezone(timedelta(hours=8))).strftime("%Y-%m-%d %H:%M:%S.%f")[:-3]


def uid(prefix):
    return prefix + "-" + uuid.uuid4().hex


def digest(data):
    return hashlib.sha256(data).hexdigest()


def unique(items):
    return list(dict.fromkeys(items))


def strings(value):
    if isinstance(value, str):
        value = value.split("|")
    return unique(str(item).strip() for item in value if str(item).strip())


def need(value, message):
    if not value:
        raise WorkspaceError(message)
    return value


def plain(body):
    visible = []
    for line, is_code in markdown_lines(body):
        if not is_code:
            stripped = line.strip()
            if (
                MARK.fullmatch(stripped)
                or META.fullmatch(stripped)
                or stripped.startswith("<!-- cloud:merged ")
            ):
                continue
        visible.append(line)
    return "".join(visible).strip("\r\n")


def sections(doc):
    current, role, buf = "", "", []
    for line, is_code in markdown_lines(doc.body):
        mark = MARK.fullmatch(line.strip()) if not is_code else None
        if mark:
            if current:
                yield current, role, "".join(buf).strip("\r\n")
            role, current, buf = mark[1], "@" + mark[2], []
        else:
            buf.append(line)
    if current:
        yield current, role, "".join(buf).strip("\r\n")


class Library:
    def __init__(self, directory):
        self.ws = Workspace(directory)
        self.home = self.ws.root / ".cloud"
        self.home.mkdir(exist_ok=True)
        self.database = self.home / "personal.sqlite3"
        with closing(self.connect()) as db, db:
            db.execute("CREATE TABLE IF NOT EXISTS state (id INTEGER PRIMARY KEY, data TEXT NOT NULL)")
            initial = {
                "nodes": {},
                "edges": {},
                "findings": {},
                "studies": {},
                "runs": [],
                "settings": {"interval": 0, "last_attempt": 0},
                "migration": {},
            }
            db.execute("INSERT OR IGNORE INTO state VALUES (1, ?)", (json.dumps(initial),))

    def connect(self):
        return sqlite3.connect(self.database, timeout=15)

    def state(self):
        with closing(self.connect()) as db:
            return json.loads(db.execute("SELECT data FROM state WHERE id=1").fetchone()[0])

    def update(self, action):
        with closing(self.connect()) as db, db:
            db.execute("BEGIN IMMEDIATE")
            state = json.loads(db.execute("SELECT data FROM state WHERE id=1").fetchone()[0])
            result = action(state)
            db.execute("UPDATE state SET data=? WHERE id=1", (json.dumps(state, ensure_ascii=False),))
            return result

    def catalog(self):
        docs = self.ws.scan()
        refs, nodes, faults, duplicate = {}, {}, [], set()
        for key, candidates in docs.items():
            if len(candidates) != 1:
                faults.append(f"文档标识 {key} 重复")
                continue
            doc = candidates[0]
            meta = {"topics": [], "aliases": []}
            for line, is_code in markdown_lines(doc.body):
                match = META.fullmatch(line.strip()) if not is_code else None
                if match:
                    meta[match[1]] = strings(match[2])
            topics = meta["topics"] or ["未归类"]
            path = doc.path.relative_to(self.ws.root).as_posix()
            refs[key] = dict(
                ref=key, doc=key, kind=doc.kind, title=doc.title, text=plain(doc.body), path=path
            )
            if doc.kind == "note":
                nodes[key] = dict(title=doc.title, refs=[key], topics=topics, aliases=meta["aliases"])
            seek = 0
            for ref, role, body in sections(doc):
                if ref in refs:
                    duplicate.add(ref)
                    continue
                title = body.splitlines()[0].lstrip("# ").strip() if body else ref
                content = plain(body)
                start = refs[key]["text"].find(content, seek)
                if start >= 0:
                    seek = start + len(content)
                refs[ref] = dict(
                    ref=ref, doc=key, kind=role, title=title, text=content, path=path, start=start
                )
                if role == "point":
                    nodes[ref] = dict(title=title, refs=[ref], topics=topics, aliases=[])
        for ref in duplicate:
            refs.pop(ref, None)
            nodes.pop(ref, None)
            faults.append(f"段落标识 {ref} 重复")
        return docs, refs, nodes, faults

    @staticmethod
    def nodes(base, state):
        result = {}
        for key in unique([*base, *state["nodes"]]):
            record = {
                "id": key,
                "title": key,
                "refs": [],
                "topics": ["未归类"],
                "aliases": [],
                "gray": False,
                "rusty": False,
                "context": "",
            }
            record.update(base.get(key, {}))
            record.update(state["nodes"].get(key, {}))
            if not record.get("merged"):
                result[key] = record
        return result

    def snapshot(self):
        docs, refs, base, faults = self.catalog()
        state = self.state()
        nodes = self.nodes(base, state)
        for edge in state["edges"].values():
            for key in (edge["a"], edge["b"]):
                if key not in nodes:
                    faults.append(f"联系的端点暂时缺失：{key}")
                    saved = edge.get("endpoints", {}).get(key, {})
                    nodes[key] = dict(
                        id=key,
                        title=saved.get("title", key),
                        topics=saved.get("topics") or ["未归类"],
                        aliases=[],
                        context="此端点的来源暂时无法定位。",
                        refs=saved.get("refs") or [key],
                        gray=False,
                        rusty=False,
                    )
        for record in refs.values():
            record["embeds"] = [
                value for kind, value in parts(record["text"]) if kind in ("example", "source")
            ]
        for n in nodes.values():
            embedded = [
                val
                for r in n["refs"]
                if r in refs
                for typ, val in parts(refs[r]["text"])
                if typ in ("example", "source")
            ]
            n["searchRefs"] = unique(n["refs"] + embedded)
            n["search"] = "\n".join(
                refs[r]["title"] + "\n" + refs[r]["text"] for r in n["searchRefs"] if r in refs
            )
            n["missing"] = [r for r in n["refs"] if r not in refs]
        structure = set()
        cited = {}
        for key, n in nodes.items():
            for r in n["refs"]:
                if r not in refs:
                    continue
                owner = refs[r]["doc"]
                if r.startswith("@") and owner in nodes and owner != key:
                    structure.add((owner, key, "篇内小节"))
                for typ, val in parts(refs[r]["text"]):
                    if typ in ("example", "source"):
                        cited.setdefault(val, set()).add(key)
                        if val in nodes and val != key:
                            structure.add((key, val, "正文引用"))
        for owners in cited.values():
            ordered = sorted(owners)
            for i, k in enumerate(ordered):
                for other in ordered[i + 1 :]:
                    structure.add((k, other, "引用同一正文"))
        return dict(
            nodes=list(nodes.values()),
            edges=list(state["edges"].values()),
            refs=refs,
            structure=[dict(a=a, b=b, label=t) for a, b, t in sorted(structure)],
            findings=list(state["findings"].values()),
            studies=state["studies"],
            runs=state["runs"],
            settings=state["settings"],
            migration=state["migration"],
            faults=unique(faults),
            workspace=str(self.ws.root),
        )

    def create_doc(self, key, title, body):
        need(
            re.fullmatch(TOKEN, key) and title.strip() and "\n" not in title and "\r" not in title,
            "笔记标识或标题无效。",
        )
        data = f"<!-- cloud:note {key} -->\n\n# {title.strip()}\n\n{body.rstrip()}\n".encode()
        folder = self.ws.root / "整理笔记"
        with writer_lock(self.ws.root):
            folder.mkdir(exist_ok=True)
            need(folder.resolve().is_relative_to(self.ws.root), "写入位置超出工作区。")
            name = re.sub(r'[<>:"/\\|?*\x00-\x1f]', "_", title).strip(" .")[:52]
            path = folder / f"{name}-{key[-8:]}.md"
            group = self.ws.scan().get(key, [])
            if group:
                need(len(group) == 1 and group[0].raw == data, "相同标识已有其他正文，已保留已有内容。")
                return
            need(not path.exists(), "目标位置已存在。")
            with tempfile.NamedTemporaryFile(dir=folder, delete=False) as f:
                tmp = Path(f.name)
                try:
                    f.write(data)
                except BaseException:
                    f.close()
                    tmp.unlink(missing_ok=True)
                    raise
            try:
                os.link(tmp, path)
            finally:
                tmp.unlink(missing_ok=True)

    def edit(self, op, data):
        docs, refs, base, _ = self.catalog()

        def apply(state):
            nodes = self.nodes(base, state)

            def node(key):
                return need(nodes.get(key), "知识点已变化，请刷新。")

            def save_node(key, **changes):
                state["nodes"][key] = {**nodes[key], **changes}
                state["nodes"][key].pop("id", None)

            if op == "node":
                key = data.get("id") or uid("point")
                old = node(key) if data.get("id") else {"gray": True, "rusty": False}
                sources = strings(data.get("refs", old.get("refs", [])))
                for r in sources:
                    need(r in refs or r in old.get("refs", []), "所选正文已失效。")
                gray = bool(data.get("gray", old["gray"]))
                need(gray or any(r in refs for r in sources), "已有内容的点需要关联正文。")
                state["nodes"][key] = dict(
                    title=need(data["title"].strip(), "请填写名称。"),
                    aliases=strings(data.get("aliases", old.get("aliases", []))),
                    aliasRefs=old.get("aliasRefs", {}),
                    topics=strings(data.get("topics", old.get("topics", []))) or ["未归类"],
                    context=data.get("context", old.get("context", "")),
                    refs=sources,
                    gray=gray,
                    rusty=bool(data.get("rusty", old["rusty"])),
                )
                return key
            if op == "edge":
                key = data.get("id") or uid("edge")
                prior = state["edges"].get(key, {})
                a, b = data["a"], data["b"]
                node(a)
                node(b)
                need(a != b, "请选择两个不同的知识点。")
                mode = data["mode"]
                need(mode in ("guess", "gap", "known"), "未知的联系状态。")
                r = data.get("evidence", "")
                if mode == "known":
                    need(
                        r in refs
                        and any(
                            line.strip() and not line.lstrip().startswith("#")
                            for line in refs[r]["text"].splitlines()
                        ),
                        "请关联讲清这一步的非空正文。",
                    )
                state["edges"][key] = dict(
                    id=key,
                    a=a,
                    b=b,
                    mode=mode,
                    evidence=r,
                    question=need(data["question"].strip(), "请记下疑问或关系。"),
                    rusty=bool(data.get("rusty", prior.get("rusty", False))),
                    notes=unique([x for x in [*prior.get("notes", []), prior.get("evidence"), r] if x]),
                    endpoints={v: {k: nodes[v][k] for k in ("title", "refs", "topics")} for v in (a, b)},
                )
                return key
            if op == "merge":
                src, dest = data["from"], data["into"]
                need(src != dest, "请选择两个不同的点。")
                old, keep = node(src), node(dest)
                need(old["refs"], "来源知识点没有可归入的正文。")
                combined = unique(keep["refs"] + old["refs"])
                # Write the selected content into the destination's reading path.
                available = [refs[r] for r in keep["refs"] if r in refs]
                need(available, "目标点需要先有关联的笔记。")
                target = docs[available[0]["doc"]][0]
                stamp = f"<!-- cloud:merged {src} -->"
                if stamp not in target.body:
                    links = []
                    for r in old["refs"]:
                        origin = need(refs.get(r), "原文位置需要先核对。")
                        file = docs[origin["doc"]][0].path
                        href = quote(
                            Path(os.path.relpath(file, target.path.parent)).as_posix(), safe="/"
                        )
                        if file != target.path:
                            links.append(f'[查看源文]({href} "cloud:source {r}")')
                    if links:
                        self.ws.save(
                            target,
                            target.title,
                            target.body.rstrip()
                            + "\n\n"
                            + stamp
                            + "\n\n## "
                            + old["title"]
                            + "\n\n"
                            + "\n\n".join(links),
                        )
                aliases = unique(keep["aliases"] + [old["title"]] + old["aliases"])
                entrances = {**keep.get("aliasRefs", {}), **old.get("aliasRefs", {})}
                for name in [old["title"], *old["aliases"]]:
                    entrances.setdefault(name, old["refs"][0])
                contexts = unique(t for t in (keep["context"], old["context"]) if t)
                save_node(src, merged=dest)
                for edge in state["edges"].values():
                    for col in ("a", "b"):
                        if edge[col] == src:
                            edge[col] = dest
                    if edge["a"] == edge["b"]:
                        question = edge["question"]
                        aliases.append(question)
                        combined = unique(combined + edge.get("notes", []))
                        if edge["evidence"]:
                            combined = unique(combined + [edge["evidence"]])
                            entrances[question] = edge["evidence"]
                        elif question not in contexts:
                            contexts.append(question)
                        if edge["id"] in state["studies"]:
                            state["studies"].setdefault(dest, []).extend(
                                state["studies"].pop(edge["id"])
                            )
                state["edges"] = {k: e for k, e in state["edges"].items() if e["a"] != e["b"]}
                save_node(
                    dest,
                    refs=combined,
                    aliases=unique(aliases),
                    aliasRefs=entrances,
                    context="\n".join(contexts),
                    topics=unique(keep["topics"] + old["topics"]),
                    gray=False,
                )
                for f in state["findings"].values():
                    if src in f.get("nodes", []) and dest in f["nodes"] and f["kind"] == "merge":
                        f["status"] = "closed"
                    f["nodes"] = unique(dest if k == src else k for k in f.get("nodes", []))
                if src in state["studies"]:
                    state["studies"].setdefault(dest, []).extend(state["studies"].pop(src))
                return dest
            if op == "finding":
                f = need(state["findings"].get(data["id"]), "提示已变化。")
                need(data["status"] in ("new", "later", "hidden", "kept", "handled"), "未知处理方式。")
                f.update(status=data["status"], reason=data.get("reason", "").strip())
                return f["id"]
            if op == "capture":
                key = data["id"]
                edge = state["edges"].get(key)
                target = edge or node(key)
                body = need(data["body"].strip(), "请先审阅并填写正文。")
                request = data.get("request") or uid("capture")
                docid = "note-" + digest((key + request).encode())[:20]
                self.create_doc(docid, data["title"], body)
                if edge:
                    edge["notes"] = unique(
                        [r for r in [*edge.get("notes", []), edge["evidence"], docid] if r]
                    )
                    if not edge["evidence"]:
                        edge["evidence"] = docid
                else:
                    save_node(key, refs=unique(target["refs"] + [docid]), gray=False)
                state["nodes"][docid] = {"merged": key}
                return key
            if op == "settings":
                interval = int(data["interval"])
                need(interval in (0, 1, 7, 30), "不支持的巡查周期。")
                state["settings"]["interval"] = interval
                return interval
            if op == "taxonomy":
                scheme = data["scheme"]
                need(scheme in ("personal", "clc"), "未知的分类依据。")
                state["settings"]["taxonomy"] = scheme
                return scheme
            if op == "reuse":
                ref = data["ref"]
                entry = need(refs.get(ref), "来源已缺失。")
                target = self.ws.resolve(docs, data["into"], "note")
                source = docs[entry["doc"]][0]
                need(source.path != target.path, "请选择另一篇笔记来引用。")
                if ref not in [v for typ, v in parts(target.body) if typ in ("source", "example")]:
                    href = quote(
                        Path(os.path.relpath(source.path, target.path.parent)).as_posix(), safe="/"
                    )
                    self.ws.save(
                        target,
                        target.title,
                        target.body.rstrip() + f'\n\n[查看共用正文]({href} "cloud:source {ref}")',
                    )
                return target.key
            raise WorkspaceError("未知操作。")

        return self.update(apply)

    def read(self, ref):
        docs, refs, _, _ = self.catalog()
        item = need(refs.get(ref), "正文缺失或标识重复。")
        doc = docs[item["doc"]][0]
        out = []
        for kind, value in parts(item["text"]):
            if kind == "source":
                shared = refs.get(value)
                if shared:
                    out.append(
                        dict(kind="source", ref=value, title=shared["title"], text=shared["text"])
                    )
                else:
                    out.append(dict(kind="warning", text="共享正文缺失或标识重复：" + value))
            elif kind == "example":
                try:
                    ex = self.ws.resolve(docs, value, "example")
                    out.append(dict(kind="example", ref=value, title=ex.title, text=ex.body))
                except WorkspaceError as exc:
                    out.append(dict(kind="warning", text=str(exc)))
            else:
                out.append(dict(kind="text", text=value))
        paths = {r: docs[v["doc"]][0].path for r, v in refs.items()}
        return dict(
            **item,
            parts=out,
            repair=doc.kind == "note" and self.ws.linked_body(doc, docs, paths) != doc.body,
        )

    def source_path(self, ref, repair=False):
        docs, refs, _, _ = self.catalog()
        doc = docs[need(refs.get(ref), "定位不到唯一的正文。")["doc"]][0]
        if repair and doc.kind == "note":
            body = self.ws.linked_body(doc, docs, {r: docs[v["doc"]][0].path for r, v in refs.items()})
            if body != doc.body:
                self.ws.save(doc, doc.title, body)
        return doc.path
