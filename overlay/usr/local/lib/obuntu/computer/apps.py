"""Apps first: use what is installed before going to a website.

An inventory of installed apps (.desktop entries, Obuntu web apps from obuntu-webapp, the
person's default apps from ~/.config/obuntu/defaults.json via obuntu-default-apps) and a small
intent map (mail, calendar, music, chat, notes, files, terminal, settings panels). Every planner
gets `inventory_text()` with the rule "prefer installed apps; use a website only if no app fits",
and `open_app` / `open_url` resolve through here so the right app opens even if a planner asks
for a website. Apps launch with gtk-launch (or obuntu-launch / obuntu-* commands) so window
rules apply; websites open in the default browser.
"""
from __future__ import annotations

import configparser
import dataclasses
import json
import os
import pathlib
import re
import shutil
import time
from typing import Any
from urllib.parse import urlparse

PREFER_APPS_RULE = ("Prefer installed apps: if one of the apps below can do the task, open it with "
                    "open_app (use its name). Use a website only if no app fits, or the user named the site.")


@dataclasses.dataclass
class AppEntry:
    id: str                    # desktop file id, e.g. "thunderbird.desktop"
    name: str
    categories: tuple[str, ...] = ()
    keywords: str = ""
    generic: str = ""
    webapp_url: str = ""       # Obuntu web apps: the site they wrap
    path: str = ""
    exec_line: str = ""
    dbus_activatable: bool = False

    @property
    def is_webapp(self) -> bool:
        return self.id.startswith("obuntu-webapp-")


@dataclasses.dataclass
class AppChoice:
    kind: str                  # app | webapp | command | url
    label: str
    argv: list[str]
    reason: str = ""

    def shell(self) -> str:
        import shlex
        return " ".join(shlex.quote(a) for a in self.argv)


# intent -> how to recognise it, which installed apps fit, the web app / site fallback
INTENTS: dict[str, dict[str, Any]] = {
    "calendar": {"words": r"\b(calendar|meetings?|schedule|agenda)\b", "categories": {"Calendar"},
                 "apps": ("gnome-calendar", "evolution", "thunderbird"), "webapps": ("outlook", "m365"),
                 "site": "https://outlook.office.com/calendar"},
    "mail": {"words": r"\b(e-?mail|mail|inbox|outlook|gmail|thunderbird)\b", "categories": {"Email"},
             "apps": ("thunderbird", "evolution", "geary", "betterbird"), "webapps": ("outlook",),
             "command": ["obuntu-launch", "email"], "site": "https://outlook.office.com/mail"},
    "music": {"words": r"\b(music|spotify|songs?|playlists?|podcasts?)\b", "categories": set(),
              "apps": ("spotify", "com.spotify.client"), "webapps": ("spotify",), "site": "https://open.spotify.com"},
    "teams": {"words": r"\b(ms |microsoft )?teams\b", "apps": ("teams-for-linux", "teams"), "webapps": ("teams",),
              "site": "https://teams.microsoft.com"},
    "slack": {"words": r"\bslack\b", "apps": ("slack", "com.slack.slack"), "webapps": ("slack",), "site": "https://app.slack.com"},
    "discord": {"words": r"\bdiscord\b", "apps": ("discord", "com.discordapp.discord", "vesktop"), "webapps": ("discord",),
                "site": "https://discord.com/app"},
    "whatsapp": {"words": r"\bwhats ?app\b", "apps": ("whatsapp", "whatsie"), "webapps": ("whatsapp",),
                 "site": "https://web.whatsapp.com"},
    "zoom": {"words": r"\bzoom\b", "apps": ("zoom", "us.zoom.zoom"), "webapps": ("zoom",), "site": "https://app.zoom.us/wc"},
    "notes": {"words": r"\b(notes?|notebook|obsidian|notion)\b", "apps": ("obsidian", "md.obsidian.obsidian", "joplin", "notion"),
              "webapps": ("notion",), "site": "https://www.notion.so"},
    "files": {"words": r"\b(files?|file manager|folders?|downloads folder|documents folder)\b",
              "command": ["obuntu-launch", "files"]},
    "terminal": {"words": r"\b(terminal|shell|console|command line)\b", "command": ["obuntu-launch", "terminal"]},
    "browser": {"words": r"^(web ?browser|browser|internet|web)$", "command": ["obuntu-launch", "browser"]},
    "network": {"words": r"\b(wi-?fi|wireless|network settings|network|ethernet)\b", "command": ["obuntu-network"]},
    "vpn": {"words": r"\bvpn\b", "command": ["obuntu-vpn"]},
    "wallpaper": {"words": r"\b(wallpaper|background picture|desktop background)\b", "command": ["obuntu-wallpaper", "menu"]},
    "fonts": {"words": r"\bfonts?\b", "command": ["obuntu-font", "menu"]},
    "default-apps": {"words": r"\bdefault apps?\b", "command": ["obuntu-default-apps"]},
    "ai-hub": {"words": r"\bai hub\b", "command": ["obuntu-ai", "panel"]},
    "settings": {"words": r"^(settings|system settings|setup|preferences|control panel)$", "command": ["obuntu-menu", "setup"]},
}


def _app_dirs() -> list[pathlib.Path]:
    home = pathlib.Path.home()
    data_home = pathlib.Path(os.environ.get("XDG_DATA_HOME") or home / ".local/share")
    dirs = [data_home / "applications"]
    for d in (os.environ.get("XDG_DATA_DIRS") or "/usr/local/share:/usr/share").split(":"):
        if d:
            dirs.append(pathlib.Path(d) / "applications")
    dirs += [pathlib.Path("/var/lib/flatpak/exports/share/applications"),
             home / ".local/share/flatpak/exports/share/applications"]
    out: list[pathlib.Path] = []
    for d in dirs:
        if d not in out:
            out.append(d)
    return out


_CACHE: dict[str, Any] = {"t": 0.0, "apps": None, "key": None}


def scan_apps(dirs: list[pathlib.Path] | None = None, *, use_cache: bool = True) -> list[AppEntry]:
    """Installed, visible apps (first definition of each desktop id wins, like XDG)."""
    dirs = dirs or _app_dirs()
    key = tuple(str(d) for d in dirs)
    if use_cache and _CACHE["apps"] is not None and _CACHE["key"] == key and time.time() - _CACHE["t"] < 60:
        return _CACHE["apps"]
    seen: dict[str, AppEntry] = {}
    for d in dirs:
        if not d.is_dir():
            continue
        for fp in sorted(d.glob("*.desktop")):
            if fp.name in seen:
                continue
            try:
                cp = configparser.ConfigParser(interpolation=None, strict=False)
                cp.read(fp, encoding="utf-8")
                if not cp.has_section("Desktop Entry"):
                    continue
                ent = cp["Desktop Entry"]
            except Exception:
                continue
            if ent.get("Type", "Application") != "Application":
                continue
            if ent.get("NoDisplay", "").lower() == "true" or ent.get("Hidden", "").lower() == "true":
                seen[fp.name] = None  # type: ignore[assignment]  # shadowed: hidden wins over lower dirs
                continue
            url = ""
            if fp.name.startswith("obuntu-webapp-"):
                m = re.search(r"--app=(\S+)", ent.get("Exec", ""))
                url = m.group(1).strip("\"'") if m else ""
            seen[fp.name] = AppEntry(
                id=fp.name, name=ent.get("Name", fp.stem), path=str(fp),
                categories=tuple(c for c in ent.get("Categories", "").split(";") if c),
                keywords=ent.get("Keywords", ""), generic=ent.get("GenericName", ""), webapp_url=url,
                exec_line=ent.get("Exec", ""), dbus_activatable=ent.get("DBusActivatable", "").lower() == "true")
    apps = [a for a in seen.values() if a]
    _CACHE.update(t=time.time(), apps=apps, key=key)
    return apps


def load_defaults() -> dict[str, str]:
    """{kind: desktop id} from obuntu-default-apps (~/.config/obuntu/defaults.json)."""
    cfg = pathlib.Path(os.environ.get("XDG_CONFIG_HOME") or pathlib.Path.home() / ".config") / "obuntu/defaults.json"
    try:
        d = json.loads(cfg.read_text())
    except Exception:
        return {}
    out = {}
    for k, v in (d.items() if isinstance(d, dict) else []):
        val = v.get("id") or v.get("desktop") if isinstance(v, dict) else v
        if isinstance(val, str) and val:
            out[k] = pathlib.Path(val).name
    return out


def _stem(app: AppEntry) -> str:
    return app.id[:-8].lower() if app.id.endswith(".desktop") else app.id.lower()


def _find_installed(apps: list[AppEntry], names: tuple[str, ...], categories: set[str] | None = None) -> AppEntry | None:
    natives = [a for a in apps if not a.is_webapp]
    for n in names:
        for a in natives:
            if _stem(a) == n or _stem(a).endswith("." + n) or a.name.lower() == n:
                return a
    if categories:
        for a in natives:
            if categories & set(a.categories):
                return a
    return None


def _find_webapp(apps: list[AppEntry], slugs: tuple[str, ...]) -> AppEntry | None:
    for s in slugs:
        for a in apps:
            if a.id == f"obuntu-webapp-{s}.desktop":
                return a
    return None


def _launch(app: AppEntry) -> list[str]:
    stem = app.id[:-8] if app.id.endswith(".desktop") else app.id
    # Ghostty's desktop entry is DBusActivatable: through gtk-launch, Ghostty 1.3 starts a
    # background instance that never opens a window. obuntu-launch starts it directly.
    if "ghostty" in stem.lower():
        return ["obuntu-launch", "terminal"]
    # Any other DBusActivatable entry (Thunar, ...) goes through a D-Bus service that may be missing
    # or not own a window from a Hyprland exec: gtk-launch then exits 0 and nothing appears.
    # Run its Exec line directly instead.
    if app.dbus_activatable:
        argv = direct_argv(app)
        if argv:
            return argv
    return ["gtk-launch", stem]


def direct_argv(app: AppEntry) -> list[str]:
    """The entry's Exec line as an argv, without %-field codes ([] if unusable)."""
    import shlex
    try:
        parts = shlex.split(app.exec_line)
    except ValueError:
        return []
    out = [re.sub(r"%[fFuUdDnNickvm]", "", p) for p in parts]
    out = [p for p in out if p and p != "%%"]
    return out if out and shutil.which(out[0]) else []


def match_intent(text: str) -> str | None:
    low = " ".join(str(text or "").lower().split())
    if not low:
        return None
    for intent, spec in INTENTS.items():
        if re.search(spec["words"], low):
            return intent
    return None


def resolve(text: str, apps: list[AppEntry] | None = None) -> AppChoice | None:
    """What to open for "open <text>": installed app > Obuntu web app > obuntu command > website."""
    apps = scan_apps() if apps is None else apps
    q = " ".join(str(text or "").lower().split())
    if not q:
        return None
    intent = match_intent(q)
    if intent:
        spec = INTENTS[intent]
        if spec.get("apps") or spec.get("categories"):
            a = _find_installed(apps, tuple(spec.get("apps", ())), set(spec.get("categories", ())))
            if a:
                return AppChoice("app", a.name, _launch(a), f"installed app for {intent}")
        if spec.get("webapps"):
            w = _find_webapp(apps, tuple(spec["webapps"]))
            if w:
                return AppChoice("webapp", w.name, _launch(w), f"Obuntu web app for {intent}")
        if spec.get("command") and shutil.which(spec["command"][0]):
            return AppChoice("command", intent, list(spec["command"]), f"Obuntu {intent}")
        if spec.get("site"):
            return AppChoice("url", spec["site"], ["xdg-open", spec["site"]], f"no {intent} app installed: website")
    # A named app: exact id / name, then a unique prefix
    for a in apps:
        if q in (_stem(a), a.name.lower()) or _stem(a).endswith("." + q):
            return AppChoice("webapp" if a.is_webapp else "app", a.name, _launch(a), "installed app")
    hits = [a for a in apps if a.name.lower().startswith(q) or q in (a.generic or "").lower().split(" ")]
    if len(hits) == 1:
        a = hits[0]
        return AppChoice("webapp" if a.is_webapp else "app", a.name, _launch(a), "installed app")
    return None


def app_for_url(url: str, apps: list[AppEntry] | None = None) -> AppChoice | None:
    """An installed app that covers this site's home page (deep links stay in the browser)."""
    try:
        u = urlparse(url if "://" in url else "https://" + url)
    except ValueError:
        return None
    host = (u.hostname or "").lower().removeprefix("www.")
    if not host or (u.path not in ("", "/") and not re.fullmatch(r"/(app|mail|calendar|wc)/?", u.path)) or u.query:
        return None
    apps = scan_apps() if apps is None else apps
    for intent, spec in INTENTS.items():
        site = spec.get("site", "")
        site_host = (urlparse(site).hostname or "").removeprefix("www.") if site else ""
        if site_host and (host == site_host or host.endswith("." + site_host) or site_host.endswith("." + host)):
            a = _find_installed(apps, tuple(spec.get("apps", ())), set(spec.get("categories", ())) if intent != "calendar" else None)
            if a:
                return AppChoice("app", a.name, _launch(a), f"installed app instead of {host}")
            w = _find_webapp(apps, tuple(spec.get("webapps", ())))
            if w:
                return AppChoice("webapp", w.name, _launch(w), f"Obuntu web app instead of {host}")
    for a in apps:
        if a.is_webapp and a.webapp_url:
            wh = (urlparse(a.webapp_url).hostname or "").lower().removeprefix("www.")
            if wh == host:
                return AppChoice("webapp", a.name, _launch(a), f"Obuntu web app instead of {host}")
    return None


def inventory_text(apps: list[AppEntry] | None = None, *, limit: int = 40) -> str:
    """Compact inventory for planners, with the apps-first rule."""
    apps = scan_apps() if apps is None else apps
    lines = []
    for intent, spec in INTENTS.items():
        if not (spec.get("apps") or spec.get("categories") or spec.get("webapps")):
            continue
        a = _find_installed(apps, tuple(spec.get("apps", ())), set(spec.get("categories", ())))
        w = None if a else _find_webapp(apps, tuple(spec.get("webapps", ())))
        if a or w:
            lines.append(f"{intent}: {(a or w).name}{' (web app)' if w else ''}")
    defaults = load_defaults()
    if defaults:
        lines.append("defaults: " + ", ".join(f"{k} = {v.removesuffix('.desktop')}" for k, v in sorted(defaults.items())))
    others = sorted({a.name for a in apps if not a.is_webapp})[:limit]
    webapps = sorted({a.name for a in apps if a.is_webapp})
    text = PREFER_APPS_RULE + "\nApps for common jobs: " + ("; ".join(lines) or "none found")
    if webapps:
        text += "\nObuntu web apps: " + ", ".join(webapps)
    if others:
        text += "\nOther installed apps: " + ", ".join(others)
    text += "\nWebsites open in the default browser. Settings: use open_app with network, vpn, wallpaper, fonts, default apps or settings."
    return text[:2400]
