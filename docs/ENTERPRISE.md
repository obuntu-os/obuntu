# Obuntu Enterprise: join a directory and apply organisation policy

**Status: Experimental.** Nothing here has been tested end to end against a real domain controller yet. The tests
that do exist run offline (`obuntu-policy self-test`) and cover the policy format, signatures,
serials and expiry, the merge, each enforcer's dry run, and the join plan, backups and rollback. Before you trust it on
more than one PC, test it on one machine that you can reinstall. See "What is tested" at the end.

Obuntu has two parts. Use either one, or both:

| Part | Command | What it does |
|---|---|---|
| **Join** | `obuntu-enterprise` (Setup → Security → Organisation) | Lets directory users sign in at the Obuntu login screen. Supports Active Directory or Samba AD (realmd + SSSD), FreeIPA (`ipa-client-install`), or LDAP (SSSD, TLS only). |
| **Policy** | `obuntu-policy` | Applies a policy file that your organisation signs: screen lock, USB storage, firewall rules, apt sources, AI and voice cloud limits, browser policy and an enterprise (802.1X) Wi-Fi network. It never needs a directory. |

Neither part needs Ubuntu Pro, ADSys or Landscape.

**Not running a directory?** A third way, **Obuntu Cloud**, manages computers (policy, inventory, Cyber Essentials Plus
evidence, remote lock) from a service on Cloudflare Workers, with admins signing in through OIDC; it is not a
directory. A self-hosted directory can also be reached from outside the office through a Cloudflare Tunnel or
Tailscale. Both are described in [OBUNTU-CLOUD.md](OBUNTU-CLOUD.md).

---

## 1. Joining a directory

Open **Setup → Security → Organisation**, or run `obuntu-enterprise join`. The wizard has four screens:

1. **Directory type:** Active Directory / Samba AD, FreeIPA, LDAP, or "Policy server only".
2. **Details:** the domain, the groups that may sign in, and the groups that become administrators. No password is
   asked for yet.
3. **Pre-flight checks.** These only read, so nothing changes:
   - a local administrator exists (the join is refused without one)
   - the PC is not already joined
   - the computer name is valid (15 characters at most for AD)
   - DNS SRV records find the domain controllers (`_ldap._tcp.dc._msdcs.<domain>`, or `_ldap._tcp.<domain>` for IPA)
   - ports 88, 389, 445 and 464 (or 443 for IPA) are open
   - the clock offset against the DC is measured over NTP; Kerberos fails beyond 5 minutes
   - `realm discover` succeeds
   - for LDAP: the TLS certificate verifies against your CA
   - the login screen's PAM stack reaches `common-auth`, `common-account` and `common-session`
4. **Plan:** every command and every file that will change. You type the join password here. It is passed to the root
   helper on stdin and is never written to disk in a readable place, never put on a command line and never logged.

**Join** runs `/usr/local/lib/obuntu/enterprise/enterprise-apply` through `pkexec`, so you get one admin prompt. The helper
validates the form values again and rebuilds the steps itself; it never runs commands taken from a file. It then:

- backs up every file it might touch to `/var/lib/obuntu/enterprise/receipts/<id>/`;
- installs the packages it needs (only those not already installed);
- joins the directory;
- tunes SSSD, enables `pam-auth-update --enable sss mkhomedir`, and adds the missing `@include common-*` lines to
  `/etc/pam.d/greetd` if the login screen cannot reach them;
- writes `/etc/sudoers.d/obuntu-enterprise` (checked with `visudo -c`) and a polkit rule for your admin groups.

**If any step fails**, the helper leaves the domain again, restores every backed-up file, and resets the hostname.
Installed packages are left in place. Local accounts are never changed.

The command line does the same:

```sh
obuntu-enterprise preflight ad --domain corp.example.com --admin Administrator
obuntu-enterprise join ad --domain corp.example.com --admin Administrator \
    --login-groups "Obuntu Users" --admin-groups "Obuntu Admins" --dry-run   # prints the plan only
obuntu-enterprise status [--json]
obuntu-enterprise compliance [--json]
obuntu-enterprise leave [--dry-run]
```

### 1a. Microsoft Active Directory

- The PC must use the domain's DNS servers (via DHCP or `obuntu-network`).
- By default the join uses `realm join --membership-software=samba --client-software=sssd`. Samba membership keeps a
  machine secret that Samba's Group Policy client can use later. `--membership adcli` is lighter.
- **Who may sign in:** the "Groups who may sign in" field sets `realm permit -g`. If you leave it empty, the wizard
  uses `realm permit --all`, and the plan says so.
- **GPO login rights:** Windows "Allow log on locally" rights come from SSSD's `ad_gpo_access_control`. They start as
  **permissive**, which logs but does not block, so a GPO you did not expect cannot lock everyone out on the first
  boot. Once a domain user has signed in successfully, rerun the join with "Enforce GPO sign-in rights", or set
  `ad_gpo_access_control = enforcing` in `/etc/sssd/sssd.conf`.
- **User names:** users sign in as `alice` by default. Turn on "Sign in as user@domain" if your local and domain
  names clash.
- **Group Policy preview:** this optional step runs `samba-gpupdate --rsop` after the join. It is a **report only**.
  Obuntu does not apply Samba GPO extensions yet, and this step has not been verified on 26.04.
- **Leaving:** "Leave" runs `realm leave`. This removes the local configuration only. The computer account stays in
  AD until an admin deletes it.

### 1b. Samba AD DC (your own domain, no Windows Server)

Samba's AD DC is a real Active Directory: Windows RSAT and GPMC work against it. Install it on an Ubuntu 26.04 server
(not the laptops):

```sh
sudo apt install samba-ad-dc samba-ad-provision krb5-user winbind smbclient
sudo samba-tool domain provision --use-rfc2307 --interactive   # realm CORP.EXAMPLE.COM, DNS backend SAMBA_INTERNAL
sudo systemctl unmask samba-ad-dc && sudo systemctl enable --now samba-ad-dc
sudo samba-tool group add "Obuntu Users"; sudo samba-tool group add "Obuntu Admins"
```

Point the clients' DNS at the DC, then join them as in 1a. **Support caveat:** `samba-ad-dc` is in Ubuntu
**universe**. It is free and maintained by the community, but without Ubuntu Pro (ESM-Apps) Canonical gives no
security-fix SLA for universe. Keep the DC patched and consider the upstream Samba release notes.

### 1c. FreeIPA

Ubuntu 26.04 ships only the FreeIPA **client** (`freeipa-client`, universe). Run the server on Fedora, Rocky or RHEL,
or in the `freeipa/freeipa-server` container.

- The wizard runs `ipa-client-install --unattended --mkhomedir` with the enrolment user's password. The password is
  handed to the installer inside its own Python process, never on the command line.
- Sign-in rules (HBAC), sudo rules and SSH keys are managed in IPA as usual.
- **Leaving** runs `ipa-client-install --uninstall`.

### 1d. LDAP (OpenLDAP, 389-DS, LLDAP, Kanidm's LDAP interface)

- Use `ldaps://host`, or `ldap://host` with StartTLS. **Cleartext LDAP is refused.**
- You need the directory's CA certificate (PEM). Pre-flight verifies the server certificate against it before
  anything changes.
- The wizard writes `/etc/sssd/sssd.conf` (mode 0600) with `ldap_tls_reqcert = demand`. If you enter "Groups who may
  sign in", it sets `access_provider = simple` with `simple_allow_groups`.
- An optional read-only bind DN can be used. Its password is stored in `sssd.conf` (root-only, 0600), as SSSD needs it.

### Login screen

`/etc/pam.d/greetd` must reach `common-auth`, `common-account` and `common-session`. Obuntu's own greetd file does this
through `@include login`, and the wizard checks and fixes it.

Once joined, sign in with **Other user** on the Obuntu login screen. Offline sign-in works after the first online one
(`cache_credentials = True`).

There is one known gap: the greeter does not yet remember a directory user as the last user. A patch is proposed and
needs review.

---

## 2. Organisation policy (`obuntu-policy`)

A policy is a TOML (or JSON) file with a detached **minisign** signature. A template is in
`/usr/share/obuntu/enterprise/example-policy.toml`.

```toml
schema = 1
org = "Example Ltd"
serial = 42                         # must go up every time you change the file
issued = 2026-12-15T10:00:00Z
expires = 2027-01-15T00:00:00Z
targets = []                        # or ["host:obu-*", "group:engineering"]

[lock]
keys = ["screen.*", "usb.*", "ai.*"]   # panels show these as "Managed by Example Ltd"

[screen]  lock_after_seconds = 300
[usb]     storage = "block"   allow = ["1050:*"]
[firewall] enabled = true  default_incoming = "deny"  allow = [{ port = 22, proto = "tcp", from = "10.0.0.0/8" }]
[apt]     sources = [...]  allowed_origins = [...]  remove_unlisted = false
[ai]      mode = "local"  allow_cloud_providers = false  approved_cloud_providers = []  allow_cloud_screenshots = false
[voice]   cloud_dictation = false
[browser] homepage = "https://intranet.example.ltd"  block_other_extensions = false
```

(The real file uses one key per line; see the example.)

AI agent access (`[ai]`): `computer_control = false` or `allow_mcp_control = false` blocks outside AI agents from the
desktop altogether. `allow_remembered_grants = false` keeps them but removes "Always allow": every new agent session
asks again and nothing is stored in `~/.config/obuntu/computer-grants.json`. Risky single steps (send, buy, post, delete,
sign in) always ask, whatever the policy says.
`allow_secret_requests = false` stops agents asking the person for a password privately (`computer_request_secret`,
`computer_type_secret`, `computer_run_with_secret`, `obuntu-secret run`); by default each request shows a private card and
nothing is ever remembered.
`allow_phone_companion = false` turns the optional phone companion off (`obuntu-phone`: pairing a phone to see
notifications and answer approval and password cards): the service stops, `obuntu-phone on` refuses, and the Phone companion
switch is greyed out. Paired phones are kept but cannot connect while the policy is in force. See PHONE-COMPANION.md.

### What a client refuses

A client refuses a policy when:

- the signature is bad, or the signing key is not trusted;
- the `org` does not match the organisation the PC was enrolled with;
- the serial is lower than the one already applied (rollback);
- the serial is the same but the content is different;
- it has expired, or it was issued in the future;
- `targets` does not include this PC.

Unknown sections are ignored with a warning. A policy can only set the keys listed above: it cannot run scripts.

When the policy in use expires, it **stays enforced**. It is never unlocked automatically. The status and the
compliance report show it as stale until IT publishes a fresh one.

### Signing (on an admin machine, ideally offline)

```sh
scripts/obuntu-policy-sign keygen --org "Example Ltd" --out ~/obuntu-keys
#   -> obuntu-policy.pub (public), obuntu-policy.key (secret, passphrase-protected)
scripts/obuntu-policy-sign sign policy.toml --key ~/obuntu-keys/obuntu-policy.key --bump --days 30
#   -> serial+1, issued=now, expires=now+30d, writes policy.toml.minisig
```

- The signatures use the minisign format (Ed25519, BLAKE2b prehash). Clients verify them with python3-cryptography
  (Ubuntu **main**), with `openssl` as a fallback, so the universe `minisign` package is not needed on any PC.
- A key made with `minisign -G` also works (sign with `minisign -S -t "..."`).
- Both `minisign` and `sqv` exist in 26.04, but both are in universe. That is why verification does not depend on
  either of them.

### Delivering the policy

**Static HTTPS files (no server software).** Put `policy.toml` and `policy.toml.minisig` on any HTTPS server: nginx,
an internal Git "raw" URL, or object storage. On each PC, choose **Policy server only** in the wizard and enter the
URL, the organisation name and the **enrolment code**. The code is the second line of `obuntu-policy.pub` and starts
with `RW`. The wizard shows the key fingerprint, downloads the policy and verifies it before you confirm.

`obuntu-policy.timer` then refreshes the policy every hour, with jitter. When the server cannot be reached, the PC
keeps enforcing the policy it already has.

```sh
sudo obuntu-policy configure --org "Example Ltd" --pubkey-file obuntu-policy.pub \
     --url https://policy.example.ltd/obuntu/policy.toml
sudo obuntu-policy sync
```

**USB stick or file, no network:** `sudo obuntu-policy import /media/usb/policy.toml` (the `.minisig` must sit next
to it). The PC must already trust the key (`obuntu-policy configure ...` without `--url`).

**With AD:** you can combine both. Join AD for sign-in, then enrol the same PCs in a policy URL. Obuntu does not read
GPO Registry.pol into this policy yet; an `Obuntu.admx` is on the roadmap.

### Where the policy is enforced, and how strong that is

| Policy | Enforcement point | Strength |
|---|---|---|
| `screen.lock_after_seconds` | `/etc/systemd/logind.conf.d/50-obuntu-policy.conf` (`IdleAction=lock`), plus a hypridle listener in `/etc/obuntu/managed/hypridle.conf` | logind is system-level. Whether it fires depends on the session reporting idle (IdleHint). **Not yet verified with Hyprland.** The hypridle part is user-editable. |
| `usb.storage = "block"` | usbguard rules `/etc/usbguard/rules.d/50-obuntu-policy.conf` if usbguard is installed. Otherwise a modprobe.d block of `usb_storage`/`uas`, which ignores the allow list. | System-level. Note that usbguard's own `rules.conf` is evaluated first. |
| `firewall` | ufw rules with the comment `obuntu-policy`. Only rules Obuntu added are ever removed. Policy can turn ufw on, never off. | System-level. |
| `apt.sources` / `allowed_origins` | A managed `/etc/apt/sources.list.d/obuntu-policy.sources`. Off-list source files are reported; with `remove_unlisted = true`, files whose sources are all off-list are renamed to `.disabled`. | System-level. Admins with sudo can still change apt. |
| `ai.*`, `voice.cloud_dictation` | `/etc/obuntu/managed/ai.json`, read by every Obuntu AI tool through `ai.providers.load_full_policy()`: it wins over `/etc/obuntu/ai-policy.toml` and the user's choices in AI routing, Pilot, `obuntu-mcp`, the agent layer and voice (voice text stays on local models when `cloud_dictation = false`). The AI Hub greys out a managed setting and says "Set by <Org>"; `obuntu-ai policy` refuses to change a managed mode. | User-level tools: a user who can edit system files or run other AI software is not stopped by it. |
| `wifi_8021x` | A root-only NetworkManager profile `/etc/NetworkManager/system-connections/obuntu-policy-wifi.nmconnection` plus the CA certificate in `/etc/obuntu/managed/8021x-ca.pem`; `nmcli connection reload` runs when it changes. PEAP or TTLS only. The CA certificate and server name are required, so the server is always verified. **No password is in the policy**: NetworkManager asks the user the first time they connect. | System-level (NetworkManager). Wired 802.1X and EAP-TLS client certificates are not supported. **Not tested against a real RADIUS server.** |
| `browser` | Chromium-family `…/policies/managed/50-obuntu-policy.json`. Firefox: managed keys merged into `/etc/firefox/policies/policies.json`, with the shipped file kept and restored when the policy is removed. | Browser-enforced. |

Every apply backs up the files it touches to `/var/lib/obuntu/policy/receipts/<id>/`. `obuntu-policy rollback last`
restores them. Commands it ran, such as ufw, are listed but not undone.

### For Obuntu panels: "Managed by <Org>"

- `/etc/obuntu/managed/locks.json` holds `org`, `managed_by`, the `locks` globs, and the locked `values`. It is
  world-readable.
- `obuntu-policy locked ai.mode` exits 0 and prints `Managed by Example Ltd` when the key is locked, and exits 1 when
  it is not. Add `--json` for the full answer.
- Panels should **grey out and label** a locked setting, never hide it.

### Commands

```
obuntu-policy status|show|verify [--json]
obuntu-policy apply|sync|import FILE [--dry-run]
obuntu-policy receipts | rollback [ID|last] [--dry-run] | unenrol [--dry-run]
obuntu-policy locked KEY [--json] | self-test
```

---

## 3. Packages and support

- **Bare installs stay lean.** Directory packages are installed on demand by the wizard:
  - AD: `realmd`, `sssd`, `sssd-ad`, `sssd-tools`, `libnss-sss`, `libpam-sss`, `adcli`, `samba-common-bin`,
    `krb5-user`
  - IPA: `freeipa-client`
  - LDAP: `sssd-ldap`
  - USB: `usbguard` (install it yourself if you want per-device USB rules)
- **Universe packages** (`krb5-user`, `freeipa-client`, `usbguard`, `samba-ad-dc`, `minisign`/`sqv`) receive
  community security fixes only. Canonical's security SLA for universe needs Ubuntu Pro (ESM-Apps). Obuntu works
  without Pro; this is a support caveat, not a requirement.
- **Entra ID / Intune:** Microsoft supports Ubuntu with GNOME only. Obuntu does not claim Intune compliance, and the
  compliance report says so.

## 4. What is tested

| Area | State |
|---|---|
| Policy parse, validation, signatures (minisign format), serial/expiry rules, targets, merge, locks | Offline unit tests |
| Each enforcer's dry run, apply into a temporary root, idempotent re-apply, rollback after a failure | Offline unit tests |
| Join plan, pre-flight logic (with simulated DNS, ports and NTP), sssd/sudoers/polkit/PAM writers, apply and rollback in a temporary root | Offline unit tests |
| `realm join` against Samba AD DC / Windows Server, FreeIPA enrolment, LDAP sign-in at the greeter | **Not tested** |
| logind `IdleAction=lock` under Hyprland, usbguard rules.d ordering, ufw on a live PC | **Not tested** |
| Interop with the `minisign` binary | **Not tested** (format implemented from the spec) |
| GUI forms (wizard, Organisation card) | **Not tested on screen** |
| Obuntu Cloud: service code, client, signature compatibility with `policy.py`, tamper rejection (see OBUNTU-CLOUD.md) | Offline tests against a local copy of the service; **not deployed or tested on Cloudflare**, signatures not checked with the `minisign` binary |

Minimum test before any of this is marked "tested": a Samba AD DC 4.23 VM and a Windows Server DC, a FreeIPA
container, OpenLDAP with LDAPS. Each should be tested with greeter sign-in, offline sign-in, policy apply and
rollback, and leave and rejoin.
