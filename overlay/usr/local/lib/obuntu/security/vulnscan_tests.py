"""Tests for the scanner-facing security checks (security/vulnscan.py, security/backports.py auto/refresh).

Pure parsing and decision logic on canned apt/dpkg output; nothing reads the live machine,
the network, or root-only files.
Run: cd overlay/usr/local/lib/obuntu && python3 -m unittest security.vulnscan_tests
"""
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401
import contextlib
import io
import os
import sys
import tempfile
import unittest
from unittest import mock

sys.dont_write_bytecode = True
from security import vulnscan as vs  # noqa: E402
from security import backports as bp  # noqa: E402

POLICY = """Package files:
 100 /var/lib/dpkg/status
     release a=now
 500 http://gb.archive.ubuntu.com/ubuntu resolute/universe amd64 Packages
     release v=26.04,o=Ubuntu,a=resolute,n=resolute,l=Ubuntu,c=universe,b=amd64
     origin gb.archive.ubuntu.com
 500 https://apt.ladybird.org noble/main amd64 Packages
     release o=Ladybird,a=noble,n=noble,l=Ladybird,c=main,b=amd64
     origin apt.ladybird.org
 500 https://deb.nodesource.com/node_26.x nodistro/main amd64 Packages
     release o=. nodistro,a=nodistro,n=nodistro,l=. nodistro,c=main,b=amd64
     origin deb.nodesource.com
 500 https://obuntu.dev resolute/main amd64 Packages
     release o=Obuntu,a=resolute,n=resolute,l=Obuntu,c=main,b=amd64
     origin obuntu.dev
 500 file:/var/lib/obuntu/local-repo resolute/ Packages
     release o=Obuntu,a=resolute,n=resolute,l=Obuntu,c=main,b=amd64
"""
CONF = '''Unattended-Upgrade::Allowed-Origins { "${distro_id}:${distro_codename}"; "Obuntu:${distro_codename}"; };
Unattended-Upgrade::Origins-Pattern { "site=deb.nodesource.com"; "site=pkgs.tailscale.com"; };'''


class Esm(unittest.TestCase):
    def test_is_esm(self):
        for v in ("7:8.0.1-3ubuntu2+esm5", "5.5.0-1ubuntu0.1~esm1", "1.86.0-1ubuntu0.26.04.1~esm1"):
            self.assertTrue(vs.is_esm_version(v), v)
        for v in ("7:8.0.1-3ubuntu2", "3.6.5-0.1ubuntu2+obuntu1", "", None):
            self.assertFalse(vs.is_esm_version(v), v)

    def test_classify(self):
        # the archive has no fix: only Ubuntu Pro does
        self.assertEqual(vs.classify_fix("1.5.4-3ubuntu0.1~esm1", "1.5.4-3"), "pro-only")
        # an Obuntu backport sorts above the ESM version, so apt can take it
        self.assertEqual(vs.classify_fix("1.5.4-3ubuntu0.1~esm1", "1.5.4-3ubuntu0.1~obuntu1"), "fixable")
        # Ubuntu Pro attached: the candidate (or later) carries the fix
        self.assertEqual(vs.classify_fix("1.5.4-3ubuntu0.1~esm1", "1.5.4-3ubuntu0.1~esm1", True), "fixable")
        self.assertEqual(vs.classify_fix("2.0-1ubuntu1", "1.9-1"), "fixable")   # normal fix, not yet installed
        self.assertEqual(vs.classify_fix("", "1.9-1"), "none")


class ProOnlyFindings(unittest.TestCase):
    def test_candidates(self):
        out = "mpv:\n  Installed: 0.41.0-2ubuntu4\n  Candidate: 0.41.0-2ubuntu4\n  Version table:\nfoo:\n  Installed: (none)\n  Candidate: (none)\n"
        self.assertEqual(vs.parse_candidates(out), {"mpv": "0.41.0-2ubuntu4", "foo": ""})

    def test_mark_pro_only(self):
        vulns = [{"pkg": "mpv", "fixed": "0.41.0-2ubuntu4+esm1"},        # nothing installable: Pro only
                 {"pkg": "srt", "fixed": "1.5.4-3ubuntu0.1~esm1"},         # Obuntu backport is the candidate
                 {"pkg": "bash", "fixed": "5.3-2ubuntu1"},                 # normal fix: untouched
                 {"pkg": "x", "fixed": ""}]
        cands = {"mpv": "0.41.0-2ubuntu4", "srt": "1.5.4-3ubuntu0.1~obuntu1", "bash": "5.3-2"}
        self.assertEqual(vs.mark_pro_only(vulns, cands, pro_enabled=False), 1)
        self.assertEqual(vulns[0], {"pkg": "mpv", "fixed": "", "pro_fix": "0.41.0-2ubuntu4+esm1"})
        self.assertEqual(vulns[1]["fixed"], "1.5.4-3ubuntu0.1~esm1")
        self.assertEqual(vulns[2]["fixed"], "5.3-2ubuntu1")

    def test_mark_pro_only_with_ubuntu_pro(self):
        vulns = [{"pkg": "mpv", "fixed": "0.41.0-2ubuntu4+esm1"}]
        self.assertEqual(vs.mark_pro_only(vulns, {"mpv": "0.41.0-2ubuntu4"}, pro_enabled=True), 0)
        self.assertEqual(vulns[0]["fixed"], "0.41.0-2ubuntu4+esm1")


class Parsers(unittest.TestCase):
    def test_kept_back(self):
        out = ("Reading package lists...\nCalculating upgrade...\nThe following packages have been kept back:\n"
               "  libfoo1 libbar2\n  baz\nThe following packages will be upgraded:\n  x\n")
        self.assertEqual(vs.parse_kept_back(out), ["libfoo1", "libbar2", "baz"])
        self.assertEqual(vs.parse_kept_back("0 upgraded, 0 newly installed"), [])

    def test_policy_origins(self):
        got = vs.parse_policy_origins(POLICY)
        self.assertIn(("apt.ladybird.org", "Ladybird"), got)
        self.assertIn(("gb.archive.ubuntu.com", "Ubuntu"), got)
        self.assertNotIn("", [h for h, _ in got])  # local file source has no origin line

    def test_uncovered_sources(self):
        # Ubuntu and Obuntu come from Allowed-Origins; NodeSource by site=; the Ladybird repo has neither
        self.assertEqual(vs.uncovered_sources(POLICY, CONF), ["apt.ladybird.org"])
        self.assertEqual(vs.uncovered_sources(POLICY, CONF + '\n"site=apt.ladybird.org";'), [])

    def test_shipped_updater_covers_every_third_party_repo_obuntu_adds(self):
        conf = (_pl.Path(__file__).resolve().parents[3].parent.parent / "etc/apt/apt.conf.d/51obuntu-instant-upgrades").read_text()
        sites, _ = vs.updater_patterns(conf)
        for host in ("apt.ladybird.org", "deb.nodesource.com", "brave-browser-apt-release.s3.brave.com", "pkgs.tailscale.com",
                     "dl.google.com", "obuntu.dev", "aquasecurity.github.io"):
            self.assertIn(host, sites)

    def test_old_kernels(self):
        rows = [("linux-image-7.0.0-40-generic", "7.0.0-40.40"), ("linux-image-7.0.0-44-generic", "7.0.0-44.44"),
                ("linux-image-7.0.0-48-generic", "7.0.0-48.48"), ("linux-image-7.0.0-9-generic", "7.0.0-9.9")]
        self.assertEqual(vs.old_kernels(rows, "7.0.0-44-generic"),
                         ["linux-image-7.0.0-40-generic", "linux-image-7.0.0-9-generic"])
        self.assertEqual(vs.old_kernels(rows[:2], "7.0.0-44-generic"), [])
        self.assertEqual(vs.old_kernels([("linux-image-generic", "7.0.0.48")] + rows[:1], "7.0.0-40-generic"), [])

    def test_local_packages(self):
        out = ("open-whispr/now 1.12.7 amd64 [installed,local]\nqualys-cloud-agent/now 7.5 amd64 [installed,local]\n"
               "mystery/now 1.0 amd64 [installed,local]\nbash/resolute 5.3 amd64 [installed]\n")
        self.assertEqual(vs.parse_local_packages(out), ["mystery", "open-whispr"])
        self.assertEqual(vs.parse_local_packages(out, {"open-whispr"}), ["mystery"])

    def test_gh_deb_table(self):
        with tempfile.NamedTemporaryFile("w", suffix=".sh") as f:
            f.write('APPS=(\n  "openwhispr|OpenWhispr/openwhispr|linux-amd64\\\\.deb$|linux-arm64\\\\.deb$|open-whispr"\n)\n')
            f.flush()
            self.assertEqual(vs.gh_deb_packages(f.name), {"open-whispr"})
        self.assertEqual(vs.gh_deb_packages("/nonexistent"), set())
        real = _pl.Path(__file__).resolve().parents[3] / "bin" / "obuntu-gh-deb"
        self.assertIn("open-whispr", vs.gh_deb_packages(str(real)))


class Findings(unittest.TestCase):
    def base(self, **kw):
        r = {"pro_only": {"checked": True, "index": "live", "suite_enabled": False, "pro_enabled": False, "open": []},
             "uncovered_sources": [], "held": [], "kept_back": [], "old_kernels": [], "local_debs": []}
        r.update(kw)
        return r

    def test_all_clear(self):
        self.assertTrue(all(ok for _, ok, *_ in vs.findings(self.base())))

    def test_each_class_reports(self):
        r = self.base(uncovered_sources=["x.example"], held=["a"], old_kernels=["linux-image-1"], local_debs=["m"])
        r["pro_only"]["open"] = [{"usn": "USN-1-1", "source": "mpv", "state": "no-backport-yet", "fixed": "1~esm1", "cves": 3},
                                 {"usn": "USN-2-1", "source": "srt", "state": "backport-available", "fixed": "1~esm1", "cves": 2}]
        got = {i: (ok, d) for i, ok, _n, _p, d in vs.findings(r)}
        self.assertEqual({i for i, (ok, _) in got.items() if not ok}, {"VS-01", "VS-02", "VS-03", "VS-04", "VS-05"})
        self.assertIn("1 without an Obuntu backport yet, 1 with one to install", got["VS-01"][1])
        self.assertIn("backports suite is off", got["VS-01"][1])

    def test_unknown_index_is_not_a_pass(self):
        r = self.base()
        r["pro_only"]["checked"] = False
        ok = {i: ok for i, ok, *_ in vs.findings(r)}["VS-01"]
        self.assertIsNone(ok)


bp_suite_published = bp.suite_published      # the real one, before the tests mock it


class BackportsAuto(unittest.TestCase):
    def setUp(self):
        self.d = tempfile.mkdtemp()
        self.src = os.path.join(self.d, "b.sources")
        self.off = os.path.join(self.d, "user-off")
        open(self.src, "w").write("Enabled: no\nTypes: deb\n")
        self.p = [mock.patch.object(bp, "SOURCES", self.src), mock.patch.object(bp, "USER_OFF", self.off),
                  mock.patch.object(bp, "pro_esm_apps", return_value=False),
                  mock.patch.object(bp, "suite_published", return_value=True),
                  mock.patch("os.geteuid", return_value=0)]
        for p in self.p:
            p.start()
        self.out = contextlib.redirect_stdout(io.StringIO())
        self.out.__enter__()

    def tearDown(self):
        self.out.__exit__(None, None, None)
        for p in self.p:
            p.stop()
        import shutil
        shutil.rmtree(self.d)

    def enabled(self):
        return "Enabled: yes" in open(self.src).read()

    def test_auto_enables(self):
        self.assertEqual(bp.auto(), 0)
        self.assertTrue(self.enabled())

    def test_auto_respects_user_off(self):
        with mock.patch("subprocess.run"):
            bp.set_enabled(True)
            self.assertFalse(os.path.exists(self.off))
            bp.set_enabled(False)
        self.assertTrue(os.path.exists(self.off))
        bp.auto()
        self.assertFalse(self.enabled())
        with mock.patch("subprocess.run"):
            bp.set_enabled(True)          # turning it on again clears the marker
        self.assertFalse(os.path.exists(self.off))

    def test_auto_skips_with_ubuntu_pro(self):
        with mock.patch.object(bp, "pro_esm_apps", return_value=True):
            bp.auto()
        self.assertFalse(self.enabled())

    def test_auto_waits_until_the_suite_is_published(self):
        # A missing suite would make apt-get update (and every automatic update) fail
        with mock.patch.object(bp, "suite_published", return_value=False):
            self.assertEqual(bp.auto(), 0)
        self.assertFalse(self.enabled())

    def test_published_means_a_clearsigned_inrelease(self):
        open(self.src, "w").write("Enabled: no\nURIs: https://example.invalid\nSuites: s\n")
        with mock.patch.object(bp, "fetch", return_value=b"<html>404</html>"):
            self.assertFalse(bp_suite_published(self.src))
        with mock.patch.object(bp, "fetch", return_value=b"-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA512\n"):
            self.assertTrue(bp_suite_published(self.src))

    def test_auto_needs_root(self):
        with mock.patch("os.geteuid", return_value=1000):
            self.assertEqual(bp.auto(), 1)
        self.assertFalse(self.enabled())


class ProOnlyProgress(unittest.TestCase):
    def test_detail_says_why_there_is_no_backport(self):
        r = {"pro_only": {"checked": True, "suite_enabled": True, "open": [
                {"usn": "USN-1", "source": "ffmpeg", "state": "no-backport-yet", "progress": {"state": "no-public-fix"}},
                {"usn": "USN-2", "source": "ffmpeg", "state": "no-backport-yet", "progress": {"state": "no-public-fix"}},
                {"usn": "USN-3", "source": "qt6-base", "state": "no-backport-yet", "progress": {"state": "in-review"}},
                {"usn": "USN-4", "source": "libgme", "state": "no-backport-yet"}]},
             "uncovered_sources": [], "held": [], "kept_back": [], "old_kernels": [], "local_debs": []}
        d = vs.findings(r)[0][4]
        self.assertIn("4 without an Obuntu backport yet (2 no public fix yet, 1 in review)", d)


if __name__ == "__main__":
    unittest.main()
