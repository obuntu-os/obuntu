# Phone companion (optional, off by default)

See Obuntu's notifications and answer its approval cards and password cards from your phone, over **Tailscale** or a
private network you choose. Phase 1 + Phase 2 live VM proof: **Tested** in the Obuntu KVM test VM (`phone_e2e` 74/74 with a stand-in
phone covering Phase 1 cards, real `pam_unix` 2FA pairing, live `polkitd`, `sudo -A`, `usb-prompt`, leak scan, and the `obuntu.polkit-agent`
AppArmor profile; real physical iOS/Android phone hardware testing remains a hardware-only check). Phase 2 (root and permission prompts on
the phone: polkit, `sudo`, USB devices) is behind its own switch:
[PHONE-COMPANION-PHASE2.md](PHONE-COMPANION-PHASE2.md).

## How you use it

1. **Super+Space → Connect → Phone companion** (or press **Super+Shift+P**, or `obuntu-phone open`): a panel in the top bar with the switch. Switch it on. (It is off until you do, and your organisation
   can forbid it: `[ai] allow_phone_companion = false`, see ENTERPRISE.md.)
2. It listens only on **Tailscale** (when you have it) or the private networks you tick under the switch. Nothing else.
   Obuntu's firewall blocks incoming connections: Tailscale's interface is already open if you installed Tailscale from Obuntu;
   for a local network press **Allow in firewall** next to it once (asks for your password; `obuntu-phone firewall allow NAME`).
3. Press **Pair a phone**. A QR code appears; it works **once**, for **2 minutes**.
4. Scan it with the phone's camera and open the link. Name the phone, type the **login password of this computer's user**
   (the page shows the account name; the QR alone never pairs a phone) and press **Pair**. The page can be added to the home
   screen and then opens like an app, full screen, with the Obuntu icon (**Obuntu Companion**: it is a web app with a manifest,
   `apple-mobile-web-app-capable` and PNG icons; no app store).
   **No certificate warning**: with Tailscale HTTPS Certificates on, the page is served on the machine's `.ts.net` name with a
   real Let's Encrypt certificate (panel: "Trusted HTTPS certificate (Tailscale)"). Without that, press **Fix SSL on phone
   (Install CA)** in the panel and scan the second QR: it opens a small setup page with a one-tap **iPhone / iPad** profile and an
   **Android** certificate; install it once (iPhone: Settings, Profile Downloaded, Install; then Settings, General, About,
   Certificate Trust Settings, switch on full trust. Android: Settings, Security, Encryption &amp; credentials, Install a
   certificate, CA certificate). After that the phone trusts this computer for good.
5. Whenever Obuntu asks for approval, the card shows on the phone too. Tap **Approve / Allow**, **Deny** or **Stop**; for a
   password card type the password on the phone and tap **Send privately**. The desk shows **"Answered from <phone>"**.
   The card on the computer stays visible and works as usual; **the first answer wins**.
6. **Remove** a phone in the same panel: it stops working at once. **Unpair this phone** on the phone does the same.

7. **Root and permission prompts on the phone** (optional, off until you switch on **Root & permission prompts on phone**,
   `obuntu-phone polkit on|off [phone]`): administrator password prompts (system settings, updates, `pkexec`), `sudo` started
   from a panel, and new USB devices also appear on the phone. See [PHONE-COMPANION-PHASE2.md](PHONE-COMPANION-PHASE2.md).
   They keep working **while the screen is locked** (the screen stays locked; switch: **Also while the screen is locked**,
   `obuntu-phone locked on|off`).

Command line (the panel does all of this): `obuntu-phone status|on|off|interfaces|interface add NAME|pair|ca-qr|polkit on|off|locked on|off|usb-prompt|devices|remove ID|forget-all`.

## What the phone can do (and nothing else)

| Request | What it does |
|---|---|
| list notifications | titles and bodies after the same redaction as Ask AI (names, e-mails, IPs, keys, passwords, home path hidden), newest 30 |
| list the pending card | the words on the on-screen card (never the password broker's internal id) |
| answer a card | approve / deny / stop; for an access card: tick offered scopes, once or always (only if the card offers it) |
| send a password | for a password card only, encrypted in the phone's browser for this computer's key |
| unpair itself | |

There is **no** route that runs a command, reads a file, opens a shell, changes a setting or answers anything but the card that is waiting.

## Security model

* **Off by default**; the systemd user unit is not enabled until you switch it on (`ExecCondition` also stops it when it is
  switched off or policy forbids it). Policy `allow_phone_companion = false` wins: `obuntu-phone on` refuses, the
  service stops within seconds, the switch is greyed out. An unreadable policy counts as "off".
* **Firewall**: the machine's firewall (deny incoming) stays in front: only the interface you allow is opened, for this one port.
* **Where it listens**: only the private addresses (RFC 1918, Tailscale 100.64.0.0/10, IPv6 unique-local) of interfaces you
  chose; Tailscale and your home network (Wi-Fi or Ethernet) when you chose nothing; **never 0.0.0.0 or ::**, never a public or loopback address. Clients whose
  address is not private are refused too. The unit runs unprivileged with no sandbox directives
  (any of them makes systemd --user set no_new_privs, which stops PAM's setgid `unix_chkpwd` and every pairing fails), 96 MB.
* **Pairing needs two things**: the QR's one-time code **and** the login password of this computer's user. The phone fetches this
  computer's public keys (`/api/pairkey`, checked against the QR's fingerprint), encrypts the password end to end (ECDH P-256 + HKDF +
  AES-GCM, bound to the pairing token and the request's nonce, so it cannot be replayed for another pairing), and this computer checks it
  with **PAM** (`libpam` through `ctypes`; `pam_unix` verifies the logged-in user's own password without root). The password is
  opened into a `bytearray` and zeroed straight after PAM has it: never logged, stored, put in an argument or an environment variable.
  It is only checked once the QR's token is valid; a wrong password does not spend the token, but **5 wrong passwords in 5 minutes
  (from any address) lock pairing and burn the QR**. If PAM cannot be used, pairing is refused (fails closed).
* **Pairing code**: a 128-bit one-time code in the QR (`#t=` in the URL fragment, so it is never sent in a request line or log),
  valid 2 minutes, consumed on first use (a wrong guess does not use it up; 5 failures from one address lock that address
  for a minute). The phone makes its own **ECDSA P-256 key, non-extractable**, and proves it holds it while pairing.
  The computer stores only the public key (`~/.config/obuntu/phone/devices.json`, 0600). Up to 8 phones. The desk gets a
  notification "Phone paired".
* **Every request is signed** by the phone's key over method, path, body hash, a fresh nonce, a timestamp (±60 s) and the
  short-lived (15 minute) session token. Nonces are never accepted twice, so a recorded request cannot be replayed; a
  signature for one path never works for another. A removed phone is refused on its very next request.
* **TLS, two tiers**: (1) when the tailnet has HTTPS Certificates on (`tailscale status --json` lists the machine in `CertDomains`
  and `tailscale cert` works) the `.ts.net` name serves Tailscale's own Let's Encrypt certificate (kept 0600 in the companion's
  directory, fetched again when under 30 days are left) and is the primary pairing address (`trusted: "tailscale"`). (2) Otherwise,
  and on Wi-Fi, a **per-machine two-tier PKI**: `Obuntu Phone CA` (10 years, `CA:TRUE, pathlen 0`, key usage keyCertSign/cRLSign,
  `ca.pem` + `ca-key.pem`, 0600) signs the server certificate (365 days, never over 397, `serverAuth`, the listening addresses and the
  tailnet name as SANs). The CA is **name-constrained** to private-network addresses and `ts.net`, so even a stolen CA key cannot
  impersonate a public website for a phone that installed it. The server certificate's key is still the identity key, so the pin in the
  QR is unchanged. The CA's public certificate is served on a tiny **read-only HTTP port (the HTTPS port + 1, the same private
  addresses, never 0.0.0.0)**: `/setup`, `/ca.crt`, `/ca.mobileconfig` and nothing else (no secret, no pairing code, no API); the same two
  files are on the HTTPS port too.
* **The computer proves itself too**: the QR carries a fingerprint of this computer's identity key; the phone pins it at
  pairing and checks the signature on every answer. A browser cannot pin a TLS certificate, so this application-level
  check is what protects against someone answering from a different machine on the network, even if the certificate
  warning was clicked through. (The identity key is also the TLS certificate's key, so it keeps working when the
  certificate is renewed or the address changes.)
* **Passwords end to end**: the browser derives a key with ECDH P-256 + HKDF against this computer's separate
  encryption key (signed by the identity key, so the phone knows it is the right one), encrypts with AES-GCM bound to that
  card, and sends it. The server decrypts into memory, hands it to the **existing per-user broker**
  (`computer/secret_vault.py`: one line, exactly as the on-screen field does), and zeroes its copy. The value is never
  written to a file, log, argument or environment variable, never kept on the phone (the field is emptied before the
  request leaves), and the AI that asked still only gets the opaque one-use reference.
* **As strong as at the desk, never stronger**: only the live card, by its nonce, once; an answer must name the exact card
  text the phone displayed (a card swapped under the finger is refused); access-card answers go through the desk's own
  rule (`grants.read_decision`: offered scopes only, "always" only when the card allows it, nothing ticked = deny);
  a password card cannot be "approved" without a password; no "approve all", no standing approval; each card is its own
  signed request; the phone's Approve button is disabled for the first second of a new card.
  Risky-action cards still need an explicit tap per action. Answers (including refused ones) are limited to 10 quickly, then one every 6 seconds.
* **First answer wins**: the answer file is created exclusively (`link()`), so if the desk answered first the phone is told
  "Already answered at the desk" and nothing is overwritten. (The on-screen card writes with a plain rename; if both
  tap inside the asker's 80 ms poll the desk's answer is the one the program may see.)
* **Hardening**: strict CSP, no inline scripts, text only (no `innerHTML`), `no-store`, `nosniff`, no cookies, no
  localStorage; max body 8 KB, 16 simultaneous connections, per-address rate limit (10/s) and lockout; 10-second timeouts;
  nothing about phones, paths or bodies in logs. Audit rows (`computer-audit.jsonl`) record device name, kind and decision,
  never card text or secrets.

### What it does not protect against

* Anyone who scans a pairing QR within its 2 minutes can pair (that is what the QR is for): do it in private, and look at
  the "Phone paired" notice and the device list.
* An **unlocked, stolen phone** can answer cards until you press Remove: lock your phone. Its key cannot be copied out, but
  it can be used.
* A hostile program on your tailnet cannot answer anything without a paired key, but can reach the page and the pairing
  endpoint (rate limited); use Tailscale ACLs to limit who can reach this computer's port 47800.
* Until the CA is installed (or Tailscale HTTPS is on), a phone browser warns about the certificate and some will not run the
  offline shell (service worker); the app then needs the connection to start.
* Whoever has the QR **and** your login password can pair a phone: the password is the second factor, so do not type it on a
  phone you do not own. A paired phone can answer root prompts only if you switched **Root & permission prompts on phone** on.
* Notifications refresh while the app is open (no background push in phase 1).

## Files

`overlay/usr/local/lib/obuntu/companion/` (`core.py` keys, the local CA and certificates, pairing, PAM check, signatures, limits, interfaces; `cards.py` the card bridge and the
permission bus; `permission.py` desk + phone prompts, USB; `polkit_agent.py` the polkit agent and `sudo -A` helper; `server.py` incl. the setup page; `standin_phone.py` the test phone), `overlay/usr/share/obuntu/phone/` (the web app), `usr/local/bin/obuntu-phone`, `usr/local/bin/obuntu-polkit-agent`,
`etc/systemd/user/obuntu-phone.service`, `etc/systemd/user/obuntu-polkit-agent.service`, `etc/apparmor.d/obuntu.polkit-agent`, panel in `AiHubOverlay.qml`. Needs `python3-cryptography` and `qrencode`.

## Tests

* `companion/companion_tests.py` (47 original tests, now with the laptop-password pairing, plus the local CA, the setup page, Tailscale tier and 2FA tests) and
  `companion/polkit_agent_tests.py` (the polkit agent, askpass, USB prompt, permission bus, locked-screen rules, D-Bus signatures, and the `obuntu.polkit-agent` AppArmor profile): pairing token one-use and expiry, signatures, replay, sessions, rate limits and
  lockout, interface binding (never 0.0.0.0, public or link-local), who may connect, redaction, password encryption, policy off,
  card answering (first answer wins, scopes, password card), a real TLS server with a Python stand-in phone, **and the web
  app's own `crypto.js` + `client.js` run under Node against the real server** (WebCrypto ↔ Python interoperability).
* `tests/qml-smoke-phone.sh`: the panel (switch, networks, QR, countdown, pairing closes when a phone pairs, Remove, policy lock).
* `tests/test-security-backports.sh`: offline `apparmor_parser -Q` check and `obuntu-confine` wiring for `obuntu.polkit-agent` and the decoder profiles.
* `tools/vm/guest/phone_e2e.py`: 74/74 checks inside a throwaway KVM VM, with the phone in a second network namespace joined by a veth pair (Phase 1 cards + Phase 2 live `polkitd`, PAM 2FA, `sudo -A`, `usb-prompt`, leak scan, and AppArmor confinement).
