// Administrator sign-in. The Worker is an OIDC *resource server*: it accepts an ID/access token
// (JWT) from a configured issuer, as `Authorization: Bearer <jwt>` or, behind Cloudflare Access,
// the `Cf-Access-Jwt-Assertion` header. It checks signature (RS256 / ES256 against the issuer's
// JWKS), issuer, audience and expiry. Passwords never reach this service.
import { unb64url, utf8, fromUtf8 } from "./crypto.ts";
import { HttpError, type Actor, type Ctx } from "./types.ts";

export interface IssuerCfg { issuer: string; audience: string; jwks_uri?: string; name?: string; trust_email?: boolean }
type Jwk = JsonWebKey & { kid?: string; alg?: string; use?: string };

export function issuers(env: { OIDC_ISSUERS: string }): IssuerCfg[] {
  try {
    const v = JSON.parse(env.OIDC_ISSUERS || "[]");
    return Array.isArray(v) ? v.filter((i) => i && typeof i.issuer === "string" && typeof i.audience === "string") : [];
  } catch {
    return [];
  }
}

function parseJwt(token: string) {
  const parts = token.split(".");
  if (parts.length !== 3) throw new HttpError(401, "bad_token", "not a JWT");
  try {
    return {
      header: JSON.parse(fromUtf8(unb64url(parts[0]))) as { alg?: string; kid?: string },
      claims: JSON.parse(fromUtf8(unb64url(parts[1]))) as Record<string, unknown>,
      sig: unb64url(parts[2]),
      signed: utf8(parts[0] + "." + parts[1]),
    };
  } catch {
    throw new HttpError(401, "bad_token", "not a JWT");
  }
}

async function verifyWith(jwk: Jwk, alg: string, sig: Uint8Array, signed: Uint8Array): Promise<boolean> {
  try {
    if (alg === "RS256") {
      const k = await crypto.subtle.importKey("jwk", jwk, { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" }, false, ["verify"]);
      return await crypto.subtle.verify("RSASSA-PKCS1-v1_5", k, sig, signed);
    }
    if (alg === "ES256") {
      const k = await crypto.subtle.importKey("jwk", jwk, { name: "ECDSA", namedCurve: "P-256" }, false, ["verify"]);
      return await crypto.subtle.verify({ name: "ECDSA", hash: "SHA-256" }, k, sig, signed);
    }
  } catch { /* fall through */ }
  return false;
}

export async function verifyToken(token: string, ctx: Ctx): Promise<Actor> {
  const { header, claims, sig, signed } = parseJwt(token);
  const alg = header.alg ?? "";
  if (alg !== "RS256" && alg !== "ES256") throw new HttpError(401, "bad_token", "unsupported algorithm");
  const iss = String(claims.iss ?? "");
  const cfg = issuers(ctx.env).find((i) => i.issuer === iss);
  if (!cfg) throw new HttpError(401, "unknown_issuer");
  const aud = ([] as unknown[]).concat(claims.aud ?? []).map(String);
  if (!aud.includes(cfg.audience)) throw new HttpError(401, "bad_audience");
  const nowS = Math.floor(ctx.now / 1000);
  if (typeof claims.exp !== "number" || claims.exp + 30 < nowS) throw new HttpError(401, "token_expired");
  if (typeof claims.nbf === "number" && claims.nbf - 30 > nowS) throw new HttpError(401, "token_not_yet_valid");
  const jwksUri = cfg.jwks_uri ?? `${iss.replace(/\/$/, "")}/.well-known/jwks.json`;
  const jwks = (await ctx.fetchJwks(jwksUri)) as { keys?: Jwk[] };
  const keys = (jwks.keys ?? []).filter((k) => (!header.kid || k.kid === header.kid) && (!k.use || k.use === "sig"));
  let ok = false;
  for (const k of keys) if (await verifyWith(k, alg, sig, signed)) { ok = true; break; }
  if (!ok) throw new HttpError(401, "bad_signature");
  const sub = String(claims.sub ?? "");
  if (!sub) throw new HttpError(401, "bad_token", "no subject");
  const email = typeof claims.email === "string" && claims.email_verified !== false ? claims.email.toLowerCase() : "";
  return { issuer: iss, sub, email };
}

export function bearer(req: Request): string | null {
  const a = req.headers.get("authorization");
  if (a && /^Bearer\s+/i.test(a)) return a.replace(/^Bearer\s+/i, "").trim();
  return req.headers.get("cf-access-jwt-assertion");
}

/** Resolve an OIDC token to a verified identity (no tenant yet). */
export async function actorFromRequest(req: Request, ctx: Ctx): Promise<Actor> {
  const pre = (ctx as Ctx & { actor?: Actor }).actor;          // a browser session already verified by src/web.ts
  if (pre) return pre;
  const t = bearer(req);
  if (!t) throw new HttpError(401, "unauthenticated", "sign in with your organisation's identity provider");
  return verifyToken(t, ctx);
}
