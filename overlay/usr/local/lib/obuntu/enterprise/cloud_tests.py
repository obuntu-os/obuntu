"""Offline tests for Obuntu Cloud (`python3 -m unittest enterprise.cloud_tests` from lib/obuntu).

The happy paths run against the REAL service code (cloud/ in the repo) on a loopback port with an
in-memory database and a fake identity provider, started with node: no network, no Cloudflare, no
root, no changes to the real system. They skip when node (22+) or the cloud/ directory is missing.
"""
from __future__ import annotations

import base64
import json
import os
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
CLOUD = pathlib.Path(os.environ.get("OBUNTU_CLOUD_DIR") or REPO / "cloud")     # a checkout of the cloud service, optional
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


try:
    from cryptography.hazmat.primitives import hashes as _hashes, serialization as _ser
    from cryptography.hazmat.primitives.asymmetric import ec as _ec
    from cryptography.hazmat.primitives.asymmetric.utils import decode_dss_signature as _dss
except ImportError:                                           # pragma: no cover
    _ec = None


class FakeTpm:
    """Stands in for the hardware: a P-256 key whose raw r||s signatures the service verifies like a real quote."""

    def __init__(self, available=True):
        self.up = available
        self.sk = _ec.generate_private_key(_ec.SECP256R1()) if _ec and available else None
        self.messages: list[bytes] = []

    def missing(self):
        return "" if self.up else "this computer has no TPM 2.0 device"

    def available(self):
        return self.up

    def attest(self, message):
        if not self.up:
            raise oc.CloudError("a TPM was asked for, but " + self.missing())
        self.messages.append(message)
        r, s = _dss(self.sk.sign(message, _ec.ECDSA(_hashes.SHA256())))
        spki = self.sk.public_key().public_bytes(_ser.Encoding.DER, _ser.PublicFormat.SubjectPublicKeyInfo)
        return base64.b64encode(spki).decode(), base64.b64encode(r.to_bytes(32, "big") + s.to_bytes(32, "big")).decode()


def spy(real=None):
    """A send() that records (method, path) and can rewrite check-in answers."""
    calls: list[tuple[str, str]] = []
    mod = {"checkin": None}

    def send(method, url, headers, body):
        path = url.split("/v1/", 1)[-1] if "/v1/" in url else url
        calls.append((method, "/v1/" + path.split("?")[0]))
        status, raw = (real or oc.http)(method, url, headers, body)
        if mod["checkin"] and url.endswith("/v1/device/checkin") and status == 200:
            raw = json.dumps(mod["checkin"](json.loads(raw))).encode()
        return status, raw
    send.calls, send.mod = calls, mod
    return send


@unittest.skipUnless(HAVE_SERVICE and _ec, "needs node, the cloud/ service and python3-cryptography")
class EndToEndV02(unittest.TestCase):
    """The optional v0.2.0 hooks against a real local service."""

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
        self.applied: list[int] = []

    def applier(self, root, raw, sig, name, runner):
        pol, _, _ = op.accept_bundle(raw, sig, name, "server", root.paths)
        op.store_bundle(raw, sig, name, "server", pol, root.paths)
        self.applied.append(pol["serial"])
        return True, ""

    def code(self, **kw):
        st, r = self.svc.api("POST", "/v1/join-codes", kw)
        self.assertEqual(st, 201)
        return r["code"]

    def enrol(self, root=None, host="v2-pc", **kw):
        code = kw.pop("code", None) or self.code()
        return oc.enrol(root or self.root, self.svc.info["url"], code, runner=self.runner, hostname=host, log=lambda m: None, **kw)

    def device(self):
        return self.svc.api("GET", "/v1/devices/" + oc.load_cfg(self.root)["device_id"])[1]

    def actions(self):
        return self.svc.api("GET", "/v1/devices/" + oc.load_cfg(self.root)["device_id"] + "/actions")[1]["actions"]

    # ---- 1. one round trip
    def test_sync_is_one_request_and_brings_the_policy(self):
        self.enrol()
        st, pub = self.svc.api("POST", "/v1/policy", {"settings": {"screen": {"lock_after_seconds": 300}}})
        self.assertEqual(st, 201)
        send = spy()
        rep = oc.sync(self.root, send=send, runner=self.runner, applier=self.applier)
        self.assertTrue(rep["ok"], rep)
        self.assertEqual(send.calls, [("POST", "/v1/device/checkin")])             # no GET /v1/device/policy
        self.assertEqual((rep["policy"]["changed"], rep["policy"]["serial"]), (True, pub["serial"]))
        self.assertEqual(self.applied, [pub["serial"]])
        send2 = spy()
        rep2 = oc.sync(self.root, send=send2, runner=self.runner, applier=self.applier)       # have == serial: nothing new
        self.assertEqual(send2.calls, [("POST", "/v1/device/checkin")])
        self.assertFalse(rep2["policy"]["changed"])
        self.assertEqual(self.applied, [pub["serial"]])
        self.assertEqual(self.device()["policy_serial"], pub["serial"])

    def test_older_service_without_inline_policy_falls_back_to_the_get(self):
        self.enrol()
        st, pub = self.svc.api("POST", "/v1/policy", {"settings": {"screen": {"lock_after_seconds": 600}}})
        send = spy()
        send.mod["checkin"] = lambda j: {k: v for k, v in j.items() if k != "policy"}   # what a v0.1 service answers
        rep = oc.sync(self.root, send=send, runner=self.runner, applier=self.applier)
        self.assertTrue(rep["ok"], rep)
        self.assertEqual([c[1] for c in send.calls], ["/v1/device/checkin", "/v1/device/policy"])
        self.assertEqual(self.applied, [pub["serial"]])

    def test_inline_policy_is_verified_like_any_other(self):
        self.enrol()
        self.svc.api("POST", "/v1/policy", {"settings": {"screen": {"lock_after_seconds": 900}}})
        send = spy()

        def tamper(j):
            j["policy"]["bundle"] = j["policy"]["bundle"].replace('"lock_after_seconds":900', '"lock_after_seconds":9000')
            return j
        send.mod["checkin"] = tamper
        rep = oc.sync(self.root, send=send, runner=self.runner, applier=self.applier)
        self.assertIn("signature does not match", rep["policy"]["rejected"])
        self.assertEqual(self.applied, [])
        self.assertFalse(rep["ok"])

    def test_flatpak_and_snap_sections_travel_through_the_service(self):
        self.enrol()
        st, pub = self.svc.api("POST", "/v1/policy", {"settings": {
            "flatpak": {"allowed_apps": ["org.mozilla.firefox"], "remove_unlisted": True},
            "snap": {"enabled": False}}})
        self.assertEqual(st, 201, pub)
        rep = oc.sync(self.root, runner=self.runner, applier=self.applier)
        self.assertTrue(rep["policy"]["changed"], rep)
        raw = next(self.root.paths.bundles.glob("server.json")).read_bytes()
        self.assertEqual(op.validate(op.parse_bundle(raw, "policy.json"))[0]["snap"], {"enabled": False})

    # ---- 3. wipe lifecycle
    def wipe(self):
        did = oc.load_cfg(self.root)["device_id"]
        st, r = self.svc.api("POST", f"/v1/devices/{did}/actions", {"kind": "wipe_request"})
        self.assertEqual(st, 201)
        oc.checkin(self.root, runner=self.runner, diag=DIAG)                       # delivered here...
        oc.checkin(self.root, runner=self.runner, diag=DIAG)                       # ...and acknowledged on the next one
        return r["action_id"]

    def test_wipe_is_recorded_then_approved_locally_then_completed(self):
        self.enrol(host="wipe-pc")
        aid = self.wipe()
        self.assertEqual([a["state"] for a in self.actions()], ["delivered"])
        self.assertEqual(oc.status(self.root)["wipe_state"], "pending")
        with self.assertRaisesRegex(oc.CloudError, "explicit confirmation"):
            oc.wipe_respond(self.root, "approve")
        with self.assertRaisesRegex(oc.CloudError, "cannot be completed"):                 # approval first
            oc.wipe_respond(self.root, "complete", confirmed=True)
        self.assertEqual(oc.wipe_respond(self.root, "approve", confirmed=True)["erased_anything"], False)
        self.assertEqual(self.actions()[0]["state"], "delivered")                          # not sent until the check-in
        self.assertEqual(oc.checkin(self.root, runner=self.runner, diag=DIAG)["reports"], 1)
        self.assertEqual(self.actions()[0]["state"], "approved_locally")
        self.assertEqual(oc.status(self.root)["pending_reports"], 0)
        oc.wipe_respond(self.root, "complete", confirmed=True)
        oc.checkin(self.root, runner=self.runner, diag=DIAG)
        self.assertEqual(self.actions()[0]["state"], "completed")
        self.assertEqual(self.device()["status"], "revoked")                               # the service revoked it
        with self.assertRaisesRegex(oc.CloudError, "removed by an administrator"):
            oc.checkin(self.root, runner=self.runner, diag=DIAG)
        self.assertEqual(self.cmds.count(["loginctl", "lock-sessions"]), 0)
        self.assertFalse([c for c in self.cmds if c[0] in ("wipefs", "shred", "dd", "mkfs", "cryptsetup")])

    def test_wipe_can_be_declined_and_a_decline_is_final(self):
        self.enrol(host="decl-pc")
        self.wipe()
        oc.wipe_respond(self.root, "decline", confirmed=True)
        oc.checkin(self.root, runner=self.runner, diag=DIAG)
        self.assertEqual(self.actions()[0]["state"], "declined_locally")
        with self.assertRaises(oc.CloudError):
            oc.wipe_respond(self.root, "approve", confirmed=True)
        self.assertEqual(self.device()["status"], "active")

    def test_cancelled_wipe_disappears_locally(self):
        self.enrol(host="canc-pc")
        aid = self.wipe()
        self.assertTrue(oc.status(self.root)["wipe_requested"])
        did = oc.load_cfg(self.root)["device_id"]
        self.assertEqual(self.svc.api("DELETE", f"/v1/devices/{did}/actions/{aid}")[0], 200)
        r = oc.checkin(self.root, runner=self.runner, diag=DIAG)
        self.assertEqual(r["cancelled"], 1)
        self.assertFalse(oc.status(self.root)["wipe_requested"])
        self.assertEqual(oc.checkin(self.root, runner=self.runner, diag=DIAG)["cancelled"], 0)    # told once
        with self.assertRaisesRegex(oc.CloudError, "no wipe request"):
            oc.wipe_respond(self.root, "approve", confirmed=True)

    def test_repeat_delivery_does_not_reset_a_local_answer(self):
        self.enrol(host="rep-pc")
        aid = self.wipe()
        oc.wipe_respond(self.root, "approve", confirmed=True)
        oc.handle_actions(self.root, [{"id": aid, "kind": "wipe_request"}], self.runner)
        self.assertEqual(oc.status(self.root)["wipe_state"], "approved_locally")

    # ---- 4. TPM + rotate-key
    def test_join_with_a_tpm_and_rotate_the_key(self):
        tpm = FakeTpm()
        r = self.enrol(host="tpm-pc", tpm=tpm)
        self.assertEqual(r["key_type"], "tpm2")
        self.assertTrue(tpm.messages[0].startswith(b"obuntu-tpm2\n"))
        d = self.device()
        self.assertEqual((d["key_type"], d["tpm_attested"]), ("tpm2", True))
        self.assertTrue(oc.checkin(self.root, runner=self.runner, diag=DIAG)["ok"])
        old = self.root.p(oc.KEY).read_bytes()
        self.assertEqual(oc.rotate_key(self.root, tpm=tpm, log=lambda m: None)["key_type"], "tpm2")
        self.assertNotEqual(old, self.root.p(oc.KEY).read_bytes())
        self.assertEqual(self.root.p(oc.KEY).stat().st_mode & 0o777, 0o600)
        self.assertFalse(self.root.p(oc.KEY + ".new").exists())
        self.assertTrue(tpm.messages[-1].startswith(b"obuntu-tpm2-rotate\n"))
        self.assertTrue(oc.checkin(self.root, runner=self.runner, diag=DIAG)["ok"])        # the new key works
        self.assertTrue(self.device()["tpm_attested"])
        # a TPM device cannot be silently downgraded: without the TPM nothing changes
        with self.assertRaisesRegex(oc.CloudError, "cannot go back"):
            oc.rotate_key(self.root, tpm=FakeTpm(available=False), log=lambda m: None)
        # and the old key no longer signs: only the new one was kept
        self.assertTrue(oc.checkin(self.root, runner=self.runner, diag=DIAG)["ok"])

    def test_a_join_code_that_needs_a_tpm(self):
        code = self.code(require_tpm=True)
        with self.assertRaisesRegex(oc.CloudError, "needs a TPM"):
            self.enrol(code=code, host="soft-pc")                                           # software key: refused
        self.assertFalse(self.root.p(oc.KEY).exists())
        self.assertEqual(self.enrol(code=code, host="soft-pc", tpm=FakeTpm())["key_type"], "tpm2")   # the code was not burnt

    def test_software_key_rotation_and_failed_rotation_keeps_the_old_key(self):
        self.enrol(host="rot-pc")
        self.assertEqual(oc.status(self.root)["key_type"], "software")
        before = self.root.p(oc.KEY).read_bytes()

        def refuse(method, url, headers, body):
            if url.endswith("/rotate-key"):
                return 403, b'{"error":"bad_proof"}'
            return oc.http(method, url, headers, body)
        with self.assertRaisesRegex(oc.CloudError, "proof for the new key"):
            oc.rotate_key(self.root, send=refuse, log=lambda m: None)
        self.assertEqual(self.root.p(oc.KEY).read_bytes(), before)
        self.assertFalse(self.root.p(oc.KEY + ".new").exists())
        oc.rotate_key(self.root, log=lambda m: None)
        self.assertNotEqual(self.root.p(oc.KEY).read_bytes(), before)
        self.assertTrue(oc.checkin(self.root, runner=self.runner, diag=DIAG)["ok"])
        # --tpm on a software device can be adopted at rotation
        self.assertEqual(oc.rotate_key(self.root, tpm=FakeTpm(), log=lambda m: None)["key_type"], "tpm2")
        self.assertEqual(self.device()["key_type"], "tpm2")

    # ---- 5. directory coexistence
    def directory_pc(self):
        op.atomic_write(self.root.p(oc.JOIN_STATE), json.dumps({"kind": "ad", "org": "Corp", "domain": "corp.example.com"}))
        self.dir_cfg = {"org": "Corp", "url": "", "pubkeys": ["untrusted comment: dir\nRWQdirectorykeydirectorykeydirectorykeydirectorykeydirectoryk"],
                        "host_groups": ["dir"], "directory": {"server": "dc1.corp.example.com", "domain": "corp.example.com"}}
        op.atomic_write(self.root.paths.source_cfg, json.dumps(self.dir_cfg))
        for f in ("etc/sssd/sssd.conf", "etc/krb5.conf", "etc/samba/smb.conf"):
            op.atomic_write(self.root.p(f), "# directory-owned\n")

    def test_a_directory_joined_pc_can_also_pair_with_the_cloud(self):
        self.directory_pc()
        before = {f: self.root.p(f).read_text() for f in ("etc/sssd/sssd.conf", "etc/krb5.conf", "etc/samba/smb.conf", "etc/obuntu/enterprise/state.json")}
        with self.assertRaisesRegex(oc.CloudError, "with-directory"):                       # not by accident
            self.enrol(host="dir-pc")
        self.enrol(host="dir-pc", directory=True)
        d = self.device()
        self.assertEqual((d["identity_mode"], d["directory_realm"]), ("directory", "CORP.EXAMPLE.COM"))
        self.assertEqual(before, {f: self.root.p(f).read_text() for f in before})           # nothing of the directory touched
        sc = op.read_json(self.root.paths.source_cfg)
        self.assertEqual((sc["pubkeys"], sc["org"], sc["directory"]), (self.dir_cfg["pubkeys"], "Corp", self.dir_cfg["directory"]))
        self.assertEqual(sc["source_pubkeys"]["server"], [self.svc.info["tenant_pub"]])
        self.assertEqual(sc["source_orgs"]["server"], "Example Ltd")
        self.svc.api("POST", "/v1/policy", {"settings": {"screen": {"lock_after_seconds": 300}}})
        send = spy()
        rep = oc.sync(self.root, send=send, runner=self.runner, applier=self.applier)       # accepted although the org differs
        self.assertTrue(rep["policy"]["changed"], rep)
        body = oc.inventory(self.root, DIAG)
        self.assertEqual((body["identity_mode"], body["directory_realm"]), ("directory", "CORP.EXAMPLE.COM"))
        self.assertEqual(oc.status(self.root)["identity_mode"], "directory")
        # leaving the cloud leaves the directory exactly as it was
        self.cmds.clear()
        oc.leave(self.root, runner=self.runner, log=lambda m: None)
        self.assertNotIn(["obuntu-policy", "unenrol"], self.cmds)
        self.assertEqual(op.read_json(self.root.paths.source_cfg), self.dir_cfg)
        self.assertEqual(op.read_json(self.root.p(oc.JOIN_STATE))["kind"], "ad")
        self.assertEqual(before, {f: self.root.p(f).read_text() for f in before})
        self.assertFalse(self.root.p(oc.CFG).exists())
        self.assertNotIn("server", op.load_state(self.root.paths)["sources"])

    def test_directory_pairing_needs_a_directory_and_a_realm(self):
        with self.assertRaisesRegex(oc.CloudError, "joined to one first"):
            self.enrol(host="nodir-pc", directory=True)
        op.atomic_write(self.root.p(oc.JOIN_STATE), json.dumps({"kind": "ldap"}))
        with self.assertRaisesRegex(oc.CloudError, "realm"):
            self.enrol(host="nodir-pc", directory=True)
        self.assertEqual(self.enrol(host="nodir-pc", directory=True, directory_realm="corp.example.org")["identity_mode"], "directory")
        self.assertEqual(oc.load_cfg(self.root)["directory_realm"], "CORP.EXAMPLE.ORG")


class OfflineV02(unittest.TestCase):
    """No service, no node: scripted answers."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = oc.Root(self.tmp.name)
        key = oc.DeviceKey.generate()
        oc.write_private(self.root.p(oc.KEY), key.pem)
        oc.save_cfg(self.root, {"url": "https://cloud.example.com", "org": "Example Ltd", "device_id": "a" * 32})
        self.bodies: list[dict] = []
        self.answer = {"ok": True, "actions": []}

    def send(self, method, url, headers, body):
        if method == "POST":
            self.bodies.append(json.loads(body))
            return 200, json.dumps(self.answer).encode()
        return 204, b""

    def test_the_checkin_asks_for_the_policy_and_reports_what_it_has(self):
        oc.checkin(self.root, send=self.send, diag=DIAG)
        b = self.bodies[0]
        self.assertTrue(b["want_policy"])
        self.assertEqual(b["have_policy"], 0)
        self.assertNotIn("action_reports", b)                                              # nothing to report: no key
        self.assertNotIn("identity_mode", b)                                               # dormant extras stay out
        self.assertNotIn("tpm_backed", b)
        self.assertEqual(oc.checkin(self.root, send=self.send, diag=DIAG, want_policy=False)["policy_inline"], False)
        self.assertNotIn("want_policy", self.bodies[1])

    def test_policy_null_means_nothing_new_and_no_second_request(self):
        self.answer["policy"] = None
        r = oc.checkin(self.root, send=self.send, diag=DIAG)
        self.assertTrue(r["policy_inline"])
        self.assertFalse(r["policy"]["changed"])
        seen = []
        self.assertTrue(oc.sync(self.root, send=lambda m, u, h, b: (seen.append(m), self.send(m, u, h, b))[1])["ok"])
        self.assertEqual(seen, ["POST"])

    def test_old_service_answer_triggers_the_fallback_get(self):
        seen = []

        def old(m, u, h, b):
            seen.append(m)
            return self.send(m, u, h, b)
        rep = oc.sync(self.root, send=old)
        self.assertEqual(seen, ["POST", "GET"])
        self.assertTrue(rep["ok"])

    def test_a_revoked_device_does_not_try_the_fallback(self):
        seen = []

        def gone(m, u, h, b):
            seen.append(m)
            return 401, b'{"error":"device_revoked"}'
        rep = oc.sync(self.root, send=gone)
        self.assertEqual(seen, ["POST"])
        self.assertFalse(rep["ok"])
        self.assertTrue(oc.status(self.root)["revoked"])

    def test_unsent_reports_survive_an_outage_and_are_sent_once(self):
        op.atomic_write(self.root.p(oc.WIPE), json.dumps({"id": "b" * 32, "state": "pending"}))
        oc.wipe_respond(self.root, "decline", confirmed=True)

        def down(*a):
            raise oc.CloudError("cannot reach the service: offline")
        with self.assertRaises(oc.CloudError):
            oc.checkin(self.root, send=down, diag=DIAG)
        self.assertEqual(oc.status(self.root)["pending_reports"], 1)
        oc.checkin(self.root, send=self.send, diag=DIAG)
        self.assertEqual(self.bodies[0]["action_reports"], [{"id": "b" * 32, "status": "declined_locally"}])
        oc.checkin(self.root, send=self.send, diag=DIAG)
        self.assertNotIn("action_reports", self.bodies[1])

    def test_wipe_answers_are_validated(self):
        with self.assertRaises(oc.CloudError):
            oc.wipe_respond(self.root, "erase", confirmed=True)
        with self.assertRaisesRegex(oc.CloudError, "no wipe request"):
            oc.wipe_respond(self.root, "approve", confirmed=True)

    def test_without_a_tpm_or_tools_a_tpm_join_is_refused_before_anything_happens(self):
        for t in (oc.Tpm(self.root, which=lambda n: None), oc.Tpm(self.root, which=lambda n: "/x", exists=lambda p: False)):
            self.assertFalse(t.available())
            with self.assertRaisesRegex(oc.CloudError, "TPM"):
                t.attest(b"x")
        other = oc.Root(tempfile.mkdtemp(dir=self.tmp.name))
        sent = []
        with self.assertRaisesRegex(oc.CloudError, "Nothing was changed"):
            oc.enrol(other, "https://cloud.example.com", "ABCD-EFGH-JKLM-NPQR", send=lambda *a: sent.append(a),
                     tpm=oc.Tpm(other, which=lambda n: None), log=lambda m: None)
        self.assertEqual(sent, [])
        self.assertFalse(other.p(oc.KEY).exists())
        with self.assertRaisesRegex(oc.CloudError, "cannot go back"):
            oc.save_cfg(self.root, {**oc.load_cfg(self.root), "key_type": "tpm2"})
            oc.rotate_key(self.root, send=self.send, tpm=oc.Tpm(self.root, which=lambda n: None), log=lambda m: None)

    def test_tpm_tools_are_driven_in_order_and_the_key_blobs_stay_private(self):
        calls = []

        def fake(argv, cwd):
            calls.append(argv[0])
            d = pathlib.Path(cwd)
            {"tpm2_create": lambda: ((d / "ak.pub").write_bytes(b"pub"), (d / "ak.priv").write_bytes(b"priv")),
             "tpm2_readpublic": lambda: (d / "ak.der").write_bytes(b"\x30" * 91),
             "tpm2_sign": lambda: (d / "sig.bin").write_bytes(b"\x01" * 64)}.get(argv[0], lambda: None)()
            return 0, ""
        t = oc.Tpm(self.root, runner=fake, which=lambda n: "/x", exists=lambda p: True)
        ak, sig = t.attest(b"hello")
        self.assertEqual(len(base64.b64decode(ak)), 91)
        self.assertEqual(len(base64.b64decode(sig)), 64)
        self.assertEqual(calls, ["tpm2_createprimary", "tpm2_create", "tpm2_load", "tpm2_readpublic", "tpm2_sign"])
        store = self.root.p(oc.TPM_DIR)
        self.assertEqual(store.stat().st_mode & 0o777, 0o700)
        self.assertEqual((store / "ak.priv").stat().st_mode & 0o777, 0o600)
        calls.clear()
        t.attest(b"again")                                                                  # the key is reused, not re-created
        self.assertNotIn("tpm2_create", calls)

        def broken(argv, cwd):
            return (1, "TPM_RC_FAILURE") if argv[0] == "tpm2_sign" else fake(argv, cwd)
        with self.assertRaisesRegex(oc.CloudError, "refused tpm2_sign"):
            oc.Tpm(self.root, runner=broken, which=lambda n: "/x", exists=lambda p: True).attest(b"x")

    def test_directory_trust_is_pinned_per_source(self):
        cfg = {"org": "Corp", "pubkeys": ["dir-key"], "host_groups": ["dir"],
               "source_pubkeys": {"server": ["cloud-key"]}, "source_orgs": {"server": "Example Ltd"}}
        self.assertEqual(op.source_trust(cfg, "server"), (["cloud-key"], "Example Ltd"))
        self.assertEqual(op.source_trust(cfg, "directory"), (["dir-key"], "Corp"))        # the cloud key cannot sign these
        self.assertEqual(op.source_trust({"org": "O", "pubkeys": ["k"]}, "server"), (["k"], "O"))

    def test_status_and_inventory_are_quiet_extras_only_when_used(self):
        s = oc.status(self.root)
        self.assertEqual((s["key_type"], s["identity_mode"], s["wipe_state"]), ("software", "local", ""))
        oc.save_cfg(self.root, {**oc.load_cfg(self.root), "key_type": "tpm2", "identity_mode": "directory", "directory_realm": "CORP.EXAMPLE.COM"})
        b = oc.inventory(self.root, DIAG)
        self.assertEqual((b["tpm_backed"], b["identity_mode"], b["directory_realm"]), (True, "directory", "CORP.EXAMPLE.COM"))
        self.assertEqual(oc.CLIENT_VERSION, "0.2.0")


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
