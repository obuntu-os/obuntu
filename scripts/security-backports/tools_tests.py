#!/usr/bin/env python3
"""Offline tests for difftools.py and draft-recipe.py (no network: patches come from a fake fetch)."""
import hashlib
import importlib.util
import os
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import difftools  # noqa: E402

spec = importlib.util.spec_from_file_location("draft_recipe", os.path.join(HERE, "draft-recipe.py"))
dr = importlib.util.module_from_spec(spec)
spec.loader.exec_module(dr)

GIT = """From abc Mon Sep 17 00:00:00 2001
Date: Fri, 5 Jun 2026 14:09:18 +0200
Subject: [PATCH] fix

---
diff --git a/src/a.c b/src/a.c
--- a/src/a.c
+++ b/src/a.c
@@ -1 +1 @@
-x
+y
diff --git a/test/t.c b/test/t.c
--- a/test/t.c
+++ b/test/t.c
@@ -1 +1 @@
-1
+2
"""
PLAIN = "--- a/lib/x.c\t2020\n+++ b/lib/x.c\t2020\n@@ -1 +1 @@\n-a\n+b\n--- a/tests/y.c\n+++ b/tests/y.c\n@@ -1 +1 @@\n-c\n+d\n"


class Diff(unittest.TestCase):
    def test_files(self):
        self.assertEqual(difftools.files_in(GIT), ["src/a.c", "test/t.c"])
        self.assertEqual(difftools.files_in(PLAIN), ["lib/x.c", "tests/y.c"])

    def test_filter_git(self):
        out = difftools.filter_diff(GIT, ["test/*"])
        self.assertIn("src/a.c", out)
        self.assertNotIn("test/t.c", out)
        self.assertTrue(out.startswith("From abc"))  # header kept

    def test_filter_plain(self):
        self.assertEqual(difftools.files_in(difftools.filter_diff(PLAIN, ["tests/*"])), ["lib/x.c"])

    def test_nothing_left_is_an_error(self):
        with self.assertRaises(ValueError):
            difftools.filter_diff(GIT, ["src/*", "test/*"])


STATUS = {"candidates": [
    {"source": "foo", "usn": "USN-1-1", "archive_version": "1.0-1", "pro_fixed_version": "1.0-1ubuntu0.1~esm1",
     "installed_binaries": ["libfoo1"], "cves": {"CVE-1": {"fix_commits": ["https://github.com/o/r/commit/aaaa1111"]}}},
    {"source": "foo", "usn": "USN-1-2", "archive_version": "1.0-1", "pro_fixed_version": "1.0-1ubuntu0.1~esm2",
     "installed_binaries": ["libfoo1"], "cves": {"CVE-2": {"fix_commits": ["https://github.com/o/r/commit/bbbb2222"]},
                                                  "CVE-3": {"fix_commits": []}}}]}
BODIES = {"https://github.com/o/r/commit/aaaa1111.patch": b"Date: Mon, 2 Jun 2026 10:00:00 +0000\n\n" + GIT.encode(),
          "https://github.com/o/r/commit/bbbb2222.patch": b"Date: Mon, 1 Jun 2026 10:00:00 +0000\n\n" + GIT.encode()}


class Draft(unittest.TestCase):
    def test_draft(self):
        r, missing = dr.draft("foo", STATUS, fetch=BODIES.__getitem__)
        self.assertEqual(r["status"], "trial")
        self.assertEqual(r["approved_by"], "")
        self.assertEqual(r["anchor_esm_version"], "1.0-1ubuntu0.1~esm2")     # highest notice
        self.assertEqual(r["usns"], ["USN-1-1", "USN-1-2"])
        self.assertEqual(missing, ["CVE-3"])                                    # no fix commit: caller is warned
        self.assertEqual([p["url"][-14:] for p in r["patches"]], ["bbbb2222.patch", "aaaa1111.patch"])  # oldest first
        self.assertEqual(r["patches"][0]["sha256"], hashlib.sha256(BODIES[r["patches"][0]["url"]]).hexdigest())
        self.assertEqual(r["binaries"], ["libfoo1"])

    def test_partial_by_usn(self):
        r, missing = dr.draft("foo", STATUS, fetch=BODIES.__getitem__, usns=["USN-1-1"])
        self.assertEqual(r["anchor_esm_version"], "1.0-1ubuntu0.1~esm1")      # stays below the later notice's fix
        self.assertEqual(missing, [])


if __name__ == "__main__":
    unittest.main()
