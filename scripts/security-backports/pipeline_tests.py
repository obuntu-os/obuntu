#!/usr/bin/env python3
"""Offline tests for pipeline.py: what may approve itself, what waits for the owner, what gets retired."""
import json
import os
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import pipeline as pl  # noqa: E402

AUTO = {"enabled": True, "auto_approve_routes": ["debian-rebuild"], "require_gates": list(pl.REQUIRED_GATES),
        "max_new_per_run": 3, "auto_retire": True}
OK = "\n".join(f"gate\t{n}\tpass\tfine" for n in pl.REQUIRED_GATES) + "\n"


def point(origin="debian", **kw):
    r = {"source": "foo", "kind": "point-release", "status": "trial", "approved_by": "", "archive_version": "1.2.1-1",
         "anchor_esm_version": "1.2.1-1ubuntu0.1~esm2", "respin": 1, "usns": ["USN-1-1"], "cves": {"CVE-2026-1": "fixed in 1.2.3 (Debian)"},
         "upstream": {"version": "1.2.3", "origin": origin, "tarball": {"url": "https://x/f.tar.gz", "sha256": "0" * 64}},
         "drop_patches": [], "tests": "run", "patches": [], "binaries": ["libfoo1"],
         "evidence": {"route": "point-release", "cves": {}, "uncovered_cves": [], "abi": "x"}}
    r.update(kw)
    return r


def gates(**over):
    g = pl.parse_gates(OK)
    for k, v in over.items():
        g[k] = v if isinstance(v, tuple) else (v, "")
    return g


class Routes(unittest.TestCase):
    def test_labels(self):
        self.assertEqual(pl.route_label(point("debian")), "debian-rebuild")
        self.assertEqual(pl.route_label(point("upstream")), "upstream-point-release")
        mk = lambda *urls: {"kind": "patch", "patches": [{"url": u} for u in urls]}
        self.assertEqual(pl.route_label(mk("https://deb.debian.org/x.tar.xz")), "debian-patch")
        self.assertEqual(pl.route_label(mk("https://github.com/o/r/commit/a.patch")), "upstream-patch")
        self.assertEqual(pl.route_label(mk("https://github.com/o/r/commit/a.patch", "https://deb.debian.org/x")), "hand-patch")
        self.assertEqual(pl.route_label(mk()), "hand-patch")


class Decide(unittest.TestCase):
    def test_debian_rebuild_with_every_gate_auto_approves(self):
        d, why = pl.decide(point("debian"), gates(), AUTO)
        self.assertEqual((d, why), ("auto-approve", []))

    def test_other_routes_wait_for_the_owner(self):
        d, why = pl.decide(point("upstream"), gates(), AUTO)
        self.assertEqual(d, "needs-owner")
        self.assertIn("upstream-point-release", why[0])

    def test_any_failed_or_missing_gate_blocks(self):
        for name in pl.REQUIRED_GATES:
            self.assertEqual(pl.decide(point(), gates(**{name: "fail"}), AUTO)[0], "blocked", name)
            g = gates(); del g[name]
            self.assertEqual(pl.decide(point(), g, AUTO)[0], "blocked", name)
        self.assertEqual(pl.decide(point(), gates(failed=("fail", "boom")), AUTO)[0], "blocked")

    def test_tests_that_did_not_run_never_auto_approve(self):
        d, why = pl.decide(point(), gates(tests=("none", "no result")), AUTO)
        self.assertEqual(d, "needs-owner")
        self.assertTrue(any("tests" in w for w in why))

    def test_evidence_problems_never_auto_approve(self):
        for ev, word in (({"uncovered_cves": ["CVE-2026-9"]}, "not shown"), ({"blocking": ["a.patch"]}, "conflict"),
                         ({"review": ["668.patch: part"]}, "check"), ({"feature_release": "26.x"}, "feature")):
            r = point(); r["evidence"].update(ev)
            d, why = pl.decide(r, gates(), AUTO)
            self.assertEqual(d, "needs-owner", ev)
            self.assertTrue(any(word in w for w in why), why)

    def test_internal_symbol_allowance_never_auto_approves(self):
        r = point("debian", abi_allow_removed=[{"library": "libfoo.so.1", "symbol": "foo_internal", "reason": "private"}])
        d, why = pl.decide(r, gates(), AUTO)
        self.assertEqual(d, "needs-owner")
        self.assertTrue(any("foo_internal" in w for w in why))

    def test_policy_switches(self):
        self.assertEqual(pl.decide(point(), gates(), dict(AUTO, enabled=False))[0], "needs-owner")
        self.assertEqual(pl.decide(point(), gates(), dict(AUTO, auto_approve_routes=[]))[0], "needs-owner")
        self.assertEqual(pl.decide(point("upstream"), gates(), dict(AUTO, auto_approve_routes=["upstream-point-release"]))[0], "auto-approve")

    def test_shipped_policy_is_conservative(self):
        pol = pl.load_policy()
        self.assertEqual(pol["auto_approve_routes"], ["debian-rebuild"])
        self.assertTrue(set(pol["require_gates"]) >= set(pl.REQUIRED_GATES))

    def test_missing_policy_file_means_nothing_auto_approves(self):
        pol = pl.load_policy("/nonexistent/policy.json")
        self.assertFalse(pol["enabled"])
        self.assertEqual(pl.decide(point(), gates(), pol)[0], "needs-owner")

    def test_record_keeps_the_proof_in_the_recipe(self):
        r = pl.record_gates(point(), gates(tests=("pass", "ctest: 12 tests passed")), "123")
        self.assertEqual(r["evidence"]["gates"]["tests"], {"result": "pass", "detail": "ctest: 12 tests passed"})
        self.assertEqual(r["evidence"]["gates_run"], "123")
        self.assertEqual(r["upstream"], point()["upstream"])           # nothing else touched
        self.assertNotIn("gates", point()["evidence"])                  # the input is not modified

    def test_approve_marks_who(self):
        r = pl.approve(point(), "policy:auto-approve (debian-rebuild)")
        self.assertEqual((r["status"], r["approved_by"]), ("approved", "policy:auto-approve (debian-rebuild)"))

    def test_body_says_what_happens(self):
        r = point("upstream")
        d, why = pl.decide(r, gates(), AUTO)
        b = pl.body(r, gates(), d, why)
        self.assertIn("obuntu-security-backport-pr:foo", b)
        self.assertIn("approve-backport", b)
        self.assertIn("| CVE-2026-1 |", b)
        d2, w2 = pl.decide(point("debian"), gates(), AUTO)
        self.assertIn("merged by the workflow", pl.body(point("debian"), gates(), d2, w2))


class Plan(unittest.TestCase):
    def status(self, *items):
        return {"candidates": [{"source": s, "usn": u, "pro_fixed_version": v, "covered_by_backport": c} for s, u, v, c in items]}

    def test_new_stale_trial_and_current(self):
        st = self.status(("new", "USN-1-1", "1-1~esm1", False),
                         ("stale", "USN-2-2", "1-1~esm3", False),
                         ("trialpkg", "USN-3-1", "1-1~esm1", False),
                         ("done", "USN-4-1", "1-1~esm1", False),
                         ("covered", "USN-5-1", "1-1~esm1", True))
        recipes = {"stale": {"source": "stale", "status": "approved", "anchor_esm_version": "1-1~esm1"},
                   "trialpkg": {"source": "trialpkg", "status": "trial", "anchor_esm_version": "1-1~esm1"},
                   "done": {"source": "done", "status": "approved", "anchor_esm_version": "1-1~esm1"}}
        work = {w["source"]: w["action"] for w in pl.plan(st, recipes, policy=AUTO)}
        self.assertEqual(work, {"new": "draft", "stale": "redraft", "trialpkg": "build-existing"})

    def test_one_pr_per_package_and_cap(self):
        st = self.status(*[(f"p{i}", "USN-1-1", "1-1~esm1", False) for i in range(6)])
        self.assertEqual(len(pl.plan(st, {}, policy=dict(AUTO, max_new_per_run=2))), 2)
        work = pl.plan(st, {}, open_branches=["backport/p0", "backport/p1"], policy=AUTO)
        self.assertEqual([w["source"] for w in work], ["p2", "p3", "p4"])

    def test_blocked_packages_are_left_alone(self):
        st = self.status(("a", "USN-1-1", "1-1~esm2", False), ("b", "USN-2-1", "1-1~esm1", False))
        pol = dict(AUTO, blocked={"a": "owner decision: accepted risk"})
        self.assertEqual([w["source"] for w in pl.plan(st, {}, policy=pol)], ["b"])
        self.assertEqual([w["source"] for w in pl.plan(st, {}, policy=AUTO)], ["a", "b"])

    def test_stuck_packages_wait_for_a_newer_notice(self):
        st = self.status(("a", "USN-1-1", "1-1~esm2", False), ("b", "USN-2-1", "1-1~esm1", False))
        self.assertEqual([w["source"] for w in pl.plan(st, {}, policy=AUTO, stuck=["a:2"])], ["b"])
        self.assertEqual([w["source"] for w in pl.plan(st, {}, policy=AUTO, stuck=["a:1"])], ["a", "b"])   # a newer notice came

    def test_stuck_packages_retry_when_a_fix_turns_up(self):
        st = self.status(("a", "USN-1-1", "1-1~esm2", False))
        st["candidates"][0]["cves"] = {"CVE-1": {"fix_commits": []}, "CVE-2": {"fix_commits": []}}
        self.assertEqual(pl.fingerprint(st, "a"), "2:0")
        self.assertEqual(pl.plan(st, {}, policy=AUTO, stuck=["a:2:0"]), [])
        st["candidates"][0]["cves"]["CVE-2"]["fix_commits"] = ["https://github.com/o/r/commit/abc"]
        self.assertEqual([w["source"] for w in pl.plan(st, {}, policy=AUTO, stuck=["a:2:0"])], ["a"])
        self.assertEqual(pl.plan(st, {}, policy=AUTO, stuck=["a:2"]), [])        # old markers: only a newer notice

    def test_partial_backport_is_not_redrafted_every_day(self):
        st = self.status(("p", "USN-1-1", "1-1~esm1", True), ("p", "USN-1-2", "1-1~esm2", False))
        st["candidates"][1]["cves"] = {"CVE-3": {"fix_commits": []}}
        r = {"source": "p", "status": "approved", "anchor_esm_version": "1-1~esm1", "version_scheme": "partial",
             "evidence": {"partial": {"covered_usns": ["USN-1-1"], "later_usns": ["USN-1-2"],
                                      "uncovered_cves": ["CVE-3"], "seen_top_esm": 2}}}
        self.assertEqual(pl.plan(st, {"p": r}, policy=AUTO), [])
        self.assertEqual(pl.plan(st, {"p": dict(r, status="trial")}, policy=AUTO)[0]["action"], "build-existing")
        st["candidates"][1]["cves"]["CVE-3"]["fix_commits"] = ["https://github.com/o/r/commit/abc"]
        w = pl.plan(st, {"p": r}, policy=AUTO)
        self.assertEqual((w[0]["action"], "CVE-3" in w[0]["reason"]), ("redraft", True))
        st["candidates"][1]["cves"]["CVE-3"]["fix_commits"] = []
        st["candidates"].append({"source": "p", "usn": "USN-1-3", "pro_fixed_version": "1-1~esm3", "covered_by_backport": False})
        self.assertEqual(pl.plan(st, {"p": r}, policy=AUTO)[0]["action"], "redraft")   # a newer notice

    def test_partial_backport_version_stays_below_later_notices(self):
        r = {"source": "p", "anchor_esm_version": "1-1ubuntu0.1~esm1", "version_scheme": "partial"}
        self.assertEqual(pl.our_version(r), "1-1ubuntu0.1~esm1+obuntu1")
        self.assertTrue(pl.dpkg_cmp(pl.our_version(r), "lt", "1-1ubuntu0.1~esm2"))
        self.assertEqual(pl.our_version({"anchor_esm_version": "1-1ubuntu0.1~esm1"}), "1-1ubuntu0.1~obuntu1")

    def test_partial_and_hand_ported_show_in_the_pull_request(self):
        r = {"source": "p", "usns": ["USN-1-1"], "archive_version": "1-1", "anchor_esm_version": "1-1ubuntu0.1~esm1",
             "version_scheme": "partial", "cves": {"CVE-1": "upstream abc"},
             "patches": [{"name": "x.patch", "path": "patches/p/x.patch", "sha256": "0",
                          "ported_from": {"url": "https://github.com/o/r/commit/abc.patch", "sha256": "1", "change": "context only"}}],
             "evidence": {"partial": {"covered_usns": ["USN-1-1"], "later_usns": ["USN-1-2"], "uncovered_cves": ["CVE-3"], "seen_top_esm": 2}}}
        d, why = pl.decide(r, gates(), dict(AUTO, auto_approve_routes=["hand-patch"]))
        self.assertEqual(d, "needs-owner")
        self.assertTrue(any("hand-ported" in w for w in why))
        b = pl.body(r, gates(), d, why)
        self.assertIn("Partial backport", b)
        self.assertIn("USN-1-2", b)
        self.assertIn("1-1ubuntu0.1~esm1+obuntu1", b)
        self.assertIn("Hand-ported", b)

    def test_route_blocks_leave_the_patch_route(self):
        st = self.status(("t", "USN-1-1", "1-1~esm2", False))
        pol = dict(AUTO, blocked={"t": {"routes": ["debian-rebuild", "upstream-point-release"], "reason": "ABI"}})
        w = pl.plan(st, {}, policy=pol)
        self.assertEqual((w[0]["source"], w[0]["kind"]), ("t", "patch"))
        pol = dict(AUTO, blocked={"t": {"routes": ["upstream-patch"], "reason": "x"}})
        self.assertEqual(pl.plan(st, {}, policy=pol), [])                          # anything else: the whole package

    def test_retired_recipe_with_new_notice_is_redrafted(self):
        st = self.status(("x", "USN-9-1", "1-1~esm4", False))
        self.assertEqual(pl.plan(st, {"x": {"source": "x", "status": "retired", "anchor_esm_version": "1-1~esm1"}}, policy=AUTO)[0]["action"], "draft")


class Progress(unittest.TestCase):
    def test_every_notice_says_what_obuntu_does(self):
        st = {"candidates": [
            {"source": "pub", "usn": "USN-1-1", "covered_by_backport": True, "cves": {}},
            {"source": "appr", "usn": "USN-2-1", "covered_by_backport": False, "cves": {"CVE-2": {"fix_commits": ["u"]}}},
            {"source": "blk", "usn": "USN-3-1", "covered_by_backport": False, "cves": {"CVE-3": {"fix_commits": ["u"]}}},
            {"source": "nofix", "usn": "USN-4-1", "covered_by_backport": False,
             "cves": {f"CVE-4-{i}": {"fix_commits": []} for i in range(5)}},
            {"source": "rev", "usn": "USN-5-1", "covered_by_backport": False, "cves": {"CVE-5": {"fix_commits": ["u"]}}},
            {"source": "fail", "usn": "USN-6-1", "covered_by_backport": False, "cves": {"CVE-6": {"fix_commits": ["u"]}}},
            {"source": "stk", "usn": "USN-7-1", "covered_by_backport": False, "cves": {"CVE-7": {"fix_commits": ["u"]}}},
            {"source": "new", "usn": "USN-8-1", "covered_by_backport": False, "cves": {"CVE-8": {"fix_commits": ["u"]}}},
            {"source": "rblk", "usn": "USN-9-1", "covered_by_backport": False, "cves": {"CVE-9": {"fix_commits": ["u"]}}},
            {"source": "later", "usn": "USN-10-1", "covered_by_backport": False, "archive_version": "7:7.1.1-1",
             "cves": {"CVE-10": {"fix_commits": [], "debian": {"Debian:13": "7:7.1.6-0+deb13u1", "Debian:14": None}}}},
            {"source": "qt", "usn": "USN-11-1", "covered_by_backport": False, "archive_version": "6.10.2+dfsg-7",
             "cves": {"CVE-11": {"fix_commits": [], "debian": {"Debian:14": "5.15.19+dfsg-7"}},
                      "CVE-12": {"fix_commits": [], "debian": {"Debian:14": "6.11.2+dfsg-5"}}}},
        ]}
        recipes = {"appr": {"source": "appr", "status": "approved", "usns": ["USN-2-1"]}}
        pol = dict(AUTO, blocked={"blk": "Owner decision 2026-12-16, accepted risk: details. More.",
                                  "rblk": {"routes": ["debian-rebuild"], "reason": "ABI"}})
        out = pl.progress(st, recipes, pol, open_branches=["backport/rev"], stuck=["stk:1:0"], failed=["fail"])
        got = {c["source"]: c["obuntu_progress"]["state"] for c in out["candidates"]}
        self.assertEqual(got, {"pub": "published", "appr": "publishing", "blk": "blocked", "nofix": "no-public-fix",
                               "rev": "in-review", "fail": "build-failed", "stk": "no-route", "new": "queued", "rblk": "queued",
                               "later": "newer-release-only", "qt": "no-public-fix"})
        notes = {c["source"]: c["obuntu_progress"]["note"] for c in out["candidates"]}
        again = pl.progress(json.loads(json.dumps(st)), recipes, pol, open_branches=["backport/blk"])
        self.assertEqual({c["source"]: c["obuntu_progress"]["state"] for c in again["candidates"]}["blk"], "in-review")
        self.assertIn("Owner decision 2026-12-16, accepted risk", notes["blk"])
        self.assertIn("CVE-4-0, CVE-4-1, CVE-4-2 and 2 more", notes["nofix"])
        self.assertTrue(notes["qt"].startswith("no public fix exists yet for CVE-11;"), notes["qt"])
        self.assertIn("; CVE-12 is fixed only in a newer release line", notes["qt"])
        self.assertIn("CVE-10 is fixed only in a newer release line (Debian 13 7.1.6-0+deb13u1)", notes["later"])


class Retire(unittest.TestCase):
    def test_point_release_retires_when_archive_has_same_or_newer_upstream(self):
        r = point(status="approved")
        self.assertEqual(pl.our_version(r), "1.2.3-0~obuntu1")
        self.assertEqual(pl.retire_plan({"foo": r}, {"foo": "1.2.3-0ubuntu1"})[0]["archive"], "1.2.3-0ubuntu1")
        self.assertEqual(pl.retire_plan({"foo": r}, {"foo": "1.2.4-1"})[0]["source"], "foo")
        self.assertEqual(pl.retire_plan({"foo": r}, {"foo": "1.2.1-1ubuntu0.2"}), [])       # old upstream: ours still needed

    def test_patch_recipe_retires_when_archive_has_the_fix(self):
        r = {"source": "bar", "status": "approved", "archive_version": "1.5.4-3", "anchor_esm_version": "1.5.4-3ubuntu0.1~esm1",
             "respin": 1, "patches": []}
        self.assertEqual(pl.our_version(r), "1.5.4-3ubuntu0.1~obuntu1")
        self.assertEqual(pl.retire_plan({"bar": r}, {"bar": "1.5.4-3"}), [])
        self.assertEqual(len(pl.retire_plan({"bar": r}, {"bar": "1.5.4-3ubuntu0.1"})), 1)

    def test_only_approved_recipes_retire_and_history_is_kept(self):
        trial = point()
        self.assertEqual(pl.retire_plan({"foo": trial}, {"foo": "9-1"}), [])
        out = pl.apply_retire(point(status="approved"), "1.2.3-0ubuntu1", "2026-12-20")
        self.assertEqual(out["status"], "retired")
        self.assertEqual(out["retired_on"], "2026-12-20")
        self.assertEqual(out["upstream"]["version"], "1.2.3")      # nothing else is lost
        self.assertTrue(out["cves"])

    def test_launchpad_parse(self):
        page = json.dumps({"entries": [{"source_package_version": "1.0-1", "pocket": "Release"},
                                       {"source_package_version": "1.0-1ubuntu0.1", "pocket": "Security"},
                                       {"source_package_version": "9-1", "pocket": "Proposed"}]}).encode()
        self.assertEqual(pl.launchpad_versions(["foo"], fetch=lambda u: page), {"foo": "1.0-1ubuntu0.1"})
        self.assertEqual(pl.launchpad_versions(["foo"], fetch=lambda u: (_ for _ in ()).throw(OSError("x"))), {})


class OwnerApproval(unittest.TestCase):
    def recorded(self, **over):
        return pl.record_gates(point("upstream"), gates(**over))

    def test_label_approves_proven_recipes(self):
        r = pl.owner_approve(self.recorded(), 14)
        self.assertEqual((r["status"], r["approved_by"]), ("approved", "owner via PR #14"))

    def test_label_cannot_override_a_failed_or_missing_gate(self):
        for name in pl.REQUIRED_GATES:
            with self.assertRaises(ValueError):
                pl.owner_approve(self.recorded(**{name: "fail"}), 1)
        with self.assertRaises(ValueError):
            pl.owner_approve(point("upstream"), 1)                    # no recorded gates at all

    def test_tests_that_did_not_run_are_the_owners_call(self):
        self.assertEqual(pl.owner_approve(self.recorded(tests=("none", "")), 2)["status"], "approved")

    def test_only_trial_recipes(self):
        r = self.recorded(); r["status"] = "approved"
        with self.assertRaises(ValueError):
            pl.owner_approve(r, 3)


class Publishing(unittest.TestCase):
    def test_unpublished_split(self):
        auto = point(status="approved", approved_by="policy:auto-approve (debian-rebuild)")
        owner = dict(point("upstream", status="approved", approved_by="owner via PR #1"), source="bar", binaries=["libbar1"])
        done = dict(point(status="approved", approved_by="owner"), source="baz", binaries=["libbaz1"])
        index = "Package: libbaz1\nVersion: 1.2.3-0~obuntu1\n\nPackage: other\nVersion: 1\n"
        out = pl.unpublished({"foo": auto, "bar": owner, "baz": done, "trial": point()}, index)
        self.assertEqual(out, {"auto": ["foo"], "owner": ["bar"]})
        self.assertEqual(pl.unpublished({"foo": auto}, "Package: libfoo1\nVersion: 1.2.3-0~obuntu1\n"), {"auto": [], "owner": []})
        self.assertEqual(pl.unpublished({"foo": auto}, "")["auto"], ["foo"])

    def test_uploaded_packages_wait_for_the_suite_and_are_not_offered_again(self):
        r = dict(point("upstream", status="approved", approved_by="owner via PR #1"), source="bar", binaries=["libbar1", "bar-data"])
        v = pl.our_version(r).split(":", 1)[-1].replace("~", ".")
        both = [f"libbar1_{v}_amd64.deb", f"libbar1_{v}_arm64.deb", f"bar-data_{v}_all.deb"]
        self.assertEqual(pl.unpublished({"bar": r}, "", both)["owner"], [])
        self.assertEqual(pl.unpublished({"bar": r}, "", both[:1] + both[2:])["owner"], ["bar"])      # arm64 is still missing
        self.assertEqual(pl.unpublished({"bar": r}, "", [n.replace(v, "0.1") for n in both])["owner"], ["bar"])

    def test_read_index_only_404_means_empty(self):
        import urllib.error

        def fails(code):
            def f(url):
                raise urllib.error.HTTPError(url, code, "x", {}, None)
            return f
        self.assertEqual(pl.read_index("https://example.invalid/Packages", fails(404)), "")
        with self.assertRaises(urllib.error.HTTPError):          # e.g. a CDN refusing the client
            pl.read_index("https://example.invalid/Packages", fails(403))
        with self.assertRaises(OSError):
            pl.read_index("https://example.invalid/Packages", lambda u: (_ for _ in ()).throw(OSError("timeout")))
        self.assertEqual(pl.read_index("https://example.invalid/Packages", lambda u: b"Package: a\n"), "Package: a\n")


class AllowList(unittest.TestCase):
    def pin_for(self, **statuses):
        import subprocess
        with tempfile.TemporaryDirectory() as root:
            os.makedirs(os.path.join(root, "scripts", "security-backports", "recipes"))
            os.makedirs(os.path.join(root, "overlay", "etc", "apt", "preferences.d"))
            for src, st in statuses.items():
                r = dict(point(status=st), source=src, binaries=[f"lib{src}1"])
                json.dump(r, open(os.path.join(root, "scripts", "security-backports", "recipes", f"{src}.json"), "w"))
            subprocess.run([sys.executable, "-I", os.path.join(HERE, "make-pin.py"), "--root", root], check=True, capture_output=True)
            return open(os.path.join(root, "overlay", "etc", "apt", "preferences.d", "60-obuntu-security-backports")).read()

    def test_only_approved_recipes_are_installable_and_retiring_drops_them(self):
        pin = self.pin_for(aaa="approved", bbb="trial", ccc="retired")
        self.assertIn("Package: libaaa1\nPin: release o=Obuntu,n=resolute-security-backports\nPin-Priority: 500", pin)
        self.assertNotIn("libbbb1", pin)                    # trial: never installed
        self.assertNotIn("libccc1", pin)                    # retired: out of the allow-list, file kept as history
        self.assertIn("Package: *\nPin: release o=Obuntu,n=resolute-security-backports\nPin-Priority: 1", pin)

    def test_retire_end_to_end(self):
        pin = self.pin_for(aaa="approved")
        self.assertIn("libaaa1", pin)
        r = pl.apply_retire(point(status="approved"), "1.2.3-0ubuntu1", "2026-12-20")
        self.assertNotIn("libfoo1", self.pin_for(foo=r["status"]))


class PullRequestFiles(unittest.TestCase):
    def test_only_recipes_and_the_pin(self):
        self.assertTrue(pl.files_ok(["scripts/security-backports/recipes/mbedtls.json",
                                     "overlay/etc/apt/preferences.d/60-obuntu-security-backports"])[0])
        for bad in ("scripts/security-backports/policy.json", ".github/workflows/security-backports.yml",
                    "scripts/security-backports/build-in-container.sh", "scripts/security-backports/recipes/../policy.json",
                    "overlay/usr/local/bin/obuntu-update", "scripts/security-backports/patches/../pipeline.py",
                    "scripts/security-backports/patches/x/run.sh", "scripts/security-backports/patches/x/y/z.patch"):
            ok, files = pl.files_ok(["scripts/security-backports/recipes/a.json", bad])
            self.assertFalse(ok, bad)
            self.assertEqual(files, [bad])

    def test_a_hand_ported_patch_may_come_with_its_recipe(self):
        self.assertTrue(pl.files_ok(["scripts/security-backports/recipes/game-music-emu.json",
                                     "scripts/security-backports/patches/game-music-emu/CVE-2026-1-abc-0.6.4.patch"])[0])


class Gates(unittest.TestCase):
    def test_parse(self):
        g = pl.parse_gates("noise\ngate\ttests\tpass\t12 passed\ngate\tabi\tfail\tlost symbol\ngate\tabi\tpass\tok now\n")
        self.assertEqual(g["tests"], ("pass", "12 passed"))
        self.assertEqual(g["abi"][0], "pass")                        # the last line of a gate wins


if __name__ == "__main__":
    unittest.main()
