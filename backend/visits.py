"""Estimated foreground reading time, aggregated by page or point and UTC+08 day."""
from datetime import datetime, timedelta, timezone
import time

from .database import Problem
from .storage import REQUEST, Store
from .tree import note_id


LOCAL = timezone(timedelta(hours=8))
MERGE_MS = 5 * 60_000
CURSOR_TTL_MS = 12 * 60 * 60_000


def _stamp(ms):
    return datetime.fromtimestamp(ms / 1000, LOCAL).isoformat(" ", timespec="milliseconds")[:-6]


def _add(db, table, key, subject, start, end, entries):
    db.execute(f"""INSERT INTO {table} VALUES (?,?,?,?,?,?)
                   ON CONFLICT({key},day) DO UPDATE SET
                       last_ms = excluded.last_ms,
                       entries = entries + excluded.entries,
                       duration_ms = duration_ms + excluded.duration_ms""",
               (subject, _stamp(start)[:10], start, end, entries, end - start))


def record(store: Store, data: dict):
    if data.get("library") != store.library:
        raise Problem(409, "工作区不匹配")
    kind = data.get("kind", "page")
    subject = data.get("id")
    if kind == "page":
        note_id(subject)
        table, key = "page_visits", "note"
    elif kind == "point":
        if not isinstance(subject, str) or not REQUEST.fullmatch(subject):
            raise Problem(400, "知识点标识无效")
        table, key = "point_visits", "point"
    else:
        raise Problem(400, "访问对象类型无效")
    source, sequence, elapsed = data.get("source"), data.get("sequence"), data.get("elapsedMs")
    if (not isinstance(source, str) or not REQUEST.fullmatch(source)
            or type(sequence) is not int or not 1 <= sequence <= 2**53 - 1
            or type(elapsed) is not int or not 1 <= elapsed <= 60_000):
        raise Problem(400, "访问记录格式无效")

    with store._session(write=True) as db, db:
        if kind == "page":
            if not db.execute("SELECT 1 FROM active_notes WHERE id=?", (subject,)).fetchone():
                raise Problem(404, "页面不存在")
        elif not db.execute("SELECT 1 FROM points WHERE id=? AND merged_into IS NULL", (subject,)).fetchone():
            raise Problem(404, "知识点不存在或已合并")
        end = time.time_ns() // 1_000_000
        # A delayed packet may lose a little time, never add an interval twice.
        updated = db.execute("""INSERT INTO visit_sources VALUES (?,?,?)
                                ON CONFLICT(source) DO UPDATE SET
                                    sequence = excluded.sequence, updated_ms = excluded.updated_ms
                                WHERE excluded.sequence > sequence""", (source, sequence, end))
        if not updated.rowcount:
            return
        db.execute("DELETE FROM visit_sources WHERE updated_ms < ?", (end - CURSOR_TTL_MS,))
        last = db.execute(f"SELECT last_ms FROM {table} WHERE {key}=? ORDER BY day DESC LIMIT 1",
                          (subject,)).fetchone()
        # Device clocks are not authoritative. Estimate the interval backwards
        # from receipt, truncating overlap with the last report for this object.
        start = max(end - elapsed, last[0]) if last else end - elapsed
        if start >= end:
            return
        entries = int(not last or start - last[0] >= MERGE_MS)
        midnight = end - (end + 8 * 3_600_000) % 86_400_000
        if start < midnight < end:
            _add(db, table, key, subject, start, midnight, entries)
            start, entries = midnight, 0
        _add(db, table, key, subject, start, end, entries)


def merge_points(db, source, target):
    """Move the original daily totals in the same transaction as the point merge."""
    db.execute("""INSERT INTO point_visits
                  SELECT ?,day,first_ms,last_ms,entries,duration_ms FROM point_visits WHERE point=?
                  ON CONFLICT(point,day) DO UPDATE SET
                      first_ms = min(first_ms, excluded.first_ms),
                      last_ms = max(last_ms, excluded.last_ms),
                      entries = entries + excluded.entries,
                      duration_ms = duration_ms + excluded.duration_ms""", (target, source))
    db.execute("DELETE FROM point_visits WHERE point=?", (source,))


def _summary(row):
    return dict(firstAt=_stamp(row["first_ms"]), lastAt=_stamp(row["last_ms"]),
                count=row["entries"], seconds=row["duration_ms"] // 1000)


def point_stats(db):
    rows = db.execute("""SELECT point, min(first_ms) AS first_ms, max(last_ms) AS last_ms,
                                sum(entries) AS entries, sum(duration_ms) AS duration_ms
                         FROM point_visits GROUP BY point""")
    return {row["point"]: _summary(row) for row in rows}


def recent(store: Store):
    with store._session() as db:
        rows = db.execute("""SELECT n.id, n.title, min(v.first_ms) AS first_ms, max(v.last_ms) AS last_ms,
                                    sum(v.entries) AS entries, sum(v.duration_ms) AS duration_ms
                             FROM page_visits v JOIN active_notes n ON n.id=v.note
                             GROUP BY n.id ORDER BY last_ms DESC,n.id LIMIT 20""")
        return dict(library=store.library, results=[
            dict(id=row["id"], title=row["title"], **_summary(row))
            for row in rows
        ])
