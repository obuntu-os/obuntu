// Web console: sign-in, sessions, CSRF, roles, tenant isolation, rate limits, headers, assets.
import test from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { handleWeb, CSP, type WebEnv, type WebCtx } from "../src/web.ts";
import { makeWorld, newTenant, ISS, AUD, type World } from "./helpers.ts";
import { randomId } from "../src/crypto.ts";

const ORIGIN = "https://cloud.example.com";
const AUTHZ = "https://idp.example.com/authorize", TOKEN = "https://idp.example.com/token";

async function site(over: Partial<WebEnv> = {}, ctxOver: Partial<WebCtx> = {}) {
  const w = await makeWorld({ PUBLIC_URL: ORIGIN, ...over } as Partial<WebEnv>);
  let nonce = "", idTokenFor = "admin1";
  const http = async (url: string, init: RequestInit) => {
    assert.equal(url, TOKEN);
    assert.match(String(init.body), /code_verifier=/);                       // PKCE
    const tok = await w.idp.token({ sub: idTokenFor, email: `${idTokenFor}@example.com`, email_verified: true, nonce });
    return new Response(JSON.stringify({ id_token: tok }), { headers: { "content-type": "application/json" } });
  };
  const fetchJwks = async (u: string) => u.endsWith("openid-configuration") ? { authorization_endpoint: AUTHZ, token_endpoint: TOKEN } : w.idp.jwks;
  const assets = async (r: Request) => new Response(`asset ${new URL(r.url).pathname}`, { headers: { "content-type": "text/html" } });
  const web = (req: Request) => handleWeb(req, w.env as WebEnv, { fetchJwks, http, assets, now: w.clock.now, ...ctxOver } as Partial<WebCtx>);
  const get = (path: string, headers: Record<string, string> = {}) => web(new Request(ORIGIN + path, { headers }));
  /** Complete the OIDC sign-in as `sub`; returns the cookie and CSRF token. */
  async function signin(sub: string) {
    const login = await get("/console/auth/login");
    assert.equal(login.status, 302);
    const loc = new URL(login.headers.get("location")!);
    const cookie = login.headers.get("set-cookie")!.split(";")[0];
    nonce = loc.searchParams.get("nonce")!; idTokenFor = sub;
    const cb = await get(`/console/auth/callback?code=abc&state=${loc.searchParams.get("state")}`, { cookie });
    assert.equal(cb.status, 302, await cb.clone().text());
    const sess = cb.headers.getSetCookie().find((c) => c.includes("obuntu_session"))!;
    const ck = sess.split(";")[0];
    const info = await (await get("/console/api/session", { cookie: ck })).json();
    return { cookie: ck, csrf: info.csrf as string, info, setCookie: sess };
  }
  const call = (s: { cookie: string; csrf: string }, method: string, path: string, body?: unknown, extra: Record<string, string> = {}) =>
    web(new Request(ORIGIN + path, { method, body: body === undefined ? undefined : JSON.stringify(body),
      headers: { cookie: s.cookie, "x-csrf-token": s.csrf, "content-type": "application/json", origin: ORIGIN, "sec-fetch-site": "same-origin", ...extra } }));
  return { w, web, get, signin, call };
}
async function addAdmin(w: World, tenant: string, sub: string, role: string) {
  await w.db.prepare("INSERT INTO admins (id, tenant_id, issuer, sub, email, role, created_at) VALUES (?,?,?,?,?,?,?)")
    .bind(randomId(), tenant, ISS, sub, `${sub}@example.com`, role, Date.now()).run();
}

test("OIDC sign-in: PKCE redirect, tight state, session cookie flags, hashed at rest", async () => {
  const s = await site();
  const t = await newTenant(s.w, "Example Ltd", "admin1");
  const login = await s.get("/console/auth/login");
  const loc = new URL(login.headers.get("location")!);
  assert.equal(loc.origin + loc.pathname, AUTHZ);
  assert.equal(loc.searchParams.get("code_challenge_method"), "S256");
  assert.equal(loc.searchParams.get("client_id"), AUD);
  assert.equal(loc.searchParams.get("redirect_uri"), ORIGIN + "/console/auth/callback");
  const loginCookie = login.headers.get("set-cookie")!;
  assert.match(loginCookie, /^__Host-obuntu_login=.*HttpOnly.*Secure/);
  // wrong state and a callback without the login cookie are refused
  const bad = await s.get("/console/auth/callback?code=abc&state=nope", { cookie: loginCookie.split(";")[0] });
  assert.equal(bad.status, 400);
  assert.equal((await s.get("/console/auth/callback?code=abc&state=x")).status, 400);

  const me = await s.signin("admin1");
  assert.match(me.setCookie, /^__Host-obuntu_session=[^;]+; Path=\/; HttpOnly; SameSite=Strict; Max-Age=\d+; Secure$/);
  assert.equal(me.info.memberships[0].tenant_id, t.id);
  assert.equal(me.info.memberships[0].role, "owner");
  assert.equal(me.info.memberships[0].caps["admins.manage"], true);
  const id = me.cookie.split("=")[1];
  const rows = s.w.db.raw.prepare("SELECT * FROM sessions").all() as Record<string, unknown>[];
  assert.equal(rows.length, 1);
  assert.ok(!JSON.stringify(rows).includes(id), "the cookie value is never stored, only its hash");
  const audit = s.w.db.raw.prepare("SELECT action FROM audit WHERE tenant_id=?").all(t.id) as { action: string }[];
  assert.ok(audit.some((a) => a.action === "console.signin"));
});

test("no session: the console API and the admin API refuse; logout ends the session", async () => {
  const s = await site();
  await newTenant(s.w, "Example Ltd", "admin1");
  assert.equal((await s.get("/console/api/policy/schema")).status, 401);
  const r = await s.get("/v1/devices");
  assert.equal(r.status, 401);
  const me = await s.signin("admin1");
  assert.equal((await s.call(me, "GET", "/v1/devices")).status, 200);
  assert.equal((await s.call(me, "POST", "/console/auth/logout", {})).status, 200);
  assert.equal((await s.call(me, "GET", "/v1/devices")).status, 401);
  assert.equal(s.w.db.raw.prepare("SELECT count(*) n FROM sessions").get()!.n, 0);
});

test("CSRF: state-changing requests need the token and a same-origin browser", async () => {
  const s = await site();
  await newTenant(s.w, "Example Ltd", "admin1");
  const me = await s.signin("admin1");
  const put = (extra: Record<string, string>, csrf = me.csrf) => s.web(new Request(ORIGIN + "/v1/tenant/rings", { method: "PUT", body: JSON.stringify({ rings: { standard: 0, slow: 24 } }),
    headers: { cookie: me.cookie, "content-type": "application/json", ...(csrf ? { "x-csrf-token": csrf } : {}), ...extra } }));
  assert.equal((await put({}, "")).status, 403, "no token");
  assert.equal((await put({}, "wrong")).status, 403, "wrong token");
  assert.equal((await put({ "sec-fetch-site": "cross-site" })).status, 403, "cross-site");
  assert.equal((await put({ origin: "https://evil.example" })).status, 403, "foreign origin");
  assert.equal((await put({ origin: ORIGIN, "sec-fetch-site": "same-origin" })).status, 200);
  // GET with a cookie never changes anything and needs no token
  assert.equal((await s.get("/v1/tenant", { cookie: me.cookie })).status, 200);
});

test("roles are enforced on the server for browser sessions (auditor, helpdesk, admin, owner)", async () => {
  const s = await site();
  const t = await newTenant(s.w, "Example Ltd", "owner1");
  for (const [sub, role] of [["aud1", "auditor"], ["help1", "helpdesk"], ["adm1", "admin"]]) await addAdmin(s.w, t.id, sub, role);
  const aud = await s.signin("aud1"), help = await s.signin("help1"), adm = await s.signin("adm1"), own = await s.signin("owner1");
  const doc = { description: "x", settings: { firewall: { enabled: true } } };
  const publish = (who: typeof aud) => s.call(who, "POST", "/v1/policy", doc);
  assert.equal((await publish(aud)).status, 403);
  assert.equal((await publish(help)).status, 403);
  assert.notEqual((await publish(adm)).status, 403);
  assert.equal((await s.call(aud, "GET", "/v1/audit")).status, 200);
  assert.equal((await s.call(help, "GET", "/v1/audit")).status, 403);
  assert.equal((await s.call(help, "POST", "/v1/join-codes", {})).status, 201);
  assert.equal((await s.call(aud, "POST", "/v1/join-codes", {})).status, 403);
  assert.equal((await s.call(adm, "POST", "/v1/admins", { email: "n@example.com", role: "auditor" })).status, 403, "only the owner manages administrators");
  assert.equal((await s.call(own, "POST", "/v1/admins", { email: "n@example.com", role: "auditor" })).status, 201);
  // what the browser is told matches the server table
  assert.equal(aud.info.memberships[0].caps["policy.publish"], false);
  assert.equal(help.info.memberships[0].caps["device.lock"], true);
  assert.equal(help.info.memberships[0].caps["policy.read"], false);
  // a role change takes effect on the next request, without signing in again
  s.w.db.raw.prepare("UPDATE admins SET role='auditor' WHERE sub='adm1'").run();
  assert.equal((await publish(adm)).status, 403);
});

test("tenant isolation: a session sees only its own organisations; the header cannot widen it", async () => {
  const s = await site();
  const a = await newTenant(s.w, "Org A", "owner-a"), b = await newTenant(s.w, "Org B", "owner-b");
  const meA = await s.signin("owner-a");
  assert.deepEqual(meA.info.memberships.map((m: { tenant_id: string }) => m.tenant_id), [a.id]);
  assert.equal((await s.call(meA, "GET", "/v1/devices", undefined, { "x-obuntu-tenant": b.id })).status, 403);
  assert.equal((await s.call(meA, "POST", "/console/api/policy/plan", { settings: { firewall: { enabled: true } } }, { "x-obuntu-tenant": b.id })).status, 403);
  assert.equal((await s.call(meA, "GET", "/console/api/export?format=csv", undefined, { "x-obuntu-tenant": b.id })).status, 403);
  assert.equal((await s.call(meA, "GET", "/v1/devices", undefined, { "x-obuntu-tenant": a.id })).status, 200);
});

test("remote actions from the browser need the computer's name typed; the raw route is closed to cookies", async () => {
  const s = await site();
  const t = await newTenant(s.w, "Example Ltd", "owner1");
  await addAdmin(s.w, t.id, "aud1", "auditor"); await addAdmin(s.w, t.id, "help1", "helpdesk");
  const dev = randomId();
  s.w.db.raw.prepare("INSERT INTO devices (id, tenant_id, hostname, pubkey, status, ring, groups, enrolled_at) VALUES (?,?,?,?,?,?,?,?)")
    .run(dev, t.id, "pc-001", "k", "active", "standard", "[]", Date.now());
  const help = await s.signin("help1"), aud = await s.signin("aud1");
  assert.equal((await s.call(help, "POST", `/v1/devices/${dev}/actions`, { kind: "lock" })).status, 403, "no raw action route with a cookie");
  assert.equal((await s.call(help, "POST", `/console/api/devices/${dev}/actions`, { kind: "lock", confirm: "wrong" })).status, 400);
  assert.equal((await s.call(aud, "POST", `/console/api/devices/${dev}/actions`, { kind: "lock", confirm: "pc-001" })).status, 403);
  const ok = await s.call(help, "POST", `/console/api/devices/${dev}/actions`, { kind: "lock", confirm: "pc-001" });
  assert.equal(ok.status < 300, true, await ok.text());
  assert.equal((await s.call(help, "POST", `/console/api/devices/${dev}/actions`, { kind: "wipe_request", confirm: "pc-001" })).status, 403, "wipe request is admin only");
});

test("policy plan: [permissions] is valid, errors come back, nothing is published", async () => {
  const s = await site();
  await newTenant(s.w, "Example Ltd", "owner1");
  const me = await s.signin("owner1");
  const schema = await (await s.call(me, "GET", "/console/api/policy/schema")).json();
  assert.ok(schema.sections.some((x: { id: string }) => x.id === "permissions"));
  const ok = await (await s.call(me, "POST", "/console/api/policy/plan", { settings: { permissions: { groups: { admin: "Obuntu Admins" }, roles: { helpdesk: { sudo: "approved", camera: false } } } } })).json();
  assert.equal(ok.valid, true, JSON.stringify(ok.errors));
  const bad = await (await s.call(me, "POST", "/console/api/policy/plan", { settings: { permissions: { groups: { root: "Obuntu Admins" } } } })).json();
  assert.equal(bad.valid, false);
  assert.equal(s.w.db.raw.prepare("SELECT count(*) n FROM policies").get()!.n, 0);
});

test("directory sign-in: role from groups, refreshed each time; rate limited; same-origin only", async () => {
  const users: Record<string, { groups: string[]; pw: string }> = { alice: { groups: ["Domain Admins"], pw: "pw-a" }, bob: { groups: ["Obuntu Console Auditors"], pw: "pw-b" }, eve: { groups: ["Users"], pw: "pw-e" } };
  const dirAuth = async (u: string, p: string) => users[u]?.pw === p ? { username: u, email: `${u}@corp.example`, groups: users[u].groups } : null;
  const s = await site({ DIRECTORY_REALM: "CORP.EXAMPLE" } as Partial<WebEnv>, { dirAuth });
  await newTenant(s.w, "Example Ltd", "seed");
  const post = (u: string, p: string, extra: Record<string, string> = {}) => s.web(new Request(ORIGIN + "/console/auth/directory", { method: "POST", body: JSON.stringify({ username: u, password: p }),
    headers: { "content-type": "application/json", origin: ORIGIN, "sec-fetch-site": "same-origin", "cf-connecting-ip": "203.0.113.9", ...extra } }));
  assert.equal((await post("alice", "pw-a", { origin: "https://evil.example" })).status, 403);
  assert.equal((await post("eve", "pw-e")).status, 403, "not in a console group");
  assert.equal((await post("alice", "nope")).status, 401);
  const r = await post("bob", "pw-b");
  assert.equal(r.status, 200);
  const ck = r.headers.get("set-cookie")!.split(";")[0];
  const info = await (await s.get("/console/api/session", { cookie: ck })).json();
  assert.equal(info.memberships[0].role, "auditor");
  assert.equal(info.via, "directory");
  assert.equal((await post("alice", "pw-a")).status, 200);
  for (let i = 0; i < 5; i++) await post("carol", "x");
  assert.equal((await post("carol", "x")).status, 429);
});

test("every response carries the strict CSP and security headers; assets are same-origin only", async () => {
  const s = await site();
  for (const p of ["/", "/assets/app.js", "/healthz", "/v1/devices", "/console/api/session"]) {
    const r = await s.get(p);
    assert.equal(r.headers.get("content-security-policy"), CSP, p);
    assert.equal(r.headers.get("x-content-type-options"), "nosniff");
    assert.equal(r.headers.get("x-frame-options"), "DENY");
    assert.equal(r.headers.get("referrer-policy"), "no-referrer");
    assert.match(r.headers.get("strict-transport-security") ?? "", /max-age/);
  }
  assert.doesNotMatch(CSP, /unsafe|\*|https?:/);
  assert.equal((await s.web(new Request(ORIGIN + "/", { method: "POST" }))).status, 405);
  assert.equal((await s.get("/console/api/nothing", {})).status, 401);
});

test("console files: no external URLs, no inline handlers, no innerHTML, nothing stored in localStorage", () => {
  const root = `${import.meta.dirname}/../console/public`;
  const walk = (d: string): string[] => readdirSync(d).flatMap((n) => (statSync(`${d}/${n}`).isDirectory() ? walk(`${d}/${n}`) : [`${d}/${n}`]));
  const files = walk(root).filter((f) => /\.(js|css|html|svg)$/.test(f));
  assert.ok(files.length > 15);
  for (const f of files) {
    const t = readFileSync(f, "utf8");
    const urls = [...t.matchAll(/https?:\/\/[^\s"')]+/g)].map((m) => m[0]).filter((u) => u !== "http://www.w3.org/2000/svg");
    assert.deepEqual(urls, [], `${f} references an external URL`);
    assert.doesNotMatch(t, /\binnerHTML\b|\binsertAdjacentHTML\b|\beval\(|new Function\(|document\.write|localStorage\.(get|set|remove)|\son[a-z]+=["']/, f);
    if (f.endsWith(".html")) assert.doesNotMatch(t, /<script(?![^>]*\bsrc=)|style=/, `${f} has inline script/style`);
  }
  assert.match(readFileSync(`${root}/_headers`, "utf8"), /script-src 'self'/);
  const wr = readFileSync(`${import.meta.dirname}/../wrangler.toml`, "utf8");
  assert.match(wr, /\[assets\][^[]*directory = "console\/public"/s);
  assert.match(wr, /^main = "src\/worker.ts"/m);
  assert.doesNotMatch(wr, /^\s*(account_id|zone_id)\s*=/m);
});
