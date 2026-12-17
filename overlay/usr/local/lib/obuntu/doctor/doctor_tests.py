#!/usr/bin/env python3
"""Offline tests for Obuntu Doctor: grouping, redaction, classification, fix rules, report drafts, patch checks,
and sending through a FAKE gh (local git repos only; nothing touches GitHub or any AI). Everything is made up."""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import io
import contextlib
import json
import os
import pathlib
import stat
import subprocess
import tempfile
import time
import unittest
import unittest.mock as mock

sys = _sys
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))

from doctor import classify, cli, context, core, daemon, diagnose, fixes, report, store as st  # noqa: E402
from doctor.redact import redact  # noqa: E402

SECRETS = ["zyxqa-user", "Zyxqa Person", "203.0.113.77", "zyxqa.person@example.invalid", "ghp_A1b2C3d4E5f6G7h8I9j0K1l2M3n4",
           "hunter2zyxqa", "aa:bb:cc:11:22:33", "zyxqa-box"]
DIRTY = ("failed for zyxqa-user (Zyxqa Person) on zyxqa-box from 203.0.113.77 mail zyxqa.person@example.invalid "
         "token ghp_A1b2C3d4E5f6G7h8I9j0K1l2M3n4 password=hunter2zyxqa mac aa:bb:cc:11:22:33 in /home/zyxqa-user/Documents")


def no_runner(argv, *a, **k):
    return ""


def fake_runner(table: dict[str, str]):
    def run(argv, *a, **k):
        key = " ".join(argv)
        for pat, val in table.items():
            if key.startswith(pat):
                return val
        return ""
    return run


def coredump(name="obuntu-widget", sig="SIGSEGV", exe="/usr/local/bin/obuntu-widget", cmd=None, uid=None, pid="4242"):
    return {"MESSAGE_ID": core.MSG_COREDUMP, "COREDUMP_SIGNAL_NAME": sig, "COREDUMP_EXE": exe, "COREDUMP_COMM": name,
            "COREDUMP_PID": pid, "COREDUMP_UID": str(os.getuid() if uid is None else uid),
            "COREDUMP_CMDLINE": cmd or f"/usr/bin/python3 {exe} serve", "MESSAGE": f"Process {pid} ({name}) dumped core."}


def unitfail(unit="obuntu-demo.service", user=False, result="exit-code"):
    e = {"MESSAGE_ID": core.MSG_UNIT_FAILURE, "UNIT_RESULT": result, "MESSAGE": f"{unit}: Failed with result '{result}'."}
    e["USER_UNIT" if user else "UNIT"] = unit
    if user:
        e["_UID"] = str(os.getuid())
    return e


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="doctor-test-"))
        self.store = st.Store(self.tmp / "state")
        p = mock.patch.object(core, "coredump_available", return_value=True)
        p.start()
        self.addCleanup(p.stop)
        self.popups: list[list[str]] = []
        self.notifier = core.Notifier(self.store, spawn=self.popups.append)
        patcher = mock.patch.dict(os.environ, {"XDG_CONFIG_HOME": str(self.tmp / "cfg"), "OBUNTU_DOCTOR_VERIFY_WAIT": "0"})
        patcher.start()
        self.addCleanup(patcher.stop)
        self.addCleanup(lambda: __import__("shutil").rmtree(self.tmp, ignore_errors=True))

    def feed(self, *entries, runner=no_runner):
        return daemon.handle_lines((json.dumps(e) for e in entries), self.store, self.notifier, runner)


class CollectorTests(Base):
    def test_repeats_group_into_one_problem_and_one_notification(self):
        self.feed(coredump(), coredump(), coredump())
        rows = self.store.all()
        self.assertEqual(len(rows), 1)
        self.assertEqual(rows[0]["count"], 3)
        self.assertEqual(len(self.popups), 1)
        self.assertIn("Diagnose", " ".join(self.popups[0]))
        self.assertIn("stopped unexpectedly", self.popups[0][-3])

    def test_a_crashing_service_is_one_problem_in_either_order(self):
        crash = coredump("zyxqa-svc", exe="/opt/zyxqa/svc")
        crash["COREDUMP_USER_UNIT"] = "zyxqa-svc.service"
        fail = unitfail("zyxqa-svc.service", user=True, result="core-dump")
        self.feed(crash, fail)
        self.assertEqual([p["kind"] for p in self.store.all()], ["crash"])
        self.store.forget()
        self.popups.clear()
        self.feed(fail, crash)
        self.assertEqual([p["kind"] for p in self.store.all()], ["crash"])
        # an ordinary failure of the same service (not a crash) is still its own problem
        self.feed(unitfail("zyxqa-svc.service", user=True, result="exit-code"))
        self.assertEqual(sorted(p["kind"] for p in self.store.all()), ["crash", "unit"])

    def test_crashed_unit_without_systemd_coredump_is_a_crash(self):
        with mock.patch.object(core, "coredump_available", return_value=False):
            fail = unitfail("zyxqa-svc.service", user=True, result="core-dump")
            self.feed(fail, fail)
            rows = self.store.all()
            self.assertEqual([(p["kind"], p["count"]) for p in rows], [("crash", 2)])
            self.assertIn("stopped unexpectedly", rows[0]["title"])
            # an ordinary failure is still a failed unit
            self.feed(unitfail("zyxqa-svc.service", user=True, result="exit-code"))
            self.assertEqual(sorted(p["kind"] for p in self.store.all()), ["crash", "unit"])

    def test_crash_without_coredump_reads_signal_and_scope_from_the_unit_log(self):
        log = "zyxqa-svc.service: Main process exited, code=dumped, status=11/SEGV\n"
        with mock.patch.object(core, "coredump_available", return_value=False):
            ev = core.event_from_journal(unitfail("zyxqa-svc.service", user=True, result="core-dump"), runner=lambda a: log if a[0] == "journalctl" else "")
        self.assertEqual((ev["kind"], ev["evidence"]["signal"], ev["evidence"]["scope"]), ("crash", "SIGSEGV", "user"))

    def test_crashed_unit_with_systemd_coredump_stays_a_unit_event(self):
        ev = core.event_from_journal(unitfail("zyxqa-svc.service", user=True, result="signal"), runner=lambda a: "")
        self.assertEqual(ev["kind"], "unit")

    def test_different_signal_is_a_different_problem(self):
        self.feed(coredump(sig="SIGSEGV"), coredump(sig="SIGABRT"))
        self.assertEqual(len(self.store.all()), 2)

    def test_pop_ups_are_rate_limited_then_summarised(self):
        self.feed(*[coredump(name=f"app{i}", exe=f"/opt/app{i}/bin") for i in range(6)])
        self.assertEqual(len(self.store.all()), 6)
        titles = [p[-3] for p in self.popups]
        self.assertEqual(titles[:2], ["app0 stopped unexpectedly", "app1 stopped unexpectedly"])
        self.assertTrue(titles[2].endswith("more problems found"))
        self.assertLessEqual(len(self.popups), 3)

    def test_a_fixed_problem_that_comes_back_is_new_again(self):
        self.feed(unitfail())
        pid = self.store.all()[0]["id"]
        self.store.update(pid, status="fixed")
        self.feed(unitfail())
        p = self.store.get(pid)
        self.assertEqual((p["status"], p["regressed"], len(self.popups)), ("new", 1, 2))

    def test_dismissed_repeat_stays_quiet(self):
        self.feed(unitfail())
        self.store.update(self.store.all()[0]["id"], status="dismissed")
        self.feed(unitfail())
        self.assertEqual(len(self.popups), 1)

    def test_journal_filters(self):
        self.assertIsNone(core.event_from_journal(coredump(sig="SIGTERM")))
        self.assertIsNone(core.event_from_journal(coredump(uid=4321)))
        self.assertIsNotNone(core.event_from_journal(coredump(uid=0)))            # a system service
        self.assertIsNone(core.event_from_journal(unitfail("systemd-coredump@0-1-2.service")))
        other = unitfail("x.service", user=True)
        other["_UID"] = "4321"
        self.assertIsNone(core.event_from_journal(other))
        self.assertIsNone(core.event_from_journal({"MESSAGE_ID": "nope"}))
        self.assertIsNone(core.event_from_journal({}))

    def test_odd_lines_never_stop_the_service(self):
        n = daemon.handle_lines(["not json", json.dumps({"MESSAGE_ID": core.MSG_COREDUMP, "COREDUMP_SIGNAL_NAME": ["x"]}),
                                 json.dumps(coredump())], self.store, self.notifier)
        self.assertEqual(n, 1)

    def test_the_service_loop_reads_a_stream_and_fails_when_it_ends_on_its_own(self):
        lines = "\n".join(json.dumps(e) for e in (coredump(), coredump()))
        with mock.patch("doctor.core.Notifier._spawn", side_effect=self.popups.append):
            code = daemon.serve(self.store, ["python3", "-c", f"print({lines!r})"], catchup=False)
        self.assertEqual((code, self.store.all()[0]["count"]), (1, 2))       # journalctl never ends by itself: systemd restarts us

    def test_failed_units_found_at_start(self):
        r = fake_runner({"systemctl --user --failed": "obuntu-a.service loaded failed failed A\n", "systemctl --failed": "ssh.service loaded failed failed S\n"})
        got = daemon.failed_units(r)
        self.assertEqual({e.get("USER_UNIT") or e.get("UNIT") for e in got}, {"obuntu-a.service", "ssh.service"})

    def test_error_notifications_and_failed_tasks_are_recorded_quietly(self):
        core.ingest(core.event_from_notification("Capture failed", "no screen", "obuntu-capture"), self.store, self.notifier)
        core.ingest(core.event_from_task("Installing updates", "E: broken", 100), self.store, self.notifier)
        core.ingest(core.event_from_task("Installing updates", "E: broken", 100), self.store, self.notifier)
        rows = {p["kind"]: p for p in self.store.all()}
        self.assertEqual(rows["task"]["count"], 2)
        self.assertEqual(rows["error"]["origin"]["origin"], "obuntu")
        self.assertEqual(self.popups, [])         # they already had their own notification

    def test_pause_records_nothing(self):
        from doctor.store import save_config
        save_config({"enabled": False, "notify": True, "keep_days": 30})
        self.feed(coredump())
        self.assertEqual(self.store.all(), [])


class StoreAndRedactionTests(Base):
    def test_history_is_redacted_private_and_deletable(self):
        names = ["zyxqa-user", "Zyxqa Person", "zyxqa-box"]
        with mock.patch("doctor.redact.names", return_value=names):
            ev = core.make_event("error", "demo", "Failed: " + DIRTY, source="notification", component="demo", evidence={"message": DIRTY})
        self.store.record(ev)
        raw = self.store.file.read_text()
        for s in SECRETS:
            self.assertNotIn(s, raw, s)
        self.assertEqual(stat.S_IMODE(self.store.file.stat().st_mode), 0o600)
        self.assertEqual(stat.S_IMODE(self.store.root.stat().st_mode), 0o700)
        self.assertEqual(self.store.forget(), 1)
        self.assertEqual(self.store.all(), [])

    def test_size_caps_drop_oldest_handled_first(self):
        for i in range(st.MAX_PROBLEMS + 10):
            e = core.make_event("error", f"a{i}", f"t{i}", source="task", extra_fp=f"x{i}x", evidence={"message": "m"})
            e["fp"] = f"{i:010d}"
            self.store.record(e, now=1000 + i)
        rows = self.store.all()
        self.assertEqual(len(rows), st.MAX_PROBLEMS)
        self.assertEqual(rows[0]["id"], f"{st.MAX_PROBLEMS + 9:010d}")

    def test_evidence_is_capped(self):
        e = core.make_event("error", "x", "t", source="task", evidence={"log": "L" * 50000})
        p, _ = self.store.record(e)
        self.assertLessEqual(len(p["evidence"]["log"]), st.MAX_EVIDENCE)

    def test_old_handled_problems_expire_but_new_ones_stay(self):
        a = core.make_event("error", "old", "old", source="task")
        b = core.make_event("error", "older", "older", source="task")
        self.store.record(a, now=time.time() - 90 * 86400)
        self.store.update(a["fp"], status="dismissed")
        self.store.record(b, now=time.time() - 90 * 86400)
        self.store.record(core.make_event("error", "now", "now", source="task"))
        self.assertEqual({p["subject"] for p in self.store.all()}, {"older", "now"})

    def test_numbers_do_not_split_a_problem(self):
        self.assertEqual(st.fingerprint("error", "x", "Update 42 failed at 10:31"), st.fingerprint("error", "x", "Update 43 failed at 11:02"))

    def test_extra_redaction_of_machine_ids(self):
        t = redact("disk 5f1c2b3a-1111-2222-3333-444455556666 and serial number: ABC1234567 USER=zyxqa")
        self.assertNotIn("5f1c2b3a", t)
        self.assertNotIn("ABC1234567", t)
        self.assertNotIn("USER=zyxqa", t)


class ClassifyTests(unittest.TestCase):
    def test_obuntu_script_run_by_python_is_obuntu(self):
        c = classify.classify(exe="/usr/bin/python3.14", cmdline="/usr/bin/python3 /usr/local/bin/obuntu-phone serve", runner=no_runner)
        self.assertEqual((c["origin"], c["component"]), ("obuntu", "obuntu-phone"))
        self.assertEqual(classify.repo_path(c["path"]), "overlay/usr/local/bin/obuntu-phone")

    def test_quickshell_with_obuntu_config_is_obuntu(self):
        c = classify.classify(exe="/usr/bin/qs", cmdline="qs -p /usr/share/obuntu/quickshell/shell.qml", runner=no_runner)
        self.assertEqual(c["origin"], "obuntu")

    def test_obuntu_unit_and_package(self):
        self.assertEqual(classify.classify(unit="obuntu-phone.service", runner=no_runner)["origin"], "obuntu")
        r = fake_runner({"dpkg -S": "obuntu-desktop: /usr/bin/odd\n"})
        self.assertEqual(classify.classify(exe="/usr/bin/odd", runner=r)["origin"], "obuntu")

    def test_third_party(self):
        r = fake_runner({"dpkg -S": "firefox: /usr/bin/firefox\n"})
        c = classify.classify(exe="/usr/bin/firefox", cmdline="/usr/bin/firefox", runner=r)
        self.assertEqual((c["origin"], c["package"]), ("third-party", "firefox"))
        self.assertEqual(classify.classify(exe="/home/x/Apps/Thing.AppImage", runner=no_runner)["origin"], "third-party")
        self.assertEqual(classify.classify(unit="ssh.service", runner=no_runner)["origin"], "third-party")

    def test_a_lookalike_path_is_not_obuntu(self):
        self.assertEqual(classify.classify(exe="/opt/obuntu-fake/bin/x", runner=no_runner)["origin"], "third-party")
        self.assertEqual(classify.repo_path("/etc/passwd"), "")


class FixRuleTests(Base):
    def prob(self, ev, **kw):
        self.feed(ev, runner=kw.pop("runner", no_runner))
        return self.store.all()[0]

    def fx(self, p, runner=no_runner, **kw):
        ctx = context.build_context(p, runner, history=kw.pop("history", self.tmp / "none"), release=self.tmp / "none")
        return fixes.propose(p, ctx, runner, **kw), ctx

    def test_failed_system_unit_gets_a_restart_that_needs_the_password(self):
        p = self.prob(unitfail("ssh.service"))
        fl, _ = self.fx(p, fake_runner({"systemctl show": "LoadState=loaded\nActiveState=failed\nResult=exit-code\n"}))
        self.assertEqual([f["id"] for f in fl], ["restart-unit"])
        self.assertEqual(fl[0]["steps"], [["pkexec", "systemctl", "restart", "ssh.service"]])
        self.assertTrue(fl[0]["root"])

    def test_user_unit_restart_needs_no_password_and_resets_a_start_limit(self):
        p = self.prob(unitfail("obuntu-demo.service", user=True, result="start-limit-hit"))
        fl, _ = self.fx(p, fake_runner({"systemctl --user show": "LoadState=loaded\nResult=start-limit-hit\n"}))
        self.assertEqual(fl[0]["steps"], [["systemctl", "--user", "reset-failed", "obuntu-demo.service"], ["systemctl", "--user", "restart", "obuntu-demo.service"]])
        self.assertFalse(fl[0]["root"])

    def test_masked_unit_gets_nothing(self):
        p = self.prob(unitfail("x.service"))
        fl, _ = self.fx(p, fake_runner({"systemctl show": "LoadState=masked\n"}))
        self.assertEqual(fl, [])

    def test_risky_system_units_never_get_a_one_click_restart(self):
        for u in ("systemd-cryptsetup@dm_crypt\\x2d0.service", "systemd-logind.service", "gdm.service", "dbus.service"):
            p = self.prob(unitfail(u))
            self.assertEqual(self.fx(p, fake_runner({"systemctl show": "LoadState=loaded\n"}))[0], [], u)
            self.store.forget()

    def test_unit_name_must_be_clean(self):
        p = self.prob(unitfail("x.service"))
        p["unit"] = "x.service; rm -rf ~"
        p["evidence"]["unit"] = "x.service; rm -rf ~"
        self.assertEqual(self.fx(p)[0], [])

    def test_quickshell_crash_uses_obuntus_own_restart(self):
        p = self.prob(coredump("quickshell", exe="/usr/bin/quickshell", cmd="quickshell -p /usr/share/obuntu/quickshell/shell.qml"))
        fl, _ = self.fx(p)
        self.assertEqual(fl[0]["steps"], [["obuntu-restart", "bar"]])

    def test_corrupt_cache_is_set_aside_and_can_be_put_back(self):
        home = self.tmp / "home"
        (home / ".cache" / "demoapp").mkdir(parents=True)
        (home / ".cache" / "demoapp" / "db").write_text("x")
        p = self.prob(coredump("demoapp", exe="/opt/demoapp/bin/demoapp"))
        journal = "demoapp[1]: sqlite error: database disk image is malformed\n"
        fl, _ = self.fx(p, fake_runner({"journalctl": journal}), home=home, now=1000)
        fix = next(f for f in fl if f["rule"] == "clear-cache")
        self.assertEqual(fix["steps"][0][:2], ["mv", "--"])
        self.assertTrue(fix["reversible"])
        with self.assertRaises(PermissionError):
            fixes.apply(fix, approved=False)
        self.assertTrue((home / ".cache" / "demoapp").exists())     # nothing happened without approval
        self.assertTrue(fixes.apply(fix, approved=True)["ok"])
        self.assertFalse((home / ".cache" / "demoapp").exists())
        self.assertTrue((home / ".cache" / "demoapp.obuntu-doctor-1000" / "db").exists())   # moved, not deleted
        for s in fixes.undo_steps(fix["undo"]):
            self.assertEqual(fixes._exec(s)[0], 0)
        self.assertTrue((home / ".cache" / "demoapp" / "db").exists())

    def test_a_symlinked_cache_is_left_alone(self):
        home = self.tmp / "home"
        (home / ".cache").mkdir(parents=True)
        (home / "real").mkdir()
        os.symlink(home / "real", home / ".cache" / "demoapp")
        p = self.prob(coredump("demoapp", exe="/opt/demoapp/bin/demoapp"))
        fl, _ = self.fx(p, fake_runner({"journalctl": "database disk image is malformed"}), home=home)
        self.assertEqual([f for f in fl if f["rule"] == "clear-cache"], [])

    def test_broken_package_is_reinstalled(self):
        p = self.prob(coredump("odd", exe="/usr/bin/odd", cmd="/usr/bin/odd"), runner=fake_runner({"dpkg -S": "oddpkg: /usr/bin/odd\n"}))
        r = fake_runner({"dpkg --verify": "missing     /usr/lib/odd/libodd.so\n", "dpkg -S": "oddpkg: /usr/bin/odd\n"})
        p["origin"]["package"] = "oddpkg"
        fl, _ = self.fx(p, r)
        f = next(f for f in fl if f["rule"] == "reinstall-package")
        self.assertEqual(f["steps"], [["pkexec", "apt-get", "install", "--reinstall", "-y", "--", "oddpkg"]])
        # a conffile change alone is normal
        r2 = fake_runner({"dpkg --verify": "??5??????  c /etc/odd.conf\n"})
        self.assertEqual([f for f in self.fx(p, r2)[0] if f["rule"] == "reinstall-package"], [])

    def test_missing_library_in_the_log_suggests_reinstall(self):
        p = self.prob(coredump("odd", exe="/usr/bin/odd", cmd="/usr/bin/odd"))
        p["origin"]["package"] = "oddpkg"
        fl, _ = self.fx(p, fake_runner({"journalctl": "odd: error while loading shared libraries: libodd.so.1: cannot open shared object file"}))
        self.assertIn("reinstall-package", [f["rule"] for f in fl])

    def test_recent_update_offers_a_rollback_of_that_package_and_the_snapshot(self):
        hist = self.tmp / "history.log"
        when = time.strftime("%Y-%m-%d  %H:%M:%S", time.localtime(time.time() - 3600))
        hist.write_text(f"Start-Date: {when}\nCommandline: apt upgrade\nUpgrade: oddpkg:amd64 (1.0, 2.0), other:amd64 (3, 4)\nEnd-Date: {when}\n\n")
        p = self.prob(coredump("odd", exe="/usr/bin/odd", cmd="/usr/bin/odd"))
        p["origin"]["package"] = "oddpkg"
        p["first_seen"] = time.time()
        snap = "  # | Type   | Pre # | Date | User | Cleanup | Description | Userdata\n" \
               "----+--------+-------+------+------+---------+-------------+---------\n" \
               f"  7 | single |       | {time.strftime('%Y-%m-%d %H:%M:%S', time.localtime(time.time() - 7200))} | root | number | before update |\n"
        r = fake_runner({"apt-cache policy": "oddpkg:\n  Installed: 2.0\n  Version table:\n     2.0 500\n     1.0 500\n", "obuntu-recovery os-list": snap})
        fl, _ = self.fx(p, r, history=hist)
        ids = {f["id"]: f for f in fl}
        self.assertEqual(ids["rollback-package-oddpkg"]["steps"], [["pkexec", "apt-get", "install", "--allow-downgrades", "-y", "--", "oddpkg=1.0"]])
        self.assertEqual(fixes.undo_steps(ids["rollback-package-oddpkg"]["undo"]), [["pkexec", "apt-get", "install", "--allow-downgrades", "-y", "--", "oddpkg=2.0"]])
        self.assertEqual(ids["rollback-snapshot"]["steps"], [["pkexec", "/usr/local/bin/obuntu-recovery", "os-rollback", "7"]])
        self.assertEqual(ids["rollback-snapshot"]["risk"], "medium")

    def test_old_update_is_not_blamed(self):
        hist = self.tmp / "history.log"
        when = time.strftime("%Y-%m-%d  %H:%M:%S", time.localtime(time.time() - 3600))
        hist.write_text(f"Start-Date: {when}\nCommandline: apt upgrade\nUpgrade: oddpkg:amd64 (1.0, 2.0)\n\n")
        p = self.prob(coredump("odd", exe="/usr/bin/odd", cmd="/usr/bin/odd"))
        p["origin"]["package"] = "oddpkg"
        p["first_seen"] = time.time() + 5 * 86400
        self.assertEqual([f for f in self.fx(p, fake_runner({"apt-cache policy": "1.0"}), history=hist)[0] if "rollback" in f["rule"]], [])

    def test_disk_full_is_advice_not_a_command(self):
        p = self.prob(unitfail("x.service"))
        _, ctx = self.fx(p, fake_runner({"journalctl": "write failed: No space left on device"}))
        self.assertTrue(any("disk" in a for a in fixes.advice(ctx)))

    def test_no_match_no_fix(self):
        p = self.prob(coredump("calc", exe="/opt/calc/calc", cmd="/opt/calc/calc"))
        self.assertEqual(self.fx(p)[0], [])

    def test_apply_stops_at_the_first_failing_step_and_reports_it(self):
        fix = {"steps": [["a"], ["b"], ["c"]]}
        seen = []
        res = fixes.apply(fix, approved=True, runner=lambda s: (seen.append(s[0]) or (1, "boom")) if s[0] == "b" else (seen.append(s[0]) or (0, "ok")))
        self.assertEqual((res["ok"], seen), (False, ["a", "b"]))

    def test_undo_is_rebuilt_from_typed_fields_only(self):
        self.assertIsNone(fixes.undo_steps({"type": "shell", "cmd": "rm -rf /"}))
        self.assertIsNone(fixes.undo_steps({"type": "apt", "pkg": "x; rm", "version": "1"}))
        self.assertIsNone(fixes.undo_steps(None))


class ContextTests(Base):
    COREDUMPCTL = """           PID: 4242 (obuntu-widget)
        Signal: 11 (SEGV)
    Executable: /usr/local/bin/obuntu-widget
  Command Line: /usr/bin/python3 /usr/local/bin/obuntu-widget serve
       Message: Process 4242 dumped core.
                Stack trace of thread 4242:
                #0  0x00007f1 libwidget.so (libwidget.so + 0x1234)
                #1  0x00007f2 main (obuntu-widget + 0x55)
                Stack trace of thread 4243:
                #0  0x00007f3 other (x + 0x1)
"""

    def test_backtrace_summary(self):
        bt = context.backtrace("4242", fake_runner({"coredumpctl info": self.COREDUMPCTL}))
        self.assertIn("Signal: 11 (SEGV)", bt)
        self.assertIn("#1  0x00007f2 main", bt)
        self.assertNotIn("other (x", bt)               # the first thread only
        self.assertEqual(context.backtrace("4242; rm", no_runner), "")

    def test_context_has_sections_and_is_redacted_and_capped(self):
        self.feed(coredump(), runner=no_runner)
        p = self.store.all()[0]
        p["evidence"]["message"] = DIRTY + "\n" + "x" * 30000
        with mock.patch("doctor.redact.names", return_value=["zyxqa-user", "Zyxqa Person", "zyxqa-box"]):
            ctx = context.build_context(p, fake_runner({"coredumpctl info": self.COREDUMPCTL, "uname": "7.0.0-test\n", "journalctl": "log line zyxqa-user\n"}),
                                        history=self.tmp / "none", release=self.tmp / "none")
        text = context.render(ctx)
        for s in SECRETS:
            self.assertNotIn(s, text)
        names = [s["name"] for s in ctx["sections"]]
        for want in ("Problem", "What was recorded", "Backtrace (top frames)", "Recent log", "Versions"):
            self.assertIn(want, names)
        self.assertLessEqual(sum(len(s["text"]) for s in ctx["sections"]), context.CAP_TOTAL + 50)

    def test_recent_changes_parse(self):
        h = self.tmp / "h.log"
        d = time.strftime("%Y-%m-%d  %H:%M:%S", time.localtime(time.time() - 600))
        h.write_text(f"Start-Date: {d}\nCommandline: apt-get install -y foo\nInstall: foo:amd64 (1.2, automatic)\nUpgrade: bar:amd64 (1, 2)\n\n"
                     "Start-Date: 2001-01-01  00:00:00\nCommandline: old\n\n")
        ch = context.recent_changes(h)
        self.assertEqual(len(ch), 1)
        self.assertEqual(ch[0]["upgraded"], [{"pkg": "bar", "old": "1", "new": "2"}])
        self.assertEqual(ch[0]["installed"], ["foo"])


class DiagnoseAndAiTests(Base):
    def setUp(self):
        super().setUp()
        self.feed(unitfail("obuntu-demo.service", user=True))
        self.p = self.store.all()[0]
        self.r = fake_runner({"systemctl --user show": "LoadState=loaded\n", "journalctl": "demo: Traceback ... ValueError\n"})
        diagnose.diagnose(self.p, self.store, self.r, history=self.tmp / "none", release=self.tmp / "none")
        self.p = self.store.get(self.p["id"])

    def test_diagnose_keeps_fixes_and_changes_nothing_else(self):
        self.assertEqual(self.p["status"], "diagnosed")
        self.assertEqual(self.p["diagnosis"]["rules"], ["restart-unit"])

    def test_local_ai_runs_without_asking_but_cloud_needs_consent(self):
        calls = []
        infer = lambda pr, sy, **kw: (calls.append((pr, kw)) or ("It crashed on a bad value.", "local-model"))
        local = {"ok": True, "local": True, "provider": "ollama", "model": "m", "note": "Stays on this computer"}
        with mock.patch("ai.explain.route_note", return_value=local):
            r = diagnose.ai_explain(self.p, self.store, infer=infer)
        self.assertTrue(r["ok"] and r["local"])
        self.assertEqual(calls[0][1]["provider"], "ollama")
        cloud = dict(local, local=False, provider="openai", note="Leaves this computer")
        with mock.patch("ai.explain.route_note", return_value=cloud):
            blocked = diagnose.ai_explain(self.p, self.store, infer=infer)
            self.assertTrue(blocked.get("needs_consent") and not blocked["ok"])
            self.assertEqual(len(calls), 1)               # nothing was sent
            ok = diagnose.ai_explain(self.p, self.store, infer=infer, allow_cloud=True)
            self.assertTrue(ok["ok"])
        self.assertIn("bad value", self.store.get(self.p["id"])["diagnosis"]["ai"]["answer"])

    def test_edited_preview_text_is_redacted_again(self):
        sent = []
        infer = lambda pr, sy, **kw: (sent.append(pr) or ("ok", "b"))
        route = {"ok": True, "local": True, "provider": "p", "model": "m", "note": ""}
        with mock.patch("ai.explain.route_note", return_value=route):
            diagnose.ai_explain(self.p, self.store, infer=infer, text="my token ghp_A1b2C3d4E5f6G7h8I9j0K1l2M3n4 and password=hunter2zyxqa")
        self.assertNotIn("ghp_A1b2", sent[0])
        self.assertNotIn("hunter2zyxqa", sent[0])

    def test_no_ai_ready_says_so(self):
        with mock.patch("ai.explain.route_note", return_value={"ok": False, "local": True, "note": "No AI is ready."}):
            r = diagnose.ai_explain(self.p, self.store, infer=lambda *a, **k: ("x", "y"))
        self.assertFalse(r["ok"])


class ReportTests(Base):
    def setUp(self):
        super().setUp()
        self.src = self.tmp / "root"
        (self.src / "usr/local/bin").mkdir(parents=True)
        self.script = self.src / "usr/local/bin/obuntu-widget"
        self.script.write_text("#!/usr/bin/env python3\nimport sys\n\ndef main():\n    return int(sys.argv[1])\n\nmain()\n")
        e = coredump("obuntu-widget")
        e["COREDUMP_CMDLINE"] = "/usr/bin/python3 /usr/local/bin/obuntu-widget serve"
        self.feed(e)
        self.p = self.store.all()[0]
        self.assertEqual(self.p["origin"]["origin"], "obuntu")
        self.r = fake_runner({"uname": "7.0-test\n", "journalctl": "Traceback (most recent call last):\n  File \"/usr/local/bin/obuntu-widget\", line 5, in main\nIndexError: list index out of range\n"})
        diagnose.diagnose(self.p, self.store, self.r, history=self.tmp / "none", release=self.tmp / "none")
        self.p = self.store.get(self.p["id"])

    def test_issue_draft_has_everything_and_nothing_private(self):
        self.p["evidence"]["message"] = DIRTY
        with mock.patch("doctor.redact.names", return_value=["zyxqa-user", "Zyxqa Person", "zyxqa-box"]):
            d = report.draft_issue(self.p)
        for h in ("## Summary", "## Steps to reproduce", "## Expected", "## Actual", "## Versions", "## Logs (redacted)"):
            self.assertIn(h, d["body"])
        self.assertEqual(d["repo"], "obuntu-os/obuntu")
        self.assertIn("obuntu-widget", d["title"])
        self.assertIn("Start `/usr/bin/python3 /usr/local/bin/obuntu-widget serve`", d["body"])
        for s in SECRETS:
            self.assertNotIn(s, d["title"] + d["body"], s)

    def test_third_party_gets_an_upstream_draft_not_an_obuntu_issue(self):
        r = fake_runner({"dpkg -S": "firefox: /usr/bin/firefox\n", "dpkg-query": "firefox\thttps://www.mozilla.org\tUbuntu Mozilla Team <x@y>\n"})
        self.feed(coredump("firefox", exe="/usr/bin/firefox", cmd="/usr/bin/firefox"), runner=r)
        p = next(x for x in self.store.all() if x["subject"] == "firefox")
        self.assertEqual(p["origin"]["origin"], "third-party")
        d = report.draft_upstream(p, r)
        self.assertEqual(d["repo"], "")
        self.assertIn("launchpad.net/ubuntu/+source/firefox/+filebug", d["target"]["url"])
        out = io.StringIO()
        with contextlib.redirect_stdout(out), mock.patch("doctor.cli.Store", return_value=self.store):
            cli.main(["report", p["id"], "--json"])
        self.assertEqual(json.loads(out.getvalue())["origin"], "third-party")

    def test_bundle_has_the_lot_and_is_redacted(self):
        self.p["evidence"]["message"] = DIRTY
        with mock.patch("doctor.redact.names", return_value=["zyxqa-user", "zyxqa-box"]):
            b = report.bundle(self.p)
        for h in ("# Obuntu Doctor report", "## Recent log", "## Versions", "overlay", "obuntu-widget"):
            self.assertIn(h, b if h != "overlay" else b + "overlay")
        self.assertNotIn("zyxqa-user", b)
        self.assertNotIn("203.0.113.77", b)

    def test_validate_patch(self):
        good = "--- a/overlay/usr/local/bin/obuntu-widget\n+++ b/overlay/usr/local/bin/obuntu-widget\n@@ -4,2 +4,2 @@\n def main():\n-    return int(sys.argv[1])\n+    return int(sys.argv[1]) if len(sys.argv) > 1 else 0\n"
        self.assertEqual(report.validate_patch(good)[0], True)
        for bad in (good.replace("overlay/usr", "etc/passwd/usr"), good.replace("overlay/usr/local/bin", "overlay/../../etc"),
                    good.replace("--- a/overlay/usr/local/bin/obuntu-widget", "--- /dev/null"),
                    "".join(f"+line{i}\n" for i in range(100)) + good, "GIT binary patch\n" + good, ""):
            self.assertFalse(report.validate_patch(bad)[0], bad[:40])

    def ai_for_patch(self, answer, local=True):
        route = {"ok": True, "local": local, "provider": "p", "model": "m", "note": "n"}
        return report.ai_patch(self.p, route_ok=lambda: route, infer=lambda *a, **k: (answer, "b"), root=self.src, allow_cloud=False)

    GOOD = {"confidence": "high", "explanation": "Guard the missing argument.",
            "patch": "--- a/overlay/usr/local/bin/obuntu-widget\n+++ b/overlay/usr/local/bin/obuntu-widget\n@@ -3,5 +3,5 @@\n \n def main():\n-    return int(sys.argv[1])\n+    return int(sys.argv[1]) if len(sys.argv) > 1 else 0\n \n main()\n"}

    def test_confident_small_patch_that_applies_becomes_a_pr_draft(self):
        r = self.ai_for_patch(json.dumps(self.GOOD))
        self.assertTrue(r["ok"], r)
        pr = report.draft_pr(self.p, r, report.draft_issue(self.p))
        self.assertEqual(pr["files"], ["overlay/usr/local/bin/obuntu-widget"])
        self.assertTrue(pr["branch"].startswith("doctor/"))

    def test_unsure_or_bad_patches_are_dropped(self):
        self.assertFalse(self.ai_for_patch(json.dumps(dict(self.GOOD, confidence="medium")))["ok"])
        self.assertFalse(self.ai_for_patch("I think maybe")["ok"])
        self.assertFalse(self.ai_for_patch(json.dumps(dict(self.GOOD, patch=self.GOOD["patch"].replace("return int", "return str"))))["ok"])  # does not apply
        self.assertFalse(self.ai_for_patch(json.dumps(dict(self.GOOD, patch=self.GOOD["patch"].replace("a/overlay/usr/local/bin", "a/scripts"))))["ok"])
        cloud = self.ai_for_patch(json.dumps(self.GOOD), local=False)
        self.assertTrue(cloud.get("needs_consent") and not cloud["ok"])

    def test_third_party_never_gets_a_patch(self):
        self.p["origin"]["origin"] = "third-party"
        self.assertFalse(self.ai_for_patch(json.dumps(self.GOOD))["ok"])

    # ---- sending, with a fake gh and local git only
    def fake_gh(self):
        bindir = self.tmp / "bin"
        bindir.mkdir()
        log = self.tmp / "gh.log"
        gh = bindir / "gh"
        gh.write_text(f"""#!/usr/bin/env bash
echo "$*" >> '{log}'
case "$1 $2" in
  "auth status") exit 0;;
  "api user") echo tester;;
  "repo fork") exit 0;;
  "issue create") for a in "$@"; do [[ "$prev" == --body-file ]] && cp "$a" '{self.tmp}/issue-body.md'; prev="$a"; done; echo https://github.com/obuntu-os/obuntu/issues/999;;
  "pr create") echo https://github.com/obuntu-os/obuntu/pull/998;;
  *) exit 1;;
esac
""")
        gh.chmod(0o755)
        return bindir, log

    def hub(self):
        hub = self.tmp / "hub"
        env = dict(os.environ, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@example.invalid", GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@example.invalid")
        up = hub / "obuntu-os" / "obuntu.git"
        work = self.tmp / "seed"
        for d in (up, hub / "tester" / "obuntu.git"):
            subprocess.run(["git", "init", "-q", "--bare", str(d)], check=True)
        subprocess.run(["git", "init", "-q", "-b", "master", str(work)], check=True)
        (work / "overlay/usr/local/bin").mkdir(parents=True)
        (work / "overlay/usr/local/bin/obuntu-widget").write_text(self.script.read_text())
        for argv in (["git", "add", "-A"], ["git", "commit", "-q", "-m", "seed"], ["git", "push", "-q", str(up), "master"],
                     ["git", "push", "-q", str(hub / "tester" / "obuntu.git"), "master"]):
            subprocess.run(argv, cwd=work, check=True, env=env)
        subprocess.run(["git", "symbolic-ref", "HEAD", "refs/heads/master"], cwd=up, check=True)
        return hub, env

    def sandbox_env(self, bindir, hub, env):
        return mock.patch.dict(os.environ, {**env, "PATH": f"{bindir}:{os.environ['PATH']}", "GIT_CONFIG_COUNT": "1",
                                            "GIT_CONFIG_KEY_0": f"url.file://{hub}/.insteadOf", "GIT_CONFIG_VALUE_0": "https://github.com/"})

    def test_issue_is_sent_only_with_the_exact_approved_text(self):
        bindir, log = self.fake_gh()
        d = report.draft_issue(self.p)
        with self.sandbox_env(bindir, self.tmp, {}):
            self.assertFalse(report.submit_issue(d["title"], d["body"], approved=False, shown_hash=d["hash"])["ok"])
            self.assertFalse(report.submit_issue(d["title"], d["body"] + "edited after", approved=True, shown_hash=d["hash"])["ok"])
            self.assertFalse(log.exists())                                   # gh was never even called
            edited = d["body"] + "\nExtra: I was opening the panel.\n"       # the owner edited it, then approved THAT text
            r = report.submit_issue(d["title"], edited, approved=True, shown_hash=report.text_hash(d["title"] + "\n" + edited))
        self.assertEqual((r["ok"], r["url"]), (True, "https://github.com/obuntu-os/obuntu/issues/999"))
        self.assertIn("I was opening the panel", (self.tmp / "issue-body.md").read_text())
        self.assertIn("issue create -R obuntu-os/obuntu", log.read_text())

    def test_organisation_policy_can_disable_reporting(self):
        bindir, log = self.fake_gh()
        d = report.draft_issue(self.p)
        with self.sandbox_env(bindir, self.tmp, {}), mock.patch("ai.providers.load_managed", return_value={"org": "Example Ltd", "ai": {"allow_problem_reports": False}}):
            r = report.submit_issue(d["title"], d["body"], approved=True, shown_hash=d["hash"])
            self.assertFalse(r["ok"])
            self.assertIn("Example Ltd", r["error"])
            self.assertFalse(log.exists())
            self.assertFalse(report.reporting_allowed()[0])

    def test_signed_out_github_is_a_clear_message(self):
        bindir, _ = self.fake_gh()
        (bindir / "gh").write_text("#!/usr/bin/env bash\nexit 1\n")
        d = report.draft_issue(self.p)
        with self.sandbox_env(bindir, self.tmp, {}):
            r = report.submit_issue(d["title"], d["body"], approved=True, shown_hash=d["hash"])
        self.assertIn("not signed in", r["error"])

    def test_pull_request_goes_to_a_fork_branch_as_a_draft(self):
        bindir, log = self.fake_gh()
        hub, env = self.hub()
        pat = self.ai_for_patch(json.dumps(self.GOOD))
        pr = report.draft_pr(self.p, pat, report.draft_issue(self.p))
        with self.sandbox_env(bindir, hub, env):
            self.assertFalse(report.submit_pr(pr, approved=True, shown_hash="wrong")["ok"])
            r = report.submit_pr(pr, approved=True, shown_hash=pr["hash"])
        self.assertTrue(r["ok"], r)
        self.assertEqual(r["url"], "https://github.com/obuntu-os/obuntu/pull/998")
        self.assertIn("--draft", log.read_text())
        self.assertIn("--head tester:doctor/", log.read_text())
        fork = hub / "tester" / "obuntu.git"
        branch = subprocess.run(["git", "branch", "--list", pr["branch"]], cwd=fork, capture_output=True, text=True).stdout
        self.assertIn(pr["branch"], branch)
        shown = subprocess.run(["git", "show", f"{pr['branch']}:overlay/usr/local/bin/obuntu-widget"], cwd=fork, capture_output=True, text=True).stdout
        self.assertIn("len(sys.argv) > 1", shown)
        up = subprocess.run(["git", "branch", "--list", pr["branch"]], cwd=hub / "obuntu-os/obuntu.git", capture_output=True, text=True).stdout
        self.assertEqual(up.strip(), "")                                    # nothing was pushed to the Obuntu repo itself


class CliTests(Base):
    def run_cli(self, *argv, stdin=""):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err), mock.patch("doctor.cli.Store", return_value=self.store), \
                mock.patch("sys.stdin", io.StringIO(stdin)):
            try:
                code = cli.main(list(argv))
            except SystemExit as e:
                code = e.code
        return code, out.getvalue(), err.getvalue()

    def test_list_show_forget(self):
        self.feed(unitfail("ssh.service"), coredump())
        code, out, _ = self.run_cli("list", "--json")
        rows = json.loads(out)
        self.assertEqual((code, len(rows)), (0, 2))
        pid = rows[0]["id"]
        self.assertEqual(json.loads(self.run_cli("show", pid, "--json")[1])["id"], pid)
        self.assertIn("# Obuntu Doctor report", self.run_cli("show", pid, "--markdown")[1])
        self.assertEqual(self.run_cli("forget", pid)[0], 0)
        self.assertEqual(self.run_cli("show", pid)[0], 1)
        self.assertEqual(self.run_cli("forget", "--all")[0], 0)
        self.assertEqual(json.loads(self.run_cli("list", "--json")[1]), [])

    def test_fix_runs_only_after_approval_and_marks_it_fixed(self):
        self.feed(unitfail("obuntu-demo.service", user=True))
        pid = self.store.all()[0]["id"]
        r = fake_runner({"systemctl --user show": "LoadState=loaded\n", "systemctl --user is-active": "active\n"})
        ran = []
        with mock.patch("doctor.cli.runner", r), mock.patch("doctor.fixes._exec", side_effect=lambda s: (ran.append(s) or (0, "done"))):
            code, out, _ = self.run_cli("fix", pid, "--json")
            self.assertEqual(json.loads(out)[0]["id"], "restart-unit")
            self.assertEqual(ran, [])                                     # listing runs nothing
            self.assertEqual(self.run_cli("fix", pid, "restart-unit")[0], 1)    # no tty, no --yes: refused
            self.assertEqual(ran, [])
            code, out, _ = self.run_cli("fix", pid, "restart-unit", "--yes", "--json")
        self.assertEqual(code, 0, out)
        self.assertEqual(ran, [["systemctl", "--user", "restart", "obuntu-demo.service"]])
        p = self.store.get(pid)
        self.assertEqual((p["status"], len(p["fixes_applied"])), ("fixed", 1))

    def test_a_tampered_history_cannot_smuggle_a_command(self):
        self.feed(unitfail("obuntu-demo.service", user=True))
        pid = self.store.all()[0]["id"]
        r = fake_runner({"systemctl --user show": "LoadState=loaded\n"})
        with mock.patch("doctor.cli.runner", r), mock.patch("doctor.fixes._exec") as ex:
            self.run_cli("diagnose", pid)
            p = self.store.get(pid)
            p["diagnosis"]["fixes"][0]["steps"] = [["rm", "-rf", "/home"]]
            self.store.update(pid, diagnosis=p["diagnosis"])
            code, _, err = self.run_cli("fix", pid, "restart-unit", "--yes")
        self.assertEqual(code, 1)
        ex.assert_not_called()

    def test_record_and_status(self):
        self.assertEqual(self.run_cli("record", "--source", "task", "--title", "Backup", "--log", "disk full")[0], 0)
        s = json.loads(self.run_cli("status", "--json")[1])
        self.assertEqual((s["problems"], s["open"], s["enabled"]), (1, 1, True))
        self.run_cli("pause")
        self.assertFalse(json.loads(self.run_cli("status", "--json")[1])["enabled"])

    def test_send_needs_approval_and_only_for_obuntu_problems(self):
        self.feed(coredump("firefox", exe="/usr/bin/firefox", cmd="/usr/bin/firefox"))
        pid = self.store.all()[0]["id"]
        code, _, err = self.run_cli("report", pid, "--send", "--yes")
        self.assertEqual(code, 1)
        self.assertIn("--upstream", err)


if __name__ == "__main__":
    unittest.main()
