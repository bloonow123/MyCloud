"""Offline fixture for measure-map.mjs. Only initialize new, empty libraries."""
from itertools import cycle, islice
import json
from pathlib import Path
import re
import sys
from uuid import UUID

from backend.auth import hash_password
from backend.fixtures import SAMPLE
from backend.storage import initialize, workspace


def topics():
    for doc in json.loads((SAMPLE.parent / "demo-topics.json").read_text("utf-8")):
        subject, group = doc["topics"].split("|")[0].split(" / ")
        yield subject, group, [(title, body) for _, title, body in doc["sections"]]
    for group in ("Linux 工具", "网络学习"):
        text = (SAMPLE / (group + ".md")).read_text("utf-8")
        yield "计算机", group, re.findall(r"^## (.+)\n\n(.+)$", text, re.M)
    yield "计算机", "数据结构", [("栈", "后进先出。"), ("队列", "先进先出。")]


def create(root, password, count):
    # Each topic contributes a root / group / article path. Two points share
    # each paragraph anchor. The scratch page has no point, even at 5,000.
    pages = {"scratch": ("未建点资料", "仅在正文中出现：散页核对词")}
    parents, anchors, bindings, points, links = [], [], [], [], []
    ids = [str(UUID(int=i + 1)) for i in range(count)]
    subjects = {}
    rows = list(topics())
    for i, (subject, group, sections) in enumerate(islice(cycle(rows), (count + 11) // 12)):
        region = subjects.setdefault(subject, f"domain{len(subjects)}")
        branch = f"branch{i % len(rows)}"
        article = f"article{i}"
        pages[region] = (subject, "# " + subject)
        if branch not in pages:
            pages[branch] = (group, "# " + group)
            parents.append((region, branch))
        parents.append((branch, article))
        lines = []
        for j in range(12):
            n = i * 12 + j
            if n >= count:
                break
            title, body = sections[(i // len(rows) + j // 2) % len(sections)]
            if not j % 2:
                anchor = UUID(int=n + 1).hex
                lines.extend(["## " + title, "", body, ""])
                anchors.append((anchor, article, len(lines)-4, len(lines)-1))
            gray = n % 17 == 0
            points.append((ids[n], f"{group} · {title} {n+1}", title if gray else "", int(not gray)))
            evidence = (None, None) if gray else (article, anchor)
            if not gray:
                bindings.append((ids[n], *evidence))
            neighbor = ids[(n + 1) % count]
            links.append((ids[n], neighbor, "相邻概念", *evidence))
            if n % 3 == 0:
                links.append((ids[n], ids[(n + 40) % count], "跨组对照", *evidence))
            if n % 7 == 0:
                links.append((ids[n], neighbor, "第二处说明", *evidence))
        pages[article] = (f"{group} · 例 {i+1}", "\n".join(lines))

    # Setup cost is not a measurement of production writes. Use the real
    # initializer for Markdown, digests and schema; batch only fixture facts.
    initialize(root, "reader", hash_password(password), pages)
    with workspace(root) as store, store._session(write=True) as db, db:
        db.executemany("UPDATE notes SET parent=? WHERE id=?", parents)
        db.executemany("INSERT INTO anchors VALUES (?,?,'section',?,?,1,'ok')", anchors)
        db.executemany("INSERT INTO points(id,name,question,lit) VALUES (?,?,?,?)", points)
        db.executemany("INSERT INTO point_bindings(point,note,anchor) VALUES (?,?,?)", bindings)
        db.executemany("INSERT INTO point_references(source,target,context,note,anchor) VALUES (?,?,?,?,?)", links)


if __name__ == "__main__":
    create(Path(sys.argv[2]), sys.stdin.readline().strip(), int(sys.argv[1]))
