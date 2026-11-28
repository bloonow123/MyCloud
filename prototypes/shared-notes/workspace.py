"""Read the prototype's Markdown documents and resolve stable transclusion IDs."""

from contextlib import contextmanager
from dataclasses import dataclass
from pathlib import Path
import codecs
import os
import re
import tempfile
from urllib.parse import quote, unquote


TOKEN = r"[a-z0-9][a-z0-9-]*"
HEADER = re.compile(rf"<!-- cloud:(note|example) ({TOKEN}) -->\n")
TITLE = re.compile(r"\n*# ([^\n]+)(?:\n+|$)")
LEGACY_REFERENCE = re.compile(rf"!\[\[(?P<key>{TOKEN})\]\]")
# The link destination is for Markdown editors; the link title identifies the graph object.
REFERENCE = re.compile(
    rf'\[(?:\\.|[^\]\\])*\]\((?P<path><[^>\n]+>|[^\s]+)[ \t]+'
    rf'(?P<quote>["\'])cloud:example (?P<key>{TOKEN})(?P=quote)\)'
)


class WorkspaceError(Exception):
    pass


@dataclass(frozen=True)
class Document:
    path: Path
    kind: str
    key: str
    title: str
    body: str
    raw: bytes

    @classmethod
    def read(cls, path):
        raw = path.read_bytes()
        if not raw.removeprefix(codecs.BOM_UTF8).startswith(b"<!-- cloud:"):
            return None
        text = raw.decode("utf-8-sig").replace("\r\n", "\n")
        header = HEADER.match(text)
        title = TITLE.match(text, header.end()) if header else None
        if not header or not title or not title[1].strip():
            raise WorkspaceError(f"请检查 {path.name} 开头的标识和一级标题。")
        return cls(path, header[1], header[2], title[1], text[title.end():], raw)

    def encode(self, title, body):
        if not title.strip() or "\n" in title or "\r" in title:
            raise WorkspaceError("请填写单行标题。")
        text = f"<!-- cloud:{self.kind} {self.key} -->\n\n# {title.strip()}\n\n{body}"
        if not text.endswith("\n"):
            text += "\n"
        if b"\r\n" in self.raw:
            text = text.replace("\n", "\r\n")
        encoding = "utf-8-sig" if self.raw.startswith(codecs.BOM_UTF8) else "utf-8"
        return text.encode(encoding)


def reference_lines(body):
    """Recognize standalone shared links outside fenced or indented code."""
    fence = ""
    for line in body.splitlines(keepends=True):
        marker = re.match(r"^\s{0,3}(\x60{3,}|~{3,})(.*)$", line.rstrip("\r\n"))
        if marker:
            if not fence:
                fence = marker[1]
            elif marker[1].startswith(fence) and not marker[2].strip():
                fence = ""
        ref = None
        if not fence and not marker and not line.startswith(("    ", "\t")):
            stripped = line.strip()
            ref = REFERENCE.fullmatch(stripped) or LEGACY_REFERENCE.fullmatch(stripped)
        yield line, ref


def parts(body):
    paragraph = []
    for line, ref in reference_lines(body):
        if ref:
            if paragraph:
                yield "text", "".join(paragraph)
                paragraph.clear()
            yield "example", ref["key"]
        else:
            paragraph.append(line)
    if paragraph:
        yield "text", "".join(paragraph)


@contextmanager
def writer_lock(root):
    # The OS releases the lock if an editor exits during a save.
    with (root / ".cloud-write.lock").open("a+b") as handle:
        if os.name == "nt":
            import msvcrt
            handle.seek(0)
            msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
        else:
            import fcntl
            fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield


class Workspace:
    def __init__(self, root):
        self.root = Path(root).resolve()
        if not self.root.is_dir():
            raise WorkspaceError(f"样例目录不存在：{self.root}")

    def scan(self):
        docs = {}
        for path in sorted(self.root.rglob("*.md")):
            resolved = path.resolve()
            if not resolved.is_relative_to(self.root) or not path.is_file():
                continue
            doc = Document.read(path)
            if doc:
                docs.setdefault(doc.key, []).append(doc)
        return docs

    @staticmethod
    def resolve(docs, key, kind):
        candidates = docs.get(key, [])
        if not candidates:
            raise WorkspaceError(f"找不到引用「{key}」。把原文件移回样例库后刷新即可。")
        if len(candidates) != 1:
            raise WorkspaceError(f"标识「{key}」重复，找到 {len(candidates)} 份文件。请核对后刷新。")
        doc = candidates[0]
        if doc.kind != kind:
            raise WorkspaceError(f"引用「{key}」的内容类型不匹配。")
        return doc

    def linked_body(self, note, docs):
        """Prepare interoperable links without changing any files."""
        lines = []
        for line, ref in reference_lines(note.body):
            if ref:
                try:
                    example = self.resolve(docs, ref["key"], "example")
                except WorkspaceError:
                    # Missing or ambiguous IDs must never be rebound by filename.
                    lines.append(line)
                    continue
                relative = Path(os.path.relpath(example.path, note.path.parent)).as_posix()
                dest = quote(relative, safe="/")
                if ref.re is LEGACY_REFERENCE:
                    link = f'[查看共享算例]({dest} "cloud:example {example.key}")'
                    line = line.replace(ref[0], link, 1)
                elif unquote(ref["path"].removeprefix("<").removesuffix(">")) != relative:
                    start, end = ref.span("path")
                    link = ref[0][:start] + dest + ref[0][end:]
                    line = line.replace(ref[0], link, 1)
            lines.append(line)
        return "".join(lines)

    def save(self, base, title, body):
        data = base.encode(title, body)
        with writer_lock(self.root):
            current = self.resolve(self.scan(), base.key, base.kind)
            if current.raw != base.raw:
                raise WorkspaceError("磁盘内容已变化。请复制要保留的文字，返回后刷新再编辑。")
            if data == current.raw:
                return
            # Write next to the target so replacement stays on its filesystem.
            f = tempfile.NamedTemporaryFile(dir=current.path.parent, delete=False)
            temp = Path(f.name)
            try:
                with f:
                    f.write(data)
                os.replace(temp, current.path)
            finally:
                temp.unlink(missing_ok=True)
