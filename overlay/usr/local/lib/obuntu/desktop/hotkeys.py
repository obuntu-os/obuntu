"""Obuntu keyboard shortcuts backend (obuntu-hotkeys, Super+K panel).

Source of truth is the LIVE binds from `hyprctl binds -j`, so the list is always what
Hyprland really does (Obuntu defaults, your changes, user.conf, OpenWhispr, ...). The
`# @desc: Category | text` comments in the config files that Hyprland sources add the
words and the category: a live bind is matched to its config line by mods + key (+ what
it does).

Changes made in the panel go to ~/.config/hypr/obuntu-keys.conf, which hyprland.conf
sources AFTER /usr/share/obuntu/hypr/bindings.conf and BEFORE ~/.config/hypr/user.conf
(so hand edits in user.conf still win). The file is generated from a small JSON state
(~/.config/obuntu/keys.json):

    {"version": 1,
     "overrides": [{"orig": IDENT, "to": "SUPER ALT, K"} | {"orig": IDENT, "disabled": true}],
     "added": [{"mods": "SUPER ALT", "key": "P", "dispatcher": "exec", "arg": "...",
                "desc": "...", "category": "..."}]}

where IDENT = {"flags", "mods", "key", "dispatcher", "arg"} of an Obuntu default bind.
For every key combo an override touches the file says `unbind = MODS, KEY`, puts back
the binds on that combo that were not changed, then adds the moved / added binds. After
writing it runs `hyprctl reload`; if `hyprctl configerrors` shows a new error the old
file is put back and Hyprland reloaded again.

Kept to the standard library and plain data so it can be ported to Rust later.
"""
from __future__ import annotations

import glob
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

# ---------------------------------------------------------------- paths

SYSTEM_DIR = os.environ.get("OBUNTU_HYPR_SYSTEM_DIR") or "/usr/share/obuntu/hypr"
MENU_JSON = "/usr/share/obuntu/menu/obuntu-menu.json"
CAPTURE_SUBMAP = "obuntu-keycapture"
LAYER_NAMESPACE = "obuntu-shortcuts"


def home() -> Path:
    return Path(os.environ.get("HOME") or os.path.expanduser("~"))


def config_home() -> Path:
    return Path(os.environ.get("XDG_CONFIG_HOME") or (home() / ".config"))


def hypr_conf() -> Path:
    return Path(os.environ.get("OBUNTU_HYPR_CONF") or (config_home() / "hypr" / "hyprland.conf"))


def keys_conf() -> Path:
    return config_home() / "hypr" / "obuntu-keys.conf"


def state_file() -> Path:
    return config_home() / "obuntu" / "keys.json"


def hyprctl_bin() -> str:
    return os.environ.get("OBUNTU_HYPRCTL") or "hyprctl"


# ---------------------------------------------------------------- modifiers & keys

MOD_BITS = {"SHIFT": 1, "CAPS": 2, "CTRL": 4, "ALT": 8, "MOD2": 16, "MOD3": 32, "SUPER": 64, "MOD5": 128}
MOD_ALIASES = {
    "CONTROL": "CTRL", "CTL": "CTRL", "WIN": "SUPER", "LOGO": "SUPER", "MOD4": "SUPER",
    "META": "SUPER", "MOD1": "ALT", "CAPSLOCK": "CAPS", "LOCK": "CAPS", "SUPER_L": "SUPER",
}
MOD_ORDER = ["SUPER", "CTRL", "ALT", "SHIFT", "CAPS", "MOD2", "MOD3", "MOD5"]
MOD_LABEL = {"SUPER": "Super", "CTRL": "Ctrl", "ALT": "Alt", "SHIFT": "⇧ Shift", "CAPS": "Caps",
             "MOD2": "Mod2", "MOD3": "Mod3", "MOD5": "AltGr"}


def expand_vars(text: str, variables: dict) -> str:
    # longest names first so $mod2 is not replaced as $mod + "2"
    for name in sorted(variables, key=len, reverse=True):
        text = text.replace("$" + name, variables[name])
    return text


def parse_mods(text: str, variables: dict | None = None) -> int:
    text = expand_vars(text or "", variables or {})
    mask = 0
    for tok in re.split(r"[\s_+]+", text.strip().upper()):
        if not tok:
            continue
        tok = MOD_ALIASES.get(tok, tok)
        if tok in MOD_BITS:
            mask |= MOD_BITS[tok]
    return mask


def mods_str(mask: int) -> str:
    return " ".join(m for m in MOD_ORDER if mask & MOD_BITS[m])


KEY_LABEL = {
    "return": "Enter", "space": "Space", "escape": "Esc", "tab": "Tab", "backspace": "⌫ Backspace",
    "delete": "Delete", "grave": "`", "comma": ",", "period": ".", "minus": "-", "equal": "=",
    "slash": "/", "backslash": "\\", "semicolon": ";", "apostrophe": "'", "bracketleft": "[",
    "bracketright": "]", "print": "Print", "left": "←", "right": "→", "up": "↑", "down": "↓",
    "prior": "Page Up", "next": "Page Down", "mouse_down": "Scroll down", "mouse_up": "Scroll up",
    "mouse:272": "Left drag", "mouse:273": "Right drag", "super_l": "Super", "super_r": "Super",
    "xf86audioraisevolume": "Volume +", "xf86audiolowervolume": "Volume −", "xf86audiomute": "Mute",
    "xf86audiomicmute": "Mic mute", "xf86monbrightnessup": "Brightness +",
    "xf86monbrightnessdown": "Brightness −", "xf86audioplay": "Play", "xf86audiopause": "Pause",
    "xf86audionext": "Next track", "xf86audioprev": "Previous track", "xf86audiostop": "Stop",
    "xf86selectivescreenshot": "Screenshot key",
}


def key_label(key: str) -> str:
    k = key.strip()
    lab = KEY_LABEL.get(k.lower())
    if lab:
        return lab
    if k.lower().startswith("switch:"):
        parts = k.split(":", 2)
        return f"{parts[2] if len(parts) > 2 else 'Switch'} {parts[1] if len(parts) > 1 else ''}".strip()
    if k.lower().startswith("xf86"):
        return re.sub(r"(?<=[a-z])(?=[A-Z])", " ", k[4:])
    if k.lower().startswith("code:"):
        return "Key " + k[5:]
    return k.upper() if len(k) == 1 else k


def keycaps(mask: int, key: str) -> list[str]:
    return [MOD_LABEL[m] for m in MOD_ORDER if mask & MOD_BITS[m]] + [key_label(key)]


def combo_text(mask: int, key: str) -> str:
    return " + ".join(keycaps(mask, key))


def norm_key(key: str) -> str:
    return (key or "").strip().lower()


def norm_arg(arg: str) -> str:
    return re.sub(r"\s+", " ", (arg or "").strip())


def parse_combo(text: str) -> tuple[int, str]:
    """'SUPER ALT, K' or 'SUPER+ALT+K' -> (mask, key)."""
    text = (text or "").strip()
    if "," in text:
        mods, key = text.split(",", 1)
        return parse_mods(mods), key.strip()
    toks = [t for t in re.split(r"[\s+]+", text) if t]
    if not toks:
        raise ValueError("empty key combo")
    key = toks[-1]
    return parse_mods(" ".join(toks[:-1])), key


# ---------------------------------------------------------------- config scanning

BIND_RE = re.compile(r"^\s*(bind[a-z]*)\s*=\s*(.*)$")
UNBIND_RE = re.compile(r"^\s*unbind\s*=\s*([^,]*),\s*(.*?)\s*$")
SOURCE_RE = re.compile(r"^\s*source\s*=\s*(.+?)\s*$")
VAR_RE = re.compile(r"^\s*\$([A-Za-z0-9_]+)\s*=\s*(.*?)\s*$")
SUBMAP_RE = re.compile(r"^\s*submap\s*=\s*(\S+)")
DESC_RE = re.compile(r"#\s*@desc:\s*(?:([^|]+?)\s*\|\s*)?(.+?)\s*$")


def split_comment(line: str) -> tuple[str, str]:
    """Hyprland comments start at '#'; '##' is a literal '#'."""
    out, i = [], 0
    while i < len(line):
        c = line[i]
        if c == "#":
            if i + 1 < len(line) and line[i + 1] == "#":
                out.append("#")
                i += 2
                continue
            return "".join(out), line[i:]
        out.append(c)
        i += 1
    return "".join(out), ""


def expand_path(p: str, base: Path, variables: dict) -> list[Path]:
    p = expand_vars(p.strip(), variables)
    p = p.replace("$HOME", str(home()))
    if p.startswith("~"):
        p = str(home()) + p[1:]
    if not os.path.isabs(p):
        p = str(base / p)
    hits = sorted(glob.glob(p)) if any(ch in p for ch in "*?[") else [p]
    return [Path(h) for h in hits]


def scan_config(root: Path | None = None) -> dict:
    """Follow `source =` lines from hyprland.conf in order.

    Returns {"files": [path...], "binds": [entry...], "unbinds": [...], "vars": {...}}.
    Each bind entry: flags, mods (mask), key, dispatcher, arg, desc, category, file, line,
    order (global position), submap, active (False once a later unbind removed it).
    """
    root = root or hypr_conf()
    files: list[str] = []
    binds: list[dict] = []
    unbinds: list[dict] = []
    variables: dict = {}
    seen: set = set()
    counter = [0]
    submap = [""]

    def walk(path: Path, depth: int) -> None:
        if depth > 12:
            return
        try:
            real = str(path.resolve())
        except OSError:
            real = str(path)
        if real in seen or not path.is_file():
            return
        seen.add(real)
        files.append(str(path))
        try:
            lines = path.read_text(errors="ignore").splitlines()
        except OSError:
            return
        for no, raw in enumerate(lines, 1):
            body, comment = split_comment(raw)
            if not body.strip():
                continue
            m = VAR_RE.match(body)
            if m:
                variables[m.group(1)] = m.group(2)
                continue
            m = SOURCE_RE.match(body)
            if m:
                for sub in expand_path(m.group(1), path.parent, variables):
                    walk(sub, depth + 1)
                continue
            m = SUBMAP_RE.match(body)
            if m:
                submap[0] = "" if m.group(1) == "reset" else m.group(1)
                continue
            m = UNBIND_RE.match(body)
            if m:
                mask = parse_mods(m.group(1), variables)
                key = expand_vars(m.group(2), variables).strip()
                counter[0] += 1
                unbinds.append({"mods": mask, "key": key, "file": str(path), "line": no, "order": counter[0]})
                for b in binds:
                    if b["active"] and b["mods"] == mask and norm_key(b["key"]) == norm_key(key):
                        b["active"] = False
                continue
            m = BIND_RE.match(body)
            if not m:
                continue
            kind, rest = m.group(1), m.group(2)
            flags = kind[4:]
            parts = [p.strip() for p in rest.split(",")]
            if len(parts) < 2:
                continue
            has_d = "d" in flags
            mods_txt, key = parts[0], expand_vars(parts[1], variables).strip()
            idx = 2
            ddesc = ""
            if has_d:
                ddesc = parts[2] if len(parts) > 2 else ""
                idx = 3
            dispatcher = parts[idx].strip() if len(parts) > idx else ""
            arg = ", ".join(parts[idx + 1:]) if len(parts) > idx + 1 else ""
            category, desc = "", ddesc
            dm = DESC_RE.search(comment) if comment else None
            if dm:
                category = (dm.group(1) or "").strip()
                desc = dm.group(2).strip()
            counter[0] += 1
            binds.append({
                "flags": flags, "mods": parse_mods(mods_txt, variables), "key": key,
                "dispatcher": dispatcher, "arg": norm_arg(expand_vars(arg, variables)),
                "desc": desc, "category": category, "file": str(path), "line": no,
                "order": counter[0], "submap": submap[0], "active": True,
            })
        submap[0] = ""

    walk(root, 0)
    # Nothing sourced (no user hyprland.conf): fall back to the packaged catalogue + user.conf
    if not files:
        for f in (Path(SYSTEM_DIR) / "bindings.conf", config_home() / "hypr" / "user.conf"):
            walk(f, 1)
    return {"files": files, "binds": binds, "unbinds": unbinds, "vars": variables}


# ---------------------------------------------------------------- live binds

class HyprError(RuntimeError):
    pass


def hyprctl(*args: str, timeout: float = 5.0) -> str:
    try:
        r = subprocess.run([hyprctl_bin(), *args], capture_output=True, text=True, timeout=timeout)
    except (OSError, subprocess.TimeoutExpired) as e:
        raise HyprError(str(e)) from e
    if r.returncode != 0:
        raise HyprError((r.stderr or r.stdout).strip() or f"hyprctl {' '.join(args)} failed")
    return r.stdout


def live_binds() -> list[dict] | None:
    """`hyprctl binds -j`, or None when Hyprland can't be asked."""
    try:
        data = json.loads(hyprctl("binds", "-j"))
    except (HyprError, ValueError):
        return None
    return data if isinstance(data, list) else None


def flags_of(b: dict) -> str:
    f = ""
    if b.get("locked"):
        f += "l"
    if b.get("release"):
        f += "r"
    if b.get("repeat"):
        f += "e"
    if b.get("non_consuming"):
        f += "n"
    if b.get("mouse"):
        f += "m"
    if b.get("has_description"):
        f += "d"
    return f


def canon_flags(f: str) -> str:
    return "".join(sorted(set(f or "")))


# ---------------------------------------------------------------- plain words

CATEGORY_MAP = {
    "core": "System", "security": "System", "updates": "System", "dev": "Apps", "apps": "Apps",
    "windows": "Windows", "navigation": "Windows", "workspaces": "Workspaces",
    "ai": "AI & Computer use", "obuntu voice": "Voice", "ai dictation": "Voice", "voice": "Voice",
    "capture": "Capture", "panels": "Settings panels", "quick actions": "Tools & toggles",
    "desktop": "Desktop & notifications", "notifications": "Desktop & notifications",
    "hardware": "Hardware keys", "accessibility": "Accessibility",
}
CATEGORY_ORDER = ["Apps", "Windows", "Workspaces", "AI & Computer use", "Voice", "Capture",
                  "System", "Settings panels", "Tools & toggles", "Desktop & notifications",
                  "Accessibility", "Hardware keys", "Your shortcuts", "Other"]

DISPATCH_WORDS = {
    "killactive": "Close the window", "togglefloating": "Float / tile the window",
    "togglesplit": "Change split direction", "pin": "Pin the window on top",
    "fullscreen": "Fullscreen", "fullscreenstate": "Fullscreen inside the tile",
    "togglegroup": "Group windows as tabs", "changegroupactive": "Next tab in the group",
    "moveoutofgroup": "Take the window out of its group", "moveintogroup": "Move into a group",
    "cyclenext": "Next window", "movefocus": "Move focus", "swapwindow": "Swap windows",
    "resizeactive": "Resize the window", "movewindow": "Move the window",
    "resizewindow": "Resize the window", "togglespecialworkspace": "Show / hide a special workspace",
    "movecurrentworkspacetomonitor": "Move the workspace to another screen",
    "sendshortcut": "Send a key to the app", "exit": "Quit Hyprland", "submap": "Switch key mode",
}
DIR_WORDS = {"l": "left", "r": "right", "u": "up", "d": "down", "f": "forward", "b": "back"}

EXEC_WORDS = [
    (r"com\.openwhispr\.App\.ToggleVoiceAgent", "OpenWhispr: voice agent on / off", "Voice"),
    (r"com\.openwhispr\.App\.Toggle\b", "OpenWhispr: start / stop dictation", "Voice"),
    (r"set-volume .*%\+", "Volume up", "Hardware keys"),
    (r"set-volume .*%-", "Volume down", "Hardware keys"),
    (r"set-mute @DEFAULT_AUDIO_SINK@", "Mute / unmute sound", "Hardware keys"),
    (r"set-mute @DEFAULT_AUDIO_SOURCE@", "Mute / unmute the microphone", "Hardware keys"),
    (r"brightness up", "Screen brighter", "Hardware keys"),
    (r"brightness down", "Screen dimmer", "Hardware keys"),
    (r"kbd up", "Keyboard light brighter", "Hardware keys"),
    (r"kbd down", "Keyboard light dimmer", "Hardware keys"),
    (r"kbd toggle", "Keyboard light on / off", "Hardware keys"),
    (r"playerctl play-pause", "Play / pause", "Hardware keys"),
    (r"playerctl next", "Next track", "Hardware keys"),
    (r"playerctl previous", "Previous track", "Hardware keys"),
    (r"playerctl pause", "Pause", "Hardware keys"),
    (r"playerctl stop", "Stop playback", "Hardware keys"),
    (r"camera toggle", "Camera on / off", "Hardware keys"),
    (r"touchpad (on|off|toggle)", "Touchpad on / off", "Hardware keys"),
    (r"obuntu-lid close", "Lid closed", "Hardware keys"),
    (r"obuntu-lid open", "Lid opened", "Hardware keys"),
    (r"obuntu-dictate key-up", "Voice: release to stop talking", "Voice"),
    (r"obuntu-computer", "Computer use (Pilot)", "AI & Computer use"),
    (r"obuntu-ai\b", "Obuntu AI", "AI & Computer use"),
    (r"obuntu-(dictate|voice)", "Obuntu Voice", "Voice"),
    (r"obuntu-capture", "Screenshot / recording", "Capture"),
    (r"obuntu-launch|obuntu-menu apps", "Open an app", "Apps"),
]


def plain_words(dispatcher: str, arg: str) -> tuple[str, str]:
    """(description, category guess) for a bind with no @desc."""
    d, a = (dispatcher or "").lower(), arg or ""
    if d == "exec":
        for pat, words, cat in EXEC_WORDS:
            if re.search(pat, a):
                return words, cat
        cmd = a.split()[0] if a.split() else a
        return f"Run {os.path.basename(cmd)}" + (f" {' '.join(a.split()[1:3])}" if len(a.split()) > 1 else ""), "Other"
    if d == "mouse":
        return ("Drag to move the window" if "move" in a else "Drag to resize the window"), "Windows"
    if d.startswith("workspace"):
        return f"Go to workspace {a}", "Workspaces"
    if d.startswith("movetoworkspace"):
        return f"Move the window to workspace {a}" + (" (stay here)" if "silent" in d else ""), "Workspaces"
    words = DISPATCH_WORDS.get(d)
    if words:
        extra = DIR_WORDS.get(a.strip(), "") if a.strip() in DIR_WORDS else ""
        return (f"{words} {extra}".strip(), "Windows")
    return f"{dispatcher} {a}".strip(), "Other"


def source_label(path: str) -> tuple[str, str]:
    """(short label, kind) for the file a bind comes from."""
    if not path:
        return "", ""
    p = Path(path)
    if str(p).startswith(SYSTEM_DIR):
        return "Obuntu default", "default"
    if p.name == "obuntu-keys.conf":
        return "Changed by you", "override"
    if p.name == "user.conf":
        return "Your user.conf", "user"
    if "openwhispr" in p.name.lower():
        return "OpenWhispr", "app"
    return p.name, "other"


# ---------------------------------------------------------------- the merged list

def ident_of(b: dict) -> dict:
    return {"flags": canon_flags(b.get("flags", "")), "mods": mods_str(b["mods"]) if isinstance(b["mods"], int) else b["mods"],
            "key": b["key"], "dispatcher": b.get("dispatcher", ""), "arg": norm_arg(b.get("arg", ""))}


def ident_key(ident: dict) -> str:
    return "|".join([canon_flags(ident.get("flags", "")).replace("d", ""), str(parse_mods(ident["mods"])),
                     norm_key(ident["key"]), ident.get("dispatcher", "").lower(), norm_arg(ident.get("arg", ""))])


def bind_id(submap: str, mask: int, key: str, dispatcher: str, arg: str, release: bool) -> str:
    raw = f"{submap}|{mask}|{norm_key(key)}|{dispatcher.lower()}|{norm_arg(arg)}|{int(release)}"
    return hashlib.sha1(raw.encode()).hexdigest()[:10]


def _cfg_index(cfg: dict) -> tuple[dict, dict]:
    by_full: dict = {}
    by_combo: dict = {}
    for b in cfg["binds"]:
        if not b["active"]:
            continue
        combo = (b["submap"], b["mods"], norm_key(b["key"]))
        full = combo + (b["dispatcher"].lower(), norm_arg(b["arg"]), "r" in b["flags"])
        by_full.setdefault(full, []).append(b)
        by_combo.setdefault(combo, []).append(b)
    return by_full, by_combo


def editable_files(cfg: dict) -> tuple[set, int]:
    """Files whose binds obuntu-keys.conf can override (sourced before it), and its position."""
    files = cfg["files"]
    kc = str(keys_conf())
    pos = next((i for i, f in enumerate(files) if f == kc or Path(f).name == "obuntu-keys.conf"), -1)
    if pos < 0:
        return {f for f in files if f.startswith(SYSTEM_DIR)}, -1
    return set(files[:pos]), pos


def build_list(live: list | None = None, cfg: dict | None = None) -> dict:
    cfg = cfg or scan_config()
    if live is None:
        live = live_binds()
    is_live = live is not None
    by_full, by_combo = _cfg_index(cfg)
    editable, keys_pos = editable_files(cfg)
    state = load_state()

    if not is_live:
        # No Hyprland to ask: show what the config says
        live = [{"modmask": b["mods"], "key": b["key"], "dispatcher": b["dispatcher"], "arg": b["arg"],
                 "submap": b["submap"], "release": "r" in b["flags"], "mouse": "m" in b["flags"],
                 "locked": "l" in b["flags"], "repeat": "e" in b["flags"], "non_consuming": "n" in b["flags"],
                 "description": b["desc"] if "d" in b["flags"] else ""}
                for b in cfg["binds"] if b["active"]]

    rows = []
    for lb in live:
        mask = int(lb.get("modmask", 0))
        key = str(lb.get("key", ""))
        if not key and lb.get("keycode"):
            key = f"code:{lb['keycode']}"
        submap = lb.get("submap", "") or ""
        disp = lb.get("dispatcher", "")
        arg = norm_arg(lb.get("arg", ""))
        release = bool(lb.get("release"))
        combo = (submap, mask, norm_key(key))
        match = by_full.get(combo + (disp.lower(), arg, release))
        cb = match[-1] if match else None
        if cb is None:
            cands = by_combo.get(combo) or []
            cands = [c for c in cands if c["dispatcher"].lower() == disp.lower()] or cands
            cb = cands[-1] if len(cands) == 1 else None
        desc = (cb or {}).get("desc") or lb.get("description") or ""
        cat_raw = (cb or {}).get("category", "")
        words, guess = plain_words(disp, arg)
        category = CATEGORY_MAP.get(cat_raw.lower(), cat_raw) if cat_raw else guess
        if key.lower().startswith(("xf86", "switch:")) and not cat_raw:
            category = "Hardware keys"
        src_file = (cb or {}).get("file", "")
        if cb is not None and src_file == str(keys_conf()):
            # a default put back on its own keys by obuntu-keys.conf is still a default
            orig = [b for b in cfg["binds"] if not b["active"] and b["file"] in editable
                    and b["file"] != src_file and (b["submap"], b["mods"], norm_key(b["key"]),
                    b["dispatcher"].lower(), norm_arg(b["arg"])) == combo + (disp.lower(), arg)]
            if orig:
                src_file = orig[-1]["file"]
                if not cb.get("desc"):
                    desc = orig[-1]["desc"] or desc
        src, src_kind = source_label(src_file)
        if src_kind == "override" and not cat_raw:
            category = "Your shortcuts"
        mouse = bool(lb.get("mouse")) or norm_key(key).startswith("mouse")
        is_switch = norm_key(key).startswith("switch:")
        can_edit = (not mouse and not is_switch and not submap and not release
                    and (src_file == "" or src_file in editable or src_kind == "override"))
        why = ""
        if not can_edit:
            if mouse or is_switch:
                why = "Mouse and switch bindings can't be changed here."
            elif release:
                why = "Moves together with its key-press binding."
            elif submap:
                why = f"Part of the '{submap}' key mode."
            else:
                why = f"Set in {Path(src_file).name}; change it there (it is read after your changes)."
        rows.append({
            "id": bind_id(submap, mask, key, disp, arg, release),
            "mods": mods_str(mask), "modmask": mask, "key": key, "keys": keycaps(mask, key),
            "combo": combo_text(mask, key), "dispatcher": disp, "arg": arg,
            "desc": desc or words, "described": bool(desc), "what": f"{disp} {arg}".strip(),
            "category": category or "Other", "source": src, "source_kind": src_kind,
            "file": src_file, "line": (cb or {}).get("line", 0),
            "release": release, "mouse": mouse, "locked": bool(lb.get("locked")),
            "repeat": bool(lb.get("repeat")), "non_consuming": bool(lb.get("non_consuming")),
            "submap": submap, "editable": can_edit, "why_not": why,
            "changed": src_kind == "override", "conflict": False, "conflict_with": [],
        })

    groups = conflict_groups(rows)
    for g in groups:
        for r in g["rows"]:
            r["conflict"] = True
            r["conflict_with"] = [o["id"] for o in g["rows"] if o["id"] != r["id"]]

    rows.sort(key=lambda r: (CATEGORY_ORDER.index(r["category"]) if r["category"] in CATEGORY_ORDER else len(CATEGORY_ORDER),
                             r["category"], r["release"], r["mouse"]))
    return {
        "live": is_live, "rows": rows,
        "conflicts": [{"combo": g["combo"], "ids": [r["id"] for r in g["rows"]],
                       "descs": [r["desc"] for r in g["rows"]]} for g in groups],
        "categories": [c for c in CATEGORY_ORDER if any(r["category"] == c for r in rows)]
                      + sorted({r["category"] for r in rows} - set(CATEGORY_ORDER)),
        "keys_conf": str(keys_conf()), "keys_conf_sourced": keys_pos >= 0,
        "changes": len(state["overrides"]) + len(state["added"]),
    }


def conflict_groups(rows: list[dict]) -> list[dict]:
    """Two or more key-press binds on the same combo (both fire). A press + release pair
    (Alt+Space down / up) and non-consuming listeners are not clashes."""
    by: dict = {}
    for r in rows:
        if r["mouse"] or r["release"] or r["non_consuming"]:
            continue
        by.setdefault((r["submap"], r["modmask"], norm_key(r["key"])), []).append(r)
    out = []
    for (sub, mask, key), rs in by.items():
        if len(rs) > 1:
            out.append({"combo": combo_text(mask, rs[0]["key"]), "rows": rs})
    return out


def users_of(rows: list[dict], mask: int, key: str, exclude_id: str = "") -> list[dict]:
    return [r for r in rows if r["modmask"] == mask and norm_key(r["key"]) == norm_key(key)
            and not r["submap"] and not r["mouse"] and r["id"] != exclude_id]


# ---------------------------------------------------------------- state & rendering

def load_state() -> dict:
    try:
        st = json.loads(state_file().read_text())
    except (OSError, ValueError):
        st = {}
    if not isinstance(st, dict):
        st = {}
    st.setdefault("version", 1)
    st["overrides"] = [o for o in st.get("overrides", []) if isinstance(o, dict) and "orig" in o]
    st["added"] = [a for a in st.get("added", []) if isinstance(a, dict) and a.get("key")]
    return st


def default_binds(cfg: dict) -> list[dict]:
    """Binds from files read before obuntu-keys.conf, still active there (not unbound earlier)."""
    editable, _ = editable_files(cfg)
    kc = str(keys_conf())
    out = []
    for b in cfg["binds"]:
        if b["file"] == kc or b["file"] not in editable:
            continue
        # an unbind in a file read before obuntu-keys.conf removed it for good
        gone = any(u["file"] in editable and u["file"] != kc and u["order"] > b["order"]
                   and u["mods"] == b["mods"] and norm_key(u["key"]) == norm_key(b["key"])
                   for u in cfg["unbinds"])
        if not gone:
            out.append(b)
    return out


def bind_line(flags: str, mask: int, key: str, dispatcher: str, arg: str, category: str, desc: str) -> str:
    flags = canon_flags(flags).replace("d", "")
    line = f"bind{flags} = {mods_str(mask)}, {key}, {dispatcher}, {arg}".rstrip()
    if desc:
        safe = desc.replace("#", "").replace("\n", " ").strip()
        cat = (category or "Your shortcuts").replace("|", "/").replace("#", "").strip()
        line += f" # @desc: {cat} | {safe}"
    return line


def render(state: dict, cfg: dict) -> str:
    defaults = default_binds(cfg)
    ov = {ident_key(o["orig"]): o for o in state["overrides"]}
    touched: dict = {}                 # combo (mask, key lower) -> display key
    for b in defaults:
        if ident_key(ident_of(b)) in ov:
            touched[(b["mods"], norm_key(b["key"]))] = b["key"]
    lines = [
        "# Obuntu keyboard shortcuts you changed (Super+K > Change shortcut).",
        "# Written by obuntu-hotkeys: edits here are replaced. Put hand-written binds in user.conf,",
        "# which is read after this file and wins.",
        "",
    ]
    if touched:
        lines.append("# Free the key combos that changed")
        for (mask, _), key in sorted(touched.items(), key=lambda kv: (kv[0][0], kv[0][1])):
            lines.append(f"unbind = {mods_str(mask)}, {key}")
        lines.append("")
        kept = [b for b in defaults if (b["mods"], norm_key(b["key"])) in touched
                and ident_key(ident_of(b)) not in ov and not b["submap"]]
        if kept:
            lines.append("# Put back what still uses those combos")
            for b in kept:
                lines.append(bind_line(b["flags"], b["mods"], b["key"], b["dispatcher"], b["arg"], b["category"], b["desc"]))
            lines.append("")
    moved = []
    for b in defaults:
        o = ov.get(ident_key(ident_of(b)))
        if not o or o.get("disabled"):
            continue
        mask, key = parse_combo(o["to"])
        moved.append(bind_line(b["flags"], mask, key, b["dispatcher"], b["arg"], b["category"] or "", b["desc"] or plain_words(b["dispatcher"], b["arg"])[0]))
    if moved:
        lines.append("# Moved to new keys")
        lines.extend(moved)
        lines.append("")
    disabled = [o for o in state["overrides"] if o.get("disabled")]
    if disabled:
        lines.append("# Turned off: " + ", ".join(f"{o['orig']['mods']} {o['orig']['key']}".strip() for o in disabled))
        lines.append("")
    if state["added"]:
        lines.append("# Added by you")
        for a in state["added"]:
            mask = parse_mods(a.get("mods", ""))
            lines.append(bind_line("", mask, a["key"], a.get("dispatcher", "exec"), a.get("arg", ""),
                                   a.get("category", "Your shortcuts"), a.get("desc", "")))
        lines.append("")
    return "\n".join(lines)


def atomic_write(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(prefix=path.name + ".", dir=str(path.parent))
    try:
        with os.fdopen(fd, "w") as fh:
            fh.write(text)
        os.chmod(tmp, 0o644)
        os.replace(tmp, path)
    except BaseException:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise


def read_or_none(path: Path) -> str | None:
    try:
        return path.read_text()
    except OSError:
        return None


def restore(path: Path, old: str | None) -> None:
    if old is None:
        try:
            path.unlink()
        except OSError:
            pass
    else:
        atomic_write(path, old)


def config_errors() -> list[str]:
    try:
        out = hyprctl("configerrors", "-j")
        data = json.loads(out)
        errs = data if isinstance(data, list) else [str(data)]
    except ValueError:
        errs = out.splitlines()
    except HyprError:
        return []
    return [e.strip() for e in errs if isinstance(e, str) and e.strip()]


def apply_state(state: dict, cfg: dict | None = None, reload: bool = True) -> dict:
    """Write keys.json + obuntu-keys.conf, reload Hyprland, roll back on a new config error."""
    cfg = cfg or scan_config()
    conf, sfile = keys_conf(), state_file()
    old_conf, old_state = read_or_none(conf), read_or_none(sfile)
    new_text = render(state, cfg)
    before = config_errors() if reload else []
    atomic_write(sfile, json.dumps(state, indent=2) + "\n")
    atomic_write(conf, new_text)
    result = {"ok": True, "reloaded": False, "rolled_back": False, "errors": [],
              "sourced": editable_files(cfg)[1] >= 0}
    if not reload:
        return result
    try:
        hyprctl("reload")
        result["reloaded"] = True
    except HyprError as e:
        result["errors"] = [f"Could not reload Hyprland: {e}"]
        return result
    time.sleep(float(os.environ.get("OBUNTU_HOTKEYS_SETTLE", "0.3")))
    after = config_errors()
    new_errs = [e for e in after if e not in before]
    if new_errs:
        restore(conf, old_conf)
        restore(sfile, old_state)
        try:
            hyprctl("reload")
        except HyprError:
            pass
        result.update(ok=False, rolled_back=True, errors=new_errs)
    return result


# ---------------------------------------------------------------- operations

def prepare() -> None:
    """Make sure hyprland.conf reads obuntu-keys.conf (and that the file exists) before a change."""
    if not keys_conf().exists():
        atomic_write(keys_conf(), render(load_state(), {"files": [], "binds": [], "unbinds": []}))
    ensure_source_line()


class UserError(Exception):
    def __init__(self, msg: str, code: int = 2, extra: dict | None = None):
        super().__init__(msg)
        self.code = code
        self.extra = extra or {}


def find_row(data: dict, bid: str) -> dict:
    for r in data["rows"]:
        if r["id"] == bid:
            return r
    raise UserError(f"No shortcut with id {bid} (the list may have changed: reopen it)")


def companions(data: dict, row: dict) -> list[dict]:
    """The row plus its key-release partner on the same combo from the same file."""
    out = [row]
    for r in data["rows"]:
        if r is row or r["modmask"] != row["modmask"] or norm_key(r["key"]) != norm_key(row["key"]):
            continue
        if r["release"] and r["file"] == row["file"]:
            out.append(r)
    return out


def default_for(row: dict, cfg: dict, state: dict | None = None) -> dict | None:
    """The Obuntu default (config bind before obuntu-keys.conf) behind a row, if any.
    Several defaults can do the same thing on different keys (Print and Super+Shift+S both
    take a region screenshot), so prefer the one on the row's own keys, then the one an
    override moved to the row's keys, then a lone match."""
    same = [b for b in default_binds(cfg)
            if b["dispatcher"].lower() == row["dispatcher"].lower() and norm_arg(b["arg"]) == row["arg"]
            and ("r" in b["flags"]) == row["release"] and not b["submap"]]
    for b in same:
        if b["mods"] == row["modmask"] and norm_key(b["key"]) == norm_key(row["key"]):
            return b
    st = state if state is not None else load_state()
    for o in st["overrides"]:
        if o.get("disabled") or "to" not in o:
            continue
        mask, key = parse_combo(o["to"])
        if mask == row["modmask"] and norm_key(key) == norm_key(row["key"]):
            for b in same:
                if ident_key(ident_of(b)) == ident_key(o["orig"]):
                    return b
    return same[0] if len(same) == 1 else None


def _set_override(state: dict, ident: dict, entry: dict) -> None:
    k = ident_key(ident)
    state["overrides"] = [o for o in state["overrides"] if ident_key(o["orig"]) != k]
    if entry:
        state["overrides"].append(dict(entry, orig=ident))


def _added_index(state: dict, row: dict) -> int:
    for i, a in enumerate(state["added"]):
        if (parse_mods(a.get("mods", "")) == row["modmask"] and norm_key(a["key"]) == norm_key(row["key"])
                and a.get("dispatcher", "exec").lower() == row["dispatcher"].lower()
                and norm_arg(a.get("arg", "")) == row["arg"]):
            return i
    return -1


def _move(state: dict, cfg: dict, data: dict, row: dict, mask: int, key: str) -> None:
    """Point `row` (and its release partner) at mask+key in the state."""
    ai = _added_index(state, row)
    if ai >= 0:
        state["added"][ai]["mods"] = mods_str(mask)
        state["added"][ai]["key"] = key
        return
    for r in companions(data, row):
        d = default_for(r, cfg, state)
        if d is None:
            raise UserError(f"'{r['desc']}' isn't an Obuntu default, so it can't be moved from here.")
        ident = ident_of(d)
        if d["mods"] == mask and norm_key(d["key"]) == norm_key(key):
            _set_override(state, ident, {})          # back on its own keys: drop the override
        else:
            _set_override(state, ident, {"to": f"{mods_str(mask)}, {key}"})


def _disable(state: dict, cfg: dict, data: dict, row: dict) -> None:
    ai = _added_index(state, row)
    if ai >= 0:
        del state["added"][ai]
        return
    for r in companions(data, row):
        d = default_for(r, cfg, state)
        if d is None:
            raise UserError(f"'{r['desc']}' isn't an Obuntu default, so it can't be turned off from here.")
        _set_override(state, ident_of(d), {"disabled": True})


def validate_combo(mask: int, key: str) -> None:
    if not key or not re.fullmatch(r"[A-Za-z0-9_:+\-.]+", key):
        raise UserError(f"'{key}' isn't a key name Hyprland knows.")
    k = norm_key(key)
    if k in ("super_l", "super_r", "control_l", "control_r", "alt_l", "alt_r", "shift_l", "shift_r"):
        raise UserError("Add a normal key after the modifier keys.")
    plain_ok = k.startswith(("f", "xf86", "print", "code:", "pause", "scroll_lock", "menu", "insert")) and not (len(k) == 1)
    if mask == 0 and not plain_ok:
        raise UserError("Add a modifier (Super, Ctrl or Alt) so normal typing keeps working.")
    if mask == MOD_BITS["SHIFT"] and len(k) == 1:
        raise UserError("Shift on its own types capitals: add Super, Ctrl or Alt.")


def op_set(bid: str, to: str, on_conflict: str = "", reload: bool = True) -> dict:
    prepare()
    cfg = scan_config()
    data = build_list(cfg=cfg)
    row = find_row(data, bid)
    if not row["editable"]:
        raise UserError(row["why_not"] or "This shortcut can't be changed here.")
    mask, key = parse_combo(to)
    validate_combo(mask, key)
    if mask == row["modmask"] and norm_key(key) == norm_key(row["key"]):
        return {"ok": True, "unchanged": True}
    others = [r for r in users_of(data["rows"], mask, key) if r["id"] not in {c["id"] for c in companions(data, row)}]
    state = load_state()
    if others:
        if on_conflict not in ("swap", "replace"):
            raise UserError(f"{combo_text(mask, key)} is already used", 3, {
                "conflicts": [{"id": o["id"], "desc": o["desc"], "source": o["source"], "editable": o["editable"]} for o in others],
                "combo": combo_text(mask, key)})
        blocked = [o for o in others if not o["editable"] and not o["release"]]
        if blocked:
            raise UserError(f"{combo_text(mask, key)} is set in {Path(blocked[0]['file']).name or 'another file'}, "
                            f"which is read after your changes. Pick other keys, or edit that file.", 4)
        for o in others:
            if o["release"]:
                continue
            if on_conflict == "swap":
                _move(state, cfg, data, o, row["modmask"], row["key"])
            else:
                _disable(state, cfg, data, o)
    _move(state, cfg, data, row, mask, key)
    return apply_state(state, cfg, reload)


def op_disable(bid: str, reload: bool = True) -> dict:
    prepare()
    cfg = scan_config()
    data = build_list(cfg=cfg)
    row = find_row(data, bid)
    if not row["editable"]:
        raise UserError(row["why_not"] or "This shortcut can't be changed here.")
    state = load_state()
    _disable(state, cfg, data, row)
    return apply_state(state, cfg, reload)


def op_reset(bid: str = "", everything: bool = False, reload: bool = True) -> dict:
    cfg = scan_config()
    state = load_state()
    if everything:
        state["overrides"], state["added"] = [], []
        return apply_state(state, cfg, reload)
    data = build_list(cfg=cfg)
    row = find_row(data, bid)
    ai = _added_index(state, row)
    if ai >= 0:
        del state["added"][ai]
        return apply_state(state, cfg, reload)
    hit = False
    for r in companions(data, row):
        d = default_for(r, cfg, state)
        if d is not None:
            k = ident_key(ident_of(d))
            n = len(state["overrides"])
            state["overrides"] = [o for o in state["overrides"] if ident_key(o["orig"]) != k]
            hit = hit or len(state["overrides"]) != n
    if not hit:
        raise UserError("This shortcut already uses its default keys.")
    return apply_state(state, cfg, reload)


def op_reset_disabled(ident_key_str: str, reload: bool = True) -> dict:
    cfg = scan_config()
    state = load_state()
    n = len(state["overrides"])
    state["overrides"] = [o for o in state["overrides"] if ident_key(o["orig"]) != ident_key_str]
    if len(state["overrides"]) == n:
        raise UserError("Nothing to turn back on.")
    return apply_state(state, cfg, reload)


def op_add(to: str, dispatcher: str, arg: str, desc: str, category: str = "", on_conflict: str = "",
           reload: bool = True) -> dict:
    mask, key = parse_combo(to)
    validate_combo(mask, key)
    if not dispatcher or not re.fullmatch(r"[a-z]+", dispatcher):
        raise UserError("Pick an action for the new shortcut.")
    if "\n" in arg:
        raise UserError("The command must be on one line.")
    prepare()
    cfg = scan_config()
    data = build_list(cfg=cfg)
    state = load_state()
    others = users_of(data["rows"], mask, key)
    if others:
        if on_conflict != "replace":
            raise UserError(f"{combo_text(mask, key)} is already used", 3, {
                "conflicts": [{"id": o["id"], "desc": o["desc"], "source": o["source"], "editable": o["editable"]} for o in others],
                "combo": combo_text(mask, key)})
        blocked = [o for o in others if not o["editable"] and not o["release"]]
        if blocked:
            raise UserError(f"{combo_text(mask, key)} is set in {Path(blocked[0]['file']).name}, which is read after your changes.", 4)
        for o in others:
            if not o["release"]:
                _disable(state, cfg, data, o)
    state["added"].append({"mods": mods_str(mask), "key": key, "dispatcher": dispatcher, "arg": norm_arg(arg),
                           "desc": desc or plain_words(dispatcher, arg)[0], "category": category or "Your shortcuts"})
    return apply_state(state, cfg, reload)


def disabled_list() -> list[dict]:
    """Defaults that are turned off (they no longer appear in the live list)."""
    cfg = scan_config()
    state = load_state()
    out = []
    by = {ident_key(ident_of(b)): b for b in default_binds(cfg)}
    for o in state["overrides"]:
        if not o.get("disabled"):
            continue
        b = by.get(ident_key(o["orig"]))
        desc = (b or {}).get("desc") or plain_words(o["orig"].get("dispatcher", ""), o["orig"].get("arg", ""))[0]
        mask = parse_mods(o["orig"]["mods"])
        out.append({"ident": ident_key(o["orig"]), "desc": desc, "combo": combo_text(mask, o["orig"]["key"]),
                    "keys": keycaps(mask, o["orig"]["key"])})
    return out


# ---------------------------------------------------------------- action picker

AI_ACTIONS = [
    ("Computer use: Pilot panel", "exec", "obuntu-computer pilot panel", "AI & Computer use"),
    ("Ask AI / command / Pilot bar", "exec", "obuntu-ai overlay", "AI & Computer use"),
    ("AI Hub", "exec", "obuntu-ai panel", "AI & Computer use"),
    ("Obuntu AI threads", "exec", "obuntu-ai threads open", "AI & Computer use"),
    ("Explain the selected text", "exec", "obuntu-ai selection", "AI & Computer use"),
    ("Explain a screen region (vision / OCR)", "exec", "obuntu-ai vision", "AI & Computer use"),
    ("Voice: speak / stop", "exec", "obuntu-voice toggle", "Voice"),
    ("Screenshot a region", "exec", "obuntu-capture region", "Capture"),
    ("Screenshot the window", "exec", "obuntu-capture window", "Capture"),
    ("Start / stop screen recording", "exec", "obuntu-capture record", "Capture"),
    ("Keyboard shortcuts", "exec", "obuntu-hotkeys", "System"),
]


def actions() -> list[dict]:
    out = [{"label": l, "dispatcher": d, "arg": a, "category": c, "group": "AI & capture"} for l, d, a, c in AI_ACTIONS]
    try:
        menu = json.loads(Path(os.environ.get("OBUNTU_MENU_JSON", MENU_JSON)).read_text())
        seen = {a["arg"] for a in out}
        for mid, node in (menu.get("menus") or {}).items():
            title = re.sub(r"\.\.\.$|…$", "", node.get("title", mid))
            for it in node.get("items", []):
                if it.get("choices"):
                    for ch in it["choices"]:
                        act = ch.get("cmd", "")
                        if not act or act in seen or "\n" in act:
                            continue
                        seen.add(act)
                        out.append({"label": f"{it.get('label', '')}: {ch.get('label', act)}", "dispatcher": "exec", "arg": act,
                                    "category": "Your shortcuts", "group": f"Menu: {title}"})
                    continue
                act = it.get("action", "")
                if not act or act in seen or "\n" in act:
                    continue
                seen.add(act)
                out.append({"label": it.get("label", act), "dispatcher": "exec", "arg": act,
                            "category": "Your shortcuts", "group": f"Menu: {title}"})
    except (OSError, ValueError, AttributeError):
        pass
    apps = []
    dirs = [Path(d) / "applications" for d in
            [os.environ.get("XDG_DATA_HOME") or str(home() / ".local/share")] +
            (os.environ.get("XDG_DATA_DIRS") or "/usr/local/share:/usr/share").split(":")]
    seen_ids = set()
    for d in dirs:
        if not d.is_dir():
            continue
        for f in sorted(d.glob("*.desktop")):
            if f.name in seen_ids:
                continue
            seen_ids.add(f.name)
            name, nodisp = "", False
            try:
                for line in f.read_text(errors="ignore").splitlines():
                    if line.startswith("[") and line.strip() != "[Desktop Entry]":
                        break
                    if line.startswith("Name=") and not name:
                        name = line[5:].strip()
                    elif line.strip() in ("NoDisplay=true", "Hidden=true"):
                        nodisp = True
            except OSError:
                continue
            if name and not nodisp:
                # Ghostty via its (DBusActivatable) desktop entry never opens a window
                arg = "obuntu-launch terminal" if "ghostty" in f.stem.lower() else f"gtk-launch {f.stem}"
                apps.append({"label": f"Open {name}", "dispatcher": "exec", "arg": arg,
                             "category": "Apps", "group": "Apps"})
    apps.sort(key=lambda a: a["label"].lower())
    return out + apps


# ---------------------------------------------------------------- key capture guard

def runtime_dir() -> Path:
    base = os.environ.get("XDG_RUNTIME_DIR") or tempfile.gettempdir()
    return Path(base) / "obuntu"


def capture_token() -> Path:
    return runtime_dir() / "keys-capture.token"


def layer_open() -> bool | None:
    """Is the shortcuts panel's layer surface still mapped? None if Hyprland can't say."""
    try:
        data = json.loads(hyprctl("layers", "-j", timeout=2))
    except (HyprError, ValueError):
        return None
    def walk(o):
        if isinstance(o, dict):
            if o.get("namespace") == LAYER_NAMESPACE:
                return True
            return any(walk(v) for v in o.values())
        if isinstance(o, list):
            return any(walk(v) for v in o)
        return False
    return walk(data)


def capture_guard(timeout: float = 10.0, poll: float = 0.2, grace: float = 3.0) -> int:
    """Enter the empty key mode, then ALWAYS leave it: when the panel ends the capture
    (token removed), when the panel's surface goes away (closed or crashed), or after
    `timeout` seconds, whichever comes first. Runs detached from the shell, so a shell
    crash can't leave the keyboard in the empty mode. A panel that is still opening (the
    launcher's "Assign keyboard shortcut…" starts the capture as the panel appears) has no
    layer surface yet, so "gone" only counts once it was seen, or after `grace` seconds."""
    tok = capture_token()
    tok.parent.mkdir(parents=True, exist_ok=True)
    mine = f"{os.getpid()} {time.time()}"
    tok.write_text(mine)
    try:
        try:
            hyprctl("dispatch", "submap", CAPTURE_SUBMAP)
        except HyprError:
            return 1
        deadline = time.monotonic() + timeout
        misses = 0
        seen = False
        grace_end = time.monotonic() + grace
        while time.monotonic() < deadline:
            time.sleep(poll)
            if read_or_none(tok) != mine:
                break                                   # ended (or a newer capture took over)
            st = layer_open()
            if st:
                seen = True
            misses = misses + 1 if (st is False and (seen or time.monotonic() >= grace_end)) else 0
            if misses >= 2:
                break                                   # panel closed or the shell died
        return 0
    finally:
        try:
            hyprctl("dispatch", "submap", "reset")
        except HyprError:
            pass
        if read_or_none(tok) == mine:
            try:
                tok.unlink()
            except OSError:
                pass


def capture_end() -> int:
    try:
        capture_token().unlink()
    except OSError:
        pass
    try:
        hyprctl("dispatch", "submap", "reset")
    except HyprError:
        pass
    return 0


# ---------------------------------------------------------------- hyprland.conf source line

SOURCE_LINE = "source = ~/.config/hypr/obuntu-keys.conf"


def ensure_source_line(conf: Path | None = None) -> bool:
    """Add the obuntu-keys.conf source line after bindings.conf / before user.conf.
    Returns True when the file changed. Same logic as the migration."""
    conf = conf or hypr_conf()
    try:
        text = conf.read_text()
    except OSError:
        return False
    if "obuntu-keys.conf" in text:
        return False
    lines = text.splitlines()
    block = ["# Keyboard shortcuts you changed in Super+K (added by an Obuntu update)", SOURCE_LINE, ""]
    at = None
    for i, l in enumerate(lines):
        if re.match(r"^\s*source\s*=\s*~/\.config/hypr/user\.conf", l):
            at = i
            while at > 0 and (lines[at - 1].startswith("# User overrides") or lines[at - 1].strip() == ""):
                at -= 1
                if lines[at].startswith("# User overrides"):
                    break
            break
    if at is None:
        lines += [""] + block
    else:
        lines[at:at] = block
    shutil.copy2(conf, str(conf) + ".bak-" + time.strftime("%Y%m%d%H%M%S"))
    atomic_write(conf, "\n".join(lines) + "\n")
    return True


# ---------------------------------------------------------------- CLI

def plain(data: dict) -> str:
    out = []
    for r in data["rows"]:
        if r["release"]:
            continue
        flag = "  [clash]" if r["conflict"] else ""
        out.append(f"[{r['category'][:14]:14}] {r['combo'][:28]:28}  {r['desc']}{flag}")
    return "\n".join(out)


USAGE = """usage: obuntu-hotkeys [open | --plain | list --json | conflicts [--json] [--to COMBO]
                       | set ID --to COMBO [--swap|--replace] | disable ID | reset ID|--all
                       | enable IDENT | add --to COMBO --exec CMD [--desc TEXT] [--category C] [--replace]
                       | disabled --json | actions --json | capture-guard [--timeout S] | capture-end
                       | ensure-source]  [--no-reload]
COMBO is "SUPER ALT, K" (or "SUPER+ALT+K")."""


def _opt(args: list[str], name: str, default: str = "") -> str:
    if name in args:
        i = args.index(name)
        if i + 1 < len(args):
            v = args[i + 1]
            del args[i:i + 2]
            return v
        del args[i]
    return default


def _flag(args: list[str], name: str) -> bool:
    if name in args:
        args.remove(name)
        return True
    return False


def main(argv: list[str]) -> int:
    args = list(argv)
    if not args:
        print(USAGE)
        return 2
    cmd = args.pop(0)
    want_json = _flag(args, "--json")
    reload = not _flag(args, "--no-reload")
    try:
        if cmd in ("--plain", "plain"):
            print(plain(build_list()))
            return 0
        if cmd == "list":
            data = build_list()
            print(json.dumps(data) if want_json else plain(data))
            return 0
        if cmd == "conflicts":
            data = build_list()
            to = _opt(args, "--to")
            if to:
                mask, key = parse_combo(to)
                res = [{"id": r["id"], "desc": r["desc"], "source": r["source"], "editable": r["editable"]}
                       for r in users_of(data["rows"], mask, key) if not r["release"]]
            else:
                res = data["conflicts"]
            if want_json:
                print(json.dumps(res))
            else:
                for c in res:
                    print(f"{c['combo']}: " + " / ".join(c["descs"]) if "combo" in c else f"{c['desc']} ({c['source']})")
            return 1 if res else 0
        if cmd == "set":
            to = _opt(args, "--to")
            mode = "swap" if _flag(args, "--swap") else "replace" if _flag(args, "--replace") else ""
            if not args or not to:
                raise UserError("set needs an ID and --to COMBO")
            res = op_set(args[0], to, mode, reload)
        elif cmd == "disable":
            if not args:
                raise UserError("disable needs an ID")
            res = op_disable(args[0], reload)
        elif cmd == "reset":
            if _flag(args, "--all"):
                res = op_reset(everything=True, reload=reload)
            elif args:
                res = op_reset(args[0], reload=reload)
            else:
                raise UserError("reset needs an ID or --all")
        elif cmd == "enable":
            if not args:
                raise UserError("enable needs an IDENT from `disabled --json`")
            res = op_reset_disabled(args[0], reload)
        elif cmd == "add":
            to = _opt(args, "--to")
            exe = _opt(args, "--exec")
            disp = _opt(args, "--dispatcher", "exec" if exe else "")
            arg = exe or _opt(args, "--arg")
            res = op_add(to, disp, arg, _opt(args, "--desc"), _opt(args, "--category"),
                         "replace" if _flag(args, "--replace") else "", reload)
        elif cmd == "disabled":
            print(json.dumps(disabled_list()))
            return 0
        elif cmd == "actions":
            print(json.dumps(actions()))
            return 0
        elif cmd == "capture-guard":
            return capture_guard(float(_opt(args, "--timeout", "10")))
        elif cmd == "capture-end":
            return capture_end()
        elif cmd == "ensure-source":
            changed = ensure_source_line()
            print("added" if changed else "present")
            return 0
        else:
            print(USAGE, file=sys.stderr)
            return 2
    except UserError as e:
        out = dict({"ok": False, "error": str(e)}, **e.extra)
        print(json.dumps(out) if want_json else str(e), file=sys.stdout if want_json else sys.stderr)
        return e.code
    except ValueError as e:
        print(json.dumps({"ok": False, "error": str(e)}) if want_json else str(e))
        return 2
    print(json.dumps(res) if want_json else ("Done." if res.get("ok") else "Rolled back: " + "; ".join(res.get("errors", []))))
    return 0 if res.get("ok") else 5


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
