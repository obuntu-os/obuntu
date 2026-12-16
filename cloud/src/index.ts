// Obuntu Cloud: Cloudflare Worker entry. Experimental prototype.
import { HttpError, type Ctx, type Env } from "./types.ts";
import { json } from "./util.ts";
import * as admin from "./admin.ts";
import * as device from "./device.ts";
import { renewExpiring } from "./policy.ts";

type Handler = (ctx: Ctx, req: Request, ...p: string[]) => Promise<Response>;
const routes: [string, RegExp, Handler][] = [];
const add = (m: string, path: string, h: Handler) =>
  routes.push([m, new RegExp("^" + path.replace(/:[a-z]+/g, "([0-9a-zA-Z_-]+)") + "$"), h]);

add("POST", "/v1/enrol", device.enrol);
add("GET", "/v1/device/policy", device.policyFor);
add("POST", "/v1/device/checkin", device.checkin);
add("POST", "/v1/device/leave", device.leave);

add("POST", "/v1/tenants", admin.createTenant);
add("GET", "/v1/tenant", admin.tenantInfo);
add("PUT", "/v1/tenant/rings", admin.setRings);
add("POST", "/v1/admins", admin.addAdmin);
add("GET", "/v1/admins", admin.listAdmins);
add("PATCH", "/v1/admins/:id", admin.setAdminRole);
add("DELETE", "/v1/admins/:id", admin.removeAdmin);
add("POST", "/v1/join-codes", admin.createJoinCode);
add("GET", "/v1/devices", admin.listDevices);
add("GET", "/v1/devices/:id", admin.getDevice);
add("PATCH", "/v1/devices/:id", admin.patchDevice);
add("DELETE", "/v1/devices/:id", admin.revokeDevice);
add("POST", "/v1/devices/:id/actions", admin.requestAction);
add("POST", "/v1/policy", admin.publishPolicy);
add("GET", "/v1/policy", admin.listPolicies);
add("GET", "/v1/policy/:serial", (c, r, s) => admin.getPolicy(c, r, Number(s)));
add("GET", "/v1/compliance", admin.compliance);
add("GET", "/v1/audit", admin.auditLog);

const jwksCache = new Map<string, { at: number; v: unknown }>();
async function fetchJwks(uri: string): Promise<unknown> {
  const hit = jwksCache.get(uri);
  if (hit && Date.now() - hit.at < 10 * 60_000) return hit.v;
  const r = await fetch(uri, { headers: { accept: "application/json" } });
  if (!r.ok) throw new HttpError(502, "jwks_unavailable");
  const v = await r.json();
  jwksCache.set(uri, { at: Date.now(), v });
  return v;
}

export async function handle(req: Request, env: Env, over: Partial<Ctx> = {}): Promise<Response> {
  const ctx: Ctx = { env, now: Date.now(), fetchJwks, ...over };
  const url = new URL(req.url);
  try {
    if (url.pathname === "/healthz") return json({ ok: true });
    let pathMatched = false;
    for (const [m, re, h] of routes) {
      const hit = re.exec(url.pathname);
      if (!hit) continue;
      pathMatched = true;
      if (m !== req.method) continue;
      return await h(ctx, req, ...hit.slice(1));
    }
    throw pathMatched ? new HttpError(405, "method_not_allowed") : new HttpError(404, "not_found");
  } catch (e) {
    if (e instanceof HttpError) return json({ error: e.code, message: e.message }, e.status);
    console.error("unhandled", e instanceof Error ? e.message : "error");     // never log request bodies
    return json({ error: "internal" }, 500);
  }
}

export default {
  fetch: (req: Request, env: Env) => handle(req, env),
  scheduled: async (_e: unknown, env: Env) => { await renewExpiring({ env, now: Date.now(), fetchJwks }); },
};
