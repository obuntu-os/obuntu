#!/usr/bin/env python3
"""Host runner for capturing neutral Obuntu website screenshots in a throwaway practice VM.

Boots ONE software-only clone via tools/vm/obuntu_vm.py (`--cpus 4 --mem-mb 4096`), deploys the
current repo's `overlay/` inside the VM, runs `guest/site_demo_shots.py` with neutral synthetic
demo data, pulls the PNGs back, validates they are non-blank, converts them to crisp WebP
(`quality=85`) into `--out-dir`, and ALWAYS destroys the clone in `finally`.

Never touches the host display or captures any real desktop.
"""
from __future__ import annotations

import argparse
import json
import pathlib
import subprocess
import sys
from typing import Any

HERE = pathlib.Path(__file__).resolve().parent
REPO = HERE.parents[1]
VM_CLI = HERE / "obuntu_vm.py"
GUEST_SCRIPT = HERE / "guest" / "site_demo_shots.py"
VM_GUARD = HERE / "guest" / "vm_guard.py"


def convert_and_validate_png(png_path: pathlib.Path, webp_path: pathlib.Path, quality: int = 85) -> dict[str, Any]:
    """Validate a captured PNG is non-blank and convert to WebP."""
    from PIL import Image, ImageStat

    with Image.open(png_path) as im:
        rgb = im.convert("RGB")
        w, h = rgb.size
        stat = ImageStat.Stat(rgb)
        max_std = max(stat.stddev)
        if w < 640 or h < 360:
            raise ValueError(f"{png_path.name}: image too small ({w}x{h})")
        if max_std < 3.0:
            raise ValueError(f"{png_path.name}: image appears blank/flat (stddev={max_std:.2f})")
        webp_path.parent.mkdir(parents=True, exist_ok=True)
        rgb.save(webp_path, format="WEBP", quality=quality, method=6)
        return {"width": w, "height": h, "bytes": webp_path.stat().st_size, "stddev": round(max_std, 2)}


def build_plan(clone_name: str, shots: list[str], out_dir: pathlib.Path, cpus: int, mem_mb: int) -> dict[str, Any]:
    return {
        "clone": clone_name,
        "cpus": cpus,
        "mem_mb": mem_mb,
        "shots": shots,
        "out_dir": str(out_dir),
        "guest_files": [str(VM_GUARD), str(GUEST_SCRIPT)],
        "commands": [
            [sys.executable, str(VM_CLI), "clone", clone_name],
            [sys.executable, str(VM_CLI), "boot", clone_name, "--cpus", str(cpus), "--mem-mb", str(mem_mb)],
            [sys.executable, str(VM_CLI), "destroy", clone_name],
        ],
    }


def _vm(*args: str, check: bool = True) -> subprocess.CompletedProcess[str]:
    return subprocess.run([sys.executable, str(VM_CLI), *args], capture_output=True, text=True, check=check)


def run_capture(clone_name: str, shots: list[str], out_dir: pathlib.Path, cpus: int, mem_mb: int) -> dict[str, Any]:
    status = json.loads(_vm("status").stdout)
    if status.get("running"):
        raise RuntimeError(f"another VM is already running: {status['running']}; wait until the VM slot is free")

    out_dir.mkdir(parents=True, exist_ok=True)
    cloned = False
    try:
        _vm("clone", clone_name)
        cloned = True
        _vm("boot", clone_name, "--cpus", str(cpus), "--mem-mb", str(mem_mb))
        _vm("ssh", clone_name, "mkdir -p /tmp/site-shots/guest /tmp/site-shots/out")
        _vm("push", clone_name, str(VM_GUARD), "/tmp/site-shots/guest/vm_guard.py")
        _vm("push", clone_name, str(GUEST_SCRIPT), "/tmp/site-shots/guest/site_demo_shots.py")
        cmd = (
            "OBUNTU_DATAGEN_DISPOSABLE=1 python3 /tmp/site-shots/guest/site_demo_shots.py "
            f"--disposable-vm --out /tmp/site-shots/out --shots {','.join(shots)}"
        )
        r = _vm("ssh", clone_name, cmd, check=False)
        if r.returncode != 0:
            raise RuntimeError(f"guest capture failed (exit {r.returncode}): {(r.stderr or r.stdout)[-800:]}")
        manifest = json.loads(r.stdout)
        converted = []
        for item in manifest.get("results", []):
            if not item.get("ok"):
                continue
            local_png = out_dir / f"{item['name']}.png"
            _vm("pull", clone_name, item["png"], str(local_png))
            local_webp = out_dir / item["filename"]
            meta = convert_and_validate_png(local_png, local_webp)
            local_png.unlink(missing_ok=True)
            converted.append({**item, "webp": str(local_webp), **meta})
        return {"ok": True, "converted": converted}
    finally:
        if cloned:
            _vm("destroy", clone_name, check=False)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Capture neutral demo WebP screenshots in a throwaway practice VM")
    ap.add_argument("--clone", default="site-shots-demo", help="Disposable clone name")
    ap.add_argument("--shots", default="phone,doctor,enterprise,all-apps", help="Comma-separated shots")
    ap.add_argument("--out-dir", default=str(REPO / "build" / "site-shots"), help="Staging output directory")
    ap.add_argument("--cpus", type=int, default=4)
    ap.add_argument("--mem-mb", type=int, default=4096)
    ap.add_argument("--dry-run", action="store_true", help="Print capture plan without starting a VM")
    args = ap.parse_args(argv)

    shots = [s.strip() for s in args.shots.split(",") if s.strip()]
    out_dir = pathlib.Path(args.out_dir)
    if args.dry_run:
        print(json.dumps(build_plan(args.clone, shots, out_dir, args.cpus, args.mem_mb), indent=2))
        return 0
    res = run_capture(args.clone, shots, out_dir, args.cpus, args.mem_mb)
    print(json.dumps(res, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
