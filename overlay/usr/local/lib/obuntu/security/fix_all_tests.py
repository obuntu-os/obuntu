#!/usr/bin/env python3
"""Offline unit tests for obuntu-security fix-all (security/fix_all.py)."""
import json
import pathlib
import subprocess
import sys
import tempfile
import unittest

LIB = pathlib.Path(__file__).resolve().parent.parent
if str(LIB) not in sys.path:
    sys.path.insert(0, str(LIB))

from security import fix_all  # noqa: E402


class FixAllTests(unittest.TestCase):
    def test_clean_system_plans_nothing(self):
        diag = {
            "pending_security": 0,
            "pending_total": 0,
            "failed_units": [],
            "checks": [
                {"id": "CE-03", "pass": True, "name": "Patches"},
                {"id": "CE-04", "pass": True, "name": "UFW"},
                {"id": "SY-01", "pass": True, "name": "Services"},
            ],
        }
        steps, manual = fix_all.build_plan(diag, trivy_crit_high=0)
        self.assertEqual(steps, [])
        self.assertEqual(manual, [])

    def test_auto_fixes_and_manual_items_separated(self):
        diag = {
            "pending_security": 2,
            "pending_total": 5,
            "failed_units": ["systemd-coredump@11-1-0.service", "nginx.service"],
            "checks": [
                {"id": "CE-02", "pass": False, "fail_name": "Automatic security updates are off"},
                {"id": "CE-03", "pass": False, "fail_name": "Security updates are waiting"},
                {"id": "CE-04", "pass": False, "fail_name": "The firewall is off"},
                {"id": "CE-05", "pass": False, "fail_name": "AppArmor is not active"},
                {"id": "CE-06", "pass": False, "fail_name": "Secure Boot is off"},
                {"id": "SY-01", "pass": False, "fail_name": "Some system services have failed",
                 "detail": "systemd-coredump@11-1-0.service, nginx.service"},
                {"id": "VS-01", "pass": False, "fail_name": "Security fixes are only available in Ubuntu Pro",
                 "detail": "4 notice(s): 3 without an Obuntu backport yet, 1 with one to install"},
                {"id": "VS-04", "pass": False, "fail_name": "Old kernels are still installed"},
                {"id": "VS-05", "pass": False, "fail_name": "Hand-installed packages"},
                {"id": "AV-01", "pass": False, "fail_name": "Malware protection is on but not working"},
            ],
        }
        steps, manual = fix_all.build_plan(diag, trivy_crit_high=3)
        ids = [s["id"] for s in steps]
        for expected in ("CE-02", "CE-04", "CE-05", "SY-01", "VS-01", "CE-03", "VS-04", "AV-01", "TRIVY"):
            self.assertIn(expected, ids)
        # Transient coredump unit is cleared with reset-failed, real service restarted via obuntu-restart
        sy_cmds = [s["cmd"] for s in steps if s["id"] == "SY-01"]
        self.assertTrue(any(c[:2] == ["systemctl", "reset-failed"] and "systemd-coredump@11-1-0.service" in c for c in sy_cmds))
        self.assertTrue(any(c == ["obuntu-restart", "failed"] for c in sy_cmds))
        manual_ids = {m["id"] for m in manual}
        self.assertEqual(manual_ids, {"CE-06", "VS-01", "VS-05"})

    def test_cli_dry_run_json(self):
        with tempfile.TemporaryDirectory() as td:
            dp = pathlib.Path(td) / "diag.json"
            dp.write_text(json.dumps({
                "pending_security": 1,
                "pending_total": 1,
                "failed_units": ["systemd-coredump@9-0.service"],
                "checks": [
                    {"id": "CE-03", "pass": False, "fail_name": "Updates waiting"},
                    {"id": "SY-01", "pass": False, "fail_name": "Failed units", "detail": "systemd-coredump@9-0.service"},
                ],
            }))
            r = subprocess.run(
                [sys.executable, str(LIB / "security/fix_all.py"), "--dry-run", "--json", "--diag-json", str(dp), "--trivy-json", str(pathlib.Path(td) / "none.json")],
                capture_output=True, text=True, check=True,
            )
            data = json.loads(r.stdout)
            step_ids = [s["id"] for s in data["steps"]]
            self.assertIn("SY-01", step_ids)
            self.assertIn("CE-03", step_ids)
            only = subprocess.run(
                [sys.executable, str(LIB / "security/fix_all.py"), "--dry-run", "--json", "--only", "SY-01", "--diag-json", str(dp),
                 "--trivy-json", str(pathlib.Path(td) / "none.json")], capture_output=True, text=True, check=True)
            self.assertEqual({s["id"] for s in json.loads(only.stdout)["steps"]}, {"SY-01"}, "--only runs just that fix")


if __name__ == "__main__":
    unittest.main()
