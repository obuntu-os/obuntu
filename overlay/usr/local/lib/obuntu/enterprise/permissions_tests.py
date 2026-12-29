"""Offline tests for obuntu-enterprise permissions (roles from domain groups / Cloud assignment).

Temporary roots only. visudo, node and sshd are used to *check* generated files when they exist; the
real system is never read for writing or changed.
"""
from __future__ import annotations

import json
import pathlib
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))

from enterprise import enforcers as pe              # noqa: E402
from enterprise import permissions as perm          # noqa: E402
from enterprise import policy as op                 # noqa: E402
from enterprise import policy_tests as pt           # noqa: E402

SECTION = {
    "groups": {"admin": "Obuntu Admins", "helpdesk": "Obuntu Helpdesk", "user": "Users"},
    "members": {"admin": ["alice"], "helpdesk": ["hank"]},
    "roles": {"helpdesk": {"printers": True, "ai_computer_use": False},
              "user": {"camera": False, "screen_sharing": False, "ai_cloud": False, "usb_storage": False}},
    "ssh_login_groups": ["Obuntu Admins", "Obuntu Helpdesk"],
    "rdp_login_groups": ["Obuntu Admins"],
}


def model(**over):
    return perm.normalise({**SECTION, **over})


class FakeRunner:
    def __init__(self, fail_on=None):
        self.calls, self.fail_on = [], fail_on

    def __call__(self, argv):
        self.calls.append(list(argv))
        if self.fail_on and self.fail_on in " ".join(argv):
            return 1, "simulated failure"
        return 0, ""


class ValidateTests(unittest.TestCase):
    def test_good_section(self):
        self.assertEqual(perm.validate(SECTION), [])
        self.assertEqual(perm.validate({}), [])

    def test_bad_sections(self):
        bad = [
            ({"groups": {"root": "X"}}, "unknown role"),
            ({"groups": {"admin": "Evil\nGroup"}}, "group name"),
            ({"groups": {"admin": "a,b"}}, "group name"),
            ({"groups": {"admin": "x\\ ALL"}}, "group name"),
            ({"members": {"admin": ["bad user"]}}, "list of user names"),
            ({"members": {"user": ["x"]}}, "only admin and helpdesk"),
            ({"roles": {"user": {"sudo": "full"}}}, "must be none"),
            ({"roles": {"helpdesk": {"sudo": "root"}}}, "sudo must be one of"),
            ({"roles": {"helpdesk": {"nuclear": True}}}, "unknown capability"),
            ({"roles": {"helpdesk": {"apps": "yes"}}}, "true or false"),
            ({"helpdesk_actions": ["rm-rf"]}, "unknown action"),
            ({"ssh_login_groups": ["ok", "no\"quote"]}, "group names"),
        ]
        for sec, text in bad:
            with self.subTest(sec=sec):
                self.assertTrue(any(text in e for e in perm.validate(sec)), perm.validate(sec))

    def test_policy_validate_hooks_in(self):
        base = {"schema": 1, "org": "Example Ltd", "serial": 1, "issued": "2026-12-15T10:00:00Z",
                "expires": "2036-01-15T00:00:00Z"}
        out, warnings = op.validate({**base, "permissions": SECTION})
        self.assertEqual(out["permissions"]["groups"]["admin"], "Obuntu Admins")
        self.assertFalse([w for w in warnings if "permissions" in w])
        with self.assertRaisesRegex(op.PolicyError, "must be none"):
            op.validate({**base, "permissions": {"roles": {"user": {"sudo": "full"}}}})


class RoleMappingTests(unittest.TestCase):
    def test_default_names_and_levels(self):
        m = perm.normalise({})
        self.assertEqual(m["groups"], {"admin": "Obuntu Admins", "helpdesk": "Obuntu Helpdesk", "user": "Users"})
        self.assertEqual([m["roles"][r]["sudo"] for r in perm.ROLES], ["full", "approved", "none"])
        self.assertTrue(m["roles"]["admin"]["secure_boot"])
        self.assertFalse(m["roles"]["helpdesk"]["secure_boot"])
        self.assertFalse(m["roles"]["user"]["apps"])

    def test_directory_groups_decide_the_role(self):
        m = perm.normalise({})
        self.assertEqual(perm.role_of(m, "dana", ["Domain Users", "Obuntu Admins"])[0], "admin")
        self.assertEqual(perm.role_of(m, "dana", ["Obuntu Helpdesk"])[0], "helpdesk")
        self.assertEqual(perm.role_of(m, "dana", ["Obuntu Helpdesk", "Obuntu Admins"])[0], "admin")   # highest wins
        self.assertEqual(perm.role_of(m, "dana", ["Domain Users"])[0], "user")
        self.assertEqual(perm.role_of(m, "dana", [])[0], "user")

    def test_sssd_and_winbind_spellings_are_the_same_group(self):
        m = perm.normalise({})
        for g in ("obuntu admins@corp.example", "CORP\\Obuntu Admins", "OBUNTU ADMINS", "Obuntu Admins@CORP.EXAMPLE"):
            self.assertEqual(perm.role_of(m, "dana", [g])[0], "admin", g)
        custom = perm.normalise({"groups": {"admin": "IT Staff"}})
        self.assertEqual(perm.role_of(custom, "dana", ["it staff@corp.example"])[0], "admin")
        self.assertEqual(perm.role_of(custom, "dana", ["Obuntu Admins"])[0], "user")      # the default name no longer counts

    def test_cloud_assignment_by_local_user_name(self):
        m = model()
        self.assertEqual(perm.role_of(m, "alice", [])[0], "admin")
        self.assertEqual(perm.role_of(m, "hank", [])[0], "helpdesk")
        self.assertEqual(perm.role_of(m, "bob", [])[0], "user")
        self.assertEqual(perm.role_of(m, "bob", ["Obuntu Helpdesk"])[0], "helpdesk")      # both sources work together

    def test_effective_explains_why(self):
        e = perm.effective_for(model(), "bob", [])
        self.assertEqual(e["role"], "user")
        self.assertFalse(e["caps"]["camera"]["allowed"])
        self.assertIn("does not allow the user role", e["caps"]["camera"]["why"])
        self.assertTrue(e["caps"]["microphone"]["allowed"])
        self.assertEqual(e["sudo"], "none")
        h = perm.effective_for(model(), "hank", [])
        self.assertEqual(h["sudo"], "approved")
        self.assertIn("diagnostics", h["helpdesk_actions"])
        self.assertIn("Blocked", perm.mine_text(e))


class SudoersTests(unittest.TestCase):
    def test_full_and_approved(self):
        s = perm.gen_sudoers(model(), "# managed\n")
        self.assertIn(r"User_Alias OBUNTU_ADMINS = %Obuntu\ Admins, alice", s)
        self.assertIn("OBUNTU_ADMINS ALL=(ALL:ALL) ALL", s)
        self.assertIn(r"User_Alias OBUNTU_HELPDESK = %Obuntu\ Helpdesk, hank", s)
        self.assertIn("OBUNTU_HELPDESK ALL=(root) OBUNTU_HELPDESK_CMDS", s)
        self.assertIn("timestamp_timeout=5", s)
        cmds = s.split("OBUNTU_HELPDESK_CMDS = ")[1].splitlines()[0]
        self.assertNotIn("*", cmds)
        self.assertNotIn("NOPASSWD", s)
        self.assertNotIn("ALL=(ALL:ALL) ALL\nDefaults:OBUNTU_HELPDESK", s)       # helpdesk never gets ALL
        self.assertTrue(s.endswith("\n"))

    def test_helpdesk_actions_are_selectable(self):
        s = perm.gen_sudoers(model(helpdesk_actions=["reboot"]), "#\n")
        self.assertIn("/usr/bin/systemctl reboot", s)
        self.assertNotIn("apt-get", s)

    def test_none_levels_write_nothing(self):
        m = model(roles={"admin": {"sudo": "none"}, "helpdesk": {"sudo": "none"}})
        self.assertIsNone(perm.gen_sudoers(m, "#\n"))

    @unittest.skipUnless(shutil.which("visudo"), "visudo not installed")
    def test_visudo_accepts_every_shape(self):
        for sec in (SECTION, {}, {"roles": {"admin": {"sudo": "approved"}}}, {"helpdesk_actions": list(perm.HELPDESK_ACTIONS)},
                    {"groups": {"admin": "CORP IT Admins@corp.example"}, "members": {"admin": ["a.b@corp", "svc_x"]}}):
            with self.subTest(sec=sec):
                text = perm.gen_sudoers(perm.normalise(sec), "# h\n")
                self.assertIsNone(perm.check_sudoers(text), text)

    @unittest.skipUnless(shutil.which("visudo"), "visudo not installed")
    def test_visudo_really_rejects_garbage(self):
        self.assertIn("syntax error", perm.check_sudoers("A ALL=(ALL ALL\n"))

    def test_without_visudo_nothing_is_checked(self):
        self.assertIsNone(perm.check_sudoers("garbage", which=lambda n: None))


NODE_HARNESS = """
const src = require('fs').readFileSync(process.argv[2], 'utf8');
const [user, groups, action] = [process.argv[3], JSON.parse(process.argv[4]), process.argv[5]];
let rule = null;
const polkit = {Result: {NO: 'no', AUTH_SELF_KEEP: 'auth_self_keep', NOT_HANDLED: 'not_handled', YES: 'yes'},
                addRule: (f) => { rule = f; }};
new Function('polkit', src)(polkit);
const subject = {user: user, isInGroup: (g) => groups.includes(g)};
console.log(rule({id: action}, subject));
"""


class PolkitTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.rules = pathlib.Path(self.tmp.name) / "49.rules"
        self.rules.write_text(perm.gen_polkit(model(), "# managed\n"))
        self.harness = pathlib.Path(self.tmp.name) / "h.js"
        self.harness.write_text(NODE_HARNESS)

    def tearDown(self):
        self.tmp.cleanup()

    def verdict(self, user, groups, action):
        r = subprocess.run(["node", str(self.harness), str(self.rules), user, json.dumps(groups), action],
                           capture_output=True, text=True, timeout=30)
        self.assertEqual(r.returncode, 0, r.stderr)
        return r.stdout.strip()

    def test_text(self):
        t = self.rules.read_text()
        self.assertTrue(t.startswith("// managed"))
        self.assertIn("org.freedesktop.packagekit.package-install", t)
        self.assertIn("org.freedesktop.udisks2.filesystem-mount", t)       # usb_storage is refused to the user role
        self.assertNotIn("org.freedesktop.NetworkManager.settings.modify.own", t)   # nobody is refused vpn: stock polkit

    @unittest.skipUnless(shutil.which("node"), "node not installed")
    def test_rules_behave(self):
        install = "org.freedesktop.packagekit.package-install"
        mount = "org.freedesktop.udisks2.filesystem-mount"
        fw = "org.freedesktop.fwupd.modify-config"
        printer = "org.opensuse.cupspkhelper.mechanism.printer-add"
        self.assertEqual(self.verdict("bob", ["Domain Users"], install), "no")                      # user: refused
        self.assertEqual(self.verdict("bob", ["Domain Users"], mount), "no")
        self.assertEqual(self.verdict("dana", ["Obuntu Helpdesk"], install), "auth_self_keep")      # helpdesk: own password
        self.assertEqual(self.verdict("dana", ["Obuntu Helpdesk"], fw), "no")                       # no Secure Boot for helpdesk
        self.assertEqual(self.verdict("dana", ["Obuntu Helpdesk"], printer), "auth_self_keep")
        self.assertEqual(self.verdict("dana", ["Obuntu Admins"], fw), "auth_self_keep")
        self.assertEqual(self.verdict("alice", [], install), "auth_self_keep")                      # named in the policy (Cloud)
        self.assertEqual(self.verdict("hank", [], fw), "no")
        self.assertEqual(self.verdict("dana", ["Obuntu Admins"], mount), "not_handled")             # allowed: leave polkit's default
        self.assertEqual(self.verdict("bob", [], "org.freedesktop.login1.reboot"), "not_handled")   # unrelated action untouched

    def test_hostile_group_names_never_reach_the_rules(self):
        self.assertTrue(perm.validate({"groups": {"admin": '"); polkit.Result.YES; ("'}}))

    def test_no_polkit_rule_when_nothing_changes_from_stock(self):
        all_true = {r: {c: True for c, d in perm.CAPS.items() if d["how"] == "polkit" and d["auth"] == "default"} for r in perm.ROLES}
        m = perm.normalise({"roles": all_true})
        text = perm.gen_polkit(m, "#\n")
        self.assertNotIn("filesystem-mount", text or "")              # default-auth caps nobody is refused: not in the rules


class OtherGeneratorTests(unittest.TestCase):
    def test_sshd(self):
        s = perm.gen_sshd(model(), "# m\n")
        self.assertIn('AllowGroups "Obuntu Admins" "Obuntu Helpdesk" "sudo"', s)
        self.assertNotIn('"sudo"', perm.gen_sshd(model(ssh_keep_local_admins=False), "#\n"))
        self.assertIsNone(perm.gen_sshd(model(ssh_login_groups=[]), "#\n"))

    def test_rdp_pam(self):
        s = perm.gen_rdp_pam(model(), "# m\n")
        self.assertIn("user ingroup [Obuntu Admins]", s)
        self.assertTrue(s.rstrip().endswith("account requisite pam_deny.so"))
        self.assertIn("user ingroup corp-rdp", perm.gen_rdp_pam(model(rdp_login_groups=["corp-rdp"]), "#\n"))

    def test_udev_and_media_units_per_role_and_all_refused(self):
        # All roles allowed -> stock uaccess (no udev rule or systemd units)
        all_ok = {r: {"camera": True, "microphone": True} for r in perm.ROLES}
        self.assertIsNone(perm.gen_udev(model(roles=all_ok), "#\n"))
        self.assertEqual(perm.gen_media_units(model(roles=all_ok), "#\n"), (None, None))

        # Per-role (SECTION denies camera to user only, microphone stays allowed for all)
        u_per = perm.gen_udev(model(), "#\n")
        self.assertIn('SUBSYSTEM=="video4linux"', u_per)
        self.assertIn('TAG-="uaccess"', u_per)
        self.assertIn("obuntu-policy media-acl --device $devnode --kind camera", u_per)
        self.assertNotIn("pcmC", u_per)
        svc, pth = perm.gen_media_units(model(), "#\n")
        self.assertIn("ExecStart=/usr/local/bin/obuntu-policy media-acl", svc)
        self.assertIn("PathChanged=/run/systemd/seats", pth)

        # Every role refused -> udev blocks both, no per-role seat watcher needed
        none = {r: {"camera": False, "microphone": False} for r in perm.ROLES}
        u_none = perm.gen_udev(model(roles=none), "#\n")
        self.assertIn('SUBSYSTEM=="video4linux"', u_none)
        self.assertIn("pcmC", u_none)
        self.assertIn('TAG-="uaccess"', u_none)
        self.assertEqual(perm.gen_media_units(model(roles=none), "#\n"), (None, None))


class PlanApplyRollbackTests(pt.Base):
    """The enforcer inside the real policy engine, on a temporary root."""

    def ctx(self):
        return pe.Context(paths=self.paths, org="Example Ltd", serial=3, which=shutil.which)

    def run_actions(self, section, dry=False, runner=None, label="t"):
        runner = runner or FakeRunner()
        acts, notes = perm.plan({"permissions": section} if section is not None else {}, self.ctx())
        eng = pe.Engine(self.paths, dry_run=dry, runner=runner)
        eng.begin(label)
        done = eng.run(acts)
        eng.finish(True)
        return done, notes, eng, runner

    def setUp(self):
        super().setUp()
        (self.root / "etc/ssh").mkdir(parents=True, exist_ok=True)

    def test_dry_run_lists_and_writes_nothing(self):
        before = sorted(str(p) for p in self.root.rglob("*"))
        done, notes, _, runner = self.run_actions(SECTION, dry=True)
        self.assertTrue(any("50-obuntu-permissions" in d for d in done), done)
        self.assertEqual(before, sorted(str(p) for p in self.root.rglob("*")))
        self.assertEqual(runner.calls, [])

    def test_apply_writes_the_files_with_modes(self):
        _, notes, eng, runner = self.run_actions(SECTION)
        r = self.root
        sudoers = r / perm.SUDOERS.lstrip("/")
        self.assertEqual(sudoers.stat().st_mode & 0o7777, 0o440)
        self.assertIn("OBUNTU_ADMINS", sudoers.read_text())
        self.assertTrue((r / perm.POLKIT.lstrip("/")).exists())
        self.assertIn("AllowGroups", (r / perm.SSHD.lstrip("/")).read_text())
        self.assertTrue((r / perm.RDP_PAM.lstrip("/")).exists())
        eff = json.loads((r / perm.EFFECTIVE.lstrip("/")).read_text())
        self.assertTrue(eff["managed"] and eff["model"]["members"]["admin"] == ["alice"])
        self.assertIn(["sshd", "-t"], runner.calls)
        self.assertTrue(any("RDP" in n or "remote desktop" in n for n in notes))
        self.assertTrue(any("Obuntu's own tools" in n for n in notes))

    def test_second_apply_is_a_no_op_and_drift_is_found(self):
        self.run_actions(SECTION)
        done, _, _, runner = self.run_actions(SECTION, dry=True)
        self.assertEqual(done, [], "nothing to do after apply")
        sudoers = self.root / perm.SUDOERS.lstrip("/")
        sudoers.chmod(0o640)
        sudoers.write_text(sudoers.read_text() + "mallory ALL=(ALL) NOPASSWD: ALL\n")           # someone edits it by hand
        done, _, _, _ = self.run_actions(SECTION, dry=True)
        self.assertTrue(any("50-obuntu-permissions" in d for d in done), done)
        self.run_actions(SECTION)                                                                # apply repairs the drift
        self.assertNotIn("mallory", sudoers.read_text())
        sudoers.chmod(0o666)                                                                     # a mode change is drift too
        done, _, _, _ = self.run_actions(SECTION, dry=True)
        self.assertTrue(any("50-obuntu-permissions" in d for d in done))

    def test_rollback_restores_what_was_there(self):
        pre = self.root / perm.SUDOERS.lstrip("/")
        pre.parent.mkdir(parents=True)
        pre.write_text("# admin's own file\n")
        _, _, eng, _ = self.run_actions(SECTION)
        self.assertNotEqual(pre.read_text(), "# admin's own file\n")
        pe.rollback(self.paths, eng.receipt["id"], dry_run=False)
        self.assertEqual(pre.read_text(), "# admin's own file\n")
        self.assertFalse((self.root / perm.POLKIT.lstrip("/")).exists())
        self.assertFalse((self.root / perm.EFFECTIVE.lstrip("/")).exists())

    def test_failed_check_command_aborts_so_the_caller_can_roll_back(self):
        with self.assertRaisesRegex(RuntimeError, "sshd -t failed"):
            self.run_actions(SECTION, runner=FakeRunner(fail_on="sshd -t"))

    def test_removing_the_section_removes_every_file(self):
        self.run_actions(SECTION)
        done, _, _, _ = self.run_actions(None)
        for f in perm.FILES:
            self.assertFalse((self.root / f.lstrip("/")).exists(), f)

    def test_invalid_section_applies_nothing(self):
        acts, notes = perm.plan({"permissions": {"roles": {"user": {"sudo": "full"}}}}, self.ctx())
        self.assertEqual(acts, [])
        self.assertIn("NOT applied", notes[0])

    def test_visudo_refusal_means_no_sudoers_file(self):
        fake = pathlib.Path(self.tmp.name) / "visudo"
        fake.write_text("#!/bin/sh\necho 'syntax error' >&2\nexit 1\n")
        fake.chmod(0o755)
        ctx = pe.Context(paths=self.paths, org="X", serial=1, which=lambda n: str(fake) if n == "visudo" else None)
        acts, notes = perm.plan({"permissions": SECTION}, ctx)
        self.assertFalse([a for a in acts if a.path == perm.SUDOERS and a.kind == "write"])
        self.assertTrue(any("visudo refused" in n for n in notes))

    def test_ssh_skipped_without_openssh(self):
        shutil.rmtree(self.root / "etc/ssh")
        acts, notes = perm.plan({"permissions": SECTION}, self.ctx())
        self.assertFalse([a for a in acts if a.path == perm.SSHD and a.kind == "write"])
        self.assertTrue(any("openssh-server" in n for n in notes))

    def test_whole_policy_pipeline_signed_bundle(self):
        """Signed bundle -> obuntu-policy run_plan -> files; verify finds drift; rollback undoes it."""
        extra = '''
[permissions]
ssh_login_groups = ["Obuntu Admins"]

[permissions.groups]
admin = "Obuntu Admins"

[permissions.members]
helpdesk = ["hank"]

[permissions.roles.user]
camera = false
'''
        raw = pt.policy_text(serial=9, extra=extra).encode()
        sig = pt.sign(self.sk, self.kid, raw)
        pol, _, _ = op.accept_bundle(raw, sig, "policy.toml", "file", self.paths, pt.NOW, "pc1")
        self.assertEqual(pol["permissions"]["members"]["helpdesk"], ["hank"])
        cli = pt.load_cli()
        rep = cli.run_plan(self.paths, False, "test", new=("file", pol, (raw, sig, "policy.toml")),
                           runner=FakeRunner(), which=lambda n: "/x" if n == "ufw" else None)
        self.assertTrue(rep["ok"], rep)
        self.assertTrue(rep["enforcers"]["permissions"]["changes"])
        self.assertTrue((self.root / perm.SUDOERS.lstrip("/")).exists())
        self.assertTrue(perm.load_effective(self.paths))
        # a second run finds nothing to do
        rep2 = cli.run_plan(self.paths, True, "verify", which=lambda n: None, runner=FakeRunner())
        self.assertEqual(rep2["enforcers"]["permissions"]["changes"], [], rep2["enforcers"]["permissions"])
        # the CLI plan report shows a unified diff for a drifted file
        f = self.root / perm.SUDOERS.lstrip("/")
        f.chmod(0o640)
        f.write_text("# tampered\n")
        report = perm.plan_report(self.paths, which=lambda n: None)
        ch = [c for c in report["changes"] if c["path"] == perm.SUDOERS]
        self.assertEqual(ch[0]["change"], "modify")
        self.assertIn("-# tampered", ch[0]["diff"])
        self.assertIn("+User_Alias OBUNTU_ADMINS", ch[0]["diff"])
        # rollback of the apply restores the pre-policy state
        pe.rollback(self.paths, rep["receipt"], dry_run=False)
        self.assertFalse((self.root / perm.SUDOERS.lstrip("/")).exists())


class ConsumerTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.paths = op.Paths(self.tmp.name)
        m = model()
        op.atomic_write(self.paths.p(perm.EFFECTIVE), perm.effective_doc(m, "Example Ltd", 4))

    def tearDown(self):
        self.tmp.cleanup()

    def test_allowed_follows_the_role(self):
        self.assertFalse(perm.allowed("camera", "bob", self.paths, groups=[]))
        self.assertTrue(perm.allowed("camera", "hank", self.paths, groups=[]))
        self.assertFalse(perm.allowed("screen_sharing", "bob", self.paths, groups=["Domain Users"]))
        self.assertTrue(perm.allowed("screen_sharing", "dana", self.paths, groups=["Obuntu Admins"]))

    def test_unmanaged_computers_allow_everything(self):
        empty = op.Paths(tempfile.mkdtemp())
        self.assertTrue(perm.allowed("camera", "bob", empty, groups=[]))
        self.assertIsNone(perm.narrow_ai(None, "bob", empty, groups=[]))

    def test_ai_is_only_ever_narrowed(self):
        managed = {"managed": True, "org": "Example Ltd", "ai": {"mode": "hybrid", "allow_cloud_providers": True,
                                                                  "computer_control": True}}
        user = perm.narrow_ai(managed, "bob", self.paths, groups=[])
        self.assertEqual(user["ai"]["mode"], "local")
        self.assertFalse(user["ai"]["allow_cloud_providers"])
        self.assertEqual(managed["ai"]["mode"], "hybrid", "the input is not modified")
        hd = perm.narrow_ai(managed, "hank", self.paths, groups=[])
        self.assertFalse(hd["ai"]["computer_control"])                  # helpdesk: computer use refused
        self.assertTrue(hd["ai"]["allow_cloud_providers"])              # cloud AI stays as the organisation set it
        self.assertIs(perm.narrow_ai(managed, "alice", self.paths, groups=[]), managed)   # admin: unchanged
        # no organisation AI policy at all: a limit still creates one, so the panels show "managed"
        self.assertEqual(perm.narrow_ai(None, "bob", self.paths, groups=[])["ai"]["mode"], "local")
        # a role can never switch something on that the organisation switched off
        off = {"managed": True, "ai": {"allow_cloud_providers": False}}
        self.assertFalse(perm.narrow_ai(off, "alice", self.paths, groups=[])["ai"]["allow_cloud_providers"])

    def test_cli_show_mine_allowed_json(self):
        out = []
        self.assertEqual(perm.cli(["show", "--user", "bob", "--json"], self.paths, out.append), 0)
        d = json.loads(out[0])
        self.assertTrue(d["managed"])
        self.assertEqual(d["effective"]["role"], "user")
        self.assertEqual(d["model"]["groups"]["admin"], "Obuntu Admins")
        out.clear()
        self.assertEqual(perm.cli(["mine", "--user", "hank"], self.paths, out.append), 0)
        self.assertIn("Role: Helpdesk", out[0])
        self.assertEqual(perm.cli(["bogus"], self.paths, lambda *_: None), 2)

    def test_cli_apply_goes_through_obuntu_policy(self):
        calls = []
        perm.cli(["apply", "--dry-run"], self.paths, lambda *_: None, call=lambda a: calls.append(a) or 0)
        self.assertEqual(calls, [["obuntu-policy", "apply", "--dry-run"]])


@unittest.skipIf(__import__("os").getuid() < 1000, "needs an ordinary user")
class HookTests(unittest.TestCase):
    """The Obuntu tools that read the table: AI loader and the screen-share picker."""

    def setUp(self):
        import os
        self.tmp = tempfile.TemporaryDirectory()
        self.old = os.environ.get("OBUNTU_POLICY_ROOT")
        os.environ["OBUNTU_POLICY_ROOT"] = self.tmp.name
        # the person running the tests is nobody in the policy: the "user" role
        op.atomic_write(op.Paths(self.tmp.name).p(perm.EFFECTIVE), perm.effective_doc(model(), "Example Ltd", 4))

    def tearDown(self):
        import os
        if self.old is None:
            os.environ.pop("OBUNTU_POLICY_ROOT", None)
        else:
            os.environ["OBUNTU_POLICY_ROOT"] = self.old
        self.tmp.cleanup()

    def test_ai_loader_narrows_for_the_signed_in_role(self):
        from ai import providers
        ai_json = pathlib.Path(self.tmp.name) / "ai.json"
        ai_json.write_text(json.dumps({"managed": True, "org": "Example Ltd", "ai": {"mode": "hybrid"}}))
        old = providers.MANAGED_AI_PATH
        providers.MANAGED_AI_PATH = ai_json
        try:
            m = providers.load_managed()
        finally:
            providers.MANAGED_AI_PATH = old
        self.assertEqual(m["ai"]["mode"], "local")
        pol = providers.apply_managed({"ai": {}, "computer": {}}, m)
        self.assertIn("ai.mode", pol["managed"]["keys"])         # panels show it as managed by the organisation

    def test_share_picker_refuses_for_a_role_that_may_not_share(self):
        import importlib.machinery
        import importlib.util
        path = HERE.parents[2] / "bin/obuntu-share-picker"
        loader = importlib.machinery.SourceFileLoader("obuntu_share_picker_perm", str(path))
        spec = importlib.util.spec_from_loader(loader.name, loader)
        mod = importlib.util.module_from_spec(spec)
        loader.exec_module(mod)
        self.assertTrue(mod.role_blocks_sharing())
        mod.requesting_app = lambda: "org.example.App"
        self.assertEqual(mod.pick([], {}), 1)


class KernelMediaAclTests(pt.Base):
    """Per-user / per-role kernel POSIX ACL enforcement for camera and microphone devices."""

    def _setup_fake_devices(self, base: pathlib.Path):
        dev = base / "dev"
        (dev / "snd").mkdir(parents=True)
        cam = dev / "video0"
        mic = dev / "snd" / "pcmC0D0c"
        spk = dev / "snd" / "pcmC0D0p"
        cam.write_bytes(b"")
        mic.write_bytes(b"")
        spk.write_bytes(b"")
        cam.chmod(0o600)
        mic.chmod(0o600)
        spk.chmod(0o600)
        return dev, cam, mic, spk

    def _write_seat(self, seats: pathlib.Path, active_uid: int | None):
        seats.mkdir(parents=True, exist_ok=True)
        body = "IS_SEAT0=1\n" + (f"ACTIVE_UID={active_uid}\n" if active_uid is not None else "")
        (seats / "seat0").write_text(body)

    def test_sync_media_acls_per_role_and_path_validation(self):
        sec = {**SECTION, "roles": {
            "admin": {"camera": True, "microphone": True},
            "helpdesk": {"camera": False, "microphone": True},
            "user": {"camera": False, "microphone": False},
        }}
        op.atomic_write(self.paths.p(perm.EFFECTIVE), perm.effective_doc(perm.normalise(sec), "Example Ltd", 1))
        dev, cam, mic, spk = self._setup_fake_devices(self.root)
        seats = self.root / "seats"
        uid_map = {1000: "alice", 1001: "hank", 1002: "bob"}
        grp_map = {"alice": [], "hank": ["CORP\\Obuntu Helpdesk"], "bob": ["Domain Users"]}

        # Active seat user: alice (admin) -> gets both camera & microphone
        self._write_seat(seats, 1000)
        runner = FakeRunner()
        res = perm.sync_media_acls(self.paths, seats_dir=seats, dev_root=dev,
                                   udev_data_dir=self.root / "no-udev", runner=runner,
                                   uid_to_name=uid_map.get, groups_for=grp_map.get, setfacl_path="setfacl")
        self.assertEqual(res["errors"], [])
        self.assertIn(["setfacl", "-m", "u:1000:rw", str(cam)], runner.calls)
        self.assertIn(["setfacl", "-m", "u:1000:rw", str(mic)], runner.calls)
        self.assertFalse(any(str(spk) in c for c in runner.calls), "playback device must never be touched")

        # Seat switches to hank (helpdesk) -> camera stripped only (no grant), microphone granted
        self._write_seat(seats, 1001)
        runner = FakeRunner()
        res = perm.sync_media_acls(self.paths, seats_dir=seats, dev_root=dev,
                                   udev_data_dir=self.root / "no-udev", runner=runner,
                                   uid_to_name=uid_map.get, groups_for=grp_map.get, setfacl_path="setfacl")
        self.assertEqual(res["errors"], [])
        self.assertIn(["setfacl", "-b", str(cam)], runner.calls)
        self.assertFalse(any(c[1] == "-m" and c[-1] == str(cam) for c in runner.calls))
        self.assertIn(["setfacl", "-m", "u:1001:rw", str(mic)], runner.calls)

        # Seat switches to bob (user) -> neither camera nor microphone granted
        self._write_seat(seats, 1002)
        runner = FakeRunner()
        res = perm.sync_media_acls(self.paths, seats_dir=seats, dev_root=dev,
                                   udev_data_dir=self.root / "no-udev", runner=runner,
                                   uid_to_name=uid_map.get, groups_for=grp_map.get, setfacl_path="setfacl")
        self.assertEqual(res["errors"], [])
        self.assertFalse(any(c[1] == "-m" for c in runner.calls))

        # Traversal / playback / symlink paths must be refused
        sym = dev / "video9"
        sym.symlink_to(cam)
        for bad_dev, kind in ((str(spk), "microphone"), (str(sym), "camera"), (str(dev / "../etc/passwd"), "camera")):
            r_bad = perm.sync_media_acls(self.paths, device=bad_dev, kind=kind, seats_dir=seats, dev_root=dev,
                                         udev_data_dir=self.root / "no-udev", runner=FakeRunner(),
                                         uid_to_name=uid_map.get, groups_for=grp_map.get, setfacl_path="setfacl")
            self.assertTrue(r_bad["errors"], f"expected refusal for {bad_dev}")

    @unittest.skipUnless(shutil.which("setfacl") and shutil.which("getfacl"), "setfacl/getfacl not installed")
    def test_real_kernel_posix_acl_roundtrip(self):
        import os
        me = os.getuid()
        sec = {**SECTION, "members": {"admin": ["me_admin"], "helpdesk": []},
               "roles": {"admin": {"camera": True}, "user": {"camera": False}}}
        op.atomic_write(self.paths.p(perm.EFFECTIVE), perm.effective_doc(perm.normalise(sec), "Example Ltd", 2))
        dev, cam, _, _ = self._setup_fake_devices(self.root)
        seats = self.root / "seats"
        self._write_seat(seats, me)

        # Allowed active seat user -> real POSIX ACL grants u:<uid>:rw-
        r1 = perm.sync_media_acls(self.paths, device=str(cam), kind="camera", seats_dir=seats, dev_root=dev,
                                  udev_data_dir=self.root / "no-udev",
                                  uid_to_name=lambda u: "me_admin" if u == me else None,
                                  groups_for=lambda _u: [])
        self.assertEqual(r1["errors"], [], r1)
        acl1 = subprocess.check_output(["getfacl", "-n", "-p", str(cam)], text=True)
        self.assertIn(f"user:{me}:rw-", acl1)

        # Denied active seat user -> real POSIX ACL stripped cleanly back to 0600
        r2 = perm.sync_media_acls(self.paths, device=str(cam), kind="camera", seats_dir=seats, dev_root=dev,
                                  udev_data_dir=self.root / "no-udev",
                                  uid_to_name=lambda u: "ordinary_user" if u == me else None,
                                  groups_for=lambda _u: [])
        self.assertEqual(r2["errors"], [], r2)
        acl2 = subprocess.check_output(["getfacl", "-n", "-p", str(cam)], text=True)
        self.assertNotIn(f"user:{me}:", acl2)


if __name__ == "__main__":
    unittest.main()
