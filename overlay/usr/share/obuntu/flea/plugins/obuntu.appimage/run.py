#!/usr/bin/env python3
"""Obuntu AppImage menu-action plugin for Flea (protocolVersion 1)."""
import json
import os
import shutil
import subprocess
import sys


def send(obj: dict) -> None:
    sys.stdout.write(json.dumps(obj, ensure_ascii=True) + "\n")
    sys.stdout.flush()


def find_helper() -> str | None:
    for candidate in (shutil.which("obuntu-appimage"), "/usr/local/bin/obuntu-appimage"):
        if candidate and os.path.isfile(candidate) and os.access(candidate, os.X_OK):
            return candidate
    return None


def handle_run(msg: dict) -> None:
    action = msg.get("action") or ""
    paths = msg.get("paths") or []
    if not paths or not isinstance(paths[0], str):
        send({"op": "error", "message": "Select one AppImage file."})
        return
    target = paths[0]
    helper = find_helper()
    if not helper:
        send({"op": "error", "message": "obuntu-appimage is not installed."})
        return
    if action == "add":
        send({"op": "progress", "done": 0, "total": 1, "message": "Adding AppImage to Applications..."})
        try:
            r = subprocess.run([helper, "add", "--move", target], capture_output=True, text=True, timeout=25)
        except Exception as exc:
            send({"op": "error", "message": f"Could not add AppImage: {exc}"})
            return
        if r.returncode == 0:
            send({"op": "done", "message": "Added AppImage to Applications."})
        else:
            detail = (r.stderr or r.stdout or "").strip().splitlines()
            send({"op": "error", "message": detail[-1][:300] if detail else "Could not add AppImage."})
        return
    if action == "sandbox":
        try:
            subprocess.Popen(
                [helper, "run", "--sandbox", target],
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                start_new_session=True,
            )
        except Exception as exc:
            send({"op": "error", "message": f"Could not launch AppImage sandbox: {exc}"})
            return
        send({"op": "done", "message": "Launched AppImage in offline sandbox."})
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
