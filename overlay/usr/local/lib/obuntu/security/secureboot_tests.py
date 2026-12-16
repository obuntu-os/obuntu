"""Tests for one-click Secure Boot (security/secureboot.py, bin/obuntu-secureboot).

Never touches the real machine: a fake filesystem root, and a fake command runner that
answers mokutil / dkms / modinfo / openssl from a table and records every call. The CLI
is only run with --dry-run (or with pkexec faked), so no key is made, nothing is signed,
no MOK or EFI variable changes and nothing restarts.
Run: cd overlay/usr/local/lib/obuntu && python3 -m unittest security.secureboot_tests
"""
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401
import importlib.machinery
import importlib.util
import io
import json
import os
import pathlib
import sys
import tempfile
import unittest
from unittest import mock

from security import secureboot as sb

sys.dont_write_bytecode = True     # never leave a __pycache__ next to /usr/local/bin
BIN = pathlib.Path(__file__).resolve().parents[3] / "bin" / "obuntu-secureboot"
DANGEROUS = ("--import", "--delete", "--revoke-import", "--revoke-delete", "reboot", "install", "req")


class Fake:
    """Command table: first matching argv prefix wins. Records calls."""

    def __init__(self, table):
        self.table = table
        self.calls = []

    def __call__(self, argv, input=None):
        self.calls.append((list(argv), input))
        joined = " ".join(argv)
        for prefix, res in self.table:
            if joined.startswith(prefix):
                return res(argv, input) if callable(res) else res
        return (1, "", f"fake: no answer for {joined}")


def machine(root, *, uefi=True, sb_on=False, key="missing", nvidia="dkms", dkms=("nvidia/550.1", "v4l2loopback/0.13"),
            signed=()):
    """A fake computer. key: missing | new | pending | enrolled | delete-pending"""
    if uefi:
        (root / "sys/firmware/efi").mkdir(parents=True)
    if key != "missing":
        (root / sb.MOK_DIR.lstrip("/")).mkdir(parents=True)
        (root / sb.MOK_DER.lstrip("/")).write_bytes(b"der")
        (root / sb.MOK_PRIV.lstrip("/")).write_bytes(b"priv")
    test_key = {"new": "MOK.der is not enrolled", "pending": "MOK.der is already in the enrollment request",
                "enrolled": "MOK.der is already enrolled", "delete-pending": "MOK.der is already enrolled"}.get(key, "")
    status = "\n".join(f"{d}, 6.17.0-8-generic, x86_64: installed" for d in dkms)

    def signer(argv, _):
        name = argv[-1]
        return (0, ("Obuntu module signing key\n" if name in signed else "\n"), "")

    def filename(argv, _):
        if nvidia == "none":
            return (1, "", "modinfo: ERROR: Module nvidia not found.")
        path = "/lib/modules/6.17.0-8-generic/updates/dkms/nvidia.ko.zst" if nvidia == "dkms" \
            else "/lib/modules/6.17.0-8-generic/kernel/nvidia-580/nvidia.ko"
        return (0, path + "\n", "")

    return Fake([
        ("mokutil --sb-state", (0, "SecureBoot enabled\n" if sb_on else "SecureBoot disabled\n", "")),
        ("mokutil --test-key", (0, test_key + "\n", "")),
        ("mokutil --list-delete", (0, ("SHA1 Fingerprint: aa:bb:cc\n" if key == "delete-pending" else ""), "")),
        ("openssl x509", (0, "SHA1 Fingerprint=AA:BB:CC\n", "")),
        ("openssl passwd -6 -stdin", lambda a, i: (0, "$6$salt$" + "x" * 86 + "\n", "") if i and i.strip().isdigit() else (1, "", "bad")),
        ("dkms status", (0, status + "\n", "")),
        ("modinfo -k 6.17.0-8-generic -F filename nvidia", filename),
        ("modinfo -k 6.17.0-8-generic -F signer nvidia",
         lambda a, i: (0, "Canonical Ltd. Kernel Module Signing\n", "") if nvidia == "ubuntu" else signer(a, i)),
        ("modinfo", signer),
        ("mokutil --import", (0, "", "")),
        ("mokutil --delete", (0, "", "")),
        ("install -d", (0, "", "")),
        ("openssl req", (0, "", "")),
        ("chmod", (0, "", "")),
        ("dkms install", (0, "", "")),
    ])


class SecureBootTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.tmp.name) / "root"
        self.root.mkdir()
        self.state = pathlib.Path(self.tmp.name) / "state"
        self.env_patch = mock.patch.dict(os.environ, {"XDG_STATE_HOME": str(self.state),
                                                      "XDG_RUNTIME_DIR": str(pathlib.Path(self.tmp.name)),
                                                      "WAYLAND_DISPLAY": ""})
        self.env_patch.start()

    def tearDown(self):
        self.env_patch.stop()
        self.tmp.cleanup()

    def env(self, **kw):
        self.fake = machine(self.root, **kw)
        return sb.Env(root=self.root, runner=self.fake, kernel="6.17.0-8-generic")

    def st(self, mine=None, **kw):
        e = self.env(**kw)
        return sb.status(sb.gather(e), mine), e

    def checks(self, st):
        return {c["id"]: c["status"] for c in st["checks"]}

    # ---------------------------------------------------------------- status
    def test_fresh_machine_is_off_with_one_action(self):
        st, _ = self.st()
        self.assertEqual((st["state"], st["step"], st["action"]), ("off", "check", "setup"))
        self.assertEqual(self.checks(st), {"firmware": "todo", "mok": "todo", "nvidia": "todo", "dkms": "todo"})
        self.assertEqual(st["code"], "")

    def test_legacy_bios_cannot_set_up(self):
        st, _ = self.st(uefi=False)
        self.assertEqual((st["state"], st["action"]), ("off", ""))
        self.assertEqual(self.checks(st)["firmware"], "fail")

    def test_pending_shows_restart_with_the_code(self):
        st, _ = self.st(mine={"code": "12345678"}, key="pending")
        self.assertEqual((st["state"], st["step"], st["action"], st["code"]), ("restart", "restart", "restart", "12345678"))
        self.assertEqual(self.checks(st)["mok"], "restart")

    def test_enrolled_and_signed_and_on(self):
        st, _ = self.st(key="enrolled", sb_on=True, signed=("nvidia", "v4l2loopback"))
        self.assertEqual((st["state"], st["step"], st["action"]), ("on", "done", "remove"))
        self.assertEqual(set(self.checks(st).values()), {"ok"})
        self.assertEqual(st["code"], "")                 # never shown once enrolled

    def test_enrolled_but_secure_boot_off_in_firmware(self):
        st, _ = self.st(key="enrolled", sb_on=False, signed=("nvidia", "v4l2loopback"))
        self.assertEqual((st["state"], st["step"], st["action"]), ("off", "restart", "firmware"))

    def test_ubuntu_signed_nvidia_and_no_dkms_needs_no_key(self):
        st, _ = self.st(nvidia="ubuntu", dkms=())
        c = self.checks(st)
        self.assertEqual((c["nvidia"], c["dkms"], c["mok"]), ("ok", "na", "na"))
        # nothing to sign: the only step left is switching Secure Boot on in the firmware
        self.assertEqual((st["state"], st["step"], st["action"]), ("off", "restart", "firmware"))

    def test_everything_ubuntu_signed_and_on(self):
        st, _ = self.st(nvidia="ubuntu", dkms=(), sb_on=True)
        self.assertEqual((st["state"], st["action"]), ("on", ""))

    def test_no_nvidia(self):
        st, _ = self.st(nvidia="none", dkms=("v4l2loopback/0.13",))
        self.assertEqual(self.checks(st)["nvidia"], "na")

    def test_removal_pending(self):
        st, _ = self.st(mine={"code": "87654321"}, key="delete-pending", sb_on=True, signed=("nvidia", "v4l2loopback"))
        self.assertEqual((st["state"], st["removing"], st["code"]), ("restart", True, "87654321"))

    # ---------------------------------------------------------------- plan
    def test_plan_makes_key_configures_dkms_signs_and_imports_once(self):
        e = self.env()
        steps = sb.plan_setup(sb.gather(e), "/run/user/1000/obuntu/sb-hash")
        runs = [" ".join(s["argv"]) for s in steps if "argv" in s]
        self.assertTrue(any(r.startswith("openssl req") and sb.MOK_PRIV in r for r in runs))
        self.assertTrue(any("dkms install --force -m nvidia -v 550.1 -k 6.17.0-8-generic" == r for r in runs))
        self.assertTrue(any("-m v4l2loopback" in r for r in runs))
        self.assertEqual(sum(r.startswith("mokutil --import") for r in runs), 1)
        self.assertTrue(any(s.get("write", ("",))[0] == sb.DKMS_CONF for s in steps))
        self.assertFalse(any("reboot" in r for r in runs))
        # the code is in a hash file, never on a command line
        self.assertIn("--hash-file /run/user/1000/obuntu/sb-hash", runs[-1])

    def test_plan_reuses_existing_key(self):
        e = self.env(key="new")
        runs = [" ".join(s["argv"]) for s in sb.plan_setup(sb.gather(e), "h") if "argv" in s]
        self.assertFalse(any(r.startswith("openssl req") for r in runs))
        self.assertTrue(any(r.startswith("mokutil --import") for r in runs))

    def test_plan_when_already_enrolled_only_signs(self):
        e = self.env(key="enrolled")
        runs = [" ".join(s["argv"]) for s in sb.plan_setup(sb.gather(e), "h") if "argv" in s]
        self.assertFalse(any(r.startswith("mokutil") for r in runs))

    def test_apply_runs_in_a_fake_root_and_reports_progress(self):
        e = self.env()
        lines = []
        ok, why = sb.apply(e, sb.plan_setup(sb.gather(e), "h"), out=lines.append)
        self.assertTrue(ok, why)
        self.assertTrue(lines[0].startswith("0% ") and lines[-1].startswith("100% "))
        conf = (self.root / sb.DKMS_CONF.lstrip("/")).read_text()
        self.assertIn(sb.MOK_PRIV, conf)

    def test_apply_stops_on_failure_in_plain_words(self):
        e = self.env()
        self.fake.table.insert(0, ("dkms install", (10, "", "Error! Bad return status for module build")))
        ok, why = sb.apply(e, sb.plan_setup(sb.gather(e), "h"), out=lambda s: None)
        self.assertFalse(ok)
        self.assertIn("Sign the nvidia driver didn't work", why)

    def test_code_is_digits_and_hashed_via_stdin(self):
        e = self.env()
        code = sb.new_code()
        self.assertTrue(code.isdigit() and len(code) == sb.CODE_DIGITS)
        h = sb.hash_code(e, code)
        self.assertTrue(h.startswith("$6$"))
        argv, stdin = self.fake.calls[-1]
        self.assertNotIn(code, " ".join(argv))
        self.assertEqual(stdin.strip(), code)

    def test_code_file_is_private(self):
        sb.remember_code("12345678", "enroll")
        self.assertEqual(sb.state_path().stat().st_mode & 0o777, 0o600)
        self.assertEqual(sb.mine_load()["code"], "12345678")

    # ---------------------------------------------------------------- CLI (dry run / fakes only)
    def cli(self, *argv):
        loader = importlib.machinery.SourceFileLoader("obuntu_secureboot_under_test", str(BIN))
        spec = importlib.util.spec_from_loader(loader.name, loader)
        m = importlib.util.module_from_spec(spec)
        loader.exec_module(m)
        m.ENV = sb.Env(root=self.root, runner=self.fake, kernel="6.17.0-8-generic")
        out = io.StringIO()
        with mock.patch.object(sys, "argv", ["obuntu-secureboot", *argv]), mock.patch.object(sys, "stdout", out), \
                mock.patch("subprocess.call", side_effect=AssertionError("must not run anything")) as call:
            rc = m.main()
        return rc, out.getvalue(), call

    def test_cli_dry_run_changes_nothing(self):
        self.env()
        rc, out, call = self.cli("setup", "--dry-run")
        self.assertEqual(rc, 0)
        plan = json.loads(out)
        self.assertTrue(plan["dry_run"])
        self.assertEqual((plan["password_prompts"], plan["restarts"]), (1, False))
        self.assertTrue(any(s.get("run", "").startswith("mokutil --import") for s in plan["steps"]))
        call.assert_not_called()
        ran = [" ".join(a) for a, _ in self.fake.calls]
        self.assertFalse([r for r in ran if any(d in r.split() for d in DANGEROUS)], ran)
        self.assertFalse((self.root / sb.DKMS_CONF.lstrip("/")).exists())

    def test_cli_root_steps_refuse_without_root(self):
        self.env()
        if os.geteuid() == 0:
            self.skipTest("running as root")
        rc, _, call = self.cli("root-setup", "--hash-file", "x")
        self.assertEqual(rc, 2)
        call.assert_not_called()

    def test_cli_status_json(self):
        self.env(key="pending")
        sb.remember_code("11223344", "enroll")
        rc, out, _ = self.cli("status", "--json")
        st = json.loads(out)
        self.assertEqual((rc, st["state"], st["code"]), (0, "restart", "11223344"))

    def test_cli_status_forgets_spent_code(self):
        self.env(key="enrolled", sb_on=True, signed=("nvidia", "v4l2loopback"))
        sb.remember_code("11223344", "enroll")
        self.cli("status", "--json")
        self.assertNotIn("code", sb.mine_load())

    def test_cli_setup_uses_one_pkexec_and_remembers_the_code(self):
        self.env()
        loader = importlib.machinery.SourceFileLoader("obuntu_secureboot_under_test2", str(BIN))
        spec = importlib.util.spec_from_loader(loader.name, loader)
        m = importlib.util.module_from_spec(spec)
        loader.exec_module(m)
        m.ENV = sb.Env(root=self.root, runner=self.fake, kernel="6.17.0-8-generic")
        seen = []

        def fake_call(argv):
            seen.append(argv)
            hf = argv[argv.index("--hash-file") + 1]
            self.assertTrue(pathlib.Path(hf).read_text().startswith("$6$"))
            return 0
        with mock.patch.object(sys, "argv", ["obuntu-secureboot", "setup"]), mock.patch.object(sys, "stdout", io.StringIO()), \
                mock.patch("subprocess.call", side_effect=fake_call):
            rc = m.main()
        self.assertEqual(rc, 0)
        self.assertEqual(len(seen), 1)
        self.assertEqual(seen[0][:3], ["pkexec", m.SELF, "root-setup"])
        self.assertFalse(pathlib.Path(seen[0][-1]).exists())        # hash file removed
        code = sb.mine_load()["code"]
        self.assertTrue(code.isdigit() and len(code) == 8)
        self.assertNotIn(code, " ".join(seen[0]))

    # ---------------------------------------------------------------- firmware switch from Linux
    def fw(self, admin=False, pending=False, current="Disabled"):
        d = self.root / "sys/class/firmware-attributes/dell-wmi-sysman"
        a = d / "attributes"
        (a / "SecureBoot").mkdir(parents=True, exist_ok=True)
        (a / "SecureBoot/possible_values").write_text("Disabled;Enabled;\n")
        (a / "SecureBoot/current_value").write_text(current + "\n")
        (a / "SecureBootMode").mkdir(exist_ok=True)
        (a / "SecureBootMode/possible_values").write_text("DeployedMode;AuditMode;\n")
        (a / "SecureBootMode/current_value").write_text("AuditMode\n")
        (a / "pending_reboot").write_text("1\n" if pending else "0\n")
        (d / "authentication/Admin").mkdir(parents=True, exist_ok=True)
        (d / "authentication/Admin/is_enabled").write_text("1\n" if admin else "0\n")
        return a

    def test_firmware_switch_offers_enable_instead_of_menus(self):
        self.fw()
        st, e = self.st(nvidia="ubuntu", dkms=())
        self.assertEqual((st["state"], st["action"]), ("off", "enable"))
        self.assertTrue(st["firmware_switch"])
        steps = sb.plan_enable(sb.gather(e))
        self.assertEqual([s["sysfs"][1] for s in steps], ["DeployedMode", "Enabled"])

    def test_enable_writes_the_firmware_attributes_then_asks_for_a_restart(self):
        a = self.fw()
        e = self.env(nvidia="ubuntu", dkms=())
        ok, why = sb.apply(e, sb.plan_enable(sb.gather(e)), out=lambda _s: None)
        self.assertTrue(ok, why)
        self.assertEqual((a / "SecureBoot/current_value").read_text(), "Enabled")
        self.assertEqual((a / "SecureBootMode/current_value").read_text(), "DeployedMode")
        st = sb.status(sb.gather(e))
        self.assertEqual((st["state"], st["action"]), ("restart", "restart"))
        self.assertTrue(st["fw_pending"])
        self.assertEqual(st["code"], "")              # no blue screen, nothing to type

    def test_bios_admin_password_falls_back_to_the_firmware_menus(self):
        self.fw(admin=True)
        st, e = self.st(nvidia="ubuntu", dkms=())
        self.assertEqual(st["action"], "firmware")
        self.assertEqual(sb.plan_enable(sb.gather(e)), [])

    def test_drivers_needing_a_key_still_set_up_first(self):
        self.fw()
        st, _ = self.st()                             # DKMS drivers: the key comes before the switch
        self.assertEqual(st["action"], "setup")

    def test_no_firmware_interface_keeps_the_old_path(self):
        st, _ = self.st(nvidia="ubuntu", dkms=())
        self.assertEqual(st["action"], "firmware")
        self.assertFalse(st["firmware_switch"])


if __name__ == "__main__":
    unittest.main()
