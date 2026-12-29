#!/usr/bin/env python3
"""Qualys Cloud Agent on-demand mode: 0 MB idle RAM between daily/manual check-ins.

Modes stored in /etc/obuntu/qualys.conf:
  always     - qualys-cloud-agent.service stays enabled and running continuously (default)
  on-demand  - qualys-cloud-agent.service stays stopped when idle; obuntu-qualys-ondemand.timer
               starts it once a day (or on demand via `obuntu-qualys run-now`) for a check-in
               window, records the timestamp, then stops it again.
"""
from __future__ import annotations

import argparse
import datetime
import json
import os
import pathlib
import re
import signal
import subprocess
import sys
import time

AGENT_PKG = "qualys-cloud-agent"
AGENT_SVC = "qualys-cloud-agent.service"
TIMER_UNIT = "obuntu-qualys-ondemand.timer"
DEFAULT_CONF = "/etc/obuntu/qualys.conf"
DEFAULT_STATE_FILE = "/var/lib/obuntu/qualys-last-checkin"
DEFAULT_WINDOW_MIN = 15
FRESH_HOURS = 72


class System:
    """Thin OS wrapper so unit tests can pass a fake system without root or systemd."""

    def __init__(self, root: str = "/"):
        self.root = pathlib.Path(root)

    def path(self, p: str) -> pathlib.Path:
        return self.root / p.lstrip("/")

    def read(self, p: str) -> str:
        try:
            return self.path(p).read_text(encoding="utf-8", errors="replace").strip()
        except OSError:
            return ""

    def write(self, p: str, content: str, mode: int = 0o644) -> None:
        target = self.path(p)
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")
        try:
            os.chmod(target, mode)
        except OSError:
            pass

    def run(self, *cmd: str, timeout: float = 30) -> tuple[int, str, str]:
        try:
            r = subprocess.run(cmd, capture_output=True, text=True, errors="replace", timeout=timeout, stdin=subprocess.DEVNULL)
            return r.returncode, r.stdout.strip(), r.stderr.strip()
        except (OSError, subprocess.SubprocessError) as e:
            return -1, "", str(e)

    def now_utc(self) -> datetime.datetime:
        return datetime.datetime.now(datetime.timezone.utc)

    def sleep(self, secs: float) -> None:
        if secs > 0:
            time.sleep(secs)


def read_config(sys_: System, conf_path: str = DEFAULT_CONF) -> dict:
    mode = "always"
    minutes = DEFAULT_WINDOW_MIN
    for line in sys_.read(conf_path).splitlines():
        line = line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        k, v = (x.strip() for x in line.split("=", 1))
        if k == "MODE" and v in ("always", "on-demand"):
            mode = v
        elif k == "CHECKIN_MINUTES" and v.isdigit():
            minutes = max(1, min(int(v), 120))
    return {"mode": mode, "checkin_minutes": minutes}


def write_config(sys_: System, mode: str, minutes: int = DEFAULT_WINDOW_MIN, conf_path: str = DEFAULT_CONF) -> None:
    if mode not in ("always", "on-demand"):
        raise ValueError("mode must be 'always' or 'on-demand'")
    minutes = max(1, min(int(minutes), 120))
    sys_.write(
        conf_path,
        "# Managed by obuntu-qualys\n"
        f"MODE={mode}\n"
        f"CHECKIN_MINUTES={minutes}\n",
        mode=0o644,
    )


def parse_last_checkin(raw: str) -> datetime.datetime | None:
    s = raw.strip()
    if not s:
        return None
    try:
        dt = datetime.datetime.fromisoformat(s.replace("Z", "+00:00"))
        if dt.tzinfo is None:
            dt = dt.replace(tzinfo=datetime.timezone.utc)
        return dt
    except ValueError:
        return None


def status(sys_: System, conf_path: str = DEFAULT_CONF, state_file: str = DEFAULT_STATE_FILE) -> dict:
    rc, out, _ = sys_.run("dpkg-query", "-W", "-f=${Status}\t${Version}\n", AGENT_PKG)
    installed = rc == 0 and "install ok installed" in out
    cfg = read_config(sys_, conf_path)
    if not installed:
        return {
            "installed": False,
            "mode": cfg["mode"],
            "checkin_minutes": cfg["checkin_minutes"],
            "service": "n/a",
            "timer": "n/a",
            "last_checkin": None,
            "checkin_age_hours": None,
            "fresh": False,
        }
    _, svc, _ = sys_.run("systemctl", "is-active", AGENT_SVC)
    _, timer, _ = sys_.run("systemctl", "is-enabled", TIMER_UNIT)
    last_dt = parse_last_checkin(sys_.read(state_file))
    age_h: float | None = None
    fresh = False
    if last_dt is not None:
        age_h = round(max(0.0, (sys_.now_utc() - last_dt).total_seconds() / 3600.0), 1)
        fresh = age_h <= FRESH_HOURS
    return {
        "installed": True,
        "mode": cfg["mode"],
        "checkin_minutes": cfg["checkin_minutes"],
        "service": svc or "unknown",
        "timer": timer or "disabled",
        "last_checkin": last_dt.isoformat() if last_dt else None,
        "checkin_age_hours": age_h,
        "fresh": fresh,
    }


def set_mode(sys_: System, mode: str, minutes: int | None = None, conf_path: str = DEFAULT_CONF) -> dict:
    st = status(sys_, conf_path)
    if not st["installed"]:
        raise RuntimeError("Qualys Cloud Agent is not installed on this computer.")
    mins = minutes if minutes is not None else st["checkin_minutes"]
    write_config(sys_, mode, mins, conf_path)
    if mode == "on-demand":
        sys_.run("systemctl", "disable", "--now", AGENT_SVC)
        rc, _, err = sys_.run("systemctl", "enable", "--now", TIMER_UNIT)
        if rc != 0:
            raise RuntimeError(f"Could not enable {TIMER_UNIT}: {err}")
    else:
        sys_.run("systemctl", "disable", "--now", TIMER_UNIT)
        rc, _, err = sys_.run("systemctl", "enable", "--now", AGENT_SVC)
        if rc != 0:
            raise RuntimeError(f"Could not enable {AGENT_SVC}: {err}")
    return status(sys_, conf_path)


def run_checkin(
    sys_: System,
    minutes: int | None = None,
    conf_path: str = DEFAULT_CONF,
    state_file: str = DEFAULT_STATE_FILE,
    stop_event=None,
) -> dict:
    """Start qualys-cloud-agent for one check-in window, record timestamp, and stop it if in on-demand mode."""
    st = status(sys_, conf_path, state_file)
    if not st["installed"]:
        raise RuntimeError("Qualys Cloud Agent is not installed on this computer.")
    cfg = read_config(sys_, conf_path)
    window_min = max(1, min(int(minutes if minutes is not None else cfg["checkin_minutes"]), 120))
    rc, _, err = sys_.run("systemctl", "start", AGENT_SVC)
    if rc != 0:
        raise RuntimeError(f"Could not start {AGENT_SVC}: {err}")

    interrupted = False
    try:
        # Sleep in small chunks so SIGTERM / stop_event stops the agent promptly.
        remaining = float(window_min * 60)
        while remaining > 0:
            if stop_event and stop_event.is_set():
                interrupted = True
                break
            step = min(remaining, 5.0)
            sys_.sleep(step)
            remaining -= step
        if not interrupted:
            sys_.write(state_file, sys_.now_utc().isoformat() + "\n", mode=0o644)
    finally:
        if read_config(sys_, conf_path)["mode"] == "on-demand":
            sys_.run("systemctl", "stop", AGENT_SVC)
    return status(sys_, conf_path, state_file)


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(prog="obuntu-qualys", description="Manage Qualys Cloud Agent continuous vs on-demand mode.")
    sub = p.add_subparsers(dest="cmd")
    s_st = sub.add_parser("status", help="Show Qualys agent mode and last check-in")
    s_st.add_argument("--json", action="store_true")
    sub.add_parser("state", help="Print 'always', 'on-demand', or 'not-installed' for menus")
    s_m = sub.add_parser("mode", help="Switch between always and on-demand")
    s_m.add_argument("target", choices=["always", "on-demand"])
    s_m.add_argument("--minutes", type=int, default=None, help="Check-in window length in minutes (1-120)")
    s_r = sub.add_parser("run-now", help="Run a single on-demand Qualys check-in window now")
    s_r.add_argument("--minutes", type=int, default=None, help="Override check-in window length in minutes")
    a = p.parse_args(argv)
    sys_ = System()

    try:
        if a.cmd == "state":
            st = status(sys_)
            print(st["mode"] if st["installed"] else "not-installed")
            return 0
        if a.cmd == "mode":
            st = set_mode(sys_, a.target, minutes=a.minutes)
            if a.target == "on-demand":
                print(f"Qualys Cloud Agent set to on-demand (stopped when idle; daily {st['checkin_minutes']}-minute check-in window).")
            else:
                print("Qualys Cloud Agent set to always on (running continuously).")
            return 0
        if a.cmd == "run-now":
            import threading
            stop_ev = threading.Event()
            for sig in (signal.SIGTERM, signal.SIGINT):
                signal.signal(sig, lambda *_: stop_ev.set())
            print("Starting Qualys Cloud Agent for an on-demand check-in…", flush=True)
            st = run_checkin(sys_, minutes=a.minutes, stop_event=stop_ev)
            print(f"Check-in finished (last check-in: {st['last_checkin'] or 'cancelled'}, service: {st['service']}).")
            return 0
        st = status(sys_)
        if getattr(a, "json", False):
            print(json.dumps(st, indent=2))
        else:
            if not st["installed"]:
                print("Qualys Cloud Agent: not installed")
            else:
                last = f"{st['last_checkin']} ({st['checkin_age_hours']}h ago)" if st["last_checkin"] else "never"
                print(f"Qualys Cloud Agent mode:   {st['mode']} ({st['checkin_minutes']} min window)")
                print(f"Service:                   {st['service']}")
                print(f"On-demand timer:           {st['timer']}")
                print(f"Last on-demand check-in:   {last}")
        return 0
    except (RuntimeError, ValueError) as e:
        print(f"obuntu-qualys: {e}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
