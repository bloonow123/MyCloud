import { $, h, btn, row, tag, dot, modal, msg } from "./dom.js";
import { get, action, searchRequests } from "./api.js";
import { CloudMap, topicsOf } from "./map.js";
import { highlightTerms } from "./markdown.js";
import { editNode, renderReader } from "./reader.js";
import { studyPage, auditPage, migrationPage } from "./desks.js";

const pages = { map: renderReader, study: studyPage, audit: auditPage, migrate: migrationPage };
const results = searchRequests();
let searchTimer,
  renderSeq = 0,
  stateSeq = 0,
  graphKey,
  pendingRefresh = false;
const app = {
  page: "map",
  state: null,
  selection: { kind: "node", id: null },
  query: "",
  topic: "",
  hits: {},
  map: new CloudMap($("#sky"), (kind, id) => choose(kind, id)),
  choose,
  render,
  refresh,
  read(target, locate) {
    this.selection = { ...this.selection, source: target, locate };
    go("map", true);
  },
  study(id) {
    this.studyId = id;
    go("study");
  },
  finding(id) {
    this.auditId = id;
    this.auditFilter = this.state.findings_summary.find((f) => f.id === id)?.status || "all";
    go("audit");
  },
  async act(op, fields, feedback) {
    const result = await action(op, fields);
    if (feedback) msg(feedback);
    await refresh();
    return result;
  },
};
function choose(kind, id) {
  if (kind === "source") return app.read(app.map.points.get(id).source);
  if (kind === "finding") {
    app.finding(id);
    return;
  }
  if (kind === "topic") {
    app.topic = id;
    $("#topic").value = id;
    app.map.scale(1 / app.map.zoom);
    const n = app.state.nodes.find((n) => topicsOf(n).includes(id));
    if (n) app.map.reveal(n.id);
    scheduleSearch();
    return;
  }
  app.selection = { kind, id };
  go("map");
}
function go(page, jump = false) {
  if (!Object.hasOwn(pages, page)) page = "map";
  app.page = page;
  if (location.hash !== "#" + page) history.pushState(null, "", "#" + page);
  for (const [key] of Object.entries(pages)) $("#" + key + "Page").hidden = key !== page;
  for (const b of document.querySelectorAll("nav [data-page]")) {
    b.classList.toggle("current", b.dataset.page === page);
    if (b.dataset.page === page) b.setAttribute("aria-current", "page");
    else b.removeAttribute("aria-current");
  }
  syncMap();
  return render(jump);
}
function syncMap() {
  app.map.setView({
    selected: app.selection.id,
    hits: app.hits,
    filtering: !!app.query,
    topic: app.topic,
    ai: $("#aiLayer").checked,
  });
}
function protectedFocus() {
  return $("#dialog").open || document.activeElement?.matches("textarea,input,select,[contenteditable=true]");
}
async function render(jump = false, background = false) {
  if (!app.state) return;
  const seq = ++renderSeq,
    page = app.page,
    host = page === "map" ? $("#reader") : $("#" + page + "Page");
  try {
    const view = await pages[page](app);
    if (renderSeq !== seq) return;
    if (background && protectedFocus()) {
      pendingRefresh = true;
      return;
    }
    host.replaceChildren(view);
    if (page === "map") {
      const first = highlightTerms(host, app.query);
      if (jump) (host.querySelector("[data-located]") || first || view).scrollIntoView({ block: "nearest" });
    }
  } catch (e) {
    if (seq === renderSeq) host.replaceChildren(h("p", { className: "warning" }, e.message));
  }
}
function selectResult(kind, id) {
  app.selection = { kind, id };
  if (kind === "node") {
    app.map.reveal(id);
    const best = app.hits.node_best_anchor?.[id];
    if (best) return app.read({ doc_id: best.doc_id, section_key: best.section_key }, best);
  }
  go("map", true);
}
function showHits() {
  const bar = $("#hits"),
    list = h("div", { className: "hits-list" });
  bar.hidden = !app.query && !app.topic;
  if (bar.hidden) {
    bar.replaceChildren();
    return;
  }
  const ids = new Set(app.hits.node_ids),
    edges = new Set(app.hits.edge_ids);
  const nodes = app.state.nodes.filter((n) => (app.query ? ids.has(n.id) : topicsOf(n).includes(app.topic)));
  for (const n of nodes)
    list.append(btn([dot(topicsOf(n)[0], n.gray), n.title], () => selectResult("node", n.id)));
  for (const e of app.state.edges.filter((e) => edges.has(e.id)))
    list.append(btn(e.question, () => selectResult("edge", e.id)));
  for (const s of app.hits.snippets || []) {
    const b = btn(s.title, () => app.read({ doc_id: s.doc_id, section_key: s.section_key }, s));
    b.title = s.snippet;
    list.append(b);
  }
  bar.replaceChildren(
    h(
      "span",
      { className: "hits-count" },
      list.childElementCount ? "匹配 " + list.childElementCount : "没有匹配",
    ),
    list,
  );
}
async function runSearch(seq) {
  try {
    const hits = await results.run(seq, { query: app.query, topic: app.topic });
    if (!hits) return;
    app.hits = hits;
    syncMap();
    showHits();
  } catch (e) {
    msg(e.message, true);
  }
}
function scheduleSearch() {
  const seq = results.invalidate();
  clearTimeout(searchTimer);
  app.hits = {};
  if (!app.state) return;
  syncMap();
  if (app.query) {
    $("#hits").hidden = false;
    $("#hits").replaceChildren(h("span", { className: "hits-count" }, "正在检索…"));
    searchTimer = setTimeout(() => runSearch(seq), 140);
  } else showHits();
  highlightTerms($("#reader"), app.query);
}

let activeJob = null;
const jobLabel = h("small", { className: "live-job", role: "status" });
$("#notice").after(jobLabel);
function jobStatus(job) {
  activeJob = job;
  jobLabel.hidden = !job;
  jobLabel.textContent = job?.progress || (job ? "任务运行中" : "");
}
async function refresh(background = false) {
  if (background && protectedFocus()) {
    pendingRefresh = true;
    return;
  }
  pendingRefresh = false;
  const seq = ++stateSeq,
    state = await get("state");
  if (seq !== stateSeq) return;
  if (background && protectedFocus()) {
    pendingRefresh = true;
    return;
  }
  app.state = state;
  jobStatus(state.active_job);
  if (app.selection.kind === "node" && !state.nodes.some((n) => n.id === app.selection.id)) {
    app.selection = { kind: "node", id: state.nodes[0]?.id };
  }
  const signature = JSON.stringify([state.nodes, state.edges, state.structure, state.findings_summary]);
  if (graphKey !== signature) {
    graphKey = signature;
    app.map.setData(state);
    const topics = [...new Set(state.nodes.flatMap(topicsOf))].sort((a, b) => a.localeCompare(b, "zh"));
    $("#topic").replaceChildren(
      h("option", { value: "" }, "全部分类"),
      ...topics.map((t) => h("option", { value: t }, t)),
    );
    if (!topics.includes(app.topic)) app.topic = "";
    $("#topic").value = app.topic;
  }
  $("#workspaceMode").textContent = { demo: "体验库", trial: "隔离试迁" }[state.settings.mode] || "ExampleNotes";
  $("#count").textContent = state.nodes.length + " 点 · " + state.edges.length + " 线";
  syncMap();
  if (app.query || app.topic) scheduleSearch();
  await render(false, background);
}
async function poll() {
  try {
    const job = await get("job"),
      ended = activeJob && !job;
    jobStatus(job);
    if (ended || (pendingRefresh && !protectedFocus())) await refresh(true);
  } catch (e) {
    msg(e.message, true);
  } finally {
    setTimeout(poll, 3000);
  }
}

for (const b of document.querySelectorAll("nav [data-page]")) b.onclick = () => go(b.dataset.page);
window.addEventListener("popstate", () => go(location.hash.slice(1) || "map"));
$("#newNode").onclick = () => editNode(app, {}, app.query).catch((e) => msg(e.message, true));
$("#fit").onclick = () => app.map.home();
$("#zoomOut").onclick = () => app.map.scale(0.8);
$("#zoomIn").onclick = () => app.map.scale(1.25);
$("#aiLayer").onchange = syncMap;
$("#query").oninput = (e) => {
  app.query = e.target.value.trim();
  if (app.page !== "map") go("map");
  scheduleSearch();
};
$("#topic").onchange = (e) => {
  app.topic = e.target.value;
  scheduleSearch();
};
$("#taxonomy").onclick = () => {
  if (!app.state) return;
  const counts = new Map();
  for (const n of app.state.nodes) for (const t of topicsOf(n)) counts.set(t, (counts.get(t) || 0) + 1);
  modal("分类索引", [
    row(
      ...[...counts]
        .sort(([a], [b]) => a.localeCompare(b, "zh"))
        .map(([t, n]) =>
          btn([dot(t), t, tag(n)], () => {
            $("#dialog").close();
            choose("topic", t);
          }),
        ),
    ),
    btn("重建索引", async () => {
      await app.act("rebuild_indexes", {}, "派生索引已重建");
      $("#dialog").close();
    }),
  ]);
};
document.addEventListener("keydown", (e) => {
  if (e.key === "/" && !e.ctrlKey && !e.altKey && !e.metaKey && !protectedFocus()) {
    e.preventDefault();
    $("#query").focus();
  }
});
window.addEventListener("focus", () => refresh(true).catch((e) => msg(e.message, true)));
go(location.hash.slice(1) || "map");
refresh()
  .then(() => setTimeout(poll, 3000))
  .catch((e) => msg(e.message, true));
