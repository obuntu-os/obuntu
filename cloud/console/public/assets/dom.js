// Tiny DOM helpers. Text is always inserted as text nodes (never HTML strings), and no inline styles or
// handlers are used, so the strict CSP (script-src 'self'; style-src 'self') holds.
export function h(tag, props, ...kids) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(props || {})) {
    if (v === undefined || v === null || v === false) continue;
    if (k === "class") el.className = v;
    else if (k === "text") el.textContent = v;
    else if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
    else if (k === "vars") for (const [n, x] of Object.entries(v)) el.style.setProperty(n, String(x));
    else if (k === "value" || k === "checked" || k === "disabled" || k === "selected") el[k] = v;
    else el.setAttribute(k, v === true ? "" : String(v));
  }
  add(el, kids);
  return el;
}
function add(el, kids) {
  for (const k of kids.flat(Infinity)) {
    if (k === null || k === undefined || k === false) continue;
    el.appendChild(typeof k === "object" ? k : document.createTextNode(String(k)));
  }
}
export const clear = (el, ...kids) => { el.replaceChildren(); add(el, kids); return el; };

export function pill(text, kind) { return h("span", { class: "pill" + (kind ? " " + kind : "") }, text); }
export function bar(pct, bad) { return h("div", { class: "bar" + (bad ? " bad" : ""), role: "img", "aria-label": `${Math.round(pct)} percent` }, h("i", { vars: { "--v": Math.max(0, Math.min(100, pct)) } })); }
export const empty = (t) => h("div", { class: "empty" }, t);
export function banner(text, kind) { return h("div", { class: "banner " + (kind || ""), role: kind === "bad" ? "alert" : "status" }, text); }

export function when(iso) {
  if (!iso) return "never";
  const d = new Date(iso), s = (Date.now() - d.getTime()) / 1000;
  if (s < 90) return "just now";
  if (s < 5400) return `${Math.round(s / 60)} min ago`;
  if (s < 129600) return `${Math.round(s / 3600)} h ago`;
  if (s < 0) return d.toLocaleString();
  return d.toLocaleDateString() + " " + d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

let toastTimer;
export function toast(msg, bad) {
  document.querySelectorAll?.(".toast").forEach((t) => t.remove());
  const t = h("div", { class: "toast" + (bad ? " bad" : ""), role: bad ? "alert" : "status" }, msg);
  document.body.appendChild(t);
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => t.remove?.(), bad ? 9000 : 4500);
}

/** A table from columns [{head, cell(row), num?, key?}] and rows; click-to-sort on columns with `sort`. */
export function table(cols, rows, o = {}) {
  if (!rows.length) return empty(o.empty || "Nothing to show.");
  const state = { by: o.sortBy ?? null, dir: 1 };
  const body = h("tbody");
  const head = h("tr");
  const draw = () => {
    const col = cols.find((c) => c.head === state.by);
    const list = col?.sort ? [...rows].sort((a, b) => (col.sort(a) > col.sort(b) ? 1 : col.sort(a) < col.sort(b) ? -1 : 0) * state.dir) : rows;
    clear(body, list.slice(0, o.limit ?? 500).map((r) => h("tr", {}, cols.map((c) => h("td", { class: c.num ? "num" : "" }, c.cell(r))))));
    clear(head, cols.map((c) => h("th", { scope: "col", "aria-sort": state.by === c.head ? (state.dir > 0 ? "ascending" : "descending") : "none" },
      c.sort ? h("button", { type: "button", onclick: () => { state.dir = state.by === c.head ? -state.dir : 1; state.by = c.head; draw(); } }, c.head) : c.head)));
  };
  draw();
  const wrap = h("div", { class: "tw" }, h("table", { "aria-label": o.label || "" }, h("thead", {}, head), body));
  return rows.length > (o.limit ?? 500) ? h("div", {}, wrap, h("p", { class: "hint" }, `Showing the first ${o.limit ?? 500} of ${rows.length}. Narrow the search.`)) : wrap;
}

export function field(label, input, hint) {
  return h("label", { class: "f" }, h("span", {}, label), input, hint ? h("span", { class: "hint" }, hint) : null);
}

/** Dialog that makes the person type a word (usually the computer's name) before a risky action. */
export function confirmTyped({ title, body, word, action, danger = true }) {
  return new Promise((resolve) => {
    const input = h("input", { type: "text", autocomplete: "off", spellcheck: "false", "aria-label": `Type ${word} to confirm` });
    const go = h("button", { type: "button", class: "primary" + (danger ? " danger solid" : ""), disabled: true }, action);
    const dlg = h("dialog", { "aria-labelledby": "dlg-t" },
      h("h2", { id: "dlg-t" }, title), h("div", {}, body),
      word ? h("p", {}, "Type ", h("code", {}, word), " to confirm:") : null, word ? input : null,
      h("div", { class: "row end", }, h("button", { type: "button", onclick: () => close(false) }, "Cancel"), go));
    const close = (v) => { dlg.close?.(); dlg.remove?.(); resolve(v); };
    input.addEventListener("input", () => { go.disabled = input.value !== word; });
    if (!word) go.disabled = false;
    go.addEventListener("click", () => close(true));
    dlg.addEventListener("cancel", () => close(false));
    document.body.appendChild(dlg);
    (dlg.showModal ? dlg.showModal() : dlg.setAttribute("open", ""));
    (word ? input : go).focus?.();
  });
}

export function download(name, type, text) {
  const a = h("a", { href: URL.createObjectURL(new Blob([text], { type })), download: name });
  document.body.appendChild(a); a.click(); a.remove();
}
export const plural = (n, one, many) => `${n} ${n === 1 ? one : many || one + "s"}`;
export const groupsOf = (devs) => { const m = new Map(); for (const d of devs) for (const g of d.groups || []) m.set(g, [...(m.get(g) || []), d]); return m; };
