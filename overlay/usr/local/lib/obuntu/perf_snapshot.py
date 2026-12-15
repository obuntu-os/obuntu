#!/usr/bin/env python3
"""One JSON line of live system stats for the top-bar Performance panel.

CPU use is measured over a short window (not ps's lifetime average), processes
are grouped by app so a browser shows as one row, and the NVIDIA GPU is only
queried when it is already awake: running nvidia-smi on a runtime-suspended
dGPU would wake it and cost battery.
"""
import glob
import json
import os
import shutil
import subprocess
import time

WINDOW = 0.4
HZ = os.sysconf("SC_CLK_TCK")
PAGE_KB = os.sysconf("SC_PAGE_SIZE") // 1024
NCPU = os.cpu_count() or 1


def cpu_times():
    with open("/proc/stat") as f:
        v = [int(x) for x in f.readline().split()[1:]]
    idle = v[3] + (v[4] if len(v) > 4 else 0)
    return sum(v[:8]), idle


def proc_ticks():
    out = {}
    for d in os.listdir("/proc"):
        if not d.isdigit():
            continue
        try:
            with open(f"/proc/{d}/stat") as f:
                s = f.read()
            # comm may contain spaces/parens: split after the last ')'
            rest = s[s.rindex(")") + 2:].split()
            out[int(d)] = int(rest[11]) + int(rest[12])
        except (OSError, ValueError, IndexError):
            pass
    return out


def proc_info(pid):
    try:
        with open(f"/proc/{pid}/comm") as f:
            comm = f.read().strip()
        st = os.stat(f"/proc/{pid}")
        with open(f"/proc/{pid}/statm") as f:
            rss_kb = int(f.read().split()[1]) * PAGE_KB
        return comm, st.st_uid, rss_kb
    except (OSError, ValueError, IndexError):
        return None


# Friendlier names for common multi-process apps
ALIASES = {
    "brave": "Brave", "brave-browser": "Brave", "chrome": "Chrome", "chromium": "Chromium",
    "firefox": "Firefox", "Isolated Web Co": "Firefox", "Web Content": "Firefox",
    "code": "VS Code", "electron": "Electron", "ghostty": "Ghostty", "foot": "Foot",
    "quickshell": "Obuntu shell", "qs": "Obuntu shell", "Hyprland": "Hyprland",
    "claude": "Claude", "node": "Node.js", "python3": "Python", "ollama": "Ollama",
}


def gpu():
    status = ""
    for p in glob.glob("/sys/bus/pci/drivers/nvidia/0000:*/power/runtime_status"):
        try:
            status = open(p).read().strip()
        except OSError:
            pass
    if not status:
        return None
    g = {"name": "NVIDIA", "asleep": status == "suspended"}
    if not g["asleep"] and shutil.which("nvidia-smi"):
        try:
            r = subprocess.run(
                ["nvidia-smi", "--query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu",
                 "--format=csv,noheader,nounits"], capture_output=True, text=True, timeout=2)
            f = [x.strip() for x in r.stdout.splitlines()[0].split(",")]
            g.update(name=f[0].replace("NVIDIA ", ""), util=int(f[1]), mem_used_mb=int(f[2]),
                     mem_total_mb=int(f[3]), temp_c=int(f[4]))
        except Exception:
            pass
    return g


def temp_c():
    best = None
    for h in glob.glob("/sys/class/hwmon/hwmon*"):
        try:
            name = open(f"{h}/name").read().strip()
        except OSError:
            continue
        if name in ("coretemp", "k10temp", "zenpower", "cpu_thermal"):
            for lbl in sorted(glob.glob(f"{h}/temp*_label")) or [f"{h}/temp1_label"]:
                inp = lbl.replace("_label", "_input")
                try:
                    label = open(lbl).read().strip() if os.path.exists(lbl) else ""
                    if not label or label.startswith(("Package", "Tctl", "Tdie")):
                        return round(int(open(inp).read()) / 1000)
                    best = best or round(int(open(inp).read()) / 1000)
                except (OSError, ValueError):
                    pass
    return best


def meminfo():
    m = {}
    with open("/proc/meminfo") as f:
        for line in f:
            k, v = line.split(":", 1)
            m[k] = int(v.split()[0])
    total = m["MemTotal"]
    used = total - m.get("MemAvailable", m.get("MemFree", 0))
    swap_used = m.get("SwapTotal", 0) - m.get("SwapFree", 0)
    return {"total_mb": total // 1024, "used_mb": used // 1024, "pct": round(100 * used / total),
            "swap_total_mb": m.get("SwapTotal", 0) // 1024, "swap_used_mb": swap_used // 1024}


def main():
    t0, i0 = cpu_times()
    p0 = proc_ticks()
    time.sleep(WINDOW)
    t1, i1 = cpu_times()
    p1 = proc_ticks()
    dt = max(1, t1 - t0)
    cpu = round(100 * (1 - (i1 - i0) / dt))

    me = os.getuid()
    groups = {}
    for pid, ticks in p1.items():
        info = proc_info(pid)
        if not info:
            continue
        comm, uid, rss = info
        name = ALIASES.get(comm, comm)
        # % of the whole machine, like the CPU figure above
        pc = 100 * (ticks - p0.get(pid, ticks)) / (HZ * WINDOW * NCPU)
        # One row per app; only the user's own processes can be ended from it
        g = groups.setdefault(name, {"name": name, "cpu": 0.0, "rss_mb": 0, "pids": [], "count": 0, "mine": False})
        g["cpu"] += pc
        g["rss_mb"] += rss // 1024
        g["count"] += 1
        if uid == me:
            g["pids"].append(pid)
            g["mine"] = True

    apps = sorted(groups.values(), key=lambda g: (g["cpu"], g["rss_mb"]), reverse=True)
    top_cpu = [g for g in apps if g["cpu"] >= 0.5][:5]
    seen = {id(g) for g in top_cpu}
    by_mem = sorted(groups.values(), key=lambda g: g["rss_mb"], reverse=True)
    top = top_cpu + [g for g in by_mem if id(g) not in seen][: max(0, 6 - len(top_cpu))]
    for g in top:
        g["cpu"] = round(g["cpu"], 1)

    with open("/proc/loadavg") as f:
        load = float(f.read().split()[0])
    with open("/proc/uptime") as f:
        up = int(float(f.read().split()[0]))
    du = shutil.disk_usage("/")

    print(json.dumps({
        "cpu": max(0, min(100, cpu)), "cpus": NCPU, "load": load, "uptime_s": up,
        "temp_c": temp_c(), "mem": meminfo(), "gpu": gpu(),
        "disk": {"pct": round(100 * du.used / du.total), "free_gb": round(du.free / 1e9, 1)},
        "apps": top,
    }), flush=True)


if __name__ == "__main__":
    main()
