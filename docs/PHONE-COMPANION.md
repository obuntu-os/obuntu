# Phone companion (optional, off by default)

See Obuntu's notifications and answer its approval cards and password cards from your phone, over **Tailscale** or a
private network you choose. Phase 1. Status: **Experimental** (tested with a stand-in phone, not yet with a real
phone). Phase 2 (system password prompts) is only a plan: [PHONE-COMPANION-PHASE2.md](PHONE-COMPANION-PHASE2.md).

## How you use it

1. **Super+Space → Connect → Phone companion** (or press **Super+Shift+P**, or `obuntu-phone open`): a panel in the top bar with the switch. Switch it on. (It is off until you do, and your organisation
   can forbid it: `[ai] allow_phone_companion = false`, see ENTERPRISE.md.)
2. It listens only on **Tailscale** (when you have it) or the private networks you tick under the switch. Nothing else.
   Obuntu's firewall blocks incoming connections: Tailscale's interface is already open if you installed Tailscale from Obuntu;
   for a local network press **Allow in firewall** next to it once (asks for your password; `obuntu-phone firewall allow NAME`).
3. Press **Pair a phone**. A QR code appears; it works **once**, for **2 minutes**.
4. Scan it with the phone's camera and open the link. Name the phone and press **Pair**. The page can be added to the
   home screen (it is a web app, no app store). The phone's browser may warn about the certificate **once**
   (a self-signed one); this is expected, the page checks this computer's identity itself (see below). With Tailscale
   HTTPS enabled on your tailnet, Obuntu uses Tailscale's own certificate and there is no warning.
5. Whenever Obuntu asks for approval, the card shows on the phone too. Tap **Approve / Allow**, **Deny** or **Stop**; for a
   password card type the password on the phone and tap **Send privately**. The desk shows **"Answered from <phone>"**.
   The card on the computer stays visible and works as usual; **the first answer wins**.
6. **Remove** a phone in the same panel: it stops working at once. **Unpair this phone** on the phone does the same.

Command line (the panel does all of this): `obuntu-phone status|on|off|interfaces|interface add NAME|pair|devices|remove ID|forget-all`.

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
  chose; Tailscale only when you chose nothing; **never 0.0.0.0 or ::**, never a public or loopback address. Clients whose
  address is not private are refused too. The unit allows only AF_UNIX/INET/INET6/NETLINK, no capabilities,
  `ProtectSystem=strict`, `NoNewPrivileges`, 96 MB.
* **Pairing**: a 128-bit one-time code in the QR (`#t=` in the URL fragment, so it is never sent in a request line or log),
  valid 2 minutes, consumed on first use (a wrong guess does not use it up; 5 failures from one address lock that address
  for a minute). The phone makes its own **ECDSA P-256 key, non-extractable**, and proves it holds it while pairing.
  The computer stores only the public key (`~/.config/obuntu/phone/devices.json`, 0600). Up to 8 phones. The desk gets a
  notification "Phone paired".
* **Every request is signed** by the phone's key over method, path, body hash, a fresh nonce, a timestamp (±60 s) and the
  short-lived (15 minute) session token. Nonces are never accepted twice, so a recorded request cannot be replayed; a
  signature for one path never works for another. A removed phone is refused on its very next request.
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
* Browsers on some phones will not run the offline shell (service worker) over a self-signed certificate; the app then needs
  the connection to start. Tailscale HTTPS certificates avoid this.
* Notifications refresh while the app is open (no background push in phase 1).

## Files

`overlay/usr/local/lib/obuntu/companion/` (`core.py` keys, pairing, signatures, limits, interfaces; `cards.py` the card bridge;
`server.py`; `standin_phone.py` the test phone), `overlay/usr/share/obuntu/phone/` (the web app), `usr/local/bin/obuntu-phone`,
`etc/systemd/user/obuntu-phone.service`, panel in `AiHubOverlay.qml`. Needs `python3-cryptography` and `qrencode`.

## Tests

* `companion/companion_tests.py` (46): pairing token one-use and expiry, signatures, replay, sessions, rate limits and
  lockout, interface binding (never 0.0.0.0, public or link-local), who may connect, redaction, password encryption, policy off,
  card answering (first answer wins, scopes, password card), a real TLS server with a Python stand-in phone, **and the web
  app's own `crypto.js` + `client.js` run under Node against the real server** (WebCrypto ↔ Python interoperability).
* `tests/qml-smoke-phone.sh`: the panel (switch, networks, QR, countdown, pairing closes when a phone pairs, Remove, policy lock).
* `tools/vm/guest/phone_e2e.py`: inside a throwaway VM, with the phone in a second network namespace joined by a veth pair.
