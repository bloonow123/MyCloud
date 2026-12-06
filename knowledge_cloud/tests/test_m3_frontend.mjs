import test from "node:test";
import assert from "node:assert/strict";
import { renderMarkdown, resolveAsset } from "../web/markdown.js";
import { layoutGraph, nextLOD, paletteFor, topicColor } from "../web/map.js";
import { searchRequests, submitReview } from "../web/api.js";

const path = "foo.assets/a.png";
const url = "/api/asset?sig=abc123.A_B-2";
const assets = { [path]: { status: "ok", url } };
const ticks = String.fromCharCode(96);
const fence = ticks.repeat(3);
const count = (text, fragment) => text.split(fragment).length - 1;

test("迁入采用保存回读的图片路径，三字段回读不符时保留审阅稿", async () => {
  const item = { id: "one", title: "旧", target_rel_path: "旧.md", topics: [], status: "pending" };
  const fields = { item_id: item.id, version: "v", title: "审阅", target_rel_path: "新/图.md",
    topics: ["图形"], draft: "![](旧.assets/a.png)" };
  const canonical = "![](%E5%9B%BE.assets/a.png)";
  let saved = item;
  const sent = [];
  const write = async (op, value) => {
    sent.push(value);
    saved = { ...item, ...value, draft: canonical, status: value.decision === "applied" ? "applied" : item.status };
  };
  const read = async () => ({ version: "v", items: [saved] });
  await submitReview(item, fields, "applied", write, read);
  assert.deepEqual(sent.map((v) => [v.decision, v.draft]), [["save_draft", fields.draft], ["applied", canonical]]);
  for (const key of ["title", "topics", "target_rel_path"]) {
    sent.length = 0;
    await assert.rejects(submitReview(item, fields, "applied", write,
      async () => ({ version: "v", items: [{ ...saved, [key]: item[key] }] })), /回读/);
    assert.deepEqual(sent.map((v) => v.decision), ["save_draft"]);
  }
});

test("用户 HTML 和事件属性只能作为可见文字", () => {
  for (const raw of [
    "<script>alert(1)</script>",
    '<img src="x" onerror="alert(1)">',
    '<img src="a.png" style="zoom:50%;background:url(javascript:alert(1))">',
    '<img src="a.png" src="b.png">',
    '<img src="a.png" SRC="b.png">',
    '<img src="a.png" srcset="a.png 2x">',
    '<img src="a.png" width="90">',
    '<iframe src="a.png"></iframe>',
    '<unknown><img src="foo.assets/a.png"></unknown>',
  ]) {
    const html = renderMarkdown(raw, { assets });
    assert.doesNotMatch(html, /<(?:script|img|iframe)\b|<[^>]+\son\w+=/i);
    assert.match(html, /&lt;/);
    assert.doesNotMatch(html, /md-img-missing/);
  }
});
test("链接拒绝活动协议，外部网址只生成文本链接", () => {
  const html = renderMarkdown(
    "[x](javascript:alert(1)) [x](data:text/html,a) ![远图](https://example.com/a.png) [外部](https://example.com/)",
  );
  assert.doesNotMatch(html, /(?:href|src)="(?:javascript|data):|<img\b/i);
  assert.equal(count(html, 'rel="noopener noreferrer"'), 2);
  assert.equal(count(html, 'target="_blank"'), 2);
});
test("Typora 块图、行内图片和 Markdown 图片只使用清单签名", () => {
  const html = renderMarkdown(
    '<img src="' +
      path +
      '" style="zoom:50%;" />\n\n插图<img alt="&lt;标题&gt;" src="' +
      path +
      '" title="提示">与 ![](' +
      path +
      ")",
    { assets },
  );
  assert.equal(count(html, 'src="' + url + '"'), 3);
  assert.match(html, /style="zoom:50%"/);
  assert.match(html, /alt="&lt;标题&gt;" title="提示"/);
  assert.doesNotMatch(html, /src="foo\.assets/);
  const local = { "图.assets/示意图.png": { status: "ok", url } };
  assert.match(
    renderMarkdown("![示意](图.assets/示意图.png)", { assets: local }),
    /<img [^>]*src="\/api\/asset/,
  );
  const spaced = "并行架构样例.assets/NVIDIA GA100 GPU架构.png";
  const markup = renderMarkdown("![](" + spaced + ") 与 " + ticks + "![](" + spaced + ")" + ticks,
    { assets: { [spaced]: { status: "ok", url } } });
  assert.equal(count(markup, 'src="' + url + '"'), 1);
  assert.ok(markup.includes("<code>![](" + spaced + ")</code>"));
});
test("未收录、缺失、无效签名和越界缩放", () => {
  for (const map of [
    {},
    { [path]: { status: "missing", url } },
    { [path]: { status: "ok", url: "https://example.com/a.png" } },
  ]) {
    const html = renderMarkdown("![](" + path + ") <img src='" + path + "'>", { assets: map });
    assert.equal(count(html, "资源未收录"), 2);
    assert.match(html, /md-img-missing/);
    assert.doesNotMatch(html, /<img\b|\ssrc="/);
  }
  assert.equal(resolveAsset("__proto__", assets), null);
  for (const zoom of ["9", "201", "50%; color:red; zoom:10"]) {
    assert.match(
      renderMarkdown('<img src="' + path + '" style="zoom:' + zoom + '%;">', { assets }),
      /&lt;img/,
    );
  }
});
test("块级分式和矩阵、中文行内公式和 Pandoc 边界", () => {
  const source = [
    "$$",
    "\\frac{a}{b}+\\begin{pmatrix}1&2\\\\3&4\\end{pmatrix}",
    "$$",
    "",
    "独占行之前",
    "",
    "$$x^2$$",
    "",
    "公式$x+1$结果与$[-1\\le X\\le 1]$",
  ].join("\n");
  const html = renderMarkdown(source);
  assert.equal(count(html, 'class="katex"'), 4);
  assert.equal(count(html, 'class="katex-display"'), 2);
  assert.match(html, /data-tex="x\+1"/);
  assert.match(html, /data-tex="\[-1\\le X\\le 1\]"/);
  assert.doesNotMatch(html, /katex-error/);
});
test("代码、转义、货币和删除线保有原语义", () => {
  const literal = renderMarkdown(
    [
      fence + "md",
      "$$",
      "<!-- cloud:topics 原文 -->",
      "~sub~ ^sup^",
      fence,
      "",
      ticks + "$x$" + ticks,
      "",
      "\\$10，价格 $100 和 $200",
    ].join("\n"),
  );
  assert.doesNotMatch(literal, /katex|<sub>|<sup>/);
  assert.match(literal, /cloud:topics 原文/);
  assert.match(literal, /<code>\$x\$<\/code>/);
  assert.match(literal, /\$100 和 \$200/);
  const html = renderMarkdown("水 H~2~O、x^2^ 和 ~~del~~");
  assert.match(html, /<sub>2<\/sub>/);
  assert.match(html, /<sup>2<\/sup>/);
  assert.match(html, /<s>del<\/s>/);
});
test("KaTeX 文档内宏可复用，跨文档隔离", () => {
  const html = renderMarkdown("$\\gdef\\cloudvar{7}$ 与 $\\cloudvar$");
  assert.match(html, /class="mord">7</);
  assert.doesNotMatch(renderMarkdown("$\\cloudvar$"), /class="mord">7</);
});
test("元数据隐藏，段落、表格行、引用、列表和代码采用 LF 半开区间", () => {
  const source = [
    "<!-- cloud:note id -->",
    "<!-- cloud:topics",
    "数学 -->",
    "# 标题",
    "正文 <!-- cloud:aliases x -->",
    "",
    "|头|",
    "|---|",
    "|值|",
    "",
    "> 引用",
    "",
    "- 条目",
    "",
    fence,
    "code",
    fence,
  ].join("\n");
  const html = renderMarkdown(source, { lineStart: 20 });
  assert.doesNotMatch(html, /cloud:(?:topics|aliases|note)/);
  for (const [tag, start, end] of [
    ["h1", 23, 24],
    ["p", 24, 25],
    ["tr", 26, 27],
    ["tr", 28, 29],
    ["blockquote", 30, 31],
    ["pre", 34, 37],
  ]) {
    assert.ok(
      html.includes("<" + tag + ' data-line-start="' + start + '" data-line-end="' + end + '">'),
      html,
    );
  }
  assert.match(html, /<li data-line-start="32" data-line-end="\d+"/);
});
test("向日葵布局在 150 个点及多学科间稳定且簇不重叠", () => {
  const nodes = Array.from({ length: 150 }, (_, i) => ({
    id: "n" + i,
    title: "点" + i,
    gray: i % 7 === 0,
    topics: i % 17 === 0 ? [] : ["学科" + (i % 9) + "/分类" + (i % 5)],
    refs: [],
  }));
  const edges = nodes.slice(1).map((n, i) => ({ a: n.id, b: nodes[i].id }));
  const layout = layoutGraph(nodes, edges, 1.6);
  const again = layoutGraph([...nodes].reverse(), edges, 1.6);
  assert.deepEqual(layout.full, again.full);
  assert.equal(layout.full.size, 150);
  assert.equal(new Set([...layout.full.values()].map((p) => p.join(","))).size, 150);
  const centers = [...layout.centers];
  for (const [i, [name, p]] of centers.entries()) {
    for (const [other, q] of centers.slice(i + 1)) {
      assert.ok(Math.hypot(p[0] - q[0], p[1] - q[1]) >= layout.radius.get(name) + layout.radius.get(other));
    }
  }
  assert.deepEqual(paletteFor(nodes), paletteFor([...nodes].reverse()));
  assert.notEqual(topicColor("学科1", paletteFor(nodes)), topicColor("学科2", paletteFor(nodes)));
});
test("LOD 仅在对应的迟滞阈值切换", () => {
  let detail = false;
  assert.deepEqual(
    [0.75, 0.84, 0.85, 0.84, 0.73, 0.72, 0.73, 0.84, 0.86].map((z) => (detail = nextLOD(detail, z))),
    [false, false, true, true, true, false, false, false, true],
  );
});
test("已经取消的搜索即使迟到也无法发布结果", async () => {
  const waiting = [];
  const searches = searchRequests(
    (route, p, signal) => new Promise((resolve) => waiting.push({ signal, resolve })),
  );
  const first = searches.run(searches.invalidate(), { query: "a" });
  const second = searches.run(searches.invalidate(), { query: "abc" });
  assert.equal(waiting[0].signal.aborted, true);
  waiting[1].resolve({ node_ids: ["current"] });
  assert.deepEqual(await second, { node_ids: ["current"] });
  waiting[0].resolve({ node_ids: ["old"] });
  assert.equal(await first, undefined);
});
