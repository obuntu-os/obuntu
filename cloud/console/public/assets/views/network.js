import { h, table, pill, banner } from "../dom.js";
import { sectionsCard } from "./policyview.js";
export const title = "Network & access";
export async function view(app) {
  const rep = app.can("compliance.read") ? await app.data.compliance() : null;
  const live = (rep?.devices || []).filter((d) => d.status === "active");
  return h("div", {}, await sectionsCard(app, ["firewall", "usb", "wifi_8021x"], "Firewall, USB storage and work Wi-Fi, from the policy every computer receives."),
    rep ? h("div", { class: "card" }, h("h2", {}, "Firewall check on each computer"),
      table([{ head: "Computer", cell: (d) => h("a", { href: `#/devices/${d.device_id}` }, d.hostname), sort: (d) => d.hostname }, { head: "Firewall", cell: (d) => pill(d.controls.firewalls === "pass" ? "Pass" : d.controls.firewalls === "fail" ? "Fail" : "No data", d.controls.firewalls === "pass" ? "ok" : d.controls.firewalls === "fail" ? "bad" : ""), sort: (d) => d.controls.firewalls }],
        live, { label: "Firewall by computer", empty: "No computers yet." })) : null,
    h("div", { class: "card" }, h("h2", {}, "Reaching the organisation from outside"), h("p", {}, "Computers talk to this service over HTTPS, outbound only, so they work from any network. A self-hosted Obuntu Directory can be reached from outside through a Cloudflare Tunnel or Tailscale; see docs/OBUNTU-CLOUD.md.")));
}
