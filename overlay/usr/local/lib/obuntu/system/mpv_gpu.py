"""mpv on hybrid-GPU laptops: draw on the GPU that runs the display.

On an Intel + NVIDIA laptop mpv's default renderer (gpu-next on Vulkan) picks the discrete NVIDIA GPU, while VA-API
decodes the video on the Intel GPU that also runs the display. The decoded frames are then imported into the other
GPU as dmabufs without any error, and the picture comes out green or garbled. mpv's OpenGL path follows the Wayland
display's GPU (EGL), so decode, render and display stay on one GPU: correct colours, no copy, and the NVIDIA GPU can
stay asleep.

The fix is a small managed block in the person's own ~/.config/mpv/mpv.conf, written only on hybrid machines and only
when they have not chosen mpv's renderer themselves. Removing the block opts out for good (remembered in
~/.local/state/obuntu/mpv-gpu.json).
"""
from __future__ import annotations

import json
import os
import pathlib
import re

BEGIN = "# >>> obuntu: hybrid GPU"
END = "# <<< obuntu: hybrid GPU"
BLOCK = (
    f"{BEGIN} (managed by `obuntu-gpu mpv-config`; delete these lines to manage it yourself)\n"
    "# Draw on the GPU that runs the display, the one VA-API decodes on: on Intel + NVIDIA laptops the default\n"
    "# (Vulkan on the NVIDIA GPU) shows hardware-decoded video green.\n"
    "gpu-api=opengl\n"
    f"{END}\n"
)
# Settings that mean the person chose mpv's renderer themselves: leave their file alone
USER_KEYS = re.compile(r"^\s*(gpu-api|vulkan-device|vo|gpu-context|hwdec-interop)\s*=", re.M)


def _home(var: str, fallback: str) -> pathlib.Path:
    return pathlib.Path(os.environ.get(var) or (pathlib.Path.home() / fallback))


def conf_path() -> pathlib.Path:
    return _home("XDG_CONFIG_HOME", ".config") / "mpv" / "mpv.conf"


def state_path() -> pathlib.Path:
    return _home("XDG_STATE_HOME", ".local/state") / "obuntu" / "mpv-gpu.json"


def _strip_block(text: str) -> tuple[str, bool]:
    lines = text.splitlines(keepends=True)
    out, inside, found = [], False, False
    for ln in lines:
        if ln.startswith(BEGIN):
            inside, found = True, True
            continue
        if inside:
            if ln.startswith(END):
                inside = False
            continue
        out.append(ln)
    return "".join(out), found


def _state() -> dict:
    try:
        d = json.loads(state_path().read_text())
        return d if isinstance(d, dict) else {}
    except (OSError, ValueError):
        return {}


def _save_state(d: dict) -> None:
    p = state_path()
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(json.dumps(d))


def plan(hybrid: bool) -> str:
    """What `apply` would do: add | keep | remove | none | user (they set the renderer) | opted-out (they removed it)."""
    p = conf_path()
    try:
        text = p.read_text()
    except OSError:
        text = ""
    rest, has = _strip_block(text)
    if USER_KEYS.search(rest):
        return "remove" if has else "user"
    if not hybrid:
        return "remove" if has else "none"
    if has:
        return "keep"
    if _state().get("written"):
        return "opted-out"
    return "add"


def apply(hybrid: bool) -> str:
    """Make ~/.config/mpv/mpv.conf match `plan`. Returns the action taken."""
    action = plan(hybrid)
    p = conf_path()
    if action == "add":
        try:
            text = p.read_text()
        except OSError:
            text = ""
        p.parent.mkdir(parents=True, exist_ok=True)
        sep = "" if (not text or text.endswith("\n")) else "\n"
        tmp = p.with_name(p.name + ".obuntu-tmp")
        tmp.write_text(text + sep + ("\n" if text else "") + BLOCK)
        os.replace(tmp, p)
        _save_state({"written": True})
    elif action == "remove":
        rest, _ = _strip_block(p.read_text())
        tmp = p.with_name(p.name + ".obuntu-tmp")
        tmp.write_text(rest.rstrip("\n") + "\n" if rest.strip() else "")
        os.replace(tmp, p)
        if not rest.strip():
            p.unlink(missing_ok=True)
        _save_state({"written": False})
    return action
