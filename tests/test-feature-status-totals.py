#!/usr/bin/env python3
"""gen-feature-status.py --check: a wrong total alone passes, anything else out of date fails.

Two pull requests that each add a feature both write the same new total. Git merges that cleanly into a
wrong number, which used to fail every check on master and on each branch built from it.
"""
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]


class Totals(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.repo = pathlib.Path(self.tmp.name)
        (self.repo / "scripts").mkdir()
        shutil.copy(ROOT / "scripts/gen-feature-status.py", self.repo / "scripts")
        shutil.copytree(ROOT / "docs", self.repo / "docs")
        shutil.copytree(ROOT / "site", self.repo / "site", ignore=shutil.ignore_patterns("img", "fonts", "try"))
        shutil.copy(ROOT / "README.md", self.repo)
        self.run_gen()

    def run_gen(self, *args):
        return subprocess.run([sys.executable, str(self.repo / "scripts/gen-feature-status.py"), *args],
                              capture_output=True, text=True)

    def edit(self, rel, pattern, new):
        p = self.repo / rel
        text, n = re.subn(pattern, new, p.read_text(encoding="utf-8"), count=1)
        self.assertEqual(n, 1, f"{pattern} not in {rel}")
        p.write_text(text, encoding="utf-8")

    def test_wrong_totals_pass_and_are_put_right(self):
        self.edit("README.md", r"\*\*\d+ experimental\*\*", "**999 experimental**")
        self.edit("README.md", r"\*\*\d+ tested\*\*", "**998 tested**")
        self.edit("docs/ARCHITECTURE-AND-FEATURES.md", r"\*\*\d+ experimental\*\*", "**999 experimental**")
        self.edit("site/status/index.html", r">\d+ Experimental<", ">999 Experimental<")
        self.edit("site/status/index.html", r">\d+ verified on hardware<", ">999 verified on hardware<")
        self.edit("site/download/index.html", r"\d+ features have been tested", "999 features have been tested")
        self.edit("site/download/index.html", r"\d+ shipped features are", "999 shipped features are")
        r = self.run_gen("--check")
        self.assertEqual(r.returncode, 0, r.stdout)
        self.assertIn("only the totals are out of date", r.stdout)
        self.run_gen()
        self.assertNotIn("999", (self.repo / "site/status/index.html").read_text(encoding="utf-8").split("fs-asof")[0][-400:])
        self.assertNotIn("only the totals", self.run_gen("--check").stdout)

    def test_a_changed_status_or_date_still_fails(self):
        for rel, pat, new in (("README.md", r"\| Tested \| 20\d\d-\d\d-\d\d", "| Tested | 2001-01-01"),
                              ("README.md", r"\| Experimental \|", "| Tested |"),
                              ("site/status/index.html", r"<strong>Tested 20\d\d", "<strong>Tested 1999")):
            with self.subTest(rel=rel, pat=pat):
                self.edit(rel, pat, new)
                self.assertEqual(self.run_gen("--check").returncode, 1)
                self.run_gen()


if __name__ == "__main__":
    unittest.main()
