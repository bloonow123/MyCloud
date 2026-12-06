async function request(route, { params, body, signal } = {}) {
  const url = new URL("/api/" + route, location.origin);
  for (const [key, value] of Object.entries(params || {}))
    if (value != null) url.searchParams.set(key, value);
  const headers = { "X-Cloud-Key": document.querySelector('meta[name="cloud-key"]').content };
  if (body) headers["Content-Type"] = "application/json";
  const response = await fetch(url, {
    method: body ? "POST" : "GET",
    headers,
    signal,
    body: body && JSON.stringify(body),
    credentials: "same-origin",
    cache: "no-store",
  });
  const result = await response.json();
  if (!response.ok) throw new Error(result.error || "读取工作区失败");
  return result;
}
export const get = (route, params, signal) => request(route, { params, signal });
export const action = (op, fields = {}) => request("action", { body: { ...fields, op } });

export async function submitReview(item, fields, decision, write = action, read = get) {
  const matches = (saved) =>
    saved?.title === fields.title &&
    saved.target_rel_path === fields.target_rel_path &&
    JSON.stringify(saved.topics) === JSON.stringify(fields.topics);
  const verify = async (status) => {
    const detail = await read("migration");
    const saved = detail.items.find((i) => i.id === item.id);
    if (detail.version !== fields.version || !matches(saved) || saved.status !== status)
      throw new Error("回读的审阅项与本次提交不一致，请核对首次建图页。编辑值仍在本页。");
    return saved;
  };
  let draft = fields.draft;
  if (!matches(item) && decision === "applied") {
    await write("apply_decision", { ...fields, decision: "save_draft" });
    // Retargeting can rewrite portable image links in the reviewed draft.
    draft = (await verify(item.status)).draft;
  }
  await write("apply_decision", { ...fields, draft, decision });
  return verify(decision === "save_draft" ? item.status : decision);
}

// Invalidate at the keystroke, including the debounce window before the next fetch.
export function searchRequests(read = get) {
  let searchSeq = 0,
    controller;
  return {
    invalidate() {
      controller?.abort();
      return ++searchSeq;
    },
    async run(seq, params) {
      if (seq !== searchSeq) return;
      controller = new AbortController();
      try {
        const result = await read("search", params, controller.signal);
        if (seq === searchSeq) return result;
      } catch (e) {
        if (seq === searchSeq && e.name !== "AbortError") throw e;
      }
    },
  };
}
