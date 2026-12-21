"""Offline tests for Obuntu Directory (`python3 -m unittest directory.directory_tests` from lib/obuntu).

A recording runner and a temporary root: no Samba, no network, no root, no changes to the real system.
"""
from __future__ import annotations

import datetime as dt
import ipaddress
import json
import os
import pathlib
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from directory import client, core, server  # noqa: E402
from directory.core import DirectoryError  # noqa: E402
from enterprise import join as oe  # noqa: E402
from enterprise import policy as op  # noqa: E402

SETUP = {"domain": "corp.example", "ip": "10.0.0.5", "lan": "10.0.0.0/24", "org": "Example Ltd",
         "dns_forwarder": "9.9.9.9", "ssh_from": "10.0.0.0/24"}
STRONG = "correct-horse-battery-9"


class Setup(unittest.TestCase):
    def test_server_packages_include_tdb_tools(self):
        # samba-tool domain backup shells out to tdbbackup; packages install with --no-install-recommends
        self.assertIn("tdb-tools", core.SERVER_PACKAGES)

    def test_validation(self):
        p = core.validate_setup(SETUP)
        self.assertEqual((p["realm"], p["netbios"], p["fqdn"], p["base_dn"]),
                         ("CORP.EXAMPLE", "CORP", "dc1.corp.example", "DC=corp,DC=example"))
        bad = [{"domain": "corp"}, {"domain": "corp.local"}, {"domain": "bad domain.example"}, {"ip": "127.0.0.1"},
               {"ip": "10.9.9.9"}, {"lan": "0.0.0.0/0"}, {"dc_name": "CORP"}, {"org": "x\ny"}, {"dns_forwarder": "dns.example"},
               {"ssh_from": "nope"}, {"min_pwd_length": 3}]
        for over in bad:
            with self.assertRaises(DirectoryError, msg=str(over)):
                core.validate_setup({**SETUP, **over})

    def test_provision_has_no_password_and_no_shell(self):
        argv = core.provision_argv(core.validate_setup(SETUP))
        self.assertIsInstance(argv, list)
        self.assertFalse([a for a in argv if "pass" in a.lower()], "the admin password must never be an argument")
        self.assertIn("--dns-backend=SAMBA_INTERNAL", argv)
        self.assertIn("--use-rfc2307", argv)

    def test_smb_conf_is_hardened(self):
        conf = core.smb_conf(core.validate_setup(SETUP))
        for line in ("server min protocol = SMB3", "server signing = mandatory", "client signing = mandatory",
                     "ntlm auth = mschapv2-and-ntlmv2-only", "lanman auth = no", "ldap server require strong auth = yes",
                     "restrict anonymous = 1", "tls enabled = yes", "bind interfaces only = yes", "interfaces = lo 10.0.0.5",
                     "dns forwarder = 9.9.9.9", "server role = active directory domain controller",
                     "rpc server dynamic port range = 49152-49251"):
            self.assertIn(line, conf)
        self.assertNotIn("ntlm auth = yes", conf)
        # `restrict anonymous = 2` breaks `realm join`/`net ads join` (anonymous LSA domain-SID lookup -> INVALID_SID)
        self.assertNotIn("restrict anonymous = 2", conf)
        self.assertNotIn("restrict anonymous = 0", conf)
        self.assertNotIn("guest ok = yes", conf)

    def test_package_installs_wait_for_a_busy_package_manager(self):
        """A freshly booted machine is often running unattended-upgrades, which holds the dpkg lock for minutes."""
        steps = server.setup_steps(core.validate_setup(SETUP), oe.Root(tempfile.mkdtemp()), lambda *a, **k: (1, ""))
        installs = [st for st in steps if st.argv and st.argv[0] == "apt-get"]
        self.assertTrue(installs)
        for st in installs:
            self.assertIn("DPkg::Lock::Timeout=300", st.argv)

    def test_setup_waits_until_the_directory_can_sign_people_in(self):
        """Right after Samba starts every SMB session fails with INVALID_SID; a join in that window fails. Setup waits."""
        calls = []

        def runner(argv, stdin=None, **kw):
            calls.append((list(argv), stdin))
            return (1, "session setup failed: NT_STATUS_INVALID_SID") if len(calls) < 4 else (0, "")
        srv = server.Server(oe.Root(tempfile.mkdtemp()), runner=runner, log=lambda m: None)
        srv.admin_pw = "Admin-pass-for-the-test-1"
        naps = []
        srv.wait_signins(tries=10, pause=2, sleep=naps.append)
        self.assertEqual(len(calls), 4)
        self.assertEqual(naps, [2, 2, 2])
        argv, stdin = calls[0]
        self.assertEqual(argv[:2], ["smbclient", "//127.0.0.1/IPC$"])
        self.assertFalse([a for a in argv if "Admin-pass" in a], "the password must never be an argument")
        self.assertEqual(stdin, "Admin-pass-for-the-test-1\n")

    def test_setup_fails_clearly_if_the_directory_never_signs_anyone_in(self):
        srv = server.Server(oe.Root(tempfile.mkdtemp()), runner=lambda *a, **k: (1, "x\nsession setup failed: NT_STATUS_INVALID_SID"),
                            log=lambda m: None)
        srv.admin_pw = "Admin-pass-for-the-test-1"
        with self.assertRaises(core.DirectoryError) as cm:
            srv.wait_signins(tries=3, pause=0, sleep=lambda s: None)
        self.assertIn("refuses sign-ins", str(cm.exception))
        self.assertIn("INVALID_SID", str(cm.exception))

    def test_firewall_opens_only_the_dc_ports_for_the_lan(self):
        cmds = core.ufw_commands(core.validate_setup(SETUP))
        ports = {(c[c.index("proto") + 1], c[c.index("port") + 1]) for c in cmds if "SSH" not in c[-1]}
        self.assertEqual(ports, {(p, n) for p, n, _ in core.FIREWALL_PORTS})
        for c in cmds:
            self.assertEqual(c[:2], ["ufw", "allow"])
            self.assertIn(c[c.index("from") + 1], ("10.0.0.0/24",))
            self.assertNotIn("any", c[c.index("from") + 1])
        self.assertFalse([c for c in cmds if "SSH" in c[-1]] == [])
        no_ssh = core.ufw_commands(core.validate_setup({**SETUP, "ssh_from": ""}))
        self.assertFalse([c for c in no_ssh if "22" in c])

    def test_chrony_resolved_hosts(self):
        p = core.validate_setup(SETUP)
        self.assertIn("allow 10.0.0.0/24", core.chrony_conf(p))
        self.assertIn("DNS=10.0.0.5", core.resolved_dropin(p))
        hosts = core.hosts_text("127.0.0.1 localhost\n127.0.1.1 dc1\n", p)
        self.assertIn("10.0.0.5 dc1.corp.example dc1", hosts)
        self.assertNotIn("127.0.1.1", hosts)

    def test_ca_and_ldaps_certificate(self):
        from cryptography import x509
        from cryptography.hazmat.primitives.asymmetric import ec
        ca_key, ca_crt = core.make_ca("Example Ltd")
        names, ips = core.tls_names(core.validate_setup(SETUP))
        key, crt = core.make_server_cert(ca_key, ca_crt, names, ips)
        c, ca = x509.load_pem_x509_certificate(crt.encode()), x509.load_pem_x509_certificate(ca_crt.encode())
        ca.public_key().verify(c.signature, c.tbs_certificate_bytes, ec.ECDSA(c.signature_hash_algorithm))
        san = c.extensions.get_extension_for_class(x509.SubjectAlternativeName).value
        self.assertIn("dc1.corp.example", san.get_values_for_type(x509.DNSName))
        self.assertIn(ipaddress.ip_address("10.0.0.5"), san.get_values_for_type(x509.IPAddress))
        self.assertTrue(ca.extensions.get_extension_for_class(x509.BasicConstraints).value.ca)
        self.assertGreater(core.cert_days_left(crt), 800)


class UfwComments(unittest.TestCase):
    def test_comments_are_plain_text_ufw_accepts(self):
        """ufw rejects a comment with a quote character (\"Invalid syntax\"), which stopped a real setup at the RPC range rule."""
        for c in core.ufw_commands(core.validate_setup(SETUP)):
            comment = c[c.index("comment") + 1]
            self.assertRegex(comment, r"^[A-Za-z0-9 :(),./-]+$", comment)


class DcDetection(unittest.TestCase):
    def test_stock_smb_conf_comment_is_not_a_domain_controller(self):
        stock = ('# Most people will want "standalone server" or "member server".\n'
                 '# Running as "active directory domain controller" will require first\n'
                 '# running "samba-tool domain provision" to wipe databases and create a new domain.\n'
                 '   server role = standalone server\n')
        self.assertFalse(server.is_dc_conf(stock))

    def test_a_configured_domain_controller_is_detected(self):
        self.assertTrue(server.is_dc_conf("[global]\n\tserver role = active directory domain controller\n"))
        self.assertFalse(server.is_dc_conf("# server role = active directory domain controller\n"))


class Commands(unittest.TestCase):
    def test_every_command_is_a_list_and_passwords_use_stdin(self):
        cases = {"user_create": {"user": "alice", "given_name": "Alice", "mail": "a@corp.example", "password": STRONG},
                 "user_setpassword": {"user": "alice", "password": STRONG}, "user_enable": {"user": "alice"},
                 "user_disable": {"user": "alice"}, "user_delete": {"user": "alice"}, "group_create": {"group": "Staff Team"},
                 "group_delete": {"group": "Staff Team"}, "group_members": {"group": "Staff Team"},
                 "group_addmembers": {"group": "Staff Team", "members": ["alice", "bob"]},
                 "group_removemembers": {"group": "Staff Team", "members": "alice"},
                 "computer_delete": {"computer": "PC1$"}, "passwordsettings": {"min_length": 14}}
        for op_, args in cases.items():
            cmd = core.build_command(op_, args)
            self.assertIsInstance(cmd.argv, list, op_)
            self.assertEqual(cmd.argv[0], "samba-tool")
            self.assertFalse([a for a in cmd.argv if STRONG in a], f"{op_}: password in argv")
            if "password" in args:
                self.assertEqual(cmd.stdin, f"{STRONG}\n{STRONG}\n")
            for a in cmd.argv[1:]:
                self.assertFalse(a.startswith("-") and not a.startswith("--"), a)
        self.assertEqual(core.build_command("group_create", {"group": "Staff Team"}).argv, ["samba-tool", "group", "add", "Staff Team"])
        self.assertEqual(core.build_command("computer_delete", {"computer": "PC1$"}).argv[-1], "PC1")

    def test_no_injection(self):
        evil = ["alice; rm -rf /", "$(id)", "`id`", "a b", "-h", "--version", "alice\nroot", "a|b", "a&b", "../etc", "al\"ice",
                "x" * 21, "", "bob'", "a,b"]
        for name in evil + ["join-abcd"]:
            for op_ in ("user_enable", "user_delete", "user_disable", "user_create", "user_setpassword"):
                if name == "join-abcd" and op_ in ("user_delete", "user_disable"):
                    continue                                   # an admin may remove a join account; never create/use one
                with self.assertRaises(DirectoryError, msg=f"{op_} {name!r}"):
                    args = {"user": name, "password": STRONG}
                    core.build_command(op_, args)
        for name in ["-x", "a;b", "$(id)", "a\nb", ".. /", "", "x" * 70, "-a"]:
            with self.assertRaises(DirectoryError, msg=repr(name)):
                core.build_command("group_create", {"group": name})
            with self.assertRaises(DirectoryError):
                core.build_command("group_addmembers", {"group": "Staff", "members": [name]})
        for name in ["PC;1", "-pc", "pc 1", "x" * 16]:
            with self.assertRaises(DirectoryError):
                core.build_command("computer_delete", {"computer": name})
        for field in ("given_name", "surname", "description"):
            for evil_text in ("a;b", "$(x)", "a`b", "a\nb", "a|b"):
                with self.assertRaises(DirectoryError):
                    core.build_command("user_create", {"user": "alice", "password": STRONG, field: evil_text})
        with self.assertRaises(DirectoryError):
            core.build_command("user_create", {"user": "alice", "password": STRONG, "mail": "a@b.c;rm"})
        with self.assertRaises(DirectoryError):
            core.build_command("nonsense", {})

    def test_password_rules(self):
        for pw in ("short", "x" * 128, "a\nb" + "x" * 12, None, ""):
            with self.assertRaises(DirectoryError):
                core.build_command("user_create", {"user": "alice", "password": pw})

    def test_secret_never_in_repr(self):
        self.assertNotIn(STRONG, repr(core.build_command("user_create", {"user": "alice", "password": STRONG})))

    def test_ldb_listing(self):
        argv = core.ldbsearch_argv("users", "corp.example")
        self.assertEqual(argv[:6], ["ldbsearch", "-H", core.SAM_LDB, "-b", "DC=corp,DC=example", "-s"])
        ldif = ("# record 1\ndn: CN=Alice A,CN=Users,DC=corp,DC=example\nsAMAccountName: alice\ndisplayName: Alice A\n"
                "userAccountControl: 66050\nmemberOf: CN=Obuntu Users,CN=Users,DC=corp,DC=example\n"
                "memberOf: CN=Domain Users,CN=Users,DC=corp,DC=example\nwhenCreated: 20261216100000.0Z\n\n"
                "dn: CN=join-abcd,CN=Users,DC=corp,DC=example\nsAMAccountName: join-abcd\nuserAccountControl: 512\n\n"
                "dn: CN=Bob,CN=Users,DC=corp,DC=example\nsAMAccountName: bob\ndescription:: Q2Fm4oCZ\nuserAccountControl: 512\n")
        rows = core.summarise("users", core.parse_ldif(ldif))
        self.assertEqual([r["name"] for r in rows], ["alice", "bob"], "join accounts are hidden")
        self.assertFalse(rows[0]["enabled"])
        self.assertEqual(rows[0]["groups"], ["Domain Users", "Obuntu Users"])
        self.assertEqual(rows[1]["description"], "Caf’")


class Codes(unittest.TestCase):
    def test_short_code_round_trip(self):
        s = core.new_join_secret()
        self.assertEqual(core.parse_short_code(s["short"].lower().replace("-", " ")), (s["user"], s["password"]))
        self.assertRegex(s["user"], core.JOINUSER_RE)
        self.assertGreaterEqual(len(s["password"]), 12)
        self.assertEqual(len({core.new_join_secret()["password"] for _ in range(50)}), 50)
        for bad in ("", "ABCD-EFGH", "IIII-OOOO-0000-1111", "ABCD-EFGH-JKLM-NPQR-S"):
            with self.assertRaises(DirectoryError):
                core.parse_short_code(bad)

    def test_long_code(self):
        pub, _ = core.generate_org_key("Example Ltd")
        line = pub.splitlines()[1]
        s = core.new_join_secret()
        code = core.encode_long_code({"domain": "corp.example", "dc": "dc1.corp.example", "ip": "10.0.0.5", "user": s["user"],
                                      "password": s["password"], "pubkey": line, "org": "Example Ltd", "group": "kiosks",
                                      "expires": 2_000_000_000})
        info = core.decode_long_code(code, now=1_900_000_000)
        self.assertEqual((info["domain"], info["dc"], info["ip"], info["user"], info["group"], info["expired"]),
                         ("corp.example", "dc1.corp.example", "10.0.0.5", s["user"], "kiosks", False))
        self.assertTrue(core.decode_long_code(code, now=2_000_000_001)["expired"])
        for bad in ("nope", "obd1.", "obd1.@@@", "obd2." + code[5:]):
            with self.assertRaises(DirectoryError):
                core.decode_long_code(bad)
        # a code that names a real admin account is not a join code
        evil = core.encode_long_code({"domain": "corp.example", "dc": "dc1.corp.example", "user": "Administrator",
                                      "password": "x" * 14, "expires": 2_000_000_000})
        with self.assertRaises(DirectoryError):
            core.decode_long_code(evil, now=1)

    def test_params_from_code(self):
        s = core.new_join_secret()
        got = client.params_from_code(s["short"], "corp.example")
        self.assertEqual(got["password"], s["password"])
        self.assertEqual(got["params"]["dc"], "dc1.corp.example")
        p = oe.validate_params("obuntu", got["params"])
        self.assertNotIn(s["password"], json.dumps(p))
        with self.assertRaises(DirectoryError):
            client.params_from_code(s["short"], "")
        exp = core.encode_long_code({"domain": "corp.example", "dc": "dc1.corp.example", "user": s["user"],
                                     "password": s["password"], "expires": 100})
        with self.assertRaises(DirectoryError):
            client.params_from_code(exp)


class Signing(unittest.TestCase):
    def setUp(self):
        self.pub, self.key = core.generate_org_key("Example Ltd")
        self.text = core.policy_toml("Example Ltd", {"screen": {"lock_after_seconds": 300}, "usb": {"storage": "block"}},
                                     ["screen.*", "usb.*"], serial=3)

    def test_sign_and_verify_with_the_clients_own_verifier(self):
        raw = self.text.encode()
        sig = core.sign_policy(raw, "policy.toml", self.key)
        info = op.verify_signature(raw, sig, [self.pub])
        self.assertTrue(info["prehashed"])
        with self.assertRaises(op.PolicyError):
            op.verify_signature(raw + b"\n# x", sig, [self.pub])
        other_pub, _ = core.generate_org_key("Other")
        with self.assertRaises(op.PolicyError):
            op.verify_signature(raw, sig, [other_pub])

    def test_passphrase_key(self):
        pub, key = core.generate_org_key("Example Ltd", "a long passphrase")
        raw = self.text.encode()
        with self.assertRaises(DirectoryError):
            core.sign_policy(raw, "policy.toml", key)
        with self.assertRaises(DirectoryError):
            core.sign_policy(raw, "policy.toml", key, "wrong")
        op.verify_signature(raw, core.sign_policy(raw, "policy.toml", key, "a long passphrase"), [pub])

    def test_form_builder_refuses_unknown_and_bad_values(self):
        for settings in ({"screen": {"lock_after_seconds": "soon"}}, {"usb": {"storage": "sometimes"}},
                         {"ai": {"mode": "local", "run_script": True}}):
            with self.assertRaises((op.PolicyError, DirectoryError)):
                core.policy_toml("Example Ltd", settings, [])
        self.assertIn("serial = 3", self.text)

    def test_bump(self):
        now = dt.datetime(2026, 12, 20, 9, 0, tzinfo=dt.timezone.utc)
        t = core.bump_policy_text(self.text, 30, now)
        self.assertIn("serial = 4", t)
        self.assertIn("issued = 2026-12-20T09:00:00Z", t)
        self.assertIn("expires = 2027-01-19T09:00:00Z", t)

    def test_scope_paths(self):
        self.assertEqual(core.policy_scope_path("default"), "policy/default.toml")
        self.assertEqual(core.policy_scope_path("group:kiosks"), "policy/groups/kiosks.toml")
        for bad in ("group:../x", "group:", "group:a/b", "user:x", "group:a b", "group:.hidden"):
            with self.assertRaises(DirectoryError):
                core.policy_scope_path(bad)


class PolicyForm(unittest.TestCase):
    def test_form_round_trip_keeps_everything_it_does_not_show(self):
        import tomllib
        from directory import forms
        text = ("schema = 1\norg = \"Example Ltd\"\nserial = 4\nissued = 2026-12-15T10:00:00Z\nexpires = 2027-01-15T00:00:00Z\n"
                "targets = [\"host:obu-*\"]\n[lock]\nkeys = [\"firewall.*\", \"screen.*\"]\n[screen]\nlock_after_seconds = 300\n"
                "[firewall]\nenabled = true\nallow = [{ port = 22, proto = \"tcp\", from = \"10.0.0.0/8\" }]\n"
                "[browser]\nhomepage = \"https://intranet.example.ltd\"\n")
        cur = tomllib.loads(text)
        fields = {f["id"]: f for f in forms.form_fields(cur)}
        self.assertEqual(fields["screen.lock_after_seconds"]["value"], "300")
        self.assertEqual(fields["firewall.enabled"]["value"], "true")
        v = {k: f["value"] for k, f in fields.items()}
        v.update({"usb.storage": "block", "screen.lock_after_seconds": "", "ai.allow_phone_companion": "false", "lock": True})
        settings, locks = forms.apply_form(cur, v)
        self.assertNotIn("screen", settings)
        self.assertEqual(settings["usb"], {"storage": "block"})
        self.assertEqual(settings["ai"], {"allow_phone_companion": False})
        self.assertEqual(settings["firewall"]["allow"], cur["firewall"]["allow"], "rules the form does not show survive")
        self.assertEqual(settings["browser"], cur["browser"])
        self.assertIn("firewall.*", locks)
        new = core.policy_toml("Example Ltd", settings, locks, serial=5, targets=cur["targets"])
        back = tomllib.loads(new)
        self.assertEqual(back["firewall"]["allow"], cur["firewall"]["allow"])
        self.assertEqual(back["targets"], ["host:obu-*"])
        with self.assertRaises(DirectoryError):
            forms.apply_form(cur, {**v, "screen.lock_after_seconds": "soon"})


class ServerOps(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = oe.Root(self.tmp.name)
        self.calls: list = []
        self.script: dict = {}
        self.clock = [1_800_000_000]

        def runner(argv, stdin=None, **kw):
            self.calls.append((list(argv), stdin))
            for key, out in self.script.items():
                if key in " ".join(argv):
                    return 0, out
            return 0, ""
        self.srv = server.Server(self.root, runner=runner, log=lambda m: None, now=lambda: self.clock[0])
        p = core.validate_setup(SETUP)
        self.srv.p_ = p
        self.root.p(core.STATE_DIR).mkdir(parents=True)
        self.srv.f_tls()
        self.srv.write(core.SERVER_JSON, op.dumps({"domain": "corp.example", "org": "Example Ltd", "dc": "dc1.corp.example",
                                                   "ip": "10.0.0.5", "realm": "CORP.EXAMPLE"}))
        self.srv.f_keys()
        self.srv.f_state()

    def tearDown(self):
        self.tmp.cleanup()

    def test_the_stock_file_server_is_stopped_not_only_masked(self):
        """A still-running smbd kept port 445 and its pidfile, so samba-ad-dc could not start (seen in the VM proof)."""
        steps = server.setup_steps(core.validate_setup(SETUP), self.root, self.srv.runner)
        self.assertIn("--now", next(st.argv for st in steps if st.id == "services"))

    def test_setup_plan_has_the_whole_story_and_dry_run_runs_nothing(self):
        steps = server.setup_steps(core.validate_setup(SETUP), self.root, self.srv.runner)
        ids = [s.id for s in steps]
        for must in ("provision", "adminpw", "tls", "harden", "time", "firewall", "start", "groups", "keys", "timers"):
            self.assertIn(must, ids)
        self.assertLess(ids.index("provision"), ids.index("adminpw"))
        self.assertLess(ids.index("firewall"), ids.index("start"))
        fresh = server.Server(oe.Root(tempfile.mkdtemp()), runner=lambda *a, **k: (0, ""), log=lambda m: None)
        before = len(fresh.calls)
        self.assertTrue(fresh.setup(SETUP, STRONG, dry_run=True))
        self.assertEqual(len(fresh.calls), before)
        with self.assertRaises(DirectoryError):
            fresh.setup(SETUP, "short", dry_run=True)

    def test_admin_password_goes_on_stdin_only(self):
        fresh = server.Server(oe.Root(tempfile.mkdtemp()), log=lambda m: None)    # (a real setup is proven in the VM)
        steps = server.setup_steps(core.validate_setup(SETUP), fresh.root, fresh.runner)
        self.assertFalse([s for s in steps if any(STRONG in a for a in s.argv)])
        self.assertTrue([s for s in steps if s.secret and s.id == "adminpw"])

    def test_publish_policy_to_sysvol_and_client_accepts_it(self):
        res = self.srv.publish_policy("default", self.srv.policy_text("default"), bump_days=30)
        self.assertEqual(res["serial"], 2)
        base = self.root.p(f"{core.SYSVOL}/corp.example/obuntu")
        raw = (base / "policy/default.toml").read_bytes()
        sig = (base / "policy/default.toml.minisig").read_text()
        # the client side: trusts only the published public key
        cpaths = op.Paths(tempfile.mkdtemp())
        pub = self.root.p(core.KEY_DIR + "/obuntu-policy.pub").read_text()
        cpaths.source_cfg.parent.mkdir(parents=True)
        cpaths.source_cfg.write_text(json.dumps({"org": "Example Ltd", "pubkeys": [pub.splitlines()[1]]}))
        pol, warnings, _ = op.accept_bundle(raw, sig, "default.toml", "directory", cpaths)
        self.assertEqual(pol["serial"], 2)
        op.store_bundle(raw, sig, "default.toml", "directory", pol, cpaths)
        # rollback: an older serial that is correctly signed is still refused
        old = core.policy_toml("Example Ltd", {}, [], serial=1)
        with self.assertRaises(DirectoryError):
            self.srv.publish_policy("default", old)
        old_sig = core.sign_policy(old.encode(), "policy.toml", self.root.p(core.KEY_DIR + "/obuntu-policy.key").read_text())
        with self.assertRaises(op.PolicyError):
            op.accept_bundle(old.encode(), old_sig, "default.toml", "directory", cpaths)
        # tampering on the share: refused by signature
        with self.assertRaises(op.PolicyError):
            op.accept_bundle(raw.replace(b"serial = 2", b"serial = 9"), sig, "default.toml", "directory", cpaths)
        # a signature by another key is refused
        evil_pub, evil_key = core.generate_org_key("Example Ltd")
        evil = core.policy_toml("Example Ltd", {"usb": {"storage": "allow"}}, [], serial=50)
        with self.assertRaises(op.PolicyError):
            op.accept_bundle(evil.encode(), core.sign_policy(evil.encode(), "policy.toml", evil_key), "default.toml",
                             "directory", cpaths)

    def test_publish_refuses_other_org_and_bad_signature_and_bad_scope(self):
        other = core.policy_toml("Someone Else", {}, [], serial=9)
        with self.assertRaises(DirectoryError):
            self.srv.publish_policy("default", other)
        txt = core.policy_toml("Example Ltd", {}, [], serial=9)
        _, evil_key = core.generate_org_key("Example Ltd")
        with self.assertRaises(DirectoryError):
            self.srv.publish_policy("default", txt, sig=core.sign_policy(txt.encode(), "policy.toml", evil_key))
        with self.assertRaises(DirectoryError):
            self.srv.publish_policy("group:../../etc", txt)
        self.srv.publish_policy("group:kiosks", txt)
        self.assertTrue(self.root.p(f"{core.SYSVOL}/corp.example/obuntu/policy/groups/kiosks.toml.minisig").exists())
        scopes = [r["scope"] for r in self.srv.policy_status()]
        self.assertEqual(scopes, ["default", "group:kiosks"])
        self.srv.policy_remove("group:kiosks")
        with self.assertRaises(DirectoryError):
            self.srv.policy_remove("default")

    def test_policy_renew_only_near_expiry(self):
        self.assertEqual(self.srv.policy_renew(within_days=10), [])
        self.assertEqual(self.srv.policy_renew(within_days=40), ["default"])
        self.assertEqual(self.srv.policy_status()[0]["serial"], 2)

    def test_join_code_lifecycle(self):
        t = self.srv.token_create(30, "kiosks", "front desk")
        create = [c for c in self.calls if c[0][:3] == ["samba-tool", "user", "create"]][-1]
        self.assertFalse([a for a in create[0] if core.parse_short_code(t["short"])[1] in a], "password in argv")
        self.assertTrue(create[1].startswith(core.parse_short_code(t["short"])[1]))
        info = core.decode_long_code(t["long"], now=self.clock[0])
        self.assertEqual((info["group"], info["dc"], info["domain"]), ("kiosks", "dc1.corp.example", "corp.example"))
        self.assertEqual(info["pubkey"], self.root.p(core.KEY_DIR + "/obuntu-policy.pub").read_text().splitlines()[1])
        self.assertEqual(self.srv.token_list()[0]["status"], "active")
        # nothing joined, not expired: nothing happens
        self.assertEqual(self.srv.token_sweep()["changed"], 0)
        # a PC joins: the code is used up and its account removed
        self.script["ldbsearch"] = ("dn: CN=NEWPC,CN=Computers,DC=corp,DC=example\nsAMAccountName: NEWPC$\n"
                                    "userAccountControl: 4096\n")
        self.assertEqual(self.srv.token_sweep()["changed"], 1)
        row = self.srv.token_list()[0]
        self.assertEqual((row["status"], row["computer"]), ("used", "NEWPC"))
        self.assertIn(["samba-tool", "user", "delete", core.new_join_secret()["user"][:5] + info["user"][5:]], [c[0] for c in self.calls])
        # a second sweep does not hand the same computer to another code
        t2 = self.srv.token_create(30)
        self.assertEqual(self.srv.token_sweep()["changed"], 0)
        # expiry
        self.clock[0] += 31 * 60
        self.script.clear()
        self.assertEqual(self.srv.token_sweep()["changed"], 1)
        self.assertEqual({r["id"]: r["status"] for r in self.srv.token_list()}[t2["id"]], "expired")

    def test_join_code_limits(self):
        for bad in (1, 99999):
            with self.assertRaises(DirectoryError):
                self.srv.token_create(bad)
        for bad in ("a b", "../x", "x;y"):
            with self.assertRaises(DirectoryError):
                self.srv.token_create(30, bad)
        for _ in range(10):
            self.srv.token_create(30)
        with self.assertRaises(DirectoryError):
            self.srv.token_create(30)
        with self.assertRaises(DirectoryError):
            self.srv.token_revoke("zzzz")

    def test_join_accounts_may_add_computers_and_nothing_else(self):
        self.srv.admin_pw = "Admin-pass-for-the-test-1"
        self.script["group show"] = "dn: CN=Obuntu Joiners,CN=Users,DC=corp,DC=example\nobjectSid: S-1-5-21-111-222-333-1109\n"
        self.srv.f_joiners()
        argvs = [c[0] for c in self.calls]
        self.assertIn(["samba-tool", "group", "add", "Obuntu Joiners", "--description=One-time join accounts that may add computers"], argvs)
        self.assertIn(["samba-tool", "dsacl", "set", "--objectdn=CN=Computers,DC=corp,DC=example",
                       "--sddl=(A;CI;CC;;;S-1-5-21-111-222-333-1109)"], argvs)
        grant = [c for c in self.calls if c[0][:3] == ["net", "rpc", "rights"]]
        self.assertEqual(len(grant), 1)
        self.assertEqual(grant[0][0][3:6], ["grant", "CORP\\Obuntu Joiners", "SeMachineAccountPrivilege"])
        self.assertEqual(grant[0][1], "Admin-pass-for-the-test-1\n")
        self.assertFalse([a for c in self.calls for a in c[0] if "Admin-pass" in a], "the password must never be an argument")
        self.assertFalse([c for c in argvs if "Domain Admins" in c or "Account Operators" in " ".join(c)],
                         "no admin or operator group may be handed to the join accounts")
        for bad in ("", "S-1-5-21-1-2-3", "S-1-5-21-1-2-3-4)(A;;GA;;;WD", "x"):
            with self.assertRaises(DirectoryError):
                core.joiners_commands(core.validate_setup(SETUP), bad)

    def test_a_join_code_account_is_put_in_the_joiners_group(self):
        self.srv.token_create(30)
        adds = [c[0] for c in self.calls if c[0][:4] == ["samba-tool", "group", "addmembers", "Obuntu Joiners"]]
        self.assertEqual(len(adds), 1)
        self.assertRegex(adds[0][4], r"^join-[a-z2-9]{4}$")

    def test_a_join_account_that_cannot_join_is_not_left_behind(self):
        def runner(argv, stdin=None, **kw):
            self.calls.append((list(argv), stdin))
            return (1, "no such group") if argv[:4] == ["samba-tool", "group", "addmembers", "Obuntu Joiners"] else (0, "")
        self.srv.runner = runner
        with self.assertRaises(DirectoryError):
            self.srv.token_create(30)
        self.assertTrue([c for c in self.calls if c[0][:3] == ["samba-tool", "user", "delete"]])
        self.assertEqual(self.srv.tokens(), {})

    def test_backup_writes_state_with_keys_and_prunes(self):
        for i in range(12):
            (self.root.p(core.BACKUP_DIR)).mkdir(parents=True, exist_ok=True)
            f = self.root.p(core.BACKUP_DIR) / f"samba-backup-x{i:02d}.tar.bz2"
            f.write_bytes(b"x")
            os.utime(f, (1_700_000_000 + i, 1_700_000_000 + i))
        r = self.srv.backup()
        self.assertTrue(r["state"].startswith("obuntu-directory-state-"))
        self.assertIn(["samba-tool", "domain", "backup", "offline", f"--targetdir={core.BACKUP_DIR}"], [c[0] for c in self.calls])
        import tarfile
        with tarfile.open(self.root.p(core.BACKUP_DIR) / r["state"]) as tf:
            names = tf.getnames()
        self.assertTrue([n for n in names if n.endswith("obuntu-policy.key")])
        self.assertEqual(oct((self.root.p(core.BACKUP_DIR) / r["state"]).stat().st_mode & 0o777), "0o600")
        self.assertLessEqual(len(list(self.root.p(core.BACKUP_DIR).glob("samba-backup-*"))), server.KEEP_BACKUPS)

    def test_management_call_reports_a_friendly_error(self):
        def runner(argv, stdin=None, **kw):
            return 1, "ERROR(<class 'samba.dsdb.LdbError'>): uncaught exception - (68, 'Entry already exists')\n"
        srv = server.Server(self.root, runner=runner, log=lambda m: None)
        with self.assertRaises(DirectoryError) as cm:
            srv.call("user_create", {"user": "alice", "password": STRONG})
        self.assertIn("already exists", str(cm.exception))
        self.assertNotIn(STRONG, str(cm.exception))


class JoinKind(unittest.TestCase):
    def params(self, **kw):
        s = core.new_join_secret()
        base = {"domain": "corp.example", "dc": "dc1.corp.example", "dc_ip": "10.0.0.5", "admin_user": s["user"], "org": "Example Ltd"}
        return oe.validate_params("obuntu", {**base, **kw}), s

    def test_params_defaults_and_validation(self):
        p, _ = self.params()
        self.assertEqual((p["login_groups"], p["admin_groups"], p["membership"]), (["Obuntu Users"], ["Obuntu Admins"], "samba"))
        for bad in ({"dc_ip": "not-an-ip"}, {"domain": "corp"}, {"dc": "x"}, {"computer_name": "x" * 16},
                    {"code": "garbage"}):
            with self.assertRaises(oe.EnterpriseError, msg=str(bad)):
                self.params(**bad)

    def test_plan_steps_in_order(self):
        p, _ = self.params(computer_name="obu-pc1")
        steps = oe.build_steps(p, oe.Root(tempfile.mkdtemp()))
        ids = [s.id for s in steps]
        self.assertLess(ids.index("dns"), ids.index("join"))
        self.assertLess(ids.index("time"), ids.index("join"))
        self.assertLess(ids.index("join"), ids.index("dir-org"))
        self.assertLess(ids.index("dir-org"), ids.index("dir-policy"))
        join = steps[ids.index("join")]
        self.assertTrue(join.secret)
        self.assertIn("--membership-software=samba", join.argv)
        self.assertEqual(steps[ids.index("permit")].argv, ["realm", "permit", "-g", "Obuntu Users"])
        self.assertIn("smbclient", steps[0].argv)

    def test_applier_dry_run_and_files_in_a_test_root(self):
        tmp = tempfile.mkdtemp()
        root = oe.Root(tmp)
        (pathlib.Path(tmp) / "etc/pam.d").mkdir(parents=True)
        (pathlib.Path(tmp) / "etc/sssd").mkdir(parents=True)
        (pathlib.Path(tmp) / "etc/sssd/sssd.conf").write_text("[sssd]\ndomains = corp.example\n\n[domain/corp.example]\nid_provider = ad\n")
        p, s = self.params()
        log: list = []
        ok = oe.Applier(p, s["password"], root=root, dry_run=True, log=log.append).apply()
        self.assertTrue(ok)
        self.assertFalse(pathlib.Path(tmp, "etc/systemd/resolved.conf.d").exists())
        self.assertFalse([ln for ln in log if s["password"] in ln])
        log2: list = []
        ok = oe.Applier(p, s["password"], root=root, dry_run=False, log=log2.append,
                        runner=lambda argv, **kw: (0, "")).apply()
        self.assertTrue(ok, "\n".join(log2))
        dns = pathlib.Path(tmp, "etc/systemd/resolved.conf.d/50-obuntu-directory.conf").read_text()
        self.assertIn("DNS=10.0.0.5", dns)
        self.assertIn("Domains=~corp.example", dns, "the directory must only answer for its own domain")
        self.assertIn("server dc1.corp.example iburst", pathlib.Path(tmp, "etc/chrony/conf.d/50-obuntu-directory.conf").read_text())
        state = json.loads(pathlib.Path(tmp, "etc/obuntu/enterprise/state.json").read_text())
        self.assertEqual(state["kind"], "obuntu")
        self.assertNotIn(s["password"], json.dumps(state))
        self.assertIn("Obuntu\\ Admins", pathlib.Path(tmp, "etc/sudoers.d/obuntu-enterprise").read_text())

    def test_preflight_uses_the_server_address_before_dns_is_set_up(self):
        p, _ = self.params()
        seen = []
        pr = oe.Probes(srv=lambda n: [], tcp=lambda h, port: (seen.append(h) or True), ntp=lambda h: 1.0,
                       which=lambda n: None, hostname=lambda: "obu-pc1", ntp_synced=lambda: True)
        root = oe.Root(tempfile.mkdtemp())
        (root.root / "etc/pam.d").mkdir(parents=True)
        (root.root / "etc/passwd").write_text("alice:x:1000:1000::/home/alice:/bin/bash\n")
        (root.root / "etc/group").write_text("sudo:x:27:alice\n")
        checks = oe.preflight(p, root, pr)
        self.assertEqual(set(seen), {"10.0.0.5"})
        self.assertFalse([c for c in checks if c["status"] == "fail" and c["id"] != "pam-greetd"], checks)
        pr2 = oe.Probes(srv=lambda n: [], tcp=lambda h, port: False, ntp=lambda h: None, which=lambda n: None,
                        hostname=lambda: "obu-pc1", ntp_synced=lambda: True)
        self.assertTrue([c for c in oe.preflight(p, root, pr2) if c["id"] == "ports" and c["status"] == "fail"])


class Fetch(unittest.TestCase):
    """The client reads SYSVOL with kinit + smbclient; here a fake runner plays the share."""

    def make(self, files: dict):
        calls: list = []

        def runner(argv, stdin=None, timeout=0, env=None):
            calls.append((list(argv), dict(env or {})))
            if argv[0] == "klist":
                return 0, "Keytab name: FILE:/etc/krb5.keytab\nKVNO Principal\n---- ----\n   2 OBU-PC1$@CORP.EXAMPLE\n   2 host/obu-pc1.corp.example@CORP.EXAMPLE\n"
            if argv[0] == "kinit":
                return 0, ""
            if argv[0] == "smbclient":
                cmds = argv[argv.index("-c") + 1].split("; ")
                dest = pathlib.Path(cmds[0].split(" ", 1)[1])
                for c in cmds[1:]:
                    _, remote, local = c.split(" ")
                    rel = remote.split("/obuntu/", 1)[1]
                    if rel in files:
                        (dest / local).write_bytes(files[rel])
                return 0, ""
            raise AssertionError(argv)
        return runner, calls

    def test_fetch_default_and_group(self):
        pub, key = core.generate_org_key("Example Ltd")
        d = core.policy_toml("Example Ltd", {"usb": {"storage": "block"}}, [], serial=2)
        g = core.policy_toml("Example Ltd", {"screen": {"lock_after_seconds": 60}}, [], serial=5)
        files = {"policy/default.toml": d.encode(), "policy/default.toml.minisig": core.sign_policy(d.encode(), "x.toml", key).encode(),
                 "policy/groups/kiosks.toml": g.encode(), "policy/groups/kiosks.toml.minisig": core.sign_policy(g.encode(), "x.toml", key).encode()}
        runner, calls = self.make(files)
        cfg = {"directory": client.directory_cfg("dc1.corp.example", "corp.example"), "host_groups": ["nonexistent", "kiosks"]}
        got = client.fetch_policies(cfg, runner)
        self.assertEqual(set(got["bundles"]), {"directory", "directory-group"})
        self.assertEqual(got["bundles"]["directory-group"][2], "kiosks.toml")
        sm = [c for c in calls if c[0][0] == "smbclient"][0]
        self.assertIn("--use-kerberos=required", sm[0])
        self.assertIn("--option=client signing=required", sm[0])
        self.assertTrue(sm[1]["KRB5CCNAME"].startswith("FILE:"))
        kin = [c for c in calls if c[0][0] == "kinit"][0]
        self.assertIn("OBU-PC1$@CORP.EXAMPLE", kin[0])

    def test_unsigned_policy_is_not_applied(self):
        d = core.policy_toml("Example Ltd", {}, [], serial=2)
        runner, _ = self.make({"policy/default.toml": d.encode()})
        with self.assertRaises(op.PolicyError):
            client.fetch_policies({"directory": client.directory_cfg("dc1.corp.example", "corp.example")}, runner)

    def test_paths_are_validated(self):
        runner, _ = self.make({})
        for bad in ("../x", "/etc/passwd", "a b", "a;b"):
            with self.assertRaises(op.PolicyError):
                client.smb_get("dc1.corp.example", "corp.example", [bad], pathlib.Path(tempfile.mkdtemp()), runner)
        with self.assertRaises(DirectoryError):
            client.smb_get("dc1.corp.example; id", "corp.example", ["org.json"], pathlib.Path(tempfile.mkdtemp()), runner)

    def test_org_info_must_be_consistent(self):
        pub, _ = core.generate_org_key("Example Ltd")
        good = core.org_info_json("Example Ltd", "corp.example", pub)
        runner, _ = self.make({"org.json": good.encode(), "ca.pem": b"-----BEGIN CERTIFICATE-----\nAA==\n-----END CERTIFICATE-----\n"})
        info = client.fetch_org("dc1.corp.example", "corp.example", runner)
        self.assertEqual(info["org"], "Example Ltd")
        self.assertEqual(info["fingerprint"], op.key_fingerprint(pub))
        bad = json.loads(good)
        bad["fingerprint"] = "AAAA-AAAA-AAAA-AAAA"
        runner, _ = self.make({"org.json": json.dumps(bad).encode()})
        with self.assertRaises(op.PolicyError):
            client.fetch_org("dc1.corp.example", "corp.example", runner)


class CliReadPasswordTests(unittest.TestCase):
    @staticmethod
    def _load_cli():
        import importlib.machinery, importlib.util
        cli_path = pathlib.Path(__file__).resolve().parents[3] / "bin" / "obuntu-directory"
        loader = importlib.machinery.SourceFileLoader("obuntu_directory_cli", str(cli_path))
        spec = importlib.util.spec_from_loader("obuntu_directory_cli", loader)
        mod = importlib.util.module_from_spec(spec)
        loader.exec_module(mod)
        return mod

    def test_gui_password_fallback_when_stdin_empty(self):
        import io, types
        cli = self._load_cli()
        ns = types.SimpleNamespace(password_stdin=False)
        old_stdin, old_gui, old_form = cli.sys.stdin, cli.gui, cli.form
        try:
            cli.sys.stdin = io.StringIO("")
            cli.gui = lambda: True
            cli.form = lambda spec: {"pw": "S3cret!Pass", "pw2": "S3cret!Pass"}
            self.assertEqual(cli.read_password(ns, "New password: "), "S3cret!Pass")

            cli.sys.stdin = io.StringIO("")
            cli.form = lambda spec: {"pw": "one", "pw2": "two"}
            with self.assertRaises(cli.DirectoryError):
                cli.read_password(ns)

            cli.sys.stdin = io.StringIO("")
            cli.form = lambda spec: None
            with self.assertRaises(cli.DirectoryError):
                cli.read_password(ns)

            # Explicit --password-stdin never opens a GUI prompt
            cli.sys.stdin = io.StringIO("")
            cli.form = lambda spec: {"pw": "should-not-use", "pw2": "should-not-use"}
            with self.assertRaises(cli.DirectoryError):
                cli.read_password(types.SimpleNamespace(password_stdin=True))
        finally:
            cli.sys.stdin, cli.gui, cli.form = old_stdin, old_gui, old_form


if __name__ == "__main__":
    unittest.main()
