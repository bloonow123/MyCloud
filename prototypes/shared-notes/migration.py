"""Immutable source snapshots, reviewable proposals and resumable migration."""

import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import tempfile
from urllib.parse import quote, unquote, urlsplit

from library import digest, need, now, unique
from workspace import WorkspaceError, markdown_lines


def file_hash(path):
    h = hashlib.sha256()
    with path.open("rb") as stream:
        for piece in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(piece)
    return h.hexdigest()


def style_guide():
    """Pass the author's actual rules for all four dimensions, without the evidence tables."""
    source = Path(__file__).resolve().parents[2] / "docs/写作/个人写作风格.md"
    headings, selected = [], []
    collecting = False
    for line in source.read_text("utf-8-sig").splitlines():
        if line.startswith("## 一、"):
            collecting = True
        if line.startswith("## 五、"):
            break
        if not collecting:
            continue
        if line.startswith("### "):
            headings = [line[4:]]
        if line.startswith("## "):
            headings = [line[3:]]
        match = re.match(r"^\s*(?:-|\d+\.)\s+\*\*(.+?)\*\*", line)
        if match:
            if headings:
                selected.extend(headings)
                headings = []
            selected.append(match[1].strip())
    return "以下摘自当前个人写作风格指南。\n" + "\n".join(selected)


def text_list(value):
    return (
        unique(x.strip() for x in value if isinstance(x, str) and x.strip())
        if isinstance(value, list)
        else []
    )


def result_text(output, field):
    value = output.get(field)
    need(isinstance(value, str) and value.strip(), f"模型缺少 {field} 内容。")
    return value.strip()


def reference_path(target, folder):
    return quote(Path(os.path.relpath(target, folder)).as_posix(), safe="/")


def rebase_assets(body, original, destination, archive, alternatives=()):
    """Adjust local Markdown and HTML destinations outside code examples."""

    def rebase(address):
        try:
            parsed = urlsplit(address)
        except ValueError:
            return address
        explicit = parsed.scheme == "source"
        if (
            (parsed.scheme and not explicit)
            or parsed.netloc
            or not parsed.path
            or parsed.path.startswith(("/", "\\"))
        ):
            return address
        local_path = unquote(parsed.path)
        if explicit:
            target = (archive / local_path).resolve()
            need(target.is_relative_to(archive) and target.is_file(), f"请核对原稿资源路径 {address}。")
        elif (destination / local_path).resolve().is_relative_to(archive):
            # Already rebased when a generated draft was assembled.
            return address
        elif alternatives:
            candidates = {(p.parent / local_path).resolve() for p in (original, *alternatives)}
            candidates = [p for p in candidates if p.is_relative_to(archive) and p.exists()]
            if not candidates:
                return address
            need(
                len(candidates) == 1,
                f"多份原稿都有 {local_path}。请用 source: 加完整原稿相对路径指明具体文件。",
            )
            target = candidates[0]
        else:
            target = (original.parent / local_path).resolve()
        if not target.is_relative_to(archive):
            return address
        result = reference_path(target, destination)
        if parsed.query:
            result += "?" + parsed.query
        if parsed.fragment:
            result += "#" + parsed.fragment
        return result

    inline = re.compile(r"(\]\(\s*)(?:<([^>\n]+)>|((?:\\.|[^()\s]|\([^()\s]*\))+))")
    definition = re.compile(r"^(\s{0,3}\[[^\]\n]+\]:\s*)(?:<([^>\n]+)>|(\S+))")
    html = re.compile(r"""(\b(?:src|href)\s*=\s*)(["'])(.*?)\2""", re.I)

    def markdown(m):
        value = m[2] if m[2] is not None else m[3]
        new = rebase(value)
        return m[0] if new == value else m[1] + new

    lines = []
    for line, is_code in markdown_lines(body):
        if not is_code:
            spans = re.split(r"(\x60+(?:(?!\x60).)*?\x60+)", line)
            for i in range(0, len(spans), 2):
                chunk = inline.sub(markdown, spans[i])
                if i == 0:
                    chunk = definition.sub(markdown, chunk)
                spans[i] = html.sub(lambda m: m[1] + m[2] + rebase(m[3]) + m[2], chunk)
            line = "".join(spans)
        lines.append(line)
    return "".join(lines)


class Migration:
    def __init__(self, library, source):
        self.lib = library
        self.source = Path(source).resolve()

    def snapshot(self):
        src, workspace = self.source, self.lib.ws.root
        need(src.is_dir(), "指定的旧稿目录不存在。")
        need(
            not (src.is_relative_to(workspace) or workspace.is_relative_to(src)),
            "旧稿目录和工作区需要分开。",
        )
        archive = self.lib.home / "origins"
        archive.mkdir(exist_ok=True)
        hashes, notes, skipped = {}, [], []
        with tempfile.TemporaryDirectory(dir=archive) as scratch:
            tree = Path(scratch) / "files"
            tree.mkdir()

            def raise_walk_error(exc):
                raise exc

            for directory, subdirs, files in os.walk(src, onerror=raise_walk_error):
                local = Path(directory)
                for name in sorted(subdirs):
                    entry = local / name
                    if (
                        name.startswith(".")
                        or name == "__pycache__"
                        or entry.is_symlink()
                        or entry.resolve() != entry
                    ):
                        subdirs.remove(name)
                        skipped.append(entry.relative_to(src).as_posix() + "/")
                for name in sorted(files):
                    entry = local / name
                    relative = entry.relative_to(src).as_posix()
                    if name.startswith(".") or entry.is_symlink() or not entry.is_file():
                        skipped.append(relative)
                        continue
                    dest = tree / relative
                    dest.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(entry, dest)
                    hashes[relative] = file_hash(dest)
                    if entry.suffix.lower() == ".md":
                        notes.append(relative)
            need(notes, "旧稿中没有 Markdown。")
            version = digest(json.dumps(hashes, sort_keys=True, ensure_ascii=False).encode())[:20]
            dest = archive / version
            try:
                tree.rename(dest)
            except OSError:
                if not dest.is_dir():
                    raise
                need(
                    all(
                        (dest / name).is_file() and file_hash(dest / name) == expected
                        for name, expected in hashes.items()
                    ),
                    "已有原稿快照校验失败。",
                )

        def install(state):
            previous = state["migration"]
            if previous.get("version") == version:
                return version
            history = state.setdefault("past_migrations", {})
            if previous:
                history[previous["version"]] = previous
            if version in history:
                state["migration"] = history.pop(version)
                return version
            current = dict(
                version=version,
                notes=sorted(notes),
                files=len(hashes),
                hashes=hashes,
                read={},
                items={},
                outline="",
                created=now(),
                source=src.name,
                skipped=skipped,
            )
            unchanged = {p for p in notes if previous.get("hashes", {}).get(p) == hashes[p]}
            current["read"] = {p: v for p, v in previous.get("read", {}).items() if p in unchanged}
            for key, item in previous.get("items", {}).items():
                if set(item["sources"]) <= unchanged:
                    current["items"][key] = item
            state["migration"] = current
            return version

        return self.lib.update(install)

    def original(self, version, path):
        current = self.lib.state()["migration"]
        need(current.get("version") == version and path in current["notes"], "原稿基线已变化。")
        content = (self.lib.home / "origins" / version / path).read_bytes()
        need(digest(content) == current["hashes"][path], "原稿快照校验失败。")
        try:
            return content.decode("utf-8-sig")
        except UnicodeDecodeError as exc:
            raise WorkspaceError(f"旧稿 {path} 在字节 {exc.start} 缺少有效的 UTF-8 编码。") from exc

    def original_draft(self, version, item_id):
        migration = self.lib.state()["migration"]
        need(migration.get("version") == version, "原稿基线已变化。")
        item = need(migration["items"].get(item_id), "找不到这个迁入项。")
        archive = self.lib.home / "origins" / version
        destination = self.lib.ws.root / "整理笔记"
        bodies = []
        for path in item["sources"]:
            original = self.original(version, path)
            bodies.append(rebase_assets(original, archive / path, destination, archive))
        return "\n\n".join(body.rstrip() for body in bodies)

    def decision(self, data):
        def apply(state):
            migration = state["migration"]
            need(migration.get("version") == data["version"], "原稿基线已变化。")
            item = need(migration["items"].get(data["id"]), "找不到这个迁入项。")
            decision = data["decision"]
            if item["status"] == "applied":
                need(decision == "applied", "此项已入库，后续修改请在正式笔记进行。")
                return item["target"]
            need(
                decision in ("save_draft", "pending", "later", "excluded", "applied"), "未知的迁入决定。"
            )
            if "body" in data:
                need(isinstance(data["body"], str), "审阅稿格式无效。")
                item.update(
                    draft=data["body"],
                    edited=True,
                    use_original=bool(data.get("use_original", item.get("use_original", False))),
                )
            elif "use_original" in data:
                item["use_original"] = bool(data["use_original"])
            if "title" in data:
                item["title"] = need(data["title"].strip(), "请填写标题。")
            if "topics" in data:
                item["topics"] = text_list(data["topics"])
            item.update(reviewed=now(), reason=str(data.get("reason", item.get("reason", ""))))
            if decision != "applied":
                if decision != "save_draft":
                    item["status"] = decision
                return item["id"]
            archive = self.lib.home / "origins" / migration["version"]
            folder = self.lib.ws.root / "整理笔记"
            body = need(item.get("draft", "").strip(), "请先核对迁入正文。")
            # The archive retains source assets and hierarchy. Source references stay separate
            # from author-approved graph links.
            originals = [archive / path for path in item["sources"]]
            body = rebase_assets(body, originals[0], folder, archive, originals[1:])
            links = []
            for path in item["sources"]:
                origin = archive / path
                need(file_hash(origin) == migration["hashes"][path], "原稿快照校验失败。")
                links.append(f"- [原稿 · {Path(path).name}]({reference_path(origin, folder)})")
            key = "import-" + digest((migration["version"] + item["id"]).encode())[:20]
            self.lib.create_doc(key, item["title"], body + "\n\n## 原稿出处\n\n" + "\n".join(links))
            state["nodes"][key] = dict(
                title=item["title"], topics=item["topics"] or ["未归类"], refs=[key]
            )
            item.update(status="applied", target=key)
            return key

        return self.lib.update(apply)

    def analyze(self, ask, progress):
        start = need(self.lib.state()["migration"], "请先留存原稿。")
        version = start["version"]
        if start["outline"]:
            progress("该基线已完成全局编排，沿用已审阅的建议。")
            return {"notes": len(start["notes"]), "items": len(start["items"])}

        def change(fn):
            def save(state):
                value = state["migration"]
                need(value.get("version") == version, "原稿基线已变化。")
                return fn(value)

            return self.lib.update(save)

        for idx, path in enumerate(start["notes"]):
            body = self.original(version, path)
            slices = [body[i : i + 6000] for i in range(0, len(body), 6000)] or [""]
            done = len(start["read"].get(path, []))
            for index in range(done, len(slices)):
                progress(f"精读 {idx + 1}/{len(start['notes'])} · {path} · {index + 1}/{len(slices)}")
                parsed = ask(
                    '用中文精读原稿，归纳关键知识、例子、条件和相关主题。返回 JSON {"summary":"200字以内","topics":["主题"]}。',
                    {"path": path, "part": index + 1, "text": slices[index]},
                )
                result = dict(
                    summary=result_text(parsed, "summary"),
                    topics=text_list(parsed.get("topics")),
                    part=index + 1,
                    total=len(slices),
                )

                def store_summary(current):
                    records = current["read"].setdefault(path, [])
                    if len(records) == index:
                        records.append(result)

                change(store_summary)
        read = self.lib.state()["migration"]["read"]
        material = [
            {"path": path, "summary": part["summary"]} for path in start["notes"] for part in read[path]
        ]
        # For large corpora carry the full per-source reading index in material.json.
        # No path or reading summary disappears between the reading and the global plan.
        progress(f"已读完 {len(read)} 篇原稿，正在形成全局编排。")
        taxonomy = self.lib.state()["settings"].get("taxonomy", "personal")
        basis = (
            "参考《中国图书馆分类法》，仅在确定时引用正式类名或编码。"
            if taxonomy == "clc"
            else "优先用作者熟悉的主题作入口。"
        )
        plan = ask(
            "依据所有原稿的分段摘要提出全库编排、跨篇候选共用和分歧。"
            + basis
            + '保留精确 source 路径。返回 JSON {"outline":"中文整体编排","groups":[{"title":"专题","sources":["原路径"]}]}。',
            material,
        )
        outline = result_text(plan, "outline")

        def finish(current):
            covered = {p for item in current["items"].values() for p in item["sources"]}
            groups = []
            for g in plan.get("groups", []):
                if not isinstance(g, dict):
                    continue
                sources = [
                    p for p in text_list(g.get("sources")) if p in current["notes"] and p not in covered
                ]
                if sources:
                    groups.append((str(g.get("title") or Path(sources[0]).stem), sources))
                    covered.update(sources)
            groups.extend((Path(path).stem, [path]) for path in current["notes"] if path not in covered)
            for title, paths in groups:
                key = digest(json.dumps(sorted(paths), ensure_ascii=False).encode())[:20]
                topics = unique(
                    topic for path in paths for part in read[path] for topic in part["topics"]
                )
                current["items"][key] = dict(
                    id=key,
                    title=title,
                    sources=paths,
                    status="pending",
                    topics=topics,
                    draft="",
                    reason="",
                )
            current["outline"] = outline
            return {"notes": len(read), "items": len(current["items"])}

        return change(finish)

    def draft(self, item_id, ask, progress):
        migration = self.lib.state()["migration"]
        item = need(migration["items"].get(item_id), "找不到这个迁入项。")
        need(item["status"] != "applied", "该项已迁入。")
        archive = self.lib.home / "origins" / migration["version"]
        folder = self.lib.ws.root / "整理笔记"
        material = [
            {
                "source": path,
                "text": rebase_assets(
                    self.original(migration["version"], path), archive / path, folder, archive
                ),
            }
            for path in item["sources"]
        ]
        progress("按全局编排起草，原稿仍可对照。")
        result = ask(
            "按个人风格规则拟写可入库的 Markdown。保留原稿适用条件、推导、用例与版本差异。"
            "提供的原图片和附件链接已经换算到目标文章目录，沿用这些链接；有歧义时可用 source:<原稿相对路径> 表明出处，"
            '无法确定的引用以原稿出处列明，不发明路径。返回 JSON {"body":"完整正文"}。',
            {
                "style": style_guide(),
                "title": item["title"],
                "outline": migration["outline"],
                "sources": material,
            },
        )
        draft = result_text(result, "body")

        def save(state):
            current = state["migration"]
            need(
                current["version"] == migration["version"]
                and current["items"][item_id]["status"] != "applied",
                "迁入状态已变化。",
            )
            dest = current["items"][item_id]
            # A manually saved draft remains the version shown for acceptance.
            if dest.get("edited"):
                dest["ai_draft"] = draft
            else:
                dest["draft"] = draft

        self.lib.update(save)
