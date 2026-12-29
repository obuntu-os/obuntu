"""Tests for obuntu-connect's Tailscale entries in the file manager's Network list: never twice, never someone's own bookmark."""
import pathlib as _pl  # noqa: E402
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import contextlib
import importlib.machinery
import io
import pathlib
import subprocess
import tempfile
import unittest
from unittest import mock

BIN = pathlib.Path(__file__).resolve().parents[3] / "bin" / "obuntu-connect"
oc = importlib.machinery.SourceFileLoader("obuntu_connect", str(BIN)).load_module()
PEER = {"host": "nas", "dns": "nas.tail.ts.net", "ip": "100.64.0.7", "os": "linux", "online": True, "ssh": True}
MINE = "sftp://192.0.2.9/ My server"


class Places(unittest.TestCase):
    def setUp(self):
        t = tempfile.TemporaryDirectory()
        self.addCleanup(t.cleanup)
        d = pathlib.Path(t.name)
        self.marks = d / "gtk-3.0/bookmarks"
        self.marks.parent.mkdir()
        self.marks.write_text(MINE + "\n")
        for name, value in (("BOOKMARKS_FILE", self.marks), ("TS_CACHE", d / "c/places.json"), ("discover_tailscale_peers", lambda: [PEER])):
            p = mock.patch.object(oc, name, value)
            p.start()
            self.addCleanup(p.stop)

    def sync(self, flea):
        out = subprocess.CompletedProcess([], 0, flea, "")
        with mock.patch.object(oc.shutil, "which", lambda n: "/usr/bin/" + n), mock.patch.object(oc.subprocess, "run", lambda *a, **k: out), \
                contextlib.redirect_stdout(io.StringIO()):
            oc.sync_tailscale_places()
        return self.marks.read_text().splitlines()

    OLD = "flea.tailscale\tenabled\t0.5.2\tsend-target\n"
    NEW = "flea.tailscale\tenabled\t0.6.0\tsend-target,rail-section\n"

    def test_an_older_flea_gets_the_machines_from_us(self):
        self.assertEqual(self.sync(self.OLD), [MINE, "sftp://nas.tail.ts.net/ nas"])

    def test_a_flea_with_its_own_tailnet_list_gets_ours_taken_out_and_nothing_else(self):
        self.sync(self.OLD)
        self.assertEqual(self.sync(self.NEW), [MINE])
        self.assertEqual(self.sync(self.NEW), [MINE])
        self.assertEqual(self.sync(self.OLD), [MINE, "sftp://nas.tail.ts.net/ nas"])        # and back

    def test_switched_off_in_flea_means_ours_again(self):
        self.assertEqual(len(self.sync(self.NEW.replace("enabled", "disabled"))), 2)

    def test_flea_with_tailnet_skips_tailscale_discovery_and_port_probes(self):
        with mock.patch.object(oc, "discover_tailscale_peers", side_effect=AssertionError("should not probe peers")):
            self.assertEqual(self.sync(self.NEW), [MINE])


if __name__ == "__main__":
    unittest.main()
