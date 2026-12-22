#!/usr/bin/env python3
"""Backend engine for Obuntu's graphical installer and post-install setup customizer.

Works in two modes:
  - install   : Full ISO installation wizard (writes declarative choices JSON and invokes
                iso/installer/obuntu-installer --apply-json <choices.json>).
  - customize : Post-install desktop customizer (skips Disk & Account; applies window layout,
                theme, dock/bar style, file manager, browser, and optional modules).

No display or compositor is required to import, query state, validate, or emit choices JSON.
"""
from __future__ import annotations

import json
import os
import pathlib
import re
import shutil
import subprocess
import tempfile
import tomllib
from typing import Any

SCHEMA_VERSION = 1

RESERVED_USERS = frozenset({
    "root", "daemon", "bin", "sys", "sync", "games", "man", "lp", "mail", "news",
    "uucp", "proxy", "www-data", "backup", "list", "irc", "gnats", "nobody",
    "systemd-network", "systemd-resolve", "messagebus", "syslog", "admin", "sudo",
    "ubuntu", "obuntu",
})

USERNAME_RE = re.compile(r"^[a-z_][a-z0-9_-]{0,31}$")
HOSTNAME_RE = re.compile(r"^[a-zA-Z0-9]([a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?$")
THEME_RE = re.compile(r"^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$")

VALID_PROFILES = ("bare", "standard", "developer", "ai", "custom")
VALID_APP_SETS = ("bare", "standard")
VALID_LAYOUTS = ("freedom", "stacked", "tiling", "master")
VALID_FILE_MANAGERS = ("flea", "thunar", "none")
VALID_BROWSERS = ("zen", "ladybird", "brave", "firefox", "chromium", "chrome", "none")
VALID_DOCK_STYLES = ("obuntu", "spacedock", "autohide", "hidden")
VALID_BAR_STYLES = ("default", "minimal", "autohide", "hidden")
VALID_ANTIVIRUS = ("off", "light", "full")
VALID_FILESYSTEMS = ("ext4", "btrfs")
VALID_INSTALL_MODES = ("erase", "alongside")

PROFILES_META = [
    {
        "id": "bare",
        "title": "Bare",
        "badge": "Minimal",
        "icon": "󰌢",
        "summary": "Hyprland desktop, file manager, Ghostty terminal, settings & security baseline. Zero extra apps or optional modules.",
        "app_set": "bare",
        "modules": {
            "phone_companion": False,
            "android_apps": False,
            "windows_apps": False,
            "local_ai": False,
            "ai_window": False,
            "developer": False,
            "office": False,
            "media": False,
            "antivirus": "off",
            "enterprise": False,
        },
    },
    {
        "id": "standard",
        "title": "Standard",
        "badge": "Recommended",
        "icon": "󰀻",
        "summary": "Bare + everyday viewers (mpv video, imv images, Zathura PDF, archive manager). Optional modules stay opt-in.",
        "app_set": "standard",
        "modules": {
            "phone_companion": False,
            "android_apps": False,
            "windows_apps": False,
            "local_ai": False,
            "ai_window": False,
            "developer": False,
            "office": False,
            "media": False,
            "antivirus": "off",
            "enterprise": False,
        },
    },
    {
        "id": "developer",
        "title": "Developer",
        "badge": "Code",
        "icon": "󰅩",
        "summary": "Standard + Neovim, GitHub CLI, C/C++ build tools, rootless Podman containers & FFmpeg.",
        "app_set": "standard",
        "modules": {
            "phone_companion": False,
            "android_apps": False,
            "windows_apps": False,
            "local_ai": False,
            "ai_window": False,
            "developer": True,
            "office": False,
            "media": False,
            "antivirus": "off",
            "enterprise": False,
        },
    },
    {
        "id": "ai",
        "title": "AI Workstation",
        "badge": "Local AI",
        "icon": "✦",
        "summary": "Developer + Local AI coding assistants, voice models & Obuntu AI native window.",
        "app_set": "standard",
        "modules": {
            "phone_companion": False,
            "android_apps": False,
            "windows_apps": False,
            "local_ai": True,
            "ai_window": True,
            "developer": True,
            "office": False,
            "media": False,
            "antivirus": "off",
            "enterprise": False,
        },
    },
    {
        "id": "custom",
        "title": "Custom",
        "badge": "Full control",
        "icon": "󰒓",
        "summary": "Pick every layout, theme, core app, and optional module yourself.",
        "app_set": "bare",
        "modules": {
            "phone_companion": False,
            "android_apps": False,
            "windows_apps": False,
            "local_ai": False,
            "ai_window": False,
            "developer": False,
            "office": False,
            "media": False,
            "antivirus": "off",
            "enterprise": False,
        },
    },
]

WINDOW_LAYOUTS_META = [
    {
        "id": "freedom",
        "title": "Freedom — Floating / Overlay",
        "badge": "Familiar",
        "icon": "󰖯",
        "summary": "Floating windows with drag, snap, and overlay controls — effortless for macOS & Windows switchers.",
    },
    {
        "id": "stacked",
        "title": "Stacked — Tabbed",
        "badge": "Focused",
        "icon": "󰓩",
        "summary": "Clean tabbed window stacks that maximize screen area for deep single-task work.",
    },
    {
        "id": "tiling",
        "title": "Tiling — Splits",
        "badge": "Dynamic",
        "icon": "󰕰",
        "summary": "Automatic keyboard-driven splits that arrange every window edge-to-edge with zero overlap.",
    },
    {
        "id": "master",
        "title": "Master + Stack",
        "badge": "Balanced",
        "icon": "󰯌",
        "summary": "One primary workspace pane alongside a tidy vertical stack of secondary windows.",
    },
]

DOCK_STYLES_META = [
    {"id": "obuntu", "title": "Obuntu Dock", "hint": "Compact bottom dock with live previews"},
    {"id": "spacedock", "title": "SpaceDock", "hint": "Floating workspace dock with live window previews, pin/unpin, auto-hide & Obuntu theme sync"},
    {"id": "autohide", "title": "Smart Auto-Hide", "hint": "Hides when windows are open"},
    {"id": "hidden", "title": "Minimal / Hidden", "hint": "Launcher-first, dock tucked away"},
]

BAR_STYLES_META = [
    {"id": "default", "title": "Standard Bar", "hint": "Workspaces, clock, quick toggles & status"},
    {"id": "minimal", "title": "Compact Bar", "hint": "Short date and clean minimal indicators"},
    {"id": "autohide", "title": "Auto-Hide Bar", "hint": "Appears when pointer touches top edge"},
    {"id": "hidden", "title": "Hidden Bar", "hint": "Full edge-to-edge distraction-free canvas"},
]

FILE_MANAGERS_META = [
    {
        "id": "flea",
        "title": "Flea",
        "badge": "Recommended",
        "icon": "󰉋",
        "summary": "Fast native Rust/GPUI file manager with Quick Look, SMB/SFTP, and Tailscale places.",
    },
    {
        "id": "thunar",
        "title": "Thunar",
        "badge": "Classic",
        "icon": "󰝰",
        "summary": "Lightweight classic GTK file manager with thumbnail and archive plugins.",
    },
    {
        "id": "none",
        "title": "None (terminal only)",
        "badge": "Smallest",
        "icon": "󰆍",
        "summary": "Skip installing a graphical file manager for the smallest footprint; install one anytime later.",
    },
]

BROWSERS_META = [
    {"id": "zen", "title": "Zen Browser", "badge": "Default", "icon": "󰖟", "summary": "Firefox-based, privacy-first browser with vertical tabs."},
    {"id": "ladybird", "title": "Ladybird", "badge": "Alpha", "icon": "󰖟", "summary": "Independent open-source browser engine from Ladybird's signed APT repo."},
    {"id": "brave", "title": "Brave", "badge": "Privacy", "icon": "󰖟", "summary": "Chromium-based browser with built-in ad and tracker blocking."},
    {"id": "firefox", "title": "Firefox", "badge": "APT", "icon": "󰈹", "summary": "Mozilla's official APT build (never the Ubuntu snap)."},
    {"id": "chromium", "title": "Chromium", "badge": "Flathub", "icon": "󰊯", "summary": "Open-source upstream Chromium from Flathub."},
    {"id": "chrome", "title": "Google Chrome", "badge": "Official", "icon": "󰊯", "summary": "Google's official desktop build (Intel/AMD 64-bit)."},
    {"id": "none", "title": "None", "badge": "Lean", "icon": "󰜺", "summary": "Skip installing a web browser; install your own later."},
]

MODULES_META = [
    {
        "id": "phone_companion",
        "title": "Phone Companion",
        "package": "obuntu-phone",
        "icon": "󰄜",
        "summary": "Pair your phone over encrypted LAN/Tailscale for status, quick actions & remote polkit approvals.",
    },
    {
        "id": "android_apps",
        "title": "Android APK Support",
        "package": "obuntu-android",
        "icon": "󰀲",
        "summary": "Install and run Android APK applications natively via Waydroid container integration.",
    },
    {
        "id": "windows_apps",
        "title": "Windows Apps",
        "package": "obuntu-winapp",
        "icon": "󰖳",
        "summary": "Run Windows .exe / .msi applications via Wine or an isolated Windows VM backend.",
    },
    {
        "id": "local_ai",
        "title": "Local AI & Voice",
        "package": "obuntu-ai",
        "icon": "✦",
        "summary": "AI coding assistant sign-in, offline speech dictation, and hardware-tuned local LLM profiles.",
    },
    {
        "id": "developer",
        "title": "Developer Tools",
        "package": "dev",
        "icon": "󰅩",
        "summary": "Neovim, GitHub CLI (gh), GCC/build-essential, rootless Podman Compose & FFmpeg.",
    },
    {
        "id": "office",
        "title": "Office Suite",
        "package": "office",
        "icon": "󰈙",
        "summary": "LibreOffice Writer, Calc, and Impress with clean GTK integration.",
    },
    {
        "id": "media",
        "title": "Media & Creative",
        "package": "media",
        "icon": "󰏘",
        "summary": "GIMP, Inkscape, Audacity, and OBS Studio for graphics, audio & streaming.",
    },
    {
        "id": "enterprise",
        "title": "Enterprise & Directory",
        "package": "obuntu-security",
        "icon": "󰒃",
        "summary": "Active Directory / FreeIPA / Obuntu Directory join, fleet policy sync & compliance evidence.",
    },
]

KEYBOARDS_META = [
    {"code": "gb", "variant": "", "name": "English (UK)"},
    {"code": "us", "variant": "", "name": "English (US)"},
    {"code": "ie", "variant": "", "name": "English (Ireland)"},
    {"code": "us", "variant": "intl", "name": "English (US, international)"},
    {"code": "de", "variant": "", "name": "German"},
    {"code": "ch", "variant": "", "name": "German (Switzerland)"},
    {"code": "fr", "variant": "", "name": "French"},
    {"code": "be", "variant": "", "name": "Belgian"},
    {"code": "es", "variant": "", "name": "Spanish"},
    {"code": "latam", "variant": "", "name": "Spanish (Latin American)"},
    {"code": "pt", "variant": "", "name": "Portuguese"},
    {"code": "br", "variant": "", "name": "Portuguese (Brazil)"},
    {"code": "it", "variant": "", "name": "Italian"},
    {"code": "nl", "variant": "", "name": "Dutch"},
    {"code": "dk", "variant": "", "name": "Danish"},
    {"code": "no", "variant": "", "name": "Norwegian"},
    {"code": "se", "variant": "", "name": "Swedish"},
    {"code": "fi", "variant": "", "name": "Finnish"},
    {"code": "pl", "variant": "", "name": "Polish"},
    {"code": "cz", "variant": "", "name": "Czech"},
    {"code": "jp", "variant": "", "name": "Japanese"},
]

COMMON_TIMEZONES = [
    "geoip",
    "Europe/London",
    "Europe/Dublin",
    "Europe/Paris",
    "Europe/Berlin",
    "Europe/Amsterdam",
    "Europe/Madrid",
    "Europe/Stockholm",
    "America/New_York",
    "America/Chicago",
    "America/Denver",
    "America/Los_Angeles",
    "America/Toronto",
    "America/Sao_Paulo",
    "Asia/Tokyo",
    "Asia/Seoul",
    "Asia/Singapore",
    "Asia/Kolkata",
    "Australia/Sydney",
    "Pacific/Auckland",
    "UTC",
]


def _repo_root() -> pathlib.Path | None:
    here = pathlib.Path(__file__).resolve()
    for p in here.parents:
        if (p / "overlay" / "usr" / "share" / "obuntu").is_dir():
            return p
    return None


def default_themes_dir() -> pathlib.Path:
    env_dir = os.environ.get("OBUNTU_THEMES_DIR")
    if env_dir and pathlib.Path(env_dir).is_dir():
        return pathlib.Path(env_dir)
    repo = _repo_root()
    if repo is not None:
        cand = repo / "overlay" / "usr" / "share" / "obuntu" / "themes"
        if cand.is_dir():
            return cand
    return pathlib.Path("/usr/share/obuntu/themes")


def default_installer_path() -> pathlib.Path:
    env_path = os.environ.get("OBUNTU_INSTALLER_BIN") or os.environ.get("OBUNTU_TUI_INSTALLER")
    if env_path:
        return pathlib.Path(env_path)
    for cand in (
        pathlib.Path("/var/lib/obuntu-installer/obuntu-installer"),
        pathlib.Path("/cdrom/obuntu-installer/obuntu-installer"),
    ):
        if cand.is_file():
            return cand
    repo = _repo_root()
    if repo is not None:
        return repo / "iso" / "installer" / "obuntu-installer"
    return pathlib.Path("/cdrom/obuntu-installer/obuntu-installer")


def load_themes(themes_dir: pathlib.Path | None = None) -> list[dict[str, Any]]:
    base = themes_dir or default_themes_dir()
    items: list[dict[str, Any]] = []
    if base.is_dir():
        for d in sorted(base.iterdir()):
            cfile = d / "colors.toml"
            if not cfile.is_file():
                continue
            try:
                colors = tomllib.loads(cfile.read_text(encoding="utf-8")).get("colors", {})
                meta = {}
                tfile = d / "theme.toml"
                if tfile.is_file():
                    meta = tomllib.loads(tfile.read_text(encoding="utf-8")).get("theme", {})
                items.append({
                    "id": d.name,
                    "name": str(meta.get("display_name") or meta.get("name") or d.name.replace("-", " ").title()),
                    "appearance": str(meta.get("appearance") or "dark"),
                    "bg": str(colors.get("bg") or "#0b0e14"),
                    "surface": str(colors.get("surface") or "#141a24"),
                    "fg": str(colors.get("fg") or "#edf2f7"),
                    "accent": str(colors.get("accent") or "#3b6dff"),
                    "accent2": str(colors.get("accent2") or "#c8f560"),
                    "border": str(colors.get("border") or "#263145"),
                })
            except Exception:
                continue
    # Put Obuntu's flagship default & SpaceDock originals first, then Obuntu originals, then classics.
    def _sort_key(t: dict[str, Any]) -> tuple[int, str]:
        tid = t["id"]
        if tid == "obuntu-obsidian":
            return (0, tid)
        if tid == "obuntu-spacedock-dark":
            return (1, tid)
        if tid == "obuntu-spacedock-light":
            return (2, tid)
        if tid.startswith("obuntu-"):
            return (3, tid)
        return (4, tid)

    items.sort(key=_sort_key)
    if not items:
        items.append({
            "id": "obuntu-obsidian",
            "name": "Obuntu Obsidian",
            "appearance": "dark",
            "bg": "#0b0e14",
            "surface": "#141a24",
            "fg": "#edf2f7",
            "accent": "#3b6dff",
            "accent2": "#c8f560",
            "border": "#263145",
        })
    return items


def _human_size(num_bytes: int) -> str:
    val = float(num_bytes)
    for unit in ("B", "KB", "MB", "GB", "TB"):
        if val < 1000.0 or unit == "TB":
            return f"{int(round(val))} {unit}"
        val /= 1000.0
    return f"{num_bytes} B"


def _live_disk() -> str:
    for mp in ("/cdrom", "/run/live/medium", "/isodevice"):
        try:
            r = subprocess.run(["findmnt", "-no", "SOURCE", mp], capture_output=True, text=True, timeout=3)
            src = r.stdout.strip().splitlines()[0] if r.stdout.strip() else ""
            if not src.startswith("/dev/"):
                continue
            p = subprocess.run(["lsblk", "-no", "PKNAME", src], capture_output=True, text=True, timeout=3)
            pk = p.stdout.strip().splitlines()[0] if p.stdout.strip() else ""
            return f"/dev/{pk}" if pk else src
        except Exception:
            continue
    return ""


def alongside_info(disk: str) -> dict[str, Any]:
    """Can Obuntu go into this drive's free space? Asks obuntu-installer, the one place that decides."""
    no: dict[str, Any] = {"available": False, "free_bytes": 0, "windows": False, "unreadable": True,
                          "reason": "This drive could not be read, so what is on it is unknown."}
    try:
        r = subprocess.run(
            ["bash", str(default_installer_path()), "alongside-info", disk],
            capture_output=True, text=True, timeout=10,
        )
        info = json.loads(r.stdout)
    except (OSError, ValueError, subprocess.SubprocessError):
        return no
    if not isinstance(info, dict):
        return no
    out = {**no, **{k: info[k] for k in no if k in info}}
    out["free_label"] = _human_size(int(out["free_bytes"]))
    return out


def list_disks() -> list[dict[str, str]]:
    fake = os.environ.get("OBUNTU_INSTALLER_FAKE_DISKS", "").strip()
    if fake:
        out = []
        for entry in fake.split(";"):
            entry = entry.strip()
            if not entry:
                continue
            if "|" in entry:
                path, label = entry.split("|", 1)
            else:
                path, label = entry, entry
            out.append({"path": path.strip(), "label": label.strip()})
        return out

    live = _live_disk()
    disks: list[dict[str, str]] = []
    try:
        r = subprocess.run(
            ["lsblk", "-dbnpJ", "-o", "NAME,SIZE,TYPE,TRAN,RO,MODEL"],
            capture_output=True,
            text=True,
            timeout=5,
        )
        if r.returncode != 0:
            return disks
        data = json.loads(r.stdout)
        for dev in data.get("blockdevices") or []:
            name = str(dev.get("name") or "")
            dtype = str(dev.get("type") or "")
            ro = dev.get("ro")
            if dtype != "disk" or ro in (True, 1, "1", "true"):
                continue
            if any(name.startswith(p) for p in ("/dev/zram", "/dev/loop", "/dev/sr", "/dev/ram")):
                continue
            if live and name == live:
                continue
            try:
                size = int(dev.get("size") or 0)
            except (TypeError, ValueError):
                continue
            if size < 16_000_000_000:
                continue
            model = str(dev.get("model") or "Disk").strip()
            tran = str(dev.get("tran") or "").strip()
            label = f"{_human_size(size)}  {model}"
            if tran:
                label += f" ({tran})"
            label += f"  {name}"
            disks.append({"path": name, "label": label})
    except Exception:
        pass
    return disks


def detect_wifi_ifaces() -> list[str]:
    fake = os.environ.get("OBUNTU_INSTALLER_FAKE_WIFI", "").strip()
    if fake:
        return [] if fake.lower() == "none" else [x.strip() for x in fake.split(",") if x.strip()]
    net = pathlib.Path("/sys/class/net")
    if not net.is_dir():
        return []
    out: list[str] = []
    for d in sorted(net.iterdir()):
        if (d / "wireless").is_dir() or (d / "phy80211").exists():
            out.append(d.name)
    return out


def profile_defaults(profile: str) -> dict[str, Any]:
    prof = profile if profile in VALID_PROFILES else "bare"
    meta = next((p for p in PROFILES_META if p["id"] == prof), PROFILES_META[0])
    return {
        "schema_version": SCHEMA_VERSION,
        "profile": prof,
        "app_set": meta["app_set"],
        "window_layout": "freedom",
        "theme": "obuntu-obsidian",
        "dock_style": "obuntu",
        "bar_style": "default",
        "file_manager": "flea",
        "browser": "zen",
        "modules": dict(meta["modules"]),
        "install": {
            "disk": "",
            "encrypt": True,
            "filesystem": "ext4",
            "install_mode": "erase",
            "realname": "",
            "username": "",
            "hostname": "obuntu",
            "password": "",
            "password_hash": "",
            "keyboard": "gb",
            "keyboard_variant": "",
            "timezone": "Europe/London",
            "wifi_iface": "",
            "wifi_ssid": "",
            "wifi_password": "",
        },
    }


def _pkg_installed(pkg: str) -> bool:
    if os.environ.get("OBUNTU_TESTING") == "1" and os.environ.get("OBUNTU_TEST_DPKG") != "1":
        return False
    try:
        r = subprocess.run(
            ["dpkg-query", "-W", "-f=${db:Status-Abbrev}", pkg],
            capture_output=True,
            text=True,
            timeout=3,
        )
        return r.returncode == 0 and r.stdout.startswith("ii")
    except Exception:
        return False


def detect_installed_modules() -> dict[str, bool]:
    return {
        "phone_companion": _pkg_installed("obuntu-phone"),
        "android_apps": _pkg_installed("obuntu-android"),
        "windows_apps": _pkg_installed("obuntu-winapp") or pathlib.Path("/usr/local/bin/obuntu-winapp").is_file(),
        "local_ai": _pkg_installed("obuntu-ai"),
        "developer": _pkg_installed("neovim") and _pkg_installed("podman"),
        "office": _pkg_installed("libreoffice-writer"),
        "media": _pkg_installed("gimp"),
        "enterprise": _pkg_installed("obuntu-security") and pathlib.Path("/etc/obuntu/enterprise.json").is_file(),
    }


def _read_saved_choices() -> dict[str, Any]:
    json_path = pathlib.Path(os.environ.get("OBUNTU_SETUP_CHOICES_JSON", "/etc/obuntu/setup-choices.json"))
    if json_path.is_file():
        try:
            data = json.loads(json_path.read_text(encoding="utf-8"))
            if isinstance(data, dict):
                return data
        except Exception:
            pass

    kv_path = pathlib.Path(os.environ.get("OBUNTU_SETUP_CHOICES", "/etc/obuntu/setup-choices"))
    if kv_path.is_file():
        parsed: dict[str, str] = {}
        try:
            for line in kv_path.read_text(encoding="utf-8").splitlines():
                if "=" in line:
                    k, v = line.split("=", 1)
                    parsed[k.strip()] = v.strip()
        except Exception:
            return {}
        addons = set(a for a in parsed.get("ADDONS", "").split(",") if a)
        av = "full" if "malware-full" in addons else "light" if "malware-light" in addons else "off"
        out: dict[str, Any] = {
            "profile": parsed.get("PROFILE") or parsed.get("SET") or "bare",
            "app_set": parsed.get("SET") or "bare",
            "file_manager": parsed.get("FILES") or "flea",
            "browser": parsed.get("BROWSER") or "zen",
            "modules": {
                "phone_companion": "phone" in addons,
                "android_apps": "android" in addons,
                "windows_apps": "winapp" in addons,
                "local_ai": "ai" in addons,
                "ai_window": "ai-app" in addons,
                "developer": "dev" in addons,
                "office": "office" in addons,
                "media": "media" in addons,
                "antivirus": av,
                "enterprise": "enterprise" in addons,
            },
        }
        if parsed.get("WINDOW_LAYOUT"):
            out["window_layout"] = parsed["WINDOW_LAYOUT"]
        if parsed.get("THEME"):
            out["theme"] = parsed["THEME"]
        if parsed.get("DOCK_STYLE"):
            out["dock_style"] = parsed["DOCK_STYLE"]
        if parsed.get("BAR_STYLE"):
            out["bar_style"] = parsed["BAR_STYLE"]
        return out
    return {}


def normalize_choices(raw: dict[str, Any], mode: str = "customize") -> dict[str, Any]:
    prof = str(raw.get("profile") or "bare").strip().lower()
    if prof not in VALID_PROFILES:
        raise ValueError(f"Unknown profile: {prof!r}")
    base = profile_defaults(prof)
    base["mode"] = "install" if mode == "install" else "customize"

    app_set = str(raw.get("app_set") or base["app_set"]).strip().lower()
    if app_set not in VALID_APP_SETS:
        raise ValueError(f"Unknown app_set: {app_set!r}")
    base["app_set"] = app_set

    wl = str(raw.get("window_layout") or base["window_layout"]).strip().lower()
    if wl not in VALID_LAYOUTS:
        raise ValueError(f"Unknown window_layout: {wl!r}")
    base["window_layout"] = wl

    theme = str(raw.get("theme") or base["theme"]).strip()
    if not THEME_RE.fullmatch(theme):
        raise ValueError(f"Invalid theme name: {theme!r}")
    base["theme"] = theme

    dock = str(raw.get("dock_style") or base["dock_style"]).strip().lower()
    if dock not in VALID_DOCK_STYLES:
        raise ValueError(f"Unknown dock_style: {dock!r}")
    base["dock_style"] = dock

    bar = str(raw.get("bar_style") or base["bar_style"]).strip().lower()
    if bar not in VALID_BAR_STYLES:
        raise ValueError(f"Unknown bar_style: {bar!r}")
    base["bar_style"] = bar

    fm = str(raw.get("file_manager") or base["file_manager"]).strip().lower()
    if fm not in VALID_FILE_MANAGERS:
        raise ValueError(f"Unknown file_manager: {fm!r}")
    base["file_manager"] = fm

    br = str(raw.get("browser") or base["browser"]).strip().lower()
    if br not in VALID_BROWSERS:
        raise ValueError(f"Unknown browser: {br!r}")
    base["browser"] = br

    raw_mods = raw.get("modules")
    if isinstance(raw_mods, dict):
        for key in (
            "phone_companion", "android_apps", "windows_apps",
            "local_ai", "ai_window", "developer", "office", "media", "enterprise",
        ):
            if key in raw_mods:
                base["modules"][key] = bool(raw_mods[key])
        if "antivirus" in raw_mods:
            av = str(raw_mods["antivirus"] or "off").strip().lower()
            if av not in VALID_ANTIVIRUS:
                raise ValueError(f"Unknown antivirus mode: {av!r}")
            base["modules"]["antivirus"] = av

    raw_inst = raw.get("install")
    if isinstance(raw_inst, dict):
        inst = base["install"]
        for k in ("disk", "realname", "username", "hostname", "password", "password_hash",
                  "keyboard", "keyboard_variant", "timezone", "wifi_iface", "wifi_ssid", "wifi_password"):
            if k in raw_inst and raw_inst[k] is not None:
                inst[k] = str(raw_inst[k])
        if "encrypt" in raw_inst:
            inst["encrypt"] = bool(raw_inst["encrypt"])
        if "filesystem" in raw_inst and raw_inst["filesystem"]:
            fs = str(raw_inst["filesystem"]).strip().lower()
            if fs not in VALID_FILESYSTEMS:
                raise ValueError(f"Unknown filesystem: {fs!r}")
            inst["filesystem"] = fs
        if raw_inst.get("install_mode"):
            im = str(raw_inst["install_mode"]).strip().lower()
            if im not in VALID_INSTALL_MODES:
                raise ValueError(f"Unknown install mode: {im!r}")
            inst["install_mode"] = im
    return base


def validate_install_fields(choices: dict[str, Any]) -> list[str]:
    errs: list[str] = []
    inst = choices.get("install") or {}
    disk = str(inst.get("disk") or "").strip()
    username = str(inst.get("username") or "").strip()
    hostname = str(inst.get("hostname") or "").strip()
    password = str(inst.get("password") or "")
    pw_hash = str(inst.get("password_hash") or "").strip()
    fs = str(inst.get("filesystem") or "ext4").strip().lower()

    if not disk:
        errs.append("Select a target drive to install Obuntu onto.")
    if not username or not USERNAME_RE.fullmatch(username):
        errs.append("Username must use lowercase letters, digits, '-' or '_', starting with a letter.")
    elif username in RESERVED_USERS:
        errs.append(f"Username '{username}' is reserved by the system.")
    if not hostname or not HOSTNAME_RE.fullmatch(hostname):
        errs.append("Hostname must use letters, digits, and '-' only (max 63 chars).")
    if not password and not pw_hash:
        errs.append("Enter an account password.")
    if fs not in VALID_FILESYSTEMS:
        errs.append(f"Unsupported filesystem: {fs}.")
    if inst.get("install_mode") == "alongside" and fs == "btrfs":
        errs.append("Btrfs needs the whole drive. Choose ext4 to install alongside.")
    return errs


def modules_to_addons(modules: dict[str, Any]) -> list[str]:
    addons: list[str] = []
    mapping = (
        ("local_ai", "ai"),
        ("ai_window", "ai-app"),
        ("office", "office"),
        ("developer", "dev"),
        ("media", "media"),
        ("phone_companion", "phone"),
        ("android_apps", "android"),
        ("windows_apps", "winapp"),
        ("enterprise", "enterprise"),
    )
    for k, a in mapping:
        if modules.get(k) is True:
            addons.append(a)
    av = str(modules.get("antivirus") or "off").strip().lower()
    if av == "light":
        addons.append("malware-light")
    elif av == "full":
        addons.append("malware-full")
    return addons


def sanitize_for_export(choices: dict[str, Any], include_install_creds: bool = False) -> dict[str, Any]:
    out = json.loads(json.dumps(choices))
    if out.get("mode") != "install" and not include_install_creds:
        out.pop("install", None)
    elif "install" in out and not include_install_creds:
        inst = out["install"]
        inst.pop("password", None)
        inst.pop("password_hash", None)
        inst.pop("wifi_password", None)
    return out


def summarize_choices(choices: dict[str, Any], mode: str = "customize") -> list[dict[str, str]]:
    mods = choices.get("modules") or {}
    enabled = [m["title"] for m in MODULES_META if mods.get(m["id"]) is True]
    av = str(mods.get("antivirus") or "off")
    if av != "off":
        enabled.append(f"Antivirus ({av.title()})")

    layout_title = next((x["title"] for x in WINDOW_LAYOUTS_META if x["id"] == choices.get("window_layout")), choices.get("window_layout", ""))
    fm_title = next((x["title"] for x in FILE_MANAGERS_META if x["id"] == choices.get("file_manager")), choices.get("file_manager", ""))
    br_title = next((x["title"] for x in BROWSERS_META if x["id"] == choices.get("browser")), choices.get("browser", ""))

    rows = [
        {"label": "Profile", "value": f"{str(choices.get('profile', 'bare')).title()} ({choices.get('app_set', 'bare')})"},
        {"label": "Window layout", "value": layout_title},
        {"label": "Theme", "value": str(choices.get("theme", "obuntu-obsidian"))},
        {"label": "Dock & Bar", "value": f"Dock: {choices.get('dock_style', 'obuntu')} • Bar: {choices.get('bar_style', 'default')}"},
        {"label": "File manager", "value": fm_title},
        {"label": "Web browser", "value": br_title},
        {"label": "Optional modules", "value": ", ".join(enabled) if enabled else "None (lean install)"},
    ]
    if mode == "install":
        inst = choices.get("install") or {}
        enc = "LUKS2 encryption" if inst.get("encrypt", True) else "Unencrypted"
        fs_label = "Btrfs + Snapper snapshots" if inst.get("filesystem") == "btrfs" else "ext4 on LVM"
        rows.extend([
            {"label": "Target drive", "value": str(inst.get("disk") or "(not selected)")},
            {"label": "Storage", "value": f"{fs_label} • {enc}"},
            {"label": "Drive use", "value": "Alongside existing systems (free space only)"
             if inst.get("install_mode") == "alongside" else "Erase the whole drive"},
            {"label": "Account", "value": f"{inst.get('username') or '(unset)'}@{inst.get('hostname') or 'obuntu'}"},
            {"label": "Region", "value": f"Keyboard: {inst.get('keyboard', 'gb')} • Timezone: {inst.get('timezone', 'geoip')}"},
        ])
        if inst.get("wifi_ssid"):
            rows.append({"label": "Wi-Fi", "value": str(inst.get("wifi_ssid"))})
    return rows


def detect_current_state(mode: str = "customize") -> dict[str, Any]:
    saved = _read_saved_choices()
    default_profile = saved.get("profile") or ("bare" if mode == "install" else "standard")
    merged = profile_defaults(default_profile)
    merged["mode"] = "install" if mode == "install" else "customize"
    for k in ("app_set", "window_layout", "theme", "dock_style", "bar_style", "file_manager", "browser"):
        if saved.get(k):
            merged[k] = saved[k]
    if isinstance(saved.get("modules"), dict):
        merged["modules"].update(saved["modules"])

    # Read live desktop config when in customize mode
    cfg_dir = pathlib.Path(os.environ.get("XDG_CONFIG_HOME") or (pathlib.Path.home() / ".config")) / "obuntu"
    state_dir = pathlib.Path(os.environ.get("XDG_STATE_HOME") or (pathlib.Path.home() / ".local" / "state")) / "obuntu"
    cur_theme = state_dir / "current-theme"
    if cur_theme.is_file() and not saved.get("theme"):
        t = cur_theme.read_text(encoding="utf-8").strip()
        if THEME_RE.fullmatch(t):
            merged["theme"] = t
    wl_file = cfg_dir / "window-layout"
    if wl_file.is_file() and not saved.get("window_layout"):
        w = wl_file.read_text(encoding="utf-8").strip().lower()
        if w in VALID_LAYOUTS:
            merged["window_layout"] = w

    disks: list[dict[str, Any]] = [dict(d) for d in list_disks()]
    if mode == "install":
        for d in disks:
            d["alongside"] = alongside_info(d["path"])
    if disks and not merged["install"]["disk"]:
        merged["install"]["disk"] = disks[0]["path"]
    wifi_ifaces = detect_wifi_ifaces()
    if wifi_ifaces and not merged["install"]["wifi_iface"]:
        merged["install"]["wifi_iface"] = wifi_ifaces[0]

    return {
        "schema_version": SCHEMA_VERSION,
        "mode": merged["mode"],
        "dry_run": os.environ.get("OBUNTU_SETUP_DRY_RUN", "") in ("1", "true", "yes"),
        "output_path": os.environ.get("OBUNTU_SETUP_OUTPUT", ""),
        "choices": normalize_choices(merged, mode=merged["mode"]),
        "installed": detect_installed_modules(),
        "profiles": PROFILES_META,
        "window_layouts": WINDOW_LAYOUTS_META,
        "dock_styles": DOCK_STYLES_META,
        "bar_styles": BAR_STYLES_META,
        "file_managers": FILE_MANAGERS_META,
        "browsers": BROWSERS_META,
        "modules_meta": MODULES_META,
        "themes": load_themes(),
        "disks": disks,
        "wifi_ifaces": wifi_ifaces,
        "keyboards": KEYBOARDS_META,
        "timezones": COMMON_TIMEZONES,
    }


def apply_choices(
    raw_choices: dict[str, Any],
    *,
    mode: str | None = None,
    dry_run: bool = False,
    output_path: str = "",
    installer_path: str = "",
) -> dict[str, Any]:
    effective_mode = mode or str(raw_choices.get("mode") or "customize")
    choices = normalize_choices(raw_choices, mode=effective_mode)
    summary = summarize_choices(choices, mode=effective_mode)

    if effective_mode == "install":
        errs = validate_install_fields(choices)
        if errs:
            return {"ok": False, "errors": errs, "summary": summary}

        if output_path:
            out_p = pathlib.Path(output_path)
            out_p.parent.mkdir(parents=True, exist_ok=True)
            export_doc = sanitize_for_export(choices, include_install_creds=True)
            fd = os.open(str(out_p), os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
            with os.fdopen(fd, "w", encoding="utf-8") as fp:
                json.dump(export_doc, fp, indent=2)
                fp.write("\n")
            return {"ok": True, "action": "wrote_json", "output": str(out_p), "choices": export_doc, "summary": summary}

        inst_bin = pathlib.Path(installer_path) if installer_path else default_installer_path()
        if not inst_bin.is_file():
            return {"ok": False, "errors": [f"Installer binary not found: {inst_bin}"], "summary": summary}

        with tempfile.NamedTemporaryFile("w", prefix="obuntu-choices-", suffix=".json", delete=False, encoding="utf-8") as tf:
            os.chmod(tf.name, 0o600)
            json.dump(choices, tf, indent=2)
            tf.write("\n")
            tmp_json = tf.name
        try:
            cmd = ["bash", str(inst_bin), "--apply-json", tmp_json]
            if dry_run:
                cmd.append("--dry-run")
            r = subprocess.run(cmd, capture_output=True, text=True)
            done_marker = os.environ.get("OBUNTU_INSTALLER_DONE_MARKER", "").strip()
            if r.returncode == 0 and not dry_run and done_marker:
                try:
                    mp = pathlib.Path(done_marker)
                    mp.parent.mkdir(parents=True, exist_ok=True)
                    mp.write_text("ok\n", encoding="utf-8")
                except OSError:
                    pass
            return {
                "ok": r.returncode == 0,
                "action": "apply_install",
                "returncode": r.returncode,
                "stdout": r.stdout,
                "stderr": r.stderr,
                "summary": summary,
            }
        finally:
            try:
                os.unlink(tmp_json)
            except OSError:
                pass

    # Post-install Customizer mode
    export_doc = sanitize_for_export(choices, include_install_creds=False)
    if output_path:
        out_p = pathlib.Path(output_path)
        out_p.parent.mkdir(parents=True, exist_ok=True)
        out_p.write_text(json.dumps(export_doc, indent=2) + "\n", encoding="utf-8")
        return {"ok": True, "action": "wrote_json", "output": str(out_p), "choices": export_doc, "summary": summary}

    addons = ",".join(modules_to_addons(choices["modules"]))
    planned_cmds: list[list[str]] = [
        ["obuntu-theme-set", choices["theme"]],
    ]
    dock = choices["dock_style"]
    if dock in ("obuntu", "spacedock"):
        planned_cmds.append(["obuntu-dock", "set", "style", dock])
        planned_cmds.append(["obuntu-dock", "set", "autohide", "off"])
        if dock == "spacedock":
            planned_cmds.append(["obuntu-dock", "set", "previews", "on"])
    elif dock == "autohide":
        planned_cmds.append(["obuntu-dock", "set", "autohide", "smart"])
    elif dock == "hidden":
        planned_cmds.append(["obuntu-dock", "set", "autohide", "on"])

    bar = choices["bar_style"]
    if bar == "default":
        planned_cmds.append(["obuntu-bar", "set", "visible", "true"])
        planned_cmds.append(["obuntu-bar", "set", "autohide", "false"])
    elif bar == "minimal":
        planned_cmds.append(["obuntu-bar", "set", "visible", "true"])
        planned_cmds.append(["obuntu-bar", "set", "date", "short"])
    elif bar == "autohide":
        planned_cmds.append(["obuntu-bar", "set", "visible", "true"])
        planned_cmds.append(["obuntu-bar", "set", "autohide", "true"])
    elif bar == "hidden":
        planned_cmds.append(["obuntu-bar", "set", "visible", "false"])

    sys_cmd = [
        "pkexec", "/usr/local/bin/obuntu-apps-setup", "system",
        "--set", choices["app_set"],
        "--files", choices["file_manager"],
        "--browser", choices["browser"],
        "--addons", addons,
        "--profile", choices["profile"],
        "--window-layout", choices["window_layout"],
        "--theme", choices["theme"],
        "--dock-style", choices["dock_style"],
        "--bar-style", choices["bar_style"],
        "--asked", "welcome",
    ]
    user_cmd = ["/usr/local/bin/obuntu-apps-setup", "user-steps"]
    planned_cmds.append(sys_cmd)
    planned_cmds.append(user_cmd)

    if dry_run:
        return {
            "ok": True,
            "action": "dry_run_customize",
            "choices": export_doc,
            "commands": planned_cmds,
            "summary": summary,
        }

    # Apply per-user declarative state & live settings first
    cfg_dir = pathlib.Path(os.environ.get("XDG_CONFIG_HOME") or (pathlib.Path.home() / ".config")) / "obuntu"
    cfg_dir.mkdir(parents=True, exist_ok=True)
    (cfg_dir / "window-layout").write_text(choices["window_layout"] + "\n", encoding="utf-8")
    (cfg_dir / "setup-choices.json").write_text(json.dumps(export_doc, indent=2) + "\n", encoding="utf-8")

    outputs: list[str] = []
    for cmd in planned_cmds[:-2]:
        if shutil.which(cmd[0]):
            r = subprocess.run(cmd, capture_output=True, text=True)
            if r.stdout.strip():
                outputs.append(r.stdout.strip())
    if shutil.which("obuntu-window"):
        subprocess.run(["obuntu-window", "layout", choices["window_layout"]], capture_output=True, text=True)

    # Run system package changes (with pkexec) + user-steps
    rc = 0
    for cmd in planned_cmds[-2:]:
        if shutil.which(cmd[0]) or pathlib.Path(cmd[0]).is_file():
            r = subprocess.run(cmd, capture_output=True, text=True)
            if r.stdout.strip():
                outputs.append(r.stdout.strip())
            if r.stderr.strip():
                outputs.append(r.stderr.strip())
            if r.returncode != 0:
                rc = r.returncode
    return {
        "ok": rc == 0,
        "action": "apply_customize",
        "returncode": rc,
        "output": "\n".join(outputs),
        "choices": export_doc,
        "summary": summary,
    }
