"""Phone companion server: a small per-user HTTPS server for a paired phone. Off unless the person turned it on
(Super+Space, Connect, Phone companion) and organisation policy allows it.

What it serves: the phone web app (static files), pairing, a signed session, the redacted notification list, the
card that is waiting, an answer to that card, a password for a password card. Nothing else: no shell, no files,
no commands. Every API request is signed by the paired phone's key and every answer is signed by this
computer's identity key (so a phone can tell a real answer even over a self-signed certificate).

Listens only on the private addresses of the interfaces the person chose (Tailscale by default), never on
0.0.0.0, and refuses clients that are not on a private / VPN address.

TLS: a Tailscale (Let's Encrypt) certificate for the machine's .ts.net name when the tailnet has HTTPS on (no warning
anywhere), else a certificate from this machine's own CA. The CA is installed once on the phone from a tiny read-only
plain-HTTP page on port + 1 (the same private addresses; only the setup page and the public CA certificate: no secret,
no pairing token, no API). Pairing needs the QR's one-time token AND the laptop user's login password (checked by PAM,
sent end to end encrypted). A second, local-only unix socket (the permission bus) carries polkit / sudo / USB prompts
between the requesters and the paired phones.
"""
from __future__ import annotations

import base64
import hashlib
import html
import http.server
import json
import os
import pathlib
import re
import select
import socket
import socketserver
import ssl
import subprocess
import sys
import threading
import time
from typing import Any, Callable, Iterator

from . import cards, core, webauthn
from . import insight as insight_mod
from . import view as view_mod

STATIC = {
    "/": ("index.html", "text/html; charset=utf-8"),
    "/pair": ("index.html", "text/html; charset=utf-8"),
    "/app.js": ("app.js", "text/javascript; charset=utf-8"),
    "/crypto.js": ("crypto.js", "text/javascript; charset=utf-8"),
    "/client.js": ("client.js", "text/javascript; charset=utf-8"),
    "/sw.js": ("sw.js", "text/javascript; charset=utf-8"),
    "/style.css": ("style.css", "text/css; charset=utf-8"),
    "/manifest.webmanifest": ("manifest.webmanifest", "application/manifest+json"),
    "/icon.svg": ("icon.svg", "image/svg+xml"),
    "/icon-180.png": ("icon-180.png", "image/png"),
    "/icon-192.png": ("icon-192.png", "image/png"),
    "/icon-512.png": ("icon-512.png", "image/png"),
}
CA_ROUTES = ("/ca.crt", "/ca.mobileconfig")
CSP = ("default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; "
       "manifest-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'")
BASE_HEADERS = {"Content-Security-Policy": CSP, "X-Content-Type-Options": "nosniff", "Referrer-Policy": "no-referrer",
                "Cross-Origin-Resource-Policy": "same-origin", "X-Frame-Options": "DENY", "Cache-Control": "no-store"}
MAX_CONNECTIONS = 16
NATIVE_CARD_KINDS = ("approval", "access", "password", "system-auth", "usb-auth", "os-permission")
SSE_MAX_TOTAL = 8
SSE_MAX_PER_DEVICE = 2
PQ_NEEDED = ("This computer only accepts quantum-safe passwords. Update the Obuntu app on this phone "
             "(the web page cannot do post-quantum encryption yet).")
SSE_PING_INTERVAL = 25.0
# Password and permission cards wake the stream at once (EventHub.wake). These two only cover what cannot: an AI approval
# card (a file) and the alert list. They run all day while a phone is connected, so they must stay rare and cheap.
SSE_POLL_INTERVAL = 1.5
SSE_NOTIFY_INTERVAL = 15.0


def format_sse(event: str, data: dict[str, Any], event_id: int | None = None) -> bytes:
    """Encode a single Server-Sent Events frame."""
    payload = json.dumps(data, separators=(",", ":"))
    lines = [f"id: {event_id}"] if event_id is not None else []
    lines.append(f"event: {event}")
    lines.append(f"data: {payload}")
    return ("\n".join(lines) + "\n\n").encode("utf-8")


class _SSESubscriber:
    def __init__(self, device_id: str) -> None:
        self.device_id = device_id
        self.closed = threading.Event()

    def close(self) -> None:
        self.closed.set()


class EventHub:
    """In-process wakeup hub for authenticated GET /api/events SSE streams."""

    def __init__(self, max_total: int = SSE_MAX_TOTAL, max_per_device: int = SSE_MAX_PER_DEVICE) -> None:
        self._cond = threading.Condition()
        self._seq = 0
        self._subs: list[_SSESubscriber] = []
        self.max_total = max_total
        self.max_per_device = max_per_device

    @property
    def seq(self) -> int:
        with self._cond:
            return self._seq

    def active_count(self) -> int:
        with self._cond:
            return len(self._subs)

    def subscribe(self, device_id: str) -> _SSESubscriber | None:
        with self._cond:
            same = [s for s in self._subs if s.device_id == device_id]
            while len(same) >= self.max_per_device:
                oldest = same.pop(0)
                oldest.close()
                if oldest in self._subs:
                    self._subs.remove(oldest)
            if len(self._subs) >= self.max_total:
                return None
            sub = _SSESubscriber(device_id)
            self._subs.append(sub)
            self._cond.notify_all()
            return sub

    def unsubscribe(self, sub: _SSESubscriber) -> None:
        with self._cond:
            sub.close()
            if sub in self._subs:
                self._subs.remove(sub)
            self._cond.notify_all()

    def wake(self) -> None:
        with self._cond:
            self._seq += 1
            self._cond.notify_all()

    def wait(self, sub: _SSESubscriber, seen_seq: int, timeout: float) -> int:
        with self._cond:
            if not sub.closed.is_set() and self._seq == seen_seq:
                self._cond.wait(timeout=max(0.0, timeout))
            return self._seq

    def close_device(self, device_id: str) -> None:
        with self._cond:
            for s in list(self._subs):
                if s.device_id == device_id:
                    s.close()
            self._cond.notify_all()

    def close_all(self) -> None:
        with self._cond:
            for s in list(self._subs):
                s.close()
            self._cond.notify_all()


def web_root() -> pathlib.Path:
    env = os.environ.get("OBUNTU_PHONE_WEB")
    if env:
        return pathlib.Path(env)
    for p in (pathlib.Path("/usr/share/obuntu/phone"), pathlib.Path(__file__).resolve().parents[3] / "share" / "obuntu" / "phone"):
        if p.is_dir():
            return p
    return pathlib.Path("/usr/share/obuntu/phone")


def _json(status: int, obj: Any) -> tuple[int, dict[str, str], bytes]:
    return status, {"Content-Type": "application/json"}, json.dumps(obj, separators=(",", ":")).encode()


class App:
    """Everything the server decides, as a function of (method, path, headers, body, client address): testable without sockets."""

    def __init__(self, *, devices: core.Devices | None = None, identity=None, enc_key=None, desk: cards.Desk | None = None,
                 config: Callable[[], dict] | None = None, policy: Callable[[], tuple[bool, str]] | None = None,
                 clock: Callable[[], float] = time.time, mono: Callable[[], float] = time.monotonic,
                 allow_loopback: bool = False, run: pathlib.Path | None = None, web: pathlib.Path | None = None,
                 bus: cards.PermissionBus | None = None, pam: Callable[[str, bytearray], bool] | None = None,
                 ca_dir: pathlib.Path | None = None, login: str | None = None,
                 bus_gate: Callable[[], tuple[bool, str]] | None = None,
                 cert_path: pathlib.Path | None = None,
                 locked: Callable[[], bool] | None = None,
                 prefs: Callable[[], dict[str, Any]] | None = None,
                 polkit_policy: Callable[[], tuple[bool, str]] | None = None,
                 sse_ping_interval: float = SSE_PING_INTERVAL,
                 sse_poll_interval: float = SSE_POLL_INTERVAL,
                 sse_notify_interval: float = SSE_NOTIFY_INTERVAL,
                 insight: "insight_mod.Insight | None" = None, view: "view_mod.Viewer | None" = None) -> None:
        cd = core.config_dir()
        self.devices = devices or core.Devices()
        self.identity = identity or core.load_or_create_key(cd / "identity.pem")
        # P-256 (since phase 1) + ML-KEM-768 (post-quantum hybrid, when this OpenSSL has it)
        self.enc_keys = enc_key if isinstance(enc_key, core.EncKeys) else (core.EncKeys(enc_key, None) if enc_key else core.load_enc_keys(cd))
        self.enc_key = self.enc_keys.ec
        self.desk = desk or cards.Desk()
        self.config = config or (lambda: core.load_config())
        self.policy_fn = policy or (lambda: core.policy_allows())
        self.now = clock
        self._mono = mono
        self.allow_loopback = allow_loopback
        self.run_dir = run or core.run_dir()
        self.web = web or web_root()
        self.replay = core.ReplayGuard(clock)
        self.sessions = core.Sessions(clock)
        self.per_ip = core.Buckets(10, 30, mono)
        self.answers = core.Buckets(1 / 6, 10, mono)         # 10 answers, then one every 6 s, per phone
        self.asks = core.Buckets(1 / 6, 8, mono)            # fixes and AI questions: 8, then one every 6 s, per phone
        self.lockout = core.Lockout(clock=mono)
        self.pair_global = core.Buckets(10 / 60, 10, mono)   # 10 pairing attempts a minute across every address
        self.pw_lockout = core.Lockout(limit=5, window=300.0, hold=300.0, clock=mono)   # laptop-password guesses: 5 per 5 minutes, all addresses
        self.pam = pam or core.pam_verify
        self.login = login or core.login_user()
        self.ca_dir = ca_dir or cd
        self.cert_path = cert_path
        self.locked_fn = locked or core.screen_locked
        self.prefs_fn = prefs or core.load_prefs
        self.polkit_policy_fn = polkit_policy or core.policy_allows_polkit
        self.sse_ping_interval = sse_ping_interval
        self.sse_poll_interval = sse_poll_interval
        self.sse_notify_interval = sse_notify_interval
        self.events = EventHub()
        self.webauthn_challenges = webauthn.ChallengeStore(mono)
        self.bus = bus or cards.PermissionBus(gate=bus_gate or self._bus_gate, clock=clock, mono=mono, notifier=getattr(self.desk, "_notify", None),
                                              audit=getattr(self.desk, "_audit", None), min_pair_age=self._min_pair_age_hours)
        self._wrap_bus_events(self.bus)
        self.insight = insight or insight_mod.Insight(notes=self.desk.notifications, wake=self.events.wake)
        self.view = view or view_mod.Viewer(allowed=self._view_mode, locked=self.locked_fn, notify=getattr(self.desk, "_notify", lambda t, b: None))
        self.view_ask = view_mod.Asker(self.devices.set_view)
        self._gate: tuple[float, bool, str] = (0.0, False, "")
        self.id_pub = core.pub_raw(self.identity)
        self.enc_pub = core.pub_raw(self.enc_key)
        self.enc_sig = core.sign(self.identity, core.enc_message(self.enc_pub))
        self.kem_pub = self.enc_keys.kem_pub
        self.kem_sig = core.sign(self.identity, core.kem_message(self.kem_pub)) if self.kem_pub else b""

    def _enc_fields(self) -> dict:
        """The keys a phone encrypts passwords to, each signed by the identity key. kem_* only when ML-KEM is here."""
        out = {"enc_pub": core.b64u(self.enc_pub), "enc_sig": core.b64u(self.enc_sig)}
        if self.kem_pub:
            out.update({"kem_pub": core.b64u(self.kem_pub), "kem_sig": core.b64u(self.kem_sig), "pq": "mlkem768+p256"})
        return out

    def _require_pq(self) -> bool:
        """Organisation / owner setting (phone config "require_pq"): refuse passwords that are not post-quantum
        encrypted. Only honoured when this computer can offer ML-KEM itself."""
        try:
            return bool(self.kem_pub) and core.require_pq(self.prefs_fn())
        except Exception:
            return False

    def _min_pair_age_hours(self) -> int:
        try:
            return core.effective_min_pair_age_hours(self.prefs_fn())
        except Exception:
            return 0

    def _require_webauthn_uv(self) -> bool:
        try:
            return core.require_webauthn_uv(self.prefs_fn())
        except Exception:
            return False

    def _dev_polkit_eligible(self, dev: dict[str, Any]) -> tuple[bool, int]:
        return core.device_polkit_eligible(dev, min_age_hours=self._min_pair_age_hours(), now=self.now())

    def _card_for_device(self, dev: dict[str, Any]) -> dict[str, Any] | None:
        card = self.bus.public(dev)
        if card is not None:
            if card.get("kind") == "system-auth":
                card["webauthn_required"] = self._require_webauthn_uv()
                card["webauthn_registered"] = bool(isinstance(dev.get("webauthn"), dict) and dev["webauthn"].get("cred_id"))
            return card
        return self.desk.public(self.desk.pending())

    def _wrap_bus_events(self, bus: cards.PermissionBus) -> None:
        for meth_name in ("post", "withdraw", "verdict", "answer", "password"):
            orig = getattr(bus, meth_name, None)
            if orig is None or getattr(orig, "_obuntu_sse_wrapped", False):
                continue

            def _make(fn):
                def _wrapped(*args, **kwargs):
                    try:
                        return fn(*args, **kwargs)
                    finally:
                        self.events.wake()
                _wrapped._obuntu_sse_wrapped = True  # type: ignore[attr-defined]
                return _wrapped

            setattr(bus, meth_name, _make(orig))

    def close_streams(self) -> None:
        self.events.close_all()

    def _tls_fingerprints(self) -> tuple[str, str, str]:
        """Return (cert_sha256_hex, spki_sha256_hex, spki_sha256_pin) for the active TLS leaf cert or identity key."""
        cert_sha256 = ""
        spki_der = b""
        candidates = [self.cert_path] if self.cert_path else [self.ca_dir / "ts-cert.pem", self.ca_dir / "server-cert.pem"]
        for p in candidates:
            if p and p.is_file():
                try:
                    cert = core.x509.load_pem_x509_certificate(p.read_bytes())
                    der = cert.public_bytes(core.serialization.Encoding.DER)
                    cert_sha256 = hashlib.sha256(der).hexdigest()
                    spki_der = cert.public_key().public_bytes(
                        core.serialization.Encoding.DER,
                        core.serialization.PublicFormat.SubjectPublicKeyInfo,
                    )
                    break
                except Exception:
                    continue
        if not spki_der:
            spki_der = self.identity.public_key().public_bytes(
                core.serialization.Encoding.DER,
                core.serialization.PublicFormat.SubjectPublicKeyInfo,
            )
        spki_digest = hashlib.sha256(spki_der).digest()
        return cert_sha256, spki_digest.hex(), "sha256/" + base64.b64encode(spki_digest).decode()

    def _native_info(self, dev: dict[str, Any]) -> dict[str, Any]:
        cert_sha256, spki_sha256, spki_pin = self._tls_fingerprints()
        prompts_ok, prompts_why = self.bus.gate()
        pol_ok, _ = self.polkit_policy_fn()
        locked = bool(self.locked_fn())
        allow_locked = bool(self.prefs_fn().get("allow_while_locked", True))
        dev_polkit = bool(dev.get("allow_polkit"))
        min_pair_h = self._min_pair_age_hours()
        dev_eligible, wait_s = self._dev_polkit_eligible(dev)
        webauthn_req = self._require_webauthn_uv()
        webauthn_reg = bool(isinstance(dev.get("webauthn"), dict) and dev["webauthn"].get("cred_id"))
        if dev_eligible and prompts_ok:
            reason = ""
        elif not dev_polkit:
            reason = "Root & permission prompts are off for this phone."
        elif wait_s > 0:
            reason = f"This phone must be paired for {min_pair_h} hours before approving root prompts ({core.format_wait(wait_s)} remaining)."
        else:
            reason = prompts_why
        return {
            "protocol_version": 1,
            "device_id": dev["id"],
            "device_name": dev["name"],
            "computer": socket.gethostname(),
            "identity_fingerprint": core.fingerprint(self.id_pub),
            "identity_pub": core.b64u(self.id_pub),
            "enc_pub": core.b64u(self.enc_pub),
            **({"kem_pub": core.b64u(self.kem_pub), "kem_sig": core.b64u(self.kem_sig)} if self.kem_pub else {}),
            "pq": "mlkem768+p256" if self.kem_pub else "none",
            "require_pq": self._require_pq(),
            "tls_cert_sha256": cert_sha256,
            "tls_spki_sha256": spki_sha256,
            "tls_spki_pin": spki_pin,
            "supported_card_kinds": list(NATIVE_CARD_KINDS),
            "sse_path": "/api/events",
            "cards_path": "/api/cards",
            "notifications_path": "/api/notifications",
            "answer_path": "/api/answer",
            "password_path": "/api/password",
            "security_path": "/api/security",
            "ask_path": "/api/ask",
            "ai_fix_path": "/api/ask/fix",
            "view_path": "/api/view/start",
            "view": self._view_mode(dev["id"]),
            "view_ask_path": "/api/view/ask" if core.policy_allows_view()[0] else "",
            "view_ask": self.view_ask.state(dev["id"]),
            "polkit_device_enabled": dev_polkit,
            "polkit_eligible": dev_eligible,
            "polkit_wait_seconds": wait_s,
            "polkit_min_pair_hours": min_pair_h,
            "webauthn_uv_required": webauthn_req,
            "webauthn_registered": webauthn_reg,
            "polkit_enabled": bool(dev_eligible and prompts_ok),
            "polkit_allowed": bool(pol_ok),
            "screen_locked": locked,
            "allow_while_locked": allow_locked,
            "prompts_active": bool(dev_eligible and prompts_ok),
            "prompts_reason": reason,
        }

    # ---- gates
    def gate(self) -> tuple[bool, str]:
        t = self.now()
        if t - self._gate[0] > 3:
            ok, why = self.policy_fn()
            if ok and not self.config().get("enabled"):
                ok, why = False, "The phone companion is off."
            self._gate = (t, ok, why)
        return self._gate[1], self._gate[2]

    def _view_mode(self, device: str) -> str:
        """off | watch | control for this phone right now (organisation policy, companion on, still paired)."""
        dev = self.devices.get(device)
        ok = bool(dev) and self.gate()[0] and core.policy_allows_view()[0]
        mode = str((dev or {}).get("view", "off"))
        return mode if ok and mode in view_mod.MODES else "off"

    def _bus_gate(self) -> tuple[bool, str]:
        return core.phone_prompts_gate(
            self.devices.list(), bool(self.config().get("enabled")),
            policy=self.policy_fn, polkit_policy=self.polkit_policy_fn,
            locked=self.locked_fn, prefs=self.prefs_fn(),
            now=self.now(), min_age_hours=self._min_pair_age_hours(),
        )

    def _signed(self, status: int, obj: Any, nonce: str) -> tuple[int, dict[str, str], bytes]:
        st, h, b = _json(status, obj)
        if nonce:
            h["X-Srv-Sig"] = core.b64u(core.sign(self.identity, core.response_message(nonce, status, b)))
        return st, h, b

    # ---- entry
    def handle(self, method: str, path: str, headers: dict[str, str], body: bytes, ip: str) -> tuple[int, dict[str, str], bytes]:
        path = path.split("?", 1)[0]
        if not core.client_allowed(ip, self.allow_loopback):
            return _json(403, {"error": "not allowed"})
        if self.lockout.blocked(ip) or not self.per_ip.allow(ip):
            return _json(429, {"error": "slow down"})
        ok, why = self.gate()
        if not ok:
            return _json(403, {"error": "off"})
        if len(body) > core.MAX_BODY:
            return _json(413, {"error": "too large"})
        if method == "GET" and path in STATIC:
            return self._static(path)
        if method == "GET" and path in CA_ROUTES:
            return ca_response(self.ca_dir, path)
        if method == "GET" and path == "/api/pairkey":
            return self._pairkey()
        try:
            if method == "POST" and path == "/api/pair":
                return self._pair(ip, body)
            if method == "POST" and path == "/api/session":
                return self._session(ip, headers, body)
            if path.startswith("/api/"):
                return self._api(ip, method, path, headers, body)
        except Exception as e:                                   # never echo what failed
            print(f"companion: internal error ({type(e).__name__})", file=sys.stderr, flush=True)
            return _json(500, {"error": "failed"})
        return _json(404, {"error": "not found"})

    def _static(self, path: str):
        name, ctype = STATIC[path]
        try:
            data = (self.web / name).read_bytes()
        except OSError:
            return _json(404, {"error": "missing"})
        h = {"Content-Type": ctype}
        if name == "sw.js":
            h["Service-Worker-Allowed"] = "/"
        return 200, h, data

    # ---- pairing: the QR's one-time token AND the laptop user's login password
    def _pairkey(self):
        """Public, signed key material the phone needs BEFORE it can encrypt the laptop password: this computer's
        identity key (the phone checks it against the QR's fingerprint), its encryption key and the identity key's
        signature over it, and the account name to show."""
        return _json(200, {"srv_pub": core.b64u(self.id_pub), **self._enc_fields(), "require_pq": self._require_pq(),
                           "user": self.login})

    def _pair(self, ip: str, body: bytes):
        def refuse():
            self.lockout.fail(ip)
            return _json(401, {"error": "not allowed"})
        if not self.pair_global.allow("all"):
            return _json(429, {"error": "slow down"})
        try:
            d = json.loads(body)
            token, nonce = str(d["token"]), str(d["nonce"])
            name = core.clean_name(d.get("name"))
            pub = core.unb64u(d["pub"])
            sig = core.unb64u(d["sig"])
            blob = core.unb64u(d["pw"])
            core.pub_from_raw(pub)
        except Exception:
            return refuse()
        if not core._NONCE_RE.match(nonce) or not core.verify_sig(pub, core.pair_message(token, str(d.get("name", "")), nonce), sig):
            return refuse()
        if not core.check_pairing(token, self.run_dir, self.now()):          # factor 1: the live QR token (not spent yet)
            return refuse()
        if self.pw_lockout.blocked("pw"):
            core.cancel_pairing(self.run_dir)
            return _json(429, {"error": "Too many wrong passwords. Wait five minutes, then make a new code."})
        if self._require_pq() and not core.blob_is_pq(blob):      # an old app: say why (the QR stays valid for an updated one)
            return _json(426, {"error": PQ_NEEDED})
        pw = core.decrypt_password(self.enc_keys, blob, core.pair_bind(token, nonce), require_pq=self._require_pq())
        if pw is None:
            return refuse()
        try:                                                                  # factor 2: the laptop user's own password, by PAM
            good = bool(self.pam(self.login, pw))
        except Exception:
            good = False
        finally:
            for i in range(len(pw)):
                pw[i] = 0
        if not good:
            self.pw_lockout.fail("pw")
            self.lockout.fail(ip)
            if self.pw_lockout.blocked("pw"):
                core.cancel_pairing(self.run_dir)                             # the QR is burnt too
            return _json(403, {"error": "password"})
        if not core.consume_pairing(token, self.run_dir, self.now()):
            return refuse()
        dev = self.devices.add(name, pub, self.now())
        if dev is None:
            return self._signed(409, {"error": "Too many phones are paired. Remove one first."}, nonce)
        self.desk.paired(dev["name"])
        return self._signed(200, {"device": dev["id"], "name": dev["name"], "srv_pub": core.b64u(self.id_pub),
                                  **self._enc_fields()}, nonce)

    # ---- sessions and signed requests
    def _verify(self, ip: str, method: str, path: str, headers: dict[str, str], body: bytes, session: str):
        """The paired device whose key signed this request, or None (and a strike against the address)."""
        did, ts, nonce, sig = (headers.get(k, "") for k in ("x-device", "x-ts", "x-nonce", "x-sig"))
        dev = self.devices.get(did) if core._ID_RE.match(did) else None
        ok = False
        if dev:
            try:
                ok = core.verify_sig(core.unb64u(dev["pub"]), core.request_message(method, path, ts, nonce, body, session), core.unb64u(sig))
            except Exception:
                ok = False
        if not ok or not self.replay.check(did, ts, nonce):
            self.lockout.fail(ip)
            return None, nonce
        return dev, nonce

    def _session(self, ip: str, headers: dict[str, str], body: bytes):
        dev, nonce = self._verify(ip, "POST", "/api/session", headers, body, "")
        if not dev:
            return _json(401, {"error": "not allowed"})
        self.devices.touch(dev["id"], self.now())
        tok = self.sessions.new(dev["id"])
        return self._signed(200, {"session": tok, "ttl": int(core.SESSION_TTL_S), "name": dev["name"],
                                  **self._enc_fields()}, nonce)

    def _api(self, ip: str, method: str, path: str, headers: dict[str, str], body: bytes):
        auth = headers.get("authorization", "")
        tok = auth[7:] if auth.startswith("Bearer ") else ""
        did = self.sessions.device(tok) if tok else None
        if not did:
            return _json(401, {"error": "session"})          # expired: the app signs in again (not a strike)
        dev, nonce = self._verify(ip, method, path, headers, body, tok)
        if not dev or dev["id"] != did:                       # a removed phone stops working at once
            if not dev:
                self.sessions.drop_device(did)
            return _json(401, {"error": "not allowed"})
        S = lambda st, o: self._signed(st, o, nonce)          # noqa: E731
        try:
            req = json.loads(body) if method == "POST" and body else {}
            if not isinstance(req, dict):
                raise ValueError
        except ValueError:
            return S(400, {"error": "bad request"})
        if method == "GET" and path == "/api/cards":
            return S(200, {"card": self._card_for_device(dev)})
        if method == "GET" and path == "/api/native-info":
            return S(200, self._native_info(dev))
        if method == "GET" and path == "/api/events":
            # Non-streaming fallback for direct App.handle() callers: return initial snapshot frame(s).
            sig = core.b64u(core.sign(self.identity, core.response_message(nonce, 200, b"text/event-stream")))
            hdrs = {
                "Content-Type": "text/event-stream; charset=utf-8",
                "Cache-Control": "no-store, no-cache",
                "Connection": "close",
                "X-Accel-Buffering": "no",
                "X-Srv-Sig": sig,
            }
            chunks = [format_sse("hello", {
                "protocol_version": 1, "device": dev["id"], "name": dev["name"],
                "polkit": self._dev_polkit_eligible(dev)[0], "locked": bool(self.locked_fn()),
                "ts": round(self.now(), 3),
            }, 1)]
            card = self._card_for_device(dev)
            if card is not None:
                chunks.append(format_sse("card", {"card": card}, 2))
            return 200, hdrs, b"".join(chunks)
        if method == "GET" and path == "/api/notifications":
            return S(200, {"items": self.desk.notifications()})
        if method == "GET" and path == "/api/security":
            return S(200, {**self.insight.security(), "can_fix": self._dev_polkit_eligible(dev)[0]})
        if method == "GET" and path == "/api/ask":
            return S(200, {"answers": self.insight.answers(dev["id"])})
        if method == "POST" and path == "/api/ask/fix":
            if req.get("op") != "show" and not self.asks.allow(dev["id"]):
                return S(429, {"error": "slow down"})
            if not dev.get("allow_polkit"):       # the same switch that lets this phone answer administrator cards
                return S(403, {"error": "Turn on password prompts for this phone on the computer first."})
            return S(*self.insight.ai_fix(req, dev["id"]))
        if method == "POST" and path in ("/api/webauthn/register/begin", "/api/webauthn/register/finish", "/api/webauthn/challenge"):
            if not self.asks.allow(dev["id"]):
                return S(429, {"error": "slow down"})
            try:
                rp_id, origin = webauthn.extract_rp_and_origin(headers)
            except webauthn.WebAuthnError as exc:
                return S(400, {"error": str(exc)})
            if path == "/api/webauthn/register/begin":
                chal = self.webauthn_challenges.issue(dev["id"], "register", rp_id=rp_id, origin=origin)
                return S(200, {
                    "challenge": core.b64u(chal),
                    "rp_id": rp_id,
                    "rp_name": "Obuntu",
                    "user_id": core.b64u(dev["id"].encode("utf-8")),
                    "user_name": dev["name"],
                })
            if path == "/api/webauthn/register/finish":
                pending = self.webauthn_challenges.consume(dev["id"], "register")
                if not pending:
                    return S(403, {"error": "Biometric registration expired. Start again."})
                try:
                    rec = webauthn.verify_registration(
                        cred_id_b64=str(req.get("cred_id", "")),
                        client_data_b64=str(req.get("client_data", "")),
                        auth_data_b64=str(req.get("auth_data", "")),
                        spki_b64=str(req.get("spki", "")),
                        expected_challenge=pending["challenge"],
                        expected_rp_id=pending["rp_id"],
                        expected_origin=pending["origin"],
                    )
                except webauthn.WebAuthnError as exc:
                    return S(400, {"error": str(exc)})
                self.devices.set_webauthn(dev["id"], rec, now=self.now())
                return S(200, {"ok": True, "cred_id": rec["cred_id"], "rp_id": rec["rp_id"]})
            # /api/webauthn/challenge
            cred = dev.get("webauthn")
            if not isinstance(cred, dict) or not cred.get("cred_id"):
                return S(409, {"error": "No biometric credential registered on this phone."})
            cid = str(req.get("id", ""))
            live_card = self.bus.public(dev)
            if not cid or not live_card or live_card.get("id") != cid or live_card.get("kind") != "system-auth":
                return S(409, {"error": "That prompt is no longer waiting."})
            chal = self.webauthn_challenges.issue(dev["id"], "assert", card_id=cid, rp_id=rp_id, origin=origin)
            return S(200, {"challenge": core.b64u(chal), "rp_id": rp_id, "cred_id": cred["cred_id"]})
        if method == "POST" and path in ("/api/security/fix", "/api/ask"):
            if not self.asks.allow(dev["id"]):
                return S(429, {"error": "slow down"})
            if path == "/api/ask":
                return S(*(self.insight.ask_send(str(req["ask"]), dev["id"]) if "ask" in req else self.insight.ask_preview(req, dev["id"])))
            dev_ok, wait_s = self._dev_polkit_eligible(dev)
            if not dev_ok:       # the same switch + cooling-off rule that lets this phone see administrator cards
                if wait_s > 0:
                    return S(403, {"error": f"This phone must be paired for {self._min_pair_age_hours()} hours first ({core.format_wait(wait_s)} remaining)."})
                return S(403, {"error": "Turn on password prompts for this phone on the computer first."})
            return S(*self.insight.fix(str(req.get("id", ""))))
        if method == "POST" and path == "/api/view/ask":        # a person at this computer answers it, never the phone
            if not self.asks.allow(dev["id"]):
                return S(429, {"error": "slow down"})
            ok, why = core.policy_allows_view()
            if not ok:
                return S(403, {"error": "policy", "message": why or "Your organisation does not allow this."})
            if self.locked_fn():
                return S(409, {"error": "locked", "message": "The computer is locked. Unlock it, then ask again."})
            return S(*self.view_ask.ask(dev))
        if method == "POST" and path == "/api/view/start":
            if not self.asks.allow(dev["id"]):
                return S(429, {"error": "slow down"})
            return S(*self.view.start(req, dev))
        if method == "POST" and path == "/api/unpair":
            self.devices.remove(dev["id"])
            self.sessions.drop_device(dev["id"])
            self.events.close_device(dev["id"])
            return S(200, {"ok": True})
        if method == "POST" and path in ("/api/answer", "/api/password"):
            if not self.answers.allow(dev["id"]):
                return S(429, {"error": "slow down"})
            cid = str(req.get("id", ""))
            on_bus = self.bus.owns(cid)
            if path == "/api/answer":
                st, out = self.bus.answer(cid, req, dev) if on_bus else self.desk.answer(cid, req, dev)
                if not on_bus:
                    self.events.wake()
                return S(st, out)
            if on_bus:       # the phone's ciphertext goes to the requester that holds the key; this server never opens it
                need_uv = self._require_webauthn_uv()
                uv_payload = req.get("webauthn")
                if need_uv or uv_payload is not None:
                    cred = dev.get("webauthn")
                    if not isinstance(cred, dict) or not cred.get("cred_id"):
                        return S(428, {"error": "Biometric verification is required on this phone. Set it up in This phone first."})
                    if not isinstance(uv_payload, dict):
                        return S(428, {"error": "Biometric verification is required before sending this password."})
                    pending = self.webauthn_challenges.consume(dev["id"], "assert", card_id=cid)
                    if not pending:
                        return S(403, {"error": "Biometric check expired. Try again."})
                    try:
                        new_count = webauthn.verify_assertion(
                            cred=cred,
                            cred_id_b64=str(uv_payload.get("cred_id", "")),
                            client_data_b64=str(uv_payload.get("client_data", "")),
                            auth_data_b64=str(uv_payload.get("auth_data", "")),
                            sig_b64=str(uv_payload.get("sig", "")),
                            expected_challenge=pending["challenge"],
                            expected_rp_id=pending["rp_id"],
                            expected_origin=pending["origin"],
                        )
                    except webauthn.WebAuthnError as exc:
                        return S(403, {"error": str(exc)})
                    self.devices.update_webauthn_count(dev["id"], new_count)
                return S(*self.bus.password(cid, str(req.get("seen", "")), str(req.get("ct", "")), dev))
            try:
                blob = core.unb64u(req.get("ct", ""))
            except Exception:
                return S(400, {"error": "bad request"})
            if self._require_pq() and not core.blob_is_pq(blob):
                return S(426, {"error": PQ_NEEDED})
            value = core.decrypt_password(self.enc_keys, blob, cid, require_pq=self._require_pq())
            if value is None:
                return S(400, {"error": "That could not be read. Try again."})
            st, out = self.desk.password(cid, str(req.get("seen", "")), value, dev)
            self.events.wake()
            return S(st, out)
        return S(404, {"error": "not found"})

    # ---- real-time SSE stream (GET /api/events)
    def open_events(self, headers: dict[str, str], ip: str) -> tuple[int, dict[str, str], bytes, tuple[str, str, _SSESubscriber] | None]:
        """Authenticate and open a live SSE stream using the same P-256 signed auth, rate limits and policy checks as /api/cards."""
        if not core.client_allowed(ip, self.allow_loopback):
            return (*_json(403, {"error": "not allowed"}), None)
        if self.lockout.blocked(ip) or not self.per_ip.allow(ip):
            return (*_json(429, {"error": "slow down"}), None)
        ok, _ = self.gate()
        if not ok:
            return (*_json(403, {"error": "off"}), None)
        auth = headers.get("authorization", "")
        tok = auth[7:] if auth.startswith("Bearer ") else ""
        did = self.sessions.device(tok) if tok else None
        if not did:
            return (*_json(401, {"error": "session"}), None)
        dev, nonce = self._verify(ip, "GET", "/api/events", headers, b"", tok)
        if not dev or dev["id"] != did:
            if not dev:
                self.sessions.drop_device(did)
            return (*_json(401, {"error": "not allowed"}), None)
        sub = self.events.subscribe(did)
        if sub is None:
            return (*self._signed(429, {"error": "too many streams"}, nonce), None)
        sig = core.b64u(core.sign(self.identity, core.response_message(nonce, 200, b"text/event-stream")))
        hdrs = {
            "Content-Type": "text/event-stream; charset=utf-8",
            "Cache-Control": "no-store, no-cache",
            "Connection": "close",
            "X-Accel-Buffering": "no",
            "X-Srv-Sig": sig,
        }
        return 200, hdrs, b"", (did, tok, sub)

    def open_view(self, method: str, path: str, headers: dict[str, str], ip: str) -> tuple[int, dict[str, str], bytes, Any]:
        """The screen's video (GET /api/view/stream) or the phone's input (POST /api/view/input) for a session that
        /api/view/start made. The request is signed like any other (with an empty body); what flows after it carries its own
        encryption. -> (status, headers, body, iterator | input session | None)"""
        if not core.client_allowed(ip, self.allow_loopback):
            return (*_json(403, {"error": "not allowed"}), None)
        if self.lockout.blocked(ip) or not self.per_ip.allow(ip):
            return (*_json(429, {"error": "slow down"}), None)
        auth = headers.get("authorization", "")
        tok = auth[7:] if auth.startswith("Bearer ") else ""
        did = self.sessions.device(tok) if tok else None
        if not did:
            return (*_json(401, {"error": "session"}), None)
        dev, nonce = self._verify(ip, method, path, headers, b"", tok)
        if not dev or dev["id"] != did:
            return (*_json(401, {"error": "not allowed"}), None)
        sid = headers.get("x-view", "")
        got = self.view.stream(sid, did) if method == "GET" else self.view.input_session(sid, did)
        if got is None:
            return (*self._signed(409, {"error": "over"}, nonce), None)
        sig = core.b64u(core.sign(self.identity, core.response_message(nonce, 200, b"obuntu-view")))
        return 200, {"Content-Type": "application/octet-stream", "Cache-Control": "no-store", "X-Srv-Sig": sig}, b"", got

    def iter_events(self, device_id: str, session_token: str, sub: _SSESubscriber,
                    peer_closed: Callable[[], bool] | None = None) -> Iterator[bytes]:
        """Yield SSE frames (hello, card, cleared, notification, ping) until closed, revoked, or policy turns off."""
        frame_id = 0
        last_card_key: tuple[str, str] | None = None
        last_notes_sig: str | None = None
        last_notify_check = 0.0
        last_insight = self.insight.seq
        last_ping = self._mono()
        seq_changed = True
        try:
            dev = self.devices.get(device_id)
            if not dev or self.sessions.device(session_token) != device_id:
                return
            frame_id += 1
            yield format_sse("hello", {
                "protocol_version": 1,
                "device": dev["id"],
                "name": dev["name"],
                "polkit": self._dev_polkit_eligible(dev)[0],
                "locked": bool(self.locked_fn()),
                "ts": round(self.now(), 3),
            }, frame_id)
            while not sub.closed.is_set():
                if peer_closed and peer_closed():
                    break
                ok, _ = self.gate()
                dev = self.devices.get(device_id)
                if not ok or not dev or self.sessions.device(session_token) != device_id:
                    if last_card_key is not None:
                        frame_id += 1
                        yield format_sse("cleared", {"id": last_card_key[0], "reason": "off" if not ok else "revoked"}, frame_id)
                    break
                seq = self.events.seq
                card = self._card_for_device(dev)
                if card is not None:
                    key = (str(card.get("id", "")), str(card.get("seen", "")))
                    if key != last_card_key:
                        last_card_key = key
                        frame_id += 1
                        yield format_sse("card", {"card": card}, frame_id)
                elif last_card_key is not None:
                    prev_id = last_card_key[0]
                    last_card_key = None
                    frame_id += 1
                    yield format_sse("cleared", {"id": prev_id, "reason": "cleared"}, frame_id)
                now_m = self._mono()
                if last_notes_sig is None or seq_changed or (now_m - last_notify_check >= self.sse_notify_interval):
                    last_notify_check = now_m
                    items = self.desk.notifications()
                    notes_sig = json.dumps(items, separators=(",", ":"), sort_keys=True)
                    if notes_sig != last_notes_sig:
                        first = last_notes_sig is None
                        last_notes_sig = notes_sig
                        if (not first) or items:
                            frame_id += 1
                            yield format_sse("notification", {"items": items}, frame_id)
                if self.insight.seq != last_insight:       # a fix or an AI answer moved on: the app reads the details, signed
                    last_insight = self.insight.seq
                    frame_id += 1
                    yield format_sse("insight", {"answers": self.insight.answers(device_id)}, frame_id)
                now_m = self._mono()
                if now_m - last_ping >= self.sse_ping_interval:
                    last_ping = now_m
                    frame_id += 1
                    yield format_sse("ping", {"ts": round(self.now(), 3)}, frame_id)
                remaining_ping = max(0.01, self.sse_ping_interval - (self._mono() - last_ping))
                wait_s = min(self.sse_poll_interval, remaining_ping)
                new_seq = self.events.wait(sub, seq, wait_s)
                seq_changed = new_seq != seq
        finally:
            self.events.unsubscribe(sub)


def ca_response(ca_dir: pathlib.Path, path: str) -> tuple[int, dict[str, str], bytes]:
    """The public CA certificate only (never a key): as a profile for iPhone / iPad, as a certificate file for Android."""
    der = core.ca_der(ca_dir)
    if not der:
        return _json(404, {"error": "missing"})
    if path == "/ca.mobileconfig":
        return 200, {"Content-Type": "application/x-apple-aspen-config", "Content-Disposition": 'attachment; filename="obuntu-phone-ca.mobileconfig"'}, core.mobileconfig(der)
    return 200, {"Content-Type": "application/x-x509-ca-cert", "Content-Disposition": 'attachment; filename="obuntu-phone-ca.crt"'}, der


SETUP_CSP = "default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
_HOST_RE = re.compile(r"^(\[[0-9A-Fa-f:.]+\]|[A-Za-z0-9.-]{1,253})(:\d{1,5})?$")
SETUP_PAGE = """<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="theme-color" content="#0b0b0c"><title>Obuntu: trust this computer</title><style>
body{margin:0;background:#0b0b0c;color:#ececee;font:16px/1.45 system-ui,-apple-system,sans-serif;padding:18px;max-width:34rem;margin:auto}
h1{font-size:1.3rem}h2{font-size:1rem;margin:1.4rem 0 .4rem}a.b{display:block;text-align:center;padding:14px;margin:.5rem 0;border-radius:12px;background:#ececee;color:#0b0b0c;font-weight:600;text-decoration:none}
a.s{background:#151517;color:#ececee;border:1px solid #2a2a2e}ol{padding-left:1.2rem}li{margin:.3rem 0}.m{color:#8d8d94;font-size:.9rem}</style></head><body>
<h1>Make the warning go away</h1>
<p>This page installs your Obuntu computer's own certificate authority, once, so the phone companion opens without a security warning. It holds no passwords and no pairing code.</p>
<h2>iPhone / iPad</h2>
<a class="b" href="/ca.mobileconfig">Install profile for iPhone / iPad</a>
<ol><li>Tap the button, then <b>Allow</b>.</li><li>Settings &rarr; <b>Profile Downloaded</b> &rarr; <b>Install</b>.</li><li>Settings &rarr; General &rarr; About &rarr; <b>Certificate Trust Settings</b> &rarr; turn on full trust for <b>Obuntu Phone CA</b>.</li></ol>
<h2>Android</h2>
<a class="b" href="/ca.crt">Download certificate for Android</a>
<ol><li>Tap the button and save the file.</li><li>Settings &rarr; Security (or Security &amp; privacy) &rarr; <b>Encryption &amp; credentials</b> &rarr; <b>Install a certificate</b> &rarr; <b>CA certificate</b>.</li><li>Pick <b>obuntu-phone-ca.crt</b> and confirm.</li></ol>
<h2>Then</h2>
<a class="b s" href="__APP__">Open the Obuntu companion</a>
<p class="m">The certificate only vouches for private-network addresses and Tailscale names. With Tailscale HTTPS Certificates turned on you do not need this step at all.</p>
</body></html>"""


class SetupApp:
    """The plain-HTTP certificate setup page (port + 1). Read-only: GET /, /setup, /ca.crt, /ca.mobileconfig. No API, no
    secret, no token, no form; private clients only; same on/off gate and rate limits as the app."""

    def __init__(self, app: App, https_port: int) -> None:
        self.app, self.https_port = app, https_port

    def handle(self, method: str, path: str, headers: dict[str, str], body: bytes, ip: str) -> tuple[int, dict[str, str], bytes]:
        app = self.app
        path = path.split("?", 1)[0]
        if not core.client_allowed(ip, app.allow_loopback):
            return _json(403, {"error": "not allowed"})
        if app.lockout.blocked(ip) or not app.per_ip.allow(ip):
            return _json(429, {"error": "slow down"})
        if not app.gate()[0]:
            return _json(403, {"error": "off"})
        if method != "GET":
            return _json(405, {"error": "read only"})
        if path in CA_ROUTES:
            return ca_response(app.ca_dir, path)
        if path in ("/", "/setup"):
            host = headers.get("host", "")
            if not _HOST_RE.match(host):
                return _json(400, {"error": "bad host"})
            h = host[:host.index("]") + 1] if host.startswith("[") else host.split(":")[0]
            page = SETUP_PAGE.replace("__APP__", html.escape(f"https://{h}:{self.https_port}/", quote=True))
            return 200, {"Content-Type": "text/html; charset=utf-8", "Content-Security-Policy": SETUP_CSP}, page.encode()
        return _json(404, {"error": "not found"})


# --------------------------------------------------------------------------- the permission bus socket (local requesters)

class _BusConn:
    def __init__(self, sock: socket.socket) -> None:
        self.sock, self.lock = sock, threading.Lock()

    def send(self, obj: dict) -> bool:
        try:
            with self.lock:
                self.sock.sendall(json.dumps(obj, separators=(",", ":")).encode() + b"\n")
            return True
        except OSError:
            return False


class _BusHandler(socketserver.StreamRequestHandler):
    def handle(self) -> None:
        import struct
        try:
            uid = struct.unpack("3i", self.request.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, struct.calcsize("3i")))[1]
        except OSError:
            return
        if uid != os.getuid():
            return
        bus: cards.PermissionBus = self.server.bus      # type: ignore[attr-defined]
        conn = _BusConn(self.request)
        try:
            while True:
                line = self.rfile.readline(core.MAX_BODY + 1)
                if not line or len(line) > core.MAX_BODY:
                    return
                try:
                    msg = json.loads(line)
                    op = msg["op"]
                except (ValueError, KeyError, TypeError):
                    return
                if op == "post":
                    ok, why = bus.post(conn, msg)
                    conn.send({"event": "accepted"} if ok else {"event": "refused", "why": why})
                elif op == "result":
                    bus.verdict(conn, bool(msg.get("ok")), str(msg.get("error", "")))
                elif op == "withdraw":
                    bus.withdraw(conn)
        except OSError:
            pass
        finally:
            bus.withdraw(conn)


class BusServer(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True

    def __init__(self, path: pathlib.Path, bus: cards.PermissionBus) -> None:
        path.unlink(missing_ok=True)
        old = os.umask(0o177)
        try:
            super().__init__(str(path), _BusHandler)
        finally:
            os.umask(old)
        os.chmod(path, 0o600)
        self.bus, self.path = bus, path

    def close(self) -> None:
        self.shutdown()
        self.server_close()
        self.path.unlink(missing_ok=True)


def bus_socket_path() -> pathlib.Path:
    return core.run_dir() / "perm.sock"


# --------------------------------------------------------------------------- HTTP plumbing

class _Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.0"
    server_version = "obuntu-phone"
    sys_version = ""
    timeout = 10

    def setup(self) -> None:
        ctx = getattr(self.server, "tls", None)
        if ctx is not None:
            self.request.settimeout(10)
            self.request = ctx.wrap_socket(self.request, server_side=True)
        super().setup()

    def finish(self) -> None:
        try:
            super().finish()
        finally:
            try:
                self.request.close()        # the TLS socket replaced the accepted one in setup()
            except OSError:
                pass

    def _handle_sse(self) -> None:
        hdrs = {k.lower(): v for k, v in self.headers.items()}
        st, h, out, stream_ctx = self.server.app.open_events(hdrs, self.client_address[0])  # type: ignore[attr-defined]
        if stream_ctx is None:
            self.send_response(st)
            for k, v in {**BASE_HEADERS, **h}.items():
                self.send_header(k, v)
            self.send_header("Content-Length", str(len(out)))
            self.end_headers()
            self.wfile.write(out)
            return
        self.send_response(200)
        for k, v in {**BASE_HEADERS, **h}.items():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.flush()
        dev_id, tok, sub = stream_ctx

        def _peer_closed() -> bool:
            try:
                if not select.select([self.request], [], [], 0)[0]:
                    return False
                prev = self.request.gettimeout()
                self.request.settimeout(0.01)
                try:
                    return self.request.recv(1) == b""
                except (socket.timeout, ssl.SSLWantReadError):
                    return False
                finally:
                    self.request.settimeout(prev)
            except OSError:
                return True

        try:
            for chunk in self.server.app.iter_events(dev_id, tok, sub, peer_closed=_peer_closed):  # type: ignore[attr-defined]
                self.wfile.write(chunk)
                self.wfile.flush()
        except (OSError, BrokenPipeError, ConnectionResetError):
            pass

    def _handle_view(self, method: str) -> None:
        app = self.server.app  # type: ignore[attr-defined]
        hdrs = {k.lower(): v for k, v in self.headers.items()}
        st, h, out, got = app.open_view(method, self.path.split("?", 1)[0], hdrs, self.client_address[0])

        def answer(status: int, extra: dict[str, str], body: bytes, sized: bool) -> None:
            self.send_response(status)
            for k, v in {**BASE_HEADERS, **extra}.items():
                self.send_header(k, v)
            if sized:
                self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            self.wfile.flush()
        if got is None:
            answer(st, h, out, True)
            return
        try:
            if method == "GET":
                self.request.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                self.request.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 128 * 1024)     # a slow phone must be felt early
                answer(200, h, b"", False)
                try:
                    for rec in got:
                        self.wfile.write(rec)
                        self.wfile.flush()
                finally:
                    got.close()
                return
            self._read_input(app, got)
            answer(200, h, b"", True)
        except (OSError, ValueError):
            pass

    def _read_input(self, app: Any, sess: Any) -> None:
        """A chunked request body that stays open for the whole session: u32 length | encrypted record, over and over."""
        if self.headers.get("Transfer-Encoding", "").lower() != "chunked":
            return
        buf = b""
        while True:
            n = int(self.rfile.readline(20).split(b";", 1)[0].strip() or b"0", 16)
            if n <= 0 or n > 64 * 1024:
                return
            buf += self.rfile.read(n)
            self.rfile.readline(4)
            while len(buf) >= 4:
                size = int.from_bytes(buf[:4], "big")
                if size > view_mod.MAX_INPUT:
                    return
                if len(buf) < 4 + size:
                    break
                rec, buf = buf[4:4 + size], buf[4 + size:]
                if not app.view.feed(sess, rec):
                    return

    def _go(self, method: str) -> None:
        if (method, self.path.split("?", 1)[0]) in (("GET", "/api/view/stream"), ("POST", "/api/view/input")):
            self._handle_view(method)
            return
        if method == "GET" and self.path.split("?", 1)[0] == "/api/events" and hasattr(self.server.app, "open_events"):
            self._handle_sse()
            return
        n = 0
        if method == "POST":
            try:
                n = int(self.headers.get("Content-Length", "0"))
            except ValueError:
                n = -1
            if n < 0 or n > core.MAX_BODY:
                self.send_error(413)
                return
        body = self.rfile.read(n) if n else b""
        hdrs = {k.lower(): v for k, v in self.headers.items()}
        st, h, out = self.server.app.handle(method, self.path, hdrs, body, self.client_address[0])   # type: ignore[attr-defined]
        self.send_response(st)
        for k, v in {**BASE_HEADERS, **h}.items():
            self.send_header(k, v)
        self.send_header("Content-Length", str(len(out)))
        self.end_headers()
        self.wfile.write(out)

    def do_GET(self) -> None:  # noqa: N802
        self._go("GET")

    def do_POST(self) -> None:  # noqa: N802
        self._go("POST")

    def do_PUT(self) -> None:  # noqa: N802
        self.send_error(405)

    do_DELETE = do_PATCH = do_PUT

    def log_message(self, fmt: str, *args: Any) -> None:
        pass            # nothing about phones, paths or bodies in logs; the app logs only failures


class Listener(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    request_queue_size = 16

    def __init__(self, addr: str, port: int, app: App, tls: ssl.SSLContext | None) -> None:
        self.address_family = socket.AF_INET6 if ":" in addr else socket.AF_INET
        self.app, self.tls = app, tls
        self._slots = threading.BoundedSemaphore(MAX_CONNECTIONS)
        super().__init__((addr, port), _Handler)

    def server_bind(self) -> None:
        self.socket.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        super().server_bind()

    def process_request(self, request, client_address) -> None:
        if not self._slots.acquire(blocking=False):
            self.shutdown_request(request)
            return
        super().process_request(request, client_address)

    def process_request_thread(self, request, client_address) -> None:
        try:
            super().process_request_thread(request, client_address)
        finally:
            self._slots.release()

    def shutdown(self) -> None:
        if hasattr(self.app, "close_streams"):
            self.app.close_streams()
        super().shutdown()

    def handle_error(self, request, client_address) -> None:
        pass            # a failed handshake or a dropped phone is not news


def tls_context(cert: pathlib.Path, key: pathlib.Path) -> ssl.SSLContext:
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.minimum_version = ssl.TLSVersion.TLSv1_2
    ctx.load_cert_chain(str(cert), str(key))
    return ctx


# --------------------------------------------------------------------------- Tier 1: Tailscale's own HTTPS certificate (when available)

def _cert_ok(cert: pathlib.Path, dns: str, min_days: int = core.RENEW_DAYS) -> bool:
    """Is this a real certificate for `dns` with more than `min_days` left?"""
    try:
        c = core.x509.load_pem_x509_certificate(cert.read_bytes())
        names = c.extensions.get_extension_for_class(core.x509.SubjectAlternativeName).value.get_values_for_type(core.x509.DNSName)
        return dns in names and c.not_valid_after_utc - core._now() > core.datetime.timedelta(days=min_days)
    except Exception:
        return False


def tailscale_https(directory: pathlib.Path, runner: Callable[[list[str]], tuple[int, str]] | None = None) -> tuple[str, pathlib.Path, pathlib.Path] | None:
    """(dns name, cert, key) when the tailnet has HTTPS certificates on and `tailscale cert` works; None otherwise (the
    local CA's certificate is used then). `tailscale status --json` must list the machine's name in CertDomains (an
    older client that does not report CertDomains is simply tried). The certificate and key are kept 0600 in the
    companion's own directory and fetched again when under 30 days are left."""
    def _run(argv: list[str]) -> tuple[int, str]:
        try:
            r = subprocess.run(argv, capture_output=True, text=True, timeout=30)
            return r.returncode, r.stdout
        except (OSError, subprocess.SubprocessError):
            return 127, ""
    run = runner or _run
    rc, out = run(["tailscale", "status", "--json"])
    try:
        st = json.loads(out)
        dns = str(st["Self"]["DNSName"]).rstrip(".")
    except Exception:
        return None
    if rc != 0 or not dns or not all(c.isalnum() or c in ".-" for c in dns):
        return None
    domains = st.get("CertDomains") if isinstance(st, dict) else None
    if isinstance(domains, list) and dns.lower() not in {str(d).rstrip(".").lower() for d in domains}:
        return None                          # HTTPS certificates are not enabled for this tailnet
    cert, key = directory / "ts-cert.pem", directory / "ts-key.pem"
    if not (cert.is_file() and key.is_file() and _cert_ok(cert, dns)):
        rc, _ = run(["tailscale", "cert", "--cert-file", str(cert), "--key-file", str(key), dns])
        if rc != 0 or not (cert.is_file() and key.is_file()):
            return None
    for f in (cert, key):
        try:
            os.chmod(f, 0o600)
        except OSError:
            return None
    return dns, cert, key


# --------------------------------------------------------------------------- the service

def write_status(urls: list[dict[str, str]], fp: str, setup: list[dict[str, str]] | None = None) -> None:
    core.write_private(core.run_dir() / "status.json", json.dumps({"pid": os.getpid(), "urls": urls, "fp": fp, "ts": time.time(),
                                                                    "setup": setup or []}).encode())


def read_status() -> dict[str, Any]:
    try:
        st = json.loads((core.run_dir() / "status.json").read_text())
        os.kill(int(st["pid"]), 0)
        return st
    except (OSError, ValueError, KeyError, TypeError):
        return {}


def serve(allow_loopback: bool = False, interval: float = 30.0, stop: threading.Event | None = None) -> int:
    stop = stop or threading.Event()
    app = App(allow_loopback=allow_loopback)
    cd = core.config_dir()
    listeners: dict[tuple[str, str], tuple[Any, threading.Thread]] = {}
    ts_cache: tuple[float, Any] = (float("-inf"), None)     # (not 0.0: monotonic() can be under a day after boot)
    current: tuple = ()
    fp = core.fingerprint(app.id_pub)
    status = 0
    bus_srv: BusServer | None = None
    try:
        bus_srv = BusServer(bus_socket_path(), app.bus)
        threading.Thread(target=bus_srv.serve_forever, kwargs={"poll_interval": 2.0}, daemon=True).start()
    except OSError as e:
        print(f"companion: permission bus unavailable ({e.strerror})", file=sys.stderr, flush=True)
    try:
        while not stop.is_set():
            cfg = core.load_config()
            ok, why = core.policy_allows()
            if not cfg["enabled"] or not ok:
                print(f"companion: stopping ({why or 'turned off'})", file=sys.stderr, flush=True)
                break
            binds = core.select_binds(cfg["interfaces"], core.list_interfaces(), allow_loopback)
            has_ts = any(n.startswith("tailscale") for n, _ in binds)
            if has_ts and time.monotonic() - ts_cache[0] > 86400:        # also renews the certificate when it is near its end
                ts_cache = (time.monotonic(), tailscale_https(cd))
            ts = ts_cache[1] if has_ts else None
            try:
                ts_sig = (ts[0], os.stat(ts[1]).st_mtime_ns) if ts else None
            except OSError:
                ts_sig = None
            want = (tuple(binds), cfg["port"], ts_sig)
            if want != current:
                for lis, th in listeners.values():
                    lis.shutdown()
                    lis.server_close()
                listeners.clear()
                current = want
                urls: list[dict[str, str]] = []
                setup: list[dict[str, str]] = []
                failed = False
                if binds:
                    cert = core.ensure_cert(app.identity, [a for _, a in binds], cd / "server-cert.pem", names=[ts[0]] if ts else None)
                    app.cert_path = ts[1] if ts else cert
                    ctx_self = tls_context(cert, cd / "identity.pem")
                    ctx_ts = tls_context(ts[1], ts[2]) if ts else None
                    setup_app = SetupApp(app, cfg["port"])
                    for name, addr in binds:
                        use_ts = bool(ts and ctx_ts and name.startswith("tailscale"))
                        try:
                            lis = Listener(addr, cfg["port"], app, ctx_ts if use_ts else ctx_self)
                        except OSError as e:
                            print(f"companion: cannot listen on {name}:{cfg['port']} ({e.strerror})", file=sys.stderr, flush=True)
                            failed = True
                            continue
                        th = threading.Thread(target=lis.serve_forever, kwargs={"poll_interval": 2.0}, daemon=True)
                        th.start()
                        listeners[(name, addr)] = (lis, th)
                        host = ts[0] if use_ts else (f"[{addr}]" if ":" in addr else addr)
                        urls.append({"iface": name, "url": f"https://{host}:{cfg['port']}", "trusted": "tailscale" if use_ts else "local-ca"})
                        if cfg["port"] < 65535:                                   # the certificate setup page: same address, port + 1, GET only
                            try:
                                sl = Listener(addr, cfg["port"] + 1, setup_app, None)    # type: ignore[arg-type]
                                sth = threading.Thread(target=sl.serve_forever, kwargs={"poll_interval": 2.0}, daemon=True)
                                sth.start()
                                listeners[(name + "/setup", addr)] = (sl, sth)
                                setup.append({"iface": name, "url": f"http://{f'[{addr}]' if ':' in addr else addr}:{cfg['port'] + 1}/setup"})
                            except OSError as e:
                                print(f"companion: cannot serve certificate setup on {name}:{cfg['port'] + 1} ({e.strerror})", file=sys.stderr, flush=True)
                    urls.sort(key=lambda u: u["trusted"] != "tailscale")          # the trusted address is the primary one
                write_status(urls, fp, setup)
                if binds and failed:
                    current = ()                    # try again next round (the port may have been busy)
                print(f"companion: listening on {len([k for k in listeners if not k[0].endswith('/setup')])} private address(es)", file=sys.stderr, flush=True)
            stop.wait(interval)
    finally:
        for lis, _ in listeners.values():
            lis.shutdown()
            lis.server_close()
        if bus_srv:
            bus_srv.close()
        (core.run_dir() / "status.json").unlink(missing_ok=True)
    return status
