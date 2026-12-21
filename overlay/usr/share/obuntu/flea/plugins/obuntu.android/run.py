#!/usr/bin/env python3
"""Obuntu Android APK menu-action plugin for Flea (protocolVersion 1)."""
import json
import os
import shutil
import subprocess
import sys


def send(obj: dict) -> None:
    sys.stdout.write(json.dumps(obj, ensure_ascii=True) + "\n")
    sys.stdout.flush()


def find_helper() -> str | None:
    for candidate in (shutil.which("obuntu-android"), "/usr/local/bin/obuntu-android"):
        if candidate and os.path.isfile(candidate) and os.access(candidate, os.X_OK):
            return candidate
    return None


def handle_run(msg: dict) -> None:
    action = msg.get("action") or ""
    paths = msg.get("paths") or []
    if not paths or not isinstance(paths[0], str):
        send({"op": "error", "message": "Select one Android .apk file."})
        return
    target = paths[0]
    helper = find_helper()
    if not helper:
        send({"op": "error", "message": "obuntu-android is not installed."})
        return
    if action == "install":
        send({"op": "progress", "done": 0, "total": 1, "message": "Installing Android app..."})
        try:
            r = subprocess.run([helper, "install", target], capture_output=True, text=True, timeout=300)
        except Exception as exc:
            send({"op": "error", "message": f"Could not install Android app: {exc}"})
            return
        if r.returncode == 0:
            lines = (r.stdout or "").strip().splitlines()
            done_msg = lines[-1][:300] if lines else "Installed Android app."
            send({"op": "done", "message": done_msg})
        else:
            detail = (r.stderr or r.stdout or "").strip().splitlines()
            send({"op": "error", "message": detail[-1][:300] if detail else "Could not install Android app."})
        return
    send({"op": "error", "message": f"Unknown action: {action}"})


def main() -> int:
    for raw in sys.stdin:
        line = raw.strip()
        if not line:
            continue
        try:
            msg = json.loads(line)
        except Exception:
            continue
        op = msg.get("op")
        if op == "hello":
            send({"op": "ready", "protocolVersion": 1})
        elif op == "run":
            handle_run(msg)
        elif op == "settings":
            send({"op": "done"})
        elif op == "cancel":
            return 0
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
