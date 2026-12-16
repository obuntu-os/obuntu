// Self-hosted console smoke test: the real Node server + SQLite on loopback, driven over HTTP.
// The server is always closed at the end (also on failure).
import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync, chmodSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { makeServer, cfgFromEnv } from "../selfhost/server.ts";
import { setupData } from "../selfhost/setup.ts";
import { makeDirAuth, parseLdif, baseDnOf } from "../selfhost/dirauth.ts";

const freePort = () => new Promise<number>((res) => { const s = createServer().listen(0, "127.0.0.1", () => { const p = (s.address() as { port: number }).port; s.close(() => res(p)); }); });

test("parseLdif: groups and mail from an LDAP answer, folded lines included", () => {
  const r = parseLdif("dn: CN=Ann,DC=corp\nmemberOf: CN=Domain Admins,CN=Users,DC=corp\nmemberOf: CN=Obuntu Console\n  Auditors,OU=G,DC=corp\nmail: ann@corp.example\n");
  assert.deepEqual(r.groups, ["Domain Admins", "Obuntu Console Auditors"]);
  assert.equal(r.mail, "ann@corp.example");
  assert.equal(baseDnOf("corp.example"), "DC=corp,DC=example");
});

test("self-hosted server on loopback: files, headers, directory sign-in, role-checked API, setup is idempotent", async () => {
  const dir = mkdtempSync(join(tmpdir(), "obuntu-console-"));
  const port = await freePort(), url = `http://127.0.0.1:${port}`;
  // a stand-in for ldapsearch: succeeds only for the right password on stdin, answers with one group
  const fake = join(dir, "ldapsearch");
  writeFileSync(fake, `#!/bin/sh\nread pw\n[ "$pw" = "s3cret" ] || exit 49\nprintf 'dn: CN=ann\\nmemberOf: CN=Obuntu Console Admins,DC=corp\\nmail: ann@corp.example\\n'\n`);
  chmodSync(fake, 0o755);
  const cfg = { db: join(dir, "c.db"), masterKeyFile: join(dir, "k", "master.key"), publicUrl: url, publicDir: `${import.meta.dirname}/../console/public`, migrations: `${import.meta.dirname}/../migrations`,
    listen: "127.0.0.1", port, env: { OIDC_ISSUERS: "[]", DIRECTORY_REALM: "CORP.EXAMPLE", ALLOW_SIGNUP: "0" },
    dirAuth: makeDirAuth({ realm: "CORP.EXAMPLE", uri: "ldaps://127.0.0.1", ldapsearch: fake }) };
  const a = await setupData({ db: cfg.db, keyFile: cfg.masterKeyFile, org: "Example Ltd", migrations: cfg.migrations });
  const again = await setupData({ db: cfg.db, keyFile: cfg.masterKeyFile, org: "Other", migrations: cfg.migrations });
  assert.equal(a.created, true); assert.equal(again.created, false); assert.equal(again.tenant_id, a.tenant_id);
  const s = makeServer(cfg);
  await new Promise<void>((r) => s.server.listen(port, "127.0.0.1", r));
  try {
    const home = await fetch(url + "/");
    assert.equal(home.status, 200);
    assert.match(home.headers.get("content-type")!, /text\/html/);
    assert.match(home.headers.get("content-security-policy")!, /default-src 'none'; script-src 'self'/);
    assert.match(await home.text(), /Enterprise Center/);
    for (const f of ["/assets/app.js", "/assets/app.css", "/assets/views/overview.js", "/assets/fonts/archivo-latin.woff2", "/assets/logo.svg"]) assert.equal((await fetch(url + f)).status, 200, f);
    assert.match((await fetch(url + "/assets/app.js")).headers.get("content-type")!, /javascript/);
    assert.equal((await fetch(url + "/../../etc/passwd")).status, 404);
    assert.equal((await fetch(url + "/assets/%2e%2e/%2e%2e/%2e%2e/etc/passwd")).status, 404);
    assert.equal((await fetch(url + "/healthz")).status, 200);
    const sess = await fetch(url + "/console/api/session");
    assert.equal(sess.status, 401);
    assert.deepEqual((await sess.json()).login.directory, { realm: "CORP.EXAMPLE" });
    assert.equal((await fetch(url + "/v1/tenant")).status, 401);

    const post = (body: unknown, extra: Record<string, string> = {}) => fetch(url + "/console/auth/directory", { method: "POST", body: JSON.stringify(body), headers: { "content-type": "application/json", origin: url, ...extra } });
    assert.equal((await post({ username: "ann", password: "wrong" })).status, 401);
    assert.equal((await post({ username: "ann", password: "s3cret" }, { origin: "http://evil.example" })).status, 403);
    assert.equal((await post({ username: "ann; rm -rf /", password: "s3cret" })).status, 400, "user names are validated before anything runs");
    const ok = await post({ username: "ann", password: "s3cret" });
    assert.equal(ok.status, 200);
    const setCookie = ok.headers.getSetCookie()[0];
    assert.match(setCookie, /^obuntu_session=[^;]+; Path=\/; HttpOnly; SameSite=Strict/);
    assert.doesNotMatch(setCookie, /Secure/, "plain-http loopback only");
    const cookie = setCookie.split(";")[0], csrf = (await ok.json()).csrf as string;
    const me = await (await fetch(url + "/console/api/session", { headers: { cookie } })).json();
    assert.equal(me.memberships[0].role, "admin");
    assert.equal(me.memberships[0].tenant_id, a.tenant_id);
    assert.equal((await fetch(url + "/v1/tenant", { headers: { cookie } })).status, 200);
    // admin (not owner): cannot manage administrators; writes need the CSRF token
    const mut = (token: string | null) => fetch(url + "/v1/admins", { method: "POST", body: JSON.stringify({ email: "x@example.com", role: "auditor" }),
      headers: { cookie, origin: url, "content-type": "application/json", ...(token ? { "x-csrf-token": token } : {}) } });
    assert.equal((await mut(null)).status, 403);
    assert.equal((await mut(csrf)).status, 403);
    assert.equal((await fetch(url + "/v1/join-codes", { method: "POST", body: "{}", headers: { cookie, origin: url, "content-type": "application/json", "x-csrf-token": csrf } })).status, 201);
    // clients cannot forge the Cloudflare Access header against the self-hosted server
    assert.equal((await fetch(url + "/console/api/session", { headers: { "cf-access-jwt-assertion": "a.b.c" } })).status, 401);
  } finally { s.close(); rmSync(dir, { recursive: true, force: true }); }
});

test("cfgFromEnv wants the essentials and defaults to loopback", () => {
  assert.throws(() => cfgFromEnv({}), /OBUNTU_CONSOLE_DB/);
  const c = cfgFromEnv({ OBUNTU_CONSOLE_DB: "/x/db", OBUNTU_CONSOLE_MASTER_KEY_FILE: "/x/k", PUBLIC_URL: "https://console.example.com" });
  assert.equal(c.listen, "127.0.0.1"); assert.equal(c.port, 8787); assert.equal(c.trustProxy, "none");
});

test("obuntu-console-setup installs into a prefix, is idempotent and refuses bad input", async () => {
  const { execFileSync, spawnSync } = await import("node:child_process");
  const { existsSync, readFileSync, statSync } = await import("node:fs");
  const dir = mkdtempSync(join(tmpdir(), "obuntu-setup-"));
  const sh = `${import.meta.dirname}/../selfhost/obuntu-console-setup`;
  const args = ["--org", "Example Ltd", "--public-url", "https://console.example.com", "--directory-realm", "CORP.EXAMPLE", "--prefix", dir];
  try {
    const first = execFileSync(sh, args, { encoding: "utf8" });
    assert.match(first, /"created":true/);
    assert.match(execFileSync(sh, args, { encoding: "utf8" }), /"created":false/);
    const env = readFileSync(`${dir}/etc/obuntu-console/console.env`, "utf8");
    assert.match(env, /^PUBLIC_URL=https:\/\/console.example.com$/m);
    assert.match(env, /^LISTEN=127.0.0.1$/m);
    assert.equal(statSync(`${dir}/var/lib/obuntu-console/master.key`).mode & 0o077, 0, "master key is private");
    assert.equal(statSync(`${dir}/etc/obuntu-console/console.env`).mode & 0o007, 0, "settings are not world-readable");
    assert.ok(existsSync(`${dir}/opt/obuntu-console/console/public/index.html`));
    assert.ok(existsSync(`${dir}/etc/systemd/system/obuntu-console.service`));
    assert.equal(spawnSync(sh, ["--org", "x", "--public-url", "javascript:alert(1)", "--directory-realm", "A.B", "--prefix", dir]).status, 2);
    assert.equal(spawnSync(sh, ["--org", "x", "--public-url", "https://c.example.com", "--prefix", dir]).status, 2, "a sign-in method is required");
    assert.equal(spawnSync(sh, ["--org", "x", "--public-url", "https://c.example.com", "--directory-realm", "a b", "--prefix", dir]).status, 2);
    assert.match(execFileSync(sh, [...args, "--dry-run"], { encoding: "utf8" }), /would install/);
  } finally { rmSync(dir, { recursive: true, force: true }); }
});
