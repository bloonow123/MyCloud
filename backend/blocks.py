"""Structural boundaries for supported Markdown. LF lines, zero-based, end-exclusive."""
import re


HEADING = re.compile(r" {0,3}(#{1,6})(?=[ \t]|$)")
FENCE = re.compile(r" {0,3}(`{3,}(?=[^`]*$)|~{3,})")
IMAGE = re.compile(r" {0,3}!\[(?:[^\]\\]|\\.)*\]\((?:[^()]|\([^()]*\))+\)[ \t]*")
PIPE = re.compile(r"(?<!\\)\|")
ELEMENTS = {"code": "代码块", "math": "公式块", "image": "图片", "table": "表格"}


def _cells(line):
    parts = PIPE.split(line.strip())
    if len(parts) < 2:
        return []
    if not parts[0]:
        parts.pop(0)
    if parts and not parts[-1]:
        parts.pop()
    return parts


def spans(lines):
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
            yield start, i, "code" if fence else "math"
        elif row.startswith(("    ", "\t")):
            yield start, i, "indented"
        elif IMAGE.fullmatch(row):
            yield start, i, "image"
        elif re.fullmatch(r"\$\$.+\$\$", row.strip()):
            yield start, i, "math"
        elif i < len(lines) and "|" in row and "|" in lines[i] and not HEADING.match(row):
            header, divider = _cells(row), _cells(lines[i])
            if header and len(header) == len(divider) and all(
                    re.fullmatch(r":?-+:?", cell.strip()) for cell in divider):
                i += 1
                while (i < len(lines) and PIPE.search(lines[i])
                       and not HEADING.match(lines[i]) and not FENCE.match(lines[i])):
                    i += 1
                yield start, i, "table"
            else:
                yield start, i, "plain"
        else:
            yield start, i, "plain"


class Structure:
    """Parse one revision once, even if it has many independent anchors."""

    def __init__(self, text):
        self.lines = text.split("\n")
        self.sections = {}
        self.elements = {}
        self.broken = len(self.lines)
        self.choices = []
        stack = []

        def close(level, end):
            while stack and stack[-1][0] >= level:
                _, item = stack.pop()
                while not self.lines[end - 1].strip():
                    end -= 1
                item["end"] = self.sections[item["start"]] = end

        for start, end, kind in spans(self.lines):
            row = self.lines[start]
            if kind == "broken":
                # The remaining text is inside an unterminated fence. Any
                # open enclosing sections are also ineligible as whole targets.
                self.broken = start
                self.choices = [item for item in self.choices if "end" in item]
                return
            if kind in ELEMENTS:
                label = f"{ELEMENTS[kind]} · {row.strip()[:60]}"
                self.choices.append(dict(kind="element", start=start, end=end, label=label))
                self.elements.update(dict.fromkeys(range(start, end), (start, end, kind)))
            elif kind == "plain" and (heading := HEADING.match(row)):
                level = len(heading[1])
                close(level, start)
                label = re.sub(r"\s+#+\s*$", "", row[heading.end():]).strip()[:120] or "（空标题）"
                item = dict(kind="section", start=start, label=label)
                self.choices.append(item)
                stack.append((level, item))
        close(1, len(self.lines))

    def target(self, kind, start, end):
        """Expand intersected structures, not neighbouring paragraphs or headings."""
        if kind == "page":
            return 0, len(self.lines)
        if type(start) is not int or not 0 <= start < len(self.lines):
            raise ValueError("起始行无效")
        if kind == "section":
            if start not in self.sections:
                raise ValueError("请选择完整章节的标题行")
            return start, self.sections[start]
        if kind == "element":
            if start not in self.elements:
                raise ValueError("所选行不属于完整元素")
            return self.elements[start][:2]
        if kind != "range" or type(end) is not int or not start < end <= len(self.lines):
            raise ValueError("正文范围无效")
        if end > self.broken:
            raise ValueError("代码或公式块尚未闭合")
        if start in self.elements:
            start = self.elements[start][0]
        if end - 1 in self.elements:
            end = self.elements[end - 1][1]
        return start, end


def choices(text: str) -> list[dict]:
    return Structure(text).choices


def target(text: str, kind: str, start: int, end: int) -> tuple[int, int]:
    return Structure(text).target(kind, start, end)
