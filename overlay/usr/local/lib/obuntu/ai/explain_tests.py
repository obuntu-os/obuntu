#!/usr/bin/env python3
"""Offline tests for ai.explain (Ask AI context packs): redaction, size caps, the policy note.
Everything here is made up (fake names, addresses, tokens); no AI, network or journal is touched."""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import json
import os
import re
import pathlib
import stat
import sys
import tempfile
import unittest
import unittest.mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from ai import explain as ex  # noqa: E402
from ai import providers as ap  # noqa: E402

NAMES = ex.private_names(extra=["Zyxqa Person", "zyxqa-user", "zyxqa-box"], nm_names=lambda: ["Zyxqa Home Wifi", "Zyxqa Work VPN"])
SECRETS = [
    "zyxqa-user", "Zyxqa", "zyxqa-box", "zyxqa.person@example.invalid", "203.0.113.77", "192.0.2.9",
    "2001:db8::1a2b", "aa:bb:cc:11:22:33", "Zyxqa Home Wifi", "Zyxqa Work VPN",
    "ghp_" + "A1b2C3d4E5f6G7h8I9j0K1l2M3n4", "sk-ant-" + "zyxqa0123456789abcdef", "hunter2zyxqa",
    "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ6eXhxYSJ9.c2lnbmF0dXJlenl4cWE", "zyxqa-token-9f8e7d6c", "s3cr3tpassw0rd",
    "0123456789abcdef0123456789abcdef0123456789abcdef", "zyxqa-box.tail1234.ts.net", "zyxqa-nas.local",
]
DIRTY = f"""Couldn't connect: user zyxqa-user (Zyxqa Person) on zyxqa-box
mail zyxqa.person@example.invalid from 203.0.113.77 and 192.0.2.9 via 2001:db8::1a2b mac aa:bb:cc:11:22:33
connection "Zyxqa Home Wifi" failed; vpn 'Zyxqa Work VPN' dropped; ssid=ZyxqaCafe
token ghp_A1b2C3d4E5f6G7h8I9j0K1l2M3n4 key sk-ant-zyxqa0123456789abcdef password=hunter2zyxqa
Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ6eXhxYSJ9.c2lnbmF0dXJlenl4cWE
GET https://zyxqa-user:s3cr3tpassw0rd@zyxqa-box.tail1234.ts.net/x?token=zyxqa-token-9f8e7d6c&a=1
nas zyxqa-nas.local blob 0123456789abcdef0123456789abcdef0123456789abcdef
opened /home/zyxqa-user/Documents/zyxqa-notes.txt
"""


def runner_for(lines_by_unit: dict | None = None, calls: list | None = None):
    def run(argv):
        if calls is not None:
            calls.append(argv)
        if argv[:1] == ["journalctl"] and "-u" in argv:
            return "\n".join(f"Dec 16 10:00:{i:02d} h u[1]: line {i} for zyxqa-user" for i in range(60)) + "\n"
        return ""
    return run


class Redaction(unittest.TestCase):
    def test_no_fixture_secret_survives(self):
        out = ex.redact(DIRTY, NAMES)
        for s in SECRETS:
            self.assertNotIn(s, out, s)
        self.assertIn("10:00:35", ex.redact("Dec 16 10:00:35 up", NAMES))   # clock times are not addresses
        self.assertIn("std::string", ex.redact("std::string", NAMES))
        self.assertNotIn("fe80::1a2b:3c4d:5e6f:7a8b", ex.redact("link fe80::1a2b:3c4d:5e6f:7a8b%wlan0", NAMES))
        self.assertNotIn("2001:db8:0:0:0:0:0:1", ex.redact("addr 2001:db8:0:0:0:0:0:1 up", NAMES))
        self.assertIn("~/Documents", out)                       # $HOME shortened, folder kept
        self.assertNotIn("/home/", out)

    def test_active_home_is_shortened_even_outside_home(self):
        with tempfile.TemporaryDirectory() as d:
            with unittest.mock.patch.object(pathlib.Path, "home", return_value=pathlib.Path(d)):
                out = ex.redact(f"cfg {d}/app/config.toml and {d}", NAMES)
        self.assertIn("~/app/config.toml", out)
        self.assertNotIn(d, out)
        self.assertNotIn("~~", out)
        self.assertNotIn("~~/", out)

    def test_ordinary_text_is_left_alone(self):
        t = "Failed to start Bluetooth service: exit code 1 (apt 2.8). See /usr/lib/systemd/system/bluetooth.service"
        self.assertEqual(ex.redact(t, NAMES), t)

    def test_short_names_never_mangle_words(self):
        n = ex.private_names(extra=["to", "a", "on"], nm_names=lambda: [])
        self.assertNotIn("to", n)

    def test_pack_is_redacted_end_to_end(self):
        with tempfile.TemporaryDirectory() as d:
            diag = pathlib.Path(d) / "d.json"
            diag.write_text(json.dumps({"checks": [{"id": "CE-03", "area": "Updates", "name": "x", "pass": False,
                                                    "detail": "2 pending for zyxqa-user at 203.0.113.77", "fail_name": "Updates are waiting"}]}))
            pk = ex.build_pack("check", "CE-03", component="obuntu-update zyxqa-user", log=DIRTY, diag_file=diag,
                               runner=runner_for(), names=NAMES)
        text = ex.render(pk)
        for s in SECRETS + ["zyxqa-user"]:
            self.assertNotIn(s, text, s)
        self.assertTrue(pk["title"].startswith("Fix: "))
        self.assertNotIn("zyxqa", pk["title"].lower())


class Caps(unittest.TestCase):
    def test_log_keeps_the_end_and_is_capped(self):
        log = "\n".join(f"step {i} " + "x" * 200 for i in range(500)) + "\nFINAL ERROR here"
        pk = ex.build_pack("task", "", title="Installing updates", log=log, runner=lambda a: "", names=[])
        sec = {s["name"]: s["text"] for s in pk["sections"]}["Recent output"]
        self.assertLessEqual(len(sec.splitlines()), ex.CAP_OUTPUT_LINES)
        self.assertLessEqual(len(sec), ex.CAP_OUTPUT_CHARS + 2)
        self.assertIn("FINAL ERROR here", sec)
        self.assertTrue(pk["truncated"])

    def test_total_and_message_caps(self):
        big = "word " * 5000
        pk = ex.build_pack("notification", "", title="T" * 5000, body=big, component="c" * 900, log=big,
                           runner=lambda a: "", names=[])
        self.assertLessEqual(sum(len(s["text"]) for s in pk["sections"]), ex.CAP_TOTAL + 50)
        self.assertLessEqual(len(pk["title"]), 70)
        self.assertLessEqual(pk["bytes"], ex.CAP_TOTAL + 500)

    def test_journal_lines_capped_and_unit_scoped(self):
        calls: list = []
        with tempfile.TemporaryDirectory() as d:
            diag = pathlib.Path(d) / "d.json"
            diag.write_text(json.dumps({"checks": [{"id": "SY-01", "name": "n", "pass": False, "detail": "bluetooth.service, evil unit;rm"}]}))
            pk = ex.build_pack("check", "SY-01", diag_file=diag, runner=runner_for(calls=calls), names=NAMES)
        jr = {s["name"]: s["text"] for s in pk["sections"]}[f"System log (last {ex.JOURNAL_MINUTES} min)"]
        self.assertLessEqual(len(jr.splitlines()), ex.CAP_JOURNAL_LINES)
        self.assertNotIn("zyxqa-user", jr)
        units = [c[c.index("-u") + 1] for c in calls if "-u" in c]
        self.assertIn("bluetooth.service", units)
        self.assertFalse([u for u in units if " " in u or ";" in u])      # only well-formed unit names reach journalctl
        self.assertTrue(all("10 min ago" in c for c in calls if "-u" in c))

    def test_component_skips_wrappers(self):
        self.assertEqual(ex.component_name("bash -lc OBUNTU_IN_PANEL=1 obuntu-update --now"), "obuntu-update")
        self.assertEqual(ex.component_name("env OBUNTU_IN_PANEL=1 pkexec /usr/local/bin/obuntu-tailscale install"), "obuntu-tailscale")
        self.assertEqual(ex.component_name(""), "")

    def test_unknown_source_and_missing_check(self):
        with self.assertRaises(ValueError):
            ex.build_pack("clipboard", "x")
        pk = ex.build_pack("check", "ZZ-99", diag_file=pathlib.Path("/nonexistent"), runner=lambda a: "", names=[])
        self.assertIn("no result found", ex.render(pk))

    def test_notification_looked_up_by_id(self):
        hist = json.dumps([{"id": 7, "app": "Obuntu", "summary": "Capture failed", "body": "no screen", "urgency": 2}])
        pk = ex.build_pack("notification", "7", runner=lambda a: hist if a[0] == ex.NOTIFY_CTL else "", names=[])
        self.assertIn("Capture failed", ex.render(pk))
        self.assertIn("no screen", ex.render(pk))


class ForeignApp(unittest.TestCase):
    def test_what_looks_like_an_error(self):
        yes = [("Zyxqa App stopped", "", 1), ("Zyxqa", "libc++abi: terminating due to uncaught exception", 1),
               ("Sync failed", "", 1), ("Zyxqa crashed", "", 1), ("Disk", "I/O error on sda", 1), ("Anything", "", 2),
               ("Couldn't connect", "", 1), ("Zyxqa Fatal", "", 1)]
        no = [("Mia", "see you at lunch", 1), ("Download complete", "report.pdf", 1), ("Meeting at 3", "Room terra", 1),
              ("Terrace booking", "", 1), ("Updated", "no problems found", 1)]
        for t, b, u in yes:
            self.assertTrue(ex.looks_like_error("Zyxqa", t, b, u), (t, b))
        for t, b, u in no:
            self.assertFalse(ex.looks_like_error("Zyxqa", t, b, u), (t, b))
        self.assertTrue(ex.looks_like_error("Zyxqa", "Note", "<b>crashed</b>", 1))        # markup is ignored

    def test_app_names_cover_how_a_process_is_named(self):
        self.assertEqual(ex.app_names("Zyxqa App"), ["zyxqa-app", "zyxqa_app", "zyxqaapp", "zyxqa"])
        self.assertEqual(ex.app_names("Zyxqa"), ["zyxqa"])
        self.assertEqual(ex.app_names(""), [])
        self.assertEqual(ex.app_names("Obuntu"), [])                      # our own name is not an app to search for
        self.assertFalse([n for n in ex.app_names("x; rm -rf /") if ";" in n or " " in n])

    def test_pack_for_another_apps_notification(self):
        calls: list = []

        def run(argv):
            calls.append(argv)
            if "--user" in argv and "-t" in argv and argv[argv.index("-t") + 1] == "zyxqa-app":
                return "Dec 16 10:01:02 h zyxqa-app[42]: libc++abi: terminating due to uncaught exception for zyxqa-user at 203.0.113.77\n"
            return ""
        pk = ex.build_pack("notification", "9", title="Zyxqa App stopped", body="libc++abi: terminating due to uncaught exception",
                           component="Zyxqa App", runner=run, names=NAMES)
        secs = {s["name"]: s["text"] for s in pk["sections"]}
        self.assertEqual(secs["Where it came from"], "App: Zyxqa App")
        self.assertIn("Zyxqa App stopped", secs["Problem"])
        jr = secs[f"System log (last {ex.JOURNAL_MINUTES} min)"]
        self.assertIn("terminating due to uncaught exception", jr)
        for s_ in ("zyxqa-user", "203.0.113.77"):
            self.assertNotIn(s_, jr)
        self.assertTrue(any("--user" in c for c in calls))
        self.assertTrue(all(c[0] == "journalctl" for c in calls))
        self.assertTrue(all(re.fullmatch(r"[a-z0-9_+-]+", c[c.index("-t") + 1]) for c in calls if "-t" in c))

    def test_text_match_when_no_process_name_matches(self):
        def run(argv):
            if "-t" in argv:
                return ""
            return "Dec 16 10:01:02 h kernel: unrelated\nDec 16 10:01:03 h ZyxqaApp[7]: boom\n" if "--user" in argv else ""
        pk = ex.build_pack("notification", "", title="Zyxqa App stopped", component="Zyxqa App", runner=run, names=[])
        jr = {s["name"]: s["text"] for s in pk["sections"]}[f"System log (last {ex.JOURNAL_MINUTES} min)"]
        self.assertIn("boom", jr)
        self.assertNotIn("unrelated", jr)

    def test_our_own_notifications_are_not_foreign(self):
        pk = ex.build_pack("notification", "", title="Capture failed", component="obuntu-capture", runner=lambda a: "", names=[])
        self.assertEqual({s["name"]: s["text"] for s in pk["sections"]}["Where it came from"], "obuntu-capture")


CLOUD = {"mode": "hybrid", "allow_cloud_providers": True, "allow_subscriptions": True, "redact_pii": True}


class Routing(unittest.TestCase):
    def test_local_when_a_local_model_is_ready(self):
        with unittest.mock.patch.object(ap, "build_candidate_chain", return_value=[("ollama", "qwen-test"), ("anthropic", "x")]):
            r = ex.route_note(dict(CLOUD))
        self.assertTrue(r["ok"] and r["local"])
        self.assertIn("Stays on this computer", r["note"])
        self.assertIn("qwen-test", r["note"])

    def test_cloud_route_names_the_provider(self):
        with unittest.mock.patch.object(ap, "build_candidate_chain", return_value=[("anthropic", "claude-test")]):
            r = ex.route_note(dict(CLOUD))
        self.assertTrue(r["ok"] and not r["local"])
        self.assertIn("Leaves this computer", r["note"])
        self.assertIn(ap.PROVIDER_CATALOG["anthropic"]["label"], r["note"])

    def test_policy_wins_over_the_route(self):
        # mode=local: a cloud candidate is refused by the policy, so nothing is offered
        with unittest.mock.patch.object(ap, "build_candidate_chain", return_value=[("anthropic", "claude-test")]):
            r = ex.route_note({"mode": "local"})
        self.assertFalse(r["ok"])
        self.assertIn("No AI is ready", r["note"])
        # an approved-providers list excludes the others
        with unittest.mock.patch.object(ap, "build_candidate_chain", return_value=[("anthropic", "m")]):
            r = ex.route_note(dict(CLOUD, approved_cloud_providers=["openai"]))
        self.assertFalse(r["ok"])

    def test_send_is_pinned_and_redacts_edits(self):
        seen = {}

        def fake(prompt, system, **kw):
            seen.update(prompt=prompt, **kw)
            return "ok answer", "stub"
        with unittest.mock.patch.object(ap, "build_candidate_chain", return_value=[("ollama", "qwen-test"), ("anthropic", "x")]):
            res = ex.send("Problem:\nbroke, my key is sk-ant-zyxqa0123456789abcdef and 203.0.113.77", dict(CLOUD), infer=fake)
        self.assertTrue(res["ok"])
        self.assertEqual((seen["provider"], seen["model"]), ("ollama", "qwen-test"))   # no fallback to another provider
        self.assertNotIn("sk-ant-zyxqa", seen["prompt"])
        self.assertNotIn("203.0.113.77", seen["prompt"])

    def test_nothing_is_sent_without_a_route(self):
        called = []
        with unittest.mock.patch.object(ap, "build_candidate_chain", return_value=[]):
            res = ex.send("x", {"mode": "local"}, infer=lambda *a, **k: called.append(1) or ("", ""))
        self.assertFalse(res["ok"])
        self.assertEqual(called, [])


class Files(unittest.TestCase):
    def test_pack_files_are_private_and_ids_are_checked(self):
        with unittest.mock.patch.dict(os.environ, {"XDG_RUNTIME_DIR": tempfile.mkdtemp(prefix="xr")}):
            pk = ex.build_pack("task", "", title="x", runner=lambda a: "", names=[])
            p = ex.save_pack(pk)
            self.assertEqual(stat.S_IMODE(p.stat().st_mode), 0o600)
            self.assertEqual(stat.S_IMODE(p.parent.stat().st_mode), 0o700)
            self.assertEqual(ex.load_pack(pk["id"])["id"], pk["id"])
            ex.discard_pack(pk["id"])
            self.assertFalse(p.exists())
            for bad in ("../../etc/passwd", "", "xyz"):
                with self.assertRaises(ValueError):
                    ex.load_pack(bad)


class NamedService(unittest.TestCase):
    """A service named in the problem brings its own last words, also one in your session, also from yesterday."""

    def test_its_log_is_part_of_the_question(self):
        asked = []

        def runner(argv):
            asked.append(argv)
            return "Dec 22 notes[1]: size=0 is wrong\n-- No entries --\n" if "--user" in argv and "notes.service" in argv else ""
        p = ex.build_pack("task", "", title="notes.service failed", component="notes.service", runner=runner, names=[])
        self.assertIn("size=0 is wrong", ex.render(p))
        self.assertFalse(any("--since" in a for a in asked))

    def test_bare_service_name_pulls_its_log(self):
        def runner(argv):
            return "Dec 24 notes[1]: ~/.config/notes/notes.conf: size=0 is not valid\n" if "--user" in argv and "notes.service" in argv else ""
        p = ex.build_pack("notification", "9", title="notes failed", body="A background service stopped working.", component="Obuntu Doctor", runner=runner, names=[])
        self.assertIn("size=0 is not valid", ex.render(p))

    def test_the_form_becomes_a_readable_answer(self):
        self.assertEqual(ex.from_form('{"what_went_wrong": "Size is 0.", "steps": ["1. Open `a`", "", "Set it"]}'), "Size is 0.\n\n1. Open `a`\n2. Set it")
        for other in ("Just words", '{"x": 1}', "{broken"):
            self.assertEqual(ex.from_form(other), other)

    def test_no_answer_is_not_an_answer(self):
        for said, word in (("[AI unavailable: ollama: timed out]\nLocal AI: ...", "too long"), ("[AI unavailable: x]", "did not answer"), ("", "did not answer")):
            with unittest.mock.patch.object(ex, "route_note", lambda cfg=None: {"ok": True, "local": True, "provider": "p", "model": None}):
                r = ex.send("why", {}, infer=lambda *a, **k: (said, "none"))
            self.assertFalse(r["ok"])
            self.assertIn(word, r["error"])


if __name__ == "__main__":
    unittest.main()
