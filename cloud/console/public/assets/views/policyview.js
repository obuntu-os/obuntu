// Shared by Network & access and Apps: what the all-computers policy currently says for some sections.
import { h, banner, pill } from "../dom.js";
import { currentPolicy, settingsOf } from "../data.js";
export async function sectionsCard(app, ids, intro) {
  if (!app.can("policy.read")) return banner("Your role cannot read policies.", "warn");
  const cur = await currentPolicy(app.data);
  const schema = await app.data.schema();
  const s = cur ? settingsOf(cur.doc) : {};
  return h("div", {}, h("p", { class: "muted" }, intro), ids.map((id) => {
    const sec = schema.find((x) => x.id === id), v = s[id];
    return h("div", { class: "card" }, h("h2", {}, sec?.label || id), h("p", { class: "hint" }, sec?.hint || ""),
      v ? h("dl", { class: "kv" }, Object.entries(v).flatMap(([k, x]) => [h("dt", {}, sec?.fields.find((f) => f.key === k)?.label || k), h("dd", {}, typeof x === "object" ? h("code", {}, JSON.stringify(x)) : String(x))])) : h("p", {}, pill("Not set"), " Computers keep their own setting."),
      app.can("policy.publish") ? h("a", { class: "btn", href: "#/policy" }, "Change in the policy editor") : null);
  }), cur ? h("p", { class: "hint" }, `From policy serial ${cur.serial} (all computers).`) : null);
}
