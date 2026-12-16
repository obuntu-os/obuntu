// Web console layer: the Worker entry (and the self-hosted Node server) call handleWeb(). It adds
// everything a BROWSER needs on top of the bearer-token API in index.ts, without changing it:
//   * OIDC sign-in (authorization code + PKCE), Cloudflare Access sign-in, optional directory password sign-in
//   * server-side sessions (random id in an HttpOnly cookie; only its hash is stored), CSRF tokens
//   * security headers + a strict CSP on every response, per-IP / per-session rate limits
//   * a few console-only routes: session, policy schema, policy plan (dry run + diff), typed-confirmation
//     remote actions, audited export
// Every /v1 route still checks the admin's role itself (roles.ts); nothing here grants access.
import { b64, minisignFingerprint, randomBytes, randomId, sha256hex, timingSafeEqual, unb64url, utf8, fromUtf8 } from "./crypto.ts";
import { adminAuth } from "./admin.ts";
import { handle } from "./index.ts";
import { issuers, verifyToken, type IssuerCfg } from "./oidc.ts";
import { CAPS, can, require_ } from "./roles.ts";
import { checkSection, PERM, POLICY_SCHEMA } from "./policy-schema.ts";
import { loadTenant, SECTIONS } from "./policy.ts";
import { HttpError, type Actor, type Ctx, type Env, type Role } from "./types.ts";
import { audit, iso, json, parseJsonCol, readJson, targeted } from "./util.ts";

export interface DirectoryUser { username: string; email?: string; groups: string[] }
export interface WebEnv extends Env {
  ASSETS?: { fetch(req: Request): Promise<Response> };
  OIDC_CLIENT_SECRET?: string;            // wrangler secret, only for providers that need a client secret
  CONSOLE_ISSUER?: string;                // which OIDC_ISSUERS entry the browser sign-in uses (default: the first)
  DIRECTORY_REALM?: string;               // self-hosted: sign in with a directory password
  DIRECTORY_ROLES?: string;               // JSON {"owner":["Domain Admins"],"admin":[...],"helpdesk":[...],"auditor":[...]}
  DIRECTORY_TENANT?: string;
}
export interface WebCtx extends Ctx {
  env: WebEnv;
  http: (url: string, init: RequestInit) => Promise<Response>;
  dirAuth?: (username: string, password: string) => Promise<DirectoryUser | null>;
  assets?: (req: Request) => Promise<Response>;
  actor?: Actor;
}

export const CSP = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; font-src 'self'; " +
  "connect-src 'self'; manifest-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";
const SESSION_MS = 12 * 3_600_000, IDLE_MS = 2 * 3_600_000;
const UNSAFE = new Set(["POST", "PUT", "PATCH", "DELETE"]);

export function secure(res: Response, https: boolean): Response {
  const h = new Headers(res.headers);
  h.set("content-security-policy", CSP);
  h.set("x-content-type-options", "nosniff");
  h.set("x-frame-options", "DENY");
  h.set("referrer-policy", "no-referrer");
  h.set("cross-origin-opener-policy", "same-origin");
  h.set("cross-origin-resource-policy", "same-origin");
  h.set("permissions-policy", "camera=(), microphone=(), geolocation=(), payment=(), usb=()");
  if (https) h.set("strict-transport-security", "max-age=31536000; includeSubDomains");
  return new Response(res.body, { status: res.status, statusText: res.statusText, headers: h });
}

// ---- small helpers ----
const jwksCache = new Map<string, { at: number; v: unknown }>();
export async function fetchJsonCached(uri: string, http: WebCtx["http"]): Promise<unknown> {
  const hit = jwksCache.get(uri);
  if (hit && Date.now() - hit.at < 10 * 60_000) return hit.v;
  const r = await http(uri, { headers: { accept: "application/json" } });
  if (!r.ok) throw new HttpError(502, "idp_unavailable");
  const v = await r.json();
  jwksCache.set(uri, { at: Date.now(), v });
  return v;
}
const b64u = (b: Uint8Array) => b64(b).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
const rnd = (n = 32) => b64u(randomBytes(n));
const eq = (a: string, b: string) => timingSafeEqual(utf8(a), utf8(b));

function cookies(req: Request): Record<string, string> {
  const out: Record<string, string> = {};
  for (const part of (req.headers.get("cookie") ?? "").split(";")) {
    const i = part.indexOf("=");
    if (i > 0) out[part.slice(0, i).trim()] = part.slice(i + 1).trim();
  }
  return out;
}
function publicBase(ctx: WebCtx, req: Request): URL {
  try { if (ctx.env.PUBLIC_URL) return new URL(ctx.env.PUBLIC_URL); } catch { /* fall back */ }
  return new URL(req.url);
}
const isHttps = (ctx: WebCtx, req: Request) => publicBase(ctx, req).protocol === "https:";
const cookieName = (https: boolean, n: string) => (https ? "__Host-" : "") + n;
function setCookie(name: string, value: string, https: boolean, maxAge: number, sameSite: "Strict" | "Lax"): string {
  return `${name}=${value}; Path=/; HttpOnly; SameSite=${sameSite}; Max-Age=${maxAge}${https ? "; Secure" : ""}`;
}
async function hmac(ctx: WebCtx, label: string, data: string): Promise<string> {
  const keyBytes = utf8(await sha256hex(`${ctx.env.MASTER_KEY}|obuntu-console|${label}`));
  const k = await crypto.subtle.importKey("raw", keyBytes, { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  return b64u(new Uint8Array(await crypto.subtle.sign("HMAC", k, utf8(data))));
}
function redirect(to: string, cookiesOut: string[] = []): Response {
  const h = new Headers({ location: to, "cache-control": "no-store" });
  for (const c of cookiesOut) h.append("set-cookie", c);
  return new Response(null, { status: 302, headers: h });
}

// ---- rate limit (fixed window, stored with the data so it works across Worker instances) ----
export async function rateLimit(ctx: WebCtx, key: string, limit: number, seconds: number): Promise<void> {
  const win = Math.floor(ctx.now / (seconds * 1000));
  const r = await ctx.env.DB.prepare("INSERT INTO rate_limits (k, win, n, at) VALUES (?,?,1,?) ON CONFLICT(k, win) DO UPDATE SET n = n + 1, at = excluded.at RETURNING n")
    .bind(key, win, ctx.now).first<{ n: number }>();
  if ((r?.n ?? 1) > limit) throw new HttpError(429, "rate_limited", "too many requests: wait a minute and try again");
  if (Math.random() < 0.02) await ctx.env.DB.prepare("DELETE FROM rate_limits WHERE at < ?").bind(ctx.now - 86_400_000).run().catch(() => {});
}

// ---- sessions ----
interface Session { idHash: string; actor: Actor; csrf: string; via: string; expires: number }
async function createSession(ctx: WebCtx, req: Request, actor: Actor, via: string): Promise<{ cookie: string; csrf: string }> {
  const id = rnd(), csrf = rnd(24);
  await ctx.env.DB.prepare("DELETE FROM sessions WHERE expires_at < ?").bind(ctx.now).run();
  await ctx.env.DB.prepare("INSERT INTO sessions (id_hash, issuer, sub, email, csrf, via, created_at, expires_at, last_seen) VALUES (?,?,?,?,?,?,?,?,?)")
    .bind(await sha256hex(id), actor.issuer, actor.sub, actor.email, csrf, via, ctx.now, ctx.now + SESSION_MS, ctx.now).run();
  const https = isHttps(ctx, req);
  const { memberships } = await adminAuth({ ...ctx, actor } as Ctx, req);
  for (const m of memberships) await audit(ctx, m.tenant_id, actor.email || actor.sub, "console.signin", via);
  return { cookie: setCookie(cookieName(https, "obuntu_session"), id, https, SESSION_MS / 1000, "Strict"), csrf };
}
async function sessionOf(ctx: WebCtx, req: Request): Promise<Session | null> {
  const id = cookies(req)[cookieName(isHttps(ctx, req), "obuntu_session")];
  if (!id || id.length > 80) return null;
  const idHash = await sha256hex(id);
  const r = await ctx.env.DB.prepare("SELECT issuer, sub, email, csrf, via, expires_at, last_seen FROM sessions WHERE id_hash=?")
    .bind(idHash).first<{ issuer: string; sub: string; email: string; csrf: string; via: string; expires_at: number; last_seen: number }>();
  if (!r || r.expires_at < ctx.now || ctx.now - r.last_seen > IDLE_MS) {
    if (r) await ctx.env.DB.prepare("DELETE FROM sessions WHERE id_hash=?").bind(idHash).run();
    return null;
  }
  if (ctx.now - r.last_seen > 60_000) await ctx.env.DB.prepare("UPDATE sessions SET last_seen=? WHERE id_hash=?").bind(ctx.now, idHash).run();
  return { idHash, actor: { issuer: r.issuer, sub: r.sub, email: r.email }, csrf: r.csrf, via: r.via, expires: r.expires_at };
}

/** CSRF for requests that ride on the browser's cookie: same origin, and the per-session token. */
function csrfOk(ctx: WebCtx, req: Request, sess: Session): void {
  const site = req.headers.get("sec-fetch-site");
  if (site && site !== "same-origin" && site !== "none") throw new HttpError(403, "csrf", "cross-site request refused");
  const origin = req.headers.get("origin");
  if (origin) {
    const ok = new Set([new URL(req.url).origin, publicBase(ctx, req).origin]);
    if (!ok.has(origin)) throw new HttpError(403, "csrf", "cross-origin request refused");
  }
  if (!eq(req.headers.get("x-csrf-token") ?? "", sess.csrf)) throw new HttpError(403, "csrf", "missing or wrong CSRF token: reload the page");
}
function sameOriginOnly(ctx: WebCtx, req: Request) {            // sign-in forms have no session yet
  const site = req.headers.get("sec-fetch-site"), origin = req.headers.get("origin");
  const ok = new Set([new URL(req.url).origin, publicBase(ctx, req).origin]);
  if ((site && site !== "same-origin") || !origin || !ok.has(origin)) throw new HttpError(403, "csrf", "cross-origin request refused");
}

// ---- OIDC browser sign-in (authorization code + PKCE) ----
function consoleIssuer(env: WebEnv): IssuerCfg | null {
  const all = issuers(env);
  return (env.CONSOLE_ISSUER ? all.find((i) => i.issuer === env.CONSOLE_ISSUER) : all[0]) ?? null;
}
async function discover(ctx: WebCtx, cfg: IssuerCfg): Promise<{ authorization_endpoint: string; token_endpoint: string }> {
  const d = (await ctx.fetchJwks(`${cfg.issuer.replace(/\/$/, "")}/.well-known/openid-configuration`)) as Record<string, unknown>;
  const ok = (u: unknown): u is string => typeof u === "string" && /^https:\/\/|^http:\/\/(127\.0\.0\.1|localhost)[:/]/.test(u);
  if (!ok(d.authorization_endpoint) || !ok(d.token_endpoint)) throw new HttpError(502, "idp_unavailable", "the identity provider's endpoints are not usable");
  return { authorization_endpoint: d.authorization_endpoint, token_endpoint: d.token_endpoint };
}
async function oidcLogin(ctx: WebCtx, req: Request): Promise<Response> {
  const cfg = consoleIssuer(ctx.env);
  if (!cfg) throw new HttpError(404, "oidc_not_configured");
  const base = publicBase(ctx, req), https = isHttps(ctx, req);
  const disc = await discover(ctx, cfg);
  const state = rnd(), nonce = rnd(), verifier = rnd(48);
  const challenge = b64u(new Uint8Array(await crypto.subtle.digest("SHA-256", utf8(verifier))));
  const u = new URL(disc.authorization_endpoint);
  for (const [k, v] of Object.entries({ response_type: "code", client_id: cfg.audience, redirect_uri: `${base.origin}/console/auth/callback`,
    scope: "openid email profile", state, nonce, code_challenge: challenge, code_challenge_method: "S256" })) u.searchParams.set(k, v);
  const payload = b64u(utf8(JSON.stringify({ state, nonce, verifier, exp: ctx.now + 10 * 60_000 })));
  const sig = await hmac(ctx, "login", payload);
  return redirect(u.toString(), [setCookie(cookieName(https, "obuntu_login"), `${payload}.${sig}`, https, 600, "Lax")]);
}
async function oidcCallback(ctx: WebCtx, req: Request): Promise<Response> {
  const cfg = consoleIssuer(ctx.env);
  if (!cfg) throw new HttpError(404, "oidc_not_configured");
  const https = isHttps(ctx, req), url = new URL(req.url);
  const raw = cookies(req)[cookieName(https, "obuntu_login")] ?? "";
  const [payload, sig] = raw.split(".");
  const clear = setCookie(cookieName(https, "obuntu_login"), "", https, 0, "Lax");
  if (!payload || !sig || !eq(sig, await hmac(ctx, "login", payload))) throw new HttpError(400, "bad_login", "start the sign-in again");
  const st = JSON.parse(fromUtf8(unb64url(payload))) as { state: string; nonce: string; verifier: string; exp: number };
  if (st.exp < ctx.now || !eq(url.searchParams.get("state") ?? "", st.state)) throw new HttpError(400, "bad_login", "the sign-in expired: start again");
  const code = url.searchParams.get("code");
  if (url.searchParams.get("error") || !code) throw new HttpError(401, "sign_in_refused", "the identity provider refused the sign-in");
  const disc = await discover(ctx, cfg);
  const form = new URLSearchParams({ grant_type: "authorization_code", code, client_id: cfg.audience, code_verifier: st.verifier,
    redirect_uri: `${publicBase(ctx, req).origin}/console/auth/callback` });
  if (ctx.env.OIDC_CLIENT_SECRET) form.set("client_secret", ctx.env.OIDC_CLIENT_SECRET);
  const r = await ctx.http(disc.token_endpoint, { method: "POST", headers: { "content-type": "application/x-www-form-urlencoded", accept: "application/json" }, body: form.toString() });
  if (!r.ok) throw new HttpError(401, "sign_in_refused", "the identity provider did not accept the sign-in");
  const idToken = ((await r.json()) as { id_token?: string }).id_token;
  if (!idToken) throw new HttpError(401, "sign_in_refused", "no ID token");
  const actor = await verifyToken(idToken, ctx);
  const claims = JSON.parse(fromUtf8(unb64url(idToken.split(".")[1]))) as { nonce?: string };
  if (!claims.nonce || !eq(claims.nonce, st.nonce)) throw new HttpError(401, "sign_in_refused", "nonce mismatch");
  const s = await createSession(ctx, req, actor, "oidc");
  return redirect("/", [s.cookie, clear]);
}

// ---- directory password sign-in (self-hosted) ----
const ROLE_ORDER: Role[] = ["owner", "admin", "helpdesk", "auditor"];
async function directorySignin(ctx: WebCtx, req: Request, peer: string): Promise<Response> {
  if (!ctx.dirAuth || !ctx.env.DIRECTORY_REALM) throw new HttpError(404, "directory_not_configured");
  sameOriginOnly(ctx, req);
  const b = await readJson(req, 4096);
  const user = typeof b.username === "string" ? b.username.trim() : "", pass = typeof b.password === "string" ? b.password : "";
  if (!/^[A-Za-z0-9._-]{1,64}(@[A-Za-z0-9.-]{1,120})?$/.test(user) || !pass || pass.length > 256) throw new HttpError(400, "bad_field", "user name or password is not valid");
  await rateLimit(ctx, `dir:${peer}:${user.toLowerCase()}`, 5, 600);
  await rateLimit(ctx, `dir:${peer}`, 30, 600);
  const found = await ctx.dirAuth(user, pass);
  if (!found) throw new HttpError(401, "bad_credentials", "wrong user name or password");
  const map = parseJsonCol<Record<string, string[]>>(ctx.env.DIRECTORY_ROLES, { owner: ["Domain Admins"], admin: ["Obuntu Console Admins"], helpdesk: ["Obuntu Console Helpdesk"], auditor: ["Obuntu Console Auditors"] });
  const mine = new Set(found.groups.map((g) => g.toLowerCase()));
  const role = ROLE_ORDER.find((r) => (map[r] ?? []).some((g) => mine.has(g.toLowerCase())));
  if (!role) throw new HttpError(403, "not_an_admin", "this account is not in an Obuntu console group");
  const t = ctx.env.DIRECTORY_TENANT
    ? await ctx.env.DB.prepare("SELECT id FROM tenants WHERE id=?").bind(ctx.env.DIRECTORY_TENANT).first<{ id: string }>()
    : await ctx.env.DB.prepare("SELECT id FROM tenants ORDER BY created_at LIMIT 1").first<{ id: string }>();
  if (!t) throw new HttpError(409, "no_tenant", "run: obuntu-enterprise console setup");
  const actor: Actor = { issuer: `directory:${ctx.env.DIRECTORY_REALM}`, sub: found.username.toLowerCase(), email: found.email ?? "" };
  // the directory is the source of truth for the role: refreshed at every sign-in
  const row = await ctx.env.DB.prepare("SELECT id FROM admins WHERE tenant_id=? AND issuer=? AND sub=?").bind(t.id, actor.issuer, actor.sub).first<{ id: string }>();
  if (row) await ctx.env.DB.prepare("UPDATE admins SET role=?, email=? WHERE id=?").bind(role, actor.email, row.id).run();
  else await ctx.env.DB.prepare("INSERT INTO admins (id, tenant_id, issuer, sub, email, role, created_at) VALUES (?,?,?,?,?,?,?)")
    .bind(randomId(), t.id, actor.issuer, actor.sub, actor.email, role, ctx.now).run();
  const s = await createSession(ctx, req, actor, "directory");
  return json({ ok: true, csrf: s.csrf }, 200, { "set-cookie": s.cookie });
}

// ---- console API ----
async function sessionInfo(ctx: WebCtx, req: Request, sess: Session): Promise<Response> {
  const { memberships } = await adminAuth({ ...ctx, actor: sess.actor } as Ctx, req);
  if (!memberships.length) throw new HttpError(403, "not_an_admin", "this account is not an administrator of any organisation");
  const out = [];
  for (const m of memberships) {
    const t = await ctx.env.DB.prepare("SELECT name FROM tenants WHERE id=?").bind(m.tenant_id).first<{ name: string }>();
    out.push({ tenant_id: m.tenant_id, name: t?.name ?? "", role: m.role,
      caps: Object.fromEntries(Object.keys(CAPS).map((c) => [c, can(m.role, c as keyof typeof CAPS)])) });
  }
  const base = publicBase(ctx, req);
  return json({ actor: { email: sess.actor.email, id: sess.actor.sub }, csrf: sess.csrf, via: sess.via, expires_at: iso(sess.expires),
    memberships: out, server: { origin: base.origin, directory: !!ctx.env.DIRECTORY_REALM, realm: ctx.env.DIRECTORY_REALM ?? null } });
}
function loginOptions(ctx: WebCtx) {
  const c = consoleIssuer(ctx.env);
  return { oidc: c ? { name: c.name ?? c.issuer } : null, directory: ctx.env.DIRECTORY_REALM && ctx.dirAuth ? { realm: ctx.env.DIRECTORY_REALM } : null };
}

async function pickTenant(ctx: WebCtx, req: Request, cap: keyof typeof CAPS) {
  const { actor, memberships } = await adminAuth(ctx, req);
  if (!memberships.length) throw new HttpError(403, "not_an_admin");
  const want = req.headers.get("x-obuntu-tenant");
  const m = want ? memberships.find((x) => x.tenant_id === want) : memberships.length === 1 ? memberships[0] : undefined;
  if (!m) throw new HttpError(want ? 403 : 400, want ? "not_an_admin" : "tenant_required", "send X-Obuntu-Tenant: <tenant id>");
  require_(m.role, cap);
  return { actor, tenantId: m.tenant_id, label: actor.email || actor.sub, role: m.role };
}

const short = (v: unknown) => { const s = JSON.stringify(v) ?? "null"; return s.length > 160 ? s.slice(0, 157) + "..." : s; };
function diffSettings(before: Record<string, any>, after: Record<string, any>) {
  const secs = [...new Set([...Object.keys(before), ...Object.keys(after)])].sort();
  const out: { section: string; change: "added" | "removed" | "changed"; keys: { key: string; from?: string; to?: string }[] }[] = [];
  for (const s of secs) {
    const b = before[s], a = after[s];
    if (b === undefined) { out.push({ section: s, change: "added", keys: Object.entries(a).map(([k, v]) => ({ key: k, to: short(v) })) }); continue; }
    if (a === undefined) { out.push({ section: s, change: "removed", keys: Object.entries(b).map(([k, v]) => ({ key: k, from: short(v) })) }); continue; }
    const keys = [...new Set([...Object.keys(b), ...Object.keys(a)])].sort()
      .filter((k) => JSON.stringify(b[k]) !== JSON.stringify(a[k]))
      .map((k) => ({ key: k, from: b[k] === undefined ? undefined : short(b[k]), to: a[k] === undefined ? undefined : short(a[k]) }));
    if (keys.length) out.push({ section: s, change: "changed", keys });
  }
  return out;
}

export async function planPolicy(ctx: WebCtx, req: Request): Promise<Response> {
  const a = await pickTenant(ctx, req, "policy.publish");
  const b = await readJson(req, 1024 * 1024);
  const t = await loadTenant(ctx, a.tenantId);
  const errors: string[] = [], warnings: string[] = [];
  const days = b.ttl_days === undefined ? 30 : Number(b.ttl_days);
  if (!Number.isInteger(days) || days < 1 || days > 90) errors.push("The policy must stay valid for 1 to 90 days");
  const targets = Array.isArray(b.targets) ? b.targets : [];
  if (b.targets !== undefined && !Array.isArray(b.targets)) errors.push("Targets must be a list");
  for (const x of targets) if (typeof x !== "string" || !/^(all|host:[A-Za-z0-9*?.-]{1,63}|group:[A-Za-z0-9._-]{1,64})$/.test(x)) errors.push(`Target "${String(x).slice(0, 40)}" is not valid (all, group:NAME or host:NAME)`);
  if (targets.length > 64) errors.push("Too many targets");
  const settings = (b.settings && typeof b.settings === "object" && !Array.isArray(b.settings) ? b.settings : null) as Record<string, any> | null;
  if (!settings) errors.push("Settings must be an object of sections");
  else {
    if (!Object.keys(settings).length) warnings.push("This policy sets nothing: computers that receive it will have no organisation settings");
    for (const [k, v] of Object.entries(settings)) {
      if (!SECTIONS.includes(k)) { errors.push(`Unknown policy section "${k}"`); continue; }
      if (!v || typeof v !== "object" || Array.isArray(v)) { errors.push(`[${k}] must be a table of settings`); continue; }
      const sec = POLICY_SCHEMA.find((s) => s.id === k);
      if (sec) { const r = checkSection(sec, v); errors.push(...r.errors); warnings.push(...r.warnings); }
    }
  }
  // A device uses only the NEWEST bundle that targets it, so compare with the newest bundle for this same audience.
  const key = (x: string[]) => JSON.stringify([...x].sort());
  const { results: pols } = await ctx.env.DB.prepare("SELECT serial, body, targets, expires_at FROM policies WHERE tenant_id=? ORDER BY serial DESC LIMIT 100").bind(a.tenantId).all<{ serial: number; body: string; targets: string; expires_at: number }>();
  const base = pols.find((p) => key(parseJsonCol<string[]>(p.targets, [])) === key(targets as string[]));
  let before: Record<string, unknown> = {};
  if (base) { const { schema: _s, org: _o, serial: _n, issued: _i, expires: _e, targets: _t, description: _d, ...rest } = parseJsonCol<Record<string, unknown>>(base.body, {}); void [_s, _o, _n, _i, _e, _t, _d]; before = rest; }
  const diff = settings ? diffSettings(before, settings) : [];
  const rings = parseJsonCol<Record<string, number>>(t.rings, { standard: 0 });
  const { results: devs } = await ctx.env.DB.prepare("SELECT hostname, ring, groups, last_checkin FROM devices WHERE tenant_id=? AND status='active' LIMIT 5000").bind(a.tenantId).all<{ hostname: string; ring: string; groups: string }>();
  const hit = devs.filter((d) => targeted(targets as string[], d.hostname, parseJsonCol<string[]>(d.groups, [])));
  const byRing = Object.entries(rings).map(([name, hours]) => ({ ring: name, delay_hours: hours,
    devices: hit.filter((d) => d.ring === name).length, reaches_at: iso(ctx.now + hours * 3_600_000) }));
  if (!hit.length && !errors.length) warnings.push("No enrolled computer matches these targets yet");
  if (base && !diff.length && !errors.length) warnings.push(`Nothing changes compared with serial ${base.serial}`);
  const expires = iso(ctx.now + days * 86_400_000);
  const res: Record<string, unknown> = { valid: !errors.length, errors, warnings, base_serial: base?.serial ?? null, diff,
    next_serial: (t as { next_serial: number }).next_serial, expires, targets, matched_devices: hit.length, total_devices: devs.length, rings: byRing,
    signing_mode: t.signing_mode, fingerprint: await minisignFingerprint(t.signing_pub) };
  if (t.signing_mode === "byo" && settings && !errors.length) {
    const bundle = { schema: 1, org: t.name, serial: (t as { next_serial: number }).next_serial, issued: iso(ctx.now), expires, targets,
      description: typeof b.description === "string" ? b.description.slice(0, 200) : "", ...settings };
    res.bundle_to_sign = JSON.stringify(bundle);
  }
  return json(res);
}

async function deviceAction(ctx: WebCtx, req: Request, id: string, sess: Session): Promise<Response> {
  const b = await readJson(req, 1024);
  const a = await pickTenant(ctx, req, "device.lock");
  const d = await ctx.env.DB.prepare("SELECT hostname FROM devices WHERE id=? AND tenant_id=?").bind(id, a.tenantId).first<{ hostname: string }>();
  if (!d) throw new HttpError(404, "no_device");
  if (typeof b.confirm !== "string" || b.confirm !== d.hostname) throw new HttpError(400, "confirmation_required", "type the computer's name to confirm");
  void sess;
  const h = new Headers({ "content-type": "application/json" });
  if (a.tenantId) h.set("x-obuntu-tenant", a.tenantId);
  return handle(new Request(new URL(`/v1/devices/${id}/actions`, req.url), { method: "POST", headers: h, body: JSON.stringify({ kind: b.kind }) }), ctx.env, { now: ctx.now, fetchJwks: ctx.fetchJwks, actor: ctx.actor } as Partial<Ctx>);
}

async function exportCompliance(ctx: WebCtx, req: Request): Promise<Response> {
  const a = await pickTenant(ctx, req, "compliance.read");
  const u = new URL(req.url), fmt = u.searchParams.get("format") === "csv" ? "csv" : "json";
  const r = await handle(new Request(new URL(`/v1/compliance?format=${fmt}&stale_hours=${encodeURIComponent(u.searchParams.get("stale_hours") ?? "48")}`, req.url), { headers: { "x-obuntu-tenant": a.tenantId } }),
    ctx.env, { now: ctx.now, fetchJwks: ctx.fetchJwks, actor: ctx.actor } as Partial<Ctx>);
  if (r.ok) await audit(ctx, a.tenantId, a.label, "compliance.export", fmt);
  const h = new Headers(r.headers);
  h.set("content-disposition", `attachment; filename="obuntu-compliance.${fmt}"`);
  return new Response(r.body, { status: r.status, headers: h });
}

// ---- entry ----
export async function handleWeb(req: Request, env: WebEnv, over: Partial<WebCtx> = {}): Promise<Response> {
  const http = over.http ?? ((u: string, i: RequestInit) => fetch(u, i));
  const ctx: WebCtx = { env, now: Date.now(), fetchJwks: (u) => fetchJsonCached(u, http), http, ...over };
  const url = new URL(req.url), https = isHttps(ctx, req);
  const peer = req.headers.get("cf-connecting-ip") ?? "";
  try {
    const p = url.pathname;
    if (!p.startsWith("/v1/") && !p.startsWith("/console/") && p !== "/healthz") {
      if (req.method !== "GET" && req.method !== "HEAD") throw new HttpError(405, "method_not_allowed");
      const serve = ctx.assets ?? (env.ASSETS ? (r: Request) => env.ASSETS!.fetch(r) : null);
      if (!serve) throw new HttpError(404, "not_found");
      return secure(await serve(req), https);
    }
    if (p === "/v1/enrol" && peer) await rateLimit(ctx, `enrol:${peer}`, 60, 600);

    // who is calling, if the browser's cookie is what identifies them
    const explicit = req.headers.get("authorization");
    let sess: Session | null = null;
    if (!explicit && (p.startsWith("/console/") || p.startsWith("/v1/"))) sess = await sessionOf(ctx, req);
    if (sess) {
      if (UNSAFE.has(req.method)) csrfOk(ctx, req, sess);
      if (/^\/v1\/devices\/[^/]+\/actions$/.test(p)) throw new HttpError(403, "confirmation_required", "use the console's confirmed action");
      await rateLimit(ctx, `s:${sess.idHash}`, UNSAFE.has(req.method) ? 120 : 900, 60);
      ctx.actor = sess.actor;
    } else if (!explicit && UNSAFE.has(req.method) && p.startsWith("/v1/") && req.headers.get("cf-access-jwt-assertion")) {
      const site = req.headers.get("sec-fetch-site");                  // Access injects its header from a browser cookie
      if (site && site !== "same-origin" && site !== "none") throw new HttpError(403, "csrf", "cross-site request refused");
    }

    if (p.startsWith("/console/")) {
      if (p === "/console/auth/login" && req.method === "GET") { await rateLimit(ctx, `login:${peer || "-"}`, 30, 600); return secure(await oidcLogin(ctx, req), https); }
      if (p === "/console/auth/callback" && req.method === "GET") { await rateLimit(ctx, `login:${peer || "-"}`, 30, 600); return secure(await oidcCallback(ctx, req), https); }
      if (p === "/console/auth/directory" && req.method === "POST") return secure(await directorySignin(ctx, req, peer || "-"), https);
      if (p === "/console/auth/logout" && req.method === "POST") {
        if (sess) { await ctx.env.DB.prepare("DELETE FROM sessions WHERE id_hash=?").bind(sess.idHash).run(); }
        return secure(json({ ok: true }, 200, { "set-cookie": setCookie(cookieName(https, "obuntu_session"), "", https, 0, "Strict") }), https);
      }
      if (p === "/console/api/session" && req.method === "GET") {
        if (!sess && req.headers.get("cf-access-jwt-assertion")) {           // behind Cloudflare Access: trade its assertion for a session
          await rateLimit(ctx, `login:${peer || "-"}`, 60, 600);
          const actor = await verifyToken(req.headers.get("cf-access-jwt-assertion")!, ctx);
          const s = await createSession(ctx, req, actor, "access");
          const res = await sessionInfo(ctx, req, { idHash: "", actor, csrf: s.csrf, via: "access", expires: ctx.now + SESSION_MS });
          const h = new Headers(res.headers); h.append("set-cookie", s.cookie);
          return secure(new Response(res.body, { status: res.status, headers: h }), https);
        }
        if (!sess) return secure(json({ error: "unauthenticated", login: loginOptions(ctx) }, 401), https);
        return secure(await sessionInfo(ctx, req, sess), https);
      }
      if (!sess) return secure(json({ error: "unauthenticated", login: loginOptions(ctx) }, 401), https);
      let m: RegExpExecArray | null;
      if (p === "/console/api/policy/schema" && req.method === "GET") return secure(json({ sections: POLICY_SCHEMA.map((x) => (x.perm ? { ...x, catalog: PERM } : x)) }), https);
      if (p === "/console/api/policy/plan" && req.method === "POST") return secure(await planPolicy(ctx, req), https);
      if ((m = /^\/console\/api\/devices\/([0-9a-f]{32})\/actions$/.exec(p)) && req.method === "POST") return secure(await deviceAction(ctx, req, m[1], sess), https);
      if (p === "/console/api/export" && req.method === "GET") return secure(await exportCompliance(ctx, req), https);
      throw new HttpError(404, "not_found");
    }
    const res = await handle(req, env, { now: ctx.now, fetchJwks: ctx.fetchJwks, ...(ctx.actor ? { actor: ctx.actor } : {}) } as Partial<Ctx>);
    return secure(res, https);
  } catch (e) {
    if (e instanceof HttpError)
      return secure(json({ error: e.code, message: e.message }, e.status, e.status === 429 ? { "retry-after": "60" } : {}), https);
    console.error("unhandled", e instanceof Error ? e.message : "error");
    return secure(json({ error: "internal" }, 500), https);
  }
}
