import { h, table, pill, when, toast, bar, download, banner, field, clear } from "../dom.js";
import { api } from "../api.js";
export const title = "Compliance";
const THEMES = { firewalls: "Firewalls", secure_configuration: "Secure configuration", user_access_control: "User access control", malware_protection: "Malware protection", security_update_management: "Security updates" };
const v = (x) => pill(x === "pass" ? "Pass" : x === "fail" ? "Fail" : "No data", x === "pass" ? "ok" : x === "fail" ? "bad" : "");

export async function view(app) {
  const r = await app.data.compliance();
  const live = r.devices.filter((d) => d.status === "active");
  const only = h("select", { "aria-label": "Show" }, [["all", "All computers"], ["bad", "Not meeting the checks"]].map(([a, b]) => h("option", { value: a }, b)));
  const list = h("div", {});
  const draw = () => clear(list, table([
    { head: "Computer", cell: (d) => h("a", { href: `#/devices/${d.device_id}` }, d.hostname), sort: (d) => d.hostname },
    ...Object.entries(THEMES).map(([k, name]) => ({ head: name, cell: (d) => v(d.controls[k]) })),
    { head: "Updates", cell: (d) => d.security_updates_pending == null ? "-" : d.security_updates_pending ? pill(`${d.security_updates_pending} security`, "bad") : pill("None waiting", "ok") },
    { head: "Result", cell: (d) => pill(d.compliant ? "Meets" : d.fresh ? "Does not meet" : "Not reporting", d.compliant ? "ok" : "bad"), sort: (d) => d.compliant }],
    live.filter((d) => only.value === "all" || !d.compliant), { label: "Compliance by computer", empty: "Nothing to show." }));
  only.addEventListener("change", draw); draw();
  const pct = r.summary.devices ? (100 * r.summary.compliant) / r.summary.devices : 0;
  const exp = async (fmt) => {
    try { const t = await api("GET", `/console/api/export?format=${fmt}`); download(`obuntu-compliance.${fmt}`, fmt === "csv" ? "text/csv" : "application/json", typeof t === "string" ? t : JSON.stringify(t, null, 2)); toast("Exported (recorded in the audit log)"); }
    catch (e) { toast(e.message, true); }
  };
  return h("div", {}, banner(r.note, "ok"),
    h("div", { class: "tiles" }, h("div", { class: "tile" }, h("b", {}, `${r.summary.compliant}/${r.summary.devices}`), h("span", {}, "Computers meeting every check"), bar(pct, pct < 100)),
      h("div", { class: "tile" }, h("b", {}, String(r.summary.not_reporting)), h("span", {}, `Not reporting for ${r.stale_after_hours} h`)), h("div", { class: "tile" }, h("b", {}, String(r.summary.revoked)), h("span", {}, "Removed"))),
    h("div", { class: "row" }, h("button", { type: "button", onclick: () => exp("csv") }, "Export CSV"), h("button", { type: "button", onclick: () => exp("json") }, "Export JSON"), h("span", { class: "hint" }, `Generated ${when(r.generated)}. Evidence input for an assessor, not a certificate.`)),
    field("Show", only), list);
}
