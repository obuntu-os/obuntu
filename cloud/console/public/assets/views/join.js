import { h, field, table, pill, when, toast, confirmTyped, banner, clear } from "../dom.js";
import { api } from "../api.js";
export const title = "Join / Leave";
export async function view(app) {
  const t = await app.data.tenant();
  const devs = app.can("devices.read") ? await app.data.devices() : [];
  const out = h("div", {});
  const result = h("div", {});
  if (app.can("joincode.create")) {
    const ring = h("select", {}, Object.keys(t.rings).map((r) => h("option", { value: r }, r)));
    const groups = h("input", { type: "text", placeholder: "finance, laptops" });
    const mins = h("input", { type: "number", min: 1, max: 1440, value: 60 });
    const go = h("button", { type: "button", class: "primary", onclick: async () => {
      try {
        const r = await api("POST", "/v1/join-codes", { ring: ring.value, ttl_minutes: Number(mins.value), groups: groups.value.split(",").map((x) => x.trim()).filter(Boolean) });
        app.data.invalidate();
        const cmd = `obuntu-enterprise join --cloud ${app.session.server.origin} --code ${r.code} --fingerprint ${t.fingerprint}`;
        clear(result, banner("This code is shown once and works for one computer.", "warn"), h("p", {}, "Code: ", h("code", { class: "mono" }, r.code)),
          h("p", {}, "On the computer: open Setup → Security → Organisation → Join Obuntu Cloud, or run:"), h("pre", {}, cmd),
          h("p", { class: "hint" }, `Valid until ${new Date(r.expires_at).toLocaleString()}`));
      } catch (e) { toast(e.message, true); }
    } }, "Create a join code");
    out.append(h("div", { class: "card" }, h("h2", {}, "Add a computer"), h("p", { class: "muted" }, "Create a one-time code, then enter it on the computer you want to manage."),
      h("div", { class: "row" }, field("Update ring", ring), field("Groups", groups, "separate with commas"), field("Valid for (minutes)", mins)), go, result));
  }
  out.append(h("div", { class: "card" }, h("h2", {}, "Organisation key"),
    h("p", { class: "muted" }, "Every computer pins this key when it joins. Give people the fingerprint separately so a wrong address can never make a computer trust the wrong organisation."),
    h("dl", { class: "kv" }, h("dt", {}, "Name"), h("dd", {}, t.name), h("dt", {}, "Fingerprint"), h("dd", {}, h("code", {}, t.fingerprint)), h("dt", {}, "Signing"), h("dd", {}, t.signing_mode === "service" ? "Signed by this service" : "Signed by you (bring-your-own key)"))));
  if (app.can("devices.read")) {
    const act = devs.filter((d) => d.status === "active");
    out.append(h("div", { class: "card" }, h("h2", {}, "Computers"), h("p", { class: "muted" }, "Removing a computer stops it receiving policy; its next request is refused and it shows “removed by an administrator”. Policy already applied stays until it leaves."),
      table([{ head: "Computer", cell: (d) => h("a", { href: `#/devices/${d.id}` }, d.hostname), sort: (d) => d.hostname },
        { head: "Joined", cell: (d) => when(d.enrolled_at), sort: (d) => d.enrolled_at },
        { head: "Status", cell: (d) => pill(d.status === "active" ? "Joined" : "Removed", d.status === "active" ? "ok" : "") },
        { head: "", cell: (d) => d.status === "active" && app.can("device.revoke") ? h("button", { type: "button", class: "danger", onclick: async () => {
          if (!(await confirmTyped({ title: `Remove ${d.hostname}?`, body: h("p", {}, "It will stop receiving policy and can only come back with a new join code."), word: d.hostname, action: "Remove computer" }))) return;
          try { await api("DELETE", `/v1/devices/${d.id}`); app.data.invalidate(); toast(`${d.hostname} was removed`); app.refresh(); } catch (e) { toast(e.message, true); }
        } }, "Remove…") : null }], act.concat(devs.filter((d) => d.status !== "active")), { label: "Computers", empty: "No computers have joined yet." })));
  }
  return out;
}
