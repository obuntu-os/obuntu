import { h, field, table, pill, when, toast, banner, clear } from "../dom.js";
import { api } from "../api.js";
export const title = "Diagnostics";
export async function view(app) {
  const rep = app.can("compliance.read") ? await app.data.compliance() : null;
  const failing = new Map();
  for (const d of rep?.devices || []) if (d.status === "active") for (const c of d.failed_checks) failing.set(c, [...(failing.get(c) || []), d]);
  const events = app.can("audit.read") ? await app.data.audit() : [];
  const q = h("input", { type: "search", placeholder: "Filter the activity log", "aria-label": "Filter the activity log" });
  const log = h("div", {});
  const draw = () => { const n = q.value.toLowerCase(); clear(log, table([{ head: "When", cell: (e) => when(e.at), sort: (e) => e.at }, { head: "Who", cell: (e) => e.actor }, { head: "Action", cell: (e) => h("code", {}, e.action) }, { head: "Detail", cell: (e) => e.detail }],
    events.filter((e) => !n || `${e.actor} ${e.action} ${e.detail}`.toLowerCase().includes(n)), { label: "Activity log", empty: "No activity matches.", limit: 200 })); };
  q.addEventListener("input", draw); draw();
  let health = "checking";
  try { await api("GET", "/healthz"); health = "ok"; } catch { health = "unreachable"; }
  return h("div", {}, h("div", { class: "card" }, h("h2", {}, "Service"), h("dl", { class: "kv" }, h("dt", {}, "Health"), h("dd", {}, pill(health, health === "ok" ? "ok" : "bad")),
    h("dt", {}, "Signed in as"), h("dd", {}, `${app.session.actor.email || app.session.actor.id} (${app.tenant.role})`), h("dt", {}, "Sign-in"), h("dd", {}, app.session.via),
    h("dt", {}, "Session ends"), h("dd", {}, new Date(app.session.expires_at).toLocaleString()))),
    rep ? h("div", { class: "card" }, h("h2", {}, "Checks failing across the fleet"),
      table([{ head: "Check", cell: ([id]) => h("code", {}, id), sort: ([id]) => id }, { head: "Computers", cell: ([, ds]) => ds.length, num: true, sort: ([, ds]) => ds.length },
        { head: "Which", cell: ([, ds]) => ds.slice(0, 6).map((d) => d.hostname).join(", ") + (ds.length > 6 ? ` and ${ds.length - 6} more` : "") }], [...failing.entries()], { label: "Failing checks", empty: "No failing checks." })) : null,
    app.can("audit.read") ? h("div", { class: "card" }, h("h2", {}, "Activity log"), h("p", { class: "muted" }, "Every change an administrator makes, and every sign-in."), field("Filter", q), log) : null);
}
