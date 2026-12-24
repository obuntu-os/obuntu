#!/usr/bin/env python3
"""obuntu-bench: repeatable speed tests anyone can run on Obuntu or any other Linux.

It changes nothing and sends nothing. Temporary test files are deleted as soon as
each measurement finishes. The report holds the computer's make, model, processor,
memory, OS, desktop and the measured numbers. Never: names, hostnames, serial
numbers, IP/MAC addresses, networks, accounts or open user apps.
"""
from __future__ import annotations

import argparse
import datetime
import hashlib
import json
import os
import pathlib
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.parse
import zlib

SCHEMA = 1
REPO = "https://github.com/obuntu-os/obuntu"

# Allow-list of desktop shell, compositor, audio and portal process names.
# User apps (browsers, editors, chat) are never read or named.
DESKTOP_EXACT = {
    "Hyprland", "quickshell", "mako", "hypridle", "hyprlock", "wlsunset",
    "pipewire", "pipewire-pulse", "wireplumber", "waybar", "sway", "dunst",
    "swaync", "gnome-shell", "kwin_wayland", "kwin_x11", "plasmashell",
    "xfwm4", "xfce4-panel", "cinnamon", "mate-panel", "hyprpaper",
    "swww-daemon", "awww-daemon", "cliphist", "wl-paste", "waypilot-core",
}
DESKTOP_PREFIXES = ("xdg-desktop-por", "obuntu-")
JUNK = {
    "", "to be filled by oem", "system product name", "system manufacturer",
    "default string", "not applicable", "none", "o.e.m", "oem", "system version",
}


def clean(s: str, n: int = 90) -> str:
    """Plain hardware/OS strings, stripped of anything that identifies one computer."""
    s = re.sub(r"\b(?:[0-9A-Fa-f]{2}[:-]){5}[0-9A-Fa-f]{2}\b|\b\d{1,3}(?:\.\d{1,3}){3}\b|\S+@\S+", "", s)
    s = " ".join(w for w in s.split() if not (len(w) >= 10 and sum(c.isdigit() for c in w) >= 4 and w.isalnum()))
    s = re.sub(r"\(R\)|\(TM\)|\(tm\)|\(rev [0-9a-f]+\)|\bCorporation\b|\bInc\.?|\bCo\.,? Ltd\.?|\bSemiconductor\b", "", s)
    s = re.sub(r"[^\w .,+()/&\[\]-]", "", s)
    return re.sub(r"\s+", " ", s).strip(" .,-")[:n]


def is_desktop_proc(comm: str) -> bool:
    return comm in DESKTOP_EXACT or any(comm.startswith(p) for p in DESKTOP_PREFIXES)


class Machine:
    """All OS reads go through here, so unit tests can pass a synthetic computer."""

    def __init__(self, root: str = "/"):
        self.root = pathlib.Path(root)

    def path(self, p: str) -> pathlib.Path:
        return self.root / p.lstrip("/")

    def read(self, p: str) -> str:
        try:
            return self.path(p).read_text(errors="replace").strip()
        except OSError:
            return ""

    def run(self, *cmd: str, timeout: float = 10) -> tuple[int, str]:
        try:
            r = subprocess.run(
                cmd, capture_output=True, text=True, errors="replace",
                timeout=timeout, stdin=subprocess.DEVNULL,
                env={**os.environ, "LC_ALL": "C"},
            )
            return r.returncode, r.stdout
        except (OSError, subprocess.SubprocessError):
            return -1, ""

    def pids(self) -> list[int]:
        out = []
        try:
            for e in os.scandir(self.path("/proc")):
                if e.name.isdigit():
                    out.append(int(e.name))
        except OSError:
            pass
        return out

    def clk_tck(self) -> int:
        try:
            return int(os.sysconf("SC_CLK_TCK"))
        except (AttributeError, OSError, ValueError):
            return 100

    def env(self, key: str, default: str = "") -> str:
        return os.environ.get(key, default)

    def which(self, name: str) -> str | None:
        return shutil.which(name)

    def sleep(self, secs: float) -> None:
        if secs > 0:
            time.sleep(secs)


def parse_duration_s(raw: str) -> float | None:
    """Parse systemd-analyze durations like '4.710s', '1min 2.345s', '842ms' into seconds."""
    s = raw.strip()
    total = 0.0
    matched = False
    for val, unit in re.findall(r"(\d+(?:\.\d+)?)\s*(min|ms|us|s)\b", s):
        matched = True
        v = float(val)
        if unit == "min":
            total += v * 60.0
        elif unit == "s":
            total += v
        elif unit == "ms":
            total += v / 1000.0
        elif unit == "us":
            total += v / 1_000_000.0
    return round(total, 2) if matched else None


def parse_boot(text: str, encrypted: bool = False) -> dict:
    """Parse `systemd-analyze time` output into structured seconds."""
    out: dict = {}
    for val, label in re.findall(r"([0-9.minsu\s]+?)\s*\((firmware|loader|kernel|initrd|userspace)\)", text):
        sec = parse_duration_s(val)
        if sec is not None:
            out[f"{label}_s"] = sec
    m_tot = re.search(r"=\s*([0-9.minsu\s]+?)(?:\n|$)", text)
    if m_tot:
        sec = parse_duration_s(m_tot.group(1))
        if sec is not None:
            out["total_s"] = sec
    m_gfx = re.search(r"graphical\.target reached after\s+([0-9.minsu\s]+?)\s+in userspace", text)
    if m_gfx:
        sec = parse_duration_s(m_gfx.group(1))
        if sec is not None:
            out["graphical_userspace_s"] = sec
    if "kernel_s" in out and "graphical_userspace_s" in out:
        out["kernel_to_desktop_s"] = round(out["kernel_s"] + out["graphical_userspace_s"], 2)
    elif "kernel_s" in out and "userspace_s" in out:
        out["kernel_to_desktop_s"] = round(out["kernel_s"] + out["userspace_s"], 2)
    if encrypted:
        out["disk_encrypted"] = True
    return out


def _proc_pss_kib(m: Machine, pid: int) -> int | None:
    rollup = m.read(f"/proc/{pid}/smaps_rollup")
    if rollup:
        hit = re.search(r"^Pss:\s+(\d+)\s+kB", rollup, re.M)
        if hit:
            return int(hit.group(1))
    status = m.read(f"/proc/{pid}/status")
    if status:
        hit = re.search(r"^VmRSS:\s+(\d+)\s+kB", status, re.M)
        if hit:
            return int(hit.group(1))
    return None


def _proc_cpu_ticks(m: Machine, pid: int) -> int | None:
    stat = m.read(f"/proc/{pid}/stat")
    if not stat or ")" not in stat:
        return None
    rest = stat.rsplit(")", 1)[1].split()
    if len(rest) < 13:
        return None
    try:
        # After '(comm)', index 11 is utime (field 14) and 12 is stime (field 15).
        return int(rest[11]) + int(rest[12])
    except ValueError:
        return None


def measure_desktop(m: Machine, cpu_window: float = 2.0) -> dict:
    """Measure desktop stack memory (PSS) and idle CPU % across allow-listed processes."""
    procs: list[tuple[int, str]] = []
    for pid in m.pids():
        comm = m.read(f"/proc/{pid}/comm")
        if comm and is_desktop_proc(comm):
            procs.append((pid, comm))

    by_name: dict[str, int] = {}
    counted = 0
    for pid, comm in procs:
        kib = _proc_pss_kib(m, pid)
        if kib is not None:
            by_name[comm] = by_name.get(comm, 0) + kib
            counted += 1

    # Sample CPU ticks over cpu_window seconds.
    t0_ticks = {pid: t for pid, _ in procs if (t := _proc_cpu_ticks(m, pid)) is not None}
    t0 = time.monotonic()
    m.sleep(cpu_window)
    dt = max(time.monotonic() - t0, 1e-6)
    cpu_pct: float | None = None
    if cpu_window > 0 and t0_ticks:
        delta = 0
        for pid, start_ticks in t0_ticks.items():
            end_ticks = _proc_cpu_ticks(m, pid)
            if end_ticks is not None and end_ticks >= start_ticks:
                delta += end_ticks - start_ticks
        cpu_pct = round((delta / m.clk_tck()) / dt * 100.0, 2)

    meminfo = {}
    for line in m.read("/proc/meminfo").splitlines():
        hit = re.match(r"^(\w+):\s+(\d+)\s+kB", line)
        if hit:
            meminfo[hit.group(1)] = int(hit.group(2))
    total_kib = meminfo.get("MemTotal", 0)
    avail_kib = meminfo.get("MemAvailable", 0)
    used_kib = max(0, total_kib - avail_kib) if total_kib else 0

    zram_kib = 0
    for line in m.read("/proc/swaps").splitlines()[1:]:
        parts = line.split()
        if len(parts) >= 4 and "zram" in parts[0] and parts[3].isdigit():
            zram_kib += int(parts[3])

    top = sorted(
        ((name, round(kib / 1024.0, 1)) for name, kib in by_name.items()),
        key=lambda x: (-x[1], x[0]),
    )[:8]

    res: dict = {
        "desktop_pss_mb": round(sum(by_name.values()) / 1024.0, 1),
        "desktop_processes": counted,
        "components_mb": {k: v for k, v in top},
        "system_used_mb": round(used_kib / 1024.0),
        "system_total_mb": round(total_kib / 1024.0),
    }
    if zram_kib:
        res["zram_used_mb"] = round(zram_kib / 1024.0)
    if cpu_pct is not None:
        res["desktop_idle_cpu_pct"] = cpu_pct
    return res


def detect_fstype(m: Machine, directory: pathlib.Path) -> str:
    """Find the filesystem type backing `directory` from /proc/mounts."""
    resolved = str(directory.resolve())
    best_len = -1
    best_fs = ""
    for line in m.read("/proc/mounts").splitlines():
        parts = line.split()
        if len(parts) < 3:
            continue
        mnt, fstype = parts[1].replace("\\040", " "), parts[2]
        if resolved == mnt or (mnt == "/" and resolved.startswith("/")) or resolved.startswith(mnt.rstrip("/") + "/"):
            if len(mnt) > best_len:
                best_len = len(mnt)
                best_fs = fstype
    return clean(best_fs, 20)


def measure_files(work_dir: pathlib.Path, count: int = 2000, passes: int = 5) -> dict:
    """Create `count` small files, time os.scandir + stat across `passes`, clean up."""
    with tempfile.TemporaryDirectory(prefix="obuntu-bench-files-", dir=work_dir) as tmp:
        t_create0 = time.perf_counter()
        for i in range(count):
            (pathlib.Path(tmp) / f"f{i:04d}.txt").write_bytes(b"obuntu-bench\n")
        create_ms = (time.perf_counter() - t_create0) * 1000.0

        times_ms: list[float] = []
        for _ in range(max(1, passes)):
            t0 = time.perf_counter()
            n = 0
            with os.scandir(tmp) as it:
                for entry in it:
                    entry.stat(follow_symlinks=False)
                    n += 1
            times_ms.append((time.perf_counter() - t0) * 1000.0)
        med_ms = statistics.median(times_ms)
        return {
            "file_count": count,
            "create_ms": round(create_ms, 1),
            "list_stat_median_ms": round(med_ms, 2),
            "files_per_sec": round(count / max(med_ms / 1000.0, 1e-6)),
        }


def _make_incompressible_mib() -> bytes:
    """Deterministic 1 MiB non-zero, low-compressibility block (avoids sparse/zero cheats)."""
    chunks = []
    block = hashlib.sha256(b"obuntu-bench-seed-v1").digest()
    for i in range(32768):  # 32768 * 32 B = 1 MiB
        block = hashlib.sha256(block + i.to_bytes(4, "little")).digest()
        chunks.append(block)
    return b"".join(chunks)


def measure_disk(m: Machine, work_dir: pathlib.Path, size_mb: int = 64) -> dict:
    """Sequential write (with fsync) and read-back of `size_mb` MiB in `work_dir`."""
    block = _make_incompressible_mib()
    fd, path_str = tempfile.mkstemp(prefix="obuntu-bench-disk-", dir=work_dir)
    path = pathlib.Path(path_str)
    try:
        t0 = time.perf_counter()
        with os.fdopen(fd, "wb", buffering=0) as f:
            for _ in range(size_mb):
                f.write(block)
            os.fsync(f.fileno())
        write_s = max(time.perf_counter() - t0, 1e-6)

        t1 = time.perf_counter()
        total_read = 0
        with path.open("rb") as f:
            while chunk := f.read(1024 * 1024):
                total_read += len(chunk)
        read_s = max(time.perf_counter() - t1, 1e-6)
    finally:
        try:
            path.unlink()
        except OSError:
            pass

    res = {
        "size_mb": size_mb,
        "write_sync_mbs": round(size_mb / write_s, 1),
        "read_cached_mbs": round((total_read / (1024 * 1024)) / read_s, 1),
    }
    fs = detect_fstype(m, work_dir)
    if fs:
        res["filesystem"] = fs
    return res


def measure_cpu_ref(sha_mb: int = 64, zlib_mb: int = 16) -> dict:
    """Single-core SHA-256 and zlib throughput in memory (CPU reference)."""
    buf = (b"obuntu-repeatable-benchmark-line-0123456789abcdef\n" * 20972)[:1024 * 1024]
    t0 = time.perf_counter()
    h = hashlib.sha256()
    for _ in range(sha_mb):
        h.update(buf)
    h.digest()
    sha_s = max(time.perf_counter() - t0, 1e-6)

    zbuf = buf * max(1, zlib_mb)
    t1 = time.perf_counter()
    zlib.compress(zbuf, level=6)
    z_s = max(time.perf_counter() - t1, 1e-6)

    return {
        "sha256_mbs": round(sha_mb / sha_s, 1),
        "zlib_mbs": round(zlib_mb / z_s, 1),
    }


def measure_tools(m: Machine) -> dict:
    """Time fast, read-only Obuntu CLI checks when installed."""
    out: dict = {}
    if m.which("obuntu-mem"):
        t0 = time.perf_counter()
        rc, _ = m.run("obuntu-mem", "--json", timeout=10)
        if rc == 0:
            out["obuntu_mem_ms"] = round((time.perf_counter() - t0) * 1000.0, 1)
    if m.which("obuntu-hardware"):
        t0 = time.perf_counter()
        rc, _ = m.run("obuntu-hardware", "check", "--json", timeout=10)
        if rc == 0:
            out["obuntu_hwcheck_ms"] = round((time.perf_counter() - t0) * 1000.0, 1)
    return out


def machine_info(m: Machine) -> dict:
    """Non-identifying hardware & OS summary (same rules as obuntu-hardware)."""
    dmi = lambda name: clean(m.read("/sys/class/dmi/id/" + name), 60)
    maker = dmi("sys_vendor")
    if maker.lower() in JUNK:
        maker = dmi("board_vendor")
    if maker.lower() in JUNK:
        maker = "Unknown"
    model = next((v for v in (dmi("product_name"), dmi("product_family"), dmi("board_name")) if v.lower() not in JUNK), "Unknown")
    if model.lower().startswith(maker.lower() + " "):
        model = model[len(maker) + 1:].strip()

    cpu = ""
    cores = 0
    for line in m.read("/proc/cpuinfo").splitlines():
        if line.startswith("model name") and not cpu:
            cpu = clean(line.split(":", 1)[1], 90)
        elif line.startswith("processor"):
            cores += 1

    mem_kib = re.search(r"MemTotal:\s+(\d+)", m.read("/proc/meminfo"))
    mem_gb = round(int(mem_kib.group(1)) / 1048576) if mem_kib else 0

    osr = dict(
        (k, v.strip().strip('"'))
        for line in m.read("/etc/os-release").splitlines()
        if "=" in line
        for k, v in [line.split("=", 1)]
    )
    system = clean(osr.get("PRETTY_NAME", "Linux"), 60)
    if m.path("/etc/obuntu-release").exists() or m.which("obuntu-mem"):
        if "obuntu" not in system.lower():
            system = clean(f"Obuntu ({system})", 60)

    desktop = clean(m.env("XDG_CURRENT_DESKTOP") or m.env("DESKTOP_SESSION") or "Unknown", 40)
    ver = m.read("/proc/sys/kernel/osrelease")
    kernel = re.match(r"(\d+\.\d+)", ver).group(1) if re.match(r"(\d+\.\d+)", ver) else ""

    return {
        "maker": maker,
        "model": model,
        "processor": cpu,
        "threads": cores,
        "memory_gb": mem_gb,
        "system": system,
        "desktop": desktop,
        "kernel": kernel,
    }


def choose_work_dir(override: str | None) -> pathlib.Path:
    if override:
        p = pathlib.Path(override).expanduser()
        p.mkdir(parents=True, exist_ok=True)
        return p
    cache = pathlib.Path(os.environ.get("XDG_CACHE_HOME") or pathlib.Path.home() / ".cache")
    try:
        cache.mkdir(parents=True, exist_ok=True)
        if os.access(cache, os.W_OK):
            return cache
    except OSError:
        pass
    return pathlib.Path(tempfile.gettempdir())


def run_bench(
    m: Machine | None = None,
    *,
    work_dir: pathlib.Path | None = None,
    cpu_window: float = 2.0,
    file_count: int = 2000,
    disk_mb: int = 64,
    sha_mb: int = 64,
    zlib_mb: int = 16,
) -> dict:
    m = m or Machine()
    wd = work_dir or choose_work_dir(None)
    info = machine_info(m)
    rc, boot_out = m.run("systemd-analyze", "time")
    encrypted = bool(m.read("/etc/crypttab").strip())
    boot = parse_boot(boot_out, encrypted=encrypted) if rc == 0 and boot_out else {}
    desktop = measure_desktop(m, cpu_window=cpu_window)
    files = measure_files(wd, count=file_count)
    disk = measure_disk(m, wd, size_mb=disk_mb)
    cpu_ref = measure_cpu_ref(sha_mb=sha_mb, zlib_mb=zlib_mb)
    tools = measure_tools(m)

    report = {
        "schema": SCHEMA,
        "checked": datetime.date.today().isoformat(),
        "machine": info,
        "results": {
            "boot": boot,
            "desktop": desktop,
            "files": files,
            "disk": disk,
            "cpu_ref": cpu_ref,
        },
    }
    if tools:
        report["results"]["tools"] = tools
    return report


def summary_line(r: dict) -> str:
    res = r["results"]
    bits = []
    boot = res.get("boot") or {}
    if "kernel_to_desktop_s" in boot:
        bits.append(f"{boot['kernel_to_desktop_s']} s boot (kernel + desktop)")
    desk = res.get("desktop") or {}
    if "desktop_pss_mb" in desk:
        bits.append(f"{desk['desktop_pss_mb']} MB desktop RAM")
    if "desktop_idle_cpu_pct" in desk:
        bits.append(f"{desk['desktop_idle_cpu_pct']}% idle desktop CPU")
    files = res.get("files") or {}
    if "list_stat_median_ms" in files:
        bits.append(f"{files['list_stat_median_ms']} ms to list {files.get('file_count', 2000)} files")
    return ", ".join(bits) + "." if bits else "Speed tests complete."


def format_text(r: dict) -> str:
    mi = r["machine"]
    res = r["results"]
    head = f"{mi['maker']} {mi['model']}  ({mi['desktop']})"
    sub = ", ".join(x for x in (
        mi["processor"],
        f"{mi['threads']} threads" if mi.get("threads") else "",
        f"{mi['memory_gb']} GB memory" if mi.get("memory_gb") else "",
        mi["system"],
        f"Linux {mi['kernel']}" if mi.get("kernel") else "",
    ) if x)
    lines = [head, sub, ""]

    boot = res.get("boot") or {}
    if boot:
        parts = []
        if "kernel_s" in boot:
            parts.append(f"kernel {boot['kernel_s']} s")
        if "graphical_userspace_s" in boot:
            parts.append(f"userspace to desktop {boot['graphical_userspace_s']} s")
        elif "userspace_s" in boot:
            parts.append(f"userspace {boot['userspace_s']} s")
        if "initrd_s" in boot:
            note = " (includes disk password)" if boot.get("disk_encrypted") else ""
            parts.append(f"initrd {boot['initrd_s']} s{note}")
        lines.append(f"  Boot time           {boot.get('kernel_to_desktop_s', boot.get('total_s', '?'))} s  ({', '.join(parts)})")
    else:
        lines.append("  Boot time           unavailable (no systemd-analyze)")

    desk = res.get("desktop") or {}
    top = ", ".join(f"{k} {v} MB" for k, v in list((desk.get("components_mb") or {}).items())[:5])
    lines.append(f"  Desktop memory      {desk.get('desktop_pss_mb', 0)} MB PSS ({desk.get('desktop_processes', 0)} processes: {top})")
    sys_ram = f"{desk.get('system_used_mb', 0)} / {desk.get('system_total_mb', 0)} MB used (includes open apps)"
    if desk.get("zram_used_mb"):
        sys_ram += f", {desk['zram_used_mb']} MB in ZRAM"
    lines.append(f"  Whole system RAM    {sys_ram}")
    if "desktop_idle_cpu_pct" in desk:
        lines.append(f"  Idle desktop CPU    {desk['desktop_idle_cpu_pct']}% of 1 core")

    files = res.get("files") or {}
    lines.append(
        f"  File listing        {files.get('list_stat_median_ms', '?')} ms median for {files.get('file_count', 2000)} files "
        f"({files.get('files_per_sec', '?')} files/s; create {files.get('create_ms', '?')} ms)"
    )

    disk = res.get("disk") or {}
    fs_note = f" on {disk['filesystem']}" if disk.get("filesystem") else ""
    lines.append(
        f"  Disk ({disk.get('size_mb', 64)} MiB{fs_note})  "
        f"write+fsync {disk.get('write_sync_mbs', '?')} MB/s, cached read {disk.get('read_cached_mbs', '?')} MB/s"
    )

    cpu = res.get("cpu_ref") or {}
    lines.append(f"  CPU (1 core ref)    SHA-256 {cpu.get('sha256_mbs', '?')} MB/s, zlib {cpu.get('zlib_mbs', '?')} MB/s")

    tools = res.get("tools") or {}
    if tools:
        names = {"obuntu_mem_ms": "obuntu-mem", "obuntu_hwcheck_ms": "obuntu-hardware"}
        tbits = [f"{names.get(k, k)} {v} ms" for k, v in tools.items()]
        lines.append(f"  Obuntu tools        {', '.join(tbits)}")

    lines.extend(["", summary_line(r)])
    return "\n".join(lines)


def share_url(r: dict) -> str:
    mi = r["machine"]
    q = {
        "template": "benchmark.yml",
        "title": f"Speed test: {mi['maker']} {mi['model']}",
        "report": json.dumps(r, separators=(",", ":"), ensure_ascii=False),
    }
    return f"{REPO}/issues/new?" + urllib.parse.urlencode(q, quote_via=urllib.parse.quote)


def form(spec: dict) -> dict | None:
    exe = os.environ.get("OBUNTU_FORM", "obuntu-form")
    if not shutil.which(exe) and not pathlib.Path(exe).is_file():
        return None
    r = subprocess.run([exe, json.dumps(spec)], capture_output=True, text=True)
    if r.returncode == 2:
        return None
    try:
        return json.loads(r.stdout or "{}")
    except ValueError:
        return {}


def save(r: dict) -> pathlib.Path:
    d = pathlib.Path(os.environ.get("XDG_STATE_HOME") or pathlib.Path.home() / ".local/state") / "obuntu"
    d.mkdir(parents=True, exist_ok=True)
    f = d / "speed-bench.json"
    f.write_text(json.dumps(r, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
    return f


def window(r: dict) -> int:
    mi = r["machine"]
    txt = format_text(r)
    a = form({
        "title": f"Speed tests — {mi['maker']} {mi['model']}",
        "icon": "speedometer",
        "text": summary_line(r),
        "ok": "Save",
        "cancel": "Close",
        "buttons": [{"id": "share", "label": "Share it…", "kind": "ghost"}],
        "fields": [{"id": "results", "type": "info", "label": "Measured on this computer", "value": txt}],
    })
    if a is None:
        print(txt)
        return 0
    if not a.get("ok"):
        return 0
    f = save(r)
    if a.get("button") != "share":
        return 0
    b = form({
        "title": "Share these speed results?",
        "icon": "speedometer",
        "ok": "Open GitHub",
        "cancel": "Don't share",
        "text": "This is everything that is shared. It opens in your browser, filled in; nothing is sent until you press the button there. You need a GitHub account.",
        "fields": [{"id": "all", "type": "info", "label": "The whole report", "value": txt}],
    })
    if b and b.get("ok"):
        subprocess.Popen(["xdg-open", share_url(r)], start_new_session=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    else:
        print(f"Saved on this computer only: {f}")
    return 0


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(
        prog="obuntu-bench",
        description="Repeatable speed tests for Obuntu (or any Linux desktop). Changes and sends nothing.",
    )
    g = p.add_mutually_exclusive_group()
    g.add_argument("--text", action="store_true", help="print the results instead of opening a window")
    g.add_argument("--json", action="store_true", help="print the report as JSON")
    p.add_argument("--dir", default=None, help="directory for temporary file & disk tests (default: ~/.cache)")
    p.add_argument("--window", type=float, default=2.0, help="seconds to sample idle desktop CPU (default: 2.0)")
    p.add_argument("--disk-mb", type=int, default=64, help="MiB for sequential disk write+fsync/read test (default: 64)")
    a = p.parse_args(argv)

    r = run_bench(
        Machine(),
        work_dir=choose_work_dir(a.dir),
        cpu_window=max(0.0, min(a.window, 30.0)),
        disk_mb=max(1, min(a.disk_mb, 512)),
    )
    if a.json:
        print(json.dumps(r, indent=1, ensure_ascii=False))
    elif a.text:
        print(format_text(r))
    else:
        return window(r)
    return 0


if __name__ == "__main__":
    sys.exit(main())
