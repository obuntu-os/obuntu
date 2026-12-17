"""Is a problem in Obuntu's own code, or in something else? Decided from paths, units and packages."""
from __future__ import annotations

import os
import re
import subprocess
from typing import Callable

OBUNTU_PREFIXES = ("/usr/local/bin/obuntu-", "/usr/local/lib/obuntu/", "/usr/share/obuntu/", "/etc/obuntu/",
                   "/usr/lib/obuntu/", "/etc/systemd/user/obuntu-", "/etc/systemd/system/obuntu-")
OBUNTU_UNIT_RX = re.compile(r"^obuntu[-_.@]")
OBUNTU_PKG_RX = re.compile(r"^obuntu-[a-z0-9.+-]+$")


def _run(argv: list[str], timeout: int = 4) -> str:
    try:
        r = subprocess.run(argv, capture_output=True, text=True, timeout=timeout)
        return r.stdout if r.returncode == 0 else ""
    except Exception:
        return ""


def package_of(path: str, runner: Callable[[list[str]], str] = _run) -> str:
    """The deb that owns this file ('' for none: AppImage, Flatpak, a script the user made)."""
    if not path or not path.startswith("/"):
        return ""
    out = runner(["dpkg", "-S", path]).strip()
    m = re.match(r"^([a-z0-9][a-z0-9.+-]*)(?::[a-z0-9]+)?: ", out)
    return m.group(1) if m else ""


def obuntu_path(p: str) -> bool:
    return any(p.startswith(x) for x in OBUNTU_PREFIXES)


def classify(*, exe: str = "", cmdline: str = "", unit: str = "", component: str = "", fragment: str = "",
             runner: Callable[[list[str]], str] = _run) -> dict:
    """{origin: 'obuntu'|'third-party', component, path, package}. Obuntu = anything that runs from
    Obuntu's own folders (also a Python/shell script run by python3/bash), an obuntu-* unit or package."""
    args = [a for a in re.split(r"\s+", cmdline or "") if a]
    cand = [exe] + args[:6] + [fragment]
    own = next((c for c in cand if c and obuntu_path(c)), "")
    comp = os.path.basename(component or "").strip()
    unit_name = (unit or "").strip()
    pkg = ""
    if not own and exe and not exe.startswith("/tmp/"):
        pkg = package_of(exe, runner)
    if own:
        origin, path = "obuntu", own
        pkg = package_of(own, runner) or "obuntu-core"
    elif OBUNTU_UNIT_RX.match(unit_name) or OBUNTU_UNIT_RX.match(comp):
        origin, path = "obuntu", fragment or exe
    elif OBUNTU_PKG_RX.match(pkg or ""):
        origin, path = "obuntu", exe
    else:
        origin, path = "third-party", exe or fragment
    name = comp or (os.path.basename(own) if own else "") or unit_name or os.path.basename(exe)
    return {"origin": origin, "component": name, "path": path, "package": pkg}


def repo_path(path: str) -> str:
    """Where a file lives in the obuntu-os/obuntu repository ('' when it is not one of ours):
    /usr/local/bin/x -> overlay/usr/local/bin/x."""
    for pre in OBUNTU_PREFIXES:
        if path.startswith(pre):
            return "overlay" + path
    return ""
