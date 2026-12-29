# Obuntu Companion Wire Protocol Specification (v1)

This document defines the exact wire protocol, cryptographic primitives, TLS pinning rules, and Server-Sent Events (SSE) push stream used by native Android and iOS Obuntu Companion clients to communicate with `obuntu-phone.service` (`overlay/usr/local/lib/obuntu/companion/server.py` and `core.py`).

All deterministic test vectors live in [`test-vectors.json`](./test-vectors.json) and are verified byte-for-byte against `companion/core.py` and `phone/crypto.js`.

---

## 1. Transport & Network Policy

- **Private networks only**: The server binds strictly to private addresses chosen by the user (Tailscale `100.64.0.0/10`, RFC 1918, IPv6 ULA `fc00::/7`, or `.ts.net` DNS names). Never `0.0.0.0` or public internet endpoints.
- **Every address in one QR**: when the computer listens on more than one network (Wi-Fi and Tailscale, say), the pairing link adds the others as `h=host:port,host:port` (at most six; web pages ignore it). The Android and iOS apps pair over the first address that answers, keep the rest, and move to the next when the current one stops answering. The identity key and TLS pin are the same at every address, so switching never weakens the check.
- **Default port**: `47800` (HTTPS, TLS 1.2+).
- **Zero telemetry**: Native apps communicate strictly with paired Obuntu host(s) on the local LAN or Tailscale mesh. No third-party push servers (no FCM, no APNs relay, no cloud broker).
- **Direct TLS Pinning (No CA Import / `.mobileconfig` Required)**:
  - During pairing, the laptop's TLS leaf certificate carries the laptop's P-256 identity key (`identity.pem`) when served under the local PKI, or a valid Tailscale Let's Encrypt certificate when served over `.ts.net`.
  - Native clients **pin directly** against one of:
    1. **Leaf certificate SHA-256** (`tls_cert_sha256` from `/api/native-info`),
    2. **Leaf SPKI SHA-256** (`tls_spki_pin` = `sha256/<standard-base64>` or `pin` in `obp1:` QR), or
    3. **Identity P-256 public key** (`srv_pub` from pairing / `fingerprint(pubRaw) == k` from QR).
  - Application-layer response signatures (`X-Srv-Sig`) are **always** verified against the pinned `srv_pub` in addition to TLS pinning.

---

## 2. Encoding Conventions

- **`b64u(bytes)`**: URL-safe Base64 (`-` and `_`, **no `=` padding**).
- **P-256 public keys**: Uncompressed X9.62 point (`0x04 || X(32 bytes big-endian) || Y(32 bytes big-endian)`, total **65 bytes**).
- **ECDSA P-256 signatures**: Raw IEEE P1363 concatenation `r(32 bytes big-endian) || s(32 bytes big-endian)` (total **64 bytes**), encoded with `b64u`.
  - *Android JCA note*: Standard `SHA256withECDSA` produces ASN.1 DER; native clients must convert DER ↔ raw 64-byte `r || s` (or use `SHA256withECDSAinP1363Format` where available).
  - *iOS CryptoKit note*: `P256.Signing.ECDSASignature.rawRepresentation` is already raw 64-byte `r || s`, and `Data([0x04]) + publicKey.rawRepresentation` is the 65-byte uncompressed X9.62 point.
- **Identity Fingerprint `k`**:
  ```text
  k = b64u(SHA-256(identity_pub_raw_65)[0..15])   // 128 bits = 22 b64u chars
  ```
- **Nonces**: 16 random bytes encoded with `b64u` (regex `^[A-Za-z0-9_-]{16,64}$`). Never reused.
- **Timestamps (`X-Ts`)**: Integer Unix epoch seconds as ASCII decimal string. Server enforces `|server_now - ts| <= 60s`.

---

## 3. QR Pairing Formats & 2FA Pairing Flow

Native apps MUST accept both QR URI formats:

1. **Native compact deep-link (`obp1:`)**:
   ```text
   obp1://pair?u=<url-encoded-https-base-url>&t=<token>&k=<identity_fp>[&pin=<b64u-spki-sha256>]
   ```
   Example:
   ```text
   obp1://pair?u=https%3A%2F%2F100.64.0.10%3A47800&t=pairTok_0123456789abcd&k=<fp>&pin=<spki_b64u>
   ```
2. **Existing Obuntu PWA QR URL** (direct backwards compatibility with `obuntu-phone pair`):
   ```text
   https://<host>:<port>/pair#t=<token>&k=<identity_fp>
   ```

### Step 3.1: Fetch & Verify Computer Keys (`GET /api/pairkey`)
Request: `GET /api/pairkey` (no auth headers).

Response (`200 OK`):
```json
{
  "srv_pub": "<b64u 65-byte identity pub>",
  "enc_pub": "<b64u 65-byte encryption pub>",
  "enc_sig": "<b64u 64-byte ECDSA sig>",
  "user": "<linux username>"
}
```

Client MUST verify before showing/encrypting the login password:
1. `fingerprint(unb64u(srv_pub)) == k` (from QR).
2. `verify_ecdsa_p256(unb64u(srv_pub), b"enc\n" + unb64u(enc_pub), unb64u(enc_sig)) == true`.

### Step 3.2: Pair with 2FA Login Password (`POST /api/pair`)
1. Generate a **non-extractable** device ECDSA P-256 keypair (Android Keystore / iOS Secure Enclave or Keychain).
2. Generate random 16-byte `nonce` (`b64u`).
3. Sign pairing message:
   ```text
   pair_message = "pair\n" + token + "\n" + name + "\n" + nonce
   sig = ecdsa_sign(device_priv, UTF8(pair_message))
   ```
4. Encrypt the laptop user's login password end-to-end (Section 5) with AAD/binding:
   ```text
   pair_aad = "pair|" + token + "|" + nonce
   pw = b64u(encrypt_password(enc_pub, UTF8(login_password), pair_aad))
   ```
5. Zero the plaintext password buffer in memory immediately.
6. Send `POST /api/pair`:
   ```json
   {
     "token": "<token>",
     "name": "<device name, max 32 safe chars>",
     "pub": "<b64u 65-byte device pub>",
     "nonce": "<nonce>",
     "sig": "<b64u 64-byte sig>",
     "pw": "<b64u encrypted password blob>"
   }
   ```
7. On `200 OK`, verify:
   - `fingerprint(unb64u(body.srv_pub)) == k`
   - `X-Srv-Sig` verifies against `srv_pub` over `response_message(nonce, 200, raw_body_bytes)`
   - `body.enc_sig` verifies against `srv_pub` over `b"enc\n" + unb64u(body.enc_pub)`
8. Persist `{device_id: body.device, name: body.name, base_url, srv_pub, enc_pub}` in encrypted storage. Call `GET /api/native-info` once authenticated to also store `tls_cert_sha256` and `tls_spki_pin`.

---

## 4. Sessions & Request/Response Signatures

### Canonical Message Formats
```text
request_message(method, path, ts, nonce, body_bytes, session) =
    UTF8("req\n" + method + "\n" + path + "\n" + ts + "\n" + nonce + "\n" + hex_lower(SHA-256(body_bytes)) + "\n" + session)

response_message(nonce, status, body_bytes) =
    UTF8("resp\n" + nonce + "\n" + str(status) + "\n" + hex_lower(SHA-256(body_bytes)))
```
Note: `path` excludes any query string. For `GET` requests, `body_bytes` is empty (`b""`), whose SHA-256 is `e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855`.

### Request Headers
| Header | Value |
|---|---|
| `X-Device` | 16-char lowercase hex `device_id` |
| `X-Ts` | Unix epoch seconds (integer string) |
| `X-Nonce` | Fresh 16-byte `b64u` nonce |
| `X-Sig` | `b64u(ecdsa_sign(device_priv, request_message(...)))` |
| `Authorization` | `Bearer <session>` (omitted on `POST /api/session`, where `session` in canonical message is `""`) |

### Session Establishment (`POST /api/session`)
- Body: `{}` (2 bytes: `0x7b 0x7d`).
- `session` in `request_message` is `""`.
- Response (`200 OK`, signed with `X-Srv-Sig`):
  ```json
  {
    "session": "<opaque bearer token>",
    "ttl": 900,
    "name": "<device name>",
    "enc_pub": "<b64u 65-byte enc pub>",
    "enc_sig": "<b64u 64-byte sig>"
  }
  ```
- Client verifies `X-Srv-Sig`, checks `enc_pub == pinned_enc_pub`, and verifies `enc_sig`.
- When any authenticated API call returns `401` with `{"error": "session"}`, the client refreshes the session once via `POST /api/session` and retries. Any other `401` indicates the phone was unpaired/removed on the laptop.

---

## 5. End-to-End Password Encryption (ECDH P-256 + HKDF-SHA256 + AES-256-GCM)

Used for:
1. Pairing 2FA login password (`aad = "pair|" + token + "|" + nonce`)
2. Obuntu password/secret cards (`aad = card.id`)
3. OS root/polkit/`sudo -A` prompts (`kind = "system-auth"`, `aad = card.id` where `card.id = bind_id(nonce, action_id, polkit_cookie)`)

### Algorithm
1. Generate ephemeral P-256 keypair `(eph_priv, eph_pub_65)`.
2. Compute raw ECDH shared secret: `shared_32 = ECDH_P256(eph_priv, enc_pub_65)` (32-byte big-endian X coordinate).
3. Derive 32-byte AES-256 key via RFC 5869 HKDF-SHA256:
   - `ikm = shared_32`
   - `salt = b""` (empty; RFC 5869 treats absent/empty salt as 32 zero bytes)
   - `info = b"obuntu-phone/pw/v1|" + UTF8(aad)`
   - `length = 32`
4. Generate 12-byte random `iv`.
5. Encrypt with AES-256-GCM (128-bit tag):
   - `ct_and_tag = AES_256_GCM_Encrypt(key=aes_key, iv=iv, plaintext=UTF8(password), aad=UTF8(aad))`
6. Concatenate and encode:
   ```text
   wire_blob = eph_pub_65 (65 bytes) || iv (12 bytes) || ciphertext || gcm_tag (16 bytes)
   ct = b64u(wire_blob)
   ```
7. Zero `password`, `shared_32`, and `aes_key` in memory immediately.

For `system-auth` cards, the companion HTTP server **never decrypts** `ct`; it forwards `ct` over the `0600` per-user Unix socket (`perm.sock`) directly to the requester (`obuntu-polkit-agent` / `sudo -A` askpass), which alone holds `enc.pem`.

### 5a. Post-quantum hybrid (ML-KEM-768 + P-256), protocol v1 extension

A computer whose OpenSSL has ML-KEM-768 (3.5 or later) also publishes a FIPS 203 ML-KEM-768 public key (1184 bytes),
signed by its identity key like `enc_pub`:

- `GET /api/pairkey`, the `/api/pair` answer, the `/api/session` answer: `kem_pub` (b64u), `kem_sig` (b64u raw P1363
  signature over `b"kem\n" + kem_pub`), `pq = "mlkem768+p256"`; `/api/pairkey` and `/api/native-info` also carry `require_pq`.
- A phone pins `kem_pub` at pairing (or, for phones paired before, at the first sign-in that offers it: it is signed by the
  pinned identity key). Once pinned, a sign-in answer without it, or with another one, is refused: that would be a downgrade.

Encryption (when `kem_pub` is trusted and the phone can do ML-KEM: Android with Bouncy Castle, iOS 26+ with CryptoKit):
1. Ephemeral P-256 ECDH with `enc_pub` as in section 5 -> `ecdh_shared` (32 bytes).
2. ML-KEM-768 encapsulation to `kem_pub` -> `mlkem_ct` (1088 bytes), `mlkem_shared` (32 bytes).
3. `key = HKDF-SHA256(ikm = ecdh_shared || mlkem_shared, salt = SHA-256(eph_pub_65 || mlkem_ct),
   info = "obuntu-phone/pw/v2-mlkem768-p256|" + aad, 32)`.
4. AES-256-GCM as in section 5 (same `aad`, 12-byte random iv).
5. `wire_blob = 0x02 || eph_pub_65 || mlkem_ct || iv || ciphertext || tag` (a section-5 blob starts with 0x04).

The password stays secret as long as either P-256 or ML-KEM-768 holds. With `require_pq` (the person's "Quantum-safe
phones only" switch, `obuntu-phone quantum-safe on`, or organisation policy `phone_require_post_quantum = true`) a
section-5 blob is refused with HTTP 426 and an "update the app" message. Test vector: `post_quantum_password` in
test-vectors.json (made with OpenSSL 3.5, checked by core.py, Bouncy Castle and CryptoKit).

The TLS link itself negotiates the hybrid `X25519MLKEM768` group (OpenSSL 3.5 default on the computer) with any phone
whose TLS stack offers it (iOS 26 does; Android as its platform TLS adds it). The web page (WebCrypto) has no ML-KEM yet
and keeps the section-5 scheme.

---

## 6. Native Capabilities Endpoint (`GET /api/native-info`)

Authenticated with Bearer session + P-256 request signature. Signed response (`X-Srv-Sig`):

```json
{
  "protocol_version": 1,
  "device_id": "0123456789abcdef",
  "device_name": "Work Phone",
  "identity_fingerprint": "<22-char b64u fp>",
  "identity_pub": "<b64u 65-byte identity pub>",
  "enc_pub": "<b64u 65-byte enc pub>",
  "tls_cert_sha256": "<64-char hex SHA-256 of leaf DER cert>",
  "tls_spki_sha256": "<64-char hex SHA-256 of leaf SPKI DER>",
  "tls_spki_pin": "sha256/<standard-base64>",
  "supported_card_kinds": [
    "approval",
    "access",
    "password",
    "system-auth",
    "usb-auth",
    "os-permission"
  ],
  "sse_path": "/api/events",
  "cards_path": "/api/cards",
  "notifications_path": "/api/notifications",
  "answer_path": "/api/answer",
  "password_path": "/api/password",
  "polkit_device_enabled": true,
  "polkit_enabled": true,
  "polkit_allowed": true,
  "screen_locked": false,
  "allow_while_locked": true,
  "prompts_active": true,
  "prompts_reason": ""
}
```

### Card Kind Mapping
The desktop card bridge (`cards.py`) emits `plain` (approval) and `secret` (password) alongside `access`, `system-auth`, `usb-auth`, and `os-permission` for 100% backwards-compatibility with the PWA. Native apps handle both aliases seamlessly:
- `plain` / `approval` → Approve / Deny / Stop (`POST /api/answer`)
- `access` → Scope selection + once/always (`POST /api/answer`)
- `secret` / `password` → Biometric gate + E2E encrypted password (`POST /api/password`) or Deny/Stop (`POST /api/answer`)
- `system-auth` → Biometric gate + E2E encrypted admin/polkit/`sudo` password (`POST /api/password`) or Cancel (`POST /api/answer`, `decision="deny"`)
- `usb-auth` → Biometric gate + USB details/HID keyboard warning + Allow/Block (`POST /api/answer`)
- `os-permission` → Approve/Deny (`POST /api/answer`)

---

## 7. Real-Time Server-Sent Events Stream (`GET /api/events`)

### Authentication & Handshake
- Authenticated with the exact same headers as `GET /api/cards` (`Authorization: Bearer <session>`, `X-Device`, `X-Ts`, `X-Nonce`, `X-Sig`) with `method = "GET"`, `path = "/api/events"`, `body = b""`.
- Subject to the same private-IP check, rate limit, lockout, and companion/organisation policy gates.
- Max concurrent streams: 2 per device (oldest closed automatically on reconnect), 8 total.
- Response headers:
  ```http
  HTTP/1.0 200 OK
  Content-Type: text/event-stream; charset=utf-8
  Cache-Control: no-store, no-cache
  Connection: close
  X-Accel-Buffering: no
  X-Srv-Sig: <b64u(ecdsa_sign(identity_priv, response_message(nonce, 200, b"text/event-stream")))>
  ```
- Client MUST verify `X-Srv-Sig` over `response_message(req_nonce, 200, b"text/event-stream")` before trusting any pushed events!

### Event Frame Format
Every event follows RFC 8895 / WHATWG SSE framing:
```text
id: <monotonic-integer>
event: <event-type>
data: <compact-json-object>

```

### Event Types
| `event` | When Sent | `data` JSON |
|---|---|---|
| `hello` | Immediately upon stream open | `{"protocol_version":1,"device":"<id>","name":"<name>","polkit":bool,"locked":bool,"ts":float}` |
| `card` | Immediately if a card is waiting, and whenever a new/updated prompt arrives | `{"card": { ...same object as GET /api/cards... }}` |
| `cleared` | Immediately when an active card is answered, withdrawn, expired, or hidden by lock-screen/policy | `{"id":"<card_id>","reason":"cleared"\|"off"\|"revoked"}` |
| `notification` | On connect (if non-empty) and whenever redacted desktop notifications change | `{"items": [ ...same array as GET /api/notifications... ]}` |
| `ping` | Periodic keepalive (default every 25 seconds) | `{"ts": float}` |

### Policy & Revocation Behaviour
- If `allow_polkit` is off for this device, or org policy disables polkit prompts, or the screen locks while `allow_while_locked` is off, `PermissionBus` cards are never sent — and any already-pushed bus card immediately triggers `event: cleared`.
- If the companion is switched off, org policy disables it, the session expires, or the phone is unpaired, the server emits `cleared` (if a card was open) and closes the stream immediately.
- Native clients reconnect with exponential backoff (1s → 2s → 4s → 8s → 15s → 30s with jitter), refreshing the Bearer session automatically on `401 session`.

---

## 8. Security report, fixes and Ask AI

Offered when `/api/native-info` carries `security_path` and `ask_path`. All calls are signed like every other one.

- `GET /api/security`: the Security Center report in plain words, redacted: `headline`, `subline`, `state` (`ok`, `action`,
  `reboot`), `areas[].findings[]` (`state` is `ok`, `info`, `auto` or `action`; `fix` is null or `{changes[], commands[]}`),
  `can_fix`, and `fixing` (`{id, state: running|done|failed}`).
- `POST /api/security/fix` `{id}`: starts one fix from the report. Needs the phone's password-prompt switch, and the computer
  still asks for the administrator's approval on the normal card.
- `POST /api/ask` `{alert: id}` or `{check: id}`: a preview, nothing is sent: `{ask, title, text, ready, local, note}`. `text` is
  exactly what would be sent and `note` says where. Only alerts this phone can already see.
- `POST /api/ask` `{ask}`: sends that preview, once. Answers: `GET /api/ask` -> `{answers: [{id, title, state, text}]}`, with
  `state` `thinking`, `done` or `failed`; each phone sees only its own.
  `can_fix` says AI may be asked to fix it.
- `POST /api/ask/fix` `{op, id}`: let AI fix it. Needs the phone's password-prompt switch. `start` takes the answer's id, everything else the
  fix's: `show`, `approve` (`hash`), `answer` (`answer`: `gone` or `still`), `retry`, `undo`, `upstream`, `post` (`hash`). Answer: `{fix}` with `stage`,
  `cause`, `steps[]` (`title`, `why`, `command`, `note`, `root`, `undo`), `hash`, `advice`, `error`, `can_retry`, `can_undo`, `can_upstream` and `upstream`
  (`state`, `repo`, `title`, `body`, `patch`, `files[]`, `hash`, `url`). `hash` covers exactly what is shown: another one is refused (409).
- SSE `insight` `{answers}`: a fix or an answer moved on.

## 9. The computer's screen

Offered when `/api/native-info` carries `view_path`; `view` says what this phone may do now: `off`, `watch` or `control`. It is
off until it is turned on for a phone on the computer (`obuntu-phone view`), and an organisation policy can forbid it.

**Ask** (`POST /api/view/ask`, signed, `{}`), offered when `view_ask_path` is set: shows a card on the computer. Only the person there can allow
it. `view_ask` in `/api/native-info` is then `waiting`, `refused` (ask again after a minute) or empty, and `view` changes when it was allowed.

**Start** (`POST /api/view/start`, signed): `{ec, kem, quality}`. `ec` is a new P-256 public key (65 bytes), `kem` a new ML-KEM-768
public key (1184 bytes), both base64url and used for this session only. `quality` is `auto`, `sharp`, `balanced` or `saver`.
Answer: `{ec, ct, session, control}`. Refusals: 403 `off`, 409 `locked` or `busy`, 503 `pq`, `screen` or `missing`, each with a
`message` to show. There is no weaker fallback without ML-KEM.

```
salt = SHA-256(phone_ec || phone_kem || computer_ec || ct)
key  = HKDF-SHA256(ecdh || mlkem_shared, salt, info = "obuntu-phone/view/v1|" + session, 64 bytes)
video key = key[0:32], input key = key[32:64]
```

**Records**, both ways: `u32 length (big endian) || AES-256-GCM(type byte || payload)`, nonce = record number as 12 bytes, big endian,
from 0, separately for each direction; associated data = `session`. A missing, repeated, changed or reordered record ends the session.

**Video** (`GET /api/view/stream`, header `X-View: <session>`, signed with an empty body, within 15 seconds of the start; `X-Srv-Sig`
covers the body `obuntu-view`). Types: `0` `{w, h, quality, control}` (start a new decoder), `1` a whole H.264 picture with its
parameter sets, `2` a change to it, `3` `{reason}` the end, `4` nothing (at least every 4 seconds).
Reasons: `locked`, `stopped`, `off`, `privacy`, `screen`, `replaced`, `tampered`, `closed`.

**Input** (`POST /api/view/input`, same headers, `Transfer-Encoding: chunked`, open for the whole session; only with `control`). Type `0` is a
JSON event, any other type a sign of life, which is due at least every 10 seconds. Places are 0 to 1 across the picture.
`{t: move|down|up, x, y}`, `{t: click, x, y, b: left|right|middle, n: 1|2}`, `{t: scroll, y, x2}` (steps, down and right are positive),
`{t: text, s}`, `{t: key, k, m: [ctrl, alt, shift]}`, `{t: action, a: apps|overview|close|next|previous}`.

Private windows (chat, mail, password managers) and Obuntu's own password cards are black before the picture is made. Nothing is typed
while the computer is locked, and locking it ends the session. Test vectors: `screen_view` in `test-vectors.json`.
