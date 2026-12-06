const svgNS = "http://www.w3.org/2000/svg";
function svg(tag, attrs = {}, text) {
  const n = document.createElementNS(svgNS, tag);
  for (const [key, val] of Object.entries(attrs)) n.setAttribute(key, val);
  if (text !== undefined) n.textContent = text;
  return n;
}
function hash(s) {
  let n = 2166136261;
  for (const ch of String(s)) n = Math.imul(n ^ ch.codePointAt(0), 16777619);
  return n >>> 0;
}
export function leaf(s) {
  return s.split("/").pop().trim();
}
const hueSlots = [152, 208, 346, 92, 186, 232, 10, 322, 126, 170];
let palette = [];
function rootOf(t) {
  return String(t || "")
    .split("/")[0]
    .trim();
}
export function paletteFor(nodes) {
  return [...new Set(nodes.flatMap((n) => topicsOf(n).map(rootOf)))].sort((a, b) => a.localeCompare(b, "zh"));
}
export function topicColor(t, roots, tone = 0) {
  const root = rootOf(t),
    i = roots.indexOf(root),
    slot = i < 0 ? hash(root) % hueSlots.length : i % hueSlots.length,
    cycle = i < 0 ? 0 : Math.floor(i / hueSlots.length) % 2,
    sub = String(t).includes("/") ? (hash(t) % 5) - 2 : 0;
  const hue = hueSlots[slot] + sub * 4,
    sat = 62 - cycle * 14,
    light = 63 + sub * 3 - cycle * 9 + tone;
  return "hsl(" + hue + ", " + sat + "%, " + light + "%)";
}
export const color = (topic, tone = 0) => topicColor(topic, palette, tone);

const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));
function textWidth(s, size) {
  let w = 0;
  for (const ch of s) w += ch.codePointAt(0) > 255 ? size : size * 0.56;
  return w;
}

export const topicsOf = (n) => (n.topics?.length ? n.topics : ["未分类"]);
export function nextLOD(detail, zoom) {
  return detail ? zoom > 0.72 : zoom >= 0.85;
}

export function layoutGraph(ns, links = [], aspect = 1) {
  const bucket = Math.round(clamp(aspect, 0.45, 2.6) * 4) / 4;
  const degree = Object.create(null),
    adj = new Map();
  for (const e of links) {
    degree[e.a] = (degree[e.a] || 0) + 1;
    degree[e.b] = (degree[e.b] || 0) + 1;
    if (!adj.has(e.a)) adj.set(e.a, new Set());
    if (!adj.has(e.b)) adj.set(e.b, new Set());
    adj.get(e.a).add(e.b);
    adj.get(e.b).add(e.a);
  }
  const groups = new Map();
  for (const n of ns) {
    const t = topicsOf(n)[0];
    if (!groups.has(t)) groups.set(t, []);
    groups.get(t).push(n);
  }
  const weight = (n) => (degree[n.id] || 0) + (n.refs?.length || 0) * 0.5;
  const clusters = [...groups].map(([t, members]) => {
    const ids = new Set(members.map((n) => n.id)),
      byId = new Map(members.map((n) => [n.id, n]));
    const rank = (a, b) => weight(byId.get(b)) - weight(byId.get(a)) || hash(a) - hash(b);
    const solid = members
        .filter((n) => !n.gray)
        .map((n) => n.id)
        .sort(rank),
      gray = members
        .filter((n) => n.gray)
        .map((n) => n.id)
        .sort(rank);
    const order = [],
      seen = new Set();
    for (const start of solid) {
      if (seen.has(start)) continue;
      seen.add(start);
      const queue = [start];
      while (queue.length) {
        const id = queue.shift();
        order.push(id);
        for (const nb of [...(adj.get(id) || [])]
          .filter((x) => ids.has(x) && !seen.has(x) && !byId.get(x).gray)
          .sort(rank)) {
          seen.add(nb);
          queue.push(nb);
        }
      }
    }
    order.push(...gray);
    return { t, order, R: 0.62 * Math.sqrt(order.length) + 0.45, x: 0, y: 0 };
  });
  const domainOf = new Map(ns.map((n) => [n.id, topicsOf(n)[0]]));
  const ties = new Map();
  const tie = (a, b) => {
    if (!a || !b || a === b) return;
    const key = a < b ? a + "\u0000" + b : b + "\u0000" + a;
    ties.set(key, (ties.get(key) || 0) + 1);
  };
  for (const e of links) tie(domainOf.get(e.a), domainOf.get(e.b));
  for (const n of ns) for (const t of topicsOf(n).slice(1)) if (groups.has(t)) tie(topicsOf(n)[0], t);
  const tieOf = (a, b) => ties.get(a < b ? a + "\u0000" + b : b + "\u0000" + a) || 0;
  const ax = Math.sqrt(bucket),
    ay = 1 / ax,
    gap = 1.5,
    placed = [];
  clusters.sort((a, b) => b.order.length - a.order.length || a.t.localeCompare(b.t, "zh"));
  for (const c of clusters) {
    if (!placed.length) {
      placed.push(c);
      continue;
    }
    let best = null,
      found = 0;
    for (let k = 1; k < 9000 && found < 70; k++) {
      const a = k * 0.32 + (hash(c.t) % 7),
        r = 0.09 * k,
        x = Math.cos(a) * r * ax,
        y = Math.sin(a) * r * ay;
      if (placed.some((p) => Math.hypot(x - p.x, y - p.y) < c.R + p.R + gap)) continue;
      found++;
      let pull = 0,
        w = 0;
      for (const p of placed) {
        const tw = tieOf(c.t, p.t);
        if (tw) {
          pull += Math.hypot(x - p.x, y - p.y) * tw;
          w += tw;
        }
      }
      const score = Math.hypot(x / ax, y / ay) + (w ? 0.55 * (pull / w) : 0);
      if (!best || score < best[0]) best = [score, x, y];
    }
    if (best) [c.x, c.y] = [best[1], best[2]];
    else c.x = Math.max(...placed.map((p) => p.x + p.R)) + c.R + gap;
    placed.push(c);
  }
  const centers = new Map(),
    offsets = new Map(),
    full = new Map(),
    radius = new Map();
  let minX = Infinity,
    minY = Infinity,
    maxX = -Infinity,
    maxY = -Infinity;
  for (const c of clusters) {
    centers.set(c.t, [c.x, c.y]);
    radius.set(c.t, c.R);
    const n = c.order.length,
      spin = (hash(c.t) % 628) / 100;
    c.order.forEach((id, i) => {
      const jitter = ((hash(id) % 100) / 100 - 0.5) * 0.2,
        rad = n === 1 ? 0 : c.R * 0.92 * Math.sqrt((i + 0.4) / n) * (1 + jitter),
        ang = i * 2.39996 + spin + jitter;
      const off = [Math.cos(ang) * rad, Math.sin(ang) * rad];
      offsets.set(id, off);
      const p = [c.x + off[0], c.y + off[1]];
      full.set(id, p);
      minX = Math.min(minX, p[0]);
      maxX = Math.max(maxX, p[0]);
      minY = Math.min(minY, p[1]);
      maxY = Math.max(maxY, p[1]);
    });
  }
  if (!Number.isFinite(minX)) minX = minY = maxX = maxY = 0;
  const layout = {
    centers,
    offsets,
    full,
    radius,
    degree,
    cx: (minX + maxX) / 2,
    cy: (minY + maxY) / 2,
    bw: maxX - minX + 3.2,
    bh: maxY - minY + 2.6,
  };
  return layout;
}

export class CloudMap {
  constructor(el, choose) {
    this.el = el;
    this.choose = choose;
    this.viewport = svg("g", { class: "viewport" });
    this.labels = svg("g", { class: "labels", "aria-hidden": true, "pointer-events": "none" });
    this.defs = svg("defs");
    el.append(this.defs, this.viewport, this.labels);
    this.zoom = 1;
    this.dx = this.dy = 0;
    this.detail = true;
    this.points = new Map();
    this.links = new Map();
    this.domains = new Map();
    this.aggregates = new Map();
    this.pointers = new Map();
    this.hits = {};
    this.ai = true;
    new ResizeObserver(() => this.build()).observe(el);
    el.addEventListener(
      "wheel",
      (e) => {
        e.preventDefault();
        const r = el.getBoundingClientRect();
        this.scale(
          Math.exp(-clamp(e.deltaY, -400, 400) * 0.0015),
          e.clientX - r.left - r.width / 2,
          e.clientY - r.top - r.height / 2,
        );
      },
      { passive: false },
    );
    el.addEventListener("pointerdown", (e) => {
      if (e.button !== 0) return;
      this.pointers.set(e.pointerId, [e.clientX, e.clientY]);
      this.dragged = false;
      if (!e.target.closest(".action")) el.setPointerCapture(e.pointerId);
    });
    el.addEventListener("pointermove", (e) => {
      const old = this.pointers.get(e.pointerId);
      if (!old) return;
      const pts = [...this.pointers.entries()];
      if (!this.dragged && this.pointers.size === 1 && Math.hypot(e.clientX - old[0], e.clientY - old[1]) < 3)
        return;
      this.dragged = true;
      el.setPointerCapture(e.pointerId);
      el.classList.add("dragging");
      this.pointers.set(e.pointerId, [e.clientX, e.clientY]);
      const other = pts.find(([id]) => id !== e.pointerId)?.[1];
      if (!other) {
        this.dx += e.clientX - old[0];
        this.dy += e.clientY - old[1];
        this.schedule();
      } else {
        const r = el.getBoundingClientRect();
        const x = (old[0] + other[0] - r.width) / 2 - r.left,
          y = (old[1] + other[1] - r.height) / 2 - r.top;
        this.scale(
          Math.hypot(e.clientX - other[0], e.clientY - other[1]) /
            (Math.hypot(old[0] - other[0], old[1] - other[1]) || 1),
          x,
          y,
        );
        this.dx += (e.clientX - old[0]) / 2;
        this.dy += (e.clientY - old[1]) / 2;
      }
    });
    const end = (e) => {
      this.pointers.delete(e.pointerId);
      if (!this.pointers.size) el.classList.remove("dragging");
    };
    for (const name of ["pointerup", "pointercancel", "lostpointercapture"]) el.addEventListener(name, end);
    el.addEventListener("pointerleave", (e) => {
      if (!el.hasPointerCapture(e.pointerId)) end(e);
    });
    el.addEventListener("keydown", (e) => {
      const moves = { ArrowLeft: [60, 0], ArrowRight: [-60, 0], ArrowUp: [0, 60], ArrowDown: [0, -60] };
      if (moves[e.key]) {
        this.dx += moves[e.key][0];
        this.dy += moves[e.key][1];
        this.schedule();
      } else if (e.key === "+" || e.key === "=") this.scale(1.25);
      else if (e.key === "-") this.scale(0.8);
      else if (e.key === "0") this.home();
      else return;
      e.preventDefault();
    });
  }
  scale(factor, x = 0, y = 0) {
    const zoom = clamp(this.zoom * factor, 0.35, 8),
      ratio = zoom / this.zoom;
    this.dx = x - (x - this.dx) * ratio;
    this.dy = y - (y - this.dy) * ratio;
    this.zoom = zoom;
    this.schedule();
  }
  home() {
    this.zoom = 0.69;
    this.dx = this.dy = 0;
    this.schedule();
  }
  reveal(id) {
    const point = this.points.get(id);
    if (!point) return;
    this.zoom = Math.max(this.zoom, 1);
    this.dx = -point.x * this.zoom;
    this.dy = -point.y * this.zoom;
    this.schedule();
  }
  setData(data) {
    this.data = data;
    this.build();
  }
  control(type, id, title) {
    const g = svg("g", { class: "action " + type, tabindex: 0, role: "button", "aria-label": title });
    g.append(svg("title", {}, title));
    g.onclick = () => {
      if (!this.dragged) this.choose(type, id);
    };
    g.onkeydown = (e) => {
      if (e.key !== "Enter" && e.key !== " ") return;
      e.preventDefault();
      this.choose(type, id);
    };
    return g;
  }
  build() {
    const w = this.el.clientWidth,
      h = this.el.clientHeight;
    if (!this.data || !w || !h) return;
    const { edges, structure, findings_summary = [] } = this.data;
    const entries = new Map(this.data.nodes.map((n) => [n.id, n]));
    // A reference can point to an example document that has never been promoted.
    // Keep its endpoint navigable without counting it as a user's knowledge point.
    for (const link of structure.filter((e) => e.kind === "shared")) {
      for (const [id, other, doc_id, section_key] of [
        [link.a, link.b, link.source_doc_id, link.source_section_key],
        [link.b, link.a, link.citer_doc_id, link.citer_section_key],
      ]) {
        if (!entries.has(id))
          entries.set(id, {
            id,
            title: "共享原文",
            topics: entries.get(other)?.topics || [],
            source: { doc_id, section_key },
            refs: [],
          });
      }
    }
    const nodes = [...entries.values()];
    const allLinks = [...structure, ...edges];
    const layout = layoutGraph(nodes, allLinks, w / h);
    palette = paletteFor(nodes);
    this.width = w;
    this.height = h;
    const base = Math.min(w / layout.bw, h / layout.bh, 55);
    const xy = ([x, y]) => [(x - layout.cx) * base, (y - layout.cy) * base];
    const zones = svg("g"),
      lines = svg("g", { class: "detail-layer" }),
      dots = svg("g", { class: "detail-layer" });
    const overview = svg("g", { class: "overview-layer" });
    this.viewport.replaceChildren(zones, lines, overview, dots);
    this.defs.replaceChildren();
    this.links.clear();
    this.points.clear();
    this.domains.clear();
    this.aggregates.clear();
    const members = new Map();
    const domainsById = new Map();
    for (const n of nodes) {
      const topics = topicsOf(n),
        primary = topics[0];
      domainsById.set(n.id, primary);
      for (const t of topics) {
        if (!members.has(t)) members.set(t, []);
        members.get(t).push(n);
      }
      const [x, y] = xy(layout.full.get(n.id));
      const g = this.control(n.source ? "source" : "node", n.id, n.title);
      g.setAttribute("transform", "translate(" + x + " " + y + ")");
      const radius = Math.min(
        8,
        Math.max(2.2, base * 0.42),
        4.4 + Math.sqrt(layout.degree[n.id] || 0) * 0.65,
      );
      g.append(
        svg("circle", { r: radius + 5, fill: "transparent" }),
        svg("circle", { class: "hit-ring", r: radius + 4 }),
        svg("circle", { class: "selection-ring", r: radius + 2 }),
        svg("circle", {
          r: radius,
          fill: n.gray ? "#16202a" : color(primary),
          stroke: n.gray ? "#91a0ac" : color(primary, 8),
          "stroke-dasharray": n.gray ? "2 2" : "none",
        }),
      );
      if (n.rusty) g.append(svg("circle", { cx: radius, cy: radius, r: 2.6, fill: "#ff9a3c" }));
      dots.append(g);
      this.points.set(n.id, {
        el: g,
        x,
        y,
        title: n.title,
        source: n.source,
        topics,
        gray: n.gray,
        weight: layout.degree[n.id] || 0,
      });
    }
    const slots = new Map();
    for (const f of findings_summary) {
      if (!["new", "later", "handled"].includes(f.status)) continue;
      const [p, ...others] = f.nodes.map((id) => this.points.get(id)).filter(Boolean);
      if (!p) continue;
      const index = slots.get(p) || 0;
      slots.set(p, index + 1);
      const x = p.x + 13 + (index % 3) * 10,
        y = p.y - 13 - Math.floor(index / 3) * 12;
      const g = this.control("finding", f.id, f.summary);
      g.classList.add("ai-mark");
      for (const q of [p, ...others.slice(0, 2)])
        g.append(
          svg("line", {
            x1: x,
            y1: y,
            x2: q.x,
            y2: q.y,
            stroke: "#b69cff",
            "stroke-dasharray": "1.5 4",
            opacity: 0.6,
            "pointer-events": "none",
          }),
        );
      g.append(
        svg("circle", { cx: x, cy: y, r: 8, fill: "transparent" }),
        svg("path", {
          d: "M0 -5l5 5-5 5-5-5z",
          fill: "#b69cff",
          transform: "translate(" + x + " " + y + ")",
        }),
      );
      dots.append(g);
    }
    let gradientId = 0;
    for (const [t, ns] of members) {
      let p;
      if (layout.centers.has(t)) p = xy(layout.centers.get(t));
      else {
        const mean = (dim) => ns.reduce((sum, n) => sum + this.points.get(n.id)[dim], 0) / ns.length;
        p = [mean("x"), mean("y")];
        while ([...this.domains.values()].some((d) => Math.hypot(d.x - p[0], d.y - p[1]) < 55)) p[1] += 55;
      }
      const [x, y] = p,
        radius = (layout.radius.get(t) || 0.7) * base + 9;
      if (layout.centers.has(t)) {
        const id = "zone" + gradientId++,
          grad = svg("radialGradient", { id });
        grad.append(
          svg("stop", { offset: 0, "stop-color": color(t), "stop-opacity": 0.17 }),
          svg("stop", { offset: 1, "stop-color": color(t), "stop-opacity": 0.015 }),
        );
        this.defs.append(grad);
        zones.append(svg("circle", { cx: x, cy: y, r: radius, fill: "url(#" + id + ")" }));
      }
      const g = this.control("topic", t, t + " · " + ns.length);
      g.append(
        svg("circle", {
          cx: x,
          cy: y,
          r: Math.min(32, Math.max(15, radius * 0.45)),
          fill: color(t),
          "fill-opacity": 0.15,
          stroke: color(t),
          "stroke-opacity": 0.65,
        }),
      );
      overview.append(g);
      this.domains.set(t, {
        x,
        y,
        radius,
        el: g,
        title: leaf(t),
        count: ns.length,
        primary: layout.centers.has(t),
      });
    }
    const aggregate = (a, b, entry) => {
      if (!a || !b || a === b) return;
      const key = JSON.stringify([a, b].sort());
      if (!this.aggregates.has(key)) this.aggregates.set(key, []);
      this.aggregates.get(key).push(entry);
    };
    for (const n of nodes)
      for (const t of topicsOf(n).slice(1)) aggregate(topicsOf(n)[0], t, { a: n.id, kind: "membership" });
    const marker = svg("marker", {
      id: "shared-arrow",
      viewBox: "0 0 10 10",
      refX: 10,
      refY: 5,
      markerWidth: 6,
      markerHeight: 6,
      orient: "auto",
    });
    marker.append(svg("path", { d: "M0 0 L10 5 L0 10", fill: "none", stroke: "#74bc9e" }));
    this.defs.append(marker);
    for (const e of allLinks) {
      const a = this.points.get(e.a),
        b = this.points.get(e.b);
      if (!a || !b) continue;
      aggregate(domainsById.get(e.a), domainsById.get(e.b), e);
      const g = e.id ? this.control("edge", e.id, e.question || "知识联系") : svg("g");
      const attrs = { x1: a.x, y1: a.y, x2: b.x, y2: b.y };
      if (e.kind === "shared") {
        const d = Math.hypot(b.x - a.x, b.y - a.y) || 1;
        attrs.x2 -= ((b.x - a.x) * 7) / d;
        attrs.y2 -= ((b.y - a.y) * 7) / d;
      }
      if (e.id) g.append(svg("line", { ...attrs, stroke: "transparent", "stroke-width": 12 }));
      let stroke = e.kind === "shared" ? "#74bc9e" : "#8594a0";
      if (e.mode === "known") {
        const id = "edge-color" + gradientId++,
          grad = svg("linearGradient", { id, gradientUnits: "userSpaceOnUse", ...attrs });
        grad.append(
          svg("stop", { offset: 0, "stop-color": color(a.topics[0], 7) }),
          svg("stop", { offset: 1, "stop-color": color(b.topics[0], 7) }),
        );
        this.defs.append(grad);
        stroke = "url(#" + id + ")";
      }
      g.append(
        svg("line", {
          ...attrs,
          class: "edge-line",
          stroke,
          "stroke-width": e.mode === "known" ? 2.2 : 1.3,
          "stroke-dasharray":
            e.mode === "gap" ? "6 4" : e.mode === "guess" ? "1.5 4.5" : e.kind === "point" ? "2 3" : "none",
          "marker-end": e.kind === "shared" ? "url(#shared-arrow)" : "none",
          opacity: e.kind ? 0.64 : 1,
        }),
      );
      if (e.rusty)
        g.append(svg("circle", { cx: (a.x + b.x) / 2, cy: (a.y + b.y) / 2, r: 2.8, fill: "#ff9a3c" }));
      if (e.id) this.links.set(e.id, { el: g, a: e.a, b: e.b });
      lines.append(g);
    }
    for (const [key, entries] of this.aggregates) {
      const [a, b] = JSON.parse(key).map((t) => this.domains.get(t));
      const g = this.control("domains", key, JSON.parse(key).join(" ↔ ") + " · " + entries.length);
      const coords = { x1: a.x, y1: a.y, x2: b.x, y2: b.y };
      g.append(
        svg("line", { ...coords, stroke: "transparent", "stroke-width": 14 }),
        svg("line", {
          ...coords,
          stroke: "#8ba6aa",
          "stroke-width": 1 + Math.log2(1 + entries.length),
          "stroke-opacity": 0.6,
        }),
      );
      overview.prepend(g);
    }
    this.applyClasses();
    this.paint(true);
  }
  setView({ selected, hits = {}, filtering = false, topic = "", ai = true }) {
    Object.assign(this, { selected, hits, filtering, topic, ai });
    this.applyClasses();
    this.settleLabels();
  }
  applyClasses() {
    const nodes = new Set(this.hits.node_ids),
      edges = new Set(this.hits.edge_ids);
    this.viewport.classList.toggle("without-ai", !this.ai);
    for (const [id, p] of this.points) {
      const match = this.filtering ? nodes.has(id) : this.topic && p.topics.includes(this.topic);
      p.el.classList.toggle("found", Boolean(match));
      p.el.classList.toggle("dim", Boolean((this.filtering || this.topic) && !match));
      p.el.classList.toggle("sel", id === this.selected);
    }
    for (const [id, e] of this.links) {
      const scoped = !this.topic || [e.a, e.b].some((n) => this.points.get(n).topics.includes(this.topic));
      e.el.classList.toggle("found", edges.has(id));
      e.el.classList.toggle("sel", id === this.selected);
      e.el.classList.toggle("dim", !scoped || (this.filtering && !edges.has(id)));
    }
    for (const [t, d] of this.domains)
      d.el.classList.toggle(
        "dim",
        this.topic ? t !== this.topic : this.filtering && !this.hits.topic_counts?.[t],
      );
  }
  schedule() {
    if (!this.frame)
      this.frame = requestAnimationFrame(() => {
        this.frame = 0;
        this.paint(false);
      });
  }
  paint(force) {
    if (!this.width) return;
    const x = this.width / 2 + this.dx,
      y = this.height / 2 + this.dy,
      z = this.zoom;
    this.viewport.setAttribute("transform", "translate(" + x + " " + y + ") scale(" + z + ")");
    const detail = nextLOD(this.detail, z);
    if (force || detail !== this.detail) {
      this.detail = detail;
      this.viewport.classList.toggle("overview", !detail);
      this.placeLabels();
    } else if (this.labelOrigin) {
      const ratio = z / this.labelOrigin.z;
      this.labels.setAttribute(
        "transform",
        "translate(" +
          (x - this.labelOrigin.x * ratio) +
          " " +
          (y - this.labelOrigin.y * ratio) +
          ") scale(" +
          ratio +
          ")",
      );
      this.settleLabels();
    }
  }
  settleLabels() {
    clearTimeout(this.timer);
    this.timer = setTimeout(() => this.placeLabels(), 90);
  }
  placeLabels() {
    if (!this.width) return;
    clearTimeout(this.timer);
    const x = this.width / 2 + this.dx,
      y = this.height / 2 + this.dy,
      z = this.zoom;
    this.labelOrigin = { x, y, z };
    const labels = document.createDocumentFragment(),
      occupied = [];
    const label = (value, wx, wy, cls, priority = false) => {
      const anchor = wx * z + x,
        py = wy * z + y,
        width = textWidth(value, 12) + 8;
      if (anchor < 0 || py < 12 || anchor > this.width || py > this.height - 3) return;
      const px = anchor + width <= this.width ? anchor : anchor - width - 12;
      if (px < 0) return;
      if (!priority && occupied.some((b) => px < b[1] && b[0] < px + width && Math.abs(b[2] - py) < 17))
        return;
      occupied.push([px, px + width, py]);
      const g = svg("g", { class: cls, transform: "translate(" + px + " " + py + ")" });
      if (cls.includes("found")) g.append(svg("rect", { x: -2, y: -12, width, height: 16, rx: 3 }));
      g.append(svg("text", {}, value));
      labels.append(g);
    };
    for (const d of this.domains.values()) {
      if (this.detail && !d.primary) continue;
      label(
        this.detail ? d.title : d.title + " · " + d.count,
        d.x - textWidth(d.title, 12) / 2 / z,
        d.y - (this.detail ? d.radius * 0.8 : 0),
        this.detail ? "zone" : "dlabel",
      );
    }
    if (this.detail) {
      const rank = (p) =>
        (p.el.classList.contains("sel") ? 1e6 : 0) +
        (p.el.classList.contains("found") ? 1e5 : 0) +
        (p.gray ? -1 : 0) +
        p.weight;
      for (const p of [...this.points.values()].sort((a, b) => rank(b) - rank(a))) {
        if (p.el.classList.contains("dim") && !p.el.classList.contains("sel")) continue;
        label(
          p.title,
          p.x + 9,
          p.y + 3,
          "label " +
            (p.gray ? "gray " : "") +
            (p.el.classList.contains("found") ? "found " : "") +
            (p.el.classList.contains("sel") ? "sel" : ""),
          p.el.classList.contains("sel"),
        );
      }
    }
    this.labels.removeAttribute("transform");
    this.labels.replaceChildren(labels);
  }
}
