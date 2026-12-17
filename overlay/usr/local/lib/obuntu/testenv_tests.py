"""obuntu_testenv: no test may touch the live session (runtime dir, HOME). Spawns small child
Pythons only; never writes anywhere but temp dirs.

    cd overlay/usr/local/lib/obuntu && python3 -m unittest -q testenv_tests
"""
from __future__ import annotations

import json
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest

import obuntu_testenv as te  # noqa: E402  (sandboxes this process too)

LIB = str(pathlib.Path(__file__).resolve().parent)
REAL_RT = f"/run/user/{os.getuid()}"
SHOW = ("import obuntu_testenv, os, json; print(json.dumps({k: os.environ.get(k) for k in "
        "('OBUNTU_TESTING', 'XDG_RUNTIME_DIR', 'HOME', 'XDG_CONFIG_HOME', 'WAYLAND_DISPLAY', 'OBUNTU_TEST_TMP')}))")


class SandboxTests(unittest.TestCase):
    def test_this_process_is_sandboxed(self):
        self.assertTrue(te.sandboxed())
        self.assertFalse(te.is_session_runtime(os.environ["XDG_RUNTIME_DIR"]))
        self.assertNotEqual(os.path.realpath(os.environ["HOME"]), os.path.realpath(te.real_home()))
        self.assertNotIn("WAYLAND_DISPLAY", os.environ)

    def test_sandboxed_rules(self):
        d = tempfile.mkdtemp()
        try:
            ok = {"OBUNTU_TESTING": "1", "XDG_RUNTIME_DIR": d, "HOME": d}
            self.assertTrue(te.sandboxed(ok))
            self.assertFalse(te.sandboxed({**ok, "OBUNTU_TESTING": ""}))
            self.assertFalse(te.sandboxed({**ok, "XDG_RUNTIME_DIR": REAL_RT}))
            self.assertFalse(te.sandboxed({**ok, "XDG_RUNTIME_DIR": REAL_RT + "/obuntu"}))
            self.assertFalse(te.sandboxed({**ok, "HOME": te.real_home()}))
            self.assertFalse(te.sandboxed({**ok, "XDG_RUNTIME_DIR": ""}))
        finally:
            os.rmdir(d)

    def test_started_in_a_real_session_it_reruns_itself_sandboxed(self):
        # As if someone typed `python3 -m unittest computer.x_tests` in their desktop terminal.
        env = {k: v for k, v in os.environ.items() if not k.startswith(("OBUNTU_TEST", "XDG_"))}
        env.update(HOME=te.real_home() or "/root", XDG_RUNTIME_DIR=REAL_RT, WAYLAND_DISPLAY="wayland-1",
                   PYTHONPATH=LIB)
        r = subprocess.run([sys.executable, "-c", SHOW], env=env, capture_output=True, text=True, timeout=30, cwd=LIB)
        self.assertEqual(r.returncode, 0, r.stderr)
        got = json.loads(r.stdout.strip().splitlines()[-1])
        self.assertEqual(got["OBUNTU_TESTING"], "1")
        self.assertFalse(te.is_session_runtime(got["XDG_RUNTIME_DIR"]))
        self.assertTrue(got["HOME"].startswith(got["OBUNTU_TEST_TMP"]))
        self.assertIsNone(got["WAYLAND_DISPLAY"])
        self.assertFalse(os.path.exists(got["OBUNTU_TEST_TMP"]))     # cleaned up on exit

    @unittest.skipUnless(os.path.isdir(REAL_RT), "no login session runtime dir here")
    def test_computer_refuses_the_real_runtime_dir_under_test(self):
        env = dict(os.environ, OBUNTU_TESTING="1", XDG_RUNTIME_DIR=REAL_RT, PYTHONPATH=LIB)
        r = subprocess.run([sys.executable, "-c", "import computer"], env=env, capture_output=True, text=True,
                           timeout=30, cwd=LIB)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("refusing", r.stderr)


if __name__ == "__main__":
    unittest.main()
