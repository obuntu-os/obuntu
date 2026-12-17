#!/usr/bin/env python3
"""Phone companion: pairing, signatures, replay, rate limits, interface binding, redaction, policy, card answering,
the password path, and a real HTTPS server driven by a stand-in phone (Python) and by the web app's own crypto/protocol
code (Node). No desktop, no real network (loopback only, test mode), no real card files (a temp dir).

    cd overlay/usr/local/lib/obuntu && python3 -m unittest -q companion.companion_tests
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import importlib.machinery
import io
import json
import os
import pathlib
import shutil
import subprocess
import tempfile
import threading
import time
import unittest
from contextlib import redirect_stderr, redirect_stdout
from unittest import mock

sys = _sys
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from companion import cards, core, server, standin_phone  # noqa: E402

LIB = pathlib.Path(__file__).resolve().parents[1]
WEB = LIB.parents[2] / "share" / "obuntu" / "phone"
BIN = LIB.parents[1] / "bin" / "obuntu-phone"
SECRET = "Zq9!correct-horse-" + os.urandom(6).hex()


def on_cfg() -> dict:
    return {"enabled": True, "interfaces": [], "port": core.DEFAULT_PORT}


class Env:
    """A fresh private config/run dir, a fake desk (card files in a temp dir, fake broker and notifier)."""

    def __init__(self, test: unittest.TestCase, *, enabled=True, policy=(True, ""), clock=None) -> None:
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="phone-"))
        test.addCleanup(shutil.rmtree, self.tmp, True)
        self.cfg = self.tmp / "cfg"; self.cfg.mkdir(mode=0o700)
        self.run = self.tmp / "run"; self.run.mkdir(mode=0o700)
        self.req, self.resp = self.tmp / "confirm.req.json", self.tmp / "confirm.resp.json"
        self.broker: list[tuple[str, str]] = []
        self.broker_ok = True
        self.announced: list[tuple[str, str]] = []
        self.audit: list[dict] = []
        self.rows = [{"id": 3, "app": "Mail", "summary": "Mail from bob@example.com", "body": "Your code is token=abc123def456ghi from 10.1.2.3", "urgency": 1, "on_screen": True}]
        self.state = {"enabled": enabled, "policy": policy}
        self.desk = cards.Desk(req_path=self.req, resp_path=self.resp, broker_submit=self._submit,
                               notifier=lambda t, b: self.announced.append((t, b)), audit=self.audit.append,
                               notify_rows=lambda: self.rows)
        kw = {"clock": clock} if clock else {}
        self.devices = core.Devices(self.cfg / "devices.json")
        self.app = server.App(devices=self.devices, identity=core.load_or_create_key(self.cfg / "identity.pem"),
                              enc_key=core.load_or_create_key(self.cfg / "enc.pem"), desk=self.desk,
                              config=lambda: {"enabled": self.state["enabled"], "interfaces": [], "port": 1},
                              policy=lambda: self.state["policy"], allow_loopback=True, run=self.run, web=WEB, **kw)

    def _submit(self, nonce: str, value: str) -> bool:
        if self.broker_ok:
            self.broker.append((nonce, value))
        return self.broker_ok

    def card(self, nonce="n" * 32, **kw) -> dict:
        req = {"nonce": nonce, "summary": "Send the email to Bob", "reason": "Sending a message", "pid": os.getpid(),
               "deadline": time.time() + 60, **kw}
        self.req.write_text(json.dumps(req))
        self.resp.unlink(missing_ok=True)
        return req

    def qr(self, host="127.0.0.1") -> str:
        tok, _ = core.new_pairing(self.run)
        return f"https://{host}:1/pair#t={tok}&k={core.fingerprint(self.app.id_pub)}"


class Direct(standin_phone.Phone):
    """The stand-in phone, talking to App.handle directly (same signing code, no sockets)."""
    def __init__(self, env: Env, ip="127.0.0.1") -> None:
        super().__init__()
        self.env, self.ip = env, ip

    def _send(self, method, path, headers, body):
        st, h, out = self.env.app.handle(method, path, {k.lower(): v for k, v in headers.items()}, body, self.ip)
        return st, {k.lower(): v for k, v in h.items()}, out


def paired(test: unittest.TestCase, **kw) -> tuple[Env, Direct]:
    env = Env(test, **kw)
    ph = Direct(env)
    ph.pair(env.qr(), "My phone")
    return env, ph


class CoreRules(unittest.TestCase):
    def test_pairing_token_is_one_use_and_expires(self):
        d = pathlib.Path(tempfile.mkdtemp()); self.addCleanup(shutil.rmtree, d, True)
        tok, exp = core.new_pairing(d, now=1000.0)
        self.assertEqual(exp, 1000.0 + core.PAIR_TTL_S)
        self.assertFalse(core.consume_pairing("wrong", d, now=1001))
        self.assertTrue(core.pairing_active(d, now=1001) > 0, "a wrong guess does not use the token up")
        self.assertTrue(core.consume_pairing(tok, d, now=1001))
        self.assertFalse(core.consume_pairing(tok, d, now=1002), "one use only")
        tok2, _ = core.new_pairing(d, now=1000.0)
        self.assertFalse(core.consume_pairing(tok2, d, now=1000.0 + core.PAIR_TTL_S + 1), "expired")
        self.assertEqual(core.pairing_active(d, now=1000.0 + core.PAIR_TTL_S + 1), 0)
        a, _ = core.new_pairing(d, now=1000.0)
        b, _ = core.new_pairing(d, now=1000.0)
        self.assertFalse(core.consume_pairing(a, d, now=1001), "a new QR replaces the old one")
        self.assertTrue(core.consume_pairing(b, d, now=1001))
        self.assertEqual(oct((d / "pairing.json").parent.stat().st_mode & 0o777), oct(0o700))

    def test_signature_binds_method_path_body_session(self):
        k = core.ec.generate_private_key(core.ec.SECP256R1())
        pub = core.pub_raw(k)
        m = core.request_message("POST", "/api/answer", "1700000000", "n" * 22, b'{"a":1}', "sess")
        sig = core.sign(k, m)
        self.assertTrue(core.verify_sig(pub, m, sig))
        for other in (core.request_message("GET", "/api/answer", "1700000000", "n" * 22, b'{"a":1}', "sess"),
                      core.request_message("POST", "/api/cards", "1700000000", "n" * 22, b'{"a":1}', "sess"),
                      core.request_message("POST", "/api/answer", "1700000000", "n" * 22, b'{"a":2}', "sess"),
                      core.request_message("POST", "/api/answer", "1700000000", "n" * 22, b'{"a":1}', "other"),
                      core.request_message("POST", "/api/answer", "1700000001", "n" * 22, b'{"a":1}', "sess")):
            self.assertFalse(core.verify_sig(pub, other, sig))
        self.assertFalse(core.verify_sig(core.pub_raw(core.ec.generate_private_key(core.ec.SECP256R1())), m, sig))
        self.assertFalse(core.verify_sig(pub, m, sig[:-1]))
        self.assertFalse(core.verify_sig(b"x" * 65, m, sig))

    def test_replay_guard(self):
        t = [1000.0]
        g = core.ReplayGuard(lambda: t[0])
        n = "a" * 22
        self.assertTrue(g.check("d1", "1000", n))
        self.assertFalse(g.check("d1", "1000", n), "same nonce twice")
        self.assertTrue(g.check("d2", "1000", n), "nonces are per device")
        self.assertFalse(g.check("d1", "900", "b" * 22), "too old")
        self.assertFalse(g.check("d1", "1100", "c" * 22), "too far ahead")
        self.assertFalse(g.check("d1", "abc", "d" * 22))
        self.assertFalse(g.check("d1", "1000", "short"))
        self.assertFalse(g.check("d1", "1000", "bad nonce with spaces!!"))
        t[0] += 1000
        self.assertFalse(g.check("d1", "1000", n), "an old request stays refused by its timestamp even after the nonce is forgotten")

    def test_sessions_expire_and_are_dropped_with_the_device(self):
        t = [0.0]
        s = core.Sessions(lambda: t[0], ttl=10)
        a, b = s.new("d1"), s.new("d2")
        self.assertEqual(s.device(a), "d1")
        s.drop_device("d1")
        self.assertIsNone(s.device(a))
        t[0] = 11
        self.assertIsNone(s.device(b))
        self.assertIsNone(s.device("nope"))

    def test_rate_limits(self):
        t = [0.0]
        b = core.Buckets(1, 3, lambda: t[0])
        self.assertEqual([b.allow("ip") for _ in range(5)], [True, True, True, False, False])
        self.assertTrue(b.allow("other"))
        t[0] = 2
        self.assertTrue(b.allow("ip"))
        lk = core.Lockout(clock=lambda: t[0])
        for _ in range(4):
            lk.fail("1.2.3.4")
        self.assertFalse(lk.blocked("1.2.3.4"))
        lk.fail("1.2.3.4")
        self.assertTrue(lk.blocked("1.2.3.4"))
        self.assertFalse(lk.blocked("5.6.7.8"))
        t[0] += 61
        self.assertFalse(lk.blocked("1.2.3.4"))

    def test_interface_binding_is_private_only(self):
        ifs = [{"name": "tailscale0", "kind": "tailscale", "addrs": ["100.64.1.2", "fd7a:115c:a1e0::1", "fe80::1"]},
               {"name": "wlan0", "kind": "lan", "addrs": ["192.168.1.9", "203.0.113.5", "0.0.0.0", "::"]},
               {"name": "docker0", "kind": "other", "addrs": ["172.17.0.1"]},
               {"name": "eth9", "kind": "lan", "addrs": ["8.8.8.8", "127.0.0.1"]}]
        self.assertEqual(core.select_binds([], ifs), [("tailscale0", "100.64.1.2"), ("tailscale0", "fd7a:115c:a1e0::1")],
                         "default is Tailscale only, never the LAN, never link-local")
        self.assertEqual(core.select_binds(["wlan0"], ifs), [("wlan0", "192.168.1.9")], "a chosen LAN: its private address only")
        self.assertEqual(core.select_binds(["eth9"], ifs), [], "public and loopback addresses are never bound")
        self.assertEqual(core.select_binds(["eth9"], ifs, allow_loopback=True), [("eth9", "127.0.0.1")])
        self.assertEqual(core.select_binds(["nonexistent"], ifs), [])
        self.assertEqual(core.select_binds([], [i for i in ifs if i["kind"] != "tailscale"]), [], "nothing chosen and no Tailscale: not listening at all")
        for binds in (core.select_binds(n, ifs, True) for n in ([], ["wlan0"], ["eth9"], ["docker0"], ["tailscale0", "wlan0"])):
            self.assertNotIn("0.0.0.0", [a for _, a in binds])
            self.assertNotIn("::", [a for _, a in binds])

    def test_listing_interfaces_parses_ip_json(self):
        sample = json.dumps([{"ifname": "lo", "addr_info": [{"family": "inet", "local": "127.0.0.1"}]},
                             {"ifname": "tailscale0", "addr_info": [{"family": "inet", "local": "100.100.1.1"}]},
                             {"ifname": "wg0", "addr_info": [{"family": "inet", "local": "10.8.0.2"}]},
                             {"ifname": "docker0", "addr_info": [{"family": "inet", "local": "172.17.0.1"}]},
                             {"ifname": "enp3s0", "addr_info": [{"family": "inet", "local": "192.168.5.5"}, {"family": "link"}]}])
        got = {i["name"]: i["kind"] for i in core.list_interfaces(lambda argv: sample)}
        self.assertEqual(got, {"tailscale0": "tailscale", "wg0": "vpn", "docker0": "other", "enp3s0": "lan"})
        self.assertEqual(core.list_interfaces(lambda argv: "not json"), [])

    def test_who_may_connect(self):
        for ok in ("192.168.1.5", "10.0.0.1", "172.16.4.4", "100.64.0.9", "100.127.255.1", "fd7a:115c:a1e0::5", "169.254.1.1", "::ffff:192.168.1.5"):
            self.assertTrue(core.client_allowed(ok), ok)
        for bad in ("8.8.8.8", "203.0.113.9", "100.128.0.1", "127.0.0.1", "0.0.0.0", "::", "224.0.0.1", "2001:db8::1", "not-an-ip", ""):
            self.assertFalse(core.client_allowed(bad), bad)
        self.assertTrue(core.client_allowed("127.0.0.1", allow_loopback=True))

    def test_notifications_are_redacted_like_ask_ai(self):
        rows = [{"id": 1, "app": "Mail", "summary": "From bob@example.com", "body": "password=hunter22 at 10.0.0.7 and Authorization: Bearer abcdefghijklmnop", "urgency": 2},
                "junk", {"id": "x"}]
        out = core.clean_notifications(rows)
        text = json.dumps(out)
        for leak in ("bob@example.com", "hunter22", "10.0.0.7", "abcdefghijklmnop"):
            self.assertNotIn(leak, text)
        self.assertEqual(out[0]["urgency"], 2)
        self.assertEqual(len(core.clean_notifications([{"id": i, "summary": "x"} for i in range(100)])), 30)
        self.assertEqual(core.clean_notifications("nope"), [])
        long = core.clean_notifications([{"id": 1, "summary": "s" * 999, "body": "b" * 999}])[0]
        self.assertLessEqual(len(long["title"]), 160)
        self.assertLessEqual(len(long["body"]), 400)
        with mock.patch.dict(sys.modules, {"ai": None, "ai.explain": None}):
            self.assertNotIn("bob@example.com", core.redact_text("mail bob@example.com"))   # built-in fallback

    def test_password_encryption_is_end_to_end(self):
        k = core.ec.generate_private_key(core.ec.SECP256R1())
        blob = core.encrypt_password(core.pub_raw(k), SECRET.encode(), "card1")
        self.assertNotIn(SECRET.encode(), blob)
        self.assertEqual(bytes(core.decrypt_password(k, blob, "card1")), SECRET.encode())
        self.assertIsNone(core.decrypt_password(k, blob, "card2"), "bound to its card")
        self.assertIsNone(core.decrypt_password(k, blob[:-1] + bytes([blob[-1] ^ 1]), "card1"), "tampering")
        self.assertIsNone(core.decrypt_password(k, blob[:40], "card1"))
        other = core.ec.generate_private_key(core.ec.SECP256R1())
        self.assertIsNone(core.decrypt_password(other, blob, "card1"), "only the computer's own key opens it")

    def test_certificate_keeps_the_pinned_key_and_follows_the_addresses(self):
        d = pathlib.Path(tempfile.mkdtemp()); self.addCleanup(shutil.rmtree, d, True)
        key = core.load_or_create_key(d / "k.pem")
        self.assertEqual(oct((d / "k.pem").stat().st_mode & 0o777), oct(0o600))
        p = core.ensure_cert(key, ["100.64.0.1"], d / "c.pem")
        first = p.read_bytes()
        self.assertEqual(core.ensure_cert(key, ["100.64.0.1"], d / "c.pem").read_bytes(), first, "kept while the addresses match")
        core.ensure_cert(key, ["100.64.0.1", "192.168.1.2"], d / "c.pem")
        cert = core.x509.load_pem_x509_certificate((d / "c.pem").read_bytes())
        sans = {str(i) for i in cert.extensions.get_extension_for_class(core.x509.SubjectAlternativeName).value.get_values_for_type(core.x509.IPAddress)}
        self.assertEqual(sans, {"100.64.0.1", "192.168.1.2"})
        self.assertEqual(core.pub_raw(cert.public_key()), core.pub_raw(key), "same key, so a phone's pin survives")
        self.assertEqual(core.pub_raw(core.load_or_create_key(d / "k.pem")), core.pub_raw(key))

    def test_firewall_rule(self):
        self.assertEqual(core.firewall_argv("allow", "wlan0", 47800, euid=1000),
                         ["pkexec", "ufw", "allow", "in", "on", "wlan0", "to", "any", "port", "47800", "proto", "tcp", "comment", "Obuntu phone companion"])
        self.assertEqual(core.firewall_argv("remove", "wlan0", 47800, euid=0)[:3], ["ufw", "delete", "allow"])
        for bad in ("", "a b", "wlan0;rm", "x" * 16, "../x"):
            self.assertIsNone(core.firewall_argv("allow", bad, 47800, euid=0), bad)
        self.assertIsNone(core.firewall_argv("allow", "wlan0", 80, euid=0))
        self.assertIsNone(core.firewall_argv("open", "wlan0", 47800, euid=0))

    def test_config_survives_garbage(self):
        d = pathlib.Path(tempfile.mkdtemp()); self.addCleanup(shutil.rmtree, d, True)
        p = d / "phone.json"
        self.assertFalse(core.load_config(p)["enabled"], "off by default")
        p.write_text("{not json")
        self.assertFalse(core.load_config(p)["enabled"])
        p.write_text(json.dumps({"enabled": "yes", "port": 80, "interfaces": ["tailscale0", 5]}))
        c = core.load_config(p)
        self.assertEqual((c["enabled"], c["port"], c["interfaces"]), (False, core.DEFAULT_PORT, ["tailscale0"]))
        core.save_config({"enabled": True, "interfaces": ["wlan0"], "port": 50000}, p)
        self.assertEqual(core.load_config(p), {"enabled": True, "interfaces": ["wlan0"], "port": 50000})

    def test_policy_off_wins_and_fails_closed(self):
        from ai import providers as ap
        base = {"computer": {"enabled": True, "allow_phone_companion": True}}
        with mock.patch.object(ap, "load_full_policy", return_value=base):
            self.assertEqual(core.policy_allows(), (True, ""))
        with mock.patch.object(ap, "load_full_policy", return_value={"computer": {"enabled": True, "allow_phone_companion": False}}):
            ok, why = core.policy_allows()
            self.assertFalse(ok)
            self.assertIn("organisation", why)
        with mock.patch.object(ap, "load_full_policy", return_value={"computer": {"enabled": False}}):
            self.assertFalse(core.policy_allows()[0])
        with mock.patch.object(ap, "load_full_policy", side_effect=RuntimeError):
            self.assertFalse(core.policy_allows()[0], "unreadable policy: closed")

    def test_qr_matrix(self):
        art = "##  ##\n  ##  \n######\n"
        self.assertEqual(core.qr_matrix("x", lambda a, d: art), [[1, 0, 1], [0, 1, 0], [1, 1, 1]])
        self.assertEqual(core.qr_matrix("x", lambda a, d: ""), [])
        self.assertEqual(core.qr_matrix("x", lambda a, d: "##\n####\n"), [])
        if shutil.which("qrencode"):
            m = core.qr_matrix("https://100.64.0.1:47800/pair#t=abc&k=def")
            self.assertTrue(len(m) >= 21 and all(len(r) == len(m) for r in m))
            try:
                from PIL import Image
                from pyzbar.pyzbar import decode
            except Exception:
                return
            n = len(m)
            img = Image.new("L", ((n + 8) * 4, (n + 8) * 4), 255)
            for y, row in enumerate(m):
                for x, v in enumerate(row):
                    if v:
                        for dy in range(4):
                            for dx in range(4):
                                img.putpixel(((x + 4) * 4 + dx, (y + 4) * 4 + dy), 0)
            self.assertEqual(decode(img)[0].data.decode(), "https://100.64.0.1:47800/pair#t=abc&k=def")


class AppRules(unittest.TestCase):
    def test_off_means_nothing_answers(self):
        env = Env(self, enabled=False)
        ph = Direct(env)
        for m, p in (("GET", "/"), ("GET", "/app.js"), ("POST", "/api/pair"), ("GET", "/api/cards")):
            self.assertEqual(env.app.handle(m, p, {}, b"", "127.0.0.1")[0], 403, p)
        env2 = Env(self, policy=(False, "off by policy"))
        self.assertEqual(env2.app.handle("GET", "/", {}, b"", "127.0.0.1")[0], 403, "organisation policy off")
        with self.assertRaises(standin_phone.PhoneError):
            ph.pair(env.qr(), "x")

    def test_policy_change_takes_effect_within_seconds(self):
        t = [1000.0]
        env, ph = paired(self, clock=lambda: t[0])
        self.assertEqual(env.app.handle("GET", "/", {}, b"", "127.0.0.1")[0], 200)
        env.state["policy"] = (False, "now off")
        t[0] += 5
        self.assertEqual(env.app.handle("GET", "/", {}, b"", "127.0.0.1")[0], 403)

    def test_clients_outside_private_ranges_are_refused(self):
        env = Env(self)
        self.assertEqual(env.app.handle("GET", "/", {}, b"", "203.0.113.7")[0], 403)
        self.assertEqual(env.app.handle("GET", "/", {}, b"", "100.101.102.103")[0], 200)

    def test_only_known_routes_exist(self):
        env, ph = paired(self)
        for m, p in (("GET", "/etc/passwd"), ("GET", "/../../etc/passwd"), ("GET", "/api/run"), ("POST", "/api/exec"), ("GET", "/api"), ("DELETE", "/")):
            self.assertIn(env.app.handle(m, p, {}, b"", "127.0.0.1")[0], (401, 404), p)
        self.assertEqual(ph.call("POST", "/api/run", {"cmd": "id"})[0], 404)
        self.assertEqual(ph.call("GET", "/api/files")[0], 404)

    def test_pairing_flow_and_refusals(self):
        env = Env(self)
        ph = Direct(env)
        qr = env.qr()
        r = ph.pair(qr, "Alice's <phone>")
        self.assertEqual(r["name"], "Alice's phone")
        self.assertEqual(env.announced[0][0], "Phone paired", "the desk is told when a phone pairs")
        self.assertEqual(len(env.devices.list()), 1)
        self.assertEqual(oct((env.cfg / "devices.json").stat().st_mode & 0o777), oct(0o600))
        with self.assertRaises(standin_phone.PhoneError):
            Direct(env).pair(qr, "again")                    # the token was used
        env.state["enabled"] = True
        bad = Direct(env)
        with self.assertRaises(standin_phone.PhoneError):
            bad.pair(env.qr().replace("k=", "k=A"), "x")      # a QR whose key fingerprint is not this computer's
        self.assertEqual(len(env.devices.list()), 2, "that token was valid, so the device exists, but the phone refused the computer and stored nothing")

    def test_expired_token_and_lockout(self):
        t = [5000.0]
        env = Env(self, clock=lambda: t[0])
        tok, _ = core.new_pairing(env.run, now=t[0])
        t[0] += core.PAIR_TTL_S + 1
        with self.assertRaises(standin_phone.PhoneError):
            Direct(env).pair(f"https://x:1/pair#t={tok}&k={core.fingerprint(env.app.id_pub)}", "late")
        self.assertEqual(env.devices.list(), [])
        # five bad attempts from one address: that address is held, even with a good token
        for _ in range(5):
            with self.assertRaises(standin_phone.PhoneError):
                Direct(env, ip="192.168.1.50").pair(f"https://x:1/pair#t=bad{_}&k=zz", "x")
        good = env.qr()
        with self.assertRaises(standin_phone.PhoneError):
            Direct(env, ip="192.168.1.50").pair(good, "x")
        self.assertEqual(env.app.handle("GET", "/", {}, b"", "192.168.1.50")[0], 429)
        Direct(env, ip="192.168.1.51").pair(good, "ok")        # another address is unaffected

    def test_device_limit(self):
        env = Env(self)
        for i in range(core.MAX_DEVICES):
            env.app.pair_global.state.clear()
            Direct(env).pair(env.qr(), f"p{i}")
        env.app.pair_global.state.clear()
        with self.assertRaises(standin_phone.PhoneError):
            Direct(env).pair(env.qr(), "one too many")

    def test_requests_need_a_valid_signed_session(self):
        env, ph = paired(self)
        self.assertEqual(env.app.handle("GET", "/api/cards", {}, b"", "127.0.0.1")[0], 401)
        ph.hello()
        # tampered signature, wrong device key, replay, stale timestamp, wrong session
        st, _ = ph.signed("GET", "/api/cards", None, ph.session)
        self.assertEqual(st, 200)
        n = "r" * 22
        self.assertEqual(ph.signed("GET", "/api/cards", None, ph.session, nonce=n)[0], 200)
        self.assertEqual(ph.signed("GET", "/api/cards", None, ph.session, nonce=n)[0], 401, "replayed request")
        self.assertEqual(ph.signed("GET", "/api/cards", None, ph.session, ts=time.time() - 600)[0], 401, "stale")
        self.assertEqual(ph.signed("GET", "/api/cards", None, "forged-session")[0], 401)
        other = Direct(env); other.device, other.srv_pub, other.enc_pub = ph.device, ph.srv_pub, ph.enc_pub
        self.assertEqual(other.signed("GET", "/api/cards", None, ph.session)[0], 401, "another key under this device id")
        h = {"x-device": ph.device, "x-ts": str(int(time.time())), "x-nonce": "q" * 22, "x-sig": core.b64u(b"\0" * 64), "authorization": "Bearer " + ph.session}
        self.assertEqual(env.app.handle("GET", "/api/cards", h, b"", "127.0.0.1")[0], 401)

    def test_a_signature_for_one_path_does_not_work_for_another(self):
        env, ph = paired(self)
        ph.hello()
        body = b""
        ts, n = str(int(time.time())), "p" * 22
        sig = core.sign(ph.key, core.request_message("GET", "/api/cards", ts, n, body, ph.session))
        h = {"x-device": ph.device, "x-ts": ts, "x-nonce": n, "x-sig": core.b64u(sig), "authorization": "Bearer " + ph.session}
        self.assertEqual(env.app.handle("GET", "/api/notifications", h, body, "127.0.0.1")[0], 401)

    def test_expired_session_signs_in_again(self):
        env, ph = paired(self)
        ph.call("GET", "/api/cards")
        old = ph.session
        env.app.sessions.items = {k: (d, 0.0) for k, (d, _) in env.app.sessions.items.items()}     # time is up
        self.assertEqual(ph.signed("GET", "/api/cards", None, old)[0], 401)
        self.assertEqual(ph.call("GET", "/api/cards")[0], 200)
        self.assertNotEqual(ph.session, old)

    def test_removing_a_phone_works_at_once(self):
        env, ph = paired(self)
        self.assertEqual(ph.call("GET", "/api/cards")[0], 200)
        self.assertEqual(env.devices.remove(ph.device), 1)
        self.assertEqual(ph.signed("GET", "/api/cards", None, ph.session)[0], 401)
        ph.session = ""
        with self.assertRaises(standin_phone.PhoneError):
            ph.hello()

    def test_phone_can_unpair_itself(self):
        env, ph = paired(self)
        self.assertEqual(ph.call("POST", "/api/unpair", {})[0], 200)
        self.assertEqual(env.devices.list(), [])

    def test_oversized_body(self):
        env, ph = paired(self)
        self.assertEqual(env.app.handle("POST", "/api/pair", {}, b"x" * (core.MAX_BODY + 1), "127.0.0.1")[0], 413)

    def test_notifications_on_the_phone_are_redacted(self):
        env, ph = paired(self)
        items = ph.notifications()
        self.assertEqual(len(items), 1)
        blob = json.dumps(items)
        for leak in ("bob@example.com", "abc123def456ghi", "10.1.2.3"):
            self.assertNotIn(leak, blob)

    # ---- cards
    def test_pending_card_is_shown_without_internals(self):
        env, ph = paired(self)
        self.assertIsNone(ph.card())
        env.card(secret_nonce="BROKERNONCE", extra_private="x")
        c = ph.card()
        self.assertEqual((c["kind"], c["summary"]), ("plain", "Send the email to Bob"))
        self.assertNotIn("BROKERNONCE", json.dumps(c))
        self.assertNotIn("pid", c)
        env.req.write_text(json.dumps({"nonce": "z" * 32, "summary": "x", "pid": 2 ** 22 + 99, "deadline": time.time() + 50}))
        self.assertIsNone(ph.card(), "the asker is gone: nothing to answer")
        env.req.write_text(json.dumps({"nonce": "z" * 32, "summary": "x", "pid": os.getpid(), "deadline": time.time() - 1}))
        self.assertIsNone(ph.card(), "time is up")

    def test_first_answer_wins_and_the_desk_hears_about_it(self):
        env, ph = paired(self)
        env.card()
        c = ph.card()
        self.assertEqual(ph.answer(c, "approve")[0], 200)
        resp = json.loads(env.resp.read_text())
        self.assertEqual((resp["nonce"], resp["decision"], resp["via"], resp["device"]), ("n" * 32, "approve", "phone", "My phone"))
        self.assertEqual(oct(env.resp.stat().st_mode & 0o777), oct(0o600))
        self.assertEqual(env.announced[-1][0], "Answered from My phone")
        self.assertEqual(env.audit[-1]["event"], "phone-answer")
        self.assertNotIn("Send the email", json.dumps(env.audit))
        self.assertEqual(ph.answer(c, "deny")[0], 409, "a second answer to the same card")
        self.assertEqual(json.loads(env.resp.read_text())["decision"], "approve")
        # the desk answered first
        env.card(nonce="m" * 32)
        c = ph.card()
        env.resp.write_text(json.dumps({"nonce": "m" * 32, "decision": "deny"}))
        st, j = ph.answer(c, "approve")
        self.assertEqual(st, 409)
        self.assertIn("desk", j["error"])
        self.assertEqual(json.loads(env.resp.read_text())["decision"], "deny")
        # a leftover answer for a long gone card does not block a new one
        env.card(nonce="k" * 32)
        env.resp.write_text(json.dumps({"nonce": "old", "decision": "approve"}))
        self.assertEqual(ph.answer(ph.card(), "deny")[0], 200)
        self.assertEqual(json.loads(env.resp.read_text())["nonce"], "k" * 32)

    def test_wrong_card_or_changed_card_is_refused(self):
        env, ph = paired(self)
        env.card()
        c = ph.card()
        self.assertEqual(ph.call("POST", "/api/answer", {"id": "other", "seen": c["seen"], "decision": "approve"})[0], 409)
        self.assertEqual(ph.call("POST", "/api/answer", {"id": c["id"], "seen": "0" * 16, "decision": "approve"})[0], 409)
        self.assertEqual(ph.call("POST", "/api/answer", {"id": c["id"], "seen": c["seen"], "decision": "maybe"})[0], 400)
        self.assertEqual(ph.call("POST", "/api/answer", {"id": c["id"], "seen": c["seen"], "decision": "approve", "scopes": ["x"]})[0], 400)
        self.assertFalse(env.resp.exists())
        env.card(summary="Delete everything")           # same nonce, different words: the phone showed the old ones
        self.assertEqual(ph.answer(c, "approve")[0], 409)
        self.assertFalse(env.resp.exists())

    def test_each_card_is_its_own_tap(self):
        """No approve-all, no standing approval: a second card needs its own signed answer."""
        env, ph = paired(self)
        env.card(nonce="1" * 32)
        self.assertEqual(ph.answer(ph.card(), "approve")[0], 200)
        env.card(nonce="2" * 32)
        c2 = ph.card()
        self.assertFalse(env.resp.exists())
        self.assertEqual(ph.call("POST", "/api/answer", {"id": "1" * 32, "seen": c2["seen"], "decision": "approve"})[0], 409)
        self.assertFalse(env.resp.exists())

    def test_access_card_is_cut_down_like_the_desk(self):
        env, ph = paired(self)
        scopes = [{"id": "read_screen", "label": "See your screen", "detail": "d", "checked": True},
                  {"id": "browser", "label": "Browser", "detail": "d", "checked": False}]
        env.card(kind="access", client="Some agent", scopes=scopes, can_remember=False, remember_note="Your organisation does not allow it")
        c = ph.card()
        self.assertEqual([s["id"] for s in c["scopes"]], ["read_screen", "browser"])
        self.assertEqual(ph.answer(c, "approve", scopes=["read_screen", "control_input", "secrets"], remember="always")[0], 200)
        r = json.loads(env.resp.read_text())
        self.assertEqual((r["scopes"], r["remember"]), (["read_screen"], "once"), "only offered scopes, 'always' only when the card allows it")
        env.card(kind="access", client="Some agent", scopes=scopes, can_remember=True)
        self.assertEqual(ph.answer(ph.card(), "approve", scopes=["browser"], remember="always")[1]["decision"], "approve")
        self.assertEqual(json.loads(env.resp.read_text())["remember"], "always")
        env.card(kind="access", client="Some agent", scopes=scopes, can_remember=True)
        self.assertEqual(ph.answer(ph.card(), "approve", scopes=["control_input"])[1]["decision"], "deny", "nothing offered ticked: denied, as at the desk")

    def test_password_card(self):
        env, ph = paired(self)
        env.card(kind="secret", client="Agent", label="Wi-Fi", secret_kind="password", secret_nonce="BR" * 16, summary="Agent needs a password")
        c = ph.card()
        self.assertEqual(c["kind"], "secret")
        self.assertNotIn("BR" * 16, json.dumps(c))
        self.assertEqual(ph.answer(c, "approve")[0], 400, "approve without a password is not an answer")
        self.assertFalse(env.resp.exists())
        self.assertEqual(ph.call("POST", "/api/password", {"id": c["id"], "seen": c["seen"], "ct": "AAAA"})[0], 400, "not a valid ciphertext")
        self.assertEqual(env.broker, [])
        st, j = ph.send_password(c, SECRET)
        self.assertEqual(st, 200, j)
        self.assertEqual(env.broker, [("BR" * 16, SECRET)], "straight into the broker, under the broker's own nonce")
        self.assertEqual(json.loads(env.resp.read_text())["decision"], "approve")
        self.assertNotIn(SECRET, env.resp.read_text())
        self.assertNotIn(SECRET, json.dumps([env.announced, env.audit]))
        self.assertIn("password was sent", env.announced[-1][1])
        # deny and stop work without a password
        env.card(kind="secret", label="x", secret_nonce="C" * 32)
        self.assertEqual(ph.answer(ph.card(), "deny")[0], 200)

    def test_password_refused_cases(self):
        env, ph = paired(self)
        env.card()                                          # a plain card takes no password
        self.assertEqual(ph.send_password(ph.card(), SECRET)[0], 409)
        env.card(kind="secret", label="x", secret_nonce="D" * 32)
        c = ph.card()
        env.broker_ok = False
        st, _ = ph.send_password(c, SECRET)
        self.assertEqual(st, 409)
        self.assertFalse(env.resp.exists(), "the broker refused: the card is not approved")
        env.broker_ok = True
        self.assertEqual(ph.send_password(c, "line\nbreak")[0], 400)
        self.assertEqual(ph.send_password(c, "")[0], 400)
        self.assertEqual(env.broker, [])
        env.resp.write_text(json.dumps({"nonce": c["id"], "decision": "deny"}))     # the desk got there first
        self.assertEqual(ph.send_password(c, SECRET)[0], 409)

    def test_answers_are_rate_limited(self):
        env, ph = paired(self)
        codes = []
        for i in range(12):
            env.card(nonce=f"{i:032d}")
            codes.append(ph.answer(ph.card(), "deny")[0])
        self.assertEqual(codes[:10], [200] * 10)
        self.assertEqual(codes[-1], 429)

    def test_password_never_reaches_logs_or_files(self):
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            env, ph = paired(self)
            env.card(kind="secret", label="x", secret_nonce="E" * 32)
            ph.send_password(ph.card(), SECRET)
        self.assertNotIn(SECRET, out.getvalue() + err.getvalue())
        for root in (env.tmp, pathlib.Path(os.environ["HOME"]), pathlib.Path(os.environ["XDG_RUNTIME_DIR"])):
            for p in root.rglob("*"):
                if p.is_file():
                    self.assertNotIn(SECRET.encode(), p.read_bytes(), str(p))


class RealServer(unittest.TestCase):
    """A real TLS listener (loopback, test mode) with the stand-in phone; and the web app's own code under Node."""

    def start(self):
        env = Env(self)
        cert = core.ensure_cert(env.app.identity, ["127.0.0.1"], env.cfg / "server-cert.pem")
        lis = server.Listener("127.0.0.1", 0, env.app, server.tls_context(cert, env.cfg / "identity.pem"))
        th = threading.Thread(target=lis.serve_forever, kwargs={"poll_interval": 0.1}, daemon=True)
        th.start()
        self.addCleanup(lambda: (lis.shutdown(), lis.server_close()))
        port = lis.server_address[1]
        return env, f"https://127.0.0.1:{port}", port

    def qr(self, env, base):
        tok, _ = core.new_pairing(env.run)
        return f"{base}/pair#t={tok}&k={core.fingerprint(env.app.id_pub)}"

    def test_pair_see_card_approve_over_https(self):
        env, base, _ = self.start()
        ph = standin_phone.Phone()
        ph.pair(self.qr(env, base), "Test phone")
        self.assertIsNone(ph.card())
        env.card()
        self.assertEqual(ph.card()["summary"], "Send the email to Bob")
        self.assertEqual(ph.answer(ph.card(), "approve")[0], 200)
        self.assertEqual(json.loads(env.resp.read_text())["via"], "phone")

    def test_tls_pin_and_signed_answers_catch_an_impostor(self):
        env, base, _ = self.start()
        ph = standin_phone.Phone()
        ph.pair(self.qr(env, base), "Test phone")
        ph.srv_pub = core.pub_raw(core.ec.generate_private_key(core.ec.SECP256R1()))     # a different computer behind the same address
        with self.assertRaises(standin_phone.PhoneError):
            ph.card()
        ph2 = standin_phone.Phone(pin_tls=False)
        ph2.pair(self.qr(env, base), "Second")
        ph2.srv_pub = core.pub_raw(core.ec.generate_private_key(core.ec.SECP256R1()))
        with self.assertRaises(standin_phone.PhoneError):
            ph2.card()                                                                   # even without the TLS pin, answers are signed

    def test_static_files_and_headers(self):
        env, base, _ = self.start()
        ph = standin_phone.Phone()
        ph.base = base
        for path, ctype in (("/", "text/html"), ("/pair", "text/html"), ("/app.js", "text/javascript"), ("/sw.js", "text/javascript"),
                            ("/manifest.webmanifest", "application/manifest+json"), ("/style.css", "text/css")):
            st, h, body = ph.raw("GET", path)
            self.assertEqual(st, 200, path)
            self.assertTrue(h["content-type"].startswith(ctype), path)
            self.assertIn("script-src 'self'", h["content-security-policy"])
            self.assertEqual(h["cache-control"], "no-store")
            self.assertEqual(h["x-content-type-options"], "nosniff")
        html = ph.raw("GET", "/")[2].decode()
        self.assertNotRegex(html, r"<script>|onclick=|style=", "no inline code: the strict CSP stays strict")
        for method in ("PUT", "DELETE", "PATCH"):
            self.assertEqual(ph.raw(method, "/api/answer")[0], 405)
        self.assertEqual(ph.raw("POST", "/api/pair", b"", {"Content-Length": "999999"})[0], 413)

    def test_web_app_files_follow_the_rules(self):
        sw = (WEB / "sw.js").read_text()
        self.assertIn("/api/", sw, "the service worker leaves the API alone")
        for name in ("app.js", "client.js", "crypto.js", "sw.js"):
            js = (WEB / name).read_text()
            self.assertNotRegex(js, r"innerHTML|outerHTML|insertAdjacentHTML|document\.write|eval\(|localStorage|sessionStorage",
                                f"{name}: text only, nothing stored in plain storage")
        app = (WEB / "app.js").read_text()
        self.assertNotIn("console.log", app)

    @unittest.skipUnless(shutil.which("node"), "node not installed")
    def test_web_app_protocol_in_node_against_the_real_server(self):
        driver = pathlib.Path(__file__).with_name("interop_driver.js")
        env_, base, _ = self.start()

        def run(mode: str, **card) -> dict:
            qr = self.qr(env_, base)
            env_.app.pair_global.state.clear()
            env_.card(**card)
            r = subprocess.run(["node", str(driver), str(WEB), base, qr, mode], capture_output=True, text=True, timeout=60,
                               env={**os.environ, "NODE_TLS_REJECT_UNAUTHORIZED": "0", "NODE_NO_WARNINGS": "1"})
            self.assertNotIn(SECRET, r.stdout + r.stderr)
            return json.loads(r.stdout.strip().splitlines()[-1])

        out = run("approve")
        self.assertEqual((out["status"], out["data"]["decision"], out["card"]["summary"]), (200, "approve", "Send the email to Bob"), out)
        self.assertEqual(json.loads(env_.resp.read_text())["via"], "phone")
        self.assertEqual(out["notes"], 1)
        out = run("deny")
        self.assertEqual(out["data"]["decision"], "deny")
        scopes = [{"id": "read_screen", "label": "See", "detail": "d", "checked": True}]
        out = run("access", kind="access", client="Agent", scopes=scopes, can_remember=False)
        self.assertEqual(json.loads(env_.resp.read_text())["scopes"], ["read_screen"])
        out = run(f"password:{SECRET}", kind="secret", label="x", secret_nonce="F" * 32)
        self.assertEqual(out["status"], 200, out)
        self.assertEqual(env_.broker[-1], ("F" * 32, SECRET), "WebCrypto's encryption opens with Python's key: the password arrived intact")

    def test_serve_listens_only_where_told_and_stops_when_turned_off(self):
        env = Env(self)
        s = socket_free_port()
        cfgs = {"enabled": True, "interfaces": ["lan9"], "port": s}
        ifs = [{"name": "lan9", "kind": "lan", "addrs": ["127.0.0.1"]}]
        stop = threading.Event()
        err = io.StringIO()
        res: list[int] = []
        with mock.patch.object(core, "load_config", lambda p=None: dict(cfgs)), \
             mock.patch.object(core, "policy_allows", lambda: (True, "")), \
             mock.patch.object(core, "list_interfaces", lambda runner=None: ifs), \
             mock.patch.object(core, "config_dir", lambda: env.cfg), mock.patch.object(core, "run_dir", lambda: env.run), \
             mock.patch.object(server, "tailscale_https", lambda d, runner=None: None), redirect_stderr(err):
            th = threading.Thread(target=lambda: res.append(server.serve(allow_loopback=True, interval=0.2, stop=stop)))
            th.start()
            for _ in range(50):
                if (env.run / "status.json").is_file():
                    break
                time.sleep(0.1)
            st = json.loads((env.run / "status.json").read_text())
            self.assertEqual([u["url"] for u in st["urls"]], [f"https://127.0.0.1:{s}"])
            import socket as so
            with so.create_connection(("127.0.0.1", s), timeout=3):
                pass
            with self.assertRaises(OSError):
                so.create_connection(("127.0.0.2", s), timeout=1)       # bound to the one address, not to every address
            cfgs["enabled"] = False                                      # turned off: the service ends by itself
            th.join(timeout=10)
            self.assertFalse(th.is_alive())
            self.assertFalse((env.run / "status.json").exists())
        self.assertNotIn("0.0.0.0", err.getvalue())

    def test_tailscale_https_certificate_is_used_only_when_it_works(self):
        d = pathlib.Path(tempfile.mkdtemp()); self.addCleanup(shutil.rmtree, d, True)
        status = json.dumps({"Self": {"DNSName": "laptop.tail1234.ts.net."}})

        def runner(argv):
            if argv[:3] == ["tailscale", "status", "--json"]:
                return 0, status
            (d / "ts-cert.pem").write_text("c"); (d / "ts-key.pem").write_text("k")
            return 0, ""
        self.assertEqual(server.tailscale_https(d, runner)[0], "laptop.tail1234.ts.net")
        self.assertIsNone(server.tailscale_https(d, lambda a: (1, "")))
        self.assertIsNone(server.tailscale_https(d, lambda a: (0, json.dumps({"Self": {"DNSName": "bad name;rm -rf"}}))))


def socket_free_port() -> int:
    import socket
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


class Command(unittest.TestCase):
    def load(self):
        return importlib.machinery.SourceFileLoader("obuntu_phone_cli", str(BIN)).load_module()

    def test_cli_on_off_pair_and_remove(self):
        env = Env(self)
        cli = self.load()
        with mock.patch.dict(os.environ, {"OBUNTU_PHONE_NO_SYSTEMD": "1"}), \
             mock.patch.object(core, "config_dir", lambda: env.cfg), mock.patch.object(core, "run_dir", lambda: env.run), \
             mock.patch.object(core, "policy_allows", lambda: env.state["policy"]), \
             mock.patch.object(core, "list_interfaces", lambda runner=None: [{"name": "tailscale0", "kind": "tailscale", "addrs": ["100.64.0.5"]}]):
            def run(*a) -> tuple[int, str, str]:
                o, e = io.StringIO(), io.StringIO()
                with redirect_stdout(o), redirect_stderr(e):
                    rc = cli.main(["obuntu-phone", *a])
                return rc, o.getvalue(), e.getvalue()
            self.assertFalse(json.loads(run("status", "--json")[1])["enabled"], "off by default")
            self.assertEqual(run("allowed")[0], 1)
            self.assertEqual(run("pair")[0], 2, "pairing needs it turned on")
            env.state["policy"] = (False, "The phone companion is turned off by your organisation.")
            rc, _, err = run("on")
            self.assertEqual(rc, 2)
            self.assertIn("organisation", err)
            self.assertFalse(core.load_config(env.cfg / "phone.json")["enabled"], "policy blocks switching on")
            env.state["policy"] = (True, "")
            self.assertEqual(run("on")[0], 0)
            self.assertEqual(run("allowed")[0], 0)
            self.assertEqual(run("pair")[0], 3, "on, but not listening yet")
            server.write_status([{"iface": "tailscale0", "url": "https://100.64.0.5:47800", "trusted": "pinned"}], "FPFP")
            rc, out, _ = run("pair", "--json")
            self.assertEqual(rc, 0)
            j = json.loads(out)
            self.assertTrue(j["url"].startswith("https://100.64.0.5:47800/pair#t="))
            self.assertIn("&k=FPFP", j["url"])
            self.assertEqual(j["expires_in"], 120)
            self.assertGreater(core.pairing_active(env.run), 100)
            self.assertEqual(run("pair-cancel")[0], 0)
            self.assertEqual(core.pairing_active(env.run), 0)
            d = env.devices.add("Pixel", core.pub_raw(core.ec.generate_private_key(core.ec.SECP256R1())))
            devs = json.loads(run("devices", "--json")[1])
            self.assertEqual([x["name"] for x in devs], ["Pixel"])
            self.assertNotIn("pub", devs[0])
            self.assertEqual(run("remove", d["id"])[0], 0)
            self.assertEqual(run("remove", "nobody")[0], 1)
            self.assertEqual(run("interface", "add", "nonexistent0")[0], 1)
            self.assertEqual(run("interface", "add", "tailscale0")[0], 0)
            self.assertEqual(core.load_config(env.cfg / "phone.json")["interfaces"], ["tailscale0"])
            self.assertEqual(run("off")[0], 0)
            self.assertFalse(core.load_config(env.cfg / "phone.json")["enabled"])
            self.assertEqual(run("bogus")[0], 2)

    def test_unit_file_is_off_by_default_and_locked_down(self):
        unit = (LIB.parents[2] / ".." / "etc" / "systemd" / "user" / "obuntu-phone.service").resolve().read_text()
        self.assertIn("ExecCondition=/usr/local/bin/obuntu-phone allowed", unit)
        for need in ("NoNewPrivileges=yes", "ProtectSystem=strict", "UMask=0077", "RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK"):
            self.assertIn(need, unit)
        self.assertNotIn("0.0.0.0", unit)


if __name__ == "__main__":
    unittest.main()
