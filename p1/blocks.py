"""Structural boundaries for the P1 Markdown subset. Lines are LF, zero-based, end-exclusive."""
import re


HEADING = re.compile(r" {0,3}(#{1,6})(?=[ \t]|$)")
FENCE = re.compile(r" {0,3}(`{3,}(?=[^`]*$)|~{3,})")
IMAGE = re.compile(r" {0,3}!\[(?:[^\]\\]|\\.)*\]\((?:[^()]|\([^()]*\))+\)[ \t]*")
PIPE = re.compile(r"(?<!\\)\|")


def _cells(line):
    parts = PIPE.split(line.strip())
    if len(parts) < 2:
        return []
    if not parts[0]:
        parts.pop(0)
    if parts and not parts[-1]:
        parts.pop()
    return parts


def _blocks(lines):
    """Visit disjoint spans so a fence also shields apparent tables and headings."""
    i = 0
    while i < len(lines):
        row = lines[i]
        start = i
        i += 1
        fence = FENCE.match(row)
        if fence or row.strip() == "$$":
            if fence:
                marker = fence[1]
                closing = re.compile(r" {0,3}" + marker + marker[0] + r"*[ \t]*")
            else:
                closing = re.compile(r"[ \t]*\$\$[ \t]*")
            while i < len(lines) and not closing.fullmatch(lines[i]):
                i += 1
            if i == len(lines):
                yield start, i, "broken"
                return
            i += 1
            yield start, i, "element"
        elif row.startswith(("    ", "\t")):
            yield start, i, "indented"
        elif IMAGE.fullmatch(row) or re.fullmatch(r"\$\$.+\$\$", row.strip()):
            yield start, i, "element"
        elif i < len(lines) and "|" in row and "|" in lines[i] and not HEADING.match(row):
            header, divider = _cells(row), _cells(lines[i])
            if header and len(header) == len(divider) and all(
                    re.fullmatch(r":?-+:?", cell.strip()) for cell in divider):
                i += 1
                while (i < len(lines) and PIPE.search(lines[i])
                       and not HEADING.match(lines[i]) and not FENCE.match(lines[i])):
                    i += 1
                yield start, i, "element"
            else:
                yield start, i, "plain"
        else:
            yield start, i, "plain"


def plain_lines(text: str) -> set[int]:
    """Only these rows can contain stand-alone P1 references or anchor comments."""
    return {i for i, _, kind in _blocks(text.split("\n")) if kind == "plain"}


def target(text: str, kind: str, start: int, end: int) -> tuple[int, int]:
    """Resolve a view on this revision, never an identity across revisions."""
    lines = text.split("\n")
    if kind == "page":
        return 0, len(lines)
    if kind not in ("section", "element", "range") or type(start) is not int or not 0 <= start < len(lines):
        raise ValueError("目标类型或起始行无效")
    if kind == "range" and (type(end) is not int or not start < end <= len(lines)):
        raise ValueError("正文范围无效")

    for first, stop, block in _blocks(lines):
        if stop <= start:
            continue
        if kind == "range" and first >= end:
            break
        if block == "broken":
            raise ValueError("代码或公式块尚未闭合")
        if kind == "element":
            if block != "element":
                raise ValueError("所选行不属于完整元素")
            return first, stop
        if kind == "range":
            start = min(first, start)
            end = max(stop, end)
            continue
        heading = HEADING.match(lines[first]) if block == "plain" else None
        if first <= start:
            if not heading:
                raise ValueError("章节必须从标题行开始")
            level = len(heading[1])
            end = len(lines)
        elif heading and len(heading[1]) <= level:
            end = first
            break
    if kind == "section":
        while not lines[end - 1].strip():
            end -= 1
    return start, end
