"""
Cloud screenshot privacy guard.

Pilot (and outside AI agents over MCP) must NEVER send a picture of the screen, or text read from
it, to a cloud AI model while a confidential app is on the captured workspace: Microsoft Teams and
other chat, mail and password-manager apps, lock screens and authentication prompts. This is a hard
block, separate from [computer].allow_cloud_screenshots: even when the owner allows cloud
screenshots, a visible blocked app drops the picture and the model gets a redacted text view.

The built-in list can only grow. Extra apps come from `cloud_screenshot_block_apps` in
/etc/obuntu/ai-policy.toml ([computer], org policy: always enforced) and in
~/.config/obuntu/pilot.json (the person's own additions). A person may relax only the non-core
chat/mail entries with `cloud_screenshot_unblock_apps` in pilot.json; Teams, password managers,
authentication prompts and lock screens, and anything the org policy lists, stay blocked.

Pure functions over window dicts (Hyprland `compact_client` shape), so they are easy to test.
"""
from __future__ import annotations

import dataclasses
import json
import os
import pathlib
import re
from typing import Any

# (label, core, class regex). `core` entries can never be unblocked by the person.
# Matched against the window class / initialClass with alphanumeric boundaries, so "teams" matches
# "chrome-teams.microsoft.com__-Default" and "teams-for-linux" but not "steam".
_B0, _B1 = r"(?<![a-z0-9])", r"(?![a-z0-9])"


def _cls(*alts: str) -> re.Pattern[str]:
    return re.compile(_B0 + "(?:" + "|".join(alts) + ")" + _B1, re.IGNORECASE)


BUILTIN: tuple[tuple[str, bool, re.Pattern[str]], ...] = (
    ("Microsoft Teams", True, _cls(r"teams", r"teams-for-linux", r"ms-teams", r"microsoft[-_ ]?teams",
                                   r"teams\.microsoft\.com", r"teams\.live\.com", r"teams\.cloud\.microsoft",
                                   r"obuntu-webapp-teams")),
    ("Slack", False, _cls(r"slack")),
    ("Discord", False, _cls(r"discord", r"vesktop", r"webcord")),
    ("WhatsApp", False, _cls(r"whatsapp", r"whatsapp-for-linux", r"whatsie")),
    ("Signal", False, _cls(r"signal", r"signal-desktop", r"org\.signal\.[a-z]+")),
    ("Telegram", False, _cls(r"telegram\w*", r"org\.telegram\.desktop")),
    ("Thunderbird", False, _cls(r"thunderbird", r"org\.mozilla\.thunderbird")),
    ("Evolution", False, _cls(r"evolution", r"org\.gnome\.evolution")),
    ("Mail", False, _cls(r"geary", r"kmail", r"mailspring", r"outlook", r"mail\.google\.com", r"gmail",
                         r"proton\.me", r"protonmail", r"mail\.proton\.me", r"fastmail", r"mail\.yahoo\.com",
                         r"mail\.live\.com", r"outlook\.office\.com", r"outlook\.live\.com")),
    ("KeePassXC", True, _cls(r"keepassxc", r"org\.keepassxc\.keepassxc", r"keepass\w*")),
    ("Bitwarden", True, _cls(r"bitwarden")),
    ("1Password", True, _cls(r"1password")),
    ("Proton Pass", True, _cls(r"proton-pass", r"proton\.pass", r"pass\.proton\.me")),
    ("Password manager", True, _cls(r"lastpass", r"enpass", r"dashlane", r"nordpass", r"keeper")),
    ("Authentication prompt", True, _cls(r"pinentry\w*", r"polkit\w*", r"hyprpolkitagent",
                                         r"polkit-gnome-authentication-agent-1", r"gcr-prompter",
                                         r"gnome-keyring\w*", r"seahorse", r"org\.gnome\.keyring\.\w+",
                                         r"keyring\w*")),
    ("Lock screen", True, _cls(r"hyprlock", r"swaylock", r"gtklock", r"waylock")),
)

# Window TITLES (a browser tab or chat window whose class says nothing). Deliberately specific so a
# page that merely mentions "signal" or "teams" is not caught.
_TITLE_RE: tuple[tuple[str, bool, re.Pattern[str]], ...] = (
    ("Microsoft Teams", True, re.compile(r"microsoft\s+teams|\bteams\.microsoft\.com", re.IGNORECASE)),
    ("Slack", False, re.compile(r"\bslack\b\s*$|[|\-–—]\s*slack\b|\bslack\s*[|\-–—]", re.IGNORECASE)),
    ("Discord", False, re.compile(r"\bdiscord\b", re.IGNORECASE)),
    ("WhatsApp", False, re.compile(r"\bwhatsapp\b", re.IGNORECASE)),
    ("Telegram", False, re.compile(r"\btelegram\b", re.IGNORECASE)),
    ("Thunderbird", False, re.compile(r"\bthunderbird\b", re.IGNORECASE)),
    ("Mail", False, re.compile(r"\boutlook\b|\bgmail\b|proton\s*mail|\bfastmail\b|\byahoo\s+mail\b", re.IGNORECASE)),
    ("KeePassXC", True, re.compile(r"\bkeepass(xc)?\b", re.IGNORECASE)),
    ("Bitwarden", True, re.compile(r"\bbitwarden\b", re.IGNORECASE)),
    ("1Password", True, re.compile(r"\b1password\b", re.IGNORECASE)),
    ("Proton Pass", True, re.compile(r"\bproton\s+pass\b", re.IGNORECASE)),
    ("Password manager", True, re.compile(r"\blastpass\b|\benpass\b|\bdashlane\b", re.IGNORECASE)),
    ("Authentication prompt", True, re.compile(r"\bauthenticat(e|ion)\s+required\b|\bpinentry\b", re.IGNORECASE)),
)

# Obuntu's own windows: their titles are ours (a task goal may mention Teams), so titles are not matched.
_OBUNTU_OWN = re.compile(r"^(dev\.obuntu\.|quickshell|obuntu-(?!webapp))", re.IGNORECASE)

PREFS_KEY = "cloud_screenshot_block_apps"
UNBLOCK_KEY = "cloud_screenshot_unblock_apps"
REDACTED_CLASS = "[blocked sensitive app]"


def _prefs_path() -> pathlib.Path:
    base = os.environ.get("XDG_CONFIG_HOME") or str(pathlib.Path.home() / ".config")
    return pathlib.Path(base) / "obuntu" / "pilot.json"


def load_prefs() -> dict[str, Any]:
    try:
        d = json.loads(_prefs_path().read_text())
        return d if isinstance(d, dict) else {}
    except (OSError, ValueError):
        return {}


def _names(v: Any) -> list[str]:
    if isinstance(v, str):
        v = [v]
    return [str(x).strip().lower() for x in (v or []) if str(x).strip()] if isinstance(v, (list, tuple)) else []


@dataclasses.dataclass
class Blocklist:
    org_extra: list[str]     # from ai-policy.toml / managed policy: locked
    user_extra: list[str]    # from pilot.json
    unblocked: set[str]      # labels the person relaxed (never core, never org-listed)

    def labels_for(self, win: dict[str, Any]) -> list[str]:
        cls = " ".join(str(win.get(k) or "") for k in ("class", "initialClass", "app_id"))
        title = str(win.get("title") or "")
        url = str(win.get("url") or "")
        out: list[str] = []
        for label, core, rx in BUILTIN:
            if rx.search(cls) and not self._relaxed(label, core, cls):
                out.append(label)
        if not _OBUNTU_OWN.match(str(win.get("class") or "")):
            for label, core, rx in _TITLE_RE:
                if label not in out and (rx.search(title) or rx.search(url)) and not self._relaxed(label, core, title):
                    out.append(label)
        hay = f"{cls} {title} {url}".lower()
        for needle in self.org_extra + self.user_extra:
            if needle and needle in hay and needle not in [o.lower() for o in out]:
                out.append(needle)
        return out

    def _relaxed(self, label: str, core: bool, hay: str) -> bool:
        if core or label.lower() not in self.unblocked:
            return False
        hay = hay.lower()
        return not any(n and n in hay for n in self.org_extra)


def load_blocklist(policy: dict[str, Any] | None = None, prefs: dict[str, Any] | None = None) -> Blocklist:
    """Built-ins + org policy + the person's additions. Org policy always wins."""
    comp = (policy or {}).get("computer", {}) if isinstance(policy, dict) else {}
    prefs = load_prefs() if prefs is None else prefs
    org = _names(comp.get(PREFS_KEY))
    user = [n for n in _names(prefs.get(PREFS_KEY)) if n not in org]
    unb = {n for n in _names(prefs.get(UNBLOCK_KEY)) if n not in org}
    return Blocklist(org_extra=org, user_extra=user, unblocked=unb)


def _ws_key(v: Any) -> str:
    return str(v if v is not None else "").strip()


def visible_windows(windows: list[dict[str, Any]], active: dict[str, Any] | None,
                    monitors: list[dict[str, Any]] | None = None) -> list[dict[str, Any]]:
    """Windows that can be in the capture: the active window plus every window on the active
    workspace (and on the focused monitor's workspace, when known). Special-workspace (scratchpad)
    windows and windows with an unknown workspace count as visible: privacy errs towards blocking.
    Windows on another workspace are not visible."""
    active = active or {}
    shown: set[str] = set()
    if _ws_key(active.get("workspace")):
        shown.add(_ws_key(active.get("workspace")))
    for m in monitors or []:
        if m.get("focused") and _ws_key(m.get("workspace")):
            shown.add(_ws_key(m.get("workspace")))
    out: list[dict[str, Any]] = []
    if active:
        out.append(active)
    for w in windows or []:
        ws = _ws_key(w.get("workspace"))
        if w.get("hidden") is True:
            continue
        if not shown or not ws or ws in shown or ws.startswith("special"):
            if not any(w is o or (w.get("address") and w.get("address") == o.get("address")) for o in out):
                out.append(w)
    return out


def blocked_apps(windows: list[dict[str, Any]], active: dict[str, Any] | None, *,
                 monitors: list[dict[str, Any]] | None = None, policy: dict[str, Any] | None = None,
                 prefs: dict[str, Any] | None = None) -> list[str]:
    """Labels of blocked apps visible on the captured workspace (empty = nothing blocked)."""
    bl = load_blocklist(policy, prefs)
    seen: list[str] = []
    for w in visible_windows(windows, active, monitors):
        for label in bl.labels_for(w):
            if label not in seen:
                seen.append(label)
    return seen


def blocked_in_state(state: Any, policy: dict[str, Any] | None = None, prefs: dict[str, Any] | None = None) -> list[str]:
    return blocked_apps(list(getattr(state, "windows", None) or []), getattr(state, "active_window", None) or {},
                        monitors=list(getattr(state, "monitors", None) or []), policy=policy, prefs=prefs)


def _is_blocked_window(w: dict[str, Any], bl: Blocklist) -> bool:
    return bool(w) and bool(bl.labels_for(w))


def redact_state(state: Any, policy: dict[str, Any] | None = None, prefs: dict[str, Any] | None = None) -> Any:
    """A copy of the ScreenState that is safe to describe to a cloud model: blocked windows lose
    class and title, and when the focused window is blocked its elements, tabs and clipboard go too."""
    bl = load_blocklist(policy, prefs)

    def scrub(w: dict[str, Any]) -> dict[str, Any]:
        if not _is_blocked_window(w, bl):
            return w
        keep = {k: v for k, v in w.items() if k in ("address", "workspace", "x", "y", "w", "h", "focused", "pid")}
        keep.update({"class": REDACTED_CLASS, "title": ""})
        return keep

    active = getattr(state, "active_window", None) or {}
    active_blocked = _is_blocked_window(active, bl)
    tabs = [] if active_blocked else [t for t in (getattr(state, "browser_tabs", None) or [])
                                      if not bl.labels_for({"class": "", "title": str(t.get("title", "")), "url": str(t.get("url", ""))})]
    return dataclasses.replace(
        state,
        windows=[scrub(w) for w in (getattr(state, "windows", None) or [])],
        active_window=scrub(active) if active else active,
        elements=[] if active_blocked else list(getattr(state, "elements", None) or []),
        browser_tabs=tabs,
        clipboard_preview="" if active_blocked else getattr(state, "clipboard_preview", ""),
    )


def status_note(apps: list[str]) -> str:
    """The HUD / task-log line."""
    who = ", ".join(apps[:3]) + (f" +{len(apps) - 3}" if len(apps) > 3 else "")
    return f"Cloud screenshot blocked ({who} visible) — using text only"


def model_note(apps: list[str]) -> str:
    """The line the model reads in place of the blocked content."""
    return f"PRIVACY: blocked sensitive app visible: {', '.join(apps)} (screenshot and its text are withheld)"
