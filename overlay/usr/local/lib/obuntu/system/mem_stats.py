#!/usr/bin/env python3
"""Real memory accounting and local AI model headroom for Obuntu.

Fast, pure-stdlib, single-pass scanner over /proc and /sys (<35 ms typical):
  - Separates kswapd watermark reserve (vm.watermark_scale_factor) and GPUReclaim
    from genuinely used memory so users see true usage and true model headroom.
  - Classifies process RssAnon using Obuntu systemd cgroups + daemon/app rules
    (never misclassifying Hyprland session-*.scope apps as Desktop Shell).
  - Strictly D3cold-safe: NEVER wakes a runtime-suspended NVIDIA dGPU unless
    wake_gpu=True is explicitly requested.
  - Reports ZRAM compression savings from /sys/block/zram*/mm_stat.
  - Computes 3-tier local model headroom (Full GPU, RAM avail, Hybrid GPU+RAM)
    and realistic Q4_K_M / MoE parameter fit guidance.
"""
from __future__ import annotations

import argparse
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import urllib.request
from collections import defaultdict
from typing import Any, Callable

VENDORS = {"0x10de": "nvidia", "0x1002": "amd", "0x8086": "intel"}

# Local model runner binaries / process names
MODEL_EXACT_COMMS = {
    "llama-server",
    "llama-cli",
    "llama-bench",
    "ik_llama",
    "ollama",
    "ollama_llama_server",
    "ollama_llama_se",  # 15-char /proc comm truncation
    "vllm",
    "xolotl",
    "strata",
    "whisper-server",
    "whisper",
    "open-whispr",
}
MODEL_COMM_PREFIXES = (
    "llama-server",
    "llama-cli",
    "ik_llama",
    "ollama_llama",
    "strata-",
    "xolotl",
    "whisper-",
)
MODEL_CGROUP_RE = re.compile(
    r"(?:obuntu-pilot-actor|obuntu-ai-gpu|app-models\.slice|obuntu-llm)"
)

# VM & heavy workload matchers
VM_CGROUP_RE = re.compile(r"obuntu-heavy\.slice")
VM_COMM_RE = re.compile(r"^(?:qemu-system.*|waydroid|virtiofsd|lxc-start)$")

# Desktop shell & session daemon matchers (includes 15-char Linux TASK_COMM_LEN truncations)
SHELL_EXACT_COMMS = {
    "Hyprland",
    "Xwayland",
    "quickshell",
    "qs",
    "mako",
    "hypridle",
    "hyprpaper",
    "hyprlock",
    "hyprpolkitagent",
    "pipewire",
    "pipewire-pulse",
    "wireplumber",
    "dbus-daemon",
    "dbus-broker",
    "at-spi-bus-launcher",
    "at-spi-bus-laun",
    "at-spi2-registryd",
    "at-spi2-registr",
    "gnome-keyring-daemon",
    "gnome-keyring-d",
    "gcr-ssh-agent",
    "xdg-document-portal",
    "xdg-document-po",
    "xdg-permission-store",
    "xdg-permission-",
    "obuntu-lockwatch",
    "obuntu-lockwatc",
    "obuntu-doctor",
    "obuntu-agentd",
    "obuntu-voice",
    "systemd",
    "uwsm",
    "cliphist",
    "wl-paste",
}
SHELL_COMM_PREFIXES = (
    "xdg-desktop-por",
    "xdg-document-po",
    "xdg-permission-",
    "obuntu-clipboar",
    "obuntu-clipboard",
    "obuntu-phone",
    "obuntu-lockwatc",
    "gvfs",
)

# App scope cgroup indicators
APP_CGROUP_RE = re.compile(
    r"(?:/app-[^/]+\.scope|/app-graphical\.slice|/app-t3code\.slice|/app\.slice/|/flatpak-|/snap\.)"
)
SESSION_SLICE_RE = re.compile(r"/session\.slice/")
OBUNTU_USER_SVC_RE = re.compile(r"/obuntu-[^/]+\.service")

# Helper / generic process names that benefit from cmdline disambiguation
CHROMIUM_HELPER_COMMS = {
    "CrBrowserMain",
    "CrRendererMain",
    "CrGpuMain",
    "CrUtilityMain",
    "Chrome_IOThread",
    "chrome",
    "chromium",
    "chromium-browse",
    "brave",
    "electron",
}
GECKO_HELPER_COMMS = {
    "Web Content",
    "Isolated Web Co",
    "WebExtensions",
    "RDD Process",
    "Socket Process",
    "GPU Process",
    "Utility Process",
    "Privileged Cont",
    "Web Content Pr",
    "Isolated Servic",
    "file:// Content",
    "zen-bin",
    "zen",
    "firefox",
    "firefox-bin",
}
INTERPRETER_COMMS = {"python", "python3", "node", "bun", "deno"}

BUCKET_LABELS = {
    "models": "AI Models",
    "vms": "VMs & Heavy",
    "apps": "Apps",
    "shell": "Desktop Shell",
    "system": "System",
    "gpu_active": "GPU active",
    "kernel": "Kernel",
}

_PARAM_TIERS = (1, 2, 3, 4, 7, 8, 12, 14, 20, 24, 27, 32, 40, 48, 60, 70, 100, 120, 235, 400)
_MODEL_WRAPPER_COMMS = {"bash", "sh", "dash", "zsh", "flock", "env", "timeout", "nice", "ionice", "setsid", "nohup"}


def _read_text(path: pathlib.Path | str) -> str:
    try:
        with open(path, "r", encoding="utf-8", errors="replace") as f:
            return f.read()
    except OSError:
        return ""


def _read_int(path: pathlib.Path | str, default: int | None = None) -> int | None:
    txt = _read_text(path).strip()
    if not txt:
        return default
    try:
        return int(txt.split()[0])
    except ValueError:
        return default


def _default_state_dir() -> pathlib.Path:
    base = os.environ.get("XDG_STATE_HOME")
    if base:
        return pathlib.Path(base) / "obuntu"
    return pathlib.Path.home() / ".local" / "state" / "obuntu"


def parse_meminfo(meminfo_path: pathlib.Path | str) -> dict[str, int]:
    """Parse /proc/meminfo into key -> KiB integers."""
    out: dict[str, int] = {}
    txt = _read_text(meminfo_path)
    for line in txt.splitlines():
        if ":" not in line:
            continue
        k, rest = line.split(":", 1)
        parts = rest.split()
        if not parts:
            continue
        try:
            out[k.strip()] = int(parts[0])
        except ValueError:
            continue
    return out


def compute_memory_accounting(
    meminfo: dict[str, int],
    watermark_scale: int | None = None,
) -> dict[str, Any]:
    """Compute kernel-accurate memory totals, kswapd reserve, and GPUReclaim."""
    total_kib = meminfo.get("MemTotal", 0)
    mem_free_kib = meminfo.get("MemFree", 0)
    mem_avail_kib = meminfo.get("MemAvailable", mem_free_kib)
    page_cache_kib = meminfo.get("Active(file)", 0) + meminfo.get("Inactive(file)", 0)
    recl_slab_kib = (
        meminfo["KReclaimable"]
        if "KReclaimable" in meminfo
        else meminfo.get("SReclaimable", 0)
    )
    gpu_active_kib = meminfo.get("GPUActive", 0)
    gpu_reclaim_kib = meminfo.get("GPUReclaim", 0)

    kernel_reserve_kib = max(
        0, mem_free_kib + page_cache_kib + recl_slab_kib - mem_avail_kib
    )
    ram_avail_kib = mem_avail_kib + gpu_reclaim_kib
    reclaimable_and_free_kib = ram_avail_kib + kernel_reserve_kib
    real_used_kib = max(0, total_kib - reclaimable_and_free_kib)
    classic_used_kib = max(0, total_kib - mem_avail_kib)
    real_used_pct = round(100.0 * real_used_kib / total_kib, 1) if total_kib > 0 else 0.0

    return {
        "total_kib": total_kib,
        "mem_free_kib": mem_free_kib,
        "mem_avail_kib": mem_avail_kib,
        "page_cache_kib": page_cache_kib,
        "recl_slab_kib": recl_slab_kib,
        "gpu_active_kib": gpu_active_kib,
        "gpu_reclaim_kib": gpu_reclaim_kib,
        "kernel_reserve_kib": kernel_reserve_kib,
        "watermark_scale_factor": watermark_scale,
        "ram_avail_kib": ram_avail_kib,
        "reclaimable_and_free_kib": reclaimable_and_free_kib,
        "real_used_kib": real_used_kib,
        "real_used_pct": real_used_pct,
        "classic_used_kib": classic_used_kib,
        "slab_unreclaim_kib": meminfo.get("SUnreclaim", 0),
        "shmem_kib": meminfo.get("Shmem", 0),
        "vmalloc_kib": meminfo.get("VmallocUsed", 0),
    }


def read_zram_stats(zram_root: pathlib.Path | str) -> dict[str, Any]:
    """Read /sys/block/zram*/mm_stat and aggregate compression savings."""
    root = pathlib.Path(zram_root)
    devices = 0
    orig_bytes = 0
    compr_bytes = 0
    mem_used_bytes = 0
    try:
        entries = sorted(root.iterdir())
    except OSError:
        entries = []

    for entry in entries:
        if not entry.name.startswith("zram"):
            continue
        txt = _read_text(entry / "mm_stat").strip()
        if not txt:
            continue
        parts = txt.split()
        if len(parts) < 3:
            continue
        try:
            o, c, m = int(parts[0]), int(parts[1]), int(parts[2])
        except ValueError:
            continue
        devices += 1
        orig_bytes += o
        compr_bytes += c
        mem_used_bytes += m

    orig_kib = orig_bytes // 1024
    compr_kib = compr_bytes // 1024
    mem_used_kib = mem_used_bytes // 1024
    saved_kib = max(0, orig_kib - compr_kib)
    ratio = round(orig_bytes / compr_bytes, 2) if compr_bytes > 0 else 0.0
    return {
        "zram_devices": devices,
        "zram_orig_kib": orig_kib,
        "zram_compr_kib": compr_kib,
        "zram_mem_used_kib": mem_used_kib,
        "zram_saved_kib": saved_kib,
        "zram_ratio": ratio,
    }


def _read_cmdline(proc_path: str | pathlib.Path) -> list[str]:
    try:
        with open(f"{proc_path}/cmdline", "rb") as f:
            raw = f.read()
    except OSError:
        return []
    if not raw:
        return []
    parts = [p.decode("utf-8", errors="replace") for p in raw.split(b"\0") if p]
    if len(parts) == 1 and " --" in parts[0]:
        parts = parts[0].split()
    return parts


def _extract_model_label(comm: str, argv: list[str]) -> str:
    """Extract friendly model name from --alias, -m/--model/--base <basename>, or process name."""
    for i, tok in enumerate(argv):
        if tok == "--alias" and i + 1 < len(argv) and argv[i + 1]:
            return argv[i + 1]
        if tok.startswith("--alias="):
            val = tok.split("=", 1)[1].strip()
            if val:
                return val

    for i, tok in enumerate(argv):
        if tok in ("-m", "--model", "--base") and i + 1 < len(argv) and argv[i + 1]:
            base = os.path.basename(argv[i + 1].rstrip("/"))
            return base[:-5] if base.lower().endswith(".gguf") else (base or comm)
        if tok.startswith(("--model=", "--base=")):
            val = tok.split("=", 1)[1].strip()
            if val:
                base = os.path.basename(val.rstrip("/"))
                return base[:-5] if base.lower().endswith(".gguf") else base

    # Check positional .gguf argument if present
    for tok in argv[1:]:
        if tok.lower().endswith(".gguf"):
            base = os.path.basename(tok)
            return base[:-5] if base.lower().endswith(".gguf") else base

    if comm in INTERPRETER_COMMS and argv:
        args = argv[1:]
        while args and args[0].startswith("-") and args[0] not in ("-m", "-c"):
            args = args[1:]
        if len(args) >= 2 and args[0] == "-m":
            return args[1]
        if args and args[0] != "-c":
            script = os.path.basename(args[0])
            if script:
                return script.removesuffix(".py")

    return comm


def _detect_engine_name(comm: str, argv: list[str]) -> str:
    joined = " ".join(argv[:3]).lower() if argv else ""
    lc = comm.lower()
    if "ik_llama" in lc or "ik_llama" in joined:
        return "ik_llama"
    if "llama-server" in lc or "llama-cli" in lc or "llama-server" in joined:
        return "llama.cpp"
    if "ollama" in lc or "ollama" in joined:
        return "ollama"
    if "vllm" in lc or "vllm" in joined:
        return "vllm"
    if "xolotl" in lc or "xolotl" in joined:
        return "xolotl"
    if "strata" in lc or "strata" in joined:
        return "strata"
    if "whisper" in lc or "whispr" in lc or "whisper" in joined:
        return "whisper"
    return comm


def _is_model_comm(comm: str, argv: list[str] | None = None) -> bool:
    if comm in MODEL_EXACT_COMMS or comm.startswith(MODEL_COMM_PREFIXES):
        return True
    if argv:
        base0 = os.path.basename(argv[0]) if argv[0] else ""
        if base0 in MODEL_EXACT_COMMS or base0.startswith(MODEL_COMM_PREFIXES):
            return True
        if comm in INTERPRETER_COMMS or base0.rstrip("0123456789.") in INTERPRETER_COMMS:
            joined = " ".join(argv[:6]).lower()
            if any(k in joined for k in ("vllm", "whisper-server", "faster_whisper", "llama_cpp.server")):
                return True
    return False


def _is_shell_comm(comm: str) -> bool:
    return comm in SHELL_EXACT_COMMS or comm.startswith(SHELL_COMM_PREFIXES)


def _friendly_app_name(comm: str, argv: list[str]) -> str:
    """Collapse Chromium / Gecko helper comms and interpreters into clean app names."""
    if comm in CHROMIUM_HELPER_COMMS:
        joined = " ".join(argv[:4]).lower()
        if "brave" in joined:
            return "Brave"
        if "google/chrome" in joined or "/chrome " in joined or comm == "chrome":
            return "Chrome"
        if "t3code" in joined or "t3-code" in joined:
            return "T3 Code"
        if "antigravity" in joined or "/agy" in joined:
            return "Antigravity"
        if "/code" in joined or "vscode" in joined:
            return "VS Code"
        if "cursor" in joined:
            return "Cursor"
        if "discord" in joined:
            return "Discord"
        if "slack" in joined:
            return "Slack"
        if "obsidian" in joined:
            return "Obsidian"
        if comm == "electron" or "electron" in joined:
            return "Electron"
        return "Chromium"

    if comm in GECKO_HELPER_COMMS:
        joined = " ".join(argv[:3]).lower()
        if "zen" in joined or comm in ("zen", "zen-bin"):
            return "Zen"
        if "firefox" in joined or comm in ("firefox", "firefox-bin"):
            return "Firefox"
        return "Zen/Firefox"

    if comm in INTERPRETER_COMMS and argv:
        args = argv[1:]
        while args and args[0].startswith("-") and args[0] != "-m":
            args = args[1:]
        if len(args) >= 2 and args[0] == "-m":
            return args[1]
        if args:
            script = os.path.basename(args[0])
            if script:
                return script.removesuffix(".py").removesuffix(".js")

    aliases = {
        "code": "VS Code",
        "t3code": "T3 Code",
        "agy": "Antigravity",
        "ghostty": "Ghostty",
        "foot": "Foot",
        "flea": "Flea",
        "flea-gui": "Flea",
        "quickshell": "Quickshell",
        "qs": "Quickshell",
    }
    return aliases.get(comm, comm)


def scan_processes(
    proc_root: pathlib.Path | str = "/proc",
) -> tuple[dict[str, dict[str, Any]], list[dict[str, Any]]]:
    """Single-pass scan of /proc/[0-9]*/{status,cgroup} (and cmdline only when needed).

    Returns (bucket_totals_and_contributors, proc_models_list).
    """
    root = pathlib.Path(proc_root)
    bucket_kib: dict[str, int] = defaultdict(int)
    bucket_contribs: dict[str, dict[str, list[int]]] = {
        k: defaultdict(lambda: [0, 0]) for k in ("models", "vms", "apps", "shell", "system")
    }
    proc_models: list[dict[str, Any]] = []

    try:
        entries = list(os.scandir(root))
    except OSError:
        entries = []

    for entry in entries:
        if not entry.name.isdigit():
            continue
        pid = int(entry.name)
        pdir = entry.path

        comm = ""
        rss_anon = 0
        try:
            with open(f"{pdir}/status", "r", encoding="utf-8", errors="replace") as f:
                for line in f:
                    if line.startswith("Name:"):
                        comm = line[5:].strip()
                    elif line.startswith("RssAnon:"):
                        parts = line.split()
                        if len(parts) >= 2:
                            rss_anon = int(parts[1])
                        break
        except (OSError, ValueError):
            continue

        if not comm:
            continue

        cgroup = ""
        try:
            with open(f"{pdir}/cgroup", "r", encoding="utf-8", errors="replace") as f:
                cgroup = f.read().strip()
        except OSError:
            continue

        # Fast-skip kernel threads & zero-anon idle entries unless model runner
        cg_is_model = bool(MODEL_CGROUP_RE.search(cgroup))
        comm_maybe_model = comm in MODEL_EXACT_COMMS or comm.startswith(MODEL_COMM_PREFIXES)
        if rss_anon == 0 and not cg_is_model and not comm_maybe_model:
            continue

        argv: list[str] | None = None
        need_cmdline = (
            cg_is_model
            or comm_maybe_model
            or comm in INTERPRETER_COMMS
            or comm in CHROMIUM_HELPER_COMMS
            or comm in GECKO_HELPER_COMMS
        )
        if need_cmdline:
            argv = _read_cmdline(pdir)

        # 1. AI Models
        if cg_is_model or _is_model_comm(comm, argv):
            argv_l = argv if argv is not None else _read_cmdline(pdir)
            label = _extract_model_label(comm, argv_l)
            engine = _detect_engine_name(comm, argv_l)
            bucket_kib["models"] += rss_anon
            bucket_contribs["models"][label][0] += rss_anon
            bucket_contribs["models"][label][1] += 1
            proc_models.append(
                {
                    "pid": pid,
                    "comm": comm,
                    "argv": argv_l,
                    "name": label,
                    "engine": engine,
                    "ram_kib": rss_anon,
                    "vram_kib": 0,
                    "source": "proc",
                }
            )
            continue

        # 2. VMs & Heavy
        if VM_CGROUP_RE.search(cgroup) or VM_COMM_RE.match(comm):
            bucket_kib["vms"] += rss_anon
            bucket_contribs["vms"][comm][0] += rss_anon
            bucket_contribs["vms"][comm][1] += 1
            continue

        # 3 & 4. User slice: Desktop Shell vs Apps
        if "/user.slice/" in cgroup:
            is_app_cg = bool(APP_CGROUP_RE.search(cgroup))
            is_shell_cg = bool(SESSION_SLICE_RE.search(cgroup)) or (
                bool(OBUNTU_USER_SVC_RE.search(cgroup)) and not is_app_cg
            )
            if not is_app_cg and (_is_shell_comm(comm) or is_shell_cg):
                name = _friendly_app_name(comm, argv or []) if comm in ("quickshell", "qs") else comm
                bucket_kib["shell"] += rss_anon
                bucket_contribs["shell"][name][0] += rss_anon
                bucket_contribs["shell"][name][1] += 1
            else:
                name = _friendly_app_name(comm, argv or [])
                bucket_kib["apps"] += rss_anon
                bucket_contribs["apps"][name][0] += rss_anon
                bucket_contribs["apps"][name][1] += 1
            continue

        # 5. System (/system.slice, /init.scope, or root cgroup)
        bucket_kib["system"] += rss_anon
        bucket_contribs["system"][comm][0] += rss_anon
        bucket_contribs["system"][comm][1] += 1

    buckets: dict[str, dict[str, Any]] = {}
    for bid in ("models", "vms", "apps", "shell", "system"):
        contribs = bucket_contribs[bid]
        top = [
            {"name": name, "kib": vals[0], "count": vals[1]}
            for name, vals in sorted(
                contribs.items(), key=lambda kv: (-kv[1][0], kv[0])
            )[:3]
            if vals[0] > 0 or bid == "models"
        ]
        buckets[bid] = {
            "id": bid,
            "label": BUCKET_LABELS[bid],
            "kib": bucket_kib[bid],
            "top": top,
        }

    return buckets, proc_models


def _norm_pci(bus: str) -> str:
    b = bus.strip().lower()
    if b.count(":") == 2 and len(b.split(":")[0]) == 8:
        b = b[4:]
    return b


def _lookup_pci_names(wanted: dict[tuple[str, str], list[str]]) -> dict[str, str]:
    """Read pci.ids (pure file read, never wakes D3cold GPUs)."""
    if not wanted:
        return {}
    vendors = {v for v, _ in wanted}
    remaining = set(wanted.keys())
    out: dict[str, str] = {}
    for path in ("/usr/share/misc/pci.ids", "/usr/share/hwdata/pci.ids"):
        try:
            fh = open(path, "r", encoding="utf-8", errors="replace")
        except OSError:
            continue
        cur_vendor: str | None = None
        with fh:
            for line in fh:
                if not line or line[0] == "#":
                    continue
                if line[0] != "\t":
                    if line.startswith("C "):
                        break
                    v = line[:4].lower()
                    cur_vendor = v if v in vendors else None
                elif cur_vendor and line[1] != "\t":
                    key = (cur_vendor, line[1:5].lower())
                    if key in remaining:
                        dev = line[5:].strip()
                        m = re.search(r"\[([^\]]+)\]", dev)
                        pretty = m.group(1) if m else dev
                        for slot in wanted[key]:
                            out[slot] = pretty
                        remaining.discard(key)
                        if not remaining:
                            break
        if out:
            break
    return out


def _read_cached_nvidia_caps(state_dir: pathlib.Path) -> dict[str, Any]:
    caps: dict[str, Any] = {}
    txt = _read_text(state_dir / "gpu-caps.json")
    if txt:
        try:
            data = json.loads(txt)
            if isinstance(data, dict):
                caps = data
        except ValueError:
            pass
    if not caps.get("vram_total_mib"):
        v = _read_int(state_dir / "gpu-vram-mb")
        if v:
            caps["vram_total_mib"] = v
    return caps


def _run_nvidia_smi() -> tuple[dict[str, dict[str, Any]], dict[int, dict[str, Any]]]:
    """Query awake NVIDIA GPU VRAM and compute-apps in parallel (2s timeout)."""
    if not shutil.which("nvidia-smi"):
        return {}, {}
    gpus: dict[str, dict[str, Any]] = {}
    apps: dict[int, dict[str, Any]] = {}
    p1 = p2 = None
    try:
        p1 = subprocess.Popen(
            [
                "nvidia-smi",
                "--query-gpu=pci.bus_id,name,memory.total,memory.used,memory.free",
                "--format=csv,noheader,nounits",
            ],
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
        )
        p2 = subprocess.Popen(
            [
                "nvidia-smi",
                "--query-compute-apps=pid,process_name,used_memory",
                "--format=csv,noheader,nounits",
            ],
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
        )
    except OSError:
        for p in (p1, p2):
            if p is not None:
                try:
                    p.kill()
                except OSError:
                    pass
        return {}, {}

    try:
        out1, _ = p1.communicate(timeout=2)
        if p1.returncode == 0 and out1:
            for line in out1.splitlines():
                parts = [p.strip() for p in line.split(",")]
                if len(parts) < 5:
                    continue
                bus = _norm_pci(parts[0])
                try:
                    tot = int(float(parts[2])) * 1024
                    used = int(float(parts[3])) * 1024
                    free = int(float(parts[4])) * 1024
                except ValueError:
                    continue
                gpus[bus] = {
                    "name": parts[1],
                    "vram_total_kib": tot,
                    "vram_used_kib": used,
                    "vram_free_kib": free,
                }
    except (OSError, subprocess.TimeoutExpired):
        try:
            p1.kill()
            p1.wait(timeout=0.5)
        except Exception:
            pass

    try:
        out2, _ = p2.communicate(timeout=2)
        if p2.returncode == 0 and out2:
            for line in out2.splitlines():
                parts = [p.strip() for p in line.split(",")]
                if len(parts) < 3:
                    continue
                try:
                    pid = int(parts[0])
                    vram_kib = int(float(parts[2])) * 1024
                except ValueError:
                    continue
                apps[pid] = {
                    "pid": pid,
                    "process_name": parts[1],
                    "vram_kib": vram_kib,
                }
    except (OSError, subprocess.TimeoutExpired):
        try:
            p2.kill()
            p2.wait(timeout=0.5)
        except Exception:
            pass

    return gpus, apps


def _clean_gpu_name(name: str) -> str:
    s = name.strip()
    for junk in ("NVIDIA ", " Generation", " Laptop GPU"):
        s = s.replace(junk, "")
    return s.strip() or name.strip()


def probe_gpus(
    sys_root: pathlib.Path | str = "/sys",
    total_kib: int = 0,
    ram_avail_kib: int = 0,
    gpu_active_kib: int = 0,
    wake_gpu: bool = False,
    state_dir: pathlib.Path | None = None,
    nvidia_smi_fn: Callable[[], tuple[dict[str, dict[str, Any]], dict[int, dict[str, Any]]]] | None = None,
) -> tuple[list[dict[str, Any]], dict[int, dict[str, Any]]]:
    """D3cold-safe DRM GPU & unified memory cap detection."""
    sroot = pathlib.Path(sys_root)
    drm_dir = sroot / "class" / "drm"
    st_dir = state_dir if state_dir is not None else _default_state_dir()

    raw_cards: list[dict[str, Any]] = []
    try:
        card_paths = sorted(drm_dir.glob("card[0-9]*"))
    except OSError:
        card_paths = []

    for card in card_paths:
        if "-" in card.name:
            continue
        dev = card / "device"
        vid = _read_text(dev / "vendor").strip().lower()
        vendor = VENDORS.get(vid)
        if not vendor:
            continue
        did = _read_text(dev / "device").strip().lower()
        driver_link = dev / "driver"
        driver = os.path.basename(os.path.realpath(driver_link)) if driver_link.exists() else ""
        # Resolve PCI bus id (symlink realpath or uevent fallback for mock sysfs)
        pci = ""
        uevent = _read_text(dev / "uevent")
        for line in uevent.splitlines():
            if line.startswith("PCI_SLOT_NAME="):
                pci = _norm_pci(line.split("=", 1)[1])
                break
        if not pci:
            real_dev = os.path.basename(os.path.realpath(dev))
            pci = _norm_pci(real_dev) if ":" in real_dev else card.name
        runtime_status = _read_text(dev / "power" / "runtime_status").strip().lower()
        raw_cards.append(
            {
                "card": card.name,
                "dev": dev,
                "pci": pci,
                "vendor_id": vid,
                "device_id": did,
                "vendor": vendor,
                "driver": driver,
                "runtime_status": runtime_status,
            }
        )

    # Decide if we are allowed to invoke nvidia-smi (strictly D3cold-safe!)
    need_smi = any(
        c["vendor"] == "nvidia" and (wake_gpu or c["runtime_status"] != "suspended")
        for c in raw_cards
    )
    smi_gpus: dict[str, dict[str, Any]] = {}
    compute_apps: dict[int, dict[str, Any]] = {}
    if need_smi:
        fn = nvidia_smi_fn if nvidia_smi_fn is not None else _run_nvidia_smi
        smi_gpus, compute_apps = fn()

    cached_nv = _read_cached_nvidia_caps(st_dir)
    # Lookup PCI names for cards that don't have names from nvidia-smi or cache
    pci_wanted: dict[tuple[str, str], list[str]] = defaultdict(list)
    for c in raw_cards:
        if c["vendor"] == "nvidia" and (c["pci"] in smi_gpus or cached_nv.get("name")):
            continue
        if len(c["vendor_id"]) >= 6 and len(c["device_id"]) >= 6:
            pci_wanted[(c["vendor_id"][2:6], c["device_id"][2:6])].append(c["pci"])
    pci_names = _lookup_pci_names(pci_wanted)

    gpus: list[dict[str, Any]] = []
    for c in raw_cards:
        vendor = c["vendor"]
        dev = c["dev"]
        pci = c["pci"]
        asleep = c["runtime_status"] == "suspended" and not wake_gpu

        if vendor == "nvidia":
            entry = smi_gpus.get(pci)
            if entry is None and len(smi_gpus) == 1 and not asleep:
                entry = next(iter(smi_gpus.values()))
            if not asleep and entry:
                name = _clean_gpu_name(entry["name"])
                vtot = entry["vram_total_kib"]
                vused = entry["vram_used_kib"]
                vfree = entry["vram_free_kib"]
                source = "nvidia-smi"
            else:
                name = _clean_gpu_name(
                    str(cached_nv.get("name") or pci_names.get(pci) or "NVIDIA GPU")
                )
                vram_mib = int(cached_nv.get("vram_total_mib") or 0)
                vtot = vram_mib * 1024
                vused = 0
                vfree = vtot if asleep else 0
                source = "cached-d3cold" if asleep else "cached"
            gpus.append(
                {
                    "card": c["card"],
                    "pci": pci,
                    "vendor": "nvidia",
                    "driver": c["driver"] or "nvidia",
                    "name": name,
                    "unified": False,
                    "asleep": asleep,
                    "vram_total_kib": vtot,
                    "vram_used_kib": vused,
                    "vram_free_kib": vfree,
                    "cap_kib": vtot,
                    "source": source,
                }
            )
        elif vendor == "amd":
            vtot_b = _read_int(dev / "mem_info_vram_total", 0) or 0
            vused_b = _read_int(dev / "mem_info_vram_used", 0) or 0
            gtot_b = _read_int(dev / "mem_info_gtt_total", 0) or 0
            gused_b = _read_int(dev / "mem_info_gtt_used", 0) or 0
            total_bytes = total_kib * 1024
            is_unified = (
                (vtot_b < 4 * 1024**3 and gtot_b > 0)
                or (total_bytes > 0 and gtot_b >= int(total_bytes * 0.65))
            )
            name = pci_names.get(pci) or ("AMD Radeon iGPU" if is_unified else "AMD Radeon GPU")
            if is_unified:
                raw_cap = (vtot_b + gtot_b) // 1024
                cap_kib = min(total_kib, raw_cap) if total_kib > 0 else raw_cap
                used_kib = (vused_b + gused_b) // 1024
                free_kib = max(0, min(cap_kib - used_kib, ram_avail_kib))
                gpus.append(
                    {
                        "card": c["card"],
                        "pci": pci,
                        "vendor": "amd",
                        "driver": c["driver"] or "amdgpu",
                        "name": name,
                        "unified": True,
                        "asleep": asleep,
                        "vram_total_kib": vtot_b // 1024,
                        "vram_used_kib": used_kib,
                        "vram_free_kib": free_kib,
                        "cap_kib": cap_kib,
                        "source": "sysfs-unified",
                    }
                )
            else:
                vtot = vtot_b // 1024
                vused = vused_b // 1024
                vfree = max(0, vtot - vused)
                gpus.append(
                    {
                        "card": c["card"],
                        "pci": pci,
                        "vendor": "amd",
                        "driver": c["driver"] or "amdgpu",
                        "name": name,
                        "unified": False,
                        "asleep": asleep,
                        "vram_total_kib": vtot,
                        "vram_used_kib": vused,
                        "vram_free_kib": vfree,
                        "cap_kib": vtot,
                        "source": "sysfs",
                    }
                )
        elif vendor == "intel":
            pages_limit = _read_int(sroot / "module" / "ttm" / "parameters" / "pages_limit")
            if pages_limit and pages_limit > 0:
                cap_kib = min(total_kib, pages_limit * 4) if total_kib > 0 else pages_limit * 4
                source = "ttm-pages-limit"
            else:
                frac = 0.75 if c["driver"] == "xe" else 0.50
                cap_kib = int(total_kib * frac)
                source = "mesa-default"
            used_kib = gpu_active_kib
            free_kib = max(0, min(cap_kib - used_kib, ram_avail_kib))
            name = pci_names.get(pci) or ("Intel Arc / Xe" if c["driver"] == "xe" else "Intel Graphics")
            gpus.append(
                {
                    "card": c["card"],
                    "pci": pci,
                    "vendor": "intel",
                    "driver": c["driver"] or "i915",
                    "name": name,
                    "unified": True,
                    "asleep": False,
                    "vram_total_kib": cap_kib,
                    "vram_used_kib": used_kib,
                    "vram_free_kib": free_kib,
                    "cap_kib": cap_kib,
                    "source": source,
                }
            )

    # Sort discrete GPUs first (largest VRAM first), then unified GPUs (largest cap first)
    gpus.sort(key=lambda g: (g["unified"], -g["cap_kib"], g["pci"]))
    return gpus, compute_apps


def probe_ollama_ps(timeout: float = 0.25) -> list[dict[str, Any]] | None:
    """Query local Ollama /api/ps with a tight timeout. Returns None if unreachable."""
    try:
        req = urllib.request.Request("http://127.0.0.1:11434/api/ps", method="GET")
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            if resp.status != 200:
                return None
            payload = json.loads(resp.read().decode("utf-8", errors="replace"))
    except Exception:
        return None

    models = payload.get("models")
    if not isinstance(models, list):
        return []
    out: list[dict[str, Any]] = []
    for m in models:
        if not isinstance(m, dict):
            continue
        name = str(m.get("name") or m.get("model") or "ollama-model")
        size_b = int(m.get("size") or 0)
        vram_b = int(m.get("size_vram") or 0)
        ram_b = max(0, size_b - vram_b)
        out.append(
            {
                "name": name,
                "engine": "ollama",
                "pid": None,
                "ram_kib": ram_b // 1024,
                "vram_kib": vram_b // 1024,
                "source": "ollama-api",
            }
        )
    return out


def merge_running_models(
    proc_models: list[dict[str, Any]],
    compute_apps: dict[int, dict[str, Any]],
    ollama_models: list[dict[str, Any]] | None,
) -> list[dict[str, Any]]:
    """Combine process-scanned model runners, nvidia-smi VRAM, and Ollama /api/ps without duplicates."""
    merged: list[dict[str, Any]] = []
    have_ollama_api = ollama_models is not None

    if ollama_models:
        merged.extend(ollama_models)

    for pm in proc_models:
        comm = pm.get("comm", "")
        argv = pm.get("argv") or []
        engine = pm.get("engine", "")
        pid = pm.get("pid")
        vram_kib = compute_apps.get(pid, {}).get("vram_kib", 0) if pid is not None else 0

        if engine == "ollama":
            # If /api/ps succeeded, it already gives the authoritative list of loaded Ollama models
            # (and hides idle `ollama serve` daemons).
            if have_ollama_api:
                continue
            # Without /api/ps, skip idle `ollama serve` daemon unless it holds VRAM
            if comm == "ollama" and ("serve" in argv) and vram_kib == 0:
                continue

        # Skip tiny shell/lock/multiprocessing wrappers inside AI cgroups when they hold no VRAM
        if vram_kib == 0 and (
            comm in _MODEL_WRAPPER_COMMS
            or (
                comm in INTERPRETER_COMMS
                and any("resource_tracker" in a or "forkserver" in a for a in argv)
            )
        ):
            continue

        merged.append(
            {
                "name": pm["name"],
                "engine": engine,
                "pid": pid,
                "ram_kib": pm["ram_kib"],
                "vram_kib": vram_kib,
                "source": "proc+nvidia-smi" if vram_kib > 0 else "proc",
            }
        )

    merged.sort(key=lambda m: (-(m["vram_kib"] + m["ram_kib"]), m["name"]))
    return merged


def _snap_param_b(gib: float, rate_gib_per_b: float) -> int:
    """Snap usable memory (GiB) to a realistic Q4_K_M / MoE parameter count tier."""
    if gib < 1.2:
        return 0
    # Leave small runtime/KV overhead (15% capped at 1.5 GiB)
    usable = max(0.0, gib - min(1.5, gib * 0.15))
    raw_b = usable / rate_gib_per_b
    best = 0
    for tier in _PARAM_TIERS:
        if raw_b >= tier:
            best = tier
        else:
            break
    return best


def _fmt_b(b: int) -> str:
    return f"{b}B+" if b >= 120 else f"~{b}B"


def compute_fit_summary(
    mode: str,
    gpu_free_gib: float,
    ram_avail_gib: float,
    hybrid_gib: float,
) -> tuple[str, str]:
    """Return (full_summary, short_summary) based on Q4_K_M (~0.65 GiB/B dense, ~0.55 GiB/B MoE)."""
    gpu_dense = _snap_param_b(gpu_free_gib, 0.65)
    hyb_dense = _snap_param_b(hybrid_gib, 0.65)
    hyb_moe = _snap_param_b(hybrid_gib, 0.55)

    def _hyb_phrase(dense_b: int, moe_b: int) -> str:
        if dense_b <= 0:
            return "<1B (low memory)"
        if moe_b > dense_b and moe_b >= 14:
            return f"up to {_fmt_b(dense_b)} dense / {_fmt_b(moe_b)} MoE"
        return f"up to {_fmt_b(dense_b)} Q4"

    if mode == "discrete":
        gpu_part = f"up to {_fmt_b(gpu_dense)} Q4" if gpu_dense > 0 else "<1B"
        hyb_part = _hyb_phrase(hyb_dense, hyb_moe)
        short = f"Full GPU ≤{gpu_dense}B Q4" if gpu_dense > 0 else "Hybrid RAM only"
        if hybrid_gib > gpu_free_gib + 2.0 and hyb_dense > gpu_dense:
            return f"Full GPU: {gpu_part} · Hybrid GPU+RAM: {hyb_part}", short
        return f"Full GPU: {gpu_part}", short

    if mode == "unified":
        gpu_part = _hyb_phrase(gpu_dense, _snap_param_b(gpu_free_gib, 0.55))
        short = f"Unified GPU ≤{gpu_dense}B Q4" if gpu_dense > 0 else "Low memory"
        if ram_avail_gib > gpu_free_gib + 3.0 and hyb_dense > gpu_dense:
            ram_part = _hyb_phrase(hyb_dense, hyb_moe)
            return f"Unified GPU: {gpu_part} · CPU RAM: {ram_part}", short
        return f"Unified GPU: {gpu_part}", short

    # CPU-only
    cpu_part = _hyb_phrase(hyb_dense, hyb_moe)
    short = f"CPU RAM ≤{hyb_dense}B Q4" if hyb_dense > 0 else "Low memory"
    return f"CPU RAM: {cpu_part}", short


def compute_model_headroom(
    mem: dict[str, Any],
    gpus: list[dict[str, Any]],
    running_models: list[dict[str, Any]],
) -> dict[str, Any]:
    """Compute 3-tier model headroom: Full GPU, RAM avail, Hybrid GPU+RAM."""
    ram_avail_kib = mem["ram_avail_kib"]
    ram_avail_gib = round(ram_avail_kib / 1048576.0, 2)

    primary = gpus[0] if gpus else None
    if primary and not primary["unified"] and primary["vram_total_kib"] > 0:
        mode = "discrete"
        gpu_total_kib = primary["vram_total_kib"]
        gpu_used_kib = primary["vram_used_kib"]
        gpu_free_kib = primary["vram_free_kib"]
        os_margin_kib = 2 * 1048576  # 2 GiB OS safety margin
        hybrid_avail_kib = gpu_free_kib + max(0, ram_avail_kib - os_margin_kib)
        gpu_name = primary["name"]
        gpu_asleep = bool(primary["asleep"])
    elif primary and primary["unified"] and primary["cap_kib"] > 0:
        mode = "unified"
        gpu_total_kib = primary["cap_kib"]
        gpu_used_kib = primary["vram_used_kib"]
        gpu_free_kib = max(0, min(gpu_total_kib - gpu_used_kib, ram_avail_kib))
        hybrid_avail_kib = ram_avail_kib
        gpu_name = primary["name"]
        gpu_asleep = bool(primary["asleep"])
    else:
        mode = "cpu"
        gpu_total_kib = 0
        gpu_used_kib = 0
        gpu_free_kib = 0
        hybrid_avail_kib = ram_avail_kib
        gpu_name = "CPU only"
        gpu_asleep = False

    gpu_free_gib = round(gpu_free_kib / 1048576.0, 2)
    gpu_total_gib = round(gpu_total_kib / 1048576.0, 2)
    hybrid_gib = round(hybrid_avail_kib / 1048576.0, 2)

    fit_summary, fit_short = compute_fit_summary(mode, gpu_free_gib, ram_avail_gib, hybrid_gib)

    running_count = len(running_models)
    if running_count == 0:
        running_label = ""
    elif running_count == 1:
        running_label = running_models[0]["name"]
    else:
        running_label = f"{running_models[0]['name']} +{running_count - 1} more"

    return {
        "mode": mode,
        "gpu_name": gpu_name,
        "gpu_asleep": gpu_asleep,
        "gpu_total_kib": gpu_total_kib,
        "gpu_used_kib": gpu_used_kib,
        "gpu_free_kib": gpu_free_kib,
        "gpu_free_gib": gpu_free_gib,
        "gpu_total_gib": gpu_total_gib,
        "ram_avail_kib": ram_avail_kib,
        "ram_avail_gib": ram_avail_gib,
        "hybrid_avail_kib": hybrid_avail_kib,
        "hybrid_gib": hybrid_gib,
        "fit_summary": fit_summary,
        "fit_short": fit_short,
        "running_count": running_count,
        "running_label": running_label,
    }


def collect(
    *,
    proc_root: pathlib.Path | str = "/proc",
    meminfo_path: pathlib.Path | str | None = None,
    sys_root: pathlib.Path | str = "/sys",
    watermark_path: pathlib.Path | str | None = None,
    zram_root: pathlib.Path | str | None = None,
    wake_gpu: bool = False,
    gpu_probe_fn: Callable[[], list[dict[str, Any]] | tuple[list[dict[str, Any]], dict[int, dict[str, Any]]]] | None = None,
    models_probe_fn: Callable[[], list[dict[str, Any]] | None] | None = None,
    state_dir: pathlib.Path | str | None = None,
    nvidia_smi_fn: Callable[[], tuple[dict[str, dict[str, Any]], dict[int, dict[str, Any]]]] | None = None,
) -> dict[str, Any]:
    """Collect complete real memory, cgroup breakdown, GPU headroom, and running models."""
    p_root = pathlib.Path(proc_root)
    s_root = pathlib.Path(sys_root)
    mi_path = pathlib.Path(meminfo_path) if meminfo_path is not None else p_root / "meminfo"
    wm_path = (
        pathlib.Path(watermark_path)
        if watermark_path is not None
        else p_root / "sys" / "vm" / "watermark_scale_factor"
    )
    zr_root = pathlib.Path(zram_root) if zram_root is not None else s_root / "block"
    st_dir = pathlib.Path(state_dir) if state_dir is not None else _default_state_dir()

    meminfo = parse_meminfo(mi_path)
    watermark_scale = _read_int(wm_path)
    mem = compute_memory_accounting(meminfo, watermark_scale=watermark_scale)

    zram = read_zram_stats(zr_root)
    swap_total_kib = meminfo.get("SwapTotal", 0)
    swap_free_kib = meminfo.get("SwapFree", 0)
    swap_used_kib = max(0, swap_total_kib - swap_free_kib)
    swap = {
        "total_kib": swap_total_kib,
        "used_kib": swap_used_kib,
        "free_kib": swap_free_kib,
        **zram,
    }

    buckets, proc_models = scan_processes(p_root)

    # GPU active bucket (when present in /proc/meminfo)
    gpu_active_kib = mem["gpu_active_kib"]
    buckets["gpu_active"] = {
        "id": "gpu_active",
        "label": BUCKET_LABELS["gpu_active"],
        "kib": gpu_active_kib,
        "top": [],
    }

    # Kernel residual bucket + breakdown
    accounted_kib = (
        buckets["apps"]["kib"]
        + buckets["shell"]["kib"]
        + buckets["system"]["kib"]
        + buckets["models"]["kib"]
        + buckets["vms"]["kib"]
        + gpu_active_kib
    )
    kernel_kib = max(0, mem["real_used_kib"] - accounted_kib)
    slab_kib = mem["slab_unreclaim_kib"]
    shmem_kib = mem["shmem_kib"]
    vmalloc_kib = mem["vmalloc_kib"]
    other_kib = max(0, kernel_kib - slab_kib - shmem_kib - vmalloc_kib)
    kernel_breakdown = {
        "total_kib": kernel_kib,
        "slab_kib": slab_kib,
        "shmem_kib": shmem_kib,
        "vmalloc_kib": vmalloc_kib,
        "other_kib": other_kib,
    }
    kernel_top = [
        {"name": n, "kib": v, "count": 1}
        for n, v in sorted(
            [("slab", slab_kib), ("shmem", shmem_kib), ("vmalloc", vmalloc_kib), ("other", other_kib)],
            key=lambda kv: -kv[1],
        )
        if v > 0
    ][:3]
    buckets["kernel"] = {
        "id": "kernel",
        "label": BUCKET_LABELS["kernel"],
        "kib": kernel_kib,
        "top": kernel_top,
    }

    # GPU detection
    compute_apps: dict[int, dict[str, Any]] = {}
    if gpu_probe_fn is not None:
        res = gpu_probe_fn()
        if isinstance(res, tuple):
            gpus, compute_apps = res
        else:
            gpus = list(res)
    else:
        gpus, compute_apps = probe_gpus(
            sys_root=s_root,
            total_kib=mem["total_kib"],
            ram_avail_kib=mem["ram_avail_kib"],
            gpu_active_kib=gpu_active_kib,
            wake_gpu=wake_gpu,
            state_dir=st_dir,
            nvidia_smi_fn=nvidia_smi_fn,
        )

    # Running local models
    if models_probe_fn is not None:
        ollama_models = models_probe_fn()
    else:
        ollama_models = probe_ollama_ps()
    running_models = merge_running_models(proc_models, compute_apps, ollama_models)

    headroom = compute_model_headroom(mem, gpus, running_models)

    # Sort buckets largest-first (omit 0-KiB optional buckets like gpu_active, vms, models)
    optional_zero = {"gpu_active", "vms", "models"}
    buckets_sorted = [
        b
        for b in sorted(buckets.values(), key=lambda x: (-x["kib"], x["id"]))
        if b["kib"] > 0 or b["id"] not in optional_zero
    ]

    mem_out = {
        "total_kib": mem["total_kib"],
        "mem_free_kib": mem["mem_free_kib"],
        "mem_avail_kib": mem["mem_avail_kib"],
        "page_cache_kib": mem["page_cache_kib"],
        "recl_slab_kib": mem["recl_slab_kib"],
        "gpu_active_kib": mem["gpu_active_kib"],
        "gpu_reclaim_kib": mem["gpu_reclaim_kib"],
        "kernel_reserve_kib": mem["kernel_reserve_kib"],
        "watermark_scale_factor": mem["watermark_scale_factor"],
        "ram_avail_kib": mem["ram_avail_kib"],
        "reclaimable_and_free_kib": mem["reclaimable_and_free_kib"],
        "real_used_kib": mem["real_used_kib"],
        "real_used_pct": mem["real_used_pct"],
        "classic_used_kib": mem["classic_used_kib"],
        "kernel_breakdown": kernel_breakdown,
    }

    return {
        "memory": mem_out,
        "swap": swap,
        "buckets": buckets,
        "buckets_sorted": buckets_sorted,
        "gpus": gpus,
        "primary_gpu": gpus[0] if gpus else None,
        "running_models": running_models,
        "model_headroom": headroom,
    }


def quick_perf_mem(
    *,
    gpustat_gpus: list[dict[str, Any]] | None = None,
    proc_table: dict[int, dict[str, Any]] | None = None,
    proc_root: pathlib.Path | str = "/proc",
    sys_root: pathlib.Path | str = "/sys",
    state_dir: pathlib.Path | str | None = None,
) -> dict[str, Any]:
    """Fast memory + model headroom helper for perf_snapshot.py.

    Never wakes a sleeping GPU and avoids spawning extra subprocesses when
    gpustat_gpus is already supplied by perf_snapshot.py.
    """
    p_root = pathlib.Path(proc_root)
    s_root = pathlib.Path(sys_root)
    st_dir = pathlib.Path(state_dir) if state_dir is not None else _default_state_dir()

    meminfo = parse_meminfo(p_root / "meminfo")
    watermark_scale = _read_int(p_root / "sys" / "vm" / "watermark_scale_factor")
    mem = compute_memory_accounting(meminfo, watermark_scale=watermark_scale)
    zram = read_zram_stats(s_root / "block")

    total_kib = mem["total_kib"]
    classic_used_kib = mem["classic_used_kib"]
    real_used_kib = mem["real_used_kib"]
    swap_total_kib = meminfo.get("SwapTotal", 0)
    swap_used_kib = max(0, swap_total_kib - meminfo.get("SwapFree", 0))

    # Build GPU list from already-collected gpustat_gpus when available (0 extra subprocesses!)
    gpus: list[dict[str, Any]] = []
    if gpustat_gpus is not None:
        cached_nv = _read_cached_nvidia_caps(st_dir)
        for g in gpustat_gpus:
            vendor = g.get("vendor", "")
            asleep = bool(g.get("asleep"))
            name = _clean_gpu_name(str(g.get("name") or "GPU"))
            if vendor == "nvidia":
                if not asleep and g.get("mem_total_mb"):
                    vtot = int(g["mem_total_mb"]) * 1024
                    vused = int(g.get("mem_used_mb") or 0) * 1024
                    vfree = max(0, vtot - vused)
                else:
                    vtot = int(cached_nv.get("vram_total_mib") or 0) * 1024
                    vused = 0
                    vfree = vtot if asleep else 0
                    if cached_nv.get("name"):
                        name = _clean_gpu_name(str(cached_nv["name"]))
                gpus.append(
                    {
                        "name": name,
                        "vendor": "nvidia",
                        "unified": False,
                        "asleep": asleep,
                        "vram_total_kib": vtot,
                        "vram_used_kib": vused,
                        "vram_free_kib": vfree,
                        "cap_kib": vtot,
                    }
                )
            elif vendor == "amd":
                vtot_mb = int(g.get("mem_total_mb") or 0)
                vused_mb = int(g.get("mem_used_mb") or 0)
                is_unified = vtot_mb < 4096
                if is_unified:
                    cap_kib = int(total_kib * 0.5)
                    used_kib = vused_mb * 1024 + mem["gpu_active_kib"]
                    free_kib = max(0, min(cap_kib - used_kib, mem["ram_avail_kib"]))
                else:
                    cap_kib = vtot_mb * 1024
                    used_kib = vused_mb * 1024
                    free_kib = max(0, cap_kib - used_kib)
                gpus.append(
                    {
                        "name": name,
                        "vendor": "amd",
                        "unified": is_unified,
                        "asleep": asleep,
                        "vram_total_kib": cap_kib,
                        "vram_used_kib": used_kib,
                        "vram_free_kib": free_kib,
                        "cap_kib": cap_kib,
                    }
                )
            elif vendor == "intel":
                pages_limit = _read_int(s_root / "module" / "ttm" / "parameters" / "pages_limit")
                if pages_limit and pages_limit > 0:
                    cap_kib = min(total_kib, pages_limit * 4) if total_kib > 0 else pages_limit * 4
                else:
                    frac = 0.75 if g.get("driver") == "xe" else 0.50
                    cap_kib = int(total_kib * frac)
                used_kib = mem["gpu_active_kib"]
                free_kib = max(0, min(cap_kib - used_kib, mem["ram_avail_kib"]))
                gpus.append(
                    {
                        "name": name,
                        "vendor": "intel",
                        "unified": True,
                        "asleep": False,
                        "vram_total_kib": cap_kib,
                        "vram_used_kib": used_kib,
                        "vram_free_kib": free_kib,
                        "cap_kib": cap_kib,
                    }
                )
        gpus.sort(key=lambda x: (x["unified"], -x["cap_kib"]))
    else:
        gpus, _ = probe_gpus(
            sys_root=s_root,
            total_kib=total_kib,
            ram_avail_kib=mem["ram_avail_kib"],
            gpu_active_kib=mem["gpu_active_kib"],
            wake_gpu=False,
            state_dir=st_dir,
        )

    # Identify running models cheaply from existing proc_table if provided
    proc_models: list[dict[str, Any]] = []
    if proc_table is not None:
        for pid, p in proc_table.items():
            comm = p.get("comm", "")
            argv = p.get("argv") or []
            if _is_model_comm(comm, argv):
                proc_models.append(
                    {
                        "pid": pid,
                        "comm": comm,
                        "argv": argv,
                        "name": _extract_model_label(comm, argv),
                        "engine": _detect_engine_name(comm, argv),
                        "ram_kib": p.get("rss_kb", 0),
                        "vram_kib": 0,
                        "source": "proc",
                    }
                )
    ollama_models = probe_ollama_ps(timeout=0.15)
    running_models = merge_running_models(proc_models, {}, ollama_models)
    headroom = compute_model_headroom(mem, gpus, running_models)

    return {
        "total_mb": total_kib // 1024,
        "used_mb": classic_used_kib // 1024,
        "pct": round(100 * classic_used_kib / total_kib) if total_kib > 0 else 0,
        "swap_total_mb": swap_total_kib // 1024,
        "swap_used_mb": swap_used_kib // 1024,
        "real_used_mb": real_used_kib // 1024,
        "real_pct": round(100 * real_used_kib / total_kib) if total_kib > 0 else 0,
        "reserve_mb": mem["kernel_reserve_kib"] // 1024,
        "watermark_scale": watermark_scale,
        "gpu_reclaim_mb": mem["gpu_reclaim_kib"] // 1024,
        "zram_saved_mb": zram["zram_saved_kib"] // 1024,
        "model_headroom": {
            "mode": headroom["mode"],
            "gpu_name": headroom["gpu_name"],
            "gpu_free_gib": round(headroom["gpu_free_gib"], 1),
            "gpu_total_gib": round(headroom["gpu_total_gib"], 1),
            "gpu_asleep": headroom["gpu_asleep"],
            "ram_avail_gib": round(headroom["ram_avail_gib"], 1),
            "hybrid_gib": round(headroom["hybrid_gib"], 1),
            "fit_summary": headroom["fit_summary"],
            "fit_short": headroom["fit_short"],
            "running_count": headroom["running_count"],
            "running_label": headroom["running_label"],
        },
    }


def fmt_kib(kib: int) -> str:
    """Format KiB cleanly as GiB or MiB."""
    if kib >= 1048576:
        return f"{kib / 1048576:.1f} GiB"
    if kib >= 1024:
        return f"{kib / 1024:.0f} MiB"
    return f"{kib} KiB"


def format_report(data: dict[str, Any]) -> str:
    """Render a clean, scannable CLI report of real memory & local model headroom."""
    mem = data["memory"]
    swap = data["swap"]
    hr = data["model_headroom"]
    lines: list[str] = []

    total_s = fmt_kib(mem["total_kib"])
    used_s = fmt_kib(mem["real_used_kib"])
    avail_s = fmt_kib(mem["ram_avail_kib"])
    lines.append(
        f"Obuntu Memory & Local Model Headroom   ({used_s} / {total_s} real used, {mem['real_used_pct']:.0f}%)"
    )
    lines.append("")

    # 1. Available for local models
    lines.append("Available for local models")
    if hr["mode"] == "discrete":
        sleep_note = " (asleep — D3cold, untouched)" if hr["gpu_asleep"] else ""
        lines.append(
            f"  {'Full GPU':22s} {fmt_kib(hr['gpu_free_kib']):>9s} / {fmt_kib(hr['gpu_total_kib']):<9s}  {hr['gpu_name']}{sleep_note}"
        )
        lines.append(
            f"  {'RAM available':22s} {avail_s:>9s}               MemAvailable + GPUReclaim"
        )
        lines.append(
            f"  {'Hybrid GPU+RAM':22s} {fmt_kib(hr['hybrid_avail_kib']):>9s}               VRAM + RAM (2 GiB OS margin)"
        )
    elif hr["mode"] == "unified":
        lines.append(
            f"  {'Unified GPU':22s} {fmt_kib(hr['gpu_free_kib']):>9s} / {fmt_kib(hr['gpu_total_kib']):<9s}  {hr['gpu_name']}"
        )
        lines.append(
            f"  {'RAM available':22s} {avail_s:>9s}               MemAvailable + GPUReclaim"
        )
    else:
        lines.append(
            f"  {'CPU RAM':22s} {avail_s:>9s}               No GPU detected"
        )
    lines.append(f"  {'Fit guide':22s} {hr['fit_summary']}")

    # 2. Running local models (when any loaded)
    running = data.get("running_models") or []
    if running:
        lines.append("")
        lines.append(f"Running local models ({len(running)})")
        for m in running:
            parts = []
            if m.get("vram_kib", 0) > 0:
                parts.append(f"{fmt_kib(m['vram_kib'])} VRAM")
            if m.get("ram_kib", 0) > 0:
                parts.append(f"{fmt_kib(m['ram_kib'])} RAM")
            mem_str = " + ".join(parts) if parts else "0 MiB"
            lines.append(f"  {m['name'][:28]:28s} {mem_str:>20s}  [{m['engine']}]")

    # 3. Used breakdown (sorted descending, with top 3 contributors per bucket)
    lines.append("")
    lines.append(f"Used ({used_s})")
    for b in data.get("buckets_sorted", []):
        top_items = b.get("top") or []
        top_s = ", ".join(
            f"{t['name']} {fmt_kib(t['kib'])}" for t in top_items if t.get("kib", 0) > 0
        )
        suffix = f"  ({top_s})" if top_s else ""
        lines.append(f"  {b['label']:22s} {fmt_kib(b['kib']):>9s}{suffix}")

    # 4. Reclaimable & free
    lines.append("")
    lines.append(f"Reclaimable & free ({fmt_kib(mem['reclaimable_and_free_kib'])})")
    lines.append(
        f"  {'Free & cache':22s} {fmt_kib(mem['mem_avail_kib']):>9s}  (free {fmt_kib(mem['mem_free_kib'])}, page cache {fmt_kib(mem['page_cache_kib'])}, slab {fmt_kib(mem['recl_slab_kib'])})"
    )
    if mem["gpu_reclaim_kib"] > 0:
        lines.append(
            f"  {'GPU reclaimable':22s} {fmt_kib(mem['gpu_reclaim_kib']):>9s}  (reusable GPUReclaim pages)"
        )
    if mem["kernel_reserve_kib"] > 0:
        wm = mem.get("watermark_scale_factor")
        wm_s = f", scale {wm}" if wm is not None else ""
        lines.append(
            f"  {'Kernel reserve':22s} {fmt_kib(mem['kernel_reserve_kib']):>9s}  (kswapd watermark{wm_s})"
        )

    # 5. Swap / ZRAM (when configured or active)
    if swap["total_kib"] > 0 or swap["zram_devices"] > 0:
        lines.append("")
        lines.append("Swap / ZRAM")
        lines.append(
            f"  {'Swap used':22s} {fmt_kib(swap['used_kib']):>9s} / {fmt_kib(swap['total_kib'])}"
        )
        if swap["zram_devices"] > 0:
            if swap["zram_orig_kib"] > 0:
                lines.append(
                    f"  {'ZRAM compressed':22s} {fmt_kib(swap['zram_compr_kib']):>9s}  (from {fmt_kib(swap['zram_orig_kib'])}, saved {fmt_kib(swap['zram_saved_kib'])}, {swap['zram_ratio']:.2f}x)"
                )
            else:
                lines.append(
                    f"  {'ZRAM':22s} {'idle':>9s}  ({swap['zram_devices']} device(s) active, 0 MiB stored)"
                )

    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Real memory accounting and local AI model headroom for Obuntu"
    )
    parser.add_argument("--json", action="store_true", help="Output structured JSON")
    parser.add_argument(
        "--wake-gpu",
        action="store_true",
        help="Allow waking a runtime-suspended (D3cold) NVIDIA GPU to query live VRAM",
    )
    args = parser.parse_args(argv)
    data = collect(wake_gpu=args.wake_gpu)
    if args.json:
        print(json.dumps(data, indent=2))
    else:
        print(format_report(data))
    return 0


if __name__ == "__main__":
    sys.exit(main())
