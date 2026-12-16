// Administrator API. Every handler works on ONE tenant, chosen from the signed-in admin's
// membership, and every SQL statement filters on that tenant_id.
import { minisignFingerprint, newJoinCode, newSigningKey, normaliseCode, parseMinisignPub, randomId, sha256hex, wrapKey } from "./crypto.ts";
import { actorFromRequest, issuers } from "./oidc.ts";
import { HttpError, type Actor, type Ctx, type Role } from "./types.ts";
import { matrix, normaliseRole, require_, ROLES, type Cap } from "./roles.ts";
import { audit, groupsOf, iso, json, NAME_RE, parseJsonCol, readJson, RING_RE, str } from "./util.ts";
import { loadTenant, publishByo, publishService } from "./policy.ts";
import { complianceReport, toCsv } from "./compliance.ts";

export interface AdminCtx { actor: Actor; tenantId: string; role: Role; label: string }

export async function adminAuth(ctx: Ctx, req: Request): Promise<{ actor: Actor; memberships: { id: string; tenant_id: string; role: Role; sub: string | null }[] }> {
  const actor = await actorFromRequest(req, ctx);
  const trust = issuers(ctx.env).find((i) => i.issuer === actor.issuer);
  const email = trust?.trust_email ? actor.email : "";
  const { results } = await ctx.env.DB.prepare(
    "SELECT id, tenant_id, role, sub FROM admins WHERE issuer=? AND (sub=? OR (sub IS NULL AND ?<>'' AND email=?))")
    .bind(actor.issuer, actor.sub, email, email).all<{ id: string; tenant_id: string; role: Role; sub: string | null }>();
  for (const m of results) {                                    // bind an e-mail invitation to this identity
    if (m.sub === null) {
      await ctx.env.DB.prepare("UPDATE admins SET sub=? WHERE id=? AND sub IS NULL").bind(actor.sub, m.id).run();
      m.sub = actor.sub;
    }
  }
  return { actor, memberships: results };
}

async function member(ctx: Ctx, req: Request, need: Cap): Promise<AdminCtx> {
  const { actor, memberships } = await adminAuth(ctx, req);
  if (!memberships.length) throw new HttpError(403, "not_an_admin");
  const want = req.headers.get("x-obuntu-tenant");
  const m = want ? memberships.find((x) => x.tenant_id === want) : memberships.length === 1 ? memberships[0] : undefined;
  if (!m) throw new HttpError(want ? 403 : 400, want ? "not_an_admin" : "tenant_required", "send X-Obuntu-Tenant: <tenant id>");
  require_(m.role, need);
  return { actor, tenantId: m.tenant_id, role: m.role, label: actor.email || actor.sub };
}

export async function createTenant(ctx: Ctx, req: Request): Promise<Response> {
  if (ctx.env.ALLOW_SIGNUP !== "1") throw new HttpError(403, "signup_disabled", "ask the operator to create your tenant");
  const { actor } = await adminAuth(ctx, req);
  const b = await readJson(req, 8 * 1024);
  const name = str(b.name, "name", NAME_RE, 80);
  const mode = b.signing_mode === "byo" ? "byo" : "service";
  const id = randomId();
  let pub: string, priv: string | null = null;
  if (mode === "byo") {
    try { parseMinisignPub(String(b.signing_pubkey ?? "")); } catch (e) { throw new HttpError(400, "bad_field", `signing_pubkey: ${(e as Error).message}`); }
    pub = String(b.signing_pubkey).trim().split(/\r?\n/).filter((l) => !l.toLowerCase().startsWith("untrusted comment:"))[0].trim();
  } else {
    const k = await newSigningKey();
    pub = k.pubLine;
    priv = await wrapKey(ctx.env.MASTER_KEY, k.pkcs8, id);
  }
  await ctx.env.DB.prepare("INSERT INTO tenants (id, name, created_at, signing_mode, signing_pub, signing_priv) VALUES (?,?,?,?,?,?)")
    .bind(id, name, ctx.now, mode, pub, priv).run();
  await ctx.env.DB.prepare("INSERT INTO admins (id, tenant_id, issuer, sub, email, role, created_at) VALUES (?,?,?,?,?,?,?)")
    .bind(randomId(), id, actor.issuer, actor.sub, actor.email, "owner", ctx.now).run();
  await audit(ctx, id, actor.email || actor.sub, "tenant.create", name);
  return json({ tenant_id: id, name, signing_mode: mode, signing_pubkey: pub, fingerprint: await minisignFingerprint(pub) }, 201);
}

export async function tenantInfo(ctx: Ctx, req: Request): Promise<Response> {
  const a = await member(ctx, req, "tenant.read");
  const t = await loadTenant(ctx, a.tenantId);
  const { results: admins } = await ctx.env.DB.prepare("SELECT email, role FROM admins WHERE tenant_id=?").bind(a.tenantId).all();
  return json({ tenant_id: t.id, name: t.name, signing_mode: t.signing_mode, signing_pubkey: t.signing_pub,
    fingerprint: await minisignFingerprint(t.signing_pub), rings: parseJsonCol(t.rings, {}), admins, role: a.role });
}

export async function setRings(ctx: Ctx, req: Request): Promise<Response> {
  const a = await member(ctx, req, "rings.set");
  const b = await readJson(req, 4 * 1024);
  const rings = b.rings as Record<string, unknown>;
  if (!rings || typeof rings !== "object" || Array.isArray(rings) || Object.keys(rings).length > 10 || !("standard" in rings))
    throw new HttpError(400, "bad_field", "rings: up to 10 named rings, and 'standard' is required");
  const clean: Record<string, number> = {};
  for (const [k, v] of Object.entries(rings)) {
    str(k, "ring name", RING_RE, 32);
    if (!Number.isInteger(v) || (v as number) < 0 || (v as number) > 720) throw new HttpError(400, "bad_field", "ring delay is 0-720 hours");
    clean[k] = v as number;
  }
  await ctx.env.DB.prepare("UPDATE tenants SET rings=? WHERE id=?").bind(JSON.stringify(clean), a.tenantId).run();
  await audit(ctx, a.tenantId, a.label, "rings.set", JSON.stringify(clean));
  return json({ rings: clean });
}

export async function addAdmin(ctx: Ctx, req: Request): Promise<Response> {
  const a = await member(ctx, req, "admins.manage");
  const b = await readJson(req, 4 * 1024);
  const email = str(b.email, "email", /^[^\s@]{1,64}@[^\s@]{1,190}$/, 254).toLowerCase();
  const role = b.role === undefined ? "admin" : normaliseRole(b.role);
  if (!role) throw new HttpError(400, "bad_field", `role is one of ${ROLES.join(", ")}`);
  const issuer = typeof b.issuer === "string" && issuers(ctx.env).some((i) => i.issuer === b.issuer) ? b.issuer : a.actor.issuer;
  await ctx.env.DB.prepare("INSERT INTO admins (id, tenant_id, issuer, sub, email, role, created_at) VALUES (?,?,?,?,?,?,?)")
    .bind(randomId(), a.tenantId, issuer, null, email, role, ctx.now).run();
  await audit(ctx, a.tenantId, a.label, "admin.add", `${email} ${role}`);
  return json({ ok: true, note: "binds to the first sign-in of that e-mail from a trusted issuer" }, 201);
}

export async function createJoinCode(ctx: Ctx, req: Request): Promise<Response> {
  const a = await member(ctx, req, "joincode.create");
  const b = await readJson(req, 4 * 1024);
  const ttl = b.ttl_minutes === undefined ? 60 : Number(b.ttl_minutes);
  if (!Number.isInteger(ttl) || ttl < 1 || ttl > 1440) throw new HttpError(400, "bad_field", "ttl_minutes must be 1-1440");
  const t = await loadTenant(ctx, a.tenantId);
  const ring = b.ring === undefined ? "standard" : str(b.ring, "ring", RING_RE, 32);
  if (!(ring in parseJsonCol<Record<string, number>>(t.rings, {}))) throw new HttpError(400, "bad_field", "unknown ring");
  const groups = groupsOf(b.groups);
  const code = newJoinCode();
  const expires = ctx.now + ttl * 60_000;
  await ctx.env.DB.prepare("INSERT INTO join_codes (code_hash, tenant_id, created_by, created_at, expires_at, ring, groups) VALUES (?,?,?,?,?,?,?)")
    .bind(await sha256hex(normaliseCode(code)), a.tenantId, a.label.slice(0, 120), ctx.now, expires, ring, JSON.stringify(groups)).run();
  await audit(ctx, a.tenantId, a.label, "joincode.create", `ring ${ring}, ${ttl} min`);
  return json({ code, expires_at: iso(expires), note: "shown once; valid for one device" }, 201);
}

function deviceView(r: Record<string, unknown>) {
  const ck = parseJsonCol<Record<string, unknown>>(r.last_checkin, {});
  return { id: r.id, hostname: r.hostname, ring: r.ring, groups: parseJsonCol(r.groups, []), status: r.status,
    enrolled_at: iso(Number(r.enrolled_at)), last_seen: r.last_seen ? iso(Number(r.last_seen)) : null,
    os_version: ck.os_version ?? null, ce_status: ck.ce_status ?? "unknown", policy_serial: ck.policy_serial ?? null,
    updates_pending: ck.updates_pending ?? null, security_updates_pending: ck.security_updates_pending ?? null };
}

export async function listDevices(ctx: Ctx, req: Request): Promise<Response> {
  const a = await member(ctx, req, "devices.read");
  const { results } = await ctx.env.DB.prepare("SELECT * FROM devices WHERE tenant_id=? ORDER BY hostname LIMIT 1000").bind(a.tenantId).all();
  return json({ devices: results.map(deviceView) });
}

export async function getDevice(ctx: Ctx, req: Request, id: string): Promise<Response> {
  const a = await member(ctx, req, "devices.read");
  const r = await ctx.env.DB.prepare("SELECT * FROM devices WHERE id=? AND tenant_id=?").bind(id, a.tenantId).first();
  if (!r) throw new HttpError(404, "no_device");
  return json({ ...deviceView(r), checkin: parseJsonCol(r.last_checkin, null) });
}

export async function patchDevice(ctx: Ctx, req: Request, id: string): Promise<Response> {
  const a = await member(ctx, req, "device.update");
  const b = await readJson(req, 4 * 1024);
  const d = await ctx.env.DB.prepare("SELECT id FROM devices WHERE id=? AND tenant_id=?").bind(id, a.tenantId).first();
  if (!d) throw new HttpError(404, "no_device");
  if (b.ring !== undefined) {
    const ring = str(b.ring, "ring", RING_RE, 32);
    const t = await loadTenant(ctx, a.tenantId);
    if (!(ring in parseJsonCol<Record<string, number>>(t.rings, {}))) throw new HttpError(400, "bad_field", "unknown ring");
    await ctx.env.DB.prepare("UPDATE devices SET ring=? WHERE id=? AND tenant_id=?").bind(ring, id, a.tenantId).run();
  }
  if (b.groups !== undefined)
    await ctx.env.DB.prepare("UPDATE devices SET groups=? WHERE id=? AND tenant_id=?").bind(JSON.stringify(groupsOf(b.groups)), id, a.tenantId).run();
  await audit(ctx, a.tenantId, a.label, "device.update", id);
  return json({ ok: true });
}

export async function revokeDevice(ctx: Ctx, req: Request, id: string): Promise<Response> {
  const a = await member(ctx, req, "device.revoke");
  const r = await ctx.env.DB.prepare("UPDATE devices SET status='revoked' WHERE id=? AND tenant_id=?").bind(id, a.tenantId).run();
  if (!r.meta.changes) throw new HttpError(404, "no_device");
  await audit(ctx, a.tenantId, a.label, "device.revoke", id);
  return json({ ok: true });
}

export async function requestAction(ctx: Ctx, req: Request, id: string): Promise<Response> {
  const a = await member(ctx, req, "device.lock");           // helpdesk may lock; wipe needs more (below)
  const b = await readJson(req, 1024);
  if (b.kind !== "lock" && b.kind !== "wipe_request") throw new HttpError(400, "bad_field", "kind is lock or wipe_request");
  if (b.kind === "wipe_request") require_(a.role, "device.wipe_request");
  const d = await ctx.env.DB.prepare("SELECT id FROM devices WHERE id=? AND tenant_id=? AND status='active'").bind(id, a.tenantId).first();
  if (!d) throw new HttpError(404, "no_device");
  const aid = randomId();
  await ctx.env.DB.prepare("INSERT INTO device_actions (id, tenant_id, device_id, kind, requested_by, requested_at) VALUES (?,?,?,?,?,?)")
    .bind(aid, a.tenantId, id, b.kind, a.label.slice(0, 120), ctx.now).run();
  await audit(ctx, a.tenantId, a.label, `device.${b.kind}`, id);
  return json({ action_id: aid, note: "delivered at the device's next check-in" }, 201);
}

export async function publishPolicy(ctx: Ctx, req: Request): Promise<Response> {
  const a = await member(ctx, req, "policy.publish");
  const b = await readJson(req, 1024 * 1024);
  const t = await loadTenant(ctx, a.tenantId);
  const r = "bundle" in b ? await publishByo(ctx, t, b, a.label) : await publishService(ctx, t, b, a.label);
  return json(r, 201);
}

export async function listPolicies(ctx: Ctx, req: Request): Promise<Response> {
  const a = await member(ctx, req, "policy.read");
  const { results } = await ctx.env.DB.prepare("SELECT serial, targets, created_at, expires_at, created_by FROM policies WHERE tenant_id=? ORDER BY serial DESC LIMIT 100").bind(a.tenantId).all();
  return json({ policies: results.map((p) => ({ serial: p.serial, targets: parseJsonCol(p.targets, []), created_at: iso(Number(p.created_at)), expires: iso(Number(p.expires_at)), created_by: p.created_by })) });
}

export async function getPolicy(ctx: Ctx, req: Request, serial: number): Promise<Response> {
  const a = await member(ctx, req, "policy.read");
  const p = await ctx.env.DB.prepare("SELECT serial, body, signature FROM policies WHERE tenant_id=? AND serial=?").bind(a.tenantId, serial).first();
  if (!p) throw new HttpError(404, "no_policy");
  return json({ serial: p.serial, bundle: p.body, signature: p.signature });
}

export async function compliance(ctx: Ctx, req: Request): Promise<Response> {
  const a = await member(ctx, req, "compliance.read");
  const url = new URL(req.url);
  const stale = Math.min(Math.max(Number(url.searchParams.get("stale_hours") ?? 48), 1), 720);
  const rep = await complianceReport(ctx, a.tenantId, stale);
  if (url.searchParams.get("format") === "csv")
    return new Response(toCsv(rep), { headers: { "content-type": "text/csv; charset=utf-8", "content-disposition": "attachment; filename=\"obuntu-compliance.csv\"", "cache-control": "no-store" } });
  return json(rep);
}

export async function auditLog(ctx: Ctx, req: Request): Promise<Response> {
  const a = await member(ctx, req, "audit.read");
  const { results } = await ctx.env.DB.prepare("SELECT id, at, actor, action, detail FROM audit WHERE tenant_id=? ORDER BY id DESC LIMIT 200").bind(a.tenantId).all();
  return json({ events: results.map((e) => ({ ...e, at: iso(Number(e.at)) })) });
}

export async function listAdmins(ctx: Ctx, req: Request): Promise<Response> {
  const a = await member(ctx, req, "admins.read");
  const { results } = await ctx.env.DB.prepare("SELECT id, email, role, sub IS NOT NULL AS bound FROM admins WHERE tenant_id=? ORDER BY email").bind(a.tenantId).all();
  return json({ admins: results.map((r) => ({ id: r.id, email: r.email, role: r.role, signed_in: !!r.bound })), roles: matrix(), you: a.role });
}

export async function setAdminRole(ctx: Ctx, req: Request, id: string): Promise<Response> {
  const a = await member(ctx, req, "admins.manage");
  const b = await readJson(req, 1024);
  const role = normaliseRole(b.role);
  if (!role) throw new HttpError(400, "bad_field", `role is one of ${ROLES.join(", ")}`);
  const cur = await ctx.env.DB.prepare("SELECT role FROM admins WHERE id=? AND tenant_id=?").bind(id, a.tenantId).first<{ role: Role }>();
  if (!cur) throw new HttpError(404, "no_admin");
  if (cur.role === "owner" && role !== "owner") await lastOwnerGuard(ctx, a.tenantId, id);
  await ctx.env.DB.prepare("UPDATE admins SET role=? WHERE id=? AND tenant_id=?").bind(role, id, a.tenantId).run();
  await audit(ctx, a.tenantId, a.label, "admin.role", `${id} ${cur.role}->${role}`);
  return json({ ok: true });
}

export async function removeAdmin(ctx: Ctx, req: Request, id: string): Promise<Response> {
  const a = await member(ctx, req, "admins.manage");
  const cur = await ctx.env.DB.prepare("SELECT role FROM admins WHERE id=? AND tenant_id=?").bind(id, a.tenantId).first<{ role: Role }>();
  if (!cur) throw new HttpError(404, "no_admin");
  if (cur.role === "owner") await lastOwnerGuard(ctx, a.tenantId, id);
  await ctx.env.DB.prepare("DELETE FROM admins WHERE id=? AND tenant_id=?").bind(id, a.tenantId).run();
  await audit(ctx, a.tenantId, a.label, "admin.remove", id);
  return json({ ok: true });
}

async function lastOwnerGuard(ctx: Ctx, tenantId: string, id: string) {
  const o = await ctx.env.DB.prepare("SELECT COUNT(*) AS n FROM admins WHERE tenant_id=? AND role='owner' AND id<>?").bind(tenantId, id).first<{ n: number }>();
  if (!o || o.n < 1) throw new HttpError(409, "last_owner", "a tenant must keep at least one owner");
}
