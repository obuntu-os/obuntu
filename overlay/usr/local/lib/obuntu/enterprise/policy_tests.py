"""Offline tests for obuntu-policy (`obuntu-policy self-test` or `python3 -m unittest enterprise.policy_tests` from lib/obuntu).

Everything runs in temporary directories with a fake command runner: no network,
no root, nothing on the real system is read for writing or changed.
"""
from __future__ import annotations

import base64
import datetime as dt
import hashlib
import importlib.machinery
import importlib.util
import json
import os
import pathlib
import sys
import tempfile
import unittest

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))  # .../lib/obuntu

from enterprise import policy as op          # noqa: E402
from enterprise import enforcers as pe       # noqa: E402

try:
    from cryptography.hazmat.primitives import serialization
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
except ImportError:                  # pragma: no cover
    Ed25519PrivateKey = None

NOW = dt.datetime(2026, 12, 15, 12, 0, tzinfo=dt.timezone.utc)


def make_key():
    sk = Ed25519PrivateKey.generate()
    pk = sk.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
    kid = os.urandom(8)
    pub = "untrusted comment: test key\n" + base64.b64encode(b"Ed" + kid + pk).decode() + "\n"
    return sk, kid, pub


def sign(sk, kid, data: bytes, prehash=True, comment="timestamp:0\tfile:policy.toml") -> str:
    msg = hashlib.blake2b(data, digest_size=64).digest() if prehash else data
    sig = sk.sign(msg)
    g = sk.sign(sig + comment.encode())
    return ("untrusted comment: test\n" + base64.b64encode((b"ED" if prehash else b"Ed") + kid + sig).decode()
            + f"\ntrusted comment: {comment}\n" + base64.b64encode(g).decode() + "\n")


def policy_text(serial=5, org="Example Ltd", expires="2036-01-15T00:00:00Z", extra="") -> str:
    return f'''schema = 1
org = "{org}"
serial = {serial}
issued = 2026-12-15T10:00:00Z
expires = {expires}
targets = []

[lock]
keys = ["screen.*", "ai.*", "usb.storage"]

[screen]
lock_after_seconds = 300

[usb]
storage = "block"
allow = ["1050:*"]

[firewall]
enabled = true
default_incoming = "deny"
allow = [{{ port = 22, proto = "tcp", from = "10.0.0.0/8" }}]

[ai]
mode = "local"
allow_cloud_providers = false
approved_cloud_providers = []
allow_cloud_screenshots = false

[voice]
cloud_dictation = false

[browser]
homepage = "https://intranet.example.ltd"
block_other_extensions = true
firefox_extension_allowlist = ["uBlock0@raymondhill.net"]
{extra}'''


class FakeRunner:
    def __init__(self, fail_on: str | None = None):
        self.calls = []
        self.fail_on = fail_on

    def __call__(self, argv):
        self.calls.append(list(argv))
        if self.fail_on and self.fail_on in " ".join(argv):
            return 1, "simulated failure"
        return 0, ""


def load_cli():
    path = HERE.parents[2] / "bin/obuntu-policy"
    if not path.exists():
        path = pathlib.Path("/usr/local/bin/obuntu-policy")
    loader = importlib.machinery.SourceFileLoader("obuntu_policy_cli", str(path))
    spec = importlib.util.spec_from_loader("obuntu_policy_cli", loader)
    mod = importlib.util.module_from_spec(spec)
    loader.exec_module(mod)
    return mod


@unittest.skipIf(Ed25519PrivateKey is None, "python3-cryptography not installed")
class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.tmp.name)
        self.paths = op.Paths(self.root)
        self.sk, self.kid, self.pub = make_key()
        for d in ("etc/firefox/policies", "etc/chromium/policies/managed", "etc/apt/sources.list.d"):
            (self.root / d).mkdir(parents=True)
        (self.root / "etc/firefox/policies/policies.json").write_text(
            json.dumps({"policies": {"DisableTelemetry": True}}))
        (self.root / "etc/apt/sources.list.d/ubuntu.sources").write_text(
            "Types: deb\nURIs: http://archive.ubuntu.com/ubuntu\nSuites: resolute\nComponents: main\n")
        (self.root / "etc/apt/sources.list.d/random.list").write_text("deb [arch=amd64] https://evil.example/apt stable main\n")
        self.configure()

    def tearDown(self):
        self.tmp.cleanup()

    def configure(self, **kw):
        cfg = {"org": "Example Ltd", "url": "", "pubkeys": [self.pub.splitlines()[1]], "host_groups": []}
        cfg.update(kw)
        op.atomic_write(self.paths.source_cfg, json.dumps(cfg))


class SignatureTests(Base):
    def test_roundtrip_prehashed_and_legacy(self):
        data = policy_text().encode()
        for pre in (True, False):
            info = op.verify_signature(data, sign(self.sk, self.kid, data, pre), [self.pub])
            self.assertEqual(info["prehashed"], pre)
            self.assertEqual(info["key_id"], self.kid[::-1].hex().upper())

    def test_tampered_policy_rejected(self):
        data = policy_text().encode()
        sig = sign(self.sk, self.kid, data)
        with self.assertRaisesRegex(op.PolicyError, "does not match"):
            op.verify_signature(data.replace(b'"local"', b'"cloud"'), sig, [self.pub])

    def test_tampered_trusted_comment_rejected(self):
        data = policy_text().encode()
        sig = sign(self.sk, self.kid, data).replace("timestamp:0", "timestamp:9")
        with self.assertRaisesRegex(op.PolicyError, "trusted comment"):
            op.verify_signature(data, sig, [self.pub])

    def test_untrusted_key_rejected(self):
        data = policy_text().encode()
        sk2, kid2, _ = make_key()
        with self.assertRaisesRegex(op.PolicyError, "does not trust"):
            op.verify_signature(data, sign(sk2, kid2, data), [self.pub])
        with self.assertRaisesRegex(op.PolicyError, "no trusted"):
            op.verify_signature(data, sign(self.sk, self.kid, data), [])

    def test_openssl_fallback(self):
        if not __import__("shutil").which("openssl"):
            self.skipTest("openssl not installed")
        data = b"hello"
        sig = self.sk.sign(data)
        _, pk = op.parse_pubkey(self.pub)
        self.assertTrue(op._ed25519_verify_openssl(pk, sig, data))
        self.assertFalse(op._ed25519_verify_openssl(pk, sig, b"hellO"))

    def test_garbage(self):
        for bad in ("", "x\ny\nz\nw", "untrusted comment: a\n!!!\ntrusted comment: b\nAAAA"):
            with self.assertRaises(op.PolicyError):
                op.parse_signature(bad)
        with self.assertRaises(op.PolicyError):
            op.parse_pubkey("RWQ=")


class ParseValidateTests(Base):
    def test_toml_and_json_equivalent(self):
        p1, w1 = op.validate(op.parse_bundle(policy_text().encode()), NOW)
        js = json.dumps({"schema": 1, "org": "Example Ltd", "serial": 5, "issued": "2026-12-15T10:00:00Z",
                         "expires": "2036-01-15T00:00:00Z", "screen": {"lock_after_seconds": 300}})
        p2, _ = op.validate(op.parse_bundle(js.encode(), "p.json"), NOW)
        self.assertEqual(p1["serial"], p2["serial"])
        self.assertEqual(p1["expires"], p2["expires"])
        self.assertEqual(w1, [])

    def test_errors_are_collected(self):
        bad = policy_text(extra='[ai]\nmode = "everything"\n').replace('"1050:*"', '"yubikey"')
        with self.assertRaises(op.PolicyError):          # duplicate [ai] table is a TOML error
            op.parse_bundle(bad.encode())
        pol = op.parse_bundle(policy_text().encode())
        pol["usb"]["allow"] = ["yubikey"]
        pol["ai"]["mode"] = "everything"
        pol["browser"]["homepage"] = "http://intranet"
        pol["firewall"]["allow"] = [{"port": 99999}]
        pol["serial"] = 0
        with self.assertRaises(op.PolicyError) as cm:
            op.validate(pol, NOW)
        msg = str(cm.exception)
        for frag in ("usb.allow", "ai.mode", "browser.homepage", "bad port", "serial"):
            self.assertIn(frag, msg)

    def test_unknown_and_future_sections_warn(self):
        pol = op.parse_bundle(policy_text(extra='[ssh]\nserver = false\n[weird]\nx = 1\n').encode())
        out, warns = op.validate(pol, NOW)
        self.assertNotIn("ssh", out)
        self.assertNotIn("weird", out)
        self.assertTrue(any("[ssh]" in w for w in warns))
        self.assertTrue(any("weird" in w for w in warns))

    def test_dates(self):
        pol = op.parse_bundle(policy_text(expires="2026-12-01T00:00:00Z").encode())
        with self.assertRaisesRegex(op.PolicyError, "after issued"):
            op.validate(pol, NOW)
        pol = op.parse_bundle(policy_text().encode())
        with self.assertRaisesRegex(op.PolicyError, "future"):
            op.validate(pol, dt.datetime(2026, 12, 1, tzinfo=dt.timezone.utc))
        pol["issued"] = "2026-12-15T10:00:00"         # no time zone
        with self.assertRaisesRegex(op.PolicyError, "time zone"):
            op.validate(pol, NOW)

    def test_firewall_rule_normalised(self):
        self.assertEqual(op.firewall_rule({"port": 22, "from": "10.1.2.3/8"}),
                         {"port": "22", "proto": "tcp", "from": "10.0.0.0/8"})
        for bad in ({"port": "22; rm -rf /"}, {"port": 22, "proto": "icmp"}, {"port": 22, "from": "evil"},
                    {"port": "1:2", "proto": "any"}, {"port": 22, "to": "x"}):
            with self.assertRaises(op.PolicyError):
                op.firewall_rule(bad)

    def test_apt_source(self):
        s = op.apt_source("https://mirror.example/ubuntu resolute main universe")
        self.assertEqual(s["suites"], ["resolute"])
        for bad in ("ftp://x resolute", {"uri": "https://x", "suites": ["a;b"]},
                    {"uri": "https://x", "suites": ["r"], "signed_by": "/tmp/key.gpg"}):
            with self.assertRaises(op.PolicyError):
                op.apt_source(bad)


class SerialExpiryTargetTests(Base):
    def test_serial_rules(self):
        raw = policy_text(serial=5).encode()
        pol, _ = op.validate(op.parse_bundle(raw), NOW)
        prev = {"serial": 5, "sha256": hashlib.sha256(raw).hexdigest()}
        op.check_freshness(pol, raw, prev, NOW)                         # same bundle again: fine
        op.check_freshness(pol, raw, {"serial": 4}, NOW)                # newer: fine
        with self.assertRaisesRegex(op.PolicyError, "rollback"):
            op.check_freshness(pol, raw, {"serial": 6}, NOW)
        with self.assertRaisesRegex(op.PolicyError, "bump the serial"):
            op.check_freshness(pol, raw + b"\n# changed", prev, NOW)

    def test_expired_rejected(self):
        raw = policy_text().encode()
        pol, _ = op.validate(op.parse_bundle(raw), NOW)
        with self.assertRaisesRegex(op.PolicyError, "expired"):
            op.check_freshness(pol, raw, None, dt.datetime(2036, 2, 1, tzinfo=dt.timezone.utc))

    def test_targets(self):
        self.assertTrue(op.targeted({"targets": []}, "pc1", []))
        self.assertTrue(op.targeted({"targets": ["host:obu-*"]}, "obu-12.corp", []))
        self.assertFalse(op.targeted({"targets": ["host:obu-*"]}, "laptop", []))
        self.assertTrue(op.targeted({"targets": ["group:eng"]}, "laptop", ["eng"]))

    def test_accept_bundle_gate(self):
        raw = policy_text().encode()
        sig = sign(self.sk, self.kid, raw)
        pol, warns, info = op.accept_bundle(raw, sig, "policy.toml", "server", self.paths, NOW, "pc1")
        self.assertEqual(pol["serial"], 5)
        self.configure(org="Other Org")
        with self.assertRaisesRegex(op.PolicyError, "enrolled with"):
            op.accept_bundle(raw, sig, "policy.toml", "server", self.paths, NOW, "pc1")
        self.configure()
        raw2 = policy_text().replace("targets = []", 'targets = ["host:obu-*"]').encode()
        with self.assertRaisesRegex(op.PolicyError, "does not target"):
            op.accept_bundle(raw2, sign(self.sk, self.kid, raw2), "policy.toml", "server", self.paths, NOW, "pc1")


class MergeTests(Base):
    def test_server_wins_and_locks_union(self):
        f, _ = op.validate(op.parse_bundle(policy_text(org="Example Ltd").encode()), NOW)
        s = json.loads(json.dumps(f))
        s["screen"] = {"lock_after_seconds": 120}
        s["lock"] = {"keys": ["browser.*"]}
        del s["usb"]
        m = op.merge({"file": f, "server": s})
        self.assertEqual(m["settings"]["screen"]["lock_after_seconds"], 120)
        self.assertEqual(m["settings"]["usb"]["storage"], "block")     # kept from the file bundle
        self.assertEqual(set(m["locks"]), {"screen.*", "ai.*", "usb.storage", "browser.*"})
        flat = op.flatten(m["settings"])
        self.assertEqual(flat["ai.mode"], "local")

    def test_locked_helper(self):
        f, _ = op.validate(op.parse_bundle(policy_text().encode()), NOW)
        m = op.merge({"file": f})
        for path, content in op.write_managed_layer(m, {"file": f}, self.paths, False):
            op.atomic_write(path, content)
        r = op.locked("ai.mode", self.paths)
        self.assertTrue(r["locked"])
        self.assertEqual(r["label"], "Managed by Example Ltd")
        self.assertEqual(r["value"], "local")
        self.assertFalse(op.locked("usb.allow", self.paths)["locked"])   # only usb.storage is locked
        self.assertFalse(op.locked("theme.name", self.paths)["locked"])
        self.assertFalse(op.locked("ai.mode", op.Paths(self.root / "nothing"))["locked"])


class EnforcerDryRunTests(Base):
    def ctx(self, **kw):
        base = dict(paths=self.paths, org="Example Ltd", serial=5, which=lambda n: None)
        base.update(kw)
        return pe.Context(**base)

    def settings(self):
        f, _ = op.validate(op.parse_bundle(policy_text().encode()), NOW)
        return op.merge({"file": f})

    def lines(self, acts):
        return [a.describe() for a in acts]

    def test_screen(self):
        acts, notes = pe.plan_screen(self.settings()["settings"], self.ctx())
        self.assertIn("IdleAction=lock", acts[0].content)
        self.assertIn("IdleActionSec=300s", acts[0].content)
        self.assertIn("timeout = 300", acts[1].content)
        self.assertEqual(acts[2].argv[:3], ["systemctl", "kill", "-s"])
        acts, _ = pe.plan_screen({}, self.ctx())
        self.assertEqual(acts[0].kind, "remove")

    def test_usb_with_and_without_usbguard(self):
        s = self.settings()["settings"]
        acts, notes = pe.plan_usb(s, self.ctx(which=lambda n: "/usr/bin/usbguard" if n == "usbguard" else None))
        self.assertEqual(acts[0].path, pe.USBGUARD_RULES)
        self.assertIn("allow id 1050:*", acts[0].content)
        self.assertIn("block with-interface one-of { 08:*:* }", acts[0].content)
        acts, notes = pe.plan_usb(s, self.ctx())
        self.assertEqual(acts[0].path, pe.MODPROBE_USB)
        self.assertIn("install usb_storage /bin/false", acts[0].content)
        self.assertTrue(any("usb.allow" in n for n in notes))
        acts, notes = pe.plan_usb({"usb": {"storage": "audit"}}, self.ctx())
        self.assertTrue(all(a.kind == "remove" for a in acts))

    def test_firewall_diff(self):
        s = self.settings()["settings"]
        ufw = lambda n: "/usr/sbin/ufw" if n == "ufw" else None   # noqa: E731
        acts, _ = pe.plan_firewall(s, self.ctx(which=ufw))
        self.assertEqual(self.lines(acts), [
            "run    ufw default deny incoming",
            "run    ufw allow proto tcp from 10.0.0.0/8 to any port 22 comment obuntu-policy  (tagged obuntu-policy)",
            "run    ufw --force enable"])
        st = pe.firewall_state(s)
        acts, _ = pe.plan_firewall(s, self.ctx(which=ufw, state=st))
        self.assertEqual(acts, [])                                  # idempotent
        s2 = json.loads(json.dumps(s))
        s2["firewall"]["allow"] = [{"port": 443, "proto": "tcp", "from": "any"}]
        acts, _ = pe.plan_firewall(s2, self.ctx(which=ufw, state=st))
        self.assertEqual(acts[0].argv, ["ufw", "delete", "allow", "proto", "tcp", "from", "10.0.0.0/8",
                                        "to", "any", "port", "22"])
        self.assertIn("443", acts[1].argv)
        acts, notes = pe.plan_firewall(s, self.ctx())
        self.assertEqual(acts, [])
        self.assertTrue(notes)

    def test_apt(self):
        s = {"apt": {"sources": ["https://mirror.example/ubuntu resolute main"],
                     "allowed_origins": ["http://archive.ubuntu.com/ubuntu"], "remove_unlisted": False}}
        acts, notes = pe.plan_apt(s, self.ctx())
        self.assertIn("URIs: https://mirror.example/ubuntu", acts[0].content)
        self.assertIn("Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg", acts[0].content)
        self.assertTrue(any("random.list" in n and "evil.example" in n for n in notes))
        s["apt"]["remove_unlisted"] = True
        acts, notes = pe.plan_apt(s, self.ctx())
        mv = [a for a in acts if a.kind == "move"]
        self.assertEqual(mv[0].dest, "/etc/apt/sources.list.d/random.list.disabled")
        self.assertFalse(any("ubuntu.sources" in a.path for a in mv))

    def test_ai(self):
        m = self.settings()
        acts, _ = pe.plan_ai(m["settings"], self.ctx(locks=m["locks"]))
        doc = json.loads(acts[0].content)
        self.assertEqual(acts[0].path, "/etc/obuntu/managed/ai.json")
        self.assertFalse(doc["effective"]["cloud_allowed"])
        self.assertFalse(doc["effective"]["cloud_screenshots_allowed"])
        self.assertFalse(doc["effective"]["cloud_voice_allowed"])
        self.assertIn("ai.mode", doc["locked"])
        self.assertNotIn("voice.cloud_dictation", doc["locked"])
        acts, _ = pe.plan_ai({}, self.ctx())
        self.assertEqual(acts[0].kind, "remove")

    def test_browser(self):
        s = self.settings()["settings"]
        acts, _ = pe.plan_browser(s, self.ctx())
        chrom = [a for a in acts if a.path.endswith(pe.CHROMIUM_FILE)]
        self.assertEqual(len(chrom), 1)                                    # only chromium dir exists in the test root
        cp = json.loads(chrom[0].content)
        self.assertEqual(cp["HomepageLocation"], "https://intranet.example.ltd")
        self.assertEqual(cp["ExtensionInstallBlocklist"], ["*"])
        ff = [a for a in acts if a.path == pe.FIREFOX][0]
        pol = json.loads(ff.content)["policies"]
        self.assertTrue(pol["DisableTelemetry"])                           # shipped policy kept
        self.assertEqual(pol["ExtensionSettings"]["*"]["installation_mode"], "blocked")
        self.assertEqual(pol["ExtensionSettings"]["uBlock0@raymondhill.net"]["installation_mode"], "allowed")


class EngineTests(Base):
    def run_cli_plan(self, dry, new=None, runner=None):
        cli = load_cli()
        return cli.run_plan(self.paths, dry, "test", new=new, runner=runner, which=lambda n: "/x" if n == "ufw" else None)

    def incoming(self, serial=5):
        raw = policy_text(serial=serial).encode()
        sig = sign(self.sk, self.kid, raw)
        pol, _, _ = op.accept_bundle(raw, sig, "policy.toml", "file", self.paths, NOW, "pc1")
        return ("file", pol, (raw, sig, "policy.toml"))

    def test_dry_run_changes_nothing(self):
        before = sorted(str(p) for p in self.root.rglob("*"))
        rep = self.run_cli_plan(True, self.incoming())
        self.assertTrue(rep["ok"])
        self.assertTrue(rep["enforcers"]["screen"]["changes"])
        self.assertEqual(before, sorted(str(p) for p in self.root.rglob("*")))

    def test_apply_idempotent_and_rollback(self):
        r = FakeRunner()
        rep = self.run_cli_plan(False, self.incoming(), r)
        self.assertTrue(rep["ok"], rep)
        self.assertTrue((self.root / "etc/obuntu/managed/locks.json").exists())
        self.assertTrue((self.root / "etc/systemd/logind.conf.d/50-obuntu-policy.conf").exists())
        self.assertIn(["ufw", "--force", "enable"], r.calls)
        self.assertEqual(op.load_state(self.paths)["sources"]["file"]["serial"], 5)
        # second run: nothing to do, no receipt
        r2 = FakeRunner()
        rep2 = self.run_cli_plan(False, None, r2)
        self.assertFalse(any(e["changes"] for e in rep2["enforcers"].values()), rep2)
        self.assertNotIn("receipt", rep2)
        self.assertEqual(r2.calls, [])
        # roll the first receipt back: files return to how they were
        pe.rollback(self.paths, rep["receipt"], dry_run=False)
        self.assertFalse((self.root / "etc/systemd/logind.conf.d/50-obuntu-policy.conf").exists())
        ff = json.loads((self.root / "etc/firefox/policies/policies.json").read_text())
        self.assertEqual(ff, {"policies": {"DisableTelemetry": True}})

    def test_failure_rolls_back_and_keeps_serial(self):
        rep = self.run_cli_plan(False, self.incoming(), FakeRunner(fail_on="ufw default"))
        self.assertFalse(rep["ok"])
        self.assertTrue(rep["rolled_back"])
        self.assertFalse((self.root / "etc/obuntu/managed/locks.json").exists())
        self.assertNotIn("file", op.load_state(self.paths)["sources"])

    def test_rollback_attack_after_apply(self):
        self.run_cli_plan(False, self.incoming(serial=7), FakeRunner())
        with self.assertRaisesRegex(op.PolicyError, "rollback"):
            self.incoming(serial=6)

    def test_unmanaged_cleanup(self):
        self.run_cli_plan(False, self.incoming(), FakeRunner())
        for f in self.paths.bundles.iterdir():
            f.unlink()
        r = FakeRunner()
        rep = self.run_cli_plan(False, None, r)
        self.assertTrue(rep["ok"])
        self.assertFalse((self.root / "etc/obuntu/managed/ai.json").exists())
        self.assertFalse((self.root / "etc/obuntu/managed/locks.json").exists())
        self.assertIn(["ufw", "delete", "allow", "proto", "tcp", "from", "10.0.0.0/8", "to", "any", "port", "22"], r.calls)
        ff = json.loads((self.root / "etc/firefox/policies/policies.json").read_text())
        self.assertEqual(ff, {"policies": {"DisableTelemetry": True}})

    def test_test_root_never_runs_real_commands(self):
        eng = pe.Engine(self.paths, dry_run=False)
        self.assertEqual(eng.runner(["false"])[0], 0)


class Wifi8021xTests(unittest.TestCase):
    """Enterprise Wi-Fi policy: validated strictly, written as a root-only NetworkManager profile, no password."""

    PEM = "-----BEGIN CERTIFICATE-----\n" + "MIIBszCCAVmgAwIBAgIUQ2FrZUNlcnRGb3JUZXN0cw0BAQsF\n" * 3 + "-----END CERTIFICATE-----\n"

    def bundle(self, **over):
        w = {"ssid": "Corp-WiFi", "eap": "peap", "phase2": "mschapv2", "ca_cert_pem": self.PEM,
             "server_name": "radius.example.com"}
        w.update(over)
        return {"schema": 1, "org": "Example Ltd", "serial": 3, "issued": "2026-12-15T10:00:00Z",
                "expires": "2036-01-15T00:00:00Z", "wifi_8021x": w}

    def ctx(self, root):
        return pe.Context(paths=op.Paths(root), org="Example Ltd", serial=3, which=lambda n: None)

    def test_valid_profile(self):
        pol, warn = op.validate(self.bundle(), NOW)
        self.assertEqual(warn, [])
        self.assertEqual(pol["wifi_8021x"]["ssid"], "Corp-WiFi")

    def test_server_must_always_be_verified(self):
        for missing in ("ca_cert_pem", "server_name", "ssid"):
            b = self.bundle()
            del b["wifi_8021x"][missing]
            with self.assertRaises(op.PolicyError, msg=missing):
                op.validate(b, NOW)

    def test_bad_values_are_refused(self):
        for key, val in (("ssid", "Corp\n[connection]"), ("ssid", "a;b"), ("ssid", "x" * 33),
                         ("server_name", "radius example.com"), ("server_name", "a.b\nc"),
                         ("eap", "tls"), ("phase2", "chap"), ("anonymous_identity", "a b\nc"),
                         ("ca_cert_pem", "not a certificate"),
                         ("ca_cert_pem", self.PEM + "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n")):
            with self.assertRaises(op.PolicyError, msg=f"{key}={val!r}"):
                op.validate(self.bundle(**{key: val}), NOW)

    def test_profile_is_root_only_and_has_no_password(self):
        with tempfile.TemporaryDirectory() as tmp:
            pol, _ = op.validate(self.bundle(anonymous_identity="anonymous@example.com"), NOW)
            acts, notes = pe.plan_wifi_8021x(pol, self.ctx(pathlib.Path(tmp)))
            key = next(a for a in acts if a.path == pe.WIFI_KEYFILE)
            ca = next(a for a in acts if a.path == pe.WIFI_CA)
            self.assertEqual(key.mode, 0o600)
            for line in ("key-mgmt=wpa-eap", "eap=peap;", "phase2-auth=mschapv2", "ssid=Corp-WiFi",
                         "domain-suffix-match=radius.example.com", f"ca-cert={pe.WIFI_CA}",
                         "anonymous-identity=anonymous@example.com", "password-flags=1"):
                self.assertIn(line, key.content)
            self.assertNotIn("password=", key.content.replace("password-flags=1", ""))
            self.assertIn("BEGIN CERTIFICATE", ca.content)
            self.assertEqual(acts[-1].argv, ["nmcli", "connection", "reload"])
            self.assertTrue(notes)

    def test_applies_and_is_removed_again(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            paths = op.Paths(root)
            pol, _ = op.validate(self.bundle(), NOW)
            eng = pe.Engine(paths, dry_run=False)
            eng.begin("test")
            acts, _ = pe.plan_wifi_8021x(pol, self.ctx(root))
            eng.run(acts)
            eng.finish(True)
            kf = root / pe.WIFI_KEYFILE.lstrip("/")
            self.assertEqual(kf.stat().st_mode & 0o777, 0o600)
            eng2 = pe.Engine(paths, dry_run=False)             # a second apply changes nothing
            eng2.begin("again")
            self.assertEqual([d for d in eng2.run(acts) if d.startswith("write")], [])
            acts, _ = pe.plan_wifi_8021x({}, self.ctx(root))
            eng3 = pe.Engine(paths, dry_run=False)
            eng3.begin("remove")
            eng3.run(acts)
            self.assertFalse(kf.exists())
            self.assertFalse((root / pe.WIFI_CA.lstrip("/")).exists())


if __name__ == "__main__":
    unittest.main()
