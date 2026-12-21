# Obuntu Directory: your organisation's own sign-in and policy server

**Status: Tested in VM (phase 1, 2026-12-17).** Marked `Tested` (`obuntu-directory`) in [feature-status.json](feature-status.json).
Covered by 77 offline unit tests (49 in `directory/directory_tests.py` + 28 in `enterprise/enterprise_tests.py`) and the live
two-VM Samba AD DC + Ubuntu 26.04 client end-to-end proof (`tools/vm/directory_e2e.py`, **46/46 checks passing** after PR #88:
`wait_signins()`, least-privilege `Obuntu Joiners` delegation, hardened `smb.conf` with `restrict anonymous = 1`, and SSSD
offline PAM caching via `pam-auth-update --disable krb5 --enable sss mkhomedir`). Two companion pieces are also tested:
Windows-style ADMX/ADML templates and `Registry.pol` import via `obuntu-policy admx`, and local admin password rotation via
`obuntu-laps`. It has **not** yet been tested on real hardware, with a Windows client, or with more than one domain controller.
See "What is proven" and "Limits" at the end before you rely on it.

Obuntu Directory is an **optional add-on**. Nothing in it is installed or switched on by default. It lets an organisation run
its own Active Directory (Samba AD, `samba-ad-dc`) and a signed-policy server on one Ubuntu 26.04 computer, without Windows
Server, and join Obuntu PCs to it with a one-time code.

| You want to… | Open | Where |
|---|---|---|
| Run the directory | **Obuntu Directory** (Super+Space → Privacy & security → Organisation → *Obuntu Directory*) on the server | one dedicated, always-on computer with a fixed address |
| Join a PC to it | the same entry on the PC, or **Setup → Security → Organisation** → *Obuntu Directory* | each laptop or desktop |

Everything has a window (forms, plan screens, a progress window). The same things exist as commands (`obuntu-directory --help`)
for scripts and for people who prefer them.

---

## 1. Set up the server

You need one computer (a mini-PC or a small VM is enough: 2 CPU, 2 GB RAM, 20 GB disk) running Obuntu or Ubuntu 26.04 with:

- a **fixed IPv4 address** (or a DHCP reservation). Clients find the directory by it.
- a correct clock.
- a name you chose for the **domain** (`corp.example` style). Use a name you own or a private sub-domain such as
  `ad.example.org`. Do not use `.local`.

Open **Obuntu Directory → Set up a directory server on this computer**. The form asks for:

| Field | Meaning |
|---|---|
| Organisation name | shown as "Managed by …" on every PC |
| Domain name | `corp.example`. The short (NetBIOS) name `CORP` and the Kerberos realm `CORP.EXAMPLE` are derived |
| This server's computer name | default `dc1` |
| This server's fixed address | e.g. `10.0.0.5`; pre-filled from the network card |
| Network the PCs are on | e.g. `10.0.0.0/24`. **Only this network** can reach the directory's ports |
| DNS server for outside names | optional; Samba's own DNS forwards names outside your domain here |
| Allow SSH from | optional network, if you administer the server over SSH |
| Administrator password | 12+ characters. Entered twice in the private password card; sent to the setup on stdin; never in a command line, a file or a log |

The next screen is the **plan**: pre-flight checks (address is on this computer and not from DHCP, port 53 free, clock
synchronised, disk space) and every step. When you press **Set up** you give this computer's admin password once and a progress
window runs the steps (about five minutes):

1. install `samba-ad-dc`, Kerberos tools, `chrony`, `ldb-tools`, `ufw` (only what is missing);
2. mask `smbd`, `nmbd` and `winbind` (a domain controller runs only `samba-ad-dc`);
3. set the computer name and `/etc/hosts`; use the server's own DNS for the domain (a `systemd-resolved` drop-in);
4. `samba-tool domain provision` (Samba internal DNS, RFC2307 attributes). **No password is given to it**: Samba picks a random
   one, which is replaced over stdin right afterwards;
5. make the directory's own **certificate authority** and the **LDAPS certificate** for the server;
6. write the hardened `smb.conf` (see section 4) and `/etc/krb5.conf`;
7. `chrony`: the server hands out time to the domain (Kerberos needs clocks within 5 minutes of each other);
8. `ufw`: allow only the directory's ports, only from your network;
9. start `samba-ad-dc`, wait until DNS, LDAP and sign-ins (`wait_signins()`) answer;
10. password rules (12+ characters, complexity, lockout after 10 tries for 15 minutes), groups **Obuntu Users**,
    **Obuntu Admins** and **Obuntu Joiners** (delegated `CN=Computers` create-child ACL + `SeMachineAccountPrivilege`);
11. make the organisation's **policy signing key**, publish the organisation info, the CA and a first (empty) policy;
12. switch on the join-code clean-up timer (every 30 s) and the daily maintenance timer.

**If any step fails** the setup stops the directory, moves what it created (`/var/lib/samba/private`, `sysvol`, `smb.conf`)
to `/var/lib/obuntu/directory/failed-setup-<time>/` and puts your old `smb.conf` back. Installed packages stay.

### The server window

After setup, **Obuntu Directory** opens the management window:

| Page | What you can do |
|---|---|
| **Users** | new user (with starting password, must-change option, groups), **reset password**, **disable / enable**, add or remove groups, delete |
| **Groups** | create, delete, add or remove members. "Obuntu Users" may sign in at the PCs; "Obuntu Admins" become local administrators on them |
| **Computers** | PCs that joined; remove one |
| **Join codes** | make a one-time code (short code, long code, QR); optional **host group** and a note; see and revoke unused codes |
| **Policy** | choose the settings every PC enforces, optionally lock them, **sign and publish** (default policy, or one per host group) |
| **Health** | service, DNS, Kerberos/LDAP, clock, firewall, LDAPS certificate days left, policy days left and signature, last backup, unused codes |
| **Backup** | take a backup now |
| **Server details** | address, organisation key fingerprint, where the CA and key are published |

Every action runs through one root helper (`/usr/local/lib/obuntu/directory/directory-admin`, polkit action
`org.obuntu.directory.admin`) that **validates the request again and builds the `samba-tool` command itself** from fixed
argument lists. Names are checked against strict patterns (letters, digits, `. _ -`, never a leading `-`), every value is its
own list element (no shell, ever), and passwords go on stdin. See the tests in `directory/directory_tests.py`.

---

## 2. Join a PC (client)

On the server: **Join codes → New join code…** (valid 10 minutes to 24 hours, works once). It shows:

- a **short code** `K7QM-2XPD-9TNA-4HWB` (16 characters, no look-alike letters; for reading out or typing), and
- a **long code** `obd1.…` with the same login **plus** the server's name and address, the organisation name and the
  organisation's policy key. It is also shown as a **QR code** and can be pasted. Use it when you can: the PC then needs no
  DNS set-up and the policy key is pinned by the code.

On the PC: **Obuntu Directory → Join my organisation's directory** (or Setup → Security → Organisation). Paste the long code, or
type the short code and the domain. The wizard shows the pre-flight (server reachable on ports 88, 389, 445, 464; clock offset;
a local administrator exists; login-screen PAM) and the plan, then joins:

- the PC uses the directory's DNS **for the domain only** (`DNS=<server>`, `Domains=~corp.example`), so other lookups are
  unchanged;
- time is taken from the server;
- `realm join` (Samba membership, SSSD) as the one-time account, **offline sign-in cache**, home folders
  (`/home/alice`), `Obuntu Users` may sign in, `Obuntu Admins` become local administrators (sudo + polkit);
- the login screen is checked and fixed so directory users can sign in there (the greeter remembers directory users);
- the PC reads the organisation's **policy key and CA** from the directory, trusts the key, downloads and applies the policy
  and refreshes it every hour (`obuntu-policy.timer`).

Any failure rolls the join back (the same receipt and restore as the other directory types; `obuntu-enterprise leave` removes
it). A **local administrator is always kept**, and the wizard refuses to join without one.

**What the code is.** `join-xxxx` is an ordinary, unprivileged directory account created when you make the code with a random
password. It exists for at most the chosen time. As soon as a new computer account appears (or the time runs out) the
clean-up timer deletes it, so a code is single-use and a leaked code is worthless after the join. You can revoke it earlier.
The account is placed only in the least-privilege **Obuntu Joiners** group (delegated "Create child objects" on `CN=Computers`
and `SeMachineAccountPrivilege` — not Account Operators or Domain Admins), which lets it add a computer to the domain and nothing else.

---

## 3. Policy: "GPO-like" controls without Windows

Obuntu's signed policy (see [ENTERPRISE.md](ENTERPRISE.md)) is delivered through the directory:

```
\\dc1.corp.example\sysvol\corp.example\obuntu\
    org.json                    organisation name, public policy key + fingerprint (public)
    ca.pem                      the directory's CA certificate (public)
    policy\default.toml(.minisig)           applies to every joined PC
    policy\groups\<host-group>.toml(.minisig)   applies to PCs that joined with that host group
```

- The server signs policy with the **organisation key** (Ed25519, minisign format) when you publish. A PC reads the files over
  SMB 3 with signing as its **own computer account** (Kerberos from `/etc/krb5.keytab`) and gives them to `obuntu-policy`,
  which verifies the signature against the pinned key, the organisation name, the serial (no rollback), expiry and targets, and
  only then enforces the keys it already knows (screen lock, USB, firewall, apt, AI and voice limits, browser, 802.1X Wi-Fi,
  phone companion, secret requests…). A policy it does not understand or cannot verify is **ignored and the previous one
  stays**; a file edited on the share without the key is refused.
- **Merge order** on a PC: file import < policy URL < directory `default` < directory host-group. Locks are the union.
- **Host groups** replace OUs/security-group filtering for now: you choose a host group when you make the join code
  (`kiosks`), and that PC also applies `policy/groups/kiosks.toml`. (A PC's root user can change its own host group: it is
  scoping, not a security boundary.)
- **Renewal:** a policy expires (default 30 days) and PCs keep enforcing it after expiry (flagged stale). The daily timer
  re-issues (same settings, serial+1, new dates) every policy that has less than 10 days left, as long as the signing key is on
  the server.

| Windows Group Policy | Obuntu Directory |
|---|---|
| GPO linked to a domain, OU or site | `default` policy / a host-group policy |
| Security filtering, WMI filters | `targets = ["host:obu-*", "group:kiosks"]` in the policy file |
| Settings (ADMX) | the fixed set of Obuntu keys (ADMX/ADML export and `Registry.pol` import are handled separately via `obuntu-policy admx`; no GPO login scripts) |
| "Enforced" / locked settings | `[lock] keys = [...]`: panels show them as "Managed by <Org>" and refuse changes |
| Refresh interval | hourly timer, jittered; offline PCs keep the last good policy |
| Signing | **mandatory**; a GPO is protected by SYSVOL ACLs only |
| `gpupdate` | `obuntu-policy sync` |

**Out of scope:** real Windows GPO/ADMX. Samba can serve GPOs to Windows clients and RSAT works against it, but Obuntu does not
read them. The PC's `ad_gpo_access_control` stays in log-only mode.

---

## 4. Security model

**Trust.** The server is the root of trust for *who may sign in*. The **organisation signing key** is the root of trust for
*what the PCs enforce*: a PC applies only policy that verifies against the key it pinned, so the SYSVOL share, the network and the
SMB transport are delivery channels, not authorities.

**The signing key lives on the server** (`/var/lib/obuntu/directory/keys/obuntu-policy.key`, root only, mode 0600, not passphrase
protected so renewals can run unattended). Anyone who owns the server can therefore also sign policy, which is the same as
owning a Windows domain controller. If you want the key off the server: copy it away and delete it there, then sign policy
elsewhere with `scripts/obuntu-policy-sign` and publish the result (`obuntu-directory policy publish FILE --sig FILE.minisig`);
the server verifies the signature before publishing. **Back the key up**: without it, PCs must be re-enrolled with a new key.

**Hardening applied** (`/etc/samba/smb.conf`; local additions go in `/etc/samba/obuntu-extra.conf`):

- SMB 3 only (`server min protocol = SMB3`, `client min protocol = SMB3`), **signing mandatory** on server, client and IPC;
- **no LM, no NTLMv1** (`ntlm auth = mschapv2-and-ntlmv2-only`: NTLMv2 plus MS-CHAPv2, which 802.1X Wi-Fi/RADIUS needs; set it
  to `ntlmv2-only` in `obuntu-extra.conf` if you do not use that), `lanman auth = no`;
- LDAP needs strong auth (signing or TLS); **LDAPS** on 636 with a certificate from the directory's own CA (ECDSA P-256, 825 days;
  CA 10 years, CA key at `/var/lib/obuntu/directory/ca/ca.key`, root only);
- `restrict anonymous = 1` (no anonymous listing of users, groups or shares; not 2, because `realm join` reads the domain SID
  over an anonymous pipe first and level 2 makes that fail with "SID structure is not valid"), secure-only dynamic DNS updates, Samba bound only to `lo` and the server's address;
- Kerberos, DNS, LDAP and SMB are served by Samba only, the RPC dynamic ports are limited to 49152-49251;
- the firewall opens only: DNS 53, Kerberos 88 and 464, NTP 123/udp, RPC 135 and 49152-49251, LDAP 389, SMB 445, LDAPS 636,
  global catalog 3268/3269 (tcp, plus udp where needed), **from your client network only**, plus SSH from the network you chose;
- password rules: 12+ characters, complexity, history 12, lockout after 10 failures for 15 minutes.

**Passwords** are never put in an argument list, a log or a file: the admin password goes on stdin; new user and reset passwords
go on stdin; the join code's password exists only inside the code (and the account it opens, for a few minutes).

**What the join code can do** if someone steals it before it is used: add computers to the domain, which is all the account is
for. Samba does not let an ordinary user create computer accounts, so setup makes the group `Obuntu Joiners` and gives it exactly
two things: "Create child objects" on the `Computers` container and the "Add workstations to domain" right. Every join account is
put in that group and in nothing else (not Account Operators, not Domain Admins). It cannot read more of the directory than any
user can, change users or groups, or be used after the join, after it expires (5 minutes to 24 hours) or once revoked. Keep codes
short-lived and revoke unused ones. A directory set up before this change does not have the group yet and `join-code` will refuse
to make codes; on that server, as root, run `samba-tool group add 'Obuntu Joiners'`, read its SID with
`samba-tool group show 'Obuntu Joiners' --attributes=objectSid`, then
`samba-tool dsacl set --objectdn=CN=Computers,DC=<your>,DC=<domain> --sddl='(A;CI;CC;;;<that SID>)'` and
`net rpc rights grant '<NETBIOS>\Obuntu Joiners' SeMachineAccountPrivilege -S 127.0.0.1 -U Administrator`.

**Joined PCs** trust the directory's CA only for the directory (`/etc/obuntu/directory/ca.pem`); it is **not** added to the
system trust store.

---

## 5. Backup and restore

**Backup** (Obuntu Directory → Backup, or `obuntu-directory backup`; also weekly by the maintenance timer, last 8 kept) writes
two files to `/var/backups/obuntu-directory/` (root only):

- `samba-backup-<time>.tar.bz2`: `samba-tool domain backup offline`, a consistent copy of the directory database,
  SYSVOL and configuration taken while the server runs;
- `obuntu-directory-state-<time>.tar.gz`: this add-on's own state: **the organisation signing key, the CA key**, published
  policy history, join-code records. **Treat it as a secret.**

**Copy both files to another computer.** A backup on the server itself is lost with the server.

**Restore** (a dead server, or moving to new hardware). On a fresh Ubuntu 26.04 computer with the same fixed address:

```sh
sudo apt install samba-ad-dc samba-ad-provision krb5-user smbclient chrony ldb-tools ufw
sudo systemctl mask smbd nmbd winbind
sudo samba-tool domain backup restore --backup-file=samba-backup-<time>.tar.bz2 \
     --newservername=DC1 --targetdir=/var/lib/samba
sudo tar -C /var/lib -xzf obuntu-directory-state-<time>.tar.gz --strip-components=0   # restores /var/lib/obuntu/directory
sudo systemctl enable --now samba-ad-dc
```

then re-run the firewall and `smb.conf` hardening (`obuntu-directory setup` on a restored server is refused: copy
`/etc/samba/smb.conf` from your notes, or use the template in `directory/core.py: smb_conf`). The backup file itself is
checked in the practice-VM test by restoring it into a scratch folder; a full restore onto a second machine **has not been
rehearsed yet**.

---

## 6. Command line

```
obuntu-directory setup --domain corp.example --ip 10.0.0.5 --lan 10.0.0.0/24 --org "Example Ltd" [--dry-run]
obuntu-directory status | health [--json]
obuntu-directory users | groups | computers [--json]
obuntu-directory user add alice [--given-name A --surname B --mail M] --password-stdin
obuntu-directory user passwd alice --password-stdin [--must-change]
obuntu-directory user enable|disable|delete alice
obuntu-directory group add|delete "Staff" | members "Staff" | addmember "Staff" alice | removemember "Staff" alice
obuntu-directory computer delete PC1
obuntu-directory join-code [--minutes 30] [--group kiosks] [--label "front desk"] [--qr] [--json]
obuntu-directory codes | revoke ID
obuntu-directory policy status | show [SCOPE] | publish FILE [--scope default|group:NAME] [--bump] [--sig FILE] | remove SCOPE
obuntu-directory backup | backups
obuntu-directory join --code CODE [--domain corp.example] [--server dc1.corp.example] [--computer-name PC1] [--dry-run]
```

On the server these run as root through `directory-admin` (`pkexec` asks once and keeps the authorisation for a while).

## 7. Files

| Path | What |
|---|---|
| `/usr/local/bin/obuntu-directory` | window + command line |
| `/usr/local/lib/obuntu/directory/` | `core.py` (validation, config text, command building, codes, signing), `server.py`, `client.py`, `directory-admin` (root helper), `directory_tests.py` |
| `/etc/samba/smb.conf`, `/etc/samba/obuntu-extra.conf` | hardened Samba configuration / your additions |
| `/var/lib/obuntu/directory/` | `server.json`, `tokens.json`, `ca/`, `keys/`, `policy-history/` (root only) |
| `/var/lib/samba/sysvol/<domain>/obuntu/` | what PCs download (public) |
| `/etc/obuntu/directory/` | on a server: `server.json` (public facts). On a PC: `org.json`, `ca.pem` |
| `obuntu-directory-sweep.timer`, `obuntu-directory-maintenance.timer` | join-code clean-up (30 s), policy renewal and weekly backup (daily) |

## 8. What is proven

Unit tests (77 total: 49 in `directory/directory_tests.py` + 28 in `enterprise/enterprise_tests.py`, run by `tests/run-unit-tests.sh`)
cover config generation (including `restrict anonymous = 1`), `Obuntu Joiners` delegation, command building and injection
attempts, join codes, signing and verification (tamper, wrong key, rollback), the client download, PAM configuration
(`--disable krb5 --enable sss mkhomedir`), and the join plan.

`tools/vm/directory_e2e.py` is the two-VM end-to-end driver (isolated loopback cable, `restrict=on` NAT). Following PR #88, its
full live two-VM Samba AD DC + Ubuntu 26.04 client run passed **46/46 checks** (promoted to `Tested` in
[feature-status.json](feature-status.json) on 2026-12-17), proving:

- VM A: `obuntu-directory setup` provisions the domain, waits for sign-ins (`wait_signins()`), delegates `Obuntu Joiners`,
  and configures hardened `smb.conf` (`restrict anonymous = 1`), firewall rules, LDAPS (certificate verifies against the
  generated CA), and the health page;
- users, groups, a policy and a join code made with the management commands; a user name with shell characters is refused;
- VM B: joins with the long code; the code is used up and its account deleted; B appears under Computers;
- a directory user signs in on B through a real login on a pseudo-terminal (PAM + SSSD + home folder) and through the login
  screen's own authentication path (greetd with the same PAM service) when it is available; a wrong password is refused;
  sign-in works offline (directory unreachable) from the SSSD cache (with `pam_krb5` disabled so SSSD sees and caches the password);
- the default and host-group policies reach B and are enforced and locked; a policy change on A reaches B; a policy edited on
  the share without a signature is refused and the previous one stays; the next signed one is accepted;
- password reset on A changes what B accepts; a disabled user cannot sign in; an enabled one can;
- backup files are written and restore into a scratch folder.

## 9. Limits

- **One domain controller.** No replication, no second DC, no failover: a dead server means no *new* sign-ins on PCs that have
  never signed in; PCs keep working from caches. Plan backups.
- **Samba AD is in Ubuntu universe:** community security fixes only, no Canonical SLA without Ubuntu Pro (ESM-Apps).
- No Windows clients are supported or tested; ADMX/Registry.pol are handled by `obuntu-policy admx` (not served as Windows GPOs); no OUs-based policy yet (host groups instead); no password
  writeback from a PC beyond what SSSD/Kerberos give; no smart-card or FIDO2 sign-in.
- Group policy login rights from Windows GPOs stay log-only.
- The signing key is on the server (see the security model); no hardware-key signing yet.
- Not tested: real hardware, a LAN with DHCP/other DNS servers, slow or lossy links, 100+ PCs, upgrades of Samba between releases.
- Backups are not encrypted by Obuntu: protect the files you copy off the server.

## 10. Phase-2 ideas

Second DC and replication; restore wizard with a rehearsal; signing key on a hardware key or offline with a "sign" button on a
laptop; OU/security-group based policy scoping (read the PC's groups over Kerberos); RADIUS (FreeRADIUS against Samba) for
802.1X; BitLocker-like disk key escrow for Obuntu's LUKS; audit log page; email/ntfy alerts for the health page; import users
from CSV; self-service password change from the PC with Kerberos expiry warnings.
