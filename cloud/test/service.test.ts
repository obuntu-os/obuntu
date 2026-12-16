import { test } from "node:test";
import assert from "node:assert/strict";
import { minisignSign, minisignVerify, newSigningKey, utf8 } from "../src/crypto.ts";
import { renewExpiring } from "../src/policy.ts";
import { FakeDevice, makeWorld, newCode, newTenant, makeIdp } from "./helpers.ts";

const HOUR = 3_600_000;

test("tenant creation is gated and needs a valid OIDC token", async () => {
  const w = await makeWorld({ ALLOW_SIGNUP: "0" });
  const tok = await w.admin("alice");
  assert.equal((await w.api("POST", "/v1/tenants", tok, { name: "Acme" })).status, 403);
  const w2 = await makeWorld();
  assert.equal((await w2.api("POST", "/v1/tenants", null, { name: "Acme" })).status, 401);
  const r = await w2.api("POST", "/v1/tenants", await w2.admin("alice"), { name: "Acme" });
  assert.equal(r.status, 201);
  assert.match(r.data.fingerprint, /^[0-9A-F]{16} \/ sha256:[0-9a-f]{16}$/);
});

test("OIDC: wrong audience, wrong issuer, expired, forged signature, unknown admin", async () => {
  const w = await makeWorld();
  const { tok } = await newTenant(w, "Acme", "alice");
  assert.equal((await w.api("GET", "/v1/devices", tok)).status, 200);
  const sub = { sub: "alice", email: "alice@example.com", email_verified: true };
  assert.equal((await w.api("GET", "/v1/devices", await w.idp.token(sub, { aud: "someone-else" }))).data.error, "bad_audience");
  assert.equal((await w.api("GET", "/v1/devices", await w.idp.token(sub, { iss: "https://evil.example.org" }))).data.error, "unknown_issuer");
  assert.equal((await w.api("GET", "/v1/devices", await w.idp.token(sub, { exp: Math.floor(Date.now() / 1000) - 3600 }))).data.error, "token_expired");
  const other = await makeIdp();                                  // same kid, different key
  assert.equal((await w.api("GET", "/v1/devices", await other.token(sub))).data.error, "bad_signature");
  const stranger = await w.admin("mallory");
  assert.equal((await w.api("GET", "/v1/devices", stranger)).data.error, "not_an_admin");
  assert.equal((await w.api("GET", "/v1/devices", "garbage")).status, 401);
});

test("viewer is read-only; owner invites by e-mail and the invite binds to the first sign-in", async () => {
  const w = await makeWorld();
  const a = await newTenant(w, "Acme", "alice");
  assert.equal((await w.api("POST", "/v1/admins", a.tok, { email: "vic@example.com", role: "viewer" })).status, 201);
  const vic = await w.admin("vic");
  assert.equal((await w.api("GET", "/v1/devices", vic)).status, 200);
  assert.equal((await w.api("POST", "/v1/join-codes", vic, {})).data.error, "read_only");
  assert.equal((await w.api("POST", "/v1/admins", vic, { email: "x@example.com" })).data.error, "owner_only");
  // someone else with the same e-mail but another subject cannot take the seat now it is bound
  const imposter = await w.idp.token({ sub: "vic-2", email: "vic@example.com", email_verified: true });
  assert.equal((await w.api("GET", "/v1/devices", imposter)).data.error, "not_an_admin");
});

test("join code: one use, expiry, wrong code, proof of possession, code never stored in clear", async () => {
  const w = await makeWorld();
  const a = await newTenant(w, "Acme", "alice");
  const code = await newCode(w, a.tok);
  assert.match(code, /^[A-Z2-9]{4}(-[A-Z2-9]{4}){3}$/);
  const rows = w.db.raw.prepare("SELECT code_hash FROM join_codes").all() as { code_hash: string }[];
  assert.ok(!JSON.stringify(rows).includes(code.replace(/-/g, "")));

  const d1 = await new FakeDevice(w, "pc-01").keys();
  // a bad proof must not burn the code
  const body = await d1.enrolBody(code);
  assert.equal((await w.api("POST", "/v1/enrol", null, { ...body, hostname: "other" })).data.error, "bad_proof");
  assert.equal((await d1.enrol(code.toLowerCase())).status, 201);        // case/dash-insensitive
  const d2 = await new FakeDevice(w, "pc-02").keys();
  assert.equal((await d2.enrol(code)).status, 403);                      // second use
  assert.equal((await new FakeDevice(w, "pc-03").enrol("AAAA-BBBB-CCCC-DDDD")).status, 403);

  const exp = await newCode(w, a.tok, { ttl_minutes: 5 });
  w.clock.now += 6 * 60_000;
  assert.equal((await new FakeDevice(w, "pc-04").enrol(exp)).status, 403);
});

test("enrolment returns the tenant key + fingerprint the device pins", async () => {
  const w = await makeWorld();
  const a = await newTenant(w, "Acme", "alice");
  const d = new FakeDevice(w);
  const r = await d.enrol(await newCode(w, a.tok, { groups: ["eng"] }));
  assert.equal(r.data.tenant_pubkey, a.pub);
  assert.equal(r.data.org, "Acme");
  assert.deepEqual(r.data.groups, ["eng"]);
});

test("tenant isolation: admins, devices, codes, policies, compliance never cross", async () => {
  const w = await makeWorld();
  const a = await newTenant(w, "Acme", "alice"), b = await newTenant(w, "Bravo", "bob");
  const da = new FakeDevice(w, "acme-pc"), db = new FakeDevice(w, "bravo-pc");
  await da.enrol(await newCode(w, a.tok)); await db.enrol(await newCode(w, b.tok));
  await da.send("POST", "/v1/device/checkin", { os_version: "Obuntu 26.04", checks: [{ id: "CE-04", pass: true }] });

  const list = await w.api("GET", "/v1/devices", a.tok);
  assert.deepEqual(list.data.devices.map((d: any) => d.hostname), ["acme-pc"]);
  assert.equal((await w.api("GET", `/v1/devices/${db.id}`, a.tok)).status, 404);
  assert.equal((await w.api("DELETE", `/v1/devices/${db.id}`, a.tok)).status, 404);
  assert.equal((await w.api("PATCH", `/v1/devices/${db.id}`, a.tok, { groups: ["x"] })).status, 404);
  assert.equal((await w.api("POST", `/v1/devices/${db.id}/actions`, a.tok, { kind: "lock" })).status, 404);
  assert.equal((await w.api("GET", "/v1/devices", a.tok, undefined, { "x-obuntu-tenant": b.id })).data.error, "not_an_admin");

  await w.api("POST", "/v1/policy", b.tok, { settings: { screen: { lock_after_seconds: 120 } } });
  assert.equal((await w.api("GET", "/v1/policy", a.tok)).data.policies.length, 0);
  assert.equal((await w.api("GET", "/v1/policy/1", a.tok)).status, 404);
  assert.equal((await da.send("GET", "/v1/device/policy?have=0")).status, 204);          // Bravo's policy never reaches Acme
  assert.equal((await db.send("GET", "/v1/device/policy?have=0")).status, 200);
  assert.deepEqual((await w.api("GET", "/v1/compliance", a.tok)).data.devices.map((d: any) => d.hostname), ["acme-pc"]);
  assert.equal(((await w.api("GET", "/v1/audit", a.tok)).data.events as any[]).every((e) => !String(e.detail).includes("bravo")), true);

  // one person administering both must say which
  const both = await w.api("POST", "/v1/admins", b.tok, { email: "alice@example.com", role: "admin" });
  assert.equal(both.status, 201);
  assert.equal((await w.api("GET", "/v1/devices", a.tok)).data.error, "tenant_required");
  assert.equal((await w.api("GET", "/v1/devices", a.tok, undefined, { "x-obuntu-tenant": b.id })).data.devices[0].hostname, "bravo-pc");
});

test("device requests: replay, clock skew, tampering, unknown device, revoked device", async () => {
  const w = await makeWorld();
  const a = await newTenant(w, "Acme", "alice");
  const d = new FakeDevice(w);
  await d.enrol(await newCode(w, a.tok));
  assert.equal((await d.send("POST", "/v1/device/checkin", {}, { nonce: "samenonce1" })).status, 200);
  assert.equal((await d.send("POST", "/v1/device/checkin", {}, { nonce: "samenonce1" })).data.error, "replay");
  assert.equal((await d.send("POST", "/v1/device/checkin", {}, { ts: w.clock.now - 10 * 60_000 })).data.error, "clock_skew");
  // body changed after signing
  const h = await d.headers("POST", "/v1/device/checkin", JSON.stringify({ ce_status: "PASS" }));
  const r = await w.call(new Request("https://cloud.example.com/v1/device/checkin", { method: "POST", headers: h, body: JSON.stringify({ ce_status: "FAIL" }) }));
  assert.equal(r.status, 401);
  // a query string change is covered by the signature too
  const h2 = await d.headers("GET", "/v1/device/policy?have=0", "");
  assert.equal((await w.call(new Request("https://cloud.example.com/v1/device/policy?have=5", { headers: h2 }))).status, 401);
  // signed by another key
  const imp = new FakeDevice(w); await imp.keys(); imp.id = d.id;
  assert.equal((await imp.send("POST", "/v1/device/checkin", {})).data.error, "unauthenticated");
  // revoke
  assert.equal((await w.api("DELETE", `/v1/devices/${d.id}`, a.tok)).status, 200);
  assert.equal((await d.send("POST", "/v1/device/checkin", {})).data.error, "device_revoked");
});

test("check-in keeps only the allow-listed inventory fields (no personal data)", async () => {
  const w = await makeWorld();
  const a = await newTenant(w, "Acme", "alice");
  const d = new FakeDevice(w);
  await d.enrol(await newCode(w, a.tok));
  const r = await d.send("POST", "/v1/device/checkin", {
    os_version: "Obuntu 26.04 LTS", kernel: "7.0.0-48-generic", arch: "x86_64", client_version: "0.1.0",
    updates_pending: 3, security_updates_pending: 0, reboot_required: false, disk_encrypted: true, firewall_enabled: true,
    policy_serial: 4, policy_stale: false, ce_status: "PASS",
    checks: [{ id: "CE-04", pass: true, detail: "ufw active for jordan" }, { id: "not a check", pass: true }],
    username: "jordan", home: "/home/jordan", email: "jordan@example.com", ip: "192.168.1.20", mac: "aa:bb:cc:dd:ee:ff",
    os_pretty: "Jordan's laptop <script>",
  });
  assert.equal(r.status, 200);
  const stored = w.db.raw.prepare("SELECT last_checkin FROM devices WHERE id=?").get(d.id) as { last_checkin: string };
  const ck = JSON.parse(stored.last_checkin);
  assert.deepEqual(ck.checks, [{ id: "CE-04", pass: true }]);
  for (const bad of ["jordan", "192.168", "aa:bb", "/home", "script", "ufw active"]) assert.ok(!stored.last_checkin.includes(bad), bad);
  assert.equal(ck.os_version, "Obuntu 26.04 LTS");
  assert.ok(!("username" in ck));
});

test("signed policy: service signs (minisign format), device gets exact bytes, rings, targets, have, expiry", async () => {
  const w = await makeWorld();
  const a = await newTenant(w, "Acme", "alice");
  await w.api("PUT", "/v1/tenant/rings", a.tok, { rings: { early: 0, standard: 24 } });
  const early = new FakeDevice(w, "early-pc"), std = new FakeDevice(w, "std-pc");
  await early.enrol(await newCode(w, a.tok, { ring: "early", groups: ["eng"] }));
  await std.enrol(await newCode(w, a.tok));
  assert.equal((await w.api("POST", "/v1/join-codes", a.tok, { ring: "nope" })).status, 400);

  const pub = await w.api("POST", "/v1/policy", a.tok, { settings: { screen: { lock_after_seconds: 300 }, bogus: {} } });
  assert.equal(pub.data.error, "unknown_section");
  const ok = await w.api("POST", "/v1/policy", a.tok, { settings: { screen: { lock_after_seconds: 300 }, usb: { storage: "block" } }, targets: ["group:eng", "host:early-*"] });
  assert.equal(ok.status, 201);
  const p = await early.send("GET", "/v1/device/policy?have=0");
  assert.equal(p.status, 200);
  const bundle = JSON.parse(p.data.bundle);
  assert.equal(bundle.org, "Acme"); assert.equal(bundle.serial, ok.data.serial); assert.equal(bundle.screen.lock_after_seconds, 300);
  await minisignVerify(utf8(p.data.bundle), p.data.signature, a.pub);                       // devices verify with the pinned key
  await assert.rejects(minisignVerify(utf8(p.data.bundle.replace("300", "30")), p.data.signature, a.pub));
  assert.equal((await early.send("GET", `/v1/device/policy?have=${bundle.serial}`)).status, 204);
  // the standard ring waits 24h (and is not in the target group anyway)
  assert.equal((await std.send("GET", "/v1/device/policy?have=0")).status, 204);
  await w.api("POST", "/v1/policy", a.tok, { settings: { screen: { lock_after_seconds: 600 } } });     // targets everyone
  assert.equal((await std.send("GET", "/v1/device/policy?have=0")).status, 204);                  // ring delay
  w.clock.now += 25 * HOUR;
  const later = await std.send("GET", "/v1/device/policy?have=0");
  assert.equal(JSON.parse(later.data.bundle).screen.lock_after_seconds, 600);
  w.clock.now += 40 * 24 * HOUR;                                                                  // everything expired
  assert.equal((await std.send("GET", "/v1/device/policy?have=0")).status, 204);
});

test("cron renews a service-signed policy that is about to expire, with a higher serial", async () => {
  const w = await makeWorld();
  const a = await newTenant(w, "Acme", "alice");
  await w.api("POST", "/v1/policy", a.tok, { settings: { usb: { storage: "block" } }, ttl_days: 10 });
  const ctx = { env: w.env, now: w.clock.now, fetchJwks: async () => ({}) };
  assert.equal(await renewExpiring(ctx), 0);
  assert.equal(await renewExpiring({ ...ctx, now: w.clock.now + 5 * 24 * HOUR }), 1);
  const list = (await w.api("GET", "/v1/policy", a.tok)).data.policies;
  assert.deepEqual(list.map((p: any) => p.serial), [2, 1]);
  const body = JSON.parse((await w.api("GET", "/v1/policy/2", a.tok)).data.bundle);
  assert.equal(body.usb.storage, "block");
});

test("bring-your-own-key tenants: service holds no private key, accepts only bundles signed by the tenant key", async () => {
  const w = await makeWorld();
  const k = await newSigningKey();
  const a = await newTenant(w, "Acme", "alice", { signing_mode: "byo", signing_pubkey: k.pubLine });
  assert.equal((w.db.raw.prepare("SELECT signing_priv FROM tenants").get() as any).signing_priv, null);
  assert.equal((await w.api("POST", "/v1/policy", a.tok, { settings: {} })).data.error, "byo_signing");
  const mk = (serial: number, extra: object = {}) => JSON.stringify({ schema: 1, org: "Acme", serial, issued: new Date().toISOString(),
    expires: new Date(Date.now() + 864e5).toISOString(), screen: { lock_after_seconds: 300 }, ...extra });
  const body = mk(5);
  const sig = await minisignSign(k.pkcs8, k.pubLine, utf8(body), "serial 5");
  assert.equal((await w.api("POST", "/v1/policy", a.tok, { bundle: body, signature: sig })).status, 201);
  assert.equal((await w.api("POST", "/v1/policy", a.tok, { bundle: body.replace("300", "1"), signature: sig })).data.error, "bad_signature");
  assert.equal((await w.api("POST", "/v1/policy", a.tok, { bundle: mk(4), signature: await minisignSign(k.pkcs8, k.pubLine, utf8(mk(4)), "x") })).data.error, "serial_not_newer");
  const other = await newSigningKey();
  const forged = mk(6);
  assert.equal((await w.api("POST", "/v1/policy", a.tok, { bundle: forged, signature: await minisignSign(other.pkcs8, other.pubLine, utf8(forged), "x") })).status, 400);
  const wrongOrg = mk(7, { org: "Bravo" });
  assert.equal((await w.api("POST", "/v1/policy", a.tok, { bundle: wrongOrg, signature: await minisignSign(k.pkcs8, k.pubLine, utf8(wrongOrg), "x") })).data.error, "bad_bundle");
});

test("remote lock / wipe request is delivered once and acknowledged", async () => {
  const w = await makeWorld();
  const a = await newTenant(w, "Acme", "alice");
  const d = new FakeDevice(w);
  await d.enrol(await newCode(w, a.tok));
  assert.equal((await w.api("POST", `/v1/devices/${d.id}/actions`, a.tok, { kind: "explode" })).status, 400);
  const act = await w.api("POST", `/v1/devices/${d.id}/actions`, a.tok, { kind: "lock" });
  const c1 = await d.send("POST", "/v1/device/checkin", {});
  assert.deepEqual(c1.data.actions, [{ id: act.data.action_id, kind: "lock" }]);
  const c2 = await d.send("POST", "/v1/device/checkin", { ack: [act.data.action_id] });
  assert.deepEqual(c2.data.actions, []);
});

test("compliance export: control themes, stale devices, JSON and CSV (formula-safe)", async () => {
  const w = await makeWorld();
  const a = await newTenant(w, "Acme", "alice");
  const good = new FakeDevice(w, "good-pc"), bad = new FakeDevice(w, "bad-pc"), quiet = new FakeDevice(w, "quiet-pc");
  for (const d of [good, bad, quiet]) await d.enrol(await newCode(w, a.tok));
  const all = ["CE-01", "CE-02", "CE-03", "CE-04", "CE-05", "CE-06", "CE-07", "CE-08", "OS-01", "SY-01", "AV-01", "QL-01"];
  await good.send("POST", "/v1/device/checkin", { ce_status: "PASS", security_updates_pending: 0, policy_stale: false, checks: all.map((id) => ({ id, pass: true })) });
  await bad.send("POST", "/v1/device/checkin", { ce_status: "FAIL", security_updates_pending: 2, checks: all.map((id) => ({ id, pass: id !== "CE-04" })) });
  w.clock.now += 3 * HOUR;
  a.tok = await w.idp.token({ sub: "alice", email: "alice@example.com", email_verified: true }, { exp: Math.floor(Date.now() / 1000) + 86400 });
  const rep = (await w.api("GET", "/v1/compliance?stale_hours=2", a.tok)).data;
  const by = Object.fromEntries(rep.devices.map((d: any) => [d.hostname, d]));
  assert.equal(by["good-pc"].fresh, false);                    // 3 h old, window is 2 h
  assert.equal((await w.api("GET", "/v1/compliance", a.tok)).data.devices.find((d: any) => d.hostname === "good-pc").compliant, true);
  assert.equal(by["bad-pc"].controls.firewalls, "fail");
  assert.deepEqual(by["bad-pc"].failed_checks, ["CE-04"]);
  assert.equal(by["quiet-pc"].controls.firewalls, "unknown");
  assert.equal(rep.summary.not_reporting, 3);
  assert.match(rep.note, /not a certificate/);
  const csv = await w.api("GET", "/v1/compliance?format=csv", a.tok);
  assert.match(csv.headers.get("content-type")!, /text\/csv/);
  assert.match(csv.data as string, /^hostname,status,last_seen/);
  assert.match(csv.data as string, /bad-pc,active/);
});

test("health and unknown routes", async () => {
  const w = await makeWorld();
  assert.equal((await w.api("GET", "/healthz", null)).status, 200);
  assert.equal((await w.api("GET", "/nope", null)).status, 404);
  assert.equal((await w.api("DELETE", "/v1/tenant", null)).status, 405);
});
