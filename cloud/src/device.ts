// Device side of the API: enrolment with a one-time join code, signed requests, policy fetch,
// check-in (inventory + security checks, no personal data), leave.
import { ed25519Verify, minisignFingerprint, normaliseCode, randomId, sha256hex, unb64, utf8 } from "./crypto.ts";
import { HttpError, type Ctx } from "./types.ts";
import { audit, HOST_RE, json, parseJsonCol, readJson, str } from "./util.ts";
import { loadTenant, selectPolicy, type DeviceRow } from "./policy.ts";

export const INTERVAL_SECONDS = 3600;
const SKEW_MS = 5 * 60_000;
const OS_RE = /^[A-Za-z0-9 ._()+\/-]{1,64}$/;
const VER_RE = /^[A-Za-z0-9._+~-]{1,32}$/;
const CHECK_RE = /^[A-Z]{2,4}-\d{2}$/;

/** What a device signs for every request after enrolment. */
export const signingString = (method: string, pathQuery: string, ts: string, nonce: string, bodyHash: string, deviceId: string) =>
  `OBUNTU1\n${method}\n${pathQuery}\n${ts}\n${nonce}\n${bodyHash}\n${deviceId}`;

export async function enrol(ctx: Ctx, req: Request): Promise<Response> {
  const b = await readJson(req, 8 * 1024);
  const code = normaliseCode(String(b.code ?? ""));
  if (code.length !== 16) throw new HttpError(403, "invalid_code");
  const pubB64 = str(b.device_pubkey, "device_pubkey", /^[A-Za-z0-9+/]{43}=$/);
  const hostname = str(b.hostname, "hostname", HOST_RE, 63);
  const pub = unb64(pubB64);
  // proof of possession: the device signs the code + its own public key
  const proof = unb64(str(b.proof, "proof", /^[A-Za-z0-9+/=]{80,100}$/));
  if (!(await ed25519Verify(pub, proof, utf8(`obuntu-enrol\n${code}\n${pubB64}\n${hostname}`)))) throw new HttpError(403, "bad_proof");
  const deviceId = randomId();
  const hash = await sha256hex(code);
  // One-use: the claim is a single conditional UPDATE, so two devices cannot both win it.
  const claimed = await ctx.env.DB.prepare(
    "UPDATE join_codes SET used_at=?, used_by_device=? WHERE code_hash=? AND used_at IS NULL AND expires_at>? RETURNING tenant_id, ring, groups")
    .bind(ctx.now, deviceId, hash, ctx.now).first<{ tenant_id: string; ring: string; groups: string }>();
  if (!claimed) throw new HttpError(403, "invalid_code");        // wrong, used and expired look the same
  const t = await loadTenant(ctx, claimed.tenant_id);
  await ctx.env.DB.prepare("INSERT INTO devices (id, tenant_id, hostname, pubkey, ring, groups, enrolled_at) VALUES (?,?,?,?,?,?,?)")
    .bind(deviceId, t.id, hostname, pubB64, claimed.ring, claimed.groups, ctx.now).run();
  await audit(ctx, t.id, `device:${deviceId}`, "device.enrol", hostname);
  return json({
    device_id: deviceId, org: t.name, tenant_pubkey: t.signing_pub, fingerprint: await minisignFingerprint(t.signing_pub),
    ring: claimed.ring, groups: parseJsonCol(claimed.groups, []), interval_seconds: INTERVAL_SECONDS,
  }, 201);
}

export interface AuthedDevice extends DeviceRow { pubkey: string; status: string }

/** Verify the Ed25519 signature on a device request, its freshness and its nonce. */
export async function authDevice(ctx: Ctx, req: Request, rawBody: string): Promise<AuthedDevice> {
  const h = (n: string) => req.headers.get(n) ?? "";
  const deviceId = h("x-obuntu-device"), ts = h("x-obuntu-timestamp"), nonce = h("x-obuntu-nonce"), sig = h("x-obuntu-signature");
  if (!/^[0-9a-f]{32}$/.test(deviceId) || !/^\d{13}$/.test(ts) || !/^[A-Za-z0-9_-]{8,64}$/.test(nonce) || !sig)
    throw new HttpError(401, "unauthenticated");
  const d = await ctx.env.DB.prepare("SELECT id, tenant_id, hostname, ring, groups, pubkey, status FROM devices WHERE id=?")
    .bind(deviceId).first<AuthedDevice>();
  if (!d) throw new HttpError(401, "unauthenticated");
  if (Math.abs(Number(ts) - ctx.now) > SKEW_MS) throw new HttpError(401, "clock_skew", "device clock is more than 5 minutes off");
  const url = new URL(req.url);
  const msg = signingString(req.method, url.pathname + url.search, ts, nonce, await sha256hex(rawBody), deviceId);
  let sigBytes: Uint8Array;
  try { sigBytes = unb64(sig); } catch { throw new HttpError(401, "unauthenticated"); }
  if (!(await ed25519Verify(unb64(d.pubkey), sigBytes, utf8(msg)))) throw new HttpError(401, "unauthenticated");
  if (d.status !== "active") throw new HttpError(401, "device_revoked", "this device was removed by an administrator");
  try {
    await ctx.env.DB.prepare("INSERT INTO nonces (device_id, nonce, ts) VALUES (?,?,?)").bind(deviceId, nonce, Number(ts)).run();
  } catch { throw new HttpError(401, "replay"); }
  await ctx.env.DB.prepare("DELETE FROM nonces WHERE device_id=? AND ts<?").bind(deviceId, ctx.now - 2 * SKEW_MS).run();
  return d;
}

export async function policyFor(ctx: Ctx, req: Request): Promise<Response> {
  const d = await authDevice(ctx, req, "");
  const have = Number(new URL(req.url).searchParams.get("have") ?? 0);
  if (!Number.isInteger(have) || have < 0) throw new HttpError(400, "bad_field", "have");
  await ctx.env.DB.prepare("UPDATE devices SET last_seen=? WHERE id=?").bind(ctx.now, d.id).run();
  const p = await selectPolicy(ctx, await loadTenant(ctx, d.tenant_id), d, have);
  return p ? json(p) : new Response(null, { status: 204 });
}

// The ONLY fields a check-in may carry. Anything else (free text, user names, paths, IPs, MACs,
// serial numbers) is dropped here, whatever a client sends.
export function sanitiseCheckin(b: Record<string, unknown>) {
  const bool = (v: unknown) => (typeof v === "boolean" ? v : null);
  const count = (v: unknown) => (Number.isInteger(v) && (v as number) >= 0 && (v as number) < 100000 ? (v as number) : null);
  const checks = Array.isArray(b.checks) ? b.checks.slice(0, 100)
    .filter((c) => c && typeof c.id === "string" && CHECK_RE.test(c.id) && typeof c.pass === "boolean")
    .map((c) => ({ id: c.id as string, pass: c.pass as boolean })) : [];
  const word = (v: unknown, re: RegExp) => (typeof v === "string" && re.test(v) ? v : null);
  return {
    client_version: word(b.client_version, VER_RE), os_version: word(b.os_version, OS_RE), kernel: word(b.kernel, OS_RE),
    arch: word(b.arch, /^[a-z0-9_]{1,16}$/), updates_pending: count(b.updates_pending),
    security_updates_pending: count(b.security_updates_pending), reboot_required: bool(b.reboot_required),
    disk_encrypted: bool(b.disk_encrypted), secure_boot: bool(b.secure_boot), firewall_enabled: bool(b.firewall_enabled),
    policy_serial: count(b.policy_serial), policy_stale: bool(b.policy_stale),
    ce_status: word(b.ce_status, /^(PASS|WARN|FAIL|unknown)$/) ?? "unknown", checks,
  };
}

export async function checkin(ctx: Ctx, req: Request): Promise<Response> {
  const raw = await req.text();
  if (raw.length > 64 * 1024) throw new HttpError(413, "too_large");
  const d = await authDevice(ctx, req, raw);
  let b: Record<string, unknown> = {};
  try { b = raw ? JSON.parse(raw) : {}; } catch { throw new HttpError(400, "bad_json"); }
  if (!b || typeof b !== "object" || Array.isArray(b)) throw new HttpError(400, "bad_json");
  const clean = sanitiseCheckin(b);
  await ctx.env.DB.prepare("UPDATE devices SET last_seen=?, last_checkin=? WHERE id=?").bind(ctx.now, JSON.stringify(clean), d.id).run();
  const acks = Array.isArray(b.ack) ? b.ack.filter((x) => typeof x === "string" && /^[0-9a-f]{32}$/.test(x)).slice(0, 20) : [];
  for (const a of acks)
    await ctx.env.DB.prepare("UPDATE device_actions SET acked_at=? WHERE id=? AND device_id=? AND tenant_id=? AND acked_at IS NULL")
      .bind(ctx.now, a, d.id, d.tenant_id).run();
  const { results } = await ctx.env.DB.prepare("SELECT id, kind FROM device_actions WHERE device_id=? AND tenant_id=? AND acked_at IS NULL ORDER BY requested_at LIMIT 10")
    .bind(d.id, d.tenant_id).all<{ id: string; kind: string }>();
  return json({ ok: true, actions: results, interval_seconds: INTERVAL_SECONDS, server_time: ctx.now });
}

export async function leave(ctx: Ctx, req: Request): Promise<Response> {
  const d = await authDevice(ctx, req, await req.text());
  await ctx.env.DB.prepare("UPDATE devices SET status='revoked' WHERE id=? AND tenant_id=?").bind(d.id, d.tenant_id).run();
  await audit(ctx, d.tenant_id, `device:${d.id}`, "device.leave", d.hostname);
  return json({ ok: true });
}
