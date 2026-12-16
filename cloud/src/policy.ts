// Policy publish / select. Bundles use the SAME format and signature as the self-hosted flow
// (enterprise/policy.py): a JSON bundle + a minisign signature, verified on the device against
// the tenant key it pinned at enrolment. The service never re-serialises a stored bundle.
import { minisignSign, minisignVerify, unwrapKey, utf8 } from "./crypto.ts";
import { HttpError, type Ctx } from "./types.ts";
import { audit, iso, parseJsonCol, str, targeted } from "./util.ts";

// Section names the device engine knows (enterprise/policy.py SCHEMA_KEYS). Values are validated
// authoritatively on the device; the service only refuses the obviously wrong.
export const SECTIONS = ["lock", "screen", "usb", "firewall", "apt", "ai", "voice", "browser", "wifi_8021x", "permissions"];
const DAY = 86_400_000;

export interface Tenant {
  id: string; name: string; signing_mode: "service" | "byo"; signing_pub: string;
  signing_priv: string | null; rings: string; next_serial: number;
}

export async function loadTenant(ctx: Ctx, id: string): Promise<Tenant> {
  const t = await ctx.env.DB.prepare("SELECT * FROM tenants WHERE id=?").bind(id).first<Tenant>();
  if (!t) throw new HttpError(404, "no_tenant");
  return t;
}

async function takeSerial(ctx: Ctx, tenantId: string): Promise<number> {
  const r = await ctx.env.DB.prepare("UPDATE tenants SET next_serial = next_serial + 1 WHERE id=? RETURNING next_serial - 1 AS serial")
    .bind(tenantId).first<{ serial: number }>();
  if (!r) throw new HttpError(404, "no_tenant");
  return r.serial;
}

export async function publishService(ctx: Ctx, t: Tenant, body: Record<string, unknown>, by: string) {
  if (t.signing_mode !== "service" || !t.signing_priv) throw new HttpError(409, "byo_signing", "this tenant signs its own bundles: upload {bundle, signature}");
  const days = body.ttl_days === undefined ? 30 : Number(body.ttl_days);
  if (!Number.isInteger(days) || days < 1 || days > 90) throw new HttpError(400, "bad_field", "ttl_days must be 1-90");
  const targets = groupsOfTargets(body.targets);
  const sections: Record<string, unknown> = {};
  const given = (body.settings ?? {}) as Record<string, unknown>;
  if (typeof given !== "object" || Array.isArray(given)) throw new HttpError(400, "bad_field", "settings must be an object");
  for (const [k, v] of Object.entries(given)) {
    if (!SECTIONS.includes(k)) throw new HttpError(400, "unknown_section", `unknown policy section ${k}`);
    if (!v || typeof v !== "object" || Array.isArray(v)) throw new HttpError(400, "bad_field", `[${k}] must be a table`);
    sections[k] = v;
  }
  const serial = await takeSerial(ctx, t.id);
  const bundle = {
    schema: 1, org: t.name, serial, issued: iso(ctx.now), expires: iso(ctx.now + days * DAY), targets,
    description: typeof body.description === "string" ? body.description.slice(0, 200) : "", ...sections,
  };
  const text = JSON.stringify(bundle);
  if (text.length > 900 * 1024) throw new HttpError(413, "too_large");
  const priv = await unwrapKey(ctx.env.MASTER_KEY, t.signing_priv, t.id);
  const sig = await minisignSign(priv, t.signing_pub, utf8(text), `obuntu-cloud tenant=${t.id} serial=${serial}`);
  await store(ctx, t.id, serial, text, sig, targets, Date.parse(bundle.expires), by);
  await audit(ctx, t.id, by, "policy.publish", `serial ${serial}`);
  return { serial, expires: bundle.expires };
}

export async function publishByo(ctx: Ctx, t: Tenant, body: Record<string, unknown>, by: string) {
  const text = body.bundle, sig = body.signature;
  if (typeof text !== "string" || typeof sig !== "string") throw new HttpError(400, "bad_field", "bundle and signature (strings) are required");
  if (text.length > 900 * 1024) throw new HttpError(413, "too_large");
  try { await minisignVerify(utf8(text), sig, t.signing_pub); }
  catch (e) { throw new HttpError(400, "bad_signature", (e as Error).message); }
  let b: Record<string, unknown>;
  try { b = JSON.parse(text); } catch { throw new HttpError(400, "bad_json", "bundle must be JSON (the same schema as policy.toml)"); }
  if (b.schema !== 1 || b.org !== t.name) throw new HttpError(400, "bad_bundle", "schema must be 1 and org must be the tenant name");
  const serial = b.serial;
  if (!Number.isInteger(serial) || (serial as number) < 1) throw new HttpError(400, "bad_bundle", "serial must be a positive integer");
  const expires = Date.parse(String(b.expires));
  if (!(expires > ctx.now)) throw new HttpError(400, "bad_bundle", "expires must be in the future");
  const targets = groupsOfTargets(b.targets);
  const last = await ctx.env.DB.prepare("SELECT MAX(serial) AS m FROM policies WHERE tenant_id=?").bind(t.id).first<{ m: number | null }>();
  if (last?.m && (serial as number) <= last.m) throw new HttpError(409, "serial_not_newer", `serial must be higher than ${last.m}`);
  await store(ctx, t.id, serial as number, text, sig, targets, expires, by);
  await ctx.env.DB.prepare("UPDATE tenants SET next_serial = MAX(next_serial, ?) WHERE id=?").bind((serial as number) + 1, t.id).run();
  await audit(ctx, t.id, by, "policy.publish.byo", `serial ${serial}`);
  return { serial, expires: iso(expires) };
}

function groupsOfTargets(v: unknown): string[] {
  const list = groupsOfAny(v);
  for (const x of list) str(x, "targets", /^(all|host:[A-Za-z0-9*?.-]{1,63}|group:[A-Za-z0-9._-]{1,64})$/);
  return list;
}
function groupsOfAny(v: unknown): string[] {
  if (v === undefined) return [];
  if (!Array.isArray(v) || v.length > 64 || v.some((x) => typeof x !== "string")) throw new HttpError(400, "bad_field", "targets must be a list of strings");
  return v as string[];
}

async function store(ctx: Ctx, tenantId: string, serial: number, body: string, sig: string, targets: string[], expires: number, by: string) {
  await ctx.env.DB.prepare("INSERT INTO policies (tenant_id, serial, body, signature, targets, created_at, expires_at, created_by) VALUES (?,?,?,?,?,?,?,?)")
    .bind(tenantId, serial, body, sig, JSON.stringify(targets), ctx.now, expires, by.slice(0, 120)).run();
}

export interface DeviceRow { id: string; tenant_id: string; hostname: string; ring: string; groups: string }

/** Newest non-expired bundle newer than `have` that targets this device and has reached its ring. */
export async function selectPolicy(ctx: Ctx, t: Tenant, d: DeviceRow, have: number) {
  const rings = parseJsonCol<Record<string, number>>(t.rings, { standard: 0 });
  const delayMs = (rings[d.ring] ?? 0) * 3_600_000;
  const groups = parseJsonCol<string[]>(d.groups, []);
  const { results } = await ctx.env.DB.prepare(
    "SELECT serial, body, signature, targets, created_at FROM policies WHERE tenant_id=? AND serial>? AND expires_at>? ORDER BY serial DESC LIMIT 50")
    .bind(d.tenant_id, have, ctx.now).all<{ serial: number; body: string; signature: string; targets: string; created_at: number }>();
  for (const p of results) {
    if (p.created_at + delayMs > ctx.now) continue;                       // this ring is not due yet
    if (!targeted(parseJsonCol<string[]>(p.targets, []), d.hostname, groups)) continue;
    return { serial: p.serial, name: "policy.json", bundle: p.body, signature: p.signature };
  }
  return null;
}

/** Cron: service-signed tenants get a fresh serial before the newest bundle expires (clients refuse expired ones). */
export async function renewExpiring(ctx: Ctx): Promise<number> {
  const { results } = await ctx.env.DB.prepare("SELECT * FROM tenants WHERE signing_mode='service'").all<Tenant>();
  let n = 0;
  for (const t of results) {
    const p = await ctx.env.DB.prepare("SELECT serial, body, expires_at FROM policies WHERE tenant_id=? ORDER BY serial DESC LIMIT 1")
      .bind(t.id).first<{ serial: number; body: string; expires_at: number }>();
    if (!p || p.expires_at - ctx.now > 7 * DAY) continue;
    const old = JSON.parse(p.body) as Record<string, unknown>;
    const { schema: _s, org: _o, serial: _n, issued: _i, expires: _e, targets, description, ...rest } = old;
    void _s; void _o; void _n; void _i; void _e;
    await publishService(ctx, t, { settings: rest, targets, description }, "system:renew");
    n++;
  }
  return n;
}
