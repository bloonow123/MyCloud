"""An isolated, deterministic A/B trial using the same publication path as the editor."""
from dataclasses import asdict, dataclass
from hashlib import sha256
import json
import re

from anchors import Binding, Edit, OPEN, CLOSE, checked_span, explicit, implicit
from blocks import plain_lines
from fixtures import SAMPLE
from storage import Problem, REQUEST

MODES = ("implicit", "explicit")
KINDS = ("range", "section", "element")
CASES = {f"{mode}-{kind}": (mode, kind) for kind in KINDS for mode in MODES}
ACTIONS = dict(prepend="前方插行", revise="修改措辞", extend="扩展内容", move="剪切移动",
               copy="复制正文", duplicate="连同标记复制", split="破坏边界",
               delete="删除目标", cycle="重复与循环", reset="还原样例")
EMBED = re.compile(r'\[[^\]\n]*\]\(([a-z][a-z0-9_-]*)\.md#(midpoint|page) "mc:embed"\)')


@dataclass(frozen=True)
class Document:
    title: str
    text: str
    revision: int
    binding: Binding | None = None


def links(text):
    ordinary = plain_lines(text)
    for line, value in enumerate(text.split("\n")):
        match = EMBED.fullmatch(value)
        if line in ordinary and match:
            yield line, match[1], match[2]


def expand(docs, note, key="page"):
    # Bound the whole preview as well as each path: a DAG can repeat a large
    # subtree exponentially without forming a single cycle.
    return _expand(docs, note, key, (), iter(range(64)))


def _expand(docs, note, key, path, budget):
    doc = docs.get(note)
    if not doc:
        return "〔来源缺失〕"
    if (note, key) in path:
        return f"〔循环引用：{doc.title}〕"
    if len(path) >= 8:
        return f"〔继续查看：{doc.title}〕"
    text = doc.text
    if key == "midpoint":
        if not doc.binding or doc.binding.state != "ok":
            return "〔引用失效〕" if doc.binding and doc.binding.state == "missing" else "〔待定位〕"
        text = doc.binding.excerpt(text)
    lines = text.split("\n")
    for line, child, target in links(text):
        if next(budget, None) is None:
            lines[line:] = ["〔预览已截断，请查看来源〕"]
            break
        lines[line] = _expand(docs, child, target, (*path, (note, key)), budget)
    return "\n".join(lines)


def backlinks(docs, target):
    return [(name, doc.revision, line) for name, doc in sorted(docs.items())
            for line, source, key in links(doc.text) if source == target and key == "midpoint"]


def example(mode, kind):
    middle = (SAMPLE / "算例" / "中点.md").read_text("utf8").strip().split("\n\n")[-1]
    if kind == "element":
        body = "| 输入 | 表示结果 |\n| --- | --- |\n| 16777216 | 精确 |\n| 16777217 | 取下侧 |"
    elif kind == "section":
        body = "## 中点算例\n\n" + middle
    else:
        body = middle
    region = f"{OPEN}\n{body}\n{CLOSE}" if mode == "explicit" else body
    head = "# 浮点数舍入\n\n"
    tail = "\n\n## 补充说明\n\n此处的偶数指有效数末位为 0。\n"
    text = head + region + tail
    start = head.count("\n")
    span = (explicit(text, kind) if mode == "explicit" else
            checked_span(text, kind, start, start + body.count("\n") + 1))
    return text, span


def fixtures():
    notes = {}
    for source, (mode, kind) in CASES.items():
        notes[source] = ("中点算例", example(mode, kind)[0])
        for name, title in (("precision", "有效精度"), ("round", "向偶数舍入")):
            original = (SAMPLE / (title + ".md")).read_text("utf8").strip().split("\n\n")
            link = f'[中点算例]({source}.md#midpoint "mc:embed")'
            notes[f"{name}-{source}"] = (title, "\n\n".join([original[-3], link, original[-1]]))
    return notes


def scenario(mode, kind, action):
    """Replay real splice histories on the original sample, not on a previous experiment."""
    text, start = example(mode, kind)
    body = start.excerpt(text)
    region = f"{OPEN}\n{body}\n{CLOSE}" if mode == "explicit" else body
    a = text.index(region)
    b = a + len(region)
    first = text.index(body)
    last = first + len(body)
    if action == "reset":
        return text, start
    if action == "prepend":
        edits = [Edit(a, a, "先找出两个相邻的可表示值。\n\n")]
    elif action == "revise":
        word, replacement = ("取下侧", "向下舍入") if kind == "element" else ("都是", "均为")
        intro = "先看一个例子。\n\n"
        i = text.index(word) + len(intro)
        edits = [Edit(0, 0, intro), Edit(i, i + len(word), replacement)]
    elif action == "extend":
        if kind == "range":
            i = text.index("\n", first)
            edits = [Edit(i, i, "\n两侧都是候选值。")]
        else:
            more = "| 16777218 | 精确 |" if kind == "element" else "### 小结\n\n这里恰好是中点。"
            edits = [Edit(last, last, "\n" + more)]
    elif action == "move":
        cut = Edit(a, b, "")
        dest = len(cut.apply(text))
        edits = [cut, Edit(dest, dest, "\n" + region + "\n")]
    elif action in ("copy", "duplicate"):
        # Copying the literal region also copies its comments in version A.
        duplicate = region if action == "duplicate" else body
        edits = [Edit(a, a, duplicate + "\n\n")]
    elif action == "split":
        if kind == "element":
            i = text.index("| ---")
            edits = [Edit(i, i + 2, "断开")]
        elif kind == "section":
            edits = [Edit(first, first + 3, "")]
        else:
            edits = [Edit(a - 1, a, "合并边界")]
    elif action == "delete":
        edits = [Edit(a, b, "")]
    elif action == "cycle" and kind == "range":
        # Two sibling inclusions of one page; that page cites this range back.
        line = f'[有效精度](precision-{mode}-range.md#page "mc:embed")\n'
        point = text.index("\n", first) + 1
        edits = [Edit(point, point, line * 2)]
    else:
        raise ValueError("未知实验操作")
    new = text
    for edit in edits:
        new = edit.apply(new)
    return new, explicit(new, kind) if mode == "explicit" else implicit(text, kind, start, new, edits)


def digest(value):
    return sha256(json.dumps(value, sort_keys=True, ensure_ascii=False).encode()).hexdigest()


class Confirmation(Problem):
    def __init__(self, token, readers):
        super().__init__(412, "这次修改会让引用失效或需要重新定位。确认后将保留引用入口。")
        self.token = token
        self.affected = readers


class ReferenceLab:
    """One source per pair of independent readers. No stored or cached expanded text."""
    def __init__(self, store):
        self.store = store
        with store.session() as db, db:
            db.execute("CREATE TABLE IF NOT EXISTS bindings(note TEXT PRIMARY KEY, revision INTEGER, data TEXT)")
            for note, (mode, kind) in CASES.items():
                if db.execute("SELECT 1 FROM bindings WHERE note=?", (note,)).fetchone():
                    continue
                current = store.read_locked(db, note)
                text, span = example(mode, kind)
                if current["revision"] != 1 or current["text"] != text:
                    raise Problem(409, "无法确认初始引用位置")
                db.execute("INSERT INTO bindings VALUES (?,1,?)", (note, json.dumps(asdict(span))))

    def snapshot(self, db):
        docs = {}
        for row in db.execute("SELECT id,title FROM notes"):
            name = row["id"]
            record = self.store.read_locked(db, name)
            span = None
            if name in CASES:
                binding = db.execute("SELECT data FROM bindings WHERE note=? AND revision=?",
                                     (name, record["revision"])).fetchone()
                if not binding:
                    raise Problem(409, "来源版本与定位记录不一致")
                span = Binding(**json.loads(binding["data"]))
            docs[name] = Document(row["title"], record["text"], record["revision"], span)
        return docs

    @staticmethod
    def present(docs, name):
        doc = docs[name]
        span = doc.binding
        mode, kind = CASES[name]
        readers = []
        for reader, _, line in backlinks(docs, name):
            article = docs[reader]
            lines = article.text.split("\n")
            readers.append(dict(title=article.title, before="\n".join(lines[:line]).strip(),
                                after="\n".join(lines[line+1:]).strip()))
        return dict(id=name, mode=mode, kind=kind, revision=doc.revision, text=doc.text,
                    state=span.state, start=None if span.start is None else span.start + 1, end=span.end,
                    excerpt=expand(docs, name, "midpoint") if span.state == "ok" else "",
                    readers=readers, actions=[dict(id=key, label=label) for key, label in ACTIONS.items()
                                              if key != "cycle" or kind == "range"])

    def list(self):
        with self.store.session() as db:
            docs = self.snapshot(db)
            return dict(library=self.store.library, sources=[self.present(docs, name) for name in CASES])

    def save(self, payload):
        if not isinstance(payload, dict) or payload.get("library") != self.store.library:
            raise Problem(409, "样例已重置，请重新载入")
        name = payload.get("id")
        request = payload.get("requestId")
        if (not isinstance(name, str) or name not in CASES or not isinstance(request, str)
                or not REQUEST.fullmatch(request) or type(payload.get("base")) is not int):
            raise Problem(400, "来源或请求无效")
        fingerprint = digest({k:v for k,v in payload.items() if k != "confirm"})
        with self.store.session() as db:
            docs = self.snapshot(db)
            doc = docs[name]
            prior = db.execute("SELECT fingerprint,revision FROM operations WHERE request=?", (request,)).fetchone()
            if prior:
                if prior["fingerprint"] != fingerprint or prior["revision"] != doc.revision:
                    raise Problem(409, "请求或来源已变化，请重新核对")
                return self.present(docs, name)
            if doc.revision != payload["base"]:
                raise Problem(409, "来源已在另一页更新，请先核对")
            mode, kind = CASES[name]
            if "action" in payload:
                if not isinstance(payload["action"], str) or "text" in payload:
                    raise Problem(400, "请单独选择一个预设操作")
                new, binding = scenario(mode, kind, payload["action"])
            else:
                new = payload.get("text")
                if not isinstance(new, str) or len(new) > 32768 or "\r" in new:
                    raise Problem(400, "正文须使用 LF 并且不超过 32768 字符")
                data = payload.get("edits")
                if data is not None and (not isinstance(data, list) or len(data) > 512):
                    raise Problem(400, "编辑记录过长或无效")
                try:
                    edits = None if data is None else [Edit(e["from"], e["to"], e["insert"]) for e in data]
                    if doc.binding.state != "ok":
                        # Removing one of two copied markers does not prove the
                        # survivor is the original. Only a deliberate reset rebinds.
                        binding = doc.binding
                    elif mode == "explicit":
                        binding = explicit(new, kind)
                    else:
                        binding = implicit(doc.text, kind, doc.binding, new, edits)
                except (ValueError, TypeError, KeyError) as exc:
                    raise Problem(400, "编辑记录与原文不符") from exc
            if doc.binding.state == "ok" and binding.state != "ok":
                uses = backlinks(docs, name)
                token = digest([fingerprint, uses, new])
                if (uses or "confirm" in payload) and payload.get("confirm") != token:
                    raise Confirmation(token, [f"{docs[d].title} · 第 {n+1} 行" for d, _, n in uses])

            self.store.publish_locked(db, name, request, fingerprint, doc.revision,
                                      sha256(doc.text.encode()).hexdigest(), new.encode(), {}, asdict(binding))
            return self.present(self.snapshot(db), name)
