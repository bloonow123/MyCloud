"""Prepare a separate, reusable acceptance workspace from the bundled materials."""

import json
from pathlib import Path
import shutil
import tempfile

from library import Library, digest
from migration import Migration


def prepare(here):
    destination = here / ".cloud-demo"
    if destination.is_dir():
        return destination / "工作区", destination / "旧稿"
    # Publish the complete workspace at once; another running demo takes precedence.
    with tempfile.TemporaryDirectory(dir=here) as staging:
        root = Path(staging) / "demo"
        working = root / "工作区"
        old = root / "旧稿"
        shutil.copytree(
            here / "examples", working, ignore=shutil.ignore_patterns(".cloud", ".cloud-write.lock")
        )
        shutil.copytree(here / "旧稿样例", old)
        for topic in json.loads((here / "demo-topics.json").read_text("utf-8")):
            lines = [
                f"<!-- cloud:note sample-{topic['id']} -->",
                "# " + topic["title"],
                "<!-- cloud:topics " + topic["topics"] + " -->",
                "用于观察多个学科的独立体验材料。",
            ]
            for key, title, body in topic["sections"]:
                lines.extend([f"<!-- cloud:point sample-{topic['id']}-{key} -->", "## " + title, body])
            (working / (topic["title"] + ".md")).write_text("\n\n".join(lines) + "\n", encoding="utf-8")
        lib = Library(working)
        migration = Migration(lib, old)
        migration.snapshot()
        seed = json.loads((here / "demo-reading.json").read_text("utf-8"))
        _, refs, base, _ = lib.catalog()

        def load(state):
            state["settings"]["demo"] = True
            for key, finding in seed["findings"].items():
                evidence = finding["evidence"]
                if all(e["ref"] in refs and e["quote"] in refs[e["ref"]]["text"] for e in evidence):
                    state["findings"][key] = finding
            state["studies"] = {k: v for k, v in seed["studies"].items() if k in base}
            m = state["migration"]
            content_hashes = {
                p: digest((old / p).read_bytes().replace(b"\r\n", b"\n")) for p in m["notes"]
            }
            if content_hashes == seed["old_hashes"]:
                m.update(read=seed["read"], outline=seed["outline"], items=seed["items"])

        lib.update(load)
        if "@https" in base and "@certificate" in base:
            lib.edit(
                "edge",
                {
                    "a": "@https",
                    "b": "@certificate",
                    "mode": "gap",
                    "question": "浏览器怎样确认当前连接的对端身份？",
                },
            )
        lib.edit(
            "node",
            {
                "title": "信任锚",
                "context": "体验库灰点：读证书笔记时想接着了解的词。",
                "topics": "计算机 / 网络",
            },
        )
        try:
            root.rename(destination)
        except OSError:
            if not destination.is_dir():
                raise
    return destination / "工作区", destination / "旧稿"
