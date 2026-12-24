#!/usr/bin/env python3
"""system_gi: the voice service's private environment borrows Ubuntu's gi, and nothing else."""
from __future__ import annotations

import pathlib
import sys
import tempfile
import unittest
from unittest import mock

from voice import system_gi


class SystemGi(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        d = pathlib.Path(self.tmp.name)
        (d / "gi").mkdir()
        (d / "gi" / "__init__.py").write_text("MARK = 'ubuntu'\n")
        (d / "numpy_from_ubuntu.py").write_text("")
        self.dist = str(d)
        # an environment that has no gi of its own
        self.path = mock.patch.object(sys, "path", [p for p in sys.path if not p.endswith("dist-packages")])
        self.mods = mock.patch.dict(sys.modules)
        self.path.start()
        self.mods.start()
        for m in [m for m in sys.modules if m == "gi" or m.startswith("gi.")]:
            del sys.modules[m]

    def tearDown(self):
        self.mods.stop()
        self.path.stop()
        self.tmp.cleanup()

    def test_gi_is_borrowed_and_the_folder_does_not_stay_on_the_path(self):
        self.assertTrue(system_gi.ensure(self.dist))
        import gi
        self.assertEqual(gi.MARK, "ubuntu")
        self.assertNotIn(self.dist, sys.path)
        with self.assertRaises(ImportError):
            import numpy_from_ubuntu  # noqa: F401
        self.assertTrue(system_gi.ensure(self.dist))

    def test_without_python3_gi_it_says_so(self):
        self.assertFalse(system_gi.ensure(self.dist + "/missing"))
        self.assertNotIn("gi", sys.modules)


if __name__ == "__main__":
    unittest.main()
