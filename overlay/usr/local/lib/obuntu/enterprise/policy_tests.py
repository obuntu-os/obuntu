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
import unittest.mock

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
        self.assertIn("on-timeout = pidof hyprlock || hyprlock", acts[1].content)
        self.assertNotIn("loginctl lock-session", acts[1].content)
        self.assertEqual(acts[2].argv[:3], ["systemctl", "kill", "-s"])
        acts, _ = pe.plan_screen({}, self.ctx())
        self.assertEqual(acts[0].kind, "remove")
        self.assertEqual(acts[1].kind, "write")
        self.assertEqual(acts[1].path, pe.HYPRIDLE_MANAGED)
        self.assertNotIn("listener", acts[1].content)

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

    def test_ai_phone_polkit_and_while_locked_policy_roundtrip(self):
        from ai import providers as ap

        raw = policy_text().replace(
            "allow_cloud_screenshots = false",
            "allow_cloud_screenshots = false\nallow_phone_companion = true\n"
            "allow_phone_polkit = false\nallow_phone_while_locked = false",
        )
        pol, warns = op.validate(op.parse_bundle(raw.encode()), NOW)
        self.assertEqual(warns, [])
        self.assertIs(pol["ai"]["allow_phone_polkit"], False)
        self.assertIs(pol["ai"]["allow_phone_while_locked"], False)

        # Non-boolean values must be rejected by validation
        for bad_key in ("allow_phone_polkit", "allow_phone_while_locked"):
            bad_pol = op.parse_bundle(raw.encode())
            bad_pol["ai"][bad_key] = "no"
            with self.assertRaisesRegex(op.PolicyError, f"ai\\.{bad_key}"):
                op.validate(bad_pol, NOW)

        m = op.merge({"file": pol})
        acts, _ = pe.plan_ai(m["settings"], self.ctx(locks=m["locks"]))
        doc = json.loads(acts[0].content)
        self.assertIs(doc["ai"]["allow_phone_polkit"], False)
        self.assertIs(doc["ai"]["allow_phone_while_locked"], False)
        self.assertIs(doc["effective"]["phone_polkit_allowed"], False)
        self.assertIs(doc["effective"]["phone_while_locked_allowed"], False)
        self.assertIn("ai.allow_phone_polkit", doc["locked"])
        self.assertIn("ai.allow_phone_while_locked", doc["locked"])

        # Confirm the generated managed ai.json overrides user ai-policy.toml in ai.providers
        user_toml = self.root / "ai-policy.toml"
        managed_ai = self.root / "managed-ai.json"
        user_toml.write_text("[computer]\nallow_phone_polkit = true\nallow_phone_while_locked = true\n")
        managed_ai.write_text(acts[0].content)
        with unittest.mock.patch.object(ap, "POLICY_PATH", user_toml), \
                unittest.mock.patch.object(ap, "MANAGED_AI_PATH", managed_ai):
            eff = ap.load_full_policy()
        self.assertIs(eff["computer"]["allow_phone_polkit"], False)
        self.assertIs(eff["computer"]["allow_phone_while_locked"], False)
        self.assertEqual(ap.managed_label("ai.allow_phone_polkit", eff), "Set by Example Ltd")
        self.assertEqual(ap.managed_label("ai.allow_phone_while_locked", eff), "Set by Example Ltd")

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


class MissingFileCliTests(Base):
    def run_main(self, argv):
        import contextlib, io
        cli = load_cli()
        out, err = io.StringIO(), io.StringIO()
        with unittest.mock.patch.object(cli.op, "Paths", return_value=self.paths), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            rc = cli.main(argv)
        return rc, out.getvalue(), err.getvalue()

    def test_missing_signature_is_a_clean_error_not_a_traceback(self):
        f = self.root / "policy.toml"
        f.write_text(policy_text())
        for argv in (["verify", str(f)], ["import", "--dry-run", str(f)]):
            rc, _, err = self.run_main(argv)
            self.assertNotEqual(rc, 0, argv)
            self.assertIn("obuntu-policy: signature file not found:", err)
            self.assertIn("policy.toml.minisig", err)
            self.assertNotIn("Traceback", err)

    def test_missing_bundle_is_a_clean_error(self):
        rc, _, err = self.run_main(["import", "--dry-run", str(self.root / "nope.toml")])
        self.assertNotEqual(rc, 0)
        self.assertIn("policy file not found:", err)

    def test_rollback_dry_run_note_reads_as_english(self):
        cli = load_cli()
        lines = ["restore /etc/x", "note: not undone: ufw allow 22"]
        with unittest.mock.patch.object(cli.pe, "rollback", return_value=lines):
            rc, out, _ = self.run_main(["rollback", "--dry-run", "abc"])
        self.assertEqual(rc, 0)
        self.assertIn("would restore /etc/x", out)
        self.assertIn("\nnote: not undone: ufw allow 22", out)
        self.assertNotIn("would note", out)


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


class AppAllowListTests(unittest.TestCase):
    """[flatpak] and [snap]: validated strictly, dry-run plans, applied into a temp root, rolled back."""

    FLATPAK_LIST = "org.mozilla.firefox\norg.example.Evil\norg.gnome.Calculator\n"
    SNAP_LIST = ("Name      Version  Rev   Tracking  Publisher  Notes\n"
                 "snapd     2.70     1     latest    canonical  snapd\n"
                 "core24    20250101 1     latest    canonical  base\n"
                 "firefox   140      1     latest    mozilla    -\n"
                 "evilsnap  1.0      1     latest    someone    -\n"
                 "gnome-46-2404 1    1     latest    canonical  -\n")

    def bundle(self, **sections):
        b = {"schema": 1, "org": "Example Ltd", "serial": 3, "issued": "2026-12-15T10:00:00Z",
             "expires": "2036-01-15T00:00:00Z"}
        b.update(sections)
        return b

    def probe(self, argv):
        return {"flatpak": self.FLATPAK_LIST, "snap": self.SNAP_LIST}.get(argv[0], "")

    def ctx(self, root, which=lambda n: "/usr/bin/" + n):
        return pe.Context(paths=op.Paths(root), org="Example Ltd", serial=3, which=which, probe=self.probe)

    def test_validation(self):
        pol, _ = op.validate(self.bundle(
            flatpak={"enabled": True, "allowed_apps": ["org.mozilla.firefox", "org.gnome.*"],
                     "allowed_remotes": ["flathub", "https://dl.example.com/repo"], "remove_unlisted": True},
            snap={"enabled": True, "allowed_snaps": ["firefox", "core24"], "block_unlisted": True}))
        self.assertEqual(pol["snap"]["allowed_snaps"], ["firefox", "core24"])
        for bad in ({"flatpak": {"allowed_apps": ["notreversedns"]}}, {"flatpak": {"allowed_apps": ['org.x";evil']}},
                    {"flatpak": {"allowed_remotes": ["http://insecure.example.com"]}},
                    {"flatpak": {"allowed_remotes": ["bad name"]}}, {"flatpak": {"enabled": "yes"}},
                    {"snap": {"allowed_snaps": ["Upper"]}}, {"snap": {"allowed_snaps": ["a\n"]}},
                    {"snap": {"block_unlisted": 1}}):
            with self.assertRaises(op.PolicyError, msg=str(bad)):
                op.validate(self.bundle(**bad))
        _, warnings = op.validate(self.bundle(flatpak={"nonsense": 1}))
        self.assertTrue(any("flatpak.nonsense" in w for w in warnings))

    def test_flatpak_ref_matching(self):
        allow = ["org.mozilla.firefox", "org.gnome.*"]
        self.assertTrue(pe.flatpak_ref_allowed(allow, "app/org.mozilla.firefox/x86_64/stable"))
        self.assertTrue(pe.flatpak_ref_allowed(allow, "app/org.gnome.Calculator/x86_64/stable"))
        self.assertFalse(pe.flatpak_ref_allowed(allow, "app/org.example.Evil/x86_64/stable"))
        self.assertFalse(pe.flatpak_ref_allowed(allow, "app/org.mozilla.firefoxevil/x86_64/stable"))
        self.assertTrue(pe.flatpak_ref_allowed(allow, "runtime/org.freedesktop.Platform/x86_64/24.08"))

    def test_dry_run_plans_and_changes_nothing(self):
        with tempfile.TemporaryDirectory() as t:
            root = pathlib.Path(t)
            pol, _ = op.validate(self.bundle(
                flatpak={"allowed_apps": ["org.mozilla.firefox", "org.gnome.*"], "allowed_remotes": ["flathub"],
                         "remove_unlisted": True},
                snap={"allowed_snaps": ["firefox"], "block_unlisted": True}))
            fa, fn = pe.plan_flatpak(pol, self.ctx(root))
            sa, sn = pe.plan_snap(pol, self.ctx(root))
            self.assertEqual([a.argv for a in fa if a.kind == "run"],
                             [["flatpak", "uninstall", "--system", "--noninteractive", "-y", "org.example.Evil"]])
            self.assertEqual([a.argv for a in sa if a.kind == "run"], [["snap", "remove", "evilsnap"]])   # base/snapd/content kept
            rule = [a for a in fa if a.path == pe.FLATPAK_POLKIT][0].content
            self.assertIn('["org.gnome.*", "org.mozilla.firefox"]', rule)
            self.assertIn("org.freedesktop.Flatpak.app-install", rule)
            eng = pe.Engine(op.Paths(root), dry_run=True)
            eng.begin("dry")
            self.assertTrue(eng.run(fa + sa))
            self.assertEqual(list(root.rglob("*")), [])

    def test_apply_into_temp_root_is_idempotent_and_rolls_back(self):
        with tempfile.TemporaryDirectory() as t:
            root = pathlib.Path(t)
            paths = op.Paths(root)
            pol, _ = op.validate(self.bundle(flatpak={"enabled": False}, snap={"enabled": False, "allowed_snaps": ["firefox"]}))
            acts = pe.plan_flatpak(pol, self.ctx(root))[0] + pe.plan_snap(pol, self.ctx(root))[0]
            r = FakeRunner()
            eng = pe.Engine(paths, dry_run=False, runner=r)
            eng.begin("apply")
            eng.run(acts)
            eng.finish(True)
            self.assertIn("polkit.Result.NO", (root / pe.FLATPAK_POLKIT.lstrip("/")).read_text())
            self.assertIn("io.snapcraft.snapd.manage", (root / pe.SNAP_POLKIT.lstrip("/")).read_text())
            self.assertEqual(json.loads((root / pe.SNAP_MANAGED.lstrip("/")).read_text())["allowed_snaps"], ["firefox"])
            eng2 = pe.Engine(paths, dry_run=False, runner=FakeRunner())
            eng2.begin("again")
            self.assertEqual(eng2.run(acts), [])                              # nothing to do
            pe.rollback(paths, eng.receipt["id"], dry_run=False)
            self.assertEqual([p for p in root.rglob("*") if p.is_file() and "receipts" not in str(p)], [])
            # removing the sections removes the rules again
            eng3 = pe.Engine(paths, dry_run=False, runner=FakeRunner())
            eng3.begin("apply2")
            eng3.run(acts)
            eng3.finish(True)
            eng4 = pe.Engine(paths, dry_run=False, runner=FakeRunner())
            eng4.begin("unmanage")
            eng4.run(pe.plan_flatpak({}, self.ctx(root))[0] + pe.plan_snap({}, self.ctx(root))[0])
            self.assertFalse((root / pe.FLATPAK_POLKIT.lstrip("/")).exists())
            self.assertFalse((root / pe.SNAP_MANAGED.lstrip("/")).exists())

    def test_failure_during_uninstall_rolls_back_files(self):
        with tempfile.TemporaryDirectory() as t:
            root = pathlib.Path(t)
            paths = op.Paths(root)
            pol, _ = op.validate(self.bundle(flatpak={"allowed_apps": ["org.mozilla.firefox"], "remove_unlisted": True}))
            acts = pe.plan_flatpak(pol, self.ctx(root))[0]
            eng = pe.Engine(paths, dry_run=False, runner=FakeRunner(fail_on="flatpak uninstall"))
            eng.begin("fail")
            with self.assertRaises(RuntimeError):
                eng.run(acts)
            eng.finish(False)
            pe.rollback(paths, eng.receipt["id"], dry_run=False)
            self.assertFalse((root / pe.FLATPAK_POLKIT.lstrip("/")).exists())

    def test_empty_allow_list_never_removes_everything(self):
        with tempfile.TemporaryDirectory() as t:
            root = pathlib.Path(t)
            pol, _ = op.validate(self.bundle(flatpak={"remove_unlisted": True}, snap={"block_unlisted": True}))
            fa, fn = pe.plan_flatpak(pol, self.ctx(root))
            sa, sn = pe.plan_snap(pol, self.ctx(root))
            self.assertFalse([a for a in fa + sa if a.kind == "run"])
            self.assertTrue(fn and sn)

    def test_untouched_system_without_tools_and_sections(self):
        with tempfile.TemporaryDirectory() as t:
            root = pathlib.Path(t)
            ctx = pe.Context(paths=op.Paths(root), which=lambda n: None)     # no probe, no tools, test root
            acts, notes = pe.plan_flatpak({"flatpak": {"remove_unlisted": True, "allowed_apps": ["org.a.B"]}}, ctx)
            self.assertFalse([a for a in acts if a.kind == "run"])
            self.assertTrue(any("not installed" in n for n in notes))
            self.assertTrue(all(a.kind == "remove" for a in pe.plan_snap({}, ctx)[0]))


class ManagedHypridleTests(unittest.TestCase):
    """Managed screen.lock_after_seconds stays loaded by hypridle even when a user edits their local config."""

    @classmethod
    def setUpClass(cls):
        path = HERE.parents[2] / "bin/obuntu-idle-lock"
        if not path.exists():
            path = pathlib.Path("/usr/local/bin/obuntu-idle-lock")
        loader = importlib.machinery.SourceFileLoader("obuntu_idle_lock_policy_test", str(path))
        spec = importlib.util.spec_from_loader(loader.name, loader)
        mod = importlib.util.module_from_spec(spec)
        loader.exec_module(mod)
        cls.idle_lock = mod

    def test_edited_user_config_cannot_skip_managed_policy(self):
        with tempfile.TemporaryDirectory() as td:
            t = pathlib.Path(td)
            managed = t / "managed.conf"
            default = t / "default.conf"
            user = t / "user.conf"
            rt = t / "rt"
            rt.mkdir()

            acts, _ = pe.plan_screen({"screen": {"lock_after_seconds": 180}},
                                     pe.Context(paths=op.Paths(t), org="Example Ltd", serial=2))
            managed.write_text(acts[1].content)
            default.write_text(f"general {{ lock_cmd = pidof hyprlock || hyprlock }}\nsource = {managed}\n")

            # 1. Unedited config sourcing the shipped default -> used directly (no duplicate wrapper)
            user.write_text(f"source = {default}\n")
            self.assertEqual(self.idle_lock.effective_config(user, managed, default, rt), user)

            # 2. User edits ~/.config/hypr/hypridle.conf and removes the managed source -> wrapper loads both
            user.write_text("listener {\n    timeout = 900\n    on-timeout = hyprctl dispatch dpms off\n}\n")
            eff = self.idle_lock.effective_config(user, managed, default, rt)
            self.assertNotEqual(eff, user)
            body = eff.read_text()
            self.assertIn(f"source = {user}", body)
            self.assertIn(f"source = {managed}", body)

            # 3. User comments out the managed source -> still wrapped
            user.write_text(f"# source = {managed}\nlistener {{ timeout = 900 }}\n")
            eff2 = self.idle_lock.effective_config(user, managed, default, rt)
            self.assertNotEqual(eff2, user)
            self.assertIn(f"source = {managed}", eff2.read_text())

            # 4. Circular source in user config does not loop forever
            loop = t / "loop.conf"
            user.write_text(f"source = {loop}\n")
            loop.write_text(f"source = {user}\n")
            eff3 = self.idle_lock.effective_config(user, managed, default, rt)
            self.assertNotEqual(eff3, user)
            self.assertIn(f"source = {managed}", eff3.read_text())

            # 5. Missing managed file never produces a broken `source =`
            managed.unlink()
            self.assertEqual(self.idle_lock.effective_config(user, managed, default, rt), user)


if __name__ == "__main__":
    unittest.main()
