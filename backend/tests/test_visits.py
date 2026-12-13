"""Synthetic clock, isolated libraries: no browser or real notes."""
from datetime import datetime, timedelta, timezone
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from uuid import uuid4

from backend import database, visits
from backend.storage import Problem, initialize, workspace


MIDNIGHT = int(datetime(2026, 1, 2, tzinfo=timezone(timedelta(hours=8))).timestamp() * 1000)


class VisitTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / "library"
        self.source = str(uuid4())

    def report(self, store, sequence, offset, **kwargs):
        data = dict(library=store.library, id="a", source=self.source, sequence=sequence, elapsedMs=1000)
        with patch("backend.visits.time.time_ns", return_value=(MIDNIGHT + offset) * 1_000_000):
            visits.record(store, data | kwargs)

    def test_upgrade_and_record_without_changing_tree_notes_or_receipts(self):
        with patch.object(database, "VERSION", 3):
            initialize(self.root, "reader", "hashed", {"a": ("甲", "原文")})
        with workspace(self.root) as store:
            before = store.notes()
            self.assertEqual(visits.recent(store), dict(library=store.library, results=[]))
            self.report(store, 1, 1234)
            self.assertEqual(store.notes(), before)
            self.assertEqual(store.read("a")["text"], "原文")
            with store._session() as db:
                self.assertEqual(db.execute("SELECT count(*) FROM operations").fetchone()[0], 0)
        with workspace(self.root) as store:
            self.report(store, 1, 9000)
            self.assertEqual(visits.recent(store)["results"], [
                dict(id="a", title="甲", firstAt="2026-01-02 00:00:00.234",
                     lastAt="2026-01-02 00:00:01.234", count=1, seconds=1),
            ])
        backup, = self.root.with_suffix(".backups").glob("before-v3-*.sqlite3")
        with database.connect(backup) as db:
            self.assertEqual(database.inspect(db)[0], 3)

    def test_refresh_overlap_and_late_packets_do_not_double_count(self):
        initialize(self.root, "reader", "hashed", {"a": ("甲", ""), "b": ("乙", "")})
        with workspace(self.root) as store:
            self.report(store, 1, 1000)
            self.report(store, 3, 5000, elapsedMs=4000)
            self.report(store, 2, 9000, id="b")
            self.report(store, 3, 10000)
            self.report(store, 1, 6000, source=str(uuid4()), elapsedMs=3000)
            self.assertEqual(visits.recent(store)["results"], [
                dict(id="a", title="甲", firstAt="2026-01-02 00:00:00.000",
                     lastAt="2026-01-02 00:00:06.000", count=1, seconds=6),
            ])
            self.report(store, 4, 400000)
            row, = visits.recent(store)["results"]
            self.assertEqual((row["count"], row["seconds"]), (2, 7))

    def test_midnight_splits_duration_not_a_continuous_visit(self):
        initialize(self.root, "reader", "hashed", {"a": ("甲", "")})
        with workspace(self.root) as store:
            self.report(store, 1, 3000, elapsedMs=5000)
            with store._session() as db:
                rows = db.execute("SELECT day,entries,duration_ms FROM page_visits ORDER BY day")
                self.assertEqual([tuple(row) for row in rows], [("2026-01-01", 1, 2000), ("2026-01-02", 0, 3000)])
            row, = visits.recent(store)["results"]
            self.assertEqual((row["count"], row["seconds"]), (1, 5))

    def test_recent_uses_current_titles_and_orders_twenty_latest_pages(self):
        initialize(self.root, "reader", "hashed", {f"n{i}": (str(i), "") for i in range(21)})
        with workspace(self.root) as store:
            for i in range(21):
                self.report(store, i+1, 1000+i, id=f"n{i}")
            store.change_tree(dict(library=store.library, requestId=str(uuid4()), action="rename",
                                   base=1, id="n20", title="改名"))
            rows = visits.recent(store)["results"]
            self.assertEqual([r["id"] for r in rows], [f"n{i}" for i in range(20, 0, -1)])
            self.assertEqual(rows[0]["title"], "改名")

    def test_invalid_reports_do_not_advance_cursor(self):
        initialize(self.root, "reader", "hashed", {"a": ("甲", "")})
        with workspace(self.root) as store:
            for fields in ({"id":"../a"}, {"id":"missing"}, {"source":"invalid"}, {"library":str(uuid4())},
                           {"elapsedMs":-1}, {"elapsedMs":True}, {"elapsedMs":60_001}):
                with self.subTest(fields=fields), self.assertRaises(Problem):
                    self.report(store, 1, 1000, **fields)
            self.assertEqual(visits.recent(store)["results"], [])
            self.report(store, 1, 1000)
            self.assertEqual(len(visits.recent(store)["results"]), 1)
