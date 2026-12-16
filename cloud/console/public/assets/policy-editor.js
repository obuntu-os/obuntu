// A form for the policy sections, built from the server's schema (the same fields the device accepts).
import { h, field, table } from "./dom.js";
const TRI = [["", "Leave as is"], ["true", "On"], ["false", "Off"]];

export function buildEditor(sections, initial = {}) {
  const parts = [];
  const root = h("div", {});
  for (const sec of sections) {
    const cur = initial[sec.id];
    const incl = h("input", { type: "checkbox", checked: cur !== undefined, "aria-label": `Include ${sec.label}` });
    const inputs = sec.perm && sec.catalog ? [permBox(sec.catalog, cur)] : sec.raw ? [rawBox(sec.id, cur)] : sec.fields.map((f) => mk(f, cur?.[f.key]));
    const body = h("div", {}, h("p", { class: "hint" }, sec.hint), inputs.map((i) => i.el));
    const box = h("details", { class: "card", open: cur !== undefined }, h("summary", {}, h("label", {}, incl, " ", h("strong", {}, sec.label))), body);
    root.append(box);
    parts.push({ sec, incl, inputs });
  }
  return { el: root, settings() {
    const out = {};
    for (const { sec, incl, inputs } of parts) {
      if (!incl.checked) continue;
      if (sec.raw || (sec.perm && sec.catalog)) { out[sec.id] = inputs[0].get(); continue; }
      const o = {};
      sec.fields.forEach((f, i) => { const v = inputs[i].get(); if (v !== undefined) o[f.key] = v; });
      out[sec.id] = o;
    }
    return out;
  } };
}

function rawBox(id, cur) {
  const t = h("textarea", { "aria-label": "Permissions as JSON", spellcheck: "false" });
  t.value = cur ? JSON.stringify(cur, null, 2) : "{}";
  return { el: field("Settings (JSON)", t, "Entered as a JSON table. The computer checks every value and ignores what it does not know."), get() {
    try { const v = JSON.parse(t.value || "{}"); if (!v || typeof v !== "object" || Array.isArray(v)) throw 0; return v; } catch { throw new Error(`${id}: this is not valid JSON`); }
  } };
}

function mk(f, cur) {
  const label = f.label;
  if (f.type === "bool") {
    const s = h("select", { "aria-label": label }, TRI.map(([v, t]) => h("option", { value: v, selected: String(cur ?? "") === v }, t)));
    return { el: field(label, s), get: () => (s.value === "" ? undefined : s.value === "true") };
  }
  if (f.type === "enum") {
    const s = h("select", { "aria-label": label }, [h("option", { value: "" }, "Leave as is"), ...f.options.map((o) => h("option", { value: o, selected: cur === o }, o))]);
    return { el: field(label, s), get: () => (s.value === "" ? undefined : s.value) };
  }
  if (f.type === "int") {
    const i = h("input", { type: "number", min: f.min, max: f.max, value: cur ?? "", "aria-label": label });
    return { el: field(label, i, f.min !== undefined ? `${f.min} to ${f.max}` : f.hint), get: () => (i.value === "" ? undefined : Number(i.value)) };
  }
  if (f.type === "list[str]") {
    const t = h("textarea", { "aria-label": label }); t.value = (cur || []).join("\n");
    return { el: field(label, t, f.hint), get: () => { const l = t.value.split("\n").map((x) => x.trim()).filter(Boolean); return l.length ? l : undefined; } };
  }
  if (f.type === "json" || f.type === "pem") {
    const t = h("textarea", { "aria-label": label, spellcheck: "false" }); t.value = cur === undefined ? "" : f.type === "pem" ? cur : JSON.stringify(cur, null, 2);
    return { el: field(label, t, f.hint), get: () => {
      if (!t.value.trim()) return undefined;
      if (f.type === "pem") return t.value;
      try { return JSON.parse(t.value); } catch { throw new Error(`${label}: this is not valid JSON`); }
    } };
  }
  const i = h("input", { type: "text", value: cur ?? "", "aria-label": label });
  return { el: field(label, i, f.hint), get: () => (i.value === "" ? undefined : i.value) };
}

// [permissions]: who is Administrator / Helpdesk / User, and what each role may do. Only values that differ
// from the built-in defaults are written, so the signed policy stays small and a later default change still applies.
function permBox(P, cur = {}) {
  const cr = cur.roles || {}, groups = cur.groups || {}, members = cur.members || {};
  const lines = (a) => (Array.isArray(a) ? a : []).join("\n");
  const grp = {}, mem = {}, sudo = {}, cap = {}, act = {};
  const area = (label, v, hint) => { const t = h("textarea", { "aria-label": label, rows: 3, spellcheck: "false" }); t.value = v; return [t, field(label, t, hint)]; };
  const roleCards = P.roles.map((r) => {
    grp[r] = h("input", { type: "text", "aria-label": `${P.roleLabel[r]} group`, placeholder: P.defaultGroups[r], value: groups[r] || "" });
    const els = [field(`${P.roleLabel[r]} group`, grp[r], "A domain group (Obuntu Directory / AD) or a local group name")];
    if (r !== "user") { const [t, f] = area(`${P.roleLabel[r]}: named users`, lines(members[r]), "one user name per line (Cloud-managed computers)"); mem[r] = t; els.push(f); }
    sudo[r] = h("select", { "aria-label": `${P.roleLabel[r]} sudo`, disabled: r === "user" },
      P.sudoLevels.map((l) => h("option", { value: l, selected: (cr[r]?.sudo ?? P.defaultSudo[r]) === l }, l === "full" ? "Full sudo" : l === "approved" ? "Approved commands only" : "No sudo")));
    return h("div", { class: "card flat" }, h("h3", {}, P.roleLabel[r]), els, field("Administrative rights", sudo[r]));
  });
  const rows = P.caps.map((c) => ({ c }));
  for (const c of P.caps) for (const r of P.roles) cap[`${c.key}:${r}`] = h("input", { type: "checkbox", checked: cr[r]?.[c.key] ?? c.default[r], "aria-label": `${P.roleLabel[r]}: ${c.label}` });
  const matrix = table([{ head: "May…", cell: (x) => x.c.label },
    ...P.roles.map((r) => ({ head: P.roleLabel[r], cell: (x) => cap[`${x.c.key}:${r}`] }))], rows, { label: "What each role may do" });
  const cur_act = Array.isArray(cur.helpdesk_actions) ? cur.helpdesk_actions : null;
  const actions = P.helpdeskActions.map((a) => { act[a.key] = h("input", { type: "checkbox", checked: cur_act ? cur_act.includes(a.key) : a.default, "aria-label": a.label }); return h("label", { class: "row" }, act[a.key], a.label); });
  const [sshT, sshF] = area("Groups that may sign in over SSH", lines(cur.ssh_login_groups), "one per line; empty leaves SSH as it is");
  const [rdpT, rdpF] = area("Groups that may use remote desktop", lines(cur.rdp_login_groups), "one per line; empty leaves remote desktop as it is");
  const keep = h("select", { "aria-label": "Keep local administrators able to sign in over SSH" }, [["", "Leave as is"], ["true", "Yes"], ["false", "No"]].map(([v, t]) => h("option", { value: v, selected: String(cur.ssh_keep_local_admins ?? "") === v }, t)));
  const el = h("div", {}, h("div", { class: "g2" }, roleCards),
    h("div", { class: "card flat" }, h("h3", {}, "What each role may do"), matrix),
    h("div", { class: "card flat" }, h("h3", {}, "Approved help-desk actions"), actions),
    h("div", { class: "g2" }, sshF, rdpF), field("SSH and local administrators", keep));
  return { el, get() {
    const out = {}, lst = (t) => t.value.split("\n").map((x) => x.trim()).filter(Boolean);
    const g = Object.fromEntries(P.roles.filter((r) => grp[r].value.trim()).map((r) => [r, grp[r].value.trim()]));
    if (Object.keys(g).length) out.groups = g;
    const m = Object.fromEntries(Object.entries(mem).map(([r, t]) => [r, lst(t)]).filter(([, l]) => l.length));
    if (Object.keys(m).length) out.members = m;
    const roles = {};
    for (const r of P.roles) {
      const o = {};
      for (const c of P.caps) if (cap[`${c.key}:${r}`].checked !== c.default[r]) o[c.key] = cap[`${c.key}:${r}`].checked;
      if (r !== "user" && sudo[r].value !== P.defaultSudo[r]) o.sudo = sudo[r].value;
      if (Object.keys(o).length) roles[r] = o;
    }
    if (Object.keys(roles).length) out.roles = roles;
    const on = P.helpdeskActions.filter((a) => act[a.key].checked).map((a) => a.key);
    if (P.helpdeskActions.some((a) => act[a.key].checked !== a.default)) out.helpdesk_actions = on;
    if (lst(sshT).length) out.ssh_login_groups = lst(sshT);
    if (lst(rdpT).length) out.rdp_login_groups = lst(rdpT);
    if (keep.value) out.ssh_keep_local_admins = keep.value === "true";
    return out;
  } };
}
