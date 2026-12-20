"""A stand-in phone for tests: does what the phone web app does (companion/../share/obuntu/phone/app.js), in Python.

Pairs from the QR URL, signs every request with its own device key, checks the computer's signature on every
answer, encrypts a password for the computer's key. Over HTTPS it also pins the TLS certificate's key to the
identity key from the QR (a browser cannot, so the web app relies on the signed answers; this client does both).
Used by companion_tests.py and tools/vm/guest/phone_e2e.py. Never part of the running service.
"""
from __future__ import annotations

import http.client
import json
import os
import ssl
import time
import urllib.parse
from typing import Any

from cryptography import x509
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives import serialization

from . import core


class PhoneError(Exception):
    pass


class Phone:
    def __init__(self, url: str | None = None, *, pin_tls: bool = True) -> None:
        self.key = ec.generate_private_key(ec.SECP256R1())
        self.base = ""
        self.device = ""
        self.srv_pub = b""
        self.enc_pub = b""
        self.kem_pub = b""          # ML-KEM-768 key when the computer offers the post-quantum hybrid
        self.classical_only = False  # act like an old phone app that cannot do ML-KEM (tests)
        self.session = ""
        self.name = "Phone"
        self.pin_tls = pin_tls
        self.last_status = 0
        if url:
            self.base = url

    # ---- transport
    def _conn(self, host: str, port: int) -> http.client.HTTPSConnection:
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        ctx.check_hostname = False
        ctx.verify_mode = ssl.CERT_NONE          # the pin below is the trust decision, as in the pairing QR
        c = http.client.HTTPSConnection(host, port, context=ctx, timeout=10)
        c.connect()
        if self.pin_tls and self.srv_pub:
            cert = x509.load_der_x509_certificate(c.sock.getpeercert(True))
            if core.pub_raw(cert.public_key()) != self.srv_pub:
                c.close()
                raise PhoneError("the certificate is not the pinned computer's")
        return c

    def _send(self, method: str, path: str, headers: dict[str, str], body: bytes) -> tuple[int, dict[str, str], bytes]:
        u = urllib.parse.urlparse(self.base)
        c = self._conn(u.hostname or "", u.port or 443)
        try:
            c.request(method, path, body=body or None, headers=headers)
            r = c.getresponse()
            return r.status, {k.lower(): v for k, v in r.getheaders()}, r.read()
        finally:
            c.close()

    def raw(self, method: str, path: str, body: bytes = b"", headers: dict[str, str] | None = None) -> tuple[int, dict[str, str], bytes]:
        return self._send(method, path, headers or {}, body)

    # ---- pairing
    def pair(self, qr_url: str, name: str = "Phone", password: str | None = None) -> dict[str, Any]:
        """Pairing needs the QR's token AND the computer user's login password (second factor), encrypted for the computer's
        encryption key, which is fetched from /api/pairkey and checked against the QR's fingerprint first."""
        u = urllib.parse.urlparse(qr_url)
        frag = dict(urllib.parse.parse_qsl(u.fragment))
        self.base = f"{u.scheme}://{u.netloc}"
        self.name = name
        pw = os.environ.get("OBUNTU_STANDIN_LOGIN_PASSWORD", "stand-in-login-password") if password is None else password
        st, _, out = self._send("GET", "/api/pairkey", {}, b"")
        if st != 200:
            raise PhoneError(f"no pairing key ({st})")
        pk = json.loads(out)
        srv_pub, enc_pub = core.unb64u(pk["srv_pub"]), core.unb64u(pk["enc_pub"])
        if core.fingerprint(srv_pub) != frag["k"] or not core.verify_sig(srv_pub, core.enc_message(enc_pub), core.unb64u(pk["enc_sig"])):
            raise PhoneError("not the computer in the QR code")
        self.login_user = pk.get("user", "")
        kem_pub = self._trusted_kem(srv_pub, pk)
        nonce = core.b64u(os.urandom(16))
        sig = core.sign(self.key, core.pair_message(frag["t"], name, nonce))
        ct = self._encrypt(enc_pub, kem_pub, pw.encode(), core.pair_bind(frag["t"], nonce))
        body = json.dumps({"token": frag["t"], "name": name, "pub": core.b64u(core.pub_raw(self.key)), "nonce": nonce,
                           "sig": core.b64u(sig), "pw": core.b64u(ct)}).encode()
        status, hdrs, out = self._send("POST", "/api/pair", {"Content-Type": "application/json"}, body)
        self.last_status = status
        if status != 200:
            raise PhoneError(f"pairing refused ({status})")
        j = json.loads(out)
        srv = core.unb64u(j["srv_pub"])
        if core.fingerprint(srv) != frag["k"]:
            raise PhoneError("not the computer in the QR code")
        if not core.verify_sig(srv, core.response_message(nonce, status, out), core.unb64u(hdrs.get("x-srv-sig", ""))):
            raise PhoneError("the pairing answer is not signed by that computer")
        if not core.verify_sig(srv, core.enc_message(core.unb64u(j["enc_pub"])), core.unb64u(j["enc_sig"])):
            raise PhoneError("bad encryption key signature")
        self.device, self.srv_pub, self.enc_pub = j["device"], srv, core.unb64u(j["enc_pub"])
        self.kem_pub = self._trusted_kem(srv, j)
        return j

    def _trusted_kem(self, srv_pub: bytes, j: dict) -> bytes:
        """The computer's ML-KEM-768 key, only when its identity key signed it (like enc_pub)."""
        if self.classical_only or not j.get("kem_pub"):
            return b""
        kem = core.unb64u(j["kem_pub"])
        if not core.verify_sig(srv_pub, core.kem_message(kem), core.unb64u(j.get("kem_sig", ""))):
            raise PhoneError("bad post-quantum key signature")
        return kem

    def _encrypt(self, enc_pub: bytes, kem_pub: bytes, value: bytes, bound: str) -> bytes:
        if kem_pub:
            return core.encrypt_password_pq(enc_pub, kem_pub, value, bound)
        return core.encrypt_password(enc_pub, value, bound)

    # ---- signed requests
    def signed(self, method: str, path: str, obj: Any = None, session: str = "", *, ts: float | None = None, nonce: str | None = None,
               verify_answer: bool = True) -> tuple[int, Any]:
        body = json.dumps(obj).encode() if obj is not None else b""
        t = str(int(time.time() if ts is None else ts))
        n = nonce or core.b64u(__import__("os").urandom(16))
        sig = core.sign(self.key, core.request_message(method, path, t, n, body, session))
        h = {"X-Device": self.device, "X-Ts": t, "X-Nonce": n, "X-Sig": core.b64u(sig)}
        if session:
            h["Authorization"] = "Bearer " + session
        if obj is not None:
            h["Content-Type"] = "application/json"
        status, hdrs, out = self._send(method, path, h, body)
        self.last_status = status
        if verify_answer and status == 200 and not core.verify_sig(self.srv_pub, core.response_message(n, status, out), core.unb64u(hdrs.get("x-srv-sig", ""))):
            raise PhoneError("answer not signed by the pinned computer")
        try:
            return status, json.loads(out or b"{}")
        except ValueError:
            return status, {}

    def hello(self) -> None:
        status, j = self.signed("POST", "/api/session", {})
        if status != 200:
            raise PhoneError(f"sign-in refused ({status})")
        if j["enc_pub"] != core.b64u(self.enc_pub):
            raise PhoneError("encryption key changed")
        self.session = j["session"]

    def call(self, method: str, path: str, obj: Any = None) -> tuple[int, Any]:
        if not self.session:
            self.hello()
        st, j = self.signed(method, path, obj, self.session)
        if st == 401 and j.get("error") == "session":
            self.session = ""
            self.hello()
            st, j = self.signed(method, path, obj, self.session)
        return st, j

    # ---- what the app does
    def card(self) -> dict | None:
        return self.call("GET", "/api/cards")[1].get("card")

    def notifications(self) -> list[dict]:
        return self.call("GET", "/api/notifications")[1].get("items", [])

    def answer(self, card: dict, decision: str, **extra: Any) -> tuple[int, Any]:
        return self.call("POST", "/api/answer", {"id": card["id"], "seen": card["seen"], "decision": decision, **extra})

    def send_password(self, card: dict, value: str) -> tuple[int, Any]:
        ct = self._encrypt(self.enc_pub, self.kem_pub, value.encode(), card["id"])
        return self.call("POST", "/api/password", {"id": card["id"], "seen": card["seen"], "ct": core.b64u(ct)})
