import { h, field, table, pill, when, toast, confirmTyped, banner, clear, plural, empty, groupsOf } from "../dom.js";
import { api } from "../api.js";
import { buildEditor } from "../policy-editor.js";
import { settingsOf } from "../data.js";
export const title = "Policy & permissions";

export async function view(app, arg) {
  const tab = arg === "groups" || arg === "history" ? arg : "edit";
  const tabs = h("div", { class: "tabs", role: "tablist" }, [["edit", "Policy editor"], ["groups", "Permissions per group"], ["history", "Published policies"]]
    .map(([id, t]) => h("button", { type: "button", role: "tab", "aria-selected": String(id === tab), onclick: () => app.go("policy" + (id === "edit" ? "" : "/" + id)) }, t)));
  const body = tab === "groups" ? await groupsTab(app) : tab === "history" ? await historyTab(app) : await editTab(app);
  return h("div", {}, tabs, body);
}

async function editTab(app, preset = {}) {
  const sections = await app.data.schema();
  const canPublish = app.can("policy.publish");
  const t = await app.data.tenant();
  const devs = app.can("devices.read") ? await app.data.devices() : [];
  const groupNames = [...groupsOf(devs).keys()].sort();
  const want = new URLSearchParams(location.hash.split("?")[1] || "");
  const presetGroup = preset.group || want.get("group") || "";
  let initial = preset.settings || {};
  if (!preset.settings && app.can("policy.read")) {
    const list = await app.data.policies();
    const key = (x) => JSON.stringify([...x].sort());
    const aud = presetGroup ? [`group:${presetGroup}`] : [];
    const last = list.find((p) => key(p.targets) === key(aud));
    if (last) initial = settingsOf((await app.data.bundle(last.serial)).doc);
  }
  const ed = buildEditor(sections, initial);
  const kind = h("select", { "aria-label": "Who gets this policy" }, [["all", "Every computer"], ["group", "A group"], ["host", "Computers by name"]].map(([v, x]) => h("option", { value: v, selected: v === (presetGroup ? "group" : "all") }, x)));
  const grp = h("select", { "aria-label": "Group" }, groupNames.map((g) => h("option", { value: g, selected: g === presetGroup }, g)));
  const host = h("input", { type: "text", placeholder: "lab-*", "aria-label": "Name pattern" });
  const ttl = h("input", { type: "number", min: 1, max: 90, value: 30, "aria-label": "Valid for days" });
  const desc = h("input", { type: "text", maxlength: 200, placeholder: "What is this change?", "aria-label": "Description" });
  const out = h("div", { "aria-live": "polite" });
  const targets = () => kind.value === "group" ? (grp.value ? [`group:${grp.value}`] : []) : kind.value === "host" ? (host.value.trim() ? [`host:${host.value.trim()}`] : []) : [];
  const payload = () => { let s; try { s = ed.settings(); } catch (e) { throw e; } return { settings: s, targets: targets(), ttl_days: Number(ttl.value), description: desc.value }; };
  const sig = h("textarea", { "aria-label": "Signature (minisign)", placeholder: "Paste the .minisig text" });

  const preview = async () => {
    let p; try { p = payload(); } catch (e) { return clear(out, banner(e.message, "bad")); }
    let r; try { r = await api("POST", "/console/api/policy/plan", p); } catch (e) { return clear(out, banner(e.message, "bad")); }
    const pub = h("button", { type: "button", class: "primary", disabled: !r.valid, onclick: async () => {
      const byo = r.signing_mode === "byo";
      if (byo && !sig.value.trim()) return toast("Paste the signature first", true);
      if (!(await confirmTyped({ title: "Publish this policy?", danger: false, action: "Publish", word: "",
        body: h("div", {}, h("p", {}, `${plural(r.matched_devices, "computer")} will receive serial ${r.next_serial}, ${byo ? "signed by your key" : "signed by this service"}.`),
          h("p", { class: "hint" }, `Valid until ${new Date(r.expires).toLocaleDateString()}. Each ring gets it after its delay.`)) }))) return;
      try {
        const res = await api("POST", "/v1/policy", byo ? { bundle: r.bundle_to_sign, signature: sig.value } : p);
        app.data.invalidate(); toast(`Published serial ${res.serial}`); app.go("policy/history");
      } catch (e) { toast(e.message, true); }
    } }, "Publish (signed)");
    clear(out, h("div", { class: "card" }, h("h2", {}, "Plan"),
      r.errors.map((m) => banner(m, "bad")), r.warnings.map((m) => banner(m, "warn")),
      h("p", {}, `Reaches ${plural(r.matched_devices, "computer")} of ${r.total_devices}. ${r.base_serial ? `Compared with serial ${r.base_serial} for the same audience.` : "First policy for this audience."}`),
      r.diff.length ? table([{ head: "Section", cell: (d) => h("code", {}, d.section) }, { head: "Change", cell: (d) => pill(d.change, d.change === "removed" ? "bad" : d.change === "added" ? "ok" : "info") },
        { head: "Settings", cell: (d) => h("div", {}, d.keys.map((k) => h("div", {}, h("code", {}, k.key), k.from !== undefined ? h("span", { class: "diff-del" }, ` ${k.from}`) : "", k.from !== undefined && k.to !== undefined ? " → " : " ", k.to !== undefined ? h("span", { class: "diff-add" }, k.to) : ""))) }], r.diff, { label: "Changes" }) : empty("No setting changes."),
      r.rings.length ? h("p", { class: "muted" }, "Rollout: ", r.rings.map((g) => `${g.ring} (${plural(g.devices, "computer")}, ${g.delay_hours ? `after ${g.delay_hours} h` : "straight away"})`).join(" · ")) : null,
      r.bundle_to_sign ? h("div", {}, h("p", {}, "This organisation signs its own policies. Sign this exact text with your key (", h("code", {}, "minisign -S -l"), "), then paste the signature:"), h("pre", {}, r.bundle_to_sign), sig) : null,
      canPublish ? pub : null));
  };
  return h("div", {}, canPublish ? null : banner("Your role can read policies but not publish them.", "warn"),
    h("div", { class: "card" }, h("h2", {}, "Who gets it"), h("div", { class: "row" }, field("Audience", kind), field("Group", grp), field("Name pattern", host, "* and ? work"), field("Valid for (days)", ttl), field("Description", desc))),
    h("p", { class: "muted" }, "A computer uses the newest policy that targets it, as a whole: it is not merged with older ones. Tick a section to include it; untick to leave it out."),
    ed.el, h("div", { class: "row" }, h("button", { type: "button", onclick: preview }, "Preview changes")), out);
}

async function groupsTab(app) {
  const devs = app.can("devices.read") ? await app.data.devices() : [];
  const pols = app.can("policy.read") ? await app.data.policies() : [];
  const gs = groupsOf(devs.filter((d) => d.status === "active"));
  const rows = [...gs.entries()].map(([g, ds]) => ({ g, n: ds.length, pol: pols.find((p) => p.targets.includes(`group:${g}`)) })).sort((a, b) => a.g.localeCompare(b.g));
  return h("div", {}, h("p", { class: "muted" }, "Settings and permissions for the people on computers in a group. A group's policy applies to those computers instead of the all-computers policy."),
    table([{ head: "Group", cell: (r) => h("strong", {}, r.g), sort: (r) => r.g }, { head: "Computers", cell: (r) => r.n, num: true, sort: (r) => r.n },
      { head: "Its policy", cell: (r) => r.pol ? `Serial ${r.pol.serial}, ${when(r.pol.created_at)}` : pill("Uses the all-computers policy") },
      { head: "", cell: (r) => app.can("policy.publish") ? h("a", { class: "btn", href: `#/policy?group=${encodeURIComponent(r.g)}` }, r.pol ? "Edit" : "Create") : null }],
      rows, { label: "Groups", empty: "No groups yet. Give computers a group in Users & groups." }));
}

async function historyTab(app) {
  if (!app.can("policy.read")) return banner("Your role cannot read published policies.", "warn");
  const list = await app.data.policies();
  const show = h("div", {});
  return h("div", {}, table([{ head: "Serial", cell: (p) => p.serial, num: true, sort: (p) => p.serial }, { head: "Audience", cell: (p) => p.targets.join(", ") || "Every computer" },
    { head: "Published", cell: (p) => when(p.created_at), sort: (p) => p.created_at }, { head: "By", cell: (p) => p.created_by },
    { head: "Valid until", cell: (p) => new Date(p.expires).toLocaleDateString() },
    { head: "", cell: (p) => h("button", { type: "button", onclick: async () => { const b = await app.data.bundle(p.serial); clear(show, h("div", { class: "card" }, h("h2", {}, `Serial ${p.serial}`), h("pre", {}, JSON.stringify(b.doc, null, 2)), h("p", { class: "hint" }, "Signature"), h("pre", {}, b.signature))); } }, "View") }],
    list, { label: "Published policies", empty: "Nothing published yet." }), show);
}
