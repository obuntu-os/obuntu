#!/usr/bin/env python3
"""Offline unit tests for scripts/upstream-sync.py."""

from __future__ import annotations

import hashlib
import importlib.util
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile
from typing import Any
import unittest


REPO_ROOT = Path(__file__).resolve().parents[1]
SYNC_SCRIPT = REPO_ROOT / "scripts" / "upstream-sync.py"


def load_sync_module():
    spec = importlib.util.spec_from_file_location("upstream_sync", str(SYNC_SCRIPT))
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = mod
    spec.loader.exec_module(mod)
    return mod


sync = load_sync_module()


class FakeGitHubClient(sync.GitHubClient):
    """Deterministic offline stand-in for GitHubClient."""

    def __init__(
        self,
        *,
        releases: dict[str, list[dict[str, Any]]] | None = None,
        blobs: dict[str, bytes] | None = None,
        json_map: dict[str, Any] | None = None,
    ) -> None:
        super().__init__(token=None)
        self._releases = releases or {}
        self._blobs = blobs or {}
        self._json_map = json_map or {}
        self.downloaded_urls: list[str] = []

    def fetch_json(self, url: str) -> Any:
        if url in self._json_map:
            return self._json_map[url]
        raise sync.SyncError(f"Unexpected JSON URL in fake client: {url}")

    def list_releases(self, repo: str, per_page: int = 30) -> list[dict[str, Any]]:
        if repo not in self._releases:
            raise sync.SyncError(f"No mocked releases for {repo}")
        return list(self._releases[repo])

    def get_release_by_tag(self, repo: str, tag: str) -> dict[str, Any]:
        for rel in self._releases.get(repo, []):
            if rel.get("tag_name") == tag:
                return rel
        raise sync.SyncError(f"Release {repo}@{tag} not found in mock")

    def download_bytes(self, url: str, max_bytes: int = 2 * 1024 * 1024) -> bytes:
        self.downloaded_urls.append(url)
        if url not in self._blobs:
            raise sync.SyncError(f"Mocked blob missing: {url}")
        data = self._blobs[url]
        if len(data) > max_bytes:
            raise sync.SyncError("Mocked blob too large")
        return data

    def download_and_sha256(self, url: str, dest: Path) -> tuple[str, int]:
        self.downloaded_urls.append(url)
        if url not in self._blobs:
            raise sync.SyncError(f"Mocked asset missing: {url}")
        data = self._blobs[url]
        dest.write_bytes(data)
        digest = hashlib.sha256(data).hexdigest().lower()
        return sync.validate_sha256(digest), len(data)


def make_flea_release(
    tag: str,
    *,
    amd64_bytes: bytes | None = b"fake-amd64-tarball",
    arm64_bytes: bytes | None = b"fake-arm64-tarball",
    include_shasums: bool = True,
    corrupt_shasum_for: str | None = None,
    include_sidecars: bool = False,
    corrupt_sidecar_for: str | None = None,
    draft: bool = False,
    prerelease: bool = False,
) -> tuple[dict[str, Any], dict[str, bytes]]:
    base = f"https://github.com/thisisgm/flea/releases/download/{tag}"
    assets: list[dict[str, Any]] = []
    blobs: dict[str, bytes] = {}
    shasums_lines: list[str] = []

    for arch_label, blob in (("x86_64", amd64_bytes), ("aarch64", arm64_bytes)):
        if blob is None:
            continue
        name = f"flea-{tag}-linux-{arch_label}.tar.gz"
        url = f"{base}/{name}"
        assets.append({"name": name, "browser_download_url": url})
        blobs[url] = blob
        digest = hashlib.sha256(blob).hexdigest().lower()
        if corrupt_shasum_for == arch_label:
            digest = "0" * 64
        shasums_lines.append(f"{digest}  {name}")

        if include_sidecars:
            sc_name = f"{name}.sha256"
            sc_url = f"{base}/{sc_name}"
            sc_digest = "f" * 64 if corrupt_sidecar_for == arch_label else hashlib.sha256(blob).hexdigest().lower()
            assets.append({"name": sc_name, "browser_download_url": sc_url})
            blobs[sc_url] = f"{sc_digest}  {name}\n".encode("utf-8")

    if include_shasums:
        cs_url = f"{base}/SHASUMS256.txt"
        assets.append({"name": "SHASUMS256.txt", "browser_download_url": cs_url})
        blobs[cs_url] = ("\n".join(shasums_lines) + "\n").encode("utf-8")

    release = {
        "tag_name": tag,
        "draft": draft,
        "prerelease": prerelease,
        "html_url": f"https://github.com/thisisgm/flea/releases/tag/{tag}",
        "published_at": "2026-12-17T00:00:00Z",
        "assets": assets,
    }
    return release, blobs


class SemverAndSelectionTests(unittest.TestCase):
    def test_semver_comparisons(self):
        self.assertEqual(sync.compare_semver("v0.5.1", "v0.5.2"), -1)
        self.assertEqual(sync.compare_semver("v0.5.2", "v0.5.1"), 1)
        self.assertEqual(sync.compare_semver("v0.10.0", "v0.5.1"), 1)
        self.assertEqual(sync.compare_semver("v0.5.1", "v0.10.0"), -1)
        self.assertEqual(sync.compare_semver("v1.0.0", "v0.99.99"), 1)
        self.assertEqual(sync.compare_semver("v0.5.1", "0.5.1"), 0)

    def test_rejects_prereleases_and_non_semver(self):
        for bad in (
            "v0.5.2-rc1",
            "v0.5.2-beta.1",
            "v0.5.2-alpha",
            "v0.5.2+20261217",
            "update-feed",
            "nightly",
            "v0.5",
            "",
        ):
            with self.subTest(tag=bad):
                self.assertIsNone(sync.parse_stable_semver(bad))

    def test_select_latest_release_skips_drafts_prereleases_and_feed_tags(self):
        releases = [
            {"tag_name": "update-feed", "draft": False, "prerelease": False},
            {"tag_name": "v0.11.0", "draft": True, "prerelease": False},
            {"tag_name": "v0.10.1-rc1", "draft": False, "prerelease": False},
            {"tag_name": "v0.10.2", "draft": False, "prerelease": True},
            {"tag_name": "v0.5.1", "draft": False, "prerelease": False},
            {"tag_name": "v0.10.0", "draft": False, "prerelease": False},
            {"tag_name": "v0.5.2", "draft": False, "prerelease": False},
        ]
        chosen = sync.select_latest_release(releases)
        self.assertIsNotNone(chosen)
        self.assertEqual(chosen["tag_name"], "v0.10.0")

    def test_validate_sha256_strict_lowercase_hex(self):
        good = "8ff40cf8294240dea18ade97cb680d6e4fca71d2ca2eabfcd6991059f9f43573"
        self.assertEqual(sync.validate_sha256(good), good)
        for bad in (
            good.upper(),  # uppercase rejected
            good[:-1],  # 63 chars
            good + "a",  # 65 chars
            "g" * 64,  # non-hex
            " " + good,  # leading whitespace
            "",
        ):
            with self.subTest(digest=bad):
                with self.assertRaises(sync.SyncError):
                    sync.validate_sha256(bad)

    def test_parse_checksum_file_formats(self):
        h1 = "a" * 64
        h2 = "b" * 64
        text = f"# comment\n{h1}  flea-v0.5.2-linux-x86_64.tar.gz\n{h2} *./flea-v0.5.2-linux-aarch64.tar.gz\n"
        parsed = sync.parse_checksum_file(text)
        self.assertEqual(parsed["flea-v0.5.2-linux-x86_64.tar.gz"], h1)
        self.assertEqual(parsed["flea-v0.5.2-linux-aarch64.tar.gz"], h2)

        bare = sync.parse_checksum_file(f"{h1}\n", default_filename="flea.tar.gz")
        self.assertEqual(bare["flea.tar.gz"], h1)

        with self.assertRaises(sync.SyncError):
            sync.parse_checksum_file("not-a-valid-hash  flea.tar.gz\n")


class RealRepoParsingTests(unittest.TestCase):
    def test_parse_real_build_flea_deb(self):
        spec = sync.resolve_package("obuntu-flea")
        self.assertEqual(spec.name, "obuntu-flea")
        self.assertEqual(sync.resolve_package("flea").name, "obuntu-flea")

        pin = sync.read_current_pin(spec, REPO_ROOT)
        self.assertIsNotNone(sync.parse_stable_semver(pin["tag"]))
        self.assertIn("amd64", pin["digests"])
        self.assertIn("arm64", pin["digests"])
        sync.validate_sha256(pin["digests"]["amd64"])
        sync.validate_sha256(pin["digests"]["arm64"])

    def test_parse_real_build_gliff_deb(self):
        spec = sync.resolve_package("obuntu-gliff")
        self.assertEqual(sync.resolve_package("gliff").name, "obuntu-gliff")
        pin = sync.read_current_pin(spec, REPO_ROOT)
        self.assertIsNotNone(sync.parse_stable_semver(pin["tag"]))
        sync.validate_git_commit(pin["commit"])

    def test_parse_real_spacedock_pin(self):
        spec = sync.resolve_package("obuntu-spacedock")
        self.assertEqual(spec.name, "obuntu-spacedock")
        self.assertEqual(spec.kind, "python-tarball-pin")
        self.assertEqual(sync.resolve_package("spacedock").name, "obuntu-spacedock")
        pin = sync.read_current_pin(spec, REPO_ROOT)
        semver = sync.parse_stable_semver(pin["tag"])
        self.assertIsNotNone(semver)
        self.assertGreaterEqual(semver, (0, 13, 2))
        sync.validate_sha256(pin["sha256"])

    def test_unknown_package_raises(self):
        with self.assertRaises(sync.SyncError):
            sync.resolve_package("nonexistent-pkg")


# A simulated upstream release that is always newer than whatever Obuntu pins today (the real pin moves forward).
NEWER = "v99.0.0"


class UpdateBehaviorTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="test-upstream-sync-"))
        self.addCleanup(lambda: shutil.rmtree(self.tmp, ignore_errors=True))
        (self.tmp / "scripts").mkdir(parents=True)
        (self.tmp / "docker").mkdir(parents=True)
        (self.tmp / "overlay" / "usr" / "local" / "lib" / "obuntu" / "desktop").mkdir(parents=True)
        shutil.copy2(REPO_ROOT / "scripts" / "build-flea-deb.sh", self.tmp / "scripts" / "build-flea-deb.sh")
        shutil.copy2(REPO_ROOT / "scripts" / "build-gliff-deb.sh", self.tmp / "scripts" / "build-gliff-deb.sh")
        shutil.copy2(REPO_ROOT / "docker" / "Dockerfile.gliff", self.tmp / "docker" / "Dockerfile.gliff")
        shutil.copy2(
            REPO_ROOT / "overlay" / "usr" / "local" / "lib" / "obuntu" / "desktop" / "spacedock.py",
            self.tmp / "overlay" / "usr" / "local" / "lib" / "obuntu" / "desktop" / "spacedock.py",
        )

    def test_update_flea_temp_copy_rewrites_pins_and_passes_bash_n(self):
        spec = sync.resolve_package("obuntu-flea")
        orig_pin = sync.read_current_pin(spec, self.tmp)
        orig_text = (self.tmp / spec.script).read_text(encoding="utf-8")

        amd64_payload = b"mock-flea-0.5.2-amd64-tar-gz-contents"
        arm64_payload = b"mock-flea-0.5.2-arm64-tar-gz-contents"
        exp_amd64 = hashlib.sha256(amd64_payload).hexdigest().lower()
        exp_arm64 = hashlib.sha256(arm64_payload).hexdigest().lower()

        rel, blobs = make_flea_release(
            NEWER,
            amd64_bytes=amd64_payload,
            arm64_bytes=arm64_payload,
            include_shasums=True,
            include_sidecars=True,
        )
        client = FakeGitHubClient(releases={"thisisgm/flea": [rel]}, blobs=blobs)

        res = sync.update_package(spec, repo_root=self.tmp, client=client)
        self.assertTrue(res["updated"])
        self.assertEqual(res["previous_tag"], orig_pin["tag"])
        self.assertEqual(res["new_tag"], NEWER)
        self.assertEqual(res["digests"]["amd64"], exp_amd64)
        self.assertEqual(res["digests"]["arm64"], exp_arm64)
        self.assertTrue(res["assets"]["amd64"]["upstream_checksum_verified"])
        self.assertTrue(res["assets"]["arm64"]["upstream_checksum_verified"])
        self.assertEqual(res["files_changed"], ["scripts/build-flea-deb.sh"])

        # Re-read updated script directly and verify pins + bash -n + exec bit
        new_pin = sync.read_current_pin(spec, self.tmp)
        self.assertEqual(new_pin["tag"], NEWER)
        self.assertEqual(new_pin["digests"]["amd64"], exp_amd64)
        self.assertEqual(new_pin["digests"]["arm64"], exp_arm64)

        updated_path = self.tmp / spec.script
        updated_text = updated_path.read_text(encoding="utf-8")
        self.assertIn(f"# Pinned upstream SHASUMS256.txt digests for thisisgm/flea {NEWER}", updated_text)
        # Ensure unrelated lines were untouched (same line count)
        self.assertEqual(len(updated_text.splitlines()), len(orig_text.splitlines()))
        self.assertTrue(bool(updated_path.stat().st_mode & stat.S_IXUSR))

        proc = subprocess.run(["bash", "-n", str(updated_path)], capture_output=True, text=True)
        self.assertEqual(proc.returncode, 0, proc.stderr)

    def test_update_flea_dry_run_does_not_modify_file(self):
        spec = sync.resolve_package("obuntu-flea")
        before = (self.tmp / spec.script).read_text(encoding="utf-8")
        rel, blobs = make_flea_release(NEWER)
        client = FakeGitHubClient(releases={"thisisgm/flea": [rel]}, blobs=blobs)

        res = sync.update_package(spec, dry_run=True, repo_root=self.tmp, client=client)
        self.assertTrue(res["updated"])
        self.assertTrue(res["dry_run"])
        self.assertEqual((self.tmp / spec.script).read_text(encoding="utf-8"), before)

    def test_idempotent_noop_when_already_latest(self):
        spec = sync.resolve_package("obuntu-flea")
        current_tag = sync.read_current_pin(spec, self.tmp)["tag"]
        before = (self.tmp / spec.script).read_text(encoding="utf-8")
        rel, blobs = make_flea_release(current_tag)
        client = FakeGitHubClient(releases={"thisisgm/flea": [rel]}, blobs=blobs)

        res = sync.update_package(spec, repo_root=self.tmp, client=client)
        self.assertFalse(res["updated"])
        self.assertEqual(res["reason"], "already-up-to-date")
        self.assertEqual(res["files_changed"], [])
        self.assertEqual(client.downloaded_urls, [])
        self.assertEqual((self.tmp / spec.script).read_text(encoding="utf-8"), before)

    def test_refuses_downgrade_unless_force(self):
        spec = sync.resolve_package("obuntu-flea")
        rel, blobs = make_flea_release("v0.4.0")
        client = FakeGitHubClient(releases={"thisisgm/flea": [rel]}, blobs=blobs)

        with self.assertRaisesRegex(sync.SyncError, "downgrade"):
            sync.update_package(spec, repo_root=self.tmp, client=client)

        res = sync.update_package(spec, force=True, repo_root=self.tmp, client=client)
        self.assertTrue(res["updated"])
        self.assertEqual(res["new_tag"], "v0.4.0")

    def test_refuses_missing_arch_asset(self):
        spec = sync.resolve_package("obuntu-flea")
        before = (self.tmp / spec.script).read_text(encoding="utf-8")
        rel, blobs = make_flea_release(NEWER, arm64_bytes=None)
        client = FakeGitHubClient(releases={"thisisgm/flea": [rel]}, blobs=blobs)

        with self.assertRaisesRegex(sync.SyncError, "missing required architecture"):
            sync.update_package(spec, repo_root=self.tmp, client=client)

        self.assertEqual(client.downloaded_urls, [])
        self.assertEqual((self.tmp / spec.script).read_text(encoding="utf-8"), before)

    def test_refuses_upstream_checksum_mismatch(self):
        spec = sync.resolve_package("obuntu-flea")
        before = (self.tmp / spec.script).read_text(encoding="utf-8")
        rel, blobs = make_flea_release(NEWER, corrupt_shasum_for="x86_64")
        client = FakeGitHubClient(releases={"thisisgm/flea": [rel]}, blobs=blobs)

        with self.assertRaisesRegex(sync.SyncError, "SHA-256 mismatch"):
            sync.update_package(spec, repo_root=self.tmp, client=client)

        self.assertEqual((self.tmp / spec.script).read_text(encoding="utf-8"), before)

    def test_refuses_conflicting_sidecar_checksum(self):
        spec = sync.resolve_package("obuntu-flea")
        rel, blobs = make_flea_release(
            NEWER, include_shasums=True, include_sidecars=True, corrupt_sidecar_for="aarch64"
        )
        client = FakeGitHubClient(releases={"thisisgm/flea": [rel]}, blobs=blobs)

        with self.assertRaisesRegex(sync.SyncError, "Conflicting upstream checksums"):
            sync.update_package(spec, repo_root=self.tmp, client=client)

    def test_check_package_reports_outdated_and_up_to_date(self):
        spec = sync.resolve_package("obuntu-flea")
        current_tag = sync.read_current_pin(spec, self.tmp)["tag"]

        rel_same, _ = make_flea_release(current_tag)
        rel_feed = {"tag_name": "update-feed", "draft": False, "prerelease": False, "assets": []}
        c_same = FakeGitHubClient(releases={"thisisgm/flea": [rel_feed, rel_same]})
        r_same = sync.check_package(spec, repo_root=self.tmp, client=c_same)
        self.assertFalse(r_same["outdated"])
        self.assertEqual(r_same["status"], "up-to-date")

        rel_new, _ = make_flea_release("v0.10.0")
        c_new = FakeGitHubClient(releases={"thisisgm/flea": [rel_feed, rel_new, rel_same]})
        r_new = sync.check_package(spec, repo_root=self.tmp, client=c_new)
        self.assertTrue(r_new["outdated"])
        self.assertEqual(r_new["status"], "outdated")
        self.assertEqual(r_new["latest_tag"], "v0.10.0")

    def test_update_gliff_dereferences_annotated_tag_and_updates_dockerfile(self):
        spec = sync.resolve_package("obuntu-gliff")
        tag_sha = "1" * 40
        commit_sha = "abcdef0123456789abcdef0123456789abcdef01"
        rel = {
            "tag_name": "v0.6.0",
            "draft": False,
            "prerelease": False,
            "html_url": "https://github.com/omacom/gliff/releases/tag/v0.6.0",
            "assets": [],
        }
        tag_url = f"{sync.GITHUB_API_BASE}/repos/omacom/gliff/git/tags/{tag_sha}"
        json_map = {
            f"{sync.GITHUB_API_BASE}/repos/omacom/gliff/git/ref/tags/v0.6.0": {
                "object": {"type": "tag", "sha": tag_sha, "url": tag_url}
            },
            tag_url: {
                "object": {"type": "commit", "sha": commit_sha}
            },
        }
        client = FakeGitHubClient(releases={"omacom/gliff": [rel]}, json_map=json_map)

        res = sync.update_package(spec, repo_root=self.tmp, client=client)
        self.assertTrue(res["updated"])
        self.assertEqual(res["new_tag"], "v0.6.0")
        self.assertEqual(res["commit"], commit_sha)
        self.assertEqual(
            res["files_changed"],
            ["scripts/build-gliff-deb.sh", "docker/Dockerfile.gliff"],
        )

        new_pin = sync.read_current_pin(spec, self.tmp)
        self.assertEqual(new_pin["tag"], "v0.6.0")
        self.assertEqual(new_pin["commit"], commit_sha)
        df_text = (self.tmp / "docker" / "Dockerfile.gliff").read_text(encoding="utf-8")
        self.assertIn("ARG GLIFF_TAG=v0.6.0", df_text)
        self.assertIn(f"ARG GLIFF_COMMIT={commit_sha}", df_text)

        proc = subprocess.run(
            ["bash", "-n", str(self.tmp / "scripts" / "build-gliff-deb.sh")],
            capture_output=True,
            text=True,
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)

    def test_check_spacedock_reports_outdated_and_up_to_date(self):
        spec = sync.resolve_package("obuntu-spacedock")
        current_pin = sync.read_current_pin(spec, self.tmp)
        current_tag = current_pin["tag"]

        rel_same = {
            "tag_name": current_tag,
            "draft": False,
            "prerelease": False,
            "html_url": f"https://github.com/priard/spacedock/releases/tag/{current_tag}",
            "assets": [],
        }
        rel_pre = {
            "tag_name": "v0.99.0-rc1",
            "draft": False,
            "prerelease": True,
            "assets": [],
        }
        c_same = FakeGitHubClient(releases={"priard/spacedock": [rel_pre, rel_same]})
        r_same = sync.check_package(spec, repo_root=self.tmp, client=c_same)
        self.assertFalse(r_same["outdated"])
        self.assertEqual(r_same["status"], "up-to-date")
        self.assertEqual(r_same["current_sha256"], current_pin["sha256"])

        rel_new = {
            "tag_name": "v0.14.0",
            "draft": False,
            "prerelease": False,
            "html_url": "https://github.com/priard/spacedock/releases/tag/v0.14.0",
            "assets": [],
        }
        c_new = FakeGitHubClient(releases={"priard/spacedock": [rel_pre, rel_new, rel_same]})
        r_new = sync.check_package(spec, repo_root=self.tmp, client=c_new)
        self.assertTrue(r_new["outdated"])
        self.assertEqual(r_new["status"], "outdated")
        self.assertEqual(r_new["latest_tag"], "v0.14.0")

    def test_update_spacedock_rewrites_pin_sha256_and_validates_syntax(self):
        spec = sync.resolve_package("obuntu-spacedock")
        target_path = self.tmp / spec.script
        orig_pin = sync.read_current_pin(spec, self.tmp)
        orig_text = target_path.read_text(encoding="utf-8")

        tarball_bytes = b"mock-spacedock-v0.14.0-source-tarball"
        expected_sha = hashlib.sha256(tarball_bytes).hexdigest().lower()
        tarball_url = "https://github.com/priard/spacedock/archive/refs/tags/v0.14.0.tar.gz"
        rel = {
            "tag_name": "v0.14.0",
            "draft": False,
            "prerelease": False,
            "html_url": "https://github.com/priard/spacedock/releases/tag/v0.14.0",
            "assets": [],
        }
        client = FakeGitHubClient(
            releases={"priard/spacedock": [rel]},
            blobs={tarball_url: tarball_bytes},
        )

        # Dry run validates syntax without modifying the file
        dry = sync.update_package(spec, dry_run=True, repo_root=self.tmp, client=client)
        self.assertTrue(dry["updated"])
        self.assertTrue(dry["dry_run"])
        self.assertEqual(dry["sha256"], expected_sha)
        self.assertEqual(target_path.read_text(encoding="utf-8"), orig_text)

        # Real update rewrites ONLY PINNED_REF and PINNED_SHA256
        res = sync.update_package(spec, repo_root=self.tmp, client=client)
        self.assertTrue(res["updated"])
        self.assertEqual(res["previous_tag"], orig_pin["tag"])
        self.assertEqual(res["new_tag"], "v0.14.0")
        self.assertEqual(res["sha256"], expected_sha)
        self.assertEqual(res["tarball_url"], tarball_url)
        self.assertEqual(res["files_changed"], [spec.script])

        new_pin = sync.read_current_pin(spec, self.tmp)
        self.assertEqual(new_pin["tag"], "v0.14.0")
        self.assertEqual(new_pin["sha256"], expected_sha)

        updated_text = target_path.read_text(encoding="utf-8")
        self.assertEqual(len(updated_text.splitlines()), len(orig_text.splitlines()))
        sync.validate_python_syntax(target_path)

        # Idempotent no-op once already at v0.14.0
        client.downloaded_urls.clear()
        noop = sync.update_package(spec, repo_root=self.tmp, client=client)
        self.assertFalse(noop["updated"])
        self.assertEqual(noop["reason"], "already-up-to-date")
        self.assertEqual(client.downloaded_urls, [])

    def test_validate_python_syntax_rejects_invalid_python(self):
        bad_py = self.tmp / "broken.py"
        bad_py.write_text("def broken(:\n    pass\n", encoding="utf-8")
        with self.assertRaisesRegex(sync.SyncError, "py_compile validation failed"):
            sync.validate_python_syntax(bad_py)


if __name__ == "__main__":
    unittest.main()
