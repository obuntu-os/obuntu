"""Known fixes first. Rules look at the problem + its context and PROPOSE fixes; nothing runs until the
owner approves one (`apply(..., approved=True)`). Each fix says exactly what it will run, whether it can
be undone, and whether it needs the admin password (graphical prompt via pkexec). Nothing destructive:
caches are moved aside, not deleted; packages are reinstalled or downgraded one at a time; a whole-system
rollback is only ever offered, never run on its own."""
from __future__ import annotations

import os
import pathlib
import re
import shutil
import time
from typing import Any, Callable

from . import core

UNIT_RX = re.compile(r"[A-Za-z0-9@_.:\\-]{1,120}")
PKG_RX = re.compile(r"[a-z0-9][a-z0-9.+-]{0,80}")
VER_RX = re.compile(r"[A-Za-z0-9.+:~-]{1,80}")
CORRUPT_RX = re.compile(r"database disk image is malformed|(corrupt|damaged|invalid)[a-z ]{0,20}(cache|database|index|profile)|"
                        r"(cache|database|index)[a-z ]{0,30}(is |was |appears )?(corrupt|damaged|invalid|malformed)|"
                        r"shader cache.{0,30}(invalid|corrupt)|checksum mismatch.{0,20}cache")
MISSING_RX = re.compile(r"cannot open shared object file|symbol lookup error|undefined symbol|error while loading shared libraries|"
                        r"version `[^']+' not found|no such file or directory: '/usr/")
DISK_RX = re.compile(r"no space left on device|disk quota exceeded")
OOM_RX = re.compile(r"out of memory|oom-kill|cannot allocate memory|std::bad_alloc")
# crashed/failed component -> Obuntu's own restart action for it
# never offered as a one-click restart: restarting these can lock you out, cut the session or hurt the disk
NEVER_RESTART = re.compile(r"^(systemd-(cryptsetup|fsck|remount-fs|logind|udevd|journald|userdbd|homed)|dbus|display-manager|gdm|sddm|lightdm|"
                           r"getty@|serial-getty@|user@|user-runtime-dir@|polkit|init|multipathd|lvm2|cryptdisks|local-fs|zfs)")
RESTARTS = {"quickshell": "bar", "qs": "bar", "pipewire": "audio", "wireplumber": "audio", "pipewire-pulse": "audio",
            "networkmanager": "wifi", "bluetoothd": "bluetooth", "bluetooth": "bluetooth"}


def _fix(rule: str, title: str, why: str, steps: list[list[str]], *, root: bool = False, undo: dict | None = None,
         risk: str = "none", fid: str = "") -> dict[str, Any]:
    return {"id": fid or rule, "rule": rule, "title": title, "why": why, "steps": steps, "root": root,
            "reversible": bool(undo), "undo": undo, "risk": risk}


def describe(fix: dict[str, Any]) -> str:
    """The exact commands, as the owner reads them before approving."""
    return "\n".join(" ".join(_q(a) for a in s) for s in fix["steps"])


def _q(a: str) -> str:
    return a if re.fullmatch(r"[A-Za-z0-9_@%+=:,./~-]+", a) else "'" + a.replace("'", "'\\''") + "'"


# ---------------------------------------------------------------------------- rules

def rule_restart_unit(p, ctx, env):
    f = ctx["facts"]
    unit = f.get("unit") or ""
    if p.get("kind") not in ("unit", "crash") or not unit or not unit.endswith(".service") or not UNIT_RX.fullmatch(unit):
        return []
    st = f.get("unit_state") or {}
    if st.get("LoadState") in ("masked", "not-found") or unit.startswith("obuntu-doctor") or NEVER_RESTART.match(unit):
        return []
    user = f.get("scope") == "user"
    limit = (st.get("Result") == "start-limit-hit") or "start-limit-hit" in f.get("log_text", "")
    if user:
        steps = ([["systemctl", "--user", "reset-failed", unit]] if limit else []) + [["systemctl", "--user", "restart", unit]]
        return [_fix("restart-unit", f"Restart {core.friendly(unit)}", "The service stopped; starting it again often clears a one-off failure.", steps, fid="restart-unit")]
    steps = [["pkexec", "bash", "-c", 'systemctl reset-failed "$1"; systemctl restart "$1"', "_", unit]] if limit \
        else [["pkexec", "systemctl", "restart", unit]]
    return [_fix("restart-unit", f"Restart {core.friendly(unit)}", "The service stopped; starting it again often clears a one-off failure. Asks for your password.", steps, root=True, fid="restart-unit")]


def rule_restart_component(p, ctx, env):
    key = re.sub(r"\.service$", "", (p.get("subject") or "").lower()).lower()
    what = RESTARTS.get(key)
    if not what or p.get("kind") not in ("crash", "unit"):
        return []
    return [_fix("restart-component", f"Restart {what} (Obuntu's own restart)", f"{p.get('subject')} stopped; Obuntu can restart that part of the desktop.",
                 [["obuntu-restart", what]], root=what in ("wifi", "bluetooth"), fid="restart-component")]


def rule_clear_cache(p, ctx, env):
    if not CORRUPT_RX.search(ctx["facts"].get("log_text", "")):
        return []
    cache = env["home"] / ".cache"
    names = []
    for n in (p.get("subject"), (p.get("origin") or {}).get("component"), ctx["facts"].get("package")):
        n = re.sub(r"\.service$", "", n or "")
        if n and re.fullmatch(r"[A-Za-z0-9._+-]{2,60}", n) and n not in names:
            names += [n]
    out = []
    for n in names:
        src = cache / n
        if src.is_dir() and not src.is_symlink():
            dst = cache / f"{n}.obuntu-doctor-{int(env['now'])}"
            out.append(_fix("clear-cache", f"Set aside the cache of {n}", f"The log says its saved data is damaged. The folder ~/.cache/{n} is moved aside (not deleted), so {n} starts fresh and you can put it back.",
                            [["mv", "--", str(src), str(dst)]], undo={"type": "move", "from": str(dst), "to": str(src)}, fid="clear-cache"))
            break
    return out


def rule_reinstall_package(p, ctx, env):
    f = ctx["facts"]
    pkg = f.get("package") or ""
    if not pkg or not PKG_RX.fullmatch(pkg) or p.get("kind") not in ("crash", "unit", "error", "task"):
        return []
    bad = [ln for ln in env["runner"](["dpkg", "--verify", pkg]).splitlines() if ln.strip() and not re.match(r"^\S*\s+c\s", ln)]
    missing = MISSING_RX.search(f.get("log_text", ""))
    if not bad and not missing:
        return []
    why = ("Files of this package are missing or changed" if bad else "The log says a file or library it needs is missing") + f"; reinstalling {pkg} puts back the packaged files. Asks for your password."
    return [_fix("reinstall-package", f"Reinstall {pkg}", why, [["pkexec", "apt-get", "install", "--reinstall", "-y", "--", pkg]], root=True, risk="low", fid="reinstall-package")]


def rule_rollback_update(p, ctx, env):
    f = ctx["facts"]
    first = p.get("first_seen", 0)
    pkgs = {x for x in (f.get("package"), (p.get("origin") or {}).get("package")) if x}
    out = []
    for ch in f.get("recent_changes", []):
        if not (0 <= first - ch["ts"] <= 2 * 86400):
            continue
        for u in ch["upgraded"]:
            if u["pkg"] in pkgs and PKG_RX.fullmatch(u["pkg"]) and VER_RX.fullmatch(u["old"]) and VER_RX.fullmatch(u["new"]):
                avail = env["runner"](["apt-cache", "policy", u["pkg"]])
                if u["old"] in avail:
                    out.append(_fix("rollback-package", f"Go back to {u['pkg']} {u['old']}", f"It started after {u['pkg']} was updated on {ch['date'][:10]} ({u['old']} → {u['new']}). Goes back to the previous version; undo installs {u['new']} again. Asks for your password.",
                                    [["pkexec", "apt-get", "install", "--allow-downgrades", "-y", "--", f"{u['pkg']}={u['old']}"]], root=True,
                                    undo={"type": "apt", "pkg": u["pkg"], "version": u["new"]}, risk="low", fid=f"rollback-package-{u['pkg']}"))
        snaps = parse_snapshots(env["runner"](["obuntu-recovery", "os-list"]))
        before = [s for s in snaps if s["ts"] and s["ts"] < ch["ts"]]
        if before and ch["upgraded"]:
            s = max(before, key=lambda x: x["ts"])
            out.append(_fix("rollback-snapshot", f"Roll the whole system back to snapshot {s['id']}", f"System snapshot {s['id']} was taken before the update on {ch['date'][:10]}. A fresh snapshot of now is kept and a restart is needed: use this only if the problem is serious.",
                            [["pkexec", "/usr/local/bin/obuntu-recovery", "os-rollback", str(s["id"])]], root=True, risk="medium",
                            undo=None, fid="rollback-snapshot"))
        break
    return out


def parse_snapshots(text: str) -> list[dict[str, Any]]:
    out = []
    for ln in text.splitlines():
        cols = [c.strip() for c in ln.split("|")]
        if len(cols) < 4 or not cols[0].isdigit() or cols[0] == "0":
            continue
        ts = 0.0
        d = re.sub(r"\s+[A-Z]{2,5}$", "", cols[3])
        for fmt in ("%a %d %b %Y %I:%M:%S %p", "%a %d %b %Y %H:%M:%S", "%Y-%m-%d %H:%M:%S"):
            try:
                ts = time.mktime(time.strptime(d, fmt))
                break
            except ValueError:
                continue
        out.append({"id": int(cols[0]), "ts": ts, "type": cols[1], "desc": cols[6] if len(cols) > 6 else ""})
    return out


RULES: list[Callable] = [rule_restart_component, rule_restart_unit, rule_clear_cache, rule_reinstall_package, rule_rollback_update]


def advice(ctx: dict[str, Any]) -> list[str]:
    t = ctx["facts"].get("log_text", "")
    out = []
    if DISK_RX.search(t):
        out.append("The disk looks full. Free some space (Storage in the Obuntu menu), then try again.")
    if OOM_RX.search(t):
        out.append("It ran out of memory. Close other apps, or check Performance in the top bar to see what is using it.")
    return out


def propose(p: dict[str, Any], ctx: dict[str, Any], runner: Callable[[list[str]], str] = core._run,
            home: pathlib.Path | None = None, now: float | None = None) -> list[dict[str, Any]]:
    env = {"runner": runner, "home": home or pathlib.Path(os.path.expanduser("~")), "now": now or time.time()}
    fixes: list[dict[str, Any]] = []
    for rule in RULES:
        try:
            fixes += rule(p, ctx, env)
        except Exception:
            continue
    seen, uniq = set(), []
    for f in fixes:
        if f["id"] not in seen:
            seen.add(f["id"])
            uniq.append(f)
    return uniq


# ---------------------------------------------------------------------------- apply / undo

def apply(fix: dict[str, Any], *, approved: bool, runner: Callable[[list[str]], tuple[int, str]] | None = None) -> dict[str, Any]:
    """Run one fix. `approved` must be True: the CLI/UI sets it only after the owner has read describe(fix)."""
    if not approved:
        raise PermissionError("a fix runs only after the owner approves it")
    run = runner or _exec
    out, code = [], 0
    for step in fix["steps"]:
        code, text = run(step)
        out.append(text)
        if code != 0:
            break
    return {"ok": code == 0, "code": code, "output": "\n".join(out)[-1500:]}


def _exec(argv: list[str]) -> tuple[int, str]:
    import subprocess
    try:
        r = subprocess.run(argv, capture_output=True, text=True, timeout=600)
        return r.returncode, (r.stdout + r.stderr)
    except FileNotFoundError:
        return 127, f"{argv[0]}: not found"
    except subprocess.TimeoutExpired:
        return 124, "timed out"


def undo_steps(undo: dict[str, Any] | None) -> list[list[str]] | None:
    """The commands that put a fix back, rebuilt from its few typed fields (never a stored command line)."""
    if not undo:
        return None
    if undo.get("type") == "move" and all(isinstance(undo.get(k), str) for k in ("from", "to")):
        return [["mv", "-n", "--", undo["from"], undo["to"]]]
    if undo.get("type") == "apt" and PKG_RX.fullmatch(undo.get("pkg", "")) and VER_RX.fullmatch(undo.get("version", "")):
        return [["pkexec", "apt-get", "install", "--allow-downgrades", "-y", "--", f"{undo['pkg']}={undo['version']}"]]
    return None


def verify(fix: dict[str, Any], ctx: dict[str, Any], runner: Callable[[list[str]], str] = core._run) -> bool | None:
    """Did it work? True/False for a unit restart (is it active now?), None when we cannot tell."""
    unit = ctx["facts"].get("unit")
    if fix["rule"] in ("restart-unit",) and unit and UNIT_RX.fullmatch(unit):
        scope = ["--user"] if ctx["facts"].get("scope") == "user" else []
        return runner(["systemctl"] + scope + ["is-active", unit]).strip() == "active"
    return None
