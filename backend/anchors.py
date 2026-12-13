"""Implicit identities for selected source lines; ordinary Markdown stays unmarked."""
from hashlib import sha256
import json
import re

from . import blocks
from .database import Problem


class Impact(Problem):
    def __init__(self, token, items):
        super().__init__(412, "这次保存会使部分引用失效或需要重新定位，请确认影响范围")
        self.token = token
        self.items = items


def _lf(text):
    return text.replace("\r\n", "\n").replace("\r", "\n")


def resolve(db, note, anchor):
    row = db.execute("""SELECT anchor,kind,start_line AS start,stop_line AS end,revision,state
                        FROM anchors WHERE note=? AND anchor=?""", (note, anchor)).fetchone()
    return dict(row) if row else None


def prepare_target(text, data):
    """Resolve a proposed binding against verified Markdown, without writing."""
    anchor, base, kind = data.get("anchor"), data.get("base"), data.get("kind")
    if (not isinstance(anchor, str) or not re.fullmatch("[a-f0-9]{32}", anchor)
            or type(base) is not int
            or kind not in ("section", "element", "range")):
        raise Problem(400, "锚点参数无效")
    text = _lf(text)
    try:
        start, end = blocks.target(text, kind, data.get("start"), data.get("end"))
    except ValueError as exc:
        raise Problem(400, str(exc)) from exc
    if not any(line.strip() for line in text.split("\n")[start:end]):
        raise Problem(400, "不能绑定空白范围")
    return dict(anchor=anchor, kind=kind, start=start, end=end, revision=base, state="ok")


def bind(store, note, data):
    """Idempotent by anchor ID and source revision, independent of any draft."""
    if not isinstance(data, dict) or data.get("library") != store.library:
        raise Problem(409, "知识库已切换")
    anchor = data.get("anchor")
    base = data.get("base")
    kind = data.get("kind")
    repair = data.get("repair", False)
    if type(repair) is not bool or type(base) is not int:
        raise Problem(400, "锚点参数无效")
    with store._session(write=True) as db:
        doc = store._document(db, note)
        if doc["revision"] != base:
            raise Problem(409, "来源已更新，请重新选择范围")
        target = prepare_target(doc["text"], data)
        start, end = target["start"], target["end"]
        existing = resolve(db, note, anchor)
        if existing != target:
            if repair and not existing:
                raise Problem(404, "找不到可重新定位的锚点")
            if repair and existing["state"] == "ok":
                raise Problem(409, "锚点已定位，请重新读取来源")
            with db:
                if repair:
                    db.execute("""UPDATE anchors SET kind=?,start_line=?,stop_line=?,revision=?,state='ok'
                                  WHERE anchor=?""", (kind, start, end, base, anchor))
                else:
                    result = db.execute("""INSERT INTO anchors VALUES (?,?,?,?,?,?,'ok')
                                           ON CONFLICT(anchor) DO NOTHING""",
                                        (anchor, note, kind, start, end, base))
                    if not result.rowcount:
                        raise Problem(409, "锚点标识已占用")
        return dict(library=store.library, id=note, **target)


def checksum(value):
    return sha256(json.dumps(value, sort_keys=True, ensure_ascii=False).encode()).hexdigest()


def intent(payload):
    """The same final text can arise by deleting different copies of a passage."""
    edits = payload.get("edits")
    token = payload.get("confirmation")
    if "confirmation" in payload and (not isinstance(token, str) or not re.fullmatch("[a-f0-9]{64}", token)):
        raise Problem(400, "无效的影响确认")
    if "edits" not in payload:
        return None
    if not isinstance(edits, list):
        raise Problem(400, "编辑记录无效")
    for edit in edits:
        if (not isinstance(edit, dict) or edit.keys() != {"from", "to", "insert"}
                or type(edit["from"]) is not int or type(edit["to"]) is not int
                or not isinstance(edit["insert"], str) or "\r" in edit["insert"]):
            raise Problem(400, "编辑记录格式无效")
    try:
        return checksum(edits)
    except UnicodeError as exc:
        raise Problem(400, "编辑记录含无效字符") from exc


def _verified_edits(old, new, edits):
    """Check all old-coordinate UTF-16 splices before mapping Python character offsets."""
    raw = old.encode("utf-16-le")
    result, chunks = [], []
    offset = position = 0
    try:
        for edit in edits:
            first, stop, insert = 2 * edit["from"], 2 * edit["to"], edit["insert"]
            if not offset <= first <= stop <= len(raw):
                raise Problem(400, "编辑区间越界或重叠")
            kept = raw[offset:first].decode("utf-16-le")
            position += len(kept)
            end = position + len(raw[first:stop].decode("utf-16-le"))
            result.append((position, end, insert))
            chunks.extend((kept, insert))
            offset, position = stop, end
        chunks.append(raw[offset:].decode("utf-16-le"))
    except UnicodeError as exc:
        raise Problem(400, "编辑区间拆开了字符") from exc
    if "".join(chunks) != new:
        raise Problem(400, "编辑记录与提交的正文不一致")
    return result


def check_range(structure, binding):
    start, end = binding["start_line"], binding["stop_line"]
    try:
        if structure.target(binding["kind"], start, end) != (start, end):
            raise ValueError()
    except ValueError as exc:
        raise Problem(503, "锚点的原始范围无法核实") from exc


def _follow(before, after, new, binding, edits):
    """Map ordinary content as a span; let complete structures grow after reparse."""
    check_range(before, binding)
    start, end = binding["start_line"], binding["stop_line"]
    lines = before.lines
    kind = binding["kind"]
    if edits is None:
        return "unresolved", start, end
    a = sum(len(line) + 1 for line in lines[:start])
    excerpt = "\n".join(lines[start:end])
    b = a + len(excerpt)
    # Right to left: each yet-unprocessed splice still uses the original offsets.
    for i, j, insert in reversed(edits):
        delta = len(insert) - (j - i)
        if i == j == a:
            a += insert.rfind("\n") + 1
            b += delta
        elif i == j == b:
            b += len(insert.partition("\n")[0])
        elif j <= a:
            a += delta
            b += delta
        elif i >= b:
            continue
        elif i <= a and j >= b:
            # A surviving duplicate is not evidence of a move.
            state = "unresolved" if insert or excerpt in new else "missing"
            return state, start, end
        elif i < a or j > b:
            return "unresolved", start, end
        elif kind == "section" and i == a and j >= a + len(lines[start]):
            return "unresolved", start, end
        else:
            b += delta

    if (a and new[a-1] != "\n") or (b < len(new) and new[b] != "\n"):
        return "unresolved", start, end
    if not new[a:b].strip():
        return "missing", start, end
    first, stop = new.count("\n", 0, a), new.count("\n", 0, b) + 1
    try:
        left, right = after.target(kind, first, stop)
    except ValueError:
        return "unresolved", start, end
    if left != first or right < stop:
        return "unresolved", start, end
    if kind == "element" and before.elements[start][2] != after.elements[first][2]:
        return "unresolved", start, end
    if kind == "range" and right > stop:
        # A range ending inside an expanding table follows the whole table.
        # An unrelated paragraph turning into part of a block is ambiguous.
        prior = before.elements.get(end - 1)
        if not prior or prior[2] != after.elements[stop - 1][2]:
            return "unresolved", start, end
    return "ok", left, right


def plan(store, db, note, old, payload, fingerprint):
    """Plan only while holding the writer lock; no write until impact is confirmed."""
    old, new = _lf(old), _lf(payload["text"])
    edits = _verified_edits(old, new, payload["edits"]) if "edits" in payload else ([] if old == new else None)
    bindings = db.execute("SELECT * FROM anchors WHERE note=? AND state='ok' ORDER BY anchor", (note,)).fetchall()
    cleared = bool(old.strip()) and not new.strip()
    if not bindings and not cleared:
        return []
    before = blocks.Structure(old)
    after = before if new == old else blocks.Structure(new)
    changes = []
    damaged = set()
    for binding in bindings:
        if binding["revision"] != payload["base"]:
            raise Problem(503, "锚点与正文版本不一致")
        state, start, end = _follow(before, after, new, binding, edits)
        changes.append([binding["anchor"], state, start, end])
        if state != "ok":
            damaged.add(binding["anchor"])

    if damaged or cleared:
        from .references import backlinks, point_links
        items = [item for item in backlinks(store, db, note) if item["anchor"] in damaged] if damaged else []
        items.extend(item for item in point_links(db, note)
                     if item["anchor"] in damaged or (cleared and item["anchor"] is None))
        if items:
            token = checksum([store.library, fingerprint, changes, items])
            if payload.get("confirmation") != token:
                raise Impact(token, items)
    return changes


def apply(db, note, revision, changes):
    """Commit coordinates and the published revision in the same transaction."""
    for anchor, state, start, end in changes:
        result = db.execute("""UPDATE anchors SET state=?,start_line=?,stop_line=?,revision=?
                               WHERE note=? AND anchor=? AND state='ok' AND revision=?""",
                            (state, start, end, revision if state == "ok" else revision - 1,
                             note, anchor, revision - 1))
        if not result.rowcount:
            raise Problem(503, "保存的锚点计划与原绑定不符")
