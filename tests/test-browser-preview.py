#!/usr/bin/env python3
"""The browser preview: the shell still splits into a quick first part and the rest, and every place names the same image."""
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent
SHELL = ROOT / "overlay/usr/share/obuntu/quickshell/shell.qml"
LATE = ROOT / "overlay/usr/share/obuntu/quickshell/Late.qml"


class BrowserPreview(unittest.TestCase):
    def test_shell_splits(self):
        """shell.qml loads TopBar and Dock first and defers Late.qml; split-shell.py extends the delay for browser preview."""
        with tempfile.TemporaryDirectory() as tmp:
            shutil.copy(SHELL, tmp)
            shutil.copy(LATE, tmp)
            run = subprocess.run([sys.executable, ROOT / "site/try/split-shell.py", tmp], capture_output=True, text=True)
            self.assertEqual((run.returncode, run.stderr), (0, ""))
            first, late = (pathlib.Path(tmp, n).read_text(encoding="utf-8") for n in ("shell.qml", "Late.qml"))
        parts = lambda s: re.findall(r"^ {4,8}([A-Z]\w+) \{", s, re.M)
        self.assertIn("TopBar", parts(first))
        self.assertIn("Dock", parts(first))
        self.assertNotIn("QuickPanel", parts(first))
        self.assertNotIn("AiHubOverlay", parts(first))
        self.assertIn("QuickPanel", parts(late))
        self.assertIn("AiHubOverlay", parts(late))
        self.assertIn(": 12000;", first)
        for text in (first, late):
            self.assertEqual(text.count("{"), text.count("}"))

    def test_one_image_name(self):
        for name in ("site/try/index.html", "site/security/index.html", "scripts/build-site.sh", ".github/workflows/upstream-apt-release.yml", "site/try/build-image.sh"):
            text = (ROOT / name).read_text(encoding="utf-8")
            self.assertIn("obuntu-desktop.erofs", text, name)
            self.assertNotIn("obuntu-desktop.ext4", text, name)

    def test_first_files(self):
        text = (ROOT / "site/try/first-files.txt").read_text(encoding="utf-8")
        terminal, desktop = text.split("[terminal]\n")[1].split("[desktop]\n")
        self.assertIn("usr/bin/bash", terminal.split())
        self.assertIn("usr/bin/quickshell", desktop.split())
        self.assertFalse(set(terminal.split("\n")) & set(desktop.split("\n")) - {""})


if __name__ == "__main__":
    unittest.main()
