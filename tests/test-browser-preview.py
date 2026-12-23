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


class BrowserPreview(unittest.TestCase):
    def test_shell_splits(self):
        """If this fails, shell.qml changed shape: update site/try/split-shell.py, or the preview gets slow again."""
        with tempfile.TemporaryDirectory() as tmp:
            shutil.copy(SHELL, tmp)
            run = subprocess.run([sys.executable, ROOT / "site/try/split-shell.py", tmp], capture_output=True, text=True)
            self.assertEqual((run.returncode, run.stderr), (0, ""))
            first, late = (pathlib.Path(tmp, n).read_text(encoding="utf-8") for n in ("shell.qml", "Late.qml"))
        whole = SHELL.read_text(encoding="utf-8")
        parts = lambda s: re.findall(r"^ {4,8}([A-Z]\w+) \{", s, re.M)
        for name in set(parts(whole)):
            self.assertGreaterEqual(parts(first).count(name) + parts(late).count(name), parts(whole).count(name), f"{name} got lost")
        self.assertIn("TopBar", parts(first))
        self.assertIn("Dock", parts(first))
        self.assertIn("QuickPanel", parts(late))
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
