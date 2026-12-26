"""Optional Windows App Store backed by Microsoft's public winget-pkgs SHA-256 manifest catalog.

Trust boundary:
  - Search discovery may query the public featured list and api.winget.run for package IDs/descriptions.
  - Authoritative installer URLs and SHA-256 hashes are ALWAYS fetched directly from
    github.com/microsoft/winget-pkgs (manifests/...) and verified via core.fetch_verified().
  - Only HTTPS installer URLs with valid 64-hex SHA-256 digests are accepted.
  - MSIX / APPX / Microsoft Store packages are flagged clearly as Windows VM-only (never run in Wine).
"""

from __future__ import annotations

import json
import pathlib
import re
import shlex
import urllib.error
import urllib.parse
import urllib.request

from . import core
from .core import WinappError

WINGET_ID_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9_.+-]{0,127}$")
SHA_RE = re.compile(r"^[0-9a-f]{64}$")

GITHUB_CONTENTS_API = "https://api.github.com/repos/microsoft/winget-pkgs/contents"
GITHUB_RAW_BASE = "https://raw.githubusercontent.com/microsoft/winget-pkgs/master"
WINGET_SEARCH_API = "https://api.winget.run/v2/packages"

WINE_COMPATIBLE_TYPES = {"inno", "nullsoft", "exe", "msi", "wix", "burn", "portable"}
VM_ONLY_TYPES = {"msix", "appx", "msstore", "pwa"}
ARCH_RANK = {"x64": 0, "x86": 1, "neutral": 2}
TYPE_RANK = {"inno": 0, "nullsoft": 1, "msi": 2, "wix": 3, "burn": 4, "exe": 5, "portable": 6}


def validate_winget_id(pkg_id: str) -> bool:
    """Validate a winget PackageIdentifier (Publisher.Package, no path traversal)."""
    if not isinstance(pkg_id, str) or "." not in pkg_id or ".." in pkg_id:
        return False
    if not WINGET_ID_RE.match(pkg_id):
        return False
    parts = pkg_id.split(".")
    return len(parts) >= 2 and all(p and p not in (".", "..") for p in parts)


def slug_for_winget(pkg_id: str) -> str:
    """Derive a stable obuntu-winapp app ID slug within core.ID_RE's 40-char limit."""
    slug = re.sub(r"[^a-z0-9]+", "-", pkg_id.lower()).strip("-")
    slug = slug[:40].rstrip("-")
    return slug or "winapp"


def manifest_dir_path(pkg_id: str) -> str:
    """Return the relative path in microsoft/winget-pkgs for a PackageIdentifier."""
    if not validate_winget_id(pkg_id):
        raise WinappError(f"'{pkg_id}' is not a valid winget package ID (expected Publisher.Package).")
    parts = pkg_id.split(".")
    first = parts[0][0].lower()
    return "manifests/" + first + "/" + "/".join(parts)


def _parse_ver_tokens(part: str) -> tuple:
    tokens = []
    for tok in re.split(r"[._+]", part):
        if tok.isdigit():
            tokens.append((1, int(tok), ""))
        elif tok:
            tokens.append((0, 0, tok.lower()))
    return tuple(tokens)


def _version_sort_key(ver: str) -> tuple:
    """Sort semver/dotted versions so stable releases outrank prereleases of the same version (1.0.0 > 1.0.0-rc.1)."""
    if "-" in ver:
        base, pre = ver.split("-", 1)
        is_stable = 0
    elif re.search(r"(alpha|beta|rc|preview|pre|dev|nightly)", ver, re.I):
        m = re.match(r"^([0-9]+(?:\.[0-9]+)*)(.*)$", ver)
        base, pre = (m.group(1), m.group(2)) if m else (ver, "")
        is_stable = 0
    else:
        base, pre = ver, ""
        is_stable = 1
    return (_parse_ver_tokens(base), is_stable, _parse_ver_tokens(pre))


# --------------------------------------------------------------------------- featured catalog

def _featured_files() -> list[pathlib.Path]:
    files = [core.sysp("/usr/share/obuntu/winapp/store-featured.json")]
    repo_fallback = pathlib.Path(__file__).resolve().parents[4] / "share" / "obuntu" / "winapp" / "store-featured.json"
    if not files[0].exists() and repo_fallback.exists():
        files = [repo_fallback]
    extra_dir = core.sysp("/etc/obuntu/winapps/store.d")
    if extra_dir.is_dir():
        files += sorted(extra_dir.glob("*.json"))
    return files


def load_featured() -> list[dict]:
    """Load validated featured winget-backed Windows Store entries."""
    by_id: dict[str, dict] = {}
    for path in _featured_files():
        doc = core.read_json(path, {})
        items = doc.get("apps", []) if isinstance(doc, dict) else []
        if not isinstance(items, list):
            continue
        for item in items:
            if not isinstance(item, dict):
                continue
            pkg_id = item.get("id", "")
            name = item.get("name", "")
            if not (validate_winget_id(pkg_id) and isinstance(name, str) and name.strip()):
                continue
            by_id[pkg_id] = {
                "id": pkg_id,
                "name": name.strip(),
                "publisher": str(item.get("publisher", "")).strip(),
                "category": str(item.get("category", "Utility")).strip() or "Utility",
                "description": str(item.get("description", "")).strip(),
                "prefer": item.get("prefer", "wine") if item.get("prefer") in ("wine", "vm") else "wine",
                "featured": True,
            }
    return list(by_id.values())


# --------------------------------------------------------------------------- search (discovery only)

def _http_get_text(url: str, opener=urllib.request.urlopen, timeout: int = 20) -> str:
    req = urllib.request.Request(
        url,
        headers={
            "User-Agent": "obuntu-winapp/1.0",
            "Accept": "application/json, text/plain, */*",
        },
    )
    try:
        with opener(req, timeout=timeout) as resp:
            raw = resp.read(2 * 1024 * 1024)
            return raw.decode("utf-8", "replace")
    except (urllib.error.URLError, OSError, TimeoutError) as exc:
        raise WinappError(f"Network request failed for {url}: {exc}") from exc


def search_store(
    query: str,
    include_remote: bool = True,
    limit: int = 20,
    opener=urllib.request.urlopen,
) -> list[dict]:
    """Search featured store apps and (optionally) live winget-pkgs discovery index."""
    q = query.strip().lower()
    results: list[dict] = []
    seen: set[str] = set()

    for item in load_featured():
        hay = " ".join((item["id"], item["name"], item["publisher"], item["category"], item["description"])).lower()
        if not q or q in hay:
            results.append(dict(item))
            seen.add(item["id"].lower())

    if include_remote and q:
        url = f"{WINGET_SEARCH_API}?query={urllib.parse.quote(query.strip())}&take={max(1, min(limit, 30))}"
        try:
            doc = json.loads(_http_get_text(url, opener=opener, timeout=12))
            for pkg in doc.get("Packages", []) if isinstance(doc, dict) else []:
                if not isinstance(pkg, dict):
                    continue
                pkg_id = pkg.get("Id", "")
                if not validate_winget_id(pkg_id) or pkg_id.lower() in seen:
                    continue
                latest = pkg.get("Latest") if isinstance(pkg.get("Latest"), dict) else {}
                results.append(
                    {
                        "id": pkg_id,
                        "name": str(latest.get("Name") or pkg_id).strip(),
                        "publisher": str(latest.get("Publisher") or pkg_id.split(".")[0]).strip(),
                        "category": "Winget",
                        "description": " ".join(str(latest.get("Description") or "").split())[:160],
                        "prefer": "wine",
                        "featured": False,
                    }
                )
                seen.add(pkg_id.lower())
        except (WinappError, ValueError):
            # Keep featured matches even if live search is offline or rate-limited.
            pass

    return results[:limit]


# --------------------------------------------------------------------------- minimal YAML parser for winget manifests

def _unquote_yaml_scalar(val: str) -> str:
    s = val.strip()
    if len(s) >= 2 and ((s[0] == '"' and s[-1] == '"') or (s[0] == "'" and s[-1] == "'")):
        inner = s[1:-1]
        if s[0] == '"':
            inner = inner.replace('\\"', '"').replace("\\\\", "\\")
        return inner
    return s


def parse_winget_installer_yaml(text: str) -> dict:
    """Parse the subset of winget installer YAML needed for URL, SHA-256, arch, type, and silent switches."""
    top: dict = {"Installers": [], "InstallerSwitches": {}}
    in_installers = False
    in_top_switches = False
    in_item_switches = False
    current: dict | None = None
    list_indent: int | None = None
    item_prop_indent: int | None = None
    switch_indent = -1

    for raw_line in text.splitlines():
        stripped = raw_line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        indent = len(raw_line) - len(raw_line.lstrip(" "))

        is_top_list_item = (
            in_installers
            and (stripped.startswith("- ") or stripped == "-")
            and (list_indent is None or indent == list_indent)
        )
        if indent == 0 and not is_top_list_item:
            in_installers = False
            in_top_switches = False
            in_item_switches = False
            list_indent = None
            item_prop_indent = None
            if current is not None:
                top["Installers"].append(current)
                current = None
            if ":" not in stripped:
                continue
            key, val = stripped.split(":", 1)
            key = key.strip()
            val = val.strip()
            if key == "Installers":
                in_installers = True
            elif key == "InstallerSwitches" and not val:
                in_top_switches = True
            elif val:
                top[key] = _unquote_yaml_scalar(val)
            continue

        if in_top_switches and indent > 0:
            if ":" in stripped and not stripped.startswith("-"):
                sk, sv = stripped.split(":", 1)
                if sv.strip():
                    top["InstallerSwitches"][sk.strip()] = _unquote_yaml_scalar(sv)
            continue

        if in_installers:
            if is_top_list_item:
                in_item_switches = False
                if current is not None:
                    top["Installers"].append(current)
                current = {"InstallerSwitches": {}}
                list_indent = indent
                item_prop_indent = None
                rest = stripped[1:].strip()
                if rest and ":" in rest:
                    k, v = rest.split(":", 1)
                    if v.strip():
                        current[k.strip()] = _unquote_yaml_scalar(v)
                continue
            if current is None or list_indent is None:
                continue
            if in_item_switches and indent > switch_indent:
                if ":" in stripped and not stripped.startswith("-"):
                    sk, sv = stripped.split(":", 1)
                    if sv.strip():
                        current["InstallerSwitches"][sk.strip()] = _unquote_yaml_scalar(sv)
                continue
            in_item_switches = False
            # Only accept direct properties of the installer item; ignore nested lists like AppsAndFeaturesEntries.
            if stripped.startswith("-"):
                continue
            if indent > list_indent:
                if item_prop_indent is None:
                    item_prop_indent = indent
                if indent != item_prop_indent:
                    continue
                if ":" in stripped:
                    k, v = stripped.split(":", 1)
                    k = k.strip()
                    v = v.strip()
                    if k == "InstallerSwitches" and not v:
                        in_item_switches = True
                        switch_indent = indent
                    elif v:
                        current[k] = _unquote_yaml_scalar(v)

    if current is not None:
        top["Installers"].append(current)

    # Apply top-level defaults to each installer entry
    top_type = str(top.get("InstallerType", "")).lower()
    top_scope = str(top.get("Scope", "")).lower()
    top_switches = dict(top.get("InstallerSwitches", {}))
    normalized = []
    for inst in top["Installers"]:
        merged_switches = dict(top_switches)
        merged_switches.update(inst.get("InstallerSwitches") or {})
        normalized.append(
            {
                "Architecture": str(inst.get("Architecture", "neutral")).lower(),
                "InstallerType": str(inst.get("InstallerType") or top_type).lower(),
                "Scope": str(inst.get("Scope") or top_scope).lower(),
                "InstallerUrl": str(inst.get("InstallerUrl", "")).strip(),
                "InstallerSha256": str(inst.get("InstallerSha256", "")).strip().lower(),
                "InstallerSwitches": merged_switches,
            }
        )
    top["Installers"] = normalized
    return top


def parse_winget_locale_yaml(text: str) -> dict:
    """Extract basic human-readable metadata from a winget locale YAML manifest."""
    meta: dict[str, str] = {}
    for raw_line in text.splitlines():
        if not raw_line or raw_line[0] in (" ", "\t", "#") or ":" not in raw_line:
            continue
        k, v = raw_line.split(":", 1)
        k = k.strip()
        v = v.strip()
        if k in ("PackageName", "Publisher", "ShortDescription", "PackageUrl", "License") and v:
            meta[k] = _unquote_yaml_scalar(v)
    return meta


def _silent_args_for(inst: dict) -> list[str]:
    switches = inst.get("InstallerSwitches") or {}
    raw = switches.get("Silent") or switches.get("SilentWithProgress") or ""
    if raw:
        try:
            return shlex.split(raw, posix=False)
        except ValueError:
            return raw.split()
    itype = inst.get("InstallerType", "")
    if itype == "inno":
        return ["/VERYSILENT", "/NORESTART"]
    if itype == "nullsoft":
        return ["/S"]
    if itype == "burn":
        return ["/quiet", "/norestart"]
    return []


def select_installer(manifest: dict) -> dict:
    """Pick the best valid HTTPS + SHA-256 installer from a parsed winget manifest."""
    installers = manifest.get("Installers") or []
    wine_candidates = []
    vm_only_seen = False

    for inst in installers:
        arch = inst.get("Architecture", "")
        itype = inst.get("InstallerType", "")
        url = inst.get("InstallerUrl", "")
        sha = inst.get("InstallerSha256", "").lower()

        if itype in VM_ONLY_TYPES:
            vm_only_seen = True
            continue
        if arch not in ARCH_RANK or itype not in WINE_COMPATIBLE_TYPES:
            continue
        parsed = urllib.parse.urlparse(url)
        if not (parsed.scheme == "https" and parsed.netloc and SHA_RE.match(sha)):
            continue
        scope_rank = 0 if inst.get("Scope") in ("machine", "") else 1
        score = (ARCH_RANK[arch], TYPE_RANK.get(itype, 99), scope_rank)
        wine_candidates.append((score, inst))

    if wine_candidates:
        wine_candidates.sort(key=lambda pair: pair[0])
        best = wine_candidates[0][1]
        kind = "msi" if best["InstallerType"] in ("msi", "wix") else ("portable" if best["InstallerType"] == "portable" else "installer")
        return {
            "compatible": True,
            "requires_vm": False,
            "architecture": best["Architecture"],
            "installer_type": best["InstallerType"],
            "kind": kind,
            "url": best["InstallerUrl"],
            "sha256": best["InstallerSha256"],
            "silent": _silent_args_for(best),
        }

    if vm_only_seen:
        return {
            "compatible": False,
            "requires_vm": True,
            "reason": "This package only ships an MSIX/Microsoft Store installer, which requires the optional Windows VM.",
        }
    return {
        "compatible": False,
        "requires_vm": False,
        "reason": "No Wine-compatible x64/x86 HTTPS installer with a pinned SHA-256 hash was found in the winget manifest.",
    }


def resolve_winget_package(pkg_id: str, opener=urllib.request.urlopen) -> dict:
    """Fetch the latest authoritative manifest directly from github.com/microsoft/winget-pkgs."""
    rel_dir = manifest_dir_path(pkg_id)
    dir_url = f"{GITHUB_CONTENTS_API}/{rel_dir}"
    entries = json.loads(_http_get_text(dir_url, opener=opener))
    if not isinstance(entries, list):
        raise WinappError(f"Package '{pkg_id}' was not found in microsoft/winget-pkgs.")

    versions = [e["name"] for e in entries if isinstance(e, dict) and e.get("type") == "dir" and isinstance(e.get("name"), str)]
    if not versions:
        raise WinappError(f"No release versions found for '{pkg_id}' in microsoft/winget-pkgs.")
    latest = sorted(versions, key=_version_sort_key)[-1]

    ver_entries = json.loads(_http_get_text(f"{GITHUB_CONTENTS_API}/{rel_dir}/{urllib.parse.quote(latest)}", opener=opener))
    names = {e["name"] for e in ver_entries if isinstance(e, dict) and e.get("type") == "file" and isinstance(e.get("name"), str)}

    inst_file = f"{pkg_id}.installer.yaml" if f"{pkg_id}.installer.yaml" in names else f"{pkg_id}.yaml"
    if inst_file not in names:
        raise WinappError(f"Manifest for '{pkg_id}' {latest} is missing {inst_file}.")

    inst_url = f"{GITHUB_RAW_BASE}/{rel_dir}/{urllib.parse.quote(latest)}/{urllib.parse.quote(inst_file)}"
    manifest = parse_winget_installer_yaml(_http_get_text(inst_url, opener=opener))

    locale: dict[str, str] = {}
    locale_file = f"{pkg_id}.locale.en-US.yaml"
    if locale_file in names:
        loc_url = f"{GITHUB_RAW_BASE}/{rel_dir}/{urllib.parse.quote(latest)}/{urllib.parse.quote(locale_file)}"
        try:
            locale = parse_winget_locale_yaml(_http_get_text(loc_url, opener=opener))
        except WinappError:
            locale = {}

    featured_map = {f["id"].lower(): f for f in load_featured()}
    feat = featured_map.get(pkg_id.lower(), {})

    selected = select_installer(manifest)
    return {
        "winget_id": manifest.get("PackageIdentifier") or pkg_id,
        "id": slug_for_winget(pkg_id),
        "name": locale.get("PackageName") or feat.get("name") or pkg_id.split(".")[-1],
        "publisher": locale.get("Publisher") or feat.get("publisher") or pkg_id.split(".")[0],
        "version": str(manifest.get("PackageVersion") or latest),
        "description": locale.get("ShortDescription") or feat.get("description") or "",
        "homepage": locale.get("PackageUrl", ""),
        "license": locale.get("License", ""),
        "prefer": feat.get("prefer", "vm" if selected.get("requires_vm") else "wine"),
        "manifest_source": inst_url,
        "installer": selected,
    }


def to_catalog_entry(resolved: dict) -> dict:
    """Convert a resolved winget package into a SHA-256-pinned obuntu-winapp installer entry."""
    inst = resolved.get("installer") or {}
    if not inst.get("compatible"):
        raise WinappError(inst.get("reason") or f"{resolved.get('winget_id')} cannot be installed from winget.")
    filename = pathlib.PurePosixPath(urllib.parse.urlparse(inst["url"]).path).name or f"{resolved['id']}.exe"
    exe = f"C:\\Program Files\\{resolved['name']}\\{filename}" if inst["kind"] == "portable" else ""
    return {
        "id": resolved["id"],
        "winget_id": resolved["winget_id"],
        "name": resolved["name"],
        "description": resolved.get("description", ""),
        "version": resolved.get("version", ""),
        "url": inst["url"],
        "sha256": inst["sha256"],
        "kind": inst["kind"],
        "silent": inst.get("silent", []),
        "exe": exe,
        "prefer": resolved.get("prefer", "wine"),
        "categories": ["Utility"],
        "mime": [],
    }
