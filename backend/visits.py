"""Estimated foreground reading time, aggregated by page and UTC+08 day."""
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


def _add(db, note, start, end, entries):
    db.execute("""INSERT INTO page_visits VALUES (?,?,?,?,?,?)
                  ON CONFLICT(note,day) DO UPDATE SET
                      last_ms = excluded.last_ms,
                      entries = entries + excluded.entries,
                      duration_ms = duration_ms + excluded.duration_ms""",
               (note, _stamp(start)[:10], start, end, entries, end - start))


def record(store: Store, data: dict):
    if data.get("library") != store.library:
        raise Problem(409, "工作区不匹配")
    note = note_id(data.get("id"))
    source, sequence, elapsed = data.get("source"), data.get("sequence"), data.get("elapsedMs")
    if (not isinstance(source, str) or not REQUEST.fullmatch(source)
            or type(sequence) is not int or not 1 <= sequence <= 2**53 - 1
            or type(elapsed) is not int or not 1 <= elapsed <= 60_000):
        raise Problem(400, "访问记录格式无效")

    with store._session(write=True) as db, db:
        if not db.execute("SELECT 1 FROM active_notes WHERE id=?", (note,)).fetchone():
            raise Problem(404, "页面不存在")
        end = time.time_ns() // 1_000_000
        # A delayed packet may lose a little time, never add an interval twice.
        updated = db.execute("""INSERT INTO visit_sources VALUES (?,?,?)
                                ON CONFLICT(source) DO UPDATE SET
                                    sequence = excluded.sequence, updated_ms = excluded.updated_ms
                                WHERE excluded.sequence > sequence""", (source, sequence, end))
        if not updated.rowcount:
            return
        db.execute("DELETE FROM visit_sources WHERE updated_ms < ?", (end - CURSOR_TTL_MS,))
        last = db.execute("SELECT last_ms FROM page_visits WHERE note=? ORDER BY day DESC LIMIT 1",
                          (note,)).fetchone()
        # Device clocks are not authoritative. Estimate the interval backwards
        # from receipt, truncating overlap with the previous report for this page.
        start = max(end - elapsed, last[0]) if last else end - elapsed
        if start >= end:
            return
        entries = int(not last or start - last[0] >= MERGE_MS)
        midnight = end - (end + 8 * 3_600_000) % 86_400_000
        if start < midnight < end:
            _add(db, note, start, midnight, entries)
            start, entries = midnight, 0
        _add(db, note, start, end, entries)


def recent(store: Store):
    with store._session() as db:
        rows = db.execute("""SELECT n.id, n.title, min(v.first_ms) AS first_ms, max(v.last_ms) AS last_ms,
                                    sum(v.entries) AS entries, sum(v.duration_ms) AS duration_ms
                             FROM page_visits v JOIN active_notes n ON n.id=v.note
                             GROUP BY n.id ORDER BY last_ms DESC,n.id LIMIT 20""")
        return dict(library=store.library, results=[
            dict(id=row["id"], title=row["title"], firstAt=_stamp(row["first_ms"]),
                 lastAt=_stamp(row["last_ms"]), count=row["entries"], seconds=row["duration_ms"] // 1000)
            for row in rows
        ])
