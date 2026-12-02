"use strict";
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
function leaf(s) {
  return s.split("/").pop().trim();
}
function norm(s) {
  return String(s || "")
    .normalize("NFKC")
    .toLowerCase()
    .replace(/[\s，,？?！!、。·“”「」]/g, "");
}
function matches(n, q, topic) {
  if (topic && !n.topics.includes(topic)) return false;
  return (
    !q ||
    String(q)
      .trim()
      .split(/\s+/)
      .every((w) =>
        norm([n.title, ...n.aliases, ...n.topics, n.context, n.search].join(" ")).includes(norm(w)),
      )
  );
}

/* ── 学科配色 ──────────────────────────────────────────────
   同一学科（分类路径的第一段）共享一个色相，子类只微调明度。
   色相刻意避开：琥珀/黄（复习、检索）、紫（AI）、灰（未知）。 */
const hueSlots = [152, 208, 346, 92, 186, 232, 10, 322, 126, 170];
const palette = { roots: [], key: "" };
function rootOf(t) {
  return String(t || "")
    .split("/")[0]
    .trim();
}
function setPalette(nodes) {
  const roots = [...new Set(nodes.flatMap((n) => n.topics.map(rootOf)))].sort((a, b) =>
    a.localeCompare(b, "zh"),
  );
  const key = roots.join("|");
  if (key !== palette.key) {
    palette.roots = roots;
    palette.key = key;
  }
}
function color(t, tone = 0) {
  const root = rootOf(t),
    i = palette.roots.indexOf(root),
    slot = i < 0 ? hash(root) % hueSlots.length : i % hueSlots.length,
    cycle = i < 0 ? 0 : Math.floor(i / hueSlots.length) % 2,
    sub = String(t).includes("/") ? (hash(t) % 5) - 2 : 0;
  const hue = hueSlots[slot] + sub * 4,
    sat = 62 - cycle * 14,
    light = 63 + sub * 3 - cycle * 9 + tone;
  return "hsl(" + hue + ", " + sat + "%, " + light + "%)";
}

const STAGE = {
  bg: "#0f161d",
  text: "#dfe7ee",
  muted: "#8794a1",
  gray: "#8b97a3",
  grayFill: "#16202a",
  line: "#93a1ae",
  search: "#ffd84a",
  review: "#ff9a3c",
  ai: "#b69cff",
  select: "#ffffff",
};
const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));
function textWidth(s, size) {
  let w = 0;
  for (const ch of s) w += ch.codePointAt(0) > 255 ? size : size * 0.56;
  return w;
}
const reducedMotion = () => window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;

class CloudMap {
  constructor(el, choose) {
    this.el = el;
    this.choose = choose;
    this.zoom = 1;
    this.dx = 0;
    this.dy = 0;
    this.view = { zoom: 1, dx: 0, dy: 0 };
    this.pointers = new Map();
    this.cache = null;
    new ResizeObserver(() => this.draw()).observe(el);
    el.addEventListener(
      "wheel",
      (e) => {
        e.preventDefault();
        const r = el.getBoundingClientRect();
        this.settle();
        this.scale(
          Math.exp(-e.deltaY * 0.0015),
          e.clientX - r.left - r.width / 2,
          e.clientY - r.top - r.height / 2,
          false,
        );
      },
      { passive: false },
    );
    el.addEventListener("pointerdown", (e) => {
      if (e.target.closest(".action")) return;
      this.settle();
      this.pointers.set(e.pointerId, [e.clientX, e.clientY]);
      el.setPointerCapture(e.pointerId);
      el.classList.add("dragging");
      this.gesture();
    });
    el.addEventListener("pointermove", (e) => {
      if (!this.pointers.has(e.pointerId)) return;
      this.pointers.set(e.pointerId, [e.clientX, e.clientY]);
      const pts = [...this.pointers.values()];
      if (pts.length === 1 && this.drag) {
        this.dx = pts[0][0] - this.drag[0];
        this.dy = pts[0][1] - this.drag[1];
        this.sync();
      } else if (pts.length >= 2 && this.pinch) {
        const r = el.getBoundingClientRect(),
          d = Math.hypot(pts[0][0] - pts[1][0], pts[0][1] - pts[1][1]) || 1,
          mx = (pts[0][0] + pts[1][0]) / 2,
          my = (pts[0][1] + pts[1][1]) / 2;
        this.dx += mx - this.pinch.mx;
        this.dy += my - this.pinch.my;
        this.scale(d / this.pinch.d, mx - r.left - r.width / 2, my - r.top - r.height / 2, false);
        this.pinch = { d, mx, my };
      }
    });
    const end = (e) => {
      if (!this.pointers.delete(e.pointerId)) return;
      if (!this.pointers.size) el.classList.remove("dragging");
      this.gesture();
    };
    el.addEventListener("pointerup", end);
    el.addEventListener("pointercancel", end);
    el.addEventListener("keydown", (e) => this.key(e));
  }
  gesture() {
    const pts = [...this.pointers.values()];
    this.drag = pts.length === 1 ? [pts[0][0] - this.dx, pts[0][1] - this.dy] : null;
    this.pinch =
      pts.length >= 2
        ? {
            d: Math.hypot(pts[0][0] - pts[1][0], pts[0][1] - pts[1][1]) || 1,
            mx: (pts[0][0] + pts[1][0]) / 2,
            my: (pts[0][1] + pts[1][1]) / 2,
          }
        : null;
  }
  key(e) {
    if (e.altKey || e.ctrlKey || e.metaKey) return;
    const step = 70,
      moves = { ArrowLeft: [step, 0], ArrowRight: [-step, 0], ArrowUp: [0, step], ArrowDown: [0, -step] };
    if (moves[e.key]) {
      e.preventDefault();
      this.settle();
      this.dx += moves[e.key][0];
      this.dy += moves[e.key][1];
      this.animate(160);
    } else if (e.key === "+" || e.key === "=") {
      e.preventDefault();
      this.scale(1.25);
    } else if (e.key === "-" || e.key === "_") {
      e.preventDefault();
      this.scale(0.8);
    } else if (e.key === "0") {
      e.preventDefault();
      this.home();
    }
  }
  maxZoom() {
    return Math.max(3.5, this.geo ? 34 / this.geo.base : 3.5);
  }
  scale(f, x = 0, y = 0, animate = true) {
    const z = clamp(this.zoom * f, 0.4, this.maxZoom()),
      ratio = z / this.zoom;
    this.dx = x - (x - this.dx) * ratio;
    this.dy = y - (y - this.dy) * ratio;
    this.zoom = z;
    if (animate) this.animate();
    else this.sync();
  }
  home() {
    this.zoom = 0.55;
    this.dx = this.dy = 0;
    this.animate(340);
  }
  /** 把世界坐标点移到视口中央。 */
  focusWorld(x, y, z) {
    if (!this.geo) return;
    const { base, cx, cy } = this.geo;
    this.zoom = clamp(z, 0.4, this.maxZoom());
    this.dx = -(x - cx) * base * this.zoom;
    this.dy = -(y - cy) * base * this.zoom;
    this.animate(380);
  }
  /** 选中检索结果后，若该点不在视野或仍在总览层级，平移/放大到它。 */
  reveal(id) {
    const L = this.cache?.layout,
      g = this.geo;
    if (!L || !g || !L.full.has(id)) return;
    const [x, y] = L.full.get(id),
      z = this.zoom < 0.95 ? 1.15 : this.zoom,
      sx = g.w / 2 + (x - g.cx) * g.base * z + (z === this.zoom ? this.dx : 0),
      sy = g.h / 2 + (y - g.cy) * g.base * z + (z === this.zoom ? this.dy : 0);
    if (z !== this.zoom || sx < 0 || sy < 0 || sx > g.w || sy > g.h) this.focusWorld(x, y, z);
  }
  sync() {
    if (this.frame) cancelAnimationFrame(this.frame);
    this.frame = null;
    this.view = { zoom: this.zoom, dx: this.dx, dy: this.dy };
    this.draw();
  }
  /** 动画中被拖拽打断时，以当前画面为准。 */
  settle() {
    if (!this.frame) return;
    cancelAnimationFrame(this.frame);
    this.frame = null;
    Object.assign(this, { zoom: this.view.zoom, dx: this.view.dx, dy: this.view.dy });
  }
  animate(ms = 260) {
    if (reducedMotion() || !this.el.clientWidth) return this.sync();
    if (this.frame) cancelAnimationFrame(this.frame);
    const from = { ...this.view },
      start = performance.now();
    const tick = (now) => {
      const t = Math.min(1, (now - start) / ms),
        k = 1 - Math.pow(1 - t, 3);
      this.view = {
        zoom: from.zoom * Math.pow(this.zoom / from.zoom, k),
        dx: from.dx + (this.dx - from.dx) * k,
        dy: from.dy + (this.dy - from.dy) * k,
      };
      this.draw();
      this.frame = t < 1 ? requestAnimationFrame(tick) : null;
    };
    this.frame = requestAnimationFrame(tick);
  }
  control(group, label, fn, extra = "", key = label) {
    group.setAttribute("class", ("action " + extra).trim());
    group.setAttribute("data-focus-key", extra + ":" + key);
    group.setAttribute("role", "button");
    group.setAttribute("tabindex", "0");
    group.setAttribute("aria-label", label);
    group.append(svg("title", {}, label));
    group.addEventListener("click", fn);
    group.addEventListener("keydown", (e) => {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        e.stopPropagation();
        fn();
      }
    });
  }

  /* ── 布局：每个主分类是一团向日葵式点阵；团与团按面积螺旋排布，
     有联系的团彼此靠近。团内按联系做广度优先，枢纽居中、灰点在外圈。 ── */
  layoutFor(ns, links, aspect) {
    const bucket = Math.round(clamp(aspect, 0.45, 2.6) * 4) / 4;
    if (this.cache && this.cache.data === this.data && this.cache.bucket === bucket) return this.cache.layout;
    const degree = {},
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
      const t = n.topics[0];
      if (!groups.has(t)) groups.set(t, []);
      groups.get(t).push(n);
    }
    const weight = (n) => (degree[n.id] || 0) + n.refs.length * 0.5;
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
    const domainOf = new Map(ns.map((n) => [n.id, n.topics[0]]));
    const ties = new Map();
    const tie = (a, b) => {
      if (!a || !b || a === b) return;
      const key = a < b ? a + "\u0000" + b : b + "\u0000" + a;
      ties.set(key, (ties.get(key) || 0) + 1);
    };
    for (const e of links) tie(domainOf.get(e.a), domainOf.get(e.b));
    for (const n of ns) for (const t of n.topics.slice(1)) if (groups.has(t)) tie(n.topics[0], t);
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
    this.cache = { data: this.data, bucket, layout };
    return layout;
  }

  draw() {
    const data = this.data,
      el = this.el,
      w = el.clientWidth,
      h = el.clientHeight;
    if (!data) return;
    const ns = data.nodes,
      domains = [...new Set(ns.flatMap((n) => n.topics))].sort();
    setPalette(ns);
    const filtered = Boolean(this.query || this.topic),
      hit = new Set(ns.filter((n) => matches(n, this.query, this.topic)).map((n) => n.id));
    const byId = new Map(ns.map((n) => [n.id, n]));
    this.edgeHits = this.query
      ? data.edges.filter((e) => {
          if (this.topic && ![e.a, e.b].some((id) => byId.get(id)?.topics.includes(this.topic))) return false;
          const text = norm(
            [e.question, ...(e.notes || [e.evidence]).map((r) => data.refs[r]?.text || "")].join(" "),
          );
          return this.query
            .trim()
            .split(/\s+/)
            .every((word) => text.includes(norm(word)));
        })
      : [];
    const matchingEdges = new Set(this.edgeHits.map((e) => e.id));
    const links = [...data.structure, ...data.edges];
    const domainOf = new Map(ns.map((n) => [n.id, n.topics[0]]));
    const aggregates = new Map();
    this.aggregates = aggregates;
    function connectDomains(a, b, entry) {
      if (!a || !b || a === b) return;
      const key = JSON.stringify([a, b].sort());
      if (!aggregates.has(key)) aggregates.set(key, []);
      aggregates.get(key).push(entry);
    }
    for (const n of ns)
      for (const t of n.topics.slice(1)) connectDomains(n.topics[0], t, { label: "共同收录", a: n.id });
    for (const e of links) connectDomains(domainOf.get(e.a), domainOf.get(e.b), e);
    if (!w || !h) return;

    /* ── 视图几何 ── */
    const L = this.layoutFor(ns, links, w / h);
    const base = Math.min(w / L.bw, h / L.bh, 64);
    this.geo = { base, cx: L.cx, cy: L.cy, w, h };
    const V = this.view,
      z = V.zoom,
      detail = clamp((z - 0.55) / 0.4, 0, 1),
      spread = 1.45 - 0.45 * detail,
      shrink = 0.32 + 0.68 * detail,
      k = base * z;
    const screen = (x, y) => [w / 2 + (x - L.cx) * k + V.dx, h / 2 + (y - L.cy) * k + V.dy];
    const centerOf = (t) => {
      const c = L.centers.get(t);
      return [L.cx + (c[0] - L.cx) * spread, L.cy + (c[1] - L.cy) * spread];
    };
    const pos = new Map();
    for (const n of ns) {
      const c = centerOf(n.topics[0]),
        o = L.offsets.get(n.id);
      pos.set(n.id, screen(c[0] + o[0] * shrink, c[1] + o[1] * shrink));
    }
    const members = new Map(domains.map((t) => [t, []]));
    for (const n of ns) for (const t of n.topics) members.get(t).push(n);
    const domainScreen = new Map();
    for (const t of domains) {
      if (L.centers.has(t)) domainScreen.set(t, screen(...centerOf(t)));
      else {
        const ps = members.get(t).map((n) => pos.get(n.id));
        domainScreen.set(t, [
          ps.reduce((s, p) => s + p[0], 0) / ps.length,
          ps.reduce((s, p) => s + p[1], 0) / ps.length,
        ]);
      }
    }

    // 次分类与主分类可能具有完全相同的成员。先错开标签和点击区，再绘制各自的连线。
    if (detail < 1) {
      const occupied = [];
      const directions = [
        [0, -1],
        [0, 1],
        [-1, 0],
        [1, 0],
        [-1, -1],
        [1, -1],
        [-1, 1],
        [1, 1],
      ];
      const secondary = domains.filter((t) => !L.centers.has(t));
      for (const t of [...L.centers.keys(), ...secondary]) {
        const primary = L.centers.has(t);
        const radius = primary ? Math.max(14, L.radius.get(t) * shrink * k + 8) : 18;
        const width = textWidth(leaf(t) + " · " + members.get(t).length, primary ? 13 : 12);
        const rx = Math.max(radius, width / 2) + 3;
        const ry = radius + 3;
        const [cx, cy] = domainScreen.get(t);
        let x = cx,
          y = cy;
        if (!primary) {
          find: for (let ring = 0; ring <= 6; ring++) {
            for (const [dx, dy] of directions) {
              const px = cx + 44 * ring * dx,
                py = cy + 44 * ring * dy;
              if (px - V.dx < rx || px - V.dx > w - rx || py - V.dy < ry || py - V.dy > h - ry) continue;
              if (occupied.some((b) => Math.abs(px - b.x) < rx + b.rx && Math.abs(py - b.y) < ry + b.ry))
                continue;
              x = px;
              y = py;
              break find;
            }
          }
          const fade = clamp((1 - detail) * 2, 0, 1);
          domainScreen.set(t, [cx + (x - cx) * fade, cy + (y - cy) * fade]);
        }
        occupied.push({ x, y, rx, ry });
      }
    }

    const root = svg("g"),
      defs = svg("defs"),
      layer = svg("g"),
      labels = svg("g", { class: "labels", "pointer-events": "none" });
    root.append(defs, layer, labels);
    let gid = 0;
    const gradient = (p, q, ca, cb) => {
      const id = "cg" + gid++;
      const g = svg("linearGradient", {
        id,
        gradientUnits: "userSpaceOnUse",
        x1: p[0],
        y1: p[1],
        x2: q[0],
        y2: q[1],
      });
      g.append(
        svg("stop", { offset: "0", "stop-color": ca }),
        svg("stop", { offset: "1", "stop-color": cb }),
      );
      defs.append(g);
      return "url(#" + id + ")";
    };
    const line = (p, q, attrs, parent = layer) =>
      parent.append(svg("line", { x1: p[0], y1: p[1], x2: q[0], y2: q[1], ...attrs }));
    const domainHit = (t) => !filtered || members.get(t).some((n) => hit.has(n.id));

    /* ── 0 学科色域：每个主分类底下一团极淡的同色光晕，放大后仍能分辨学科 ── */
    for (const t of L.centers.keys()) {
      const [x, y] = domainScreen.get(t),
        R = L.radius.get(t) * shrink * k + 14 + 10 * detail;
      if (x + R < 0 || y + R < 0 || x - R > w || y - R > h) continue;
      const id = "zg" + gid++,
        glow = svg("radialGradient", { id });
      glow.append(
        svg("stop", { offset: "0", "stop-color": color(t), "stop-opacity": 0.14 }),
        svg("stop", { offset: "0.65", "stop-color": color(t), "stop-opacity": 0.06 }),
        svg("stop", { offset: "1", "stop-color": color(t), "stop-opacity": 0 }),
      );
      defs.append(glow);
      layer.append(
        svg("circle", {
          cx: x,
          cy: y,
          r: R,
          fill: "url(#" + id + ")",
          opacity: domainHit(t) ? 1 : 0.3,
          "pointer-events": "none",
        }),
      );
    }

    /* ── 1 跨域总览：领域之间的聚合连线 ── */
    if (detail < 1) {
      for (const [key, entries] of aggregates) {
        const [a, b] = JSON.parse(key),
          p = domainScreen.get(a),
          q = domainScreen.get(b);
        if (!p || !q) continue;
        const lit = domainHit(a) && domainHit(b);
        const g = svg("g", { opacity: (1 - detail) * (filtered && !lit ? 0.25 : 1) }),
          coords = { x1: p[0], y1: p[1], x2: q[0], y2: q[1] };
        g.append(
          svg("line", {
            ...coords,
            class: "agg",
            stroke: gradient(p, q, color(a), color(b)),
            "stroke-width": Math.min(6, 0.8 + Math.log2(entries.length + 1)),
            "stroke-linecap": "round",
          }),
          svg("line", { ...coords, class: "hit", stroke: "transparent", "stroke-width": 13 }),
        );
        if (detail < 0.5) this.control(g, a + " ↔ " + b, () => this.choose("domains", key), "agg-link");
        layer.append(g);
      }
      /* 次级分类：从标签向成员发出虚线 */
      for (const t of domains) {
        if (L.centers.has(t)) continue;
        const c = domainScreen.get(t);
        for (const n of members.get(t))
          line(c, pos.get(n.id), {
            stroke: color(t),
            "stroke-width": 0.8,
            "stroke-dasharray": "1 3",
            opacity: 0.45 * (1 - detail),
          });
      }
    }

    /* ── 2 结构线（篇内小节等）：细、带学科色，构成云图的纹理 ── */
    for (const e of data.structure) {
      const p = pos.get(e.a),
        q = pos.get(e.b);
      if (!p || !q) continue;
      const da = domainOf.get(e.a),
        db = domainOf.get(e.b),
        lit = !filtered || (hit.has(e.a) && hit.has(e.b));
      line(p, q, {
        stroke: da === db ? color(da) : STAGE.line,
        "stroke-width": 0.8,
        opacity: (0.22 + 0.3 * detail) * (lit ? 1 : 0.3),
      });
    }

    /* ── 3 本人记录的联系：已走通=学科渐变实线；待走通=灰虚线；猜测=灰点线 ── */
    if (detail > 0.12) {
      for (const e of data.edges) {
        const p = pos.get(e.a),
          q = pos.get(e.b);
        if (!p || !q) continue;
        const known = e.mode === "known",
          found = matchingEdges.has(e.id),
          chosen = e.id === this.selected;
        const g = svg("g", { opacity: detail * (filtered && !found && !chosen ? 0.28 : 1) });
        const attrs = { x1: p[0], y1: p[1], x2: q[0], y2: q[1] };
        if (chosen)
          g.append(
            svg("line", {
              ...attrs,
              stroke: STAGE.select,
              "stroke-width": 7,
              opacity: 0.22,
              "stroke-linecap": "round",
            }),
          );
        if (found)
          g.append(
            svg("line", {
              ...attrs,
              stroke: STAGE.search,
              "stroke-width": 8,
              opacity: 0.25,
              "stroke-linecap": "round",
            }),
          );
        g.append(
          svg("line", {
            ...attrs,
            stroke: found
              ? STAGE.search
              : known
                ? gradient(p, q, color(domainOf.get(e.a), 6), color(domainOf.get(e.b), 6))
                : STAGE.gray,
            "stroke-width": chosen || found ? 2.8 : known ? 2 : 1.6,
            "stroke-dasharray": known ? "" : e.mode === "guess" ? "1.5 4.5" : "6 4",
            "stroke-linecap": "round",
          }),
        );
        g.append(svg("line", { ...attrs, class: "hit", stroke: "transparent", "stroke-width": 14 }));
        if (e.rusty)
          g.append(
            svg("circle", {
              cx: (p[0] + q[0]) / 2,
              cy: (p[1] + q[1]) / 2,
              r: 3.6,
              fill: STAGE.review,
              stroke: STAGE.bg,
              "stroke-width": 1.2,
            }),
          );
        this.control(g, e.question, () => this.choose("edge", e.id), "edge", e.id);
        layer.append(g);
      }
    }

    /* ── 4 AI 巡查提示：紫色菱形 + 点线 ── */
    if (detail > 0.12 && this.ai)
      for (const [i, f] of data.findings
        .filter((x) => ["new", "later", "handled"].includes(x.status))
        .entries()) {
        const anchors = f.nodes.map((id) => pos.get(id)).filter(Boolean);
        if (!anchors.length) continue;
        const [x, y] = anchors[0],
          g = svg("g", { opacity: (f.status === "later" ? 0.5 : 1) * detail });
        for (const other of anchors.slice(1, 3))
          line([x, y], other, {
            stroke: STAGE.ai,
            "stroke-dasharray": "1.5 4",
            "stroke-linecap": "round",
            opacity: 0.6 * detail,
          });
        const xx = x + 13 + (i % 3) * 8,
          yy = y - 13;
        g.append(
          svg("circle", { class: "hit", cx: xx, cy: yy, r: 9, fill: "transparent" }),
          svg("path", {
            d: "M " + xx + " " + (yy - 5.5) + " l 5.5 5.5 -5.5 5.5 -5.5 -5.5 z",
            fill: STAGE.ai,
            stroke: STAGE.bg,
            "stroke-width": 1.2,
          }),
        );
        this.control(g, f.summary, () => this.choose("finding", f.id), "finding", f.id);
        layer.append(g);
      }

    /* ── 5 知识点 ── */
    const interactive = detail > 0.12,
      sizeK = clamp(0.55 + 0.45 * z, 0.62, 1.4) * (0.72 + 0.28 * detail),
      maxR = Math.max(2.2, k * 0.42);
    const radii = new Map();
    const obstacles = [];
    for (const n of ns) {
      const [x, y] = pos.get(n.id),
        r = Math.min(
          maxR,
          Math.min(10, 2.6 + Math.sqrt((L.degree[n.id] || 0) + n.refs.length) * 1.45) * sizeK,
        );
      radii.set(n.id, r);
      if (x > -20 && y > -20 && x < w + 20 && y < h + 20) obstacles.push([x - r, x + r, y - r, y + r]);
    }
    const ordered = [...ns].sort(
      (a, b) =>
        Number(a.id === this.selected) - Number(b.id === this.selected) ||
        Number(hit.has(a.id)) - Number(hit.has(b.id)),
    );
    for (const n of ordered) {
      const [x, y] = pos.get(n.id),
        found = hit.has(n.id),
        chosen = n.id === this.selected,
        r = radii.get(n.id),
        c = color(n.topics[0]);
      const g = svg("g", {
        transform: "translate(" + x.toFixed(1) + " " + y.toFixed(1) + ")",
        opacity: filtered && !found && !chosen ? 0.16 : 1,
      });
      if (interactive) g.append(svg("circle", { class: "hit", r: Math.max(r + 3, 9), fill: "transparent" }));
      if (filtered && found) {
        g.append(
          svg("circle", { r: r + 9, fill: STAGE.search, opacity: 0.16 }),
          svg("circle", { r: r + 4, fill: "none", stroke: STAGE.search, "stroke-width": 2 }),
        );
      }
      if (chosen)
        g.append(
          svg("circle", {
            r: r + (filtered && found ? 6.5 : 4),
            fill: "none",
            stroke: STAGE.select,
            "stroke-width": 1.8,
          }),
        );
      g.append(
        svg("circle", {
          class: "dot",
          r,
          fill: n.gray ? STAGE.grayFill : c,
          stroke: n.gray ? STAGE.gray : "none",
          "stroke-width": n.gray ? 1.3 : 0,
          "stroke-dasharray": n.gray ? "2 2" : "",
        }),
      );
      if (n.rusty)
        g.append(
          svg("circle", {
            cx: r * 0.78 + 1,
            cy: -r * 0.78 - 1,
            r: Math.max(2.6, r * 0.38),
            fill: STAGE.review,
            stroke: STAGE.bg,
            "stroke-width": 1.2,
          }),
        );
      if (interactive) this.control(g, n.title, () => this.choose("node", n.id), "node", n.id);
      layer.append(g);
    }

    /* ── 6 标签：选中 > 检索命中 > 枢纽；互不遮挡、不压点 ── */
    const occupied = [];
    const free = (b) => !occupied.some((o) => o[0] < b[1] && o[1] > b[0] && o[2] < b[3] && o[3] > b[2]);
    if (detail > 0.12) {
      const priority = (n) => (n.id === this.selected ? 3 : filtered && hit.has(n.id) ? 2 : 0);
      const candidates = [...ns]
        .filter((n) => priority(n) || (detail > 0.3 && (!filtered || hit.has(n.id))))
        .sort(
          (a, b) =>
            priority(b) - priority(a) ||
            (L.degree[b.id] || 0) + b.refs.length - ((L.degree[a.id] || 0) + a.refs.length) ||
            hash(a.id) - hash(b.id),
        )
        .slice(0, 500);
      const budget = ns.length < 160 || z > 1.3 ? Infinity : Math.round(60 * z);
      let shown = 0;
      for (const n of candidates) {
        const pr = priority(n);
        if (!pr && shown >= budget) break;
        const [x, y] = pos.get(n.id),
          r = radii.get(n.id);
        if (x < -40 || y < -40 || x > w + 40 || y > h + 40) continue;
        const label = n.title.length > 13 ? n.title.slice(0, 12) + "…" : n.title,
          size = pr ? 12 : 11.5,
          tw = textWidth(label, size) + (pr === 2 ? 10 : 4),
          th = pr === 2 ? 17 : 14;
        const spots = [
          [0, r + 4 + th / 2],
          [r + 5 + tw / 2, 0],
          [-r - 5 - tw / 2, 0],
          [0, -r - 4 - th / 2],
        ];
        for (const [ox, oy] of spots) {
          const cx = x + ox,
            cy = y + oy,
            b = [cx - tw / 2, cx + tw / 2, cy - th / 2, cy + th / 2];
          if (b[0] < 2 || b[1] > w - 2 || b[2] < 2 || b[3] > h - 2) continue;
          if (!free(b)) continue;
          if (
            !pr &&
            obstacles.some(
              (o) =>
                o[0] < b[1] &&
                o[1] > b[0] &&
                o[2] < b[3] &&
                o[3] > b[2] &&
                !(o[0] === x - r && o[2] === y - r),
            )
          )
            continue;
          occupied.push(b);
          const t = svg("g", {
            class: "label" + (pr === 3 ? " sel" : pr === 2 ? " found" : n.gray ? " gray" : ""),
          });
          if (pr === 2) t.append(svg("rect", { x: b[0], y: b[2], width: tw, height: th, rx: 3 }));
          t.append(svg("text", { x: cx, y: cy, dy: "0.36em", "text-anchor": "middle" }, label));
          labels.append(t);
          if (!pr) shown++;
          break;
        }
      }
    }

    /* ── 6b 学科名（细节层级）：总览标签淡出后，在每团上沿给出学科名；优先级最低，让位于知识点标签 ── */
    if (detail > 0.5) {
      const fade = Math.min(1, (detail - 0.5) * 2.5);
      for (const t of L.centers.keys()) {
        const [x, y] = domainScreen.get(t),
          text = leaf(t),
          tw = textWidth(text, 11) * 1.14 + 6,
          th = 14,
          cy = y - L.radius.get(t) * shrink * k - 13,
          b = [x - tw / 2, x + tw / 2, cy - th / 2, cy + th / 2];
        if (b[0] < 2 || b[1] > w - 2 || b[2] < 2 || b[3] > h - 2 || !free(b)) continue;
        if (obstacles.some((o) => o[0] < b[1] && o[1] > b[0] && o[2] < b[3] && o[3] > b[2])) continue;
        occupied.push(b);
        labels.append(
          svg(
            "text",
            {
              class: "zone",
              x,
              y: cy,
              dy: "0.36em",
              "text-anchor": "middle",
              style: "fill:" + color(t, 10),
              opacity: fade * (domainHit(t) ? 0.9 : 0.3),
            },
            text,
          ),
        );
      }
    }

    /* ── 7 领域标签（总览层级） ── */
    if (detail < 0.96) {
      const order = [...domains].sort(
        (a, b) =>
          Number(L.centers.has(b)) - Number(L.centers.has(a)) ||
          members.get(b).length - members.get(a).length,
      );
      for (const t of order) {
        const [x, y] = domainScreen.get(t),
          list = members.get(t),
          primary = L.centers.has(t),
          knot = primary ? L.radius.get(t) * shrink * k : 10;
        const g = svg("g", {
          transform: "translate(" + x.toFixed(1) + " " + y.toFixed(1) + ")",
          opacity: (1 - detail) * (domainHit(t) ? 1 : 0.32),
        });
        g.append(
          svg("circle", {
            class: "hit knot" + (primary ? "" : " secondary"),
            r: Math.max(14, knot + 8),
            fill: color(t),
            "fill-opacity": primary ? 0.07 : 0.04,
            stroke: color(t),
            "stroke-opacity": primary ? 0.22 : 0.4,
            "stroke-dasharray": primary ? "" : "2 3",
          }),
        );
        const text = leaf(t) + " · " + list.length,
          size = primary ? 13 : 12,
          tw = textWidth(text, size) + 6,
          b = [x - tw / 2, x + tw / 2, y - 9, y + 9];
        const label = svg("text", {
          class: "dlabel" + (primary ? "" : " secondary") + (free(b) ? "" : " tucked"),
          "text-anchor": "middle",
          dy: "0.36em",
        });
        if (free(b)) occupied.push(b);
        label.append(svg("tspan", {}, leaf(t)), svg("tspan", { class: "count" }, " · " + list.length));
        g.append(label);
        if (detail < 0.5)
          this.control(
            g,
            t,
            () => {
              const lead = list.find((n) => n.topics[0] === t) || list[0];
              const center = lead ? L.centers.get(lead.topics[0]) : null;
              if (center) this.focusWorld(center[0], center[1], 1.6);
              if (lead && lead.topics[0] !== t && this.onTopic) this.onTopic(t);
            },
            "domain",
          );
        layer.append(g);
      }
    }
    const focused =
      el.contains(document.activeElement) && document.activeElement.getAttribute("data-focus-key");
    el.replaceChildren(root);
    if (focused) {
      const next = el.querySelector('[data-focus-key="' + CSS.escape(focused) + '"]');
      (next || el).focus({ preventScroll: true });
    }
  }
}
