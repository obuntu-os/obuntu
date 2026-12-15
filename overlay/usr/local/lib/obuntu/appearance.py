"""Shared helpers for Obuntu's appearance tools.

Used by obuntu-theme-set, obuntu-wallpaper, obuntu-font and obuntu-icons.
Your own picks (wallpaper, fonts, icon theme, window corners) live in
~/.config/obuntu/appearance.json, separate from the theme, so switching theme
keeps them. A missing key means "use the default / the theme's".
"""
import json
import os
import pathlib
import re
import shutil
import subprocess

HOME = pathlib.Path.home()
CFG = pathlib.Path(os.environ.get("XDG_CONFIG_HOME") or str(HOME / ".config"))
OB_CFG = CFG / "obuntu"
PREFS = OB_CFG / "appearance.json"
EXTRAS = OB_CFG / "theme-extras.json"
CURRENT_DIR = OB_CFG / "current"
STATE_DIR = pathlib.Path(os.environ.get("XDG_STATE_HOME") or str(HOME / ".local/state")) / "obuntu"
CORNERS_CONF = OB_CFG / "corners.conf"
IMAGE_EXTS = (".png", ".jpg", ".jpeg", ".webp")

DEFAULT_UI_FONT = "Inter"
DEFAULT_UI_SIZE = 10
DEFAULT_MONO_FONT = "JetBrains Mono"
DEFAULT_MONO_SIZE = 11
DEFAULT_ICONS = "Adwaita"
CORNER_RADIUS = {"sharp": 0, "rounded": 14}
DEFAULT_RADIUS = 8          # hyprland.conf's decoration:rounding


def load_json(path: pathlib.Path) -> dict:
    try:
        d = json.loads(path.read_text())
        return d if isinstance(d, dict) else {}
    except Exception:
        return {}


def save_json(path: pathlib.Path, data: dict):
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name("." + path.name + ".tmp")
    tmp.write_text(json.dumps(data, indent=2) + "\n")
    tmp.replace(path)


def prefs() -> dict:
    return load_json(PREFS)


def save_prefs(**updates):
    """Update appearance.json; a value of None removes that key."""
    p = prefs()
    for k, v in updates.items():
        if v is None:
            p.pop(k, None)
        else:
            p[k] = v
    save_json(PREFS, p)
    return p


def set_ini(path: pathlib.Path, section: str | None, key: str, value: str | None):
    """Set (or with value=None remove) key=value in an INI-style file, keeping
    everything else (comments, includes, other keys) as it was. section=None
    means the lines before the first [section]."""
    try:
        lines = path.read_text().splitlines()
    except OSError:
        lines = []
    key_re = re.compile(rf"^\s*{re.escape(key)}\s*=")
    cur = None
    start = 0 if section is None else -1   # index after which the section begins
    end = None                             # first line of the next section
    hit = None
    for i, ln in enumerate(lines):
        s = ln.strip()
        if s.startswith("[") and s.endswith("]"):
            if cur == section and end is None and start >= 0:
                end = i
            cur = s[1:-1]
            if cur == section:
                start = i + 1
                end = None
            continue
        if cur == section and key_re.match(ln) and hit is None:
            hit = i
    if hit is not None:
        if value is None:
            del lines[hit]
        else:
            lines[hit] = f"{key}={value}"
    elif value is not None:
        if start < 0:                      # section missing: append it
            if lines and lines[-1].strip():
                lines.append("")
            lines += [f"[{section}]", f"{key}={value}"]
        else:
            if end is None:
                end = len(lines) if section is not None else next(
                    (i for i, ln in enumerate(lines) if ln.strip().startswith("[")), len(lines))
            # insert after the section's last non-blank line
            j = end
            while j > start and not lines[j - 1].strip():
                j -= 1
            lines.insert(j, f"{key}={value}")
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("\n".join(lines) + "\n")


def gtk_set(key: str, value: str):
    for ver in ("gtk-3.0", "gtk-4.0"):
        set_ini(CFG / ver / "settings.ini", "Settings", key, value)


def gsettings(schema: str, key: str, value: str):
    if shutil.which("gsettings"):
        subprocess.run(["gsettings", "set", schema, key, value],
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)


def qt6ct_set(key: str, value: str | None):
    """[Appearance] key in qt6ct.conf, only when qt6ct is installed."""
    if not shutil.which("qt6ct"):
        return False
    set_ini(CFG / "qt6ct/qt6ct.conf", "Appearance", key, value)
    return True


def quiet(*cmd: str):
    try:
        subprocess.run(list(cmd), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False, timeout=20)
    except (OSError, subprocess.TimeoutExpired):
        pass


def notify(title: str, body: str = ""):
    if shutil.which("notify-send") and os.environ.get("WAYLAND_DISPLAY"):
        quiet("notify-send", "-a", "Obuntu", title, body)


def apt_status(pkgs: list[str]) -> dict:
    """{pkg: "installed" | "available" | "missing"} without root."""
    out = {p: "missing" for p in pkgs}
    try:
        r = subprocess.run(["dpkg-query", "-W", "-f", "${Package}\t${db:Status-Abbrev}\n", *pkgs],
                           capture_output=True, text=True, timeout=20)
        for ln in r.stdout.splitlines():
            name, _, st = ln.partition("\t")
            if st.startswith("ii"):
                out[name] = "installed"
        rest = [p for p in pkgs if out[p] != "installed"]
        if rest:
            r = subprocess.run(["apt-cache", "policy", *rest], capture_output=True, text=True, timeout=30)
            cur = None
            for ln in r.stdout.splitlines():
                if ln and not ln.startswith(" ") and ln.endswith(":"):
                    cur = ln[:-1]
                elif cur in out and ln.strip().startswith("Candidate:") and "(none)" not in ln:
                    out[cur] = "available"
    except (OSError, subprocess.TimeoutExpired):
        pass
    return out


def apt_install(title: str, pkgs: list[str], after: str = ""):
    """Install packages with progress in the top-bar panel (password asked graphically)."""
    cmd = "pkexec apt-get install -y " + " ".join(pkgs)
    if after:
        cmd += " && " + after
    cmd += " && echo && echo 'Done. Reopen Appearance to pick it.'"
    os.execvp("obuntu-task", ["obuntu-task", title, cmd])
