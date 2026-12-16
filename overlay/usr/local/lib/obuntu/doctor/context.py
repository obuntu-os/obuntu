"""The redacted context pack for one problem: what the rules look at and what a local AI (or a developer)
reads. Every section is redacted and size-capped; nothing here is sent anywhere."""
from __future__ import annotations

import pathlib
import re
import time
from typing import Any, Callable

from . import core
from .redact import cap, redact

CAP_TOTAL = 9000
APT_HISTORY = pathlib.Path("/var/log/apt/history.log")
RELEASE = pathlib.Path("/etc/obuntu/release")
RECENT_DAYS = 3


def _kv(text: str) -> dict[str, str]:
    out = {}
    for ln in text.splitlines():
        if "=" in ln:
            k, v = ln.split("=", 1)
            out[k.strip()] = v.strip()
    return out


def backtrace(pid: str, runner: Callable[[list[str]], str] = core._run) -> str:
    """The signal and the top frames of the crashing thread, from coredumpctl ('' when not kept)."""
    if not re.fullmatch(r"\d{1,9}", pid or ""):
        return ""
    txt = runner(["coredumpctl", "info", pid, "--no-pager"])
    keep, frames, in_trace = [], 0, False
    for ln in (txt or "").splitlines():
        s = ln.strip()
        if s.startswith(("Signal:", "Command Line:", "Executable:")):
            keep.append(s)
        elif s.startswith("Stack trace of thread"):
            if frames:
                break
            in_trace = True
            keep.append(s)
        elif in_trace and re.match(r"#\d+", s):
            if frames < 14:
                keep.append(s)
            frames += 1
    return "\n".join(keep)


def recent_changes(history: pathlib.Path = APT_HISTORY, now: float | None = None, days: int = RECENT_DAYS) -> list[dict[str, Any]]:
    """apt runs of the last days: [{date, command, installed:[..], upgraded:[{pkg,old,new}], removed:[..]}]."""
    now = now or time.time()
    try:
        text = history.read_text(errors="replace")
    except OSError:
        return []
    out = []
    for block in text.split("\n\n"):
        f = dict(ln.split(": ", 1) for ln in block.strip().splitlines() if ": " in ln)
        m = re.match(r"(\d{4})-(\d\d)-(\d\d)\s+(\d\d):(\d\d):(\d\d)", f.get("Start-Date", ""))
        if not m:
            continue
        ts = time.mktime(tuple(int(x) for x in m.groups()) + (0, 0, -1))
        if now - ts > days * 86400 or ts > now + 3600:
            continue
        up = [{"pkg": it[0].split(":")[0], "old": it[1], "new": it[2]}
              for it in re.findall(r"([A-Za-z0-9.+:-]+) \(([^,()]+), ([^,()]+)\)", f.get("Upgrade", ""))]
        out.append({"ts": ts, "date": f["Start-Date"], "command": f.get("Commandline", ""), "upgraded": up,
                    "installed": re.findall(r"([A-Za-z0-9.+-]+)(?::\w+)? \(", f.get("Install", ""))[:8],
                    "removed": re.findall(r"([A-Za-z0-9.+-]+)(?::\w+)? \(", f.get("Remove", ""))[:8]})
    return out


def versions(package: str, runner: Callable[[list[str]], str] = core._run, release: pathlib.Path = RELEASE) -> dict[str, str]:
    rel = {}
    try:
        for ln in release.read_text().splitlines():
            m = re.match(r'(\w+)="?([^"#]*)"?', ln)
            if m:
                rel[m.group(1)] = m.group(2).strip()
    except OSError:
        pass
    v = {"Obuntu": rel.get("OBUNTU_VERSION", "unknown"), "Base": rel.get("OBUNTU_BASE_OS", "Ubuntu"),
         "Kernel": runner(["uname", "-r"]).strip() or "unknown"}
    if package and re.fullmatch(r"[a-z0-9][a-z0-9.+-]*", package):
        pv = runner(["dpkg-query", "-W", "-f=${Version}", package]).strip()
        if pv:
            v[f"Package {package}"] = pv
    return v


def build_context(p: dict[str, Any], runner: Callable[[list[str]], str] = core._run, *, history: pathlib.Path = APT_HISTORY,
                  release: pathlib.Path = RELEASE, now: float | None = None) -> dict[str, Any]:
    """{sections:[{name,text}], facts:{...}} for problem p (facts feed the fix rules)."""
    ev = p.get("evidence") or {}
    org = p.get("origin") or {}
    unit, scope = p.get("unit") or ev.get("unit", ""), ev.get("scope", "system")
    facts: dict[str, Any] = {"kind": p.get("kind"), "unit": unit, "scope": scope, "origin": org.get("origin"),
                             "package": org.get("package", ""), "subject": p.get("subject", ""),
                             "signal": ev.get("signal", ""), "executable": ev.get("executable", "")}
    secs: list[tuple[str, str]] = []
    secs.append(("Problem", f"{p.get('title','')}\nkind: {p.get('kind')}  seen {p.get('count', 1)}x"
                 f"{'  (came back after a fix)' if p.get('regressed') else ''}\n"
                 f"belongs to: {'Obuntu itself' if org.get('origin') == 'obuntu' else 'another program'}"
                 f" ({org.get('component') or p.get('subject')}{', package ' + org['package'] if org.get('package') else ''})"))
    secs.append(("What was recorded", "\n".join(f"{k}: {v}" for k, v in ev.items() if k != "log" and v)))
    bt = backtrace(ev.get("pid", ""), runner) if p.get("kind") == "crash" else ""
    if bt:
        secs.append(("Backtrace (top frames)", bt))
    log = ev.get("log", "")
    if unit and re.fullmatch(r"[A-Za-z0-9@_.:\\-]{1,120}", unit):
        st = _kv(runner(["systemctl"] + (["--user"] if scope == "user" else []) +
                        ["show", unit, "-p", "ActiveState,SubState,Result,ExecMainStatus,NRestarts,LoadState,UnitFileState"]))
        facts["unit_state"] = st
        if st:
            secs.append(("Service state", "\n".join(f"{k}: {v}" for k, v in st.items())))
        log = core.unit_log(unit, scope, runner) or log
    elif p.get("kind") == "crash" and p.get("subject"):
        comm = re.sub(r"[^A-Za-z0-9._+-]", "", p["subject"])[:60]
        if comm:
            log = runner(["journalctl", "-t", comm, "-n", "25", "--no-pager", "-o", "short", "--since", "30 min ago"]) or log
    if log:
        secs.append(("Recent log", cap(log, 30, 2600)))
    facts["log_text"] = (log + "\n" + bt + "\n" + ev.get("message", "")).lower()
    ch = recent_changes(history, now)
    facts["recent_changes"] = ch
    if ch:
        secs.append((f"Recent changes (last {RECENT_DAYS} days)", "\n".join(
            f"{c['date']}: {c['command'][:70]}" + (f"; upgraded {', '.join(u['pkg'] for u in c['upgraded'][:6])}" if c["upgraded"] else "")
            + (f"; installed {', '.join(c['installed'][:5])}" if c["installed"] else "") for c in ch[-5:])))
    v = versions(facts["package"], runner, release)
    facts["versions"] = v
    secs.append(("Versions", "\n".join(f"{k}: {x}" for k, x in v.items())))
    sections = [{"name": n, "text": redact(t).strip()} for n, t in secs if t and t.strip()]
    while sum(len(s["text"]) for s in sections) > CAP_TOTAL:
        big = max(sections, key=lambda s: len(s["text"]))
        big["text"] = "…" + big["text"][-max(200, len(big["text"]) // 2):]
    return {"sections": sections, "facts": facts}


def render(ctx: dict[str, Any]) -> str:
    return "\n\n".join(f"## {s['name']}\n{s['text']}" for s in ctx["sections"])
