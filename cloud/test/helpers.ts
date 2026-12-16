// Test harness: the real Worker code against a node:sqlite database that speaks the D1 API.
import { DatabaseSync } from "node:sqlite";
import { readFileSync } from "node:fs";
import { b64, ed25519Generate, ed25519Sign, normaliseCode, sha256hex, utf8 } from "../src/crypto.ts";
import { handle } from "../src/index.ts";
import { signingString } from "../src/device.ts";
import type { D1Like, D1Stmt, Env } from "../src/types.ts";

export function makeDb(): D1Like & { raw: DatabaseSync } {
  const raw = new DatabaseSync(":memory:");
  for (const f of ["0001_init.sql", "0002_roles.sql", "0003_console.sql"]) raw.exec(readFileSync(`${import.meta.dirname}/../migrations/${f}`, "utf8"));
  const mk = (q: string, params: unknown[] = []): D1Stmt => ({
    bind: (...v) => mk(q, v),
    first: async <T>() => (raw.prepare(q).get(...(params as never[])) as T | undefined) ?? null,
    all: async <T>() => ({ results: raw.prepare(q).all(...(params as never[])) as T[] }),
    run: async () => ({ meta: { changes: Number(raw.prepare(q).run(...(params as never[])).changes) } }),
  });
  return { prepare: (q) => mk(q), raw };
}

// ---- fake OIDC provider (RS256) ----
const b64u = (b: Uint8Array) => b64(b).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
export const ISS = "https://idp.example.com";
export const AUD = "obuntu-cloud-test";

export async function makeIdp(kid = "k1") {
  const kp = (await crypto.subtle.generateKey({ name: "RSASSA-PKCS1-v1_5", modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]), hash: "SHA-256" },
    true, ["sign", "verify"])) as CryptoKeyPair;
  const jwk = { ...(await crypto.subtle.exportKey("jwk", kp.publicKey)), kid, use: "sig", alg: "RS256" };
  async function token(claims: Record<string, unknown>, o: { iss?: string; aud?: string; exp?: number; key?: CryptoKey } = {}) {
    const header = b64u(utf8(JSON.stringify({ alg: "RS256", kid, typ: "JWT" })));
    const body = b64u(utf8(JSON.stringify({ iss: o.iss ?? ISS, aud: o.aud ?? AUD, exp: o.exp ?? Math.floor(Date.now() / 1000) + 600, ...claims })));
    const sig = new Uint8Array(await crypto.subtle.sign("RSASSA-PKCS1-v1_5", o.key ?? kp.privateKey, utf8(`${header}.${body}`)));
    return `${header}.${body}.${b64u(sig)}`;
  }
  return { jwks: { keys: [jwk] }, token, privateKey: kp.privateKey };
}

export async function makeWorld(over: Partial<Env> = {}) {
  const db = makeDb();
  const idp = await makeIdp();
  const env: Env = {
    DB: db, MASTER_KEY: b64(crypto.getRandomValues(new Uint8Array(32))), ALLOW_SIGNUP: "1",
    OIDC_ISSUERS: JSON.stringify([{ issuer: ISS, audience: AUD, jwks_uri: `${ISS}/jwks`, trust_email: true }]), ...over,
  };
  const clock = { now: Date.now() };
  const call = (req: Request) => handle(req, env, { now: clock.now, fetchJwks: async () => idp.jwks });
  const api = async (method: string, path: string, who: string | null, body?: unknown, extra: Record<string, string> = {}) => {
    const headers: Record<string, string> = { ...extra };
    if (who) headers.authorization = `Bearer ${who}`;
    if (body !== undefined) headers["content-type"] = "application/json";
    const r = await call(new Request("https://cloud.example.com" + path, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) }));
    const text = await r.text();
    let data: any = text;
    try { data = JSON.parse(text); } catch { /* csv etc. */ }
    return { status: r.status, data, headers: r.headers };
  };
  const admin = async (sub: string, email = `${sub}@example.com`) => idp.token({ sub, email, email_verified: true });
  return { db, env, idp, clock, call, api, admin };
}
export type World = Awaited<ReturnType<typeof makeWorld>>;

export async function newTenant(w: World, name: string, sub: string, extra: Record<string, unknown> = {}) {
  const tok = await w.admin(sub);
  const r = await w.api("POST", "/v1/tenants", tok, { name, ...extra });
  if (r.status !== 201) throw new Error("tenant create failed: " + JSON.stringify(r.data));
  return { tok, id: r.data.tenant_id as string, pub: r.data.signing_pubkey as string };
}

export async function newCode(w: World, tok: string, body: Record<string, unknown> = {}, tenant?: string) {
  const r = await w.api("POST", "/v1/join-codes", tok, body, tenant ? { "x-obuntu-tenant": tenant } : {});
  if (r.status !== 201) throw new Error("code failed: " + JSON.stringify(r.data));
  return r.data.code as string;
}

/** A pretend device: its own Ed25519 key, enrolment and signed requests. */
export class FakeDevice {
  pub!: Uint8Array; pkcs8!: Uint8Array; id = ""; hostname: string; n = 0; w: World;
  constructor(w: World, hostname = "pc-01") { this.w = w; this.hostname = hostname; }
  async keys() { ({ pub: this.pub, pkcs8: this.pkcs8 } = await ed25519Generate()); return this; }
  async enrolBody(code: string, host = this.hostname) {
    const pub = b64(this.pub);
    const proof = b64(await ed25519Sign(this.pkcs8, utf8(`obuntu-enrol\n${normaliseCode(code)}\n${pub}\n${host}`)));
    return { code, device_pubkey: pub, hostname: host, proof };
  }
  async enrol(code: string) {
    if (!this.pkcs8) await this.keys();
    const r = await this.w.api("POST", "/v1/enrol", null, await this.enrolBody(code));
    if (r.status === 201) this.id = r.data.device_id;
    return r;
  }
  async headers(method: string, pathQuery: string, body: string, o: { ts?: number; nonce?: string } = {}) {
    const ts = String(o.ts ?? this.w.clock.now), nonce = o.nonce ?? `n${++this.n}abcdefgh`;
    const msg = signingString(method, pathQuery, ts, nonce, await sha256hex(body), this.id);
    return { "x-obuntu-device": this.id, "x-obuntu-timestamp": ts, "x-obuntu-nonce": nonce,
      "x-obuntu-signature": b64(await ed25519Sign(this.pkcs8, utf8(msg))) };
  }
  async send(method: string, pathQuery: string, payload?: unknown, o: { ts?: number; nonce?: string; tamper?: boolean } = {}) {
    const body = payload === undefined ? "" : JSON.stringify(payload);
    const h = await this.headers(method, pathQuery, body, o);
    const r = await this.w.call(new Request("https://cloud.example.com" + pathQuery, { method, headers: h, body: body || undefined }));
    const text = await r.text();
    let data: any = text; try { data = JSON.parse(text); } catch { /* 204 */ }
    return { status: r.status, data };
  }
}
