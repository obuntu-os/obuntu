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

from companion import cards, core, mlkem, server, standin_phone  # noqa: E402

LIB = pathlib.Path(__file__).resolve().parents[1]
WEB = LIB.parents[2] / "share" / "obuntu" / "phone"
BIN = LIB.parents[1] / "bin" / "obuntu-phone"
SECRET = "Zq9!correct-horse-" + os.urandom(6).hex()
LOGIN_PW = "stand-in-login-password"          # what the stand-in phone types as the laptop user's password; the fake PAM accepts it
os.environ.setdefault("OBUNTU_STANDIN_LOGIN_PASSWORD", LOGIN_PW)


def on_cfg() -> dict:
    return {"enabled": True, "interfaces": [], "port": core.DEFAULT_PORT}


class Env:
    """A fresh private config/run dir, a fake desk (card files in a temp dir, fake broker and notifier)."""

    def __init__(self, test: unittest.TestCase, *, enabled=True, policy=(True, ""), clock=None, pq=False, require_pq=False) -> None:
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="phone-"))
        test.addCleanup(shutil.rmtree, self.tmp, True)
        self.cfg = self.tmp / "cfg"; self.cfg.mkdir(mode=0o700)
        self.run = self.tmp / "run"; self.run.mkdir(mode=0o700)
        self.req, self.resp = self.tmp / "confirm.req.json", self.tmp / "confirm.resp.json"
        self.broker: list[tuple[str, str]] = []
        self.broker_ok = True
        self.announced: list[tuple[str, str]] = []
        self.audit: list[dict] = []
        self.rows = [{"id": 3, "app": "Obuntu Backup", "summary": "Mail from bob@example.com", "body": "Your code is token=abc123def456ghi from 10.1.2.3", "urgency": 1, "on_screen": True}]
        self.state = {"enabled": enabled, "policy": policy, "polkit_policy": (True, ""), "locked": False,
                      "prefs": {"allow_while_locked": True, "require_pq": require_pq},
                      "locked_policy": (True, "")}
        self.pam_calls: list[tuple[str, bytearray]] = []
        self.desk = cards.Desk(req_path=self.req, resp_path=self.resp, broker_submit=self._submit,
                               notifier=lambda t, b: self.announced.append((t, b)), audit=self.audit.append,
                               notify_rows=lambda: self.rows)
        kw = {"clock": clock} if clock else {}
        self.devices = core.Devices(self.cfg / "devices.json")
        self.app = server.App(devices=self.devices, identity=core.load_or_create_key(self.cfg / "identity.pem"),
                              enc_key=core.load_enc_keys(self.cfg) if pq else core.load_or_create_key(self.cfg / "enc.pem"), desk=self.desk,
                              config=lambda: {"enabled": self.state["enabled"], "interfaces": [], "port": 1},
                              policy=lambda: self.state["policy"], allow_loopback=True, run=self.run, web=WEB,
                              pam=self._pam, login="tester", ca_dir=self.cfg, bus_gate=self.bus_gate,
                              prefs=lambda: self.state["prefs"], **kw)

    def _pam(self, user: str, pw: bytearray) -> bool:
        """A fake PAM: the laptop user 'tester' has the password LOGIN_PW. Keeps the very buffer it was given to show it is zeroed."""
        self.pam_calls.append((user, pw))
        return user == "tester" and bytes(pw) == LOGIN_PW.encode()

    def bus_gate(self) -> tuple[bool, str]:
        s = self.state
        return core.phone_prompts_gate(self.devices.list(), s["enabled"], policy=lambda: s["policy"], polkit_policy=lambda: s["polkit_policy"],
                                       locked=lambda: s["locked"], prefs=s["prefs"], locked_policy=lambda: s["locked_policy"])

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


@unittest.skipUnless(mlkem.available(), "this OpenSSL has no ML-KEM-768 (needs 3.5)")
class PostQuantum(unittest.TestCase):
    """ML-KEM-768 + P-256 hybrid for passwords from the phone (pairing password, secret cards, polkit / sudo)."""

    def keys(self) -> core.EncKeys:
        d = pathlib.Path(tempfile.mkdtemp()); self.addCleanup(shutil.rmtree, d, True)
        return core.load_enc_keys(d)

    def test_mlkem_round_trip_and_sizes(self):
        priv, pub = mlkem.generate()
        self.assertEqual((len(priv), len(pub)), (mlkem.PRIV_LEN, mlkem.PUB_LEN))
        self.assertEqual(mlkem.public_from_private(priv), pub)
        ct, ss = mlkem.encapsulate(pub)
        self.assertEqual((len(ct), len(ss)), (mlkem.CT_LEN, mlkem.SS_LEN))
        self.assertEqual(mlkem.decapsulate(priv, ct), ss)
        bad = bytes([ct[0] ^ 1]) + ct[1:]
        self.assertNotEqual(mlkem.decapsulate(priv, bad), ss, "implicit rejection: a changed ciphertext gives another secret")
        with self.assertRaises(ValueError):
            mlkem.encapsulate(pub[:-1])

    def test_kem_key_is_private_and_kept(self):
        d = pathlib.Path(tempfile.mkdtemp()); self.addCleanup(shutil.rmtree, d, True)
        a = core.load_enc_keys(d)
        self.assertTrue(a.pq)
        self.assertEqual(oct((d / "enc-kem.key").stat().st_mode & 0o777), oct(0o600))
        self.assertEqual(core.load_enc_keys(d).kem_pub, a.kem_pub, "the same key next time")
        (d / "enc-kem.key").write_bytes(b"broken")
        self.assertNotEqual(core.load_enc_keys(d).kem_pub, a.kem_pub, "a damaged key file is replaced")

    def test_hybrid_password_is_end_to_end_and_bound(self):
        k = self.keys()
        blob = core.encrypt_password_pq(core.pub_raw(k.ec), k.kem_pub, SECRET.encode(), "card1")
        self.assertTrue(core.blob_is_pq(blob))
        self.assertNotIn(SECRET.encode(), blob)
        self.assertEqual(bytes(core.decrypt_password(k, blob, "card1")), SECRET.encode())
        self.assertEqual(bytes(core.decrypt_password(k, blob, "card1", require_pq=True)), SECRET.encode())
        self.assertIsNone(core.decrypt_password(k, blob, "card2"), "bound to its card")
        kpos = 1 + 65 + 10
        self.assertIsNone(core.decrypt_password(k, blob[:kpos] + bytes([blob[kpos] ^ 1]) + blob[kpos + 1:], "card1"), "ML-KEM part changed")
        self.assertIsNone(core.decrypt_password(k, blob[:5] + bytes([blob[5] ^ 1]) + blob[6:], "card1"), "P-256 part changed")
        self.assertIsNone(core.decrypt_password(k, blob[:-1] + bytes([blob[-1] ^ 1]), "card1"), "ciphertext changed")
        self.assertIsNone(core.decrypt_password(k.ec, blob, "card1"), "a computer without the ML-KEM key cannot open it")
        other = self.keys()
        self.assertIsNone(core.decrypt_password(other, blob, "card1"))

    def test_require_pq_refuses_the_classical_scheme(self):
        k = self.keys()
        old = core.encrypt_password(core.pub_raw(k.ec), SECRET.encode(), "card1")
        self.assertEqual(bytes(core.decrypt_password(k, old, "card1")), SECRET.encode(), "old phones still work by default")
        self.assertIsNone(core.decrypt_password(k, old, "card1", require_pq=True))

    def test_server_offers_a_signed_kem_key_and_pairs_post_quantum(self):
        env = Env(self, pq=True)
        st, _, out = env.app.handle("GET", "/api/pairkey", {}, b"", "127.0.0.1")
        pk = json.loads(out)
        self.assertEqual(pk["pq"], "mlkem768+p256")
        self.assertTrue(core.verify_sig(env.app.id_pub, core.kem_message(core.unb64u(pk["kem_pub"])), core.unb64u(pk["kem_sig"])))
        ph = Direct(env)
        seen = []
        real = core.decrypt_password
        def spy(key, blob, nonce, require_pq=False):
            seen.append(core.blob_is_pq(blob))
            return real(key, blob, nonce, require_pq=require_pq)
        with mock.patch.object(core, "decrypt_password", spy):
            ph.pair(env.qr(), "My phone")
            env.card(kind="secret", client="Agent", label="Wi-Fi", secret_kind="password", secret_nonce="BR" * 16, summary="x")
            st, j = ph.send_password(ph.card(), SECRET)
        self.assertEqual(st, 200, j)
        self.assertEqual(seen, [True, True], "both the pairing password and the card password used the hybrid")
        self.assertEqual(env.broker, [("BR" * 16, SECRET)])

    def test_require_pq_refuses_an_old_phone_and_accepts_a_new_one(self):
        env = Env(self, pq=True, require_pq=True)
        old = Direct(env)
        old.classical_only = True
        with self.assertRaises(standin_phone.PhoneError):
            old.pair(env.qr(), "Old phone")
        self.assertEqual(old.last_status, 426, "told to update, not counted as a wrong password")
        new = Direct(env)
        new.pair(env.qr(), "New phone")
        self.assertTrue(new.kem_pub)
        env.card(kind="secret", client="Agent", label="x", secret_kind="password", secret_nonce="P" * 32, summary="x")
        c = new.card()
        classical = core.encrypt_password(new.enc_pub, SECRET.encode(), c["id"])
        st, j = new.call("POST", "/api/password", {"id": c["id"], "seen": c["seen"], "ct": core.b64u(classical)})
        self.assertEqual(st, 426)
        self.assertIn("quantum-safe", j["error"])
        self.assertEqual(env.broker, [])
        self.assertEqual(new.send_password(c, SECRET)[0], 200)
        self.assertEqual(env.broker, [("P" * 32, SECRET)])

    def test_tls_offers_the_hybrid_key_exchange(self):
        """The phone link itself: OpenSSL 3.5 negotiates X25519MLKEM768 for any TLS 1.3 client that offers it."""
        if not shutil.which("openssl"):
            self.skipTest("no openssl")
        import socket, ssl, threading
        d = pathlib.Path(tempfile.mkdtemp()); self.addCleanup(shutil.rmtree, d, True)
        key = core.load_or_create_key(d / "k.pem")
        cert = core.ensure_cert(key, ["127.0.0.1"], d / "c.pem")
        ctx = server.tls_context(cert, d / "k.pem")
        s = socket.socket(); s.bind(("127.0.0.1", 0)); s.listen(1); self.addCleanup(s.close)
        def serve():
            c, _ = s.accept()
            try:
                t = ctx.wrap_socket(c, server_side=True); t.recv(1); t.close()
            except Exception:
                c.close()
        threading.Thread(target=serve, daemon=True).start()
        out = subprocess.run(["openssl", "s_client", "-connect", "127.0.0.1:%d" % s.getsockname()[1], "-groups", "X25519MLKEM768", "-brief"],
                             input=b"x", capture_output=True, timeout=20)
        self.assertIn("X25519MLKEM768", (out.stdout + out.stderr).decode())

    def test_classical_computer_keeps_working(self):
        env, ph = paired(self)                     # no ML-KEM key on this computer: phase-1 scheme, nothing breaks
        self.assertEqual(ph.kem_pub, b"")
        env.card(kind="secret", client="Agent", label="x", secret_kind="password", secret_nonce="Q" * 32, summary="x")
        self.assertEqual(ph.send_password(ph.card(), SECRET)[0], 200)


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
        self.assertEqual(core.select_binds([], ifs), [("tailscale0", "100.64.1.2"), ("tailscale0", "fd7a:115c:a1e0::1"), ("wlan0", "192.168.1.9")],
                         "default is Tailscale and the home network (private addresses only), never docker, never link-local")
        self.assertEqual(core.select_binds(["wlan0"], ifs), [("wlan0", "192.168.1.9")], "a chosen LAN: its private address only")
        self.assertEqual(core.select_binds(["eth9"], ifs), [], "public and loopback addresses are never bound")
        self.assertEqual(core.select_binds(["eth9"], ifs, allow_loopback=True), [("eth9", "127.0.0.1")])
        self.assertEqual(core.select_binds(["nonexistent"], ifs), [])
        self.assertEqual(core.select_binds([], [i for i in ifs if i["kind"] != "tailscale"]), [("wlan0", "192.168.1.9")], "no Tailscale: the home network only")
        self.assertEqual(core.select_binds([], [i for i in ifs if i["kind"] == "other"]), [], "nothing usable: not listening at all")

        for binds in (core.select_binds(n, ifs, True) for n in ([], ["wlan0"], ["eth9"], ["docker0"], ["tailscale0", "wlan0"])):
            self.assertNotIn("0.0.0.0", [a for _, a in binds])
            self.assertNotIn("::", [a for _, a in binds])

    def test_pair_link_lists_every_address(self):
        urls = [{"url": "https://192.168.1.9:47800"}, {"url": "https://100.64.1.2:47800"}, {"url": "https://[fd7a:115c:a1e0::1]:47800"}]
        link = core.pair_link(urls, "TOK", "FP")
        self.assertEqual(link, "https://192.168.1.9:47800/pair#t=TOK&k=FP&h=100.64.1.2:47800,[fd7a:115c:a1e0::1]:47800")
        self.assertEqual(core.pair_link(urls[:1], "TOK", "FP"), "https://192.168.1.9:47800/pair#t=TOK&k=FP", "one address: no h")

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

    def test_the_phone_gets_only_obuntus_own_alerts_unless_asked_for_all(self):
        rows = [{"id": 1, "app": "Microsoft Teams", "desktop_entry": "teams", "summary": "New message"},
                {"id": 2, "app": "Obuntu Doctor", "summary": "Malware scan found 1 threat", "urgency": 2},
                {"id": 3, "app": "Google Chrome", "desktop_entry": "google-chrome", "summary": "Download done"},
                {"id": 4, "app": "Obuntu", "summary": "Updates installed"},
                {"id": 5, "app": "", "desktop_entry": "obuntu-security", "summary": "Firewall turned on"}]
        self.assertEqual([r["id"] for r in core.clean_notifications(rows)], [2, 4, 5])
        self.assertEqual([r["id"] for r in core.clean_notifications(rows, all_apps=True)], [1, 2, 3, 4, 5])
        # app alerts never push Obuntu's own out of the 30 it sends
        flood = [{"id": i, "app": "Chat", "summary": "x"} for i in range(100)] + [{"id": 999, "app": "Obuntu", "summary": "y"}]
        self.assertEqual([r["id"] for r in core.clean_notifications(flood)], [999])
        with tempfile.TemporaryDirectory() as t:
            p = pathlib.Path(t) / "prefs.json"
            self.assertFalse(core.load_prefs(p)["all_alerts"], "Obuntu's own only by default")
            core.save_prefs(dict(core.load_prefs(p), all_alerts=True), p)
            self.assertTrue(core.load_prefs(p)["all_alerts"])

    def test_notifications_are_redacted_like_ask_ai(self):
        rows = [{"id": 1, "app": "Mail", "summary": "From bob@example.com", "body": "password=hunter22 at 10.0.0.7 and Authorization: Bearer abcdefghijklmnop", "urgency": 2},
                "junk", {"id": "x"}]
        out = core.clean_notifications(rows, all_apps=True)
        text = json.dumps(out)
        for leak in ("bob@example.com", "hunter22", "10.0.0.7", "abcdefghijklmnop"):
            self.assertNotIn(leak, text)
        self.assertEqual(out[0]["urgency"], 2)
        self.assertEqual(len(core.clean_notifications([{"id": i, "summary": "x", "app": "Obuntu"} for i in range(100)])), 30)
        self.assertEqual(core.clean_notifications("nope"), [])
        long = core.clean_notifications([{"id": 1, "app": "Obuntu", "summary": "s" * 999, "body": "b" * 999}])[0]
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


class IdleCost(unittest.TestCase):
    """A connected phone asks for alerts all day: an unchanged list must not be cleaned again (it cost most of a CPU core)."""

    def test_an_alert_is_cleaned_once(self):
        seen = []
        rows = [{"id": i, "app": "Obuntu", "summary": "s%d" % i, "body": "b", "urgency": 1} for i in range(5)]
        d = cards.Desk(req_path=pathlib.Path("/nonexistent/a"), resp_path=pathlib.Path("/nonexistent/b"), notify_rows=lambda: list(rows),
                       redactor=lambda t: seen.append(t) or t)
        first = d.notifications()
        n = len(seen)
        self.assertGreater(n, 0)
        self.assertEqual(d.notifications(), first)
        self.assertEqual(len(seen), n, "nothing changed: nothing cleaned again")
        rows.insert(0, {"id": 9, "app": "Obuntu", "summary": "new", "body": "b", "urgency": 1})
        self.assertEqual([x["id"] for x in d.notifications()], [9, 0, 1, 2, 3, 4])
        self.assertEqual(len(seen), n + 3, "only the new one")

    def test_other_apps_stay_out_and_the_list_stays_short(self):
        rows = [{"id": 1, "app": "Chat", "summary": "private"}] + [{"id": i, "app": "Obuntu", "summary": "x"} for i in range(2, 60)]
        d = cards.Desk(req_path=pathlib.Path("/nonexistent/a"), resp_path=pathlib.Path("/nonexistent/b"), notify_rows=lambda: rows, redactor=str)
        out = d.notifications()
        self.assertEqual((len(out), out[0]["id"]), (30, 2))

    def test_names_to_hide_are_looked_up_once_for_many_lines(self):
        calls = []
        fake = mock.Mock(private_names=lambda: calls.append(1) or ["zed"])
        with mock.patch.object(core, "_names", (float("-inf"), [])):
            for _ in range(20):
                self.assertEqual(core._private_names(fake), ["zed"])
        self.assertEqual(len(calls), 1)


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
        self.assertEqual(len(env.devices.list()), 1, "the phone checked the computer's fingerprint BEFORE sending anything: no password, no token spent")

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
                Direct(env, ip="192.168.1.50").pair(f"https://x:1/pair#t=bad{_}&k={core.fingerprint(env.app.id_pub)}", "x")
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
        for need in ("UMask=0077", "MemoryMax=", "TasksMax="):
            self.assertIn(need, unit)
        self.assertNotIn("0.0.0.0", unit)

    def test_unit_does_not_block_unix_chkpwd(self):
        """pam_unix runs the setgid-shadow unix_chkpwd as the unprivileged user; NoNewPrivileges would break every pairing."""
        unit = (LIB.parents[2] / ".." / "etc" / "systemd" / "user" / "obuntu-phone.service").resolve().read_text()
        active = [l.strip() for l in unit.splitlines() if l.strip() and not l.lstrip().startswith("#")]
        self.assertNotIn("NoNewPrivileges=yes", active)
        # every one of these makes a systemd --user service run with no_new_privs (seccomp / user-namespace sandboxing)
        banned = ("CapabilityBoundingSet", "PrivateUsers", "ProtectHome", "ProtectSystem", "PrivateTmp", "ProtectKernel", "ProtectControlGroups",
                  "ProtectClock", "ProtectHostname", "ProtectProc", "ProcSubset", "Restrict", "LockPersonality", "SystemCall", "MemoryDenyWriteExecute",
                  "NoExecPaths", "ReadOnlyPaths", "InaccessiblePaths", "ReadWritePaths", "PrivateDevices", "PrivateNetwork", "MountFlags")
        self.assertFalse([l for l in active if l.startswith(banned)])


# =========================================================================== SSL: the local CA, the setup page, Tailscale's certificate

def make_pki(test: unittest.TestCase, addrs=("192.168.1.2", "100.64.0.5"), names=("laptop.tail1234.ts.net",)):
    d = pathlib.Path(tempfile.mkdtemp(prefix="pki-")); test.addCleanup(shutil.rmtree, d, True)
    ident = core.load_or_create_key(d / "identity.pem")
    leaf = core.ensure_cert(ident, list(addrs), d / "server-cert.pem", names=list(names))
    return d, ident, core.x509.load_pem_x509_certificate(leaf.read_bytes()), core.x509.load_pem_x509_certificate((d / "ca.pem").read_bytes())


class LocalCA(unittest.TestCase):
    def test_root_ca_is_a_real_constrained_ca(self):
        d, ident, leaf, ca = make_pki(self)
        x = core.x509
        self.assertEqual(ca.subject.rfc4514_string(), "CN=Obuntu Phone CA")
        bc = ca.extensions.get_extension_for_class(x.BasicConstraints)
        self.assertTrue(bc.critical and bc.value.ca and bc.value.path_length == 0)
        ku = ca.extensions.get_extension_for_class(x.KeyUsage).value
        self.assertTrue(ku.key_cert_sign and ku.crl_sign and not ku.digital_signature)
        self.assertTrue(ca.extensions.get_extension_for_class(x.SubjectKeyIdentifier))
        self.assertAlmostEqual((ca.not_valid_after_utc - ca.not_valid_before_utc).days, 3650, delta=1)
        nc = ca.extensions.get_extension_for_class(x.NameConstraints)
        self.assertTrue(nc.critical, "the CA may only vouch for private addresses and tailnet names")
        for f in ("ca.pem", "ca-key.pem", "identity.pem", "server-cert.pem"):
            self.assertEqual(oct((d / f).stat().st_mode & 0o777), oct(0o600), f)
        again = core.ensure_cert(ident, ["192.168.1.2", "100.64.0.5"], d / "server-cert.pem", names=["laptop.tail1234.ts.net"])
        self.assertEqual(core.x509.load_pem_x509_certificate((d / "ca.pem").read_bytes()).fingerprint(core.hashes.SHA256()), ca.fingerprint(core.hashes.SHA256()),
                         "the CA is made once and kept (phones install it once)")
        self.assertEqual(again.read_bytes(), (d / "server-cert.pem").read_bytes())

    def test_leaf_is_signed_by_the_ca_and_phone_compliant(self):
        d, ident, leaf, ca = make_pki(self)
        x = core.x509
        self.assertEqual(leaf.issuer, ca.subject)
        leaf.verify_directly_issued_by(ca)
        bc = leaf.extensions.get_extension_for_class(x.BasicConstraints).value
        self.assertFalse(bc.ca)
        self.assertEqual(list(leaf.extensions.get_extension_for_class(x.ExtendedKeyUsage).value), [x.oid.ExtendedKeyUsageOID.SERVER_AUTH])
        ku = leaf.extensions.get_extension_for_class(x.KeyUsage).value
        self.assertTrue(ku.digital_signature and not ku.key_cert_sign)
        self.assertEqual(leaf.extensions.get_extension_for_class(x.AuthorityKeyIdentifier).value.key_identifier,
                         ca.extensions.get_extension_for_class(x.SubjectKeyIdentifier).value.digest)
        days = (leaf.not_valid_after_utc - leaf.not_valid_before_utc).days
        self.assertLessEqual(days, 397, "iOS and Android refuse longer-lived server certificates")
        self.assertAlmostEqual(days, 365, delta=1)
        san = leaf.extensions.get_extension_for_class(x.SubjectAlternativeName).value
        self.assertEqual({str(i) for i in san.get_values_for_type(x.IPAddress)}, {"192.168.1.2", "100.64.0.5"})
        self.assertEqual(san.get_values_for_type(x.DNSName), ["laptop.tail1234.ts.net"])
        self.assertEqual(core.pub_raw(leaf.public_key()), core.pub_raw(ident), "the identity key stays the key: the QR fingerprint and signatures are unchanged")

    def test_a_phone_that_trusts_the_ca_accepts_the_leaf_for_its_names_only(self):
        d, ident, leaf, ca = make_pki(self)
        from cryptography.x509 import verification as v
        store = v.Store([ca])
        for subject in (x509_ip("192.168.1.2"), x509_ip("100.64.0.5"), core.x509.DNSName("laptop.tail1234.ts.net")):
            v.PolicyBuilder().store(store).build_server_verifier(subject).verify(leaf, [])
        for bad in (core.x509.DNSName("evil.example.com"), x509_ip("8.8.8.8")):
            with self.assertRaises(v.VerificationError):
                v.PolicyBuilder().store(store).build_server_verifier(bad).verify(leaf, [])
        # a certificate the CA was never asked about, for a public name, is refused whoever signed it (name constraints)
        ca2, ckey = core.ensure_ca(d)
        now = core._now()
        evil = (core.x509.CertificateBuilder().subject_name(core.x509.Name([])).issuer_name(ca2.subject).public_key(ident.public_key())
                .serial_number(core.x509.random_serial_number()).not_valid_before(now).not_valid_after(now + core.datetime.timedelta(days=30))
                .add_extension(core.x509.SubjectAlternativeName([core.x509.DNSName("bank.example.com")]), critical=True)
                .add_extension(core.x509.ExtendedKeyUsage([core.x509.oid.ExtendedKeyUsageOID.SERVER_AUTH]), critical=False)
                .sign(ckey, core.hashes.SHA256()))
        with self.assertRaises(v.VerificationError):
            v.PolicyBuilder().store(store).build_server_verifier(core.x509.DNSName("bank.example.com")).verify(evil, [])

    @unittest.skipUnless(shutil.which("openssl"), "openssl not installed")
    def test_openssl_verifies_the_chain_like_a_phone_would(self):
        d, ident, leaf, ca = make_pki(self)
        r = subprocess.run(["openssl", "verify", "-CAfile", str(d / "ca.pem"), "-purpose", "sslserver", "-verify_ip", "192.168.1.2", str(d / "server-cert.pem")],
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        r = subprocess.run(["openssl", "verify", "-CAfile", str(d / "ca.pem"), "-purpose", "sslserver", "-verify_hostname", "bank.example.com", str(d / "server-cert.pem")],
                           capture_output=True, text=True)
        self.assertNotEqual(r.returncode, 0)

    def test_old_self_signed_certificate_is_replaced_and_leaf_is_renewed(self):
        d = pathlib.Path(tempfile.mkdtemp()); self.addCleanup(shutil.rmtree, d, True)
        ident = core.load_or_create_key(d / "identity.pem")
        name = core.x509.Name([core.x509.NameAttribute(core.NameOID.COMMON_NAME, "Obuntu phone companion")])
        now = core._now()
        old = (core.x509.CertificateBuilder().subject_name(name).issuer_name(name).public_key(ident.public_key()).serial_number(1)
               .not_valid_before(now).not_valid_after(now + core.datetime.timedelta(days=365)).sign(ident, core.hashes.SHA256()))
        (d / "c.pem").write_bytes(old.public_bytes(core.serialization.Encoding.PEM))
        core.ensure_cert(ident, ["192.168.1.2"], d / "c.pem")
        new = core.x509.load_pem_x509_certificate((d / "c.pem").read_bytes())
        self.assertNotEqual(new.issuer, new.subject, "the old non-CA self-signed certificate is gone")
        first = new.fingerprint(core.hashes.SHA256())
        with mock.patch.object(core, "_now", lambda: now + core.datetime.timedelta(days=340)):       # under 30 days left
            core.ensure_cert(ident, ["192.168.1.2"], d / "c.pem")
        self.assertNotEqual(core.x509.load_pem_x509_certificate((d / "c.pem").read_bytes()).fingerprint(core.hashes.SHA256()), first, "renewed")

    def test_mobileconfig_is_a_valid_apple_profile_with_the_root(self):
        d, ident, leaf, ca = make_pki(self)
        der = core.ca_der(d)
        prof = __import__("plistlib").loads(core.mobileconfig(der))
        self.assertEqual(prof["PayloadType"], "Configuration")
        root = prof["PayloadContent"][0]
        self.assertEqual((root["PayloadType"], root["PayloadContent"]), ("com.apple.security.root", der))
        self.assertTrue(prof["PayloadUUID"] and root["PayloadUUID"] and prof["PayloadUUID"] != root["PayloadUUID"])
        self.assertTrue(core.mobileconfig(der).startswith(b"<?xml"))


def x509_ip(a: str):
    return core.x509.IPAddress(__import__("ipaddress").ip_address(a))


class SetupPage(unittest.TestCase):
    """The plain-HTTP certificate setup port: read-only, public certificate only, nothing else."""

    def start(self, **state):
        env = Env(self)
        core.ensure_cert(env.app.identity, ["127.0.0.1"], env.cfg / "server-cert.pem")
        lis = server.Listener("127.0.0.1", 0, server.SetupApp(env.app, 47800), None)
        th = threading.Thread(target=lis.serve_forever, kwargs={"poll_interval": 0.1}, daemon=True); th.start()
        self.addCleanup(lambda: (lis.shutdown(), lis.server_close()))
        return env, lis.server_address[1]

    def get(self, port, path, method="GET", body=None):
        import http.client
        c = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
        c.request(method, path, body=body, headers={"Host": f"192.168.1.9:{port}"})
        r = c.getresponse()
        data = r.read()
        c.close()
        return r.status, {k.lower(): v for k, v in r.getheaders()}, data

    def test_setup_page_has_one_tap_buttons_and_the_steps(self):
        env, port = self.start()
        for path in ("/", "/setup"):
            st, h, body = self.get(port, path)
            self.assertEqual(st, 200)
            page = body.decode()
            self.assertIn('href="/ca.mobileconfig"', page)
            self.assertIn('href="/ca.crt"', page)
            for need in ("iPhone", "Android", "Certificate Trust Settings", "full trust", "Encryption &amp; credentials", "Install a certificate", "CA certificate",
                         "General", "About"):
                self.assertIn(need, page)
            self.assertIn('href="https://192.168.1.9:47800/"', page, "a link straight to the app on the HTTPS port, on the host the phone used")
            self.assertNotRegex(page, r"<script|onclick=|<form|<input", "nothing to run, nothing to type")
            self.assertIn("default-src 'none'", h["content-security-policy"])
            self.assertNotIn("script-src", h["content-security-policy"])

    def test_ca_files_are_the_public_certificate(self):
        env, port = self.start()
        d = env.cfg
        core.ensure_ca(d)
        st, h, body = self.get(port, "/ca.crt")
        self.assertEqual((st, h["content-type"]), (200, "application/x-x509-ca-cert"))
        self.assertEqual(body, core.ca_der(d))
        st, h, body = self.get(port, "/ca.mobileconfig")
        self.assertEqual((st, h["content-type"]), (200, "application/x-apple-aspen-config"))
        prof = __import__("plistlib").loads(body)
        self.assertEqual(prof["PayloadContent"][0]["PayloadContent"], core.ca_der(d))
        for _, _, b in (self.get(port, "/ca.crt"), self.get(port, "/ca.mobileconfig")):
            self.assertNotIn(b"PRIVATE KEY", b)
        # the same two files on the HTTPS app too
        self.assertEqual(env.app.handle("GET", "/ca.crt", {}, b"", "127.0.0.1")[2], core.ca_der(d))
        self.assertEqual(env.app.handle("GET", "/ca.mobileconfig", {}, b"", "127.0.0.1")[1]["Content-Type"], "application/x-apple-aspen-config")

    def test_no_api_no_secret_no_token_on_the_http_port(self):
        env, port = self.start()
        token, _ = core.new_pairing(env.run)
        everything = b""
        for path in ("/api/cards", "/api/pair", "/api/pairkey", "/api/session", "/api/answer", "/api/password", "/api/notifications", "/pair", "/app.js",
                     "/client.js", "/identity.pem", "/enc.pem", "/ca-key.pem", "/server-cert.pem", "/devices.json", "/pairing.json", "/status.json",
                     "/../etc/passwd", "/%2e%2e/etc/passwd", "/ca.crt/../ca-key.pem", "/index.html"):
            st, _, body = self.get(port, path)
            self.assertEqual(st, 404, path)
            everything += body
        for method in ("POST", "PUT", "DELETE"):
            st, _, body = self.get(port, "/api/pair", method=method, body=b"{}" if method != "DELETE" else None)
            self.assertIn(st, (405, 501), method)
        st, _, page = self.get(port, "/setup")
        everything += page
        self.assertNotIn(token.encode(), everything)
        self.assertNotIn(b"PRIVATE KEY", everything)
        self.assertEqual(sorted(p for p in ("/", "/setup", "/ca.crt", "/ca.mobileconfig") if self.get(port, p)[0] == 200), ["/", "/ca.crt", "/ca.mobileconfig", "/setup"])

    def test_private_clients_only_and_only_while_the_companion_is_on(self):
        env, port = self.start()
        app = server.SetupApp(env.app, 47800)
        self.assertEqual(app.handle("GET", "/setup", {"host": "x:1"}, b"", "8.8.8.8")[0], 403)
        env.state["enabled"] = False
        env.app._gate = (0.0, False, "")
        self.assertEqual(self.get(port, "/setup")[0], 403)

    def test_host_header_cannot_inject_into_the_page(self):
        env, port = self.start()
        app = server.SetupApp(env.app, 47800)
        for host in ('"><script>alert(1)</script>', "a b", "x/../y", "h:1;rm"):
            self.assertEqual(app.handle("GET", "/setup", {"host": host}, b"", "127.0.0.1")[0], 400, host)
        st, _, body = app.handle("GET", "/setup", {"host": "[fd00::5]:47801"}, b"", "127.0.0.1")
        self.assertIn(b'href="https://[fd00::5]:47800/"', body)


def free_pair_of_ports() -> int:
    import socket
    for _ in range(50):
        p = socket_free_port()
        s = socket.socket()
        try:
            s.bind(("127.0.0.1", p + 1))
            s.close()
            return p
        except OSError:
            s.close()
    raise RuntimeError("no free port pair")


class TlsTiers(unittest.TestCase):
    STATUS = {"Self": {"DNSName": "laptop.tail1234.ts.net."}, "CertDomains": ["laptop.tail1234.ts.net"]}

    def test_tailscale_cert_needs_cert_domains_and_is_kept_private_and_renewed(self):
        d = pathlib.Path(tempfile.mkdtemp()); self.addCleanup(shutil.rmtree, d, True)
        calls = []

        def runner(argv):
            calls.append(argv[:2])
            if argv[:3] == ["tailscale", "status", "--json"]:
                return 0, json.dumps(self.STATUS)
            ident = core.load_or_create_key(d / "ident.pem")
            ca_dir = d / "tscert"; ca_dir.mkdir(exist_ok=True)
            core.ensure_cert(ident, [], pathlib.Path(argv[argv.index("--cert-file") + 1]), names=["laptop.tail1234.ts.net"], ca_dir=ca_dir)
            pathlib.Path(argv[argv.index("--key-file") + 1]).write_text("key")
            os.chmod(argv[argv.index("--key-file") + 1], 0o644)
            os.chmod(argv[argv.index("--cert-file") + 1], 0o644)
            return 0, ""
        got = server.tailscale_https(d, runner)
        self.assertEqual(got[0], "laptop.tail1234.ts.net")
        for f in (got[1], got[2]):
            self.assertEqual(oct(f.stat().st_mode & 0o777), oct(0o600))
        self.assertEqual([c for c in calls if c[1] == "cert"], [["tailscale", "cert"]])
        calls.clear()
        self.assertIsNotNone(server.tailscale_https(d, runner))
        self.assertEqual([c for c in calls if c[1] == "cert"], [], "a certificate with 30+ days left is not fetched again")
        with mock.patch.object(core, "_now", lambda: core._now.__wrapped__() if False else __import__("datetime").datetime.now(__import__("datetime").timezone.utc) + __import__("datetime").timedelta(days=350)):
            server.tailscale_https(d, runner)
        self.assertEqual([c for c in calls if c[1] == "cert"], [["tailscale", "cert"]], "renewed when under 30 days are left")

    def test_tailscale_https_is_off_when_the_tailnet_has_no_cert_domain(self):
        d = pathlib.Path(tempfile.mkdtemp()); self.addCleanup(shutil.rmtree, d, True)
        called = []

        def runner(argv):
            called.append(argv)
            return 0, json.dumps({"Self": {"DNSName": "laptop.tail1234.ts.net."}, "CertDomains": []})
        self.assertIsNone(server.tailscale_https(d, runner))
        self.assertEqual([a for a in called if a[1] == "cert"], [], "never asks Tailscale for a certificate it would refuse")
        self.assertIsNone(server.tailscale_https(d, lambda a: (0, json.dumps({"Self": {"DNSName": "laptop.tail1234.ts.net."}, "CertDomains": ["other.ts.net"]}))))
        self.assertIsNone(server.tailscale_https(d, lambda a: (127, "")))

    def serve_with(self, ts, iface_name, trusted_expected):
        env = Env(self)
        port = free_pair_of_ports()
        cfgs = {"enabled": True, "interfaces": [iface_name], "port": port}
        ifs = [{"name": iface_name, "kind": "tailscale" if iface_name.startswith("tailscale") else "lan", "addrs": ["127.0.0.1"]}]
        stop = threading.Event()
        err = io.StringIO()
        res: list[int] = []
        with mock.patch.object(core, "load_config", lambda p=None: dict(cfgs)), mock.patch.object(core, "policy_allows", lambda: (True, "")), \
             mock.patch.object(core, "list_interfaces", lambda runner=None: ifs), mock.patch.object(core, "config_dir", lambda: env.cfg), \
             mock.patch.object(core, "run_dir", lambda: env.run), mock.patch.object(server, "tailscale_https", lambda d, runner=None: ts(env)), redirect_stderr(err):
            th = threading.Thread(target=lambda: res.append(server.serve(allow_loopback=True, interval=0.2, stop=stop)))
            th.start()
            for _ in range(60):
                if (env.run / "status.json").is_file():
                    break
                time.sleep(0.1)
            st = json.loads((env.run / "status.json").read_text())
            self.assertTrue((env.run / "perm.sock").exists(), "the permission bus socket")
            self.assertEqual(oct((env.run / "perm.sock").stat().st_mode & 0o777), oct(0o600))
            import socket as so
            with so.create_connection(("127.0.0.1", port + 1), timeout=3):
                pass                                                                  # the setup page port is up on the same address
            with self.assertRaises(OSError):
                so.create_connection(("127.0.0.2", port + 1), timeout=1)               # ... and only on it, never on every address
            import http.client
            c = http.client.HTTPConnection("127.0.0.1", port + 1, timeout=5)
            c.request("GET", "/ca.crt"); r = c.getresponse(); body = r.read(); c.close()
            self.assertEqual((r.status, body), (200, core.ca_der(env.cfg)))
            cfgs["enabled"] = False
            th.join(timeout=10)
            self.assertFalse(th.is_alive())
        self.assertNotIn("0.0.0.0", err.getvalue())
        self.assertEqual(st["urls"][0]["trusted"], trusted_expected, st)
        return env, st, port

    def test_without_tailscale_https_it_is_the_local_ca_and_the_setup_url_is_published(self):
        env, st, port = self.serve_with(lambda e: None, "lan9", "local-ca")
        self.assertEqual(st["urls"][0]["url"], f"https://127.0.0.1:{port}")
        self.assertEqual(st["setup"][0]["url"], f"http://127.0.0.1:{port + 1}/setup")
        leaf = core.x509.load_pem_x509_certificate((env.cfg / "server-cert.pem").read_bytes())
        self.assertEqual(leaf.issuer.rfc4514_string(), "CN=Obuntu Phone CA")

    def test_with_tailscale_https_the_ts_net_url_is_primary_and_trusted(self):
        def ts(env):
            ident = core.load_or_create_key(env.cfg / "identity.pem")
            cert = core.ensure_cert(ident, ["127.0.0.1"], env.cfg / "ts-cert.pem", names=["laptop.tail1234.ts.net"], ca_dir=env.tmp / "other-ca")
            return "laptop.tail1234.ts.net", cert, env.cfg / "identity.pem"
        env, st, port = self.serve_with(ts, "tailscale0", "tailscale")
        self.assertEqual(st["urls"][0], {"iface": "tailscale0", "url": f"https://laptop.tail1234.ts.net:{port}", "trusted": "tailscale"})
        leaf = core.x509.load_pem_x509_certificate((env.cfg / "server-cert.pem").read_bytes())
        self.assertIn("laptop.tail1234.ts.net", leaf.extensions.get_extension_for_class(core.x509.SubjectAlternativeName).value.get_values_for_type(core.x509.DNSName),
                      "the local-CA certificate also names the tailnet name (for a phone on Wi-Fi)")


# =========================================================================== pairing: the QR AND the laptop user's password

class SecondFactor(unittest.TestCase):
    def raw_pair(self, env, token, nonce, name, key, ct, ip="127.0.0.1"):
        body = json.dumps({"token": token, "name": name, "pub": core.b64u(core.pub_raw(key)), "nonce": nonce,
                           "sig": core.b64u(core.sign(key, core.pair_message(token, name, nonce))), "pw": core.b64u(ct)}).encode()
        return env.app.handle("POST", "/api/pair", {}, body, ip)

    def test_valid_qr_and_valid_password_pair(self):
        env = Env(self)
        ph = Direct(env)
        r = ph.pair(env.qr(), "Alice", LOGIN_PW)
        self.assertEqual(ph.login_user, "tester", "the phone is shown which account it is typing the password for")
        self.assertEqual(len(env.devices.list()), 1)
        self.assertEqual(env.pam_calls[0][0], "tester")

    def test_wrong_password_is_refused_and_the_qr_survives_for_a_retry(self):
        env = Env(self)
        qr = env.qr()
        with self.assertRaises(standin_phone.PhoneError):
            Direct(env).pair(qr, "Mallory", "not-the-password")
        self.assertEqual(env.devices.list(), [], "a scanned QR alone pairs nothing")
        self.assertGreater(core.pairing_active(env.run), 100, "the token is not spent by a wrong password")
        Direct(env).pair(qr, "Alice", LOGIN_PW)                    # the owner types it right
        self.assertEqual([d["name"] for d in env.devices.list()], ["Alice"])
        with self.assertRaises(standin_phone.PhoneError):
            Direct(env).pair(qr, "Again", LOGIN_PW)                # and the token is now spent

    def test_the_password_alone_is_not_enough_either(self):
        env = Env(self)
        with self.assertRaises(standin_phone.PhoneError):
            Direct(env).pair(f"https://x:1/pair#t={'A' * 20}&k={core.fingerprint(env.app.id_pub)}", "x", LOGIN_PW)       # no live QR token
        self.assertEqual(env.pam_calls, [], "the password is not even checked without the QR's token")
        self.assertEqual(env.devices.list(), [])

    def test_a_request_without_a_password_is_refused(self):
        env = Env(self)
        tok, _ = core.new_pairing(env.run)
        key = core.ec.generate_private_key(core.ec.SECP256R1())
        nonce = core.b64u(os.urandom(16))
        body = json.dumps({"token": tok, "name": "x", "pub": core.b64u(core.pub_raw(key)), "nonce": nonce,
                           "sig": core.b64u(core.sign(key, core.pair_message(tok, "x", nonce)))}).encode()
        self.assertEqual(env.app.handle("POST", "/api/pair", {}, body, "127.0.0.1")[0], 401)
        self.assertEqual((env.devices.list(), env.pam_calls), ([], []))

    def test_the_password_is_bound_to_this_token_and_nonce(self):
        env = Env(self)
        tok, _ = core.new_pairing(env.run)
        key = core.ec.generate_private_key(core.ec.SECP256R1())
        nonce = core.b64u(os.urandom(16))
        for bind in (core.pair_bind("another-token", nonce), core.pair_bind(tok, "other" * 5), "pair", tok):
            ct = core.encrypt_password(env.app.enc_pub, LOGIN_PW.encode(), bind)
            st, _, _ = self.raw_pair(env, tok, nonce, "x", key, ct)
            self.assertEqual(st, 401, bind)
        self.assertEqual(env.pam_calls, [], "a replayed or re-bound ciphertext never reaches PAM")
        ct = core.encrypt_password(env.app.enc_pub, LOGIN_PW.encode(), core.pair_bind(tok, nonce))
        self.assertEqual(self.raw_pair(env, tok, nonce, "x", key, ct)[0], 200)

    def test_five_wrong_passwords_in_five_minutes_lock_pairing_and_burn_the_qr(self):
        env = Env(self)
        qr = env.qr()
        for i in range(5):
            env.app.pair_global.state.clear(); env.app.lockout.fails.clear(); env.app.lockout.until.clear()
            with self.assertRaises(standin_phone.PhoneError):
                Direct(env, ip=f"192.168.1.{10 + i}").pair(qr, "x", f"guess{i}")
        self.assertEqual(core.pairing_active(env.run), 0, "the QR is burnt when guessing starts to look like an attack")
        qr2 = env.qr()
        calls = len(env.pam_calls)
        env.app.pair_global.state.clear()
        ph = Direct(env, ip="192.168.1.99")
        with self.assertRaises(standin_phone.PhoneError):
            ph.pair(qr2, "Alice", LOGIN_PW)                          # even the right password: held for five minutes
        self.assertEqual(ph.last_status, 429)
        self.assertEqual(len(env.pam_calls), calls)
        env.app.pw_lockout.until.clear()                              # the five minutes pass
        env.app.pair_global.state.clear()
        Direct(env, ip="192.168.1.99").pair(env.qr(), "Alice", LOGIN_PW)

    def test_the_password_buffer_is_zeroed_and_never_logged_or_stored(self):
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            env = Env(self)
            Direct(env).pair(env.qr(), "Alice", LOGIN_PW)
            with self.assertRaises(standin_phone.PhoneError):
                Direct(env, ip="192.168.1.7").pair(env.qr(), "Bob", "wrong-" + LOGIN_PW)
        for _, buf in env.pam_calls:
            self.assertEqual(set(buf), {0}, "zeroed as soon as PAM had it")
        self.assertNotIn(LOGIN_PW, out.getvalue() + err.getvalue())
        for root in (env.tmp, pathlib.Path(os.environ["HOME"]), pathlib.Path(os.environ["XDG_RUNTIME_DIR"])):
            for p in root.rglob("*"):
                if p.is_file():
                    self.assertNotIn(LOGIN_PW.encode(), p.read_bytes(), str(p))

    def test_pair_key_is_public_signed_and_names_the_account(self):
        env = Env(self)
        st, _, body = env.app.handle("GET", "/api/pairkey", {}, b"", "127.0.0.1")
        j = json.loads(body)
        self.assertEqual((st, j["user"]), (200, "tester"))
        srv = core.unb64u(j["srv_pub"])
        self.assertTrue(core.verify_sig(srv, core.enc_message(core.unb64u(j["enc_pub"])), core.unb64u(j["enc_sig"])))
        self.assertEqual(set(j), {"srv_pub", "enc_pub", "enc_sig", "user", "require_pq"})

    def test_pam_conversation_hands_over_the_password_and_zeroes_it(self):
        """core.pam_verify against a stand-in libpam: the conversation answers a hidden prompt with the password, and the
        caller's buffer is back to its length and all zeros afterwards."""
        import ctypes
        seen: list[bytes] = []
        libc = ctypes.CDLL(None)

        class FakePam:
            def __init__(self, ok: bytes):
                self.ok, self.cv = ok, None
                self.pam_start = self._f(self._start)
                self.pam_authenticate = self._f(self._auth)
                self.pam_end = self._f(lambda h, rc: 0)

            @staticmethod
            def _f(fn):
                def w(*a):
                    return fn(*a)
                return w

            def _start(self, svc, user, conv, handle):
                self.cv = conv._obj
                return 0

            def _auth(self, handle, flags):
                conv = self.cv.conv
                Msg = conv.argtypes[1]._type_._type_
                msg = Msg(1, b"Password: ")
                arr = (ctypes.POINTER(Msg) * 1)(ctypes.pointer(msg))
                resp = ctypes.POINTER(conv.argtypes[2]._type_._type_)()
                rc = conv(1, arr, ctypes.byref(resp), None)
                got = ctypes.string_at(resp[0].resp) if resp and resp[0].resp else b""
                seen.append(got)
                libc.free.argtypes = [ctypes.c_void_p]
                libc.free(resp[0].resp); libc.free(ctypes.cast(resp, ctypes.c_void_p))
                return 0 if rc == 0 and got == self.ok else 7

        fake = FakePam(b"s3cret-pw")
        real_cdll = ctypes.CDLL
        with mock.patch.object(core, "login_user", lambda: "tester"), \
             mock.patch.object(core.ctypes, "CDLL", lambda name, *a, **k: fake if "pam" in str(name) else real_cdll(name, *a, **k)):
            good = bytearray(b"s3cret-pw")
            self.assertTrue(core.pam_verify("tester", good))
            self.assertEqual((len(good), set(good)), (9, {0}))
            bad = bytearray(b"nope")
            self.assertFalse(core.pam_verify("tester", bad))
            self.assertEqual(set(bad), {0})
            for refused in (bytearray(), bytearray(b"a\0b"), bytearray(b"x" * 2000)):
                self.assertFalse(core.pam_verify("tester", refused))
            self.assertFalse(core.pam_verify("someone-else", bytearray(b"s3cret-pw")), "only the logged-in user's own password counts")
        self.assertEqual(seen, [b"s3cret-pw", b"nope"])

    def test_pam_fails_closed_without_libpam(self):
        with mock.patch.object(core, "login_user", lambda: "tester"), mock.patch.object(core.ctypes, "CDLL", side_effect=OSError):
            self.assertFalse(core.pam_verify("tester", bytearray(b"x")))
        env = Env(self)
        env.app.pam = lambda u, p: (_ for _ in ()).throw(RuntimeError("pam exploded"))
        with self.assertRaises(standin_phone.PhoneError):
            Direct(env).pair(env.qr(), "x", LOGIN_PW)
        self.assertEqual(env.devices.list(), [])


class Installable(unittest.TestCase):
    def test_manifest_and_icons_make_a_standalone_home_screen_app(self):
        m = json.loads((WEB / "manifest.webmanifest").read_text())
        self.assertEqual((m["display"], m["start_url"], m["scope"]), ("standalone", "/", "/"))
        self.assertTrue(m["theme_color"] and m["background_color"] and m["name"] and m["short_name"])
        kinds = {(i["type"], i["sizes"]) for i in m["icons"]}
        self.assertIn(("image/svg+xml", "any"), kinds)
        self.assertIn(("image/png", "192x192"), kinds)
        self.assertIn(("image/png", "512x512"), kinds)
        for i in m["icons"]:
            self.assertTrue((WEB / i["src"].lstrip("/")).is_file(), i["src"])
        for f in ("icon-180.png", "icon-192.png", "icon-512.png"):
            self.assertEqual((WEB / f).read_bytes()[:8], b"\x89PNG\r\n\x1a\n")
        html = (WEB / "index.html").read_text()
        for need in ('rel="manifest" href="/manifest.webmanifest"', 'name="apple-mobile-web-app-capable" content="yes"', 'rel="apple-touch-icon" href="/icon-180.png"',
                     'name="mobile-web-app-capable"', 'name="theme-color"', 'id="loginPw"', 'type="password"'):
            self.assertIn(need, html)

    def test_the_server_serves_them(self):
        env = Env(self)
        for path, ctype in (("/manifest.webmanifest", "application/manifest+json"), ("/icon.svg", "image/svg+xml"), ("/icon-180.png", "image/png"),
                            ("/icon-192.png", "image/png"), ("/icon-512.png", "image/png")):
            st, h, body = env.app.handle("GET", path, {}, b"", "127.0.0.1")
            self.assertEqual((st, h["Content-Type"]), (200, ctype), path)
            self.assertTrue(body)


if __name__ == "__main__":
    unittest.main()
