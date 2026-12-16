# Obuntu Cloud and self-hosted directories (Experimental)

An organisation can manage its Obuntu computers in one of **two ways**. Pick per organisation; the PCs
enforce the same signed policy either way.

| | **Self-hosted Obuntu Directory** | **Obuntu Cloud** (on Cloudflare) |
|---|---|---|
| What it is | A Samba AD server you run (users, groups, Kerberos, file shares, Group Policy) | A device-management and policy service, run as Cloudflare Workers + D1 |
| Sign-in on the PC | Directory users (Kerberos/LDAP through SSSD), same account everywhere | Local accounts on each PC (a directory is *not* part of Cloud) |
| Admin sign-in | Directory admins | Your identity provider through OIDC: Cloudflare Access, Microsoft Entra, Google Workspace, Okta... |
| Identity (users, groups) | Yes: it **is** the identity system | No. Cloud manages *computers*, not people. Use it with local accounts, or with SSO on the web apps your people use |
| Policy | Signed policy from SYSVOL / a policy URL (`ENTERPRISE.md`) | Signed policy published through the API, fetched hourly (same format, same key check) |
| Inventory | Join state + `obuntu-diag` locally | Hourly check-in: OS version, pending updates, disk encryption, Secure Boot, firewall, pass/fail security checks |
| Compliance evidence (Cyber Essentials Plus) | Local report per PC | Per-device and whole-organisation export (JSON/CSV) grouped by the five CE control themes |
| Remote lock / wipe request | No | Yes: lock (screen), wipe *request* (recorded on the PC; never erases anything by itself) |
| App allow-lists | Through the signed policy (`apt`, browser extension allow-lists) | Same signed-policy sections, per update ring or group |
| Update rings | Publish different bundles to host groups | Rings with a delay (early gets it now, standard 24 h later...) |
| Who runs the server | You: a machine, backups, patches, DC replication | Cloudflare runs the platform; the *operator* runs the Worker (you, or Obuntu as a service) |
| Works off the office network | Only through a tunnel / VPN (below) | Yes, by design: the PC makes an outbound HTTPS request |
| Needs a Cloudflare account | Only if you choose the Tunnel option | Yes (the operator's) |
| Good for | Offices that want logins, file shares, one account across PCs | Fleets of laptops with local accounts, small organisations with no IT room, evidence for an assessor |
| Cost | Your hardware/VM | Cloudflare usage (below), usually a few dollars a month for a small fleet |

A computer belongs to **one** organisation at a time. `obuntu-enterprise join --cloud` refuses a computer that has already
joined a directory; going the other way, leave Obuntu Cloud before joining a directory (that check is not automatic yet).
Directory *plus* Cloud on one PC is phase 2.

## What cannot run on Cloudflare

A Samba AD domain controller (LDAP, Kerberos, SMB, DNS, replication) needs long-lived TCP/UDP servers and a
writable filesystem. **Cloudflare Workers cannot host that.** So Obuntu Cloud is deliberately *not* an AD
clone: it signs people in with OIDC and manages devices. If you need Kerberos and Group Policy, run the
self-hosted directory and, if its users are off-site, reach it through a tunnel (see the last section).

## How Obuntu Cloud works

```
 admin (browser/CLI)                                     PC (obuntu-enterprise)
   │  OIDC token (Access / Entra / Google)                 │  device key (Ed25519, root-only file)
   ▼                                                       ▼
 ┌──────────────── Cloudflare Worker  (cloud/src) ────────────────┐
 │ /v1/tenants /v1/join-codes /v1/policy /v1/devices /v1/compliance │  admin API, one tenant per request
 │ /v1/enrol  /v1/device/policy  /v1/device/checkin  /v1/device/leave │ device API, every call signed
 └───────────────────────────── D1 (SQLite) ───────────────────────┘
```

1. **Tenant.** An organisation is a tenant with its own *policy-signing key*. Two modes:
   * **service-signed** (default): the Worker generates the key, keeps the private half encrypted with a
     secret only the Worker has (`MASTER_KEY`), and signs bundles you publish through the API.
   * **bring-your-own-key**: you keep the private key (`minisign -G`; `minisign -S -l` to sign) and upload
     *already signed* bundles. The service stores only the public key and can **never** make a device accept
     a policy you did not sign. Choose this when the organisation does not want to trust the service with policy.
2. **Join code.** An admin creates a one-time code (`XXXX-XXXX-XXXX-XXXX`, 80 bits, valid up to 24 h, stored only as a
   hash, spent atomically by the first device that proves it holds a new key).
3. **Enrolment.** `obuntu-enterprise join --cloud https://cloud.example.com --code ...` (or *Join Obuntu Cloud* in the
   wizard) generates a device key on the PC, sends the code, the host name and the **public** key, and receives the
   organisation's policy-signing public key. The key's fingerprint is shown; pass `--fingerprint` to have it checked against
   the one your administrator gave you out-of-band, so even a mistaken service address cannot make a PC trust the wrong organisation.
4. **Policy.** The PC asks for any bundle newer than its serial. The service picks the newest that is unexpired, has reached
   the PC's ring and targets it (`host:`/`group:`). The PC verifies the bundle with the **same code as a self-hosted
   policy** (`enterprise/policy.py`: minisign signature, pinned key, org name, serial rollback refusal, expiry,
   targets) and applies it with `obuntu-policy` through the existing enforcers (screen lock, USB, firewall, apt
   sources, AI limits, browser policies, 802.1X Wi-Fi). A bundle that fails any check is dropped and the last good
   policy keeps being enforced. A service-signed tenant is re-signed by a cron trigger before expiry.
5. **Check-in.** Every hour (systemd timer `obuntu-cloud.timer`, 10 minutes of random jitter) the PC sends:
   `os_version, kernel, arch, client_version, updates_pending, security_updates_pending, reboot_required,
   disk_encrypted, secure_boot, firewall_enabled, policy_serial, policy_stale, ce_status` and a list of
   `{check id, pass}` from `obuntu-diag`, plus the host name (so an admin knows which computer it is).
   The client builds this from an allow-list and the service **drops everything else**, so a bug or a modified
   client cannot upload free text, user names, file names, IP or MAC addresses.
6. **Leave.** `obuntu-enterprise leave` tells the service (best effort), removes the managed policy, disables the timer and
   deletes the device key. An administrator can also remove a device from the console: its next request is refused and the PC shows
   "removed by an administrator" (policy already applied stays until it leaves).

### Update rings

`PUT /v1/tenant/rings {"rings": {"early": 0, "standard": 24, "late": 72}}`, then join codes carry a ring
(`{"ring": "early"}`) and a device can be moved (`PATCH /v1/devices/<id> {"ring": "late"}`). A new policy serial reaches
each ring after its delay, so a bad change is seen on a few PCs first. A PC never goes back to an older serial.
Because bundles can also be `targets = ["group:finance"]`, a ring and a group can be combined.

### Remote lock and wipe request

`POST /v1/devices/<id>/actions {"kind": "lock"}` locks the screen at the PC's next check-in (within the hour).
`{"kind": "wipe_request"}` is only **recorded** on the PC (`/var/lib/obuntu/enterprise/wipe-request.json`, shown in the
Organisation card): Obuntu never erases a disk because a server said so. Actual wipe tooling, with local confirmation,
is phase 2.

### Compliance export (Cyber Essentials Plus)

`GET /v1/compliance?format=json|csv` returns, per device, the last check-in grouped by the five Cyber Essentials
control themes, and an organisation summary:

| Theme | Obuntu checks |
|---|---|
| Firewalls | CE-04 UFW default-deny |
| Secure configuration | CE-05 AppArmor, CE-06 Secure Boot, CE-07 LUKS, OS-01 genuine Ubuntu, SY-01 no failed services |
| User access control | CE-08 passwordless sudo off |
| Malware protection | AV-01 anti-malware active |
| Security update management | CE-01 direct security repos, CE-02 unattended upgrades, CE-03 no pending security patches, QL-01 vulnerability agent |

A device counts as *compliant* only if it is enrolled, reported within the stale window (default 48 h), every theme
passes, no security updates are pending and its policy is not stale. **This is evidence input for an assessor, not a
certificate**: the CE+ assessor still tests a sample of devices themselves.

## Security model

* **Device keys.** Each PC has its own Ed25519 key in `/etc/obuntu/enterprise/cloud-device.key` (mode 600, root-only, never
  printed or sent). Every request is signed over the method, path + query, a millisecond timestamp, a nonce, the body hash
  and the device id. The service refuses a bad signature, a clock more than 5 minutes off, a replayed nonce and a revoked device.
  Stealing a device id or a join code is not enough to impersonate a PC.
* **Signed policy.** The same minisign/Ed25519 bundles as self-hosted policy. The service stores the exact signed bytes and
  never re-serialises them. Devices pin the tenant key at enrolment and refuse bundles signed by anything else. With
  bring-your-own-key a compromised service can *withhold* policy but cannot forge it.
* **What a policy can do.** Only the sections the enforcers understand; it cannot run commands. It *can* add apt sources and
  firewall rules, so treat policy-signing access as administrator access (use bring-your-own-key and a hardware token for it).
* **Tenant isolation.** One D1 database; every table carries `tenant_id` and every query filters on it (tests cover devices,
  codes, policies, compliance and audit across two tenants). An admin of two tenants must say which with `X-Obuntu-Tenant`.
  Tenant signing keys are wrapped with AES-GCM bound to the tenant id. For hard isolation phase 2 offers a D1 database per tenant.
* **Admin sign-in.** The Worker accepts an OIDC token (RS256/ES256) from an issuer you list, checks signature against the
  issuer's JWKS, `iss`, `aud` and expiry, and maps `(issuer, sub)` to an admin with a role (`owner`, `admin`, `helpdesk`, `auditor`; the earlier read-only `viewer` is now `auditor`).
  Behind Cloudflare Access the same check is applied to `Cf-Access-Jwt-Assertion`. E-mail invitations bind to the first
  sign-in only for issuers marked `trust_email`. The service never sees a password.
* **Administrator roles** (one table, `cloud/src/roles.ts`, checked before any handler runs):

  | | owner | admin | helpdesk | auditor |
  |---|---|---|---|---|
  | read devices, compliance, tenant | yes | yes | yes | yes |
  | read audit log, signed policies, administrators | yes | yes | no | yes |
  | create join codes, request a screen **lock** | yes | yes | yes | no |
  | publish policy (incl. `[permissions]`), rings, change a device's group or ring, revoke, wipe *request* | yes | yes | no | no |
  | add, change or remove administrators (`GET/POST /v1/admins`, `PATCH/DELETE /v1/admins/:id`) | yes | no | no | no |

  A change of role applies on the very next request; a tenant always keeps at least one owner. The *same* policy section
  that a self-hosted directory uses (`[permissions]`, see ENTERPRISE.md section 2b) is published through `POST /v1/policy`:
  `members` names local users per role, and `targets = ["group:finance"]` gives different people different roles on
  different groups of computers. Devices enforce it locally.
* **No admin can read user data**, because the service never receives any: the check-in has no files, browsing, keystrokes, screenshots,
  user names, locations or network addresses, and the API has no endpoint that reaches into a PC. Admin actions are written to an audit log.
* **Abuse.** Join-code guessing is 80 bits against a one-hour window, but put a Cloudflare rate-limiting rule on `/v1/enrol` anyway.

## Data residency and privacy

* What is stored: tenant name, admin e-mail addresses and roles, device host names, device public keys, the latest check-in
  per device, signed policies, an audit log. Nothing else.
* Workers run in Cloudflare's data centre nearest the caller. D1 can be created with a *location hint* (`--location weur`)
  but a hint is not a legal guarantee; if you need EU-only processing check Cloudflare's current Data Localization options
  (Regional Services, jurisdictions for R2/Durable Objects) before choosing this service.
* Obuntu Cloud is off unless an administrator hands a PC a join code. A PC that never joined contacts nothing.
* A managed PC never sends data to Obuntu the project: only to the service address its administrator gave it.

## Costs on Cloudflare

Cloudflare changes prices; the figures below are the structure and rough numbers at the time of writing, so check
<https://developers.cloudflare.com/workers/platform/pricing/> and the D1 page before relying on them.

| Piece | Used for | Free plan | Paid (Workers Paid, about $5/month) |
|---|---|---|---|
| **Workers** | the API | 100k requests/day | 10M requests/month included, then per million |
| **D1** | tenants, devices, policies, audit | small daily row quotas | large included row reads/writes, 10 GB per database |
| **R2** (phase 2) | evidence archives, exported reports | 10 GB, no egress fees | per GB beyond |
| **Durable Objects** (phase 2) | per-tenant rate limiting / nonce store | limited free tier | usage-based |
| **Queues** (phase 2) | webhooks to a SIEM, async snapshots | none | about 1M operations included |

Rule of thumb for this design: a PC makes **2 requests/hour** (about 1,500/month) and about 6 D1 row writes per hour.
1,000 PCs is roughly 1.5M requests and 4M row writes a month (inside the paid plan's included amounts);
10,000 PCs is roughly 15M requests (a little past the included 10M) and 44M row writes (close to the included amount). The nonce
table is the main write cost; phase 2 moves it to a Durable Object. Cloudflare Access (the OIDC option) has a free tier
for small teams; check its current limits.

## Limits (this prototype)

* No web console yet: the admin API is complete and tested, a hosted console with an OIDC login page is phase 2.
* One D1 database for all tenants; one signing algorithm (minisign legacy `Ed` mode, because Web Crypto has no BLAKE2b).
  `minisign -S -l` produces it; clients accept both modes.
* No Cloudflare account was used to build or test this: the Worker runs in tests against an in-memory SQLite database with the
  same API as D1. It has **not** been deployed or load-tested on Cloudflare.
* Wipe is a request only. Flatpak/snap allow-lists are not enforced yet (apt origins and browser extension allow-lists are).
* A PC belongs to one organisation: a directory *or* Cloud.

## Using it

Admin API (all JSON; `Authorization: Bearer <OIDC token>`):

```
POST /v1/tenants {"name": "Example Ltd", "signing_mode": "service"|"byo", "signing_pubkey": "RW..."}   (when ALLOW_SIGNUP=1)
POST /v1/join-codes {"ttl_minutes": 60, "ring": "standard", "groups": ["finance"]}      -> {"code": "ABCD-..."} (shown once)
POST /v1/policy {"settings": {"screen": {"lock_after_seconds": 300}, "usb": {"storage": "block"}}, "targets": [], "ttl_days": 30}
POST /v1/policy {"bundle": "<signed JSON text>", "signature": "<.minisig text>"}         (bring-your-own-key)
GET  /v1/devices   /v1/devices/<id>   DELETE /v1/devices/<id>   POST /v1/devices/<id>/actions
GET  /v1/compliance?format=csv        GET /v1/audit
```

On a PC: `obuntu-enterprise join --cloud https://cloud.example.com --code ABCD-EFGH-JKLM-NPQR [--fingerprint ...]`,
`obuntu-enterprise cloud status|sync`, `obuntu-enterprise leave`; or *Setup → Security → Organisation → Join Obuntu Cloud*.

### Deploying (the owner's decision: nothing is deployed from this repository)

You need: a Cloudflare account (the Free plan is enough to try; Workers Paid for a real fleet), Node 22+ and
`wrangler`, an OIDC identity provider (or a Cloudflare Access application: its AUD tag is the `audience`), and optionally a domain.

```
cd cloud && npm install
npx wrangler d1 create obuntu-cloud           # paste the database_id into wrangler.toml
npx wrangler d1 migrations apply obuntu-cloud --remote
openssl rand -base64 32 | npx wrangler secret put MASTER_KEY
# edit wrangler.toml: OIDC_ISSUERS, PUBLIC_URL, route; then deploy:
npx wrangler deploy
```

`wrangler.toml` in the repository holds placeholders only (`example.com`, an all-zero database id). Back up the D1 database
(`wrangler d1 export`) and keep `MASTER_KEY` somewhere safe: without it service-signed tenant keys cannot be unwrapped.
Local testing needs no account: `cd cloud && npm test` (Node 22+), or `npm run dev` after `npm install`.

## Web console (Experimental)

The **Enterprise Center** is also a web page, so an administrator can manage the fleet from any browser. It has the same
eleven sections as the desktop app (Overview, Devices & inventory, Users & groups, Join / Leave, Policy & permissions,
Network & access, Apps, Updates, Diagnostics, Compliance, Remote support), in Obuntu's look, light or dark, and works on a
phone. It is plain HTML, CSS and JavaScript served by the service itself: no framework, and no request to any other site
(fonts and icons included).

- **Sign-in:** OIDC (authorization code with PKCE) or, behind Cloudflare Access, its assertion; on a self-hosted server also
  a directory (Samba AD) user name and password. The browser only ever holds a random session cookie (`HttpOnly`,
  `SameSite=Strict`, `Secure` and `__Host-` on HTTPS); the server stores a hash of it. Sessions end after 12 hours, or 2 hours idle.
- **Roles:** every route checks the administrator's role on the server from the one table in `cloud/src/roles.ts`
  (owner, admin, helpdesk, auditor). The page hides what a role cannot do, but hiding is only a courtesy. Policy &
  permissions has a form for the `[permissions]` section (who is Administrator, Helpdesk or User, by domain group or named user,
  what each role may do) next to a **plan** step that validates, diffs against the current policy and shows which rings get it when.
- **Safety:** CSRF token plus same-origin checks on every change, strict CSP (`script-src 'self'; style-src 'self'`), no inline
  script or style, per-address and per-session rate limits, an audit entry for every sign-in and change, remote lock and wipe
  request only after typing the computer's name, nothing sensitive in `localStorage`.

**Cloudflare:** `wrangler.toml` serves `cloud/console/public` as Workers Static Assets next to the API (`main = "src/worker.ts"`).
Apply migration `0003_console.sql` with the others. Nothing is deployed from this repository.

**Self-hosted** (SQLite, no Cloudflare): the same code runs under Node 22.18+.

```
sudo cloud/selfhost/obuntu-console-setup --org "Example Ltd" --public-url https://console.example.com \
     --directory-realm CORP.EXAMPLE        # or: --oidc-issuer URL --oidc-client-id ID --owner-email you@example.com
```

It installs to `/opt/obuntu-console`, writes `/etc/obuntu-console/console.env`, creates the organisation and a private
master key, and enables `obuntu-console.service` (hardened, listens on 127.0.0.1:8787). Put HTTPS in front (a reverse proxy,
`TLS_CERT`/`TLS_KEY`, or a Cloudflare Tunnel). With a directory, groups decide the role: `Domain Admins` is owner,
`Obuntu Console Admins` admin, `Obuntu Console Helpdesk` helpdesk, `Obuntu Console Auditors` auditor (override with
`DIRECTORY_ROLES`); the role is refreshed at each sign-in. Tests: `cd cloud && npm test` covers roles, CSRF, tenant isolation,
the console's rendering with fixture data, and a loopback smoke test of the self-hosted server.

## Reaching a self-hosted directory from anywhere

A directory server should not open LDAP/Kerberos/SMB to the internet. Two ways to reach it from outside the office
with **no inbound port open**, and both are optional:

| | Cloudflare Tunnel (`cloudflared`) | Tailscale |
|---|---|---|
| Direction | server connects *out* to Cloudflare | server and PCs connect *out* to the tailnet |
| Raw LDAP/Kerberos/SMB, UDP included | Through private-network routing: clients need Cloudflare WARP (a "public hostname" tunnel is HTTP(S) only) | Yes, any TCP/UDP, subnet router for the DC |
| Access control | Cloudflare Zero Trust policies and device posture | Tailscale ACLs |
| Needs a Cloudflare account | Yes (Zero Trust, free tier for small teams) | A Tailscale account (or self-hosted Headscale) |
| Simplest for AD | No | Yes |

Whichever you choose, the PC needs the tunnel **up at boot** (before the login screen) so a directory user can sign in
off-site the first time; SSSD caches credentials afterwards. Kerberos and the domain's DNS names must also work through it
(a private DNS resolver for the domain, or Tailscale split DNS).

**Server-side helper (only runs if you choose it):**

```
obuntu-tunnel plan                      # shows exactly what would change; changes nothing
echo "<tunnel token>" | sudo obuntu-tunnel setup
obuntu-tunnel status | remove
```

`setup` stores the token in `/etc/obuntu/cloudflared/tunnel.env` (mode 600, never on a command line or in logs) and runs
`cloudflared tunnel run` as a sandboxed service (`obuntu-cloudflared.service`). It does not touch the firewall, does not
open any port, and does not install packages: install `cloudflared` from Cloudflare's own repository first
(<https://pkg.cloudflare.com/>), because Obuntu does not add third-party sources on its own. Create the tunnel and its
private-network routes in the Cloudflare Zero Trust dashboard; the tool only runs the connector. Nothing is configured on
client PCs by this helper: clients join the WARP or Tailscale network the way your administrator documents.

## Phase 2

Hosted admin console with OIDC login; D1 database per tenant and jurisdiction options; Durable Object rate limiting and nonce store;
R2 archive of signed evidence reports with retention; Queues for SIEM webhooks; health-gated automatic ring promotion; wipe
tooling with local confirmation; Flatpak/snap allow-lists; TPM-backed device keys; directory *plus* Cloud on one PC; SCIM group sync.
