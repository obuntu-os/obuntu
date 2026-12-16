// Obuntu Enterprise Center (web): shell, sign-in, routing. No framework, no external requests.
import { h, clear, banner, field, toast } from "./dom.js";
import { api, boot, directoryLogin, logout, setTenant } from "./api.js";
import { makeData } from "./data.js";

export const NAV = [
  ["overview", "Overview", () => import("./views/overview.js")],
  ["devices", "Devices & inventory", () => import("./views/devices.js")],
  ["users", "Users & groups", () => import("./views/users.js")],
  ["join", "Join / Leave", () => import("./views/join.js")],
  ["policy", "Policy & permissions", () => import("./views/policy.js")],
  ["network", "Network & access", () => import("./views/network.js")],
  ["apps", "Apps", () => import("./views/apps.js")],
  ["updates", "Updates", () => import("./views/updates.js")],
  ["diagnostics", "Diagnostics", () => import("./views/diagnostics.js")],
  ["compliance", "Compliance", () => import("./views/compliance.js")],
  ["support", "Remote support", () => import("./views/support.js")],
];

const root = document.getElementById("app");
let drawNow = null;
addEventListener("hashchange", () => drawNow?.());
const THEMES = ["auto", "light", "dark"];
const theme = () => { try { return THEMES.includes(sessionStorage.getItem("theme")) ? sessionStorage.getItem("theme") : "auto"; } catch { return "auto"; } };
const applyTheme = (t) => { document.documentElement.dataset.theme = t; try { sessionStorage.setItem("theme", t); } catch { /* private mode */ } };   // a preference only, never a credential

function signin(login, note) {
  const dir = login.directory;
  const u = h("input", { type: "text", autocomplete: "username", required: true, "aria-label": "User name" });
  const p = h("input", { type: "password", autocomplete: "current-password", required: true, "aria-label": "Password" });
  const err = h("div", { "aria-live": "polite" });
  const form = h("form", { onsubmit: async (e) => {
    e.preventDefault(); clear(err);
    try { await directoryLogin(u.value.trim(), p.value); p.value = ""; start(); }
    catch (x) { p.value = ""; clear(err, banner(x.status === 429 ? x.message : "That name or password was not accepted.", "bad")); }
  } }, field("User name", u), field("Password", p), h("button", { type: "submit", class: "primary" }, "Sign in with " + dir?.realm));
  clear(root, h("main", { id: "main", class: "signin" },
    h("img", { src: "assets/logo.svg", width: 48, height: 48, alt: "" }), h("h1", {}, "Obuntu Enterprise Center"),
    h("p", { class: "muted" }, "Manage your organisation's Obuntu computers."), note ? banner(note, "bad") : null,
    login.oidc ? h("p", {}, h("a", { class: "btn primary", href: "/console/auth/login" }, "Sign in with " + login.oidc.name)) : null,
    dir ? h("div", { class: "card" }, form, err) : null,
    !login.oidc && !dir ? banner("No sign-in method is configured. See docs/OBUNTU-CLOUD.md.", "warn") : null));
}

async function start() {
  let s;
  try { s = await boot(); } catch (e) { return signin({}, e.status === 403 ? e.message : "The service is not reachable. Try again in a minute."); }
  if (s.login) return signin(s.login, new URLSearchParams(location.search).get("error") ? "Sign-in was refused." : null);
  const app = { session: s, data: makeData(), tenant: null, go: (r) => { location.hash = "#/" + r; }, refresh: () => draw(),
    can: (c) => !!app.tenant?.caps?.[c] };
  const pick = (id) => { const m = s.memberships.find((x) => x.tenant_id === id) || s.memberships[0]; app.tenant = { ...m }; setTenant(m.tenant_id); app.data.invalidate(); };
  pick(s.memberships[0].tenant_id);
  const main = h("main", { id: "main", class: "main", tabindex: "-1" });
  const side = h("nav", { class: "side", "aria-label": "Sections", id: "side" });
  const top = h("header", { class: "top" });

  async function chrome() {
    const route = (location.hash.replace(/^#\/?/, "").split("?")[0] || "overview").split("/");
    const cur = NAV.find((n) => n[0] === route[0]) || NAV[0];
    clear(side, h("a", { class: "brand", href: "#/overview" }, h("img", { src: "assets/logo.svg", alt: "" }), "Enterprise Center"),
      h("ul", { class: "nav" }, NAV.map(([id, label], i) => h("li", {}, h("a", { href: "#/" + id, "aria-current": id === cur[0] ? "page" : null, onclick: () => side.classList.remove("open") },
        h("span", { class: "n" }, String(i + 1).padStart(2, "0")), label)))));
    const orgs = s.memberships.length > 1 ? h("select", { "aria-label": "Organisation", onchange: (e) => { pick(e.target.value); draw(); } },
      s.memberships.map((m) => h("option", { value: m.tenant_id, selected: m.tenant_id === app.tenant.tenant_id }, m.name || m.tenant_id))) : h("strong", {}, app.tenant.name);
    const th = h("select", { "aria-label": "Colour theme", onchange: (e) => applyTheme(e.target.value) }, THEMES.map((t) => h("option", { value: t, selected: t === theme() }, t === "auto" ? "Theme: system" : t === "light" ? "Theme: light" : "Theme: dark")));
    clear(top, h("button", { type: "button", class: "menu-btn", "aria-controls": "side", "aria-label": "Menu", onclick: () => side.classList.toggle("open") }, "Menu"),
      orgs, h("span", { class: "who right" }, `${s.actor.email || s.actor.id} · ${app.tenant.role}`), th,
      h("button", { type: "button", onclick: async () => { try { await logout(); } catch { /* cookie is cleared by the server anyway */ } location.hash = ""; start(); } }, "Sign out"));
    return { cur, route };
  }

  let seq = 0;
  async function draw() {
    const n = ++seq;
    const { cur, route } = await chrome();
    document.title = `${cur[1]} · Obuntu Enterprise Center`;
    clear(main, h("p", { class: "muted", role: "status" }, "Loading…"));
    try {
      const mod = await cur[2]();
      if (!app.tenant.rings) { const t = await app.data.tenant(); app.tenant.rings = t.rings; }
      const el = await mod.view(app, route[1]);
      if (n !== seq) return;
      clear(main, h("h1", {}, mod.title), el);
      document.activeElement?.blur?.();
    } catch (e) {
      if (n !== seq) return;
      if (e.status === 401) return start();
      clear(main, h("h1", {}, cur[1]), banner(e.message || "Something went wrong.", "bad"));
    }
  }
  clear(root, h("a", { class: "skip", href: "#main" }, "Skip to content"), h("div", { class: "shell" }, side, h("div", {}, top, main)));
  drawNow = draw;
  draw();
}

applyTheme(theme());
start();
