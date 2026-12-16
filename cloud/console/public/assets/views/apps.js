import { h, table, plural } from "../dom.js";
import { sectionsCard } from "./policyview.js";
export const title = "Apps";
export async function view(app) {
  const devs = app.can("devices.read") ? (await app.data.devices()).filter((d) => d.status === "active") : [];
  const by = new Map(); for (const d of devs) by.set(d.os_version || "no report", (by.get(d.os_version || "no report") || 0) + 1);
  return h("div", {}, await sectionsCard(app, ["apt", "browser", "ai", "voice"], "Where software comes from, browser extensions, and what Obuntu AI and dictation may do."),
    h("div", { class: "card" }, h("h2", {}, "Obuntu versions in use"),
      table([{ head: "Version", cell: ([v]) => v }, { head: "Computers", cell: ([, n]) => n, num: true }], [...by.entries()], { label: "Versions", empty: "No computers yet." })));
}
