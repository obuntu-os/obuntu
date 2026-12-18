#!/usr/bin/env python3
"""Unit tests for safe launcher search ranking, user-data preservation on uninstall,
and lock-screen menu guarding (omacom/omarchy#22412 & #19439 hardening).
"""
import importlib.machinery
import importlib.util
import io
import json
import os
import pathlib
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stdout

ROOT = pathlib.Path(__file__).resolve().parents[1]
OVERLAY = ROOT / "overlay"
MENU_QML = OVERLAY / "usr/share/obuntu/quickshell/overlays/MenuOverlay.qml"
APP_CTX_QML = OVERLAY / "usr/share/obuntu/quickshell/overlays/AppContextMenu.qml"
MENU_JSON = OVERLAY / "usr/share/obuntu/menu/obuntu-menu.json"
BIN_DIR = OVERLAY / "usr/local/bin"
COMMON_SH = OVERLAY / "usr/local/lib/obuntu/sh/common.sh"
DATA_NOTE = "Your personal files, settings, and project folders are kept."


def load_python_bin(name: str):
    path = BIN_DIR / name
    loader = importlib.machinery.SourceFileLoader(name.replace("-", "_"), str(path))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    mod = importlib.util.module_from_spec(spec)
    loader.exec_module(mod)
    return mod


def extract_qml_function(src: str, fn_name: str) -> str:
    """Extract a top-level JS function from a QML file by brace matching."""
    m = re.search(rf"\bfunction\s+{re.escape(fn_name)}\s*\([^)]*\)\s*\{{", src)
    if not m:
        raise AssertionError(f"Function {fn_name} not found in QML")
    start = m.start()
    brace = src.index("{", start)
    depth = 0
    for i in range(brace, len(src)):
        ch = src[i]
        if ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0:
                return src[start : i + 1]
    raise AssertionError(f"Unclosed braces in function {fn_name}")


def sandbox_script(name: str, dest_dir: pathlib.Path) -> pathlib.Path:
    """Copy a bash script from overlay/usr/local/bin with common.sh pointed at the repo copy."""
    src = (BIN_DIR / name).read_text(encoding="utf-8")
    src = src.replace("/usr/local/lib/obuntu/sh/common.sh", str(COMMON_SH))
    dst = dest_dir / name
    dst.write_text(src, encoding="utf-8")
    dst.chmod(0o755)
    return dst


def make_exec(path: pathlib.Path, content: str) -> pathlib.Path:
    path.write_text(content, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    return path


class LauncherSearchSafetyTests(unittest.TestCase):
    """MenuOverlay.qml destructive-action filtering and ranking."""

    def setUp(self):
        self.qml = MENU_QML.read_text(encoding="utf-8")
        self.menu_data = json.loads(MENU_JSON.read_text(encoding="utf-8"))["menus"]

    def _run_qml_search(self, query: str, current_menu_id: str = "root", extra_apps=None, extra_actions=None):
        """Execute the actual JS functions extracted from MenuOverlay.qml in Node."""
        node = shutil.which("node")
        if not node:
            self.skipTest("node not available")
        fns = "\n".join(
            extract_qml_function(self.qml, fn)
            for fn in ("score", "matchApp", "isDestructiveAction", "hasDestructiveIntent", "appRow", "actionRow", "buildResults")
        )
        # Stub minimal overlay runtime context around the real extracted QML functions
        harness = f"""
const menuData = {json.dumps(self.menu_data)};
const extraApps = {json.dumps(extra_apps or [])};
const extraActions = {json.dumps(extra_actions or [])};
function iconFor(x) {{ return x || ""; }}
function safeCalc() {{ return ""; }}
function appScore() {{ return 0; }}
const overlay = {{
    trimmedQuery: {json.dumps(query)}.trim(),
    currentMenuId: {json.dumps(current_menu_id)},
    menuData: menuData,
    apps: extraApps,
    recent: {{}},
    fileResults: [],
    states: {{}},
    shown: () => true,
    favouriteRows: () => [],
    allActions: (() => {{
        const out = [];
        const seen = {{}};
        const walk = (id, trail) => {{
            const m = menuData[id];
            if (!m || seen[id]) return;
            seen[id] = true;
            for (const it of (m.items || [])) {{
                if (it.submenu) walk(it.submenu, trail.concat([it.label]));
                else if (it.action || (Array.isArray(it.choices) && it.choices.length > 0) || it.id === "apps")
                    out.push(Object.assign({{ path: trail.join(" › "), menu: id }}, it));
            }}
        }};
        walk("root", []);
        for (const id in menuData) walk(id, [menuData[id].title || id]);
        return out.concat(extraActions);
    }})()
}};
{fns}
const rows = buildResults();
console.log(JSON.stringify(rows.map(r => ({{
    kind: r.kind,
    label: r.label,
    menu: r.item ? r.item.menu : null,
    destructive: r.kind === "action" ? isDestructiveAction(r.item) : false
}}))));
"""
        res = subprocess.run([node, "-e", harness], capture_output=True, text=True, check=True)
        return json.loads(res.stdout)

    def test_helpers_exist_in_menu_overlay_qml(self):
        self.assertIn("function isDestructiveAction(it)", self.qml)
        self.assertIn("function hasDestructiveIntent(ql)", self.qml)
        self.assertIn('overlay.currentMenuId === "apps.remove"', self.qml)

    def test_non_destructive_queries_never_surface_destructive_actions(self):
        for q in ("tailscale", "android", "windows", "t3", "hibernate", "clipboard", "screenshots", "web app", "reminders"):
            rows = self._run_qml_search(q, current_menu_id="root")
            destructive = [r["label"] for r in rows if r["kind"] == "action" and r["destructive"]]
            self.assertEqual(destructive, [], f"Query {q!r} unexpectedly surfaced destructive actions: {destructive}")

    def test_explicit_remove_tailscale_surfaces_remove_action(self):
        rows = self._run_qml_search("remove tailscale", current_menu_id="root")
        labels = [r["label"] for r in rows if r["kind"] == "action"]
        self.assertIn("Remove Tailscale", labels)

    def test_destructive_actions_rank_strictly_below_apps_and_non_destructive_actions(self):
        extra_apps = [{"id": "removebg", "name": "RemoveBG", "genericName": "Background Remover", "comment": "", "keywords": []}]
        extra_actions = [{"id": "safe_remove_info", "label": "About remove safeguards", "action": "true", "menu": "help", "path": "Help"}]
        rows = self._run_qml_search("remove", current_menu_id="root", extra_apps=extra_apps, extra_actions=extra_actions)
        non_headers = [r for r in rows if r["kind"] in ("app", "action")]
        app_idx = next(i for i, r in enumerate(non_headers) if r["kind"] == "app" and r["label"] == "RemoveBG")
        safe_idx = next(i for i, r in enumerate(non_headers) if r["kind"] == "action" and r["label"] == "About remove safeguards")
        destructive_indices = [i for i, r in enumerate(non_headers) if r["kind"] == "action" and r["destructive"]]
        self.assertTrue(destructive_indices, "Expected destructive actions to appear for explicit 'remove' query")
        self.assertLess(app_idx, safe_idx)
        for di in destructive_indices:
            self.assertGreater(di, app_idx)
            self.assertGreater(di, safe_idx)

    def test_inside_apps_remove_submenu_keeps_remove_items_searchable(self):
        rows = self._run_qml_search("web", current_menu_id="apps.remove")
        labels = [r["label"] for r in rows if r["kind"] == "action"]
        self.assertIn("Remove a web app", labels)

    def test_choice_labels_and_keywords_are_searchable(self):
        expected = {
            "always off": "Camera",
            "keep off": "Camera",
            "80%": "Battery charge limit",
            "zstd": "Memory compression (ZRAM)",
            "freedom": "Window layout",
            "spacedock": "Dock style",
            "presentation": "Quiet mode",
            "follow mouse": "Window focus",
            "webcam": "Record screen",
        }
        for q, want in expected.items():
            rows = self._run_qml_search(q, current_menu_id="root")
            labels = [r["label"] for r in rows if r["kind"] == "action"]
            self.assertIn(want, labels, f"Query {q!r} did not find {want!r}; got {labels}")


class ObuntuAppDataPreservationTests(unittest.TestCase):
    """obuntu-app never purges user data and always advertises preserves_user_data."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.tmp.name)
        self.home = self.root / "home"
        self.home.mkdir()
        self.app = load_python_bin("obuntu-app")
        self.app.HOME = self.home
        self.app.DATA_HOME = self.home / ".local/share"
        (self.app.DATA_HOME / "applications").mkdir(parents=True)
        self.sysapps = self.root / "share/applications"
        self.sysapps.mkdir(parents=True)
        self.snaps = self.root / "snapd"
        self.snaps.mkdir()
        self.app.SNAP_DIR = self.snaps
        self._old_xdg_dirs = os.environ.get("XDG_DATA_DIRS")
        os.environ["XDG_DATA_DIRS"] = str(self.root / "share")
        self.calls = []
        self.pkgs = {}
        self.plan = {}
        self.app.run = self._fake_run

    def tearDown(self):
        if self._old_xdg_dirs is None:
            os.environ.pop("XDG_DATA_DIRS", None)
        else:
            os.environ["XDG_DATA_DIRS"] = self._old_xdg_dirs
        self.tmp.cleanup()

    def _fake_run(self, argv, timeout=8):
        self.calls.append(argv)
        if argv[0] == "dpkg":
            pkg = self.pkgs.get(argv[2])
            return (0, f"{pkg}: {argv[2]}\n") if pkg else (1, "")
        if argv[0] == "dpkg-query":
            return 0, "1.0\t1024"
        if argv[:3] == ["env", "LC_ALL=C", "apt-get"]:
            return 0, "".join(f"Remv {p} [1.0]\n" for p in self.plan.get(argv[-1], [argv[-1]]))
        return 0, ""

    def _desktop(self, stem: str, body: str = "", where: pathlib.Path | None = None):
        d = where or self.sysapps
        f = d / f"{stem}.desktop"
        f.write_text(f"[Desktop Entry]\nType=Application\nName={stem.title()}\nExec=true\n{body}", encoding="utf-8")
        self.pkgs[str(f)] = stem
        return f

    def test_info_and_dry_run_preserve_user_data_for_all_sources(self):
        # APT
        self._desktop("mpv")
        info_apt = self.app.info("mpv", plan=True)
        self.assertTrue(info_apt["preserves_user_data"])
        self.assertEqual(info_apt["data_note"], DATA_NOTE)
        apt_plan_calls = [c for c in self.calls if "apt-get" in c]
        self.assertTrue(apt_plan_calls)
        self.assertIn("remove", apt_plan_calls[0])
        self.assertNotIn("purge", apt_plan_calls[0])

        buf = io.StringIO()
        with redirect_stdout(buf):
            rc = self.app.uninstall("mpv", dry=True)
        out = buf.getvalue()
        self.assertEqual(rc, 0)
        self.assertIn("apt-get remove -y mpv", out)
        self.assertNotIn("purge", out)
        self.assertIn(DATA_NOTE, out)

        # Snap
        snap_df = self._desktop("code_code", "X-SnapInstanceName=code\n", self.snaps)
        info_snap = self.app.info("code_code")
        self.assertTrue(info_snap["preserves_user_data"])
        argv_snap, _, _ = self.app.uninstall_cmd({"source": "snap", "package": "code"}, snap_df)
        self.assertEqual(argv_snap, ["pkexec", "snap", "remove", "code"])
        self.assertNotIn("--purge", argv_snap)

        # Flatpak (user & system)
        fp_dir = self.home / ".local/share/flatpak/exports/share/applications"
        fp_dir.mkdir(parents=True)
        fp_df = self._desktop("org.mozilla.firefox", "X-Flatpak=org.mozilla.firefox\n", fp_dir)
        info_fp = self.app.info(str(fp_df))
        self.assertTrue(info_fp["preserves_user_data"])
        for scope in ("user", "system"):
            argv_fp, _, _ = self.app.uninstall_cmd({"source": "flatpak", "package": "org.mozilla.firefox", "scope": scope}, fp_df)
            self.assertIn("uninstall", argv_fp)
            self.assertNotIn("--delete-data", argv_fp)

        # AppImage
        ai_df = self._desktop("obuntu-appimage-t3", "X-Obuntu-AppImage=/tmp/t3.AppImage\n", self.app.DATA_HOME / "applications")
        self.assertTrue(self.app.info("obuntu-appimage-t3")["preserves_user_data"])
        argv_ai, _, _ = self.app.uninstall_cmd({"source": "appimage", "package": "t3"}, ai_df)
        self.assertEqual(argv_ai, ["obuntu-appimage", "remove", "t3"])

        # WebApp: removing leaves profile dir untouched
        wa_df = self._desktop("obuntu-webapp-teams", where=self.app.DATA_HOME / "applications")
        profile_file = self.app.DATA_HOME / "obuntu/webapps/teams/Default/Preferences"
        profile_file.parent.mkdir(parents=True)
        profile_file.write_text('{"keep": true}', encoding="utf-8")
        self.assertTrue(self.app.info("obuntu-webapp-teams")["preserves_user_data"])
        buf = io.StringIO()
        with redirect_stdout(buf):
            self.assertEqual(self.app.uninstall("obuntu-webapp-teams"), 0)
        self.assertFalse(wa_df.exists())
        self.assertTrue(profile_file.exists())

    def test_app_context_menu_shows_data_preservation_copy(self):
        qml = APP_CTX_QML.read_text(encoding="utf-8")
        self.assertIn(DATA_NOTE, qml)
        self.assertIn("cm.info.data_note", qml)


class ObuntuRemoveAppsTests(unittest.TestCase):
    """obuntu-remove-apps uses apt-get remove (not purge) and keeps PROTECT_RE enforced."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.tmp.name)
        self.mockbin = self.root / "bin"
        self.mockbin.mkdir()
        self.script = sandbox_script("obuntu-remove-apps", self.root)
        self.apt_log = self.root / "apt.log"
        make_exec(
            self.mockbin / "dpkg-query",
            "#!/usr/bin/env bash\n"
            "if [[ \"$*\" == *mpv* ]]; then echo 'ii '; exit 0; fi\n"
            "exit 1\n",
        )

    def tearDown(self):
        self.tmp.cleanup()

    def _run_remove(self, apt_output: str, *args: str):
        make_exec(
            self.mockbin / "apt-get",
            "#!/usr/bin/env bash\n"
            f"echo \"$*\" >> {json.dumps(str(self.apt_log))}\n"
            f"cat <<'EOF'\n{apt_output}\nEOF\n",
        )
        env = os.environ.copy()
        env["PATH"] = f"{self.mockbin}:/usr/bin:/bin"
        env.pop("WAYLAND_DISPLAY", None)
        return subprocess.run([str(self.script), *args], env=env, capture_output=True, text=True)

    def test_dry_run_uses_apt_remove_not_purge_and_mentions_data_preservation(self):
        r = self._run_remove("Remv mpv [0.38.0]", "mpv", "--dry-run")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("Plan: pkexec apt-get remove -y mpv", r.stdout)
        self.assertNotIn("purge", r.stdout)
        self.assertIn(DATA_NOTE, r.stdout)
        apt_calls = self.apt_log.read_text(encoding="utf-8")
        self.assertIn("-s remove mpv", apt_calls)
        self.assertNotIn("purge", apt_calls)

    def test_dry_run_still_blocks_protected_core_packages(self):
        r = self._run_remove("Remv mpv [0.38.0]\nRemv obuntu-core [26.04]", "mpv", "--dry-run")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("BLOCKED:", r.stdout)
        self.assertIn("obuntu-core", r.stdout)

    def test_form_and_confirm_prompts_state_data_preservation(self):
        src = (BIN_DIR / "obuntu-remove-apps").read_text(encoding="utf-8")
        self.assertNotIn("apt-get purge", src)
        self.assertNotIn("apt-get -s purge", src)
        self.assertGreaterEqual(src.count(DATA_NOTE), 3)


class ObuntuWebappRemoveTests(unittest.TestCase):
    """obuntu-webapp remove confirms before deletion and preserves browser profiles."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.tmp.name)
        self.home = self.root / "home"
        self.home.mkdir()
        self.mockbin = self.root / "bin"
        self.mockbin.mkdir()
        self.script = sandbox_script("obuntu-webapp", self.root)
        self.app_dir = self.home / ".local/share/applications"
        self.app_dir.mkdir(parents=True)
        self.profile_file = self.home / ".local/share/obuntu/webapps/teams/Default/Preferences"
        self.profile_file.parent.mkdir(parents=True)
        self.profile_file.write_text('{"signed_in": true}', encoding="utf-8")
        self.desktop = self.app_dir / "obuntu-webapp-teams.desktop"
        self.desktop.write_text("[Desktop Entry]\nName=Microsoft Teams\nExec=obuntu-webapp launch teams\n", encoding="utf-8")

    def tearDown(self):
        self.tmp.cleanup()

    def _env(self, wayland: bool = False):
        env = {
            "PATH": f"{self.mockbin}:/usr/bin:/bin",
            "HOME": str(self.home),
            "XDG_DATA_HOME": str(self.home / ".local/share"),
            "LANG": "C.UTF-8",
        }
        if wayland:
            env["WAYLAND_DISPLAY"] = "wayland-1"
        return env

    def test_tty_remove_decline_keeps_desktop_and_profile(self):
        r = subprocess.run([str(self.script), "remove", "teams"], input="n\n", env=self._env(False), capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("browser profile and personal data are kept", r.stdout)
        self.assertTrue(self.desktop.exists())
        self.assertTrue(self.profile_file.exists())

    def test_tty_remove_accept_deletes_only_desktop_and_keeps_profile(self):
        r = subprocess.run([str(self.script), "remove", "teams"], input="y\n", env=self._env(False), capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertFalse(self.desktop.exists())
        self.assertTrue(self.profile_file.exists())

    def test_gui_remove_uses_obuntu_confirm_and_respects_cancel_and_accept(self):
        confirm_log = self.root / "confirm.log"
        # Cancel
        make_exec(
            self.mockbin / "obuntu-form",
            f"#!/usr/bin/env bash\necho \"$*\" > {json.dumps(str(confirm_log))}\nexit 1\n",
        )
        r = subprocess.run([str(self.script), "remove", "teams"], stdin=subprocess.DEVNULL, env=self._env(True), capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue(self.desktop.exists())
        self.assertTrue(self.profile_file.exists())
        logged = confirm_log.read_text(encoding="utf-8")
        self.assertIn("--confirm", logged)
        self.assertIn("browser profile and personal data are kept", logged)

        # Accept
        make_exec(
            self.mockbin / "obuntu-form",
            f"#!/usr/bin/env bash\necho \"$*\" > {json.dumps(str(confirm_log))}\nexit 0\n",
        )
        r = subprocess.run([str(self.script), "remove", "teams"], stdin=subprocess.DEVNULL, env=self._env(True), capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertFalse(self.desktop.exists())
        self.assertTrue(self.profile_file.exists())


class ObuntuMenuLockGuardTests(unittest.TestCase):
    """obuntu-menu refuses to open any overlay or menu while hyprlock is running."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.tmp.name)
        self.mockbin = self.root / "bin"
        self.mockbin.mkdir()
        self.calls_log = self.root / "calls.log"
        for tool in ("qs", "fuzzel", "fzf"):
            make_exec(
                self.mockbin / tool,
                f"#!/usr/bin/env bash\necho \"{tool} $*\" >> {json.dumps(str(self.calls_log))}\nexit 0\n",
            )
        make_exec(
            self.mockbin / "pgrep",
            "#!/usr/bin/env bash\n"
            "if [[ \"$*\" == *quickshell* ]]; then exit 0; fi\n"
            "exit 1\n",
        )

    def tearDown(self):
        self.tmp.cleanup()

    def _run_menu(self, *args: str, lock_cmd: str = "true"):
        env = {
            "PATH": f"{self.mockbin}:/usr/bin:/bin",
            "HOME": str(self.root),
            "WAYLAND_DISPLAY": "wayland-1",
            "OBUNTU_LOCK_CHECK_CMD": lock_cmd,
        }
        return subprocess.run([sys.executable, str(BIN_DIR / "obuntu-menu"), *args], env=env, capture_output=True, text=True)

    def test_locked_session_blocks_all_menus_cleanly(self):
        for args in ((), ("root",), ("power",), ("system",), ("search", "tailscale"), ("grid",), ("apps",), ("--dmenu", "root")):
            r = self._run_menu(*args, lock_cmd="true")
            self.assertEqual(r.returncode, 0, f"args={args} stderr={r.stderr}")
        self.assertFalse(self.calls_log.exists(), f"Locked obuntu-menu invoked tools: {self.calls_log.read_text() if self.calls_log.exists() else ''}")

    def test_unlocked_session_allows_menu_open(self):
        r = self._run_menu("search", "tailscale", lock_cmd="false")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue(self.calls_log.exists())
        self.assertIn("qs -p /usr/share/obuntu/quickshell/shell.qml ipc call launcher search tailscale", self.calls_log.read_text(encoding="utf-8"))

    def test_default_lock_check_queries_pgrep_for_hyprlock_owned_by_uid(self):
        mod = load_python_bin("obuntu-menu")
        seen = []

        class FakeProc:
            returncode = 0

        old_run = mod.subprocess.run
        old_which = mod.shutil.which
        old_env = os.environ.pop("OBUNTU_LOCK_CHECK_CMD", None)
        try:
            mod.shutil.which = lambda name: "/usr/bin/pgrep" if name == "pgrep" else None
            mod.subprocess.run = lambda argv, **kw: (seen.append(argv) or FakeProc())
            self.assertTrue(mod.is_session_locked())
            self.assertEqual(seen, [["pgrep", "-u", str(os.getuid()), "-x", "hyprlock"]])
        finally:
            mod.subprocess.run = old_run
            mod.shutil.which = old_which
            if old_env is not None:
                os.environ["OBUNTU_LOCK_CHECK_CMD"] = old_env


if __name__ == "__main__":
    unittest.main()
