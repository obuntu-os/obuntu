import { test } from "node:test";
import assert from "node:assert/strict";
import { CAPS, can, normaliseRole } from "../src/roles.ts";
import { FakeDevice, makeWorld, newCode, newTenant } from "./helpers.ts";

async function seats(w: Awaited<ReturnType<typeof makeWorld>>, ownerTok: string) {
  const out: Record<string, string> = {};
  for (const role of ["admin", "helpdesk", "auditor"]) {
    assert.equal((await w.api("POST", "/v1/admins", ownerTok, { email: `${role}@example.com`, role })).status, 201);
    out[role] = await w.admin(role);
    assert.equal((await w.api("GET", "/v1/devices", out[role])).status, 200);     // binds the invitation
  }
  return out;
}

test("role table: legacy viewer is auditor, unknown roles are refused", async () => {
  assert.equal(normaliseRole("viewer"), "auditor");
  assert.equal(normaliseRole("root"), null);
  assert.ok(can("owner", "admins.manage") && !can("admin", "admins.manage"));
  assert.ok(!can("helpdesk", "policy.publish") && !can("auditor", "joincode.create"));
  for (const c of Object.keys(CAPS)) assert.ok(can("owner", c as keyof typeof CAPS), `owner can ${c}`);
  const w = await makeWorld();
  const a = await newTenant(w, "Acme", "alice");
  assert.equal((await w.api("POST", "/v1/admins", a.tok, { email: "x@example.com", role: "superuser" })).data.error, "bad_field");
});

test("every admin route enforces the role table", async () => {
  const w = await makeWorld();
  const a = await newTenant(w, "Acme", "alice");
  const s = await seats(w, a.tok);
  const dev = await new FakeDevice(w, "pc-01").keys();
  assert.equal((await dev.enrol(await newCode(w, a.tok))).status, 201);
  const id = (await w.api("GET", "/v1/devices", a.tok)).data.devices[0].id as string;
  const status = async (who: string, m: string, p: string, body?: unknown) => (await w.api(m, p, who, body)).status;
  const pol = { settings: { screen: { lock_after_seconds: 300 } } };

  // reads: everyone; audit + signed policies: not helpdesk
  for (const r of ["owner", "admin", "helpdesk", "auditor"]) {
    const tok = r === "owner" ? a.tok : s[r];
    assert.equal(await status(tok, "GET", "/v1/devices"), 200, r);
    assert.equal(await status(tok, "GET", "/v1/compliance"), 200, r);
    assert.equal(await status(tok, "GET", "/v1/tenant"), 200, r);
  }
  assert.equal(await status(s.helpdesk, "GET", "/v1/audit"), 403);
  assert.equal(await status(s.helpdesk, "GET", "/v1/policy"), 403);
  assert.equal(await status(s.auditor, "GET", "/v1/audit"), 200);
  assert.equal(await status(s.auditor, "GET", "/v1/policy"), 200);

  // auditor: strictly read-only
  assert.equal((await w.api("POST", "/v1/join-codes", s.auditor, {})).data.error, "read_only");
  assert.equal(await status(s.auditor, "POST", "/v1/policy", pol), 403);
  assert.equal(await status(s.auditor, "POST", `/v1/devices/${id}/actions`, { kind: "lock" }), 403);
  assert.equal(await status(s.auditor, "PATCH", `/v1/devices/${id}`, { groups: ["x"] }), 403);
  assert.equal(await status(s.auditor, "DELETE", `/v1/devices/${id}`), 403);
  assert.equal(await status(s.auditor, "PUT", "/v1/tenant/rings", { rings: { standard: 0 } }), 403);

  // helpdesk: join codes and lock only
  assert.equal(await status(s.helpdesk, "POST", "/v1/join-codes", {}), 201);
  assert.equal(await status(s.helpdesk, "POST", `/v1/devices/${id}/actions`, { kind: "lock" }), 201);
  assert.equal(await status(s.helpdesk, "POST", `/v1/devices/${id}/actions`, { kind: "wipe_request" }), 403);
  assert.equal(await status(s.helpdesk, "POST", "/v1/policy", pol), 403);
  assert.equal(await status(s.helpdesk, "PATCH", `/v1/devices/${id}`, { groups: ["x"] }), 403);
  assert.equal(await status(s.helpdesk, "DELETE", `/v1/devices/${id}`), 403);
  assert.equal(await status(s.helpdesk, "PUT", "/v1/tenant/rings", { rings: { standard: 0 } }), 403);
  assert.equal(await status(s.helpdesk, "POST", "/v1/admins", { email: "n@example.com" }), 403);

  // admin: everything except managing administrators
  assert.equal(await status(s.admin, "POST", "/v1/policy", pol), 201);
  assert.equal(await status(s.admin, "PATCH", `/v1/devices/${id}`, { groups: ["finance"] }), 200);
  assert.equal(await status(s.admin, "POST", `/v1/devices/${id}/actions`, { kind: "wipe_request" }), 201);
  assert.equal(await status(s.admin, "POST", "/v1/admins", { email: "n@example.com" }), 403);
  assert.equal(await status(s.admin, "DELETE", `/v1/devices/${id}`), 200);
  assert.equal((await w.api("POST", "/v1/admins", s.admin, { email: "n@example.com" })).data.error, "owner_only");
});

test("permissions policy section is accepted and signed; roles are listed; owner manages admins", async () => {
  const w = await makeWorld();
  const a = await newTenant(w, "Acme", "alice");
  const s = await seats(w, a.tok);
  const perm = { permissions: { groups: { admin: "Obuntu Admins" }, members: { admin: ["alice"] }, roles: { helpdesk: { printers: true } } } };
  const r = await w.api("POST", "/v1/policy", s.admin, { settings: perm, targets: ["group:finance"] });
  assert.equal(r.status, 201);
  const got = await w.api("GET", `/v1/policy/${r.data.serial}`, s.auditor);
  assert.equal(JSON.parse(got.data.bundle).permissions.groups.admin, "Obuntu Admins");

  const list = await w.api("GET", "/v1/admins", s.auditor);
  assert.equal(list.status, 200);
  assert.deepEqual(list.data.roles["policy.publish"], ["owner", "admin"]);
  assert.equal((await w.api("GET", "/v1/admins", s.helpdesk)).status, 403);
  const hd = list.data.admins.find((x: any) => x.role === "helpdesk").id;
  assert.equal((await w.api("PATCH", `/v1/admins/${hd}`, s.admin, { role: "admin" })).status, 403);
  assert.equal((await w.api("PATCH", `/v1/admins/${hd}`, a.tok, { role: "auditor" })).status, 200);
  assert.equal((await w.api("POST", "/v1/join-codes", s.helpdesk, {})).data.error, "read_only");   // demoted, effective at once
  assert.equal((await w.api("PATCH", `/v1/admins/${hd}`, a.tok, { role: "nonsense" })).status, 400);
  // the last owner cannot be demoted or removed
  const me = list.data.admins.find((x: any) => x.role === "owner").id;
  assert.equal((await w.api("PATCH", `/v1/admins/${me}`, a.tok, { role: "admin" })).data.error, "last_owner");
  assert.equal((await w.api("DELETE", `/v1/admins/${me}`, a.tok)).data.error, "last_owner");
  assert.equal((await w.api("DELETE", `/v1/admins/${hd}`, a.tok)).status, 200);
  assert.equal((await w.api("GET", "/v1/devices", s.helpdesk)).data.error, "not_an_admin");
  // another tenant's admin ids are not reachable
  const b = await newTenant(w, "Other", "bob");
  assert.equal((await w.api("PATCH", `/v1/admins/${me}`, b.tok, { role: "auditor" })).status, 404);
});

test("migration 0002 turns existing viewers into auditors and keeps the indexes", async () => {
  const { DatabaseSync } = await import("node:sqlite");
  const { readFileSync } = await import("node:fs");
  const db = new DatabaseSync(":memory:");
  const m = (f: string) => readFileSync(`${import.meta.dirname}/../migrations/${f}`, "utf8");
  db.exec(m("0001_init.sql"));
  db.exec("INSERT INTO tenants (id,name,created_at,signing_mode,signing_pub) VALUES ('t','T',1,'byo','RWx')");
  for (const [i, r] of ["owner", "admin", "viewer"].entries())
    db.exec(`INSERT INTO admins (id,tenant_id,issuer,sub,email,role,created_at) VALUES ('a${i}','t','i','s${i}','e${i}@x','${r}',1)`);
  db.exec(m("0002_roles.sql"));
  assert.deepEqual((db.prepare("SELECT role FROM admins ORDER BY id").all() as { role: string }[]).map((x) => x.role), ["owner", "admin", "auditor"]);
  assert.throws(() => db.exec("INSERT INTO admins (id,tenant_id,issuer,role,created_at) VALUES ('z','t','i','viewer',1)"));
  assert.throws(() => db.exec("INSERT INTO admins (id,tenant_id,issuer,sub,role,created_at) VALUES ('y','t','i','s0','admin',1)"));   // unique index kept
});
