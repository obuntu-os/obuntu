"""Offline tests for obuntu-laps (`python3 -m unittest enterprise.laps_tests` from lib/obuntu).

Everything runs in a temporary root with fake backends, a fake chpasswd and fake ldap tools:
no network, no root, no real password is ever changed.
"""
from __future__ import annotations

import base64
import contextlib
import datetime as dt
import importlib.machinery
import importlib.util
import io
import json
import os
import pathlib
import stat
import string
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from enterprise import enforcers as pe        # noqa: E402
from enterprise import laps                    # noqa: E402
from enterprise import policy as op            # noqa: E402

BIN = pathlib.Path(__file__).resolve().parents[3] / "bin" / "obuntu-laps"
NOW = dt.datetime(2026, 12, 17, 12, 0, tzinfo=dt.timezone.utc)


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = pathlib.Path(self.tmp.name)
        self.paths = laps.Paths(self.root)

    def configure(self, **kw):
        cfg = {**laps.DEFAULTS, "enabled": True, "account": "obuadmin", "backend": "vault", **kw}
        laps.save_config(self.paths, cfg)
        return cfg

    def rotate(self, **kw):
        self.calls = []
        kw.setdefault("chpasswd_fn", lambda a, p: self.calls.append((a, p)))
        kw.setdefault("user_exists_fn", lambda a: True)
        kw.setdefault("now", NOW)
        kw.setdefault("host", "pc1")
        return laps.rotate(self.paths, **kw)


class PasswordAndTime(unittest.TestCase):
    def test_complexity_and_clamping(self):
        for n in (1, 16, 20, 40, 64, 500, "x", None):
            pw = laps.generate_password(n)
            self.assertTrue(16 <= len(pw) <= 64)
            self.assertTrue(set(pw) & set(string.ascii_uppercase))
            self.assertTrue(set(pw) & set(string.ascii_lowercase))
            self.assertTrue(set(pw) & set(string.digits))
            self.assertTrue(set(pw) & set(laps.SYMBOLS))
            self.assertNotIn(":", pw)
            self.assertNotIn("\n", pw)
        self.assertEqual(len(laps.generate_password(500)), 64)
        self.assertEqual(len(laps.generate_password(3)), 16)
        self.assertEqual(len({laps.generate_password() for _ in range(50)}), 50)

    def test_filetime(self):
        self.assertEqual(laps.to_windows_filetime(dt.datetime(1970, 1, 1, tzinfo=dt.timezone.utc)), 116444736000000000)
        self.assertEqual(laps.to_windows_filetime(laps.FILETIME_EPOCH), 0)
        ft = laps.to_windows_filetime(NOW)
        self.assertEqual(laps.from_windows_filetime(ft), NOW)
        self.assertEqual(laps.from_windows_filetime(str(ft)), NOW)
        with self.assertRaises(laps.LapsError):
            laps.to_windows_filetime(dt.datetime(2026, 1, 1))
        with self.assertRaises(laps.LapsError):
            laps.from_windows_filetime("nope")

    def test_windows_laps_payload(self):
        j = json.loads(laps.windows_laps_payload("obuadmin", "Pw1!", NOW))
        self.assertEqual(set(j), {"n", "t", "p"})
        self.assertEqual((j["n"], j["p"]), ("obuadmin", "Pw1!"))
        self.assertEqual(int(j["t"], 16), laps.to_windows_filetime(NOW))


class Rotation(Base):
    def test_vault_round_trip_and_state_has_no_plaintext(self):
        self.configure()
        res = self.rotate()
        self.assertTrue(res["rotated"])
        self.assertNotIn("password", res)
        (acct, pw), = self.calls
        self.assertEqual(acct, "obuadmin")
        got = laps.read_password(self.paths, "pc1")
        self.assertEqual(got["password"], pw)
        self.assertEqual(got["account"], "obuadmin")
        self.assertEqual(got["expires_at"], "2027-01-16T12:00:00+00:00")
        state_text = self.paths.state.read_text()
        self.assertNotIn(pw, state_text)
        self.assertEqual(set(json.loads(state_text)), set(laps.STATE_KEYS))
        for p in (self.paths.state, self.paths.vault_default, self.paths.config):
            self.assertEqual(stat.S_IMODE(p.stat().st_mode), 0o600, p)
        self.assertNotIn(pw, self.paths.config.read_text())
        # nothing under the root holds the password except the vault
        for f in self.root.rglob("*"):
            if f.is_file() and f != self.paths.vault_default:
                self.assertNotIn(pw, f.read_text(), f)

    def test_state_drops_unknown_keys(self):
        laps.save_state(self.paths, {"account": "a", "password": "secret", "last_status": "ok"})
        self.assertNotIn("secret", self.paths.state.read_text())

    def test_due_logic(self):
        self.configure()
        self.assertTrue(self.rotate()["rotated"])
        res = self.rotate(now=NOW + dt.timedelta(days=29))
        self.assertEqual((res["rotated"], res["reason"]), (False, "not due"))
        self.assertEqual(self.calls, [])
        self.assertTrue(self.rotate(now=NOW + dt.timedelta(days=30))["rotated"])
        self.assertTrue(self.rotate(now=NOW + dt.timedelta(days=1), force=True)["rotated"])
        self.assertEqual(len(self.calls), 1)

    def test_account_change_forces_rotation(self):
        self.configure()
        self.rotate()
        self.configure(account="other")
        self.assertTrue(self.rotate(now=NOW + dt.timedelta(days=1))["rotated"])

    def test_dry_run_changes_nothing(self):
        self.configure()
        res = self.rotate(dry_run=True)
        self.assertTrue(res["rotated"] and res["dry_run"])
        self.assertEqual(self.calls, [])
        self.assertFalse(self.paths.state.exists())
        self.assertFalse(self.paths.vault_default.exists())

    def test_not_enabled(self):
        self.configure(enabled=False)
        self.assertFalse(self.rotate()["rotated"])
        self.assertEqual(self.calls, [])

    def test_backend_failure_never_calls_chpasswd(self):
        self.configure()

        class Down:
            name = "down"
            def fetch(self, host): return None
            def store(self, host, rec): raise laps.LapsError("directory unreachable")

        with self.assertRaises(laps.LapsError) as cm:
            self.rotate(backend=Down())
        self.assertIn("local password NOT changed", str(cm.exception))
        self.assertEqual(self.calls, [])
        st = json.loads(self.paths.state.read_text())
        self.assertIn("escrow failed", st["last_status"])
        self.assertNotIn("expires_at", st)                       # still due: it will retry

    def test_chpasswd_failure_restores_previous_escrow(self):
        self.configure()
        self.rotate()
        old = laps.read_password(self.paths, "pc1")["password"]

        def boom(a, p): raise RuntimeError(f"pam says no for {p}")

        with self.assertRaises(laps.LapsError) as cm:
            self.rotate(chpasswd_fn=boom, force=True)
        self.assertIn("previous escrow restored", str(cm.exception))
        self.assertEqual(laps.read_password(self.paths, "pc1")["password"], old)
        self.assertNotIn(old, str(cm.exception))
        st = json.loads(self.paths.state.read_text())
        self.assertIn("chpasswd failed", st["last_status"])
        self.assertTrue(st["expires_at"])                          # metadata of the last good rotation kept

    def test_error_text_never_contains_new_password(self):
        self.configure()
        seen = {}

        def boom(a, p):
            seen["p"] = p
            raise RuntimeError(f"bad {p}")

        with self.assertRaises(laps.LapsError) as cm:
            self.rotate(chpasswd_fn=boom)
        self.assertNotIn(seen["p"], str(cm.exception))
        self.assertNotIn(seen["p"], self.paths.state.read_text())

    def test_root_and_bad_names_refused(self):
        with self.assertRaises(laps.LapsError):                  # refused when saving...
            self.configure(account="root")
        self.paths.config.parent.mkdir(parents=True)             # ...and again when rotating a hand-edited file
        self.paths.config.write_text(json.dumps({**laps.DEFAULTS, "enabled": True, "account": "root"}))
        with self.assertRaises(laps.LapsError):
            self.rotate()
        self.assertEqual(self.calls, [])
        self.configure(account="root", allow_root=True)
        self.assertTrue(self.rotate()["rotated"])
        for bad in ("Admin", "1abc", "a b", "a;b", "x" * 33, "a:b", "-a"):
            with self.assertRaises(laps.LapsError, msg=bad):
                laps.save_config(self.paths, {**laps.DEFAULTS, "enabled": True, "account": bad, "backend": "vault"})

    def test_missing_account_refused_before_anything(self):
        self.configure()
        with self.assertRaises(laps.LapsError):
            self.rotate(user_exists_fn=lambda a: False)
        self.assertFalse(self.paths.vault_default.exists())

    def test_real_chpasswd_refused_from_test_root(self):
        self.configure()
        with self.assertRaises(laps.LapsError):
            laps.rotate(self.paths, now=NOW, host="pc1", user_exists_fn=lambda a: True)

    def test_chpasswd_input_goes_on_stdin_only(self):
        calls = []
        orig = laps._default_run
        laps._default_run = lambda argv, stdin=None: (calls.append((argv, stdin)) or (0, ""))
        try:
            laps._chpasswd(laps.Paths("/"))("obuadmin", "Pw-1")
        finally:
            laps._default_run = orig
        self.assertEqual(calls, [(["chpasswd"], "obuadmin:Pw-1\n")])

    def test_vault_refuses_loose_permissions(self):
        self.configure()
        self.rotate()
        os.chmod(self.paths.vault_default, 0o644)
        with self.assertRaises(laps.LapsError):
            laps.read_password(self.paths, "pc1")

    def test_read_unknown_host(self):
        self.configure()
        with self.assertRaises(laps.LapsError):
            laps.read_password(self.paths, "ghost")


class Backends(Base):
    def record(self):
        return {"account": "obuadmin", "password": "Secr3t!pw-ABCDEFGH", "rotated_at": laps.iso(NOW),
                "expires_at": laps.iso(NOW + dt.timedelta(days=30)), "rotation_id": "r1"}

    def test_ldap_ldif_on_stdin_only(self):
        seen = []
        be = laps.LdapBackend("ldaps://dc1.example.com", "CN=PC1,OU=PCs,DC=example,DC=com", run=lambda a, i=None: (seen.append((a, i)) or (0, "")))
        rec = self.record()
        be.store("pc1", rec)
        (argv, stdin), = seen
        self.assertEqual(argv[0], "ldapmodify")
        self.assertNotIn("-ZZ", argv)                              # ldaps:// needs no StartTLS
        self.assertFalse(any(rec["password"] in a for a in argv))
        self.assertFalse(any("PC1" in a for a in argv))
        lines = stdin.splitlines()
        self.assertEqual(lines[0], "dn:: " + base64.b64encode(b"CN=PC1,OU=PCs,DC=example,DC=com").decode())
        self.assertIn("changetype: modify", lines)
        self.assertEqual(lines.count("-"), 2)
        self.assertNotIn(rec["password"], stdin)                   # always base64, never raw
        attrs = laps.parse_ldif(stdin)
        j = json.loads(attrs["msLAPS-Password"])
        self.assertEqual((j["n"], j["p"]), ("obuadmin", rec["password"]))
        self.assertEqual(int(j["t"], 16), laps.to_windows_filetime(NOW))
        self.assertEqual(int(attrs["msLAPS-PasswordExpirationTime"]), laps.to_windows_filetime(NOW + dt.timedelta(days=30)))
        self.assertNotIn("ms-Mcs-AdmPwd", attrs)

    def test_ldap_legacy_attributes(self):
        seen = []
        be = laps.LdapBackend("ldaps://dc1", "CN=PC1,DC=x", legacy=True, run=lambda a, i=None: (seen.append(i) or (0, "")))
        be.store("pc1", self.record())
        attrs = laps.parse_ldif(seen[0])
        self.assertEqual(attrs["ms-Mcs-AdmPwd"], self.record()["password"])
        self.assertEqual(int(attrs["ms-Mcs-AdmPwdExpirationTime"]), laps.to_windows_filetime(NOW + dt.timedelta(days=30)))

    def test_ldif_cannot_be_injected(self):
        rec = {**self.record(), "password": "x\nchangetype: delete"}
        ldif = laps.build_ldif("CN=a\nreplace: member", rec)
        self.assertNotIn("\nchangetype: delete", ldif)
        self.assertEqual(ldif.count("changetype:"), 1)

    def test_ldap_refuses_cleartext(self):
        with self.assertRaises(laps.LapsError):
            laps.LdapBackend("ldap://dc1", "CN=PC1")
        be = laps.LdapBackend("ldap://dc1", "CN=PC1", starttls=True, run=lambda a, i=None: (0, ""))
        self.assertIn("-ZZ", be._argv("ldapmodify"))
        laps.LdapBackend("ldap://dc1", "CN=PC1", allow_insecure_test=True)       # test escape hatch only
        self.assertTrue(laps.validate_config({"enabled": True, "account": "a", "backend": "ldap",
                                              "ldap_uri": "ldap://dc1", "computer_dn": "CN=x"}))

    def test_ldap_failure_is_scrubbed(self):
        rec = self.record()
        be = laps.LdapBackend("ldaps://dc1", "CN=PC1", run=lambda a, i=None: (49, f"bad {rec['password']}"))
        with self.assertRaises(laps.LapsError) as cm:
            be.store("pc1", rec)
        self.assertNotIn(rec["password"], str(cm.exception))

    def test_ldap_read_back(self):
        rec = self.record()
        out = (f"dn: CN=PC1\nmsLAPS-Password:: {base64.b64encode(laps.windows_laps_payload('obuadmin', rec['password'], NOW).encode()).decode()}\n"
               f"msLAPS-PasswordExpirationTime: {laps.to_windows_filetime(NOW + dt.timedelta(days=30))}\n")
        argvs = []
        be = laps.LdapBackend("ldaps://dc1", "CN=PC1", run=lambda a, i=None: (argvs.append(a) or (0, out)))
        got = be.fetch("pc1")
        self.assertEqual(argvs[0][0], "ldapsearch")
        self.assertEqual((got["account"], got["password"]), ("obuadmin", rec["password"]))
        self.assertEqual(got["expires_at"], rec["expires_at"])
        self.assertEqual(got["rotated_at"], rec["rotated_at"])

    def test_directory_backend_https_and_token(self):
        calls = []

        def http(method, url, headers, body):
            calls.append((method, url, headers, body))
            return (200, json.dumps(self.record()).encode()) if method == "GET" else (204, b"")

        self.paths.token.parent.mkdir(parents=True)
        self.paths.token.write_text("tok123\n")
        os.chmod(self.paths.token, 0o600)
        be = laps.DirectoryBackend("https://dir.example.com/", self.paths.token, http)
        be.store("pc 1", self.record())
        m, url, h, body = calls[0]
        self.assertEqual((m, url), ("PUT", "https://dir.example.com/api/v1/laps/pc%201"))
        self.assertEqual(h["Authorization"], "Bearer tok123")
        self.assertEqual(json.loads(body)["password"], self.record()["password"])
        self.assertEqual(be.fetch("pc 1")["password"], self.record()["password"])
        with self.assertRaises(laps.LapsError):
            laps.DirectoryBackend("http://dir.example.com", self.paths.token, http)
        os.chmod(self.paths.token, 0o644)
        with self.assertRaises(laps.LapsError):
            be.fetch("pc1")

    def test_directory_errors(self):
        self.paths.token.parent.mkdir(parents=True)
        self.paths.token.write_text("t")
        os.chmod(self.paths.token, 0o600)
        be = laps.DirectoryBackend("https://d", self.paths.token, lambda *a: (403, b""))
        with self.assertRaises(laps.LapsError):
            be.store("pc1", self.record())
        self.assertIsNone(laps.DirectoryBackend("https://d", self.paths.token, lambda *a: (404, b"")).fetch("pc1"))

    def test_make_backend(self):
        self.assertIsInstance(laps.make_backend(self.paths, {"backend": "vault"}), laps.VaultBackend)
        self.assertIsInstance(laps.make_backend(self.paths, {"backend": "directory", "directory_url": "https://d"}), laps.DirectoryBackend)
        self.assertIsInstance(laps.make_backend(self.paths, {"backend": "ldap", "ldap_uri": "ldaps://d", "computer_dn": "CN=x"}), laps.LdapBackend)
        with self.assertRaises(laps.LapsError):
            laps.make_backend(self.paths, {"backend": "ldap", "ldap_uri": "ldap://d", "computer_dn": "CN=x"})

    def test_rotate_through_ldap_backend(self):
        self.configure(backend="ldap", ldap_uri="ldaps://dc1", computer_dn="CN=PC1,DC=x")
        seen = []
        be = laps.LdapBackend("ldaps://dc1", "CN=PC1,DC=x", run=lambda a, i=None: (seen.append(a[0]) or (0, "")))
        self.assertTrue(self.rotate(backend=be)["rotated"])
        self.assertEqual(seen[-1], "ldapmodify")
        self.assertEqual(len(self.calls), 1)


class PolicyIntegration(Base):
    def bundle(self, **laps_cfg):
        return {"schema": 1, "org": "Example Ltd", "serial": 3, "issued": "2026-12-15T10:00:00Z",
                "expires": "2036-01-15T00:00:00Z", "laps": laps_cfg}

    def ctx(self):
        return pe.Context(paths=op.Paths(self.root), org="Example Ltd", serial=3, which=lambda n: None)

    GOOD = dict(enabled=True, account="obuadmin", rotate_days=14, password_length=24, backend="ldap",
                ldap_uri="ldaps://dc1.example.com", computer_dn="CN=PC1,DC=example,DC=com")

    def test_validation(self):
        pol, _ = op.validate(self.bundle(**self.GOOD))
        self.assertEqual(pol["laps"]["rotate_days"], 14)
        for bad in (dict(self.GOOD, rotate_days=0), dict(self.GOOD, rotate_days=366), dict(self.GOOD, password_length=15),
                    dict(self.GOOD, password_length=65), dict(self.GOOD, backend="ftp"), dict(self.GOOD, account="Root Me"),
                    dict(self.GOOD, account="root"), dict(self.GOOD, directory_url="http://x"), dict(self.GOOD, enabled="yes"),
                    dict(self.GOOD, ldap_uri="ldap://dc1"), dict(enabled=True, backend="vault"),
                    dict(enabled=True, account="a", backend="directory"), dict(self.GOOD, rotate_days=True)):
            with self.assertRaises(op.PolicyError, msg=bad):
                op.validate(self.bundle(**bad))
        pol, w = op.validate(self.bundle(enabled=False))
        self.assertFalse(w)

    def test_policy_cannot_enable_root(self):
        with self.assertRaises(op.PolicyError):
            op.validate({**self.bundle(**self.GOOD), "laps": {**self.GOOD, "account": "root", "allow_root": True}})

    def test_enforcer_dry_run_and_apply(self):
        pol, _ = op.validate(self.bundle(**self.GOOD))
        acts, notes = pe.ENFORCERS["laps"](pol, self.ctx())
        self.assertIs(pe.enforce_laps, pe.plan_laps)
        eng = pe.Engine(op.Paths(self.root), dry_run=True)
        eng.begin("apply")
        lines = eng.run(acts)
        self.assertTrue(any("laps.json" in ln for ln in lines))
        self.assertTrue(any("enable --now obuntu-laps.timer" in ln for ln in lines))
        self.assertFalse(self.paths.config.exists())
        eng = pe.Engine(op.Paths(self.root), dry_run=False)
        eng.begin("apply")
        eng.run(acts)
        eng.finish(True)
        self.assertEqual(stat.S_IMODE(self.paths.config.stat().st_mode), 0o600)
        cfg = json.loads(self.paths.config.read_text())
        self.assertTrue(cfg["managed"] and cfg["enabled"] and not cfg["allow_root"])
        self.assertEqual((cfg["account"], cfg["backend"], cfg["rotate_days"]), ("obuadmin", "ldap", 14))
        self.assertEqual(laps.status(self.paths)["managed"], True)
        eng2 = pe.Engine(op.Paths(self.root), dry_run=False)
        eng2.begin("again")
        self.assertEqual([ln for ln in eng2.run(acts) if "write" in ln], [])           # idempotent

    def test_enforcer_disable_and_unmanage(self):
        pol, _ = op.validate(self.bundle(enabled=False))
        acts, _ = pe.plan_laps(pol, self.ctx())
        self.assertIn(["systemctl", "disable", "--now", "obuntu-laps.timer"], [a.argv for a in acts])
        # removal only touches a managed config; an admin's local one stays
        self.configure()
        self.assertEqual(pe.plan_laps({}, self.ctx()), ([], []))
        laps.save_config(self.paths, {**laps.load_config(self.paths), "managed": True})
        acts, _ = pe.plan_laps({}, self.ctx())
        self.assertEqual([a.kind for a in acts], ["remove", "run"])

    def test_vault_backend_note(self):
        pol, _ = op.validate(self.bundle(enabled=True, account="obuadmin", backend="vault"))
        self.assertTrue(pe.plan_laps(pol, self.ctx())[1])


class Cli(Base):
    def setUp(self):
        super().setUp()
        loader = importlib.machinery.SourceFileLoader("obuntu_laps_cli", str(BIN))
        spec = importlib.util.spec_from_loader("obuntu_laps_cli", loader)
        self.cli = importlib.util.module_from_spec(spec)
        loader.exec_module(self.cli)
        os.environ["OBUNTU_LAPS_ROOT"] = str(self.root)
        self.addCleanup(os.environ.pop, "OBUNTU_LAPS_ROOT", None)
        orig = laps._user_exists
        laps._user_exists = lambda a: True                       # the test account does not exist on this machine
        self.addCleanup(setattr, laps, "_user_exists", orig)

    def call(self, *argv):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            rc = self.cli.main(list(argv))
        return rc, out.getvalue(), err.getvalue()

    def test_is_executable(self):
        self.assertTrue(os.access(BIN, os.X_OK))

    def test_configure_status_read_flow(self):
        rc, out, _ = self.call("status", "--json")
        self.assertEqual((rc, json.loads(out)["enabled"], json.loads(out)["due"]), (0, False, False))
        rc, out, _ = self.call("configure", "--account", "obuadmin", "--backend", "vault", "--rotate-days", "7",
                               "--length", "32", "--enable")
        self.assertEqual(rc, 0, out)
        rc, out, _ = self.call("status", "--json")
        st = json.loads(out)
        self.assertEqual((st["enabled"], st["account"], st["rotate_days"], st["password_length"], st["due"]),
                         (True, "obuadmin", 7, 32, True))
        self.assertEqual(self.call("status")[0], 0)
        rc, out, _ = self.call("rotate", "--dry-run", "--json")
        self.assertEqual((rc, json.loads(out)["dry_run"]), (0, True))
        self.assertFalse(self.paths.vault_default.exists())
        # real rotate in a test root refuses to touch real passwords
        rc, _, err = self.call("rotate", "--force")
        self.assertEqual(rc, 1)
        self.assertIn("not changing real passwords", err)

    def test_rotate_and_read_with_fakes(self):
        self.call("configure", "--account", "obuadmin", "--backend", "vault", "--enable")
        orig_ch = laps._chpasswd
        laps._chpasswd = lambda paths: (lambda a, p: None)
        try:
            rc, out, _ = self.call("rotate", "--json")
        finally:
            laps._chpasswd = orig_ch
        self.assertEqual(rc, 0)
        res = json.loads(out)
        self.assertTrue(res["rotated"])
        host = res["host"]
        rc, out, _ = self.call("read", "--host", host, "--json")
        rec = json.loads(out)
        self.assertEqual((rc, rec["account"]), (0, "obuadmin"))
        self.assertGreaterEqual(len(rec["password"]), 16)
        rc, out, _ = self.call("read", "--host", host)
        self.assertIn(rec["password"], out)
        self.assertNotIn(rec["password"], self.call("status", "--json")[1])
        self.assertEqual(self.call("read", "--host", "ghost")[0], 1)

    def test_configure_validation_and_managed_lock(self):
        rc, _, err = self.call("configure", "--account", "Bad Name", "--backend", "vault")
        self.assertEqual(rc, 1)
        rc, _, err = self.call("configure", "--account", "obuadmin", "--backend", "ldap", "--enable")
        self.assertEqual(rc, 1)
        self.assertIn("ldap_uri", err)
        rc, _, err = self.call("configure", "--account", "a", "--backend", "ldap", "--ldap-uri", "ldap://dc1",
                               "--computer-dn", "CN=x", "--enable")
        self.assertEqual(rc, 1)
        self.assertIn("cleartext", err)
        laps.save_config(self.paths, {**laps.DEFAULTS, "managed": True})
        rc, _, err = self.call("configure", "--account", "a", "--backend", "vault")
        self.assertEqual(rc, 1)
        self.assertIn("managed", err)

    def test_self_test_parser(self):
        self.assertEqual(self.cli.parser().parse_args(["self-test"]).cmd, "self-test")


if __name__ == "__main__":
    unittest.main()
