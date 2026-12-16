import { h, field, table, pill, toast, banner, plural, bar } from "../dom.js";
import { api } from "../api.js";
export const title = "Updates";
export async function view(app) {
  const t = await app.data.tenant();
  const devs = (await app.data.devices()).filter((d) => d.status === "active");
  const rows = Object.entries(t.rings).map(([name, hours]) => ({ name, hours, n: devs.filter((d) => d.ring === name).length }));
  const ed = rows.map((r) => ({ name: h("input", { type: "text", value: r.name, "aria-label": "Ring name", pattern: "[a-z0-9][a-z0-9-]*" }), hours: h("input", { type: "number", min: 0, max: 720, value: r.hours, "aria-label": `Delay in hours for ${r.name}` }) }));
  const can = app.can("rings.set");
  const newRing = h("input", { type: "text", "aria-label": "New ring name", placeholder: "new ring name", pattern: "[a-z0-9][a-z0-9-]*" });
  const secTotal = devs.reduce((n, d) => n + (d.security_updates_pending || 0), 0);
  return h("div", {}, h("div", { class: "tiles" }, h("div", { class: "tile" }, h("b", {}, String(devs.reduce((n, d) => n + (d.updates_pending || 0), 0))), h("span", {}, "Updates waiting")), h("div", { class: "tile" }, h("b", {}, String(secTotal)), h("span", {}, "Of them security"))),
    h("div", { class: "card" }, h("h2", {}, "Update rings"), h("p", { class: "muted" }, "A new policy reaches each ring after its delay, so a bad change shows up on a few computers first. The ring called standard is required."),
      h("div", { class: "tw" }, h("table", {}, h("thead", {}, h("tr", {}, ["Ring", "Delay (hours)", "Computers"].map((x) => h("th", { scope: "col" }, x)))),
        h("tbody", {}, rows.map((r, i) => h("tr", {}, h("td", {}, can ? ed[i].name : r.name), h("td", {}, can ? ed[i].hours : String(r.hours)), h("td", {}, String(r.n))))))),
      can ? h("div", { class: "row" }, newRing, h("button", { type: "button", onclick: async () => {
          const name = newRing.value.trim().toLowerCase();
          if (!/^[a-z0-9][a-z0-9-]*$/.test(name)) return toast("Ring names use lower-case letters, digits and dashes.", true);
          const rings = { ...t.rings, [name]: 24 };
          try { await api("PUT", "/v1/tenant/rings", { rings }); app.data.invalidate(); app.tenant.rings = rings; toast("Ring added (24 h delay)"); app.refresh(); } catch (e) { toast(e.message, true); }
        } }, "Add a ring"),
        h("button", { type: "button", class: "primary", onclick: async () => {
          const rings = {}; for (const e of ed) rings[e.name.value.trim()] = Number(e.hours.value);
          try { await api("PUT", "/v1/tenant/rings", { rings }); app.data.invalidate(); app.tenant.rings = rings; toast("Rings saved"); app.refresh(); } catch (e) { toast(e.message, true); }
        } }, "Save rings")) : h("p", { class: "hint" }, "Your role cannot change rings.")),
    h("div", { class: "card" }, h("h2", {}, "Computers with updates waiting"),
      table([{ head: "Computer", cell: (d) => h("a", { href: `#/devices/${d.id}` }, d.hostname), sort: (d) => d.hostname }, { head: "Ring", cell: (d) => d.ring, sort: (d) => d.ring },
        { head: "Waiting", cell: (d) => d.updates_pending, num: true, sort: (d) => d.updates_pending }, { head: "Security", cell: (d) => d.security_updates_pending ? pill(String(d.security_updates_pending), "bad") : "0", num: true, sort: (d) => d.security_updates_pending },
        { head: "Policy serial", cell: (d) => d.policy_serial ?? "-", num: true }], devs.filter((d) => d.updates_pending), { label: "Pending updates", empty: "Nothing waiting on any computer that has reported." })));
}
