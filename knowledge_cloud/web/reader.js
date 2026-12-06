import { get, action } from "./api.js";
import { h, btn, row, box, stack, tag, dot, sep, modal, msg } from "./dom.js";
import { markdownView, attachComments } from "./markdown.js";
import { leaf, topicsOf } from "./map.js";

export const edgeModes = { guess: "猜测有关", gap: "待走通", known: "已走通" };
const anchorOptions = (anchors) =>
  anchors
    .filter((a) => a.status === "ok")
    .map((a) => [a.anchor_id, a.rel_path + " · " + a.title + (a.kind === "quote" ? "（引句）" : "")]);

export async function editNode(app, node = {}, seed = "") {
  const refs = node.refs || [];
  const options = anchorOptions(await get("anchors"));
  for (const a of refs.filter((a) => a.status !== "ok"))
    options.push([a.anchor_id, "待定位 · " + a.rel_path]);
  modal(
    node.id ? "整理知识点" : "留个灰点",
    [
      { name: "title", label: "问题或标题", value: node.title || seed, required: true },
      { name: "topics", label: "分类（多项以 | 分隔）", value: node.topics?.join(" | ") },
      { name: "aliases", label: "其他入口（以 | 分隔）", value: node.aliases?.join(" | ") },
      { name: "context", label: "问题从哪里来", type: "textarea", value: node.context },
      {
        name: "refs",
        label: "关联原文或段落（可多选）",
        multiple: true,
        options,
        value: refs.map((a) => a.anchor_id),
      },
      { name: "gray", label: "灰点 · 待了解", type: "checkbox", checked: node.gray ?? true },
      { name: "rusty", label: "生疏待复习", type: "checkbox", checked: node.rusty },
    ],
    async (v) => {
      const id = await app.act("save_node", { ...v, id: node.id }, "已保存知识点");
      app.choose("node", id);
    },
  );
}

async function editEdge(app, source, edge = {}) {
  const options = app.state.nodes.map((n) => [n.id, n.title]);
  const anchors = await get("anchors");
  modal(
    "记录联系判断",
    [
      { name: "a", label: "起点", options, value: edge.a || source, required: true },
      {
        name: "b",
        label: "另一端",
        options,
        value: edge.b || options.find(([id]) => id !== source)?.[0],
        required: true,
      },
      { name: "question", label: "两者有什么联系", value: edge.question, required: true },
      { name: "mode", label: "当前判断", options: Object.entries(edgeModes), value: edge.mode || "guess" },
      {
        name: "evidence",
        label: "正文依据",
        options: [["", "选择依据"], ...anchorOptions(anchors)],
        value: edge.evidence,
      },
      { name: "rusty", label: "生疏待复习", type: "checkbox", checked: edge.rusty },
    ],
    async (v) => {
      const id = await app.act("save_edge", { ...v, id: edge.id }, "已记录判断");
      app.choose("edge", id);
    },
  );
}

export function capture(app, target, title, body = "", requestId = crypto.randomUUID()) {
  modal(
    "凝练入库",
    [
      { name: "title", label: "笔记标题", value: title, required: true },
      { name: "target_dir", label: "目标目录（留空使用「整理笔记」）" },
      {
        name: "body",
        label: "审阅后存入的 Markdown 正文",
        type: "textarea",
        value: body,
        rows: 12,
        required: true,
      },
    ],
    (v) =>
      app.act(
        "capture_note",
        { ...v, target_id: target, request_id: requestId },
        "笔记已保存并关联到学习对象",
      ),
    "写入笔记",
  );
}

function toc(app, data) {
  const tree = h("details", { className: "doc-toc" }, h("summary", {}, "文档目录 · " + data.toc.length));
  const lists = new Map(),
    roots = h("ul");
  tree.append(roots);
  const parents = new Set(data.toc.map((s) => s.parent_section_key));
  for (const s of data.toc) {
    const location = { doc_id: data.doc_id, section_key: s.section_key };
    const jump = btn(s.title, () => app.read(location), "linkbtn toc-title");
    const controls = row(
      h("small", {}, s.level ? "H" + s.level : "全文"),
      jump,
      (!s.node_id &&
        btn(
          "收为知识点",
          async () => {
            const id = await app.act("promote_section", location, "已收为知识点");
            app.choose("node", id);
          },
          "linkbtn promote",
        )) ||
        null,
    );
    const item = h("li", { "data-level": s.level });
    if (parents.has(s.section_key)) {
      const list = h("ul");
      item.append(h("details", { open: true }, h("summary", {}, controls), list));
      lists.set(s.section_key, list);
    } else item.append(controls);
    (lists.get(s.parent_section_key) || roots).append(item);
  }
  return tree;
}

async function openOriginal(data) {
  const repair =
    !!data.needs_link_repair &&
    window.confirm("共享引用的外部链接已变化。打开原文前修复链接吗？取消将直接打开。");
  await action("open", { doc_id: data.doc_id, repair });
  msg("已交给默认 Markdown 编辑器");
}

async function reuse(app, data) {
  const anchors = await get("anchors");
  const options = anchors
    .filter((a) => a.kind === "doc" && a.status === "ok" && a.doc_id !== data.doc_id)
    .map((a) => [a.doc_id, a.rel_path]);
  if (!options.length) {
    msg("工作区还没有另一篇可引用的笔记。");
    return;
  }
  modal(
    "引用到另一篇",
    [{ name: "into_doc_id", label: "接收引用的笔记", options, required: true }],
    (v) => app.act("reuse_anchor", { ...v, anchor_id: data.anchor_id }, "已写入共享引用"),
    "加入引用",
  );
}

export async function readArticle(app, target, { tools = true, locate } = {}) {
  const data = await get("read", target);
  const article = h("article", { className: "paper" });
  const head = h(
    "header",
    { className: "paper-head" },
    h("small", { className: "path" }, data.rel_path),
    h("h3", {}, data.title),
  );
  if (tools)
    head.append(
      row(
        btn("打开原文", () => openOriginal(data), "quiet"),
        data.anchor_id && btn("引用到另一篇", () => reuse(app, data), "linkbtn"),
        data.anchor_id &&
          btn(
            "固化锚点",
            async () => {
              await app.act("pin_anchor", { anchor_id: data.anchor_id }, "已固化到原文");
              app.read({ anchor_id: data.anchor_id });
            },
            "linkbtn",
          ),
        (target.section_key || target.anchor_id) &&
          btn("阅读全文", () => app.read({ doc_id: data.doc_id }), "linkbtn"),
      ),
    );
  article.append(head);
  if (tools && data.toc.length > 1) article.append(toc(app, data));
  const macros = new Map();
  for (const p of data.parts) {
    if (p.kind === "warning") {
      article.append(h("p", { className: "warning" }, p.warning + " · " + p.text));
      continue;
    }
    if (!macros.has(p.doc_id)) macros.set(p.doc_id, {});
    const body = markdownView(p.text, {
      assets: p.assets,
      lineStart: p.line_start,
      macros: macros.get(p.doc_id),
    });
    body.dataset.docId = p.doc_id;
    body.dataset.rawStart = p.raw_start;
    body.dataset.rawEnd = p.raw_end;
    if (p.kind === "text") article.append(body);
    else {
      const type = p.kind === "example" ? "共享算例" : "共用正文";
      article.append(
        h(
          "section",
          { className: "embedded " + p.kind },
          tag(type, "known"),
          h("h3", {}, p.title),
          body,
          btn(
            "打开" + type,
            async () => {
              const shared = await get("read", { doc_id: p.doc_id, section_key: p.section_key });
              await openOriginal(shared);
            },
            "linkbtn",
          ),
        ),
      );
    }
    // Offsets from Python count Unicode code points, including in the citing document.
    const via = p.via.find(
      (v) => v.doc_id === locate?.doc_id && v.raw_start <= locate.raw_start && v.raw_end > locate.raw_start,
    );
    if (via) body.dataset.located = "";
    if (locate?.doc_id === p.doc_id && locate.raw_start >= p.raw_start && locate.raw_start < p.raw_end) {
      const prefix = Array.from(p.text)
        .slice(0, locate.raw_start - p.raw_start)
        .join("");
      const line = p.line_start + prefix.split("\n").length - 1;
      const blocks = [...body.querySelectorAll("[data-line-start]")].filter(
        (b) => +b.dataset.lineStart <= line && +b.dataset.lineEnd > line,
      );
      (blocks.at(-1) || body).dataset.located = "";
    }
  }
  if (!data.parts.length) article.append(h("p", { className: "hint" }, "该位置暂时没有正文。"));
  attachComments(article, data.comments, (id) => app.finding(id));
  return article;
}

export async function renderReader(app) {
  const { kind, id, source, locate } = app.selection,
    state = app.state;
  const out = stack(),
    nodes = new Map(state.nodes.map((n) => [n.id, n]));
  const nodeLink = (key) =>
    btn(
      nodes.get(key)?.title || app.map.points.get(key)?.title || key,
      () => app.choose(nodes.has(key) ? "node" : "source", key),
      "linkbtn",
    );
  const edgeLink = (e) =>
    btn(
      [h("span", { className: "line " + e.mode }), tag(edgeModes[e.mode]), sep(), e.question],
      () => app.choose("edge", e.id),
      "relation",
    );
  if (source) {
    out.append(
      btn("‹ 返回云图选中项", () => app.choose(kind, id), "linkbtn back"),
      await readArticle(app, source, { locate }),
    );
    return out;
  }
  if (kind === "domains") {
    const [a, b] = JSON.parse(id);
    out.append(
      h("small", { className: "eyebrow" }, "跨领域联系"),
      h("h2", { className: "title" }, dot(a), leaf(a) + " ↔ ", dot(b), leaf(b)),
    );
    for (const e of app.map.aggregates.get(id) || []) {
      if (e.id) out.append(edgeLink(e));
      else
        out.append(
          box(
            tag({ point: "篇内小节", shared: "共享引用", membership: "共同收录" }[e.kind]),
            row(nodeLink(e.a), e.b && nodeLink(e.b)),
          ),
        );
    }
    return out;
  }
  let refs = [];
  const study = () => app.study(id);
  if (kind === "edge") {
    const e = state.edges.find((e) => e.id === id);
    if (!e) return out;
    out.append(
      h(
        "header",
        { className: "reader-head" },
        h("small", { className: "eyebrow" }, "知识联系"),
        h("h2", { className: "title" }, e.question),
        row(
          tag(edgeModes[e.mode], e.mode === "known" ? "known" : "gray"),
          e.rusty && tag("待复习", "review"),
        ),
      ),
      row(nodeLink(e.a), h("span", { className: "line " + e.mode }), nodeLink(e.b)),
      row(
        btn("记录判断", () => editEdge(app, e.a, e), "primary"),
        btn("写下解释", () => capture(app, id, e.question)),
        btn("和 AI 学习", study, "ai"),
      ),
    );
    refs = [...new Set([e.evidence, ...e.notes].filter(Boolean))];
    if (!refs.length) out.append(h("p", { className: "hint" }, "想通这一步后，可以把解释写进笔记。"));
  } else {
    const n = nodes.get(id);
    if (!n)
      return stack(
        h("h2", { className: "title" }, "从一个问题开始"),
        btn("留个灰点", () => editNode(app), "gray-action"),
      );
    const noteActions = row(btn("写进笔记", () => capture(app, id, n.title), "linkbtn"));
    out.append(
      h(
        "header",
        { className: "reader-head" },
        h(
          "small",
          { className: "eyebrow" },
          topicsOf(n).map((t) => h("span", { className: "crumb" }, dot(t), t)),
        ),
        h("h2", { className: "title" }, n.title),
        row(
          tag(n.gray ? "待了解" : "已有内容", n.gray ? "gray" : "known"),
          n.rusty && tag("待复习", "review"),
        ),
      ),
      n.context ? h("p", { className: "prose" }, n.context) : "",
      row(
        btn("整理知识点", () => editNode(app, n)),
        btn("联系另一个点", () => editEdge(app, id)),
        btn("和 AI 学习", study, "primary ai"),
      ),
      noteActions,
    );
    if (n.aliases.length) out.append(h("small", {}, "其他入口　" + n.aliases.join("、")));
    if (n.refs.length)
      noteActions.append(
        btn(
          "归入另一个点",
          () => {
            const options = state.nodes
              .filter((other) => other.id !== id && other.doc_id)
              .map((other) => [other.id, other.title]);
            if (!options.length) return msg("还没有可接收正文的知识点。");
            modal(
              "归入已有知识点",
              [{ name: "into_id", label: "保留的知识点", options, required: true }],
              async (v) => {
                await app.act("merge_nodes", { ...v, from_id: id }, "已归入正文");
                app.choose("node", v.into_id);
              },
              "确认整理",
            );
          },
          "linkbtn",
        ),
      );
    for (const e of state.edges.filter((e) => e.a === id || e.b === id)) out.append(edgeLink(e));
    for (const r of n.refs) {
      if (r.status === "ok") refs.push(r.anchor_id);
      else out.append(h("p", { className: "warning" }, r.rel_path + " · 正文待定位"));
    }
  }
  for (const anchor_id of refs) {
    try {
      out.append(await readArticle(app, { anchor_id }));
    } catch (e) {
      out.append(h("p", { className: "warning" }, e.message));
    }
  }
  return out;
}
