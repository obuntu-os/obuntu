"""Regression tests ensuring Super+Space menu actions use native Quickshell UI.

Verifies with hermetic mocks (fake qs, obuntu-form, obuntu-task, and fail-fast
sentinels for obuntu-launch, ghostty, foot, and fuzzel) that non-install /
non-update menu actions never pop raw terminals or legacy fuzzel popups when
Quickshell is running, while keeping graceful fallbacks when no shell is running.

Run: cd overlay/usr/local/lib/obuntu && python3 -m unittest -v desktop.menu_gui_tests
"""
from __future__ import annotations

import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402

_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import json
import os
import pathlib
import shlex
import stat
import subprocess
import tempfile
import unittest

LIB_DIR = pathlib.Path(__file__).resolve().parents[1]
OVERLAY_USR_LOCAL = LIB_DIR.parents[1]
BIN_DIR = OVERLAY_USR_LOCAL / "bin"
COMMON_SH = LIB_DIR / "sh" / "common.sh"
SHARE_OBUNTU = OVERLAY_USR_LOCAL.parent / "share" / "obuntu"
MENU_JSON = SHARE_OBUNTU / "menu" / "obuntu-menu.json"
DEFAULT_AI_POLICY = OVERLAY_USR_LOCAL.parents[1] / "etc" / "obuntu" / "ai-policy.toml"


def _make_exec(path: pathlib.Path, content: str) -> pathlib.Path:
    path.write_text(content, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    return path


class _HermeticGuiTestCase(unittest.TestCase):
    """Base test case providing sandboxed scripts and fail-fast sentinels."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="obuntu-menu-gui-test-")
        self.root = pathlib.Path(self.tmp.name)
        self.home = self.root / "home"
        self.cfg = self.root / "config"
        self.data = self.root / "data"
        self.run_dir = self.root / "run"
        self.mockbin = self.root / "bin"
        self.scripts_dir = self.root / "scripts"
        for d in (self.home, self.cfg, self.data, self.run_dir, self.mockbin, self.scripts_dir):
            d.mkdir(parents=True, exist_ok=True)
        self.log_file = self.root / "calls.jsonl"
        self.sentinel_file = self.root / "forbidden.log"
        self._install_default_mocks()

    def tearDown(self):
        self.tmp.cleanup()

    def _log_helper(self, tool: str) -> str:
        return (
            f"python3 {shlex.quote(str(self.root / '_log.py'))} "
            f"{shlex.quote(str(self.log_file))} {shlex.quote(tool)} \"$@\"\n"
        )

    def _install_default_mocks(self):
        (self.root / "_log.py").write_text(
            "import json, sys\n"
            "with open(sys.argv[1], 'a', encoding='utf-8') as f:\n"
            "    f.write(json.dumps({'tool': sys.argv[2], 'args': sys.argv[3:]}) + '\\n')\n",
            encoding="utf-8",
        )
        # Fail-fast sentinels: these MUST NOT be invoked when Quickshell is running.
        for forbidden in ("obuntu-launch", "ghostty", "foot", "fuzzel"):
            _make_exec(
                self.mockbin / forbidden,
                "#!/usr/bin/env bash\n"
                + self._log_helper(forbidden)
                + f"echo \"{forbidden} $*\" >> {json.dumps(str(self.sentinel_file))}\n"
                + f"echo \"SENTINEL TRIGGERED: {forbidden} $*\" >&2\n"
                + "exit 99\n",
            )

        # Fake qs (Quickshell IPC): succeeds by default and logs calls.
        self._set_qs(rc=0)
        # Fake obuntu-task: logs and succeeds.
        self._set_obuntu_task(rc=0)
        # Fake obuntu-form: succeeds with empty JSON values by default.
        self._set_obuntu_form(rc=0, stdout='{"ok": true, "values": {}}')
        # Quiet mocks for notify-send / hyprctl / xdg-open / sudo / pkexec
        for tool in ("notify-send", "hyprctl", "xdg-open"):
            _make_exec(self.mockbin / tool, "#!/usr/bin/env bash\n" + self._log_helper(tool) + "exit 0\n")

    def _set_qs(self, rc: int = 0):
        _make_exec(
            self.mockbin / "qs",
            "#!/usr/bin/env bash\n" + self._log_helper("qs") + f"exit {rc}\n",
        )

    def _set_obuntu_task(self, rc: int = 0):
        _make_exec(
            self.mockbin / "obuntu-task",
            "#!/usr/bin/env bash\n" + self._log_helper("obuntu-task") + f"exit {rc}\n",
        )

    def _set_obuntu_form(self, rc: int = 0, stdout: str = '{"ok": true, "values": {}}'):
        _make_exec(
            self.mockbin / "obuntu-form",
            "#!/usr/bin/env bash\n"
            + self._log_helper("obuntu-form")
            + (f"printf '%s\\n' {shlex.quote(stdout)}\n" if stdout else "")
            + f"exit {rc}\n",
        )

    def _allow_tool(self, name: str, stdout: str = "", rc: int = 0):
        _make_exec(
            self.mockbin / name,
            "#!/usr/bin/env bash\n"
            + self._log_helper(name)
            + (f"printf '%s\\n' {shlex.quote(stdout)}\n" if stdout else "")
            + f"exit {rc}\n",
        )

    def _sandbox_bash_script(self, name: str) -> pathlib.Path:
        src = (BIN_DIR / name).read_text(encoding="utf-8")
        src = src.replace("/usr/local/lib/obuntu/sh/common.sh", str(COMMON_SH))
        dst = self.scripts_dir / name
        dst.write_text(src, encoding="utf-8")
        dst.chmod(0o755)
        return dst

    def _env(self, extra: dict[str, str] | None = None, wayland: bool = True) -> dict[str, str]:
        env = {
            "PATH": f"{self.mockbin}:/usr/bin:/bin",
            "HOME": str(self.home),
            "USER": "tester",
            "XDG_CONFIG_HOME": str(self.cfg),
            "XDG_DATA_HOME": str(self.data),
            "XDG_RUNTIME_DIR": str(self.run_dir),
            "LANG": "C.UTF-8",
            "OBUNTU_TESTING": "1",
            "OBUNTU_NO_ASK_AI": "1",
            "OBUNTU_SIGNIN_START_WAIT": "0",
        }
        if wayland:
            env["WAYLAND_DISPLAY"] = "wayland-test"
        if extra:
            env.update(extra)
        return env

    def _calls(self, tool: str | None = None) -> list[dict]:
        if not self.log_file.exists():
            return []
        entries = [json.loads(ln) for ln in self.log_file.read_text(encoding="utf-8").splitlines() if ln.strip()]
        if tool is not None:
            return [e for e in entries if e["tool"] == tool]
        return entries

    def _reset_logs(self):
        self.log_file.unlink(missing_ok=True)
        self.sentinel_file.unlink(missing_ok=True)

    def _assert_no_forbidden(self):
        if self.sentinel_file.exists():
            self.fail(f"Forbidden terminal/fuzzel tool invoked:\n{self.sentinel_file.read_text(encoding='utf-8')}")

    def _run_bash(self, script_name: str, *args: str, extra_env: dict[str, str] | None = None) -> subprocess.CompletedProcess:
        script = self._sandbox_bash_script(script_name)
        return subprocess.run(
            ["bash", str(script), *args],
            stdin=subprocess.DEVNULL,
            env=self._env(extra_env),
            capture_output=True,
            text=True,
            timeout=15,
        )

    def _run_python_bin(self, script_name: str, *args: str, extra_env: dict[str, str] | None = None) -> subprocess.CompletedProcess:
        return subprocess.run(
            [_sys.executable, str(BIN_DIR / script_name), *args],
            stdin=subprocess.DEVNULL,
            env=self._env(extra_env),
            capture_output=True,
            text=True,
            timeout=15,
        )


class ObuntuSecurityGuiTests(_HermeticGuiTestCase):
    """obuntu-security GUI actions must never fall through to raw terminals."""

    def test_firewall_opens_security_panel_and_exits_without_terminal(self):
        r = self._run_bash("obuntu-security", "firewall")
        self.assertEqual(r.returncode, 0, r.stderr)
        self._assert_no_forbidden()
        qs_calls = self._calls("qs")
        self.assertEqual(len(qs_calls), 1)
        self.assertEqual(qs_calls[0]["args"][-5:], ["ipc", "call", "panel", "open", "security"])
        self.assertEqual(self._calls("obuntu-task"), [])

    def test_firewall_falls_back_to_obuntu_task_when_panel_ipc_fails(self):
        self._set_qs(rc=1)
        r = self._run_bash("obuntu-security", "firewall")
        self.assertEqual(r.returncode, 0, r.stderr)
        self._assert_no_forbidden()
        tasks = self._calls("obuntu-task")
        self.assertEqual(len(tasks), 1)
        self.assertEqual(tasks[0]["args"][:2], ["--show", "Firewall"])

    def test_security_report_actions_all_use_obuntu_task(self):
        for act in ("audit", "evidence", "qualys", "fde", "ssh", "apparmor", "sudo", "login", "usb"):
            with self.subTest(action=act):
                self._reset_logs()
                r = self._run_bash("obuntu-security", act)
                self.assertEqual(r.returncode, 0, f"{act} failed: {r.stderr}")
                self._assert_no_forbidden()
                tasks = self._calls("obuntu-task")
                self.assertEqual(len(tasks), 1, f"{act} expected 1 obuntu-task call, got {tasks}")

    def test_security_form_actions_never_fall_through_on_cancel_or_ok(self):
        # Provide fake lsblk & systemd-cryptenroll for tpm
        self._allow_tool("lsblk", stdout="/dev/nvme0n1p3 crypto_LUKS")
        self._allow_tool("systemd-cryptenroll", stdout="/dev/tpmrm0")
        for act in ("docker", "purge-gnome", "tpm"):
            with self.subTest(action=act, outcome="cancel"):
                self._reset_logs()
                self._set_obuntu_form(rc=1, stdout="")
                r = self._run_bash("obuntu-security", act)
                self.assertEqual(r.returncode, 0, r.stderr)
                self._assert_no_forbidden()
                self.assertEqual(self._calls("obuntu-task"), [])

            with self.subTest(action=act, outcome="ok"):
                self._reset_logs()
                self._set_obuntu_form(rc=0, stdout="enroll" if act == "tpm" else '{"ok": true}')
                r = self._run_bash("obuntu-security", act)
                self.assertEqual(r.returncode, 0, r.stderr)
                self._assert_no_forbidden()
                self.assertEqual(len(self._calls("obuntu-task")), 1)


class ObuntuSetupGuiTests(_HermeticGuiTestCase):
    """obuntu-setup GUI actions use obuntu-form / panels with zero terminal fallthrough."""

    def test_profile_ok_and_cancel_never_spawn_terminal(self):
        self._allow_tool("obuntu", stdout="enterprise")
        for rc, out in ((0, '{"ok": true, "values": {"p": "developer"}}'), (1, "")):
            with self.subTest(rc=rc):
                self._reset_logs()
                self._set_obuntu_form(rc=rc, stdout=out)
                r = self._run_bash("obuntu-setup", "profile")
                self.assertEqual(r.returncode, 0, r.stderr)
                self._assert_no_forbidden()
                self.assertEqual(len(self._calls("obuntu-form")), 1)

    def test_wifi_qr_ok_and_cancel_never_spawn_terminal(self):
        self._allow_tool("nmcli", stdout="SSID: OfficeWiFi\nSecurity: WPA2\nPassword: secret")
        self._allow_tool("qrencode", stdout="##QR##")
        for rc, out in ((0, '{"ok": true, "values": {}}'), (1, "")):
            with self.subTest(rc=rc):
                self._reset_logs()
                self._set_obuntu_form(rc=rc, stdout=out)
                r = self._run_bash("obuntu-setup", "wifi-qr")
                self.assertEqual(r.returncode, 0, r.stderr)
                self._assert_no_forbidden()
                self.assertEqual(len(self._calls("obuntu-form")), 1)

    def test_wifi_qr_not_connected_shows_info_and_never_spawns_terminal(self):
        self._allow_tool("nmcli", stdout="", rc=1)
        for rc in (0, 1):
            with self.subTest(rc=rc):
                self._reset_logs()
                self._set_obuntu_form(rc=rc, stdout="")
                r = self._run_bash("obuntu-setup", "wifi-qr")
                self.assertEqual(r.returncode, 0, r.stderr)
                self._assert_no_forbidden()
                self.assertEqual(len(self._calls("obuntu-form")), 1)

    def test_mem_panel_or_form_ok_and_cancel_never_spawn_terminal(self):
        # When Quickshell perf panel is available: opens panel directly.
        r = self._run_bash("obuntu-setup", "mem")
        self.assertEqual(r.returncode, 0, r.stderr)
        self._assert_no_forbidden()
        self.assertEqual(self._calls("qs")[0]["args"][-5:], ["ipc", "call", "panel", "open", "perf"])

        # When panel IPC fails but obuntu-form is available: uses form (no terminal).
        self._set_qs(rc=1)
        self._allow_tool("obuntu-mem", stdout="RAM: 4 GiB / 16 GiB")
        for rc, out, want_task in ((0, '{"ok": true, "values": {}}', 1), (1, "", 0)):
            with self.subTest(rc=rc):
                self._reset_logs()
                self._set_obuntu_form(rc=rc, stdout=out)
                r = self._run_bash("obuntu-setup", "mem")
                self.assertEqual(r.returncode, 0, r.stderr)
                self._assert_no_forbidden()
                self.assertEqual(len(self._calls("obuntu-form")), 1)
                self.assertEqual(len(self._calls("obuntu-task")), want_task)

    def test_dns_select_ok_and_cancel_never_spawn_terminal(self):
        self._allow_tool("nmcli", stdout="HomeWiFi")
        for rc, out, want_task in ((0, '{"ok": true, "values": {"dns": "cloudflare"}}', 1), (1, "", 0)):
            with self.subTest(rc=rc):
                self._reset_logs()
                self._set_obuntu_form(rc=rc, stdout=out)
                r = self._run_bash("obuntu-setup", "dns-select")
                self.assertEqual(r.returncode, 0, r.stderr)
                self._assert_no_forbidden()
                self.assertEqual(len(self._calls("obuntu-form")), 1)
                self.assertEqual(len(self._calls("obuntu-task")), want_task)

    def test_hostname_ok_and_cancel_never_spawn_terminal(self):
        self._allow_tool("hostnamectl", stdout="obuntu-box")
        self._allow_tool("sudo", stdout="")
        for rc, out in ((0, '{"ok": true, "values": {"hn": "obuntu-dev"}}'), (1, "")):
            with self.subTest(rc=rc):
                self._reset_logs()
                self._set_obuntu_form(rc=rc, stdout=out)
                r = self._run_bash("obuntu-setup", "hostname")
                self.assertEqual(r.returncode, 0, r.stderr)
                self._assert_no_forbidden()
                self.assertEqual(len(self._calls("obuntu-form")), 1)

    def test_ai_policy_uses_native_form_and_atomic_task_without_terminal(self):
        pol = self.root / "ai-policy.toml"
        pol.write_text(DEFAULT_AI_POLICY.read_text(encoding="utf-8"), encoding="utf-8")

        # Cancel path
        self._set_obuntu_form(rc=1, stdout="")
        r = self._run_bash("obuntu-setup", "ai-policy", extra_env={"OBUNTU_AI_POLICY_FILE": str(pol)})
        self.assertEqual(r.returncode, 0, r.stderr)
        self._assert_no_forbidden()
        form_calls = self._calls("obuntu-form")
        self.assertEqual(len(form_calls), 1)
        spec = json.loads(form_calls[0]["args"][-1])
        field_ids = {f["id"] for f in spec["fields"]}
        for required in ("mode", "allow_cloud_providers", "allow_subscriptions", "redact_pii", "computer_enabled", "allow_clipboard_read"):
            self.assertIn(required, field_ids)

        # OK path: updates policy via obuntu-task (pkexec) and NEVER opens a terminal
        self._reset_logs()
        vals = {
            "mode": "hybrid",
            "allow_cloud_providers": True,
            "allow_subscriptions": True,
            "redact_pii": True,
            "log_audit_trail": True,
            "computer_enabled": True,
            "require_confirmation": True,
            "allow_cloud_screenshots": False,
            "allow_clipboard_read": True,
            "allow_mcp_control": True,
        }
        self._set_obuntu_form(rc=0, stdout=json.dumps({"ok": True, "values": vals}))
        # Make obuntu-task actually execute the inner command with fake pkexec = direct exec so we verify TOML rendering!
        _make_exec(self.mockbin / "pkexec", "#!/usr/bin/env bash\n\"$@\"\n")
        _make_exec(
            self.mockbin / "obuntu-task",
            "#!/usr/bin/env bash\n" + self._log_helper("obuntu-task") + "bash -c \"$2\"\n",
        )
        r = self._run_bash("obuntu-setup", "ai-policy", extra_env={"OBUNTU_AI_POLICY_FILE": str(pol)})
        self.assertEqual(r.returncode, 0, r.stderr)
        self._assert_no_forbidden()
        tasks = self._calls("obuntu-task")
        self.assertEqual(len(tasks), 1)
        self.assertIn("pkexec", tasks[0]["args"][1])
        updated = pol.read_text(encoding="utf-8")
        self.assertIn('mode = "hybrid"', updated)
        self.assertIn("allow_cloud_providers = true", updated)
        self.assertIn("allow_clipboard_read = true", updated)
        self.assertIn("# Obuntu AI Data Boundary", updated)

    def test_edit_configs_show_form_preview_and_close_without_terminal(self):
        for act in ("edit-hypr", "edit-terminal", "edit-foot"):
            with self.subTest(action=act):
                self._reset_logs()
                self._set_obuntu_form(rc=1, stdout="")
                r = self._run_bash("obuntu-setup", act)
                self.assertEqual(r.returncode, 0, r.stderr)
                self._assert_no_forbidden()
                form_calls = self._calls("obuntu-form")
                self.assertEqual(len(form_calls), 1)
                spec = json.loads(form_calls[0]["args"][-1])
                self.assertEqual(spec["ok"], "Open in editor")


class ObuntuSshGithubGuiTests(_HermeticGuiTestCase):
    """obuntu-ssh-github uses native obuntu_panel_signin on Wayland, not raw terminals."""

    def test_login_uses_panel_signin_on_wayland(self):
        state = self.root / "gh-logged-in"
        _make_exec(
            self.mockbin / "gh",
            "#!/usr/bin/env bash\n"
            + self._log_helper("gh")
            + f"if [[ \"$1 $2\" == 'auth status' ]]; then\n"
            + f"  if [[ -f {json.dumps(str(state))} ]]; then echo 'Logged in (admin:public_key)'; exit 0; fi\n"
            + "  echo 'You are not logged into any GitHub hosts.'; exit 1\n"
            + "fi\n"
            + "echo 'key1'\nexit 0\n",
        )
        # Fake qs records panel signin and simulates successful sign-in by creating state file
        _make_exec(
            self.mockbin / "qs",
            "#!/usr/bin/env bash\n"
            + self._log_helper("qs")
            + f"touch {json.dumps(str(state))}\n"
            + "exit 0\n",
        )
        self._set_obuntu_form(rc=0, stdout="")  # confirm "Sign in"
        r = self._run_bash("obuntu-ssh-github", "list")
        self.assertEqual(r.returncode, 0, r.stderr)
        self._assert_no_forbidden()
        qs_calls = self._calls("qs")
        self.assertEqual(len(qs_calls), 1)
        self.assertEqual(qs_calls[0]["args"][-6:-2], ["ipc", "call", "panel", "signin"])
        self.assertEqual(qs_calls[0]["args"][-2], "GitHub sign-in")

    def test_refresh_uses_panel_signin_on_wayland(self):
        _make_exec(
            self.mockbin / "gh",
            "#!/usr/bin/env bash\n"
            + self._log_helper("gh")
            + "if [[ \"$1 $2\" == 'auth status' ]]; then echo 'Logged in to github.com (gist, repo)'; exit 0; fi\n"
            + "exit 0\n",
        )
        r = self._run_bash("obuntu-ssh-github", "list")
        self.assertEqual(r.returncode, 0, r.stderr)
        self._assert_no_forbidden()
        qs_calls = self._calls("qs")
        self.assertEqual(len(qs_calls), 1)
        self.assertEqual(qs_calls[0]["args"][-6:-2], ["ipc", "call", "panel", "signin"])
        self.assertIn("refresh", qs_calls[0]["args"][-1])

    def test_login_falls_back_to_terminal_when_no_shell(self):
        self._set_qs(rc=1)
        self._allow_tool("obuntu-launch", stdout="", rc=0)
        self._allow_tool("ghostty", stdout="", rc=0)
        state = self.root / "gh-logged-in-fb"
        _make_exec(
            self.mockbin / "gh",
            "#!/usr/bin/env bash\n"
            + self._log_helper("gh")
            + f"if [[ \"$1 $2\" == 'auth status' ]]; then\n"
            + f"  if [[ -f {json.dumps(str(state))} ]]; then echo 'Logged in (admin:public_key)'; exit 0; fi\n"
            + "  exit 1\n"
            + "fi\nexit 0\n",
        )
        _make_exec(
            self.mockbin / "obuntu-launch",
            "#!/usr/bin/env bash\n"
            + self._log_helper("obuntu-launch")
            + f"touch {json.dumps(str(state))}\n"
            + "exit 0\n",
        )
        self._set_obuntu_form(rc=0, stdout="")
        r = self._run_bash("obuntu-ssh-github", "list")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(len(self._calls("obuntu-launch")), 1)


class NativeFormPickersTests(_HermeticGuiTestCase):
    """Cursor, WebApp, Share, AppImage, and Project pickers prefer obuntu-form over fuzzel."""

    def test_cursor_menu_uses_obuntu_form_and_falls_back_on_rc2(self):
        self._set_obuntu_form(rc=0, stdout='{"ok": true, "values": {"mode": "cobalt", "size": "28"}}')
        r = self._run_bash("obuntu-cursor", "menu")
        self.assertEqual(r.returncode, 0, r.stderr)
        self._assert_no_forbidden()
        forms = self._calls("obuntu-form")
        self.assertEqual(len(forms), 1)
        spec = json.loads(forms[0]["args"][-1])
        self.assertEqual([f["id"] for f in spec["fields"]], ["mode", "size"])
        tasks = self._calls("obuntu-task")
        self.assertEqual(len(tasks), 1)
        self.assertIn("obuntu-cursor set cobalt", tasks[0]["args"][1])
        self.assertIn("obuntu-cursor size 28", tasks[0]["args"][1])

        # Cancel does NOT fall back to fuzzel
        self._reset_logs()
        self._set_obuntu_form(rc=1, stdout="")
        r = self._run_bash("obuntu-cursor", "menu")
        self.assertEqual(r.returncode, 0, r.stderr)
        self._assert_no_forbidden()

        # Exit 2 (no shell) falls back cleanly to fuzzel
        self._reset_logs()
        self._set_obuntu_form(rc=2, stdout="")
        self._allow_tool("fuzzel", stdout="", rc=1)
        r = self._run_bash("obuntu-cursor", "menu")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(len(self._calls("fuzzel")), 1)

    def test_webapp_menu_and_remove_use_obuntu_form_and_fall_back_on_rc2(self):
        self._allow_tool("chromium", stdout="", rc=0)
        self._set_obuntu_form(rc=0, stdout="github")
        r = self._run_bash("obuntu-webapp", "menu")
        self.assertEqual(r.returncode, 0, r.stderr)
        self._assert_no_forbidden()
        self.assertEqual(len(self._calls("obuntu-form")), 1)
        self.assertEqual(len(self._calls("chromium")), 1)

        # Cancel does NOT invoke fuzzel
        self._reset_logs()
        self._set_obuntu_form(rc=1, stdout="")
        r = self._run_bash("obuntu-webapp", "menu")
        self.assertEqual(r.returncode, 0, r.stderr)
        self._assert_no_forbidden()

        # Exit 2 falls back to fuzzel
        self._reset_logs()
        self._set_obuntu_form(rc=2, stdout="")
        self._allow_tool("fuzzel", stdout="", rc=1)
        r = self._run_bash("obuntu-webapp", "menu")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(len(self._calls("fuzzel")), 1)

        # Interactive remove uses obuntu-form (choice + confirm), never fuzzel
        self._install_default_mocks()
        self._reset_logs()
        app_dir = self.data / "applications"
        app_dir.mkdir(parents=True, exist_ok=True)
        desk = app_dir / "obuntu-webapp-github.desktop"
        desk.write_text("[Desktop Entry]\nName=GitHub\nExec=obuntu-webapp launch github\n", encoding="utf-8")
        self._set_obuntu_form(rc=0, stdout="obuntu-webapp-github.desktop")
        r = self._run_bash("obuntu-webapp", "remove")
        self.assertEqual(r.returncode, 0, r.stderr)
        self._assert_no_forbidden()
        self.assertFalse(desk.exists())
        self.assertGreaterEqual(len(self._calls("obuntu-form")), 2)

    def test_share_prefers_panel_then_form_and_falls_back_on_rc2(self):
        # 1. Shell running: opens Share panel directly
        r = self._run_bash("obuntu-share")
        self.assertEqual(r.returncode, 0, r.stderr)
        self._assert_no_forbidden()
        self.assertEqual(self._calls("qs")[0]["args"][-5:], ["ipc", "call", "panel", "open", "share"])

        # 2. Panel IPC unavailable, obuntu-form running: uses obuntu-form, never fuzzel
        self._reset_logs()
        self._set_qs(rc=1)
        self._set_obuntu_form(rc=0, stdout="receive")
        r = self._run_bash("obuntu-share")
        self.assertEqual(r.returncode, 0, r.stderr)
        self._assert_no_forbidden()
        self.assertEqual(len(self._calls("obuntu-form")), 1)
        self.assertEqual(len(self._calls("obuntu-task")), 1)

        # 3. Cancel in obuntu-form does NOT invoke fuzzel
        self._reset_logs()
        self._set_obuntu_form(rc=1, stdout="")
        r = self._run_bash("obuntu-share")
        self.assertEqual(r.returncode, 0, r.stderr)
        self._assert_no_forbidden()

        # 4. obuntu-form exit 2 falls back to fuzzel
        self._reset_logs()
        self._set_obuntu_form(rc=2, stdout="")
        self._allow_tool("fuzzel", stdout="", rc=1)
        r = self._run_bash("obuntu-share")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(len(self._calls("fuzzel")), 1)

    def test_appimage_picker_uses_obuntu_form_and_falls_back_on_rc2(self):
        dl = self.home / "Downloads"
        dl.mkdir(parents=True, exist_ok=True)
        fake_ai = dl / "Demo-1.0.AppImage"
        fake_ai.write_bytes(b"#!/bin/sh\n")

        # Cancel in obuntu-form: invokes obuntu-form, never fuzzel
        self._set_obuntu_form(rc=1, stdout="")
        r = self._run_python_bin("obuntu-appimage", "pick-add")
        self.assertEqual(r.returncode, 0, r.stderr)
        self._assert_no_forbidden()
        self.assertEqual(len(self._calls("obuntu-form")), 1)

        # Exit 2: falls back to fuzzel
        self._reset_logs()
        self._set_obuntu_form(rc=2, stdout="")
        self._allow_tool("fuzzel", stdout="", rc=1)
        r = self._run_python_bin("obuntu-appimage", "pick-add")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(len(self._calls("fuzzel")), 1)

    def test_project_picker_uses_obuntu_form_and_falls_back_on_rc2(self):
        repo = self.home / "dev" / "sample-repo"
        (repo / ".git").mkdir(parents=True, exist_ok=True)
        self._allow_tool("git", stdout="main", rc=0)

        # Cancel in obuntu-form: invokes obuntu-form, never fuzzel
        self._set_obuntu_form(rc=1, stdout="")
        r = self._run_python_bin("obuntu-project")
        self.assertEqual(r.returncode, 0, r.stderr)
        self._assert_no_forbidden()
        forms = self._calls("obuntu-form")
        self.assertEqual(len(forms), 1)
        spec = json.loads(forms[0]["args"][-1])
        self.assertEqual(spec["fields"][0]["id"], "repo")

        # Exit 2: falls back to fuzzel
        self._reset_logs()
        self._set_obuntu_form(rc=2, stdout="")
        self._allow_tool("fuzzel", stdout="", rc=1)
        r = self._run_python_bin("obuntu-project")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(len(self._calls("fuzzel")), 1)


class MenuJsonStaticAuditTests(unittest.TestCase):
    """Static audit: no non-install/non-update menu item invokes a raw terminal directly."""

    def test_no_direct_terminal_invocation_in_menu_json(self):
        data = json.loads(MENU_JSON.read_text(encoding="utf-8"))
        forbidden_tokens = ("obuntu-launch terminal", "ghostty", "foot")
        offenders = []
        for mid, menu in data["menus"].items():
            for it in menu.get("items", []):
                cmds = []
                if it.get("action"):
                    cmds.append(it["action"])
                for ch in it.get("choices") or []:
                    if ch.get("cmd"):
                        cmds.append(ch["cmd"])
                for cmd in cmds:
                    if cmd.startswith(("obuntu-install-item ", "obuntu-update")):
                        continue
                    low = cmd.lower()
                    if any(tok in low for tok in forbidden_tokens):
                        offenders.append((mid, it.get("id"), cmd))
        self.assertEqual(offenders, [], f"Direct terminal invocations in obuntu-menu.json: {offenders}")


if __name__ == "__main__":
    unittest.main()
