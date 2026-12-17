#!/usr/bin/env python3
"""site_demo_shots: capture clean, neutral-data website screenshots INSIDE a throwaway practice VM.

Runs ONLY inside a disposable VM built by tools/vm/obuntu_vm.py (enforced by vm_guard.in_disposable_vm(),
--disposable-vm, and OBUNTU_DATAGEN_DISPOSABLE=1). Never runs on a real workstation.

Seeds 100% synthetic, neutral demo state (clean project folder, .hidden for VM scratch directories,
synthetic Doctor incident, neutral terminal prompt, obuntu-obsidian theme) before capturing crisp
PNGs of Obuntu's desktop panels and windows via `grim` inside the VM's Wayland session.
"""
from __future__ import annotations

import argparse
import json
import os
import pathlib
import re
import shutil
import signal
import subprocess
import sys
import time
from typing import Any

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import vm_guard as G  # noqa: E402

QS_SYSTEM = "/usr/share/obuntu/quickshell/shell.qml"
LEAK_RE = re.compile(r"\b(demo\d{3,}|obuntu-datagen-vm|datagen)\b", re.I)

SHOT_SPECS: dict[str, dict[str, Any]] = {
    "phone": {
        "title": "Phone companion top-bar panel",
        "filename": "obuntu-phone.webp",
        "kind": "panel",
        "open": ["qs", "-p", QS_SYSTEM, "ipc", "call", "panel", "open", "phone"],
        "close": ["qs", "-p", QS_SYSTEM, "ipc", "call", "panel", "close"],
        "wait": 1.2,
    },
    "doctor": {
        "title": "Obuntu Doctor Problems panel",
        "filename": "obuntu-doctor-problems.webp",
        "kind": "panel",
        "open": ["qs", "-p", QS_SYSTEM, "ipc", "call", "panel", "open", "problems"],
        "close": ["qs", "-p", QS_SYSTEM, "ipc", "call", "panel", "close"],
        "wait": 1.2,
    },
    "enterprise": {
        "title": "Enterprise Center standalone desktop app",
        "filename": "obuntu-enterprise-center.webp",
        "kind": "window",
        "open": ["obuntu-enterprise-center"],
        "close": ["pkill", "-f", "quickshell/center.qml"],
        "wait": 2.2,
    },
    "all-apps": {
        "title": "Super+Space All apps grid",
        "filename": "obuntu-all-apps.webp",
        "kind": "overlay",
        "open": ["qs", "-p", QS_SYSTEM, "ipc", "call", "menu", "apps"],
        "close": ["qs", "-p", QS_SYSTEM, "ipc", "call", "menu", "close"],
        "wait": 1.2,
    },
}


def refusal(disposable_flag: bool) -> str:
    if not disposable_flag or os.environ.get("OBUNTU_DATAGEN_DISPOSABLE") != "1":
        return "needs --disposable-vm and OBUNTU_DATAGEN_DISPOSABLE=1 (throwaway practice VM only)"
    if not G.in_disposable_vm():
        return (
            "refusing: this is not an obuntu_vm disposable VM (SMBIOS product, marker file, and "
            "hypervisor must all match). Never run this on a real desktop."
        )
    return ""


def check_text_neutral(text: str) -> list[str]:
    """Return any VM/datagen leak tokens found in text."""
    return sorted({m.group(0) for m in LEAK_RE.finditer(text or "")})


def seed_neutral_demo(home: pathlib.Path) -> dict[str, Any]:
    """Create clean, neutral demo directories and synthetic panel data under `home`."""
    home = pathlib.Path(home)
    home.mkdir(parents=True, exist_ok=True)

    # Hide VM scratch directories from Thunar so screenshots stay clean
    hidden_file = home / ".hidden"
    existing = set(hidden_file.read_text().splitlines()) if hidden_file.is_file() else set()
    existing.update({"datagen", "shots", "shots1", "e2e", ".cache", ".local", ".config"})
    hidden_file.write_text("\n".join(sorted(x for x in existing if x)) + "\n")

    # Neutral demo workspace
    proj = home / "projects" / "obuntu-demo"
    (proj / "src").mkdir(parents=True, exist_ok=True)
    (proj / "README.md").write_text("# Obuntu Demo Service\n\nClean synthetic workspace for screenshots.\n")
    (proj / "src" / "main.rs").write_text('fn main() {\n    println!("obuntu-demo ready");\n}\n')
    for d in ("Documents", "Downloads", "Pictures"):
        (home / d).mkdir(exist_ok=True)
    (home / "Documents" / "Quarterly-Notes.md").write_text("# Quarterly Notes\n\n- Review release checklist\n")

    # Neutral shell prompt override (no demoXXXX@obuntu-datagen-vm)
    rc_dir = home / ".config" / "obuntu"
    rc_dir.mkdir(parents=True, exist_ok=True)
    (rc_dir / "demo-prompt.sh").write_text('export PS1="obuntu:~/projects/obuntu-demo$ "\n')

    # Synthetic Obuntu Doctor incident for the Problems panel
    doc_dir = home / ".local" / "share" / "obuntu" / "doctor"
    doc_dir.mkdir(parents=True, exist_ok=True)
    incident = {
        "id": "demo-inc-001",
        "kind": "unit",
        "title": "cups-browsed.service exited with status 1",
        "summary": "Local printer discovery service stopped unexpectedly after network change.",
        "status": "open",
        "component": "cups-browsed.service",
        "count": 1,
        "first_seen": "2026-12-17T09:00:00Z",
        "last_seen": "2026-12-17T09:00:00Z",
        "fix_hint": "Restart cups-browsed.service (reversible)",
    }
    (doc_dir / "incidents.json").write_text(json.dumps({"incidents": [incident]}, indent=2) + "\n")

    # Clean dock settings (visible, small, previews on)
    (rc_dir / "dock-settings.json").write_text(json.dumps({"size": "small", "autohide": "off", "previews": "on"}) + "\n")

    return {
        "home": str(home),
        "project": str(proj),
        "doctor_incidents": str(doc_dir / "incidents.json"),
    }


def _env_with_wayland() -> dict[str, str]:
    env = dict(os.environ)
    rt = env.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}"
    env["XDG_RUNTIME_DIR"] = rt
    if not env.get("WAYLAND_DISPLAY"):
        for sock in sorted(pathlib.Path(rt).glob("wayland-*")):
            if not sock.name.endswith(".lock"):
                env["WAYLAND_DISPLAY"] = sock.name
                break
    if not env.get("HYPRLAND_INSTANCE_SIGNATURE"):
        hdir = pathlib.Path(rt) / "hypr"
        if hdir.is_dir():
            for d in sorted(hdir.iterdir()):
                if d.is_dir():
                    env["HYPRLAND_INSTANCE_SIGNATURE"] = d.name
                    break
    return env


def _run(argv: list[str], env: dict[str, str], timeout: int = 20) -> subprocess.CompletedProcess[str]:
    return subprocess.run(argv, env=env, capture_output=True, text=True, timeout=timeout)


def capture_shot(name: str, out_dir: pathlib.Path, env: dict[str, str]) -> dict[str, Any]:
    spec = SHOT_SPECS[name]
    out_png = out_dir / f"{name}.png"
    proc = None
    if shutil.which("makoctl"):
        _run(["makoctl", "dismiss", "-a"], env)
    try:
        if spec["kind"] == "window":
            proc = subprocess.Popen(
                spec["open"],
                env=env,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                start_new_session=True,
            )
        else:
            _run(spec["open"], env)
        time.sleep(float(spec.get("wait", 1.2)))
        r = _run(["grim", str(out_png)], env)
        if r.returncode != 0 or not out_png.is_file():
            return {"name": name, "ok": False, "error": (r.stderr or "grim failed").strip()}
        return {"name": name, "ok": True, "png": str(out_png), "filename": spec["filename"], "title": spec["title"]}
    finally:
        if spec.get("close"):
            _run(spec["close"], env)
        if proc is not None:
            try:
                os.killpg(proc.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
        time.sleep(0.4)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Capture neutral demo screenshots inside a disposable Obuntu VM")
    ap.add_argument("--disposable-vm", action="store_true", help="Required safety acknowledgement")
    ap.add_argument("--out", required=True, help="Output directory inside the VM")
    ap.add_argument("--shots", default=",".join(SHOT_SPECS), help="Comma-separated shot names")
    ap.add_argument("--seed-only", action="store_true", help="Seed neutral demo data without capturing")
    args = ap.parse_args(argv)

    why = refusal(args.disposable_vm)
    if why:
        print(f"site_demo_shots: {why}", file=sys.stderr)
        return 2

    out_dir = pathlib.Path(args.out)
    out_dir.mkdir(parents=True, exist_ok=True)
    seeded = seed_neutral_demo(pathlib.Path.home())
    if args.seed_only:
        print(json.dumps({"ok": True, "seeded": seeded}))
        return 0

    env = _env_with_wayland()
    if shutil.which("obuntu-theme-set"):
        _run(["obuntu-theme-set", "obuntu-obsidian"], env)
        time.sleep(0.5)
        if shutil.which("makoctl"):
            _run(["makoctl", "dismiss", "-a"], env)
            time.sleep(0.2)

    requested = [s.strip() for s in args.shots.split(",") if s.strip()]
    unknown = [s for s in requested if s not in SHOT_SPECS]
    if unknown:
        print(f"site_demo_shots: unknown shots: {', '.join(unknown)}", file=sys.stderr)
        return 2

    results = [capture_shot(name, out_dir, env) for name in requested]
    manifest = {"seeded": seeded, "results": results}
    (out_dir / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print(json.dumps(manifest, indent=2))
    return 0 if all(r.get("ok") for r in results) else 1


if __name__ == "__main__":
    raise SystemExit(main())
