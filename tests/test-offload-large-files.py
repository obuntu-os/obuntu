#!/usr/bin/env python3
"""scripts/offload-large-files.py: only oversized pool files move, and every URL spelling redirects."""
import hashlib
import pathlib
import subprocess
import sys
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
LIMIT = 25 * 1024 * 1024


class Offload(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.site = pathlib.Path(tmp.name)
        (self.site / "pool/x").mkdir(parents=True)

    def sparse(self, rel, size):
        with (self.site / rel).open("wb") as fp:
            fp.truncate(size)

    def run_it(self):
        return subprocess.run([sys.executable, str(ROOT / "scripts/offload-large-files.py"), str(self.site), "--dry-run"],
                              capture_output=True, text=True)

    def test_big_pool_file_moves_and_redirects(self):
        self.sparse("pool/x/qt_6+dfsg.orig.tar.xz", LIMIT + 1)
        self.sparse("pool/x/exactly.deb", LIMIT)
        (self.site / "_redirects").write_text("/old /new 301\n")
        digest = hashlib.sha256(b"\0" * (LIMIT + 1)).hexdigest()
        self.assertEqual(self.run_it().returncode, 0)
        self.assertFalse((self.site / "pool/x/qt_6+dfsg.orig.tar.xz").exists())
        self.assertTrue((self.site / "pool/x/exactly.deb").exists())
        self.assertEqual((self.site / "_redirects").read_text().splitlines(), ["/old /new 301"] + [
            f"/pool/x/qt_6{plus}dfsg.orig.tar.xz https://assets.obuntu.dev/apt-large/{digest} 302" for plus in ("+", "%2B", "%2b")])

    def test_nothing_big_writes_no_redirects(self):
        self.sparse("pool/x/a.deb", 10)
        self.assertEqual(self.run_it().returncode, 0)
        self.assertFalse((self.site / "_redirects").exists())

    def test_big_file_outside_the_pool_stops_the_deploy(self):
        self.sparse("huge.bin", LIMIT + 1)
        r = self.run_it()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("huge.bin", r.stderr)
        self.assertTrue((self.site / "huge.bin").exists())


if __name__ == "__main__":
    unittest.main()
