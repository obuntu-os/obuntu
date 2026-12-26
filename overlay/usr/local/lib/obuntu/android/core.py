"""obuntu-android core: native Android APK apps on Obuntu via Waydroid + Linux binderfs.

Waydroid runs Android directly on the host Ubuntu 26.04 LTS kernel (using the built-in
binder_linux / binderfs modules) and renders every Android app as its own native Wayland
window (persist.waydroid.multi_windows=true) with zero VM overhead. Everything is 100%
optional and installed on demand so Bare installs stay lean.

Pure functions (APK ZIP validation, setup plan generation, codename fallback, enterprise
policy evaluation, waydroid app list parsing, desktop entry rendering, diagnostics) take
their inputs cleanly so unit tests run without Waydroid, binderfs, root, or network access.
"""
from __future__ import annotations

import configparser
import fnmatch
import json
import os
import pathlib
import re
import shlex
import shutil
import stat
import subprocess
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import zipfile
import zlib

PACKAGE_RE = re.compile(r"^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z][A-Za-z0-9_]*)+$")
CODENAME_RE = re.compile(r"^[a-z][a-z0-9-]{1,31}$")

MAX_APK_SIZE = 4 * 1024 ** 3  # 4 GiB sanity cap
MAX_ICON_BYTES = 4 * 1024 * 1024  # 4 MiB icon extraction cap
PNG_MAGIC = b"\x89PNG\r\n\x1a\n"

WAYDROID_REPO_URL = "https://repo.waydro.id"
WAYDROID_KEY_URL = "https://repo.waydro.id/waydroid.gpg"
WAYDROID_GPG_FPR = "7CE0331F71E0A238BB1002D70E406D181DCEE19C"
VERIFY_GPG_SCRIPT = "/usr/local/lib/obuntu/sh/verify-gpg-key.sh"

APT_KEYRING_FILE = "/usr/share/keyrings/waydroid.gpg"
APT_SOURCES_FILE = "/etc/apt/sources.list.d/waydroid.sources"
MODULES_LOAD_CONF = "/etc/modules-load.d/obuntu-android.conf"
MODPROBE_CONF = "/etc/modprobe.d/obuntu-android.conf"
WAYDROID_VAR_DIR = "/var/lib/waydroid"
WAYDROID_SERVICE = "waydroid-container.service"

BINDER_DEVICES = "binder,hwbinder,vndbinder"
CODENAME_FALLBACKS = ("resolute", "questing", "noble")
KNOWN_UBUNTU_CODENAMES = ("resolute", "questing", "plucky", "oracular", "noble", "jammy", "focal")

POLICY_DEFAULT = {
    "enabled": True,
    "allow_android_apps": True,
    "allow_android_stores": True,
    "allow_gapps": True,
    "allowed_apps": [],
    "blocked_apps": [],
}


class AndroidError(Exception):
    """User-facing error with a clear message."""


# --------------------------------------------------------------------------- paths

def sysroot() -> str:
    return os.environ.get("OBUNTU_ANDROID_ROOT", "")


def sysp(path: str) -> pathlib.Path:
    return pathlib.Path(sysroot() + path)


def _xdg(var: str, default: str) -> pathlib.Path:
    v = os.environ.get(var)
    return pathlib.Path(v) if v else pathlib.Path(os.environ.get("HOME") or str(pathlib.Path.home())) / default


def data_dir() -> pathlib.Path:
    return _xdg("XDG_DATA_HOME", ".local/share") / "obuntu" / "android"


def config_dir() -> pathlib.Path:
    return _xdg("XDG_CONFIG_HOME", ".config") / "obuntu" / "android"


def cache_dir() -> pathlib.Path:
    return _xdg("XDG_CACHE_HOME", ".cache") / "obuntu" / "android"


def state_dir() -> pathlib.Path:
    return _xdg("XDG_STATE_HOME", ".local/state") / "obuntu" / "android"


def applications_dir() -> pathlib.Path:
    return _xdg("XDG_DATA_HOME", ".local/share") / "applications"


def icons_dir() -> pathlib.Path:
    return _xdg("XDG_DATA_HOME", ".local/share") / "icons" / "hicolor"


def waydroid_user_dir() -> pathlib.Path:
    return _xdg("XDG_DATA_HOME", ".local/share") / "waydroid"


def atomic_write(path: pathlib.Path, text: str, mode: int = 0o644) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=path.parent, prefix=".tmp-")
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            f.write(text)
        os.chmod(tmp, mode)
        os.replace(tmp, path)
    except BaseException:
        pathlib.Path(tmp).unlink(missing_ok=True)
        raise


def read_json(path: pathlib.Path, default):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return default


# --------------------------------------------------------------------------- tracked apps

def validate_package_name(pkg: str) -> bool:
    return isinstance(pkg, str) and len(pkg) <= 255 and bool(PACKAGE_RE.match(pkg))


def pkg_slug(pkg: str) -> str:
    s = re.sub(r"[^a-z0-9]+", "-", pkg.lower()).strip("-")[:64].strip("-")
    return s or "app"


def entry_name(pkg: str) -> str:
    return f"obuntu-android-{pkg_slug(pkg)}"


def load_apps() -> dict[str, dict]:
    raw = read_json(data_dir() / "apps.json", {})
    if not isinstance(raw, dict):
        return {}
    return {k: v for k, v in raw.items() if validate_package_name(k) and isinstance(v, dict)}


def save_apps(apps: dict[str, dict]) -> None:
    atomic_write(data_dir() / "apps.json", json.dumps(apps, indent=2, sort_keys=True) + "\n")


# --------------------------------------------------------------------------- enterprise policy gate

def _extract_policy_sections(doc: dict, rel: str) -> list[dict]:
    """Pull Android-app policy dicts out of managed JSON files."""
    sections: list[dict] = []
    if rel.endswith("/ai.json"):
        # /etc/obuntu/managed/ai.json may set top-level or nested allow_android_apps / android_apps
        if isinstance(doc.get("android_apps"), dict):
            sections.append(doc["android_apps"])
        if isinstance(doc.get("allow_android_apps"), bool):
            sections.append({"allow_android_apps": doc["allow_android_apps"]})
        for sub_key in ("settings", "keys"):
            sub = doc.get(sub_key)
            if isinstance(sub, dict):
                if isinstance(sub.get("android_apps"), dict):
                    sections.append(sub["android_apps"])
                if isinstance(sub.get("allow_android_apps"), bool):
                    sections.append({"allow_android_apps": sub["allow_android_apps"]})
    elif rel.endswith("/policy.json"):
        settings = doc.get("settings")
        if isinstance(settings, dict):
            if isinstance(settings.get("android_apps"), dict):
                sections.append(settings["android_apps"])
            if isinstance(settings.get("allow_android_apps"), bool):
                sections.append({"allow_android_apps": settings["allow_android_apps"]})
        if isinstance(doc.get("android_apps"), dict):
            sections.append(doc["android_apps"])
        if isinstance(doc.get("allow_android_apps"), bool):
            sections.append({"allow_android_apps": doc["allow_android_apps"]})
    else:
        # Dedicated /etc/obuntu/managed/android-apps.json
        sec = doc.get("android_apps") if isinstance(doc.get("android_apps"), dict) else doc
        if isinstance(sec, dict):
            sections.append(sec)
    return sections


def load_policy() -> dict:
    """Effective enterprise policy for Android apps from root-owned managed files:
      - /etc/obuntu/managed/policy.json         (settings.android_apps or settings.allow_android_apps)
      - /etc/obuntu/managed/ai.json             (allow_android_apps / keys.allow_android_apps / android_apps)
      - /etc/obuntu/managed/android-apps.json   (dedicated Android policy file)
    Fails closed: if any existing managed policy file is unreadable or malformed, Android apps are blocked.
    """
    pol = json.loads(json.dumps(POLICY_DEFAULT))
    pol.update(managed=False, org="", error="")

    sources = (
        "/etc/obuntu/managed/policy.json",
        "/etc/obuntu/managed/ai.json",
        "/etc/obuntu/managed/android-apps.json",
    )
    for rel in sources:
        p = sysp(rel)
        if not p.exists():
            continue
        try:
            doc = json.loads(p.read_text(encoding="utf-8"))
            if not isinstance(doc, dict):
                raise ValueError("policy root must be a JSON object")
        except (OSError, ValueError):
            pol.update(
                enabled=False,
                allow_android_apps=False,
                managed=True,
                error="Obuntu could not read your organisation's Android apps policy.",
            )
            return pol
        org = doc.get("org", "") if isinstance(doc.get("org"), str) else ""
        sections = _extract_policy_sections(doc, rel)
        if not sections:
            continue
        pol["managed"] = True
        if org and not pol["org"]:
            pol["org"] = org
        for sec in sections:
            if isinstance(sec.get("enabled"), bool):
                pol["enabled"] = pol["enabled"] and sec["enabled"]
            if isinstance(sec.get("allow_android_apps"), bool):
                pol["allow_android_apps"] = pol["allow_android_apps"] and sec["allow_android_apps"]
                if not sec["allow_android_apps"]:
                    pol["enabled"] = False
            if isinstance(sec.get("allow_android_stores"), bool):
                pol["allow_android_stores"] = pol["allow_android_stores"] and sec["allow_android_stores"]
            if isinstance(sec.get("allow_gapps"), bool):
                pol["allow_gapps"] = pol["allow_gapps"] and sec["allow_gapps"]
            for key in ("allowed_apps", "blocked_apps"):
                val = sec.get(key)
                if isinstance(val, list) and all(isinstance(x, str) for x in val):
                    pol[key] = list(val)
    if not pol["enabled"]:
        pol["allow_android_apps"] = False
    return pol


def _match_patterns(pkg: str, patterns: list[str]) -> bool:
    return any(fnmatch.fnmatchcase(pkg, pat) for pat in patterns)


def check_policy(
    policy: dict,
    action: str = "install",
    package: str = "",
    gapps: bool = False,
    store: bool = False,
) -> tuple[bool, str]:
    """Return (allowed, human_reason). Refuses cleanly when managed policy disallows Android apps."""
    org = f" by {policy['org']}" if policy.get("org") else " by your organisation"
    if not policy.get("enabled", True) or not policy.get("allow_android_apps", True):
        return False, policy.get("error") or f"Android apps are disabled{org}."
    if store and not policy.get("allow_android_stores", True):
        return False, f"Optional Android app stores are disabled{org}."
    if gapps and not policy.get("allow_gapps", True):
        return False, f"Google Apps (GAPPS) images are disabled{org}. Use the default privacy-focused Vanilla image instead."
    if package:
        if _match_patterns(package, policy.get("blocked_apps", [])):
            return False, f"Android app '{package}' is blocked{org}."
        allowed = policy.get("allowed_apps", [])
        if allowed and not _match_patterns(package, allowed):
            return False, f"Android app '{package}' is not on the approved list{org}."
    return True, ""


# --------------------------------------------------------------------------- APK validation

def unquote_file_uri(raw: str) -> str:
    if raw.startswith("file://"):
        parsed = urllib.parse.urlparse(raw)
        return urllib.parse.unquote(parsed.path)
    return raw


def _is_safe_zip_member(name: str) -> bool:
    """Reject Zip Slip / path traversal or absolute paths in APK member names."""
    if not name or "\x00" in name:
        return False
    if name.startswith(("/", "\\")):
        return False
    if re.match(r"^[A-Za-z]:", name):
        return False
    parts = name.replace("\\", "/").split("/")
    return all(part != ".." for part in parts)


def _pick_apk_icon_member(names: list[str]) -> str:
    """Choose the highest-resolution launcher PNG icon inside an APK, if present."""
    priority = (
        "xxxhdpi",
        "xxhdpi",
        "xhdpi",
        "hdpi",
        "mdpi",
    )
    candidates: list[tuple[int, int, str]] = []
    for n in names:
        low = n.lower()
        if not low.endswith(".png"):
            continue
        if not (low.startswith("res/mipmap") or low.startswith("res/drawable")):
            continue
        base = low.rsplit("/", 1)[-1]
        is_launcher = "ic_launcher" in base and "round" not in base and "foreground" not in base and "background" not in base
        is_any_launcher = "ic_launcher" in base or "app_icon" in base
        if not is_any_launcher:
            continue
        dpi_rank = len(priority)
        for idx, tag in enumerate(priority):
            if tag in low:
                dpi_rank = idx
                break
        candidates.append((0 if is_launcher else 1, dpi_rank, n))
    if not candidates:
        return ""
    candidates.sort()
    return candidates[0][2]


def validate_apk(path: str | pathlib.Path) -> dict:
    """Safely validate an .apk file before handing it to Waydroid.

    Checks:
      - path is clean (no NUL bytes, resolves to a regular existing file)
      - .apk extension (case-insensitive)
      - non-empty and within MAX_APK_SIZE
      - valid ZIP archive with intact AndroidManifest.xml at root
      - zero path traversal / absolute path entries in the ZIP central directory
    """
    raw = str(path)
    if not raw or "\x00" in raw:
        raise AndroidError("Invalid APK path.")
    cleaned = unquote_file_uri(raw)
    p = pathlib.Path(cleaned).expanduser()
    try:
        resolved = p.resolve(strict=True)
    except OSError as exc:
        raise AndroidError(f"APK file not found: {cleaned}") from exc
    st = resolved.stat()
    if not stat.S_ISREG(st.st_mode):
        raise AndroidError(f"Not a regular file: {resolved.name}")
    if resolved.suffix.lower() != ".apk":
        raise AndroidError(f"'{resolved.name}' does not have a .apk extension.")
    if st.st_size == 0:
        raise AndroidError(f"'{resolved.name}' is empty.")
    if st.st_size > MAX_APK_SIZE:
        raise AndroidError(f"'{resolved.name}' exceeds the maximum supported APK size.")

    try:
        with zipfile.ZipFile(resolved, "r") as zf:
            infos = zf.infolist()
            if not infos:
                raise AndroidError(f"'{resolved.name}' is an empty archive.")
            names: list[str] = []
            manifest_info: zipfile.ZipInfo | None = None
            for info in infos:
                if not _is_safe_zip_member(info.filename):
                    raise AndroidError(
                        f"Refused '{resolved.name}': unsafe archive entry path ({info.filename!r})."
                    )
                names.append(info.filename)
                if info.filename == "AndroidManifest.xml":
                    manifest_info = info
            if manifest_info is None or manifest_info.file_size <= 0:
                raise AndroidError(f"'{resolved.name}' is missing AndroidManifest.xml.")
            # Read AndroidManifest.xml to verify CRC integrity
            manifest_bytes = zf.read(manifest_info)
            if not manifest_bytes:
                raise AndroidError(f"'{resolved.name}' has an unreadable AndroidManifest.xml.")
    except AndroidError:
        raise
    except (zipfile.BadZipFile, zipfile.LargeZipFile, zlib.error, OSError, RuntimeError) as exc:
        raise AndroidError(f"'{resolved.name}' is not a valid Android APK (corrupt ZIP archive).") from exc

    suggested = re.sub(r"[_-]+", " ", resolved.stem).strip() or resolved.stem
    return {
        "path": str(resolved),
        "filename": resolved.name,
        "size": st.st_size,
        "entries": len(names),
        "has_manifest": True,
        "has_dex": any(n == "classes.dex" or (n.startswith("classes") and n.endswith(".dex")) for n in names),
        "icon_member": _pick_apk_icon_member(names),
        "suggested_name": suggested,
    }


def extract_apk_icon(apk_path: pathlib.Path, icon_member: str, pkg: str) -> str:
    """Extract a validated PNG icon from an APK into the user's hicolor icon theme."""
    if not icon_member or not _is_safe_zip_member(icon_member):
        return ""
    try:
        with zipfile.ZipFile(apk_path, "r") as zf:
            info = zf.getinfo(icon_member)
            if info.file_size <= 0 or info.file_size > MAX_ICON_BYTES:
                return ""
            raw = zf.read(info)
    except (OSError, KeyError, zipfile.BadZipFile, zlib.error):
        return ""
    if not raw.startswith(PNG_MAGIC):
        return ""
    icon_id = entry_name(pkg)
    dest = icons_dir() / "256x256" / "apps" / f"{icon_id}.png"
    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.write_bytes(raw)
    return icon_id


def find_waydroid_icon(pkg: str) -> str:
    """Return path to Waydroid's own extracted PNG icon if present."""
    candidate = waydroid_user_dir() / "data" / "icons" / f"{pkg}.png"
    if candidate.is_file():
        return str(candidate)
    return ""


# --------------------------------------------------------------------------- Waydroid repo & setup plan

def detect_ubuntu_codename(os_release_path: pathlib.Path | None = None) -> str:
    path = os_release_path or sysp("/etc/os-release")
    vals: dict[str, str] = {}
    try:
        for line in path.read_text(encoding="utf-8").splitlines():
            line = line.strip()
            if not line or line.startswith("#") or "=" not in line:
                continue
            k, v = line.split("=", 1)
            vals[k.strip()] = v.strip().strip('"').strip("'")
    except OSError:
        return "resolute"
    for key in ("UBUNTU_CODENAME", "VERSION_CODENAME"):
        cand = vals.get(key, "").lower()
        if CODENAME_RE.match(cand):
            return cand
    return "resolute"


def probe_http_exists(url: str, timeout: float = 5.0) -> bool:
    req = urllib.request.Request(url, method="HEAD", headers={"User-Agent": "obuntu-android"})
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return 200 <= getattr(resp, "status", 200) < 400
    except (urllib.error.URLError, OSError, ValueError):
        return False


def resolve_waydroid_codename(detected: str, probe=None) -> tuple[str, bool]:
    """Select the best published Waydroid APT suite for this Ubuntu release.

    Tries the detected codename first (e.g. 'resolute'), falling back to 'questing' and
    'noble' if the detected suite is not yet published upstream.
    Returns (chosen_codename, used_fallback).
    """
    candidates: list[str] = []
    for c in (detected, *CODENAME_FALLBACKS):
        if CODENAME_RE.match(c) and c not in candidates:
            candidates.append(c)

    if probe is not None:
        for cand in candidates:
            url = f"{WAYDROID_REPO_URL}/dists/{cand}/Release"
            if probe(url):
                return cand, cand != detected
        # Probe failed for every candidate (e.g. offline): keep detected if known, else noble
        fallback = detected if detected in KNOWN_UBUNTU_CODENAMES else "noble"
        return fallback, fallback != detected

    fallback = detected if detected in KNOWN_UBUNTU_CODENAMES else "noble"
    return fallback, fallback != detected


def waydroid_sources_text(codename: str) -> str:
    if not CODENAME_RE.match(codename):
        raise AndroidError(f"Invalid Ubuntu codename: {codename!r}")
    return (
        "Types: deb\n"
        f"URIs: {WAYDROID_REPO_URL}/\n"
        f"Suites: {codename}\n"
        "Components: main\n"
        f"Signed-By: {APT_KEYRING_FILE}\n"
    )


def build_setup_plan(
    gapps: bool = False,
    codename: str = "resolute",
    used_fallback: bool = False,
    force_init: bool = False,
) -> dict:
    """Build the deterministic setup plan for kernel binderfs, Waydroid APT repo, init, and multi-window mode."""
    if not CODENAME_RE.match(codename):
        raise AndroidError(f"Invalid Ubuntu codename: {codename!r}")
    system_type = "GAPPS" if gapps else "VANILLA"
    init_cmd = ["waydroid", "init", "-s", system_type]
    if force_init:
        init_cmd.append("-f")

    files = {
        MODULES_LOAD_CONF: "binder_linux\n",
        MODPROBE_CONF: f'options binder_linux devices="{BINDER_DEVICES}"\n',
        APT_SOURCES_FILE: waydroid_sources_text(codename),
    }
    commands = [
        ["modprobe", "binder_linux", f"devices={BINDER_DEVICES}"],
        [VERIFY_GPG_SCRIPT, WAYDROID_KEY_URL, APT_KEYRING_FILE, WAYDROID_GPG_FPR],
        ["apt-get", "update"],
        ["apt-get", "install", "-y", "waydroid", "lxc"],
        init_cmd,
        ["systemctl", "enable", "--now", WAYDROID_SERVICE],
        ["waydroid", "prop", "set", "persist.waydroid.multi_windows", "true"],
        ["waydroid", "prop", "set", "persist.waydroid.uevent", "true"],
    ]
    return {
        "system_type": system_type,
        "codename": codename,
        "used_fallback": used_fallback,
        "repo_url": WAYDROID_REPO_URL,
        "gpg_fingerprint": WAYDROID_GPG_FPR,
        "keyring": APT_KEYRING_FILE,
        "files": files,
        "commands": commands,
        "multi_windows": True,
        "uevent": True,
    }


# --------------------------------------------------------------------------- waydroid config & output parsing

def parse_waydroid_cfg(cfg_path: pathlib.Path | None = None) -> dict:
    """Parse /var/lib/waydroid/waydroid.cfg cleanly without requiring Waydroid to run."""
    p = cfg_path or sysp(f"{WAYDROID_VAR_DIR}/waydroid.cfg")
    result = {
        "exists": False,
        "images_path": f"{WAYDROID_VAR_DIR}/images",
        "system_type": "",
        "multi_windows": None,
        "uevent": None,
    }
    if not p.is_file():
        return result
    cp = configparser.ConfigParser(interpolation=None)
    try:
        cp.read(p, encoding="utf-8")
    except (OSError, configparser.Error):
        return result
    result["exists"] = True
    if cp.has_section("waydroid"):
        wd = cp["waydroid"]
        if wd.get("images_path"):
            result["images_path"] = wd["images_path"].strip()
        stype = wd.get("system_type", "").strip().upper()
        if not stype:
            ota = wd.get("system_ota", "").upper()
            if "GAPPS" in ota:
                stype = "GAPPS"
            elif "VANILLA" in ota:
                stype = "VANILLA"
        result["system_type"] = stype
    if cp.has_section("properties"):
        props = cp["properties"]
        mw = props.get("persist.waydroid.multi_windows")
        if mw is not None:
            result["multi_windows"] = mw.strip().lower() == "true"
        ue = props.get("persist.waydroid.uevent")
        if ue is not None:
            result["uevent"] = ue.strip().lower() == "true"
    return result


def parse_waydroid_app_list(text: str) -> list[dict]:
    """Parse `waydroid app list` stdout into a clean list of app dicts."""
    apps: list[dict] = []
    cur: dict | None = None
    in_categories = False

    def flush() -> None:
        nonlocal cur
        if cur and validate_package_name(cur.get("package", "")):
            if not cur.get("name"):
                cur["name"] = cur["package"].rsplit(".", 1)[-1]
            apps.append(cur)
        cur = None

    for raw_line in text.splitlines():
        line = raw_line.rstrip()
        stripped = line.strip()
        if not stripped:
            in_categories = False
            continue
        if stripped.startswith("Name:"):
            flush()
            cur = {"name": stripped.split(":", 1)[1].strip(), "package": "", "categories": []}
            in_categories = False
        elif stripped.startswith("packageName:") or stripped.startswith("PackageName:") or stripped.startswith("package:"):
            if cur is None:
                cur = {"name": "", "package": "", "categories": []}
            cur["package"] = stripped.split(":", 1)[1].strip()
            in_categories = False
        elif stripped.startswith("categories:"):
            if cur is None:
                cur = {"name": "", "package": "", "categories": []}
            rest = stripped.split(":", 1)[1].strip()
            if rest:
                cur["categories"].append(rest)
            in_categories = True
        elif in_categories and cur is not None and (raw_line.startswith(("\t", " "))):
            cur["categories"].append(stripped)
        else:
            in_categories = False

    flush()
    apps.sort(key=lambda a: (a["name"].lower(), a["package"]))
    return apps


def parse_waydroid_status(text: str) -> dict:
    """Parse `waydroid status` output (Session: RUNNING|STOPPED, Container: RUNNING|STOPPED)."""
    info = {"session": "STOPPED", "container": "STOPPED", "ip": ""}
    for line in text.splitlines():
        if ":" not in line:
            continue
        key, val = [x.strip() for x in line.split(":", 1)]
        low = key.lower()
        if low == "session":
            info["session"] = val.upper()
        elif low == "container":
            info["container"] = val.upper()
        elif low == "ip address":
            info["ip"] = val
    return info


# --------------------------------------------------------------------------- desktop entries

def _clean_desktop_field(val: str) -> str:
    return re.sub(r"[\r\n;]", " ", str(val)).strip()


def desktop_entry(app: dict, icon: str = "") -> str:
    """Render a native Wayland launcher .desktop entry for an installed Android app."""
    pkg = app["package"]
    if not validate_package_name(pkg):
        raise AndroidError(f"Invalid Android package name: {pkg!r}")
    name = _clean_desktop_field(app.get("name") or pkg.rsplit(".", 1)[-1])
    chosen_icon = icon or app.get("icon") or find_waydroid_icon(pkg) or "application-x-executable"
    cats = ";".join(c for c in (app.get("categories") or ["Utility"]) if re.fullmatch(r"[A-Za-z]+", c)) + ";"
    lines = [
        "[Desktop Entry]",
        "Type=Application",
        "Version=1.0",
        f"Name={name}",
        f"Comment={name} (Android app)",
        f"Exec=obuntu-android launch {pkg}",
        f"Icon={_clean_desktop_field(chosen_icon)}",
        "Terminal=false",
        f"Categories={cats}",
        f"Keywords=Android;APK;{pkg};",
        f"StartupWMClass=waydroid.{pkg}",
        "X-Obuntu-Android=true",
        f"X-Obuntu-Android-Package={pkg}",
        "",
    ]
    return "\n".join(lines)


def refresh_desktop_db() -> None:
    if shutil.which("update-desktop-database") and not os.environ.get("OBUNTU_TESTING"):
        subprocess.run(["update-desktop-database", str(applications_dir())], capture_output=True, timeout=30)


def write_entry(app: dict, icon: str = "") -> pathlib.Path:
    p = applications_dir() / f"{entry_name(app['package'])}.desktop"
    atomic_write(p, desktop_entry(app, icon))
    # Suppress duplicate auto-generated Waydroid desktop file so Super+Space shows one clean entry
    dup = applications_dir() / f"waydroid.{app['package']}.desktop"
    if dup.exists() and dup != p:
        dup.unlink(missing_ok=True)
    refresh_desktop_db()
    return p


def remove_entry(pkg: str) -> None:
    (applications_dir() / f"{entry_name(pkg)}.desktop").unlink(missing_ok=True)
    (applications_dir() / f"waydroid.{pkg}.desktop").unlink(missing_ok=True)
    for png in icons_dir().glob(f"*/apps/{entry_name(pkg)}.png"):
        png.unlink(missing_ok=True)
    refresh_desktop_db()


# --------------------------------------------------------------------------- status & diagnostics

def _check_binder_loaded() -> bool:
    if sysp("/sys/module/binder_linux").is_dir():
        return True
    try:
        return any(line.startswith("binder_linux ") for line in sysp("/proc/modules").read_text(encoding="utf-8").splitlines())
    except OSError:
        return False


def _check_binderfs() -> bool:
    if sysp("/dev/binderfs/binder-control").exists() or sysp("/dev/binder").exists():
        return True
    try:
        for line in sysp("/proc/mounts").read_text(encoding="utf-8").splitlines():
            parts = line.split()
            if len(parts) >= 3 and (parts[1] == "/dev/binderfs" or parts[2] == "binder"):
                return True
    except OSError:
        pass
    return False


def _check_binder_module_available() -> bool:
    if _check_binder_loaded():
        return True
    if not shutil.which("modinfo"):
        return False
    try:
        return subprocess.run(["modinfo", "binder_linux"], capture_output=True, timeout=5).returncode == 0
    except (OSError, subprocess.SubprocessError):
        return False


def _service_state(unit: str = WAYDROID_SERVICE) -> str:
    if not shutil.which("systemctl"):
        return "unknown"
    try:
        r = subprocess.run(["systemctl", "is-active", unit], capture_output=True, text=True, timeout=5)
        out = r.stdout.strip()
        return out or ("active" if r.returncode == 0 else "inactive")
    except (OSError, subprocess.SubprocessError):
        return "unknown"


def _query_waydroid_prop(prop: str) -> str:
    wd = shutil.which("waydroid")
    if not wd:
        return ""
    try:
        r = subprocess.run([wd, "prop", "get", prop], capture_output=True, text=True, timeout=5)
        if r.returncode == 0:
            return r.stdout.strip()
    except (OSError, subprocess.SubprocessError):
        pass
    return ""


def _query_waydroid_status() -> dict:
    wd = shutil.which("waydroid")
    if not wd:
        return {"session": "STOPPED", "container": "STOPPED", "ip": ""}
    try:
        r = subprocess.run([wd, "status"], capture_output=True, text=True, timeout=5)
        if r.returncode == 0 and r.stdout:
            return parse_waydroid_status(r.stdout)
    except (OSError, subprocess.SubprocessError):
        pass
    return {"session": "STOPPED", "container": "STOPPED", "ip": ""}


def query_live_apps() -> list[dict]:
    wd = shutil.which("waydroid")
    if not wd:
        return []
    try:
        r = subprocess.run([wd, "app", "list"], capture_output=True, text=True, timeout=15)
        if r.returncode == 0 and r.stdout:
            return parse_waydroid_app_list(r.stdout)
    except (OSError, subprocess.SubprocessError):
        pass
    return []


def collect_status(env: dict | None = None, live: bool = True) -> dict:
    """Gather comprehensive status of the Android/Waydroid runtime and policy."""
    e = os.environ if env is None else env
    pol = load_policy()
    wayland = bool(e.get("WAYLAND_DISPLAY"))
    session_type = e.get("XDG_SESSION_TYPE", "")
    binder_loaded = _check_binder_loaded()
    binder_available = _check_binder_module_available()
    binderfs = _check_binderfs()
    lxc_bin = shutil.which("lxc-start") or shutil.which("lxc-info") or ""
    wd_bin = shutil.which("waydroid") or ""
    svc = _service_state() if live else "inactive"
    cfg = parse_waydroid_cfg()

    img_dir = sysp(cfg["images_path"]) if cfg["images_path"].startswith("/") else pathlib.Path(cfg["images_path"])
    images_initialized = (
        cfg["exists"]
        and (img_dir / "system.img").is_file()
        and (img_dir / "vendor.img").is_file()
    )

    multi_windows = cfg["multi_windows"]
    uevent = cfg["uevent"]
    wd_state = {"session": "STOPPED", "container": "STOPPED", "ip": ""}
    if live and wd_bin and svc == "active":
        wd_state = _query_waydroid_status()
        mw_live = _query_waydroid_prop("persist.waydroid.multi_windows")
        if mw_live:
            multi_windows = mw_live.lower() == "true"
        ue_live = _query_waydroid_prop("persist.waydroid.uevent")
        if ue_live:
            uevent = ue_live.lower() == "true"

    tracked = load_apps()
    live_apps = query_live_apps() if (live and wd_bin and wd_state["session"] == "RUNNING") else []
    merged_pkgs = set(tracked.keys()) | {a["package"] for a in live_apps}

    return {
        "wayland": wayland,
        "session_type": session_type,
        "binder_loaded": binder_loaded,
        "binder_available": binder_available,
        "binderfs": binderfs,
        "lxc_installed": bool(lxc_bin),
        "waydroid_installed": bool(wd_bin),
        "container_service": svc,
        "session_running": wd_state["session"] == "RUNNING",
        "images_initialized": images_initialized,
        "system_type": cfg["system_type"] or ("UNINITIALIZED" if not images_initialized else "UNKNOWN"),
        "multi_windows": bool(multi_windows),
        "uevent": bool(uevent),
        "policy": pol,
        "installed_apps_count": len(merged_pkgs),
        "installed_apps": sorted(merged_pkgs),
    }


def build_doctor_checks(status: dict) -> list[dict]:
    """Turn a collected status dict into structured doctor checks."""
    checks: list[dict] = []

    def add(cid: str, level: str, message: str, fix: str = "") -> None:
        item = {"id": cid, "status": level, "message": message}
        if fix:
            item["fix"] = fix
        checks.append(item)

    pol = status["policy"]
    if pol.get("managed"):
        if pol.get("enabled") and pol.get("allow_android_apps", True):
            add("policy", "info", f"Managed by {pol.get('org') or 'your organisation'}: Android apps allowed")
        else:
            add("policy", "fail", pol.get("error") or f"Android apps disabled by {pol.get('org') or 'your organisation'}")
    else:
        add("policy", "ok", "Enterprise policy allows Android apps")

    if status["wayland"]:
        add("wayland", "ok", "Wayland session active (native multi-window supported)")
    else:
        add("wayland", "warn", "No active Wayland display detected (WAYLAND_DISPLAY unset)", "Run inside your Obuntu Wayland session")

    if status["binder_loaded"] or status["binderfs"]:
        add("binder", "ok", "Kernel binder_linux / binderfs ready")
    elif status["binder_available"]:
        add("binder", "warn", "binder_linux kernel module available but not loaded yet", "obuntu-android setup")
    else:
        add("binder", "warn", "binder_linux kernel module not detected", "obuntu-android setup (or install linux-modules-extra)")

    if status["lxc_installed"]:
        add("lxc", "ok", "LXC container runtime installed")
    else:
        add("lxc", "warn", "LXC is not installed yet (optional, installed on demand)", "obuntu-android setup")

    if status["waydroid_installed"]:
        add("waydroid", "ok", "Waydroid is installed")
    else:
        add("waydroid", "warn", "Waydroid is not installed yet (optional, installed on demand)", "obuntu-android setup")

    svc = status["container_service"]
    if status["waydroid_installed"]:
        if svc == "active":
            add("container", "ok", f"{WAYDROID_SERVICE} is active")
        else:
            add("container", "warn", f"{WAYDROID_SERVICE} is {svc}", "obuntu-android start")

        if status["images_initialized"]:
            stype = status["system_type"]
            note = "privacy-focused, zero Google telemetry" if stype == "VANILLA" else "includes Google Play Services" if stype == "GAPPS" else stype
            add("image", "ok", f"Android image initialized ({stype}: {note})")
        else:
            add("image", "warn", "Waydroid Android image not initialized yet", "obuntu-android setup")

        if status["multi_windows"]:
            add("multi-window", "ok", "Native Wayland multi-window mode enabled (persist.waydroid.multi_windows=true)")
        else:
            add("multi-window", "warn", "Multi-window mode is not enabled", "waydroid prop set persist.waydroid.multi_windows true")
    else:
        add("image", "info", "Android runtime not set up yet (zero overhead on Bare installs)")

    count = status["installed_apps_count"]
    add("apps", "info", f"{count} Android app{'s' if count != 1 else ''} installed")
    return checks


# --------------------------------------------------------------------------- notifications & helpers

def say_error(title: str, body: str = "") -> None:
    common = "/usr/local/lib/obuntu/sh/common.sh"
    if os.path.exists(common) and not os.environ.get("OBUNTU_TESTING"):
        subprocess.run(
            ["bash", "-c", f'source {common}; obuntu_notify "$1" "$2" critical obuntu-android', "x", title, body],
            capture_output=True,
            timeout=30,
        )
    else:
        print(f"{title}: {body}" if body else title, file=__import__("sys").stderr)


def toast(msg: str, tag: str = "obuntu-android") -> None:
    if os.environ.get("OBUNTU_TESTING") or not shutil.which("notify-send") or not os.environ.get("WAYLAND_DISPLAY"):
        return
    subprocess.run(
        [
            "notify-send",
            "-a",
            "Obuntu",
            "-t",
            "3500",
            "-h",
            f"string:x-canonical-private-synchronous:{tag}",
            "-h",
            "int:transient:1",
            msg,
        ],
        capture_output=True,
        timeout=10,
    )


def shquote(argv: list[str]) -> str:
    return " ".join(shlex.quote(a) for a in argv)


def now() -> float:
    return time.time()
