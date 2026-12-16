// First-time data for a self-hosted console: the master key file, the organisation (one tenant) with
// its policy-signing key, and optionally an invited first administrator. Idempotent.
//   node selfhost/setup.ts --db FILE --key-file FILE --org NAME [--owner-email E --issuer URL]
import { existsSync, mkdirSync, readFileSync, writeFileSync, chmodSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { b64, minisignFingerprint, newSigningKey, randomBytes, randomId, wrapKey } from "../src/crypto.ts";
import { openDb } from "./d1.ts";

function arg(name: string): string | undefined { const i = process.argv.indexOf(`--${name}`); return i > 0 ? process.argv[i + 1] : undefined; }

export async function setupData(o: { db: string; keyFile: string; org: string; migrations?: string; ownerEmail?: string; issuer?: string }) {
  mkdirSync(dirname(o.keyFile), { recursive: true, mode: 0o700 });
  if (!existsSync(o.keyFile)) { writeFileSync(o.keyFile, b64(randomBytes(32)) + "\n", { mode: 0o600 }); chmodSync(o.keyFile, 0o600); }
  const master = readFileSync(o.keyFile, "utf8").trim();
  const db = openDb(o.db, o.migrations ?? join(resolve(import.meta.dirname, ".."), "migrations"));
  let t = await db.prepare("SELECT id, name, signing_pub FROM tenants ORDER BY created_at LIMIT 1").first<{ id: string; name: string; signing_pub: string }>();
  let created = false;
  if (!t) {
    if (!/^[^\u0000-\u001f<>]{1,80}$/.test(o.org)) throw new Error("the organisation name is not valid");
    const k = await newSigningKey(), id = randomId();
    await db.prepare("INSERT INTO tenants (id, name, created_at, signing_mode, signing_pub, signing_priv) VALUES (?,?,?,?,?,?)")
      .bind(id, o.org, Date.now(), "service", k.pubLine, await wrapKey(master, k.pkcs8, id)).run();
    t = { id, name: o.org, signing_pub: k.pubLine }; created = true;
  }
  if (o.ownerEmail && o.issuer) {
    const email = o.ownerEmail.toLowerCase();
    if (!/^[^\s@]{1,64}@[^\s@]{1,190}$/.test(email)) throw new Error("the owner e-mail is not valid");
    const has = await db.prepare("SELECT id FROM admins WHERE tenant_id=? AND issuer=? AND email=?").bind(t.id, o.issuer, email).first();
    if (!has) await db.prepare("INSERT INTO admins (id, tenant_id, issuer, sub, email, role, created_at) VALUES (?,?,?,?,?,?,?)")
      .bind(randomId(), t.id, o.issuer, null, email, "owner", Date.now()).run();
  }
  const out = { tenant_id: t.id, name: t.name, created, fingerprint: await minisignFingerprint(t.signing_pub) };
  db.raw.close();
  return out;
}

if (import.meta.main) {
  const db = arg("db"), keyFile = arg("key-file"), org = arg("org");
  if (!db || !keyFile || !org) { console.error("usage: setup.ts --db FILE --key-file FILE --org NAME [--owner-email E --issuer URL]"); process.exit(2); }
  console.log(JSON.stringify(await setupData({ db, keyFile, org, ownerEmail: arg("owner-email"), issuer: arg("issuer") })));
}
