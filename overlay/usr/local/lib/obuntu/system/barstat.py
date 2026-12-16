#!/usr/bin/env python3
"""Live stats for the top bar: one JSON line every N seconds (default 3).

    {"cpu": 37, "mem": 61, "gpus": [{"vendor": "nvidia", "util": 98, "asleep": false, ...}, ...]}

Cheap on purpose: /proc/stat + /proc/meminfo deltas, GPU counters from gpustat.Sampler
(no extra sleeps; a runtime-suspended NVIDIA/AMD card is never woken).
"""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import gpustat  # noqa: E402


def cpu_times():
    with open("/proc/stat") as f:
        v = [int(x) for x in f.readline().split()[1:]]
    idle = v[3] + (v[4] if len(v) > 4 else 0)
    return sum(v), idle


def mem_pct():
    m = {}
    with open("/proc/meminfo") as f:
        for line in f:
            k, _, rest = line.partition(":")
            m[k] = int(rest.split()[0])
    tot = m.get("MemTotal", 0)
    return round(100 * (tot - m.get("MemAvailable", tot)) / tot) if tot else 0


def main(argv=None):
    args = sys.argv[1:] if argv is None else argv
    every = max(1.0, float(args[0])) if args else 3.0
    s = gpustat.Sampler()
    s.read(settle=0.2)
    prev = cpu_times()
    try:
        while True:
            time.sleep(every)
            cur = cpu_times()
            dt, di = cur[0] - prev[0], cur[1] - prev[1]
            prev = cur
            cpu = round(100 * (1 - di / dt)) if dt > 0 else 0
            gs = [{k: g[k] for k in ("vendor", "kind", "name", "util", "asleep", "temp_c", "mem_used_mb", "mem_total_mb")}
                  for g in s.read()]
            print(json.dumps({"cpu": max(0, min(100, cpu)), "mem": mem_pct(), "gpus": gs}), flush=True)
    except (KeyboardInterrupt, BrokenPipeError):
        return 0


if __name__ == "__main__":
    sys.exit(main())
