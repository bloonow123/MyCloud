"""Personal judgments, verified source bindings and explicit references."""
import re
from collections import defaultdict

from . import anchors, storage, tree, visits
from .database import Problem


COMMON = {"library", "requestId", "base", "action", "id"}
PUT = COMMON | {"name", "question", "lit", "aliases", "bindings", "references"}
MERGE = COMMON | {"target", "token"}
BINDING = {"note", "anchor", "revision"}
NEW_BINDING = BINDING | {"kind", "start", "end"}
LIMIT = 128


def _version(db):
    return db.execute("SELECT point_version FROM library WHERE singleton=1").fetchone()[0]


def _identity(value):
    if not isinstance(value, str) or not storage.REQUEST.fullmatch(value):
        raise Problem(400, "知识点标识无效")
    return value


def _text(value, *, limit=500, optional=False):
    if (not isinstance(value, str) or not value.isprintable() or len(value.strip()) > limit
            or not optional and not value.strip()):
        raise Problem(400, f"请填写单行可显示文字，最多 {limit} 字")
    return value.strip()


def _resolve(store, db, keys):
    """Read each bound document once; neither scan nor retain unbound content."""
    groups = defaultdict(set)
    for note, anchor in keys:
        groups[note].add(anchor)
    result = {}
    for note, targets in groups.items():
        row = db.execute("SELECT title,revision,digest,deleted_at FROM notes WHERE id=?",
                         (tree.note_id(note),)).fetchone()
        if not row:
            raise Problem(404, "依据页面不存在")
        if row["deleted_at"] is not None:
            lines = []
        else:
            try:
                lines = anchors._lf(store._verified_body(note, row["digest"]).decode()).split("\n")
            except (Problem, UnicodeError, OSError):
                # A damaged source must never turn into evidence for a new judgment.
                lines = []
        for anchor in targets:
            kind, start, end, state = "page", 0, len(lines), "ok"
            if anchor is not None:
                item = anchors.resolve(db, note, anchor)
                if not item:
                    raise Problem(409, "局部依据不属于此页，请重新选择")
                kind, start, end, state = item["kind"], item["start"], item["end"], item["state"]
                if state == "ok" and item["revision"] != row["revision"]:
                    state = "unresolved"
            if row["deleted_at"] is not None:
                state = "deleted"
            elif state == "ok" and (end > len(lines) or not any(s.strip() for s in lines[start:end])):
                state = "missing"
            result[note, anchor] = dict(note=note, anchor=anchor, revision=row["revision"], title=row["title"],
                                        kind=kind, start=start, end=end, state=state)
    return result


def _load(store, db, pair=()):
    where = " AND id IN (?,?)" if pair else ""
    rows = db.execute("SELECT id,name,question,lit FROM points WHERE merged_into IS NULL" + where +
                      " ORDER BY rowid", pair)
    points = {r["id"]: dict(r, lit=bool(r["lit"]), aliases=[], references=[], bindings=[]) for r in rows}
    where = " WHERE point IN (?,?)" if pair else ""
    for point, alias in db.execute("SELECT point,alias FROM point_aliases" + where + " ORDER BY rowid", pair):
        points[point]["aliases"].append(alias)
    refs = " WHERE source IN (?,?)" if pair else ""
    links = db.execute("SELECT source,target,context FROM point_references" + refs + " ORDER BY rowid", pair)
    for point, target, context in links:
        points[point]["references"].append(dict(target=target, context=context))
    rows = db.execute("SELECT point,note,anchor FROM point_bindings" + where + " ORDER BY rowid", pair).fetchall()
    sources = _resolve(store, db, ((note, anchor) for _, note, anchor in rows))
    for point, note, anchor in rows:
        points[point]["bindings"].append(sources[note, anchor])
    return points


def search(store, query):
    """A short list for global search, independent of the full graph and source files."""
    needle = query.strip().casefold()
    hits = {}
    with store._session() as db:
        rows = db.execute("""SELECT p.id,p.name,p.question,p.lit,a.alias
                             FROM points p LEFT JOIN point_aliases a ON a.point=p.id
                             WHERE p.merged_into IS NULL ORDER BY p.rowid""")
        for row in rows:
            if row["id"] in hits:
                continue
            for value in (row["name"], row["question"], row["alias"]):
                if value and needle in value.casefold():
                    hits[row["id"]] = dict(id=row["id"], title=row["name"], lit=bool(row["lit"]),
                                            snippet=value if value != row["name"] else "")
                    break
            if len(hits) == 8:
                break
    return list(hits.values())


def snapshot(store):
    with store._session() as db:
        points = _load(store, db)
        stats = visits.point_stats(db)
        for key, point in points.items():
            point["visits"] = stats.get(key)
        return dict(library=store.library, version=_version(db), points=list(points.values()))


def _bind(store, db, binding):
    if (not isinstance(binding, dict) or binding.keys() not in (BINDING, NEW_BINDING)
            or type(binding["revision"]) is not int or binding["revision"] < 1):
        raise Problem(400, "知识点依据格式无效")
    note, anchor = tree.note_id(binding["note"]), binding["anchor"]
    if anchor is not None and (not isinstance(anchor, str) or not re.fullmatch("[a-f0-9]{32}", anchor)):
        raise Problem(400, "锚点标识无效")
    if "kind" in binding:
        # Register provisional anchors only in the transaction that accepts
        # their owning point; a cancelled or conflicting edit leaves no debris.
        doc = store._document(db, note)
        if doc["revision"] != binding["revision"]:
            raise Problem(409, "依据页面已更新，请重新选择")
        item = anchors.prepare_target(doc["text"], binding | {"base": doc["revision"]})
        if type(binding["end"]) is not int or (item["start"], item["end"]) != (binding["start"], binding["end"]):
            raise Problem(409, "依据范围与预览不符，请重新选择")
        existing = anchors.resolve(db, note, anchor)
        if existing != item:
            inserted = db.execute("""INSERT INTO anchors VALUES (?,?,?,?,?,?,'ok')
                                     ON CONFLICT(anchor) DO NOTHING""",
                                  (anchor, note, item["kind"], item["start"], item["end"], item["revision"]))
            if not inserted.rowcount:
                raise Problem(409, "锚点标识已占用")
    return note, anchor


def _replace(db, point, aliases, bindings, refs):
    db.execute("DELETE FROM point_aliases WHERE point=?", (point,))
    db.execute("DELETE FROM point_bindings WHERE point=?", (point,))
    db.execute("DELETE FROM point_references WHERE source=?", (point,))
    db.executemany("INSERT INTO point_aliases VALUES (?,?)", [(point, alias) for alias in aliases])
    db.executemany("INSERT INTO point_bindings VALUES (?,?,?)", [(point, *key) for key in bindings])
    db.executemany("INSERT INTO point_references VALUES (?,?,?)", [(point, *ref) for ref in refs])


def _put(store, db, data):
    point = data["id"]
    name = _text(data["name"], limit=120)
    question = _text(data["question"], optional=True)
    if type(data["lit"]) is not bool or any(not isinstance(data[k], list) or len(data[k]) > LIMIT
                                            for k in ("aliases", "bindings", "references")):
        raise Problem(400, "点亮状态或列表无效，每项列表最多 128 条")
    current = db.execute("SELECT lit,merged_into FROM points WHERE id=?", (point,)).fetchone()
    if current and current["merged_into"]:
        raise Problem(409, "该知识点已经合并，请重新读取")
    if db.execute("SELECT 1 FROM points WHERE name=? AND id<>? AND merged_into IS NULL", (name, point)).fetchone():
        raise Problem(409, "已有同名知识点")
    aliases = dict.fromkeys(_text(value) for value in data["aliases"])
    aliases.pop(name, None)
    refs = {}
    for item in data["references"]:
        if not isinstance(item, dict) or item.keys() != {"target", "context"}:
            raise Problem(400, "知识引用格式无效")
        target, context = _identity(item["target"]), _text(item["context"])
        if not db.execute("SELECT 1 FROM points WHERE id=? AND merged_into IS NULL", (target,)).fetchone():
            raise Problem(409, "引用的知识点不存在或已合并")
        if point == target and not db.execute("""SELECT 1 FROM point_references
                WHERE source=? AND target=? AND context=?""", (point, target, context)).fetchone():
            raise Problem(400, "不能新增对自身的引用")
        refs[target, context] = None

    old = {(r[0], r[1]) for r in db.execute("SELECT note,anchor FROM point_bindings WHERE point=?", (point,))}
    bindings = {_bind(store, db, b): b["revision"] for b in data["bindings"]}
    if len(bindings) != len(data["bindings"]):
        raise Problem(400, "重复的知识点依据")
    sources = _resolve(store, db, bindings)
    for key, source in sources.items():
        if source["revision"] != bindings[key] or (key not in old and source["state"] != "ok"):
            raise Problem(409, "依据已变化、为空或失效，请重新选择")
    if data["lit"] and not any(s["state"] == "ok" for s in sources.values()):
        # Source loss doesn't reverse an existing judgment. Keep its broken
        # entries visible, but never accept a new decision without evidence.
        if not (current and current["lit"] and old and old == bindings.keys()):
            raise Problem(422, "点亮需要至少一处有效的原文依据")
    db.execute("""INSERT INTO points(id,name,question,lit) VALUES (?,?,?,?)
                  ON CONFLICT(id) DO UPDATE SET name=excluded.name,question=excluded.question,lit=excluded.lit""",
               (point, name, question, data["lit"]))
    _replace(db, point, aliases, bindings, refs)
    return point


def _merge_plan(store, db, source, target):
    if source == target:
        raise Problem(400, "不能与自身合并")
    pair = _load(store, db, (source, target))
    if len(pair) != 2:
        raise Problem(409, "知识点不存在或已合并")
    old, keep = pair[source], pair[target]
    aliases = dict.fromkeys(keep["aliases"] + [old["name"], old["question"]] + old["aliases"])
    aliases.pop("", None)
    aliases.pop(keep["name"], None)
    bindings, refs, collapsed = {}, {}, []
    for p in (keep, old):
        for b in p["bindings"]:
            bindings[b["note"], b["anchor"]] = None
        for link in p["references"]:
            dest, context = link["target"], link["context"]
            if dest in pair and dest != p["id"]:
                collapsed.append(context)
            refs[target if dest == source else dest, context] = None
    if max(len(aliases), len(bindings), len(refs)) > LIMIT:
        raise Problem(422, "合并后单项列表超过 128 条，请先整理")
    incoming = db.execute("SELECT count(*) FROM point_references WHERE target=?", (source,)).fetchone()[0]
    info = dict(library=store.library, version=_version(db), id=source, target=target,
                aliases=list(aliases), bindings=len(bindings), incoming=incoming, outgoing=len(old["references"]),
                selfLinks=len(collapsed), collapsed=collapsed)
    # Point writes advance version; saves and anchor repairs can change the
    # evidence independently. Visit heartbeats are intentionally irrelevant.
    info["token"] = anchors.checksum([info, pair])
    return info, bindings, refs


def preview_merge(store, id, target):
    with store._session() as db:
        return _merge_plan(store, db, _identity(id), _identity(target))[0]


def _merge(store, db, data):
    source, target = data["id"], _identity(data["target"])
    info, bindings, refs = _merge_plan(store, db, source, target)
    if data["token"] != info["token"]:
        raise Problem(409, "合并影响已变化，请重新核对")
    _replace(db, source, [], [], [])
    _replace(db, target, info["aliases"], bindings, refs)
    # Only references from other points remain. Coalesce identical contexts
    # if the same point already referenced both of the merged points.
    db.execute("""INSERT INTO point_references SELECT source,?,context FROM point_references WHERE target=?
                  ON CONFLICT(source,target,context) DO NOTHING""", (target, source))
    db.execute("DELETE FROM point_references WHERE target=?", (source,))
    visits.merge_points(db, source, target)
    db.execute("UPDATE points SET merged_into=? WHERE id=? OR merged_into=?", (target, source, source))
    return target


def submit(store, data):
    request, base = store._request(data)
    action = data.get("action")
    if (action not in ("put", "merge") or data.keys() != (PUT if action == "put" else MERGE)):
        raise Problem(400, "知识点操作格式无效")
    _identity(data["id"])
    try:
        fingerprint = anchors.checksum(["points", data])
    except (UnicodeError, RecursionError) as exc:
        raise Problem(400, "知识点操作格式无效") from exc
    with store._session(write=True) as db, db:
        previous = store._previous(db, request, fingerprint)
        if previous:
            return store._receipt(previous)
        if base != _version(db):
            raise Problem(409, "知识点已有新版本，请重新核对")
        result = _put(store, db, data) if action == "put" else _merge(store, db, data)
        db.execute("UPDATE library SET point_version=?", (base + 1,))
        db.execute("""INSERT INTO operations(request,fingerprint,action,point,point_version)
                      VALUES (?,?,?,?,?)""", (request, fingerprint, action, result, base + 1))
        return store._receipt(store._previous(db, request, fingerprint))
