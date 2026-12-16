// Minimal structural types so the service builds and tests without @cloudflare/workers-types.
// Cloudflare's D1Database satisfies D1Like; the tests use a node:sqlite adapter.
export interface D1Stmt {
  bind(...v: unknown[]): D1Stmt;
  first<T = Record<string, unknown>>(): Promise<T | null>;
  all<T = Record<string, unknown>>(): Promise<{ results: T[] }>;
  run(): Promise<{ meta: { changes?: number } }>;
}
export interface D1Like {
  prepare(q: string): D1Stmt;
}

export interface Env {
  DB: D1Like;
  /** base64 of 32 random bytes; wraps tenant signing keys at rest (wrangler secret). */
  MASTER_KEY: string;
  /** JSON: [{issuer, audience, jwks_uri?, name?}] */
  OIDC_ISSUERS: string;
  ALLOW_SIGNUP?: string;
  PUBLIC_URL?: string;
}

export type Role = "owner" | "admin" | "helpdesk" | "auditor";
export interface Actor { issuer: string; sub: string; email: string }
export interface Ctx {
  env: Env;
  now: number;                       // ms since epoch (injectable for tests)
  fetchJwks: (uri: string) => Promise<unknown>;
}

export class HttpError extends Error {
  status: number;
  code: string;
  constructor(status: number, code: string, message?: string) {
    super(message ?? code);
    this.status = status;
    this.code = code;
  }
}
