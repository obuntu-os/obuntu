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
import shutil
import sys
import tempfile
from typing import Any

HERE = pathlib.Path(__file__).resolve().parent
REPO = HERE.parents[1]
if str(HERE) not in sys.path:
    sys.path.insert(0, str(HERE))
import obuntu_vm as VM  # noqa: E402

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


def run_capture(
    clone_name: str,
    shots: list[str],
    out_dir: pathlib.Path,
    cpus: int,
    mem_mb: int,
    *,
    vm_dir: pathlib.Path | None = None,
    sync: bool = True,
) -> dict[str, Any]:
    vdir = vm_dir or VM.DEFAULT_DIR
    out_dir.mkdir(parents=True, exist_ok=True)
    cloned = False
    try:
        VM.clone(vdir, clone_name)
        cloned = True
        with VM.vm_lock(vdir):
            VM.boot(vdir, clone_name, cpus=cpus, mem_mb=mem_mb)
            VM.wait_for_session(vdir, clone_name)
            if sync:
                VM.sync_overlay(vdir, clone_name, REPO / "overlay")
            VM.ssh(vdir, clone_name, ["mkdir", "-p", "/tmp/site-shots/guest", "/tmp/site-shots/out"])
            VM.push(vdir, clone_name, [str(VM_GUARD), str(GUEST_SCRIPT)], "/tmp/site-shots/guest/")
            cmd = [
                "env",
                "OBUNTU_DATAGEN_DISPOSABLE=1",
                "python3",
                "/tmp/site-shots/guest/site_demo_shots.py",
                "--disposable-vm",
                "--out",
                "/tmp/site-shots/out",
                "--shots",
                ",".join(shots),
            ]
            r = VM.ssh(vdir, clone_name, cmd, check=False, timeout=300)
            if r.returncode != 0:
                raise RuntimeError(f"guest capture failed (exit {r.returncode}): {(r.stderr or r.stdout)[-800:]}")
            manifest = json.loads(r.stdout)
            converted = []
            with tempfile.TemporaryDirectory(prefix="obuntu-site-shots-") as td:
                pull_root = pathlib.Path(td)
                VM.pull_tar(vdir, clone_name, "/tmp/site-shots/out", pull_root)
                for item in manifest.get("results", []):
                    if not item.get("ok"):
                        continue
                    local_png = pull_root / pathlib.Path(item["png"]).name
                    local_webp = out_dir / item["filename"]
                    meta = convert_and_validate_png(local_png, local_webp)
                    entry: dict[str, Any] = {**item, "webp": str(local_webp), **meta}
                    png_name = item.get("png_filename")
                    if png_name:
                        dest_png = out_dir / png_name
                        dest_png.parent.mkdir(parents=True, exist_ok=True)
                        shutil.copy2(local_png, dest_png)
                        entry["png_out"] = str(dest_png)
                    converted.append(entry)
            return {"ok": True, "converted": converted}
    finally:
        if cloned:
            VM.destroy(vdir, clone_name)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Capture neutral demo WebP screenshots in a throwaway practice VM")
    ap.add_argument("--clone", default="site-shots-demo", help="Disposable clone name")
    ap.add_argument("--shots", default="desktop,phone,doctor,enterprise,all-apps", help="Comma-separated shots")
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
