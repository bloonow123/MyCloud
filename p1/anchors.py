"""P1: compare an explicit pair of Markdown comments with a sidecar range.

A binding belongs to one source revision. Offsets in a splice count Unicode
code points; stored line ranges use zero-based, half-open boundaries.
"""
from dataclasses import dataclass

from blocks import plain_lines, target


OPEN = "<!-- mc:midpoint -->"
CLOSE = "<!-- /mc:midpoint -->"


@dataclass(frozen=True)
class Binding:
    state: str
    start: int | None = None
    end: int | None = None

    def excerpt(self, text):
        return "\n".join(text.split("\n")[self.start:self.end]) if self.state == "ok" else ""


UNRESOLVED = Binding("unresolved")
MISSING = Binding("missing")


def checked_span(text, kind, first, stop):
    if first >= stop or not any(s.strip() for s in text.split("\n")[first:stop]):
        return MISSING
    try:
        start, end = target(text, kind, first, stop)
    except ValueError:
        return UNRESOLVED
    # Do not silently absorb an adjacent element when an edit breaks a boundary.
    if start != first or (kind == "range" and end != stop):
        return UNRESOLVED
    return Binding("ok", start, end)


def explicit(text, kind):
    lines = text.split("\n")
    ordinary = plain_lines(text)
    starts = [i for i in ordinary if lines[i] == OPEN]
    stops = [i for i in ordinary if lines[i] == CLOSE]
    if not starts and not stops:
        return MISSING
    if len(starts) != 1 or len(stops) != 1 or starts[0] >= stops[0]:
        return UNRESOLVED
    first, stop = starts[0] + 1, stops[0]
    # Remove the closing comment before parsing section and table boundaries.
    # A closing comment must agree with the actual structure, not truncate it.
    clean = "\n".join(lines[:stop] + lines[stop + 1:])
    span = checked_span(clean, kind, first, stop)
    if span.state == "ok" and span.end != stop:
        return UNRESOLVED
    return span


@dataclass(frozen=True)
class Edit:
    start: int
    stop: int
    insert: str

    def apply(self, text):
        if (type(self.start) is not int or type(self.stop) is not int or
                not 0 <= self.start <= self.stop <= len(text) or not isinstance(self.insert, str)):
            raise ValueError("编辑范围无效")
        return text[:self.start] + self.insert + text[self.stop:]


def implicit(old, kind, previous, new, edits=None):
    if previous.state != "ok":
        return previous
    if edits is None:
        # Even a unique match in the new text can be a surviving copy.
        # Two different edit histories can produce identical before/after files.
        return previous if old == new else UNRESOLVED

    # Keep a character interval during a batch so an intermediate line break
    # or incomplete formula need not be a valid standalone Markdown document.
    lines = old.split("\n")
    a = sum(len(s) + 1 for s in lines[:previous.start])
    b = a + len(previous.excerpt(old))
    text, state = old, "ok"
    for edit in edits:
        changed = edit.apply(text)
        i, j = edit.start, edit.stop
        delta = len(changed) - len(text)
        if state == "ok" and changed != text:
            if i == j == a:
                a += edit.insert.rfind("\n") + 1
                b += delta
            elif i == j == b:
                b += len(edit.insert.partition("\n")[0])
            elif j <= a:
                a += delta
                b += delta
            elif i >= b:
                pass
            elif i <= a and j >= b:
                # A delete + unrelated paste isn't evidence of a move.
                state = "unresolved" if edit.insert else "missing"
            elif i < a or j > b:
                state = "unresolved"
            else:
                b += delta
        text = changed
    if text != new:
        raise ValueError("编辑记录与正文不一致")
    if state != "ok":
        return UNRESOLVED if state == "unresolved" or previous.excerpt(old) in new else MISSING
    if (a and text[a-1] != "\n") or (b < len(text) and text[b] != "\n"):
        return UNRESOLVED
    first, stop = text.count("\n", 0, a), text.count("\n", 0, b) + 1
    span = checked_span(text, kind, first, stop)
    if span.state == "ok" and span.end < stop:
        return UNRESOLVED
    return span
