"""Logical page hierarchy. Names, positions and parents never determine file paths."""
import re

from .database import Problem


FIELDS = {
    "create": {"title", "parent"},
    "rename": {"id", "title"},
    "move": {"id", "parent", "before"},
    "delete": {"id", "revision", "token", "parent"},
    "restore": {"id", "title", "parent"},
}


def note_id(value):
    if (not isinstance(value, str) or not re.fullmatch(r"[a-z][a-z0-9_-]{0,63}", value)
            or re.fullmatch(r"con|prn|aux|nul|com\d|lpt\d", value)):
        raise Problem(404, "笔记标识无效")
    return value


def version(db):
    return db.execute("SELECT tree_version FROM library WHERE singleton=1").fetchone()[0]


def validate(change):
    action = change.get("action")
    if (not isinstance(action, str) or action not in FIELDS
            or change.keys() != FIELDS[action] | {"action", "library", "base", "requestId"}):
        raise Problem(400, "页面操作参数无效")
    if "id" in change:
        note_id(change["id"])
    for field in ("parent", "before"):
        if change.get(field) is not None:
            note_id(change[field])
    if "title" in change:
        title = change["title"]
        if not isinstance(title, str) or not 1 <= len(title.strip()) <= 120 or not title.isprintable():
            raise Problem(400, "页面标题需为 1 至 120 个可显示字符")
    if action == "delete":
        if (type(change["revision"]) is not int or change["revision"] < 1
                or not isinstance(change["token"], str) or not re.fullmatch("[0-9a-f]{64}", change["token"])):
            raise Problem(400, "删除确认无效")


def check_target(db, change):
    """Run under the single writer lock, after resolving any previous request."""
    if change["base"] != version(db):
        raise Problem(409, "页面树已更新，请刷新页面树后重试")
    action = change["action"]
    page = change.get("id")
    parent = change.get("parent")
    if action in ("create", "restore"):
        title = change["title"].strip()
    else:
        current = db.execute("SELECT parent,title FROM active_notes WHERE id=?", (page,)).fetchone()
        if not current:
            raise Problem(404, "页面不存在")
        if action == "rename":
            parent = current["parent"]
            title = change["title"].strip()
        else:
            title = current["title"]

    if parent is not None and not db.execute("SELECT 1 FROM active_notes WHERE id=?", (parent,)).fetchone():
        raise Problem(404, "目标父页不存在")
    if action != "delete" and db.execute(
            "SELECT 1 FROM active_notes WHERE parent IS ? AND title=? AND id IS NOT ?",
            (parent, title, page)).fetchone():
        raise Problem(409, "同一层级已存在同名页面")
    if action in ("move", "delete"):
        if db.execute("""WITH RECURSIVE ancestors(id) AS (
                VALUES (?) UNION SELECT n.parent FROM active_notes n JOIN ancestors a ON n.id=a.id
            ) SELECT 1 FROM ancestors WHERE id=?""", (parent, page)).fetchone():
            raise Problem(409, "不能移动到自身或子页面下")
    if action == "move":
        before = change["before"]
        if before and (before == page or not db.execute(
                "SELECT 1 FROM active_notes WHERE id=? AND parent IS ?", (before, parent)).fetchone()):
            raise Problem(409, "目标位置不属于该层级")


def append_position(db, parent):
    return db.execute("SELECT coalesce(max(position),0)+1 FROM active_notes WHERE parent IS ?", (parent,)).fetchone()[0]


def edit_metadata(db, change):
    page = change["id"]
    if change["action"] == "rename":
        db.execute("UPDATE notes SET title=? WHERE id=?", (change["title"].strip(), page))
        return
    # Positions need only be ordered, not gap-free. A move never touches descendants.
    parent, before = change["parent"], change["before"]
    if before is None:
        position = append_position(db, parent)
    else:
        position = db.execute("SELECT position FROM active_notes WHERE id=?", (before,)).fetchone()[0]
        db.execute("""UPDATE notes SET position=position+1
                      WHERE parent IS ? AND position>=? AND deleted_at IS NULL""", (parent, position))
    db.execute("UPDATE notes SET parent=?,position=? WHERE id=?", (parent, position, page))
