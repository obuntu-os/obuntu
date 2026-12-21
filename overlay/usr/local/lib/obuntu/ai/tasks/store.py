#!/usr/bin/env python3
"""Obuntu AI threads: the store. One folder per thread under
~/.local/state/obuntu/ai-tasks/<id>/ (0700) with task.json and output.log (0600).

A thread is a dict; its conversation and history is an append-only list of events
{seq, ts, kind, text, data}, kind in: user, assistant, tool, diff, swap, needs_user,
status, error, child (a sub-thread's result handed back) (docs/AI-THREADS-API.md). No tokens or environment are ever stored.
Pure stdlib; small on purpose so it can be ported behind the same CLI later.
"""
from __future__ import annotations

import contextlib
import fcntl
import json
import os
import pathlib
import re
import threading
import time
from typing import Any

from ai import usage as au

TASKS_DIR = au.STATE_DIR / "ai-tasks"
MAX_EVENTS = 1500
EVENT_KINDS = ("user", "assistant", "tool", "diff", "swap", "needs_user", "status", "error", "child")
RUNNING = ("preparing", "starting", "running", "handing_off")
ACTIVE = RUNNING + ("queued",)
# A thread that started sub-threads and finished its own turn is "waiting" until they report back.
# Front ends show four states: running | waiting | done | failed (see `state_of`).
STATE_OF = {"preparing": "running", "starting": "running", "running": "running", "handing_off": "running",
            "queued": "waiting", "waiting": "waiting", "limited": "waiting", "stopped": "waiting",
            "done": "done", "failed": "failed"}
TERMINAL = ("done", "failed", "stopped", "limited")


def state_of(t: dict[str, Any]) -> str:
    return STATE_OF.get(t.get("status") or "", "waiting")
SECRET_RX = re.compile(r"(sk-(?:ant-)?[A-Za-z0-9_\-]{16,}|ya29\.[A-Za-z0-9_\-]{16,}|"
                       r"eyJ[A-Za-z0-9_\-]{20,}\.[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}|"
                       r"gh[pousr]_[A-Za-z0-9]{20,}|AIza[0-9A-Za-z_\-]{30,})")


def redact(s: str) -> str:
    return SECRET_RX.sub("[redacted]", s or "")


def write_private(path: pathlib.Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    tmp = path.with_name(f".{path.name}.{os.getpid()}.{threading.get_ident()}.tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as f:
        f.write(text)
    os.replace(tmp, path)


def append_private(path: pathlib.Path, text: str) -> None:
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
    with os.fdopen(fd, "a", encoding="utf-8") as f:
        f.write(text)


def task_dir(tid: str) -> pathlib.Path:
    return TASKS_DIR / tid


def load(tid: str) -> dict[str, Any] | None:
    try:
        d = json.loads((task_dir(tid) / "task.json").read_text())
        return d if isinstance(d, dict) else None
    except (OSError, ValueError):
        return None


def save(t: dict[str, Any]) -> None:
    t["updated"] = au.iso(time.time())
    if len(t.get("events", [])) > MAX_EVENTS:      # drop old tool lines first, keep the conversation
        ev = t["events"]
        keep = [e for e in ev if e["kind"] != "tool"]
        t["events"] = (keep if len(keep) <= MAX_EVENTS else keep[-MAX_EVENTS:])
    write_private(task_dir(t["id"]) / "task.json", json.dumps(t, indent=1))


def resolve_id(tid: str) -> str | None:
    if tid and "/" not in tid and (task_dir(tid) / "task.json").is_file():
        return tid
    try:
        m = [p.name for p in TASKS_DIR.iterdir() if tid and tid in p.name and (p / "task.json").is_file()]
    except OSError:
        return None
    return m[0] if len(m) == 1 else None


def add_event(t: dict[str, Any], kind: str, text: str = "", **data: Any) -> dict[str, Any]:
    t["seq"] = int(t.get("seq", 0)) + 1
    e = {"seq": t["seq"], "ts": au.iso(time.time()), "kind": kind, "text": redact(str(text)), "data": data}
    t.setdefault("events", []).append(e)
    return e


def set_status(t: dict[str, Any], status: str, reason: str = "", **data: Any) -> None:
    changed = t.get("status") != status or t.get("reason") != reason
    t["status"], t["reason"] = status, reason
    if changed:
        add_event(t, "status", reason or status, status=status, **data)


def pending_user(t: dict[str, Any]) -> list[str]:
    """Text the AI hasn't seen yet: your new messages and sub-thread results."""
    return [e["text"] for e in t.get("events", []) if e["kind"] in ("user", "child") and e["data"].get("pending")]


def mark_sent(t: dict[str, Any]) -> None:
    for e in t.get("events", []):
        if e["kind"] in ("user", "child") and e["data"].get("pending"):
            e["data"]["pending"] = False


# Messages for a thread that is running right now go through an append-only inbox, so the
# helper stays the only writer of task.json while it runs (queue, steer, sub-thread results).
def inbox_push(tid: str, item: dict[str, Any]) -> None:
    append_private(task_dir(tid) / "inbox.jsonl", json.dumps(item) + "\n")


def inbox_pop(tid: str) -> list[dict[str, Any]]:
    src = task_dir(tid) / "inbox.jsonl"
    tmp = task_dir(tid) / f"inbox.{os.getpid()}.reading"
    try:
        os.replace(src, tmp)
    except OSError:
        return []
    out = []
    try:
        for ln in tmp.read_text(encoding="utf-8", errors="replace").splitlines():
            try:
                d = json.loads(ln)
                if isinstance(d, dict):
                    out.append(d)
            except ValueError:
                continue
    finally:
        with contextlib.suppress(OSError):
            tmp.unlink()
    return out


def pid_alive(pid: int | None, marker: str = "") -> bool:
    if not pid:
        return False
    try:
        os.kill(int(pid), 0)
    except (OSError, ValueError):
        return False
    try:
        if pathlib.Path(f"/proc/{int(pid)}/stat").read_text().rsplit(")", 1)[1].split()[0] == "Z":
            return False                    # exited, not yet reaped
    except (OSError, IndexError):
        pass
    if marker:
        try:
            return marker in pathlib.Path(f"/proc/{int(pid)}/cmdline").read_bytes().decode(errors="replace")
        except OSError:
            return False
    return True


def supervisor_alive(t: dict[str, Any]) -> bool:
    if t.get("supervisor_pid") == os.getpid() and t.get("_in_process"):
        return True
    return pid_alive(t.get("supervisor_pid"), t["id"])


@contextlib.contextmanager
def lock():
    TASKS_DIR.mkdir(parents=True, exist_ok=True, mode=0o700)
    fd = os.open(TASKS_DIR / ".lock", os.O_RDWR | os.O_CREAT, 0o600)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX)
        yield
    finally:
        fcntl.flock(fd, fcntl.LOCK_UN)
        os.close(fd)


def all_tasks() -> list[dict[str, Any]]:
    try:
        dirs = [p for p in TASKS_DIR.iterdir() if p.is_dir()]
    except OSError:
        return []
    out = [t for t in (load(d.name) for d in dirs) if t]
    out.sort(key=lambda t: t.get("updated") or t.get("created") or "", reverse=True)
    return out


def reap(t: dict[str, Any]) -> dict[str, Any]:
    """A thread marked active whose helper is gone (logout, crash) failed; it isn't running."""
    if t.get("status") in ACTIVE and t.get("supervisor_pid") and not supervisor_alive(t) \
            and t.get("supervisor_pid") != os.getpid():
        why = "stopped unexpectedly (session ended or the helper crashed)"
        set_status(t, "failed", why)
        t["needs_user"] = why
        add_event(t, "needs_user", why)
        with contextlib.suppress(OSError):
            save(t)
    return t


def running_counts(exclude: str = "") -> dict[str, int]:
    """Runs per provider:account key right now (for slot limits)."""
    out: dict[str, int] = {}
    for t in all_tasks():
        if t["id"] == exclude or t.get("status") not in RUNNING or not t.get("key"):
            continue
        if supervisor_alive(t):
            out[t["key"]] = out.get(t["key"], 0) + 1
    return out


def tail_lines(tid: str, n: int = 8) -> list[str]:
    try:
        with open(task_dir(tid) / "output.log", "rb") as f:
            f.seek(0, os.SEEK_END)
            f.seek(max(0, f.tell() - max(4096, n * 400)))
            data = f.read().decode("utf-8", errors="replace")
    except OSError:
        return []
    lines = [ln.rstrip() for ln in data.splitlines() if ln.strip()]
    return [ln[:400] for ln in lines[-n:]]


def activity_tail(tid: str, chars: int = 6000) -> str:
    try:
        with open(task_dir(tid) / "output.log", "rb") as f:
            f.seek(0, os.SEEK_END)
            f.seek(max(0, f.tell() - chars))
            return f.read().decode("utf-8", errors="replace")
    except OSError:
        return ""
