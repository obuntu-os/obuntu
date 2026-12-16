"""Offline tests for the form-based macro recorder (no shell, no desktop, no input).

Run: python3 -m computer.macro_gui_tests  (or `obuntu-computer self-test`)
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import atexit
import os
import shutil
import sys
import tempfile
import unittest

_HOME = tempfile.mkdtemp(prefix="obuntu-macro-gui-")
atexit.register(shutil.rmtree, _HOME, True)
os.environ["HOME"] = _HOME
os.environ["XDG_DATA_HOME"] = os.path.join(_HOME, "data")
os.environ["XDG_CONFIG_HOME"] = os.path.join(_HOME, "config")
os.environ["XDG_STATE_HOME"] = os.path.join(_HOME, "state")

_HERE = os.path.dirname(os.path.abspath(__file__))
for _p in (os.path.dirname(_HERE), "/usr/local/lib/obuntu"):
    if _p not in sys.path:
        sys.path.append(_p)

from computer import macro_gui as mg  # noqa: E402
from computer.macros import load_macro  # noqa: E402


class FakeResolver:
    def __init__(self, known=None, pointer=None):
        self.known = known or {}
        self.pointer = pointer
        self.pointer_calls = 0

    def window_names(self):
        return ["org.gnome.Settings", "Settings", "firefox"]

    def find(self, target, app=""):
        el = self.known.get(target.lower())
        if el:
            return {"found": True, "name": el[0], "role": el[1], "app": app or "Settings", "sensitive": el[2] if len(el) > 2 else False}
        return {"found": False, "app": app or "Settings"}

    def under_pointer(self, delay_s=3.0):
        self.pointer_calls += 1
        return self.pointer or {"found": False, "app": "", "error": "Nothing there."}


class Script:
    """Replays form answers in order; records each spec shown."""

    def __init__(self, answers):
        self.answers = list(answers)
        self.specs = []

    def __call__(self, spec):
        self.specs.append(spec)
        if not self.answers:
            raise AssertionError(f"unexpected form: {spec.get('title')}")
        a = self.answers.pop(0)
        if a is None:
            return None
        if isinstance(a, bool):
            return {"ok": a, "values": {}}
        return {"ok": True, "values": a}


def step(text, nxt="add", source="words"):
    return {"step": text, "next": nxt, "source": source}


class ParseTests(unittest.TestCase):
    def test_words(self):
        P = mg.parse_step_words
        self.assertEqual(P("click Night Light in Settings"), {"action": "click", "target": "Night Light in Settings"})
        self.assertEqual(P("double-click Report.pdf")["double"], True)
        self.assertEqual(P("right click the Desktop")["target"], "Desktop")
        self.assertEqual(P("press Ctrl+L"), {"action": "key", "text": "Ctrl+L"})
        self.assertEqual(P("press on Save")["action"], "click")
        self.assertEqual(P("open firefox"), {"action": "open_app", "target": "firefox"})
        self.assertEqual(P("go to github.com"), {"action": "open_url", "text": "https://github.com"})
        self.assertEqual(P("open https://example.org/x")["action"], "open_url")
        self.assertEqual(P("wait 2 seconds"), {"action": "wait", "seconds": 2.0})
        self.assertEqual(P("wait"), {"action": "wait", "seconds": 1.0})
        self.assertEqual(P('type "hello world" into Search and press Enter'),
                         {"action": "type", "text": "hello world", "target": "Search", "submit": True})
        self.assertEqual(P("type {{query}} into the search box"), {"action": "type", "text": "{{query}}", "target": "search box"})
        self.assertEqual(P("type hi"), {"action": "type", "text": "hi"})
        self.assertEqual(P("switch to tab Inbox"), {"action": "switch_tab", "target": "Inbox"})
        self.assertEqual(P("scroll down 5")["amount"], 5)
        self.assertEqual(P("drag file.txt to Trash"), {"action": "drag", "target": "file.txt", "to_target": "Trash"})
        self.assertEqual(P("click"), {"action": "click", "target": ""})
        self.assertIsNone(P("make me a sandwich"))
        self.assertIsNone(P(""))

    def test_app_hint_and_describe(self):
        self.assertEqual(mg.split_app_hint("Night Light in Settings", ["org.gnome.Settings"]), ("Night Light", "Settings"))
        self.assertEqual(mg.split_app_hint("Sign in", ["Settings"]), ("Sign in", ""))
        self.assertEqual(mg.split_app_hint("Log in to Zoom", ["Settings"]), ("Log in to Zoom", ""))
        self.assertEqual(mg.describe_step({"action": "type", "text": "x", "target": "Search", "submit": True}),
                         "Type “x” into “Search”, then press Enter")
        for a in ("click", "hover", "key", "open_app", "open_url", "switch_tab", "focus_window", "drag", "scroll", "wait", "recipe"):
            self.assertTrue(mg.describe_step({"action": a, "target": "t", "text": "t"}))


class LoopTests(unittest.TestCase):
    def test_record_and_save(self):
        res = FakeResolver(known={"night light": ("Night Light", "toggle button")})
        s = Script([
            step("click Night Light in Settings"), True,          # add, confirm
            step("press Ctrl+W"), True,
            step("", "finish"),
            True,                                                  # saved info
        ])
        ok, msg = mg.record_macro_gui("night-light", ask=s, resolver=res)
        self.assertTrue(ok, msg)
        m = load_macro("night-light")
        self.assertEqual(m["steps"], [{"action": "click", "target": "Night Light"}, {"action": "key", "text": "Ctrl+W"}])
        confirm = s.specs[1]
        self.assertIn("Found “Night Light” (toggle button) in Settings", confirm["text"])
        self.assertIn("1. Click “Night Light”", s.specs[-1]["text"])
        self.assertNotIn("[", s.specs[-1]["text"])

    def test_retry_unknown_and_undo(self):
        s = Script([
            step("make coffee"),                   # not understood -> same form again with hint
            step("click Frobnicate"), False,       # not found, user picks Try again
            step("click Frobnicate"), True,        # added anyway
            step("", "undo"),                      # removed
            step("open files"), True,
            step("", "finish"), True,
        ])
        ok, _ = mg.record_macro_gui("files", ask=s, resolver=FakeResolver())
        self.assertTrue(ok)
        self.assertIn("didn't understand", s.specs[1]["text"])
        self.assertIn("Couldn't see “Frobnicate”", s.specs[2]["text"])
        self.assertIn("add it anyway", s.specs[2]["text"])
        self.assertEqual(load_macro("files")["steps"], [{"action": "open_app", "target": "files"}])

    def test_secret_field_and_pointer(self):
        res = FakeResolver(known={"password": ("Password", "password text", True)},
                           pointer={"found": True, "name": "Connect", "role": "push button", "app": "Settings"})
        s = Script([
            step("type hunter2 into Password"), True,
            step("click", source="pointer"), True,
            step("", "finish"), True,
        ])
        ok, _ = mg.record_macro_gui("vpn", ask=s, resolver=res)
        self.assertTrue(ok)
        st = load_macro("vpn")["steps"]
        self.assertEqual(st[0]["text"], "{{secret}}")
        self.assertEqual(st[1], {"action": "click", "target": "Connect"})
        self.assertEqual(res.pointer_calls, 1)
        self.assertNotIn("hunter2", "".join(sp.get("text", "") for sp in s.specs[1:]))

    def test_cancel_discards(self):
        s = Script([step("press Enter"), True, False, True])   # add, then Discard -> confirm discard
        ok, msg = mg.record_macro_gui("gone", ask=s, resolver=FakeResolver())
        self.assertFalse(ok)
        self.assertEqual(msg, "cancelled")
        self.assertIsNone(load_macro("gone"))
        self.assertTrue(s.specs[-1].get("danger"))

    def test_cancel_keep_recording(self):
        s = Script([step("press Enter"), True, False, False, step("", "finish"), True])
        ok, _ = mg.record_macro_gui("kept", ask=s, resolver=FakeResolver())
        self.assertTrue(ok)

    def test_name_form_and_no_gui(self):
        s = Script([{"name": "My Macro!", "desc": "demo"}, step("wait 1"), True, step("", "finish"), True])
        ok, msg = mg.record_macro_gui("", ask=s, resolver=FakeResolver())
        self.assertTrue(ok, msg)
        self.assertEqual(load_macro("my-macro")["description"], "demo")
        self.assertEqual(mg.record_macro_gui("x", ask=Script([None]), resolver=FakeResolver()), (False, "no-gui"))


if __name__ == "__main__":
    unittest.main(verbosity=1)
