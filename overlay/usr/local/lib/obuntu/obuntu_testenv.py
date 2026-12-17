"""Test sandbox for every Obuntu Python test module. Import it FIRST in a *_tests.py file.

Tests must never touch the real desktop session: not the real $XDG_RUNTIME_DIR (Pilot tasks,
HUD, approval cards, Esc Esc flags that the live shell reads), not ~/.config or ~/.local/state.
`python3 -m unittest computer.x_tests` imports the package before the test file runs, so setting
HOME/XDG_* inside the test file is too late. When this process isn't already sandboxed
(OBUNTU_TESTING=1 with a temp HOME and XDG_RUNTIME_DIR, as tests/run-unit-tests.sh sets), it
re-runs the same command at once with throwaway dirs and no display, before any test code runs.
"""
from __future__ import annotations

import atexit
import os
import pathlib
import pwd
import shutil
import sys
import tempfile

SESSION_VARS = ("WAYLAND_DISPLAY", "HYPRLAND_INSTANCE_SIGNATURE", "DISPLAY", "DBUS_SESSION_BUS_ADDRESS",
                "SWAYSOCK", "XDG_SESSION_ID")


def real_home() -> str:
    try:
        return pwd.getpwuid(os.getuid()).pw_dir
    except KeyError:
        return ""


def is_session_runtime(path: str) -> bool:
    """True for a real login session's runtime dir (/run/user/<uid> or below it)."""
    p = os.path.realpath(path or "")
    return p == "/run/user" or p.startswith("/run/user/")


def sandboxed(env: dict[str, str] | None = None) -> bool:
    env = os.environ if env is None else env
    rt, home = env.get("XDG_RUNTIME_DIR", ""), env.get("HOME", "")
    if env.get("OBUNTU_TESTING") != "1" or not rt or is_session_runtime(rt) or not os.path.isdir(rt):
        return False
    rh = real_home()
    return bool(home) and os.path.realpath(home) != os.path.realpath(rh or "/nonexistent")


def sandbox_env(base: str) -> dict[str, str]:
    env = {k: v for k, v in os.environ.items() if k not in SESSION_VARS}
    b = pathlib.Path(base)
    for d in ("home", "run", "config", "state", "cache", "data"):
        (b / d).mkdir(mode=0o700, parents=True, exist_ok=True)
    env.update(OBUNTU_TESTING="1", OBUNTU_TEST_TMP=str(b), HOME=str(b / "home"), XDG_RUNTIME_DIR=str(b / "run"),
               XDG_CONFIG_HOME=str(b / "config"), XDG_STATE_HOME=str(b / "state"), XDG_CACHE_HOME=str(b / "cache"),
               XDG_DATA_HOME=str(b / "data"), PYTHONDONTWRITEBYTECODE="1")
    return env


def ensure() -> None:
    if sandboxed():
        tmp = os.environ.get("OBUNTU_TEST_TMP", "")
        if tmp and os.path.basename(tmp).startswith("obuntu-test-") and os.getpid() == int(os.environ.get("OBUNTU_TEST_PID", "0") or 0):
            atexit.register(shutil.rmtree, tmp, True)
        return
    env = sandbox_env(tempfile.mkdtemp(prefix="obuntu-test-"))
    env["OBUNTU_TEST_PID"] = str(os.getpid())       # exec keeps the pid: the re-run cleans up
    argv = list(getattr(sys, "orig_argv", []) or [sys.executable, *sys.argv])
    sys.stdout.flush()
    sys.stderr.flush()
    os.execve(sys.executable, [sys.executable, *argv[1:]], env)


ensure()
