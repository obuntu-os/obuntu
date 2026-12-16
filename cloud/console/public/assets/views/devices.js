import { h, field, table, pill, when, toast, confirmTyped, banner, clear, bar, plural } from "../dom.js";
import { api } from "../api.js";
export const title = "Devices & inventory";
const ceKind = (s) => (s === "PASS" ? "ok" : s === "FAIL" ? "bad" : s === "WARN" ? "warn" : "");

export async function view(app, arg) {
  if (arg) return detail(app, arg);
  const devs = await app.data.devices();
  const q = h("input", { type: "search", placeholder: "Search by name, group or version", "aria-label": "Search computers" });
  const st = h("select", { "aria-label": "Status" }, [["", "All"], ["active", "Joined"], ["revoked", "Removed"]].map(([v, t]) => h("option", { value: v }, t)));
  const ring = h("select", { "aria-label": "Ring" }, [h("option", { value: "" }, "Every ring"), ...[...new Set(devs.map((d) => d.ring))].map((r) => h("option", { value: r }, r))]);
  const grp = h("select", { "aria-label": "Group" }, [h("option", { value: "" }, "Every group"), ...[...new Set(devs.flatMap((d) => d.groups))].sort().map((g) => h("option", { value: g }, g))]);
  const ce = h("select", { "aria-label": "Security checks" }, [["", "Any result"], ["PASS", "Passing"], ["WARN", "Warnings"], ["FAIL", "Failing"], ["unknown", "No report"]].map(([v, t]) => h("option", { value: v }, t)));
  const picked = new Set();
  const list = h("div", {}), bulk = h("div", { class: "row" });
  const draw = () => {
    const needle = q.value.trim().toLowerCase();
    const rows = devs.filter((d) => (!st.value || d.status === st.value) && (!ring.value || d.ring === ring.value) && (!grp.value || d.groups.includes(grp.value)) && (!ce.value || d.ce_status === ce.value)
      && (!needle || [d.hostname, d.os_version, d.ring, ...d.groups].join(" ").toLowerCase().includes(needle)));
    clear(list, h("p", { class: "hint", role: "status" }, `${plural(rows.length, "computer")} shown`),
      table([
        ...(app.can("device.update") ? [{ head: "Pick", cell: (d) => h("input", { type: "checkbox", "aria-label": `Select ${d.hostname}`, checked: picked.has(d.id), onchange: (e) => { e.target.checked ? picked.add(d.id) : picked.delete(d.id); drawBulk(); } }) }] : []),
        { head: "Computer", cell: (d) => h("a", { href: `#/devices/${d.id}` }, d.hostname), sort: (d) => d.hostname },
        { head: "Obuntu", cell: (d) => d.os_version || "-", sort: (d) => d.os_version || "" },
        { head: "Ring", cell: (d) => d.ring, sort: (d) => d.ring },
        { head: "Groups", cell: (d) => d.groups.join(", ") || "-" },
        { head: "Checks", cell: (d) => pill(d.ce_status, ceKind(d.ce_status)), sort: (d) => d.ce_status },
        { head: "Updates", cell: (d) => d.updates_pending == null ? "-" : `${d.updates_pending} (${d.security_updates_pending ?? 0} security)`, num: true },
        { head: "Last seen", cell: (d) => when(d.last_seen), sort: (d) => d.last_seen || "" },
        { head: "Status", cell: (d) => pill(d.status === "active" ? "Joined" : "Removed", d.status === "active" ? "ok" : "") }], rows, { label: "Computers", empty: "No computers match." }));
  };
  const drawBulk = () => {
    if (!app.can("device.update")) return clear(bulk);
    const ringTo = h("select", { "aria-label": "Move to ring" }, Object.keys(app.tenant.rings || {}).map((r) => h("option", { value: r }, r)));
    const grpTo = h("input", { type: "text", placeholder: "group name", "aria-label": "Group to add" });
    const each = async (fn, done) => { try { for (const id of picked) await fn(id); app.data.invalidate(); toast(done); app.refresh(); } catch (e) { toast(e.message, true); } };
    clear(bulk, h("span", { class: "muted" }, `${picked.size} selected`),
      h("button", { type: "button", disabled: !picked.size, onclick: () => each((id) => api("PATCH", `/v1/devices/${id}`, { ring: ringTo.value }), "Ring changed") }, "Move to ring"), ringTo,
      grpTo, h("button", { type: "button", disabled: !picked.size, onclick: () => each(async (id) => {
        const d = devs.find((x) => x.id === id); await api("PATCH", `/v1/devices/${id}`, { groups: [...new Set([...d.groups, grpTo.value.trim()])] }); }, "Group added") }, "Add to group"));
  };
  for (const c of [q, st, ring, grp, ce]) c.addEventListener(c === q ? "input" : "change", draw);
  draw(); drawBulk();
  return h("div", {}, h("div", { class: "row card" }, field("Search", q), field("Status", st), field("Ring", ring), field("Group", grp), field("Checks", ce)), bulk, list);
}

async function detail(app, id) {
  const d = await app.data.device(id);
  const ck = d.checkin || {};
  const ringSel = h("select", { "aria-label": "Ring" }, Object.keys(app.tenant.rings || { standard: 0 }).map((r) => h("option", { value: r, selected: r === d.ring }, r)));
  const groups = h("input", { type: "text", value: d.groups.join(", "), "aria-label": "Groups" });
  const yes = (v) => v === true ? pill("Yes", "ok") : v === false ? pill("No", "bad") : "unknown";
  return h("div", {}, h("p", {}, h("a", { href: "#/devices" }, "← All computers")),
    h("h1", {}, d.hostname), h("p", { class: "muted" }, `${d.status === "active" ? "Joined" : "Removed"} ${when(d.enrolled_at)} · last seen ${when(d.last_seen)}`),
    h("div", { class: "grid g2" },
      h("div", { class: "card" }, h("h2", {}, "Inventory"), h("dl", { class: "kv" },
        h("dt", {}, "Obuntu"), h("dd", {}, d.os_version || "-"), h("dt", {}, "Kernel"), h("dd", {}, ck.kernel || "-"), h("dt", {}, "Architecture"), h("dd", {}, ck.arch || "-"),
        h("dt", {}, "Client"), h("dd", {}, ck.client_version || "-"), h("dt", {}, "Policy serial"), h("dd", {}, String(d.policy_serial ?? "none yet")),
        h("dt", {}, "Updates waiting"), h("dd", {}, d.updates_pending == null ? "-" : `${d.updates_pending} (${d.security_updates_pending ?? 0} security)`),
        h("dt", {}, "Restart needed"), h("dd", {}, yes(ck.reboot_required)), h("dt", {}, "Disk encrypted"), h("dd", {}, yes(ck.disk_encrypted)),
        h("dt", {}, "Secure Boot"), h("dd", {}, yes(ck.secure_boot)), h("dt", {}, "Firewall"), h("dd", {}, yes(ck.firewall_enabled)))),
      h("div", { class: "card" }, h("h2", {}, "Security checks"), h("p", {}, "Overall: ", pill(d.ce_status, ceKind(d.ce_status))),
        (ck.checks || []).length ? table([{ head: "Check", cell: (c) => h("code", {}, c.id) }, { head: "Result", cell: (c) => pill(c.pass ? "Pass" : "Fail", c.pass ? "ok" : "bad") }], ck.checks, { label: "Checks" }) : h("p", { class: "muted" }, "No report yet."))),
    app.can("device.update") && d.status === "active" ? h("div", { class: "card" }, h("h2", {}, "Ring and groups"),
      h("div", { class: "row" }, field("Update ring", ringSel), field("Groups", groups, "separate with commas")),
      h("button", { type: "button", class: "primary", onclick: async () => {
        try { await api("PATCH", `/v1/devices/${id}`, { ring: ringSel.value, groups: groups.value.split(",").map((x) => x.trim()).filter(Boolean) }); app.data.invalidate(); toast("Saved"); app.refresh(); } catch (e) { toast(e.message, true); }
      } }, "Save")) : null,
    d.status === "active" ? h("p", {}, h("a", { class: "btn", href: `#/support/${id}` }, "Remote support…")) : null);
}
