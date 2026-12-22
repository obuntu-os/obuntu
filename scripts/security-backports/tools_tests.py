#!/usr/bin/env python3
"""Offline tests for difftools.py and draft-recipe.py (no network: patches come from a fake fetch)."""
import hashlib
import importlib.util
import os
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import difftools  # noqa: E402
import pointrelease as pr  # noqa: E402
import routes  # noqa: E402
import json  # noqa: E402
import tempfile  # noqa: E402

spec = importlib.util.spec_from_file_location("draft_recipe", os.path.join(HERE, "draft-recipe.py"))
dr = importlib.util.module_from_spec(spec)
spec.loader.exec_module(dr)

GIT = """From abc Mon Sep 17 00:00:00 2001
Date: Fri, 5 Jun 2026 14:09:18 +0200
Subject: [PATCH] fix

---
diff --git a/src/a.c b/src/a.c
--- a/src/a.c
+++ b/src/a.c
@@ -1 +1 @@
-x
+y
diff --git a/test/t.c b/test/t.c
--- a/test/t.c
+++ b/test/t.c
@@ -1 +1 @@
-1
+2
"""
PLAIN = "--- a/lib/x.c\t2020\n+++ b/lib/x.c\t2020\n@@ -1 +1 @@\n-a\n+b\n--- a/tests/y.c\n+++ b/tests/y.c\n@@ -1 +1 @@\n-c\n+d\n"


class Diff(unittest.TestCase):
    def test_files(self):
        self.assertEqual(difftools.files_in(GIT), ["src/a.c", "test/t.c"])
        self.assertEqual(difftools.files_in(PLAIN), ["lib/x.c", "tests/y.c"])

    def test_filter_git(self):
        out = difftools.filter_diff(GIT, ["test/*"])
        self.assertIn("src/a.c", out)
        self.assertNotIn("test/t.c", out)
        self.assertTrue(out.startswith("From abc"))  # header kept

    def test_filter_plain(self):
        self.assertEqual(difftools.files_in(difftools.filter_diff(PLAIN, ["tests/*"])), ["lib/x.c"])

    def test_nothing_left_is_an_error(self):
        with self.assertRaises(ValueError):
            difftools.filter_diff(GIT, ["src/*", "test/*"])


STATUS = {"candidates": [
    {"source": "foo", "usn": "USN-1-1", "archive_version": "1.0-1", "pro_fixed_version": "1.0-1ubuntu0.1~esm1",
     "installed_binaries": ["libfoo1"], "cves": {"CVE-2026-1": {"fix_commits": ["https://github.com/o/r/commit/aaaa1111"]}}},
    {"source": "foo", "usn": "USN-1-2", "archive_version": "1.0-1", "pro_fixed_version": "1.0-1ubuntu0.1~esm2",
     "installed_binaries": ["libfoo1"], "cves": {"CVE-2026-2": {"fix_commits": ["https://github.com/o/r/commit/bbbb2222"]},
                                                  "CVE-2026-3": {"fix_commits": []}}}]}
BODIES = {"https://github.com/o/r/commit/aaaa1111.patch": b"Date: Mon, 2 Jun 2026 10:00:00 +0000\n\n" + GIT.encode(),
          "https://github.com/o/r/commit/bbbb2222.patch": b"Date: Mon, 1 Jun 2026 10:00:00 +0000\n\n" + GIT.replace("+y", "+z").encode()}


class Draft(unittest.TestCase):
    def test_draft(self):
        r, missing = dr.draft("foo", STATUS, fetch=BODIES.__getitem__)
        self.assertEqual(r["status"], "trial")
        self.assertEqual(r["approved_by"], "")
        self.assertEqual(r["anchor_esm_version"], "1.0-1ubuntu0.1~esm2")     # highest notice
        self.assertEqual(r["usns"], ["USN-1-1", "USN-1-2"])
        self.assertEqual(missing, ["CVE-2026-3"])                                    # no fix commit: caller is warned
        self.assertEqual([p["url"][-14:] for p in r["patches"]], ["bbbb2222.patch", "aaaa1111.patch"])  # oldest first
        self.assertEqual(r["patches"][0]["sha256"], hashlib.sha256(BODIES[r["patches"][0]["url"]]).hexdigest())
        self.assertEqual(r["binaries"], ["libfoo1"])

    def test_patch_recipes_allow_list_every_runtime_package(self):
        dsc = ("Format: 3.0 (quilt)\nSource: foo\nPackage-List:\n libfoo1 deb libs optional arch=any\n"
               " libfoo-extra1 deb libs optional arch=any\n libfoo-dev deb libdevel optional arch=any\n"
               " foo-doc deb doc optional arch=all\n")
        bodies = dict(BODIES)
        bodies["http://archive.ubuntu.com/ubuntu/pool/main/f/foo/foo_1.0-1.dsc"] = dsc.encode()
        r, _ = dr.draft("foo", STATUS, fetch=lambda u: bodies[u] if u in bodies else (_ for _ in ()).throw(KeyError(u)))
        self.assertEqual(r["binaries"], ["libfoo-extra1", "libfoo1"])           # no -dev/-doc
        r, _ = dr.draft("foo", STATUS, fetch=BODIES.__getitem__)                  # archive unreachable: installed ones
        self.assertEqual(r["binaries"], ["libfoo1"])

    def test_partial_by_usn(self):
        r, missing = dr.draft("foo", STATUS, fetch=BODIES.__getitem__, usns=["USN-1-1"])
        self.assertEqual(r["anchor_esm_version"], "1.0-1ubuntu0.1~esm1")      # stays below the later notice's fix
        self.assertEqual(missing, [])
        self.assertEqual(r["version_scheme"], "partial")
        import obvers
        ours = obvers.make_version(r["anchor_esm_version"], 1, r["version_scheme"])
        self.assertTrue(obvers._cmp(ours, "gt", "1.0-1ubuntu0.1~esm1"))           # fixes USN-1-1
        self.assertTrue(obvers._cmp(ours, "lt", "1.0-1ubuntu0.1~esm2"))           # USN-1-2 stays flagged
        self.assertEqual(obvers.check("1.0-1", "1.0-1ubuntu0.1~esm1", ours, "partial"), [])
        # the full scheme would claim USN-1-2 as well: check() refuses it for a partial recipe
        self.assertTrue(obvers.check("1.0-1", "1.0-1ubuntu0.1~esm1", obvers.backport_version("1.0-1ubuntu0.1~esm1"), "partial"))
        full, _ = dr.draft("foo", STATUS, fetch=BODIES.__getitem__)
        self.assertNotIn("version_scheme", full)


class DraftSafety(unittest.TestCase):
    def test_patch_urls(self):
        self.assertEqual(dr.patch_url("https://github.com/o/r/commit/abc123"), "https://github.com/o/r/commit/abc123.patch")
        # gitweb: "<sha>.patch" is an HTML page there (git.ffmpeg.org: a bot check that changes every time)
        self.assertEqual(dr.patch_url("https://git.ffmpeg.org/gitweb/ffmpeg.git/commit/78c944bdb170d8dcece166115d92b45379b040f4"),
                         "https://github.com/FFmpeg/FFmpeg/commit/78c944bdb170d8dcece166115d92b45379b040f4.patch")
        self.assertEqual(dr.patch_url("https://git.example.org/gitweb/x.git/commit/78c944bdb.patch"),
                         "https://git.example.org/gitweb/x.git/patch/78c944bdb")
        self.assertEqual(dr.patch_url("https://sourceware.org/git/?p=glibc.git;a=commit;h=abc123"),
                         "https://sourceware.org/git/?p=glibc.git;a=patch;h=abc123")
        self.assertEqual(dr.patch_url("https://git.kernel.org/pub/scm/x.git/commit/?id=abc123"),
                         "https://git.kernel.org/pub/scm/x.git/patch/?id=abc123")

    def test_is_patch(self):
        self.assertTrue(difftools.is_patch(GIT.encode()))
        self.assertTrue(difftools.is_patch(PLAIN.encode()))
        self.assertFalse(difftools.is_patch(b"<!doctype html><html><title>Making sure you're not a bot!</title>"))
        self.assertFalse(difftools.is_patch(b"Not Found"))
        self.assertFalse(difftools.is_patch(b""))

    def test_html_instead_of_patch_is_a_missing_fix(self):
        bodies = dict(BODIES)
        bodies["https://github.com/o/r/commit/aaaa1111.patch"] = b"<!doctype html><html>bot check</html>"
        r, missing = dr.draft("foo", STATUS, fetch=bodies.__getitem__)
        self.assertIn("CVE-2026-1", missing)
        self.assertNotIn("aaaa1111", json.dumps(r["patches"]))

    def test_cherry_picks_are_used_once(self):
        st = {"candidates": [dict(STATUS["candidates"][0], cves={"CVE-2026-1": {"fix_commits": [
            "https://github.com/o/r/commit/aaaa1111", "https://github.com/o/r/commit/cccc3333"]}})]}
        bodies = dict(BODIES)
        bodies["https://github.com/o/r/commit/cccc3333.patch"] = (b"From cccc Mon Sep 17 00:00:00 2001\nDate: Mon, 3 Jun 2026 10:00:00 +0000\n\n"
                                                                    + GIT.replace("@@ -1 +1 @@", "@@ -7 +7 @@").encode())
        r, missing = dr.draft("foo", st, fetch=bodies.__getitem__)
        self.assertEqual(len(r["patches"]), 1)
        self.assertEqual(missing, [])

    def test_partial_backport_claims_only_fully_fixed_notices(self):
        r, missing = dr.draft_patch_route("foo", STATUS, fetch=BODIES.__getitem__)
        self.assertEqual(r["usns"], ["USN-1-1"])                                 # USN-1-2 has CVE-2026-3 without a fix
        self.assertEqual(r["anchor_esm_version"], "1.0-1ubuntu0.1~esm1")        # below USN-1-2's fixed version
        self.assertEqual(missing, [])
        part = r["evidence"]["partial"]
        self.assertEqual(part["later_usns"], ["USN-1-2"])
        self.assertEqual(part["uncovered_cves"], ["CVE-2026-3"])
        self.assertEqual(part["seen_top_esm"], 2)

    def test_no_notice_fully_fixed_means_no_route(self):
        st = {"candidates": [dict(STATUS["candidates"][1], pro_fixed_version="1.0-1ubuntu0.1~esm1")]}
        r, missing = dr.draft_patch_route("foo", st, fetch=BODIES.__getitem__)
        self.assertIsNone(r)
        self.assertEqual(missing, ["CVE-2026-3"])


class PointRelease(unittest.TestCase):
    def test_version_scheme(self):
        self.assertEqual(pr.point_version("3.6.5-0.1ubuntu2", "3.6.8"), "3.6.8-0~obuntu1")
        self.assertEqual(pr.point_version("7:8.0.1-3ubuntu2", "8.0.4", 2), "7:8.0.4-0~obuntu2")
        self.assertEqual(pr.point_version("6.10.2+dfsg-7", "6.10.3+dfsg"), "6.10.3+dfsg-0~obuntu1")

    def test_version_properties(self):
        for arch, esm, up in (("3.6.5-0.1ubuntu2", "3.6.5-0.1ubuntu2+esm3", "3.6.8"),
                              ("7:8.0.1-3ubuntu2", "7:8.0.1-3ubuntu2+esm5", "8.0.4"),
                              ("6.10.2+dfsg-7", "6.10.2+dfsg-7ubuntu0.1~esm2", "6.10.3+dfsg")):
            ours = pr.point_version(arch, up)
            self.assertEqual(pr.check_point_version(arch, esm, up, ours), [], ours)
        # not newer upstream, or an ESM-high anchor ours does not reach
        self.assertTrue(pr.check_point_version("3.6.5-0.1ubuntu2", "3.6.5-0.1ubuntu2+esm3", "3.6.5", "3.6.5-0~obuntu1"))
        self.assertTrue(pr.check_point_version("3.6.5-0.1ubuntu2", "3.6.9-1", "3.6.8", "3.6.8-0~obuntu1"))

    def test_abi(self):
        old = {"libx1": {"libx.so.1": {"a", "b", "c@V1"}}}
        self.assertEqual(pr.abi_problems(old, {"libx1": {"libx.so.1": {"a", "b", "c@V1", "d"}}}), [])  # additions are fine
        self.assertIn("lost 1 exported symbol", pr.abi_problems(old, {"libx1": {"libx.so.1": {"a", "c@V1"}}})[0])
        self.assertIn("SONAME libx.so.1 is gone", pr.abi_problems(old, {"libx1": {"libx.so.2": {"a", "b", "c@V1"}}})[0])
        self.assertIn("no longer built", pr.abi_problems(old, {})[0])

    def test_internal_symbol_removal_is_explicit_and_provable(self):
        old = {"libssl21": {"libssl.so.21": {"pub_api", "internal_helper", "other_gone"}}}
        new = {"libssl21": {"libssl.so.21": {"pub_api"}}}
        allow = [{"library": "libssl.so.21", "symbol": "internal_helper", "reason": "declared in library/x.h only, removed upstream"}]
        headers = "int pub_api(void);  /* the installed header */"
        probs, ok = pr.abi_check(old, new, allow, headers)
        self.assertEqual(len(ok), 1)
        self.assertIn("1 internal symbol(s), none in a public header", ok[0])
        self.assertIn("lost 1 exported symbol(s): other_gone", probs[0])             # unlisted removals still refuse
        # listed, but the installed public header names it: it IS API, refuse
        probs, ok = pr.abi_check(old, new, allow, headers + " int internal_helper(void);")
        self.assertEqual(ok, [])
        self.assertIn("internal_helper", probs[0])
        # no headers to prove it with: nothing is accepted
        self.assertEqual(pr.abi_check(old, new, allow, None)[1], [])
        self.assertEqual(pr.abi_check(old, new, allow, "")[1], [])
        # an entry without a reason or for another library never counts
        for bad in ([{"library": "libssl.so.21", "symbol": "internal_helper"}],
                    [{"library": "libother.so.1", "symbol": "internal_helper", "reason": "x"}]):
            self.assertEqual(pr.abi_check(old, new, bad, headers)[1], [])
        # versioned symbols match by name
        old2 = {"p": {"l.so.1": {"foo@V1"}}}
        self.assertEqual(len(pr.abi_check(old2, {"p": {"l.so.1": set()}}, [{"library": "l.so.1", "symbol": "foo", "reason": "r"}], "x")[1]), 1)

    def test_cplusplus_pattern_allowance(self):
        old = {"libtess5": {"libtesseract.so.5": {
            "_ZN9tesseract10SIMDDetect8detectorE", "_ZTVN9tesseract10SIMDDetectE", "_ZN9tesseract10make_wordsEi",
            "_ZN9tesseract11TessBaseAPI4InitEPKcS2_", "_Z10c_functionv"}}}
        new = {"libtess5": {"libtesseract.so.5": set()}}
        allow = [{"library": "libtesseract.so.5", "symbol_regex": "^_Z.*tesseract", "namespace": "tesseract",
                  "reason": "the new release exports only the public API (visibility hidden)"}]
        headers = "namespace tesseract { class TessBaseAPI { int Init(const char*, const char*); }; }"
        probs, ok = pr.abi_check(old, new, allow, headers)
        self.assertEqual(len(ok), 1)
        self.assertIn("3 internal symbol(s)", ok[0])                       # detector, its vtable, make_words
        self.assertIn("lost 2 exported symbol(s)", probs[0])               # TessBaseAPI::Init is API; c_function not in the pattern
        self.assertIn("_ZN9tesseract11TessBaseAPI4InitEPKcS2_", probs[0])
        self.assertIn("_Z10c_functionv", probs[0])
        self.assertEqual(pr.abi_check(old, new, allow, None)[1], [])       # no headers, no proof, nothing accepted

    def test_abi_allow_option_syntax(self):
        self.assertEqual(dr.parse_abi_allow("libx.so.1=foo=because"), {"library": "libx.so.1", "symbol": "foo", "reason": "because"})
        self.assertEqual(dr.parse_abi_allow("libt.so.5=re:^_ZN9tesseract@tesseract=hidden by default"),
                         {"library": "libt.so.5", "symbol_regex": "^_ZN9tesseract", "namespace": "tesseract", "reason": "hidden by default"})

    def test_public_name_to_check(self):
        f = pr.public_name_to_check
        self.assertEqual(f("tesseract::SIMDDetect::detector", "tesseract"), "SIMDDetect")
        self.assertEqual(f("vtable for tesseract::SIMDDetect", "tesseract"), "SIMDDetect")
        self.assertEqual(f("tesseract::make_words(int, float)", "tesseract"), "make_words")
        self.assertEqual(f("tesseract::Foo<int>::bar(int)", "tesseract"), "Foo")
        self.assertEqual(f("plain_c", ""), "plain_c")

    def test_nothing_compared_is_not_a_pass(self):
        new = {"libx1": {"libx.so.1": {"a"}}}
        probs = pr.abi_problems({}, new)                                 # Ubuntu's binary was not downloaded
        self.assertIn("no Ubuntu binary to compare with", probs[0])
        self.assertEqual(pr.abi_problems({}, {"x": {}}), [])             # a package without libraries has nothing to compare

    def test_drop_symbols_only_the_allowed_ones(self):
        text = ("libmbedtls.so.21 libmbedtls21 #MINVER#\n* Build-Depends-Package: libmbedtls-dev\n"
                " mbedtls_ssl_read@Base 3.6.0\n mbedtls_ssl_tls13_key_schedule_stage_early@Base 3.6.0\n"
                " (optional)mbedtls_ssl_reset_in_out_pointers@Base 3.6.0\n (c++)\"foo::bar()@Base\" 1.0\n")
        new, dropped = pr.drop_symbols(text, {"mbedtls_ssl_tls13_key_schedule_stage_early"})
        self.assertEqual(dropped, ["mbedtls_ssl_tls13_key_schedule_stage_early"])
        self.assertNotIn("stage_early", new)
        self.assertIn("mbedtls_ssl_read@Base", new)                     # every other symbol stays enforced
        self.assertIn("mbedtls_ssl_reset_in_out_pointers", new)
        self.assertEqual(pr.drop_symbols(text, set())[0], text)
        new2, d2 = pr.drop_symbols(text, {"mbedtls_ssl_reset_in_out_pointers"})
        self.assertEqual(d2, ["mbedtls_ssl_reset_in_out_pointers"])      # (optional) lines too

    def test_dsc_files(self):
        dsc = ("-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA512\n\nFormat: 3.0 (quilt)\nSource: t\nVersion: 1:5.5.4-1\n"
               "Checksums-Sha1:\n " + "a" * 40 + " 10 t_5.5.4.orig.tar.gz\n"
               "Checksums-Sha256:\n " + "b" * 64 + " 10 t_5.5.4.orig.tar.gz\n " + "c" * 64 + " 20 t_5.5.4.orig-test.tar.gz\n "
               + "d" * 64 + " 30 t_5.5.4-1.debian.tar.xz\nFiles:\n " + "e" * 32 + " 10 t_5.5.4.orig.tar.gz\n\n-----BEGIN PGP SIGNATURE-----\n")
        self.assertEqual([(n, sz) for _h, sz, n in pr.parse_dsc_files(dsc)],
                         [("t_5.5.4.orig.tar.gz", 10), ("t_5.5.4.orig-test.tar.gz", 20), ("t_5.5.4-1.debian.tar.xz", 30)])
        self.assertEqual(pr.dsc_upstream_version(dsc), "5.5.4")
        self.assertEqual(pr.parse_dsc_files("nothing"), [])

    def test_closure(self):
        built = {"libx1": "libc6 (>= 2.30), libxcore1 (= 1.2-3~obuntu1)", "libxcore1": "libc6", "libxextra1": "libxcore1 (= 1.2-3~obuntu1)"}
        self.assertEqual(pr.closure_problems(built, {"libx1", "libxcore1", "libxextra1"}), [])
        self.assertIn("libx1 needs libxcore1 (= 1.2-3~obuntu1)", pr.closure_problems(built, {"libx1"})[0])
        self.assertEqual(pr.closure_problems(built, {"libxcore1"}), [])      # not needed by it; others simply stay on Ubuntu's
        self.assertIn("not built by this source", pr.closure_problems(built, {"libxcore1", "ghost"})[0])

    def test_smoke_groups_split_conflicting_alternatives(self):
        v = "(= 7:8.0.1-3)"                            # ffmpeg's real relations, all of them allow-listed
        info = {"ffmpeg": ("", "libavcodec62 (>= 7:8.0.1), libavformat62 (>= 7:8.0.1)"),
                "libavcodec62": ("", ""), "libavformat62": ("", f"libavcodec62 {v}"),
                "libavcodec-extra62": ("libavcodec62", ""), "libavcodec-extra": ("", f"libavcodec-extra62 {v}"),
                "libavformat-extra62": ("libavformat62", f"libavcodec62 {v}"), "libavformat-extra": ("", f"libavformat-extra62 {v}")}
        self.assertEqual(pr.smoke_groups(info), [["ffmpeg", "libavcodec62", "libavformat62"],
                                                 ["libavcodec-extra62", "libavcodec-extra"], ["libavformat-extra62", "libavformat-extra"]])
        for g in pr.smoke_groups(info):
            self.assertFalse(any(b in pr._dep_names(info[a][0]) for a in g for b in g))
        # both sides declare it: exactly one is the alternative; "a | b" does not tie a package to b
        self.assertEqual(pr.smoke_groups({"a": ("b", ""), "b": ("a", ""), "c": ("", "a | b")}), [["a", "c"], ["b"]])
        self.assertEqual(pr.smoke_groups({"x": ("old-x (<< 2)", ""), "y": ("", "x")}), [["x", "y"]])   # no alternatives

    def test_tests_evidence(self):
        self.assertEqual(pr.tests_evidence("100% tests passed, 0 tests failed out of 40")[0], "passed")
        self.assertEqual(pr.tests_evidence("90% tests passed, 10 tests failed out of 100")[0], "failed")
        self.assertEqual(pr.tests_evidence("# TOTAL: 5\n# PASS:  5\n# FAIL:  0\n")[0], "passed")
        self.assertEqual(pr.tests_evidence("# PASS:  4\n# FAIL:  1\n")[0], "failed")
        self.assertEqual(pr.tests_evidence("Ran 12 tests in 0.5s\n\nOK\n")[0], "passed")
        self.assertEqual(pr.tests_evidence("dh_auto_build\n")[0], "none")
        log = "   dh_auto_test\n   debian/rules override_dh_auto_test\nmake[1]: Entering directory '/build/x'\n./tesseract -v\n"
        self.assertEqual(pr.tests_evidence(log)[0], "passed")                    # the packaging's own test step ran
        self.assertEqual(pr.tests_evidence(log + "5 failed\n")[0], "failed")      # but a failure marker still wins
        self.assertEqual(pr.tests_evidence("   dh_auto_test\n")[0], "none")        # dh_auto_test alone proves nothing (nocheck prints it too)

    def test_evidence_helpers(self):
        notes = {"v2": "fixes CVE-2026-1 and CVE-2026-9", "v1": "fixes CVE-2026-2"}
        self.assertEqual(pr.cves_in_notes(notes, {"CVE-2026-1", "CVE-2026-2", "CVE-2026-3"}), {"CVE-2026-1": "v2", "CVE-2026-2": "v1"})
        msgs = [("sha1", "fix\n\n(cherry picked from commit aaaa)"), ("bbbb", "plain")]
        self.assertEqual(pr.commits_in_range(msgs, ["aaaa", "bbbb", "cccc"]), {"aaaa": True, "bbbb": True})

    def test_plan_patches(self):
        with tempfile.TemporaryDirectory() as d:
            tree = os.path.join(d, "t"); pd = os.path.join(d, "p")
            os.makedirs(tree); os.makedirs(pd)
            open(os.path.join(tree, "a.c"), "w").write("new\nline2\n")      # already has the "fix"
            open(os.path.join(tree, "b.c"), "w").write("old\n")
            open(os.path.join(tree, "c.c"), "w").write("other\n")
            def mk(name, f, a, b):
                open(os.path.join(pd, name), "w").write(f"--- a/{f}\n+++ b/{f}\n@@ -1 +1 @@\n-{a}\n+{b}\n")
            mk("already.patch", "a.c", "old", "new")      # reverse applies: in the release already
            mk("fits.patch", "b.c", "old", "newer")        # applies
            mk("clash.patch", "c.c", "zzz", "yyy")         # neither
            plan = pr.plan_patches(tree, pd, ["already.patch", "fits.patch", "clash.patch"])
        self.assertEqual(plan, {"already.patch": "drop", "fits.patch": "keep", "clash.patch": "conflict"})


TRACKER = ('<table><tr><th>Package</th></tr><tr><td><a href="/tracker/source-package/p">p</a></td><td>source</td>'
           '<td>(unstable)</td><td>{v}</td><td></td></tr></table>')
CFG = {"p": {"repo": "o/p", "tag": "p-{v}", "branch": r"^1\.2\.\d+$", "tarball": "https://x/p-{v}.tar.gz",
             "debian_orig": "https://d/p_{v}.orig.tar.gz", "notes": True, "tests": "run"}}


MADISON = "p          | 1.2.3-1       | unstable   | source\np          | 1.2.2-1~deb13u1 | stable     | source\n"


def fake_fetch(pages, notes, tarballs):
    def f(url):
        if url.startswith("https://security-tracker.debian.org/tracker/"):
            return pages.get(url.rsplit("/", 1)[1], "<html></html>").encode()
        if "/releases/tags/" in url:
            tag = url.rsplit("/", 1)[1]
            if tag in notes:
                return json.dumps({"body": notes[tag]}).encode()
            raise OSError("404")
        if url.startswith("https://api.ftp-master.debian.org/madison"):
            return MADISON.encode()
        if url in tarballs:
            return b"tar"
        raise OSError("404 " + url)
    return f


class Routes(unittest.TestCase):
    tags = ["p-1.2.0", "p-1.2.1", "p-1.2.2", "p-1.2.3", "p-1.2.4", "p-1.3.0", "junk"]

    def run_plan(self, cves, pages, notes, tarballs):
        return routes.plan_route("p", cves, "1.2.1", fetch_fn=fake_fetch(pages, notes, tarballs), tags_fn=lambda r: self.tags, cfgs=CFG)

    def test_debian_notes_and_uncovered(self):
        pages = {"CVE-2026-1": TRACKER.format(v="1.2.3-1")}
        notes = {"p-1.2.4": "Security: CVE-2026-2 fixed"}
        r = self.run_plan({"CVE-2026-1": [], "CVE-2026-2": [], "CVE-2026-3": []}, pages, notes,
                          {"https://x/p-1.2.4.tar.gz", "https://deb.debian.org/debian/pool/main/p/p/p_1.2.3-1.dsc"})
        self.assertEqual(r["route"], "point-release")
        self.assertEqual(r["target"], "1.2.4")                          # the highest covering release, same branch only
        self.assertEqual(r["uncovered_cves"], ["CVE-2026-3"])
        self.assertEqual(r["cves"]["CVE-2026-1"]["by"], "Debian 1.2.3-1")
        self.assertEqual(r["origin"], "upstream")                        # Debian has no 1.2.4 source package
        self.assertEqual(r["versions_between"], ["1.2.2", "1.2.3", "1.2.4"])    # 1.3.0 is another branch

    def test_prefers_debians_own_source_package_when_it_exists(self):
        pages = {"CVE-2026-1": TRACKER.format(v="1.2.3-1")}
        r = self.run_plan({"CVE-2026-1": []}, pages, {}, {"https://x/p-1.2.3.tar.gz", "https://deb.debian.org/debian/pool/main/p/p/p_1.2.3-1.dsc"})
        self.assertEqual((r["origin"], r["target"], r["debian_version"]), ("debian", "1.2.3", "1.2.3-1"))
        self.assertEqual(r["dsc_url"], "https://deb.debian.org/debian/pool/main/p/p/p_1.2.3-1.dsc")
        self.assertIsNone(r["tarball_url"])                              # never Ubuntu packaging around Debian's tarball

    def test_no_dsc_means_upstream_tarball(self):
        pages = {"CVE-2026-1": TRACKER.format(v="1.2.3-1")}
        r = self.run_plan({"CVE-2026-1": []}, pages, {}, {"https://x/p-1.2.3.tar.gz"})
        self.assertEqual((r["origin"], r["tarball_url"]), ("upstream", "https://x/p-1.2.3.tar.gz"))

    def test_other_branch_fix_is_not_a_route(self):
        pages = {"CVE-2026-1": TRACKER.format(v="9.1-3")}
        r = self.run_plan({"CVE-2026-1": []}, pages, {}, {"https://x/p-1.2.4.tar.gz"})
        self.assertEqual(r["route"], "manual")
        self.assertIn("not in a release of this branch", r["why"])

    MBOX = ("From " + "a" * 40 + " Mon Sep 17 00:00:00 2001\nFrom: X <x@y>\nSubject: [PATCH 1/2] lib/x: bound the\n count\n\nbody\n---\n"
            "From " + "b" * 40 + " Mon Sep 17 00:00:00 2001\nSubject: [PATCH 2/2] lib/x: new feature\n\n---\n")

    def test_fix_found_by_title_when_debian_fixed_it_in_another_branch(self):
        base = fake_fetch({"CVE-2026-1": TRACKER.format(v="9.1-3")}, {}, {"https://x/p-1.2.4.tar.gz"})
        page1 = [{"sha": f"{i:040x}", "commit": {"message": f"other {i}"}} for i in range(100)]
        page2 = [{"sha": "c" * 40, "commit": {"message": "lib/x: bound the count\n\nSigned-off-by: X"}}]

        def fetch(url):
            if "/compare/" in url:
                return json.dumps({"total_commits": 101, "commits": page2 if url.endswith("&page=2") else page1}).encode()
            return self.MBOX.encode() if url.endswith("/pulls/7.patch") else base(url)
        r = routes.plan_route("p", {"CVE-2026-1": ["https://code.x.org/o/p/pulls/7.patch"]}, "1.2.1", fetch_fn=fetch,
                              tags_fn=lambda x: self.tags, cfgs=CFG)
        self.assertEqual((r["route"], r["target"], r["uncovered_cves"]), ("point-release", "1.2.4", []))
        self.assertIn("bound the count", r["cves"]["CVE-2026-1"]["by"])
        self.assertIn("new feature", r["review"][0])                     # the part that is missing is shown to a person

    def test_a_fix_that_is_not_in_the_release_is_not_claimed(self):
        msgs = [("d" * 40, "something else\n\n(cherry picked from commit " + "e" * 40 + ")")]
        self.assertEqual(routes.fixes_in_release(["https://github.com/o/p/commit/" + "e" * 40], msgs, None)[0], ["e" * 9])
        found, absent = routes.fixes_in_release(["https://code.x.org/o/p/pulls/7.patch"], msgs, lambda u: self.MBOX.encode())
        self.assertEqual((found, len(absent)), ([], 2))

    def test_unconfigured_and_no_newer(self):
        self.assertEqual(routes.plan_route("zzz", {}, "1", cfgs=CFG)["route"], "manual")
        r = routes.plan_route("p", {"CVE-2026-1": []}, "1.2.4", fetch_fn=fake_fetch({}, {}, set()), tags_fn=lambda x: self.tags, cfgs=CFG)
        self.assertEqual(r["route"], "manual")

    def test_parsers(self):
        self.assertEqual(routes.debian_fixed(TRACKER.format(v="3.6.7-3"), "p"), "3.6.7-3")
        self.assertIsNone(routes.debian_fixed(TRACKER.format(v="(unfixed)"), "p"))
        self.assertIsNone(routes.debian_fixed(TRACKER.format(v="1-1"), "other"))
        self.assertEqual(routes.norm_upstream("1:6.10.3+dfsg-2"), "6.10.3")
        self.assertEqual(routes.runtime_binaries("Package-List:\n libx1 deb libs optional arch=any\n libx-dev deb libdevel optional arch=any\n"
                                                 " x-doc deb doc optional arch=all\n x deb utils optional arch=any\nFiles:\n"), ["libx1", "x"])

    def test_debian_dsc_lookup(self):
        f = fake_fetch({}, {}, {"https://deb.debian.org/debian/pool/main/p/p/p_1.2.3-1.dsc"})
        self.assertEqual(routes.debian_dsc("p", "1.2.3", f), ("1.2.3-1", "https://deb.debian.org/debian/pool/main/p/p/p_1.2.3-1.dsc"))
        self.assertIsNone(routes.debian_dsc("p", "9.9", f))
        self.assertIsNone(routes.debian_dsc("p", "1.2.3", fake_fetch({}, {}, set())))       # listed but the .dsc is not there
        self.assertEqual(routes.debian_dsc("lib", "1.2.3", f), None)

    def test_shipped_upstreams_are_sane(self):
        for src, cfg in routes.load_upstreams().items():
            if src.startswith("_"):
                continue
            self.assertTrue(cfg.get("why_not") or cfg.get("tarball"), src)
            self.assertIn("{v}", cfg["tag"], src)


class UbuntuTracker(unittest.TestCase):
    TEXT = """References:
 https://github.com/evil/poc/commit/1111111111
Patches_other:
 upstream: https://github.com/o/other/commit/2222222222
Patches_qt6-base:
 upstream: https://github.com/qt/qtbase/commit/3e7d4da8138f8f86c169e41aa75afd32c920458c (6.12)
 upstream: https://code.x.org/o/p/pulls/22365
 upstream: https://github.com/pypa/pip/pull/13870
 debdiff: https://launchpad.net/x/commit/3333333333
upstream_qt6-base: released (6.12.1)
"""

    def setUp(self):
        s = importlib.util.spec_from_file_location("watch", os.path.join(HERE, "watch.py"))
        self.w = importlib.util.module_from_spec(s)
        s.loader.exec_module(self.w)

    def test_only_this_packages_upstream_fixes(self):
        self.assertEqual(self.w.tracker_patches(self.TEXT, "qt6-base"), [
            "https://github.com/qt/qtbase/commit/3e7d4da8138f8f86c169e41aa75afd32c920458c",
            "https://code.x.org/o/p/pulls/22365.patch", "https://github.com/pypa/pip/pull/13870.patch"])
        self.assertEqual(self.w.tracker_patches("Patches_a:\nupstream_a: needed\n", "a"), [])

    def test_references_only_count_for_the_projects_own_repository(self):
        text = """References:
 https://github.com/evil/poc/commit/1111111111
 https://code.ffmpeg.org/FFmpeg/FFmpeg/issues/21583
 https://code.ffmpeg.org/FFmpeg/FFmpeg/pulls/23657
Patches_ffmpeg:
upstream_ffmpeg: released (9.0)
"""
        own = self.w.own_repositories("ffmpeg")
        self.assertEqual(self.w.tracker_patches(text, "ffmpeg", own), ["https://code.ffmpeg.org/FFmpeg/FFmpeg/pulls/23657.patch"])
        self.assertEqual(self.w.tracker_patches(text, "ffmpeg"), [])

    def test_the_same_commit_is_listed_once(self):
        full = "https://github.com/o/p/commit/" + "a" * 40
        self.assertEqual(self.w.merge_fixes([full], ["https://github.com/o/p/commit/" + "a" * 10], [full + "", "https://x/pulls/1.patch"]),
                         [full, "https://x/pulls/1.patch"])

    def test_known_fixes_file(self):
        for cve, entry in self.w.known_fixes().items():
            self.assertRegex(cve, r"^CVE-\d{4}-\d+$")
            self.assertTrue(entry["why"])
            for source, urls in entry.items():
                if source != "why":
                    self.assertTrue(urls and all(self.w.COMMIT_URL.fullmatch(u) for u in urls), cve)


class PatchVersionScheme(unittest.TestCase):
    """The version of a patch backport must sort ABOVE Ubuntu's current archive version and the Ubuntu Pro
    (ESM) version of the same fix, and BELOW whatever Ubuntu publishes next, so apt takes ours now and
    Ubuntu's own fix replaces it later. Checked with dpkg itself."""

    def gt(self, a, b):
        import subprocess
        return subprocess.run(["dpkg", "--compare-versions", a, "gt", b]).returncode == 0

    def test_libass_mpv_srt(self):
        import obvers
        cases = {
            # archive version, Pro (ESM) version, ours, Ubuntu's likely next versions
            "libass": ("1:0.17.4-2", "1:0.17.4-2ubuntu0.1~esm1", "1:0.17.4-2ubuntu0.1~obuntu1",
                       ["1:0.17.4-2ubuntu0.1", "1:0.17.4-2ubuntu0.2", "1:0.17.4-2ubuntu1"]),
            "srt": ("1.5.4-3", "1.5.4-3ubuntu0.1~esm1", "1.5.4-3ubuntu0.1~obuntu1",
                    ["1.5.4-3ubuntu0.1", "1.5.4-3ubuntu0.2", "1.5.4-3ubuntu1"]),
            "mpv": ("0.41.0-2ubuntu4", "0.41.0-2ubuntu4+esm1", "0.41.0-2ubuntu4+obuntu1",
                    ["0.41.0-2ubuntu4.1", "0.41.0-2ubuntu5"]),
        }
        for name, (archive, esm, ours, later) in cases.items():
            self.assertEqual(obvers.backport_version(esm), ours, name)
            self.assertTrue(self.gt(ours, archive), f"{name}: ours must beat the archive version, or apt never picks it")
            self.assertTrue(self.gt(ours, esm), f"{name}: ours must beat the Pro version, or a scanner still flags it")
            for nxt in later:
                self.assertTrue(self.gt(nxt, ours), f"{name}: Ubuntu's {nxt} must replace ours")
            self.assertEqual(obvers.check(archive, esm, ours), [], name)

    def test_a_plain_rebuild_of_the_old_version_never_replaces_the_fix(self):
        import obvers
        # Ubuntu's no-change rebuilds (build1, ...) do not contain the fix: ours must stay above them
        self.assertTrue(self.gt(obvers.backport_version("1:0.17.4-2ubuntu0.1~esm1"), "1:0.17.4-2build1"))
        self.assertTrue(self.gt(obvers.backport_version("0.41.0-2ubuntu4+esm1"), "0.41.0-2ubuntu4build1"))

    def test_every_patch_recipe_in_the_repository(self):
        import glob
        import obvers
        for fn in glob.glob(os.path.join(HERE, "recipes", "*.json")):
            r = json.load(open(fn))
            if r.get("kind", "patch") != "patch":
                continue
            scheme = r.get("version_scheme", "full")
            ours = obvers.make_version(r["anchor_esm_version"], r.get("respin", 1), scheme)
            self.assertEqual(obvers.check(r["archive_version"], r["anchor_esm_version"], ours, scheme), [], fn)
            for p in r.get("patches", []):
                if p.get("path"):                       # a hand-ported patch kept in the repository
                    data = open(os.path.join(HERE, p["path"]), "rb").read()
                    self.assertEqual(hashlib.sha256(data).hexdigest(), p["sha256"], p["path"])
                    self.assertTrue(difftools.is_patch(data), p["path"])
                    self.assertTrue(p.get("ported_from", {}).get("change"), f"{p['path']}: say what was changed and why")


if __name__ == "__main__":
    unittest.main()
