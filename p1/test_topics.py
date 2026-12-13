import unittest

from storage import Problem
from topics import dataset, search


class TopicTests(unittest.TestCase):
    def test_generated_references_and_stable_additions(self):
        for count in (500,5000):
            initial = dataset(count)
            added = dataset(count+10)
            points = [p for group in initial["topics"] for p in group["points"]]
            ids = {p["id"] for p in points}
            edges = initial["edges"]
            self.assertEqual(len(ids),count)
            self.assertTrue(all(a in ids and b in ids and a != b for a,b in edges))
            self.assertLess(len(set(edges)),len(edges))
            self.assertLess(len({p["text"] for p in points}),count)
            for old,new in zip(initial["topics"],added["topics"], strict=True):
                self.assertEqual(old["points"],new["points"][:len(old["points"])])
            self.assertEqual(edges, added["edges"][:len(edges)])

    def test_unmapped_section_not_a_point(self):
        result = search(5000,"监听端口")
        self.assertTrue(any(item["id"] is None for item in result["results"]))
        self.assertNotIn(None, result["ids"])
        self.assertGreater(len(result["ids"]),len(result["results"]))
        self.assertEqual(search(500,"Linux ss"),search(500,"linux SS"))
        self.assertTrue(search(500,"栈")["ids"])
        self.assertEqual(search(500,"无此标题"),{"ids":[],"results":[]})
        with self.assertRaises(Problem):
            dataset(1000000)
