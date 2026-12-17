"""The Doctor service: one `journalctl --follow` that wakes only for coredumps and unit failures
(blocked on a pipe otherwise: no polling, no timers, near-zero idle CPU)."""
from __future__ import annotations

import json
import os
import signal
import subprocess
import sys
from typing import Callable, Iterable

from . import core
from .store import Store


def failed_units(runner: Callable[[list[str]], str] = core._run) -> list[dict[str, str]]:
    """Units already failed when the service starts (once, at startup)."""
    out = []
    for scope in ("user", "system"):
        txt = runner(["systemctl"] + (["--user"] if scope == "user" else []) + ["--failed", "--no-legend", "--plain", "--no-pager"])
        for ln in txt.splitlines():
            parts = ln.split()
            if parts and parts[0].endswith(".service"):
                e = {"MESSAGE_ID": core.MSG_UNIT_FAILURE, "UNIT_RESULT": "", "MESSAGE": f"{parts[0]}: failed (found at startup)"}
                e["USER_UNIT" if scope == "user" else "UNIT"] = parts[0]
                if scope == "user":
                    e["_UID"] = str(os.getuid())
                out.append(e)
    return out


def handle_lines(lines: Iterable[str], store: Store, notifier: core.Notifier, runner: Callable[[list[str]], str] = core._run) -> int:
    n = 0
    for ln in lines:
        try:
            entry = json.loads(ln)
        except ValueError:
            continue
        # journal fields can be lists/bytes for odd entries: keep only plain strings
        entry = {k: v for k, v in entry.items() if isinstance(v, str)}
        try:
            if core.ingest(core.event_from_journal(entry, runner=runner), store, notifier):
                n += 1
        except Exception as e:   # one odd entry must never stop the service
            print(f"obuntu-doctor: skipped an entry: {e}", file=sys.stderr)
    return n


def serve(store: Store | None = None, argv: list[str] | None = None, catchup: bool = True) -> int:
    store = store or Store()
    notifier = core.Notifier(store)
    if catchup:
        handle_lines((json.dumps(e) for e in failed_units()), store, notifier)
    cmd = argv or ["journalctl", "--follow", "--lines=0", "--output=json", "--no-pager"] + core.JOURNAL_MATCH
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
    stopping = []
    signal.signal(signal.SIGTERM, lambda *_: (stopping.append(1), proc.terminate()))
    handle_lines(proc.stdout, store, notifier)
    code = proc.wait()
    return 0 if stopping else (code or 1)      # journalctl ending by itself is a failure: systemd restarts the service
