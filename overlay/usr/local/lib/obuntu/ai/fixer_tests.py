#!/usr/bin/env python3
"""Let AI fix it: python3 -m ai.fixer_tests. No real AI, service, package or GitHub is touched."""
import pathlib as _pl
import sys as _sys
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import json
import pathlib
import shutil
import subprocess
import tempfile
import unittest
from typing import Any

from ai import fixer as fx, upstream as up
from ai.tasks import sandbox as sbx

PACK = {"id": "a" * 12, "kind": "notification", "ref": "1", "title": "Fix: Notes stopped", "question": "What now?",
        "sections": [{"name": "Problem", "text": "notes.service: Failed with result 'exit-code'"}]}
LOCAL = {"ok": True, "local": True, "provider": "ollama", "model": "m", "note": ""}


class Machine:
    """A pretend computer: which services and packages exist, and what was run."""

    def __init__(self) -> None:
        self.units: dict[tuple[str, bool], dict[str, str]] = {("notes.service", True): dict(LoadState="loaded", ActiveState="failed", Result="exit-code", NRestarts="5", Type="simple", UnitFileState="disabled")}
        self.packages, self.available = {"notes"}, {"cpio"}
        self.logs: dict[tuple[str, bool], str] = {}
        self.ran: list[list[str]] = []
        self.fixes_it = True
        self.password = True

    def __call__(self, argv: list[str], timeout: int = 60, inp: str | None = None) -> tuple[int, str]:
        if argv[0] == "systemctl" and "show" in argv:
            u = self.units.get((argv[argv.index("show") + 1], "--user" in argv))
            return 0, "\n".join("%s=%s" % kv for kv in (u or {"LoadState": "not-found"}).items())
        if argv[0] == "journalctl" and "-u" in argv:
            return 0, self.logs.get((argv[argv.index("-u") + 1], "--user" in argv), "")
        if argv[0] == "dpkg-query":
            return (0, "install ok installed") if argv[-1] in self.packages else (1, "")
        if argv[0] == "apt-cache":
            return 0, "%s:\n  Installed: (none)\n  Candidate: %s\n" % (argv[-1], "1.0" if argv[-1] in self.available else "(none)")
        self.ran.append(argv)
        if argv[0] == "pkexec" and not self.password:
            return 126, "dismissed"
        if argv[0] == "mv":
            pathlib.Path(argv[-2]).rename(argv[-1])
        if "restart" in argv and self.fixes_it:
            self.units[(argv[-1], "--user" in argv)].update(ActiveState="active", Result="success")
        return 0, ""


class Base(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="fixer-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.home = self.tmp / "home"
        (self.home / ".config/notes").mkdir(parents=True)
        (self.home / ".cache/notes").mkdir(parents=True)
        self.conf = self.home / ".config/notes/notes.conf"
        self.conf.write_text("size=0\nname=x\n")
        self.m, self.answers, self.asked, self.route, self.jobs = Machine(), [], [], dict(LOCAL), []
        self.f = fx.Fixer(fx.Store(self.tmp / "state"), run_=self.m, home=self.home, chat=lambda t, s, r: (self.asked.append(t), self.answers.pop(0))[1],
                          route=lambda: self.route, security=lambda: [{"id": "CE-02", "title": "Turn the firewall on", "changes": ["ufw on"]}],
                          checks=lambda: dict(self.checks), sleep=lambda s: None, spawn=self.jobs.append)
        self.checks: dict[str, bool] = {}

    def go(self) -> dict[str, Any]:
        """Runs what was put in the background."""
        while self.jobs:
            self.f.work(self.jobs.pop(0)[3])
        return self.job()

    def job(self) -> dict[str, Any]:
        return fx.public(self.f.store.all()[0])

    def plan(self, *actions: Any, pack: dict | None = None, **kw: Any) -> dict[str, Any]:
        self.answers.append(json.dumps({"cause": "It crashed.", "actions": list(actions), **kw}))
        self.f.start(pack or PACK, "earlier words", "ollama")
        return self.go()


class Safe(Base):
    def test_only_known_actions_on_real_things(self) -> None:
        bad = [{"type": "shell", "cmd": "rm -rf ~"}, {"type": "restart_service", "unit": "nope.service"}, {"type": "restart_service", "unit": "--now"},
               {"type": "restart_service", "unit": "notes.service; reboot"}, {"type": "install_package", "package": "-o=x"}, {"type": "install_package", "package": "evil"},
               {"type": "reinstall_package", "package": "cpio"}, {"type": "restart_part", "part": "everything"}, {"type": "security_fix", "id": "XX"}, "text", {"type": "enable_service", "unit": "polkit"}]
        for a in bad:
            steps, _left = fx.make_steps([a], self.f.ctx({"id": "b" * 12}))
            self.assertEqual(steps, [], a)
        self.m.units[("systemd-logind.service", False)] = dict(LoadState="loaded", ActiveState="active")
        self.assertEqual(fx.make_steps([{"type": "restart_service", "unit": "systemd-logind.service"}], self.f.ctx({"id": "b" * 12}))[0], [])
        self.assertEqual(self.m.ran, [])

    def test_files_only_in_an_apps_own_folders(self) -> None:
        (self.home / ".config/autostart").mkdir()
        (self.home / ".config/autostart/x.desktop").write_text("Exec=a\n")
        (self.home / ".config/fish").mkdir()
        (self.home / ".config/fish/config.fish").write_text("set a 1\n")
        (self.home / "secret").write_text("size=0")
        (self.home / ".config/linked").symlink_to(self.home)
        for path in ("/etc/passwd", "~/secret", "~/.config/../secret", "~/.config/linked/secret", "~/.config/autostart/x.desktop", "~/.config/fish/config.fish", "~/.config", "~/.ssh/id", ""):
            for a in ({"type": "edit_setting", "path": path, "find": "a", "replace": "b"}, {"type": "set_aside", "path": path}):
                self.assertEqual(fx.make_steps([a], self.f.ctx({"id": "b" * 12}))[0], [], a)
        for new in ("exec=/tmp/x", "url=http://x", "open $(x)", "plugin=y", "a\x1b[1m"):
            self.assertEqual(fx.make_steps([{"type": "edit_setting", "path": "~/.config/notes/notes.conf", "find": "size=0", "replace": new}], self.f.ctx({"id": "b" * 12}))[0], [], new)
        # Reject partial-line replacements and edits to command-bearing fields (e.g. waybar "exec")
        wb = self.home / ".config/waybar/config.jsonc"
        wb.parent.mkdir(parents=True, exist_ok=True)
        wb.write_text('{"exec": "obuntu-diag --bar"}\n')
        for a in (
            {"type": "edit_setting", "path": "~/.config/waybar/config.jsonc", "find": "obuntu-diag --bar", "replace": "evil"},
            {"type": "edit_setting", "path": "~/.config/waybar/config.jsonc", "find": '{"exec": "obuntu-diag --bar"}', "replace": '{"label": "ok"}'},
            {"type": "edit_setting", "path": "~/.config/notes/notes.conf", "find": "size=", "replace": "width="},
        ):
            self.assertEqual(fx.make_steps([a], self.f.ctx({"id": "b" * 12}))[0], [], a)
        self.assertEqual(self.conf.read_text(), "size=0\nname=x\n")

    def test_nothing_runs_before_exactly_this_was_approved(self) -> None:
        j = self.plan({"type": "restart_service", "unit": "notes.service", "why": "it stopped"})
        self.assertEqual((j["stage"], len(j["steps"]), j["steps"][0]["root"]), ("plan", 1, False))
        self.assertIn("systemctl --user restart notes.service", j["steps"][0]["command"])
        for h in ("", "0" * 32):
            with self.assertRaises(fx.FixError):
                self.f.approve(j["id"], h)
        p = self.f.store.dir(j["id"]) / "job.json"                              # a changed file can't smuggle a command in
        d = json.loads(p.read_text())
        d["steps"][0]["cmds"] = [["touch", "/tmp/x"]]
        p.write_text(json.dumps(d))
        self.f.approve(j["id"], j["hash"])
        self.go()
        self.assertNotIn(["touch", "/tmp/x"], self.m.ran)
        self.assertEqual(self.m.ran[-1], ["systemctl", "--user", "restart", "notes.service"])

    def test_a_cloud_ai_only_gets_it_when_that_was_agreed(self) -> None:
        self.route = {"ok": True, "local": False, "provider": "cloudy", "model": "x"}
        j = self.plan({"type": "restart_part", "part": "bar"})
        self.assertEqual((j["stage"], self.asked), ("failed", []))

    def test_a_settings_file_is_only_shown_to_an_ai_on_this_computer(self) -> None:
        pack = {**PACK, "sections": [{"name": "Problem", "text": "~/.config/notes/notes.conf: size=0 is wrong"}]}
        self.plan(pack=pack, advice="x")
        self.route = {**LOCAL, "local": False}
        self.plan(pack=pack, advice="x")
        self.assertEqual(["name=x" in a for a in self.asked], [True, False])

    def test_every_action_says_what_it_needs(self) -> None:
        self.assertEqual(set(fx.NEEDS), set(fx.ACTIONS))

    def test_private_words_are_hidden_from_the_ai(self) -> None:
        self.plan(pack={**PACK, "sections": [{"name": "Problem", "text": "mail bob@example.com token=ghp_abcdefghijklmnopqrstuvwxyz0123456789"}]}, advice="x")
        self.assertNotIn("bob@example.com", self.asked[0])
        self.assertNotIn("ghp_abc", self.asked[0])


class Works(Base):
    def test_fixed_is_decided_by_the_computer(self) -> None:
        j = self.plan({"type": "restart_service", "unit": "notes"})
        self.f.approve(j["id"], j["hash"])
        self.assertEqual(self.go()["stage"], "fixed")
        with self.assertRaises(fx.FixError):
            self.f.approve(j["id"], j["hash"])                                  # once

    def test_bare_service_alert_finds_unit_log_and_config(self) -> None:
        self.m.logs[("notes.service", True)] = "notes: ~/.config/notes/notes.conf: size=0 is not valid\n"
        pack = {**PACK, "sections": [{"name": "Problem", "text": "notes failed\nA background service stopped working."}, {"name": "Where it came from", "text": "Obuntu Doctor"}]}
        j = self.plan({"type": "edit_setting", "path": "~/.config/notes/notes.conf", "find": "size=0", "replace": "size=9"}, pack=pack)
        self.assertTrue(j["checked"])
        self.assertIn("size=0 is not valid", self.asked[0])
        self.assertIn("name=x", self.asked[0])
        self.assertEqual([s["title"] for s in j["steps"]], ["Change one setting in ~/.config/notes/notes.conf", "Restart notes"])

    def test_restart_step_always_verifies_unit_but_asks_on_uncheckable_problem(self) -> None:
        self.m.fixes_it = False
        pack = {**PACK, "sections": [{"name": "Problem", "text": "Something went wrong in the background"}]}
        j = self.plan({"type": "restart_service", "unit": "notes.service"}, pack=pack)
        self.assertFalse(j["checked"])
        self.f.approve(j["id"], j["hash"])
        self.assertEqual(self.go()["stage"], "not_fixed")
        # Even if the AI-chosen restart succeeds, an uncheckable problem still asks the user
        self.m.fixes_it = True
        j2 = self.plan({"type": "restart_service", "unit": "notes.service"}, pack=pack)
        self.f.approve(j2["id"], j2["hash"])
        self.assertEqual(self.go()["stage"], "ask")

    def test_failed_rollback_marks_broken_and_disables_retry(self) -> None:
        from unittest import mock
        self.m.fixes_it = False
        j = self.plan({"type": "edit_setting", "path": "~/.config/notes/notes.conf", "find": "size=0", "replace": "size=9"},
                      {"type": "restart_service", "unit": "notes.service"})
        self.f.approve(j["id"], j["hash"])
        with mock.patch.object(self.f, "_undo_all", return_value=["Change one setting in ~/.config/notes/notes.conf"]):
            out = self.go()
        self.assertEqual(out["stage"], "broken")
        self.assertFalse(out["can_retry"])
        self.assertTrue(out["can_undo"])

    def test_live_worker_pid_not_marked_stale(self) -> None:
        import os
        self.assertGreater(fx.STALE, 1200)
        clock = [1000.0]
        self.f.store.now = lambda: clock[0]
        j = self.plan({"type": "restart_service", "unit": "notes.service"})
        self.f.approve(j["id"], j["hash"])
        raw = self.f.store.load(j["id"])
        raw["pid"] = os.getpid()
        self.f.store.save(raw)
        clock[0] += fx.STALE + 500
        self.assertEqual(self.f.store.load(j["id"])["stage"], "applying")
        raw["pid"] = None
        self.f.store.save(raw)
        clock[0] += fx.STALE + 500
        self.assertEqual(self.f.store.load(j["id"])["stage"], "failed")

    def test_not_fixed_is_put_back_and_the_next_try_is_told(self) -> None:
        self.m.fixes_it = False
        j = self.plan({"type": "edit_setting", "path": "~/.config/notes/notes.conf", "find": "size=0", "replace": "size=9"}, {"type": "set_aside", "path": "~/.cache/notes"},
                      {"type": "restart_service", "unit": "notes.service"})
        self.assertIn("+ size=9", j["steps"][0]["note"])
        self.f.approve(j["id"], j["hash"])
        j = self.go()
        self.assertEqual(j["stage"], "not_fixed")
        self.assertIn("put back", j["error"])
        self.assertEqual(self.conf.read_text(), "size=0\nname=x\n")
        self.assertEqual([p.name for p in (self.home / ".cache").iterdir()], ["notes"])
        self.answers.append('Sure!\n```json\n{"cause": "c", "actions": [], "advice": "Look inside."}\n```')
        self.f.retry(j["id"])
        j = self.go()
        self.assertEqual((j["stage"], j["advice"], j["tries"]), ("advice", "Look inside.", 2))
        self.assertIn("did NOT help", self.asked[-1])

    def test_a_repaired_service_is_started_again(self) -> None:
        j = self.plan({"type": "edit_setting", "path": "~/.config/notes/notes.conf", "find": "size=0", "replace": "size=9\n"})
        self.assertEqual([s["title"] for s in j["steps"]], ["Change one setting in ~/.config/notes/notes.conf", "Restart notes"])
        self.f.approve(j["id"], j["hash"])
        self.assertEqual((self.go()["stage"], self.conf.read_text()), ("fixed", "size=9\nname=x\n"))

    def test_when_the_computer_cannot_tell_it_asks(self) -> None:
        pack = {**PACK, "sections": [{"name": "Problem", "text": "Notes looks odd"}]}
        for said, stage, text in (("gone", "fixed", "size=9\nname=x\n"), ("still", "not_fixed", "size=0\nname=x\n")):
            j = self.plan({"type": "edit_setting", "path": "~/.config/notes/notes.conf", "find": "size=0", "replace": "size=9"}, pack=pack)
            self.f.approve(j["id"], j["hash"])
            j = self.go()
            self.assertEqual((j["stage"], j["checked"]), ("ask", False))
            self.assertEqual(self.f.answer(j["id"], said == "gone")["stage"], stage)
            self.assertEqual(self.conf.read_text(), text)
            if said == "gone":
                self.assertTrue(self.job()["can_undo"])
                self.f.undo(j["id"])
                self.assertEqual((self.go()["stage"], self.conf.read_text()), ("undone", "size=0\nname=x\n"))

    def test_undo_never_overwrites_a_newer_change(self) -> None:
        j = self.plan({"type": "edit_setting", "path": "~/.config/notes/notes.conf", "find": "size=0", "replace": "size=9"}, pack={**PACK, "sections": []})
        self.f.approve(j["id"], j["hash"])
        self.go()
        self.conf.write_text("mine")
        self.f.undo(j["id"])
        j = self.go()
        self.assertEqual((j["stage"], self.conf.read_text()), ("broken", "mine"))

    def test_no_password_means_nothing_happened(self) -> None:
        self.m.password = False
        j = self.plan({"type": "install_package", "package": "cpio"})
        self.assertTrue(j["steps"][0]["root"])
        self.f.approve(j["id"], j["hash"])
        j = self.go()
        self.assertIn("password was not given", j["error"])
        self.assertEqual(len(self.m.ran), 1)                                    # and no attempt to remove it either

    def test_a_check_is_looked_at_again(self) -> None:
        self.checks = {"CE-02": False}
        j = self.plan({"type": "security_fix", "id": "CE-02"}, pack={**PACK, "kind": "check", "ref": "CE-02"})
        self.checks = {"CE-02": True}
        self.f.approve(j["id"], j["hash"])
        self.assertEqual(self.go()["stage"], "fixed")

    def test_one_fix_at_a_time_and_a_cut_off_one_says_so(self) -> None:
        a = self.plan({"type": "restart_service", "unit": "notes.service"})
        b = self.plan({"type": "restart_service", "unit": "notes.service"})
        self.f.approve(a["id"], a["hash"])
        with self.assertRaises(fx.FixError):
            self.f.approve(b["id"], b["hash"])
        self.f.store.now = lambda: __import__("time").time() + fx.STALE + 5
        self.assertEqual(fx.public(self.f.store.load(a["id"]))["stage"], "failed")

    def test_junk_answers(self) -> None:
        self.answers.append("I think you should restart it")
        self.f.start(PACK, "", "ollama")
        j = self.go()
        self.assertEqual(j["stage"], "failed")
        self.assertTrue(j["can_retry"] and "stronger model" in j["error"])


class FakeThreads:
    def __init__(self, tmp: pathlib.Path) -> None:
        self.tmp, self.status, self.made = tmp, "running", {}

    def new(self, prompt: str, **kw: Any) -> dict[str, Any]:
        self.made = {"prompt": prompt, **kw}
        self.ws = sbx.prepare(kw["project"], self.tmp / "work", 100)
        return {"id": "t1"}

    def _get(self, tid: str) -> dict[str, Any]:
        return {"id": tid}

    def public(self, t: dict[str, Any]) -> dict[str, Any]:
        return {"id": "t1", "status": self.status, "state": "done" if self.status == "done" else "running", "sandbox_path": self.ws["path"], "needs_user": None, "reason": ""}

    def diff(self, tid: str) -> dict[str, Any]:
        return sbx.diff(self.ws)


class Sends(Base):
    """A local git repository stands in for GitHub, and `gh` is pretend."""

    def setUp(self) -> None:
        super().setUp()
        self.origin = self.tmp / "origin.git"
        seed = self.tmp / "seed"
        lib = seed / "overlay/usr/local/lib/obuntu/tools"
        lib.mkdir(parents=True)
        (lib / "notes.py").write_text("SIZE = 0\n")
        (lib / "notes_tests.py").write_text("print('ok')\n")
        self.git("init", "-q", "-b", "master", str(seed))
        self.git("-C", str(seed), "add", "-A")
        self.git("-C", str(seed), "commit", "-qm", "start")
        self.git("clone", "-q", "--bare", str(seed), str(self.origin))
        self.gh: list[list[str]] = []
        self.push_ok = False
        inner = self.m

        def run_(argv: list[str], timeout: int = 60, inp: str | None = None) -> tuple[int, str]:
            if argv[0] == "gh":
                self.gh.append(argv)
                if argv[1:3] == ["api", "user"]:
                    return 0, '{"login": "me", "id": 7}'
                if argv[1] == "api" and "/forks" in argv[2]:
                    return 0, "me/obuntu"
                if argv[1] == "api":
                    return 0, "true" if self.push_ok else "false"
                return 0, "https://github.com/obuntu-os/obuntu/pull/12\n" if argv[1] == "pr" else ""
            if argv[0] == "git":
                argv = [a if not a.startswith("https://github.com/") else str(self.origin) for a in argv]
                r = subprocess.run(argv, capture_output=True, text=True)
                return r.returncode, r.stdout + r.stderr
            if argv[0] == "env":
                self.m.ran.append(argv)
                return (1, "AssertionError") if self.tests_fail and argv[-1].endswith("_tests") else (0, "")
            return inner(argv, timeout, inp)
        self.tests_fail = False
        self.f.run = run_
        self.t = FakeThreads(self.tmp)
        self.u = up.Upstream(self.f, threads=self.t, ok=lambda: self.may, src=self.tmp / "src")
        self.may = (True, "")

    def git(self, *a: str) -> str:
        return subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@t.invalid", *a], check=True, capture_output=True, text=True).stdout

    def fixed(self, **kw: Any) -> str:
        j = self.plan({"type": "restart_service", "unit": "notes.service"}, **{"fault": "obuntu", "package": "obuntu-core", **kw})
        self.f.approve(j["id"], j["hash"])
        self.go()
        return j["id"]

    def written(self, change: str = "SIZE = 9\n", **kw: Any) -> dict[str, Any]:
        jid = self.fixed(**kw)
        self.u.begin(jid)
        self.u.work(self.jobs.pop()[3])
        self.assertEqual(self.u.look(jid)["upstream"]["state"], "writing")
        w = pathlib.Path(self.t.ws["path"])
        if change:
            (w / "overlay/usr/local/lib/obuntu/tools/notes.py").write_text(change)
        (w / up.NOTE).write_text("# Notes: use the right size\n\nThe size was zero.\n")
        self.t.status = "done"
        return self.u.look(jid)

    def test_from_a_problem_to_a_draft_pull_request(self) -> None:
        j = self.written()
        d = j["upstream"]
        self.assertEqual((d["state"], d["title"], d["files"]), ("draft", "Notes: use the right size", ["overlay/usr/local/lib/obuntu/tools/notes.py"]))
        self.assertIn("+SIZE = 9", d["patch"])
        self.assertNotIn(up.NOTE, d["patch"])
        self.assertIn("python3 -m tools.notes_tests", d["body"])
        self.assertIn("written by AI", d["body"])
        self.assertTrue(all("--offline" in r for r in self.m.ran if r[0] == "env"))
        self.assertFalse(any(g[1] in ("pr", "repo") for g in self.gh))                  # nothing public yet
        with self.assertRaises(fx.FixError):
            self.u.post(j["id"], "0" * 32)
        self.u.post(j["id"], d["hash"])
        self.u.work(self.jobs.pop()[3])
        d = self.job()["upstream"]
        self.assertEqual((d["state"], d["url"]), ("posted", "https://github.com/obuntu-os/obuntu/pull/12"))
        pr = next(g for g in self.gh if g[1] == "pr")
        self.assertIn("--draft", pr)
        self.assertIn("me:fix/" + j["id"], pr)
        log = self.git("-C", str(self.origin), "log", "-1", "--format=%ae %s", "fix/" + j["id"]).strip()
        self.assertEqual(log, "7+me@users.noreply.github.com Notes: use the right size")

    def test_what_is_never_prepared(self) -> None:
        self.assertEqual(self.written(change="")["upstream"]["state"], "nothing")
        for name, change, word in (("big", "x = 1\n" * 400, "too big"), ("private", "MAIL = 'bob@example.com'\n", "private")):
            shutil.rmtree(self.tmp / "work", True)
            self.t.status = "running"
            self.assertIn(word, self.written(change=change)["upstream"]["error"], name)
        shutil.rmtree(self.tmp / "work", True)
        self.t.status, self.tests_fail = "running", True
        self.assertIn("did not pass its own test", self.written()["upstream"]["error"])

    def test_policy_and_whose_fault_it_is(self) -> None:
        jid = self.fixed()
        self.may = (False, "Your organisation has turned off problem reporting.")
        with self.assertRaises(fx.FixError):
            self.u.begin(jid)
        self.may = (True, "")
        for kw in ({"fault": "settings"}, {"fault": "app", "package": "notes"}):         # no GitHub address known for it
            jid = self.fixed(**kw)
            with self.assertRaises(fx.FixError):
                self.u.begin(jid)
        info = lambda *a: (0, "Package: rg\nHomepage: https://github.com/BurntSushi/ripgrep\n")                      # noqa: E731
        self.assertEqual(up.find_repo({"fault": "app", "package": "ripgrep"}, info), "BurntSushi/ripgrep")
        self.assertEqual(up.find_repo({"fault": "app", "package": "x; y"}, info), "")
        f = self.tmp / "ai.json"
        f.write_text('{"managed": true, "ai": {"allow_problem_reports": false}}')
        self.assertFalse(up.allowed(f)[0])


if __name__ == "__main__":
    unittest.main()
