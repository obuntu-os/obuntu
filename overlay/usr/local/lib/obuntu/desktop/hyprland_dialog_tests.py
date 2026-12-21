"""Tests for /usr/local/bin/hyprland-dialog: Hyprland's questions as Obuntu cards, never a destructive default."""
import pathlib as _pl  # noqa: E402
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import importlib.machinery
import json
import pathlib
import subprocess
import unittest

BIN = pathlib.Path(__file__).resolve().parents[3] / "bin" / "hyprland-dialog"
hd = importlib.machinery.SourceFileLoader("hyprland_dialog", str(BIN)).load_module()

ANR = ["--title", "Application Not Responding", "--text", "An application Foo - foo is not responding.\nWhat do you want to do with it?",
       "--buttons", "Terminate;Wait"]


def fake(rc, out=""):
    calls = []
    def run(argv, **kw):
        calls.append(argv)
        return subprocess.CompletedProcess(argv, rc, out, "")
    return run, calls


class HyprlandDialog(unittest.TestCase):
    def test_parse_both_forms(self):
        s = hd.parse(ANR + ["--apptitle=Hyprland"])
        self.assertEqual(s["buttons"], ["Terminate", "Wait"])
        self.assertEqual(s["apptitle"], "Hyprland")
        self.assertEqual(hd.parse(["--buttons=Deny;Allow once;Allow"])["buttons"], ["Deny", "Allow once", "Allow"])
        self.assertEqual(hd.parse([])["buttons"], ["OK"])

    def test_safe_answers(self):
        self.assertEqual(hd.safe_button(["Terminate", "Wait"]), "Wait")
        self.assertEqual(hd.safe_button(["Deny", "Allow once", "Allow"]), "Deny")
        self.assertEqual(hd.safe_button(["Kill it", "Send report"]), "Send report", "never the destructive one")

    def test_anr_card_is_obuntu_and_cancel_waits(self):
        run, calls = fake(0, json.dumps({"ok": True}))
        self.assertEqual(hd.ask(hd.parse(ANR), run=run, which=lambda n: "/x/" + n), "Terminate")
        spec = json.loads(calls[0][1])
        self.assertEqual(calls[0][0], "obuntu-form")
        self.assertEqual((spec["ok"], spec["cancel"], spec["danger"]), ("Force quit", "Wait", True),
                         "plain words on the card; Hyprland still gets 'Terminate' back")
        self.assertEqual(spec["title"], "An app isn't responding")
        self.assertEqual(spec["text"], "Foo has stopped responding. Wait for it to catch up, or force it to quit: "
                                       "anything unsaved in it will be lost.")
        run, _ = fake(1)
        self.assertEqual(hd.ask(hd.parse(ANR), run=run, which=lambda n: "/x/" + n), "Wait", "Esc / Cancel never terminates")

    def test_window_named_plainly(self):
        t = lambda x: hd.plain_text({"text": x})
        self.assertTrue(t("An application Inbox - Mozilla Thunderbird - thunderbird is not responding.\nWhat?")
                        .startswith("Inbox - Mozilla Thunderbird has stopped responding."), "class already in the title")
        self.assertTrue(t("Application report.odt - libreoffice-writer is not responding.").startswith(
            "report.odt (libreoffice-writer) has stopped"))
        self.assertEqual(t("Something else entirely"), "Something else entirely")

    def test_three_buttons_quick_pick(self):
        run, calls = fake(0, json.dumps({"ok": True, "values": {"b": "Allow once"}}))
        s = hd.parse(["--title", "Permission request", "--text", "An app wants to capture your screen", "--buttons", "Deny;Allow once;Allow"])
        self.assertEqual(hd.ask(s, run=run, which=lambda n: "/x/" + n), "Allow once")
        spec = json.loads(calls[0][1])
        self.assertEqual(spec["fields"][0]["options"], ["Allow once", "Allow"])
        self.assertEqual(spec["cancel"], "Deny")
        run, _ = fake(0, json.dumps({"ok": True, "values": {"b": "something else"}}))
        self.assertEqual(hd.ask(s, run=run, which=lambda n: "/x/" + n), "Deny", "an unknown answer is the safe one")

    def test_no_shell_falls_back(self):
        run, calls = fake(2)
        self.assertEqual(hd.ask(hd.parse(ANR), run=run, which=lambda n: "/x/" + n if n == "obuntu-form" else None), "Wait")
        run, calls = fake(0)
        self.assertEqual(hd.ask(hd.parse(ANR), run=run, which=lambda n: "/x/" + n if n == "zenity" else None), "Terminate")
        self.assertEqual(calls[0][0], "zenity")
        self.assertEqual(hd.ask(hd.parse(ANR), run=run, which=lambda n: None), "Wait")

    def test_cli_prints_only_the_answer(self):
        out = subprocess.run([_sys.executable, str(BIN)] + ANR, capture_output=True, text=True, timeout=20,
                             env={"PATH": "/nonexistent", "HOME": "/tmp"})
        self.assertEqual(out.stdout, "Wait\n")
        self.assertEqual(out.returncode, 0)


if __name__ == "__main__":
    unittest.main()
