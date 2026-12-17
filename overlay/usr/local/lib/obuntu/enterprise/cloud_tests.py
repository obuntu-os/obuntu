"""Offline tests for Obuntu Cloud (`python3 -m unittest enterprise.cloud_tests` from lib/obuntu).

The happy paths run against the REAL service code (cloud/ in the repo) on a loopback port with an
in-memory database and a fake identity provider, started with node: no network, no Cloudflare, no
root, no changes to the real system. They skip when node (22+) or the cloud/ directory is missing.
"""
from __future__ import annotations

import json
import pathlib
import shutil
import subprocess
import sys
import tempfile
import unittest
import urllib.request

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from enterprise import cloud as oc      # noqa: E402
from enterprise import policy as op     # noqa: E402
from enterprise import tunnel as ot     # noqa: E402

REPO = pathlib.Path(__file__).resolve().parents[6]
CLOUD = REPO / "cloud"
NODE = shutil.which("node")
HAVE_SERVICE = bool(NODE and (CLOUD / "test/serve.ts").is_file())
PERSONAL = ["jordan", "/home/", "alice@example.com", "192.168.1.", "aa:bb:cc", "Alice's laptop"]

DIAG = {"ce_status": "PASS", "pending_total": 4, "pending_security": 0, "reboot_required": False,
        "hostname": "Alice's laptop", "os_pretty": "Obuntu", "gpus": ["NVIDIA jordan-box"], "notes": ["user jordan at /home/jordan"],
        "checks": [{"id": "CE-04", "name": "UFW", "pass": True, "detail": "active for jordan at 192.168.1.20"},
                   {"id": "CE-06", "name": "Secure Boot", "pass": True, "detail": "aa:bb:cc:dd:ee:ff"},
                   {"id": "CE-07", "name": "LUKS", "pass": False, "detail": "/home/jordan"},
                   {"id": "weird id", "pass": True}, {"pass": True}]}


class Service:
    """The Worker on a loopback port. One process for the whole class."""
    proc = None
    info: dict = {}

    @classmethod
    def start(cls):
        cls.proc = subprocess.Popen([NODE, "--experimental-sqlite", str(CLOUD / "test/serve.ts")], cwd=CLOUD,
                                    stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        line = cls.proc.stdout.readline()
        if not line:
            raise unittest.SkipTest("node could not start the local service (needs Node 22+ with node:sqlite)")
        cls.info = json.loads(line)

    @classmethod
    def stop(cls):
        if cls.proc:
            cls.proc.stdin.close()
            cls.proc.wait(timeout=10)
            cls.proc.stdout.close()

    @classmethod
    def api(cls, method, path, body=None):
        req = urllib.request.Request(cls.info["url"] + path, method=method, data=json.dumps(body).encode() if body is not None else None,
                                     headers={"Authorization": "Bearer " + cls.info["admin_token"], "Content-Type": "application/json"})
        try:
            with urllib.request.urlopen(req, timeout=10) as r:
                return r.status, json.loads(r.read() or b"{}")
        except urllib.error.HTTPError as e:
            with e:
                return e.code, json.loads(e.read() or b"{}")


@unittest.skipUnless(HAVE_SERVICE, "needs node and the cloud/ directory")
class EndToEnd(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        Service.start()
        cls.svc = Service

    @classmethod
    def tearDownClass(cls):
        Service.stop()

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = oc.Root(self.tmp.name)
        self.cmds: list[list[str]] = []
        self.runner = lambda argv: (self.cmds.append(argv) or (0, ""))
        self.applied: list[tuple] = []

    def applier(self, root, raw, sig, name, runner):
        """Stands in for `obuntu-policy import`: records the bundle and its serial like store_bundle does."""
        pol, _, _ = op.accept_bundle(raw, sig, name, "server", root.paths)
        op.store_bundle(raw, sig, name, "server", pol, root.paths)
        self.applied.append((pol["serial"], raw))
        return True, ""

    def fresh_code(self):
        st, r = self.svc.api("POST", "/v1/join-codes", {})
        self.assertEqual(st, 201)
        return r["code"]

    def enrol(self, code=None, **kw):
        return oc.enrol(self.root, self.svc.info["url"], code or self.fresh_code(), runner=self.runner,
                        hostname=kw.pop("hostname", "pc-01"), log=lambda m: None, **kw)

    # ---- enrolment
    def test_enrol_key_and_state(self):
        code = self.fresh_code()
        r = self.enrol(hostname="Enrol-PC", code=code.lower())
        self.assertEqual(r["org"], "Example Ltd")
        key = self.root.p(oc.KEY)
        self.assertEqual(key.stat().st_mode & 0o777, 0o600)
        self.assertIn(b"PRIVATE KEY", key.read_bytes())
        for f in (oc.CFG, "/etc/obuntu/enterprise/policy-source.json", oc.JOIN_STATE):
            self.assertNotIn("PRIVATE", self.root.p(f).read_text(), f)
        self.assertEqual(op.read_json(self.root.paths.source_cfg)["pubkeys"], [self.svc.info["tenant_pub"]])
        self.assertEqual(op.read_json(self.root.p(oc.JOIN_STATE))["kind"], "cloud")
        self.assertEqual(oc.status(self.root)["org"], "Example Ltd")
        self.assertIn(["systemctl", "enable", "--now", "obuntu-cloud.timer"], self.cmds)
        with self.assertRaises(oc.CloudError):                       # already enrolled
            self.enrol(self.fresh_code())
        # the one-time code is spent: a second computer cannot reuse it
        other = oc.Root(tempfile.mkdtemp(dir=self.tmp.name))
        with self.assertRaisesRegex(oc.CloudError, "not valid"):
            oc.enrol(other, self.svc.info["url"], code, runner=self.runner, hostname="pc-02", log=lambda m: None)
        self.assertFalse(other.p(oc.KEY).exists())

    def test_wrong_fingerprint_joins_nothing(self):
        with self.assertRaisesRegex(oc.CloudError, "not the one you expected"):
            self.enrol(expect_fingerprint="0000000000000000 / sha256:0000000000000000")
        self.assertFalse(self.root.p(oc.KEY).exists())
        self.assertFalse(self.root.p(oc.CFG).exists())

    def test_refuses_when_already_in_a_directory(self):
        op.atomic_write(self.root.p(oc.JOIN_STATE), json.dumps({"kind": "ad", "domain": "corp.example.com"}))
        with self.assertRaisesRegex(oc.CloudError, "already has an organisation"):
            self.enrol()

    # ---- policy
    def test_policy_fetch_verify_apply_and_have(self):
        self.enrol(hostname="pol-pc")
        self.assertEqual(oc.fetch_policy(self.root, runner=self.runner, applier=self.applier)["changed"], False)   # nothing yet
        st, pub = self.svc.api("POST", "/v1/policy", {"settings": {"screen": {"lock_after_seconds": 300}, "usb": {"storage": "block"}}})
        self.assertEqual(st, 201)
        rep = oc.fetch_policy(self.root, runner=self.runner, applier=self.applier)
        self.assertTrue(rep["changed"], rep)
        self.assertEqual(rep["serial"], pub["serial"])
        self.assertEqual(json.loads(self.applied[0][1])["screen"]["lock_after_seconds"], 300)
        again = oc.fetch_policy(self.root, runner=self.runner, applier=self.applier)       # have=serial -> 204
        self.assertFalse(again["changed"])
        self.assertEqual(len(self.applied), 1)

    def test_tampered_or_foreign_policy_is_refused(self):
        self.enrol(hostname="tam-pc")
        self.svc.api("POST", "/v1/policy", {"settings": {"screen": {"lock_after_seconds": 600}}})
        real = oc.http

        def tamper(method, url, headers, body):
            status, raw = real(method, url, headers, body)
            if status == 200 and "/policy" in url:
                j = json.loads(raw)
                j["bundle"] = j["bundle"].replace('"lock_after_seconds":600', '"lock_after_seconds":6000')
                raw = json.dumps(j).encode()
            return status, raw
        rep = oc.fetch_policy(self.root, send=tamper, runner=self.runner, applier=self.applier)
        self.assertIn("signature does not match", rep["rejected"])
        self.assertEqual(self.applied, [])
        self.assertEqual(op.load_state(self.root.paths)["sources"].get("server"), None)

    def test_checkin_payload_has_no_personal_data(self):
        body = oc.inventory(self.root, DIAG)
        text = json.dumps(body)
        for bad in PERSONAL:
            self.assertNotIn(bad, text, bad)
        self.assertEqual(body["checks"], [{"id": "CE-04", "pass": True}, {"id": "CE-06", "pass": True}, {"id": "CE-07", "pass": False}])
        self.assertEqual((body["firewall_enabled"], body["secure_boot"], body["disk_encrypted"]), (True, True, False))
        self.assertEqual(set(body), {"client_version", "os_version", "kernel", "arch", "updates_pending", "security_updates_pending",
                                     "reboot_required", "disk_encrypted", "secure_boot", "firewall_enabled", "policy_serial",
                                     "policy_stale", "ce_status", "checks"})

    def test_checkin_reaches_service_and_actions_work(self):
        self.enrol(hostname="act-pc")
        did = oc.load_cfg(self.root)["device_id"]
        self.assertTrue(oc.checkin(self.root, runner=self.runner, diag=DIAG)["ok"])
        st, dev = self.svc.api("GET", f"/v1/devices/{did}")
        self.assertEqual((st, dev["hostname"], dev["ce_status"]), (200, "act-pc", "PASS"))
        self.assertNotIn("jordan", json.dumps(dev))
        # remote lock and a wipe REQUEST
        self.svc.api("POST", f"/v1/devices/{did}/actions", {"kind": "lock"})
        self.svc.api("POST", f"/v1/devices/{did}/actions", {"kind": "wipe_request"})
        self.cmds.clear()
        self.assertEqual(oc.checkin(self.root, runner=self.runner, diag=DIAG)["actions"], 2)
        self.assertEqual(self.cmds, [["loginctl", "lock-sessions"]])           # nothing erases a disk
        self.assertTrue(oc.status(self.root)["wipe_requested"])
        self.assertEqual(oc.checkin(self.root, runner=self.runner, diag=DIAG)["actions"], 0)   # acknowledged

    def test_removed_device_is_told_and_leave_cleans_up(self):
        self.enrol(hostname="rev-pc")
        did = oc.load_cfg(self.root)["device_id"]
        self.assertEqual(self.svc.api("DELETE", f"/v1/devices/{did}")[0], 200)
        with self.assertRaisesRegex(oc.CloudError, "removed by an administrator"):
            oc.checkin(self.root, runner=self.runner, diag=DIAG)
        self.assertTrue(oc.status(self.root)["revoked"])
        self.cmds.clear()
        oc.leave(self.root, runner=self.runner, log=lambda m: None)
        self.assertIn(["obuntu-policy", "unenrol"], self.cmds)
        for f in (oc.KEY, oc.CFG, oc.JOIN_STATE):
            self.assertFalse(self.root.p(f).exists(), f)
        self.assertFalse(oc.status(self.root)["enrolled"])

    def test_sync_survives_an_outage(self):
        self.enrol(hostname="out-pc")

        def down(*a, **k):
            raise oc.CloudError("cannot reach the service: offline")
        rep = oc.sync(self.root, send=down, runner=self.runner)
        self.assertFalse(rep["ok"])
        self.assertIn("offline", oc.status(self.root)["last_sync"]["detail"])


class Pure(unittest.TestCase):
    def test_url_and_code_validation(self):
        self.assertEqual(oc.check_url("https://cloud.example.com/"), "https://cloud.example.com")
        self.assertEqual(oc.check_url("http://127.0.0.1:8787"), "http://127.0.0.1:8787")
        for bad in ("http://cloud.example.com", "ftp://x", "https://u:p@cloud.example.com", "https://cloud.example.com?x=1", "cloud.example.com", ""):
            with self.assertRaises(oc.CloudError, msg=bad):
                oc.check_url(bad)
        self.assertEqual(oc.check_code("abcd-efgh-jklm-npqr"), "ABCDEFGHJKLMNPQR")
        with self.assertRaises(oc.CloudError):
            oc.check_code("short")

    def test_openssl_fallback_makes_the_same_kind_of_key(self):
        if not shutil.which("openssl"):
            self.skipTest("no openssl")
        import unittest.mock as m
        with m.patch.dict(sys.modules, {"cryptography": None, "cryptography.hazmat.primitives": None,
                                        "cryptography.hazmat.primitives.asymmetric.ed25519": None}):
            k = oc.DeviceKey.generate()
            pub, sig = k.public_raw(), k.sign(b"hello")
        self.assertEqual(len(pub), 32)
        self.assertTrue(op._ed25519_verify(pub, sig, b"hello"))
        self.assertFalse(op._ed25519_verify(pub, sig, b"hellp"))

    def test_signed_headers_cover_method_path_query_body(self):
        k = oc.DeviceKey.generate()
        h = oc.signed_headers(k, "a" * 32, "GET", "/v1/device/policy?have=3", b"", now_ms=1700000000000, nonce="n" * 12)
        import base64
        msg = oc.signing_string("GET", "/v1/device/policy?have=3", "1700000000000", "n" * 12, b"", "a" * 32)
        self.assertTrue(op._ed25519_verify(k.public_raw(), base64.b64decode(h["X-Obuntu-Signature"]), msg))
        for other in (oc.signing_string("GET", "/v1/device/policy?have=4", "1700000000000", "n" * 12, b"", "a" * 32),
                      oc.signing_string("POST", "/v1/device/policy?have=3", "1700000000000", "n" * 12, b"", "a" * 32),
                      oc.signing_string("GET", "/v1/device/policy?have=3", "1700000000000", "n" * 12, b"x", "a" * 32)):
            self.assertFalse(op._ed25519_verify(k.public_raw(), base64.b64decode(h["X-Obuntu-Signature"]), other))


@unittest.skipUnless(HAVE_SERVICE, "needs node and the cloud/ directory")
class SignatureCompat(unittest.TestCase):
    """The service's signatures are accepted by the same verifier self-hosted policies use, and tampering is not."""

    def setUp(self):
        out = subprocess.run([NODE, str(CLOUD / "test/fixture.ts")], cwd=CLOUD, capture_output=True, text=True, timeout=60)
        if out.returncode:
            self.skipTest("node could not run the fixture")
        self.fx = json.loads(out.stdout)
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = oc.Root(self.tmp.name)
        op.atomic_write(self.root.paths.source_cfg, json.dumps({"org": "Example Ltd", "pubkeys": [self.fx["pubkey"]]}))

    def test_accepted_by_policy_py(self):
        pol, _, info = op.accept_bundle(self.fx["bundle"].encode(), self.fx["signature"], "policy.json", "server", self.root.paths)
        self.assertEqual(pol["serial"], 7)
        self.assertFalse(info["prehashed"])

    def test_tamper_wrong_key_org_and_rollback_refused(self):
        raw, sig = self.fx["bundle"].encode(), self.fx["signature"]
        with self.assertRaisesRegex(op.PolicyError, "does not match"):
            op.accept_bundle(raw.replace(b"300", b"30"), sig, "policy.json", "server", self.root.paths)
        op.atomic_write(self.root.paths.source_cfg, json.dumps({"org": "Example Ltd", "pubkeys": [
            "RWQAAAAAAAAAAIYvRM0m3WNw8zwSdF1Ik2NmzB7DqXz+ekJ3uMxVxNWs"]}))
        with self.assertRaises(op.PolicyError):
            op.accept_bundle(raw, sig, "policy.json", "server", self.root.paths)
        op.atomic_write(self.root.paths.source_cfg, json.dumps({"org": "Other Ltd", "pubkeys": [self.fx["pubkey"]]}))
        with self.assertRaisesRegex(op.PolicyError, "enrolled with"):
            op.accept_bundle(raw, sig, "policy.json", "server", self.root.paths)
        op.atomic_write(self.root.paths.source_cfg, json.dumps({"org": "Example Ltd", "pubkeys": [self.fx["pubkey"]]}))
        st = op.load_state(self.root.paths)
        st["sources"]["server"] = {"serial": 9, "sha256": "x"}
        op.save_state(self.root.paths, st)
        with self.assertRaisesRegex(op.PolicyError, "rollback"):
            op.accept_bundle(raw, sig, "policy.json", "server", self.root.paths)


class Tunnel(unittest.TestCase):
    TOKEN = "eyJhIjoiMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAiLCJ0IjoiMDAwMCJ9" * 2

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = ot.Root(self.tmp.name)
        self.cmds = []
        self.logs = []

    def test_setup_keeps_the_token_in_a_root_only_file_and_nowhere_else(self):
        ot.setup(self.root, self.TOKEN + "\n", which=lambda n: "/usr/bin/cloudflared", runner=lambda a: (self.cmds.append(a) or (0, "")), log=self.logs.append)
        env = self.root.p(ot.ENV_FILE)
        self.assertEqual(env.stat().st_mode & 0o777, 0o600)
        self.assertEqual(env.read_text(), f"TUNNEL_TOKEN={self.TOKEN}\n")
        unit = self.root.p(ot.UNIT).read_text()
        self.assertNotIn(self.TOKEN, unit)
        self.assertIn("EnvironmentFile=" + ot.ENV_FILE, unit)
        self.assertIn("NoNewPrivileges=yes", unit)
        self.assertNotIn(self.TOKEN, " ".join(" ".join(c) for c in self.cmds) + "\n".join(self.logs))
        self.assertIn(["systemctl", "enable", "--now", "obuntu-cloudflared.service"], self.cmds)
        self.assertTrue(ot.status(self.root, runner=lambda a: (0, "active\n"))["active"])
        ot.remove(self.root, runner=lambda a: (0, ""), log=lambda m: None)
        self.assertFalse(env.exists())
        self.assertFalse(self.root.p(ot.UNIT).exists())

    def test_refuses_bad_token_and_missing_cloudflared(self):
        with self.assertRaisesRegex(ot.TunnelError, "token"):
            ot.setup(self.root, "short", which=lambda n: "/usr/bin/cloudflared", runner=lambda a: (0, ""))
        with self.assertRaisesRegex(ot.TunnelError, "not installed"):
            ot.setup(self.root, self.TOKEN, which=lambda n: None, runner=lambda a: (0, ""))
        self.assertFalse(self.root.p(ot.ENV_FILE).exists())

    def test_plan_changes_nothing_and_says_what_it_does_not_do(self):
        text = ot.plan_text(self.root, which=lambda n: None)
        self.assertIn("[FAIL] cloudflared is installed", text)
        self.assertIn("does NOT", text)
        self.assertFalse(self.root.p(ot.UNIT).exists())


if __name__ == "__main__":
    unittest.main()
