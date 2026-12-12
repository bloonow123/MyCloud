import MarkdownIt from "./vendor/markdown-it.esm.min.mjs";
import katex from "./vendor/katex/katex.mjs";

const md = new MarkdownIt({ html: false, linkify: false, typographer: false });
const escape = md.utils.escapeHtml;
const http = /^https?:\/\/[^\s]+$/i;
const metadata = /^<!--\s*cloud:(?:note|example|point|section|topics|aliases|merged)\b[\s\S]*?-->/i;
const singleTag = /^<(\/?[a-z][\w:-]*)(?=[\s/>])(?:[^<>"']|"[^"]*"|'[^']*')*>/i;
const zoomValue = /^\s*zoom\s*:\s*(\d{1,3}(?:\.\d+)?)%\s*;?\s*$/;

// Consume the complete tag before accepting any attribute.
function typoraImage(raw) {
  const attrs = Object.create(null);
  let rest = raw.slice(4, -1).replace(/\/$/, "");
  const attribute = /^\s+([^\s=/>]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>\x60]+))/;
  while (rest.trim()) {
    const match = attribute.exec(rest);
    if (!match) return null;
    const name = match[1].toLowerCase();
    if (!["src", "alt", "title", "style"].includes(name) || Object.hasOwn(attrs, name)) return null;
    const value = match[2] ?? match[3] ?? match[4];
    attrs[name] = name === "style" ? value : md.utils.unescapeAll(value.replaceAll("\\", "\\\\"));
    rest = rest.slice(match[0].length);
  }
  if (!attrs.src) return null;
  if (Object.hasOwn(attrs, "style")) {
    const zoom = zoomValue.exec(attrs.style);
    if (!zoom || +zoom[1] < 10 || +zoom[1] > 200) return null;
    attrs.zoom = Number(zoom[1]);
  }
  return attrs;
}

export function resolveAsset(src, assetsMap = {}) {
  if (!src || /^([a-z][\w+.-]*:|[/\\#])/i.test(src)) return null;
  let decoded;
  try {
    decoded = decodeURI(src);
  } catch {
    decoded = src;
  }
  for (const key of [src, decoded]) {
    if (!Object.hasOwn(assetsMap, key)) continue;
    const entry = assetsMap[key];
    if (entry?.status === "ok" && /^\/api\/asset\?sig=[\w.%-]+$/.test(entry.url)) return entry.url;
  }
  return null;
}

function imageMarkup({ src, alt = "", title = "", zoom }, env) {
  if (http.test(src))
    return (
      '<a rel="noopener noreferrer" target="_blank" href="' + escape(src) + '">' + escape(alt || src) + "</a>"
    );
  const url = resolveAsset(src, env.assets);
  if (!url) return '<span class="md-img-missing">资源未收录 · ' + escape(src) + "</span>";
  return (
    '<span class="md-figure"><img class="md-img" loading="lazy" src="' +
    escape(url) +
    '" alt="' +
    escape(alt) +
    '"' +
    (title ? ' title="' + escape(title) + '"' : "") +
    (zoom ? ' style="zoom:' + zoom + '%"' : "") +
    "></span>"
  );
}
md.renderer.rules.image = (tokens, i, options, env, renderer) => {
  const t = tokens[i];
  return imageMarkup(
    {
      src: t.attrGet("src"),
      title: t.attrGet("title"),
      alt: renderer.renderInlineAsText(t.children || [], options, env),
    },
    env,
  );
};
md.renderer.rules.typora_image = (ts, i, opts, env) => imageMarkup(ts[i].meta, env);

md.inline.ruler.before("image", "typora_spaced_image", (s, silent) => {
  if (!s.src.startsWith("![", s.pos)) return false;
  const match = /^!\[([^\[\]\n]*)\]\(([^()\s<>"'][^()\n<>"']*\.(?:png|jpe?g|svg|webp|gif))\)/i
    .exec(s.src.slice(s.pos, s.posMax));
  if (!match || !match[2].includes(" ") || /^(?:[\w+.-]+:|[/\\#])/.test(match[2])) return false;
  if (!silent) s.push("typora_image", "img", 0).meta = { alt: match[1], src: match[2] };
  s.pos += match[0].length;
  return true;
});

const externalOrFragment = (url) => http.test(url) || /^#[^\s]*$/.test(url);
const defaultValidate = md.validateLink.bind(md);
// Local paths remain available to the image tokenizer. Only explicit HTTP(S)
// and in-document fragments become navigable anchors in the reader.
md.validateLink = (url) => defaultValidate(url) && !/^(?:data|javascript):/i.test(url);
md.renderer.rules.link_open = (tokens, i, opts, env, renderer) => {
  const token = tokens[i],
    href = token.attrGet("href");
  if (!externalOrFragment(href)) token.attrs = [];
  if (http.test(href)) {
    token.attrSet("rel", "noopener noreferrer");
    token.attrSet("target", "_blank");
  }
  return renderer.renderToken(tokens, i, opts);
};

md.inline.ruler.before("html_inline", "cloud_tag", (s, silent) => {
  if (s.src[s.pos] !== "<") return false;
  const tail = s.src.slice(s.pos, s.posMax);
  const meta = tail.match(metadata);
  const tag = meta || tail.match(singleTag);
  if (!tag) return false;
  let raw = tag[0];
  const name = tag[1]?.toLowerCase();
  if (!meta && !name.startsWith("/") && !raw.endsWith("/>")) {
    const close = "</" + name + ">";
    const end = tail.toLowerCase().indexOf(close, raw.length);
    if (end >= 0) raw = tail.slice(0, end + close.length);
  }
  if (!silent && !meta) {
    const attrs = name === "img" && raw === tag[0] && typoraImage(raw);
    if (attrs) s.push("typora_image", "img", 0).meta = attrs;
    else s.push("text", "", 0).content = raw;
  }
  s.pos += raw.length;
  return true;
});

function escapedAt(src, pos) {
  let n = 0;
  while (pos > 0 && src[--pos] === "\\") n++;
  return n % 2 === 1;
}

md.inline.ruler.before("escape", "cloud_inline_math", (s, silent) => {
  const p = s.pos,
    src = s.src;
  if (src[p] !== "$" || src[p + 1] === "$" || src[p - 1] === "$" || /\s/.test(src[p + 1])) return false;
  for (let end = p + 1; end < s.posMax; end++) {
    if (src[end] === "\n" && src[end + 1] === "\n") break;
    if (src[end] !== "$" || escapedAt(src, end)) continue;
    if (end === p + 1 || /\s/.test(src[end - 1]) || /[\d$]/.test(src[end + 1] || "")) return false;
    if (!silent) s.push("cloud_math", "span", 0).content = src.slice(p + 1, end);
    s.pos = end + 1;
    return true;
  }
  return false;
});

md.inline.ruler.before("strikethrough", "cloud_script", (s, silent) => {
  const p = s.pos,
    char = s.src[p];
  if (!["~", "^"].includes(char) || s.src[p - 1] === char || s.src[p + 1] === char) return false;
  const end = s.src.indexOf(char, p + 1);
  if (end <= p + 1 || end >= s.posMax || escapedAt(s.src, end) || s.src[end + 1] === char) return false;
  const value = s.src.slice(p + 1, end);
  if (/[\s\x60$]/.test(value)) return false;
  if (!silent) {
    const tag = char === "^" ? "sup" : "sub";
    s.push(tag + "_open", tag, 1);
    s.push("text", "", 0).content = value;
    s.push(tag + "_close", tag, -1);
  }
  s.pos = end + 1;
  return true;
});

const blockOptions = { alt: ["paragraph", "reference", "blockquote", "list"] };
const line = (s, n) => s.src.slice(s.bMarks[n] + s.tShift[n], s.eMarks[n]);
md.block.ruler.before(
  "paragraph",
  "cloud_metadata",
  (s, start, end, silent) => {
    const value = line(s, start).trim();
    if (!/^<!--\s*cloud:(?:note|example|point|section|topics|aliases|merged)\b/i.test(value)) return false;
    let last = start;
    while (last < end && !line(s, last).includes("-->")) last++;
    if (last === end || !/-->\s*$/.test(line(s, last)) || /-->.+\S/.test(line(s, last))) return false;
    if (!silent) s.line = last + 1;
    return true;
  },
  blockOptions,
);

md.block.ruler.before(
  "paragraph",
  "cloud_display_math",
  (s, start, end, silent) => {
    const first = line(s, start).trim();
    if (!first.startsWith("$$") || s.sCount[start] - s.blkIndent >= 4) return false;
    let last = start,
      tex;
    if (first.length > 3 && first.endsWith("$$")) tex = first.slice(2, -2);
    else {
      for (last++; last < end; last++) {
        if (s.sCount[last] < s.blkIndent && line(s, last).trim()) return false;
        if (line(s, last).trimEnd().endsWith("$$")) break;
      }
      if (last === end) return false;
      tex = [
        first.slice(2),
        s.getLines(start + 1, last, s.blkIndent, false),
        line(s, last).trimEnd().slice(0, -2),
      ].join("\n");
    }
    if (!silent) {
      const t = s.push("cloud_display_math", "div", 0);
      t.map = [start, last + 1];
      t.content = tex.trim();
      s.line = last + 1;
    }
    return true;
  },
  blockOptions,
);

function mathMarkup(tokens, i, opts, env, renderer) {
  const t = tokens[i],
    block = t.block;
  const tag = block ? "div" : "span";
  t.attrSet("class", block ? "katex-wrap md-math-block" : "katex-wrap");
  t.attrSet("data-tex", t.content);
  const html = katex.renderToString(t.content, {
    displayMode: block,
    throwOnError: false,
    trust: false,
    maxExpand: 1000,
    maxSize: 20,
    strict: "ignore",
    macros: env.macros,
  });
  return "<" + tag + renderer.renderAttrs(t) + ">" + html + "</" + tag + ">";
}
md.renderer.rules.cloud_math = md.renderer.rules.cloud_display_math = mathMarkup;
md.renderer.rules.table_open = () => '<div class="md-table-wrap"><table>\n';
md.renderer.rules.table_close = () => "</table></div>\n";
for (const type of ["fence", "code_block"]) {
  md.renderer.rules[type] = (tokens, i, opts, env, renderer) => {
    const t = tokens[i],
      language = (t.info || "").trim().split(/\s+/)[0];
    return (
      "<pre" +
      renderer.renderAttrs(t) +
      "><code" +
      (language ? ' class="language-' + escape(language) + '"' : "") +
      ">" +
      escape(t.content) +
      "</code></pre>\n"
    );
  };
}

export function renderMarkdown(text, { assets = {}, lineStart = 0, macros = {} } = {}) {
  const env = { assets, macros };
  const tokens = md.parse(String(text ?? ""), env);
  for (const t of tokens) {
    if (!t.map || t.hidden || t.type === "inline") continue;
    t.attrSet("data-line-start", String(lineStart + t.map[0]));
    t.attrSet("data-line-end", String(lineStart + t.map[1]));
  }
  return md.renderer.render(tokens, md.options, env);
}

export function markdownView(text, options = {}, doc = document) {
  const el = doc.createElement("div");
  el.className = "md";
  // The parser escapes text and attributes. Only its generated markup reaches this sink.
  el.append(doc.createRange().createContextualFragment(renderMarkdown(text, options)));
  return el;
}

const semantic = "p,h1,h2,h3,h4,h5,h6,li,tr,pre,blockquote,.md-math-block";
export function attachComments(container, comments, onOpenFinding) {
  for (const old of container.querySelectorAll(".md-gutter")) old.remove();
  const doc = container.ownerDocument;
  const blocks = [...container.querySelectorAll(semantic)].filter((el) => el.hasAttribute("data-line-start"));
  const gutters = new Map();
  for (const c of comments) {
    const block = blocks
      .filter((el) => {
        const part = el.closest("[data-doc-id]")?.dataset;
        if (part && (part.docId !== c.doc_id || c.raw_start < +part.rawStart || c.raw_end > +part.rawEnd))
          return false;
        return +el.dataset.lineStart <= c.line_start && +el.dataset.lineEnd >= c.line_end;
      })
      .sort(
        (a, b) =>
          +a.dataset.lineEnd - a.dataset.lineStart - (+b.dataset.lineEnd - b.dataset.lineStart) ||
          (a.contains(b) ? 1 : b.contains(a) ? -1 : 0),
      )[0];
    let gutter = gutters.get(block);
    if (!gutter) {
      gutter = doc.createElement("aside");
      gutter.className = "md-gutter";
      if (!block) {
        gutter.append("待定位评论 ");
        container.prepend(gutter);
      } else if (block.matches("tr")) {
        gutter.append("表格 · 第 " + (block.rowIndex + 1) + " 行 ");
        block.closest(".md-table-wrap").after(gutter);
      } else if (block.matches("li")) {
        gutter.append("列表 · 第 " + ([...block.parentElement.children].indexOf(block) + 1) + " 项 ");
        block.parentElement.after(gutter);
      } else {
        let row = block.parentElement;
        if (!row.classList.contains("md-block-row")) {
          row = doc.createElement("div");
          row.className = "md-block-row";
          block.replaceWith(row);
          row.append(block);
        }
        row.append(gutter);
      }
      gutters.set(block, gutter);
    }
    const pill = doc.createElement("button"),
      card = doc.createElement("div"),
      open = doc.createElement("button");
    pill.type = open.type = "button";
    pill.className = "comment-pill" + (c.kind === "error" ? " error" : "");
    pill.textContent = c.kind === "error" ? "◦ 待核" : "◦ 提示";
    pill.setAttribute("aria-expanded", "false");
    card.className = "comment-card";
    card.hidden = true;
    open.textContent = "查看依据";
    open.className = "linkbtn";
    open.onclick = () => onOpenFinding(c.finding_id);
    pill.onclick = () => {
      card.hidden = !card.hidden;
      pill.setAttribute("aria-expanded", String(!card.hidden));
    };
    card.append(c.summary, " ", open);
    gutter.append(pill, card);
  }
}

export function highlightTerms(container, query) {
  const doc = container.ownerDocument,
    win = doc.defaultView;
  const registry = win?.CSS?.highlights;
  const custom = registry && typeof win.Highlight === "function";
  const highlight = custom && (registry.get("cloud-search") || new win.Highlight());
  if (custom) {
    for (const range of highlight) {
      const node = range.startContainer;
      if (!node.isConnected || container.contains(node)) highlight.delete(range);
    }
    registry.set("cloud-search", highlight);
  }
  for (const m of container.querySelectorAll("mark.search-hit")) {
    const parent = m.parentNode;
    m.replaceWith(doc.createTextNode(m.textContent));
    parent.normalize();
  }
  const terms = [
    ...new Set(
      String(query || "")
        .trim()
        .split(/\s+/)
        .filter(Boolean),
    ),
  ].sort((a, b) => b.length - a.length);
  let first = null;
  for (const el of container.querySelectorAll(".katex-wrap")) {
    const hit = terms.some((term) => el.dataset.tex.toLowerCase().includes(term.toLowerCase()));
    el.classList.toggle("math-hit", hit);
  }
  if (!terms.length) return null;
  const pattern = new RegExp(terms.map((t) => t.replace(/[.*+?^\x24{}()|[\]\\]/g, "\\$&")).join("|"), "giu");
  const proseOnly = container.matches(".md") || container.querySelector(".md");
  const filter = win.NodeFilter;
  const walker = doc.createTreeWalker(container, filter.SHOW_ELEMENT | filter.SHOW_TEXT, {
    acceptNode(node) {
      if (node.nodeType === 1) {
        return node.matches(".katex,.katex-wrap,.md-gutter,button")
          ? filter.FILTER_REJECT
          : filter.FILTER_SKIP;
      }
      return !proseOnly || node.parentElement.closest(".md") ? filter.FILTER_ACCEPT : filter.FILTER_SKIP;
    },
  });
  const nodes = [];
  while (walker.nextNode()) nodes.push(walker.currentNode);
  for (const node of nodes) {
    const matches = [...node.data.matchAll(pattern)];
    if (!matches.length) continue;
    first ||= node.parentElement;
    const fragment = doc.createDocumentFragment();
    let pos = 0;
    for (const m of matches) {
      const end = m.index + m[0].length;
      if (custom) {
        const range = doc.createRange();
        range.setStart(node, m.index);
        range.setEnd(node, end);
        highlight.add(range);
      } else {
        const mark = doc.createElement("mark");
        mark.className = "search-hit";
        mark.textContent = m[0];
        fragment.append(node.data.slice(pos, m.index), mark);
      }
      pos = end;
    }
    if (!custom) {
      fragment.append(node.data.slice(pos));
      node.replaceWith(fragment);
    }
  }
  return first || container.querySelector(".math-hit");
}
