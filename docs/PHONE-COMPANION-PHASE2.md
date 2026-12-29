# Phone companion, phase 2: root, permission and USB prompts on the phone

Status: **Experimental** — unit-tested and **proven live in the Obuntu KVM test VM** (`tools/vm/guest/phone_e2e.py`, 74/74 checks
passing against live `polkitd`, real `pam_unix` 2FA pairing, real `pkcheck` polkit auth + desk-only refusal, real `sudo -A` via
`sh/askpass`, `obuntu-phone usb-prompt` allow/block/timeout, full leak scan, and the `obuntu.polkit-agent` AppArmor profile in both
complain and enforce modes); **not yet tested on real physical iOS/Android phone hardware** (see "Still to prove" below).

When the desktop asks for the **administrator password** (polkit: installing a package from a panel, changing a system setting,
`pkexec`), when a GUI tool runs `sudo -A`, or when the kernel meets a **new USB device**, the same prompt also appears on the paired
phone. Answer at the desk or on the phone; **the first answer wins** and cancels the other. Off until you switch on
**Root & permission prompts on phone** (`obuntu-phone polkit on|off [phone]`).

## One pipeline for every operating-system permission

```
 requesters                                      phone service (obuntu-phone.service)            paired phone
 obuntu-polkit-agent  (pkexec, settings, updates) ─┐
 obuntu-polkit-agent askpass  (GUI `sudo -A`)      ├─ one JSON line per message ─► PermissionBus ─► signed, rate-limited API ─► web app
 obuntu-phone usb-prompt  (USBGuard hook)          │   0600 unix socket                (cards.py)         (ECDH + AES-GCM answers)
 any future kernel / privacy hook                  ┘   perm.sock in $XDG_RUNTIME_DIR/obuntu/phone
```

Each requester shows its prompt at the desk **and** posts a card to the bus; `permission.ask_round()` (permission.py) is the one place
where "first answer wins" is implemented. Card kinds:

| kind | needs | phone buttons | requester |
|---|---|---|---|
| `system-auth` | a password | **Authenticate** (password encrypted on the phone), **Cancel** | polkit agent, sudo askpass |
| `usb-auth` | a decision | **Allow** / **Block** | `obuntu-phone usb-prompt` |
| `os-permission` | a decision | **Approve** / **Deny** | anything else (reserved) |

Obuntu's own approval, access and password cards (computer use, risky actions) keep their existing file-based path and the same
phone UI; `/api/cards` shows an operating-system prompt first, then the Obuntu card.

## The polkit agent

`obuntu-polkit-agent` (per-user unit `obuntu-polkit-agent.service`, enabled by `obuntu-phone polkit on`) registers
`org.freedesktop.PolicyKit1.AuthenticationAgent` on the system bus at `/org/obuntu/PolkitAgent` for the current session
(`XDG_SESSION_ID`, else `loginctl`), using `Gio` only. It stops `hyprpolkitagent` while it runs; **`ExecStopPost` starts it again
however the agent ends**, so the desk is never left without a password prompt. Only polkitd may call it (the caller's bus name is
checked against the owner of `org.freedesktop.PolicyKit1`).

For each `BeginAuthentication` it picks the account (this user when the identities include them directly or through a group such as
`sudo`), starts polkit's own helper (`polkit-agent-helper-1`: run directly when it is setuid root; on current Ubuntu it is
socket-activated, so the same conversation goes over `/run/polkit/agent-helper.socket`), and answers `PAM_PROMPT_ECHO_OFF` with the first
password from the desk form (Obuntu's `obuntu-form`, zenity as a fallback) or the phone. The helper itself tells polkitd the result.
`FAILURE` shows "Wrong password, try again." on both (up to PAM's three tries, each with a **new** card id). `CancelAuthentication`
cancels both at once. On the phone the card shows polkit's message (after the Ask AI redaction), the **program that asked** (a plain
name; never its arguments), the **action id** and the **account**.

## Where the password goes

* The phone encrypts it in the browser: ECDH P-256 + HKDF + AES-GCM to this computer's separate encryption key (signed by the identity key
  the phone pinned at pairing). The AES-GCM **AAD (and HKDF info) is the card id**, and the card id is
  `bind_id(nonce, action id, polkit cookie)`: a hash of all three, so a ciphertext made for another request, action or cookie does not
  open. The phone never sees the cookie.
* The phone service **does not decrypt it**: it forwards the ciphertext over the 0600 socket to the requester, which holds the key.
* The requester opens it into a **`bytearray`**, writes it to the helper from that same buffer and **zeroes it in `finally`** at once.
  Never in a file, argument, environment variable or log; `PR_SET_DUMPABLE=0` and no core dumps (also `LimitCORE=0`). (A desk password
  comes back through a pipe as bytes; the bytearray made from it is zeroed the same way. Python still holds the immutable `bytes`
  from the AEAD library and the pipe until they are collected: no worse than any pure-Python agent.)
* Per phone **3 password tries a minute** on top of PAM's own delay; one prompt at a time; 60-second cards.
* **AppArmor confinement**: `/etc/apparmor.d/obuntu.polkit-agent` (packaged in `obuntu-security`, managed by `obuntu-confine` in complain
  mode by default and switchable with `sudo obuntu-security confine enforce|complain`) denies all `inet`/`inet6` networking, `ptrace (trace)`,
  and unrelated user secrets/browser profiles (`abstractions/obuntu-decoder-secrets`) even while in complain mode, while permitting only the
  local UNIX sockets (`org.freedesktop.PolicyKit1`, `org.freedesktop.login1`, `/run/polkit/agent-helper.socket`, `perm.sock`) and helpers the
  agent needs. Verified passing the full 74/74 VM proof in both complain and enforce modes.

## Switches and policy (all checked by the phone service for every prompt, and by the requester)

| Control | Meaning |
|---|---|
| phone companion on, organisation `allow_phone_companion` | the base requirement |
| **Root & permission prompts on phone** (`obuntu-phone polkit on|off [ID|NAME]`, per phone in `devices.json`) | at least one paired phone must have it on; default **off** |
| organisation `[ai] allow_phone_polkit = false` (effective `[computer]`) | forbids it (`obuntu-phone polkit on` refuses, prompts stay at the desk). Unset means allowed. |
| **Also while the screen is locked** (`obuntu-phone locked on|off`, `prefs.json: allow_while_locked`) | default **on**, see below |
| organisation `[ai] allow_phone_while_locked = false` (effective `[computer]`) | forbids phone prompts while locked. Unset means allowed. |
| **Admin commands (sudo)** (`obuntu-phone admin-commands on|off [ID|NAME]`, per phone: `allow_admin_commands`) | default **off**. When on, `pkexec` / GUI sudo of any program (`org.freedesktop.policykit.exec`) also goes to that phone, and only that phone: the card shows the exact command (secrets redacted, at most 120 characters) and who it runs as, with a warning to approve only what you started. Turning it on also turns on root & permission prompts for that phone. |
| organisation `[ai] allow_phone_admin_commands = false` (effective `[computer]`) | forbids admin commands on phones (also forbidden whenever `allow_phone_polkit = false`). Unset means allowed, behind the per-phone switch. |
| **Pairing cooling-off period** (`obuntu-phone polkit-age <hours|off>`, `prefs.json: min_pair_age_hours`, org `[ai] phone_polkit_min_pair_hours`) | optional minimum hours a phone must stay paired (e.g. `24`) before it may answer root, sudo, USB, or security-fix prompts; effective value is `max(user, org)`. Default **0** (off). |
| **Biometric check before root passwords** (`obuntu-phone webauthn on|off`, `prefs.json: require_webauthn_uv`, org `[ai] phone_require_webauthn_uv`) | optional WebAuthn platform user-verification (`UP` + `UV`, ES256 P-256, `rpIdHash`, origin, card-bound single-use challenge, monotonic `signCount`) verified before `POST /api/password` on `system-auth` cards. Needs a hostname (such as Tailscale MagicDNS), not an IP literal. Default **off**. |
| desk-only actions | disk encryption (`udisks2.encrypted-*`, `modify-device`, `format`), user and group management, polkit rules (`org.freedesktop.policykit.*` other than `exec` with the switch above), Obuntu enterprise tooling are **never** offered to a phone |

Managed (enterprise) machines: set `allow_phone_polkit`, `allow_phone_while_locked`, `phone_polkit_min_pair_hours`, and
`phone_require_webauthn_uv` under `[ai]` in the signed policy bundle (`enterprise/policy.py`, `enterprise/enforcers.py`, written
to `/etc/obuntu/managed/ai.json`). `_MANAGED_MAP` in `ai/providers.py` maps them into the effective `[computer]` policy so
organisation policy overrides `ai-policy.toml` and user preferences.

## While the screen is locked

Phones keep working with the laptop locked, by default: the prompt is still sent to the phone, you authenticate or approve there, and
background tasks carry on. **The lock screen is never touched**: nothing is typed into it, no keyboard focus is taken, nothing is
unlocked; the desk prompt waits until you unlock (it is cancelled if the phone answers first). If you (or your organisation) turn it
off, a card already on the phone is taken back when the screen locks and nothing new is sent while locked. Computer-use mouse and
keyboard control still pauses on the lock screen (unchanged).

## `sudo -A`

`SUDO_ASKPASS` helper `sh/askpass`: when phone prompts are on (`obuntu-polkit-agent phone-ready`) it runs
`obuntu-polkit-agent askpass PROMPT`: desk prompt plus a `system-auth` card (action `org.obuntu.sudo`, "program via sudo"), password
written to stdout for sudo, exit 1 if cancelled (no second prompt). In every other case it is the plain zenity prompt as before. The phone is told
"sent" as soon as the password is written (sudo, not the helper, checks it, and asks again if it was wrong).

## USB devices (`obuntu-phone usb-prompt`)

A USBGuard hook: `obuntu-phone usb-prompt --rule 'allow id 046d:c31c serial "..." name "..." via-port "1-4" with-interface { 03:01:01 }'
[--timeout 30] [--apply --device-id N] [--json]` asks at the desk and on the phone, prints `allow` or `block`, exits **0 to allow, 1 to
block**, and with `--apply` runs `usbguard allow-device|block-device N`. **Nobody answering in time blocks.** The card shows the name,
ID, class, port and the last four characters of the serial; a device that identifies as a keyboard gets a plain warning (it could type
commands). Wire it as USBGuard's implicit-policy hook, or from a udev rule for a device you want asked about.

## Proven in the VM

`tools/vm/guest/phone_e2e.py` (74/74 passing inside a throwaway KVM VM with the stand-in phone in a second network namespace joined by a
veth pair):

* Real 2FA pairing over `pam_unix`: wrong login password refused (HTTP 403, no device paired, QR token preserved) and correct login password
  accepted.
* `obuntu-phone polkit on` starts `obuntu-polkit-agent.service`, steps `hyprpolkitagent` aside, registers
  `org.freedesktop.PolicyKit1.AuthenticationAgent` on the live system D-Bus with `polkitd` (confirmed by duplicate-registration refusal for the
  session and `AccessDenied` for non-`polkitd` callers), and `obuntu-phone polkit off` restores `hyprpolkitagent` via `ExecStopPost`.
* Real polkit authorization checks via `pkcheck` inside the graphical session: desk-only `org.freedesktop.policykit.exec` stays at the desk
  and is never offered to the phone; non-desk-only `org.obuntu.cooling.set` reaches the phone as a `system-auth` card, rejects a wrong
  encrypted password (403) and issues a fresh card with notice, then accepts the encrypted login password (200) through live `polkitd`/PAM
  (`pkcheck` exits 0, `phone-permission` logged to the audit trail without secrets).
* Real `sudo -A` via `sh/askpass` answered from the stand-in phone with encrypted password (`sudo -k -A /usr/bin/id -u` exits 0 with `0`).
* Real `obuntu-phone usb-prompt`: phone allow (exit 0, keyboard warning + masked serial), phone block (exit 1), and timeout blocks (exit 1,
  card withdrawn).
* Leak scan confirming neither the vault secret nor the login password ever appeared in system/user journald, `~/.local/state/obuntu/phone`,
  `~/.config/obuntu`, guest logs/files, or any `/proc/*/cmdline` or `/proc/*/environ`.
* AppArmor profile `/etc/apparmor.d/obuntu.polkit-agent` loaded via `obuntu-confine` and verified passing all 74/74 checks in both complain
  and enforce modes.

## Still to prove (before this leaves Experimental)

1. Real physical iOS and Android phone hardware tests (installing the local CA profile/certificate, Tailscale HTTPS certificate, WebAuthn
   biometric prompt on real mobile browsers, and PWA behaviour — a hardware-only check).

## Tests

* `companion/polkit_agent_tests.py`: helper protocol parsing, both helper transports (setuid-style stdin and the socket), desk first / phone
  first / wrong password / cancel from either side, **AAD binding** to nonce + action id + cookie, password buffers zeroed and absent from
  files, logs and the audit trail, desk-only actions, org policy, **delivered while locked** (default) and **blocked** when the person or the
  organisation turns it off (also mid-prompt), `sudo -A` (and the askpass script's exit codes), the USB flow (phone allow / block, desk allow,
  timeout blocks, locked), the bus socket's rules, polkit D-Bus registration signatures, the `obuntu.polkit-agent` AppArmor profile syntax and
  packaging, and the web app's own WebCrypto code under Node round-tripping `system-auth` and `usb-auth` cards.
* `tools/vm/guest/phone_e2e.py`: 74/74 live VM checks covering Phase 1 + Phase 2 end to end.
* `tests/test-security-backports.sh`: offline `apparmor_parser -Q` syntax check and `obuntu-confine` wiring check for all `obuntu.*` profiles
  including `obuntu.polkit-agent`.
