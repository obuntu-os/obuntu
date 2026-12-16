#!/usr/bin/env python3
"""Usage of every GPU in the machine (NVIDIA, AMD, Intel i915 / xe), without root.

    gpustat.py --json            one snapshot (JSON list)
    gpustat.py --watch 3         one JSON line every 3 s (the top bar keeps this running)

Each GPU: {"id", "vendor", "name", "kind": "discrete"|"integrated", "util" (0-100 or None),
           "asleep", "mem_used_mb", "mem_total_mb", "temp_c", "freq_mhz", "max_freq_mhz", "source"}

How busy each one is:
  NVIDIA  nvidia-smi, but ONLY when the card is already awake (runtime_status != suspended):
          querying a runtime-suspended laptop dGPU would wake it and cost battery.
  AMD     /sys/class/drm/cardN/device/gpu_busy_percent (+ VRAM, hwmon temperature)
  Intel   share of time NOT in the RC6 sleep state between two samples
          (i915: gt/gt0/rc6_residency_ms, xe: device/tile0/gt0/gtidle/idle_residency_ms)
"""
from __future__ import annotations

import glob
import json
import os
import pathlib
import shutil
import subprocess
import sys
import time
from typing import Any

DRM = pathlib.Path("/sys/class/drm")
VENDORS = {"0x10de": "nvidia", "0x1002": "amd", "0x8086": "intel"}


def _read(p: pathlib.Path | str) -> str:
    try:
        return pathlib.Path(p).read_text().strip()
    except OSError:
        return ""


def _num(s: str) -> float | None:
    try:
        return float(s)
    except (TypeError, ValueError):
        return None


def cards() -> list[dict[str, Any]]:
    out = []
    for card in sorted(DRM.glob("card[0-9]*")):
        if "-" in card.name:
            continue                         # connectors (card1-eDP-1)
        dev = card / "device"
        vendor = VENDORS.get(_read(dev / "vendor"))
        if not vendor:
            continue
        driver = os.path.basename(os.path.realpath(dev / "driver")) if (dev / "driver").exists() else ""
        out.append({"card": card, "dev": dev, "vendor": vendor, "driver": driver,
                    "pci": os.path.basename(os.path.realpath(dev))})
    return out


def _pretty_name(pci: str, vendor: str) -> str:
    if shutil.which("lspci"):
        try:
            r = subprocess.run(["lspci", "-s", pci], capture_output=True, text=True, timeout=1)
            line = r.stdout.strip()
            if ":" in line:
                name = line.split(": ", 1)[-1]
                for junk in ("Corporation ", "Advanced Micro Devices, Inc. ", "[AMD/ATI] ", " (rev", "Generation "):
                    name = name.split(" (rev")[0] if junk == " (rev" else name.replace(junk, "")
                return name.replace("Intel ", "Intel ").strip()[:60]
        except (OSError, subprocess.TimeoutExpired):
            pass
    return {"nvidia": "NVIDIA GPU", "amd": "AMD GPU", "intel": "Intel graphics"}[vendor]


def _intel_idle_ms(c: dict[str, Any]) -> float | None:
    for p in (c["card"] / "gt/gt0/rc6_residency_ms", c["card"] / "power/rc6_residency_ms",
              c["dev"] / "tile0/gt0/gtidle/idle_residency_ms"):
        v = _num(_read(p))
        if v is not None:
            return v
    return None


def _intel_freq(c: dict[str, Any]) -> tuple[float | None, float | None]:
    act = _num(_read(c["card"] / "gt_act_freq_mhz")) or _num(_read(c["dev"] / "tile0/gt0/freq0/act_freq"))
    mx = _num(_read(c["card"] / "gt_max_freq_mhz")) or _num(_read(c["dev"] / "tile0/gt0/freq0/max_freq"))
    return act, mx


def _hwmon_temp(dev: pathlib.Path) -> float | None:
    for t in glob.glob(str(dev / "hwmon/hwmon*/temp1_input")):
        v = _num(_read(t))
        if v is not None:
            return round(v / 1000, 1)
    return None


def _nvidia_smi() -> dict[str, dict[str, Any]]:
    """pci bus id (lower-case, 0000:01:00.0) -> stats."""
    if not shutil.which("nvidia-smi"):
        return {}
    try:
        r = subprocess.run(["nvidia-smi", "--query-gpu=pci.bus_id,name,utilization.gpu,memory.used,memory.total,temperature.gpu",
                            "--format=csv,noheader,nounits"], capture_output=True, text=True, timeout=2)
    except (OSError, subprocess.TimeoutExpired):
        return {}
    out = {}
    for line in r.stdout.splitlines():
        f = [x.strip() for x in line.split(",")]
        if len(f) < 6:
            continue
        bus = f[0].lower()
        if bus.count(":") == 2 and len(bus.split(":")[0]) == 8:
            bus = bus[4:]                     # 00000000:01:00.0 -> 0000:01:00.0
        out[bus] = {"name": f[1].replace("NVIDIA ", "").replace(" Generation", ""), "util": _num(f[2]), "mem_used_mb": _num(f[3]),
                    "mem_total_mb": _num(f[4]), "temp_c": _num(f[5])}
    return out


class Sampler:
    """Keeps the previous Intel idle counters so --watch needs no extra sleep."""

    def __init__(self):
        self.prev: dict[str, tuple[float, float]] = {}
        self.names: dict[str, str] = {}

    def read(self, settle: float = 0.0) -> list[dict[str, Any]]:
        cs = cards()
        now = time.monotonic()
        if settle and any(c["vendor"] == "intel" and c["pci"] not in self.prev for c in cs):
            for c in cs:
                if c["vendor"] == "intel":
                    idle = _intel_idle_ms(c)
                    if idle is not None:
                        self.prev[c["pci"]] = (now, idle)
            time.sleep(settle)
            now = time.monotonic()
        smi = None
        gpus = []
        for c in cs:
            name = self.names.get(c["pci"]) or _pretty_name(c["pci"], c["vendor"])
            self.names[c["pci"]] = name
            g: dict[str, Any] = {"id": c["pci"], "vendor": c["vendor"], "name": name, "driver": c["driver"],
                                 "kind": "integrated" if c["vendor"] == "intel" else "discrete",
                                 "util": None, "asleep": False, "mem_used_mb": None, "mem_total_mb": None,
                                 "temp_c": None, "freq_mhz": None, "max_freq_mhz": None, "source": ""}
            status = _read(c["dev"] / "power/runtime_status")
            if c["vendor"] == "nvidia":
                g["asleep"] = status == "suspended"
                if not g["asleep"]:
                    smi = _nvidia_smi() if smi is None else smi
                    s = smi.get(c["pci"].lower())
                    if s:
                        g.update({k: v for k, v in s.items() if v is not None})
                        g["source"] = "nvidia-smi"
            elif c["vendor"] == "amd":
                g["asleep"] = status == "suspended"
                if not g["asleep"]:
                    g["util"] = _num(_read(c["dev"] / "gpu_busy_percent"))
                    used, tot = _num(_read(c["dev"] / "mem_info_vram_used")), _num(_read(c["dev"] / "mem_info_vram_total"))
                    if tot:
                        g["mem_used_mb"], g["mem_total_mb"] = round((used or 0) / 2**20), round(tot / 2**20)
                    g["temp_c"] = _hwmon_temp(c["dev"])
                    g["source"] = "sysfs"
            else:
                idle = _intel_idle_ms(c)
                if idle is not None:
                    prev = self.prev.get(c["pci"])
                    if prev and now > prev[0]:
                        dt_ms = (now - prev[0]) * 1000
                        g["util"] = max(0.0, min(100.0, 100.0 * (1 - (idle - prev[1]) / dt_ms)))
                    self.prev[c["pci"]] = (now, idle)
                g["freq_mhz"], g["max_freq_mhz"] = _intel_freq(c)
                g["source"] = "rc6"
            if isinstance(g["temp_c"], float):
                g["temp_c"] = int(round(g["temp_c"]))
            if isinstance(g["util"], float):
                g["util"] = int(round(g["util"]))
            for k in ("mem_used_mb", "mem_total_mb", "freq_mhz", "max_freq_mhz"):
                if isinstance(g[k], float):
                    g[k] = int(g[k])
            gpus.append(g)
        # discrete first: it is the one people mean by "the GPU"
        gpus.sort(key=lambda x: (x["kind"] != "discrete", x["id"]))
        return gpus


def snapshot() -> list[dict[str, Any]]:
    return Sampler().read(settle=0.15)


def main(argv: list[str] | None = None) -> int:
    args = sys.argv[1:] if argv is None else argv
    if args[:1] == ["--watch"]:
        every = float(args[1]) if len(args) > 1 else 3.0
        s = Sampler()
        s.read(settle=0.15)
        try:
            while True:
                print(json.dumps({"ts": time.time(), "gpus": s.read()}), flush=True)
                time.sleep(max(0.5, every))
        except (KeyboardInterrupt, BrokenPipeError):
            return 0
    print(json.dumps(snapshot(), indent=None if "--json" in args else 2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
