"""Repeatable load for the map trial. Neither density nor edges imply actual learning."""
from functools import lru_cache
import json
import re

from fixtures import SAMPLE
from storage import Problem


@lru_cache(maxsize=1)
def material():
    seeds = json.loads((SAMPLE.parent / "demo-topics.json").read_text("utf8"))
    excerpts = []
    for item in seeds:
        title = item["topics"].split("|")[0].split("/")[-1].strip()
        excerpts.append((item["id"], title, [(t, s) for _, t, s in item["sections"]]))
    for slug, name, title in (("linux", "Linux 工具", "Linux 工具"), ("net", "网络学习", "计算机网络")):
        text = (SAMPLE / (name + ".md")).read_text("utf8")
        sections = [(t, s.strip()) for t, s in re.findall(
            r"<!-- cloud:point [^>]+-->\s*## (.+?)\n([^<]+)", text)
            if "rsync" not in t]  # Skip the intentionally incorrect audit sample.
        if slug == "linux":
            sections.extend([("栈与调用顺序", "用栈记录调用路径，观察最后进入的函数先返回。"),
                             ("进程的监听状态", "用 ss 查看监听端口，按进程核对。")])
        excerpts.append((slug, title, sections))
    return excerpts


@lru_cache(maxsize=4)
def dataset(count):
    if count not in (500, 510, 5000, 5010):
        raise Problem(400, "请选择 500 或 5000 点，允许追加 10 点")
    seeds = material()
    topics = [dict(id=slug, title=title, points=[]) for slug, title, _ in seeds]
    edges = []
    for i in range(count):
        index, topic = divmod(i, len(seeds))
        slug, _, examples = seeds[topic]
        group, member = divmod(index, 9)
        title, text = examples[member % len(examples)]
        name = f"{slug}-{index}"
        if index >= len(examples):
            title += f" · {index + 1}"
        topics[topic]["points"].append(dict(id=name, title=title, text=text))
        if member:
            edges.append((name, f"{slug}-{index - 1}"))
            if member > 1:
                edges.append((name, f"{slug}-{index - member}"))
            if member == 1 and group % 5 == 0:
                # A second occurrence of the same reference, not a new edge.
                edges.append((name, f"{slug}-{index - 1}"))
        elif group:
            edges.append((name, f"{slug}-{index - 9}"))
        if topic and member == 0 and group % 4 == 0:
            edges.append((name, f"{seeds[topic - 1][0]}-{index}"))
    return dict(topics=topics, edges=edges)


def search(count, query):
    terms = set(query.casefold().split())
    if len(query) > 120:
        raise Problem(400, "检索词过长")
    ids, results = [], []

    def match(topic, point):
        context = " ".join([topic, point["title"], point["text"]]).casefold()
        if all(term in context for term in terms):
            if point["id"] is not None:
                ids.append(point["id"])
            if len(results) < 32:
                results.append(dict(topic=topic, **point))

    if terms:
        # This section is searchable text, not a node. The first result page
        # must not drop it just because there are many synthetic point matches.
        match("计算机网络", dict(id=None, title="工作记录 · 监听地址",
                             text="核对监听端口时，也要看它绑定的地址。这段原文尚未建点。"))
        for group in dataset(count)["topics"]:
            for point in group["points"]:
                match(group["title"], point)
    return dict(ids=ids, results=results)
