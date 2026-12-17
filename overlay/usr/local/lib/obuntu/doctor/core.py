"""Events in, problems out: turn a journal entry / error notification / failed task into one redacted
problem record, group repeats, and decide whether to show the ONE calm notification."""
from __future__ import annotations

import os
import re
import subprocess
import time
from typing import Any, Callable

from . import classify as cl
from .redact import cap, redact
from .store import Store, fingerprint, load_config

MSG_COREDUMP = "fc2e22bc6ee647b6b90729ab34a250b1"
MSG_UNIT_FAILURE = "d9b373ed55a64feb8242e02dbe79a49c"
JOURNAL_MATCH = ["MESSAGE_ID=" + MSG_COREDUMP, "+", "MESSAGE_ID=" + MSG_UNIT_FAILURE]
IGNORED_UNITS = re.compile(r"^(systemd-coredump@|user-runtime-dir@|user@\d+|session-|getty@|app-.*\.scope|run-)")
IGNORED_SIGNALS = {"SIGQUIT", "SIGTERM", "SIGINT", "SIGHUP"}
NOTIFY_WINDOW = 600
FOLD_SECONDS = 120
NOTIFY_MAX = 2          # at most this many pop-ups per 10 minutes, then one summary


def _run(argv: list[str], timeout: int = 5) -> str:
    try:
        r = subprocess.run(argv, capture_output=True, text=True, timeout=timeout)
        return r.stdout or ""        # stdout even on a non-zero exit (dpkg --verify, systemctl is-active)
    except Exception:
        return ""


def coredump_available() -> bool:
    """True when systemd-coredump is installed, i.e. a real MSG_COREDUMP entry will follow a crashed unit."""
    return any(os.path.exists(p) for p in ("/usr/lib/systemd/systemd-coredump", "/lib/systemd/systemd-coredump"))


def friendly(name: str) -> str:
    n = re.sub(r"\.service$", "", name or "")
    return n or "a program"


def make_event(kind: str, subject: str, title: str, *, source: str, unit: str = "", exe: str = "", cmdline: str = "",
               component: str = "", fragment: str = "", extra_fp: str = "", evidence: dict[str, Any] | None = None,
               quiet: bool = False, runner: Callable[[list[str]], str] = _run) -> dict[str, Any]:
    org = cl.classify(exe=exe, cmdline=cmdline, unit=unit, component=component or subject, fragment=fragment, runner=runner)
    org = {k: (redact(v) if isinstance(v, str) else v) for k, v in org.items()}      # e.g. the path of a unit file in the home folder
    ev = {k: redact(str(v)) for k, v in (evidence or {}).items() if v not in (None, "")}
    return {"fp": fingerprint(kind, subject, extra_fp), "kind": kind, "subject": subject, "unit": unit,
            "title": redact(title)[:120], "origin": org, "source": source, "evidence": ev, "quiet": quiet}


def event_from_journal(e: dict[str, str], uid: int | None = None, runner: Callable[[list[str]], str] = _run) -> dict[str, Any] | None:
    """One `journalctl -o json` line -> an event, or None when it is not a problem worth keeping."""
    uid = os.getuid() if uid is None else uid
    mid = e.get("MESSAGE_ID", "")
    if mid == MSG_COREDUMP:
        sig = e.get("COREDUMP_SIGNAL_NAME", "")
        cuid = e.get("COREDUMP_UID", e.get("_UID", ""))
        if sig in IGNORED_SIGNALS or not cuid.isdigit() or (int(cuid) != uid and int(cuid) >= 1000):
            return None
        exe = e.get("COREDUMP_EXE", "")
        comm = e.get("COREDUMP_COMM") or os.path.basename(exe)
        unit = e.get("COREDUMP_USER_UNIT") or e.get("COREDUMP_UNIT", "")
        return make_event("crash", comm, f"{comm} stopped unexpectedly", source="coredump", unit=unit, exe=exe,
                          cmdline=e.get("COREDUMP_CMDLINE", ""), extra_fp=sig, runner=runner, evidence={
            "program": comm, "executable": exe, "signal": sig, "pid": e.get("COREDUMP_PID", ""),
            "command line": e.get("COREDUMP_CMDLINE", ""), "unit": unit, "message": e.get("MESSAGE", ""),
            "time": e.get("__REALTIME_TIMESTAMP", "")})
    if mid == MSG_UNIT_FAILURE:
        user_unit = e.get("USER_UNIT", "")
        unit = user_unit or e.get("UNIT", "")
        if not unit or IGNORED_UNITS.match(unit):
            return None
        if user_unit and e.get("_UID", str(uid)) != str(uid):
            return None                       # another user's service
        result = e.get("UNIT_RESULT", "")
        scope = "user" if user_unit else "system"
        if result in ("core-dump", "signal") and not coredump_available():
            # No systemd-coredump on this system, so no coredump entry will ever arrive: the unit failure is
            # the only evidence of the crash. Record it as the crash it is (same shape as a coredump event).
            prog = friendly(unit)
            log = unit_log(unit, scope, runner)
            m = re.search(r"status=\d+/([A-Z0-9]+)", log)          # "code=dumped, status=11/SEGV"
            sig = ("SIG" + m.group(1)) if m else ""
            return make_event("crash", prog, f"{prog} stopped unexpectedly", source="journal", unit=unit,
                              component=unit, extra_fp=sig or result, runner=runner, evidence={
                "program": prog, "signal": sig, "unit": unit, "scope": scope, "result": result,
                "message": e.get("MESSAGE", ""), "log": cap(log, 25, 2400)})
        frag = runner(["systemctl"] + (["--user"] if user_unit else []) + ["show", "-p", "FragmentPath", "--value", unit]).strip()
        return make_event("unit", unit, f"{friendly(unit)} failed", source="journal", unit=unit, fragment=frag,
                          component=unit, extra_fp=result, runner=runner, evidence={
            "unit": unit, "scope": scope, "result": result, "message": e.get("MESSAGE", ""), "unit file": frag,
            "log": cap(unit_log(unit, scope, runner), 25, 2400)})
    return None


def unit_log(unit: str, scope: str, runner: Callable[[list[str]], str] = _run, lines: int = 25) -> str:
    if not re.fullmatch(r"[A-Za-z0-9@_.:\\-]{1,120}", unit or ""):
        return ""
    return runner(["journalctl"] + (["--user"] if scope == "user" else []) + ["-u", unit, "-n", str(lines), "--no-pager", "-o", "short"])


def event_from_notification(title: str, body: str = "", component: str = "", runner: Callable[[list[str]], str] = _run) -> dict[str, Any]:
    comp = os.path.basename(component or "") or "obuntu"
    ev = make_event("error", comp, title.strip() or "An error", source="notification", component=comp, extra_fp=title,
                    runner=runner, quiet=True, evidence={"message": f"{title}\n{body}".strip(), "program": comp})
    # an error that came from an obuntu_notify call is Obuntu's own unless it names another program
    if not ev["origin"]["path"] and comp.startswith("obuntu"):
        ev["origin"]["origin"] = "obuntu"
    return ev


def event_from_task(title: str, log: str = "", code: int | None = None) -> dict[str, Any]:
    ev = make_event("task", title, f"{title} failed", source="task", component="obuntu", extra_fp=title, quiet=True,
                    evidence={"task": title, "exit code": "" if code is None else code, "log": cap(log, 40, 3000)})
    ev["origin"]["origin"] = "obuntu"         # panel tasks are Obuntu's own actions
    return ev


class Notifier:
    """ONE calm pop-up per new problem, with Diagnose. Never more than NOTIFY_MAX per 10 minutes:
    the rest are folded into a single "N more problems" one."""

    def __init__(self, store: Store, spawn: Callable[[list[str]], Any] | None = None):
        self.store = store
        self.spawn = spawn or self._spawn

    @staticmethod
    def _spawn(argv: list[str]) -> None:
        subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)

    def notify(self, p: dict[str, Any], now: float | None = None) -> bool:
        now = now or time.time()
        recent = [t for t in (self.store.meta("notified", []) or []) if now - t < NOTIFY_WINDOW]
        if len(recent) >= NOTIFY_MAX:
            held = int(self.store.meta("held", 0) or 0) + 1
            self.store.set_meta("held", held)
            if held == 1 or held % 5 == 0:
                self._popup(f"{held} more problems found", "Open Problems to see them.", "")
                self.store.set_meta("notified", recent + [now])
            return False
        self.store.set_meta("notified", recent + [now])
        self.store.set_meta("held", 0)
        why = {"crash": "It crashed.", "unit": "A background service stopped working."}.get(p.get("kind"), "")
        self._popup(p["title"], (why + " Obuntu Doctor can look into it. Nothing changes until you approve.").strip(), p["id"])
        return True

    def _popup(self, title: str, body: str, pid: str) -> None:
        script = ('act="$(timeout 900 notify-send -a "Obuntu Doctor" -u normal -t 15000 -A default=Diagnose "$1" "$2" 2>/dev/null)" || exit 0; '
                  '[[ "$act" == default ]] && exec obuntu-doctor open "$3"; exit 0')
        self.spawn(["bash", "-c", script, "_", title, body, pid])


def ingest(ev: dict[str, Any] | None, store: Store, notifier: Notifier | None = None) -> dict[str, Any] | None:
    """Record an event; show the notification only for a NEW problem (never a repeat)."""
    if not ev or not load_config().get("enabled", True):
        return None
    # A service that crashed is ONE problem, not two: the coredump and the unit's "Failed with result 'core-dump'"
    # (either may arrive first) are folded together.
    now, unit = time.time(), ev.get("unit") or ""
    if unit and ev["kind"] == "crash":
        store.set_meta("crash:" + unit, now)
        seen = store.meta("unitfail:" + unit)
        if seen and now - seen[0] < FOLD_SECONDS and (old := store.get(seen[1])) and old["count"] == 1 and old["status"] == "new":
            store.forget(old["id"])
    elif unit and ev["kind"] == "unit" and (ev.get("evidence") or {}).get("result") in ("core-dump", "signal"):
        t = store.meta("crash:" + unit)
        if t and now - t < FOLD_SECONDS:
            return None
        store.set_meta("unitfail:" + unit, [now, ev["fp"]])
    p, is_new = store.record(ev)
    if is_new and notifier and load_config().get("notify", True) and not ev.get("quiet"):
        notifier.notify(p)
    return p
