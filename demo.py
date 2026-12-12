"""Build reusable, offline workspaces from the bundled demo or the four trial notes."""
from collections.abc import Callable
from contextlib import closing
import json
import os
from pathlib import Path
import shutil
import sqlite3
from tempfile import TemporaryDirectory

from .db import dump
from .jobs import locations
from .markdown_store import safe_resolve
from .migration import MigrationService, digest_file
from .models import now_ts, require, sha256_text, uid
from .service import KnowledgeService


PACKAGE = Path(__file__).resolve().parent
TRIAL_NOTES = (
    "计算示例/数值方法样例.md",
    "工具示例/系统入门样例.md",
    "编程示例/并行示例/并行架构样例.md",
    "算法示例/归约算法样例.md",
)
NOTE_DIRS = ("数学示例", *(p.split("/")[0] for p in TRIAL_NOTES))


def _prepare(destination: Path, project: Path, mode: str, build: Callable[[Path, Path], None]) -> tuple[Path, Path]:
    dest = safe_resolve(destination, ".").resolve()
    for root in {project.resolve(), PACKAGE}:
        protected = [root.parent / name for name in NOTE_DIRS]
        protected.extend((root / "samples", root / "web/vendor"))
        require(not any(dest.is_relative_to(path) for path in protected), "隔离目录不能位于笔记或只读样例中")
    work, old = dest / "工作区", dest / "旧稿"
    if not dest.exists():
        dest.parent.mkdir(parents=True, exist_ok=True)
        with TemporaryDirectory(prefix=".cloud-stage-", dir=dest.parent) as scratch:
            stage = Path(scratch) / "library"
            build(stage / work.name, stage / old.name)
            try:
                stage.rename(dest)
            except OSError:
                # A concurrent initializer may already have published its library.
                if not dest.is_dir():
                    raise
    database = safe_resolve(dest, "工作区/.cloud/knowledge.sqlite3")
    require(database.is_file() and safe_resolve(dest, "旧稿").is_dir(), "隔离目录缺少已初始化的工作区或旧稿", 409)
    with closing(sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)) as con:
        row = con.execute("SELECT value FROM settings WHERE key='mode'").fetchone()
        require(row and json.loads(row[0]) == mode, "已有工作区的模式与请求不一致", 409)
    return work, old


def _copy_trial(repo: Path, work: Path, old: Path) -> None:
    def copy(rel):
        src = safe_resolve(repo, rel)
        require(src.is_file(), f"缺少试迁文件 {rel}")
        expected = digest_file(src)
        for root in (old, work):
            dest = root / rel
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(src, dest)
            require(digest_file(dest) == expected, f"试迁副本校验失败 {rel}", 409)

    def fail(error):
        raise error

    for note in TRIAL_NOTES:
        copy(note)
        folder = safe_resolve(repo, Path(note).with_suffix(".assets").as_posix())
        for base, dirs, files in os.walk(folder, onerror=fail):
            rel = Path(base).relative_to(repo)
            for name in dirs:
                safe_resolve(repo, (rel / name).as_posix())
            for root in (old, work):
                (root / rel).mkdir(parents=True, exist_ok=True)
            for name in files:
                copy((rel / name).as_posix())


def prepare_trial(repo_root: Path | None = None, destination: Path | None = None) -> tuple[Path, Path]:
    project = PACKAGE if repo_root is None else Path(repo_root).absolute() / "MyCloud"

    def build(work, old):
        _copy_trial(project.parent, work, old)
        service = KnowledgeService(work)
        migration = MigrationService(service, old)
        require(not service.db.sync_workspace()["faults"], "试迁笔记索引失败")
        nodes = {n["refs"][0]["rel_path"]: n["id"] for n in service.get_state(sync=False)["nodes"]}
        service.save_node(dict(title="在线 Softmax 与数值溢出", topics=["算法示例"], gray=True))
        service.save_edge(dict(a=nodes[TRIAL_NOTES[0]], b=nodes[TRIAL_NOTES[3]], mode="gap",
                               question="FP32/低精度舍入误差如何影响 Flash Attention 的在线 Softmax 归约精度？"))
        migration.snapshot()
        service.db.set_setting("mode", "trial")

    return _prepare(destination or project / ".cloud-trial", project, "trial", build)


def _seed_reading(service, seed):
    db = service.db
    # Sample references are explicit Markdown keys. Personal IDs are local to this database.
    sections = {s["section_key"]: s for s in db.rows(
        "SELECT doc_id,section_key,raw_start,text FROM sections_idx WHERE explicit_key IS NOT NULL")}
    nodes = {r["section_key"]: r for r in db.rows("""SELECT a.section_key,a.anchor_id,n.node_id
        FROM nodes n JOIN anchors a ON a.anchor_id=n.origin_anchor_id""")}
    with db.transaction() as con:
        run, stamp = uid("run"), now_ts()
        con.execute("INSERT INTO runs VALUES (?,'audit','completed',?,?)",
                    (run, stamp, dump(dict(progress="已导入样例巡查记录", ended=stamp))))
        for key, f in seed["findings"].items():
            con.execute("""INSERT INTO findings(finding_id,run_id,judgment,status,created_at,updated_at,
                cause,kind,advice,reason,nodes_json) VALUES (?,?,?,?,?,?,?,?,?,?,?)""",
                (key, run, f["summary"], f["status"], "", f["updated"], key, f["kind"],
                 f["advice"], f["reason"], dump([nodes[n]["node_id"] for n in f["nodes"]])))
            for e in f["evidence"]:
                s = sections[e["ref"]]
                matches = list(locations(s["text"], e["quote"]))
                require(len(matches) == 1, f"样例巡查引句无法唯一定位 {key}")
                site = matches[0]
                anchor = db.ensure_anchor(s["doc_id"], s["section_key"], quote=e["quote"],
                                          raw_start=s["raw_start"] + site["raw_start"],
                                          raw_end=s["raw_start"] + site["raw_end"])
                con.execute("INSERT INTO finding_evidence VALUES (?,?)", (key, anchor))
                con.execute("INSERT INTO evidence_meta VALUES (?,?,?,?,?,?,?,'ok')",
                            (key, anchor, e["quote"], site["context"], site["occurrence"],
                             site["occurrence_count"], site["rank"]))
        for ref, history in seed["studies"].items():
            node = nodes[ref]
            for reply in history:
                data = dict(reply, target_id=node["node_id"], sources=[node["anchor_id"]])
                stamp = data.pop("at")
                con.execute("INSERT INTO studies VALUES (?,?,?,?)", (uid("study"), node["node_id"], stamp, dump(data)))
        service.save_edge(dict(a=nodes["@https"]["node_id"], b=nodes["@certificate"]["node_id"],
                               mode="gap", question="浏览器怎样确认当前连接的对端身份？"))
        service.save_node(dict(title="信任锚", context="读证书笔记时想接着了解的词。", topics=["计算机 / 网络"]))


def _seed_migration(migration, seed):
    version = migration.snapshot()
    notes = migration.get_migration_detail()["notes"]
    require({p: sha256_text(migration.get_original(version, p)["text"]) for p in notes} == seed["old_hashes"],
            "演示精读记录与原稿版本不一致")
    items = {tuple(i["sources"]): i for i in seed["items"].values()}

    def recorded_read(instruction, material):
        if "reads" in material:
            return dict(outline=seed["outline"], groups=list(items.values()))
        return seed["read"][material["path"]][material["part"] - 1]

    migration.analyze(recorded_read, lambda _: None)
    with migration.db.transaction() as con:
        for item in migration.get_migration_detail()["items"]:
            saved = items[tuple(item["sources"])]
            item.update({k: saved[k] for k in ("draft", "topics", "reason", "status")})
            migration._save(con, item)


def prepare_demo(package_dir: Path | None = None, destination: Path | None = None) -> tuple[Path, Path]:
    package = Path(package_dir or PACKAGE).absolute()
    samples = package / "samples"

    def build(work, old):
        ignore = shutil.ignore_patterns(".cloud*", "__pycache__")
        shutil.copytree(samples / "examples", work, ignore=ignore)
        shutil.copytree(samples / "旧稿样例", old, ignore=ignore)
        for topic in json.loads((samples / "demo-topics.json").read_text("utf-8")):
            lines = [f"<!-- cloud:note sample-{topic['id']} -->", "# " + topic["title"],
                     f"<!-- cloud:topics {topic['topics']} -->", "用于观察多个学科的独立体验材料。"]
            for key, title, body in topic["sections"]:
                lines.extend([f"<!-- cloud:point sample-{topic['id']}-{key} -->", "## " + title, body])
            safe_resolve(work, topic["title"] + ".md").write_text("\n\n".join(lines) + "\n", encoding="utf-8")
        service = KnowledgeService(work)
        require(not service.db.sync_workspace()["faults"], "演示笔记索引失败")
        seed = json.loads((samples / "demo-reading.json").read_text("utf-8"))
        _seed_reading(service, seed)
        _seed_migration(MigrationService(service, old), seed)
        service.db.set_setting("mode", "demo")

    return _prepare(destination or package / ".cloud-demo", package, "demo", build)
