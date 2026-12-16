// A D1-compatible wrapper over node:sqlite, so the SAME Worker code runs on the directory server.
import { DatabaseSync } from "node:sqlite";
import { readdirSync, readFileSync } from "node:fs";
import type { D1Like, D1Stmt } from "../src/types.ts";

export function openDb(path: string, migrationsDir: string): D1Like & { raw: DatabaseSync } {
  const raw = new DatabaseSync(path);
  raw.exec("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000");
  raw.exec("CREATE TABLE IF NOT EXISTS d1_migrations (name TEXT PRIMARY KEY)");
  const done = new Set((raw.prepare("SELECT name FROM d1_migrations").all() as { name: string }[]).map((r) => r.name));
  for (const f of readdirSync(migrationsDir).filter((n) => n.endsWith(".sql")).sort()) {
    if (done.has(f)) continue;
    raw.exec("BEGIN");
    try { raw.exec(readFileSync(`${migrationsDir}/${f}`, "utf8")); raw.prepare("INSERT INTO d1_migrations (name) VALUES (?)").run(f); raw.exec("COMMIT"); }
    catch (e) { raw.exec("ROLLBACK"); throw e; }
  }
  const mk = (q: string, params: unknown[] = []): D1Stmt => ({
    bind: (...v) => mk(q, v),
    first: async <T>() => (raw.prepare(q).get(...(params as never[])) as T | undefined) ?? null,
    all: async <T>() => ({ results: raw.prepare(q).all(...(params as never[])) as T[] }),
    run: async () => ({ meta: { changes: Number(raw.prepare(q).run(...(params as never[])).changes) } }),
  });
  return { prepare: (q) => mk(q), raw };
}
