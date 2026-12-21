"""Offline tests for obuntu-enterprise (`python3 -m unittest enterprise.enterprise_tests` from lib/obuntu).

Fake probes and a fake runner in a temporary root: no DNS, no network, no root, no
changes to the real system.
"""
from __future__ import annotations

import json
import pathlib
import struct
import sys
import tempfile
import time
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from enterprise import join as oe      # noqa: E402

AD = {"domain": "Corp.Example.com", "admin_user": "Administrator", "login_groups": "Obuntu Users, Staff",
      "admin_groups": "Obuntu Admins", "computer_name": "OBU-PC1"}


def fake_probes(srv=(("dc1.corp.example.com", 389),), closed=(), offset=1.5):
    return oe.Probes(srv=lambda name: list(srv), tcp=lambda h, p: p not in closed, ntp=lambda h: offset,
                     tls=lambda uri, st, ca: (True, "TLSv1.3 certificate verified"), which=lambda n: None,
                     hostname=lambda: "obu-pc1", ntp_synced=lambda: True)


class Root(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.r = oe.Root(self.tmp.name)
        etc = pathlib.Path(self.tmp.name) / "etc"
        (etc / "pam.d").mkdir(parents=True)
        (etc / "passwd").write_text("root:x:0:0::/root:/bin/bash\nalice:x:1000:1000::/home/alice:/bin/bash\n"
                                    "svc:x:999:999::/:/usr/sbin/nologin\n")
        (etc / "group").write_text("sudo:x:27:alice,ghost\nalice:x:1000:\n")
        (etc / "pam.d/greetd").write_text("#%PAM-1.0\n@include login\n-auth optional pam_gnome_keyring.so\n")
        (etc / "pam.d/login").write_text("auth requisite pam_nologin.so\n@include common-auth\n@include common-account\n"
                                         "@include common-session\n")
        for f in ("common-auth", "common-account", "common-session"):
            (etc / "pam.d" / f).write_text("# x\n")

    def tearDown(self):
        self.tmp.cleanup()

    def f(self, path) -> pathlib.Path:
        return self.r.p(path)


class ParamTests(unittest.TestCase):
    def test_ad(self):
        p = oe.validate_params("ad", AD)
        self.assertEqual(p["domain"], "corp.example.com")
        self.assertEqual(p["login_groups"], ["Obuntu Users", "Staff"])
        self.assertFalse(p["gpo_enforce"])
        self.assertEqual(p["membership"], "samba")
        self.assertEqual(p["org"], "corp.example.com")

    def test_rejects(self):
        cases = [("ad", dict(AD, domain="corp")), ("ad", dict(AD, computer_name="WAY-TOO-LONG-NAME-1")),
                 ("ad", dict(AD, ou="Laptops")), ("ad", dict(AD, admin_groups="bad,gr:oup")),
                 ("ldap", {"uri": "ldap://x.example.com", "base_dn": "dc=x", "ca_file": "/ca.pem"}),
                 ("ldap", {"uri": "ldaps://x.example.com", "base_dn": "nope", "ca_file": "ca.pem"}),
                 ("policy", {"org": "X", "code": "not-a-key"}),
                 ("policy", {"org": "X", "code": "RWQ" + "A" * 53, "url": "http://insecure"}),
                 ("nope", {})]
        for kind, p in cases:
            with self.assertRaises(oe.EnterpriseError, msg=f"{kind} {p}"):
                oe.validate_params(kind, p)

    def test_ldap_starttls_ok(self):
        p = oe.validate_params("ldap", {"uri": "ldap://ldap.example.com", "starttls": True,
                                        "base_dn": "dc=example,dc=com", "ca_file": "/etc/ca.pem"})
        self.assertTrue(p["starttls"])
        self.assertFalse(oe.needs_secret(p))
        self.assertTrue(oe.needs_secret(dict(p, bind_dn="uid=r,dc=example,dc=com")))


class ProbeParsingTests(unittest.TestCase):
    def test_parse_srv_formats(self):
        resolvectl = ("_ldap._tcp.dc._msdcs.corp.example.com IN SRV 0 100 389 dc2.corp.example.com -- link: wlan0\n"
                      "_ldap._tcp.dc._msdcs.corp.example.com IN SRV 0 200 389 dc1.corp.example.com -- link: wlan0\n")
        self.assertEqual(oe.parse_srv(resolvectl)[0], ("dc1.corp.example.com", 389))
        self.assertEqual(oe.parse_srv("10 5 389 dc9.corp.example.com.\n"), [("dc9.corp.example.com", 389)])
        host = "_ldap._tcp.x has SRV record 0 100 389 dc3.x.\n"
        self.assertEqual(oe.parse_srv(host), [("dc3.x", 389)])
        self.assertEqual(oe.parse_srv("Host not found"), [])

    def test_parse_sntp(self):
        t0 = time.time()
        server = t0 + 30.0
        sec = int(server) + oe.NTP_EPOCH
        frac = int((server % 1) * 2 ** 32)
        pkt = bytearray(48)
        pkt[32:40] = struct.pack("!II", sec, frac)
        pkt[40:48] = struct.pack("!II", sec, frac)
        off = oe.parse_sntp(bytes(pkt), t0, t0)
        self.assertAlmostEqual(off, 30.0, places=2)
        self.assertIsNone(oe.parse_sntp(b"short", t0, t0))


class PamTests(Root):
    def test_greetd_reaches_common_through_login(self):
        self.assertTrue(oe.greetd_pam(self.r)["ok"])

    def test_missing_includes_are_added(self):
        self.f("/etc/pam.d/greetd").write_text("#%PAM-1.0\nauth required pam_unix.so\nsession optional pam_systemd.so\n")
        st = oe.greetd_pam(self.r)
        self.assertEqual(st["missing"], ["common-auth", "common-account", "common-session"])
        fixed = oe.greetd_pam_fixed(self.f("/etc/pam.d/greetd").read_text(), st["missing"])
        self.assertTrue(fixed.startswith("#%PAM-1.0\n"))
        self.assertIn("session optional pam_systemd.so", fixed)
        lines = fixed.splitlines()
        self.assertLess(lines.index("@include common-auth"), lines.index("@include common-account"))
        self.assertLess(lines.index("@include common-account"), lines.index("@include common-session"))
        self.f("/etc/pam.d/greetd").write_text(fixed)
        self.assertTrue(oe.greetd_pam(self.r)["ok"])

    def test_include_loop_is_safe(self):
        self.f("/etc/pam.d/greetd").write_text("@include greetd\n")
        self.assertFalse(oe.greetd_pam(self.r)["ok"])

    def test_local_admins(self):
        self.assertEqual(oe.local_admins(self.r), ["alice"])        # ghost has no passwd entry


class PreflightTests(Root):
    def test_ad_ok(self):
        p = oe.validate_params("ad", AD)
        checks = oe.preflight(p, self.r, fake_probes())
        self.assertFalse([c for c in checks if c["status"] == "fail"], checks)
        ids = {c["id"] for c in checks}
        self.assertTrue({"local-admin", "hostname", "dns-srv", "ports", "clock", "pam-greetd"} <= ids)

    def test_ad_failures(self):
        p = oe.validate_params("ad", AD)
        checks = {c["id"]: c for c in oe.preflight(p, self.r, fake_probes(srv=()))}
        self.assertEqual(checks["dns-srv"]["status"], "fail")
        checks = {c["id"]: c for c in oe.preflight(p, self.r, fake_probes(closed=(88,), offset=400))}
        self.assertEqual(checks["ports"]["status"], "fail")
        self.assertEqual(checks["clock"]["status"], "fail")

    def test_no_local_admin_blocks(self):
        self.f("/etc/group").write_text("sudo:x:27:\n")
        checks = {c["id"]: c for c in oe.preflight(oe.validate_params("ad", AD), self.r, fake_probes())}
        self.assertEqual(checks["local-admin"]["status"], "fail")

    def test_already_joined_blocks(self):
        self.f("/etc/obuntu/enterprise").mkdir(parents=True)
        self.f(oe.STATE).write_text(json.dumps({"kind": "ad", "domain": "old.example.com"}))
        checks = {c["id"]: c for c in oe.preflight(oe.validate_params("ad", AD), self.r, fake_probes())}
        self.assertEqual(checks["not-joined"]["status"], "fail")

    def test_ldap_needs_ca(self):
        p = oe.validate_params("ldap", {"uri": "ldaps://ldap.example.com", "base_dn": "dc=example,dc=com",
                                        "ca_file": "/etc/ca.pem"})
        checks = {c["id"]: c for c in oe.preflight(p, self.r, fake_probes())}
        self.assertEqual(checks["ca"]["status"], "fail")
        self.f("/etc/ca.pem").write_text("-----BEGIN CERTIFICATE-----\nx\n-----END CERTIFICATE-----\n")
        checks = {c["id"]: c for c in oe.preflight(p, self.r, fake_probes())}
        self.assertEqual(checks["tls"]["status"], "ok")


class PolicyPreflightTests(Root):
    def test_policy_server_bundle_checked(self):
        try:
            from enterprise import policy_tests as pt
            sk, kid, pub = pt.make_key()
        except Exception:                      # python3-cryptography missing
            self.skipTest("python3-cryptography not installed")
        raw = pt.policy_text().encode()
        files = {"https://p.example/policy.toml": raw,
                 "https://p.example/policy.toml.minisig": pt.sign(sk, kid, raw).encode()}
        pr = fake_probes()
        pr.fetch = lambda url, limit=0: files[url]
        p = oe.validate_params("policy", {"org": "Example Ltd", "code": pub.splitlines()[1],
                                          "url": "https://p.example/policy.toml"})
        checks = {c["id"]: c for c in oe.preflight(p, self.r, pr)}
        self.assertEqual(checks["bundle"]["status"], "ok", checks)
        self.assertNotIn("org", checks)
        p2 = dict(p, org="Someone Else")
        checks = {c["id"]: c for c in oe.preflight(p2, self.r, pr)}
        self.assertEqual(checks["org"]["status"], "fail")
        files["https://p.example/policy.toml"] = raw + b"# tampered"
        checks = {c["id"]: c for c in oe.preflight(p, self.r, pr)}
        self.assertEqual(checks["bundle"]["status"], "fail")


class PlanTests(Root):
    def test_ad_steps(self):
        steps = oe.build_steps(oe.validate_params("ad", AD), self.r)
        ids = [s.id for s in steps]
        self.assertEqual(ids[0], "packages")
        join = next(s for s in steps if s.id == "join")
        self.assertTrue(join.secret)
        self.assertIn("--membership-software=samba", join.argv)
        self.assertIn("--computer-name=OBU-PC1", join.argv)
        self.assertNotIn("Administrator\n", " ".join(join.argv))
        permit = next(s for s in steps if s.id == "permit")
        self.assertEqual(permit.argv, ["realm", "permit", "-g", "Obuntu Users", "Staff"])
        self.assertLess(ids.index("join"), ids.index("pam"))
        self.assertEqual(ids[-1], "state")

    def test_pam_krb5_is_taken_out_so_sssd_sees_the_password_and_can_cache_it(self):
        """With pam_krb5 ahead of pam_sss, a successful Kerberos login skips SSSD: nothing is cached, no offline sign-in."""
        for kind, extra in (("ad", {"domain": "corp.example", "admin_user": "Administrator"}),
                            ("ipa", {"domain": "ipa.example.com", "principal": "admin"})):
            steps = oe.build_steps(oe.validate_params(kind, extra), self.r)
            ids = [s.id for s in steps]
            pam = next(s for s in steps if s.id == "pam")
            self.assertEqual(pam.argv, ["pam-auth-update", "--disable", "krb5", "--enable", "sss", "mkhomedir"])
            self.assertNotIn("--remove", pam.argv, "--remove only filters one run and the profile comes back")
            self.assertLess(ids.index("join"), ids.index("pam"))

    def test_ipa_password_never_in_argv(self):
        steps = oe.build_steps(oe.validate_params("ipa", {"domain": "ipa.example.com", "principal": "admin"}), self.r)
        join = next(s for s in steps if s.id == "join")
        self.assertTrue(join.secret)
        self.assertFalse(any(a.startswith("--password") for a in join.argv))
        self.assertIn("ipa-client-install", join.describe())

    def test_policy_steps(self):
        from enterprise import policy as op
        import base64
        code = base64.b64encode(b"Ed" + b"\x01" * 8 + b"\x02" * 32).decode()
        p = oe.validate_params("policy", {"org": "Example Ltd", "code": code, "url": "https://p.example/policy.toml"})
        ids = [s.id for s in oe.build_steps(p, self.r)]
        self.assertEqual(ids, ["configure", "sync", "timer", "state"])
        self.assertIn("/", op.key_fingerprint(code))

    def test_plan_text_lists_everything(self):
        p = oe.validate_params("ad", AD)
        text = oe.plan_text(p, oe.preflight(p, self.r, fake_probes()), oe.build_steps(p, self.r))
        self.assertIn("permissive", text)
        self.assertIn("/etc/pam.d/greetd", text)
        self.assertIn("Obuntu Admins", text)


class WriterTests(unittest.TestCase):
    def test_sssd_ad_tune(self):
        conf = ("[sssd]\ndomains = corp.example.com\nservices = nss, pam\n\n[domain/corp.example.com]\n"
                "id_provider = ad\nuse_fully_qualified_names = True\nfallback_homedir = /home/%u@%d\n")
        out = oe.sssd_ad_tune(conf, oe.validate_params("ad", AD))
        self.assertIn("use_fully_qualified_names = False", out)
        self.assertIn("fallback_homedir = /home/%u", out)
        self.assertIn("ad_gpo_access_control = permissive", out)
        self.assertIn("cache_credentials = True", out)
        self.assertIn("id_provider = ad", out)
        out = oe.sssd_ad_tune(conf, oe.validate_params("ad", dict(AD, gpo_enforce=True)))
        self.assertIn("ad_gpo_access_control = enforcing", out)

    def test_sssd_ldap(self):
        p = oe.validate_params("ldap", {"uri": "ldaps://ldap.example.com", "base_dn": "dc=example,dc=com",
                                        "ca_file": "/etc/ca.pem", "login_groups": "staff",
                                        "bind_dn": "uid=r,dc=example,dc=com"})
        out = oe.sssd_ldap_conf(p, "s3cret")
        self.assertIn("ldap_tls_reqcert = demand", out)
        self.assertIn("simple_allow_groups = staff", out)
        self.assertIn("ldap_default_authtok = s3cret", out)

    def test_sudoers_and_polkit(self):
        s = oe.sudoers_text(["Obuntu Admins", "CORP\\it"])
        self.assertIn("%Obuntu\\ Admins ALL=(ALL:ALL) ALL", s)
        self.assertIn("%CORP\\\\it ALL", s)
        self.assertIn('"Obuntu Admins"', oe.polkit_text(["Obuntu Admins"]))


class ApplierTests(Root):
    def runner(self, fail=None):
        calls = []

        def r(argv, stdin=None, env=None, **kw):
            calls.append((list(argv), stdin))
            if fail and fail in argv:
                return 1, "simulated failure with password hunter2"
            if argv[:2] == ["realm", "join"]:          # what realm writes
                self.f("/etc/sssd").mkdir(parents=True, exist_ok=True)
                self.f("/etc/sssd/sssd.conf").write_text("[sssd]\ndomains = corp.example.com\n\n"
                                                         "[domain/corp.example.com]\nid_provider = ad\n")
            return 0, ""
        r.calls = calls
        return r

    def test_dry_run_touches_nothing(self):
        before = sorted(str(p) for p in pathlib.Path(self.tmp.name).rglob("*"))
        logs = []
        ok = oe.Applier(oe.validate_params("ad", AD), "pw", self.r, dry_run=True, runner=self.runner(),
                        log=logs.append).apply()
        self.assertTrue(ok)
        self.assertEqual(before, sorted(str(p) for p in pathlib.Path(self.tmp.name).rglob("*")))
        self.assertTrue(any("would:" in ln for ln in logs))

    def test_join_success_writes_files(self):
        r = self.runner()
        a = oe.Applier(oe.validate_params("ad", AD), "hunter2", self.r, dry_run=False, runner=r, log=lambda m: None)
        self.assertTrue(a.apply())
        join = next(c for c in r.calls if c[0][:2] == ["realm", "join"])
        self.assertEqual(join[1], "hunter2\n")                       # password on stdin only
        self.assertIn("ad_gpo_access_control = permissive", self.f("/etc/sssd/sssd.conf").read_text())
        self.assertIn("%Obuntu\\ Admins", self.f(oe.SUDOERS).read_text())
        self.assertTrue(self.f(oe.POLKIT).exists())
        st = json.loads(self.f(oe.STATE).read_text())
        self.assertEqual(st["domain"], "corp.example.com")
        rec = (self.r.receipts / a.receipt["id"] / "receipt.json").read_text()
        self.assertNotIn("hunter2", rec)

    def test_failure_rolls_back(self):
        r = self.runner(fail="permit")
        logs = []
        a = oe.Applier(oe.validate_params("ad", AD), "hunter2", self.r, dry_run=False, runner=r, log=logs.append)
        self.assertFalse(a.apply())
        self.assertIn((["realm", "leave"], None), r.calls)
        self.assertFalse(self.f("/etc/sssd/sssd.conf").exists())     # did not exist before -> removed
        self.assertFalse(self.f(oe.STATE).exists())
        self.assertTrue(self.f("/etc/pam.d/greetd").exists())         # existed -> restored
        self.assertFalse(any("hunter2" in ln for ln in logs))
        rec = json.loads((self.r.receipts / a.receipt["id"] / "receipt.json").read_text())
        self.assertFalse(rec["ok"])
        self.assertTrue(rec["rolled_back"])
        self.assertNotIn("hunter2", json.dumps(rec))

    def test_leave(self):
        a = oe.Applier(oe.validate_params("ad", AD), "pw", self.r, dry_run=False, runner=self.runner(), log=lambda m: None)
        a.apply()
        calls = []
        oe.leave(self.r, dry_run=False, runner=lambda argv, **kw: (calls.append(argv), (0, ""))[1], log=lambda m: None)
        self.assertEqual(calls, [["realm", "leave"]])
        self.assertFalse(self.f(oe.SUDOERS).exists())
        self.assertFalse(self.f(oe.STATE).exists())
        self.assertTrue(self.f("/etc/passwd").exists())

    def test_status_and_compliance(self):
        s = oe.status(self.r)
        self.assertFalse(s["enrolled"])
        rep = oe.compliance(self.r, diag={"ce_status": "WARN", "checks": [
            {"id": "CE-04", "name": "UFW", "pass": True, "detail": "Enabled"}]})
        self.assertEqual(rep["passed"], 1)
        self.assertIn("Intune", rep["note"])


class GreeterLastUserTests(unittest.TestCase):
    """Greeter last-user memory for local and directory (SSSD/NSS) users."""

    @classmethod
    def setUpClass(cls):
        overlay_root = pathlib.Path(__file__).resolve().parents[5]
        cls.greeter_bin = overlay_root / "usr/local/bin/obuntu-greeter"
        if not cls.greeter_bin.is_file():
            cls.greeter_bin = pathlib.Path("/usr/local/bin/obuntu-greeter")
        cls.greeter_qml = overlay_root / "usr/share/obuntu/greeter/greeter.qml"
        if not cls.greeter_qml.is_file():
            cls.greeter_qml = pathlib.Path("/usr/share/obuntu/greeter/greeter.qml")
        lines = cls.greeter_bin.read_text().splitlines()
        body = []
        inside = False
        for ln in lines:
            if not inside and "<<'PY'" in ln and "cannot build greeter data" in ln:
                inside = True
                continue
            if inside and ln == "PY":
                break
            if inside:
                body.append(ln)
        assert body, "could not extract greeter data builder from obuntu-greeter"
        cls.builder_src = "\n".join(body) + "\n"

    def _run_builder(self, state_raw: str | None, *, local=None, directory=None, published_setup=None) -> dict:
        import collections
        import pwd
        from unittest import mock

        P = collections.namedtuple("P", "pw_name pw_passwd pw_uid pw_gid pw_gecos pw_dir pw_shell")
        local_entries = local if local is not None else [
            P("alice", "x", 1000, 1000, "Alice Local,,,", "/home/alice", "/bin/bash"),
            P("svc", "x", 998, 998, "", "/", "/usr/sbin/nologin"),
        ]
        dir_entries = directory if directory is not None else {
            "jdoe@corp.example": P("jdoe@corp.example", "*", 1515600001, 1515600001, "Jane Doe", "/home/jdoe", "/bin/bash"),
            "JDOE@CORP.EXAMPLE": P("jdoe@corp.example", "*", 1515600001, 1515600001, "Jane Doe", "/home/jdoe", "/bin/bash"),
            "jdoe": P("jdoe@corp.example", "*", 1515600001, 1515600001, "Jane Doe", "/home/jdoe", "/bin/bash"),
            "CORP\\jdoe": P("CORP\\jdoe", "*", 1515600003, 1515600003, "Jane NetBIOS", "/home/jdoe", "/bin/bash"),
            "ALICE": P("alice", "x", 1000, 1000, "Alice Local,,,", "/home/alice", "/bin/bash"),
            "locked@corp.example": P("locked@corp.example", "*", 1515600002, 1515600002, "Locked", "/", "/usr/sbin/nologin"),
            "root-alias": P("root", "x", 0, 0, "root", "/root", "/bin/bash"),
            "nobody-alias": P("nobody", "x", 65534, 65534, "nobody", "/", "/bin/bash"),
        }

        def fake_getpwnam(name):
            for p in local_entries:
                if p.pw_name == name:
                    return p
            if name in dir_entries:
                return dir_entries[name]
            raise KeyError(name)

        with tempfile.TemporaryDirectory() as td:
            t = pathlib.Path(td)
            out = t / "greeter.json"
            pub = t / "pub"
            pub.mkdir()
            state = t / "state.json"
            if state_raw is not None:
                state.write_text(state_raw)
            if published_setup:
                published_setup(pub)
            argv = ["build.py", str(out), str(pub), str(state), "Obuntu"]
            with mock.patch.object(pwd, "getpwall", return_value=local_entries), \
                    mock.patch.object(pwd, "getpwnam", side_effect=fake_getpwnam), \
                    mock.patch.object(sys, "argv", argv):
                exec(compile(self.builder_src, "obuntu-greeter-builder", "exec"), {"__name__": "__main__"})
            return json.loads(out.read_text())

    def test_remembers_local_and_directory_users(self):
        d = self._run_builder(json.dumps({"user": "alice", "session": "obuntu"}))
        self.assertEqual(d["lastUser"], "alice")
        self.assertEqual([u["name"] for u in d["users"]], ["alice"])

        d2 = self._run_builder(json.dumps({"user": "jdoe@corp.example", "session": "obuntu"}))
        self.assertEqual(d2["lastUser"], "jdoe@corp.example")
        self.assertEqual([u["name"] for u in d2["users"]], ["alice", "jdoe@corp.example"])
        du = next(u for u in d2["users"] if u["name"] == "jdoe@corp.example")
        self.assertTrue(du["directory"])
        self.assertEqual(du["realName"], "Jane Doe")
        self.assertEqual(du["uid"], 1515600001)
        self.assertNotIn("password", json.dumps(d2).lower())

    def test_canonicalizes_short_and_case_differing_directory_names(self):
        for typed in ("jdoe", "JDOE@CORP.EXAMPLE", "  jdoe@corp.example  "):
            d = self._run_builder(json.dumps({"user": typed, "session": "obuntu"}))
            self.assertEqual(d["lastUser"], "jdoe@corp.example", typed)
            self.assertEqual([u["name"] for u in d["users"]], ["alice", "jdoe@corp.example"], typed)
        # Case-differing alias of an existing local user must not duplicate the entry
        d_local = self._run_builder(json.dumps({"user": "ALICE", "session": "obuntu"}))
        self.assertEqual(d_local["lastUser"], "alice")
        self.assertEqual([u["name"] for u in d_local["users"]], ["alice"])
        # NetBIOS DOMAIN\user form works too
        d_nb = self._run_builder(json.dumps({"user": "CORP\\jdoe", "session": "obuntu"}))
        self.assertEqual(d_nb["lastUser"], "CORP\\jdoe")
        self.assertEqual([u["name"] for u in d_nb["users"]], ["alice", "CORP\\jdoe"])

    def test_drops_nologin_system_nobody_and_invalid_names(self):
        for bad in ("locked@corp.example", "root-alias", "nobody-alias", "ghost@corp.example",
                    "../etc/passwd", "-rf", "alice bob", "alice;id", "a\nb", "..", "a" * 257, "CORP\\"):
            d = self._run_builder(json.dumps({"user": bad, "session": "obuntu"}))
            self.assertEqual(d["lastUser"], "alice", bad)
            self.assertEqual([u["name"] for u in d["users"]], ["alice"], bad)

    def test_malformed_state_file_is_ignored_cleanly(self):
        for raw in ("not-json", "null", "[]", '{"user": 123, "session": ["x"]}'):
            d = self._run_builder(raw)
            self.assertEqual(d["lastUser"], "alice", raw)
            self.assertEqual(d["lastSession"], "obuntu", raw)

    def test_qml_flushes_state_synchronously_without_secrets(self):
        qml = self.greeter_qml.read_text()
        self.assertRegex(qml, r"FileView\s*\{\s*id:\s*stateFile;[^\n]*blockWrites:\s*true")
        self.assertIn("stateFile.setText(JSON.stringify({ user: name, session:", qml)


if __name__ == "__main__":
    unittest.main()
