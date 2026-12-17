#!/usr/bin/env python3
"""Automated upstream GitHub-release sync for pinned Obuntu packages & integrations.

Tracks upstream releases for pinned third-party .deb build scripts and desktop
integrations in this repository (for example ``obuntu-flea`` from
``thisisgm/flea``, ``obuntu-gliff`` from ``omacom/gliff``, and
``obuntu-spacedock`` from ``priard/spacedock``).

Commands:
  check   Read pinned versions from build scripts / integration modules, query
          GitHub Releases API, and report whether each package is up to date
          or outdated.
  update  Download upstream release assets or tag tarballs (or resolve git tag
          commit), verify SHA-256 digests (cross-checking upstream checksum
          files when present), update ONLY the pinned version/digest lines, and
          validate rewritten shell scripts with ``bash -n`` or Python modules
          with ``py_compile`` + unit tests.

Safety guarantees:
  - Standard library only; never executes downloaded binaries or scripts.
  - Ignores draft releases, prereleases, and non-semver tags (e.g. feed tags).
  - Never downgrades unless ``--force`` is explicitly passed.
  - Refuses releases missing any required architecture asset.
  - Strictly validates every SHA-256 digest is 64 lowercase hex characters and
    every git commit SHA is 40 lowercase hex characters.
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass, field
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
from typing import Any
import urllib.error
import urllib.parse
import urllib.request


SCRIPT_DIR = Path(__file__).resolve().parent
DEFAULT_REPO_ROOT = SCRIPT_DIR.parent

GITHUB_API_BASE = "https://api.github.com"
ALLOWED_DOWNLOAD_SCHEMES = ("https",)

SEMVER_RE = re.compile(
    r"^v?(?P<major>0|[1-9]\d*)\.(?P<minor>0|[1-9]\d*)\.(?P<patch>0|[1-9]\d*)$"
)
SHA256_HEX_RE = re.compile(r"^[0-9a-f]{64}$")
GIT_SHA_RE = re.compile(r"^[0-9a-f]{40}$")
PACKAGE_NAME_RE = re.compile(r"^[a-z0-9][a-z0-9-]*$")


class SyncError(RuntimeError):
    """Raised when an upstream sync check or update cannot proceed safely."""


@dataclass(frozen=True)
class ArchAssetSpec:
    """Mapping from a Debian architecture to its build-script SHA var and asset name."""

    deb_arch: str
    sha_var: str
    asset_template: str  # formatted with tag=..., version=...


@dataclass(frozen=True)
class PackageSpec:
    """Registry entry for a pinned upstream GitHub-release package or integration."""

    name: str
    repo: str
    kind: str  # "release-assets", "git-tag-commit", or "python-tarball-pin"
    script: str
    tag_var: str
    aliases: tuple[str, ...] = ()
    pkg_rev_var: str | None = None
    arch_assets: tuple[ArchAssetSpec, ...] = ()
    checksum_assets: tuple[str, ...] = ()
    comment_prefix: str | None = None
    commit_var: str | None = None
    sha_var: str | None = None
    tarball_url_template: str | None = None
    unittest_cwd: str | None = None
    unittest_module: str | None = None
    dockerfile: str | None = None
    arches: tuple[str, ...] = ("amd64", "arm64")


REGISTRY: dict[str, PackageSpec] = {
    "obuntu-flea": PackageSpec(
        name="obuntu-flea",
        repo="thisisgm/flea",
        kind="release-assets",
        script="scripts/build-flea-deb.sh",
        tag_var="FLEA_TAG",
        aliases=("flea",),
        pkg_rev_var="FLEA_PKG_REV",
        arch_assets=(
            ArchAssetSpec(
                deb_arch="amd64",
                sha_var="FLEA_SHA256_AMD64",
                asset_template="flea-{tag}-linux-x86_64.tar.gz",
            ),
            ArchAssetSpec(
                deb_arch="arm64",
                sha_var="FLEA_SHA256_ARM64",
                asset_template="flea-{tag}-linux-aarch64.tar.gz",
            ),
        ),
        checksum_assets=("SHASUMS256.txt",),
        comment_prefix="# Pinned upstream SHASUMS256.txt digests for thisisgm/flea ",
        arches=("amd64", "arm64"),
    ),
    "obuntu-gliff": PackageSpec(
        name="obuntu-gliff",
        repo="omacom/gliff",
        kind="git-tag-commit",
        script="scripts/build-gliff-deb.sh",
        tag_var="GLIFF_TAG",
        aliases=("gliff",),
        commit_var="GLIFF_COMMIT",
        dockerfile="docker/Dockerfile.gliff",
        arches=("amd64",),
    ),
    "obuntu-spacedock": PackageSpec(
        name="obuntu-spacedock",
        repo="priard/spacedock",
        kind="python-tarball-pin",
        script="overlay/usr/local/lib/obuntu/desktop/spacedock.py",
        tag_var="PINNED_REF",
        aliases=("spacedock",),
        sha_var="PINNED_SHA256",
        tarball_url_template="https://github.com/{repo}/archive/refs/tags/{tag}.tar.gz",
        unittest_cwd="overlay/usr/local/lib/obuntu",
        unittest_module="desktop.spacedock_tests",
        arches=("all",),
    ),
}


def resolve_package(name: str) -> PackageSpec:
    """Resolve a canonical package name or alias to its PackageSpec."""
    key = name.strip().lower()
    if key in REGISTRY:
        return REGISTRY[key]
    for spec in REGISTRY.values():
        if key in spec.aliases:
            return spec
    known = ", ".join(sorted(REGISTRY))
    raise SyncError(f"Unknown package '{name}'. Registered packages: {known}")


def parse_stable_semver(tag: str) -> tuple[int, int, int] | None:
    """Parse a strict stable semver tag (e.g. 'v0.5.1' or '0.10.0').

    Returns None for drafts/prereleases (e.g. 'v0.5.2-rc1'), build metadata,
    or non-version tags (e.g. 'update-feed').
    """
    m = SEMVER_RE.fullmatch(tag.strip())
    if not m:
        return None
    return (int(m.group("major")), int(m.group("minor")), int(m.group("patch")))


def compare_semver(left: str, right: str) -> int:
    """Compare two stable semver tags; returns -1, 0, or 1."""
    lv = parse_stable_semver(left)
    rv = parse_stable_semver(right)
    if lv is None:
        raise SyncError(f"Not a valid stable semver tag: {left!r}")
    if rv is None:
        raise SyncError(f"Not a valid stable semver tag: {right!r}")
    if lv < rv:
        return -1
    if lv > rv:
        return 1
    return 0


def validate_sha256(digest: str) -> str:
    """Verify a digest is exactly 64 lowercase hexadecimal characters."""
    if not isinstance(digest, str) or not SHA256_HEX_RE.fullmatch(digest):
        raise SyncError(
            f"Invalid SHA-256 digest {digest!r}: expected 64 lowercase hex characters"
        )
    return digest


def validate_git_commit(sha: str) -> str:
    """Verify a git commit SHA is exactly 40 lowercase hexadecimal characters."""
    if not isinstance(sha, str) or not GIT_SHA_RE.fullmatch(sha):
        raise SyncError(
            f"Invalid git commit SHA {sha!r}: expected 40 lowercase hex characters"
        )
    return sha


def select_latest_release(releases: list[dict[str, Any]]) -> dict[str, Any] | None:
    """Return the highest stable semver release, ignoring drafts and prereleases."""
    best_ver: tuple[int, int, int] | None = None
    best_rel: dict[str, Any] | None = None
    for rel in releases:
        if not isinstance(rel, dict):
            continue
        if rel.get("draft") or rel.get("prerelease"):
            continue
        tag = str(rel.get("tag_name") or "").strip()
        ver = parse_stable_semver(tag)
        if ver is None:
            continue
        if best_ver is None or ver > best_ver:
            best_ver = ver
            best_rel = rel
    return best_rel


def parse_checksum_file(
    text: str, default_filename: str | None = None
) -> dict[str, str]:
    """Parse sha256sum-style checksum text into ``{basename: sha256_hex}``.

    Supports:
      - ``<64-hex>  <filename>``
      - ``<64-hex> *<filename>``
      - ``<64-hex>  ./path/to/<filename>``
      - ``<64-hex>`` (bare digest when ``default_filename`` is provided)
    """
    digests: dict[str, str] = {}
    for raw_line in text.splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split(None, 1)
        if len(parts) == 1:
            if default_filename is not None:
                candidate = parts[0].strip()
                if not SHA256_HEX_RE.fullmatch(candidate):
                    raise SyncError(
                        f"Invalid SHA-256 in checksum file for {default_filename}: {candidate!r}"
                    )
                digests[Path(default_filename).name] = candidate
            continue
        digest_raw, fname_raw = parts[0].strip(), parts[1].strip()
        if fname_raw.startswith("*"):
            fname_raw = fname_raw[1:]
        fname = Path(fname_raw).name
        if not fname:
            continue
        if not SHA256_HEX_RE.fullmatch(digest_raw):
            raise SyncError(
                f"Invalid SHA-256 in checksum file for {fname}: {digest_raw!r}"
            )
        digests[fname] = digest_raw
    return digests


def _shell_var_pattern(var_name: str, value_pattern: str) -> re.Pattern[str]:
    return re.compile(
        rf'^(?P<prefix>{re.escape(var_name)}="\$\{{{re.escape(var_name)}:-)'
        rf"(?P<val>{value_pattern})"
        r'(?P<suffix>\}")$',
        re.MULTILINE,
    )


def _python_str_var_pattern(var_name: str, value_pattern: str) -> re.Pattern[str]:
    return re.compile(
        rf'^(?P<prefix>{re.escape(var_name)}\s*=\s*")'
        rf"(?P<val>{value_pattern})"
        r'(?P<suffix>")$',
        re.MULTILINE,
    )


def _extract_single(pattern: re.Pattern[str], text: str, label: str, path: Path) -> str:
    matches = list(pattern.finditer(text))
    if len(matches) != 1:
        raise SyncError(
            f"Expected exactly 1 match for {label} in {path}, found {len(matches)}"
        )
    return matches[0].group("val")


def _replace_single(
    pattern: re.Pattern[str], text: str, new_val: str, label: str, path: Path
) -> str:
    matches = list(pattern.finditer(text))
    if len(matches) != 1:
        raise SyncError(
            f"Expected exactly 1 match for {label} in {path}, found {len(matches)}"
        )
    return pattern.sub(lambda m: f"{m.group('prefix')}{new_val}{m.group('suffix')}", text, count=1)


def read_current_pin(spec: PackageSpec, repo_root: Path) -> dict[str, Any]:
    """Read the currently pinned version and digests/commit from a package's source file."""
    script_path = repo_root / spec.script
    if not script_path.is_file():
        raise SyncError(f"Pinned source file not found: {script_path}")
    text = script_path.read_text(encoding="utf-8")

    if spec.kind == "python-tarball-pin":
        tag_pat = _python_str_var_pattern(spec.tag_var, r'[^"\s]+')
        current_tag = _extract_single(tag_pat, text, spec.tag_var, script_path)
        if parse_stable_semver(current_tag) is None:
            raise SyncError(
                f"Pinned {spec.tag_var}={current_tag!r} in {script_path} is not valid stable semver"
            )
        if not spec.sha_var:
            raise SyncError(f"Package {spec.name} missing sha_var configuration")
        sha_pat = _python_str_var_pattern(spec.sha_var, r'[^"\s]+')
        raw_sha = _extract_single(sha_pat, text, spec.sha_var, script_path)
        return {
            "tag": current_tag,
            "script": str(script_path),
            "sha256": validate_sha256(raw_sha),
        }

    tag_pat = _shell_var_pattern(spec.tag_var, r'[^"}\s]+')
    current_tag = _extract_single(tag_pat, text, spec.tag_var, script_path)
    if parse_stable_semver(current_tag) is None:
        raise SyncError(
            f"Pinned {spec.tag_var}={current_tag!r} in {script_path} is not valid stable semver"
        )

    result: dict[str, Any] = {
        "tag": current_tag,
        "script": str(script_path),
    }

    if spec.pkg_rev_var:
        rev_pat = _shell_var_pattern(spec.pkg_rev_var, r"\d+")
        result["pkg_rev"] = _extract_single(rev_pat, text, spec.pkg_rev_var, script_path)

    if spec.kind == "release-assets":
        digests: dict[str, str] = {}
        for arch_spec in spec.arch_assets:
            sha_pat = _shell_var_pattern(arch_spec.sha_var, r'[^"}\s]+')
            raw_sha = _extract_single(sha_pat, text, arch_spec.sha_var, script_path)
            digests[arch_spec.deb_arch] = validate_sha256(raw_sha)
        result["digests"] = digests
    elif spec.kind == "git-tag-commit":
        if not spec.commit_var:
            raise SyncError(f"Package {spec.name} missing commit_var configuration")
        commit_pat = _shell_var_pattern(spec.commit_var, r'[^"}\s]+')
        raw_commit = _extract_single(commit_pat, text, spec.commit_var, script_path)
        result["commit"] = validate_git_commit(raw_commit)
    else:
        raise SyncError(f"Unsupported package kind: {spec.kind!r}")

    return result


def rewrite_release_assets_script(
    text: str,
    spec: PackageSpec,
    new_tag: str,
    new_digests: dict[str, str],
    script_path: Path,
    reset_pkg_rev: bool = True,
) -> str:
    """Return updated build-script content with ONLY pinned tag/SHA-256 lines rewritten."""
    if parse_stable_semver(new_tag) is None:
        raise SyncError(f"Refusing to write non-semver tag: {new_tag!r}")

    out = _replace_single(
        _shell_var_pattern(spec.tag_var, r'[^"}\s]+'),
        text,
        new_tag,
        spec.tag_var,
        script_path,
    )

    if reset_pkg_rev and spec.pkg_rev_var:
        out = _replace_single(
            _shell_var_pattern(spec.pkg_rev_var, r"\d+"),
            out,
            "1",
            spec.pkg_rev_var,
            script_path,
        )

    for arch_spec in spec.arch_assets:
        if arch_spec.deb_arch not in new_digests:
            raise SyncError(
                f"Missing computed SHA-256 for required architecture '{arch_spec.deb_arch}'"
            )
        digest = validate_sha256(new_digests[arch_spec.deb_arch])
        out = _replace_single(
            _shell_var_pattern(arch_spec.sha_var, r'[^"}\s]+'),
            out,
            digest,
            arch_spec.sha_var,
            script_path,
        )

    if spec.comment_prefix:
        comment_pat = re.compile(
            rf"^(?P<prefix>{re.escape(spec.comment_prefix)})(?P<val>v?\d+\.\d+\.\d+)(?P<suffix>)$",
            re.MULTILINE,
        )
        if len(list(comment_pat.finditer(out))) == 1:
            out = _replace_single(comment_pat, out, new_tag, "pinned comment", script_path)

    return out


def rewrite_git_tag_commit_script(
    text: str,
    spec: PackageSpec,
    new_tag: str,
    new_commit: str,
    script_path: Path,
) -> str:
    """Return updated build-script content with pinned tag and git commit SHA rewritten."""
    if parse_stable_semver(new_tag) is None:
        raise SyncError(f"Refusing to write non-semver tag: {new_tag!r}")
    commit = validate_git_commit(new_commit)
    if not spec.commit_var:
        raise SyncError(f"Package {spec.name} missing commit_var")

    out = _replace_single(
        _shell_var_pattern(spec.tag_var, r'[^"}\s]+'),
        text,
        new_tag,
        spec.tag_var,
        script_path,
    )
    out = _replace_single(
        _shell_var_pattern(spec.commit_var, r'[^"}\s]+'),
        out,
        commit,
        spec.commit_var,
        script_path,
    )
    return out


def rewrite_dockerfile_pins(
    text: str,
    spec: PackageSpec,
    new_tag: str,
    new_commit: str,
    dockerfile_path: Path,
) -> str:
    """Update ARG <TAG_VAR>=... and ARG <COMMIT_VAR>=... lines in a Dockerfile."""
    commit = validate_git_commit(new_commit)
    if not spec.commit_var:
        raise SyncError(f"Package {spec.name} missing commit_var")
    tag_arg_pat = re.compile(
        rf"^(?P<prefix>ARG {re.escape(spec.tag_var)}=)(?P<val>\S+)(?P<suffix>)$",
        re.MULTILINE,
    )
    commit_arg_pat = re.compile(
        rf"^(?P<prefix>ARG {re.escape(spec.commit_var)}=)(?P<val>\S+)(?P<suffix>)$",
        re.MULTILINE,
    )
    out = _replace_single(tag_arg_pat, text, new_tag, f"ARG {spec.tag_var}", dockerfile_path)
    out = _replace_single(
        commit_arg_pat, out, commit, f"ARG {spec.commit_var}", dockerfile_path
    )
    return out


def rewrite_python_tarball_pin(
    text: str,
    spec: PackageSpec,
    new_tag: str,
    new_sha256: str,
    script_path: Path,
) -> str:
    """Return updated Python module content with ONLY pinned tag/SHA-256 lines rewritten."""
    if parse_stable_semver(new_tag) is None:
        raise SyncError(f"Refusing to write non-semver tag: {new_tag!r}")
    sha = validate_sha256(new_sha256)
    if not spec.sha_var:
        raise SyncError(f"Package {spec.name} missing sha_var")

    out = _replace_single(
        _python_str_var_pattern(spec.tag_var, r'[^"\s]+'),
        text,
        new_tag,
        spec.tag_var,
        script_path,
    )
    out = _replace_single(
        _python_str_var_pattern(spec.sha_var, r'[^"\s]+'),
        out,
        sha,
        spec.sha_var,
        script_path,
    )
    return out


def validate_bash_syntax(script_path: Path) -> None:
    """Validate shell script syntax with ``bash -n``."""
    proc = subprocess.run(
        ["bash", "-n", str(script_path)],
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        err = (proc.stderr or proc.stdout).strip()
        raise SyncError(f"bash -n validation failed for {script_path}: {err}")


def validate_python_syntax(script_path: Path) -> None:
    """Validate Python module syntax with ``py_compile`` without writing __pycache__."""
    with tempfile.TemporaryDirectory(prefix="obuntu-pycompile-") as td:
        cfile = str(Path(td) / "check.pyc")
        proc = subprocess.run(
            [
                sys.executable,
                "-I",
                "-c",
                "import py_compile, sys; py_compile.compile(sys.argv[1], cfile=sys.argv[2], doraise=True)",
                str(script_path),
                cfile,
            ],
            capture_output=True,
            text=True,
            check=False,
        )
    if proc.returncode != 0:
        err = (proc.stderr or proc.stdout).strip()
        raise SyncError(f"py_compile validation failed for {script_path}: {err}")


def validate_python_unittests(repo_root: Path, cwd_rel: str, module_name: str) -> None:
    """Run a package's Python unittest suite when present in ``repo_root``."""
    cwd = repo_root / cwd_rel
    mod_file = cwd / (module_name.replace(".", "/") + ".py")
    if not mod_file.is_file():
        return
    proc = subprocess.run(
        [sys.executable, "-B", "-m", "unittest", "-q", module_name],
        cwd=str(cwd),
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        err = (proc.stderr or proc.stdout).strip()
        raise SyncError(f"unittest {module_name} failed after update: {err}")


def _validate_https_url(url: str) -> None:
    parsed = urllib.parse.urlparse(url)
    if parsed.scheme not in ALLOWED_DOWNLOAD_SCHEMES or not parsed.netloc:
        raise SyncError(f"Refusing non-HTTPS URL: {url!r}")


def _atomic_write_script(target_path: Path, content: str, dry_run: bool) -> None:
    """Validate rewritten shell script with ``bash -n`` and atomically replace target."""
    if dry_run:
        with tempfile.NamedTemporaryFile(
            mode="w", encoding="utf-8", suffix=".sh", delete=False
        ) as tf:
            tf.write(content)
            tmp_path = Path(tf.name)
        try:
            validate_bash_syntax(tmp_path)
        finally:
            tmp_path.unlink(missing_ok=True)
        return

    fd, tmp_name = tempfile.mkstemp(
        dir=str(target_path.parent), prefix=f".{target_path.name}.", suffix=".tmp"
    )
    tmp_path = Path(tmp_name)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            fh.write(content)
        shutil.copymode(target_path, tmp_path)
        validate_bash_syntax(tmp_path)
        os.replace(tmp_path, target_path)
    except Exception:
        tmp_path.unlink(missing_ok=True)
        raise


def _atomic_write_python(target_path: Path, content: str, dry_run: bool) -> None:
    """Validate rewritten Python module with ``py_compile`` and atomically replace target."""
    if dry_run:
        with tempfile.NamedTemporaryFile(
            mode="w", encoding="utf-8", suffix=".py", delete=False
        ) as tf:
            tf.write(content)
            tmp_path = Path(tf.name)
        try:
            validate_python_syntax(tmp_path)
        finally:
            tmp_path.unlink(missing_ok=True)
        return

    fd, tmp_name = tempfile.mkstemp(
        dir=str(target_path.parent), prefix=f".{target_path.name}.", suffix=".tmp"
    )
    tmp_path = Path(tmp_name)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            fh.write(content)
        shutil.copymode(target_path, tmp_path)
        validate_python_syntax(tmp_path)
        os.replace(tmp_path, target_path)
    except Exception:
        tmp_path.unlink(missing_ok=True)
        raise


def _atomic_write_text(target_path: Path, content: str, dry_run: bool) -> None:
    """Atomically replace a non-shell text file (such as a Dockerfile)."""
    if dry_run:
        return
    fd, tmp_name = tempfile.mkstemp(
        dir=str(target_path.parent), prefix=f".{target_path.name}.", suffix=".tmp"
    )
    tmp_path = Path(tmp_name)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            fh.write(content)
        shutil.copymode(target_path, tmp_path)
        os.replace(tmp_path, target_path)
    except Exception:
        tmp_path.unlink(missing_ok=True)
        raise


class GitHubClient:
    """Minimal stdlib-only GitHub API & release asset HTTP client."""

    def __init__(self, token: str | None = None, timeout: int = 60) -> None:
        self.token = (
            token
            if token is not None
            else (os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_TOKEN") or "").strip()
            or None
        )
        self.timeout = timeout

    def _api_headers(self) -> dict[str, str]:
        headers = {
            "User-Agent": "obuntu-upstream-sync/1.0",
            "Accept": "application/vnd.github+json",
            "X-GitHub-Api-Version": "2022-11-28",
        }
        if self.token:
            headers["Authorization"] = f"Bearer {self.token}"
        return headers

    def fetch_json(self, url: str) -> Any:
        _validate_https_url(url)
        req = urllib.request.Request(url, headers=self._api_headers())
        try:
            with urllib.request.urlopen(req, timeout=self.timeout) as resp:
                return json.loads(resp.read().decode("utf-8"))
        except urllib.error.HTTPError as exc:
            body = ""
            try:
                body = exc.read().decode("utf-8", errors="replace")[:300]
            except Exception:
                pass
            raise SyncError(f"GitHub API HTTP {exc.code} for {url}: {body}") from exc
        except urllib.error.URLError as exc:
            raise SyncError(f"Network error fetching {url}: {exc.reason}") from exc

    def download_bytes(self, url: str, max_bytes: int = 2 * 1024 * 1024) -> bytes:
        _validate_https_url(url)
        req = urllib.request.Request(
            url, headers={"User-Agent": "obuntu-upstream-sync/1.0"}
        )
        try:
            with urllib.request.urlopen(req, timeout=self.timeout) as resp:
                data = resp.read(max_bytes + 1)
                if len(data) > max_bytes:
                    raise SyncError(
                        f"Downloaded checksum file {url} exceeds {max_bytes} bytes limit"
                    )
                return data
        except urllib.error.HTTPError as exc:
            raise SyncError(f"HTTP {exc.code} downloading {url}") from exc
        except urllib.error.URLError as exc:
            raise SyncError(f"Network error downloading {url}: {exc.reason}") from exc

    def download_and_sha256(self, url: str, dest: Path) -> tuple[str, int]:
        """Stream a release asset to ``dest`` without executing it; return (sha256, size)."""
        _validate_https_url(url)
        req = urllib.request.Request(
            url, headers={"User-Agent": "obuntu-upstream-sync/1.0"}
        )
        hasher = hashlib.sha256()
        total = 0
        try:
            with urllib.request.urlopen(req, timeout=self.timeout) as resp:
                with dest.open("wb") as fh:
                    while True:
                        chunk = resp.read(65536)
                        if not chunk:
                            break
                        fh.write(chunk)
                        hasher.update(chunk)
                        total += len(chunk)
        except urllib.error.HTTPError as exc:
            raise SyncError(f"HTTP {exc.code} downloading asset {url}") from exc
        except urllib.error.URLError as exc:
            raise SyncError(f"Network error downloading asset {url}: {exc.reason}") from exc
        if total == 0:
            raise SyncError(f"Downloaded empty asset from {url}")
        return validate_sha256(hasher.hexdigest().lower()), total

    def list_releases(self, repo: str, per_page: int = 30) -> list[dict[str, Any]]:
        url = f"{GITHUB_API_BASE}/repos/{repo}/releases?per_page={per_page}"
        data = self.fetch_json(url)
        if not isinstance(data, list):
            raise SyncError(f"Unexpected releases payload for {repo}")
        return data

    def get_release_by_tag(self, repo: str, tag: str) -> dict[str, Any]:
        quoted = urllib.parse.quote(tag, safe="")
        url = f"{GITHUB_API_BASE}/repos/{repo}/releases/tags/{quoted}"
        data = self.fetch_json(url)
        if not isinstance(data, dict):
            raise SyncError(f"Unexpected release payload for {repo}@{tag}")
        return data

    def resolve_tag_commit(self, repo: str, tag: str) -> str:
        """Resolve a lightweight or annotated GitHub tag to its underlying commit SHA."""
        quoted = urllib.parse.quote(tag, safe="")
        ref = self.fetch_json(f"{GITHUB_API_BASE}/repos/{repo}/git/ref/tags/{quoted}")
        obj = ref.get("object") if isinstance(ref, dict) else None
        depth = 0
        while isinstance(obj, dict) and obj.get("type") == "tag":
            depth += 1
            if depth > 5:
                raise SyncError(f"Tag dereference loop for {repo}@{tag}")
            tag_url = str(obj.get("url") or "")
            if not tag_url:
                tag_sha = str(obj.get("sha") or "")
                tag_url = f"{GITHUB_API_BASE}/repos/{repo}/git/tags/{tag_sha}"
            tag_obj = self.fetch_json(tag_url)
            obj = tag_obj.get("object") if isinstance(tag_obj, dict) else None
        if not isinstance(obj, dict) or obj.get("type") != "commit":
            raise SyncError(f"Tag {repo}@{tag} did not resolve to a git commit")
        return validate_git_commit(str(obj.get("sha") or "").lower())


def check_package(
    spec: PackageSpec,
    repo_root: Path = DEFAULT_REPO_ROOT,
    client: GitHubClient | None = None,
) -> dict[str, Any]:
    """Compare a single package's pinned version against upstream GitHub Releases."""
    gh = client or GitHubClient()
    current = read_current_pin(spec, repo_root)
    releases = gh.list_releases(spec.repo)
    latest = select_latest_release(releases)
    if latest is None:
        raise SyncError(f"No stable semver releases found for {spec.repo}")

    current_tag = current["tag"]
    latest_tag = str(latest["tag_name"]).strip()
    cmp = compare_semver(current_tag, latest_tag)
    if cmp < 0:
        status = "outdated"
    elif cmp == 0:
        status = "up-to-date"
    else:
        status = "ahead"

    entry: dict[str, Any] = {
        "package": spec.name,
        "repo": spec.repo,
        "kind": spec.kind,
        "script": spec.script,
        "arches": list(spec.arches),
        "current_tag": current_tag,
        "latest_tag": latest_tag,
        "outdated": cmp < 0,
        "status": status,
        "release_url": str(
            latest.get("html_url") or f"https://github.com/{spec.repo}/releases/tag/{latest_tag}"
        ),
        "published_at": latest.get("published_at"),
    }
    if "digests" in current:
        entry["current_digests"] = current["digests"]
    if "sha256" in current:
        entry["current_sha256"] = current["sha256"]
    if "commit" in current:
        entry["current_commit"] = current["commit"]
    return entry


def update_package(
    spec: PackageSpec,
    *,
    version: str | None = None,
    dry_run: bool = False,
    force: bool = False,
    repo_root: Path = DEFAULT_REPO_ROOT,
    client: GitHubClient | None = None,
) -> dict[str, Any]:
    """Update a pinned upstream package to the target (or latest) upstream release."""
    gh = client or GitHubClient()
    current = read_current_pin(spec, repo_root)
    current_tag = current["tag"]

    if version:
        target_tag = version.strip()
        if parse_stable_semver(target_tag) is None:
            raise SyncError(f"Requested version {target_tag!r} is not valid stable semver")
        release = gh.get_release_by_tag(spec.repo, target_tag)
        if not force and (release.get("draft") or release.get("prerelease")):
            raise SyncError(
                f"Refusing draft/prerelease {spec.repo}@{target_tag} (pass --force to override)"
            )
    else:
        releases = gh.list_releases(spec.repo)
        release = select_latest_release(releases)
        if release is None:
            raise SyncError(f"No stable semver releases found for {spec.repo}")
        target_tag = str(release["tag_name"]).strip()

    cmp = compare_semver(target_tag, current_tag)
    release_url = str(
        release.get("html_url") or f"https://github.com/{spec.repo}/releases/tag/{target_tag}"
    )

    if cmp < 0 and not force:
        raise SyncError(
            f"Refusing to downgrade {spec.name} from {current_tag} to {target_tag} "
            "(pass --force to override)"
        )

    if cmp == 0 and not force:
        return {
            "package": spec.name,
            "repo": spec.repo,
            "kind": spec.kind,
            "previous_tag": current_tag,
            "new_tag": target_tag,
            "updated": False,
            "reason": "already-up-to-date",
            "dry_run": dry_run,
            "release_url": release_url,
            "files_changed": [],
        }

    if spec.kind == "release-assets":
        return _update_release_assets_package(
            spec=spec,
            release=release,
            current_tag=current_tag,
            target_tag=target_tag,
            release_url=release_url,
            dry_run=dry_run,
            repo_root=repo_root,
            gh=gh,
        )

    if spec.kind == "git-tag-commit":
        return _update_git_tag_commit_package(
            spec=spec,
            current_tag=current_tag,
            target_tag=target_tag,
            release_url=release_url,
            dry_run=dry_run,
            repo_root=repo_root,
            gh=gh,
        )

    if spec.kind == "python-tarball-pin":
        return _update_python_tarball_pin_package(
            spec=spec,
            current_tag=current_tag,
            target_tag=target_tag,
            release_url=release_url,
            dry_run=dry_run,
            repo_root=repo_root,
            gh=gh,
        )

    raise SyncError(f"Unsupported package kind: {spec.kind!r}")


def _update_release_assets_package(
    *,
    spec: PackageSpec,
    release: dict[str, Any],
    current_tag: str,
    target_tag: str,
    release_url: str,
    dry_run: bool,
    repo_root: Path,
    gh: GitHubClient,
) -> dict[str, Any]:
    assets_list = release.get("assets") or []
    if not isinstance(assets_list, list):
        raise SyncError(f"Malformed assets list on release {spec.repo}@{target_tag}")
    assets_by_name: dict[str, dict[str, Any]] = {
        str(a.get("name")): a
        for a in assets_list
        if isinstance(a, dict) and a.get("name")
    }

    target_ver = target_tag.lstrip("v")
    expected_assets: dict[str, tuple[ArchAssetSpec, str, str]] = {}
    missing: list[str] = []
    for arch_spec in spec.arch_assets:
        asset_name = arch_spec.asset_template.format(tag=target_tag, version=target_ver)
        asset_obj = assets_by_name.get(asset_name)
        dl_url = str(asset_obj.get("browser_download_url") or "") if asset_obj else ""
        if not asset_obj or not dl_url:
            missing.append(f"{arch_spec.deb_arch} ({asset_name})")
        else:
            expected_assets[arch_spec.deb_arch] = (arch_spec, asset_name, dl_url)

    if missing:
        raise SyncError(
            f"Release {spec.repo}@{target_tag} is missing required architecture asset(s): "
            + ", ".join(missing)
        )

    # Fetch upstream checksum manifest(s) if present for cross-verification.
    upstream_checksums: dict[str, str] = {}
    checksum_sources: list[str] = []
    for cs_name in spec.checksum_assets:
        cs_asset = assets_by_name.get(cs_name)
        if cs_asset and cs_asset.get("browser_download_url"):
            raw = gh.download_bytes(str(cs_asset["browser_download_url"]))
            parsed = parse_checksum_file(raw.decode("utf-8", errors="replace"))
            upstream_checksums.update(parsed)
            checksum_sources.append(cs_name)

    # Also check per-asset "<asset>.sha256" sidecar files if present.
    for _, asset_name, _ in expected_assets.values():
        sidecar_name = f"{asset_name}.sha256"
        sidecar_asset = assets_by_name.get(sidecar_name)
        if sidecar_asset and sidecar_asset.get("browser_download_url"):
            raw = gh.download_bytes(str(sidecar_asset["browser_download_url"]))
            parsed = parse_checksum_file(
                raw.decode("utf-8", errors="replace"), default_filename=asset_name
            )
            if asset_name in parsed:
                if (
                    asset_name in upstream_checksums
                    and upstream_checksums[asset_name] != parsed[asset_name]
                ):
                    raise SyncError(
                        f"Conflicting upstream checksums for {asset_name} between "
                        f"manifest and {sidecar_name}"
                    )
                upstream_checksums[asset_name] = parsed[asset_name]
                checksum_sources.append(sidecar_name)

    computed_digests: dict[str, str] = {}
    asset_details: dict[str, dict[str, Any]] = {}
    with tempfile.TemporaryDirectory(prefix="obuntu-upstream-sync-") as tmp_dir:
        tmp_root = Path(tmp_dir)
        for deb_arch, (_, asset_name, dl_url) in expected_assets.items():
            dest = tmp_root / asset_name
            digest, size_bytes = gh.download_and_sha256(dl_url, dest)
            verified_against_upstream = False
            if asset_name in upstream_checksums:
                expected_sha = validate_sha256(upstream_checksums[asset_name])
                if digest != expected_sha:
                    raise SyncError(
                        f"SHA-256 mismatch for {asset_name}: computed {digest}, "
                        f"upstream checksum file says {expected_sha}"
                    )
                verified_against_upstream = True
            computed_digests[deb_arch] = digest
            asset_details[deb_arch] = {
                "asset": asset_name,
                "url": dl_url,
                "sha256": digest,
                "size_bytes": size_bytes,
                "upstream_checksum_verified": verified_against_upstream,
            }

    script_path = repo_root / spec.script
    original = script_path.read_text(encoding="utf-8")
    updated = rewrite_release_assets_script(
        original,
        spec=spec,
        new_tag=target_tag,
        new_digests=computed_digests,
        script_path=script_path,
        reset_pkg_rev=(target_tag != current_tag),
    )

    _atomic_write_script(script_path, updated, dry_run=dry_run)

    return {
        "package": spec.name,
        "repo": spec.repo,
        "kind": spec.kind,
        "previous_tag": current_tag,
        "new_tag": target_tag,
        "updated": (updated != original),
        "dry_run": dry_run,
        "release_url": release_url,
        "checksum_sources": checksum_sources,
        "digests": computed_digests,
        "assets": asset_details,
        "files_changed": [spec.script] if updated != original else [],
    }


def _update_git_tag_commit_package(
    *,
    spec: PackageSpec,
    current_tag: str,
    target_tag: str,
    release_url: str,
    dry_run: bool,
    repo_root: Path,
    gh: GitHubClient,
) -> dict[str, Any]:
    commit_sha = gh.resolve_tag_commit(spec.repo, target_tag)

    script_path = repo_root / spec.script
    orig_script = script_path.read_text(encoding="utf-8")
    new_script = rewrite_git_tag_commit_script(
        orig_script,
        spec=spec,
        new_tag=target_tag,
        new_commit=commit_sha,
        script_path=script_path,
    )
    _atomic_write_script(script_path, new_script, dry_run=dry_run)

    files_changed: list[str] = []
    if new_script != orig_script:
        files_changed.append(spec.script)

    if spec.dockerfile:
        df_path = repo_root / spec.dockerfile
        if df_path.is_file():
            orig_df = df_path.read_text(encoding="utf-8")
            new_df = rewrite_dockerfile_pins(
                orig_df,
                spec=spec,
                new_tag=target_tag,
                new_commit=commit_sha,
                dockerfile_path=df_path,
            )
            _atomic_write_text(df_path, new_df, dry_run=dry_run)
            if new_df != orig_df:
                files_changed.append(spec.dockerfile)

    return {
        "package": spec.name,
        "repo": spec.repo,
        "kind": spec.kind,
        "previous_tag": current_tag,
        "new_tag": target_tag,
        "commit": commit_sha,
        "updated": bool(files_changed),
        "dry_run": dry_run,
        "release_url": release_url,
        "files_changed": files_changed,
    }


def _update_python_tarball_pin_package(
    *,
    spec: PackageSpec,
    current_tag: str,
    target_tag: str,
    release_url: str,
    dry_run: bool,
    repo_root: Path,
    gh: GitHubClient,
) -> dict[str, Any]:
    tarball_url = (
        spec.tarball_url_template or "https://github.com/{repo}/archive/refs/tags/{tag}.tar.gz"
    ).format(repo=spec.repo, tag=target_tag, version=target_tag.lstrip("v"))

    with tempfile.TemporaryDirectory(prefix="obuntu-upstream-sync-") as tmp_dir:
        dest = Path(tmp_dir) / f"{spec.name}-{target_tag}.tar.gz"
        digest, size_bytes = gh.download_and_sha256(tarball_url, dest)

    script_path = repo_root / spec.script
    original = script_path.read_text(encoding="utf-8")
    updated = rewrite_python_tarball_pin(
        original,
        spec=spec,
        new_tag=target_tag,
        new_sha256=digest,
        script_path=script_path,
    )

    _atomic_write_python(script_path, updated, dry_run=dry_run)

    if (
        not dry_run
        and updated != original
        and spec.unittest_cwd
        and spec.unittest_module
    ):
        try:
            validate_python_unittests(repo_root, spec.unittest_cwd, spec.unittest_module)
        except Exception:
            _atomic_write_python(script_path, original, dry_run=False)
            raise

    return {
        "package": spec.name,
        "repo": spec.repo,
        "kind": spec.kind,
        "previous_tag": current_tag,
        "new_tag": target_tag,
        "sha256": digest,
        "tarball_url": tarball_url,
        "size_bytes": size_bytes,
        "updated": (updated != original),
        "dry_run": dry_run,
        "release_url": release_url,
        "files_changed": [spec.script] if updated != original else [],
    }


def cmd_check(args: argparse.Namespace) -> int:
    repo_root = Path(args.repo_root).resolve()
    specs = (
        [resolve_package(args.package)]
        if args.package
        else [REGISTRY[k] for k in sorted(REGISTRY)]
    )
    client = GitHubClient()
    results = [check_package(spec, repo_root=repo_root, client=client) for spec in specs]
    payload = {
        "checked_at": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "outdated_count": sum(1 for r in results if r["outdated"]),
        "packages": results,
    }
    if args.json:
        print(json.dumps(payload, indent=2))
    else:
        for r in results:
            flag = "OUTDATED" if r["outdated"] else r["status"].upper()
            print(
                f"{r['package']:16s} {r['current_tag']:10s} -> {r['latest_tag']:10s} "
                f"[{flag}] ({r['repo']})"
            )
    return 0


def cmd_update(args: argparse.Namespace) -> int:
    repo_root = Path(args.repo_root).resolve()
    spec = resolve_package(args.package)
    client = GitHubClient()
    result = update_package(
        spec,
        version=args.version,
        dry_run=args.dry_run,
        force=args.force,
        repo_root=repo_root,
        client=client,
    )
    if args.json:
        print(json.dumps(result, indent=2))
    else:
        if not result["updated"]:
            print(
                f"{result['package']} is already at {result['new_tag']} "
                f"({result.get('reason', 'no changes')})"
            )
        else:
            mode = " [dry-run]" if result["dry_run"] else ""
            print(
                f"Updated {result['package']} {result['previous_tag']} -> "
                f"{result['new_tag']}{mode}"
            )
            if "digests" in result:
                for arch, sha in result["digests"].items():
                    print(f"  {arch}: {sha}")
            if "sha256" in result:
                print(f"  sha256: {result['sha256']}")
            if "commit" in result:
                print(f"  commit: {result['commit']}")
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="upstream-sync.py",
        description="Check and sync pinned upstream GitHub-release .deb builders.",
    )
    sub = parser.add_subparsers(dest="command", required=True)

    p_check = sub.add_parser("check", help="Check pinned versions against upstream GitHub releases.")
    p_check.add_argument(
        "--package",
        default=None,
        help="Check a single registered package (default: all registered packages).",
    )
    p_check.add_argument(
        "--json",
        action="store_true",
        help="Emit machine-readable JSON.",
    )
    p_check.add_argument(
        "--repo-root",
        default=str(DEFAULT_REPO_ROOT),
        help="Repository root directory.",
    )
    p_check.set_defaults(func=cmd_check)

    p_update = sub.add_parser(
        "update",
        help="Download upstream release assets, verify SHA-256 digests, and update build script pins.",
    )
    p_update.add_argument(
        "--package",
        required=True,
        help="Registered package name to update (e.g. obuntu-flea).",
    )
    p_update.add_argument(
        "--version",
        default=None,
        help="Specific upstream release tag (default: latest stable semver release).",
    )
    p_update.add_argument(
        "--dry-run",
        action="store_true",
        help="Compute digests and validate syntax without modifying repository files.",
    )
    p_update.add_argument(
        "--force",
        action="store_true",
        help="Allow re-applying the same version or downgrading.",
    )
    p_update.add_argument(
        "--json",
        action="store_true",
        help="Emit machine-readable JSON.",
    )
    p_update.add_argument(
        "--repo-root",
        default=str(DEFAULT_REPO_ROOT),
        help="Repository root directory.",
    )
    p_update.set_defaults(func=cmd_update)

    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    try:
        return int(args.func(args))
    except SyncError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
