import { h, bar, table, pill, when, plural, empty } from "../dom.js";
export const title = "Overview";
export async function view(app) {
  const [devs, rep, events] = await Promise.all([
    app.can("devices.read") ? app.data.devices() : [], app.can("compliance.read") ? app.data.compliance() : null,
    app.can("audit.read") ? app.data.audit() : []]);
  const live = devs.filter((d) => d.status === "active");
  const s = rep?.summary;
  const pct = s && s.devices ? (100 * s.compliant) / s.devices : 0;
  const secPending = live.reduce((n, d) => n + (d.security_updates_pending || 0), 0);
  const tiles = h("div", { class: "tiles" },
    tile(live.length, "Computers"),
    s ? h("div", { class: "tile" }, h("b", {}, `${s.compliant}/${s.devices}`), h("span", {}, "Meeting the checks"), bar(pct, pct < 100)) : null,
    tile(s ? s.not_reporting : "-", "Not reporting"),
    tile(secPending, "Security updates waiting"),
    tile(devs.length - live.length, "Removed or left"));
  const bad = (rep?.devices || []).filter((d) => d.status === "active" && !d.compliant);
  return h("div", {},
    tiles,
    h("div", { class: "card" }, h("h2", {}, "Needs attention"),
      bad.length ? table([
        { head: "Computer", cell: (d) => h("a", { href: `#/devices/${d.device_id}` }, d.hostname), sort: (d) => d.hostname },
        { head: "Why", cell: (d) => !d.fresh ? pill("Not reporting", "warn") : h("span", {}, d.failed_checks.length ? `Failed: ${d.failed_checks.join(", ")}` : d.security_updates_pending ? `${plural(d.security_updates_pending, "security update")} waiting` : "Waiting for a first report") },
        { head: "Last seen", cell: (d) => when(d.last_seen) }], bad, { label: "Computers needing attention", limit: 15 })
        : empty(live.length ? "Every computer that reports is meeting the checks." : "No computers yet. Open Join / Leave to add the first one.")),
    app.can("audit.read") ? h("div", { class: "card" }, h("h2", {}, "Recent activity"),
      events.length ? table([{ head: "When", cell: (e) => when(e.at) }, { head: "Who", cell: (e) => e.actor }, { head: "What", cell: (e) => e.action }, { head: "Detail", cell: (e) => e.detail }], events.slice(0, 8), { label: "Recent activity" }) : empty("Nothing yet.")) : null);
}
const tile = (n, label) => h("div", { class: "tile" }, h("b", {}, String(n)), h("span", {}, label));
