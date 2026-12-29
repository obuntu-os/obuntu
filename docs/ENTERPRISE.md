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
| **Enterprise Center** | `obuntu-enterprise-center` (or `obuntu-enterprise center`) | Standalone desktop window for inspecting organisation status, permissions, policy, directory, updates, security and Windows apps policy, with an Admin view behind polkit confirmation. |

Neither part needs Ubuntu Pro, ADSys or Landscape.

A third, optional part is **Obuntu Directory** ([OBUNTU-DIRECTORY.md](OBUNTU-DIRECTORY.md)): your own Samba AD and policy
server, set up from a window on one spare computer, with PCs joining by a one-time code and receiving the signed policy from
the directory itself. Use it if you do not want to run Windows Server, FreeIPA or your own web server for policy.

**Not running a directory?** An optional companion service, **Obuntu Cloud** (including the browser-based Enterprise Center
web console for Cloudflare Workers or self-hosted servers), lives in its own repository at
`https://github.com/obuntu-os/obuntu-cloud`. Obuntu OS works 100% standalone without it; see [OBUNTU-CLOUD.md](OBUNTU-CLOUD.md).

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

Point the clients' DNS at the DC, then join them as in 1a. Prefer a guided way? **Obuntu Directory** does all of this from a
window (hardened Samba, your own CA and LDAPS, firewall, backups, health page, a users/groups/computers window, one-time join
codes, and signed policy served from SYSVOL): see [OBUNTU-DIRECTORY.md](OBUNTU-DIRECTORY.md). **Support caveat:** `samba-ad-dc` is in Ubuntu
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

The greeter remembers the last local or directory user (looked up through NSS/SSSD after safe username validation,
storing only the username and session name with no passwords or secrets) and offers them again on the next sign-in.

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
switch is greyed out. Paired phones are kept but cannot connect while the policy is in force. `allow_phone_polkit = false`
forbids root, sudo and USB permission prompts on paired phones, and `allow_phone_while_locked = false` blocks phone prompts
while the screen is locked. `phone_require_post_quantum = true` makes every password typed on a phone (pairing, password cards,
root / sudo prompts) use the ML-KEM-768 + P-256 hybrid; phone apps that cannot do it are refused with an "update the app"
message instead of falling back to P-256 alone. See PHONE-COMPANION.md and PHONE-COMPANION-PHASE2.md.
`allow_problem_reports = false` turns off Obuntu Doctor's "Report to Obuntu": the report drafts can still be read and copied
for the IT team, but nothing can be sent to GitHub from the computer. The rest of Doctor (history, known fixes, the local AI)
stays on this computer and is not affected. Cloud AI use follows the `[ai]` mode as everywhere else. See OBUNTU-DOCTOR.md.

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

**With AD:** you can combine both. Join AD for sign-in, then enrol the same PCs in a policy URL. Group Policy
templates are described in the next section.

### Windows Group Policy templates (ADMX) and Registry.pol (Tested)

Admins who use the Windows Group Policy editor can manage Obuntu from it. Obuntu ships `Obuntu.admx` and
`en-US/Obuntu.adml` (in `/usr/share/obuntu/enterprise/admx/`) covering the `lock`, `screen`, `usb`, `firewall`, `ai`,
`voice`, `flatpak`, `snap`, `browser` and `wifi_8021x` settings. Settings live under
`HKLM\Software\Policies\Obuntu\<Section>`; list settings are multi-line, and rule/table settings take JSON.

```sh
obuntu-policy admx export --out ./PolicyDefinitions    # copy both files into the PolicyDefinitions folder
obuntu-policy admx import-pol Registry.pol --org "Example Ltd" --serial 5 --out policy.json
obuntu-policy admx verify                              # check the templates against the policy schema
```

`import-pol` reads a GPO's `Registry.pol`, checks every value with the normal policy rules, and writes an **unsigned**
policy bundle. Sign it (`minisign -S`) and publish or import it as usual. Windows clients and live GPO
processing are not involved: Obuntu never reads SYSVOL `Registry.pol` on its own, and values outside
`Software\Policies\Obuntu` are ignored with a note. Not yet verified in a Windows Group Policy editor.

### Where the policy is enforced, and how strong that is

| Policy | Enforcement point | Strength |
|---|---|---|
| `screen.lock_after_seconds` | `/etc/systemd/logind.conf.d/50-obuntu-policy.conf` (`IdleAction=lock`), plus a hypridle listener (`pidof hyprlock \|\| hyprlock`) in `/etc/obuntu/managed/hypridle.conf` loaded via `obuntu-idle-lock start` | logind is system-level (depends on session `IdleHint`; **not yet verified with Hyprland**). `obuntu-idle-lock start` ensures `/etc/obuntu/managed/hypridle.conf` is loaded even if a user edits `~/.config/hypr/hypridle.conf` (preserving their other overrides), and Presentation/DND mode does not stop `hypridle` while managed. Because `hypridle` runs in the user session, a user who kills or replaces it directly is not stopped at the session level. |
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

## 2b. Permissions: who may do what, by group (Tested)

One permission model, enforced on the computer, driven by either way of managing it:

| | Obuntu Directory / Active Directory | Obuntu Cloud |
|---|---|---|
| Where the role comes from | the person's **domain groups**, as sssd or winbind report them | the signed policy lists which **local users** hold which role (`members`), per device group (`targets = ["group:finance"]`) |
| Why | the directory *is* the identity system | Cloud manages computers, not people (accounts stay local) |

Both arrive as the same `[permissions]` section of the signed policy and go through the same planner, so a PC that is
managed by a directory and a PC managed by Cloud behave the same way.

**Roles.** The group names are yours to choose; these are the defaults.

| Role | Default group | sudo | Default for the capabilities below |
|---|---|---|---|
| Administrator | `Obuntu Admins` | full | everything allowed |
| Helpdesk | `Obuntu Helpdesk` | only an approved list of exact commands, password asked again after 5 minutes | apps, updates, network, printers, USB, VMs allowed; Secure Boot and AI computer use refused |
| User | everyone else (`Users` is a label) | none | apps, updates, network, printers, Secure Boot, VMs refused; own VPN/Wi-Fi, USB, camera, mic, screen sharing, AI allowed |

A person in several groups gets the highest role. `Obuntu Admins@corp.example`, `CORP\Obuntu Admins` and `obuntu admins` are
the same group. Local `sudo` members that existed before are not removed (Obuntu only adds): `obuntu-enterprise status`
lists them.

```toml
[permissions]
ssh_login_groups = ["Obuntu Admins", "Obuntu Helpdesk"]   # sshd AllowGroups (+ local sudo group, so nobody is locked out)
rdp_login_groups = ["Obuntu Admins"]                       # PAM fragment for a remote-desktop server
helpdesk_actions = ["diagnostics", "updates", "network", "printers", "directory", "policy"]   # + "reboot"

[permissions.groups]                       # only to rename
admin = "Obuntu Admins"
helpdesk = "Obuntu Helpdesk"

[permissions.members]                      # Cloud / local accounts: named users (also works next to groups)
admin = ["alice"]
helpdesk = ["hank"]

[permissions.roles.helpdesk]
printers = true
ai_computer_use = false
[permissions.roles.user]
usb_storage = false
camera = false
```

**Capabilities** (`apps`, `updates`, `network`, `vpn`, `printers`, `usb_storage`, `secure_boot`, `virtual_machines`, `camera`,
`microphone`, `screen_sharing`, `phone_companion`, `ai_cloud`, `ai_computer_use`) and `sudo = "full" | "approved" | "none"`
per role. What each one becomes on the computer:

| Capability | How it is enforced | Strength |
|---|---|---|
| sudo | `/etc/sudoers.d/50-obuntu-permissions`: groups and named users, helpdesk gets exact commands only (no wildcards), checked with `visudo -cf` **before** it is written | sudo itself |
| apps, updates, network, vpn, printers, usb_storage, secure_boot, virtual_machines | `/etc/polkit-1/rules.d/49-obuntu-permissions.rules`: the action is refused (`NO`), or needs the person's **own** password instead of an administrator's, depending on role | polkit |
| SSH sign-in groups | `/etc/ssh/sshd_config.d/50-obuntu-permissions.conf` (`AllowGroups`), `sshd -t` first | sshd |
| Remote-desktop sign-in groups | `/etc/pam.d/obuntu-rdp-access` (a PAM `substack` for your remote-desktop server; Obuntu ships none, so you add one line to its PAM service) | PAM, once wired |
| camera, microphone | `/etc/udev/rules.d/72-obuntu-permissions.rules` strips `uaccess` (`root:root 0600`) whenever any role is refused; `obuntu-media-acl.path` watches `/run/systemd/seats` and `obuntu-policy media-acl` sets per-active-seat-user POSIX ACLs (`setfacl`) on `/dev/video*` capture nodes and `/dev/snd/pcmC*D*c` capture nodes | Linux kernel (udev + POSIX ACLs) |
| screen sharing, AI (cloud / computer use), phone companion | `/etc/obuntu/managed/permissions.json` read by Obuntu's screen-share picker and AI loader; an AI limit for a role can only **narrow** the organisation-wide `[ai]` policy | Obuntu's tools |

Camera and microphone restrictions apply per active local seat user directly in the Linux kernel, so even a program that does not go through Obuntu receives `EACCES` when that user's role is denied (SSH sessions never receive seat media ACLs). Screen sharing, AI, and the phone companion remain enforced by Obuntu's own tools.

**Commands** (`obuntu-enterprise permissions ...`):

```
plan [--json]       what apply would change on this PC, as unified diffs; changes nothing; exit 4 if there is drift
apply [--dry-run]   obuntu-policy apply (pkexec): one atomic run with a receipt, undone with `obuntu-policy rollback`
show [--json]       the roles, groups and the effective table
mine [--user U]     what this person may do and why (the Organisation card's "What I can do here")
allowed CAP [--user U]   exit 0 / 1, for scripts
```

*Atomic and reversible:* every file is written by the policy engine (temporary file, rename, backup in a receipt); a failed
check (`sshd -t`, a reload) rolls the whole run back. *Drift:* `obuntu-policy verify` and `plan` compare the files with what the
signed policy generates; a hand-edited sudoers drop-in or polkit rule is reported and `apply` repairs it. *Users* see "Managed
by your organisation": **What I can do here** in the Organisation card lists each capability as Allowed or Blocked with the
reason (which group, or which rule), and the AI Hub greys out what the organisation limits.

Not done yet: Samba GPO rights for roles. (Per-user kernel camera/microphone ACL enforcement and phone polkit approval prompts, including optional 24-hour pairing cooling-off and WebAuthn user verification, are now shipped.)

**What was adopted from other projects.** [omarchy-enterprise](https://github.com/piermark/omarchy-enterprise) (MIT; its README
and docs were read, no code was copied): sign-in to SSH and remote desktop limited to chosen directory groups; privileged
actions limited to a named list instead of blanket root, with short-lived approvals (here: exact sudo commands that ask for
the password again after 5 minutes); a polkit rule for virtual-machine control; policy validate / plan / apply as separate steps;
drift detection against what was generated. Considered and *not* adopted here: restoring `nsswitch.conf` after updates (not needed so far: nothing in Obuntu's update path rewrites it), profile export from a reference PC (a signed policy is the profile).

## 2c. Local admin password rotation (`obuntu-laps`, Tested)

LAPS: a random password for one local admin account, rotated on a schedule and escrowed where only admins can read it.

```
sudo obuntu-laps configure --account obuadmin --backend ldap --ldap-uri ldaps://dc1.example.com \
     --computer-dn "CN=PC1,OU=Workstations,DC=example,DC=com" --rotate-days 30 --enable
obuntu-laps status [--json]             rotate [--force] [--dry-run] [--json]
sudo obuntu-laps read [--host H] [--json]            self-test
```

- **Backends.** `ldap`: writes Windows LAPS (`msLAPS-Password` JSON, expiry as FILETIME) and optionally the legacy
  `ms-Mcs-AdmPwd` attributes with `ldapmodify` over GSSAPI (needs the PC's Kerberos ticket). The LDIF goes in on stdin only;
  cleartext `ldap://` is refused unless `--starttls`. `directory`: Obuntu Directory / Cloud over HTTPS with a bearer token in
  the root-only `/etc/obuntu/enterprise/laps.token`. `vault`: a root-only `/var/lib/obuntu/laps/vault.json` for standalone or
  air-gapped PCs (the password then lives on the same PC: not real escrow).
- **Order.** New password, then **escrow first**; if that fails the account is not touched. Then `chpasswd` (stdin only),
  then metadata in `/var/lib/obuntu/laps/state.json`. The state file never holds a password. If `chpasswd` fails, the
  previous escrow is put back.
- **Safety.** `root` is refused unless `allow_root` is set locally (never by policy). Account names must be `[a-z_][a-z0-9_-]{0,31}`.
  Passwords are 16-64 characters with upper, lower, digit and symbol.
- **Schedule.** `obuntu-laps.timer` (daily, up to 1 h jitter) runs `rotate`, which only acts when the password is due.
- **Policy.** A `[laps]` table (`enabled`, `account`, `rotate_days`, `password_length`, `backend`, `ldap_uri`, `computer_dn`,
  `directory_url`) writes a managed `/etc/obuntu/enterprise/laps.json` (0600) and enables or disables the timer; local
  `configure` then refuses to change it.
- **Tested:** offline unit tests with fake backends and a fake `chpasswd`. **Not tested:** a real Active Directory / Samba
  schema with the LAPS attributes, the Directory/Cloud endpoint (`/api/v1/laps/<host>` is the client's assumption), and a real
  password change on a live PC.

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
| Obuntu Directory (Samba AD DC setup, join codes, signed policy from SYSVOL, management CLI) | Offline unit tests (37 tests) + two-VM Samba AD DC and Ubuntu 26.04 client end-to-end proof (46/46 checks passed; OBUNTU-DIRECTORY.md) |
| `realm join` against Windows Server, FreeIPA enrolment, LDAP sign-in at the greeter | **Not tested** |
| logind `IdleAction=lock` under Hyprland, usbguard rules.d ordering, ufw on a live PC | **Not tested** |
| Interop with the `minisign` binary | **Not tested** (format implemented from the spec) |
| Roles from domain groups or Cloud assignment: validation, sudoers (checked with `visudo -cf`), polkit rules (run under Node with a fake polkit), sshd and PAM fragments, plan/apply/rollback/drift in a temporary root, AI and screen-share hooks | Offline unit tests |
| The same files on a real PC with sssd/winbind groups: sudo, polkit prompts, `sshd` restart, SSH sign-in by group | **Not tested** |
| GUI forms (wizard, Organisation card, Enterprise Center desktop app) | Offscreen QML smoke + unit tests (`center_tests.py`, `qml-smoke-enterprise.sh`); **not tested on a real screen** |
| Obuntu Cloud & Enterprise Center web console (moved to `obuntu-os/obuntu-cloud`) | Offline tests in `obuntu-os/obuntu-cloud`; **not deployed or tested on Cloudflare**, signatures not checked with the `minisign` binary |

Minimum test before any of this is marked "tested": a Samba AD DC 4.23 VM and a Windows Server DC, a FreeIPA
container, OpenLDAP with LDAPS. Each should be tested with greeter sign-in, offline sign-in, policy apply and
rollback, and leave and rejoin.
