"""Unit tests for the agent layer switch (system/agent_layer.py) and its shipped files.
A fake runner stands in for systemctl/gsettings/udevadm; HOME is a temp dir. Nothing is enabled.

    cd overlay/usr/local/lib/obuntu && python3 -m unittest -q system.agent_layer_tests
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import configparser
import os
import pathlib
import tempfile
import unittest
from unittest import mock

from system import agent_layer as al

OVERLAY = pathlib.Path(__file__).resolve().parents[5]


class FakeSys:
    """systemctl --user + gsettings, remembered in memory."""

    def __init__(self, gs: str | None = "false", start_ok: bool = True) -> None:
        self.gs = gs
        self.start_ok = start_ok
        self.enabled = False
        self.env: dict[str, str] = {}
        self.calls: list[list[str]] = []

    def __call__(self, argv: list[str]) -> tuple[int, str]:
        self.calls.append(argv)
        if argv[0] == "gsettings":
            if self.gs is None:
                return 127, "gsettings not installed"
            if argv[1] == "get":
                return 0, self.gs + "\n"
            self.gs = argv[4]
            return 0, ""
        if argv[:2] == ["systemctl", "--user"]:
            verb = argv[2]
            if verb == "enable":
                if not self.start_ok:
                    return 1, "Unit obuntu-agentd.service not found."
                self.enabled = True
                return 0, ""
            if verb == "disable":
                self.enabled = False
                return 0, ""
            if verb == "is-enabled":
                return (0, "enabled\n") if self.enabled else (1, "disabled\n")
            if verb == "is-active":
                return (0, "active\n") if self.enabled else (3, "inactive\n")
            if verb == "set-environment":
                self.env.update(a.split("=", 1) for a in argv[3:])
                return 0, ""
            if verb == "unset-environment":
                for k in argv[3:]:
                    self.env.pop(k, None)
                return 0, ""
        return 0, ""


class LayerTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = pathlib.Path(self.tmp.name)
        self.sysdata = self.home / "sysdata"
        (self.sysdata / "applications").mkdir(parents=True)
        self.env = mock.patch.dict(os.environ, {"XDG_CONFIG_HOME": "", "XDG_STATE_HOME": "", "XDG_DATA_HOME": "",
                                                "XDG_DATA_DIRS": str(self.sysdata)})
        self.env.start()

    def tearDown(self):
        self.env.stop()
        self.tmp.cleanup()

    def layer(self, fs: FakeSys, policy: dict | None = None) -> al.Layer:
        return al.Layer(runner=fs, home=self.home, policy=lambda: policy or {}, daemon_status=lambda: None)

    def test_off_by_default(self):
        st = self.layer(FakeSys()).status()
        self.assertFalse(st["on"])
        self.assertEqual(st["daemon_active"], "inactive")
        self.assertIsNone(st["env_file"])

    def test_on_then_off_restores_everything(self):
        fs = FakeSys(gs="false")
        L = self.layer(fs)
        ok, msgs = L.on()
        self.assertTrue(ok, msgs)
        self.assertTrue(fs.enabled)
        self.assertEqual(fs.gs, "true")
        body = L.env_file.read_text()
        self.assertTrue(body.startswith(al.MARK))
        self.assertIn("QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1", body)
        self.assertEqual(L.env_file.stat().st_mode & 0o777, 0o644)
        self.assertEqual(fs.env, al.ENV)
        self.assertTrue(L.status()["on"])
        ok, _ = L.on()                       # idempotent: the saved "before" value stays "false"
        self.assertTrue(ok)
        self.assertEqual(L.state()["saved"]["toolkit_accessibility"], "false")
        ok, msgs = L.off()
        self.assertTrue(ok, msgs)
        self.assertFalse(fs.enabled)
        self.assertEqual(fs.gs, "false")
        self.assertFalse(L.env_file.exists())
        self.assertEqual(fs.env, {})
        self.assertFalse(L.status()["on"])

    def test_chromium_launchers_get_page_accessibility_and_off_removes_only_ours(self):
        (self.sysdata / "applications" / "brave-browser.desktop").write_text(
            "[Desktop Entry]\nName=Brave\nExec=/usr/bin/brave-browser-stable %U\n[Desktop Action new-private-window]\n"
            "Exec=/usr/bin/brave-browser-stable --incognito\n")
        user_apps = self.home / ".local/share/applications"
        user_apps.mkdir(parents=True)
        (user_apps / "chromium.desktop").write_text("[Desktop Entry]\nExec=my-own-chromium\n")   # the person's own
        (self.sysdata / "applications" / "chromium.desktop").write_text("[Desktop Entry]\nExec=chromium %U\n")
        L = self.layer(FakeSys(gs="false"))
        ok, msgs = L.on()
        self.assertTrue(ok, msgs)
        body = (user_apps / "brave-browser.desktop").read_text()
        self.assertTrue(body.startswith(al.DESKTOP_MARK))
        self.assertIn("Exec=env ACCESSIBILITY_ENABLED=1 /usr/bin/brave-browser-stable --force-renderer-accessibility %U", body)
        self.assertIn("Exec=env ACCESSIBILITY_ENABLED=1 /usr/bin/brave-browser-stable --force-renderer-accessibility --incognito", body)
        self.assertEqual((user_apps / "chromium.desktop").read_text(), "[Desktop Entry]\nExec=my-own-chromium\n")
        self.assertEqual(L.status()["browser_overrides"], ["brave-browser.desktop"])
        L.on()   # idempotent: the flag is not added twice
        self.assertEqual((user_apps / "brave-browser.desktop").read_text().count("accessibility --force-renderer"), 0)
        self.assertEqual(sum(ln.count("--force-renderer-accessibility") for ln in (user_apps / "brave-browser.desktop").read_text().splitlines() if ln.startswith("Exec=")), 2)
        ok, _ = L.off()
        self.assertTrue(ok)
        self.assertFalse((user_apps / "brave-browser.desktop").exists())
        self.assertTrue((user_apps / "chromium.desktop").exists())

    def test_leaves_preexisting_settings_alone(self):
        fs = FakeSys(gs="true")
        L = self.layer(fs)
        L.env_file.parent.mkdir(parents=True)
        L.env_file.write_text("MY_VAR=1\n")
        L.on()
        self.assertEqual(L.env_file.read_text(), "MY_VAR=1\n")
        L.off()
        self.assertEqual(fs.gs, "true")                         # was on before: stays on
        self.assertEqual(L.env_file.read_text(), "MY_VAR=1\n")  # not ours: never removed

    def test_policy_blocks_on(self):
        fs = FakeSys()
        for pol in ({"enabled": False}, {"agent_layer": False}):
            ok, msgs = self.layer(fs, pol).on()
            self.assertFalse(ok)
            self.assertIn("ai-policy.toml", msgs[0])
        self.assertFalse(fs.enabled)
        self.assertFalse(any(c[0] == "gsettings" and c[1] == "set" for c in fs.calls))

    def test_failed_start_can_still_be_undone(self):
        fs = FakeSys(gs="false", start_ok=False)
        L = self.layer(fs)
        ok, msgs = L.on()
        self.assertFalse(ok)
        self.assertIn("could not start", msgs[-1])
        L.off()
        self.assertEqual(fs.gs, "false")
        self.assertFalse(L.env_file.exists())

    def test_no_gsettings(self):
        fs = FakeSys(gs=None)
        ok, msgs = self.layer(fs).on()
        self.assertTrue(ok)
        self.assertTrue(any("gsettings unavailable" in m for m in msgs))

    def test_uinput_needs_root(self):
        ok, msgs = self.layer(FakeSys()).uinput("on", euid=1000)
        self.assertFalse(ok)
        self.assertIn("sudo", msgs[0])


class ShippedFilesTests(unittest.TestCase):
    def test_udev_rule_is_never_world_writable(self):
        rule = (OVERLAY / "usr/share/obuntu/agent-layer/70-obuntu-agent-uinput.rules").read_text()
        lines = [ln for ln in rule.splitlines() if ln.strip() and not ln.startswith("#")]
        self.assertEqual(len(lines), 1)
        self.assertIn('KERNEL=="uinput"', lines[0])
        self.assertIn("g:obuntu-agent:rw", lines[0])
        self.assertNotIn("MODE", lines[0])
        self.assertNotIn("666", rule)
        self.assertFalse((OVERLAY / "etc/udev/rules.d/70-obuntu-agent-uinput.rules").exists())  # opt-in only

    def _unit(self, name: str) -> configparser.ConfigParser:
        cp = configparser.ConfigParser(strict=False, interpolation=None)
        cp.optionxform = str
        cp.read(OVERLAY / "etc/systemd/user" / name)
        return cp

    def test_slice_weights(self):
        s = self._unit("obuntu-agent.slice")
        self.assertLess(int(s["Slice"]["CPUWeight"]), 100)
        self.assertLess(int(s["Slice"]["IOWeight"]), 100)

    def test_daemon_unit_is_sandboxed_and_not_default_on(self):
        u = self._unit("obuntu-agentd.service")
        self.assertEqual(u["Service"]["Slice"], "obuntu-agent.slice")
        self.assertEqual(u["Service"]["RestrictAddressFamilies"].split(), ["AF_UNIX", "AF_VSOCK"])
        self.assertEqual(u["Service"]["UMask"], "0077")
        # Not shipped enabled: no wants symlink anywhere in the overlay
        wants = list((OVERLAY / "etc/systemd/user").glob("*.wants/obuntu-agentd.service"))
        self.assertEqual(wants, [])


if __name__ == "__main__":
    unittest.main()
