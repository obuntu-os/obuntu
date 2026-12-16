import { h, field, table, pill, when, toast, confirmTyped, banner, clear, empty } from "../dom.js";
import { api } from "../api.js";
export const title = "Remote support";
export async function view(app, arg) {
  const devs = (await app.data.devices()).filter((d) => d.status === "active");
  const events = app.can("audit.read") ? (await app.data.audit()).filter((e) => /^device\.(lock|wipe_request)$/.test(e.action)) : [];
  const sel = h("select", { "aria-label": "Computer" }, devs.map((d) => h("option", { value: d.id, selected: d.id === arg }, d.hostname)));
  const doit = async (kind) => {
    const d = devs.find((x) => x.id === sel.value); if (!d) return;
    const wipe = kind === "wipe_request";
    const ok = await confirmTyped({ title: wipe ? `Ask ${d.hostname} to wipe?` : `Lock ${d.hostname}?`, word: d.hostname, action: wipe ? "Send wipe request" : "Lock screen",
      body: h("div", {}, h("p", {}, wipe ? "The computer records a wipe request at its next check-in. Nothing is erased automatically: someone at the computer must approve." : "The screen locks at the computer's next check-in (within the hour)."), h("p", { class: "hint" }, "This is recorded in the audit log with your name.")) });
    if (!ok) return;
    try { await api("POST", `/console/api/devices/${d.id}/actions`, { kind, confirm: d.hostname }); app.data.invalidate(); toast(wipe ? "Wipe request queued" : "Lock queued"); app.refresh(); } catch (e) { toast(e.message, true); }
  };
  const lock = app.can("device.lock"), wipe = app.can("device.wipe_request");
  return h("div", {}, h("div", { class: "card" }, h("h2", {}, "Lock or wipe request"),
    lock ? h("div", {}, field("Computer", sel), h("div", { class: "row" }, h("button", { type: "button", onclick: () => doit("lock") }, "Lock the screen…"),
      wipe ? h("button", { type: "button", class: "danger", onclick: () => doit("wipe_request") }, "Request a wipe…") : null),
      h("p", { class: "hint" }, "Actions are delivered at the computer's next hourly check-in.")) : banner("Your role cannot send remote actions.", "warn")),
    app.can("audit.read") ? h("div", { class: "card" }, h("h2", {}, "Recent requests"), table([{ head: "When", cell: (e) => when(e.at) }, { head: "By", cell: (e) => e.actor }, { head: "Request", cell: (e) => pill(e.action === "device.lock" ? "Lock" : "Wipe request", e.action === "device.lock" ? "info" : "bad") }, { head: "Computer", cell: (e) => devs.find((d) => d.id === e.detail)?.hostname || e.detail }], events, { label: "Requests", empty: "None yet." })) : null);
}
