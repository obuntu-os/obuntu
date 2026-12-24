"""Which engine serves the on-device pilot model, and falling back when it cannot.

  llama-server   llama.cpp's own server (default, works everywhere)
  inferd         obuntu-inferd (obuntu-ai tools/inferd): same model files, port and API, less waiting per click

The choice is `obuntu-computer pilot-model engine [llama-server|inferd]`. Picking inferd never leaves the
pilot without a server: when it is missing, does not start or stops with an error, llama-server takes over.
"""
from __future__ import annotations

import json
import os
import pathlib
import subprocess
import sys
import time
import urllib.request
from typing import Any

from ai import providers as ap

from . import local_models

ENGINES = ("llama-server", "inferd")
DEFAULT_ENGINE = "llama-server"
START_TIMEOUT_S = 120.0  # a cold disk can take a minute to read the model


def configured_engine() -> str:
    """OBUNTU_PILOT_ENGINE, else the saved choice, else the default."""
    saved = (ap.load_user_providers().get("providers", {}).get("local-openai") or {}).get("engine", "")
    for name in (os.environ.get("OBUNTU_PILOT_ENGINE", ""), str(saved)):
        if name.strip().lower() in ENGINES:
            return name.strip().lower()
    return DEFAULT_ENGINE


def set_engine(name: str) -> None:
    if name not in ENGINES:
        raise ValueError(f"unknown engine '{name}' (choose {' or '.join(ENGINES)})")
    cfg = ap.load_user_providers()
    cfg.setdefault("providers", {}).setdefault("local-openai", {})["engine"] = name
    ap.save_user_providers(cfg)


def find_inferd() -> str:
    """obuntu-inferd lives next to the llama.cpp libraries it was built against."""
    xdg = os.environ.get("XDG_DATA_HOME", "").strip()
    data_root = pathlib.Path(xdg).expanduser() if xdg else pathlib.Path.home() / ".local/share"
    override = os.environ.get("OBUNTU_INFERD", "").strip()
    paths = [pathlib.Path(override).expanduser()] if override else []
    paths.append(data_root / "obuntu/llm-engines/llama-cuda/obuntu-inferd")
    return next((str(p) for p in paths if p.is_file() and os.access(p, os.X_OK)), "")


def inferd_argv(server_argv: list[str], binary: str = "obuntu-inferd") -> list[str] | None:
    """The same model, port and picture budget as this llama-server command, or None when inferd cannot serve it."""
    def val(flag: str) -> str:
        return server_argv[server_argv.index(flag) + 1] if flag in server_argv else ""
    if not val("-m") or not val("--mmproj") or val("--host") != local_models.LOOPBACK_HOST:
        return None
    if val("--n-gpu-layers") in ("", "0"):
        return None  # only measured on a GPU
    argv = [binary, "-m", val("-m"), "--mmproj", val("--mmproj"), "--port", val("--port"), "--ngl", val("--n-gpu-layers"),
            "--threads", val("--threads") or "4",
            # Two pictures stay in memory (the screen and the zoomed crop), each with llama-server's context size.
            "--slots", "2", "--ctx", str(2 * int(val("--ctx-size") or 4096)),
            # Check wording repeated from earlier answers several tokens at a time: about 0.2 s less per click,
            # same accuracy (741 screens, 2 answers better and 2 worse).
            "--guess", "10"]
    for flag in ("--image-min-tokens", "--image-max-tokens", "--alias"):
        if val(flag):
            argv += [flag, val(flag)]
    return argv


def _is_inferd_up(port: int) -> bool:
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{port}/health", timeout=1.0) as r:
            return json.loads(r.read().decode("utf-8")).get("engine") == "obuntu-inferd"
    except (OSError, ValueError, AttributeError):
        return False


def _run_inferd(argv: list[str], env: dict[str, str], port: int) -> bool:
    """Run until it ends. True when it was asked to stop, False when llama-server should take over."""
    try:
        proc = subprocess.Popen(argv, env=env)
    except OSError as e:
        print(f"obuntu-inferd could not start: {e}", file=sys.stderr, flush=True)
        return False
    try:
        give_up = time.monotonic() + START_TIMEOUT_S
        while proc.poll() is None and not _is_inferd_up(port):
            if time.monotonic() > give_up:
                print("obuntu-inferd did not become ready in time.", file=sys.stderr, flush=True)
                return False
            time.sleep(0.25)
        code = proc.wait()
        print(f"obuntu-inferd stopped with code {code}.", file=sys.stderr, flush=True)
        return code == 0
    finally:  # also on Ctrl+C: the GPU memory must be free before anything else loads
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


def run_server(server_argv: list[str], env: dict[str, str]) -> tuple[int, str]:
    """Serve with the configured engine. `server_argv` is the llama-server command. Returns (exit code, engine)."""
    if configured_engine() == "inferd":
        binary = find_inferd()
        argv = inferd_argv(server_argv, binary) if binary else None
        if argv is None:
            why = "it is not installed" if not binary else "it does not support this model or machine"
            print(f"obuntu-inferd is selected but {why}; using llama-server.", file=sys.stderr, flush=True)
        else:
            # Its libraries sit beside it, whichever llama-server was found.
            prev = env.get("LD_LIBRARY_PATH", "")
            lib = str(pathlib.Path(binary).resolve().parent)
            if _run_inferd(argv, {**env, "LD_LIBRARY_PATH": f"{lib}:{prev}" if prev else lib}, int(argv[argv.index("--port") + 1])):
                return 0, "obuntu-inferd"
            print("Falling back to llama-server.", file=sys.stderr, flush=True)
    try:
        return subprocess.run(server_argv, env=env).returncode, "llama-server"
    except OSError as e:
        print(f"llama-server could not start: {e}", file=sys.stderr, flush=True)
        return 127, "llama-server"


def status() -> dict[str, Any]:
    return {"engine": configured_engine(), "engines": list(ENGINES), "inferd": find_inferd(), "llama_server": local_models.find_llama_server()[0]}
