"""Disposable practice-VM guard and basic screen rectangle helpers for tools/vm."""
from __future__ import annotations

import os
import pathlib
import subprocess

W, H = 1920, 1080
DATAGEN_VM_PRODUCT = "obuntu-datagen-vm"              # SMBIOS product name set by tools/vm/obuntu_vm.py
DATAGEN_VM_MARKER = "/etc/obuntu-datagen/disposable"  # written into the guest by its install seed


def has_graphical_session() -> str:
    """Return a non-empty description if a Wayland or X11 display socket appears active."""
    for env in ("WAYLAND_DISPLAY", "DISPLAY", "HYPRLAND_INSTANCE_SIGNATURE"):
        if os.environ.get(env):
            return env
    rt = pathlib.Path(os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}")
    if rt.is_dir():
        for sock in rt.glob("wayland-*"):
            if not sock.name.endswith(".lock"):
                return str(sock)
    return ""


def in_disposable_vm(dmi_product: str = "/sys/class/dmi/id/product_name", marker: str = DATAGEN_VM_MARKER,
                     detect_virt: list[str] | None = None) -> bool:
    """True only inside a throwaway VM built by tools/vm/obuntu_vm.py: SMBIOS product, install marker, and hypervisor."""
    try:
        if pathlib.Path(dmi_product).read_text().strip() != DATAGEN_VM_PRODUCT:
            return False
    except OSError:
        return False
    if not pathlib.Path(marker).is_file():
        return False
    try:
        r = subprocess.run(detect_virt or ["systemd-detect-virt", "--vm"], capture_output=True, text=True, timeout=10)
    except (OSError, subprocess.TimeoutExpired):
        return False
    return r.returncode == 0 and r.stdout.strip() not in ("", "none")


def disposable_refusal(disposable_vm: bool, print_only: bool = False) -> str:
    """Refuse unless both --disposable-vm and OBUNTU_DATAGEN_DISPOSABLE=1 are set and no real desktop is active."""
    if print_only:
        return ""
    if not disposable_vm or os.environ.get("OBUNTU_DATAGEN_DISPOSABLE") != "1":
        return ("capture needs a disposable VM or CI runner: pass --disposable-vm and set "
                "OBUNTU_DATAGEN_DISPOSABLE=1 there. On a workstation use --build on captures made elsewhere.")
    sess = has_graphical_session()
    if sess and not in_disposable_vm():
        return f"refusing: {sess} exists, so this is not a disposable machine"
    return ""


def intersect(a: list[int] | None, b: list[int] | None) -> list[int] | None:
    if not a or not b:
        return a or b
    x1, y1 = max(a[0], b[0]), max(a[1], b[1])
    x2, y2 = min(a[0] + a[2], b[0] + b[2]), min(a[1] + a[3], b[1] + b[3])
    return [x1, y1, max(0, x2 - x1), max(0, y2 - y1)]


def union(exts: list[list[int]]) -> list[int] | None:
    exts = [e for e in exts if e and e[2] > 0 and e[3] > 0]
    if not exts:
        return None
    x1 = min(e[0] for e in exts)
    y1 = min(e[1] for e in exts)
    x2 = max(e[0] + e[2] for e in exts)
    y2 = max(e[1] + e[3] for e in exts)
    return [x1, y1, x2 - x1, y2 - y1]
