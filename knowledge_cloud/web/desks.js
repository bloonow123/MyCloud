import { get, submitReview } from "./api.js";
import { h, btn, row, box, stack, field, tag, select, modal, msg } from "./dom.js";
import { markdownView, highlightTerms } from "./markdown.js";
import { capture, readArticle, edgeModes } from "./reader.js";

const findingStates = {
  new: "待评阅",
  later: "暂放",
  handled: "已处理待复核",
  kept: "保留原样",
  hidden: "隐藏",
  closed: "已退场",
};
const kinds = {
  error: "表述待核",
  boundary: "知识边界",
  merge: "可合并",
  connection: "可能的联系",
  explore: "库外探索",
};
const itemStates = { pending: "待审", later: "暂放", applied: "已迁入", excluded: "已排除" };
const jobs = { study: "学习讲解", audit: "知识巡查", analyze: "精读与编排", draft: "拟稿" };
const runStates = { completed: "完成", failed: "失败", running: "进行中", interrupted: "已中断" };
const drafts = new Map();
const small = (text) => h("small", {}, text);
const stamp = (value) => (value ? value + " UTC+08:00" : "");
function page(title) {
  return h("div", { className: "stack desk-page" }, h("h1", {}, title));
}
function picker(label, options, value, change) {
  const el = select(options, value, label);
  el.addEventListener("change", async () => {
    try {
      await change(el.value);
    } catch (e) {
      msg(e.message, true);
    }
  });
  return el;
}
function disclosure(label, build, after) {
  const el = h("details", {}, h("summary", {}, label));
  let loaded = false;
  el.addEventListener("toggle", async () => {
    if (loaded || !el.open) return;
    loaded = true;
    try {
      const content = await build();
      el.append(content);
      after?.(content);
    } catch (e) {
      el.append(h("p", { className: "warning" }, e.message));
    }
  });
  return el;
}
function runHistory(kinds) {
  return disclosure("任务记录", async () => {
    const runs = (await get("runs")).filter((r) => kinds.includes(r.kind));
    return stack(
      ...(runs.length
        ? runs.map((r) =>
            box(
              small(stamp(r.ended || r.created_at)),
              row(jobs[r.kind], tag(runStates[r.status] || r.status)),
              r.error ? h("p", { className: "warning" }, r.error) : small(r.progress || ""),
            ),
          )
        : [small("尚无运行记录")]),
    );
  });
}
function start(app, kind, payload = {}) {
  return app.act("job", { kind, ...payload }, "已启动" + jobs[kind]);
}
function railButton(label, title, selected, run) {
  return btn(
    [h("small", { className: "rail-kind" }, label), h("span", { className: "rail-title" }, title)],
    run,
    selected ? "selected" : "",
  );
}

export async function studyPage(app) {
  const out = page("学习与复习");
  const subjects = [
    ...app.state.nodes.map((n) => ({
      ...n,
      type: "node",
      status: n.rusty ? "待复习" : n.gray ? "灰点" : "已有内容",
    })),
    ...app.state.edges.map((e) => ({ ...e, type: "edge", title: e.question, status: edgeModes[e.mode] })),
  ];
  const subject =
    subjects.find((n) => n.id === app.studyId) ||
    subjects.find((n) => n.id === app.selection.id) ||
    subjects[0];
  if (!subject) {
    out.append(h("p", {}, "先在云图留一个想了解的点。"));
    return out;
  }
  const key = subject.id;
  const history = await get("study", { target_id: key });
  const choose = picker(
    "学习的知识点或联系",
    subjects.map((n) => [n.id, n.status + " · " + n.title]),
    key,
    (id) => app.study(id),
  );
  out.append(
    row(
      choose,
      tag(subject.status),
      btn("回到云图", () => app.choose(subject.type, key), "linkbtn"),
    ),
  );
  const input = h("textarea", { rows: 4, value: drafts.get(key) || "", placeholder: "想弄清哪一步？" });
  input.oninput = () => drafts.set(key, input.value);
  const ask = btn(
    "和 AI 讨论",
    async () => {
      if (!input.value.trim()) {
        input.focus();
        return;
      }
      await start(app, "study", { target_id: key, question: input.value.trim() });
    },
    "primary ai",
  );
  const left = h(
    "div",
    { className: "ask-panel" },
    field("这次想弄清的问题", input),
    row(ask),
    runHistory(["study"]),
  );
  const log = h("div", { className: "study-log" });
  if (history.length) log.append(h("h2", {}, "学习记录"));
  for (const reply of [...history].reverse()) {
    const card = h(
      "article",
      { className: "box reply" },
      small(stamp(reply.created_at)),
      h("h3", {}, reply.question),
    );
    if (reply.recap) card.append(h("blockquote", { className: "quote" }, reply.recap));
    card.append(markdownView(reply.explanation));
    for (const m of Array.isArray(reply.materials) ? reply.materials : []) {
      const title = m?.title || (typeof m === "string" ? m : "阅读材料");
      const link = /^https?:\/\/[^\s]+$/i.test(m?.url)
        ? h("a", { href: m.url, target: "_blank", rel: "noopener noreferrer" }, title)
        : title;
      card.append(row(link, small(m?.why || "")));
    }
    for (const idea of Array.isArray(reply.frontier) ? reply.frontier : []) {
      if (typeof idea !== "string" || !idea.trim()) continue;
      const known = app.state.nodes.find((n) => n.title === idea);
      card.append(
        row(
          idea,
          known
            ? btn("查看知识点", () => app.choose("node", known.id), "linkbtn")
            : btn(
                "留作灰点",
                () =>
                  app.act(
                    "save_node",
                    {
                      title: idea,
                      gray: true,
                      context: "来自「" + subject.title + "」的学习讨论。",
                      topics: subject.topics || [],
                    },
                    "已留作灰点",
                  ),
                "linkbtn",
              ),
        ),
      );
    }
    card.append(
      btn(
        "凝练入库",
        () => capture(app, key, subject.title, reply.draft || reply.explanation, "study-" + reply.id),
        "primary",
      ),
    );
    log.append(card);
  }
  out.append(h("div", { className: "study-grid" + (history.length ? "" : " entry-only") }, left, log));
  return out;
}

export async function auditPage(app) {
  const out = page("AI 巡查"),
    interval = app.state.settings.interval;
  const options = new Map([
    ["0", "仅手动"],
    ["1", "每天"],
    ["7", "每七天"],
    ["30", "每三十天"],
  ]);
  if (!options.has(String(interval))) options.set(String(interval), "每 " + interval + " 天");
  out.append(
    row(
      btn("开始本轮巡查", () => start(app, "audit"), "primary ai"),
      app.state.settings.mode !== "trial" && field(
        "程序运行时自动巡查",
        picker("巡查周期", [...options], String(interval), (v) =>
          app.act("update_settings", { interval: Number(v) }, "已更新巡查周期"),
        ),
      ),
    ),
    runHistory(["audit"]),
  );
  const filter = app.auditFilter || "new";
  const list = (await get("audit", { status: filter })).sort(
    (a, b) => Number(b.kind === "error") - Number(a.kind === "error"),
  );
  out.append(
    row(
      h("h2", {}, "巡查提示"),
      picker("筛选巡查状态", [["all", "全部"], ...Object.entries(findingStates)], filter, (v) => {
        app.auditFilter = v;
        app.auditId = null;
        return app.render();
      }),
      small(list.length + " 项"),
    ),
  );
  const chosen = list.find((f) => f.id === app.auditId) || list[0];
  if (!chosen) {
    out.append(small("这个状态下没有巡查提示。"));
    return out;
  }
  const rail = h(
    "div",
    { className: "rail" },
    list.map((f) =>
      railButton(kinds[f.kind] + " · " + findingStates[f.status], f.summary, f.id === chosen.id, () => {
        app.auditId = f.id;
        return app.render();
      }),
    ),
  );
  const f = await get("audit", { finding_id: chosen.id });
  const detail = h(
    "article",
    { className: "detail" },
    row(tag(kinds[f.kind], "ai"), tag(findingStates[f.status] || "待评阅")),
    h("h2", {}, f.summary),
    f.cause && h("p", {}, f.cause),
    f.advice && markdownView(f.advice),
    f.reason && h("p", { className: "quote" }, f.reason),
  );
  for (const e of f.evidence) {
    const excerpt = box(h("blockquote", { className: "quote" }, e.quote), small(e.context));
    excerpt.classList.add("evidence");
    excerpt.append(
      disclosure(
        "展开对照完整原文",
        () => readArticle(app, { doc_id: e.doc_id }, { tools: false, locate: e }),
        (article) => {
          highlightTerms(article, e.quote);
          article.querySelector("[data-located]")?.scrollIntoView({ block: "nearest" });
        },
      ),
    );
    detail.append(excerpt);
  }
  const update = (status, reason = "") =>
    app.act("update_finding", { finding_id: f.id, status, reason }, "巡查状态已更新");
  detail.append(
    row(
      btn("已处理待复核", () => update("handled")),
      btn("暂放", () => update("later")),
      btn("隐藏", () => update("hidden")),
      btn("保留原样", () =>
        modal(
          "保留原样的理由",
          [{ name: "reason", label: "判断依据", type: "textarea", value: f.reason, required: true }],
          (v) => update("kept", v.reason),
        ),
      ),
      btn(
        "收作灰点",
        async () => {
          await app.act(
            "finding_to_gray_node",
            { finding_id: f.id, title: f.summary, context: f.advice || f.cause, mark_handled: true },
            "已收作灰点，原提示待复核",
          );
        },
        "gray-action",
      ),
    ),
  );
  out.append(h("div", { className: "split" }, rail, detail));
  return out;
}

async function original(version, path) {
  const data = await get("original", { version, path });
  return stack(small(data.rel_path), markdownView(data.text, { assets: data.assets }));
}
function reviewPanel(app, m, item) {
  const key = m.version + "/" + item.id,
    frozen = item.status === "applied" || !!item.pending_commit_json;
  const initial = {
    title: item.title,
    target_rel_path: item.target_rel_path,
    topics: (item.topics || []).join(" | "),
    draft: item.draft,
    reason: item.reason,
  };
  const values = frozen ? initial : { ...initial, ...drafts.get(key) };
  const controls = {};
  const panel = h(
    "article",
    { className: "detail" },
    row(tag(itemStates[item.status]), small(item.sources.join("、"))),
    h("h2", {}, item.title),
  );
  for (const path of item.sources)
    panel.append(disclosure("对照原稿 · " + path, () => original(m.version, path)));
  for (const [name, label] of Object.entries({
    title: "标题",
    target_rel_path: "目标相对路径",
    topics: "分类（以 | 分隔）",
    draft: "审阅稿 · Markdown",
    reason: "审阅说明",
  })) {
    const el = h(name === "draft" ? "textarea" : "input", {
      rows: name === "draft" ? 14 : undefined,
      value: values[name] || "",
      disabled: frozen,
    });
    el.name = name;
    el.oninput = () => drafts.set(key, { ...drafts.get(key), [name]: el.value });
    controls[name] = el;
    panel.append(field(label, el));
  }
  if (item.pending_commit_json) {
    panel.append(
      btn(
        "按已确认的稿件继续迁入",
        () =>
          app.act(
            "apply_decision",
            { version: m.version, item_id: item.id, decision: "applied" },
            "已完成迁入",
          ),
        "primary",
      ),
    );
  }
  if (frozen) return panel;
  const load = (body) => {
    controls.draft.value = body;
    controls.draft.oninput();
  };
  if (item.ai_draft)
    panel.append(
      box(
        tag("手工稿与新 AI 稿并存", "ai"),
        disclosure("对照 AI 新稿", () => markdownView(item.ai_draft)),
        btn("载入 AI 新稿", () => load(item.ai_draft), "linkbtn"),
      ),
    );
  const decide = async (decision) => {
    const payload = Object.fromEntries(Object.entries(controls).map(([k, el]) => [k, el.value]));
    payload.title = payload.title.trim();
    payload.target_rel_path = payload.target_rel_path.replaceAll("\\", "/").split("/").filter((s) => s !== ".").join("/");
    payload.topics = [
      ...new Set(
        payload.topics
          .split("|")
          .map((t) => t.trim())
          .filter(Boolean),
      ),
    ];
    if (!payload.title.trim() || !payload.target_rel_path.trim()) throw new Error("请填写标题与目标路径");
    if (decision === "applied" && !window.confirm("确认将审阅稿迁入 " + payload.target_rel_path + "？"))
      return;
    await submitReview(item, { ...payload, version: m.version, item_id: item.id }, decision);
    drafts.delete(key);
    msg(decision === "applied" ? "已确认迁入" : "已保存审阅决定");
    await app.refresh();
  };
  panel.append(
    row(
      btn("载入原稿正文", async () => {
        const data = await get("original-draft", { version: m.version, item_id: item.id });
        load(data.body);
      }),
      btn("生成 AI 稿", () => start(app, "draft", { item_id: item.id }), "ai"),
    ),
    row(
      btn("保存审阅稿", () => decide("save_draft")),
      btn("确认迁入", () => decide("applied"), "primary"),
      btn("暂放", () => decide("later")),
      btn("排除", () => decide("excluded")),
    ),
  );
  return panel;
}

export async function migrationPage(app) {
  const m = await get("migration"),
    out = page("首次建图");
  const source = app.state.source_name;
  const snapshot = btn(m.version ? "更新原稿快照" : "建立原稿快照", () =>
    app.act("snapshot", {}, "原稿快照已就绪"),
  );
  snapshot.disabled = !source;
  out.append(
    row(
      tag(source || "未指定原稿目录"),
      snapshot,
      m.version && btn("精读与整体编排", () => start(app, "analyze"), "primary ai"),
    ),
    runHistory(["analyze", "draft"]),
  );
  if (!m.version) {
    out.append(small(source ? "建立快照后可逐篇核对原稿。" : "启动时可通过 --source 指定独立原稿目录。"));
    return out;
  }
  const reads = new Map();
  for (const r of m.reads) {
    if (!reads.has(r.path)) reads.set(r.path, []);
    reads.get(r.path).push(r);
  }
  out.append(
    disclosure("精读覆盖 · " + reads.size + " / " + m.notes.length + " 篇", () =>
      stack(
        ...m.notes.map((path) =>
          box(
            row(path, tag((reads.get(path)?.length || 0) + " 段精读")),
            disclosure("查看快照", () => original(m.version, path)),
            ...(reads.get(path) || []).map((r) => h("p", {}, r.summary)),
          ),
        ),
      ),
    ),
  );
  if (m.outline) out.append(h("h2", {}, "整体编排"), markdownView(m.outline));
  out.append(
    row(
      h("h2", {}, "迁入项审阅"),
      picker(
        "筛选迁入项",
        [["all", "全部"], ...Object.entries(itemStates)],
        app.migrationFilter || "all",
        (v) => {
          app.migrationFilter = v;
          app.itemId = null;
          return app.render();
        },
      ),
    ),
  );
  const items = m.items.filter(
    (i) => !app.migrationFilter || app.migrationFilter === "all" || app.migrationFilter === i.status,
  );
  const item = items.find((i) => i.id === app.itemId) || items[0];
  if (item) {
    const rail = h(
      "div",
      { className: "rail" },
      items.map((i) =>
        railButton(itemStates[i.status], i.title, item.id === i.id, () => {
          app.itemId = i.id;
          return app.render();
        }),
      ),
    );
    out.append(h("div", { className: "split" }, rail, reviewPanel(app, m, item)));
  } else out.append(small("当前没有待展示的迁入项。"));
  return out;
}
