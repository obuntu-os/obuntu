"""Unit tests for Phone Companion Phase 2 hardening:
- Optional pairing cooling-off period (`min_pair_age_hours` / `phone_polkit_min_pair_hours`)
- Optional WebAuthn user-verification (ES256 P-256, UP+UV, rpIdHash, origin, card-bound challenge, signCount)
"""
from __future__ import annotations

import hashlib
import json
import os
import pathlib
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest

from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec

LIB = pathlib.Path(__file__).resolve().parent.parent
if str(LIB) not in sys.path:
    sys.path.insert(0, str(LIB))

from companion import cards, core, server, webauthn
from enterprise import policy as ent_policy


def _encode_cbor_int(n: int) -> bytes:
    if n >= 0:
        major = 0
        v = n
    else:
        major = 1
        v = -1 - n
    if v < 24:
        return bytes([(major << 5) | v])
    if v < 256:
        return bytes([(major << 5) | 24, v])
    raise AssertionError("unsupported test int")


def _encode_cbor_bytes(b: bytes) -> bytes:
    n = len(b)
    if n < 24:
        return bytes([(2 << 5) | n]) + b
    if n < 256:
        return bytes([(2 << 5) | 24, n]) + b
    raise AssertionError("unsupported test bytes len")


def _encode_cose_p256(pub: ec.EllipticCurvePublicKey) -> bytes:
    nums = pub.public_numbers()
    x = nums.x.to_bytes(32, "big")
    y = nums.y.to_bytes(32, "big")
    # CBOR map of 5 pairs: {1: 2, 3: -7, -1: 1, -2: x, -3: y}
    return (
        bytes([(5 << 5) | 5])
        + _encode_cbor_int(1) + _encode_cbor_int(2)
        + _encode_cbor_int(3) + _encode_cbor_int(-7)
        + _encode_cbor_int(-1) + _encode_cbor_int(1)
        + _encode_cbor_int(-2) + _encode_cbor_bytes(x)
        + _encode_cbor_int(-3) + _encode_cbor_bytes(y)
    )


def _make_reg_payload(
    priv: ec.EllipticCurvePrivateKey,
    cred_id: bytes,
    challenge_b64: str,
    rp_id: str,
    origin: str,
    *,
    flags: int = webauthn.FLAG_UP | webauthn.FLAG_UV | webauthn.FLAG_AT,
    sign_count: int = 1,
    include_spki: bool = True,
    spki_override: str | None = None,
) -> dict[str, str]:
    cd = json.dumps({"type": "webauthn.create", "challenge": challenge_b64, "origin": origin}).encode("utf-8")
    rp_hash = hashlib.sha256(rp_id.encode("ascii")).digest()
    auth = rp_hash + bytes([flags]) + struct.pack(">I", sign_count)
    if flags & webauthn.FLAG_AT:
        aaguid = b"\x00" * 16
        auth += aaguid + struct.pack(">H", len(cred_id)) + cred_id + _encode_cose_p256(priv.public_key())
    spki = spki_override if spki_override is not None else (
        webauthn.pub_to_spki_b64(priv.public_key()) if include_spki else ""
    )
    return {
        "cred_id": core.b64u(cred_id),
        "client_data": core.b64u(cd),
        "auth_data": core.b64u(auth),
        "spki": spki,
    }


def _make_assert_payload(
    priv: ec.EllipticCurvePrivateKey,
    cred_id: bytes,
    challenge_b64: str,
    rp_id: str,
    origin: str,
    *,
    flags: int = webauthn.FLAG_UP | webauthn.FLAG_UV,
    sign_count: int = 2,
    tamper_sig: bool = False,
) -> dict[str, str]:
    cd = json.dumps({"type": "webauthn.get", "challenge": challenge_b64, "origin": origin}).encode("utf-8")
    rp_hash = hashlib.sha256(rp_id.encode("ascii")).digest()
    auth = rp_hash + bytes([flags]) + struct.pack(">I", sign_count)
    signed = auth + hashlib.sha256(cd).digest()
    sig = priv.sign(signed, ec.ECDSA(hashes.SHA256()))
    if tamper_sig:
        sig = bytes([sig[0] ^ 0xFF]) + sig[1:]
    return {
        "cred_id": core.b64u(cred_id),
        "client_data": core.b64u(cd),
        "auth_data": core.b64u(auth),
        "sig": core.b64u(sig),
    }


class _FakeConn:
    def __init__(self, bus: cards.PermissionBus, approve: bool = True):
        self.bus = bus
        self.approve = approve
        self.sent: list[dict] = []

    def send(self, msg: dict) -> bool:
        self.sent.append(msg)
        if msg.get("event") == "password":
            threading.Thread(
                target=lambda: (time.sleep(0.01), self.bus.verdict(self, self.approve, "" if self.approve else "Wrong")),
                daemon=True,
            ).start()
        return True


class _SignedClient:
    def __init__(self, app: server.App, dev_id: str, dev_priv: ec.EllipticCurvePrivateKey, host: str = "laptop.tailnet.ts.net:7443"):
        self.app = app
        self.dev_id = dev_id
        self.dev_priv = dev_priv
        self.host = host
        self.tok = ""

    def _call(self, method: str, path: str, body: dict | None = None, *, tok: str | None = None, host: str | None = None):
        raw = json.dumps(body).encode("utf-8") if body is not None else b""
        ts = str(int(self.app.now()))
        nonce = core.b64u(os.urandom(12))
        use_tok = self.tok if tok is None else tok
        msg = core.request_message(method, path, ts, nonce, raw, use_tok)
        sig = core.b64u(core.sign(self.dev_priv, msg))
        hdrs = {
            "host": host if host is not None else self.host,
            "x-device": self.dev_id,
            "x-ts": ts,
            "x-nonce": nonce,
            "x-sig": sig,
        }
        if use_tok:
            hdrs["authorization"] = f"Bearer {use_tok}"
        st, _h, resp = self.app.handle(method, path, hdrs, raw, "127.0.0.1")
        return st, json.loads(resp.decode("utf-8"))

    def login(self):
        st, data = self._call("POST", "/api/session", {}, tok="")
        assert st == 200, (st, data)
        self.tok = data["session"]
        return data

    def get(self, path: str, *, host: str | None = None):
        return self._call("GET", path, None, host=host)

    def post(self, path: str, body: dict, *, host: str | None = None):
        return self._call("POST", path, body, host=host)


class PairCoolingOffTests(unittest.TestCase):
    def test_device_polkit_eligible_boundaries(self):
        t0 = 1_800_000_000.0
        with tempfile.TemporaryDirectory() as td:
            devs = core.Devices(pathlib.Path(td) / "devices.json")
            d = devs.add("Pixel", core.pub_raw(ec.generate_private_key(ec.SECP256R1())), now=t0)
            assert d is not None
            # allow_polkit off -> ineligible regardless of age
            self.assertEqual(core.device_polkit_eligible(d, min_age_hours=24, now=t0 + 100_000), (False, 0))
            devs.set_polkit(True, d["id"])
            d = devs.get(d["id"])
            assert d is not None
            # 0h rule -> eligible immediately
            self.assertEqual(core.device_polkit_eligible(d, min_age_hours=0, now=t0), (True, 0))
            # 24h rule at t=0 -> 86400s remaining
            ok, wait_s = core.device_polkit_eligible(d, min_age_hours=24, now=t0)
            self.assertFalse(ok)
            self.assertEqual(wait_s, 86400)
            # 23h 59m 30s -> still ineligible, 30s remaining
            ok, wait_s = core.device_polkit_eligible(d, min_age_hours=24, now=t0 + 86370)
            self.assertFalse(ok)
            self.assertEqual(wait_s, 30)
            # Exactly 24h -> eligible
            self.assertEqual(core.device_polkit_eligible(d, min_age_hours=24, now=t0 + 86400), (True, 0))
            # Missing/corrupt added fails closed when min_age_hours > 0
            bad = dict(d, added="not-a-date")
            ok, wait_s = core.device_polkit_eligible(bad, min_age_hours=24, now=t0 + 200_000)
            self.assertFalse(ok)
            self.assertEqual(wait_s, 86400)

    def test_gate_and_bus_enforce_per_device_cooling_off(self):
        t0 = 1_800_000_000.0
        now_box = [t0 + 3600]  # 1 hour after new phone paired
        with tempfile.TemporaryDirectory() as td:
            devs = core.Devices(pathlib.Path(td) / "devices.json")
            new_dev = devs.add("NewPhone", core.pub_raw(ec.generate_private_key(ec.SECP256R1())), now=t0)
            assert new_dev is not None
            devs.set_polkit(True, new_dev["id"])

            ok, why = core.phone_prompts_gate(
                devs.list(), True,
                policy=lambda: (True, ""), polkit_policy=lambda: (True, ""),
                locked=lambda: False, prefs={"allow_while_locked": True, "min_pair_age_hours": 24},
                now=now_box[0], min_age_hours=24,
            )
            self.assertFalse(ok)
            self.assertIn("24h", why)
            self.assertIn("23h", why)

            # Add an older phone paired 30h ago -> gate opens, bus shows card ONLY to older phone
            old_dev = devs.add("OldPhone", core.pub_raw(ec.generate_private_key(ec.SECP256R1())), now=t0 - 30 * 3600)
            assert old_dev is not None
            devs.set_polkit(True, old_dev["id"])

            ok, _ = core.phone_prompts_gate(
                devs.list(), True,
                policy=lambda: (True, ""), polkit_policy=lambda: (True, ""),
                locked=lambda: False, prefs={"allow_while_locked": True, "min_pair_age_hours": 24},
                now=now_box[0], min_age_hours=24,
            )
            self.assertTrue(ok)

            bus = cards.PermissionBus(
                gate=lambda: (True, ""), clock=lambda: now_box[0],
                min_pair_age=lambda: 24, notifier=lambda *_: None, audit=lambda *_: None,
            )
            conn = _FakeConn(bus)
            posted, err = bus.post(conn, {"id": "card_cool_001", "kind": "system-auth", "summary": "Install update"})
            self.assertTrue(posted, err)
            self.assertIsNone(bus.public(devs.get(new_dev["id"])))
            self.assertIsNotNone(bus.public(devs.get(old_dev["id"])))

            # Advance clock past 24h -> new phone can now see it too
            now_box[0] = t0 + 24 * 3600 + 1
            posted2, _ = bus.post(conn, {"id": "card_cool_002", "kind": "system-auth", "summary": "Install update"})
            self.assertTrue(posted2)
            self.assertIsNotNone(bus.public(devs.get(new_dev["id"])))

    def test_prefs_roundtrip_and_enterprise_schema(self):
        with tempfile.TemporaryDirectory() as td:
            p = pathlib.Path(td) / "prefs.json"
            core.save_prefs({"allow_while_locked": False, "min_pair_age_hours": 24, "require_webauthn_uv": True}, p)
            loaded = core.load_prefs(p)
            self.assertEqual(loaded["min_pair_age_hours"], 24)
            self.assertTrue(loaded["require_webauthn_uv"])
            # Clamping
            core.save_prefs({"min_pair_age_hours": 9999}, p)
            self.assertEqual(core.load_prefs(p)["min_pair_age_hours"], core.MIN_PAIR_AGE_MAX_HOURS)
            # Org policy overrides lower user pref
            self.assertEqual(core.effective_min_pair_age_hours({"min_pair_age_hours": 0}, {"phone_polkit_min_pair_hours": 24}), 24)
            self.assertTrue(core.require_webauthn_uv({"require_webauthn_uv": False}, {"phone_require_webauthn_uv": True}))

        # Enterprise bundle schema accepts new keys
        bundle = {
            "schema": 1, "org": "Acme", "serial": 1,
            "issued": "2026-12-01T00:00:00Z", "expires": "2027-12-01T00:00:00Z",
            "ai": {"phone_polkit_min_pair_hours": 24, "phone_require_webauthn_uv": True, "phone_require_post_quantum": True},
        }
        _norm, warnings = ent_policy.validate(bundle)
        self.assertEqual(warnings, [])


class WebAuthnTests(unittest.TestCase):
    def _setup_app(self, td: str, *, now: float = 1_800_000_000.0, require_uv: bool = True, min_age_hours: int = 0):
        tdir = pathlib.Path(td)
        now_box = [now]
        devs = core.Devices(tdir / "devices.json")
        dev_priv = ec.generate_private_key(ec.SECP256R1())
        dev = devs.add("TestPhone", core.pub_raw(dev_priv), now=now - 48 * 3600)
        assert dev is not None
        devs.set_polkit(True, dev["id"])
        prefs = {"allow_while_locked": True, "require_pq": False, "all_alerts": False,
                 "min_pair_age_hours": min_age_hours, "require_webauthn_uv": require_uv}
        app = server.App(
            devices=devs,
            identity=ec.generate_private_key(ec.SECP256R1()),
            enc_key=ec.generate_private_key(ec.SECP256R1()),
            desk=cards.Desk(req_path=tdir / "req.json", resp_path=tdir / "resp.json", notifier=lambda *_: None, audit=lambda *_: None),
            config=lambda: {"enabled": True, "interfaces": ["lo"], "port": 7443},
            policy=lambda: (True, ""),
            polkit_policy=lambda: (True, ""),
            locked=lambda: False,
            prefs=lambda: prefs,
            clock=lambda: now_box[0],
            allow_loopback=True,
            run=tdir,
            ca_dir=tdir,
        )
        cli = _SignedClient(app, dev["id"], dev_priv)
        cli.login()
        return app, cli, devs, dev["id"], now_box, prefs

    def test_rejects_raw_ip_host_header(self):
        with self.assertRaises(webauthn.WebAuthnError):
            webauthn.extract_rp_and_origin({"host": "192.168.1.50:7443"})
        with self.assertRaises(webauthn.WebAuthnError):
            webauthn.extract_rp_and_origin({"host": "[::1]:7443"})
        rp, orig = webauthn.extract_rp_and_origin({"host": "mybox.tail123.ts.net:7443"})
        self.assertEqual(rp, "mybox.tailnet.ts.net" if False else "mybox.tail123.ts.net")
        self.assertEqual(orig, "https://mybox.tail123.ts.net:7443")

    def test_full_registration_and_password_assertion_flow(self):
        with tempfile.TemporaryDirectory() as td:
            app, cli, devs, dev_id, _now_box, _prefs = self._setup_app(td, require_uv=True)
            host = "laptop.tailnet.ts.net:7443"
            rp_id, origin = "laptop.tailnet.ts.net", f"https://{host}"

            # Post a system-auth card
            conn = _FakeConn(app.bus, approve=True)
            posted, err = app.bus.post(conn, {"id": "card_webauthn_01", "kind": "system-auth", "summary": "Update system"})
            self.assertTrue(posted, err)

            # Card advertises webauthn_required=True, webauthn_registered=False
            st, cdata = cli.get("/api/cards")
            self.assertEqual(st, 200)
            self.assertTrue(cdata["card"]["webauthn_required"])
            self.assertFalse(cdata["card"]["webauthn_registered"])
            seen = cdata["card"]["seen"]

            # Submitting password without registering WebAuthn is refused (428)
            st, r = cli.post("/api/password", {"id": "card_webauthn_01", "seen": seen, "ct": "dummy"})
            self.assertEqual(st, 428)
            self.assertEqual(len(conn.sent), 0)

            # Raw IP host rejected on register/begin
            st, _ = cli.post("/api/webauthn/register/begin", {}, host="10.0.0.5:7443")
            self.assertEqual(st, 400)

            # Register real P-256 platform credential (COSE + SPKI cross-checked)
            st, beg = cli.post("/api/webauthn/register/begin", {})
            self.assertEqual(st, 200)
            wa_priv = ec.generate_private_key(ec.SECP256R1())
            cred_id = b"cred-id-1234567890"
            reg = _make_reg_payload(wa_priv, cred_id, beg["challenge"], rp_id, origin, sign_count=1)
            st, fin = cli.post("/api/webauthn/register/finish", reg)
            self.assertEqual(st, 200, fin)
            self.assertEqual(fin["rp_id"], rp_id)

            # Replaying registration finish fails (challenge consumed)
            st, _ = cli.post("/api/webauthn/register/finish", reg)
            self.assertEqual(st, 403)

            # Password without assertion still refused (428)
            st, _ = cli.post("/api/password", {"id": "card_webauthn_01", "seen": seen, "ct": "dummy"})
            self.assertEqual(st, 428)
            self.assertEqual(len(conn.sent), 0)

            # Assertion with missing UV flag fails (403)
            st, ch = cli.post("/api/webauthn/challenge", {"id": "card_webauthn_01"})
            self.assertEqual(st, 200, ch)
            bad_uv = _make_assert_payload(wa_priv, cred_id, ch["challenge"], rp_id, origin, flags=webauthn.FLAG_UP, sign_count=2)
            st, r = cli.post("/api/password", {"id": "card_webauthn_01", "seen": seen, "ct": "dummy", "webauthn": bad_uv})
            self.assertEqual(st, 403)
            self.assertIn("UV", r["error"])
            self.assertEqual(len(conn.sent), 0)

            # Assertion with tampered signature fails (403)
            st, ch = cli.post("/api/webauthn/challenge", {"id": "card_webauthn_01"})
            self.assertEqual(st, 200)
            bad_sig = _make_assert_payload(wa_priv, cred_id, ch["challenge"], rp_id, origin, sign_count=2, tamper_sig=True)
            st, r = cli.post("/api/password", {"id": "card_webauthn_01", "seen": seen, "ct": "dummy", "webauthn": bad_sig})
            self.assertEqual(st, 403)
            self.assertEqual(len(conn.sent), 0)

            # Assertion with non-advancing signCount (1 <= 1) fails (403)
            st, ch = cli.post("/api/webauthn/challenge", {"id": "card_webauthn_01"})
            self.assertEqual(st, 200)
            old_cnt = _make_assert_payload(wa_priv, cred_id, ch["challenge"], rp_id, origin, sign_count=1)
            st, r = cli.post("/api/password", {"id": "card_webauthn_01", "seen": seen, "ct": "dummy", "webauthn": old_cnt})
            self.assertEqual(st, 403)
            self.assertIn("counter", r["error"])

            # Valid UP+UV assertion with signCount=2 succeeds and forwards password to bus!
            st, ch = cli.post("/api/webauthn/challenge", {"id": "card_webauthn_01"})
            self.assertEqual(st, 200)
            good = _make_assert_payload(wa_priv, cred_id, ch["challenge"], rp_id, origin, sign_count=2)
            st, r = cli.post("/api/password", {"id": "card_webauthn_01", "seen": seen, "ct": "ciphertext_b64", "webauthn": good})
            self.assertEqual(st, 200, r)
            self.assertEqual(len(conn.sent), 1)
            self.assertEqual(conn.sent[0]["ct"], "ciphertext_b64")
            # Stored sign_count persisted
            saved = devs.get(dev_id)
            assert saved is not None
            self.assertEqual(saved["webauthn"]["sign_count"], 2)

    def test_mismatched_spki_and_cose_rejected(self):
        k1 = ec.generate_private_key(ec.SECP256R1())
        k2 = ec.generate_private_key(ec.SECP256R1())
        chal = os.urandom(32)
        reg = _make_reg_payload(
            k1, b"cred-mismatch-01", core.b64u(chal), "box.ts.net", "https://box.ts.net",
            spki_override=webauthn.pub_to_spki_b64(k2.public_key()),
        )
        with self.assertRaises(webauthn.WebAuthnError):
            webauthn.verify_registration(
                cred_id_b64=reg["cred_id"], client_data_b64=reg["client_data"],
                auth_data_b64=reg["auth_data"], spki_b64=reg["spki"],
                expected_challenge=chal, expected_rp_id="box.ts.net", expected_origin="https://box.ts.net",
            )

    def test_security_fix_and_native_info_respect_cooling_off(self):
        now = 1_800_000_000.0
        with tempfile.TemporaryDirectory() as td:
            app, cli, devs, dev_id, _now_box, prefs = self._setup_app(td, now=now, require_uv=False, min_age_hours=24)
            # Replace device with a newly paired one (0h old)
            devs.remove(dev_id)
            fresh_priv = ec.generate_private_key(ec.SECP256R1())
            fresh = devs.add("Fresh", core.pub_raw(fresh_priv), now=now)
            assert fresh is not None
            devs.set_polkit(True, fresh["id"])
            fcli = _SignedClient(app, fresh["id"], fresh_priv)
            fcli.login()

            st, info = fcli.get("/api/native-info")
            self.assertEqual(st, 200)
            self.assertFalse(info["polkit_eligible"])
            self.assertEqual(info["polkit_min_pair_hours"], 24)
            self.assertGreater(info["polkit_wait_seconds"], 86000)

            st, sec = fcli.get("/api/security")
            self.assertEqual(st, 200)
            self.assertFalse(sec["can_fix"])

            st, fx = fcli.post("/api/security/fix", {"id": "ufw"})
            self.assertEqual(st, 403)
            self.assertIn("24 hours", fx["error"])

    def test_cli_polkit_age_and_webauthn_commands(self):
        cli_bin = LIB.parent.parent / "bin" / "obuntu-phone"
        with tempfile.TemporaryDirectory() as td:
            env = {**os.environ, "HOME": td, "XDG_CONFIG_HOME": td, "XDG_RUNTIME_DIR": td,
                   "OBUNTU_LIB": str(LIB), "OBUNTU_PHONE_NO_SYSTEMD": "1"}
            r = subprocess.run([sys.executable, str(cli_bin), "polkit-age", "24", "--json"], env=env, capture_output=True, text=True, check=True)
            self.assertEqual(json.loads(r.stdout)["min_pair_age_hours"], 24)
            r = subprocess.run([sys.executable, str(cli_bin), "webauthn", "on", "--json"], env=env, capture_output=True, text=True, check=True)
            self.assertTrue(json.loads(r.stdout)["require_webauthn_uv"])
            r = subprocess.run([sys.executable, str(cli_bin), "status", "--json"], env=env, capture_output=True, text=True, check=True)
            st = json.loads(r.stdout)
            self.assertEqual(st["polkit_min_pair_hours"], 24)
            self.assertTrue(st["webauthn_uv_required"])
            r = subprocess.run([sys.executable, str(cli_bin), "polkit-age", "off", "--json"], env=env, capture_output=True, text=True, check=True)
            self.assertEqual(json.loads(r.stdout)["min_pair_age_hours"], 0)
            r = subprocess.run([sys.executable, str(cli_bin), "webauthn", "off", "--json"], env=env, capture_output=True, text=True, check=True)
            self.assertFalse(json.loads(r.stdout)["require_webauthn_uv"])


if __name__ == "__main__":
    unittest.main()
