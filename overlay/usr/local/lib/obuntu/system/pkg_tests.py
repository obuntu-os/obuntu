"""Hermetic unit tests for obuntu-pkg batch install, pre-flight simulation, and interactive-install.

Never touches system APT, dpkg, or the live desktop session: fake `apt-get`, `dpkg-query`,
`obuntu-profile`, `sudo`, `pkexec`, `obuntu-form`, `obuntu-task`, `fzf`, and `fuzzel` live
in a temporary PATH alongside a temporary OBUNTU_CATALOGUE JSON.

Run: cd overlay/usr/local/lib/obuntu && python3 -m unittest -v system.pkg_tests
"""
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import json
import os
import pathlib
import stat
import subprocess
import tempfile
import unittest

LOCAL = pathlib.Path(__file__).resolve().parents[3]
OBUNTU_PKG = LOCAL / "bin/obuntu-pkg"
COMMON_SH = LOCAL / "lib/obuntu/sh/common.sh"


def make_exec(path: pathlib.Path, content: str) -> pathlib.Path:
    path.write_text(content, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    return path


class ObuntuPkgTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.tmp.name)
        self.mockbin = self.root / "bin"
        self.mockbin.mkdir()
        self.apt_log = self.root / "apt.log"
        self.priv_log = self.root / "priv.log"
        self.form_log = self.root / "form.log"
        self.task_log = self.root / "task.log"
        self.catalogue = self.root / "approved-packages.json"
        self.catalogue.write_text(
            json.dumps(
                {
                    "schema": "obuntu-catalogue/v1",
                    "packages": [
                        {"name": "pkga", "category": "Dev", "description": "Package Alpha"},
                        {"name": "pkgb", "category": "Media", "description": "Package Beta"},
                        {"name": "pkgc", "category": "Tools", "description": "Package Gamma"},
                        {"name": "already-installed", "category": "Tools", "description": "Already here"},
                    ],
                }
            ),
            encoding="utf-8",
        )
        self._set_profile("enterprise")
        self._set_installed(["already-installed"])
        self._set_apt(
            "0 upgraded, 3 newly installed, 0 to remove and 0 not upgraded.\n"
            "Need to get 12.4 MB of archives.\n"
            "After this operation, 48.0 MB of additional disk space will be used.\n"
            "Inst dep1 (1.0 Ubuntu:26.04 [amd64])\n"
            "Inst pkga (2.0 Ubuntu:26.04 [amd64])\n"
            "Inst pkgb (3.0 Ubuntu:26.04 [amd64])\n"
        )
        # Default poison sudo/pkexec that records calls and executes the command when asked
        for priv in ("sudo", "pkexec"):
            make_exec(
                self.mockbin / priv,
                "#!/usr/bin/env bash\n"
                f"echo {json.dumps(priv)} \"$*\" >> {json.dumps(str(self.priv_log))}\n"
                "exec \"$@\"\n",
            )
        make_exec(
            self.mockbin / "obuntu-task",
            "#!/usr/bin/env bash\n"
            f"printf '%s\\t%s\\n' \"$1\" \"$2\" >> {json.dumps(str(self.task_log))}\n"
            "exit 0\n",
        )

    def tearDown(self):
        self.tmp.cleanup()

    def _set_profile(self, profile: str):
        make_exec(
            self.mockbin / "obuntu-profile",
            f"#!/usr/bin/env bash\necho {json.dumps(profile)}\n",
        )

    def _set_installed(self, pkgs: list[str]):
        lines = "\n".join(f"{p}\tii " for p in pkgs)
        make_exec(
            self.mockbin / "dpkg-query",
            "#!/usr/bin/env bash\n"
            f"cat <<'EOF'\n{lines}\nEOF\n",
        )

    def _set_apt(self, sim_output: str, sim_rc: int = 0):
        make_exec(
            self.mockbin / "apt-get",
            "#!/usr/bin/env bash\n"
            f"echo \"$*\" >> {json.dumps(str(self.apt_log))}\n"
            "if [[ \"$1\" == \"-s\" ]]; then\n"
            f"  cat <<'EOF'\n{sim_output}\nEOF\n"
            f"  exit {sim_rc}\n"
            "fi\n"
            "exit 0\n",
        )

    def _env(self, wayland: bool = False, extra: dict | None = None):
        env = {
            "PATH": f"{self.mockbin}:/usr/bin:/bin",
            "HOME": str(self.root),
            "XDG_RUNTIME_DIR": str(self.root),
            "OBUNTU_COMMON_SH": str(COMMON_SH),
            "OBUNTU_CATALOGUE": str(self.catalogue),
            "LANG": "C.UTF-8",
        }
        if wayland:
            env["WAYLAND_DISPLAY"] = "wayland-1"
        if extra:
            env.update(extra)
        return env

    def _run(self, *args: str, wayland: bool = False, stdin_text: str | None = None, extra_env: dict | None = None):
        kwargs = {
            "env": self._env(wayland=wayland, extra=extra_env),
            "capture_output": True,
            "text": True,
        }
        if stdin_text is not None:
            kwargs["input"] = stdin_text
        else:
            kwargs["stdin"] = subprocess.DEVNULL
        return subprocess.run([str(OBUNTU_PKG), *args], **kwargs)

    # ------------------------------------------------------------------
    # plan --json & multi-package simulation
    # ------------------------------------------------------------------

    def test_plan_json_parses_multi_package_install_deps_removals_and_counts(self):
        self._set_apt(
            "0 upgraded, 3 newly installed, 1 to remove and 0 not upgraded.\n"
            "Need to get 14.2 MB of archives.\n"
            "After this operation, 52.0 MB of additional disk space will be used.\n"
            "Remv optional-old [1.0]\n"
            "Inst dep-core (1.2 Ubuntu:26.04 [amd64])\n"
            "Inst pkga (2.0 Ubuntu:26.04 [amd64])\n"
            "Inst pkgb (3.0 Ubuntu:26.04 [amd64])\n"
        )
        r = self._run("plan", "--json", "pkga", "pkgb")
        self.assertEqual(r.returncode, 0, r.stderr)
        data = json.loads(r.stdout)
        self.assertTrue(data["ok"])
        self.assertEqual(data["requested"], ["pkga", "pkgb"])
        self.assertEqual(data["install"], ["dep-core", "pkga", "pkgb"])
        self.assertEqual(data["dependencies"], ["dep-core"])
        self.assertEqual(data["remove"], ["optional-old"])
        self.assertEqual(data["protected_conflicts"], [])
        self.assertEqual(data["enterprise_blocked"], [])
        self.assertEqual(data["install_count"], 3)
        self.assertEqual(data["dependency_count"], 1)
        self.assertEqual(data["remove_count"], 1)
        self.assertEqual(data["download_size"], "14.2 MB")
        self.assertIn("52.0 MB", data["disk_space"])
        # Strictly unprivileged
        self.assertFalse(self.priv_log.exists())
        apt_calls = self.apt_log.read_text(encoding="utf-8").splitlines()
        self.assertEqual(apt_calls, ["-s install pkga pkgb"])

    def test_plan_and_dry_run_block_protected_core_conflicts(self):
        for bad_pkg in ("hyprland", "obuntu-core", "libc6:amd64"):
            with self.subTest(bad_pkg=bad_pkg):
                self.priv_log.unlink(missing_ok=True)
                self._set_apt(
                    f"Remv {bad_pkg} [1.0]\n"
                    "Inst pkga (2.0 Ubuntu:26.04 [amd64])\n"
                )
                r_plan = self._run("plan", "--json", "pkga")
                self.assertNotEqual(r_plan.returncode, 0)
                data = json.loads(r_plan.stdout)
                self.assertFalse(data["ok"])
                self.assertIn(bad_pkg, data["protected_conflicts"])
                self.assertFalse(self.priv_log.exists())

                r_dry = self._run("install", "--dry-run", "pkga")
                self.assertNotEqual(r_dry.returncode, 0)
                self.assertIn("BLOCKED:", r_dry.stdout)
                self.assertIn(bad_pkg, r_dry.stdout)
                self.assertFalse(self.priv_log.exists())

                r_live = self._run("install", "--yes", "pkga")
                self.assertNotEqual(r_live.returncode, 0)
                self.assertIn(bad_pkg, r_live.stderr)
                self.assertFalse(self.priv_log.exists())

    # ------------------------------------------------------------------
    # Enterprise CE+ allow-list enforcement
    # ------------------------------------------------------------------

    def test_enterprise_blocks_unapproved_in_multi_package_batch(self):
        self._set_profile("enterprise")
        r_plan = self._run("plan", "--json", "pkga", "rogue-one", "rogue-two")
        self.assertEqual(r_plan.returncode, 2)
        data = json.loads(r_plan.stdout)
        self.assertFalse(data["ok"])
        self.assertEqual(data["enterprise_blocked"], ["rogue-one", "rogue-two"])
        self.assertFalse(self.priv_log.exists())
        self.assertFalse(self.apt_log.exists())

        r_dry = self._run("install", "--dry-run", "pkga", "rogue-one")
        self.assertEqual(r_dry.returncode, 2)
        self.assertIn("BLOCKED", r_dry.stdout)
        self.assertIn("rogue-one", r_dry.stdout)
        self.assertFalse(self.priv_log.exists())

        r_live = self._run("install", "--yes", "pkga", "rogue-one")
        self.assertEqual(r_live.returncode, 2)
        self.assertIn("rogue-one", r_live.stderr)
        self.assertFalse(self.priv_log.exists())

    def test_non_enterprise_profile_allows_valid_non_catalogue_package(self):
        self._set_profile("personal")
        self._set_apt("Inst custom-tool (1.0 Ubuntu:26.04 [amd64])\n")
        r = self._run("plan", "--json", "custom-tool")
        self.assertEqual(r.returncode, 0, r.stderr)
        data = json.loads(r.stdout)
        self.assertTrue(data["ok"])
        self.assertEqual(data["enterprise_blocked"], [])

    # ------------------------------------------------------------------
    # Fail-closed validation of invalid package names & unknown flags
    # ------------------------------------------------------------------

    def test_invalid_package_names_rejected_fail_closed(self):
        bad_inputs = [
            "; rm -rf /",
            "--option",
            "-z",
            "UPPERCASE",
            "bad_underscore",
            "../etc/passwd",
            "pkg with space",
            ".leadingdot",
        ]
        for bad in bad_inputs:
            with self.subTest(bad=bad):
                for subcmd in (("plan", "--json"), ("install", "--dry-run"), ("remove", "--dry-run")):
                    r = self._run(*subcmd, bad)
                    self.assertNotEqual(r.returncode, 0, f"{subcmd} accepted {bad!r}")
                self.assertFalse(self.priv_log.exists())
                self.assertFalse(self.apt_log.exists())

    # ------------------------------------------------------------------
    # install --dry-run and single-transaction live install
    # ------------------------------------------------------------------

    def test_install_dry_run_prints_single_transaction_and_never_elevates(self):
        r = self._run("install", "--dry-run", "pkga", "pkgb")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("Requested (2): pkga, pkgb", r.stdout)
        self.assertIn("Dependencies to install (1): dep1", r.stdout)
        self.assertIn("Conflicts / removals (0): none", r.stdout)
        self.assertIn("Command:", r.stdout)
        self.assertIn("apt-get update && apt-get install -y pkga pkgb", r.stdout)
        self.assertIn("(dry run: nothing changed)", r.stdout)
        self.assertFalse(self.priv_log.exists())

    def test_install_live_runs_single_transaction_after_preflight(self):
        r = self._run("install", "--yes", "pkga", "pkgb")
        self.assertEqual(r.returncode, 0, r.stderr)
        priv_lines = self.priv_log.read_text(encoding="utf-8").splitlines()
        self.assertEqual(len(priv_lines), 1, f"Expected 1 privilege elevation, got: {priv_lines}")
        apt_lines = self.apt_log.read_text(encoding="utf-8").splitlines()
        self.assertEqual(
            apt_lines,
            [
                "-s install pkga pkgb",
                "update",
                "install -y pkga pkgb",
            ],
        )

    def test_apt_simulation_error_aborts_before_elevation(self):
        self._set_apt("E: Unable to locate package pkga\n", sim_rc=100)
        r = self._run("install", "--yes", "pkga")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("Unable to locate package", r.stderr)
        self.assertFalse(self.priv_log.exists())

    # ------------------------------------------------------------------
    # remove --dry-run: never purge, blocks protected core packages
    # ------------------------------------------------------------------

    def test_remove_dry_run_uses_remove_not_purge_and_blocks_protected(self):
        self._set_apt("Remv pkga [2.0]\nRemv pkgb [3.0]\n")
        r = self._run("remove", "--dry-run", "pkga", "pkgb")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("apt-get remove -y pkga pkgb", r.stdout)
        self.assertNotIn("purge", r.stdout.lower())
        self.assertIn("Your personal files, settings, and project folders are kept.", r.stdout)
        self.assertFalse(self.priv_log.exists())
        apt_calls = self.apt_log.read_text(encoding="utf-8")
        self.assertIn("-s remove pkga pkgb", apt_calls)
        self.assertNotIn("purge", apt_calls)

        # Protected dependency removal blocked
        self._set_apt("Remv pkga [2.0]\nRemv obuntu-core [26.04]\n")
        r_blk = self._run("remove", "--dry-run", "pkga")
        self.assertNotEqual(r_blk.returncode, 0)
        self.assertIn("BLOCKED:", r_blk.stdout)
        self.assertIn("obuntu-core", r_blk.stdout)
        self.assertFalse(self.priv_log.exists())

        # Direct protected package removal blocked even if apt outputs nothing
        self._set_apt("")
        r_dir = self._run("remove", "--dry-run", "hyprland")
        self.assertNotEqual(r_dir.returncode, 0)
        self.assertIn("BLOCKED:", r_dir.stdout)
        self.assertIn("hyprland", r_dir.stdout)
        self.assertFalse(self.priv_log.exists())

    # ------------------------------------------------------------------
    # interactive-install (FormOverlay, fuzzel fallback, fzf -m fallback)
    # ------------------------------------------------------------------

    def test_interactive_install_wayland_form_multi_select_and_confirm(self):
        spec_dump = self.root / "form_spec.json"
        make_exec(
            self.mockbin / "obuntu-form",
            "#!/usr/bin/env bash\n"
            f"echo \"$*\" >> {json.dumps(str(self.form_log))}\n"
            "if [[ \"$1\" == \"--confirm\" ]]; then\n"
            "  exit 0\n"
            "fi\n"
            "if [[ \"$1\" == \"--info\" ]]; then\n"
            "  exit 0\n"
            "fi\n"
            f"printf '%s' \"$1\" > {json.dumps(str(spec_dump))}\n"
            "echo '{\"ok\": true, \"values\": {\"pkga\": true, \"pkgb\": true, \"pkgc\": false}}'\n"
            "exit 0\n",
        )
        self._set_apt(
            "Remv legacy-helper [0.9]\n"
            "Inst dep1 (1.0 Ubuntu:26.04 [amd64])\n"
            "Inst pkga (2.0 Ubuntu:26.04 [amd64])\n"
            "Inst pkgb (3.0 Ubuntu:26.04 [amd64])\n"
        )
        r = self._run("interactive-install", wayland=True)
        self.assertEqual(r.returncode, 0, r.stderr)

        # Checklist spec excludes already-installed and uses toggle fields
        spec = json.loads(spec_dump.read_text(encoding="utf-8"))
        toggle_ids = [f["id"] for f in spec["fields"] if f.get("type") == "toggle"]
        self.assertEqual(toggle_ids, ["pkga", "pkgb", "pkgc"])
        self.assertNotIn("already-installed", toggle_ids)

        # Confirm dialog summarized apps, deps, and highlighted non-protected removals
        form_calls = self.form_log.read_text(encoding="utf-8")
        self.assertIn("--confirm Install 2 apps?", form_calls)
        self.assertIn("+ 1 dependency, 1 removal", form_calls)
        self.assertIn("WARNING — will also remove/replace: legacy-helper", form_calls)

        # Launched ONE single obuntu-task for both selected apps
        tasks = self.task_log.read_text(encoding="utf-8").splitlines()
        self.assertEqual(len(tasks), 1)
        self.assertEqual(tasks[0], "Installing 2 packages\tobuntu-pkg install --yes pkga pkgb")

    def test_interactive_install_wayland_shows_info_and_aborts_on_protected_conflict(self):
        make_exec(
            self.mockbin / "obuntu-form",
            "#!/usr/bin/env bash\n"
            f"echo \"$*\" >> {json.dumps(str(self.form_log))}\n"
            "if [[ \"$1\" == \"--info\" ]]; then exit 0; fi\n"
            "echo '{\"ok\": true, \"values\": {\"pkga\": true}}'\n"
            "exit 0\n",
        )
        self._set_apt("Remv hyprland [0.45]\nInst pkga (2.0 Ubuntu:26.04 [amd64])\n")
        r = self._run("interactive-install", wayland=True)
        self.assertNotEqual(r.returncode, 0)
        form_calls = self.form_log.read_text(encoding="utf-8")
        self.assertIn("--info Cannot install", form_calls)
        self.assertIn("hyprland", form_calls)
        self.assertFalse(self.task_log.exists())

    def test_interactive_install_tty_falls_back_to_fzf_multi_select(self):
        make_exec(
            self.mockbin / "fzf",
            "#!/usr/bin/env bash\n"
            "if [[ \"$*\" != *-m* ]]; then echo 'expected -m' >&2; exit 9; fi\n"
            "printf 'pkga\\t[Dev]\\tPackage Alpha\\npkgc\\t[Tools]\\tPackage Gamma\\n'\n",
        )
        self._set_apt("Inst pkga (2.0)\nInst pkgc (1.0)\n")
        r = self._run("interactive-install", wayland=False, stdin_text="y\n")
        self.assertEqual(r.returncode, 0, r.stderr)
        tasks = self.task_log.read_text(encoding="utf-8").splitlines()
        self.assertEqual(tasks, ["Installing 2 packages\tobuntu-pkg install --yes pkga pkgc"])

    def test_interactive_install_wayland_falls_back_to_fuzzel_when_form_unavailable(self):
        make_exec(self.mockbin / "obuntu-form", "#!/usr/bin/env bash\nexit 2\n")
        make_exec(
            self.mockbin / "fuzzel",
            "#!/usr/bin/env bash\n"
            "printf 'pkgb\\t[Media]\\tPackage Beta\\n'\n",
        )
        self._set_apt("Inst pkgb (3.0)\n")
        r = self._run("interactive-install", wayland=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        tasks = self.task_log.read_text(encoding="utf-8").splitlines()
        self.assertEqual(tasks, ["Installing pkgb\tobuntu-pkg install --yes pkgb"])

    def test_list_and_search_respect_catalogue_env(self):
        r_list = self._run("list")
        self.assertEqual(r_list.returncode, 0, r_list.stderr)
        self.assertIn("pkga", r_list.stdout)
        self.assertIn("[Dev]", r_list.stdout)

        r_search = self._run("search", "beta")
        self.assertEqual(r_search.returncode, 0, r_search.stderr)
        self.assertIn("pkgb", r_search.stdout)
        self.assertNotIn("pkga", r_search.stdout)


if __name__ == "__main__":
    unittest.main()
