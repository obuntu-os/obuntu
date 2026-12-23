#!/usr/bin/env python3
"""Tests for the native mobile companion endpoints (GET /api/events SSE, GET /api/native-info),
cryptographic test-vectors.json round-trips against companion/core.py, and Android/iOS project integrity.

    cd overlay/usr/local/lib/obuntu && python3 -m unittest -q companion.native_app_tests
"""
from __future__ import annotations

import pathlib as _pl  # noqa: E402  sandbox HOME/XDG_* before importing companion modules
import sys as _sys  # noqa: E402

_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import base64
import hashlib
import http.client
import json
import os
import pathlib
import re
import shutil
import socket
import ssl
import subprocess
import tempfile
import threading
import time
import unittest
import urllib.parse
import xml.etree.ElementTree as ET
from typing import Any

from cryptography import x509
from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric import ec

sys = _sys
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from companion import cards, core, server, standin_phone  # noqa: E402

LIB = pathlib.Path(__file__).resolve().parents[1]
REPO_ROOT = LIB.parents[4]
WEB = LIB.parents[2] / "share" / "obuntu" / "phone"
MOBILE_ROOT = REPO_ROOT / "mobile" / "obuntu-companion"
LOGIN_PW = "native-test-login-pw-42"


class _FakeBusConn:
    def __init__(self) -> None:
        self.sent: list[dict[str, Any]] = []

    def send(self, obj: dict[str, Any]) -> bool:
        self.sent.append(obj)
        return True


class _LiveEnv:
    """Isolated temp config/run dir + real TLS Listener on loopback for SSE & native-info tests."""

    def __init__(
        self,
        test: unittest.TestCase,
        *,
        sse_ping_interval: float = 25.0,
        sse_poll_interval: float = 0.03,
        sse_notify_interval: float = 0.1,
    ) -> None:
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="phone-native-"))
        test.addCleanup(shutil.rmtree, self.tmp, True)
        self.cfg = self.tmp / "cfg"
        self.cfg.mkdir(mode=0o700)
        self.run = self.tmp / "run"
        self.run.mkdir(mode=0o700)
        self.req = self.tmp / "confirm.req.json"
        self.resp = self.tmp / "confirm.resp.json"
        self.rows: list[dict[str, Any]] = [
            {
                "id": 1,
                "app": "Obuntu Backup",
                "summary": "Message from alice@example.com",
                "body": "Secret token=abcdef1234567890 from 10.2.3.4",
                "urgency": 1,
                "on_screen": True,
            }
        ]
        self.state: dict[str, Any] = {
            "enabled": True,
            "policy": (True, ""),
            "polkit_policy": (True, ""),
            "locked": False,
            "prefs": {"allow_while_locked": True},
            "locked_policy": (True, ""),
        }
        self.desk = cards.Desk(
            req_path=self.req,
            resp_path=self.resp,
            broker_submit=lambda _n, _v: True,
            notifier=lambda _t, _b: None,
            audit=lambda _r: None,
            notify_rows=lambda: list(self.rows),
        )
        self.devices = core.Devices(self.cfg / "devices.json")
        self.identity = core.load_or_create_key(self.cfg / "identity.pem")
        self.enc_key = core.load_or_create_key(self.cfg / "enc.pem")
        self.cert_path = core.ensure_cert(self.identity, ["127.0.0.1"], self.cfg / "server-cert.pem", ca_dir=self.cfg)
        self.app = server.App(
            devices=self.devices,
            identity=self.identity,
            enc_key=self.enc_key,
            desk=self.desk,
            config=lambda: {"enabled": self.state["enabled"], "interfaces": [], "port": 1},
            policy=lambda: self.state["policy"],
            allow_loopback=True,
            run=self.run,
            web=WEB,
            pam=lambda u, pw: u == "tester" and bytes(pw) == LOGIN_PW.encode(),
            login="tester",
            ca_dir=self.cfg,
            bus_gate=self.bus_gate,
            cert_path=self.cert_path,
            locked=lambda: bool(self.state["locked"]),
            prefs=lambda: dict(self.state["prefs"]),
            polkit_policy=lambda: self.state["polkit_policy"],
            sse_ping_interval=sse_ping_interval,
            sse_poll_interval=sse_poll_interval,
            sse_notify_interval=sse_notify_interval,
        )
        ctx = server.tls_context(self.cert_path, self.cfg / "identity.pem")
        self.listener = server.Listener("127.0.0.1", 0, self.app, ctx)
        self.port = self.listener.server_address[1]
        self.thread = threading.Thread(target=self.listener.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True)
        self.thread.start()
        test.addCleanup(self._close)

    def _close(self) -> None:
        self.listener.shutdown()
        self.listener.server_close()

    def bus_gate(self) -> tuple[bool, str]:
        s = self.state
        return core.phone_prompts_gate(
            self.devices.list(),
            s["enabled"],
            policy=lambda: s["policy"],
            polkit_policy=lambda: s["polkit_policy"],
            locked=lambda: s["locked"],
            prefs=s["prefs"],
            locked_policy=lambda: s["locked_policy"],
        )

    def pair_phone(self, name: str = "Native Phone", *, allow_polkit: bool = True) -> standin_phone.Phone:
        tok, _ = core.new_pairing(self.run)
        qr = f"https://127.0.0.1:{self.port}/pair#t={tok}&k={core.fingerprint(self.app.id_pub)}"
        phone = standin_phone.Phone()
        phone.pair(qr, name=name, password=LOGIN_PW)
        if allow_polkit:
            self.devices.set_polkit(True, phone.device)
        return phone

    def write_desk_card(self, nonce: str = "d" * 32, **kw: Any) -> dict[str, Any]:
        req = {
            "nonce": nonce,
            "summary": "Approve test action",
            "reason": "Testing live SSE push",
            "pid": os.getpid(),
            "deadline": time.time() + 60,
            **kw,
        }
        self.req.write_text(json.dumps(req))
        self.resp.unlink(missing_ok=True)
        self.app.events.wake()
        return req


class _SseStreamClient:
    """Minimal TLS SSE reader for a paired standin_phone.Phone."""

    def __init__(self, phone: standin_phone.Phone, *, extra_headers: dict[str, str] | None = None, auth: bool = True) -> None:
        self.phone = phone
        if auth and not phone.session:
            phone.hello()
        u = urllib.parse.urlparse(phone.base)
        self.nonce = core.b64u(os.urandom(16))
        ts = str(int(time.time()))
        headers: dict[str, str] = {"Accept": "text/event-stream"}
        if auth:
            sig = core.sign(phone.key, core.request_message("GET", "/api/events", ts, self.nonce, b"", phone.session))
            headers.update(
                {
                    "Authorization": "Bearer " + phone.session,
                    "X-Device": phone.device,
                    "X-Ts": ts,
                    "X-Nonce": self.nonce,
                    "X-Sig": core.b64u(sig),
                }
            )
        if extra_headers:
            headers.update(extra_headers)
        self.conn = phone._conn(u.hostname or "127.0.0.1", u.port or 443)
        self.conn.putrequest("GET", "/api/events")
        for k, v in headers.items():
            self.conn.putheader(k, v)
        self.conn.endheaders()
        self.sock = self.conn.sock
        self.resp = self.conn.getresponse()
        self.status = self.resp.status
        self.headers = {k.lower(): v for k, v in self.resp.getheaders()}

    def read_event(self, timeout: float = 3.0) -> tuple[str, dict[str, Any], str] | None:
        """Read one SSE frame -> (event_name, parsed_json_data, id_str), or None on EOF."""
        self.sock.settimeout(timeout)
        ev_name = ""
        ev_id = ""
        data_lines: list[str] = []
        while True:
            raw = self.resp.fp.readline()
            if not raw:
                return None
            line = raw.decode("utf-8").rstrip("\r\n")
            if line == "":
                if ev_name and data_lines:
                    return ev_name, json.loads("\n".join(data_lines)), ev_id
                continue
            if line.startswith("id:"):
                ev_id = line[3:].strip()
            elif line.startswith("event:"):
                ev_name = line[6:].strip()
            elif line.startswith("data:"):
                data_lines.append(line[5:].lstrip())

    def read_until(self, want_event: str, timeout: float = 3.0) -> tuple[str, dict[str, Any], str]:
        deadline = time.monotonic() + timeout
        seen: list[str] = []
        while True:
            left = deadline - time.monotonic()
            if left <= 0:
                raise AssertionError(f"Timed out waiting for SSE event {want_event!r}; saw {seen}")
            ev = self.read_event(timeout=left)
            if ev is None:
                raise AssertionError(f"SSE stream closed before {want_event!r}; saw {seen}")
            seen.append(ev[0])
            if ev[0] == want_event:
                return ev

    def close(self) -> None:
        try:
            self.resp.close()
        except Exception:
            pass
        try:
            self.sock.close()
        except Exception:
            pass
        try:
            self.conn.close()
        except Exception:
            pass


class NativeInfoTests(unittest.TestCase):
    def test_native_info_requires_authentication(self):
        env = _LiveEnv(self)
        ph = env.pair_phone()
        st, _, _ = ph.raw("GET", "/api/native-info")
        self.assertEqual(st, 401)
        st, _, _ = ph.raw("GET", "/api/native-info", headers={"Authorization": "Bearer bogus"})
        self.assertEqual(st, 401)

    def test_native_info_returns_tls_pins_kinds_and_polkit_lock_state(self):
        env = _LiveEnv(self)
        ph = env.pair_phone(allow_polkit=False)

        cert = x509.load_pem_x509_certificate(env.cert_path.read_bytes())
        expected_cert_sha = hashlib.sha256(cert.public_bytes(serialization.Encoding.DER)).hexdigest()
        expected_spki = hashlib.sha256(
            cert.public_key().public_bytes(serialization.Encoding.DER, serialization.PublicFormat.SubjectPublicKeyInfo)
        ).digest()

        st, info = ph.call("GET", "/api/native-info")
        self.assertEqual(st, 200)
        self.assertEqual(info["protocol_version"], 1)
        self.assertEqual(info["device_id"], ph.device)
        self.assertEqual(info["identity_fingerprint"], core.fingerprint(env.app.id_pub))
        self.assertEqual(info["tls_cert_sha256"], expected_cert_sha)
        self.assertEqual(info["tls_spki_sha256"], expected_spki.hex())
        self.assertEqual(info["tls_spki_pin"], "sha256/" + base64.b64encode(expected_spki).decode())
        self.assertEqual(info["sse_path"], "/api/events")
        self.assertEqual(
            info["supported_card_kinds"],
            ["approval", "access", "password", "system-auth", "usb-auth", "os-permission"],
        )
        self.assertFalse(info["polkit_enabled"])
        self.assertFalse(info["prompts_active"])
        self.assertFalse(info["screen_locked"])
        self.assertTrue(info["allow_while_locked"])

        # Enable polkit for this phone and lock screen with allow_while_locked=True -> still active
        env.devices.set_polkit(True, ph.device)
        env.state["locked"] = True
        st, info2 = ph.call("GET", "/api/native-info")
        self.assertEqual(st, 200)
        self.assertTrue(info2["polkit_enabled"])
        self.assertTrue(info2["prompts_active"])
        self.assertTrue(info2["screen_locked"])

        # Turn off allow_while_locked while locked -> prompts_active becomes False
        env.state["prefs"] = {"allow_while_locked": False}
        st, info3 = ph.call("GET", "/api/native-info")
        self.assertEqual(st, 200)
        self.assertFalse(info3["prompts_active"])
        self.assertFalse(info3["allow_while_locked"])


class SseEventsTests(unittest.TestCase):
    def test_events_rejects_unauthenticated_bad_sig_and_policy_off(self):
        env = _LiveEnv(self)
        ph = env.pair_phone()

        # Unauthenticated
        s1 = _SseStreamClient(ph, auth=False)
        self.addCleanup(s1.close)
        self.assertEqual(s1.status, 401)
        s1.close()

        # Tampered signature
        s2 = _SseStreamClient(ph, extra_headers={"X-Sig": core.b64u(b"\x00" * 64)})
        self.addCleanup(s2.close)
        self.assertEqual(s2.status, 401)
        s2.close()

        # Companion turned off / org policy off
        env.state["enabled"] = False
        env.app._gate = (0.0, False, "")
        s3 = _SseStreamClient(ph)
        self.addCleanup(s3.close)
        self.assertEqual(s3.status, 403)
        s3.close()

    def test_events_live_bus_and_desk_card_push_and_cleared(self):
        env = _LiveEnv(self)
        ph = env.pair_phone(allow_polkit=True)
        stream = _SseStreamClient(ph)
        self.addCleanup(stream.close)

        self.assertEqual(stream.status, 200)
        self.assertIn("text/event-stream", stream.headers.get("content-type", ""))
        srv_sig = core.unb64u(stream.headers.get("x-srv-sig", ""))
        self.assertTrue(
            core.verify_sig(ph.srv_pub, core.response_message(stream.nonce, 200, b"text/event-stream"), srv_sig),
            "SSE handshake X-Srv-Sig must verify against the laptop's pinned identity key",
        )

        ev, data, _ = stream.read_event(timeout=2.0)
        self.assertEqual(ev, "hello")
        self.assertEqual(data["device"], ph.device)
        self.assertTrue(data["polkit"])

        # Instant push when a polkit/sudo system-auth prompt arrives on PermissionBus
        conn = _FakeBusConn()
        t0 = time.monotonic()
        ok, why = env.app.bus.post(
            conn,
            {
                "id": "polkit_live_0001",
                "kind": "system-auth",
                "summary": "Install security updates",
                "action_id": "org.freedesktop.packagekit.package-install",
                "program": "pkexec",
                "account": "tester",
            },
        )
        self.assertTrue(ok, why)
        ev, data, _ = stream.read_until("card", timeout=2.0)
        elapsed = time.monotonic() - t0
        self.assertLess(elapsed, 1.0, "Bus card should push immediately without polling delay")
        self.assertEqual(data["card"]["id"], "polkit_live_0001")
        self.assertEqual(data["card"]["kind"], "system-auth")
        self.assertEqual(data["card"]["program"], "pkexec")

        # Instant cleared event when requester withdraws prompt
        env.app.bus.withdraw(conn)
        ev, data, _ = stream.read_until("cleared", timeout=2.0)
        self.assertEqual(data["id"], "polkit_live_0001")

        # USB prompt pushed and answered via POST /api/answer -> triggers cleared
        ok, why = env.app.bus.post(
            conn,
            {
                "id": "usb_live_0002",
                "kind": "usb-auth",
                "summary": "Allow USB drive?",
                "allow_label": "Allow",
                "deny_label": "Block",
            },
        )
        self.assertTrue(ok, why)
        _, card_ev, _ = stream.read_until("card", timeout=2.0)
        self.assertEqual(card_ev["card"]["kind"], "usb-auth")
        st, ans = ph.answer(card_ev["card"], "approve")
        self.assertEqual(st, 200, ans)
        _, clr_ev, _ = stream.read_until("cleared", timeout=2.0)
        self.assertEqual(clr_ev["id"], "usb_live_0002")

        # Desk approval card pushed and cleared upon answer
        env.write_desk_card(nonce="deskcard0123456789abcdef01234567")
        _, d_ev, _ = stream.read_until("card", timeout=2.0)
        self.assertEqual(d_ev["card"]["id"], "deskcard0123456789abcdef01234567")
        st, _ = ph.answer(d_ev["card"], "deny")
        self.assertEqual(st, 200)
        env.req.unlink(missing_ok=True)
        env.app.events.wake()
        _, d_clr, _ = stream.read_until("cleared", timeout=2.0)
        self.assertEqual(d_clr["id"], "deskcard0123456789abcdef01234567")

    def test_events_respects_polkit_switch_and_lock_screen_policy(self):
        env = _LiveEnv(self)
        ph_no_polkit = env.pair_phone(name="Restricted Phone", allow_polkit=False)
        ph_polkit = env.pair_phone(name="Admin Phone", allow_polkit=True)

        s_no = _SseStreamClient(ph_no_polkit)
        s_yes = _SseStreamClient(ph_polkit)
        self.addCleanup(s_no.close)
        self.addCleanup(s_yes.close)

        self.assertEqual(s_no.read_until("hello", timeout=2.0)[0], "hello")
        self.assertEqual(s_yes.read_until("hello", timeout=2.0)[0], "hello")

        conn = _FakeBusConn()
        ok, why = env.app.bus.post(
            conn,
            {"id": "sudo_lock_0003", "kind": "system-auth", "summary": "sudo apt update", "program": "sudo", "account": "tester"},
        )
        self.assertTrue(ok, why)

        # Admin phone receives it immediately
        _, ev_yes, _ = s_yes.read_until("card", timeout=2.0)
        self.assertEqual(ev_yes["card"]["id"], "sudo_lock_0003")

        # Restricted phone (allow_polkit=False) must NOT receive the system-auth card
        with self.assertRaises((socket.timeout, TimeoutError)):
            while True:
                ev = s_no.read_event(timeout=0.25)
                if ev is None:
                    break
                self.assertNotEqual(ev[0], "card", "Device without allow_polkit must not receive system-auth cards")

        # Now lock screen with allow_while_locked=False -> admin phone gets immediate cleared!
        env.state["prefs"] = {"allow_while_locked": False}
        env.state["locked"] = True
        env.app.events.wake()
        _, clr, _ = s_yes.read_until("cleared", timeout=2.0)
        self.assertEqual(clr["id"], "sudo_lock_0003")

    def test_events_pushes_notifications_and_ping_and_cleans_up_on_disconnect(self):
        env = _LiveEnv(self, sse_ping_interval=0.2, sse_poll_interval=0.02, sse_notify_interval=0.05)
        ph = env.pair_phone(allow_polkit=True)
        stream = _SseStreamClient(ph)

        self.assertEqual(stream.read_until("hello", timeout=2.0)[0], "hello")
        self.assertGreaterEqual(env.app.events.active_count(), 1)

        # Initial redacted notification arrives
        _, n1, _ = stream.read_until("notification", timeout=2.0)
        self.assertEqual(len(n1["items"]), 1)
        self.assertNotIn("alice@example.com", n1["items"][0]["title"])
        self.assertNotIn("abcdef1234567890", n1["items"][0]["body"])

        # Appending a new notification pushes an updated notification event
        env.rows.append({"id": 2, "app": "Obuntu Updates", "summary": "Kernel update ready", "body": "Reboot later", "urgency": 1, "on_screen": True})
        env.app.events.wake()
        _, n2, _ = stream.read_until("notification", timeout=2.0)
        self.assertEqual(len(n2["items"]), 2)

        # Ping heartbeat arrives
        _, ping, _ = stream.read_until("ping", timeout=2.0)
        self.assertIn("ts", ping)

        # Disconnect cleans up subscriber count cleanly
        stream.close()
        deadline = time.monotonic() + 2.0
        while time.monotonic() < deadline and env.app.events.active_count() > 0:
            time.sleep(0.03)
        self.assertEqual(env.app.events.active_count(), 0, "Disconnecting SSE client must unregister subscriber")

    def test_events_unpair_terminates_stream_and_replay_nonce_is_rejected(self):
        env = _LiveEnv(self)
        ph = env.pair_phone(allow_polkit=True)
        ph.hello()

        # Replaying the exact same signed /api/events nonce must fail with 401
        fixed_nonce = core.b64u(os.urandom(16))
        ts = str(int(time.time()))
        sig = core.b64u(core.sign(ph.key, core.request_message("GET", "/api/events", ts, fixed_nonce, b"", ph.session)))
        replay_hdrs = {
            "Authorization": "Bearer " + ph.session,
            "X-Device": ph.device,
            "X-Ts": ts,
            "X-Nonce": fixed_nonce,
            "X-Sig": sig,
        }
        s1 = _SseStreamClient(ph, auth=False, extra_headers=replay_hdrs)
        self.addCleanup(s1.close)
        self.assertEqual(s1.status, 200)
        self.assertEqual(s1.read_until("hello", timeout=2.0)[0], "hello")

        s_replay = _SseStreamClient(ph, auth=False, extra_headers=replay_hdrs)
        self.addCleanup(s_replay.close)
        self.assertEqual(s_replay.status, 401)
        s_replay.close()

        # Unpairing terminates the active SSE stream cleanly
        st, _ = ph.call("POST", "/api/unpair", {})
        self.assertEqual(st, 200)
        deadline = time.monotonic() + 2.0
        while time.monotonic() < deadline and env.app.events.active_count() > 0:
            time.sleep(0.03)
        self.assertEqual(env.app.events.active_count(), 0)
        s1.close()

    def test_existing_cards_and_pwa_routes_remain_backwards_compatible(self):
        env = _LiveEnv(self)
        ph = env.pair_phone()
        st, _, html_body = ph.raw("GET", "/")
        self.assertEqual(st, 200)
        self.assertIn(b"Obuntu", html_body)

        st, _, js_body = ph.raw("GET", "/crypto.js")
        self.assertEqual(st, 200)
        self.assertIn(b"obuntu-phone/pw/v1|", js_body)

        self.assertIsNone(ph.card())
        env.write_desk_card(nonce="compat0123456789abcdef0123456789")
        c = ph.card()
        self.assertIsNotNone(c)
        self.assertEqual(c["id"], "compat0123456789abcdef0123456789")


class TestVectorsCryptoTests(unittest.TestCase):
    def test_post_quantum_vector_matches_core_py(self):
        from companion import mlkem
        if not mlkem.available():
            self.skipTest("this OpenSSL has no ML-KEM-768")
        v = json.loads((MOBILE_ROOT / "test-vectors.json").read_text(encoding="utf-8"))
        pq = v["post_quantum_password"]
        enc_priv = ec.derive_private_key(int(v["keys"]["enc"]["private_scalar_hex"], 16), ec.SECP256R1())
        id_pub = core.unb64u(v["keys"]["identity"]["public_raw_b64u"])
        kem_pub = core.unb64u(pq["mlkem768_public_b64u"])
        priv = core.unb64u(pq["mlkem768_private_b64u"])
        self.assertEqual(mlkem.public_from_private(priv), kem_pub)
        self.assertTrue(core.verify_sig(id_pub, core.kem_message(kem_pub), core.unb64u(pq["kem_sig_b64u"])))
        self.assertEqual(mlkem.decapsulate(priv, core.unb64u(pq["mlkem_ct_b64u"])).hex(), pq["mlkem_shared_hex"])
        keys = core.EncKeys(enc_priv, priv)
        blob = core.unb64u(pq["blob_b64u"])
        self.assertEqual(bytes(core.decrypt_password(keys, blob, pq["aad"], require_pq=True)), pq["password_utf8"].encode())
        self.assertEqual(v["constants"]["pw_hkdf_info_prefix_pq"], core.PW_INFO_PQ.decode())
        self.assertEqual(v["constants"]["pq_blob_tag"], core.PQ_TAG)

    def test_vectors_match_core_py_ecdsa_and_ecdh_hkdf_aesgcm(self):
        vec_path = MOBILE_ROOT / "test-vectors.json"
        self.assertTrue(vec_path.is_file(), f"Missing {vec_path}")
        v = json.loads(vec_path.read_text(encoding="utf-8"))

        id_priv = ec.derive_private_key(int(v["keys"]["identity"]["private_scalar_hex"], 16), ec.SECP256R1())
        enc_priv = ec.derive_private_key(int(v["keys"]["enc"]["private_scalar_hex"], 16), ec.SECP256R1())
        dev_priv = ec.derive_private_key(int(v["keys"]["device"]["private_scalar_hex"], 16), ec.SECP256R1())

        id_pub = core.pub_raw(id_priv)
        enc_pub = core.pub_raw(enc_priv)
        dev_pub = core.pub_raw(dev_priv)

        self.assertEqual(core.b64u(id_pub), v["keys"]["identity"]["public_raw_b64u"])
        self.assertEqual(core.b64u(enc_pub), v["keys"]["enc"]["public_raw_b64u"])
        self.assertEqual(core.b64u(dev_pub), v["keys"]["device"]["public_raw_b64u"])
        self.assertEqual(core.fingerprint(id_pub), v["keys"]["identity"]["fingerprint"])

        # TLS SPKI pin matches identity public key SPKI DER
        spki_der = id_priv.public_key().public_bytes(serialization.Encoding.DER, serialization.PublicFormat.SubjectPublicKeyInfo)
        self.assertEqual(spki_der.hex(), v["keys"]["identity"]["spki_der_hex"])
        spki_digest = hashlib.sha256(spki_der).digest()
        self.assertEqual(spki_digest.hex(), v["keys"]["identity"]["tls_spki_sha256_hex"])
        self.assertEqual("sha256/" + base64.b64encode(spki_digest).decode(), v["keys"]["identity"]["tls_spki_pin"])

        # enc_sig verifies
        self.assertTrue(core.verify_sig(id_pub, core.enc_message(enc_pub), core.unb64u(v["keys"]["enc"]["enc_sig_b64u"])))

        # Pairing message signature + AAD-bound password decryption round-trip
        p = v["pairing"]
        pair_msg = core.pair_message(p["token"], p["name"], p["nonce"])
        self.assertEqual(pair_msg.decode("utf-8"), p["pair_message_utf8"])
        self.assertTrue(core.verify_sig(dev_pub, pair_msg, core.unb64u(p["pair_sig_b64u"])))
        pair_bind = core.pair_bind(p["token"], p["nonce"])
        self.assertEqual(pair_bind, p["pair_bind"])
        opened_pair = core.decrypt_password(enc_priv, core.unb64u(p["pw_blob_b64u"]), pair_bind)
        self.assertIsNotNone(opened_pair)
        self.assertEqual(bytes(opened_pair), p["password_utf8"].encode("utf-8"))
        self.assertIsNone(core.decrypt_password(enc_priv, core.unb64u(p["pw_blob_b64u"]), pair_bind + "wrong"))

        # Signed request and response verification
        sr = v["signed_request_response"]
        req_msg = core.request_message(sr["method"], sr["path"], sr["ts"], sr["nonce"], sr["body_utf8"].encode("utf-8"), sr["session"])
        self.assertEqual(req_msg.decode("utf-8"), sr["request_message_utf8"])
        self.assertTrue(core.verify_sig(dev_pub, req_msg, core.unb64u(sr["request_sig_b64u"])))
        resp_msg = core.response_message(sr["nonce"], sr["response_status"], sr["response_body_utf8"].encode("utf-8"))
        self.assertEqual(resp_msg.decode("utf-8"), sr["response_message_utf8"])
        self.assertTrue(core.verify_sig(id_pub, resp_msg, core.unb64u(sr["response_sig_b64u"])))

        # system-auth polkit/sudo password: bind_id + ECDH + HKDF + AES-GCM AAD round-trip
        sa = v["system_auth_password"]
        bid = core.bind_id(sa["card_nonce"], sa["action_id"], sa["polkit_cookie"])
        self.assertEqual(bid, sa["bind_id"])
        opened_root = core.decrypt_password(enc_priv, core.unb64u(sa["ct_b64u"]), bid)
        self.assertIsNotNone(opened_root)
        self.assertEqual(bytes(opened_root), sa["password_utf8"].encode("utf-8"))
        # Tampering any part of bind_id fails AAD verification
        bad_bid = core.bind_id(sa["card_nonce"], sa["action_id"], sa["polkit_cookie"] + "tampered")
        self.assertIsNone(core.decrypt_password(enc_priv, core.unb64u(sa["ct_b64u"]), bad_bid))

        # SSE handshake signature + frame parsing
        sse = v["sse"]
        sse_msg = core.response_message(sse["handshake_nonce"], 200, b"text/event-stream")
        self.assertEqual(sse_msg.decode("utf-8"), sse["handshake_message_utf8"])
        self.assertTrue(core.verify_sig(id_pub, sse_msg, core.unb64u(sse["handshake_sig_b64u"])))
        for ev_name in ("hello", "card", "cleared", "notification", "ping"):
            frame = sse["frames"][ev_name]
            self.assertIn(f"event: {ev_name}\n", frame)
            data_line = next(ln for ln in frame.splitlines() if ln.startswith("data:"))
            parsed = json.loads(data_line[5:].strip())
            self.assertIsInstance(parsed, dict)

    def test_vectors_cross_verify_with_webcrypto_js(self):
        if not shutil.which("node"):
            self.skipTest("node not installed")
        script = """
        const fs = require('node:fs');
        const C = require(process.argv[1]);
        const v = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
        const te = new TextEncoder();
        (async () => {
          const idPub = C.unb64u(v.keys.identity.public_raw_b64u);
          const encPub = C.unb64u(v.keys.enc.public_raw_b64u);
          const devPub = C.unb64u(v.keys.device.public_raw_b64u);
          if ((await C.fingerprint(idPub)) !== v.keys.identity.fingerprint) process.exit(2);
          if (!(await C.verify(idPub, C.encMessage(encPub), C.unb64u(v.keys.enc.enc_sig_b64u)))) process.exit(3);
          const sr = v.signed_request_response;
          const rm = await C.reqMessage(sr.method, sr.path, sr.ts, sr.nonce, te.encode(sr.body_utf8), sr.session);
          if (!(await C.verify(devPub, rm, C.unb64u(sr.request_sig_b64u)))) process.exit(4);
          const sm = await C.respMessage(sr.nonce, sr.response_status, te.encode(sr.response_body_utf8));
          if (!(await C.verify(idPub, sm, C.unb64u(sr.response_sig_b64u)))) process.exit(5);
        })().catch((e) => { console.error(e); process.exit(1); });
        """
        r = subprocess.run(
            ["node", "-e", script, str(WEB / "crypto.js"), str(MOBILE_ROOT / "test-vectors.json")],
            capture_output=True,
            text=True,
            timeout=15,
        )
        self.assertEqual(r.returncode, 0, r.stderr)


def _check_balanced_delimiters(source: str) -> tuple[bool, str]:
    """Basic syntax sanity check for Kotlin/Swift files: verifies balanced (), {}, [] outside strings/comments."""
    stack: list[tuple[str, int]] = []
    pairs = {")": "(", "}": "{", "]": "["}
    opens = set(pairs.values())
    i, n, line = 0, len(source), 1
    while i < n:
        ch = source[i]
        nxt = source[i + 1] if i + 1 < n else ""
        if ch == "\n":
            line += 1
            i += 1
            continue
        if ch == "/" and nxt == "/":
            i = source.find("\n", i)
            if i == -1:
                break
            continue
        if ch == "/" and nxt == "*":
            end = source.find("*/", i + 2)
            if end == -1:
                return False, f"Unterminated block comment at line {line}"
            line += source[i:end + 2].count("\n")
            i = end + 2
            continue
        if ch == '"' and source[i:i + 3] == '"""':
            end = source.find('"""', i + 3)
            if end == -1:
                return False, f"Unterminated triple-quoted string at line {line}"
            line += source[i:end + 3].count("\n")
            i = end + 3
            continue
        if ch == '"':
            i += 1
            while i < n:
                if source[i] == "\\":
                    i += 2
                    continue
                if source[i] == '"':
                    i += 1
                    break
                if source[i] == "\n":
                    line += 1
                i += 1
            continue
        if ch == "'" and i + 2 < n:
            # Kotlin char literal ('a', '\u0000', '\n')
            j = i + 1
            if source[j] == "\\":
                j = source.find("'", j + 2)
                if j != -1 and j - i <= 8:
                    i = j + 1
                    continue
            elif source[i + 2] == "'":
                i += 3
                continue
        if ch in opens:
            stack.append((ch, line))
        elif ch in pairs:
            if not stack or stack[-1][0] != pairs[ch]:
                return False, f"Unmatched {ch!r} at line {line}"
            stack.pop()
        i += 1
    if stack:
        return False, f"Unclosed {stack[-1][0]!r} opened at line {stack[-1][1]}"
    return True, ""


class NativeProjectStructureTests(unittest.TestCase):
    ANDROID_FILES = [
        "android/settings.gradle.kts",
        "android/build.gradle.kts",
        "android/gradle.properties",
        "android/app/build.gradle.kts",
        "android/app/src/main/AndroidManifest.xml",
        "android/app/src/main/res/values/strings.xml",
        "android/app/src/main/res/values/themes.xml",
        "android/app/src/main/res/xml/network_security_config.xml",
        "android/app/src/main/java/dev/obuntu/companion/crypto/ObuntuCrypto.kt",
        "android/app/src/main/java/dev/obuntu/companion/model/Models.kt",
        "android/app/src/main/java/dev/obuntu/companion/net/PinnedTlsClient.kt",
        "android/app/src/main/java/dev/obuntu/companion/net/CompanionApi.kt",
        "android/app/src/main/java/dev/obuntu/companion/security/BiometricGate.kt",
        "android/app/src/main/java/dev/obuntu/companion/security/DeviceStore.kt",
        "android/app/src/main/java/dev/obuntu/companion/service/CompanionEventService.kt",
        "android/app/src/main/java/dev/obuntu/companion/service/PromptActionReceiver.kt",
        "android/app/src/main/java/dev/obuntu/companion/ui/Theme.kt",
        "android/app/src/main/java/dev/obuntu/companion/ui/PairingScreen.kt",
        "android/app/src/main/java/dev/obuntu/companion/ui/PromptsScreen.kt",
        "android/app/src/main/java/dev/obuntu/companion/ui/NotificationsScreen.kt",
        "android/app/src/main/java/dev/obuntu/companion/ui/DevicesSettingsScreen.kt",
        "android/app/src/main/java/dev/obuntu/companion/ui/MainActivity.kt",
        "android/app/src/test/java/dev/obuntu/companion/ObuntuCryptoTest.kt",
    ]

    IOS_FILES = [
        "ios/project.yml",
        "ios/Package.swift",
        "ios/Sources/ObuntuCompanion/Crypto/ObuntuCrypto.swift",
        "ios/Sources/ObuntuCompanion/Models/Models.swift",
        "ios/Sources/ObuntuCompanion/Networking/PinnedSessionDelegate.swift",
        "ios/Sources/ObuntuCompanion/Networking/CompanionClient.swift",
        "ios/Sources/ObuntuCompanion/Security/BiometricGate.swift",
        "ios/Sources/ObuntuCompanion/Security/KeychainStore.swift",
        "ios/Sources/ObuntuCompanion/App/ObuntuCompanionApp.swift",
        "ios/Sources/ObuntuCompanion/Views/ContentView.swift",
        "ios/Sources/ObuntuCompanion/Views/PairingView.swift",
        "ios/Sources/ObuntuCompanion/Views/PromptsView.swift",
        "ios/Sources/ObuntuCompanion/Views/NotificationsView.swift",
        "ios/Sources/ObuntuCompanion/Views/SettingsView.swift",
        "ios/Tests/ObuntuCompanionTests/ObuntuCryptoTests.swift",
    ]

    def test_all_project_files_exist_and_pass_syntax_checks(self):
        for rel in ["PROTOCOL.md", "README.md", "test-vectors.json", *self.ANDROID_FILES, *self.IOS_FILES]:
            p = MOBILE_ROOT / rel
            self.assertTrue(p.is_file(), f"Expected native companion file missing: {rel}")
            text = p.read_text(encoding="utf-8")
            self.assertGreater(len(text.strip()), 20, f"File unexpectedly empty: {rel}")
            if p.suffix in (".kt", ".swift"):
                ok, err = _check_balanced_delimiters(text)
                self.assertTrue(ok, f"Syntax delimiter error in {rel}: {err}")
            elif p.suffix == ".xml":
                ET.fromstring(text)

    def test_android_and_ios_implement_required_protocol_and_security_hooks(self):
        kt_crypto = (MOBILE_ROOT / "android/app/src/main/java/dev/obuntu/companion/crypto/ObuntuCrypto.kt").read_text()
        kt_api = (MOBILE_ROOT / "android/app/src/main/java/dev/obuntu/companion/net/CompanionApi.kt").read_text()
        kt_svc = (MOBILE_ROOT / "android/app/src/main/java/dev/obuntu/companion/service/CompanionEventService.kt").read_text()
        kt_bio = (MOBILE_ROOT / "android/app/src/main/java/dev/obuntu/companion/security/BiometricGate.kt").read_text()
        kt_tls = (MOBILE_ROOT / "android/app/src/main/java/dev/obuntu/companion/net/PinnedTlsClient.kt").read_text()

        self.assertIn("obuntu-phone/pw/v1|", kt_crypto)
        self.assertIn("AES/GCM/NoPadding", kt_crypto)
        self.assertIn("AndroidKeyStore", kt_crypto)
        self.assertIn("/api/events", kt_api)
        self.assertIn("/api/native-info", kt_api)
        self.assertIn("X-Srv-Sig", kt_api)
        self.assertIn("obuntu_prompts", kt_svc)
        self.assertIn("BiometricPrompt", kt_bio)
        self.assertIn("X509TrustManager", kt_tls)

        sw_crypto = (MOBILE_ROOT / "ios/Sources/ObuntuCompanion/Crypto/ObuntuCrypto.swift").read_text()
        sw_tls = (MOBILE_ROOT / "ios/Sources/ObuntuCompanion/Networking/PinnedSessionDelegate.swift").read_text()
        sw_cli = (MOBILE_ROOT / "ios/Sources/ObuntuCompanion/Networking/CompanionClient.swift").read_text()
        sw_bio = (MOBILE_ROOT / "ios/Sources/ObuntuCompanion/Security/BiometricGate.swift").read_text()

        self.assertIn("import CryptoKit", sw_crypto)
        self.assertIn("obuntu-phone/pw/v1|", sw_crypto)
        self.assertIn("AES.GCM.seal", sw_crypto)
        self.assertIn("URLSessionDelegate", sw_tls)
        self.assertIn("SecTrustCopyCertificateChain", sw_tls)
        self.assertIn("/api/events", sw_cli)
        self.assertIn("/api/native-info", sw_cli)
        self.assertIn("UNUserNotificationCenter", sw_cli)
        self.assertIn("X-Srv-Sig", sw_cli)
        self.assertIn("LAContext", sw_bio)

        # Ensure no personal paths or leaked environment info in mobile/
        for p in MOBILE_ROOT.rglob("*"):
            if {".gradle", ".kotlin", "build"} & set(p.relative_to(MOBILE_ROOT).parts):
                continue            # a local build's output, never in git
            if p.is_file():
                body = p.read_text(encoding="utf-8", errors="ignore")
                self.assertNotRegex(body, r"/home/[a-zA-Z0-9_-]+", f"Personal home path found in {p}")


if __name__ == "__main__":
    unittest.main()
