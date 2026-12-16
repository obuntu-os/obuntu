import { h, field, table, pill, toast, confirmTyped, banner, groupsOf, empty } from "../dom.js";
import { api } from "../api.js";
export const title = "Users & groups";
const ROLES = [["owner", "Owner", "Everything, including who the administrators are"], ["admin", "Administrator", "Devices and policy; not administrators"],
  ["helpdesk", "Help desk", "Look at computers, hand out join codes, lock a screen"], ["auditor", "Auditor", "Read-only, including the audit log"]];
const roleName = (r) => (ROLES.find((x) => x[0] === r || (r === "viewer" && x[0] === "auditor")) || [r, r])[1];

export async function view(app) {
  const devs = app.can("devices.read") ? await app.data.devices() : [];
  const admins = app.can("admins.read") ? await app.data.admins().catch(() => []) : [];
  const gs = groupsOf(devs.filter((d) => d.status === "active"));
  const email = h("input", { type: "email", placeholder: "name@example.com", "aria-label": "E-mail" });
  const role = h("select", { "aria-label": "Role" }, ROLES.map(([v, t]) => h("option", { value: v, selected: v === "admin" }, t)));
  const manage = app.can("admins.manage");
  return h("div", {},
    h("div", { class: "card" }, h("h2", {}, "Groups"), h("p", { class: "muted" }, "Groups are lists of computers, used to target policy. People sign in on each computer (or with the directory) as usual; Obuntu Cloud manages computers, not accounts."),
      table([{ head: "Group", cell: ([g]) => h("strong", {}, g), sort: ([g]) => g }, { head: "Computers", cell: ([, ds]) => ds.length, num: true, sort: ([, ds]) => ds.length },
        { head: "Members", cell: ([, ds]) => ds.map((d) => d.hostname).slice(0, 8).join(", ") + (ds.length > 8 ? ` and ${ds.length - 8} more` : "") },
        { head: "", cell: ([g]) => app.can("policy.read") ? h("a", { href: `#/policy/groups` }, "Permissions") : null }], [...gs.entries()], { label: "Groups", empty: "No groups yet. Add computers to a group from Devices & inventory." })),
    app.can("admins.read") ? h("div", { class: "card" }, h("h2", {}, "Administrators and roles"),
      table([{ head: "Administrator", cell: (a) => a.email || a.sub || a.id }, { head: "Role", cell: (a) => manage && a.id ? roleSel(app, a) : pill(roleName(a.role)) },
        { head: "", cell: (a) => manage && a.id ? h("button", { type: "button", class: "danger", onclick: async () => {
          if (!(await confirmTyped({ title: "Remove this administrator?", body: h("p", {}, a.email || a.sub), word: "", action: "Remove" }))) return;
          try { await api("DELETE", `/v1/admins/${a.id}`); app.data.invalidate(); toast("Removed"); app.refresh(); } catch (e) { toast(e.message, true); }
        } }, "Remove") : null }], admins, { label: "Administrators", empty: "No administrators listed." }),
      manage ? h("div", { class: "row" }, field("Invite by e-mail", email, "binds to their first sign-in"), field("Role", role),
        h("button", { type: "button", class: "primary", onclick: async () => {
          try { await api("POST", "/v1/admins", { email: email.value.trim(), role: role.value }); app.data.invalidate(); toast("Invited"); app.refresh(); } catch (e) { toast(e.message, true); }
        } }, "Invite")) : h("p", { class: "hint" }, "Only an owner can change administrators.")) : null,
    h("div", { class: "card" }, h("h2", {}, "What each role can do"), h("dl", { class: "kv" }, ROLES.flatMap(([, t, d]) => [h("dt", {}, t), h("dd", {}, d)]))));
}
function roleSel(app, a) {
  const s = h("select", { "aria-label": `Role of ${a.email || a.id}` }, ROLES.map(([v, t]) => h("option", { value: v, selected: v === a.role || (a.role === "viewer" && v === "auditor") }, t)));
  s.addEventListener("change", async () => {
    try { await api("PATCH", `/v1/admins/${a.id}`, { role: s.value }); app.data.invalidate(); toast("Role changed"); } catch (e) { toast(e.message, true); app.refresh(); }
  });
  return s;
}
