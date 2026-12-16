// Self-hosted Obuntu console: the SAME Worker code (src/web.ts + src/index.ts) on Node with SQLite.
//   node selfhost/server.ts            configuration comes from environment variables (see docs/OBUNTU-CLOUD.md)
// Binds to loopback by default; put HTTPS in front (TLS_CERT/TLS_KEY here, a reverse proxy, or obuntu-tunnel).
import { createServer as createHttp, type IncomingMessage, type ServerResponse } from "node:http";
import { createServer as createHttps } from "node:https";
import { readFileSync, statSync, existsSync } from "node:fs";
import { extname, join, normalize, resolve, sep } from "node:path";
import { openDb } from "./d1.ts";
import { makeDirAuth } from "./dirauth.ts";
import { handleWeb, type WebCtx, type WebEnv } from "../src/web.ts";
import { renewExpiring } from "../src/policy.ts";

const MIME: Record<string, string> = { ".html": "text/html; charset=utf-8", ".js": "text/javascript; charset=utf-8", ".css": "text/css; charset=utf-8",
  ".svg": "image/svg+xml", ".png": "image/png", ".woff2": "font/woff2", ".json": "application/json", ".webmanifest": "application/manifest+json", ".txt": "text/plain; charset=utf-8" };

export interface ServerCfg {
  db: string; publicDir: string; migrations: string; masterKeyFile: string; publicUrl: string;
  listen?: string; port?: number; tlsCert?: string; tlsKey?: string; trustProxy?: "none" | "cloudflare" | "xff";
  env?: Partial<WebEnv>; dirAuth?: WebCtx["dirAuth"]; http?: WebCtx["http"];
}

export function cfgFromEnv(e: NodeJS.ProcessEnv): ServerCfg {
  const need = (k: string) => { const v = e[k]; if (!v) throw new Error(`${k} is not set`); return v; };
  const here = resolve(import.meta.dirname, "..");
  const realm = e.DIRECTORY_REALM;
  return {
    db: need("OBUNTU_CONSOLE_DB"), masterKeyFile: need("OBUNTU_CONSOLE_MASTER_KEY_FILE"), publicUrl: need("PUBLIC_URL"),
    publicDir: e.OBUNTU_CONSOLE_PUBLIC ?? join(here, "console/public"), migrations: e.OBUNTU_CONSOLE_MIGRATIONS ?? join(here, "migrations"),
    listen: e.LISTEN ?? "127.0.0.1", port: Number(e.PORT ?? 8787), tlsCert: e.TLS_CERT, tlsKey: e.TLS_KEY,
    trustProxy: (e.TRUST_PROXY as ServerCfg["trustProxy"]) ?? "none",
    env: { OIDC_ISSUERS: e.OIDC_ISSUERS ?? "[]", OIDC_CLIENT_SECRET: e.OIDC_CLIENT_SECRET, CONSOLE_ISSUER: e.CONSOLE_ISSUER,
      DIRECTORY_REALM: realm, DIRECTORY_ROLES: e.DIRECTORY_ROLES, DIRECTORY_TENANT: e.DIRECTORY_TENANT, ALLOW_SIGNUP: "0" },
    dirAuth: realm ? makeDirAuth({ realm, uri: e.DIRECTORY_LDAP_URI ?? "ldaps://127.0.0.1", caFile: e.DIRECTORY_CA, ldapsearch: e.LDAPSEARCH }) : undefined,
  };
}

function staticFile(root: string, urlPath: string): Response {
  let rel = decodeURIComponent(urlPath === "/" ? "/index.html" : urlPath);
  if (rel.includes("\0")) return new Response("bad request", { status: 400 });
  const full = normalize(join(root, rel));
  if (full !== root && !full.startsWith(root + sep)) return new Response("not found", { status: 404 });
  try {
    if (!statSync(full).isFile()) throw new Error();
    return new Response(readFileSync(full), { headers: { "content-type": MIME[extname(full)] ?? "application/octet-stream", "cache-control": "no-cache" } });
  } catch { return new Response("not found", { status: 404 }); }
}

export function makeServer(cfg: ServerCfg) {
  const db = openDb(cfg.db, cfg.migrations);
  const master = readFileSync(cfg.masterKeyFile, "utf8").trim();
  const env: WebEnv = { DB: db, MASTER_KEY: master, OIDC_ISSUERS: "[]", PUBLIC_URL: cfg.publicUrl, ...cfg.env };
  const root = resolve(cfg.publicDir);
  const base = new URL(cfg.publicUrl);
  const handler = async (req: IncomingMessage, res: ServerResponse) => {
    try {
      const chunks: Buffer[] = []; let size = 0;
      for await (const c of req) { size += (c as Buffer).length; if (size > 2 * 1024 * 1024) { res.writeHead(413).end(); return; } chunks.push(c as Buffer); }
      const headers = new Headers();
      for (const [k, v] of Object.entries(req.headers)) if (v !== undefined) headers.set(k, Array.isArray(v) ? v.join(", ") : v);
      // never trust client-supplied identity headers; set the peer ourselves
      const sock = req.socket.remoteAddress ?? "";
      const loop = sock === "127.0.0.1" || sock === "::1" || sock === "::ffff:127.0.0.1";
      let peer = sock.replace(/^::ffff:/, "");
      if (cfg.trustProxy === "cloudflare" && loop && headers.get("cf-connecting-ip")) peer = headers.get("cf-connecting-ip")!;
      else if (cfg.trustProxy === "xff" && loop && headers.get("x-forwarded-for")) peer = headers.get("x-forwarded-for")!.split(",").pop()!.trim();
      headers.delete("cf-connecting-ip"); headers.delete("cf-access-jwt-assertion"); headers.set("cf-connecting-ip", peer);
      const url = new URL(req.url ?? "/", base);
      const r = await handleWeb(new Request(url, { method: req.method, headers, body: ["GET", "HEAD"].includes(req.method ?? "GET") || !chunks.length ? undefined : Buffer.concat(chunks) }),
        env, { assets: async (rq) => staticFile(root, new URL(rq.url).pathname), dirAuth: cfg.dirAuth, ...(cfg.http ? { http: cfg.http } : {}) });
      const out = Object.fromEntries([...r.headers].filter(([k]) => k !== "set-cookie"));
      const cookies = r.headers.getSetCookie();
      res.writeHead(r.status, { ...out, ...(cookies.length ? { "set-cookie": cookies } : {}) });
      res.end(req.method === "HEAD" ? undefined : Buffer.from(await r.arrayBuffer()));
    } catch (e) {
      console.error("server error", e instanceof Error ? e.message : "error");
      if (!res.headersSent) res.writeHead(500);
      res.end();
    }
  };
  const server = cfg.tlsCert && cfg.tlsKey ? createHttps({ cert: readFileSync(cfg.tlsCert), key: readFileSync(cfg.tlsKey) }, handler) : createHttp(handler);
  // the Cloudflare cron's job: re-sign policies that are about to expire
  const timer = setInterval(() => { renewExpiring({ env, now: Date.now(), fetchJwks: async () => ({}) }).catch(() => {}); }, 6 * 3_600_000);
  timer.unref();
  return { server, env, db, close: () => { clearInterval(timer); server.close(); db.raw.close(); } };
}

if (import.meta.main) {
  const cfg = cfgFromEnv(process.env);
  if (!existsSync(cfg.publicDir)) throw new Error(`no console files in ${cfg.publicDir}`);
  if (base(cfg).protocol !== "https:" && !["127.0.0.1", "localhost"].includes(base(cfg).hostname))
    console.warn("PUBLIC_URL is not https: session cookies will not be Secure. Put HTTPS in front before real use.");
  const s = makeServer(cfg);
  s.server.listen(cfg.port, cfg.listen, () => console.log(`obuntu console listening on ${cfg.listen}:${cfg.port} (${cfg.publicUrl})`));
  for (const sig of ["SIGTERM", "SIGINT"] as const) process.on(sig, () => { s.close(); process.exit(0); });
}
function base(c: ServerCfg) { return new URL(c.publicUrl); }
