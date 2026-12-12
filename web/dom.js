import { color } from "./map.js";

export const $ = (selector) => document.querySelector(selector);
export function h(name, props = {}, ...children) {
  const el = document.createElement(name);
  for (const [key, value] of Object.entries(props)) {
    if (value == null) continue;
    if (key === "className") el.className = value;
    else if (key === "onClick") el.addEventListener("click", value);
    else if (["checked", "disabled", "hidden", "required", "open", "value"].includes(key)) el[key] = value;
    else el.setAttribute(key, String(value));
  }
  for (const child of children.flat(Infinity)) if (child != null && child !== false) el.append(child);
  return el;
}
export function btn(label, run, cls = "") {
  const button = h("button", { type: "button", className: cls }, label);
  button.addEventListener("click", async () => {
    if (button.getAttribute("aria-busy") === "true") return;
    button.setAttribute("aria-busy", "true");
    try {
      await run();
    } catch (e) {
      msg(e.message, true);
    } finally {
      button.removeAttribute("aria-busy");
    }
  });
  return button;
}
export const row = (...children) => h("div", { className: "row" }, ...children);
export const box = (...children) => h("div", { className: "box" }, ...children);
export const stack = (...children) => h("div", { className: "stack" }, ...children);
export const tag = (text, cls = "") => h("span", { className: "tag " + cls }, text);
export const sep = () => h("span", { className: "sep", "aria-hidden": "true" }, "·");
export const field = (label, input) => h("label", { className: "field" }, h("span", {}, label), input);
export function dot(topic, gray = false) {
  const el = h("span", { className: gray ? "dot gray" : "dot", "aria-hidden": true });
  if (!gray) el.style.setProperty("--c", color(topic));
  return el;
}
export function msg(text, error = false) {
  const el = $("#notice");
  el.textContent = text;
  el.classList.toggle("error", error);
}
export function select(options, value, label) {
  const el = h("select", { "aria-label": label });
  for (const [key, title] of options) el.append(h("option", { value: key }, title));
  if (value != null) el.value = value;
  return el;
}
export function modal(title, fields, save, submitLabel = "保存") {
  const dialog = $("#dialog"),
    form = $("#form"),
    body = $("#fields"),
    submit = $("#submit");
  $("#dialogTitle").textContent = title;
  submit.textContent = submitLabel;
  submit.disabled = false;
  submit.hidden = !save;
  const controls = new Map();
  body.replaceChildren();
  for (const f of fields) {
    if (f.nodeType) {
      body.append(f);
      continue;
    }
    let el;
    if (f.options) {
      el = select(f.options, f.multiple ? null : f.value, f.label);
      if (f.multiple) {
        el.multiple = true;
        for (const option of el.options) option.selected = f.value.includes(option.value);
      }
    } else if (f.type === "textarea") el = h("textarea", { rows: f.rows || 4, value: f.value || "" });
    else el = h("input", { type: f.type || "text", value: f.value ?? "", checked: !!f.checked });
    el.name = f.name;
    el.required = !!f.required;
    controls.set(f.name, el);
    body.append(field(f.label, el));
  }
  const error = h("p", { className: "warning", role: "alert" });
  body.append(error);
  $("#close").onclick = $("#cancel").onclick = () => dialog.close();
  form.onsubmit = async (event) => {
    event.preventDefault();
    if (submit.disabled || !save) return;
    submit.disabled = true;
    const values = Object.fromEntries(
      [...controls].map(([key, el]) => {
        if (el.multiple) return [key, [...el.selectedOptions].map((o) => o.value)];
        return [key, el.type === "checkbox" ? el.checked : el.value];
      }),
    );
    try {
      await save(values);
      dialog.close();
    } catch (e) {
      error.textContent = e.message;
    } finally {
      submit.disabled = false;
    }
  };
  if (!dialog.open) dialog.showModal();
}
