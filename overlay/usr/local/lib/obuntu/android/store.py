"""Optional Android app store catalog and SHA-256-verified APK downloader for obuntu-android."""

from __future__ import annotations

import hashlib
import http.client
import os
import pathlib
import platform
import re
import tempfile
import urllib.error
import urllib.parse
import urllib.request

from . import core
from .core import AndroidError

ID_RE = re.compile(r"^[a-z0-9][a-z0-9-]{0,47}$")
SHA_RE = re.compile(r"^[0-9a-f]{64}$")
MAX_STORE_APK_BYTES = 250 * 1024 * 1024  # 250 MiB upper bound for store APKs


class StoreHashMismatch(AndroidError):
    """Downloaded store APK did not match its pinned SHA-256 hash."""


class _HttpsOnlyRedirectHandler(urllib.request.HTTPRedirectHandler):
    """Refuse HTTP redirects that downgrade an HTTPS store download to plaintext."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        resolved = urllib.parse.urljoin(req.full_url, newurl)
        parsed = urllib.parse.urlparse(resolved)
        if parsed.scheme != "https" or not parsed.netloc:
            raise AndroidError(f"Refused non-HTTPS redirect target: {resolved}")
        return super().redirect_request(req, fp, code, msg, headers, resolved)


def _default_https_opener(req, timeout: int = 60):
    return urllib.request.build_opener(_HttpsOnlyRedirectHandler).open(req, timeout=timeout)


def _store_catalog_files() -> list[pathlib.Path]:
    files = [core.sysp("/usr/share/obuntu/android/stores.json")]
    repo_fallback = pathlib.Path(__file__).resolve().parents[4] / "share" / "obuntu" / "android" / "stores.json"
    if not files[0].exists() and repo_fallback.exists():
        files = [repo_fallback]
    extra_dir = core.sysp("/etc/obuntu/android/stores.d")
    if extra_dir.is_dir():
        files += sorted(extra_dir.glob("*.json"))
    return files


def _validate_download_spec(spec: dict, label: str = "") -> list[str]:
    errs: list[str] = []
    prefix = f"{label}: " if label else ""
    url = spec.get("url")
    parsed = urllib.parse.urlparse(url) if isinstance(url, str) else None
    if not (parsed and parsed.scheme == "https" and parsed.netloc):
        errs.append(f"{prefix}url must be an https:// address")
    sha = spec.get("sha256")
    if not (isinstance(sha, str) and SHA_RE.match(sha)):
        errs.append(f"{prefix}sha256 must be 64 lower-case hex digits")
    size = spec.get("size")
    if size is not None and (not isinstance(size, int) or size <= 0 or size > MAX_STORE_APK_BYTES):
        errs.append(f"{prefix}size must be a positive byte count within limits")
    return errs


def validate_store_entry(entry: object) -> list[str]:
    errs: list[str] = []
    if not isinstance(entry, dict):
        return ["store entry is not an object"]
    if not (isinstance(entry.get("id"), str) and ID_RE.match(entry["id"])):
        errs.append("id must be lower-case letters, digits, and dashes")
    if not (isinstance(entry.get("name"), str) and entry["name"].strip()):
        errs.append("name is missing")
    pkg = entry.get("package")
    if not (isinstance(pkg, str) and core.validate_package_name(pkg)):
        errs.append("package must be a valid Android package name")
    errs.extend(_validate_download_spec(entry))
    arches = entry.get("arches")
    if arches is not None:
        if not isinstance(arches, dict):
            errs.append("arches must be an object mapping arch name to url/sha256")
        else:
            for arch, spec in arches.items():
                if not isinstance(spec, dict):
                    errs.append(f"arches.{arch} must be an object")
                else:
                    errs.extend(_validate_download_spec(spec, label=f"arches.{arch}"))
    return errs


def load_stores() -> dict[str, dict]:
    """Load validated optional Android store definitions (org overrides win)."""
    stores: dict[str, dict] = {}
    for path in _store_catalog_files():
        doc = core.read_json(path, {})
        items = doc.get("stores", []) if isinstance(doc, dict) else []
        if not isinstance(items, list):
            continue
        for entry in items:
            if not validate_store_entry(entry):
                stores[entry["id"]] = entry
    return stores


def host_arch(machine: str | None = None) -> str:
    raw = (machine if machine is not None else platform.machine()).strip().lower()
    if raw in ("x86_64", "amd64"):
        return "x86_64"
    if raw in ("aarch64", "arm64"):
        return "aarch64"
    return raw


def select_download(entry: dict, machine: str | None = None) -> dict:
    """Return the best pinned {url, sha256, size, arch} for the host CPU architecture."""
    errs = validate_store_entry(entry)
    if errs:
        raise AndroidError("Android store catalog entry is not valid: " + "; ".join(errs))
    arch = host_arch(machine)
    arches = entry.get("arches") or {}
    if isinstance(arches, dict) and arch in arches:
        picked = arches[arch]
        return {
            "url": picked["url"],
            "sha256": picked["sha256"],
            "size": picked.get("size"),
            "arch": arch,
        }
    return {
        "url": entry["url"],
        "sha256": entry["sha256"],
        "size": entry.get("size"),
        "arch": "universal",
    }


def sha256_file(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def download_verified(
    entry: dict,
    machine: str | None = None,
    opener=_default_https_opener,
    max_bytes: int = MAX_STORE_APK_BYTES,
) -> pathlib.Path:
    """Download a pinned store APK into the user cache and verify its SHA-256 before returning."""
    dl = select_download(entry, machine=machine)
    expected = dl["sha256"]
    parsed = urllib.parse.urlparse(dl["url"])
    filename = pathlib.PurePosixPath(parsed.path).name or f"{entry['id']}.apk"
    if not filename.lower().endswith(".apk"):
        filename += ".apk"

    cache_subdir = core.cache_dir() / "stores" / expected[:16]
    cache_subdir.mkdir(parents=True, exist_ok=True)
    dest = cache_subdir / filename
    if dest.exists() and not dest.is_symlink() and sha256_file(dest) == expected:
        return dest

    req = urllib.request.Request(dl["url"], headers={"User-Agent": "obuntu-android/1.0"})
    fd, tmp_name = tempfile.mkstemp(prefix=".store-dl-", suffix=".apk", dir=str(cache_subdir))
    tmp_path = pathlib.Path(tmp_name)
    try:
        h = hashlib.sha256()
        total = 0
        with os.fdopen(fd, "wb") as out_f:
            try:
                resp = opener(req, timeout=60)
                with resp:
                    while True:
                        chunk = resp.read(256 * 1024)
                        if not chunk:
                            break
                        total += len(chunk)
                        if total > max_bytes:
                            raise AndroidError(
                                f"Download for {entry['name']} exceeded the {max_bytes // (1024 * 1024)} MiB safety limit."
                            )
                        h.update(chunk)
                        out_f.write(chunk)
            except (urllib.error.URLError, http.client.HTTPException, OSError, TimeoutError) as exc:
                raise AndroidError(f"Could not download {entry['name']} from {dl['url']}: {exc}") from exc
        got = h.hexdigest()
        if got != expected:
            raise StoreHashMismatch(
                f"{entry['name']} download failed SHA-256 verification "
                f"(expected {expected[:16]}..., got {got[:16]}...). Refused."
            )
        os.chmod(tmp_path, 0o644)
        os.replace(tmp_path, dest)
        return dest
    except BaseException:
        tmp_path.unlink(missing_ok=True)
        raise
