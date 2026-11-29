"use strict";

(() => {
  const kinds = {
    error: "表述待核",
    boundary: "知识边界",
    merge: "可合并",
    connection: "可能的联系",
    explore: "库外探索",
  };
  const findingStates = {
    new: "待评阅",
    later: "暂放",
    hidden: "隐藏",
    kept: "保留原样",
    handled: "待复核",
    closed: "已退场",
  };
  const itemStates = { pending: "待审", later: "暂放", applied: "已迁入", excluded: "已排除" };
  const jobs = { study: "学习讲解", audit: "知识巡查", analyze: "旧稿精读与编排", draft: "拟稿" };
  const drafts = new Map();
  const originals = new Map();
  const expanded = new Set();
  let auditFilter = "queue";
  let migrationFilter = "all";

  const txt = (tag, text, className = "") => h(tag, { className }, String(text ?? ""));
  const small = (text) => txt("small", text);
  const stack = (...children) => h("div", { className: "stack" }, ...children);
  const tag = (text, style = "") => txt("span", text, "tag " + style);
  const statusStyle = (status) =>
    ({ 灰点: "gray", 灰线: "gray", 生疏待复习: "review", 已走通: "known", 已有内容: "known" })[status] || "";
  /** 两行的列表项：上方是状态，下方是标题；可访问名称仍是「状态 · 标题」。 */
  const railLabel = (kind, title, style = "") => [
    h("span", { className: "rail-kind " + style }, kind),
    h("span", { className: "sr-only" }, " · "),
    h("span", { className: "rail-title" }, title),
  ];
  function action(label, perform, style = "", disabled = false) {
    const button = btn(
      label,
      async () => {
        button.disabled = true;
        try {
          await perform();
        } catch (error) {
          msg(error.message, true);
        } finally {
          if (button.isConnected) button.disabled = disabled;
        }
      },
      style,
    );
    button.disabled = disabled;
    return button;
  }
  function select(label, options, value, change) {
    const element = document.createElement("select");
    element.setAttribute("aria-label", label);
    for (const [key, name] of options) element.add(new Option(name, key));
    element.value = value;
    element.addEventListener("change", async () => {
      try {
        await change(element.value);
      } catch (error) {
        msg(error.message, true);
      }
    });
    return element;
  }
  function draftKey(parts) {
    return JSON.stringify(["shared-notes-desk-v1", A.state.workspace, ...parts]);
  }
  function stored(key, initial) {
    if (drafts.has(key)) return drafts.get(key);
    try {
      const saved = sessionStorage.getItem(key);
      if (saved !== null) return JSON.parse(saved);
    } catch {
      /* 浏览器禁止存储时，草稿仍留在当前页面。 */
    }
    return initial;
  }
  function remember(key, value) {
    drafts.set(key, value);
    try {
      sessionStorage.setItem(key, JSON.stringify(value));
    } catch {
      /* Keep the in-memory draft. */
    }
  }
  function forget(key) {
    drafts.delete(key);
    try {
      sessionStorage.removeItem(key);
    } catch {
      /* In-memory copy is cleared. */
    }
  }
  function disclosure(label, key, build) {
    const element = document.createElement("details");
    element.append(txt("summary", label));
    let loaded = false;
    async function open() {
      if (loaded || !element.open) return;
      loaded = true;
      try {
        element.append(await build());
      } catch (error) {
        element.append(txt("p", error.message, "warning"));
      }
    }
    element.open = expanded.has(key);
    element.addEventListener("toggle", () => {
      if (element.open) {
        expanded.add(key);
        open();
      } else {
        expanded.delete(key);
      }
    });
    if (element.open) open();
    return element;
  }
  function safeResource(resource) {
    const title = String(resource?.title || resource || "阅读材料");
    let url;
    try {
      url = new URL(resource?.url);
    } catch {
      /* A search term or book title needs no link. */
    }
    if (url && ["http:", "https:"].includes(url.protocol)) {
      return h("a", { href: url.href, target: "_blank", rel: "noopener noreferrer" }, title);
    }
    return txt("span", title);
  }
  function taskBanner(kindsToShow) {
    const job = A.state.job;
    const history = [...A.state.runs].reverse().filter((r) => kindsToShow.includes(r.kind));
    const banner = stack();
    if (job && kindsToShow.includes(job.kind)) {
      banner.append(txt("p", jobs[job.kind] + " · " + job.progress, "loading"));
    }
    function receipt(run) {
      if (run.status === "failed") {
        return stack(small(run.ended + " · " + jobs[run.kind]), txt("p", run.error, "warning"));
      }
      if (run.kind === "audit" && run.result) {
        const r = run.result;
        return small(
          run.ended +
            " · 已读 " +
            r.documents +
            " 份文档、" +
            r.passages +
            " 段材料" +
            (r.discarded ? "，跳过 " + r.discarded + " 条缺少可核对依据的建议" : "") +
            (r.changed ? "，" + r.changed + " 处已改动，等待下一轮核对" : ""),
        );
      }
      return small(run.ended + " · " + jobs[run.kind] + "已完成");
    }
    if (history.length) banner.append(receipt(history[0]));
    if (history.length > 1) {
      banner.append(
        disclosure("之前的运行记录（" + (history.length - 1) + "）", draftKey(["runs", ...kindsToShow]), () =>
          stack(...history.slice(1).map(receipt)),
        ),
      );
    }
    if (!banner.childElementCount) banner.append(small("尚无运行记录"));
    return banner;
  }

  function studyPage() {
    const s = A.state;
    const subjects = [
      ...s.nodes.map((n) => ({
        key: n.id,
        name: n.title,
        kind: "node",
        topic: n.topics,
        status: n.rusty ? "生疏待复习" : n.gray ? "灰点" : "已有内容",
      })),
      ...s.edges.map((e) => ({
        key: e.id,
        name: e.question,
        kind: "edge",
        topic: [],
        status: e.rusty ? "生疏待复习" : e.mode === "known" ? "已走通" : "灰线",
      })),
    ];
    const previous = subjects
      .filter((n) => s.studies[n.key]?.length)
      .sort((a, b) =>
        String(s.studies[b.key].at(-1).at || "").localeCompare(s.studies[a.key].at(-1).at || ""),
      )[0];
    const subject =
      subjects.find((n) => n.key === A.studyId) ||
      previous ||
      subjects.find((n) => n.key === A.selected) ||
      subjects.find((n) => n.status === "灰点") ||
      subjects[0];
    const page = stack(txt("h1", "学习与复习"));
    page.classList.add("desk-page", "study-page");
    if (!subject) {
      page.append(txt("p", "先在云图里留一个想了解的点，就可以从那里开始学习。"));
      return page;
    }
    A.studyId = subject.key;
    const picker = select(
      "学习的知识点或联系",
      subjects.map((n) => [n.key, n.status + " · " + n.name]),
      subject.key,
      (id) => {
        A.studyId = id;
        renderDesk("study");
      },
    );
    const questionKey = draftKey(["question", subject.key]);
    const input = h("textarea", { rows: 3, placeholder: "想弄清哪一步？" });
    input.value = stored(questionKey, "");
    input.dataset.deskFocus = "question";
    input.addEventListener("input", () => remember(questionKey, input.value));
    const ask = action(
      "与 Gemini 讨论",
      async () => {
        const question = input.value.trim();
        if (!question) {
          input.focus();
          msg("先写下想弄清的问题。", true);
          return;
        }
        await act("job", { kind: "study", id: subject.key, question }, "已开始整理讲解，可以继续浏览。");
      },
      "primary ai",
      Boolean(s.job),
    );
    page.append(
      row(
        picker,
        tag(subject.status, statusStyle(subject.status)),
        action("回到云图", () => choose(subject.kind, subject.key), "linkbtn"),
      ),
    );
    const askPanel = h(
      "div",
      { className: "ask-panel" },
      field("这次想弄清的问题", input),
      row(ask),
      taskBanner(["study"]),
    );
    const log = h("div", { className: "study-log" });
    page.append(h("div", { className: "study-grid" }, askPanel, log));
    const history = s.studies[subject.key] || [];
    if (!history.length) {
      askPanel.parentElement.classList.add("entry-only");
      return page;
    }
    log.append(txt("h2", "学习记录"));
    for (const [index, reply] of [...history].reverse().entries()) {
      const detail = () => studyReply(subject, reply);
      if (index === 0) log.append(detail());
      else log.append(disclosure(reply.question, draftKey(["history", subject.key, reply.at]), detail));
    }
    return page;
  }

  function studyReply(subject, reply) {
    const card = box(small(reply.at), txt("h3", reply.question));
    card.classList.add("reply");
    if (reply.recap) card.append(txt("p", reply.recap, "quote"));
    card.append(mdView(String(reply.explanation ?? "")));
    if (Array.isArray(reply.materials) && reply.materials.length) {
      card.append(txt("h3", "继续阅读", "sub"));
      for (const material of reply.materials) {
        card.append(stack(safeResource(material), small(material.why || "")));
      }
    }
    const opts = reply.frontier || [];
    if (Array.isArray(opts))
      for (const idea of opts) {
        if (typeof idea !== "string" || !idea.trim()) continue;
        const existing = A.state.nodes.find((n) => n.title === idea);
        const name = existing ? "查看知识点" : "留作灰点";
        card.append(
          row(
            txt("span", idea, "frontier"),
            action(
              name,
              async () => {
                if (existing) return choose("node", existing.id);
                await act(
                  "node",
                  {
                    title: idea,
                    gray: true,
                    context: "来自「" + subject.name + "」的学习讨论。",
                    topics: subject.topic,
                  },
                  "已留作灰点。",
                );
              },
              "linkbtn",
            ),
          ),
        );
      }
    if (reply.draft) {
      const key = draftKey(["capture", subject.key, reply.at]);
      card.append(
        disclosure("审阅拟入库的笔记", key, () => {
          const state = stored(key, { title: subject.name, body: String(reply.draft) });
          const title = h("input", { type: "text", value: state.title });
          const body = h("textarea", { rows: 7 });
          body.value = state.body;
          title.dataset.deskFocus = "capture-title-" + reply.at;
          body.dataset.deskFocus = "capture-body-" + reply.at;
          const stash = () => remember(key, { title: title.value, body: body.value });
          title.addEventListener("input", stash);
          body.addEventListener("input", stash);
          return stack(
            field("笔记标题", title),
            field("拟入库正文", body),
            row(
              action(
                "将这段理解写入笔记",
                async () => {
                  if (!title.value.trim() || !body.value.trim()) {
                    msg("请补全标题和正文。", true);
                    return;
                  }
                  await act(
                    "capture",
                    { id: subject.key, title: title.value, body: body.value, request: "study-" + reply.at },
                    subject.kind === "edge"
                      ? "已记录解释，可以回到连线核对并确认走通。"
                      : "已写入工作区的 Markdown 笔记。",
                  );
                  forget(key);
                },
                "primary",
              ),
            ),
          );
        }),
      );
    }
    return card;
  }

  function auditPage() {
    const s = A.state;
    const page = stack(txt("h1", "AI 巡查"));
    page.classList.add("desk-page", "audit-page");
    const trigger = action(
      "开始本轮巡查",
      () => act("job", { kind: "audit" }, "巡查已启动。"),
      "primary ai",
      Boolean(s.job),
    );
    const cadence = select(
      "巡查周期",
      [
        ["0", "仅手动"],
        ["1", "每天"],
        ["7", "每七天"],
        ["30", "每三十天"],
      ],
      String(s.settings.interval),
      (value) => act("settings", { interval: Number(value) }, "已更新巡查周期。"),
    );
    page.append(row(trigger, field("程序运行时自动巡查", cadence)), taskBanner(["audit"]));
    const total = s.findings.length;
    const options = [
      ["queue", "待评阅"],
      ["later", "暂放"],
      ["handled", "待复核"],
      ["kept", "保留原样"],
      ["hidden", "隐藏"],
      ["closed", "已退场"],
      ["all", "全部"],
    ];
    const belongs = (f, status) => status === "all" || f.status === (status === "queue" ? "new" : status);
    const filter = select(
      "筛选巡查提示",
      options.map(([k, v]) => [k, v + " · " + s.findings.filter((f) => belongs(f, k)).length]),
      auditFilter,
      (v) => {
        auditFilter = v;
        A.auditId = null;
        renderDesk("audit");
      },
    );
    const chosen = s.findings.find((f) => f.id === A.auditId);
    // A graph selection may refer to a deferred finding outside the current list.
    if (chosen && !belongs(chosen, auditFilter)) {
      auditFilter = chosen.status === "new" ? "queue" : chosen.status;
      filter.value = auditFilter;
    }
    const visible = s.findings
      .filter((f) => belongs(f, auditFilter))
      .sort(
        (a, b) =>
          Number(b.kind === "error") - Number(a.kind === "error") ||
          String(b.updated || "").localeCompare(a.updated || ""),
      );
    page.append(row(txt("h2", "巡查提示"), filter));
    if (!visible.length) {
      page.append(
        txt(
          "p",
          total ? "当前分类下没有提示。" : "还没有巡查提示。启动后，Gemini 会按当前工作区里的原文整理发现。",
        ),
      );
      return page;
    }
    const f = visible.find((x) => x.id === A.auditId) || visible[0];
    const rail = h("div", { className: "rail" });
    for (const item of visible)
      rail.append(
        action(
          railLabel(kinds[item.kind] || "待核", item.summary, "ai" + (item.kind === "error" ? " error" : "")),
          () => {
            A.auditId = item.id;
            renderDesk("audit");
          },
          item.id === f.id ? "selected" : "",
        ),
      );
    page.append(h("div", { className: "split" }, rail, auditDetail(f)));
    return page;
  }

  function auditDetail(f) {
    const detail = stack(
      row(tag(kinds[f.kind] || "待核", "ai"), tag(findingStates[f.status] || f.status, "plain")),
      txt("h2", f.summary),
    );
    detail.classList.add("detail");
    if (f.advice) detail.append(txt("p", f.advice, "prose"));
    if (f.reason) detail.append(txt("p", "上次决定的理由 · " + f.reason, "quote"));
    for (const [i, e] of (f.evidence || []).entries()) {
      const source = A.state.refs[e.ref];
      const quote = txt("p", e.quote, "quote");
      const node =
        A.state.nodes.find((n) => n.refs.includes(e.ref)) ||
        A.state.nodes.find((n) => n.refs.includes(source?.doc));
      const evidence = box(small(source ? source.path + " · " + source.title : "原位置暂时无法定位"), quote);
      evidence.classList.add("evidence");
      if ((e.count || 0) > 1) evidence.append(small("原文中有 " + e.count + " 处相同引句"));
      if (source) {
        evidence.append(
          disclosure("对照完整原文", draftKey(["evidence", f.id, i, e.ref, e.quote]), () =>
            readSource(e.ref, e.quote, e.occurrence),
          ),
        );
        if (node) evidence.append(row(action("在云图中查看", () => choose("node", node.id), "linkbtn")));
      }
      detail.append(evidence);
    }
    const entries = [];
    function change(status, reason) {
      A.auditId = null;
      return act("finding", { id: f.id, status, reason: reason || "" }, "处理决定已保存。");
    }
    if (f.status !== "closed") {
      if (f.status !== "new") entries.push(action("重新评阅", () => change("new")));
      if (f.status === "new" || f.status === "later") {
        if (f.status !== "later") entries.push(action("先暂放", () => change("later")));
        entries.push(action("隐藏", () => change("hidden")));
        entries.push(action("已处理，待复核", () => change("handled")));
        entries.push(
          action("保留原样", () =>
            modal(
              "保留原样",
              [{ name: "reason", label: "理由（选填）", type: "textarea", value: f.reason || "" }],
              (v) => change("kept", v.reason),
              "记住决定",
            ),
          ),
        );
        if (f.kind !== "error") {
          entries.push(
            action("收作灰点", () =>
              modal(
                "留下一处知识边界",
                [
                  { name: "title", label: "想了解什么", type: "text", value: f.summary, required: true },
                  { name: "context", label: "目前的想法", type: "textarea", value: f.advice || "" },
                ],
                (v) => act("node", { ...v, gray: true }, "已留下灰点。"),
                "写入云图",
              ),
            ),
          );
        }
      }
    }
    if (entries.length) detail.append(row(...entries));
    return detail;
  }

  function fetchOriginal(version, path) {
    const key = draftKey(["original", version, path]);
    if (!originals.has(key)) {
      const query = new URLSearchParams({ version, path });
      originals.set(
        key,
        api("/api/original?" + query).catch((error) => {
          originals.delete(key);
          throw error;
        }),
      );
    }
    return originals.get(key);
  }

  function migrationPage() {
    const { migration: m, source, job } = A.state;
    const hasBaseline = Boolean(m.version);
    const snap = action(
      hasBaseline ? "重新核对原稿" : "留存原稿快照",
      () => act("snapshot", {}, "原稿基线已留存。"),
      hasBaseline ? "" : "primary",
      Boolean(job),
    );
    const page = stack(txt("h1", "首次建图"), row(small("来源目录 · " + source), snap));
    page.classList.add("desk-page", "migrate-page");
    if (!hasBaseline) {
      page.append(txt("p", "先保存一份旧稿副本，再让 AI 通读、编排。每项拟稿由你决定如何迁入。"));
      return page;
    }
    const notes = m.notes || [],
      items = Object.values(m.items || {}),
      read = m.read || {};
    const finished = (path) => Boolean(read[path]?.length) && read[path].length >= read[path][0].total;
    const complete = notes.filter(finished).length;
    page.append(
      row(tag("基线 " + m.version.slice(0, 8)), small(m.created)),
      row(
        action(
          complete === notes.length && m.outline ? "重看编排建议" : "精读并生成编排",
          () => act("job", { kind: "analyze" }, "已开始精读。已有覆盖和人工决定会保留。"),
          "primary ai",
          Boolean(job),
        ),
        small("精读完成 " + complete + "/" + notes.length + " 篇 · 快照保留 " + m.files + " 个文件"),
      ),
      taskBanner(["analyze", "draft"]),
    );
    page.append(
      disclosure("查看原稿与精读覆盖", draftKey(["coverage", m.version]), () => {
        const content = h("div", { className: "stack" });
        for (const path of notes) {
          const chunks = read[path] || [];
          content.append(
            disclosure(
              path + " · " + (finished(path) ? "已精读" : chunks.length ? "精读中" : "待读"),
              draftKey(["coverage", m.version, path]),
              async () => {
                const original = await fetchOriginal(m.version, path);
                const article = stack(small("原稿快照"), txt("p", original, "prose"));
                for (const chunk of chunks)
                  article.append(small("精读 " + chunk.part + "/" + chunk.total + " · " + chunk.summary));
                return article;
              },
            ),
          );
        }
        return content;
      }),
    );
    if (m.outline) page.append(box(txt("h3", "整体编排"), txt("p", m.outline, "prose")));
    if (!items.length) return page;
    const opts = [["all", "全部"], ...Object.entries(itemStates)];
    const belongs = (i, q) => q === "all" || i.status === q;
    const list = items.filter((i) => belongs(i, migrationFilter));
    const filter = select(
      "筛选迁入项",
      opts.map(([k, v]) => [k, v + " · " + items.filter((i) => belongs(i, k)).length]),
      migrationFilter,
      (v) => {
        migrationFilter = v;
        A.itemId = null;
        renderDesk("migrate");
      },
    );
    page.append(row(txt("h2", "分批迁入"), filter));
    if (!list.length) {
      page.append(txt("p", "这个分类里没有迁入项。"));
      return page;
    }
    const chosen = list.find((i) => i.id === A.itemId) || list.find((i) => i.status === "pending") || list[0];
    A.itemId = chosen.id;
    const rail = h("div", { className: "rail" });
    for (const item of list)
      rail.append(
        action(
          railLabel(itemStates[item.status] || item.status, item.title, "st-" + item.status),
          () => {
            A.itemId = item.id;
            renderDesk("migrate");
          },
          chosen.id === item.id ? "selected" : "",
        ),
      );
    page.append(h("div", { className: "split" }, rail, migrationDetail(m, chosen)));
    return page;
  }

  function migrationDetail(m, item) {
    const data = { version: m.version, id: item.id };
    const detail = stack(
      row(tag(itemStates[item.status] || item.status, "plain"), small(item.reviewed || "")),
      txt("h2", item.title),
    );
    detail.classList.add("detail");
    if (item.reason) detail.append(txt("p", "处理说明 · " + item.reason, "quote"));
    for (const path of item.sources)
      detail.append(
        disclosure("对照原稿 · " + path, draftKey(["item-original", m.version, item.id, path]), async () =>
          txt("p", await fetchOriginal(m.version, path), "prose"),
        ),
      );
    if (item.status === "applied") {
      detail.append(row(action("在云图中查看", () => choose("node", item.target), "primary")));
      return detail;
    }
    const key = draftKey(["migration-edit", m.version, item.id]);
    const initial = {
      title: item.title,
      topics: item.topics.join(" | "),
      body: item.draft || "",
      use_original: Boolean(item.use_original),
    };
    const values = stored(key, { ...initial });
    const title = h("input", { type: "text", value: values.title });
    const topics = h("input", { type: "text", value: values.topics });
    const body = h("textarea", { rows: 9, placeholder: "可以采用旧稿、请 Gemini 拟稿，或写下自己的版本。" });
    body.value = values.body;
    for (const [label, input] of Object.entries({ title, topics, body })) {
      input.dataset.deskFocus = "migration-" + label + "-" + item.id;
      input.addEventListener("input", () => {
        values[label] = input.value;
        remember(key, values);
      });
    }
    const fields = () => ({
      ...data,
      title: title.value,
      topics: topics.value
        .split("|")
        .map((t) => t.trim())
        .filter(Boolean),
      body: body.value,
      use_original: values.use_original,
    });
    const loadBody = (text) => {
      body.value = values.body = text;
      remember(key, values);
    };
    const actions = [];
    actions.push(
      action("载入旧稿", async () => {
        const original =
          item.sources.length === 1
            ? await fetchOriginal(m.version, item.sources[0])
            : await api("/api/original-draft?" + new URLSearchParams({ version: m.version, id: item.id }));
        if (body.value.trim() && !confirm("用旧稿替换编辑框里的正文？")) return;
        values.use_original = true;
        loadBody(original);
        body.focus();
      }),
    );
    actions.push(
      action(
        "请 Gemini 拟稿",
        () => act("job", { kind: "draft", id: item.id }, "正在起草，审阅后可选用。"),
        "ai",
        Boolean(A.state.job),
      ),
    );
    if (item.ai_draft || item.draft)
      actions.push(
        action("载入拟稿", () => {
          if (
            body.value.trim() &&
            body.value !== (item.ai_draft || item.draft) &&
            !confirm("用拟稿替换编辑框里的正文？")
          )
            return;
          values.use_original = false;
          loadBody(item.ai_draft || item.draft);
          body.focus();
        }),
      );
    detail.append(
      row(...actions),
      field("迁入后的标题", title),
      field("分类（用 | 分隔）", topics),
      field("审阅稿 · Markdown", body),
    );
    const save = async (decision) => {
      if (!title.value.trim() || !body.value.trim()) {
        msg("请先填写标题和正文。", true);
        return;
      }
      const id = await act(
        "decision",
        { ...fields(), decision },
        decision === "applied" ? "已迁入正式笔记。" : "审阅稿已保存。",
      );
      if (id) forget(key);
    };
    const changed = () => Object.keys(initial).some((k) => values[k] !== initial[k]);
    const statusPayload = () => (changed() ? fields() : data);
    const decide = (decision) =>
      modal(
        decision === "later" ? "暂缓迁入" : "排除此项",
        [{ name: "reason", label: "原因（选填）", type: "textarea", value: item.reason || "" }],
        async (v) => {
          await act("decision", { ...statusPayload(), reason: v.reason, decision }, "处理决定已保存。");
          forget(key);
        },
        "保存决定",
      );
    detail.append(
      row(
        action("确认迁入", () => save("applied"), "primary"),
        action("保存审阅稿", () => save("save_draft")),
        ...(item.status === "pending"
          ? [action("暂放", () => decide("later")), action("排除", () => decide("excluded"))]
          : [
              action("恢复待审", () =>
                act("decision", { ...statusPayload(), decision: "pending" }, "已恢复待审。"),
              ),
            ]),
      ),
    );
    return detail;
  }

  function renderDesk(page) {
    const target = document.getElementById(page + "Page");
    if (!target || !A.state) return;
    const focus = document.activeElement;
    const focusKey = target.contains(focus) ? focus.dataset.deskFocus : null;
    const selection = focusKey ? [focus.selectionStart, focus.selectionEnd] : null;
    const renderers = { study: studyPage, audit: auditPage, migrate: migrationPage };
    if (!renderers[page]) return;
    target.replaceChildren(renderers[page]());
    if (focusKey) {
      const input = [...target.querySelectorAll("[data-desk-focus]")].find(
        (e) => e.dataset.deskFocus === focusKey,
      );
      if (input) {
        input.focus({ preventScroll: true });
        input.setSelectionRange(...selection);
      }
    }
  }
  window.renderDesk = renderDesk;
})();
