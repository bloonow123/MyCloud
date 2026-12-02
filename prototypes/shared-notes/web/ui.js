"use strict";
const $ = (s) => document.querySelector(s);
const A = {
  state: null,
  page: "map",
  kind: "node",
  selected: "ties-to-even",
  auditId: "",
  itemId: "",
  studyId: "",
  source: "",
  quote: "",
  jump: false,
};
const types = {
  error: "表述待核",
  boundary: "边界待回看",
  merge: "建议合并",
  connection: "可能的关联",
  explore: "库外探索",
};
const edgeTypes = { guess: "猜测有关", gap: "待走通", known: "已走通" };
const categoryIndex = [
  ["H31", "语言 / 英语"],
  ["O24", "数学 / 计算数学"],
  ["O29", "数学 / 应用数学"],
  ["TB11", "工程基础科学 / 工程数学"],
  ["TP301", "计算机 / 理论与方法"],
  ["TP316", "计算机 / 操作系统"],
  ["TP311.13", "计算机 / 数据库理论与系统"],
  ["TP393", "计算机 / 计算机网络"],
  ["J4", "艺术 / 摄影艺术"],
  ["G4", "文化 / 教育"],
  ["F", "经济"],
  ["S", "农业科学"],
];
const token = $('meta[name="cloud-key"]').content;
let fetching = 0,
  jobWasActive = false,
  needsRefresh = false;
function h(tag, props = {}, ...children) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props || {})) {
    if (v == null) continue;
    if (k.startsWith("on") && typeof v === "function")
      e.addEventListener(k.slice(2).toLowerCase(), (event) => {
        try {
          Promise.resolve(v(event)).catch((err) => msg(err.message, true));
        } catch (err) {
          msg(err.message, true);
        }
      });
    else if (k in e) e[k] = v;
    else e.setAttribute(k, v);
  }
  for (const c of children.flat(Infinity)) if (c != null && c !== false) e.append(c);
  return e;
}
const btn = (label, func, cls = "") => h("button", { type: "button", className: cls, onClick: func }, label);
const row = (...c) => h("div", { className: "row" }, ...c);
const box = (...c) => h("div", { className: "box" }, ...c);
const field = (label, input) => h("label", { className: "field" }, h("span", {}, label), input);
const stack = (...c) => h("div", { className: "stack" }, ...c);
const tag = (text, cls = "") => h("span", { className: "tag " + cls }, text);
/** 屏幕阅读器读得到、视觉上隐藏的分隔符：可访问名称保持「甲 · 乙」。 */
const sep = () => h("span", { className: "sr-only" }, " · ");
/** 学科色点（纯装饰）。 */
const dot = (topic, cls = "") =>
  h("span", { className: "dot " + cls, style: topic ? "--c:" + color(topic) : null, "aria-hidden": "true" });
function msg(text, isError = false) {
  const n = $("#notice");
  n.textContent = text || "";
  n.className = isError ? "error" : "";
}
async function request(path, body) {
  const opts = { headers: { "X-Cloud-Key": token } };
  if (body) {
    opts.method = "POST";
    opts.headers["Content-Type"] = "application/json";
    opts.body = JSON.stringify(body);
  }
  const res = await fetch(path, opts);
  const val = await res.json();
  if (!res.ok) throw Error(val.error || "请求失败");
  return val;
}
const api = (path) => request(path);
async function act(op, payload = {}, feedback = "") {
  const result = await request("/api/action", { ...payload, op });
  await refresh();
  if (feedback) msg(feedback);
  return result;
}
function modal(title, fields, onSave, submitLabel = "保存") {
  const dialog = $("#dialog"),
    form = $("#form"),
    body = $("#fields");
  body.replaceChildren();
  $("#dialogTitle").textContent = title;
  $("#submit").textContent = submitLabel;
  const controls = {};
  for (const f of fields) {
    let control;
    if (f.type === "select" || f.type === "multi") {
      control = h("select", { multiple: f.type === "multi" });
      for (const option of f.options || []) {
        const [val, label] = Array.isArray(option) ? option : [option, option];
        control.append(
          h(
            "option",
            { value: val, selected: f.type === "multi" ? (f.value || []).includes(val) : val === f.value },
            label,
          ),
        );
      }
    } else if (f.type === "check") control = h("input", { type: "checkbox", checked: !!f.value });
    else if (f.type === "textarea") control = h("textarea", { value: f.value || "", rows: f.rows || 4 });
    else control = h("input", { type: f.type || "text", value: f.value || "" });
    control.name = f.name;
    control.required = !!f.required;
    if (f.placeholder) control.placeholder = f.placeholder;
    controls[f.name] = control;
    const wrap = field(f.label, control);
    if (f.type === "check") wrap.classList.add("check");
    body.append(wrap);
  }
  const error = h("span", { role: "alert", className: "warning" });
  body.append(error);
  form.onsubmit = async (ev) => {
    ev.preventDefault();
    const values = {};
    for (const [k, el] of Object.entries(controls))
      values[k] = el.multiple
        ? [...el.selectedOptions].map((o) => o.value)
        : el.type === "checkbox"
          ? el.checked
          : el.value;
    $("#submit").disabled = true;
    try {
      await onSave(values);
      dialog.close();
    } catch (err) {
      error.textContent = err.message;
    } finally {
      $("#submit").disabled = false;
    }
  };
  if (!dialog.open) dialog.showModal();
}
$("#close").onclick = $("#cancel").onclick = () => $("#dialog").close();
$("#dialog").addEventListener("close", () => {
  if (needsRefresh) {
    needsRefresh = false;
    refresh().catch((e) => msg(e.message, true));
  }
});
const map = new CloudMap($("#sky"), choose);
map.onTopic = (t) => {
  $("#topic").value = t;
  draw();
};
function bestRef(n, query) {
  const q = norm(query);
  if (!q) return null;
  const alias = Object.entries(n.aliasRefs || {}).find(([name]) => norm(name).includes(q));
  const candidates = n.searchRefs || n.refs;
  return (
    alias?.[1] ||
    candidates.find((r) => norm(A.state.refs[r]?.title).includes(q)) ||
    candidates.find((r) => norm(A.state.refs[r]?.text).includes(q))
  );
}
function draw() {
  if (!A.state) return;
  map.data = A.state;
  map.query = $("#query").value;
  map.topic = $("#topic").value;
  map.ai = $("#aiLayer").checked;
  map.selected = A.selected;
  map.draw();
  $("#count").textContent = A.state.nodes.length + " 个点 · " + A.state.edges.length + " 条知识联系";
  const hits = $("#hits");
  hits.replaceChildren();
  hits.hidden = !map.query && !map.topic;
  if (!hits.hidden) {
    const found = A.state.nodes.filter((n) => matches(n, map.query, map.topic));
    const related = map.edgeHits;
    hits.append(h("small", { className: "hits-count" }, found.length + related.length + " 处匹配"));
    const list = h("div", { className: "hits-list" });
    for (const n of found)
      list.append(
        h(
          "button",
          {
            type: "button",
            className: "hit" + (n.gray ? " gray" : "") + (n.id === A.selected ? " selected" : ""),
            onClick: () => {
              choose("node", n.id);
              const best = bestRef(n, map.query);
              if (best) showSource(best, map.query);
              map.reveal(n.id);
            },
          },
          dot(n.gray ? "" : n.topics[0], n.gray ? "gray" : ""),
          n.title,
        ),
      );
    for (const e of related)
      list.append(
        h(
          "button",
          {
            type: "button",
            className: "hit edge" + (e.id === A.selected ? " selected" : ""),
            onClick: () => {
              choose("edge", e.id);
              map.reveal(e.a);
            },
          },
          h("span", { className: "line " + e.mode, "aria-hidden": "true" }),
          "联系 · " + e.question,
        ),
      );
    if (!found.length && !related.length && map.query)
      list.append(h("span", { className: "hits-empty" }, "云图上没有对应的点，可以先留个灰点。"));
    hits.append(list);
  }
}
function go(page) {
  A.page = page;
  document.querySelectorAll("nav [data-page]").forEach((b) => {
    b.classList.toggle("current", b.dataset.page === page);
    if (b.dataset.page === page) b.setAttribute("aria-current", "page");
    else b.removeAttribute("aria-current");
  });
  for (const id of ["map", "study", "audit", "migrate"]) $("#" + id + "Page").hidden = id !== page;
  if (!A.state) return;
  if (page === "map") {
    draw();
    renderReader();
  } else Promise.resolve(renderDesk(page)).catch((e) => msg(e.message, true));
}
function choose(kind, id) {
  if (kind === "finding") {
    A.auditId = id;
    go("audit");
    return;
  }
  A.kind = kind;
  A.selected = id;
  A.source = "";
  A.quote = "";
  go("map");
}
function showSource(ref, quote = "") {
  A.source = ref;
  A.quote = quote;
  A.jump = true;
  go("map");
}
async function refresh() {
  const epoch = ++fetching,
    s = await api("/api/state");
  if (epoch !== fetching) return;
  A.state = s;
  jobWasActive = !!s.job;
  $(".atlas>header small").textContent = s.settings.demo ? "整版体验库 · 含已生成的 AI 样例" : "个人知识库";
  if (A.kind === "node" && !s.nodes.some((n) => n.id === A.selected)) A.selected = s.nodes[0]?.id || "";
  const topic = $("#topic"),
    old = topic.value;
  topic.replaceChildren(h("option", { value: "" }, "全部分类"));
  for (const t of [...new Set(s.nodes.flatMap((n) => n.topics))].sort())
    topic.append(h("option", { value: t }, t));
  topic.value = old;
  if (topic.selectedIndex < 0) topic.selectedIndex = 0;
  if (s.faults.length) msg(s.faults.join(" · "), true);
  else if (s.job) msg(s.job.progress);
  go(A.page);
}
async function poll() {
  try {
    const job = await api("/api/job");
    if (job) {
      jobWasActive = true;
      msg(job.progress);
    } else if (jobWasActive) {
      if ($("#dialog").open || isWriting()) needsRefresh = true;
      else {
        await refresh();
        const last = A.state.runs.at(-1);
        msg(last?.status === "failed" ? last.error : "任务已完成", last?.status === "failed");
      }
    }
  } catch (err) {
    msg(err.message, true);
  }
  setTimeout(poll, 3000);
}
function isWriting() {
  return (
    ["TEXTAREA", "INPUT"].includes(document.activeElement?.tagName) && document.activeElement !== $("#query")
  );
}
window.addEventListener("focus", () => {
  if ($("#dialog").open || isWriting()) return;
  refresh().catch((e) => msg(e.message, true));
});
document.querySelectorAll("nav [data-page]").forEach((b) => (b.onclick = () => go(b.dataset.page)));
$("#query").oninput = () => {
  if (A.page !== "map") go("map");
  else draw();
};
$("#query").onkeydown = (e) => {
  if (e.key === "Enter") $("#hits button")?.click();
};
document.addEventListener("keydown", (e) => {
  if (e.key !== "/" || e.ctrlKey || e.metaKey || e.altKey || $("#dialog").open) return;
  const t = document.activeElement;
  if (t && (["INPUT", "TEXTAREA", "SELECT"].includes(t.tagName) || t.isContentEditable)) return;
  e.preventDefault();
  $("#query").focus();
  $("#query").select();
});
$("#topic").onchange = $("#aiLayer").onchange = draw;
$("#taxonomy").onclick = () => {
  const current = A.state.nodes.find((n) => n.id === A.selected && A.kind === "node");
  const defaultScheme = A.state.settings.taxonomy || "personal";
  const refs = categoryIndex.map(([code, path]) => [path, code + "　" + path]);
  const personal = [...new Set(A.state.nodes.flatMap((n) => n.topics))].sort().map((t) => [t, t]);
  const options = [["", "仅保存分类依据"], ...personal, ...refs];
  modal(
    "分类与检索依据",
    [
      {
        name: "scheme",
        label: "建库和后续维护共同参考",
        type: "select",
        value: defaultScheme,
        options: [
          ["personal", "沿用个人主题和课程"],
          ["clc", "参考中国图书馆分类法"],
        ],
      },
      {
        name: "topic",
        label: current ? "可同时给「" + current.title + "」添加一个入口" : "可选分类入口",
        type: "select",
        options,
      },
    ],
    async (v) => {
      await act("taxonomy", { scheme: v.scheme });
      if (v.topic && current)
        await act(
          "node",
          { ...current, topics: [...new Set([...current.topics, v.topic])] },
          "已添加分类入口",
        );
      else if (v.topic) {
        $("#query").value = leaf(v.topic);
        draw();
      }
      msg("已保存分类依据");
    },
  );
  $("#fields").append(
    h(
      "small",
      {},
      "这里只列常用类目。可在“整理知识点”录入其他分类或课程。 ",
      h(
        "a",
        {
          href: "https://library.fudan.edu.cn/e8/ae/c42800a518318/page.htm",
          target: "_blank",
          rel: "noopener",
        },
        "查中图法总表",
      ),
    ),
  );
};
$("#fit").onclick = () => map.home();
$("#zoomIn").onclick = () => map.scale(1.25);
$("#zoomOut").onclick = () => map.scale(0.8);
function refOptions() {
  return Object.entries(A.state.refs).map(([k, r]) => [
    k,
    (k.startsWith("@") ? "段落 · " : "笔记 · ") + r.title + " · " + r.path,
  ]);
}
function nodeFields(n, seed = "") {
  return [
    { name: "title", label: "知识点或问题", value: n?.title || seed, required: true },
    {
      name: "topics",
      label: "分类或课程（多个用 | 分隔）",
      value: (n?.topics || []).join(" | "),
      placeholder: "计算机 / 网络 | 课程 / 计算机网络",
    },
    { name: "aliases", label: "旧称、用途或其他入口（用 | 分隔）", value: (n?.aliases || []).join(" | ") },
    { name: "context", label: "场景、出处或当时的想法（可空）", type: "textarea", value: n?.context },
    {
      name: "refs",
      label: "关联的正文或段落（可多选）",
      type: "multi",
      value: n?.refs || [],
      options: refOptions(),
    },
    { name: "gray", label: "灰点 · 想进一步了解", type: "check", value: n ? n.gray : true },
    { name: "rusty", label: "生疏，留待复习", type: "check", value: n?.rusty },
  ];
}
function editNode(n = null, seed = "") {
  modal(n ? "整理知识点" : "留下灰点", nodeFields(n, seed), async (v) => {
    const key = await act("node", { ...v, id: n?.id }, "知识点已保存");
    choose("node", key);
  });
}
$("#newNode").onclick = () => editNode(null, $("#query").value);
function editEdge(n, e = null) {
  const opts = A.state.nodes.filter((x) => x.id !== n.id).map((x) => [x.id, x.title]);
  if (!opts.length) {
    msg("需要先有两个知识点。");
    return;
  }
  const b = e ? (e.a === n.id ? e.b : e.a) : opts[0][0];
  modal(
    e ? "整理这条联系" : "记下一条联系",
    [
      { name: "b", label: "另一端", type: "select", value: b, options: opts },
      { name: "question", label: "你想追问或已经讲清的联系", value: e?.question, required: true },
      {
        name: "mode",
        label: "我目前的判断",
        type: "select",
        value: e?.mode || "guess",
        options: Object.entries(edgeTypes),
      },
      {
        name: "evidence",
        label: "解释这一步的正文（走通时必选）",
        type: "select",
        value: e?.evidence || "",
        options: [["", "尚未记录"], ...refOptions()],
      },
      { name: "rusty", label: "生疏，留待复习", type: "check", value: e?.rusty },
    ],
    async (v) => {
      const id = await act("edge", { ...v, id: e?.id, a: n.id }, "联系已记入云图");
      choose("edge", id);
    },
  );
}
function capture(id, title, body = "") {
  const requestId = crypto.randomUUID();
  modal(
    "凝练到笔记",
    [
      { name: "title", label: "标题", value: title, required: true },
      {
        name: "body",
        label: "审阅后存入的 Markdown 正文",
        type: "textarea",
        rows: 10,
        value: body,
        required: true,
      },
    ],
    (v) => act("capture", { ...v, id, request: requestId }, "正文已保存并关联到学习对象"),
    "写入笔记",
  );
}
function mergeNode(n) {
  const options = A.state.nodes.filter((x) => x.id !== n.id && x.refs.length).map((x) => [x.id, x.title]);
  if (!options.length) {
    msg("还没有可以接收正文的知识点。");
    return;
  }
  modal(
    "将「" + n.title + "」归入已有知识点",
    [{ name: "into", label: "保留在图上的知识点（保留原问题入口）", type: "select", options }],
    async (v) => {
      const id = await act("merge", { ...v, from: n.id }, "已归入正文，原问题可搜索");
      choose("node", id);
    },
    "确认整理",
  );
}
function studyAt(id) {
  A.studyId = id;
  go("study");
}
function positions(text, needle, occurrence) {
  const found = [];
  if (!needle) return found;
  let at = 0,
    index = 0;
  while ((at = text.indexOf(needle, at)) !== -1) {
    index++;
    if (!occurrence || index === occurrence) found.push(at);
    at += needle.length;
  }
  return found;
}
function commented(text, offset, comments, highlight, cls = "prose", inline = false) {
  const para = h("div", { className: cls });
  para.append(inline ? inlineMarks(text) : document.createTextNode(text));
  const ends = new Map();
  for (const c of comments) {
    const end = c.end - offset;
    if (end <= 0 || end > text.length) continue;
    if (!ends.has(end)) ends.set(end, []);
    ends.get(end).push(c.f);
  }
  const start = highlight ? Math.max(0, highlight[0] - offset) : 0;
  const end = highlight ? Math.min(text.length, highlight[1] - offset) : 0;
  if (!ends.size && end <= start) return para;
  const bounds = new Set(ends.keys());
  if (start < end) {
    bounds.add(start);
    bounds.add(end);
  }
  const cuts = [...bounds].filter((n) => n > 0).sort((a, b) => a - b);
  const walker = document.createTreeWalker(para, NodeFilter.SHOW_TEXT),
    nodes = [];
  while (walker.nextNode()) nodes.push(walker.currentNode);
  let pos = 0,
    next = 0;
  for (const node of nodes) {
    const limit = pos + node.length;
    const hidden = node.parentElement.closest(".md-inline-mark");
    const fragment = document.createDocumentFragment();
    let last = pos;
    function appendUntil(cursor) {
      if (cursor <= last) return;
      const piece = node.data.slice(last - pos, cursor - pos);
      if (hidden) fragment.append(h("span", { className: "md-inline-mark" }, piece));
      else fragment.append(start <= last && cursor <= end ? h("mark", {}, piece) : piece);
      last = cursor;
    }
    while (next < cuts.length && cuts[next] <= limit) {
      const cursor = cuts[next++];
      appendUntil(cursor);
      for (const f of ends.get(cursor) || []) {
        const detail = h(
          "span",
          { hidden: true, className: "comment-detail" },
          " " + f.summary + " ",
          btn("查看依据", () => choose("finding", f.id), "linkbtn"),
        );
        const button = btn(
          "◦ " + (f.kind === "error" ? "待核" : "提示"),
          () => {
            detail.hidden = !detail.hidden;
            button.setAttribute("aria-expanded", String(!detail.hidden));
          },
          "comment" + (f.kind === "error" ? " error" : ""),
        );
        button.setAttribute("aria-label", "展开巡查评论：" + f.summary);
        button.setAttribute("aria-expanded", "false");
        fragment.append(button, detail);
      }
    }
    appendUntil(limit);
    (hidden || node).replaceWith(fragment);
    pos = limit;
  }
  return para;
}
/* ── 轻量 Markdown 分块：只识别块级结构（标题、列表、引用、代码、表格），
   不改动字符，偏移量与评论、检索高亮保持一致。 ── */
function mdBlocks(text) {
  const blocks = [];
  let pos = 0,
    fence = false,
    cur = null;
  for (const line of text.split("\n")) {
    const start = pos,
      end = pos + line.length;
    pos = end + 1;
    let kind;
    const isFence = /^\s*(```|~~~)/.test(line);
    if (fence || isFence) {
      kind = "code";
      if (isFence) fence = !fence;
    } else if (!line.trim()) kind = "";
    else if (/^#{1,6}\s/.test(line)) kind = "h" + Math.min(4, line.match(/^#+/)[0].length);
    else if (/^\s*([-*+]|\d+[.)、])\s/.test(line)) kind = "li";
    else if (/^\s*>/.test(line)) kind = "quote";
    else if (/^\s*\|/.test(line)) kind = "table";
    else if (/^\s*([-*_]\s*){3,}$/.test(line)) kind = "hr";
    else kind = "p";
    if (!kind) {
      cur = null;
      continue;
    }
    if (cur && cur.kind === kind && ["p", "code", "quote", "table"].includes(kind)) cur.end = end;
    else blocks.push((cur = { kind, start, end }));
    if (kind === "code" && isFence && !fence) cur = null;
  }
  return blocks;
}
/* 先从整段原文识别标记，保留定界符的源码位置，再叠加评论和检索。 */
function inlineMarks(text) {
  const tokens = [],
    openBold = [],
    ticks = new Map();
  for (const m of Array.from(text.matchAll(/\x60+/g)).reverse()) {
    const width = m[0].length;
    if (!ticks.has(width)) ticks.set(width, []);
    ticks.get(width).push(m.index);
  }
  const scan = /\\[\\*\x60]|\x60+|\*+/g;
  let m;
  while ((m = scan.exec(text))) {
    const [run] = m,
      start = m.index,
      end = scan.lastIndex;
    if (run[0] === "\\") {
      tokens.push({ start, end: start + 1, kind: "escape" });
    } else if (run.charCodeAt(0) === 96) {
      const ends = ticks.get(run.length);
      while (ends?.length && ends.at(-1) <= start) ends.pop();
      if (!ends?.length) continue;
      const close = ends.pop();
      tokens.push({ start, content: end, close, end: close + run.length, kind: "code" });
      scan.lastIndex = close + run.length;
    } else if (run === "**") {
      const before = text[start - 1] ?? " ",
        after = text[end] ?? " ";
      const punctuation = /[\p{P}\p{S}]/u;
      const canOpen =
        !/\s/.test(after) && (!punctuation.test(after) || /\s/.test(before) || punctuation.test(before));
      const canClose =
        !/\s/.test(before) && (!punctuation.test(before) || /\s/.test(after) || punctuation.test(after));
      if (canClose && openBold.length) {
        openBold.pop().kind = "open";
        tokens.push({ start, end, kind: "close" });
      } else if (canOpen) {
        const opener = { start, end, kind: "literal" };
        tokens.push(opener);
        openBold.push(opener);
      }
    }
  }
  const fragment = document.createDocumentFragment(),
    parents = [fragment];
  const marker = (part) => h("span", { className: "md-inline-mark" }, part);
  let last = 0;
  for (const token of tokens) {
    if (token.kind === "literal") continue;
    let parent = parents.at(-1);
    if (last < token.start) parent.append(text.slice(last, token.start));
    if (token.kind === "code") {
      const raw = text.slice(token.content, token.close);
      const pad = raw.startsWith(" ") && raw.endsWith(" ") && /[^ ]/.test(raw) ? 1 : 0;
      parent.append(
        marker(text.slice(token.start, token.content + pad)),
        h("code", {}, text.slice(token.content + pad, token.close - pad)),
        marker(text.slice(token.close - pad, token.end)),
      );
    } else {
      if (token.kind === "close") {
        parents.pop();
        parent = parents.at(-1);
      }
      parent.append(marker(text.slice(token.start, token.end)));
      if (token.kind === "open") {
        const strong = h("strong", {});
        parent.append(strong);
        parents.push(strong);
      }
    }
    last = token.end;
  }
  if (last < text.length) parents.at(-1).append(text.slice(last));
  return fragment;
}
function mdView(text, offset = 0, comments = [], highlight = null) {
  const wrap = h("div", { className: "md" });
  for (const b of mdBlocks(text)) {
    const slice = text.slice(b.start, b.end);
    if (b.kind === "hr") {
      wrap.append(h("hr", {}));
      continue;
    }
    const lead = (
      b.kind[0] === "h" ? /^#{1,6}\s+/ : b.kind === "li" ? /^\s*([-*+]|\d+[.)、])\s+/ : null
    )?.exec(slice);
    const cut = lead ? lead[0].length : 0;
    const block = commented(
      slice.slice(cut),
      offset + b.start + cut,
      comments,
      highlight,
      "prose md-" + b.kind,
      b.kind !== "code" && b.kind !== "table",
    );
    if (lead)
      block.prepend(
        h(
          "span",
          {
            className: "md-mark" + (b.kind === "li" && /^[-*+]$/.test(lead[1]) ? " bullet" : ""),
            "aria-hidden": b.kind[0] === "h" ? "true" : null,
          },
          lead[0],
        ),
      );
    wrap.append(block, "\n");
  }
  return wrap;
}
async function readSource(ref, query = "", occurrence = 1) {
  const wrap = h("article", { className: "paper" });
  try {
    const data = await api("/api/read?ref=" + encodeURIComponent(ref));
    const open = async () => {
      const repair = data.repair && window.confirm("可更新共享算例链接后打开。按取消则保留原链接直接打开。");
      await request("/api/action", { op: "open", ref, repair });
      msg("已将源文件交给默认 Markdown 编辑器");
    };
    const reuse = () =>
      modal(
        "在另一篇笔记中引用",
        [
          {
            name: "into",
            label: "选择要加入此段的笔记",
            type: "select",
            required: true,
            options: Object.entries(A.state.refs)
              .filter(([k, r]) => r.doc === k && k !== data.doc && r.kind === "note")
              .map(([k, r]) => [k, r.title]),
          },
        ],
        (v) => act("reuse", { ...v, ref }, "已写入引用，两处使用同一份正文。"),
        "加入引用",
      );
    wrap.append(
      h(
        "header",
        { className: "paper-head" },
        h("small", { className: "path" }, data.path),
        row(h("h3", {}, data.title), btn("打开原文", open, "quiet"), btn("引用到另一篇", reuse, "linkbtn")),
      ),
    );
    const comments = [];
    for (const f of A.state.findings.filter((x) => ["new", "later", "handled"].includes(x.status))) {
      for (const e of f.evidence) {
        const original = A.state.refs[e.ref];
        if (!original || !(e.ref === ref || (!ref.startsWith("@") && original.doc === ref))) continue;
        const shift = e.ref === ref ? 0 : Array.from(data.text).slice(0, original.start).join("").length;
        for (const at of positions(original.text, e.quote, e.occurrence || 1)) {
          comments.push({ end: shift + at + e.quote.length, f });
        }
      }
    }
    const match = positions(data.text.toLocaleLowerCase(), query.toLocaleLowerCase(), occurrence)[0];
    const highlight = match === undefined ? null : [match, match + query.length];
    let offset = 0;
    for (const part of data.parts) {
      if (part.kind === "text") {
        const start = data.text.indexOf(part.text, offset);
        wrap.append(mdView(part.text, start, comments, highlight));
        offset = start + part.text.length;
      } else if (part.kind === "example" || part.kind === "source")
        wrap.append(
          h(
            "div",
            { className: "embedded " + part.kind },
            tag(part.kind === "example" ? "共享算例" : "共用正文", "plain"),
            h("h3", {}, part.title),
            mdView(part.text),
            btn(
              part.kind === "example" ? "打开共享算例" : "打开共用正文",
              async () => {
                await request("/api/action", { op: "open", ref: part.ref });
                msg("已打开源文件");
              },
              "linkbtn",
            ),
          ),
        );
      else wrap.append(h("p", { className: "warning" }, part.text));
    }
    if (!data.parts.length) wrap.append(h("p", { className: "small" }, "该位置暂时没有正文。"));
  } catch (err) {
    wrap.append(h("p", { className: "warning" }, err.message));
  }
  return wrap;
}
function crumbs(topics) {
  const out = h("small", { className: "eyebrow crumbs" });
  topics.forEach((t, i) => {
    if (i) out.append(h("span", { className: "crumb-sep" }, "　·　"));
    out.append(h("span", { className: "crumb" }, dot(t), t));
  });
  return out;
}
function edgeButton(e) {
  return h(
    "button",
    { type: "button", className: "relation " + e.mode, onClick: () => choose("edge", e.id) },
    h("span", { className: "line " + e.mode, "aria-hidden": "true" }),
    h("span", { className: "relation-kind" }, edgeTypes[e.mode]),
    sep(),
    h("span", { className: "relation-q" }, e.question),
    e.rusty ? h("span", { className: "review-dot", "aria-hidden": "true" }) : null,
  );
}
let renderId = 0;
async function renderReader() {
  const epoch = ++renderId,
    p = $("#reader");
  p.replaceChildren();
  const s = A.state;
  const n = s.nodes.find((x) => x.id === A.selected),
    e = s.edges.find((x) => x.id === A.selected);
  const add = stack();
  p.append(add);
  if (A.kind === "domains") {
    const [a, b] = JSON.parse(A.selected);
    add.append(
      h("small", { className: "eyebrow" }, "跨领域联系"),
      h("h2", { className: "title" }, dot(a), leaf(a) + " ↔ ", dot(b), leaf(b)),
      h("small", { className: "path" }, a + "　↔　" + b),
    );
    const nodes = new Map(s.nodes.map((node) => [node.id, node]));
    const list = h("div", { className: "cross" });
    for (const link of map.aggregates?.get(A.selected) || []) {
      if (link.id) {
        list.append(
          box(
            tag(edgeTypes[link.mode], link.mode === "known" ? "known" : "gray"),
            btn(link.question, () => choose("edge", link.id), "linkbtn"),
          ),
        );
      } else {
        const links = [link.a, link.b]
          .filter(Boolean)
          .map((id) => btn(nodes.get(id)?.title || id, () => choose("node", id), "linkbtn"));
        list.append(box(tag(link.label, "gray"), row(...links)));
      }
    }
    add.append(list);
    return;
  }
  if (A.source) {
    add.append(
      row(
        btn(
          "‹ 返回知识点",
          () => {
            A.source = "";
            renderReader();
          },
          "linkbtn back",
        ),
      ),
    );
    if (n)
      add.append(
        h("p", { className: "source-of" }, dot(n.gray ? "" : n.topics[0], n.gray ? "gray" : ""), n.title),
      );
    const content = await readSource(A.source, A.quote);
    if (epoch !== renderId) return;
    add.append(content);
    if (A.jump) {
      A.jump = false;
      const mark = content.querySelector("mark");
      if (mark) {
        mark.classList.add("jump");
        const smooth = !window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
        mark.scrollIntoView({ block: "center", behavior: smooth ? "smooth" : "auto" });
      }
    }
    return;
  }
  if (A.kind === "edge" && e) {
    const a = s.nodes.find((x) => x.id === e.a),
      b = s.nodes.find((x) => x.id === e.b);
    add.append(
      h(
        "header",
        { className: "reader-head" },
        h("small", { className: "eyebrow" }, "知识联系"),
        h("h2", { className: "title" }, e.question),
        row(
          tag(edgeTypes[e.mode], e.mode === "known" ? "known" : "gray"),
          e.rusty ? tag("生疏待复习", "review") : null,
        ),
      ),
      h(
        "div",
        { className: "ends" },
        btn(
          [dot(a?.gray ? "" : a?.topics[0], a?.gray ? "gray" : ""), a?.title || e.a],
          () => choose("node", e.a),
          "end",
        ),
        h("span", { className: "line " + e.mode, "aria-hidden": "true" }),
        h("span", { className: "sr-only" }, "↔"),
        btn(
          [dot(b?.gray ? "" : b?.topics[0], b?.gray ? "gray" : ""), b?.title || e.b],
          () => choose("node", e.b),
          "end",
        ),
      ),
      row(
        btn("记录判断", () => editEdge(a, e), "primary"),
        btn("写下这一步", () => capture(e.id, e.question)),
        btn("和 AI 学习", () => studyAt(e.id), "ai"),
      ),
    );
    if (e.evidence) {
      const block = await readSource(e.evidence);
      if (epoch === renderId) add.append(block);
    } else add.append(h("p", { className: "hint" }, "可以先保留这个疑问，想通后把解释写进笔记。"));
    for (const r of (e.notes || []).filter((r) => r !== e.evidence)) {
      const block = await readSource(r);
      if (epoch === renderId) add.append(h("small", { className: "section-label" }, "补充笔记"), block);
    }
    return;
  }
  if (!n) {
    add.append(
      h("h2", { className: "title" }, "从一个问题开始"),
      btn("留个灰点", () => editNode(), "gray-action"),
    );
    return;
  }
  add.append(
    h(
      "header",
      { className: "reader-head" },
      crumbs(n.topics),
      h("h2", { className: "title" }, n.title),
      row(
        tag(n.gray ? "待了解" : "已有内容", n.gray ? "gray" : "known"),
        n.rusty ? tag("生疏待复习", "review") : null,
      ),
    ),
    ...(n.context ? [h("p", { className: "prose context" }, n.context)] : []),
    h(
      "div",
      { className: "actions" },
      row(
        btn("整理知识点", () => editNode(n)),
        btn("联系另一个点", () => editEdge(n)),
        btn("和 AI 学习", () => studyAt(n.id), "primary ai"),
      ),
      row(
        btn("写进笔记", () => capture(n.id, n.title), "linkbtn"),
        n.refs.length ? btn("归入另一个点", () => mergeNode(n), "linkbtn") : null,
      ),
    ),
  );
  const adjacent = s.edges.filter((e) => e.a === n.id || e.b === n.id);
  const sections = s.structure.filter((link) => link.label === "篇内小节" && link.a === n.id).length;
  if (sections || adjacent.length)
    add.append(
      h(
        "small",
        { className: "section-label" },
        [
          sections ? sections + " 个篇内知识点" : "",
          adjacent.length ? adjacent.length + " 条本人记录的联系" : "",
        ]
          .filter(Boolean)
          .join("　·　"),
      ),
    );
  if (adjacent.length) add.append(h("div", { className: "relations" }, ...adjacent.map(edgeButton)));
  if (n.aliases.length) add.append(h("small", { className: "aliases" }, "其他入口　" + n.aliases.join("、")));
  const embedded = new Set(n.refs.flatMap((ref) => s.refs[ref]?.embeds || []));
  for (const ref of n.refs.filter((r, i) => !i || !embedded.has(r))) {
    const block = await readSource(ref);
    if (epoch !== renderId) return;
    add.append(block);
  }
}
refresh()
  .then(() => poll())
  .catch((e) => msg(e.message, true));
