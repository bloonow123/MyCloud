"""Read Markdown in one LF coordinate space. Parsing and link repair are pure."""

from collections import Counter
from collections.abc import Iterator
from contextlib import contextmanager
from dataclasses import dataclass
import codecs
import html
import os
from pathlib import Path, PureWindowsPath
import re
import stat
import tempfile
from urllib.parse import quote as urlquote, unquote

from .models import (
    CloudError, ParsedAssetRef, ParsedDocument, ParsedSection, ParsedTransclusion,
    parse_pipe_strings, require, sha256_bytes, sha256_text,
)

TOKEN = r"[a-z0-9][a-z0-9-]*"
HEADER = re.compile(rf"<!-- cloud:(note|example) ({TOKEN}) -->")
MARK = re.compile(rf"<!-- cloud:(point|section) ({TOKEN}) -->")
META = re.compile(r"<!-- cloud:(topics|aliases) (.*?) -->")
HEADING = re.compile(r" {0,3}(#{1,6})(?:[ \t]+(.*)|$)")
FENCE = re.compile(r" {0,3}(\x60{3,}|~{3,})(.*)")
# Angle-bracket destinations can contain spaces. Bare ones can contain balanced parens.
DEST = r"<[^>\n]+>|(?:[^\s()\\]|\\.|\((?:[^()\s]|\([^()\s]*\))*\))+"
LINK = re.compile(
    rf"""(?P<image>!)?\[(?:\\.|[^\[\]\\]|\[(?:\\.|[^\[\]\\])*\])*\]\(\s*(?P<path>{DEST})"""
    r"""(?:[ \t]+(?P<delim>["'])(?P<title>.*?)(?P=delim))?[ \t]*\)"""
)
# Typora also accepts bare local image filenames with spaces, outside CommonMark's destination grammar.
SPACED_IMAGE = re.compile(
    r"""!\[[^\[\]\n]*\]\((?P<path>[^()\s<>"'][^()\n<>"']*\.(?:png|jpe?g|svg|webp|gif))\)""", re.I
)
LEGACY = re.compile(rf"!\[\[({TOKEN})\]\]")
SHARED = re.compile(rf"cloud:(example|source) (@?{TOKEN})")
IMG = re.compile(r"""<img\b(?:[^>"']|"[^"]*"|'[^']*')*>""", re.I)
ATTR = re.compile(r"""([^\s=/>]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))""")
INLINE = re.compile(r"\\.|(\x60+)(?!\x60).*?(?<!\x60)\1(?!\x60)|<!--.*?-->")


def normalize_lf(raw: bytes) -> tuple[str, bool, bool]:
    text = raw.decode("utf-8-sig")
    return text.replace("\r\n", "\n").replace("\r", "\n"), raw.startswith(codecs.BOM_UTF8), "\r\n" in text


@dataclass(frozen=True)
class MarkdownLine:
    number: int
    start: int
    end: int
    text: str
    kind: str
    block_start: bool


def scan_markdown_lines(lf_text: str) -> Iterator[MarkdownLine]:
    """Only LF starts a new line. In particular U+2028 is a source character."""
    fence = ""
    formula = False
    start = 0
    number = 0
    while start < len(lf_text):
        newline = lf_text.find("\n", start)
        end = len(lf_text) if newline < 0 else newline + 1
        text = lf_text[start:end]
        value = text.removesuffix("\n")
        marker = FENCE.fullmatch(value)
        opening = False
        if fence:
            kind = "fence"
            if marker and marker[1].startswith(fence) and not marker[2].strip(" \t"):
                fence = ""
        elif formula:
            kind = "formula"
            if value.strip(" \t") == "$$":
                formula = False
        elif value.expandtabs(4).startswith("    "):
            kind = "indent"
        elif marker and (marker[1][0] == "~" or chr(96) not in marker[2]):
            fence = marker[1]
            kind, opening = "fence", True
        elif value.strip(" \t") == "$$":
            kind, formula, opening = "formula", True, True
        else:
            kind = "text"
        yield MarkdownLine(number, start, end, text, kind, opening)
        start, number = end, number + 1


def _local_src(src: str) -> bool:
    path = unquote(src).replace("\\", "/")
    return bool(path and not path.startswith(("/", "#")) and not re.match(r"^[\w+.-]+:", path))


def _inline_refs(line: MarkdownLine):
    # Process tokens in source order so a URL or label cannot contain a second reference.
    pos = 0
    for token in INLINE_TOKENS.finditer(line.text):
        start = token.start()
        if start < pos:
            continue
        for pattern in (INLINE, LEGACY, IMG, LINK, SPACED_IMAGE):
            match = pattern.match(line.text, start)
            if not match:
                continue
            pos = match.end()
            a, b = start + line.start, pos + line.start
            if pattern is LEGACY:
                yield ParsedTransclusion("example", match[1], a, b, None, None, None)
            elif pattern is IMG:
                for attr in ATTR.finditer(match[0], 4):
                    if attr[1].lower() == "src":
                        group = next(i for i in (2, 3, 4) if attr[i] is not None)
                        src = html.unescape(attr[group])
                        if _local_src(src):
                            yield ParsedAssetRef(src, a, b, a + attr.start(group), a + attr.end(group))
                        break
            elif pattern in (LINK, SPACED_IMAGE):
                src = match["path"].removeprefix("<").removesuffix(">")
                if pattern is SPACED_IMAGE or match["image"]:
                    if _local_src(src):
                        yield ParsedAssetRef(src, a, b, line.start + match.start("path"), line.start + match.end("path"))
                elif shared := SHARED.fullmatch(match["title"] or ""):
                    yield ParsedTransclusion(shared[1], shared[2], a, b, src,
                                             line.start + match.start("path"),
                                             line.start + match.end("path"))
            break


INLINE_TOKENS = re.compile(r"[\[!\\\x60<]")


def parse_markdown(rel_path: str, raw: bytes) -> ParsedDocument:
    text, bom, crlf = normalize_lf(raw)
    lines = list(scan_markdown_lines(text))
    values = [line.text.removesuffix("\n") if line.kind == "text" else None for line in lines]
    header = HEADER.fullmatch(values[0] or "") if values else None
    kind, key = header.groups() if header else ("note", None)
    headings = {}
    marks = {}
    metadata = {}
    refs, assets = [], []
    for i, value in enumerate(values):
        if value is None:
            continue
        trimmed = value.strip()
        if heading := HEADING.fullmatch(value):
            title = re.sub(r"(?:^|[ \t]+)#+[ \t]*$", "", heading[2] or "").strip()
            headings[i] = len(heading[1]), title
        elif mark := MARK.fullmatch(trimmed):
            marks[i] = mark.groups()
        elif meta := META.fullmatch(trimmed):
            metadata[i] = meta[1], parse_pipe_strings(meta[2])
        for ref in _inline_refs(lines[i]):
            (assets if isinstance(ref, ParsedAssetRef) else refs).append(ref)

    def trivia(i):
        return values[i] is not None and (not values[i].strip() or i in metadata)

    # Prefer a marker immediately before its heading, as in prototype files.
    bound = {}
    for i, mark in marks.items():
        j = i + 1
        while j < len(lines) and trivia(j):
            j += 1
        previous = i - 1
        while previous >= 0 and trivia(previous):
            previous -= 1
        if previous in headings and (j not in headings or any(k in metadata for k in range(i+1, j))):
            j = previous
        if j not in headings:
            j = i
            headings[i] = 6, mark[1]  # An explicitly anchored paragraph without an ATX heading.
        require(j not in bound, f"{rel_path} 的标题绑定了多个锚点")
        bound[j] = i, *mark
    explicit = [mark[1] for mark in marks.values()]
    require(len(set(explicit)) == len(explicit), f"{rel_path} 含重复小节标识")

    h1s = [i for i, (level, _) in headings.items() if level == 1]
    promoted = None
    if header and len(h1s) == 1 and h1s[0] not in bound and all(trivia(i) for i in range(1, h1s[0])):
        promoted = h1s[0]
    path = Path(rel_path.replace("\\", "/"))
    title = headings[promoted][1] if promoted is not None else path.stem
    defaults = [" / ".join(path.parent.parts) or "未归类"]

    def read_meta(first, stop):
        meta = {}
        i = first
        while i < stop and (trivia(i) or i in marks):
            if i in metadata:
                name, items = metadata[i]
                meta[name] = items
            i += 1
        return meta, i

    top, _ = read_meta(int(bool(header)), len(lines))
    if promoted is not None:
        top.update(read_meta(promoted + 1, len(lines))[0])
    topics, aliases = top.get("topics") or defaults, top.get("aliases", [])
    starts = [0]
    descriptors = [(promoted, "doc", key, int(promoted is not None), title)]
    for i, (level, label) in sorted(headings.items()):
        if i == promoted:
            continue
        mark_line, role, mark_key = bound.get(i, (i, "heading", None))
        starts.append(min(i, mark_line))
        descriptors.append((i, role, mark_key, level, label))
    starts.append(len(lines))

    def offset(i):
        return lines[i].start if i < len(lines) else len(text)

    sections = []
    stack = []
    counts = Counter()
    for n, (heading, role, mark_key, level, label) in enumerate(descriptors):
        first, stop = starts[n:n+2]
        if role == "doc":
            ancestry = [title] if promoted is not None else []
            section_topics, section_aliases = topics, aliases
            section_key = key or "$doc"
            _, body = read_meta(promoted + 1 if promoted is not None else int(bool(header)), stop)
        else:
            while stack and stack[-1].level >= level:
                stack.pop()
            parent = stack[-1] if stack else sections[0]
            ancestry = [*parent.heading_path, label]
            meta, body = read_meta(heading + 1, stop)
            if first < heading:
                before, _ = read_meta(first, heading)
                meta = before | meta
            section_topics = meta.get("topics") or parent.topics
            section_aliases = meta.get("aliases", [])
            fingerprint = sha256_text("\0".join(ancestry))
            counts[fingerprint] += 1
            section_key = "@" + mark_key if mark_key else f"h/{fingerprint}/{counts[fingerprint]}"
        a, b = offset(first), offset(stop)
        body_start = offset(body)
        section = ParsedSection(section_key, label, ancestry, level, role, mark_key, a, b,
                                first, stop, body_start, sha256_text(text[body_start:b].strip()),
                                section_topics, section_aliases)
        sections.append(section)
        stack.append(section)
    return ParsedDocument(rel_path, kind, key, title, text, bom, crlf, sha256_bytes(raw),
                          topics, aliases, sections, refs, assets)


def _block_kind(line: MarkdownLine) -> str:
    if line.kind != "text":
        return line.kind
    if not line.text.strip():
        return "blank"
    if HEADING.fullmatch(line.text.removesuffix("\n")):
        return "heading"
    return "table" if "|" in line.text else "paragraph"


def semantic_blocks(text: str) -> Iterator[tuple[int, int, int, int]]:
    """Yield indivisible source and line ranges, including whitespace."""
    first = last = None
    previous = ""
    for line in scan_markdown_lines(text):
        kind = _block_kind(line)
        if first and (line.block_start or kind != previous or kind == "heading"):
            yield first.start, last.end, first.number, last.number + 1
            first = None
        first = first or line
        last, previous = line, kind
    if first:
        yield first.start, last.end, first.number, last.number + 1


def semantic_chunks(lf_text: str, sections: list[ParsedSection], target_chars: int = 20000,
                    max_chars: int = 24000) -> list[dict]:
    require(0 < target_chars <= max_chars, "分块目标必须为正且不超过上限")
    chunks = []
    # Work section by section since a marker can precede a heading without a blank line.
    for sec in sections:
        current = None
        for a, b, i, j in semantic_blocks(lf_text[sec.raw_start:sec.raw_end]):
            a, b = a + sec.raw_start, b + sec.raw_start
            i, j = i + sec.line_start, j + sec.line_start
            if current and (a - current["raw_start"] >= target_chars or
                            b - current["raw_start"] > max_chars):
                current = None
            if current is None:
                current = dict(raw_start=a, line_start=i, section_key=sec.section_key, title=sec.title)
                chunks.append(current)
            current.update(raw_end=b, line_end=j, oversized=b-current["raw_start"] > max_chars)
    for chunk in chunks:
        chunk["text"] = lf_text[chunk["raw_start"]:chunk["raw_end"]]
    return chunks


def is_redirect(path: Path) -> bool:
    try:
        info = path.lstat()
    except FileNotFoundError:
        return False
    return stat.S_ISLNK(info.st_mode) or bool(
        getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
    )


def safe_resolve(root: Path, rel_path: str) -> Path:
    parts = rel_path.replace("\\", "/").split("/")
    require(rel_path and not PureWindowsPath(rel_path).drive and all(
        part not in ("", "..") and not re.search(r'[\x00-\x1f<>:"|?*]', part)
        and (part == "." or not part.endswith((" ", "."))) and not PureWindowsPath(part).is_reserved()
        for part in parts
    ), f"不安全的相对路径 {rel_path}")
    root = Path(root).absolute()
    path = root.joinpath(*parts)
    for component in (*reversed(path.parents), path):
        require(not is_redirect(component), f"路径包含符号链接或重解析点 {component}")
    return path


@contextmanager
def writer_lock(root: Path, name: str = ".write.lock"):
    path = safe_resolve(root, ".cloud/" + name)
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("a+b") as handle:
        try:
            if os.name == "nt":
                import msvcrt
                handle.seek(0)
                msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
            else:
                import fcntl
                fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError as error:
            raise CloudError("工作区正在写入", 409) from error
        yield  # Closing the descriptor releases the lock, including on exceptions.


def atomic_write_bytes(path: Path, data: bytes, expected_raw: bytes | None = None,
                       create_only: bool = False):
    """Use under writer_lock for coordinated writers. Check external edits just before publication."""
    path = safe_resolve(path.parent, path.name)
    handle = tempfile.NamedTemporaryFile(dir=path.parent, delete=False)
    temp = Path(handle.name)
    try:
        with handle:
            handle.write(data)
            handle.flush()
            os.fsync(handle.fileno())
        if expected_raw is not None:
            try:
                current = path.read_bytes()
            except FileNotFoundError as error:
                raise CloudError("原文件已移走", 409) from error
            require(current == expected_raw, "磁盘内容已变化", 409)
        if create_only:
            try:
                os.link(temp, path)
            except FileExistsError as error:
                raise CloudError("目标文件已存在", 409) from error
        else:
            os.replace(temp, path)
    finally:
        temp.unlink(missing_ok=True)


def rewrite_transclusion_links(lf_text: str, doc_path: Path,
                               resolved_paths: dict[tuple[str, str], Path]) -> str:
    pieces = []
    pos = 0
    for line in scan_markdown_lines(lf_text):
        if line.kind != "text":
            continue
        for ref in _inline_refs(line):
            if not isinstance(ref, ParsedTransclusion):
                continue
            target = resolved_paths.get((ref.kind, ref.key))
            if target is None:
                continue
            relative = Path(os.path.relpath(target, doc_path.parent)).as_posix()
            if ref.path is not None and unquote(ref.path) == relative:
                continue
            dest = urlquote(relative, safe="/")
            if ref.path is None:
                a, b = ref.raw_start, ref.raw_end
                dest = f'[查看共享算例]({dest} "cloud:example {ref.key}")'
            else:
                a, b = ref.path_start, ref.path_end
            pieces.extend((lf_text[pos:a], dest))
            pos = b
    return "".join((*pieces, lf_text[pos:]))


def context_score(text: str, start: int, end: int, prefix: str, suffix: str) -> int:
    score = 0
    for actual, expected in ((reversed(text[max(0, start-len(prefix)):start]), reversed(prefix)),
                             (text[end:end+len(suffix)], suffix)):
        for x, y in zip(actual, expected):
            if x != y:
                break
            score += 1
    return score


def locate_quote_in_text(text: str, quote: str, prefix: str = "", suffix: str = "",
                         occurrence: int | None = None) -> tuple[str, list[dict]]:
    """Prefer matching adjacent context. occurrence is zero-based among literal occurrences."""
    matches = []
    start = text.find(quote) if quote else -1
    while start >= 0:
        end = start + len(quote)
        score = context_score(text, start, end, prefix, suffix)
        matches.append((score, dict(raw_start=start, raw_end=end)))
        start = text.find(quote, start + 1)
    if occurrence is not None:
        matches = matches[occurrence:occurrence+1] if occurrence >= 0 else []
    if not matches:
        return "missing", []
    best = max(score for score, _ in matches)
    winners = [m for score, m in matches if score == best]
    return ("ok" if len(winners) == 1 else "ambiguous"), winners
