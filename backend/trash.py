"""Tree-only removal and restoration. No Markdown or asset is moved or unlinked."""
from datetime import datetime, timedelta, timezone

from . import anchors, references, tree
from .database import Problem


def preview(store, db, note):
    page = db.execute("SELECT id,title,revision FROM active_notes WHERE id=?", (tree.note_id(note),)).fetchone()
    if not page:
        raise Problem(404, "页面不存在")
    children = db.execute("SELECT id,title FROM active_notes WHERE parent=? ORDER BY position,id", (note,))
    result = dict(page, library=store.library, treeVersion=tree.version(db),
                  children=[dict(row) for row in children],
                  backlinks=references.backlinks(store, db, note) + references.point_links(db, note))
    homes = db.execute("""SELECT id,name AS title FROM points
                          WHERE home=? AND merged_into IS NULL ORDER BY id""", (note,))
    result["backlinks"].extend(dict(row, point=True, home=True, anchor=None) for row in homes)
    # A repaired anchor can start resolving again without a Markdown revision.
    linked = {item["anchor"] for item in result["backlinks"] if item["anchor"]}
    targets = [anchors.resolve(db, note, key) for key in sorted(linked)]
    return result | dict(token=anchors.checksum([result, targets]))


def delete(store, db, change):
    note, parent = change["id"], change["parent"]
    current = preview(store, db, note)
    if current["revision"] != change["revision"] or current["token"] != change["token"]:
        raise Problem(409, "页面或引用影响已变化，请重新核对后再删除")
    # The disappearing title is available for a promoted child, not a conflict.
    if db.execute("""SELECT 1 FROM active_notes c JOIN active_notes s ON c.title=s.title
                     WHERE c.parent=? AND s.parent IS ? AND s.id<>? LIMIT 1""", (note, parent, note)).fetchone():
        raise Problem(409, "安置子页的层级已存在同名页面，请先改名或选择其他位置")
    stamp = datetime.now(timezone(timedelta(hours=8))).isoformat(" ", timespec="milliseconds")[:-6]
    db.execute("UPDATE notes SET deleted_at=? WHERE id=?", (stamp, note))
    position = tree.append_position(db, parent)
    db.executemany("UPDATE notes SET parent=?,position=? WHERE id=?",
                   [(parent, i, child["id"]) for i, child in enumerate(current["children"], position)])


def restore(store, db, change):
    note, parent = change["id"], change["parent"]
    row = db.execute("SELECT digest FROM notes WHERE id=? AND deleted_at IS NOT NULL", (note,)).fetchone()
    if not row:
        raise Problem(404, "回收站中没有此页面")
    store._verified_body(note, row["digest"])
    # A pre-deletion draft must not silently replace the restored document.
    db.execute("""UPDATE notes SET title=?,parent=?,position=?,deleted_at=NULL,revision=revision+1
                  WHERE id=?""", (change["title"].strip(), parent, tree.append_position(db, parent), note))
    db.execute("UPDATE anchors SET revision=revision+1 WHERE note=? AND state='ok'", (note,))
