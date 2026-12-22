"""Tests for the Security Center report (security/center.py): plain words, what Obuntu handles itself, what fixes change."""
import pathlib as _pl  # noqa: E402
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import unittest

from security import center


def chk(cid, ok, detail="", fail_name=""):
    return {"id": cid, "pass": ok, "name": cid, "fail_name": fail_name or cid + " failed", "detail": detail}


GOOD = [chk(i, True) for i in ("OS-01", "CE-01", "CE-02", "CE-04", "CE-05", "CE-06", "CE-07", "CE-08", "SY-01", "AV-01",
                               "VS-01", "VS-02", "VS-03", "VS-04", "VS-05")]


def diag(*fails, **extra):
    ids = {c["id"] for c in fails}
    d = {"checks": [c for c in GOOD if c["id"] not in ids] + list(fails), "pending_security": 0, "pending_total": 0}
    d.update(extra)
    return d


class Center(unittest.TestCase):
    def test_all_good(self):
        r = center.build(diag(), auto_by=1_800_000_000)
        self.assertEqual((r["headline"], r["state"], r["actions"]), ("This computer is protected", "ok", 0))
        self.assertTrue(all(a["state"] == "ok" for a in r["areas"]))
        self.assertEqual(r["subline"], "Everything is up to date.")

    def test_waiting_updates_are_handled_in_the_background_not_a_failure(self):
        d = diag(chk("CE-03", False, "5 security / 11 total pending"), pending_security=5, pending_total=11,
                 pending_security_pkgs=["libkrb5-3", "krb5-locales"])
        r = center.build(d, auto_by=1_800_000_000)
        f = next(f for a in r["areas"] for f in a["findings"] if f["id"] == "CE-03")
        self.assertEqual(f["state"], "auto")
        self.assertIn("Installing automatically by", f["text"])
        self.assertEqual(r["state"], "ok", "nothing needs the person")
        self.assertIn("handling 1 thing", r["subline"])
        self.assertIn("Installs 11 waiting updates (5 security): libkrb5-3, krb5-locales.", f["fix"]["changes"])
        # with the background updater off, the same is something to do
        f2 = next(f for a in center.build(d, auto_by=None)["areas"] for f in a["findings"] if f["id"] == "CE-03")
        self.assertEqual(f2["state"], "action")

    def test_a_fix_says_what_it_changes_and_the_commands(self):
        r = center.build(diag(chk("CE-04", False, "Disabled", "The firewall is off")))
        f = next(f for a in r["areas"] for f in a["findings"] if f["id"] == "CE-04")
        self.assertEqual((f["state"], f["title"]), ("action", "Firewall"))
        self.assertIn("Blocks incoming connections you have not allowed.", f["fix"]["changes"])
        self.assertTrue(any("ufw" in c for c in f["fix"]["commands"]))
        self.assertEqual(r["headline"], "1 thing needs you")
        self.assertEqual(r["fixable"], 1)

    def test_a_check_without_an_automatic_fix_says_what_to_do(self):
        r = center.build(diag(chk("CE-06", False, "SecureBoot disabled", "Secure Boot is off")))
        f = next(f for a in r["areas"] for f in a["findings"] if f["id"] == "CE-06")
        self.assertIsNone(f["fix"])
        self.assertIn("Secure Boot", f["manual"])

    def test_pro_only_fixes_without_a_backport_are_waiting_not_a_task(self):
        po = {"suite_enabled": True, "open": [{"usn": "USN-1", "source": "ffmpeg", "state": "no-backport-yet", "cves": 2}]}
        r = center.build(diag(chk("VS-01", False, "1 without an Obuntu backport yet"), vulnscan={"pro_only": po}))
        f = next(f for a in r["areas"] for f in a["findings"] if f["id"] == "VS-01")
        self.assertEqual(f["state"], "auto")
        self.assertIsNone(f["fix"], "turning backports on again would change nothing")
        self.assertIn("USN-1 (ffmpeg): 2 CVEs", f["detail"])
        self.assertEqual(f["text"], "1 fix exists only in Ubuntu Pro so far. Obuntu publishes its own signed copies where it can; they "
                                    "install automatically.", "an index without progress data must not promise a copy")

    def test_pro_only_fixes_say_what_obuntu_does_per_package(self):
        po = {"suite_enabled": True, "open": [
            {"usn": "USN-1", "source": "ffmpeg", "state": "no-backport-yet", "cves": 15, "confined_by": "obuntu-mpv",
             "progress": {"state": "no-public-fix", "note": "no public fix exists yet for CVE-1"}},
            {"usn": "USN-2", "source": "qt6-base", "state": "no-backport-yet", "cves": 1,
             "progress": {"state": "in-review", "note": "Obuntu's backport is built and tested; it waits for review"}},
            {"usn": "USN-4", "source": "libgme", "state": "no-backport-yet", "cves": 1,
             "progress": {"state": "build-failed", "note": "the automatic build failed"}},
            {"usn": "USN-3", "source": "tesseract", "state": "no-backport-yet", "cves": 3, "confined_by": "obuntu-tesseract",
             "progress": {"state": "blocked", "note": "held back: accepted risk"}}]}
        r = center.build(diag(chk("VS-01", False, "4 without an Obuntu backport yet"), vulnscan={"pro_only": po}))
        f = next(f for a in r["areas"] for f in a["findings"] if f["id"] == "VS-01")
        self.assertEqual(f["state"], "auto")
        self.assertEqual(f["text"], "4 fixes exist only in Ubuntu Pro so far: 1 on the way as signed Obuntu copies, 1 with no public "
                                    "patch for this version yet, 1 needing work by hand, 1 held back. Nothing for you to do; copies install "
                                    "automatically when ready.")
        self.assertIn("Limited by AppArmor meanwhile: ffmpeg, tesseract.", f["detail"])
        self.assertIn("USN-1 (ffmpeg): 15 CVEs: no public fix exists yet for CVE-1", f["detail"])
        self.assertIn("USN-2 (qt6-base): 1 CVE: Obuntu's backport", f["detail"])

    def test_a_ready_obuntu_backport_installs_itself(self):
        po = {"suite_enabled": True, "open": [{"usn": "USN-1", "source": "ffmpeg", "state": "no-backport-yet", "cves": 2},
                                              {"usn": "USN-2", "source": "game-music-emu", "state": "backport-available", "cves": 4}]}
        d = diag(chk("VS-01", False, "x", "Security fixes are only available in Ubuntu Pro"), vulnscan={"pro_only": po})
        f = next(f for a in center.build(d, auto_by=1_800_000_000)["areas"] for f in a["findings"] if f["id"] == "VS-01")
        self.assertEqual(f["state"], "auto")
        self.assertRegex(f["text"], r"^Obuntu's own signed fix for game-music-emu is ready and installs automatically by \d\d:\d\d\. 1 more is waiting for a copy\.$")
        f = next(f for a in center.build(d, auto_by=None)["areas"] for f in a["findings"] if f["id"] == "VS-01")
        self.assertEqual(f["state"], "action", "nothing installs it by itself, so it needs the person")

    def test_the_line_under_the_headline_never_contradicts_it(self):
        r = center.build(diag(chk("CE-06", False, "SecureBoot disabled", "Secure Boot is off")))
        self.assertEqual((r["headline"], r["subline"]), ("1 thing needs you", "Everything else is good."))

    def test_rootkit_findings_and_trivy(self):
        mw = {"mode": "full", "quarantine_count": 0, "last_rootkit": {"explained": [
            {"level": "expected", "title": "New user account 'clamav'", "text": "x", "detail": []},
            {"level": "look", "title": "Hidden file in a system folder", "text": "/etc/.x appeared", "detail": []}]}}
        tv = {"installed": True, "critical": 1, "high": 2, "kev": 0, "unfixable_critical_high": 4, "timestamp": "2026-12-15T12:58"}
        r = center.build(diag(), malware=mw, trivy=tv)
        areas = {a["id"]: a for a in r["areas"]}
        self.assertEqual([f["state"] for f in areas["malware"]["findings"] if f["id"] == "RK"], ["ok", "action"])
        t = next(f for f in areas["vulns"]["findings"] if f["id"] == "TRIVY")
        self.assertEqual((t["state"], t["text"]), ("action", "3 Critical/High issues with a fix available."))
        self.assertTrue(t["fix"]["commands"])
        self.assertEqual(r["actions"], 2)

    def test_restart_needed(self):
        r = center.build(dict(diag(), reboot_required=True), reboot_pkgs=["linux-image-7.0.0-49-generic"])
        self.assertEqual((r["state"], r["headline"]), ("reboot", "Restart to finish updates"))
        self.assertEqual(r["reboot"]["packages"], ["linux-image-7.0.0-49-generic"])


class Notify(unittest.TestCase):
    def rep(self, *fails, reboot=False):
        return center.build(dict(diag(*fails), reboot_required=reboot), auto_by=1_800_000_000,
                            reboot_pkgs=["linux-image-7.0.0-49-generic"] if reboot else [])

    def test_quiet_when_obuntu_is_handling_it(self):
        r = self.rep(chk("CE-03", False, "5 security pending"))
        msgs, seen = center.to_notify(r, {}, "boot1")
        self.assertEqual(msgs, [], "waiting updates that install by themselves never notify")

    def test_a_new_problem_notifies_once(self):
        r = self.rep(chk("CE-04", False, "Disabled", "The firewall is off"))
        msgs, seen = center.to_notify(r, {}, "boot1")
        self.assertEqual(msgs[0][0], "Security: Firewall needs you")
        self.assertIn("what it changes", msgs[0][1])
        again, _ = center.to_notify(r, seen, "boot1")
        self.assertEqual(again, [], "not again on the next run")
        fixed, seen2 = center.to_notify(self.rep(), seen, "boot1")
        back, _ = center.to_notify(r, seen2, "boot1")
        self.assertEqual(len(back), 1, "fixed, then broken again: told again")

    def test_restart_needed_once_per_boot(self):
        r = self.rep(reboot=True)
        msgs, seen = center.to_notify(r, {}, "boot1")
        self.assertEqual(msgs[0][0], "Restart to finish security updates")
        self.assertIn("linux-image-7.0.0-49-generic", msgs[0][1])
        self.assertEqual(center.to_notify(r, seen, "boot1")[0], [])
        self.assertEqual(len(center.to_notify(r, seen, "boot2")[0]), 1, "still needed after a boot without restarting: say it again")

    def test_several_new_problems_are_one_message(self):
        r = self.rep(chk("CE-04", False, "", "The firewall is off"), chk("CE-05", False, "", "AppArmor is not active"))
        msgs, _ = center.to_notify(r, {}, "b")
        self.assertEqual([m[0] for m in msgs], ["Security: 2 things need you"])


if __name__ == "__main__":
    unittest.main()
