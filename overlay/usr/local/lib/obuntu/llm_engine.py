#!/usr/bin/env python3
"""
Obuntu Universal LLM Hardware Prober, GGUF Model Inspector, 4-Tier Splitter & AI Tuning Engine
- Model-agnostic: works for ANY GGUF model (dense, MoE, Engram/PLE, multimodal, LoRA, draft).
- Hardware-profile driven: fine-tuned machine configs (e.g. dell-precision-7680.toml) +
  adaptive-generic baseline + AI-generated per-machine profiles in ~/.config/obuntu/llm-profiles/.
- 4-Tier placement planner: VRAM -> Pinned RAM -> Fast NVMe(s) (with exFAT/LUKS/P2P checks) ->
  Optional LAN/Tailscale RPC peers.
- Zero third-party Python dependencies (pure stdlib + tomllib).
- Respects Obuntu's NVIDIA RTD3 D3cold 0W idle rule (never wakes a sleeping GPU passively).
"""
from __future__ import annotations

import copy
import datetime
import json
import math
import os
import pathlib
import platform
import re
import shlex
import shutil
import struct
import subprocess
import tempfile
import tomllib
import urllib.error
import urllib.parse
import urllib.request
from typing import Any

# Resolve system paths with fallback to repo checkout (for running directly from git tree)
_THIS_FILE = pathlib.Path(__file__).resolve()
_REPO_OVERLAY = _THIS_FILE.parents[4] if len(_THIS_FILE.parents) >= 5 and (_THIS_FILE.parents[4] / "etc/obuntu").is_dir() else None


def _resolve_dir(sys_path: str, rel_overlay: str) -> pathlib.Path:
    p = pathlib.Path(sys_path)
    if p.is_dir():
        return p
    if _REPO_OVERLAY is not None:
        alt = _REPO_OVERLAY / rel_overlay
        if alt.is_dir():
            return alt
    return p


SYS_PROFILES_DIR = _resolve_dir("/etc/obuntu/llm-profiles", "etc/obuntu/llm-profiles")
NATIVE_SRC_DIR = _resolve_dir("/usr/share/obuntu/llm-native", "usr/share/obuntu/llm-native")
USER_CFG_DIR = pathlib.Path(os.environ.get("XDG_CONFIG_HOME", pathlib.Path.home() / ".config")) / "obuntu"
USER_PROFILES_DIR = USER_CFG_DIR / "llm-profiles"
USER_PEERS_FILE = USER_CFG_DIR / "llm-peers.toml"
USER_CACHE_DIR = pathlib.Path(os.environ.get("XDG_CACHE_HOME", pathlib.Path.home() / ".cache")) / "obuntu/llm-native"
USER_STATE_DIR = pathlib.Path(os.environ.get("XDG_STATE_HOME", pathlib.Path.home() / ".local/state")) / "obuntu"

# GGML quantization type metadata: id -> (name, block_elements, block_bytes)
GGML_TYPES: dict[int, tuple[str, int, int]] = {
    0: ("F32", 1, 4),
    1: ("F16", 1, 2),
    2: ("Q4_0", 32, 18),
    3: ("Q4_1", 32, 20),
    6: ("Q5_0", 32, 22),
    7: ("Q5_1", 32, 24),
    8: ("Q8_0", 32, 34),
    9: ("Q8_1", 32, 36),
    10: ("Q2_K", 256, 84),
    11: ("Q3_K", 256, 110),
    12: ("Q4_K", 256, 144),
    13: ("Q5_K", 256, 176),
    14: ("Q6_K", 256, 210),
    15: ("Q8_K", 256, 292),
    16: ("IQ2_XXS", 256, 66),
    17: ("IQ2_XS", 256, 74),
    18: ("IQ3_XXS", 256, 98),
    19: ("IQ1_S", 256, 50),
    20: ("IQ4_NL", 32, 18),
    21: ("IQ3_S", 256, 110),
    22: ("IQ2_S", 256, 82),
    23: ("IQ4_XS", 256, 136),
    24: ("I8", 1, 1),
    25: ("I16", 1, 2),
    26: ("I32", 1, 4),
    27: ("I64", 1, 8),
    28: ("F64", 1, 8),
    29: ("IQ1_M", 256, 56),
    30: ("BF16", 1, 2),
    34: ("TQ1_0", 256, 54),
    35: ("TQ2_0", 256, 66),
    39: ("MXFP4", 32, 17),
}


def slugify(text: str) -> str:
    s = re.sub(r"[^a-z0-9]+", "-", text.lower()).strip("-")
    return s or "unknown-machine"


def _read_text(path: pathlib.Path, default: str = "") -> str:
    try:
        return path.read_text(errors="replace").strip()
    except Exception:
        return default


def _run_cmd(cmd: list[str], timeout: int = 8) -> tuple[int, str, str]:
    try:
        r = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
        return r.returncode, r.stdout.strip(), r.stderr.strip()
    except Exception as e:
        return 1, "", str(e)


def _format_cpu_list(cpus: list[int]) -> str:
    if not cpus:
        return ""
    cpus = sorted(set(cpus))
    ranges: list[str] = []
    start = prev = cpus[0]
    for c in cpus[1:]:
        if c == prev + 1:
            prev = c
        else:
            ranges.append(f"{start}-{prev}" if start != prev else str(start))
            start = prev = c
    ranges.append(f"{start}-{prev}" if start != prev else str(start))
    return ",".join(ranges)


# ---------------------------------------------------------------------------
# 1. Deep Hardware Prober (CPU P/E, SIMD, RAM, GPU/ReBAR, NVMe/FS/LUKS, Kernel)
# ---------------------------------------------------------------------------

def _probe_cpu() -> dict[str, Any]:
    arch = platform.machine()
    logical = os.cpu_count() or 1
    model = arch
    flags: set[str] = set()
    cpuinfo = _read_text(pathlib.Path("/proc/cpuinfo"))
    for ln in cpuinfo.splitlines():
        if ln.lower().startswith(("model name", "hardware")) and ":" in ln and model == arch:
            model = ln.split(":", 1)[1].strip()
        if ln.lower().startswith(("flags", "features")) and ":" in ln and not flags:
            flags = set(ln.split(":", 1)[1].strip().split())

    # Group physical cores and detect hybrid P-core vs E-core via max frequency clusters
    by_phys: dict[tuple[int, int], tuple[int, int]] = {}
    cpu_root = pathlib.Path("/sys/devices/system/cpu")
    for cdir in sorted(cpu_root.glob("cpu[0-9]*"), key=lambda p: int(p.name[3:])):
        cid = int(cdir.name[3:])
        core_s = _read_text(cdir / "topology/core_id")
        pkg_s = _read_text(cdir / "topology/physical_package_id", "0")
        freq_s = _read_text(cdir / "cpufreq/cpuinfo_max_freq", "0")
        core_id = int(core_s) if core_s.isdigit() else cid
        pkg_id = int(pkg_s) if pkg_s.isdigit() else 0
        max_khz = int(freq_s) if freq_s.isdigit() else 0
        key = (pkg_id, core_id)
        if key not in by_phys:
            by_phys[key] = (cid, max_khz)

    freqs = [v[1] for v in by_phys.values() if v[1] > 0]
    max_freq = max(freqs) if freqs else 0
    threshold = int(max_freq * 0.85) if max_freq else 0

    p_cpus: list[int] = []
    e_cpus: list[int] = []
    for cid, fk in sorted(by_phys.values(), key=lambda x: x[0]):
        if max_freq > 0 and fk > 0 and fk < threshold:
            e_cpus.append(cid)
        else:
            p_cpus.append(cid)

    phys_cpus = sorted(p_cpus + e_cpus)
    interesting_simd = [
        f for f in ("avx512f", "avx512_vnni", "avx512_bf16", "amx_tile", "amx_int8",
                    "avx_vnni", "avx2", "fma", "f16c", "asimddp", "i8mm", "bf16", "sve")
        if f in flags
    ]

    return {
        "arch": arch,
        "model": model,
        "logical_threads": logical,
        "physical_cores": len(phys_cpus) or logical,
        "hybrid_pe": bool(p_cpus and e_cpus),
        "p_cores": len(p_cpus),
        "e_cores": len(e_cpus),
        "p_core_cpus": _format_cpu_list(p_cpus),
        "e_core_cpus": _format_cpu_list(e_cpus),
        "physical_cpus": _format_cpu_list(phys_cpus),
        "max_freq_mhz": round(max_freq / 1000.0, 0) if max_freq else 0,
        "simd": interesting_simd,
        "has_avx512": "avx512f" in flags,
        "has_avx_vnni": "avx_vnni" in flags or "avx512_vnni" in flags,
        "has_avx2": "avx2" in flags,
        "has_amx": "amx_tile" in flags,
    }


def _probe_memory() -> dict[str, Any]:
    mem: dict[str, int] = {}
    for ln in _read_text(pathlib.Path("/proc/meminfo")).splitlines():
        if ":" in ln:
            k, v = ln.split(":", 1)
            toks = v.strip().split()
            if toks and toks[0].isdigit():
                mem[k] = int(toks[0])
    total_gib = round(mem.get("MemTotal", 0) / (1024 * 1024), 2)
    avail_gib = round(mem.get("MemAvailable", 0) / (1024 * 1024), 2)
    swap_gib = round(mem.get("SwapTotal", 0) / (1024 * 1024), 2)
    return {
        "total_gib": total_gib,
        "available_gib": avail_gib,
        "swap_gib": swap_gib,
        "hugepages_total": mem.get("HugePages_Total", 0),
    }


def _probe_gpu(allow_wake_gpu: bool = False) -> dict[str, Any]:
    nvidia_suspended = False
    has_nvidia_pci = False
    has_amd_pci = False
    has_intel_gpu = False
    for dev in pathlib.Path("/sys/bus/pci/devices").glob("*"):
        vendor = _read_text(dev / "vendor")
        cls = _read_text(dev / "class")
        if not cls.startswith(("0x0300", "0x0302")):
            continue
        if vendor == "0x10de":
            has_nvidia_pci = True
            rstat = _read_text(dev / "power/runtime_status", "active")
            if rstat == "suspended":
                nvidia_suspended = True
        elif vendor == "0x1002":
            has_amd_pci = True
        elif vendor == "0x8086":
            has_intel_gpu = True

    info: dict[str, Any] = {
        "backend": "cpu",
        "name": "CPU Only",
        "state": "none",
        "vram_total_mib": 0,
        "vram_free_mib": 0,
        "bar1_total_mib": 0,
        "rebar_enabled": False,
        "pcie_gen": 0,
        "pcie_width": 0,
        "compute_cap": "",
        "cuda_arch": "",
        "driver_version": "",
        "nvcc_available": bool(shutil.which("nvcc") or list(pathlib.Path("/usr/local").glob("cuda*/bin/nvcc"))),
        "hipcc_available": bool(shutil.which("hipcc")),
        "vulkan_available": bool(shutil.which("vulkaninfo")),
        "d3cold_sleeping": nvidia_suspended,
    }

    if has_nvidia_pci and shutil.which("nvidia-smi") and (allow_wake_gpu or not nvidia_suspended):
        rc, out, _ = _run_cmd([
            "nvidia-smi",
            "--query-gpu=name,memory.total,memory.free,compute_cap,driver_version,pcie.link.gen.max,pcie.link.width.max",
            "--format=csv,noheader,nounits",
        ])
        if rc == 0 and out:
            parts = [p.strip() for p in out.splitlines()[0].split(",")]
            if len(parts) >= 7:
                vram_tot = int(float(parts[1]))
                vram_free = int(float(parts[2]))
                cc = parts[3]
                info.update({
                    "backend": "cuda",
                    "name": parts[0],
                    "state": "active",
                    "vram_total_mib": vram_tot,
                    "vram_free_mib": vram_free,
                    "compute_cap": cc,
                    "cuda_arch": cc.replace(".", ""),
                    "driver_version": parts[4],
                    "pcie_gen": int(parts[5]) if parts[5].isdigit() else 0,
                    "pcie_width": int(parts[6]) if parts[6].isdigit() else 0,
                })
                # Check BAR1 (Resizable BAR)
                rc2, qout, _ = _run_cmd(["nvidia-smi", "-q"])
                if rc2 == 0:
                    m = re.search(r"BAR1 Memory Usage\s+Total\s*:\s*(\d+)\s*MiB", qout)
                    if m:
                        bar1 = int(m.group(1))
                        info["bar1_total_mib"] = bar1
                        info["rebar_enabled"] = bar1 >= max(1024, int(vram_tot * 0.9))
                try:
                    USER_STATE_DIR.mkdir(parents=True, exist_ok=True)
                    (USER_STATE_DIR / "gpu-vram-mb").write_text(str(vram_tot))
                except Exception:
                    pass
    elif nvidia_suspended:
        cached = _read_text(USER_STATE_DIR / "gpu-vram-mb")
        vram_tot = int(cached) if cached.isdigit() else 0
        info.update({
            "backend": "cuda",
            "name": "NVIDIA dGPU (D3cold sleeping — 0W; pass --wake-gpu to query)",
            "state": "d3cold",
            "vram_total_mib": vram_tot,
            "vram_free_mib": vram_tot,
        })
    elif has_amd_pci and shutil.which("rocm-smi"):
        info["backend"] = "rocm"
        info["name"] = "AMD ROCm GPU"
        info["state"] = "active"
    elif (has_amd_pci or has_intel_gpu) and info["vulkan_available"]:
        info["backend"] = "vulkan"
        info["name"] = "Vulkan GPU (AMD/Intel)"
        info["state"] = "active"

    return info


def _probe_storage() -> dict[str, Any]:
    nvme_links: dict[str, dict[str, Any]] = {}
    for d in sorted(pathlib.Path("/sys/class/nvme").glob("nvme*")):
        dev = (d / "device").resolve()
        model = _read_text(d / "model")
        speed = _read_text(dev / "current_link_speed")
        width = _read_text(dev / "current_link_width")
        nvme_links[d.name] = {
            "controller": d.name,
            "model": model,
            "link_speed": speed,
            "link_width": int(width) if width.isdigit() else 0,
        }

    mounts: list[dict[str, Any]] = []
    rc, out, _ = _run_cmd(["lsblk", "-J", "-b", "-o", "NAME,SIZE,TYPE,FSTYPE,MOUNTPOINT,MODEL,TRAN,ROTA"])
    if rc == 0 and out:
        try:
            tree = json.loads(out)

            def walk(node: dict[str, Any], anc_crypt: bool, anc_tran: str, anc_model: str, anc_disk: str, anc_rota: bool):
                ntype = node.get("type", "")
                name = node.get("name", "")
                fstype = (node.get("fstype") or "").lower()
                is_crypt = anc_crypt or ntype == "crypt" or "luks" in fstype
                tran = node.get("tran") or anc_tran or ("nvme" if name.startswith("nvme") else "")
                model = (node.get("model") or anc_model or "").strip()
                disk = name if ntype == "disk" else anc_disk
                rota = bool(node.get("rota")) if node.get("rota") is not None else anc_rota
                mp = node.get("mountpoint")
                if mp and mp not in ("[SWAP]", "/boot", "/boot/efi", "/recovery") and not mp.startswith("/snap"):
                    try:
                        st = os.statvfs(mp)
                        free_gb = round((st.f_bavail * st.f_frsize) / 1e9, 1)
                        total_gb = round((st.f_blocks * st.f_frsize) / 1e9, 1)
                    except Exception:
                        free_gb = 0.0
                        total_gb = round((node.get("size") or 0) / 1e9, 1)
                    warnings: list[str] = []
                    if fstype in ("exfat", "vfat", "ntfs", "fuseblk"):
                        warnings.append(f"filesystem={fstype} serializes parallel reads (~5x slower for MoE streaming); use ext4/xfs")
                    if is_crypt:
                        warnings.append("LUKS encrypted (AES-XTS CPU overhead reduces sustained NVMe streaming bandwidth)")
                    if tran == "usb":
                        warnings.append("USB transport (high latency / lower sustained bandwidth than internal PCIe NVMe)")
                    if rota:
                        warnings.append("rotational HDD (unsuitable for MoE/Engram random lookups)")
                    ctrl = re.match(r"^(nvme\d+)", disk)
                    nvme_info = nvme_links.get(ctrl.group(1), {}) if ctrl else {}
                    mounts.append({
                        "mountpoint": mp,
                        "device": name,
                        "disk": disk,
                        "model": model or nvme_info.get("model", ""),
                        "transport": tran or "unknown",
                        "fstype": fstype or "unknown",
                        "encrypted_luks": is_crypt,
                        "rotational": rota,
                        "total_gb": total_gb,
                        "free_gb": free_gb,
                        "link_speed": nvme_info.get("link_speed", ""),
                        "link_width": nvme_info.get("link_width", 0),
                        "warnings": warnings,
                    })
                for ch in node.get("children", []) or []:
                    walk(ch, is_crypt, tran, model, disk, rota)

            for blk in tree.get("blockdevices", []):
                walk(blk, False, "", "", "", False)
        except Exception:
            pass

    nvme_count = len(nvme_links)
    return {
        "nvme_controllers": list(nvme_links.values()),
        "nvme_count": nvme_count,
        "dual_nvme_stripe_possible": nvme_count >= 2,
        "mounts": mounts,
    }


def _probe_kernel() -> dict[str, Any]:
    rel = platform.release()
    cfg_path = pathlib.Path(f"/boot/config-{rel}")
    cfg_txt = _read_text(cfg_path)
    p2pdma = "CONFIG_PCI_P2PDMA=y" in cfg_txt
    io_uring = "CONFIG_IO_URING=y" in cfg_txt
    headers = pathlib.Path(f"/usr/src/linux-headers-{rel}").is_dir()
    rc, sb_out, _ = _run_cmd(["mokutil", "--sb-state"])
    secure_boot = (rc == 0 and "enabled" in sb_out.lower())
    return {
        "release": rel,
        "pci_p2pdma": p2pdma,
        "io_uring": io_uring,
        "linux_headers": headers,
        "secure_boot": secure_boot,
    }


def _probe_engines() -> dict[str, str]:
    found: dict[str, str] = {}
    search_extra = [
        pathlib.Path.home() / ".local/bin",
        pathlib.Path.home() / ".local/share/obuntu/llm-engines/bin",
    ]
    for name in ("llama-server", "llama-cli", "llama-bench", "rpc-server",
                 "ds41_generate", "strata-dsv41", "strata", "xolotl",
                 "rustingstrata", "ollama", "vllm"):
        p = shutil.which(name)
        if not p:
            for d in search_extra:
                cand = d / name
                if cand.is_file() and os.access(cand, os.X_OK):
                    p = str(cand)
                    break
        if p:
            found[name] = p
    return found


def compile_and_run_native_bench(pcores: int = 0, disk_dir: str | None = None) -> dict[str, Any]:
    src = NATIVE_SRC_DIR / "obuntu-hw-bench.c"
    if not src.is_file() or not shutil.which("gcc"):
        return {"available": False, "reason": "gcc or obuntu-hw-bench.c not found"}
    USER_CACHE_DIR.mkdir(parents=True, exist_ok=True)
    bin_path = USER_CACHE_DIR / f"obuntu-hw-bench-{platform.machine()}"
    need_build = (not bin_path.is_file()) or (src.stat().st_mtime > bin_path.stat().st_mtime)
    if need_build:
        rc, _, err = _run_cmd([
            "gcc", "-O3", "-march=native", "-fopenmp", "-pthread",
            str(src), "-o", str(bin_path),
        ], timeout=30)
        if rc != 0:
            # Retry without -march=native for exotic virtualized CPUs
            rc, _, err = _run_cmd([
                "gcc", "-O3", "-fopenmp", "-pthread", str(src), "-o", str(bin_path),
            ], timeout=30)
            if rc != 0:
                return {"available": False, "reason": f"compile failed: {err[:200]}"}

    cmd = [str(bin_path)]
    if pcores > 0:
        cmd.extend(["--pcores", str(pcores)])
    if disk_dir:
        cmd.extend(["--disk-dir", disk_dir])
    rc, out, err = _run_cmd(cmd, timeout=60)
    if rc != 0:
        return {"available": False, "reason": f"run failed: {err[:200]}"}
    try:
        data = json.loads(out)
        data["available"] = True
        return data
    except Exception as e:
        return {"available": False, "reason": f"invalid json: {e}"}


def load_peers() -> list[dict[str, Any]]:
    if not USER_PEERS_FILE.is_file():
        return []
    try:
        data = tomllib.loads(USER_PEERS_FILE.read_text())
        return list(data.get("peers", []))
    except Exception:
        return []


def probe_hardware(allow_wake_gpu: bool = False, run_bench: bool = False, bench_disk_dir: str | None = None) -> dict[str, Any]:
    vendor = _read_text(pathlib.Path("/sys/class/dmi/id/sys_vendor"), "Unknown")
    product = _read_text(pathlib.Path("/sys/class/dmi/id/product_name"), "Unknown")
    hw_env_profile = ""
    hw_env = pathlib.Path("/etc/obuntu/hardware.env")
    if hw_env.is_file():
        m = re.search(r'HW_PROFILE="([^"]+)"', _read_text(hw_env))
        if m:
            hw_env_profile = m.group(1)

    cpu = _probe_cpu()
    mem = _probe_memory()
    gpu = _probe_gpu(allow_wake_gpu=allow_wake_gpu)
    storage = _probe_storage()
    kernel = _probe_kernel()
    engines = _probe_engines()
    peers = load_peers()

    slug = hw_env_profile if hw_env_profile and hw_env_profile != "adaptive-generic" else slugify(f"{vendor}-{product}")
    if "precision 7680" in product.lower():
        slug = "dell-precision-7680"

    bench: dict[str, Any] = {"available": False}
    if run_bench:
        bench = compile_and_run_native_bench(pcores=cpu["p_cores"] or 0, disk_dir=bench_disk_dir)

    return {
        "timestamp": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "machine": {
            "vendor": vendor,
            "product": product,
            "slug": slug,
            "hw_env_profile": hw_env_profile,
        },
        "cpu": cpu,
        "memory": mem,
        "gpu": gpu,
        "storage": storage,
        "kernel": kernel,
        "engines": engines,
        "peers": peers,
        "bench": bench,
    }


# ---------------------------------------------------------------------------
# 2. Two-Tier Hardware Profile Resolver (Machine-Specific -> Adaptive-Generic)
# ---------------------------------------------------------------------------

def _deep_merge(base: dict[str, Any], override: dict[str, Any]) -> dict[str, Any]:
    out = copy.deepcopy(base)
    for k, v in override.items():
        if isinstance(v, dict) and isinstance(out.get(k), dict):
            out[k] = _deep_merge(out[k], v)
        else:
            out[k] = copy.deepcopy(v)
    return out


def list_profiles() -> list[dict[str, str]]:
    items: list[dict[str, str]] = []
    seen: set[tuple[str, str]] = set()
    for scope, d in (("user", USER_PROFILES_DIR), ("system", SYS_PROFILES_DIR)):
        if not d.is_dir():
            continue
        for f in sorted(d.glob("*.toml")):
            try:
                data = tomllib.loads(f.read_text())
                pid = str(data.get("profile_id", f.stem))
                desc = str(data.get("description", ""))
                src = str(data.get("source", scope))
                if (scope, pid) not in seen:
                    seen.add((scope, pid))
                    items.append({"scope": scope, "profile_id": pid, "source": src, "path": str(f), "description": desc})
            except Exception:
                pass
    return items


def _profile_matches_hw(prof: dict[str, Any], hw: dict[str, Any]) -> bool:
    m = prof.get("match") or {}
    prod = (hw["machine"]["product"] + " " + hw["machine"]["vendor"]).lower()
    cpu_m = hw["cpu"]["model"].lower()
    gpu_m = hw["gpu"]["name"].lower()
    dmi_list = [x.lower() for x in m.get("dmi_product_contains", []) if x]
    if dmi_list and any(tok in prod for tok in dmi_list):
        return True
    cpu_list = [x.lower() for x in m.get("cpu_model_contains", []) if x]
    gpu_list = [x.lower() for x in m.get("gpu_name_contains", []) if x]
    if cpu_list and gpu_list and any(t in cpu_m for t in cpu_list) and any(t in gpu_m for t in gpu_list):
        return True
    return False


def load_effective_profile(hw: dict[str, Any], explicit_profile: str | None = None) -> tuple[dict[str, Any], dict[str, Any]]:
    # 1. Start from system adaptive-generic baseline
    generic_path = SYS_PROFILES_DIR / "adaptive-generic.toml"
    base = tomllib.loads(generic_path.read_text()) if generic_path.is_file() else {}
    layers = [f"system:{generic_path.name}"]

    # 2. User generic override (optional)
    user_gen = USER_PROFILES_DIR / "adaptive-generic.toml"
    if user_gen.is_file():
        base = _deep_merge(base, tomllib.loads(user_gen.read_text()))
        layers.append(f"user:{user_gen.name}")

    # 3. Matched machine-specific profile (explicit or DMI/CPU/GPU match)
    matched_id = explicit_profile or hw["machine"]["slug"]
    sys_match: pathlib.Path | None = None
    if explicit_profile:
        cand = SYS_PROFILES_DIR / f"{explicit_profile}.toml"
        if cand.is_file():
            sys_match = cand
    else:
        cand = SYS_PROFILES_DIR / f"{matched_id}.toml"
        if cand.is_file():
            sys_match = cand
        elif SYS_PROFILES_DIR.is_dir():
            for f in sorted(SYS_PROFILES_DIR.glob("*.toml")):
                if f.stem == "adaptive-generic":
                    continue
                try:
                    p = tomllib.loads(f.read_text())
                    if _profile_matches_hw(p, hw):
                        sys_match = f
                        matched_id = p.get("profile_id", f.stem)
                        break
                except Exception:
                    pass

    if sys_match and sys_match.is_file():
        base = _deep_merge(base, tomllib.loads(sys_match.read_text()))
        layers.append(f"system:{sys_match.name}")

    # 4. User / AI-tuned machine-specific profile (highest priority)
    user_match = USER_PROFILES_DIR / f"{matched_id}.toml"
    if user_match.is_file():
        base = _deep_merge(base, tomllib.loads(user_match.read_text()))
        layers.append(f"user:{user_match.name}")

    # 5. Resolve dynamic "auto" / 0 fields from live hardware probe
    eff = copy.deepcopy(base)
    c = eff.setdefault("cpu", {})
    m = eff.setdefault("memory", {})
    g = eff.setdefault("gpu", {})
    s = eff.setdefault("storage", {})
    b = eff.setdefault("build", {})

    if not c.get("arch") or c.get("arch") == "auto":
        c["arch"] = hw["cpu"]["arch"]
    if not c.get("p_cores"):
        c["hybrid_pe"] = hw["cpu"]["hybrid_pe"]
        c["p_cores"] = hw["cpu"]["p_cores"]
        c["e_cores"] = hw["cpu"]["e_cores"]
        c["p_core_cpus"] = hw["cpu"]["p_core_cpus"]
        c["physical_cpus"] = hw["cpu"]["physical_cpus"]
    if not c.get("simd"):
        c["simd"] = hw["cpu"]["simd"]
        c["has_avx512"] = hw["cpu"]["has_avx512"]
        c["has_amx"] = hw["cpu"]["has_amx"]
    if not c.get("decode_threads"):
        phys = hw["cpu"]["physical_cores"]
        if hw["cpu"]["hybrid_pe"]:
            c["decode_threads"] = min(phys, hw["cpu"]["p_cores"] + max(4, hw["cpu"]["e_cores"] // 2))
            c["decode_pcore_only_threads"] = hw["cpu"]["p_cores"]
        else:
            c["decode_threads"] = phys
            c["decode_pcore_only_threads"] = phys
    if not c.get("prefill_threads"):
        c["prefill_threads"] = hw["cpu"]["physical_cores"]

    if not m.get("ram_total_gib"):
        m["ram_total_gib"] = hw["memory"]["total_gib"]
    if not m.get("ram_reserve_gib"):
        m["ram_reserve_gib"] = round(max(4.0, hw["memory"]["total_gib"] * 0.15), 1)
    if hw["bench"].get("available") and hw["bench"].get("ram_read_gbps_all", 0) > 0:
        m["measured_read_gbps"] = hw["bench"]["ram_read_gbps_all"]
        m["measured_pcore_read_gbps"] = hw["bench"].get("ram_read_gbps_pcore", 0.0)
    elif not m.get("measured_read_gbps"):
        m["measured_read_gbps"] = 45.0 if hw["memory"]["total_gib"] >= 32 else 30.0

    if not g.get("backend") or g.get("backend") == "auto":
        g["backend"] = hw["gpu"]["backend"]
    if not g.get("name") or g.get("name") == "auto":
        g["name"] = hw["gpu"]["name"]
    if not g.get("vram_total_mib"):
        g["vram_total_mib"] = hw["gpu"]["vram_total_mib"]
    if hw["gpu"]["vram_total_mib"] > 0 and not g.get("bar1_mib"):
        g["bar1_mib"] = hw["gpu"]["bar1_total_mib"]
        g["rebar_enabled"] = hw["gpu"]["rebar_enabled"]
    if not g.get("cuda_arch") or g.get("cuda_arch") == "native":
        if hw["gpu"]["cuda_arch"]:
            g["cuda_arch"] = hw["gpu"]["cuda_arch"]
    if not g.get("vram_bw_gbps"):
        vram_gb = g["vram_total_mib"] / 1024.0
        g["vram_bw_gbps"] = 900.0 if vram_gb >= 24 else (400.0 if vram_gb >= 12 else (256.0 if vram_gb >= 6 else 0.0))

    if hw["bench"].get("available") and hw["bench"].get("disk_tested"):
        s["expected_nvme_read_gbps"] = max(
            hw["bench"].get("disk_read_gbps_8t", 0.0),
            hw["bench"].get("disk_read_gbps_4t", 0.0),
            hw["bench"].get("disk_read_gbps_1t", 0.0),
        )
    elif not s.get("expected_nvme_read_gbps"):
        has_nvme = hw["storage"]["nvme_count"] > 0
        s["expected_nvme_read_gbps"] = 5.0 if has_nvme else 0.5
    if not s.get("p2pdma_candidate"):
        s["p2pdma_candidate"] = bool(hw["kernel"]["pci_p2pdma"] and g.get("rebar_enabled") and hw["storage"]["nvme_count"] > 0)

    # Auto-populate build flags for generic profile from live probe
    if eff.get("profile_id") == "adaptive-generic":
        ll_flags = list(b.get("llama_cpp_cmake_flags", ["-DGGML_NATIVE=ON", "-DGGML_RPC=ON"]))
        if g["backend"] == "cuda" and "-DGGML_CUDA=ON" not in ll_flags:
            ll_flags.extend(["-DGGML_CUDA=ON", "-DGGML_CUDA_FA_ALL_QUANTS=ON"])
            if g.get("cuda_arch") and g["cuda_arch"] != "native":
                ll_flags.append(f"-DCMAKE_CUDA_ARCHITECTURES={g['cuda_arch']}")
        elif g["backend"] == "rocm" and "-DGGML_HIP=ON" not in ll_flags:
            ll_flags.append("-DGGML_HIP=ON")
        elif g["backend"] == "vulkan" and "-DGGML_VULKAN=ON" not in ll_flags:
            ll_flags.append("-DGGML_VULKAN=ON")
        if hw["cpu"]["has_avx_vnni"] and "-DGGML_AVX_VNNI=ON" not in ll_flags:
            ll_flags.append("-DGGML_AVX_VNNI=ON")
        b["llama_cpp_cmake_flags"] = ll_flags

    provenance = {
        "effective_profile_id": eff.get("profile_id", "adaptive-generic"),
        "machine_slug": hw["machine"]["slug"],
        "layers": layers,
        "is_machine_specific": eff.get("profile_id") != "adaptive-generic",
    }
    return eff, provenance


# ---------------------------------------------------------------------------
# 3. Universal GGUF Anatomy Inspector (Local Single/Multi-Shard + Remote HF)
# ---------------------------------------------------------------------------

def _parse_gguf_header_bytes(data: bytes) -> dict[str, Any]:
    if len(data) < 24 or data[:4] != b"GGUF":
        raise ValueError("Not a valid GGUF header (missing GGUF magic)")
    ver, n_tensors, n_kv = struct.unpack_from("<IQQ", data, 4)
    off = 24

    def read_str(o: int) -> tuple[str, int]:
        if o + 8 > len(data):
            raise EOFError("truncated string len")
        l, = struct.unpack_from("<Q", data, o)
        o += 8
        if o + l > len(data):
            raise EOFError("truncated string body")
        return data[o:o + l].decode("utf-8", errors="replace"), o + l

    scalar_fmt = {
        0: ("<B", 1), 1: ("<b", 1), 2: ("<H", 2), 3: ("<h", 2),
        4: ("<I", 4), 5: ("<i", 4), 6: ("<f", 4), 7: ("<?", 1),
        10: ("<Q", 8), 11: ("<q", 8), 12: ("<d", 8),
    }

    def read_val(vt: int, o: int, keep: bool) -> tuple[Any, int]:
        if vt in scalar_fmt:
            fmt, sz = scalar_fmt[vt]
            if o + sz > len(data):
                raise EOFError("truncated scalar")
            val = struct.unpack_from(fmt, data, o)[0] if keep else None
            return val, o + sz
        if vt == 8:
            if o + 8 > len(data):
                raise EOFError("truncated str")
            l, = struct.unpack_from("<Q", data, o)
            o += 8
            if o + l > len(data):
                raise EOFError("truncated str body")
            val = data[o:o + l].decode("utf-8", errors="replace") if (keep and l <= 256) else None
            return val, o + l
        if vt == 9:
            if o + 12 > len(data):
                raise EOFError("truncated array hdr")
            atype, alen = struct.unpack_from("<IQ", data, o)
            o += 12
            if atype in scalar_fmt:
                _, sz = scalar_fmt[atype]
                if o + alen * sz > len(data):
                    raise EOFError("truncated scalar array")
                vals = None
                if keep and alen <= 64:
                    fmt, _ = scalar_fmt[atype]
                    vals = [struct.unpack_from(fmt, data, o + i * sz)[0] for i in range(alen)]
                return vals, o + alen * sz
            for _ in range(alen):
                _, o = read_val(atype, o, keep=False)
            return None, o
        raise ValueError(f"Unsupported GGUF metadata type {vt}")

    keep_prefixes = ("general.", "split.")
    keep_substrings = (
        "block_count", "context_length", "embedding_length", "feed_forward_length",
        "head_count", "expert_count", "expert_used_count", "expert_shared_count",
        "key_length", "value_length", "engram", "hyper_connection", "file_type",
    )

    kv: dict[str, Any] = {}
    for _ in range(n_kv):
        k, off = read_str(off)
        if off + 4 > len(data):
            raise EOFError("truncated kv type")
        vt, = struct.unpack_from("<I", data, off)
        off += 4
        want = k.startswith(keep_prefixes) or any(sub in k for sub in keep_substrings)
        v, off = read_val(vt, off, keep=want)
        if want and v is not None:
            kv[k] = v

    tensors: list[dict[str, Any]] = []
    for _ in range(n_tensors):
        name, off = read_str(off)
        if off + 4 > len(data):
            raise EOFError("truncated tensor ndims")
        nd, = struct.unpack_from("<I", data, off)
        off += 4
        if off + 8 * nd + 12 > len(data):
            raise EOFError("truncated tensor meta")
        dims = list(struct.unpack_from(f"<{nd}Q", data, off))
        off += 8 * nd
        ttype, toff = struct.unpack_from("<IQ", data, off)
        off += 12
        tname, b_elem, b_bytes = GGML_TYPES.get(ttype, (f"T{ttype}", 1, 2))
        nelem = 1
        for d in dims:
            nelem *= d
        nbytes = ((nelem + b_elem - 1) // b_elem) * b_bytes
        tensors.append({
            "name": name,
            "dims": dims,
            "type": tname,
            "nelem": nelem,
            "bytes": nbytes,
            "offset": toff,
        })

    return {"version": ver, "n_tensors": n_tensors, "n_kv": n_kv, "kv": kv, "tensors": tensors}


def _read_local_gguf_header(path: pathlib.Path) -> dict[str, Any]:
    # Read progressively larger prefix until entire header + tensor table parses cleanly
    fsize = path.stat().st_size
    for sz in (262144, 1048576, 4194304, 16777216, fsize):
        with path.open("rb") as f:
            buf = f.read(min(sz, fsize))
        try:
            return _parse_gguf_header_bytes(buf)
        except EOFError:
            if sz >= fsize:
                raise
    raise RuntimeError(f"Failed to parse GGUF header for {path}")


def _read_remote_gguf_header(url: str) -> dict[str, Any]:
    for sz in (262144, 1048576, 4194304, 16777216):
        req = urllib.request.Request(url, headers={"Range": f"bytes=0-{sz - 1}", "User-Agent": "obuntu-llm/1.0"})
        with urllib.request.urlopen(req, timeout=20) as r:
            buf = r.read()
        try:
            return _parse_gguf_header_bytes(buf)
        except EOFError:
            continue
    raise RuntimeError(f"GGUF header exceeded 16 MiB on {url}")


def _classify_tensor(name: str) -> str:
    n = name.lower()
    if "per_layer_token_embd" in n or "engram" in n or "ple_" in n or ".ple." in n:
        return "sparse_lookup"
    if "_exps." in n or re.search(r"ffn_(gate|up|down)_\d+\.", n) or "experts." in n:
        return "routed_moe"
    if "_shexp." in n or "shared_expert" in n:
        return "dense_ffn"
    if "token_embd" in n or n.startswith("output.") or n == "lm_head.weight":
        return "embed_io"
    if "attn" in n or "indexer" in n or "ssm" in n or "conv" in n or "mamba" in n:
        return "dense_attn"
    if "ffn_" in n or "mlp." in n:
        return "dense_ffn"
    return "norms_misc"


def _discover_local_shards(path: pathlib.Path) -> list[pathlib.Path]:
    if path.is_dir():
        ggufs = sorted(p for p in path.glob("*.gguf") if "mmproj" not in p.name.lower() and "lora" not in p.name.lower())
        if not ggufs:
            raise FileNotFoundError(f"No .gguf files found in {path}")
        return ggufs
    m = re.match(r"^(.+)-(\d{5})-of-(\d{5})\.gguf$", path.name)
    if m:
        prefix, _, total_s = m.groups()
        total = int(total_s)
        siblings = [path.parent / f"{prefix}-{i:05d}-of-{total_s}.gguf" for i in range(1, total + 1)]
        existing = [p for p in siblings if p.is_file()]
        if existing:
            return existing
    return [path]


def _parse_hf_target(target: str) -> str | None:
    m = re.match(r"^https?://huggingface\.co/([^/]+/[^/?#]+)", target.strip())
    if m:
        return m.group(1)
    if "/" in target and not target.startswith(("/", ".", "~")) and not pathlib.Path(target).exists():
        parts = target.strip("/").split("/")
        if len(parts) == 2 and all(re.match(r"^[A-Za-z0-9._-]+$", p) for p in parts):
            return target.strip("/")
    return None


def _summarize_anatomy(
    source: str,
    shard_headers: list[dict[str, Any]],
    shard_names: list[str],
    extras: dict[str, list[str]],
) -> dict[str, Any]:
    kv: dict[str, Any] = {}
    for hdr in shard_headers:
        for k, v in hdr["kv"].items():
            kv.setdefault(k, v)

    arch = str(kv.get("general.architecture", "unknown"))

    def akv(suffix: str, default: Any = 0) -> Any:
        for k in (f"{arch}.{suffix}", suffix):
            if k in kv:
                return kv[k]
        return default

    n_layers = int(akv("block_count", 0))
    n_embd = int(akv("embedding_length", 0))
    n_ctx = int(akv("context_length", 8192))
    n_heads = int(akv("attention.head_count", 0))
    n_kv_heads = int(akv("attention.head_count_kv", n_heads))
    head_k = int(akv("attention.key_length", (n_embd // n_heads) if n_heads else 128))
    head_v = int(akv("attention.value_length", head_k))
    n_experts = int(akv("expert_count", 0))
    n_experts_used = int(akv("expert_used_count", 0))
    n_shared = int(akv("expert_shared_count", 0))

    cats = {
        "dense_attn": 0,
        "dense_ffn": 0,
        "embed_io": 0,
        "routed_moe": 0,
        "sparse_lookup": 0,
        "norms_misc": 0,
    }
    token_embd_bytes = 0
    output_bytes = 0
    layer_dense_bytes: dict[int, int] = {}
    layer_moe_bytes: dict[int, int] = {}
    quant_bytes: dict[str, int] = {}
    moe_quant_bytes: dict[str, int] = {}
    total_params = 0

    for hdr in shard_headers:
        for t in hdr["tensors"]:
            cat = _classify_tensor(t["name"])
            nb = t["bytes"]
            cats[cat] += nb
            total_params += t["nelem"]
            quant_bytes[t["type"]] = quant_bytes.get(t["type"], 0) + nb
            if cat == "routed_moe":
                moe_quant_bytes[t["type"]] = moe_quant_bytes.get(t["type"], 0) + nb
            if "token_embd" in t["name"].lower() and "per_layer" not in t["name"].lower():
                token_embd_bytes += nb
            if t["name"].lower().startswith("output.") or t["name"].lower() == "lm_head.weight":
                output_bytes += nb
            ml = re.match(r"^blk\.(\d+)\.", t["name"])
            if ml:
                li = int(ml.group(1))
                if cat == "routed_moe":
                    layer_moe_bytes[li] = layer_moe_bytes.get(li, 0) + nb
                elif cat != "sparse_lookup":
                    layer_dense_bytes[li] = layer_dense_bytes.get(li, 0) + nb

    if n_layers == 0 and (layer_dense_bytes or layer_moe_bytes):
        n_layers = max(list(layer_dense_bytes.keys()) + list(layer_moe_bytes.keys())) + 1

    is_moe = n_experts > 1 or cats["routed_moe"] > 0
    dense_total_bytes = cats["dense_attn"] + cats["dense_ffn"] + cats["embed_io"] + cats["norms_misc"]
    non_sparse_bytes = dense_total_bytes + cats["routed_moe"]
    total_bytes = non_sparse_bytes + cats["sparse_lookup"]

    active_moe_bytes = (
        cats["routed_moe"] * (n_experts_used / n_experts)
        if (is_moe and n_experts > 0 and n_experts_used > 0)
        else cats["routed_moe"]
    )
    active_bytes_per_tok = dense_total_bytes - token_embd_bytes + active_moe_bytes
    per_expert_bytes = (
        cats["routed_moe"] / (max(1, n_layers) * max(1, n_experts))
        if (is_moe and n_experts > 0)
        else 0.0
    )

    # Estimate FP16 KV cache bytes per token
    if arch in ("deepseek41", "deepseek2", "deepseek3") and n_kv_heads <= 1:
        # MLA / CSA2 compressed KV (e.g. DeepSeek-V4.1 ~890 B/tok effective, MLA ~576*2*layers)
        kv_bytes_fp16 = max(890, n_layers * (head_k + head_v) * 2 // 4) if arch == "deepseek41" else n_layers * (head_k + 64) * 2
    else:
        kv_bytes_fp16 = max(1, n_layers) * max(1, n_kv_heads) * (head_k + head_v) * 2

    return {
        "source": source,
        "architecture": arch,
        "shards": shard_names,
        "shard_count": len(shard_names),
        "is_moe": is_moe,
        "has_sparse_lookup": cats["sparse_lookup"] > 0,
        "params_b": round(total_params / 1e9, 2),
        "n_layers": n_layers,
        "n_embd": n_embd,
        "max_context": n_ctx,
        "n_heads": n_heads,
        "n_kv_heads": n_kv_heads,
        "n_experts": n_experts,
        "n_experts_used": n_experts_used,
        "n_shared_experts": n_shared,
        "sizes_gb": {
            "total": round(total_bytes / 1e9, 3),
            "non_sparse": round(non_sparse_bytes / 1e9, 3),
            "dense_total": round(dense_total_bytes / 1e9, 3),
            "dense_attn": round(cats["dense_attn"] / 1e9, 3),
            "dense_ffn": round(cats["dense_ffn"] / 1e9, 3),
            "embed_io": round(cats["embed_io"] / 1e9, 3),
            "token_embd": round(token_embd_bytes / 1e9, 3),
            "output_head": round(output_bytes / 1e9, 3),
            "norms_misc": round(cats["norms_misc"] / 1e9, 3),
            "routed_moe": round(cats["routed_moe"] / 1e9, 3),
            "sparse_lookup": round(cats["sparse_lookup"] / 1e9, 3),
        },
        "active_gb_per_tok": round(active_bytes_per_tok / 1e9, 3),
        "active_moe_gb_per_tok": round(active_moe_bytes / 1e9, 3),
        "per_expert_mb": round(per_expert_bytes / 1e6, 2),
        "avg_layer_dense_mb": round((sum(layer_dense_bytes.values()) / max(1, len(layer_dense_bytes))) / 1e6, 2),
        "avg_layer_moe_mb": round((sum(layer_moe_bytes.values()) / max(1, len(layer_moe_bytes))) / 1e6, 2),
        "kv_bytes_per_tok_fp16": kv_bytes_fp16,
        "quant_breakdown_gb": {k: round(v / 1e9, 2) for k, v in sorted(quant_bytes.items(), key=lambda x: -x[1])},
        "moe_quant_breakdown_gb": {k: round(v / 1e9, 2) for k, v in sorted(moe_quant_bytes.items(), key=lambda x: -x[1])},
        "extras": extras,
    }


def inspect_gguf(target: str, quant_hint: str | None = None) -> dict[str, Any]:
    hf_repo = _parse_hf_target(target)
    if hf_repo:
        tree_url = f"https://huggingface.co/api/models/{hf_repo}/tree/main?recursive=true"
        req = urllib.request.Request(tree_url, headers={"User-Agent": "obuntu-llm/1.0"})
        with urllib.request.urlopen(req, timeout=20) as r:
            items = json.loads(r.read().decode())
        gguf_files = [it for it in items if it.get("type") == "file" and it.get("path", "").endswith(".gguf")]
        extras = {
            "lora": [it["path"] for it in gguf_files if "lora" in it["path"].lower()],
            "mmproj": [it["path"] for it in gguf_files if "mmproj" in it["path"].lower()],
            "draft": [it["path"] for it in gguf_files if any(k in it["path"].lower() for k in ("dspark", "draft", "mtp"))],
        }
        # Group main model shard sets by (folder + shard prefix)
        groups: dict[str, list[dict[str, Any]]] = {}
        for it in gguf_files:
            p = it["path"]
            low = p.lower()
            if any(k in low for k in ("lora", "mmproj", "dspark", "draft")):
                continue
            key = re.sub(r"-\d{5}-of-\d{5}\.gguf$", "", p)
            groups.setdefault(key, []).append(it)
        if not groups:
            raise FileNotFoundError(f"No main GGUF model files found in HuggingFace repo {hf_repo}")

        chosen_key = None
        if quant_hint:
            ql = quant_hint.lower()
            for k in sorted(groups.keys()):
                if ql in k.lower():
                    chosen_key = k
                    break
        if not chosen_key:
            # Pick smallest total-size quant set by default (most likely to fit laptops)
            chosen_key = min(groups.keys(), key=lambda k: sum(x.get("size", 0) for x in groups[k]))

        chosen_files = sorted(groups[chosen_key], key=lambda x: x["path"])
        headers: list[dict[str, Any]] = []
        for it in chosen_files:
            url = f"https://huggingface.co/{hf_repo}/resolve/main/{urllib.parse.quote(it['path'])}"
            headers.append(_read_remote_gguf_header(url))
        res = _summarize_anatomy(f"hf://{hf_repo}/{chosen_key}", headers, [x["path"] for x in chosen_files], extras)
        res["available_quant_sets"] = {
            k: round(sum(x.get("size", 0) for x in v) / 1e9, 2)
            for k, v in sorted(groups.items(), key=lambda kv: sum(x.get("size", 0) for x in kv[1]))
        }
        return res

    p = pathlib.Path(target).expanduser().resolve()
    if not p.exists():
        raise FileNotFoundError(f"Model path does not exist: {p}")
    shards = _discover_local_shards(p)
    parent = shards[0].parent
    extras = {
        "lora": [str(f) for f in sorted(parent.glob("*lora*.gguf"))],
        "mmproj": [str(f) for f in sorted(parent.glob("*mmproj*.gguf"))],
        "draft": [str(f) for f in sorted(parent.glob("*dspark*.gguf"))],
    }
    headers = [_read_local_gguf_header(s) for s in shards]
    return _summarize_anatomy(str(shards[0]), headers, [str(s) for s in shards], extras)


# ---------------------------------------------------------------------------
# 4. Universal 4-Tier Model Splitter & Roofline Planner
# ---------------------------------------------------------------------------

def _kv_quant_scale(kv_type: str) -> float:
    return {"f16": 1.0, "bf16": 1.0, "q8_0": 0.53, "q4_0": 0.29}.get(kv_type.lower(), 0.55)


def _select_best_storage(hw: dict[str, Any], required_gb: float, explicit_dir: str | None = None) -> tuple[dict[str, Any] | None, list[str]]:
    warnings: list[str] = []
    mounts = hw["storage"]["mounts"]
    if explicit_dir:
        exp = pathlib.Path(explicit_dir).expanduser().resolve()
        best = None
        for m in sorted(mounts, key=lambda x: -len(x["mountpoint"])):
            if str(exp).startswith(m["mountpoint"]):
                best = m
                break
        if best:
            warnings.extend(best["warnings"])
            if best["free_gb"] < required_gb:
                warnings.append(f"Selected mount {best['mountpoint']} has {best['free_gb']} GB free, needs {required_gb:.1f} GB")
        return best, warnings

    # Rank mounts: non-exFAT, unencrypted, internal NVMe, enough free space
    def score(m: dict[str, Any]) -> tuple[int, int, int, int, float]:
        fits = 1 if m["free_gb"] >= required_gb else 0
        nvme = 1 if m["transport"] == "nvme" else 0
        good_fs = 1 if m["fstype"] not in ("exfat", "vfat", "ntfs", "fuseblk") else 0
        no_luks = 1 if not m["encrypted_luks"] else 0
        return (fits, nvme, good_fs, no_luks, m["free_gb"])

    ranked = sorted(mounts, key=score, reverse=True)
    if not ranked:
        return None, warnings
    top = ranked[0]
    warnings.extend(top["warnings"])
    if top["free_gb"] < required_gb:
        warnings.append(
            f"Best mount {top['mountpoint']} only has {top['free_gb']} GB free (model needs ~{required_gb:.1f} GB)"
        )
    return top, warnings


def plan_model(
    hw: dict[str, Any],
    profile: dict[str, Any],
    anatomy: dict[str, Any],
    ctx: int = 8192,
    lora: str | None = None,
    vision: bool = False,
    speed: str = "balanced",
    engine: str = "auto",
    peers: list[str] | None = None,
    model_dir: str | None = None,
) -> dict[str, Any]:
    g = profile["gpu"]
    m = profile["memory"]
    c = profile["cpu"]
    s = profile["storage"]
    moe_cfg = profile["moe"]

    vram_tot_gb = g["vram_total_mib"] / 1024.0
    vram_res_gb = g["vram_reserve_mib"] / 1024.0
    vram_usable_gb = max(0.0, vram_tot_gb - vram_res_gb)

    ram_tot_gb = m["ram_total_gib"]
    ram_res_gb = m["ram_reserve_gib"]
    ram_usable_gb = max(1.0, ram_tot_gb - ram_res_gb)

    # Aggregate remote RPC peers if specified
    rpc_peers = list(peers or [])
    if not rpc_peers:
        for p in hw.get("peers", []):
            if p.get("enabled", True) and p.get("rpc"):
                rpc_peers.append(str(p["rpc"]))
    remote_vram_gb = sum(float(p.get("vram_gib", 0.0)) for p in hw.get("peers", []) if p.get("rpc") in rpc_peers)

    sizes = anatomy["sizes_gb"]
    kv_type = moe_cfg.get("kv_cache_default", "q8_0")
    kv_gb = (anatomy["kv_bytes_per_tok_fp16"] * ctx * _kv_quant_scale(kv_type)) / 1e9
    if vram_usable_gb > 0 and (sizes["dense_total"] + kv_gb) > vram_usable_gb * 0.92:
        kv_type = moe_cfg.get("kv_cache_tight", "q4_0")
        kv_gb = (anatomy["kv_bytes_per_tok_fp16"] * ctx * _kv_quant_scale(kv_type)) / 1e9

    vision_gb = 0.35 if vision else 0.0
    compute_scratch_gb = min(1.0, max(0.35, vram_tot_gb * 0.07)) if vram_tot_gb > 0 else 0.0
    vram_for_weights = max(0.0, vram_usable_gb - kv_gb - vision_gb - compute_scratch_gb)

    warnings: list[str] = []
    notes: list[str] = []
    override_tensors: list[str] = []

    # Tight VRAM trimming (critical on <= 8 GiB cards like RTX 2000 Ada!)
    dense_on_gpu_gb = sizes["dense_total"]
    offload_token_embd = False
    if vram_for_weights > 0 and dense_on_gpu_gb > vram_for_weights and g.get("offload_token_embd_when_tight", True):
        if (dense_on_gpu_gb - sizes["token_embd"]) <= vram_for_weights:
            offload_token_embd = True
            dense_on_gpu_gb -= sizes["token_embd"]
            override_tensors.append("token_embd\\.weight=CPU")
            notes.append(f"Pinned token_embd ({sizes['token_embd']:.2f} GB) to RAM so all dense compute fits in VRAM")
    if vision and vram_for_weights > 0 and dense_on_gpu_gb > vram_for_weights and g.get("disable_vision_when_tight", True):
        vision = False
        vision_gb = 0.0
        vram_for_weights = max(0.0, vram_usable_gb - kv_gb - compute_scratch_gb)
        warnings.append("Disabled vision projector to keep dense backbone resident in VRAM")

    # Classify placement strategy
    n_layers = max(1, anatomy["n_layers"])
    gpu_layers = 0
    gpu_moe_layers = 0
    ram_moe_gb = 0.0
    ssd_moe_gb = 0.0
    ssd_sparse_gb = sizes["sparse_lookup"]
    engram_ram_cache_gb = 0.0

    if rpc_peers and (sizes["non_sparse"] + kv_gb) > (vram_usable_gb + ram_usable_gb * 0.5):
        tier = "distributed-rpc"
    elif vram_for_weights >= sizes["non_sparse"] and not anatomy["has_sparse_lookup"]:
        tier = "full-vram"
        gpu_layers = 999
    elif not anatomy["is_moe"]:
        tier = "vram-ram-dense"
        per_layer_gb = max(0.001, (sizes["dense_total"] - sizes["embed_io"]) / n_layers)
        rem_vram = max(0.0, vram_for_weights - (0.0 if offload_token_embd else sizes["token_embd"]) - sizes["output_head"])
        gpu_layers = min(n_layers, max(0, int(rem_vram // per_layer_gb)))
    else:
        # MoE model (with or without Engram/PLE sparse lookup tables)
        if vram_for_weights >= dense_on_gpu_gb:
            gpu_layers = 999
            spare_vram_gb = vram_for_weights - dense_on_gpu_gb
            layer_moe_gb = max(0.001, sizes["routed_moe"] / n_layers)
            # Reserve ~0.3 GB for P2P ring buffer if SSD streaming + P2P candidate
            needs_ssd = (sizes["routed_moe"] - spare_vram_gb) > (ram_usable_gb * moe_cfg.get("expert_cache_ram_fraction", 0.85))
            p2p_reserve = 0.30 if (needs_ssd and s.get("p2pdma_candidate", False)) else 0.0
            gpu_moe_layers = min(n_layers, max(0, int((spare_vram_gb - p2p_reserve) // layer_moe_gb)))
            gpu_moe_gb = gpu_moe_layers * layer_moe_gb
            rem_moe_gb = max(0.0, sizes["routed_moe"] - gpu_moe_gb)

            if anatomy["has_sparse_lookup"]:
                engram_ram_cache_gb = min(moe_cfg.get("engram_ram_cache_mb", 1024) / 1024.0, ram_usable_gb * 0.1)
            avail_ram_for_moe = max(0.0, (ram_usable_gb - engram_ram_cache_gb - (sizes["token_embd"] if offload_token_embd else 0.0)) * moe_cfg.get("expert_cache_ram_fraction", 0.85))

            if rem_moe_gb <= avail_ram_for_moe:
                tier = "vram-ram-moe"
                ram_moe_gb = rem_moe_gb
                ssd_moe_gb = 0.0
            else:
                tier = "vram-ram-nvme-moe"
                ram_moe_gb = avail_ram_for_moe
                ssd_moe_gb = rem_moe_gb - ram_moe_gb

            # Build exact llama.cpp --override-tensor regexes to keep dense in VRAM and split MoE cleanly
            if gpu_moe_layers == 0:
                override_tensors.append(r"\.ffn_(up|down|gate)_exps\.weight=CPU")
            elif gpu_moe_layers < n_layers:
                # Keep layers [0..gpu_moe_layers-1] experts on GPU, offload [gpu_moe_layers..n_layers-1] to CPU
                override_tensors.append(f"blk\\.({_regex_int_range(gpu_moe_layers, n_layers - 1)})\\.ffn_(up|down|gate)_exps\\.weight=CPU")
            if anatomy["has_sparse_lookup"]:
                override_tensors.append(r"per_layer_token_embd\.weight=CPU")
        else:
            # Very tiny VRAM (or CPU-only): offload all routed experts + partial dense layers
            per_layer_dense_gb = max(0.001, (sizes["dense_total"] - sizes["embed_io"]) / n_layers)
            gpu_layers = min(n_layers, max(0, int(vram_for_weights // per_layer_dense_gb)))
            override_tensors.append(r"\.ffn_(up|down|gate)_exps\.weight=CPU")
            if anatomy["has_sparse_lookup"]:
                override_tensors.append(r"per_layer_token_embd\.weight=CPU")
            avail_ram_for_moe = max(0.0, (ram_usable_gb - (sizes["dense_total"] - gpu_layers * per_layer_dense_gb)) * 0.85)
            if sizes["routed_moe"] <= avail_ram_for_moe:
                tier = "vram-ram-moe"
                ram_moe_gb = sizes["routed_moe"]
            else:
                tier = "vram-ram-nvme-moe"
                ram_moe_gb = avail_ram_for_moe
                ssd_moe_gb = sizes["routed_moe"] - ram_moe_gb

    # Check storage mount & warnings
    best_mount, storage_warns = _select_best_storage(hw, sizes["total"], explicit_dir=model_dir)
    if tier == "vram-ram-nvme-moe" or anatomy["has_sparse_lookup"]:
        warnings.extend(storage_warns)

    # Quality caveat check: LoRA on IQ1_M
    if lora and any(k in anatomy["moe_quant_breakdown_gb"] for k in ("IQ1_S", "IQ1_M")):
        warnings.append(
            "Applying an uncensored/abliteration LoRA on top of 1-bit IQ1_S/IQ1_M degrades MMLU significantly "
            "(prefer pre-baked uncensored weights or IQ2_XXS/Q2_K + LoRA)."
        )

    # Recommend best engine for this tier
    installed = hw["engines"]
    if engine == "auto":
        if tier == "vram-ram-nvme-moe" and anatomy["architecture"] == "deepseek41":
            if "ds41_generate" in installed or "strata-dsv41" in installed or "xolotl" in installed:
                rec_engine = "xolotl"
            elif "rustingstrata" in installed:
                rec_engine = "rustingstrata"
            else:
                rec_engine = "xolotl"  # recommended even if not installed yet
                notes.append("Install/build Xolotl (`obuntu-llm build-engine xolotl`) for 5-15x faster SSD MoE streaming than stock llama.cpp mmap")
        elif tier == "vram-ram-nvme-moe":
            rec_engine = "xolotl" if ("xolotl" in installed or "strata" in installed) else ("rustingstrata" if "rustingstrata" in installed else "llama.cpp")
        else:
            rec_engine = "llama.cpp"
    else:
        rec_engine = engine

    # Roofline speed estimates (tok/s)
    vram_bw = max(1.0, g.get("vram_bw_gbps", 256.0))
    ram_bw = max(1.0, m.get("measured_read_gbps", 50.0))
    nvme_bw = max(0.3, s.get("expected_nvme_read_gbps", 5.0))
    if best_mount and best_mount["fstype"] in ("exfat", "vfat"):
        nvme_bw = min(nvme_bw, 1.0)
    elif best_mount and best_mount["encrypted_luks"]:
        nvme_bw *= 0.65

    active_gb = max(0.05, anatomy["active_gb_per_tok"])
    active_moe_gb = anatomy["active_moe_gb_per_tok"]
    eff_k_scale = 1.0
    if speed == "fast" and anatomy["is_moe"] and anatomy["n_experts_used"] >= 5:
        eff_k_scale = (anatomy["n_experts_used"] - 1) / anatomy["n_experts_used"]
    elif speed == "max" and anatomy["is_moe"] and anatomy["n_experts_used"] >= 5:
        eff_k_scale = max(0.65, (anatomy["n_experts_used"] - 1.5) / anatomy["n_experts_used"])

    roofline: dict[str, Any] = {}
    if tier == "full-vram":
        tok_s = (vram_bw * 0.72) / active_gb
        roofline = {"estimated_tok_s_low": round(tok_s * 0.75, 1), "estimated_tok_s_high": round(tok_s, 1), "bottleneck": "GPU VRAM bandwidth"}
    elif tier == "vram-ram-dense":
        gpu_frac = gpu_layers / n_layers
        cpu_gb = active_gb * (1.0 - gpu_frac)
        gpu_ms = (active_gb * gpu_frac) / (vram_bw * 0.75) * 1000.0
        cpu_ms = cpu_gb / (ram_bw * 0.65) * 1000.0
        tok_s = 1000.0 / max(1.0, gpu_ms + cpu_ms)
        roofline = {"estimated_tok_s_low": round(tok_s * 0.7, 1), "estimated_tok_s_high": round(tok_s, 1), "bottleneck": "System RAM bandwidth (CPU layers)"}
    elif tier == "vram-ram-moe":
        gpu_moe_frac = gpu_moe_layers / n_layers
        cpu_moe_gb = active_moe_gb * (1.0 - gpu_moe_frac) * eff_k_scale
        gpu_ms = (dense_on_gpu_gb + active_moe_gb * gpu_moe_frac) / (vram_bw * 0.72) * 1000.0
        # Account for IQ1/IQ2 AVX2 dequant overhead when no AVX-512
        dequant_eff = 0.55 if (not c.get("has_avx512") and any(k.startswith("IQ1") for k in anatomy["moe_quant_breakdown_gb"])) else 0.70
        cpu_ms = cpu_moe_gb / (ram_bw * dequant_eff) * 1000.0
        tok_s = 1000.0 / max(1.0, gpu_ms + cpu_ms)
        roofline = {"estimated_tok_s_low": round(tok_s * 0.75, 1), "estimated_tok_s_high": round(tok_s * 1.05, 1), "bottleneck": "System RAM bandwidth + CPU SIMD dequant"}
    elif tier == "vram-ram-nvme-moe":
        ram_resident_frac = ram_moe_gb / max(0.01, sizes["routed_moe"])
        # Zipfian hit rate is higher than raw capacity ratio; cache-aware miss pruning trims tail misses
        cold_hit = min(0.85, max(ram_resident_frac, ram_resident_frac * 1.15))
        warm_hit = min(0.92, ram_resident_frac + (1.0 - ram_resident_frac) * 0.52)
        miss_prune_factor = 0.65 if (speed in ("fast", "max") and moe_cfg.get("ssd_miss_prune_enabled", True)) else 1.0
        engram_ms = 1.2 if anatomy["has_sparse_lookup"] else 0.0
        cold_ssd_ms = (active_moe_gb * eff_k_scale * (1.0 - cold_hit) * miss_prune_factor) / nvme_bw * 1000.0
        warm_ssd_ms = (active_moe_gb * eff_k_scale * (1.0 - warm_hit) * miss_prune_factor) / nvme_bw * 1000.0
        ram_ms = (active_moe_gb * eff_k_scale * warm_hit) / (ram_bw * 0.55) * 1000.0
        gpu_ms = dense_on_gpu_gb / (vram_bw * 0.70) * 1000.0
        tok_cold = 1000.0 / max(1.0, max(cold_ssd_ms, ram_ms) + gpu_ms * 0.5 + engram_ms + 18.0)
        tok_warm = 1000.0 / max(1.0, max(warm_ssd_ms, ram_ms) + gpu_ms * 0.5 + engram_ms + 12.0)
        roofline = {
            "ram_resident_expert_pct": round(ram_resident_frac * 100.0, 1),
            "stock_mmap_tok_s": "0.2 - 1.0",
            "estimated_tok_s_cold": round(tok_cold, 1),
            "estimated_tok_s_warm": round(tok_warm, 1),
            "estimated_tok_s_low": round(tok_cold, 1),
            "estimated_tok_s_high": round(tok_warm, 1),
            "nvme_effective_gbps": round(nvme_bw, 2),
            "bottleneck": "NVMe SSD cold-expert streaming (RAM capacity wall)",
        }
    else:
        roofline = {
            "estimated_tok_s_low": 2.0,
            "estimated_tok_s_high": 12.0,
            "remote_vram_gb": round(remote_vram_gb, 1),
            "bottleneck": "LAN/Tailscale RPC latency + peer bandwidth",
        }

    # Build concrete launch commands for BOTH llama.cpp (universal) and Xolotl/Strata (SSD-streaming MoE)
    model_arg = anatomy["shards"][0] if anatomy["shards"] else "<model-00001.gguf>"
    threads_dec = c["decode_pcore_only_threads"] if (tier == "full-vram" and c.get("decode_pcore_only_threads")) else c["decode_threads"]
    threads_pre = c["prefill_threads"]
    taskset_prefix: list[str] = []
    if c.get("use_taskset") and c.get("hybrid_pe"):
        mask = c["p_core_cpus"] if threads_dec <= c["p_cores"] else c["physical_cpus"]
        if mask:
            taskset_prefix = ["taskset", "-c", mask]

    llama_cmd: list[str] = list(taskset_prefix) + [
        installed.get("llama-server", "llama-server"),
        "-m", model_arg,
        "-ngl", str(gpu_layers),
        "-c", str(ctx),
        "-t", str(threads_dec),
        "-tb", str(threads_pre),
        "-ctk", kv_type,
        "-ctv", kv_type,
        "--jinja",
        "-np", "1",
        "--host", "127.0.0.1",
        "--port", "8080",
    ]
    if g.get("flash_attention", True):
        llama_cmd.extend(["-fa", "on"])
    for ot in override_tensors:
        llama_cmd.extend(["-ot", ot])
    if lora:
        llama_cmd.extend(["--lora", lora])
    if rpc_peers:
        llama_cmd.extend(["--rpc", ",".join(rpc_peers)])
    if tier in ("vram-ram-dense", "vram-ram-moe") and ram_usable_gb > sizes["non_sparse"] + 4.0:
        llama_cmd.append("--no-mmap")

    # Xolotl / Strata command + environment knobs (for giant SSD-streaming MoE)
    xolotl_env: dict[str, str] = {}
    if moe_cfg.get("ssd_miss_prune_enabled", True) and speed in ("fast", "max"):
        xolotl_env["OBUNTU_MOE_MISS_TAU"] = str(moe_cfg.get("ssd_miss_prune_tau", 0.08))
        xolotl_env["OBUNTU_MOE_MIN_K"] = str(moe_cfg.get("ssd_miss_prune_min_experts", 4))
    if s.get("p2pdma_candidate", False) and tier == "vram-ram-nvme-moe":
        xolotl_env["XOLOTL_P2P"] = "1"
        xolotl_env["XOLOTL_LOOKAHEAD"] = str(moe_cfg.get("lookahead_layers", 2))
        xolotl_env["XOLOTL_LA_SPEC"] = "2"
        xolotl_env["XOLOTL_P2P_SLOTS"] = str(s.get("p2p_slots", 16))

    xolotl_experts = max(4, anatomy["n_experts_used"] - 1) if (speed in ("fast", "max") and anatomy["n_experts_used"] >= 5) else anatomy["n_experts_used"]
    xolotl_cmd = list(taskset_prefix) + [
        installed.get("strata-dsv41", installed.get("ds41_generate", "strata-dsv41")),
        "--model", model_arg,
        "--context", str(ctx),
        "--ssd-cache", str(int(max(8, ram_moe_gb))),
        "--threads", str(threads_dec),
    ]
    if xolotl_experts:
        xolotl_cmd.extend(["--experts", str(xolotl_experts)])
    if not vision:
        xolotl_cmd.extend(["--vision", "off"])

    return {
        "profile_id": profile.get("profile_id", "adaptive-generic"),
        "tier": tier,
        "recommended_engine": rec_engine,
        "speed_mode": speed,
        "context_length": ctx,
        "kv_cache_type": kv_type,
        "placement": {
            "vram_usable_gb": round(vram_usable_gb, 2),
            "vram_dense_gb": round(dense_on_gpu_gb, 2),
            "vram_kv_gb": round(kv_gb, 3),
            "gpu_layers": gpu_layers,
            "gpu_moe_layers": gpu_moe_layers,
            "ram_usable_gb": round(ram_usable_gb, 2),
            "ram_moe_cache_gb": round(ram_moe_gb, 2),
            "ram_engram_cache_gb": round(engram_ram_cache_gb, 2),
            "ssd_moe_overflow_gb": round(ssd_moe_gb, 2),
            "ssd_sparse_lookup_gb": round(ssd_sparse_gb, 2),
            "token_embd_on_cpu": offload_token_embd,
            "vision_enabled": vision,
            "rpc_peers": rpc_peers,
            "best_storage_mount": best_mount["mountpoint"] if best_mount else None,
        },
        "roofline": roofline,
        "commands": {
            "llama_cpp": llama_cmd,
            "llama_cpp_shell": " ".join(shlex.quote(x) for x in llama_cmd),
            "xolotl_env": xolotl_env,
            "xolotl": xolotl_cmd,
            "xolotl_shell": (
                (" ".join(f"{k}={shlex.quote(v)}" for k, v in xolotl_env.items()) + " ") if xolotl_env else ""
            ) + " ".join(shlex.quote(x) for x in xolotl_cmd),
        },
        "notes": notes,
        "warnings": warnings,
    }


def _regex_int_range(lo: int, hi: int) -> str:
    if lo == hi:
        return str(lo)
    return "|".join(str(i) for i in range(lo, hi + 1))


# ---------------------------------------------------------------------------
# 5. Profile Serialization, Validation, Engine Build Commands & AI Offload Bundle
# ---------------------------------------------------------------------------

def _toml_val(v: Any) -> str:
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, int):
        return str(v)
    if isinstance(v, float):
        return f"{v:.2f}" if not math.isnan(v) else "0.0"
    if isinstance(v, str):
        return json.dumps(v)
    if isinstance(v, list):
        return "[" + ", ".join(_toml_val(x) for x in v) + "]"
    return json.dumps(str(v))


def dump_profile_toml(prof: dict[str, Any]) -> str:
    lines: list[str] = [
        f"# Obuntu LLM Hardware Profile — {prof.get('profile_id', 'custom')}",
        f"# Generated: {datetime.datetime.now(datetime.timezone.utc).isoformat()}",
        "",
    ]
    top_keys = [k for k, v in prof.items() if not isinstance(v, dict)]
    for k in top_keys:
        lines.append(f"{k} = {_toml_val(prof[k])}")
    for sec, val in prof.items():
        if isinstance(val, dict):
            lines.append("")
            lines.append(f"[{sec}]")
            for k, v in val.items():
                lines.append(f"{k} = {_toml_val(v)}")
    lines.append("")
    return "\n".join(lines)


def validate_and_save_profile(toml_text: str, profile_id: str | None = None) -> tuple[pathlib.Path, dict[str, Any]]:
    data = tomllib.loads(toml_text)
    if int(data.get("schema_version", 0)) != 1:
        raise ValueError("Profile must set schema_version = 1")
    pid = slugify(profile_id or str(data.get("profile_id", "")))
    if not pid or pid == "unknown-machine":
        raise ValueError("Profile must set a valid profile_id")
    data["profile_id"] = pid
    for req_sec in ("cpu", "memory", "gpu", "storage", "moe"):
        if not isinstance(data.get(req_sec), dict):
            raise ValueError(f"Profile missing required [{req_sec}] section")
    USER_PROFILES_DIR.mkdir(parents=True, exist_ok=True)
    out_path = USER_PROFILES_DIR / f"{pid}.toml"
    out_path.write_text(dump_profile_toml(data))
    return out_path, data


def build_engine_recipe(engine: str, profile: dict[str, Any], install_dir: pathlib.Path) -> dict[str, Any]:
    b = profile.get("build", {})
    g = profile.get("gpu", {})
    c = profile.get("cpu", {})
    jobs = max(2, int(c.get("prefill_threads", os.cpu_count() or 4)))
    install_dir = install_dir.expanduser().resolve()

    if engine == "llama.cpp":
        flags = list(b.get("llama_cpp_cmake_flags", ["-DGGML_NATIVE=ON", "-DGGML_RPC=ON"]))
        cflags = b.get("cflags", "-O3 -march=native")
        steps = [
            f"git clone --depth 1 https://github.com/ggml-org/llama.cpp.git {shlex.quote(str(install_dir))}",
            f"cd {shlex.quote(str(install_dir))} && CFLAGS={shlex.quote(cflags)} CXXFLAGS={shlex.quote(cflags)} "
            f"cmake -B build {' '.join(shlex.quote(f) for f in flags)}",
            f"cmake --build {shlex.quote(str(install_dir / 'build'))} -j{jobs} --target llama-server llama-cli llama-bench rpc-server",
            f"mkdir -p ~/.local/bin && ln -sf {shlex.quote(str(install_dir / 'build/bin/llama-server'))} ~/.local/bin/llama-server",
            f"ln -sf {shlex.quote(str(install_dir / 'build/bin/llama-bench'))} ~/.local/bin/llama-bench",
            f"ln -sf {shlex.quote(str(install_dir / 'build/bin/rpc-server'))} ~/.local/bin/rpc-server",
        ]
        return {"engine": "llama.cpp", "install_dir": str(install_dir), "cmake_flags": flags, "steps": steps}

    if engine == "xolotl":
        flags = list(b.get("xolotl_cmake_flags", ["-DSTRATA_ENABLE_CUDA=ON", "-DSTRATA_GGML_CUDA=ON", "-DSTRATA_MMQ_KQUANTS=ON"]))
        cuda_arch = g.get("cuda_arch", "native")
        if cuda_arch and cuda_arch != "native" and not any("CMAKE_CUDA_ARCHITECTURES" in f for f in flags):
            flags.append(f"-DCMAKE_CUDA_ARCHITECTURES={cuda_arch}")
        steps = [
            f"git clone --depth 1 https://github.com/Indras-Mirror/Xolotl.git {shlex.quote(str(install_dir))}",
            f"cd {shlex.quote(str(install_dir))} && bash tools/xolotl/fetch-llama.sh",
            f"cd {shlex.quote(str(install_dir))} && cmake -S . -B build-xolotl -G Ninja -DCMAKE_BUILD_TYPE=Release "
            f"-DSTRATA_GGML_DIR={shlex.quote(str(install_dir / 'third_party/llama.cpp'))} "
            f"{' '.join(shlex.quote(f) for f in flags)}",
            f"ninja -C {shlex.quote(str(install_dir / 'build-xolotl'))} -j{jobs}",
        ]
        return {"engine": "xolotl", "install_dir": str(install_dir), "cmake_flags": flags, "steps": steps}

    if engine == "rustingstrata":
        steps = [
            f"git clone --depth 1 https://github.com/RustingStudio/RustingStrata.git {shlex.quote(str(install_dir))}",
            f"cd {shlex.quote(str(install_dir))} && RUSTFLAGS='-C target-cpu=native' cargo build --release",
            f"mkdir -p ~/.local/bin && ln -sf {shlex.quote(str(install_dir / 'target/release/rustingstrata'))} ~/.local/bin/rustingstrata",
        ]
        return {"engine": "rustingstrata", "install_dir": str(install_dir), "cmake_flags": [], "steps": steps}

    raise ValueError(f"Unknown engine '{engine}'. Choose llama.cpp, xolotl, or rustingstrata.")


def build_offload_bundle(
    hw: dict[str, Any],
    profile: dict[str, Any],
    provenance: dict[str, Any],
    model_anatomies: list[dict[str, Any]] | None = None,
) -> dict[str, Any]:
    """
    Produces a portable, self-contained tuning bundle so ANY AI agent (local or remote,
    on this laptop or another machine) can optimize profiles, compiler flags, and splits.
    """
    return {
        "bundle_version": 1,
        "created_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "instructions": (
            "You are tuning Obuntu's universal LLM runtime profile for the machine described in `hardware`. "
            "Analyze CPU hybrid P/E topology, SIMD ISA, measured RAM/NVMe bandwidth, GPU VRAM/BAR1 ReBAR, "
            "storage filesystems (avoid exFAT/LUKS for SSD streaming), and P2PDMA capability. "
            "Return ONLY a valid schema_version = 1 TOML profile matching `current_profile` structure, "
            "optimized for this machine across ALL GGUF models (dense, MoE, and sparse Engram/PLE). "
            "Apply it with: obuntu-llm profile apply <profile.toml>."
        ),
        "hardware": hw,
        "provenance": provenance,
        "current_profile": profile,
        "target_models": model_anatomies or [],
        "native_patches_dir": str(NATIVE_SRC_DIR / "patches"),
        "apply_command": f"obuntu-llm profile apply ~/.config/obuntu/llm-profiles/{hw['machine']['slug']}.toml",
    }


# ---------------------------------------------------------------------------
# 6. Offline Self-Test (Synthetic Dense, MoE, and MoE+Engram GGUFs + Profiles)
# ---------------------------------------------------------------------------

def _write_synthetic_gguf(path: pathlib.Path, kv: dict[str, tuple[int, Any]], tensors: list[tuple[str, list[int], int]]):
    buf = bytearray()
    buf.extend(b"GGUF")
    buf.extend(struct.pack("<IQQ", 3, len(tensors), len(kv)))

    def w_str(s: str):
        b = s.encode("utf-8")
        buf.extend(struct.pack("<Q", len(b)))
        buf.extend(b)

    for k, (vt, val) in kv.items():
        w_str(k)
        buf.extend(struct.pack("<I", vt))
        if vt == 8:
            w_str(str(val))
        elif vt == 4:
            buf.extend(struct.pack("<I", int(val)))
        elif vt == 10:
            buf.extend(struct.pack("<Q", int(val)))

    off = 0
    for name, dims, ttype in tensors:
        w_str(name)
        buf.extend(struct.pack("<I", len(dims)))
        for d in dims:
            buf.extend(struct.pack("<Q", d))
        buf.extend(struct.pack("<IQ", ttype, off))
        off += 64
    path.write_bytes(bytes(buf))


def run_self_test(test_native: bool = True) -> dict[str, Any]:
    results: dict[str, Any] = {}

    # 1. Probe live hardware (non-waking) & verify profiles load
    hw = probe_hardware(allow_wake_gpu=False, run_bench=False)
    eff, prov = load_effective_profile(hw)
    assert eff["schema_version"] == 1
    assert eff["cpu"]["decode_threads"] >= 1
    results["live_probe_profile"] = prov["effective_profile_id"]

    # 2. Verify Dell Precision 7680 explicit profile matches & loads cleanly
    dell_hw = copy.deepcopy(hw)
    dell_hw["machine"] = {"vendor": "Dell Inc.", "product": "Precision 7680", "slug": "dell-precision-7680", "hw_env_profile": "dell-precision-7680"}
    dell_hw["gpu"].update({"backend": "cuda", "name": "NVIDIA RTX 2000 Ada", "vram_total_mib": 8188, "bar1_total_mib": 8192, "rebar_enabled": True, "cuda_arch": "89"})
    dell_hw["memory"]["total_gib"] = 62.0
    dell_prof, dell_prov = load_effective_profile(dell_hw)
    assert dell_prov["effective_profile_id"] == "dell-precision-7680"
    assert dell_prof["cpu"]["p_cores"] == 8 and dell_prof["cpu"]["e_cores"] == 12
    assert dell_prof["gpu"]["cuda_arch"] == "89"

    # 3. Verify generic machine falls back to adaptive-generic
    gen_hw = copy.deepcopy(hw)
    gen_hw["machine"] = {"vendor": "Generic", "product": "Workstation X1", "slug": "generic-workstation-x1", "hw_env_profile": "adaptive-generic"}
    gen_hw["gpu"].update({"backend": "vulkan", "name": "AMD RX 7900 XTX", "vram_total_mib": 24576, "bar1_total_mib": 24576, "rebar_enabled": True, "cuda_arch": ""})
    gen_prof, gen_prov = load_effective_profile(gen_hw)
    assert gen_prov["effective_profile_id"] == "adaptive-generic"
    assert gen_prof["gpu"]["vram_total_mib"] == 24576

    # 4. Synthetic GGUF inspection + 4-tier planning across Dense, Mid-MoE, and Giant MoE+Engram
    with tempfile.TemporaryDirectory(prefix="obuntu-llm-test-") as td:
        tdp = pathlib.Path(td)

        # 4a. Small dense 8B Q4_K (~4.9 GB) -> full-vram on Dell 7680 8 GB
        dense_p = tdp / "llama3-8b-q4k.gguf"
        _write_synthetic_gguf(
            dense_p,
            {
                "general.architecture": (8, "llama"),
                "llama.block_count": (4, 32),
                "llama.embedding_length": (4, 4096),
                "llama.attention.head_count": (4, 32),
                "llama.attention.head_count_kv": (4, 8),
                "llama.context_length": (4, 131072),
            },
            [
                ("token_embd.weight", [4096, 128256], 12),
                ("output.weight", [4096, 128256], 12),
            ] + [
                (f"blk.{i}.attn_q.weight", [4096, 4096], 12) for i in range(32)
            ] + [
                (f"blk.{i}.ffn_gate.weight", [4096, 14336], 12) for i in range(32)
            ] + [
                (f"blk.{i}.ffn_down.weight", [14336, 4096], 12) for i in range(32)
            ],
        )
        ana_dense = inspect_gguf(str(dense_p))
        plan_dense = plan_model(dell_hw, dell_prof, ana_dense, ctx=8192)
        assert not ana_dense["is_moe"]
        assert plan_dense["tier"] == "full-vram", f"expected full-vram, got {plan_dense['tier']}"

        # 4b. Mid-size MoE (35B-A3B ~20 GB) -> vram-ram-moe on Dell 7680 8 GB + 62 GB RAM
        moe_p = tdp / "qwen4-35b-a3b-q4k.gguf"
        _write_synthetic_gguf(
            moe_p,
            {
                "general.architecture": (8, "qwen3moe"),
                "qwen3moe.block_count": (4, 40),
                "qwen3moe.embedding_length": (4, 2048),
                "qwen3moe.attention.head_count": (4, 16),
                "qwen3moe.attention.head_count_kv": (4, 4),
                "qwen3moe.expert_count": (4, 128),
                "qwen3moe.expert_used_count": (4, 8),
            },
            [
                ("token_embd.weight", [2048, 151936], 12),
                ("output.weight", [2048, 151936], 12),
            ] + [
                (f"blk.{i}.attn_q.weight", [2048, 2048], 12) for i in range(40)
            ] + [
                (f"blk.{i}.ffn_gate_exps.weight", [2048, 1024, 128], 12) for i in range(40)
            ] + [
                (f"blk.{i}.ffn_up_exps.weight", [2048, 1024, 128], 12) for i in range(40)
            ] + [
                (f"blk.{i}.ffn_down_exps.weight", [1024, 2048, 128], 12) for i in range(40)
            ],
        )
        ana_moe = inspect_gguf(str(moe_p))
        plan_moe = plan_model(dell_hw, dell_prof, ana_moe, ctx=16384)
        assert ana_moe["is_moe"]
        assert plan_moe["tier"] == "vram-ram-moe", f"expected vram-ram-moe, got {plan_moe['tier']}"
        assert plan_moe["placement"]["gpu_moe_layers"] > 0

        # 4c. Giant DeepSeek-V4.1-Flash MoE + Engram (~231 GB IQ1_M) -> vram-ram-nvme-moe on Dell 7680
        ds_p = tdp / "deepseek-v41-iq1m.gguf"
        _write_synthetic_gguf(
            ds_p,
            {
                "general.architecture": (8, "deepseek41"),
                "deepseek41.block_count": (4, 40),
                "deepseek41.embedding_length": (4, 5120),
                "deepseek41.attention.head_count": (4, 64),
                "deepseek41.attention.head_count_kv": (4, 1),
                "deepseek41.expert_count": (4, 384),
                "deepseek41.expert_used_count": (4, 6),
                "deepseek41.expert_shared_count": (4, 1),
            },
            [
                ("token_embd.weight", [5120, 129280], 13),
                ("output.weight", [5120, 129280], 13),
                ("per_layer_token_embd.weight", [256, 768022850], 20),
            ] + [
                (f"blk.{i}.attn_q_b.weight", [1280, 32768], 13) for i in range(40)
            ] + [
                (f"blk.{i}.attn_output_b.weight", [8192, 5120], 13) for i in range(40)
            ] + [
                (f"blk.{i}.ffn_gate_shexp.weight", [5120, 2304], 13) for i in range(40)
            ] + [
                (f"blk.{i}.ffn_gate_exps.weight", [5120, 2304, 384], 19) for i in range(40)
            ] + [
                (f"blk.{i}.ffn_up_exps.weight", [5120, 2304, 384], 19) for i in range(40)
            ] + [
                (f"blk.{i}.ffn_down_exps.weight", [2304, 5120, 384], 29) for i in range(40)
            ],
        )
        ana_ds = inspect_gguf(str(ds_p))
        plan_ds = plan_model(dell_hw, dell_prof, ana_ds, ctx=16384, speed="fast")
        assert ana_ds["is_moe"] and ana_ds["has_sparse_lookup"]
        assert plan_ds["tier"] == "vram-ram-nvme-moe", f"expected vram-ram-nvme-moe, got {plan_ds['tier']}"
        assert plan_ds["recommended_engine"] == "xolotl"
        assert plan_ds["placement"]["gpu_layers"] == 999

        # 4d. Profile round-trip TOML dump & parse
        dumped = dump_profile_toml(dell_prof)
        reparsed = tomllib.loads(dumped)
        assert reparsed["profile_id"] == "dell-precision-7680"

        # 4e. Offload bundle creation
        bundle = build_offload_bundle(dell_hw, dell_prof, dell_prov, [ana_ds])
        assert bundle["bundle_version"] == 1 and len(bundle["target_models"]) == 1

    results["synthetic_plans"] = {
        "dense_8b": plan_dense["tier"],
        "moe_35b": plan_moe["tier"],
        "deepseek_v41_iq1m": plan_ds["tier"],
    }

    # 5. Optional native C/C++ compile + test check
    if test_native and shutil.which("g++") and (NATIVE_SRC_DIR / "test_patches.cpp").is_file():
        with tempfile.TemporaryDirectory(prefix="obuntu-llm-native-") as td:
            out_bin = pathlib.Path(td) / "test_patches"
            rc, out, err = _run_cmd([
                "g++", "-O3", "-march=native", "-std=c++17", "-pthread",
                f"-I{NATIVE_SRC_DIR}",
                str(NATIVE_SRC_DIR / "test_patches.cpp"),
                "-o", str(out_bin),
            ], timeout=30)
            if rc != 0:
                rc, out, err = _run_cmd([
                    "g++", "-O3", "-std=c++17", "-pthread",
                    f"-I{NATIVE_SRC_DIR}",
                    str(NATIVE_SRC_DIR / "test_patches.cpp"),
                    "-o", str(out_bin),
                ], timeout=30)
            assert rc == 0, f"Native C++ patch test compile failed: {err}"
            rc2, out2, err2 = _run_cmd([str(out_bin)], timeout=20)
            assert rc2 == 0, f"Native C++ patch test failed: {err2}"
            results["native_cpp_tests"] = out2.strip()

    results["status"] = "PASSED"
    return results
