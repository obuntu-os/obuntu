// Renders the real console (assets/app.js and every view) against the real Worker code with fixture data,
// using a tiny DOM stand-in. Checks: all 11 sections draw, no error banners, role-aware controls, XSS-safe text.
import test from "node:test";
import assert from "node:assert/strict";
import { handleWeb, type WebEnv, type WebCtx } from "../src/web.ts";
import { makeWorld, newTenant, ISS } from "./helpers.ts";
import { randomId } from "../src/crypto.ts";

const ORIGIN = "https://cloud.example.com";

class TextNode { data: string; constructor(d: string) { this.data = d; } get textContent() { return this.data; } }
class El {
  children: (El | TextNode)[] = []; attrs: Record<string, string> = {}; listeners: Record<string, ((e: unknown) => unknown)[]> = {};
  className = ""; _v = ""; checked = false; disabled = false; selected = false; open = false; parent: El | null = null;
  style = { setProperty: (_n: string, _v: string) => {} };
  classList = { add: (c: string) => { this.className = `${this.className} ${c}`.trim(); }, remove: (c: string) => { this.className = this.className.split(" ").filter((x) => x !== c).join(" "); },
    toggle: (c: string) => { this.className.split(" ").includes(c) ? this.classList.remove(c) : this.classList.add(c); } };
  dataset: Record<string, string> = {};
  tag: string;
  get value(): string {
    if (this.tag !== "select") return this._v;
    const opts = this.find((e) => e.tag === "option");
    return (opts.find((o) => o.selected) ?? opts[0])?._v ?? "";
  }
  set value(v: string) { this._v = v; }
  constructor(tag: string) { this.tag = tag; }
  appendChild(c: El | TextNode) { if (c instanceof El) { c.parent?.removeChild(c); c.parent = this; } this.children.push(c); return c; }
  append(...k: (El | TextNode | string)[]) { for (const c of k) this.appendChild(typeof c === "string" ? new TextNode(c) : c); }
  removeChild(c: El) { this.children = this.children.filter((x) => x !== c); }
  replaceChildren() { this.children = []; }
  remove() { this.parent?.removeChild(this); }
  setAttribute(k: string, v: string) { this.attrs[k] = v; }
  addEventListener(t: string, f: (e: unknown) => unknown) { (this.listeners[t] ??= []).push(f); }
  set textContent(t: string) { this.children = [new TextNode(String(t))]; }
  get textContent(): string { return this.children.map((c) => c.textContent).join(" "); }
  querySelectorAll() { return []; } focus() {} blur() {} click() {} close() { this.open = false; } showModal() { this.open = true; }
  find(pred: (e: El) => boolean): El[] { return [...(pred(this) ? [this] : []), ...this.children.flatMap((c) => (c instanceof El ? c.find(pred) : []))]; }
}

test("the whole console renders from real API data, for an owner and an auditor", async () => {
  const w = await makeWorld({ PUBLIC_URL: ORIGIN } as Partial<WebEnv>);
  const t = await newTenant(w, "Example Ltd", "owner1");
  await w.db.prepare("INSERT INTO admins (id, tenant_id, issuer, sub, email, role, created_at) VALUES (?,?,?,?,?,?,?)").bind(randomId(), t.id, ISS, "aud1", "aud1@example.com", "auditor", Date.now()).run();
  const checkin = { os_version: "Obuntu 26.04", ce_status: "pass", security_updates_pending: 0, updates_pending: 2, policy_serial: 1, checks: [{ id: "CE-04", pass: true }, { id: "CE-08", pass: false }] };
  for (const [n, host] of [[1, "pc-001"], [2, "<img src=x onerror=alert(1)>"]] as const)
    w.db.raw.prepare("INSERT INTO devices (id, tenant_id, hostname, pubkey, ring, groups, status, enrolled_at, last_seen, last_checkin) VALUES (?,?,?,?,?,?,?,?,?,?)")
      .run(`${n}`.padStart(32, "0"), t.id, host, "k", "standard", JSON.stringify(["sales"]), "active", Date.now(), Date.now(), JSON.stringify(checkin));
  const pub = await w.api("POST", "/v1/policy", t.tok, { description: "baseline", settings: { firewall: { enabled: true }, permissions: { groups: { admin: "Obuntu Admins" } } } });
  assert.equal(pub.status, 201, JSON.stringify(pub.data));

  let nonce = "", who = "owner1";
  const http = async () => new Response(JSON.stringify({ id_token: await w.idp.token({ sub: who, email: `${who}@example.com`, email_verified: true, nonce }) }));
  const fetchJwks = async (u: string) => u.endsWith("openid-configuration") ? { authorization_endpoint: "https://idp.example.com/a", token_endpoint: "https://idp.example.com/t" } : w.idp.jwks;
  const web = (req: Request) => handleWeb(req, w.env as WebEnv, { fetchJwks, http, now: w.clock.now } as Partial<WebCtx>);
  async function cookieFor(sub: string) {
    who = sub;
    const l = await web(new Request(ORIGIN + "/console/auth/login"));
    const loc = new URL(l.headers.get("location")!); nonce = loc.searchParams.get("nonce")!;
    const cb = await web(new Request(`${ORIGIN}/console/auth/callback?code=c&state=${loc.searchParams.get("state")}`, { headers: { cookie: l.headers.get("set-cookie")!.split(";")[0] } }));
    return cb.headers.getSetCookie().find((c) => c.includes("session"))!.split(";")[0];
  }

  for (const [sub, role] of [["owner1", "owner"], ["aud1", "auditor"]]) {
    const cookie = await cookieFor(sub);
    // browser globals
    const g = globalThis as Record<string, unknown>;
    const root = new El("div"), body = new El("body"), listeners: Record<string, (() => unknown)[]> = {};
    const loc = { hash: "", search: "" };
    Object.assign(g, {
      document: { getElementById: () => root, createElement: (t: string) => new El(t), createTextNode: (s: string) => new TextNode(s), body, title: "", documentElement: new El("html"),
        querySelectorAll: () => [], activeElement: null },
      location: loc, sessionStorage: { getItem: () => null, setItem: () => {} }, addEventListener: (t: string, f: () => unknown) => { (listeners[t] ??= []).push(f); },
      fetch: async (path: string, init: RequestInit = {}) => web(new Request(ORIGIN + path, { ...init, headers: { ...(init.headers as object), cookie, origin: ORIGIN, "sec-fetch-site": "same-origin" } })),
    });
    const mod = await import(`../console/public/assets/app.js?${role}`);
    const settle = async () => { for (let i = 0; i < 40; i++) await new Promise((r) => setTimeout(r, 5)); };
    await settle();
    const text = () => root.textContent.replace(/\s+/g, " ");
    assert.match(text(), /Enterprise Center/, role);
    assert.match(text(), new RegExp(`${sub}@example.com . ${role}`), "shows who and which role");
    const nav = root.find((e) => e.tag === "a" && e.attrs.href?.startsWith("#/") && e.parent?.tag === "li");
    assert.equal(nav.length, 11, "eleven sections in the navigation");
    assert.equal(mod.NAV.length, 11);
    for (const [id, label] of mod.NAV as [string, string][]) {
      loc.hash = `#/${id}`;
      for (const f of listeners.hashchange ?? []) await f();
      await settle();
      const main = root.find((e) => e.attrs.id === "main")[0];
      assert.ok(main, `${id}: main exists`);
      assert.equal(root.find((e) => e.className.includes("banner") && e.className.includes("bad")).length, 0, `${role}/${id}: error banner: ${root.find((e) => e.className.includes("banner"))[0]?.textContent}`);
      assert.ok(main.textContent.length > 20, `${role}/${id} (${label}) rendered`);
      assert.ok(!/undefined|\[object/.test(main.textContent), `${role}/${id}: stray undefined/object: ${main.textContent.slice(0, 300)}`);
      // the hostile hostname is only ever text, never a node
      assert.equal(root.find((e) => e.tag === "img" && e.attrs.src === "x").length, 0);
      if (id === "devices") assert.match(main.textContent, /<img src=x onerror=alert\(1\)>/);
      if (id === "policy") assert.equal(/can read policies but not publish/.test(main.textContent), role !== "owner", `${role}: read-only notice`);
    }
    loc.hash = "#/policy"; for (const f of listeners.hashchange ?? []) await f(); await settle();
    assert.match(text(), /Administrator/, "permissions editor shows the three roles");
    assert.match(text(), /Approved help-desk actions/);
    assert.match(text(), /Install and remove apps/);
    loc.hash = "#/policy/groups"; for (const f of listeners.hashchange ?? []) await f(); await settle();
    assert.match(text(), /Permissions per group|Group Computers/);
    loc.hash = "#/support"; for (const f of listeners.hashchange ?? []) await f(); await settle();
    assert.equal(/Lock the screen/.test(text()), role === "owner");
  }
});

test("permissions editor: round-trips a policy and only writes what differs from the defaults", async () => {
  const { buildEditor } = await import("../console/public/assets/policy-editor.js");
  const { POLICY_SCHEMA, PERM, checkSection } = await import("../src/policy-schema.ts");
  const sections = POLICY_SCHEMA.filter((x) => x.id === "permissions").map((x) => ({ ...x, catalog: PERM }));
  Object.assign(globalThis, { document: { createElement: (t: string) => new El(t), createTextNode: (s: string) => new TextNode(s) } });
  const none = buildEditor(sections, {});
  assert.deepEqual(none.settings(), {}, "nothing included, nothing written");
  const cur = { groups: { admin: "Obuntu Admins" }, members: { helpdesk: ["sam"] }, roles: { helpdesk: { camera: false, sudo: "none" }, user: { usb_storage: false } },
    helpdesk_actions: ["diagnostics"], ssh_login_groups: ["Obuntu Admins"], ssh_keep_local_admins: false };
  const ed = buildEditor(sections, { permissions: cur });
  assert.deepEqual(ed.settings().permissions, cur);
  assert.deepEqual(checkSection(sections[0], ed.settings().permissions).errors, []);
  const boxes = ed.el.find((e) => e.tag === "input" && e.attrs["aria-label"] === "User: Use the camera");
  assert.equal(boxes.length, 1);
  boxes[0].checked = false;
  assert.deepEqual(ed.settings().permissions.roles.user, { usb_storage: false, camera: false });
});
