"""Tests for /usr/local/bin/obuntu-form: a card goes away when nobody waits for its answer any more, and only that card."""
import pathlib as _pl  # noqa: E402
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import json
import os
import pathlib
import signal
import subprocess
import sys
import tempfile
import time
import unittest

BIN = pathlib.Path(__file__).resolve().parents[3] / "bin" / "obuntu-form"
# A shell that only writes down what it was asked; "answer" makes it answer at once.
QS = """#!/usr/bin/env python3
import base64, json, os, sys
with open(os.environ["CALLS"], "a") as f: f.write(json.dumps(sys.argv[sys.argv.index("form") + 1:]) + "\\n")
if "ask" in sys.argv and os.environ.get("ANSWER"):
    open(json.loads(base64.b64decode(sys.argv[-1][4:]))["result"], "w").write(os.environ["ANSWER"])
"""


class ObuntuForm(unittest.TestCase):
    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.d = pathlib.Path(d.name)
        (self.d / "qs").write_text(QS)
        (self.d / "qs").chmod(0o755)
        self.env = dict(os.environ, PATH=f"{self.d}:{os.environ['PATH']}", CALLS=str(self.d / "calls"), XDG_RUNTIME_DIR=str(self.d),
                        XDG_CONFIG_HOME=str(self.d), WAYLAND_DISPLAY="none")

    def calls(self):
        f = self.d / "calls"
        return [json.loads(x) for x in f.read_text().splitlines()] if f.exists() else []

    def until(self, ok, seconds=8):
        end = time.monotonic() + seconds
        while time.monotonic() < end and not ok():
            time.sleep(0.05)
        return ok()

    def asked(self):
        import base64
        return json.loads(base64.b64decode(self.calls()[0][1][4:]))

    def start(self, spec, **kw):
        p = subprocess.Popen([sys.executable, str(BIN), json.dumps(spec)], env=self.env, stdout=subprocess.PIPE, text=True, **kw)
        self.assertTrue(self.until(self.calls))
        return p

    def test_an_answer_comes_back_and_leaves_no_file(self):
        self.env["ANSWER"] = '{"ok": true, "button": "ok", "values": {}}'
        r = subprocess.run([sys.executable, str(BIN), '{"title": "Hi"}'], env=self.env, capture_output=True, text=True, timeout=20)
        self.assertEqual((r.returncode, json.loads(r.stdout)["button"]), (0, "ok"))
        self.assertEqual(list((self.d / "obuntu").iterdir()), [])

    def test_stopping_it_closes_its_own_card(self):
        p = self.start({"title": "Hi"})
        p.send_signal(signal.SIGTERM)
        out, _ = p.communicate(timeout=10)
        self.assertEqual((p.returncode, out), (1, ""))
        self.assertEqual(self.calls()[1:], [["withdraw", self.asked()["result"]]])

    def test_the_card_goes_when_the_program_that_asked_ends(self):
        for signum in (signal.SIGTERM, signal.SIGKILL):
            (self.d / "calls").unlink(missing_ok=True)
            asker = subprocess.Popen([sys.executable, "-c", "import subprocess,sys; subprocess.run(sys.argv[1:])", sys.executable, str(BIN),
                                      json.dumps({"title": "Hi", "with_parent": True})], env=self.env, stdout=subprocess.DEVNULL)
            self.assertTrue(self.until(self.calls))
            self.assertNotIn("with_parent", self.asked())
            asker.send_signal(signum)
            asker.wait(10)
            self.assertTrue(self.until(lambda: len(self.calls()) == 2), signum)
            self.assertEqual(self.calls()[1], ["withdraw", self.asked()["result"]])


if __name__ == "__main__":
    unittest.main()
