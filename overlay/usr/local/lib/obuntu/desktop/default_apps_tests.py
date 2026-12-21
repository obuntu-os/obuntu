"""Tests for obuntu-default-apps: stale .desktop entries are not offered, xdg failures are not swallowed."""
import importlib.machinery
import importlib.util
import os
import pathlib
import stat
import subprocess
import tempfile
import unittest
from unittest import mock

BIN = pathlib.Path(__file__).resolve().parents[3] / "bin" / "obuntu-default-apps"


def load():
    loader = importlib.machinery.SourceFileLoader("obuntu_default_apps", str(BIN))
    spec = importlib.util.spec_from_loader("obuntu_default_apps", loader)
    mod = importlib.util.module_from_spec(spec)
    loader.exec_module(mod)
    return mod


da = load()


class Runnable(unittest.TestCase):
    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp())
        self.good = self.tmp / "zen"
        self.good.write_text("#!/bin/sh\n")
        self.good.chmod(0o755)

    def test_missing_absolute_exec_is_hidden(self):
        self.assertFalse(da.runnable({"Exec": "/opt/zen-missing/zen %u"}))
        self.assertTrue(da.runnable({"Exec": f"{self.good} %u"}))

    def test_tryexec_wins(self):
        self.assertFalse(da.runnable({"TryExec": "/nonexistent/x", "Exec": "sh -c true"}))
        self.assertTrue(da.runnable({"TryExec": str(self.good), "Exec": "/nonexistent/x"}))

    def test_path_lookup_and_env_prefix(self):
        self.assertTrue(da.runnable({"Exec": "sh -c true"}))
        self.assertTrue(da.runnable({"Exec": "env FOO=1 sh -c true"}))
        self.assertFalse(da.runnable({"Exec": "env FOO=1 definitely-not-a-program-xyz"}))

    def test_candidates_skip_stale_browser(self):
        base = {"Type": "Application", "Categories": "WebBrowser;", "MimeType": "x-scheme-handler/https;"}
        entries = {
            "zen.desktop": (pathlib.Path("zen.desktop"), {**base, "Name": "Zen", "Exec": "/opt/zen-missing/zen %u"}),
            "ok.desktop": (pathlib.Path("ok.desktop"), {**base, "Name": "Ok", "Exec": f"{self.good} %u"}),
        }
        self.assertEqual([d for d, _ in da.candidates("browser", entries)], ["ok.desktop"])


class ApplyErrors(unittest.TestCase):
    def fake_run(self, rc):
        return mock.Mock(return_value=subprocess.CompletedProcess([], rc, "", "xdg-settings: no such application\n"))

    def test_apply_reports_failure(self):
        errs = []
        with mock.patch.object(da.shutil, "which", return_value="/usr/bin/x"), \
             mock.patch.object(da.subprocess, "run", self.fake_run(2)):
            da.apply("browser", "zen.desktop", False, errs)
        self.assertTrue(errs and "exit 2" in errs[0] and "xdg-settings" in errs[0])

    def test_apply_ok_has_no_errors(self):
        errs = []
        with mock.patch.object(da.shutil, "which", return_value="/usr/bin/x"), \
             mock.patch.object(da.subprocess, "run", self.fake_run(0)):
            da.apply("browser", "zen.desktop", False, errs)
        self.assertEqual(errs, [])

    def test_set_returns_nonzero_and_saves_nothing(self):
        tmp = pathlib.Path(tempfile.mkdtemp())
        with mock.patch.object(da, "DEFAULTS", tmp / "defaults.json"), \
             mock.patch.object(da, "find_path", return_value="/x/zen.desktop"), \
             mock.patch.object(da.shutil, "which", return_value="/usr/bin/x"), \
             mock.patch.object(da.subprocess, "run", self.fake_run(2)):
            rc = da.main(["set", "browser", "zen.desktop"])
        self.assertEqual(rc, 1)
        self.assertFalse((tmp / "defaults.json").exists())

    def test_set_success(self):
        tmp = pathlib.Path(tempfile.mkdtemp())
        with mock.patch.object(da, "DEFAULTS", tmp / "defaults.json"), \
             mock.patch.object(da, "find_path", return_value="/x/zen.desktop"), \
             mock.patch.object(da.shutil, "which", return_value="/usr/bin/x"), \
             mock.patch.object(da.subprocess, "run", self.fake_run(0)):
            rc = da.main(["set", "browser", "zen.desktop"])
        self.assertEqual(rc, 0)
        self.assertIn("zen.desktop", (tmp / "defaults.json").read_text())


if __name__ == "__main__":
    unittest.main()
