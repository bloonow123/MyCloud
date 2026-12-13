"""Extract one saved section, publishing its child before linking the source."""
from dataclasses import replace
from hashlib import sha256
import json
import re
from uuid import uuid4

from . import anchors, blocks, references, storage, tree
from .database import Problem, checked, sync_dir


def _dependencies(store, db, info, lines, child, revised):
    # Reparse both outputs: removing surrounding context can activate an inert
    # image or embed, or leave the new link hidden inside a comment.
    start, end = info["start"], info["end"]
    before, moved, after = [], [], []
    images = set()
    for link in references._tokens(lines):
        if link.image:
            images.add(link.image)
        if link.line < start:
            before.append(link)
        elif link.line < end:
            moved.append(replace(link, line=link.line - start))
        else:
            after.append(replace(link, line=link.line - (end - start - 1)))
    expected = before + [references._Reference(start, note=child)] + after
    # A synthetic last line must remain visible. Otherwise a heading inside
    # an open HTML comment could silently end the chapter in mid-comment.
    probe = lines[start:end] + ["[boundary](boundary.md)"]
    if (expected != list(references._tokens(references._lines(revised)))
            or moved + [references._Reference(end - start, note="boundary")] != list(references._tokens(probe))):
        raise Problem(422, "提取会改变链接、嵌入或图片的含义，请检查章节边界")

    targets = []
    expansion = references._Expansion(store, db)
    for link in moved:
        if link.image:
            continue
        if not link.note:
            raise Problem(422, "章节含无法核实的图片，请先转为受管图片")
        if link.embed:
            result = expansion.expand(link.note, link.anchor, ((info["id"], None),))
            if result["state"] != "ok":
                raise Problem(422, "章节嵌入不完整或依赖原页，请先检查嵌入")
            targets.append(anchors.checksum(result))
        else:
            target = db.execute("SELECT revision FROM active_notes WHERE id=?", (link.note,)).fetchone()
            binding = anchors.resolve(db, link.note, link.anchor) if link.anchor else None
            if not target or (link.anchor and (not binding or binding["state"] != "ok"
                                               or binding["revision"] != target["revision"])):
                raise Problem(422, "章节含无法定位的页面链接，请先检查目标")
            targets.append([target["revision"], binding])
    for name in images:
        try:
            store._image(db, name)
        except (Problem, OSError) as exc:
            raise Problem(422, "原页图片缺失或校验失败，请先修复") from exc
    return targets, sorted(images | expansion.images)


def _mapping(store, db, info, text, revised, prefix, excerpt, link):
    note, start, end = info["id"], info["start"], info["end"]
    # Replacing a heading with a paragraph can extend the previous section.
    # Only allow anchors that keep identifying exactly their old lines.
    expected = []
    for row in db.execute("SELECT * FROM anchors WHERE note=? AND state='ok' ORDER BY anchor", (note,)):
        first, stop = row["start_line"], row["stop_line"]
        if first < end and stop > start:
            raise Problem(422, "提取范围与原页的局部锚点重叠，不能自动转移或截断引用")
        shift = end - start - 1 if first >= end else 0
        expected.append([row["anchor"], "ok", first - shift, stop - shift])
    known = {item[0] for item in expected}
    if any(item["anchor"] and item["anchor"] not in known for item in info["backlinks"]):
        raise Problem(422, "原页存在无法定位的局部引用，请先修复")

    first = len(anchors._lf(prefix).encode("utf-16-le")) // 2
    stop = first + len(anchors._lf(excerpt).encode("utf-16-le")) // 2
    payload = dict(base=info["revision"], text=revised, edits=[{"from": first, "to": stop, "insert": link}])
    try:
        actual = anchors.plan(store, db, note, text, payload, None)
    except anchors.Impact as exc:
        raise Problem(422, "提取会使其他局部引用失效") from exc
    if actual != expected:
        raise Problem(422, "提取会改变其他局部锚点的范围，不能自动调整")
    return actual


def _prepare(store, db, note, start, *, change=None, child="preview"):
    row, body = store._current(db, note)
    if change and row["revision"] != change["revision"]:
        raise Problem(409, "原页已更新，请重新预览")
    text = body.decode()
    structure = blocks.Structure(anchors._lf(text))
    try:
        _, end = structure.target("section", start, None)
    except ValueError as exc:
        raise Problem(400, str(exc)) from exc
    label = next(item["label"] for item in structure.choices if item["start"] == start)
    title = db.execute("SELECT title FROM active_notes WHERE id=?", (note,)).fetchone()[0]
    info = dict(library=store.library, treeVersion=tree.version(db), id=note, title=title,
                revision=row["revision"], start=start, end=end, label=label,
                backlinks=references.backlinks(store, db, note) + references.point_links(db, note),
                blocked=None)

    # Boundaries are LF line numbers. Keep the original bytes inside the
    # section and the separator after it, including mixed CRLF/LF documents.
    pieces = re.split(r"(\r\n?|\n)", text)
    prefix = "".join(pieces[:2 * start])
    excerpt = "".join(pieces[2 * start:2 * end - 1])
    name = change["title"].strip() if change else "章节"
    escaped = re.sub(r"([\\[\]`*_~<>&$|])", r"\\\1", name)
    link = f"[{escaped}]({child}.md)"
    revised = prefix + link + "".join(pieces[2 * end - 1:])
    plan = dict(old=row["digest"])
    targets = []
    try:
        plan["anchors"] = _mapping(store, db, info, text, revised, prefix, excerpt, link)
        targets, plan["images"] = _dependencies(store, db, info, structure.lines, child, revised)
    except Problem as exc:
        if exc.status != 422:
            raise
        info["blocked"] = str(exc)
    info["token"] = anchors.checksum([info, plan, targets])
    return info, plan, revised.encode(), excerpt.encode()


def preview(store, note, start):
    with store._session() as db:
        return _prepare(store, db, note, start)[0]


def _validate(store, change):
    store._request(change)
    if (change.keys() != {"action", "library", "base", "requestId", "id", "revision", "start", "title", "token"}
            or change["action"] != "extract" or type(change["revision"]) is not int or change["revision"] < 1
            or type(change["start"]) is not int or change["start"] < 0
            or not isinstance(change["token"], str) or not re.fullmatch("[0-9a-f]{64}", change["token"])):
        raise Problem(400, "章节提取参数无效")
    create = dict(action="create", parent=tree.note_id(change["id"]), title=change["title"],
                  base=change["base"], requestId=change["requestId"], library=store.library)
    tree.validate(create)
    return create


def _files(folder, child, plan):
    """Publication order and permitted old contents for both checks and restart."""
    note = plan["change"]["id"]
    return [(folder / f"{child}.md", plan["child"], None),
            (folder / f"{note}.md", plan["new"], plan["old"])]


def submit(store, change):
    create = _validate(store, change)
    request, note = change["requestId"], change["id"]
    fingerprint = storage._tree_fingerprint(change)
    child = storage._created_id(fingerprint)
    folder = store.root / "notes"
    with store._session(write=True) as db:
        previous = store._previous(db, request, fingerprint)
        if previous:
            return store._receipt(previous)
        tree.check_target(db, create)
        if (checked(folder / f"{child}.md").exists()
                or db.execute("SELECT 1 FROM notes WHERE id=?", (child,)).fetchone()):
            raise Problem(409, "新页面路径已被占用")
        info, plan, revised, excerpt = _prepare(store, db, note, change["start"], change=change, child=child)
        if info["token"] != change["token"]:
            raise Problem(409, "提取范围或引用影响已变化，请重新预览")
        if info["blocked"]:
            raise Problem(422, info["blocked"])

        batch = uuid4().hex
        storage._write(folder / f".{batch}-{child}.md", excerpt)
        storage._write(folder / f".{batch}-{note}.md", revised)
        sync_dir(folder)
        plan.update(change=change, batch=batch, new=sha256(revised).hexdigest(), child=sha256(excerpt).hexdigest())
        # A failed check here leaves no accepted request that would prevent
        # reopening the library. Publication checks again after acceptance.
        for target, expected, old in _files(folder, child, plan):
            if storage._publication_stage(target, batch, expected, old) is None:
                raise Problem(409, "提取的目标文件已被外部修改")
        plan["seal"] = anchors.checksum([request, fingerprint, plan])
        with db:
            db.execute("""INSERT INTO operations(request,fingerprint,action,tree_version,pending)
                          VALUES (?,?,'extract',?,?)""", (request, fingerprint, change["base"] + 1, json.dumps(plan)))
        finish(store, db, store._previous(db, request, fingerprint))
        return store._receipt(store._previous(db, request, fingerprint))


def finish(store, db, row):
    """A sealed intent contains every fact needed after either file has changed."""
    request, fingerprint = row["request"], row["fingerprint"]
    child = storage._created_id(fingerprint)
    folder = store.root / "notes"
    try:
        plan = json.loads(row["pending"])
        if not isinstance(plan, dict) or plan.pop("seal") != anchors.checksum([request, fingerprint, plan]):
            raise ValueError()
        change = plan["change"]
        tree.check_target(db, _validate(store, change))
        note = change["id"]
        base = db.execute("SELECT revision,digest FROM active_notes WHERE id=?", (note,)).fetchone()
        if (request != change["requestId"] or row["tree_version"] != change["base"] + 1
                or fingerprint != storage._tree_fingerprint(change) or row["note"] is not None
                or not base or base["revision"] != change["revision"] or base["digest"] != plan["old"]
                or db.execute("SELECT 1 FROM notes WHERE id=?", (child,)).fetchone()
                or not all(re.fullmatch("[0-9a-f]{64}", plan[k]) for k in ("child", "new"))
                or not re.fullmatch("[0-9a-f]{32}", plan["batch"])):
            raise ValueError()
        for name in plan["images"]:
            store._image(db, name)
        # Check both sides before advancing either. A third version of the
        # source must also preserve the still-unpublished child and its stage.
        files = _files(folder, child, plan)
        for target, expected, old in files:
            storage._publication_stage(target, plan["batch"], expected, old)
    except (Problem, KeyError, ValueError, TypeError, RecursionError, OSError) as exc:
        raise Problem(503, "无法核实未完成的提取，文件已保留") from exc

    for target, expected, old in files:
        storage._publish(target, plan["batch"], expected, old)
    with db:
        db.execute("""INSERT INTO notes(id,title,parent,position,revision,digest)
                      VALUES (?,?,?,?,1,?)""", (child, change["title"].strip(), note,
                                               tree.append_position(db, note), plan["child"]))
        db.execute("UPDATE notes SET revision=revision+1,digest=? WHERE id=?", (plan["new"], note))
        anchors.apply(db, note, change["revision"] + 1, plan["anchors"])
        db.execute("UPDATE library SET tree_version=?", (row["tree_version"],))
        db.execute("UPDATE operations SET note=?,pending=NULL WHERE request=?", (child, request))
