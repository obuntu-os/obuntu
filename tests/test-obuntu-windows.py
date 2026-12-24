#!/usr/bin/env python3
"""Unit tests for Obuntu for Windows manifests, safety guards, theme sync, and PowerShell scripts.

Runs cleanly on Linux (no Windows host required) as part of tests/run-unit-tests.sh.
"""
from __future__ import annotations

import json
import pathlib
import re
import subprocess
import sys
import unittest

REPO_ROOT = pathlib.Path(__file__).resolve().parents[1]
WIN_ROOT = REPO_ROOT / "windows"
MANIFESTS = WIN_ROOT / "manifests"


class ObuntuWindowsTests(unittest.TestCase):
    def test_required_files_exist(self) -> None:
        expected = [
            REPO_ROOT / "scripts/obuntu-windows.ps1",
            WIN_ROOT / "manifests/bloat-appx.json",
            WIN_ROOT / "manifests/services.json",
            WIN_ROOT / "manifests/privacy-policies.json",
            WIN_ROOT / "manifests/ceplus-hardening.json",
            WIN_ROOT / "manifests/packages.json",
            WIN_ROOT / "modules/Snapshot.psm1",
            WIN_ROOT / "modules/Debloat.psm1",
            WIN_ROOT / "modules/PrivacyAndSecurity.psm1",
            WIN_ROOT / "modules/Desktop.psm1",
            WIN_ROOT / "modules/ThemeSync.psm1",
            WIN_ROOT / "flea/PORTING-PLAN.md",
            WIN_ROOT / "scripts/build-slim-iso.ps1",
            WIN_ROOT / "scripts/run-win-vm.sh",
            WIN_ROOT / "scripts/sync-themes.py",
            WIN_ROOT / "themes/themes.json",
            REPO_ROOT / "rust/obuntu-win/Cargo.toml",
            REPO_ROOT / "rust/obuntu-win/obuntu-win-core/src/lib.rs",
            REPO_ROOT / "rust/obuntu-win/obuntu-win-core/src/ai_control.rs",
            REPO_ROOT / "rust/obuntu-win/obuntu-win-core/src/browsers.rs",
            REPO_ROOT / "rust/obuntu-win/obuntu-win-core/src/flea_compat.rs",
            REPO_ROOT / "rust/obuntu-win/obuntu-win-core/src/linux_compat.rs",
            REPO_ROOT / "rust/obuntu-win/obuntu-win-core/src/obuntu_config.rs",
            REPO_ROOT / "rust/obuntu-win/obuntu-win-core/src/plugins.rs",
            REPO_ROOT / "rust/obuntu-win/obuntu-win-core/src/redact.rs",
            REPO_ROOT / "rust/obuntu-win/obuntu-win-core/src/replacements.rs",
            REPO_ROOT / "rust/obuntu-win/obuntu-win-core/src/wm_config.rs",
            REPO_ROOT / "rust/obuntu-win/obuntu-win-wm/src/win_wm.rs",
            REPO_ROOT / "rust/obuntu-win/obuntu-win-shell/src/win_shell.rs",
            REPO_ROOT / "rust/obuntu-win/obuntu-win-files/src/win_gui.rs",
            REPO_ROOT / "rust/obuntu-win/obuntu-win/src/win_ai.rs",
            REPO_ROOT / "rust/obuntu-win/obuntu-win/src/win_linux.rs",
            REPO_ROOT / "rust/obuntu-win/obuntu-win/src/win_ops.rs",
            REPO_ROOT / "scripts/build-obuntu-windows.sh",
            REPO_ROOT / "docs/OBUNTU-WINDOWS.md",
        ]
        for path in expected:
            self.assertTrue(path.is_file(), f"Missing required file: {path}")

        # Verify superseded third-party WebView2/GlazeWM/Zebar shell scaffolding was removed
        for removed in (
            WIN_ROOT / "desktop/glazewm/config.yaml",
            WIN_ROOT / "desktop/zebar/obuntu-bar.html",
            WIN_ROOT / "desktop/shell/obuntu-win-shell.ps1",
        ):
            self.assertFalse(removed.exists(), f"Superseded third-party file should be removed: {removed}")

    def test_appx_never_removes_protected_packages(self) -> None:
        data = json.loads((MANIFESTS / "bloat-appx.json").read_text(encoding="utf-8"))
        protected = [p.lower() for p in data["protected_never_remove"]]
        self.assertIn("microsoft.sechealthui", protected)
        self.assertIn("microsoft.vclibs", protected)
        self.assertIn("microsoft.windowsappruntime", protected)

        for cat_name, cat in data["categories"].items():
            for pkg in cat["packages"]:
                low = pkg.lower()
                for guard in protected:
                    self.assertNotIn(
                        guard,
                        low,
                        f"Removable AppX '{pkg}' in '{cat_name}' collides with protected guard '{guard}'",
                    )

    def test_services_never_touch_critical_security_or_update_services(self) -> None:
        data = json.loads((MANIFESTS / "services.json").read_text(encoding="utf-8"))
        protected = {s.lower() for s in data["protected_never_touch"]}
        for critical in ("wuauserv", "usosvc", "windefend", "mpssvc", "bdesvc", "securityhealthservice", "trustedinstaller"):
            self.assertIn(critical, protected, f"Critical service {critical} must be protected")

        for svc in data["services"]:
            self.assertNotIn(
                svc["name"].lower(),
                protected,
                f"Service '{svc['name']}' is in protected_never_touch!",
            )
            self.assertIn(svc["target_startup"], ("Disabled", "Manual"))

        waste = {p.lower() for p in data.get("ram_waste_processes_kill_in_shell_replace", [])}
        for must_kill in ("explorer", "searchhost", "widgets", "msedgewebview2", "onedrive"):
            self.assertIn(must_kill, waste, f"Expected RAM-waste process '{must_kill}' in shell-replace kill list")

    def test_rust_workspace_unit_tests_pass(self) -> None:
        import os
        import shutil

        rust_ws = REPO_ROOT / "rust/obuntu-win"
        env = {k: v for k, v in os.environ.items() if k != "RUSTFLAGS"}
        cargo_bin = shutil.which("cargo")
        if not cargo_bin:
            self.skipTest("cargo toolchain not installed in this container (verified in test-obuntu-windows.yml)")
        cargo_home = pathlib.Path(cargo_bin).resolve().parents[1]
        if cargo_home.name == ".cargo":
            env.setdefault("CARGO_HOME", str(cargo_home))
            rustup_home = cargo_home.parent / ".rustup"
            if rustup_home.is_dir():
                env.setdefault("RUSTUP_HOME", str(rustup_home))
        res = subprocess.run(
            ["cargo", "test", "--workspace", "--offline"],
            cwd=rust_ws,
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        if res.returncode != 0:
            res = subprocess.run(
                ["cargo", "test", "--workspace"],
                cwd=rust_ws,
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
        self.assertEqual(res.returncode, 0, f"Rust workspace tests failed:\n{res.stdout}\n{res.stderr}")

    def test_privacy_cli_env_optouts_match_linux_obuntu(self) -> None:
        linux_env_file = REPO_ROOT / "overlay/etc/profile.d/99-obuntu-privacy.sh"
        linux_vars: dict[str, str] = {}
        for line in linux_env_file.read_text(encoding="utf-8").splitlines():
            m = re.match(r"^export\s+([A-Z0-9_]+)=(.+)$", line.strip())
            if m:
                linux_vars[m.group(1)] = m.group(2).strip().strip('"').strip("'")

        win_privacy = json.loads((MANIFESTS / "privacy-policies.json").read_text(encoding="utf-8"))
        win_vars = win_privacy["cli_env_optouts"]
        self.assertGreaterEqual(len(linux_vars), 17)
        for k, v in linux_vars.items():
            self.assertIn(k, win_vars, f"Windows privacy manifest missing CLI opt-out {k}")
            self.assertEqual(str(win_vars[k]), v, f"Mismatch for CLI opt-out {k}")

    def test_themes_json_synced_with_canonical_obuntu_themes(self) -> None:
        res = subprocess.run(
            [sys.executable, str(WIN_ROOT / "scripts/sync-themes.py"), "--check"],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(res.returncode, 0, f"Theme sync check failed:\n{res.stdout}\n{res.stderr}")

    def test_ceplus_manifest_and_packages_schema(self) -> None:
        ce = json.loads((MANIFESTS / "ceplus-hardening.json").read_text(encoding="utf-8"))
        ids = {r["id"] for r in ce["registry_hardening"]}
        for req in ("uac-secure-desktop", "disable-autorun", "disable-smbv1", "defender-pua"):
            self.assertIn(req, ids)

        pkgs = json.loads((MANIFESTS / "packages.json").read_text(encoding="utf-8"))["packages"]
        for req in ("windows-terminal", "ripgrep", "fd"):
            self.assertIn(req, pkgs)
            self.assertTrue(pkgs[req]["winget_id"])
        # Third-party WebView2/WM shells must stay removed now that Obuntu ships native Rust binaries
        for superseded in ("glazewm", "zebar", "flow-launcher"):
            self.assertNotIn(superseded, pkgs)

    def test_powershell_scripts_safety_and_no_iso_redistribution(self) -> None:
        entry = (REPO_ROOT / "scripts/obuntu-windows.ps1").read_text(encoding="utf-8")
        for required_flag in ("-DryRun", "-Restore", "-RestoreShell", "-Audit", "-BackupOnly"):
            self.assertIn(required_flag.lstrip("-"), entry, f"Entry script missing flag {required_flag}")

        # Verify zero redistributed Microsoft Windows ISO download URLs anywhere in windows/
        ps_files = list(WIN_ROOT.rglob("*.ps1")) + list(WIN_ROOT.rglob("*.psm1")) + [REPO_ROOT / "scripts/obuntu-windows.ps1"]
        for ps in ps_files:
            text = ps.read_text(encoding="utf-8")
            # Basic brace balance sanity check (ignoring string literals with single unmatched braces is unlikely here,
            # so check PowerShell strict mode and no Windows ISO hosting URLs)
            self.assertIn("Set-StrictMode -Version Latest", text, f"{ps} should enable StrictMode")
            self.assertNotRegex(
                text,
                r"https?://[^\s\"']+\.iso\b",
                f"{ps} must never hardcode or redistribute a Windows ISO URL",
            )


    def test_portable_plugin_scaffold_matches_linux_and_windows_schema(self) -> None:
        import os
        import tempfile

        with tempfile.TemporaryDirectory() as tmp:
            env = dict(os.environ, HOME=tmp, XDG_CONFIG_HOME=str(pathlib.Path(tmp) / ".config"))
            res = subprocess.run(
                [sys.executable, str(REPO_ROOT / "overlay/usr/local/bin/obuntu-scaffold"), "plugin", "Net Info", "--portable"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res.returncode, 0, f"obuntu-scaffold --portable failed:\n{res.stdout}\n{res.stderr}")
            pdir = pathlib.Path(tmp) / ".config/obuntu/plugins/net-info"
            manifest = json.loads((pdir / "plugin.json").read_text(encoding="utf-8"))
            self.assertEqual(manifest["id"], "net-info")
            self.assertGreaterEqual(manifest["interval_ms"], 5000)
            self.assertTrue(manifest["command_windows"])
            self.assertTrue(manifest["command_linux"])
            for f in ("plugin.py", "plugin.sh", "plugin.ps1"):
                self.assertTrue((pdir / f).is_file(), f"Missing portable plugin script: {f}")

            # Default `obuntu-scaffold plugin` (without --portable) also emits both shell.qml and plugin.json!
            res2 = subprocess.run(
                [sys.executable, str(REPO_ROOT / "overlay/usr/local/bin/obuntu-scaffold"), "plugin", "Dual Widget"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res2.returncode, 0, f"obuntu-scaffold plugin failed:\n{res2.stdout}\n{res2.stderr}")
            qdir = pathlib.Path(tmp) / ".config/quickshell/obuntu/plugins/dual-widget"
            self.assertTrue((qdir / "shell.qml").is_file())
            self.assertTrue((qdir / "plugin.json").is_file())


if __name__ == "__main__":
    unittest.main(verbosity=2)
