#!/usr/bin/env python3
"""
Obuntu Universal LLM Hardware Prober, GGUF Model Inspector, 4-Tier Splitter & AI Tuning Engine
- Model-agnostic: works for ANY GGUF model (dense, MoE, hybrid SSM/SWA, MLA, Engram/PLE, multimodal, LoRA).
- Hardware-profile driven: fine-tuned machine configs (e.g. dell-precision-7680.toml) +
  adaptive-generic baseline + AI-generated per-machine profiles in ~/.config/obuntu/llm-profiles/.
- 4-Tier placement planner: VRAM -> Pinned RAM -> Fast NVMe(s) -> LAN/Tailscale RPC peers.
- Engines: llama.cpp, ik_llama.cpp (preferred for AVX2 hybrid MoE), Xolotl/Strata, RustingStrata.
- Zero third-party Python dependencies (pure stdlib + tomllib).
- Respects Obuntu's NVIDIA RTD3 D3cold 0W idle rule (never wakes a sleeping GPU passively).
"""
from __future__ import annotations

import copy
import datetime
import hashlib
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

_THIS_FILE = pathlib.Path(__file__).resolve()
_REPO_OVERLAY = _THIS_FILE.parents[5] if len(_THIS_FILE.parents) >= 6 and (_THIS_FILE.parents[5] / "etc/obuntu").is_dir() else None  # overlay/ in a checkout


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
# Source patches for llama.cpp that a plain build lacks. Each is pinned to the release it was checked against;
# its apply.sh refuses any other version of the files it touches.
LLAMA_PATCH_SETS: dict[str, dict[str, str]] = {
    # Engram n-gram memory for the `llama` architecture (obuntu-ai tools/llamacpp/engram, parity-checked vs PyTorch)
    "engram": {"tag": "b13018", "dir": "llama-patches/engram"},
}


def llama_patch_dir(name: str) -> pathlib.Path:
    """The installed patch set, or the repo overlay's copy when running from a checkout."""
    rel = f"usr/share/obuntu/llm-native/{LLAMA_PATCH_SETS[name]['dir']}"
    return _resolve_dir(f"/{rel}", rel)

USER_CFG_DIR = pathlib.Path(os.environ.get("XDG_CONFIG_HOME", pathlib.Path.home() / ".config")) / "obuntu"
USER_PROFILES_DIR = USER_CFG_DIR / "llm-profiles"
USER_PEERS_FILE = USER_CFG_DIR / "llm-peers.toml"
USER_CACHE_DIR = pathlib.Path(os.environ.get("XDG_CACHE_HOME", pathlib.Path.home() / ".cache")) / "obuntu/llm-native"
USER_STATE_DIR = pathlib.Path(os.environ.get("XDG_STATE_HOME", pathlib.Path.home() / ".local/state")) / "obuntu"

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


def _parse_cpu_list(spec: str) -> list[int]:
    out: list[int] = []
    for tok in (spec or "").split(","):
        tok = tok.strip()
        if not tok:
            continue
        if "-" in tok:
            a_s, b_s = tok.split("-", 1)
            if a_s.isdigit() and b_s.isdigit():
                out.extend(range(int(a_s), int(b_s) + 1))
        elif tok.isdigit():
            out.append(int(tok))
    return sorted(set(out))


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


def _cpu_list_to_hex_mask(spec: str) -> str:
    cpus = _parse_cpu_list(spec)
    if not cpus:
        return ""
    mask = 0
    for c in cpus:
        mask |= (1 << c)
    return hex(mask)


# ---------------------------------------------------------------------------
# 1. Deep Hardware Prober (CPU P/E via cpu_core/cpu_atom, SIMD, RAM, GPU, NVMe)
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

    try:
        allowed = sorted(os.sched_getaffinity(0))
    except Exception:
        allowed = list(range(logical))

    intel_p = set(_parse_cpu_list(_read_text(pathlib.Path("/sys/devices/cpu_core/cpus"))))
    intel_e = set(_parse_cpu_list(_read_text(pathlib.Path("/sys/devices/cpu_atom/cpus"))))
    has_intel_pmu = bool(intel_p and intel_e)

    by_phys: dict[tuple[int, int], tuple[int, int, bool]] = {}
    cpu_root = pathlib.Path("/sys/devices/system/cpu")
    for cid in allowed:
        cdir = cpu_root / f"cpu{cid}"
        if not cdir.is_dir():
            continue
        core_s = _read_text(cdir / "topology/core_id")
        pkg_s = _read_text(cdir / "topology/physical_package_id", "0")
        freq_s = _read_text(cdir / "cpufreq/cpuinfo_max_freq", "0")
        core_id = int(core_s) if core_s.isdigit() else cid
        pkg_id = int(pkg_s) if pkg_s.isdigit() else 0
        max_khz = int(freq_s) if freq_s.isdigit() else 0
        key = (pkg_id, core_id)
        if key not in by_phys:
            is_p = (cid in intel_p) if has_intel_pmu else True
            by_phys[key] = (cid, max_khz, is_p)

    freqs = [v[1] for v in by_phys.values() if v[1] > 0]
    max_freq = max(freqs) if freqs else 0
    threshold = int(max_freq * 0.85) if max_freq else 0

    p_cpus: list[int] = []
    e_cpus: list[int] = []
    for cid, fk, is_p in sorted(by_phys.values(), key=lambda x: x[0]):
        if has_intel_pmu:
            (p_cpus if is_p else e_cpus).append(cid)
        elif max_freq > 0 and fk > 0 and fk < threshold:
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
        "hybrid_source": "sysfs_cpu_core_atom" if has_intel_pmu else "cpufreq_cluster",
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


def _probe_power() -> dict[str, Any]:
    on_ac: bool | None = None
    for p in pathlib.Path("/sys/class/power_supply").glob("*"):
        ptype = _read_text(p / "type").lower()
        if ptype == "mains":
            val = _read_text(p / "online")
            if val in ("0", "1"):
                on_ac = (val == "1")
                break
    return {"on_ac": on_ac}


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
            if _read_text(dev / "power/runtime_status", "active") == "suspended":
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

    caps_cache = USER_STATE_DIR / "gpu-caps.json"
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
                    caps_cache.write_text(json.dumps({
                        "name": info["name"],
                        "vram_total_mib": vram_tot,
                        "bar1_total_mib": info["bar1_total_mib"],
                        "rebar_enabled": info["rebar_enabled"],
                        "cuda_arch": info["cuda_arch"],
                        "pcie_gen": info["pcie_gen"],
                        "pcie_width": info["pcie_width"],
                    }))
                except Exception:
                    pass
    elif nvidia_suspended:
        cached_caps: dict[str, Any] = {}
        if caps_cache.is_file():
            try:
                cached_caps = json.loads(caps_cache.read_text())
            except Exception:
                pass
        vram_tot = int(cached_caps.get("vram_total_mib", 0))
        if not vram_tot:
            c_txt = _read_text(USER_STATE_DIR / "gpu-vram-mb")
            vram_tot = int(c_txt) if c_txt.isdigit() else 0
        info.update({
            "backend": "cuda",
            "name": cached_caps.get("name", "NVIDIA dGPU (D3cold sleeping — 0W; pass --wake-gpu to query)"),
            "state": "d3cold",
            "vram_total_mib": vram_tot,
            "vram_free_mib": vram_tot,
            "bar1_total_mib": int(cached_caps.get("bar1_total_mib", 0)),
            "rebar_enabled": bool(cached_caps.get("rebar_enabled", False)),
            "cuda_arch": str(cached_caps.get("cuda_arch", "")),
            "pcie_gen": int(cached_caps.get("pcie_gen", 0)),
            "pcie_width": int(cached_caps.get("pcie_width", 0)),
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
        parent = dev.parent.name if dev.parent else ""
        model = _read_text(d / "model")
        speed = _read_text(dev / "current_link_speed")
        width = _read_text(dev / "current_link_width")
        nvme_links[d.name] = {
            "controller": d.name,
            "model": model,
            "pcie_address": dev.name,
            "pcie_root_port": parent,
            "link_speed": speed,
            "link_width": int(width) if width.isdigit() else 0,
        }

    mounts: list[dict[str, Any]] = []
    rc, out, _ = _run_cmd(["lsblk", "-J", "-b", "-o", "NAME,SIZE,TYPE,FSTYPE,MOUNTPOINT,MOUNTPOINTS,MODEL,TRAN,ROTA"])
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
                mps = [x for x in (node.get("mountpoints") or []) if x]
                mp_single = node.get("mountpoint")
                if mp_single and mp_single not in mps:
                    mps.append(mp_single)
                mp = "/" if "/" in mps else (mps[0] if mps else None)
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
                        warnings.append(f"filesystem={fstype} serializes parallel reads (~5x slower for MoE streaming); use XFS or ext4")
                    if is_crypt:
                        warnings.append("LUKS encrypted (dm-crypt adds CPU overhead; enable --perf-no_read_workqueue for faster NVMe reads)")
                    if tran == "usb":
                        warnings.append("USB transport (higher latency / lower sustained bandwidth than internal PCIe NVMe)")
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
    cfg_txt = _read_text(pathlib.Path(f"/boot/config-{rel}"))
    p2pdma_cfg = "CONFIG_PCI_P2PDMA=y" in cfg_txt
    io_uring = "CONFIG_IO_URING=y" in cfg_txt
    headers = pathlib.Path(f"/usr/src/linux-headers-{rel}").is_dir()
    p2pmem_devs = [p.parent.name for p in pathlib.Path("/sys/bus/pci/devices").glob("*/p2pmem")]
    xolp2p_loaded = pathlib.Path("/dev/xolp2p").exists() and pathlib.Path("/dev/p2pgate").exists()
    rc, sb_out, _ = _run_cmd(["mokutil", "--sb-state"])
    secure_boot = (rc == 0 and "enabled" in sb_out.lower())
    return {
        "release": rel,
        "pci_p2pdma_config": p2pdma_cfg,
        "p2pmem_devices": p2pmem_devs,
        "xolp2p_loaded": xolp2p_loaded,
        "p2pdma_ready": bool(p2pmem_devs or xolp2p_loaded),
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
                 "ik-llama-server", "ik-llama-cli",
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


def compile_and_run_native_bench(
    cpu: dict[str, Any],
    disk_dir: str | None = None,
    read_file: str | None = None,
) -> dict[str, Any]:
    src = NATIVE_SRC_DIR / "obuntu-hw-bench.c"
    if not src.is_file() or not shutil.which("gcc"):
        return {"available": False, "reason": "gcc or obuntu-hw-bench.c not found"}
    USER_CACHE_DIR.mkdir(parents=True, exist_ok=True)
    cpu_sig = hashlib.sha256(f"{cpu['arch']}|{cpu['model']}|{','.join(cpu['simd'])}".encode()).hexdigest()[:12]
    bin_path = USER_CACHE_DIR / f"obuntu-hw-bench-{cpu['arch']}-{cpu_sig}"
    need_build = (not bin_path.is_file()) or (src.stat().st_mtime > bin_path.stat().st_mtime)
    if need_build:
        rc, _, err = _run_cmd([
            "gcc", "-O3", "-march=native", "-fopenmp", "-pthread",
            str(src), "-o", str(bin_path),
        ], timeout=30)
        if rc != 0:
            rc, _, err = _run_cmd([
                "gcc", "-O3", "-fopenmp", "-pthread", str(src), "-o", str(bin_path),
            ], timeout=30)
            if rc != 0:
                return {"available": False, "reason": f"compile failed: {err[:200]}"}

    cmd = [str(bin_path)]
    if cpu.get("p_core_cpus"):
        cmd.extend(["--pcore-cpus", cpu["p_core_cpus"], "--pcores", str(cpu["p_cores"])])
    elif cpu.get("p_cores"):
        cmd.extend(["--pcores", str(cpu["p_cores"])])
    if read_file:
        cmd.extend(["--read-file", read_file])
    elif disk_dir:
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


def probe_hardware(
    allow_wake_gpu: bool = False,
    run_bench: bool = False,
    bench_disk_dir: str | None = None,
    bench_read_file: str | None = None,
) -> dict[str, Any]:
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
    power = _probe_power()
    engines = _probe_engines()
    peers = load_peers()

    slug = hw_env_profile if hw_env_profile and hw_env_profile != "adaptive-generic" else slugify(f"{vendor}-{product}")
    if "precision 7680" in product.lower():
        slug = "dell-precision-7680"

    bench: dict[str, Any] = {"available": False}
    if run_bench:
        bench = compile_and_run_native_bench(cpu, disk_dir=bench_disk_dir, read_file=bench_read_file)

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
        "power": power,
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
    generic_path = SYS_PROFILES_DIR / "adaptive-generic.toml"
    base = tomllib.loads(generic_path.read_text()) if generic_path.is_file() else {}
    layers = [f"system:{generic_path.name}"]

    user_gen = USER_PROFILES_DIR / "adaptive-generic.toml"
    if user_gen.is_file():
        base = _deep_merge(base, tomllib.loads(user_gen.read_text()))
        layers.append(f"user:{user_gen.name}")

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

    user_match = USER_PROFILES_DIR / f"{matched_id}.toml"
    if user_match.is_file():
        base = _deep_merge(base, tomllib.loads(user_match.read_text()))
        layers.append(f"user:{user_match.name}")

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
    if not c.get("p_core_cpus"):
        c["p_core_cpus"] = hw["cpu"]["p_core_cpus"]
    if not c.get("physical_cpus"):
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
    if not c.get("decode_pcore_only_threads"):
        c["decode_pcore_only_threads"] = hw["cpu"]["p_cores"] or c["decode_threads"]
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
    if not g.get("bar1_mib") and hw["gpu"]["bar1_total_mib"] > 0:
        g["bar1_mib"] = hw["gpu"]["bar1_total_mib"]
        g["rebar_enabled"] = hw["gpu"]["rebar_enabled"]
    if not g.get("cuda_arch") or g.get("cuda_arch") == "native":
        if hw["gpu"]["cuda_arch"]:
            g["cuda_arch"] = hw["gpu"]["cuda_arch"]
    if not g.get("vram_bw_gbps"):
        vram_gb = g["vram_total_mib"] / 1024.0
        if vram_gb >= 24:
            g["vram_bw_gbps"] = 900.0
        elif vram_gb >= 12:
            g["vram_bw_gbps"] = 400.0
        elif vram_gb >= 6:
            g["vram_bw_gbps"] = 256.0
        elif vram_gb > 0:
            g["vram_bw_gbps"] = 160.0
        else:
            g["vram_bw_gbps"] = 0.0

    if hw["bench"].get("available") and hw["bench"].get("disk_tested"):
        s["expected_nvme_read_gbps"] = max(
            hw["bench"].get("disk_read_gbps_8t", 0.0),
            hw["bench"].get("disk_read_gbps_4t", 0.0),
            hw["bench"].get("disk_read_gbps_1t", 0.0),
        )
    elif not s.get("expected_nvme_read_gbps"):
        s["expected_nvme_read_gbps"] = 5.0 if hw["storage"]["nvme_count"] > 0 else 0.5
    if not s.get("p2pdma_candidate"):
        s["p2pdma_candidate"] = bool(hw["kernel"].get("p2pdma_ready", False))

    if eff.get("profile_id") == "adaptive-generic":
        for key in ("llama_cpp_cmake_flags", "ik_llama_cpp_cmake_flags"):
            ll_flags = list(b.get(key, ["-DGGML_NATIVE=ON", "-DGGML_RPC=ON"]))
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
            b[key] = ll_flags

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

def _parse_gguf_header_bytes(data: bytes, shard_file_size: int = 0) -> dict[str, Any]:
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
                if keep and alen <= 256:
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
        "key_length", "value_length", "kv_lora_rank", "rope.dimension_count",
        "sliding_window", "ssm.", "engram", "hyper_connection", "file_type",
        "leading_dense_block_count", "alignment",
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
        known = ttype in GGML_TYPES
        tname, b_elem, b_bytes = GGML_TYPES.get(ttype, (f"T{ttype}", 1, 2))
        nelem = 1
        for d in dims:
            nelem *= d
        nbytes = ((nelem + b_elem - 1) // b_elem) * b_bytes
        tensors.append({
            "name": name,
            "dims": dims,
            "type": tname,
            "known_type": known,
            "nelem": nelem,
            "bytes": nbytes,
            "offset": toff,
        })

    if any(not t["known_type"] for t in tensors) and len(tensors) > 1:
        alignment = int(kv.get("general.alignment", 32))
        data_start = ((off + alignment - 1) // alignment) * alignment
        by_off = sorted(tensors, key=lambda t: t["offset"])
        for i, t in enumerate(by_off):
            if not t["known_type"]:
                if i + 1 < len(by_off) and by_off[i + 1]["offset"] > t["offset"]:
                    t["bytes"] = by_off[i + 1]["offset"] - t["offset"]
                elif shard_file_size > data_start + t["offset"]:
                    t["bytes"] = shard_file_size - (data_start + t["offset"])

    return {"version": ver, "n_tensors": n_tensors, "n_kv": n_kv, "kv": kv, "tensors": tensors}


def _read_local_gguf_header(path: pathlib.Path) -> dict[str, Any]:
    fsize = path.stat().st_size
    for sz in (262144, 1048576, 4194304, 16777216, 67108864):
        read_n = min(sz, fsize)
        with path.open("rb") as f:
            buf = f.read(read_n)
        try:
            return _parse_gguf_header_bytes(buf, shard_file_size=fsize)
        except EOFError:
            if read_n >= fsize:
                raise
    raise RuntimeError(f"GGUF header exceeded 64 MiB on {path}")


def _read_remote_gguf_header(url: str, shard_file_size: int = 0) -> dict[str, Any]:
    for sz in (262144, 1048576, 4194304, 16777216):
        req = urllib.request.Request(url, headers={"Range": f"bytes=0-{sz - 1}", "User-Agent": "obuntu-llm/1.1"})
        with urllib.request.urlopen(req, timeout=20) as r:
            buf = r.read()
        try:
            return _parse_gguf_header_bytes(buf, shard_file_size=shard_file_size)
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


def _discover_local_shards(path: pathlib.Path, quant_hint: str | None = None) -> list[pathlib.Path]:
    if path.is_dir():
        ggufs = sorted(
            p for p in path.glob("*.gguf")
            if not any(k in p.name.lower() for k in ("mmproj", "lora", "dspark", "draft"))
        )
        if not ggufs:
            raise FileNotFoundError(f"No main .gguf files found in {path}")
        groups: dict[str, list[pathlib.Path]] = {}
        for g in ggufs:
            key = re.sub(r"-\d{5}-of-\d{5}\.gguf$", "", g.name)
            groups.setdefault(key, []).append(g)
        if len(groups) == 1:
            return sorted(next(iter(groups.values())))
        chosen = None
        if quant_hint:
            ql = quant_hint.lower()
            for k in sorted(groups.keys()):
                if ql in k.lower():
                    chosen = k
                    break
        if not chosen:
            chosen = min(groups.keys(), key=lambda k: sum(x.stat().st_size for x in groups[k]))
        return sorted(groups[chosen])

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


def _as_int_scalar(val: Any, default: int = 0) -> int:
    if isinstance(val, list):
        nums = [int(x) for x in val if isinstance(x, (int, float)) and x > 0]
        return max(nums) if nums else default
    if isinstance(val, (int, float)):
        return int(val)
    return default


def _estimate_kv_bytes_fp16(
    arch: str,
    n_layers: int,
    head_count_kv_raw: Any,
    n_heads: int,
    head_k: int,
    head_v: int,
    kv_lora_rank: int,
    rope_dim: int,
    sliding_window: int,
    ctx: int,
) -> tuple[float, int]:
    n_layers = max(1, n_layers)
    ctx = max(1, ctx)

    if arch == "deepseek41":
        bpt = 890
        return float(bpt * ctx), bpt
    if kv_lora_rank > 0:
        bpt = n_layers * (kv_lora_rank + max(rope_dim, 64)) * 2
        return float(bpt * ctx), bpt

    if isinstance(head_count_kv_raw, list) and head_count_kv_raw:
        kv_heads_per_layer = [int(x) for x in head_count_kv_raw]
    else:
        hkv = _as_int_scalar(head_count_kv_raw, n_heads or 1)
        kv_heads_per_layer = [hkv] * n_layers

    total_bytes = 0.0
    for idx, hkv in enumerate(kv_heads_per_layer):
        if hkv <= 0:
            continue
        layer_ctx = ctx
        if sliding_window > 0 and ctx > sliding_window:
            if "gemma3" in arch:
                is_global = ((idx + 1) % 6 == 0)
                layer_ctx = ctx if is_global else sliding_window
            elif "gemma2" in arch:
                is_global = (idx % 2 == 1)
                layer_ctx = ctx if is_global else sliding_window
            else:
                layer_ctx = sliding_window
        total_bytes += hkv * (head_k + head_v) * 2 * layer_ctx

    eff_bpt = int(round(total_bytes / ctx))
    return total_bytes, eff_bpt


def _summarize_anatomy(
    source: str,
    shard_headers: list[dict[str, Any]],
    shard_names: list[str],
    extras: dict[str, list[str]],
    is_local: bool,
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

    n_layers = _as_int_scalar(akv("block_count", 0))
    n_embd = _as_int_scalar(akv("embedding_length", 0))
    n_ctx = _as_int_scalar(akv("context_length", 8192), 8192)
    n_heads = _as_int_scalar(akv("attention.head_count", 0))
    head_count_kv_raw = akv("attention.head_count_kv", n_heads)
    n_kv_heads = _as_int_scalar(head_count_kv_raw, n_heads)
    head_k = _as_int_scalar(akv("attention.key_length", (n_embd // n_heads) if n_heads else 128), 128)
    head_v = _as_int_scalar(akv("attention.value_length", head_k), head_k)
    kv_lora_rank = _as_int_scalar(akv("attention.kv_lora_rank", 0))
    rope_dim = _as_int_scalar(akv("rope.dimension_count", 0))
    sliding_window = _as_int_scalar(akv("attention.sliding_window", 0))
    n_experts = _as_int_scalar(akv("expert_count", 0))
    n_experts_used = _as_int_scalar(akv("expert_used_count", 0))
    n_shared = _as_int_scalar(akv("expert_shared_count", 0))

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
    tied_embeddings = (token_embd_bytes > 0 and output_bytes == 0)
    dense_total_bytes = cats["dense_attn"] + cats["dense_ffn"] + cats["embed_io"] + cats["norms_misc"]
    non_sparse_bytes = dense_total_bytes + cats["routed_moe"]
    total_bytes = non_sparse_bytes + cats["sparse_lookup"]

    active_moe_bytes = (
        cats["routed_moe"] * (n_experts_used / n_experts)
        if (is_moe and n_experts > 0 and n_experts_used > 0)
        else cats["routed_moe"]
    )
    active_bytes_per_tok = (dense_total_bytes - (0 if tied_embeddings else token_embd_bytes)) + active_moe_bytes
    moe_layer_count = len(layer_moe_bytes) or n_layers
    per_expert_bytes = (
        cats["routed_moe"] / (max(1, moe_layer_count) * max(1, n_experts))
        if (is_moe and n_experts > 0)
        else 0.0
    )

    _, kv_bpt_8k = _estimate_kv_bytes_fp16(
        arch, n_layers, head_count_kv_raw, n_heads, head_k, head_v, kv_lora_rank, rope_dim, sliding_window, 8192
    )

    return {
        "source": source,
        "is_local": is_local,
        "architecture": arch,
        "shards": shard_names,
        "shard_count": len(shard_names),
        "is_moe": is_moe,
        "has_sparse_lookup": cats["sparse_lookup"] > 0,
        "tied_embeddings": tied_embeddings,
        "params_b": round(total_params / 1e9, 2),
        "n_layers": n_layers,
        "moe_layer_ids": sorted(layer_moe_bytes.keys()),
        "layer_moe_gb": {str(k): round(v / 1e9, 4) for k, v in sorted(layer_moe_bytes.items())},
        "n_embd": n_embd,
        "max_context": n_ctx,
        "n_heads": n_heads,
        "n_kv_heads": n_kv_heads,
        "head_count_kv_raw": head_count_kv_raw if isinstance(head_count_kv_raw, list) else n_kv_heads,
        "head_k": head_k,
        "head_v": head_v,
        "kv_lora_rank": kv_lora_rank,
        "rope_dim": rope_dim,
        "sliding_window": sliding_window,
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
        "kv_bytes_per_tok_fp16": kv_bpt_8k,
        "quant_breakdown_gb": {k: round(v / 1e9, 2) for k, v in sorted(quant_bytes.items(), key=lambda x: -x[1])},
        "moe_quant_breakdown_gb": {k: round(v / 1e9, 2) for k, v in sorted(moe_quant_bytes.items(), key=lambda x: -x[1])},
        "extras": extras,
    }


def inspect_gguf(target: str, quant_hint: str | None = None) -> dict[str, Any]:
    hf_repo = _parse_hf_target(target)
    if hf_repo:
        tree_url = f"https://huggingface.co/api/models/{hf_repo}/tree/main?recursive=true"
        req = urllib.request.Request(tree_url, headers={"User-Agent": "obuntu-llm/1.1"})
        with urllib.request.urlopen(req, timeout=20) as r:
            items = json.loads(r.read().decode())
        gguf_files = [it for it in items if it.get("type") == "file" and it.get("path", "").endswith(".gguf")]
        extras = {
            "lora": [it["path"] for it in gguf_files if "lora" in it["path"].lower()],
            "mmproj": [it["path"] for it in gguf_files if "mmproj" in it["path"].lower()],
            "draft": [it["path"] for it in gguf_files if any(k in it["path"].lower() for k in ("dspark", "draft", "mtp"))],
        }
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
            chosen_key = min(groups.keys(), key=lambda k: sum(x.get("size", 0) for x in groups[k]))

        chosen_files = sorted(groups[chosen_key], key=lambda x: x["path"])
        headers: list[dict[str, Any]] = []
        for it in chosen_files:
            url = f"https://huggingface.co/{hf_repo}/resolve/main/{urllib.parse.quote(it['path'])}"
            headers.append(_read_remote_gguf_header(url, shard_file_size=int(it.get("size", 0))))
        res = _summarize_anatomy(f"hf://{hf_repo}/{chosen_key}", headers, [x["path"] for x in chosen_files], extras, is_local=False)
        res["available_quant_sets"] = {
            k: round(sum(x.get("size", 0) for x in v) / 1e9, 2)
            for k, v in sorted(groups.items(), key=lambda kv: sum(x.get("size", 0) for x in kv[1]))
        }
        return res

    p = pathlib.Path(target).expanduser().resolve()
    if not p.exists():
        raise FileNotFoundError(f"Model path does not exist: {p}")
    shards = _discover_local_shards(p, quant_hint=quant_hint)
    parent = shards[0].parent
    extras = {
        "lora": [str(f) for f in sorted(parent.glob("*lora*.gguf"))],
        "mmproj": [str(f) for f in sorted(parent.glob("*mmproj*.gguf"))],
        "draft": [str(f) for f in sorted(parent.glob("*dspark*.gguf"))],
    }
    headers = [_read_local_gguf_header(s) for s in shards]
    return _summarize_anatomy(str(shards[0]), headers, [str(s) for s in shards], extras, is_local=True)


# ---------------------------------------------------------------------------
# 4. Universal 4-Tier Model Splitter & Roofline Planner
# ---------------------------------------------------------------------------

def _kv_quant_scale(kv_type: str) -> float:
    return {"f16": 1.0, "bf16": 1.0, "q8_0": 0.53, "q5_1": 0.38, "q5_0": 0.35, "q4_0": 0.29}.get(kv_type.lower(), 0.55)


def _select_mount_for_path(mounts: list[dict[str, Any]], path_str: str) -> dict[str, Any] | None:
    target = pathlib.Path(path_str).expanduser().resolve()
    best: dict[str, Any] | None = None
    best_depth = -1
    for m in mounts:
        mp = pathlib.Path(m["mountpoint"])
        try:
            if target == mp or target.is_relative_to(mp):
                depth = len(mp.parts)
                if depth > best_depth:
                    best = m
                    best_depth = depth
        except Exception:
            pass
    return best


def _select_storage(
    hw: dict[str, Any],
    required_gb: float,
    anatomy: dict[str, Any],
    explicit_dir: str | None = None,
) -> tuple[dict[str, Any] | None, list[str]]:
    warnings: list[str] = []
    mounts = hw["storage"]["mounts"]
    path_to_check = explicit_dir or (anatomy["shards"][0] if anatomy.get("is_local") and anatomy.get("shards") else None)
    if path_to_check:
        mt = _select_mount_for_path(mounts, path_to_check)
        if mt:
            warnings.extend(mt["warnings"])
            if explicit_dir and mt["free_gb"] < required_gb:
                warnings.append(f"Selected mount {mt['mountpoint']} has {mt['free_gb']} GB free, needs {required_gb:.1f} GB")
        return mt, warnings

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
        warnings.append(f"Best mount {top['mountpoint']} only has {top['free_gb']} GB free (model needs ~{required_gb:.1f} GB)")
    return top, warnings


def _regex_layer_list(layer_ids: list[int]) -> str:
    return "|".join(str(i) for i in sorted(layer_ids))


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

    vram_tot_mib = g["vram_total_mib"]
    vram_free_mib = hw["gpu"]["vram_free_mib"] if (hw["gpu"]["state"] == "active" and hw["gpu"]["vram_free_mib"] > 0) else vram_tot_mib
    vram_usable_gb = max(0.0, min(vram_free_mib, vram_tot_mib) - g["vram_reserve_mib"]) / 1024.0

    ram_tot_gb = m["ram_total_gib"]
    ram_res_gb = m["ram_reserve_gib"]
    ram_avail_gb = hw["memory"]["available_gib"]
    ram_usable_gb = max(1.0, min(ram_tot_gb - ram_res_gb, max(ram_avail_gb - 2.0, (ram_tot_gb - ram_res_gb) * 0.6)))

    rpc_peers = list(peers or [])
    peer_vram_map: dict[str, float] = {}
    for p in hw.get("peers", []):
        if p.get("enabled", True) and p.get("rpc"):
            ep = str(p["rpc"])
            if not peers:
                rpc_peers.append(ep)
            peer_vram_map[ep] = float(p.get("vram_gib", 8.0))
    for ep in rpc_peers:
        peer_vram_map.setdefault(ep, 8.0)
    remote_vram_gb = sum(peer_vram_map.get(ep, 8.0) for ep in rpc_peers)

    sizes = anatomy["sizes_gb"]
    flash_attn = bool(g.get("flash_attention", True))

    kv_fp16_bytes, _ = _estimate_kv_bytes_fp16(
        anatomy["architecture"],
        anatomy["n_layers"],
        anatomy["head_count_kv_raw"],
        anatomy["n_heads"],
        anatomy["head_k"],
        anatomy["head_v"],
        anatomy["kv_lora_rank"],
        anatomy["rope_dim"],
        anatomy["sliding_window"],
        ctx,
    )
    kv_k = moe_cfg.get("kv_cache_k_default", "q8_0")
    kv_v = moe_cfg.get("kv_cache_v_default", "q8_0") if flash_attn else "f16"
    kv_scale = 0.5 * (_kv_quant_scale(kv_k) + _kv_quant_scale(kv_v))
    kv_gb = (kv_fp16_bytes * kv_scale) / 1e9

    tied_embd = bool(anatomy.get("tied_embeddings", False))
    dense_on_gpu_gb = sizes["dense_total"] - (0.0 if tied_embd else sizes["token_embd"])

    if vram_usable_gb > 0 and (dense_on_gpu_gb + kv_gb) > vram_usable_gb * 0.90 and flash_attn:
        kv_k = moe_cfg.get("kv_cache_k_tight", "q8_0")
        kv_v = moe_cfg.get("kv_cache_v_tight", "q4_0")
        kv_scale = 0.5 * (_kv_quant_scale(kv_k) + _kv_quant_scale(kv_v))
        kv_gb = (kv_fp16_bytes * kv_scale) / 1e9

    vision_gb = 0.35 if vision else 0.0
    compute_scratch_gb = min(1.1, max(0.35, (vram_tot_mib / 1024.0) * 0.08)) if vram_tot_mib > 0 else 0.0
    vram_for_weights = max(0.0, vram_usable_gb - kv_gb - vision_gb - compute_scratch_gb)

    warnings: list[str] = []
    notes: list[str] = []
    override_tensors: list[str] = []

    if hw.get("power", {}).get("on_ac") is False and vram_tot_mib > 0:
        warnings.append("Running on battery power: GPU TGP & CPU boost clocks are throttled; plug into AC for peak tok/s")

    if vision and vram_for_weights > 0 and dense_on_gpu_gb > vram_for_weights and g.get("disable_vision_when_tight", True):
        vision = False
        vision_gb = 0.0
        vram_for_weights = max(0.0, vram_usable_gb - kv_gb - compute_scratch_gb)
        warnings.append("Disabled vision projector to keep dense backbone resident in VRAM")

    n_layers = max(1, anatomy["n_layers"])
    gpu_layers = 0
    gpu_moe_layer_ids: list[int] = []
    cpu_moe_layer_ids: list[int] = []
    ram_moe_gb = 0.0
    ssd_moe_gb = 0.0
    ssd_sparse_gb = sizes["sparse_lookup"]
    engram_ram_cache_gb = 0.0
    tensor_split: list[float] = []

    if rpc_peers and (sizes["non_sparse"] + kv_gb) > (vram_usable_gb + ram_usable_gb * 0.5):
        tier = "distributed-rpc"
        agg_vram = vram_usable_gb + remote_vram_gb
        per_layer_all = max(0.001, sizes["non_sparse"] / n_layers)
        gpu_layers = 999 if agg_vram >= (sizes["non_sparse"] + kv_gb) else min(n_layers, max(1, int((agg_vram - kv_gb) // per_layer_all)))
        tensor_split = [round(max(0.5, vram_usable_gb), 1)] + [round(peer_vram_map.get(ep, 8.0), 1) for ep in rpc_peers]
        notes.append("Request-level routing to a bigger remote endpoint usually beats layer-splitting over Wi-Fi/Tailscale; use RPC only when a model exceeds every single node.")
    elif vram_for_weights >= (sizes["non_sparse"] - (0.0 if tied_embd else sizes["token_embd"])) and not anatomy["has_sparse_lookup"]:
        tier = "full-vram"
        gpu_layers = 999
    elif not anatomy["is_moe"]:
        tier = "vram-ram-dense"
        per_layer_gb = max(0.001, (dense_on_gpu_gb - sizes["output_head"]) / n_layers)
        rem_vram = max(0.0, vram_for_weights - sizes["output_head"])
        gpu_layers = min(n_layers, max(0, int(rem_vram // per_layer_gb)))
    else:
        moe_map = {int(k): float(v) for k, v in anatomy.get("layer_moe_gb", {}).items()}
        if not moe_map:
            per_l = sizes["routed_moe"] / n_layers
            moe_map = {i: per_l for i in range(n_layers)}

        if vram_for_weights >= dense_on_gpu_gb:
            gpu_layers = 999
            spare_vram = vram_for_weights - dense_on_gpu_gb
            gpu_moe_gb = 0.0
            for lid in sorted(moe_map.keys()):
                lsize = moe_map[lid]
                if spare_vram >= lsize:
                    gpu_moe_layer_ids.append(lid)
                    spare_vram -= lsize
                    gpu_moe_gb += lsize
                else:
                    cpu_moe_layer_ids.append(lid)

            rem_moe_gb = max(0.0, sizes["routed_moe"] - gpu_moe_gb)
            if anatomy["has_sparse_lookup"]:
                engram_ram_cache_gb = min(moe_cfg.get("engram_ram_cache_mb", 1024) / 1024.0, ram_usable_gb * 0.1)
            embd_ram = 0.0 if tied_embd else sizes["token_embd"]
            avail_ram_for_moe = max(0.0, (ram_usable_gb - engram_ram_cache_gb - embd_ram) * moe_cfg.get("expert_cache_ram_fraction", 0.85))

            if rem_moe_gb <= avail_ram_for_moe:
                tier = "vram-ram-moe"
                ram_moe_gb = rem_moe_gb
            else:
                tier = "vram-ram-nvme-moe"
                ram_moe_gb = avail_ram_for_moe
                ssd_moe_gb = rem_moe_gb - ram_moe_gb

            if cpu_moe_layer_ids:
                if not gpu_moe_layer_ids:
                    override_tensors.append(r"\.ffn_(up|down|gate)_exps\.weight=CPU")
                else:
                    override_tensors.append(f"blk\\.({_regex_layer_list(cpu_moe_layer_ids)})\\.ffn_(up|down|gate)_exps\\.weight=CPU")
            if anatomy["has_sparse_lookup"]:
                override_tensors.append(r"per_layer_token_embd\.weight=CPU")
        else:
            per_layer_dense_gb = max(0.001, (dense_on_gpu_gb - sizes["output_head"]) / n_layers)
            gpu_layers = min(n_layers, max(0, int(vram_for_weights // per_layer_dense_gb))) if vram_for_weights > 0 else 0
            cpu_moe_layer_ids = sorted(moe_map.keys())
            override_tensors.append(r"\.ffn_(up|down|gate)_exps\.weight=CPU")
            if anatomy["has_sparse_lookup"]:
                override_tensors.append(r"per_layer_token_embd\.weight=CPU")
            cpu_dense_gb = max(0.0, dense_on_gpu_gb - gpu_layers * per_layer_dense_gb)
            avail_ram_for_moe = max(0.0, (ram_usable_gb - cpu_dense_gb) * moe_cfg.get("expert_cache_ram_fraction", 0.85))
            if sizes["routed_moe"] <= avail_ram_for_moe:
                tier = "vram-ram-moe"
                ram_moe_gb = sizes["routed_moe"]
            else:
                tier = "vram-ram-nvme-moe"
                ram_moe_gb = avail_ram_for_moe
                ssd_moe_gb = sizes["routed_moe"] - ram_moe_gb

    best_mount, storage_warns = _select_storage(hw, sizes["total"], anatomy, explicit_dir=model_dir)
    if tier == "vram-ram-nvme-moe" or anatomy["has_sparse_lookup"]:
        warnings.extend(storage_warns)

    if lora and any(k in anatomy["moe_quant_breakdown_gb"] for k in ("IQ1_S", "IQ1_M")):
        warnings.append(
            "Applying an uncensored/abliteration LoRA on top of 1-bit IQ1_S/IQ1_M degrades MMLU significantly "
            "(prefer pre-baked uncensored weights or IQ2_XXS/Q2_K + LoRA)."
        )

    installed = hw["engines"]
    if engine == "auto":
        if tier == "vram-ram-nvme-moe" and anatomy["architecture"] == "deepseek41":
            rec_engine = "xolotl"
            if not any(k in installed for k in ("ds41_generate", "strata-dsv41", "xolotl")):
                notes.append("Build Xolotl (`obuntu-llm build-engine xolotl`) or ik_llama.cpp (`obuntu-llm build-engine ik_llama.cpp`) for fast MoE offloading")
        elif tier in ("vram-ram-moe", "vram-ram-nvme-moe") and not c.get("has_avx512"):
            rec_engine = moe_cfg.get("preferred_moe_engine", "ik_llama.cpp")
            if rec_engine == "ik_llama.cpp" and "ik-llama-server" not in installed:
                notes.append("ik_llama.cpp gives ~1.3-2x faster prefill and faster IQ1/IQ2/_R4 CPU MoE kernels on AVX2 hosts (`obuntu-llm build-engine ik_llama.cpp`)")
        else:
            rec_engine = "llama.cpp"
    else:
        rec_engine = engine

    vram_bw = float(g.get("vram_bw_gbps", 0.0))
    ram_bw = max(1.0, float(m.get("measured_read_gbps", 45.0)))
    nvme_bw = max(0.3, float(s.get("expected_nvme_read_gbps", 5.0)))
    luks_factor = float(s.get("luks_bw_factor", 0.85))
    if best_mount:
        if best_mount["fstype"] in tuple(s.get("avoid_filesystems", ["exfat", "vfat", "ntfs", "fuseblk"])):
            nvme_bw = min(nvme_bw, 1.0)
        elif best_mount["encrypted_luks"]:
            nvme_bw *= luks_factor

    active_gb = max(0.05, anatomy["active_gb_per_tok"])
    active_moe_gb = anatomy["active_moe_gb_per_tok"]
    target_experts = anatomy["n_experts_used"]
    if anatomy["is_moe"] and anatomy["n_experts_used"] >= 5:
        if speed == "fast":
            target_experts = anatomy["n_experts_used"] - 1
        elif speed == "max":
            target_experts = max(4, anatomy["n_experts_used"] - 2)
    eff_k_scale = (target_experts / anatomy["n_experts_used"]) if (anatomy["is_moe"] and anatomy["n_experts_used"] > 0) else 1.0

    roofline: dict[str, Any] = {}
    if tier == "full-vram":
        bw = max(10.0, vram_bw)
        tok_s = (bw * 0.72) / active_gb
        roofline = {"estimated_tok_s_low": round(tok_s * 0.75, 1), "estimated_tok_s_high": round(tok_s, 1), "bottleneck": "GPU VRAM bandwidth"}
    elif tier == "vram-ram-dense":
        gpu_frac = (gpu_layers / n_layers) if (gpu_layers > 0 and vram_bw > 0) else 0.0
        gpu_ms = ((active_gb * gpu_frac) / (vram_bw * 0.75) * 1000.0) if (gpu_frac > 0 and vram_bw > 0) else 0.0
        cpu_ms = (active_gb * (1.0 - gpu_frac)) / (ram_bw * 0.65) * 1000.0
        tok_s = 1000.0 / max(1.0, gpu_ms + cpu_ms)
        roofline = {"estimated_tok_s_low": round(tok_s * 0.7, 1), "estimated_tok_s_high": round(tok_s, 1), "bottleneck": "System RAM bandwidth (CPU layers)"}
    elif tier == "vram-ram-moe":
        total_moe_layers = max(1, len(gpu_moe_layer_ids) + len(cpu_moe_layer_ids))
        gpu_moe_frac = (len(gpu_moe_layer_ids) / total_moe_layers) if vram_bw > 0 else 0.0
        dense_gpu_frac = (min(gpu_layers, n_layers) / n_layers) if (gpu_layers > 0 and vram_bw > 0) else 0.0
        gpu_bytes = dense_on_gpu_gb * dense_gpu_frac + active_moe_gb * gpu_moe_frac * eff_k_scale
        cpu_bytes = dense_on_gpu_gb * (1.0 - dense_gpu_frac) + active_moe_gb * (1.0 - gpu_moe_frac) * eff_k_scale
        gpu_ms = (gpu_bytes / (vram_bw * 0.72) * 1000.0) if (gpu_bytes > 0 and vram_bw > 0) else 0.0
        dequant_eff = 0.55 if (not c.get("has_avx512") and any(k.startswith("IQ1") for k in anatomy["moe_quant_breakdown_gb"])) else 0.70
        cpu_ms = cpu_bytes / (ram_bw * dequant_eff) * 1000.0
        tok_s = 1000.0 / max(1.0, gpu_ms + cpu_ms)
        roofline = {"estimated_tok_s_low": round(tok_s * 0.75, 1), "estimated_tok_s_high": round(tok_s * 1.05, 1), "bottleneck": "System RAM bandwidth + CPU SIMD dequant"}
    elif tier == "vram-ram-nvme-moe":
        ram_resident_frac = ram_moe_gb / max(0.01, sizes["routed_moe"])
        cold_hit = min(0.85, max(ram_resident_frac, ram_resident_frac * 1.15))
        warm_hit = min(0.92, ram_resident_frac + (1.0 - ram_resident_frac) * 0.52)
        miss_prune_factor = 0.65 if (speed in ("fast", "max") and moe_cfg.get("ssd_miss_prune_enabled", True)) else 1.0
        engram_ms = 1.2 if anatomy["has_sparse_lookup"] else 0.0
        cold_ssd_ms = (active_moe_gb * eff_k_scale * (1.0 - cold_hit) * miss_prune_factor) / nvme_bw * 1000.0
        warm_ssd_ms = (active_moe_gb * eff_k_scale * (1.0 - warm_hit) * miss_prune_factor) / nvme_bw * 1000.0
        ram_ms = (active_moe_gb * eff_k_scale * warm_hit) / (ram_bw * 0.55) * 1000.0
        dense_gpu_frac = (min(gpu_layers, n_layers) / n_layers) if (gpu_layers > 0 and vram_bw > 0) else 0.0
        gpu_ms = ((dense_on_gpu_gb * dense_gpu_frac) / (vram_bw * 0.70) * 1000.0) if (dense_gpu_frac > 0 and vram_bw > 0) else 0.0
        cpu_dense_ms = ((dense_on_gpu_gb * (1.0 - dense_gpu_frac)) / (ram_bw * 0.65) * 1000.0)
        tok_cold = 1000.0 / max(1.0, max(cold_ssd_ms, ram_ms) + gpu_ms * 0.5 + cpu_dense_ms + engram_ms + 15.0)
        tok_warm = 1000.0 / max(1.0, max(warm_ssd_ms, ram_ms) + gpu_ms * 0.5 + cpu_dense_ms + engram_ms + 10.0)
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

    model_arg = anatomy["shards"][0] if anatomy["shards"] else "<model-00001.gguf>"
    threads_dec = c["decode_pcore_only_threads"] if (tier == "full-vram" and c.get("decode_pcore_only_threads")) else c["decode_threads"]
    threads_pre = c["prefill_threads"]

    cpu_mask_spec = c["p_core_cpus"] if (c.get("hybrid_pe") and threads_dec <= c.get("p_cores", 0)) else c.get("physical_cpus", "")
    cpu_mask_hex = _cpu_list_to_hex_mask(cpu_mask_spec) if (c.get("use_cpu_mask", True) and cpu_mask_spec) else ""

    server_bin = installed.get("ik-llama-server", "llama-server") if rec_engine == "ik_llama.cpp" else installed.get("llama-server", "llama-server")
    llama_cmd: list[str] = [
        server_bin,
        "-m", model_arg,
        "-ngl", str(gpu_layers),
        "-c", str(ctx),
        "-t", str(threads_dec),
        "-tb", str(threads_pre),
        "-ctk", kv_k,
        "-ctv", kv_v,
        "--jinja",
        "-np", "1",
        "--host", "127.0.0.1",
        "--port", "8080",
    ]
    if cpu_mask_hex:
        llama_cmd.extend(["--cpu-mask", cpu_mask_hex, "--cpu-strict", "1"])
    if flash_attn:
        llama_cmd.extend(["-fa", "on"])
    if tier in ("vram-ram-moe", "vram-ram-nvme-moe"):
        llama_cmd.extend([
            "-b", str(moe_cfg.get("hybrid_batch_size", 2048)),
            "-ub", str(moe_cfg.get("hybrid_ubatch_size", 2048)),
        ])
    for ot in override_tensors:
        llama_cmd.extend(["-ot", ot])
    if anatomy["is_moe"] and target_experts != anatomy["n_experts_used"] and target_experts > 0:
        llama_cmd.extend(["--override-kv", f"{anatomy['architecture']}.expert_used_count=int:{target_experts}"])
    if lora:
        llama_cmd.extend(["--lora", lora])
    if rpc_peers:
        llama_cmd.extend(["--rpc", ",".join(rpc_peers)])
        if tensor_split:
            llama_cmd.extend(["--tensor-split", ",".join(str(x) for x in tensor_split)])
    if tier in ("vram-ram-dense", "vram-ram-moe") and ram_usable_gb > sizes["non_sparse"] + 4.0:
        llama_cmd.append("--no-mmap")
        if m.get("mlock_policy", "auto") != "off":
            llama_cmd.append("--mlock")

    xolotl_env: dict[str, str] = {}
    if moe_cfg.get("ssd_miss_prune_enabled", True) and speed in ("fast", "max"):
        xolotl_env["OBUNTU_MOE_MISS_TAU"] = str(moe_cfg.get("ssd_miss_prune_tau", 0.08))
        xolotl_env["OBUNTU_MOE_MIN_K"] = str(moe_cfg.get("ssd_miss_prune_min_experts", 4))
        xolotl_env["OBUNTU_MOE_MAX_DROP_MASS"] = str(moe_cfg.get("ssd_miss_max_dropped_mass", 0.15))
    if s.get("p2pdma_candidate", False) and tier == "vram-ram-nvme-moe":
        xolotl_env["XOLOTL_P2P"] = "1"
        xolotl_env["XOLOTL_LOOKAHEAD"] = str(moe_cfg.get("lookahead_layers", 2))
        xolotl_env["XOLOTL_LA_SPEC"] = "2"
        if s.get("p2p_slots", 0) > 0:
            xolotl_env["XOLOTL_P2P_SLOTS"] = str(s["p2p_slots"])

    taskset_prefix = ["taskset", "-c", cpu_mask_spec] if cpu_mask_spec else []
    xolotl_cmd = list(taskset_prefix) + [
        installed.get("strata-dsv41", installed.get("ds41_generate", "strata-dsv41")),
        "--model", model_arg,
        "--context", str(ctx),
        "--ssd-cache", str(int(max(8, ram_moe_gb))),
        "--threads", str(threads_dec),
        "--host", "127.0.0.1",
        "--port", "8080",
    ]
    if target_experts:
        xolotl_cmd.extend(["--experts", str(target_experts)])
    if not vision:
        xolotl_cmd.extend(["--vision", "off"])

    return {
        "profile_id": profile.get("profile_id", "adaptive-generic"),
        "tier": tier,
        "recommended_engine": rec_engine,
        "speed_mode": speed,
        "context_length": ctx,
        "kv_cache": {"k": kv_k, "v": kv_v, "gb": round(kv_gb, 3)},
        "speculative_recommended": bool(moe_cfg.get("prompt_lookup_spec_dense", True) and tier == "full-vram"),
        "placement": {
            "vram_usable_gb": round(vram_usable_gb, 2),
            "vram_dense_gb": round(dense_on_gpu_gb, 2),
            "vram_kv_gb": round(kv_gb, 3),
            "gpu_layers": gpu_layers,
            "gpu_moe_layers": len(gpu_moe_layer_ids),
            "cpu_moe_layers": len(cpu_moe_layer_ids),
            "ram_usable_gb": round(ram_usable_gb, 2),
            "ram_moe_cache_gb": round(ram_moe_gb, 2),
            "ram_engram_cache_gb": round(engram_ram_cache_gb, 2),
            "ssd_moe_overflow_gb": round(ssd_moe_gb, 2),
            "ssd_sparse_lookup_gb": round(ssd_sparse_gb, 2),
            "token_embd_on_cpu": not tied_embd,
            "vision_enabled": vision,
            "target_experts_per_tok": target_experts,
            "rpc_peers": rpc_peers,
            "tensor_split": tensor_split,
            "storage_mount": best_mount["mountpoint"] if best_mount else None,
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


# ---------------------------------------------------------------------------
# 5. Profile Serialization, Strict Validation, Build Recipes & AI Bundle
# ---------------------------------------------------------------------------

def _toml_val(v: Any) -> str:
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, int):
        return str(v)
    if isinstance(v, float):
        if not math.isfinite(v):
            return "0.0"
        s = f"{round(v, 6):g}"
        return s if ("." in s or "e" in s) else f"{s}.0"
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
    for k, v in prof.items():
        if not isinstance(v, dict):
            lines.append(f"{k} = {_toml_val(v)}")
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

    c, m, g, moe = data["cpu"], data["memory"], data["gpu"], data["moe"]
    if not (0 <= int(c.get("decode_threads", 0)) <= 512):
        raise ValueError("cpu.decode_threads must be between 0 and 512")
    if not (0 <= int(c.get("prefill_threads", 0)) <= 512):
        raise ValueError("cpu.prefill_threads must be between 0 and 512")
    if float(m.get("ram_reserve_gib", 4.0)) < 0.0:
        raise ValueError("memory.ram_reserve_gib must be >= 0")
    if int(g.get("vram_reserve_mib", 512)) < 256:
        raise ValueError("gpu.vram_reserve_mib must be >= 256 MiB to prevent CUDA OOM")
    tau = float(moe.get("ssd_miss_prune_tau", 0.08))
    if not (math.isfinite(tau) and 0.0 <= tau <= 0.5):
        raise ValueError("moe.ssd_miss_prune_tau must be in [0.0, 0.5]")
    if int(moe.get("ssd_miss_prune_min_experts", 4)) < 1:
        raise ValueError("moe.ssd_miss_prune_min_experts must be >= 1")

    USER_PROFILES_DIR.mkdir(parents=True, exist_ok=True)
    out_path = USER_PROFILES_DIR / f"{pid}.toml"
    out_path.write_text(dump_profile_toml(data))
    return out_path, data


def engine_patch_sets(profile: dict[str, Any], patch_sets: list[str] | None = None) -> list[str]:
    """The llama.cpp patch sets a build applies: the profile's, then the caller's, without repeats."""
    return list(dict.fromkeys([*(profile.get("build", {}).get("llama_cpp_patch_sets") or []), *(patch_sets or [])]))


def engine_suffix(patch_sets: list[str]) -> str:
    """'' for a stock build, '-engram' etc. for a patched one: its directory and ~/.local/bin links carry it, so a
    patched build pinned to an older release never replaces the stock llama-server."""
    return "".join(f"-{n}" for n in patch_sets)


def _have_nvcc(which=shutil.which) -> bool:
    return bool(which("nvcc")) or pathlib.Path("/usr/local/cuda/bin/nvcc").is_file()


def llama_backend_flags(flags: list[str], which=shutil.which, have_nvcc=None) -> tuple[list[str], str | None]:
    """Keep a CUDA build only where the CUDA toolkit is installed. Without nvcc, cmake would stop at
    -DGGML_CUDA=ON; build for Vulkan instead when glslc is there, else CPU only. Returns the flags and a note."""
    if "-DGGML_CUDA=ON" not in flags or (have_nvcc if have_nvcc is not None else _have_nvcc(which)):
        return flags, None
    kept = [f for f in flags if not f.startswith(("-DGGML_CUDA", "-DCMAKE_CUDA_ARCHITECTURES"))]
    if which("glslc"):
        if "-DGGML_VULKAN=ON" not in kept:
            kept.append("-DGGML_VULKAN=ON")
        return kept, "no CUDA toolkit (nvcc) found: building with Vulkan instead"
    return kept, "no CUDA toolkit (nvcc) or Vulkan shader compiler (glslc) found: building for the CPU only"


def build_engine_recipe(engine: str, profile: dict[str, Any], install_dir: pathlib.Path, portable: bool = False,
                        patch_sets: list[str] | None = None, which=shutil.which,
                        have_nvcc: bool | None = None) -> dict[str, Any]:
    b = profile.get("build", {})
    patches = engine_patch_sets(profile, patch_sets)
    for name in patches:
        if name not in LLAMA_PATCH_SETS:
            raise ValueError(f"Unknown llama.cpp patch set '{name}'. Known: {', '.join(sorted(LLAMA_PATCH_SETS))}.")
    if patches and engine != "llama.cpp":
        raise ValueError(f"Patch sets ({', '.join(patches)}) apply to llama.cpp only, not {engine}.")
    tags = {LLAMA_PATCH_SETS[n]["tag"] for n in patches}
    if len(tags) > 1:
        raise ValueError(f"Patch sets {patches} are pinned to different llama.cpp releases: {sorted(tags)}.")
    g = profile.get("gpu", {})
    c = profile.get("cpu", {})
    jobs = max(2, int(c.get("prefill_threads", os.cpu_count() or 4)))
    install_dir = install_dir.expanduser().resolve()

    if engine in ("llama.cpp", "ik_llama.cpp"):
        is_ik = (engine == "ik_llama.cpp")
        repo_url = "https://github.com/ikawrakow/ik_llama.cpp.git" if is_ik else "https://github.com/ggml-org/llama.cpp.git"
        flag_key = "ik_llama_cpp_cmake_flags" if is_ik else "llama_cpp_cmake_flags"
        flags = list(b.get(flag_key, b.get("llama_cpp_cmake_flags", ["-DGGML_NATIVE=ON", "-DGGML_RPC=ON"])))
        cflags = "-O3" if portable else b.get("cflags", "-O3 -march=native")
        if portable:
            flags = [f for f in flags if f != "-DGGML_NATIVE=ON"]
            flags.extend(["-DGGML_NATIVE=OFF", "-DGGML_BACKEND_DL=ON", "-DGGML_CPU_ALL_VARIANTS=ON"])
        elif b.get("cmake_cuda_architectures") and g.get("backend") == "cuda":
            arch_val = b["cmake_cuda_architectures"]
            if not any("CMAKE_CUDA_ARCHITECTURES" in f for f in flags):
                flags.append(f"-DCMAKE_CUDA_ARCHITECTURES={arch_val}")
        flags, backend_note = llama_backend_flags(flags, which, have_nvcc)
        prefix = "ik-" if is_ik else ""
        suffix = engine_suffix(patches)
        branch = f"--branch {tags.pop()} " if patches else ""
        tools = ["llama-server", "llama-cli", "llama-bench", "llama-quantize"]
        bdir, bindir = shlex.quote(str(install_dir / "build")), shlex.quote(str(install_dir / "build/bin"))
        rpc_link = f"~/.local/bin/{prefix}rpc-server{suffix}"
        steps = [
            # rerunnable: an existing checkout is kept (a patch set's apply.sh then says "already applied", or
            # refuses a checkout of another release)
            f"[ -d {shlex.quote(str(install_dir / '.git'))} ] || git clone --depth 1 {branch}{repo_url} {shlex.quote(str(install_dir))}",
            *(f"bash {shlex.quote(str(llama_patch_dir(n) / 'apply.sh'))} {shlex.quote(str(install_dir))}"
              for n in patches),
            f"cd {shlex.quote(str(install_dir))} && CFLAGS={shlex.quote(cflags)} CXXFLAGS={shlex.quote(cflags)} "
            f"cmake -B build {' '.join(shlex.quote(f) for f in flags)}",
            f"cmake --build {bdir} -j{jobs} --target {' '.join(tools)}",
            # the RPC server target is ggml-rpc-server in newer releases, rpc-server in older ones and ik_llama.cpp
            f"cmake --build {bdir} -j{jobs} --target ggml-rpc-server 2>/dev/null || cmake --build {bdir} -j{jobs} --target rpc-server",
            "mkdir -p ~/.local/bin",
            *(f"ln -sf {shlex.quote(str(install_dir / 'build/bin' / t))} ~/.local/bin/{prefix}{t}{suffix}" for t in tools),
            f"for n in ggml-rpc-server rpc-server; do [ -x {bindir}/$n ] && ln -sf {bindir}/$n {rpc_link} && break; done",
        ]
        return {"engine": engine, "install_dir": str(install_dir), "cmake_flags": flags, "steps": steps,
                "patch_sets": patches, "binary_suffix": suffix, "note": backend_note}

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

    raise ValueError(f"Unknown engine '{engine}'. Choose llama.cpp, ik_llama.cpp, xolotl, or rustingstrata.")


def build_offload_bundle(
    hw: dict[str, Any],
    profile: dict[str, Any],
    provenance: dict[str, Any],
    model_anatomies: list[dict[str, Any]] | None = None,
    include_paths: bool = False,
) -> dict[str, Any]:
    hw_out = copy.deepcopy(hw)
    if not include_paths:
        for mt in hw_out.get("storage", {}).get("mounts", []):
            mt["mountpoint"] = "<redacted-mount>"
        hw_out["peers"] = [{"vram_gib": p.get("vram_gib", 0), "enabled": p.get("enabled", True)} for p in hw_out.get("peers", [])]
    return {
        "bundle_version": 1,
        "created_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "instructions": (
            "You are tuning Obuntu's universal LLM runtime profile for the machine described in `hardware`. "
            "Analyze CPU hybrid P/E topology, SIMD ISA, measured RAM/NVMe bandwidth, GPU VRAM/ReBAR, "
            "storage filesystems (avoid exFAT/LUKS for SSD streaming), and engine choices (ik_llama.cpp/llama.cpp/xolotl). "
            "Return ONLY a valid schema_version = 1 TOML profile matching `current_profile` structure. "
            "Keep hardware-volatile fields (ram_total_gib, vram_total_mib, p_core_cpus) at 0/'' so live probes stay accurate."
        ),
        "hardware": hw_out,
        "provenance": provenance,
        "current_profile": profile,
        "target_models": model_anatomies or [],
        "native_patches_dir": str(NATIVE_SRC_DIR / "patches"),
        "apply_command": f"obuntu-llm profile apply ~/.config/obuntu/llm-profiles/{hw['machine']['slug']}.toml",
    }


def build_disk_plan(hw: dict[str, Any]) -> dict[str, Any]:
    """
    Inspects NVMe topology & mounts and produces a safe, non-destructive plan for
    staging giant MoE/Engram GGUFs on an XFS large-folio partition (`noatime,nodiratime`).
    """
    ctrls = hw["storage"]["nvme_controllers"]
    mounts = hw["storage"]["mounts"]
    recs: list[str] = []
    candidates: list[dict[str, Any]] = []

    for c in ctrls:
        ctrl_name = c["controller"]
        linked = [m for m in mounts if m["disk"].startswith(ctrl_name)]
        has_root = any(m["mountpoint"] == "/" for m in linked)
        has_luks = any(m["encrypted_luks"] for m in linked)
        has_exfat = any(m["fstype"] in ("exfat", "vfat", "ntfs", "fuseblk") for m in linked)
        candidates.append({
            "controller": ctrl_name,
            "model": c["model"],
            "pcie_root_port": c.get("pcie_root_port", ""),
            "link_speed": c["link_speed"],
            "link_width": c["link_width"],
            "is_root_disk": has_root,
            "has_luks": has_luks,
            "has_exfat": has_exfat,
            "mounts": [{"mountpoint": m["mountpoint"], "fstype": m["fstype"], "free_gb": m["free_gb"]} for m in linked],
        })

    secondary = [c for c in candidates if not c["is_root_disk"]]
    if secondary:
        best = secondary[0]
        dev_hint = f"/dev/{best['controller']}n1"
        recs.append(
            f"Secondary internal NVMe detected: {dev_hint} ({best['model']}, root port {best['pcie_root_port']}). "
            f"After installing Obuntu (and once Ventoy is no longer needed on that drive), format a dedicated XFS "
            f"partition at /var/lib/obuntu-models for ~5x faster parallel MoE streaming than exFAT."
        )
        setup_commands = [
            f"# Inspect partitions first (DESTRUCTIVE if you target the wrong disk!):",
            f"lsblk -o NAME,SIZE,FSTYPE,MOUNTPOINT,MODEL {dev_hint}",
            f"# Example: format a dedicated partition (e.g. {dev_hint}p1) as XFS large-folio:",
            f"sudo mkfs.xfs -f -L obuntu-models {dev_hint}p1",
            f"sudo mkdir -p /var/lib/obuntu-models",
            f"sudo mount -o noatime,nodiratime {dev_hint}p1 /var/lib/obuntu-models",
            f"sudo chown $USER:$USER /var/lib/obuntu-models",
            f"echo 'LABEL=obuntu-models /var/lib/obuntu-models xfs defaults,noatime,nodiratime,nofail 0 2' | sudo tee -a /etc/fstab",
        ]
    else:
        recs.append("Single NVMe system: keep models on an ext4/XFS directory and ensure LUKS2 NVMe workqueue bypass is active (`sudo obuntu-hardware-tune apply`).")
        setup_commands = [
            "sudo obuntu-hardware-tune apply",
            "mkdir -p ~/Models",
        ]

    if any(m["encrypted_luks"] and m["transport"] == "nvme" for m in mounts):
        recs.append("LUKS2 on NVMe detected: `obuntu-hardware-tune apply` enables `--perf-no_read_workqueue --perf-no_write_workqueue --persistent` automatically on boot.")

    return {
        "nvme_drives": candidates,
        "dual_nvme_available": len(ctrls) >= 2,
        "recommendations": recs,
        "example_commands": setup_commands,
    }


def calibrate_model(
    hw: dict[str, Any],
    profile: dict[str, Any],
    model_path: str,
    apply_profile: bool = False,
) -> dict[str, Any]:
    """
    Runs llama-bench / ik-llama-bench thread-count & CPU-mask sweeps against a local GGUF,
    records empirical tok/s to ~/.local/state/obuntu/llm-calibration.json, and optionally
    updates ~/.config/obuntu/llm-profiles/<slug>.toml with the winning thread settings.
    """
    p = pathlib.Path(model_path).expanduser().resolve()
    if not p.is_file():
        raise FileNotFoundError(f"Calibration requires a local .gguf file: {p}")

    bench_bin = hw["engines"].get("ik-llama-bench") or hw["engines"].get("llama-bench")
    if not bench_bin:
        raise RuntimeError("No llama-bench / ik-llama-bench binary found. Build one with: obuntu-llm build-engine ik_llama.cpp")

    ana = inspect_gguf(str(p))
    plan = plan_model(hw, profile, ana, ctx=4096)
    c = profile["cpu"]
    p_cores = c.get("p_cores") or hw["cpu"]["physical_cores"]
    phys = hw["cpu"]["physical_cores"]
    candidates = sorted(set(t for t in (p_cores, min(phys, p_cores + 4), phys) if t >= 1))

    trials: list[dict[str, Any]] = []
    best_tg = {"threads": p_cores, "tg_tok_s": 0.0, "pp_tok_s": 0.0}
    best_pp = {"threads": phys, "pp_tok_s": 0.0}

    for t in candidates:
        mask_spec = c["p_core_cpus"] if (c.get("hybrid_pe") and t <= p_cores) else c.get("physical_cpus", "")
        cmd = [
            bench_bin, "-m", str(p),
            "-ngl", str(plan["placement"]["gpu_layers"]),
            "-t", str(t), "-p", "256", "-n", "64", "-r", "2", "-o", "json",
        ]
        if mask_spec and shutil.which("taskset"):
            cmd = ["taskset", "-c", mask_spec] + cmd
        rc, out, err = _run_cmd(cmd, timeout=300)
        if rc != 0:
            trials.append({"threads": t, "mask": mask_spec, "error": err[:200]})
            continue
        try:
            rows = json.loads(out)
            pp = max((float(r.get("avg_ts", 0.0)) for r in rows if int(r.get("n_prompt", 0)) > 0), default=0.0)
            tg = max((float(r.get("avg_ts", 0.0)) for r in rows if int(r.get("n_gen", 0)) > 0), default=0.0)
            rec = {"threads": t, "mask": mask_spec, "pp_tok_s": round(pp, 2), "tg_tok_s": round(tg, 2)}
            trials.append(rec)
            if tg > best_tg["tg_tok_s"]:
                best_tg = rec
            if pp > best_pp["pp_tok_s"]:
                best_pp = rec
        except Exception as e:
            trials.append({"threads": t, "mask": mask_spec, "error": f"parse error: {e}"})

    cal_record = {
        "timestamp": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "machine_slug": hw["machine"]["slug"],
        "model": str(p),
        "tier": plan["tier"],
        "predicted_tok_s_high": plan["roofline"].get("estimated_tok_s_high", 0.0),
        "best_decode": best_tg,
        "best_prefill": best_pp,
        "trials": trials,
    }
    USER_STATE_DIR.mkdir(parents=True, exist_ok=True)
    cal_file = USER_STATE_DIR / "llm-calibration.json"
    cal_file.write_text(json.dumps(cal_record, indent=2) + "\n")

    if apply_profile and best_tg["tg_tok_s"] > 0:
        updated = copy.deepcopy(profile)
        updated["profile_id"] = hw["machine"]["slug"]
        updated["source"] = "calibrated"
        updated["cpu"]["decode_threads"] = int(best_tg["threads"])
        updated["cpu"]["prefill_threads"] = int(best_pp["threads"])
        updated["cpu"]["p_core_cpus"] = ""
        updated["cpu"]["physical_cpus"] = ""
        updated["memory"]["ram_total_gib"] = 0.0
        updated["gpu"]["vram_total_mib"] = 0
        saved_path, _ = validate_and_save_profile(dump_profile_toml(updated), profile_id=hw["machine"]["slug"])
        cal_record["saved_profile"] = str(saved_path)

    return cal_record


def render_rtd3_socket_units(serve_cmd: list[str], port: int, idle_sec: int) -> dict[str, str]:
    backend_port = port + 1
    cmd_str = " ".join(shlex.quote(x) for x in serve_cmd)
    return {
        "obuntu-llm-proxy.socket": (
            "[Unit]\nDescription=Obuntu LLM On-Demand Socket (RTD3 D3cold safe)\n\n"
            f"[Socket]\nListenStream=127.0.0.1:{port}\n\n"
            "[Install]\nWantedBy=sockets.target\n"
        ),
        "obuntu-llm-proxy.service": (
            "[Unit]\nDescription=Obuntu LLM Idle-Exit Socket Proxy\n"
            "Requires=obuntu-llm-backend.service\nAfter=obuntu-llm-backend.service\n\n"
            f"[Service]\nExecStart=/usr/lib/systemd/systemd-socket-proxyd --exit-idle-time={idle_sec}s 127.0.0.1:{backend_port}\n"
            "ExecStopPost=/usr/bin/systemctl --user stop obuntu-llm-backend.service\n"
        ),
        "obuntu-llm-backend.service": (
            "[Unit]\nDescription=Obuntu LLM Backend Server\n\n"
            f"[Service]\nExecStart={cmd_str}\nRestart=no\n"
            # heavy work: low priority, CPU cap of "Background AI work" (obuntu-heavy), paused when the CPU is too hot
            "Slice=obuntu-heavy.slice\nNice=10\nIOSchedulingClass=best-effort\nIOSchedulingPriority=7\n"
        ),
    }


# ---------------------------------------------------------------------------
# 6. Offline Self-Test (Dense, MoE, MoE+Engram, Hybrid SSM Array, SWA, CPU-Only, RPC)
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
        elif vt == 9:
            atype, arr = val
            buf.extend(struct.pack("<IQ", atype, len(arr)))
            for x in arr:
                buf.extend(struct.pack("<I", int(x)))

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

    hw = probe_hardware(allow_wake_gpu=False, run_bench=False)
    eff, prov = load_effective_profile(hw)
    assert eff["schema_version"] == 1
    assert eff["cpu"]["decode_threads"] >= 1
    results["live_probe_profile"] = prov["effective_profile_id"]

    dell_hw = copy.deepcopy(hw)
    dell_hw["machine"] = {"vendor": "Dell Inc.", "product": "Precision 7680", "slug": "dell-precision-7680", "hw_env_profile": "dell-precision-7680"}
    dell_hw["gpu"].update({"backend": "cuda", "state": "active", "name": "NVIDIA RTX 2000 Ada", "vram_total_mib": 8188, "vram_free_mib": 8000, "bar1_total_mib": 8192, "rebar_enabled": True, "cuda_arch": "89"})
    dell_hw["memory"].update({"total_gib": 62.0, "available_gib": 54.0})
    dell_prof, dell_prov = load_effective_profile(dell_hw)
    assert dell_prov["effective_profile_id"] == "dell-precision-7680"
    assert dell_prof["storage"]["p2pdma_candidate"] is False

    cpu_hw = copy.deepcopy(hw)
    cpu_hw["machine"] = {"vendor": "Generic", "product": "CPU Server", "slug": "generic-cpu-server", "hw_env_profile": "adaptive-generic"}
    cpu_hw["gpu"].update({"backend": "cpu", "state": "none", "name": "CPU Only", "vram_total_mib": 0, "vram_free_mib": 0})
    cpu_hw["memory"].update({"total_gib": 128.0, "available_gib": 110.0})
    cpu_prof, _ = load_effective_profile(cpu_hw)
    cpu_prof["memory"]["measured_read_gbps"] = 60.0

    with tempfile.TemporaryDirectory(prefix="obuntu-llm-test-") as td:
        tdp = pathlib.Path(td)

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
            [("token_embd.weight", [4096, 128256], 12), ("output.weight", [4096, 128256], 12)]
            + [(f"blk.{i}.attn_q.weight", [4096, 4096], 12) for i in range(32)]
            + [(f"blk.{i}.ffn_gate.weight", [4096, 14336], 12) for i in range(32)]
            + [(f"blk.{i}.ffn_down.weight", [14336, 4096], 12) for i in range(32)],
        )
        ana_dense = inspect_gguf(str(dense_p))
        plan_dense = plan_model(dell_hw, dell_prof, ana_dense, ctx=8192)
        assert plan_dense["tier"] == "full-vram"
        assert plan_dense["placement"]["vram_dense_gb"] < ana_dense["sizes_gb"]["dense_total"]

        hyb_p = tdp / "hybrid-jamba.gguf"
        kv_arr = [8 if i % 4 == 0 else 0 for i in range(32)]
        _write_synthetic_gguf(
            hyb_p,
            {
                "general.architecture": (8, "gemma3"),
                "gemma3.block_count": (4, 32),
                "gemma3.embedding_length": (4, 4096),
                "gemma3.attention.head_count": (4, 32),
                "gemma3.attention.head_count_kv": (9, (4, kv_arr)),
                "gemma3.attention.sliding_window": (4, 1024),
            },
            [("token_embd.weight", [4096, 65536], 12), ("output.weight", [4096, 65536], 12)]
            + [(f"blk.{i}.attn_q.weight", [4096, 4096], 12) for i in range(32)],
        )
        ana_hyb = inspect_gguf(str(hyb_p))
        plan_hyb = plan_model(dell_hw, dell_prof, ana_hyb, ctx=32768)
        assert plan_hyb["kv_cache"]["gb"] < 1.5, f"SWA+hybrid KV overestimated: {plan_hyb['kv_cache']['gb']}"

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
            [("token_embd.weight", [2048, 151936], 12), ("output.weight", [2048, 151936], 12)]
            + [(f"blk.{i}.attn_q.weight", [2048, 2048], 12) for i in range(40)]
            + [(f"blk.{i}.ffn_gate_exps.weight", [2048, 1024, 128], 12) for i in range(40)]
            + [(f"blk.{i}.ffn_up_exps.weight", [2048, 1024, 128], 12) for i in range(40)]
            + [(f"blk.{i}.ffn_down_exps.weight", [1024, 2048, 128], 12) for i in range(40)],
        )
        ana_moe = inspect_gguf(str(moe_p))
        plan_moe = plan_model(dell_hw, dell_prof, ana_moe, ctx=16384, speed="fast")
        assert plan_moe["tier"] == "vram-ram-moe"
        assert "--override-kv" in plan_moe["commands"]["llama_cpp"]
        assert "-ub" in plan_moe["commands"]["llama_cpp"]

        plan_cpu_moe = plan_model(cpu_hw, cpu_prof, ana_moe, ctx=8192)
        assert plan_cpu_moe["roofline"]["estimated_tok_s_high"] > 10.0, f"CPU-only roofline broken: {plan_cpu_moe['roofline']}"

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
            ]
            + [(f"blk.{i}.attn_q_b.weight", [1280, 32768], 13) for i in range(40)]
            + [(f"blk.{i}.attn_output_b.weight", [8192, 5120], 13) for i in range(40)]
            + [(f"blk.{i}.ffn_gate_shexp.weight", [5120, 2304], 13) for i in range(40)]
            + [(f"blk.{i}.ffn_gate_exps.weight", [5120, 2304, 384], 19) for i in range(40)]
            + [(f"blk.{i}.ffn_up_exps.weight", [5120, 2304, 384], 19) for i in range(40)]
            + [(f"blk.{i}.ffn_down_exps.weight", [2304, 5120, 384], 29) for i in range(40)],
        )
        ana_ds = inspect_gguf(str(ds_p))
        plan_ds = plan_model(dell_hw, dell_prof, ana_ds, ctx=16384, speed="fast")
        assert plan_ds["tier"] == "vram-ram-nvme-moe"
        assert "XOLOTL_P2P" not in plan_ds["commands"]["xolotl_env"]

        plan_rpc = plan_model(dell_hw, dell_prof, ana_ds, ctx=8192, peers=["100.64.0.2:50052"])
        assert plan_rpc["tier"] == "distributed-rpc"
        assert plan_rpc["placement"]["gpu_layers"] > 0
        assert "--tensor-split" in plan_rpc["commands"]["llama_cpp"]

        ana_dir = inspect_gguf(str(tdp), quant_hint="llama3")
        assert ana_dir["architecture"] == "llama"

        prof_copy = copy.deepcopy(dell_prof)
        prof_copy["moe"]["ssd_miss_prune_tau"] = 0.005
        reparsed = tomllib.loads(dump_profile_toml(prof_copy))
        assert abs(reparsed["moe"]["ssd_miss_prune_tau"] - 0.005) < 1e-6

        bundle = build_offload_bundle(dell_hw, dell_prof, dell_prov, [ana_ds], include_paths=False)
        for mt in bundle["hardware"]["storage"]["mounts"]:
            assert mt["mountpoint"] == "<redacted-mount>"

        dplan = build_disk_plan(hw)
        assert "nvme_drives" in dplan and "example_commands" in dplan

    # llama.cpp patch sets: opt-in only, pinned clone, apply.sh before cmake, refused elsewhere
    with tempfile.TemporaryDirectory(prefix="obuntu-llm-patch-") as td:
        plain_r = build_engine_recipe("llama.cpp", {}, pathlib.Path(td) / "lc")
        assert plain_r["patch_sets"] == [] and "--branch" not in plain_r["steps"][0]
        assert not any("apply.sh" in st for st in plain_r["steps"])
        eng_r = build_engine_recipe("llama.cpp", {}, pathlib.Path(td) / "lc", patch_sets=["engram"])
        assert eng_r["patch_sets"] == ["engram"] and "--branch b13018 " in eng_r["steps"][0]
        assert "llama-patches/engram/apply.sh" in eng_r["steps"][1] and eng_r["steps"][2].startswith("cd ")
        # a patched (older, pinned) build links under its own names and builds llama-quantize; stock keeps its names
        assert "~/.local/bin/llama-server-engram" in " ".join(eng_r["steps"]) and eng_r["binary_suffix"] == "-engram"
        assert not any(st.endswith("~/.local/bin/llama-server") for st in eng_r["steps"])
        assert "~/.local/bin/rpc-server-engram" in eng_r["steps"][-1] and "ggml-rpc-server" in eng_r["steps"][4]
        assert any(st.endswith("~/.local/bin/llama-server") for st in plain_r["steps"])
        assert "llama-quantize" in eng_r["steps"][3] and plain_r["binary_suffix"] == ""
        # CUDA only with the CUDA toolkit: else Vulkan (glslc), else CPU
        cuda = {"build": {"llama_cpp_cmake_flags": ["-DGGML_NATIVE=ON", "-DGGML_CUDA=ON", "-DGGML_CUDA_FA_ALL_QUANTS=ON",
                                                    "-DCMAKE_CUDA_ARCHITECTURES=89"]}}
        no_tools = lambda name: None  # noqa: E731
        only_glslc = lambda name: "/usr/bin/glslc" if name == "glslc" else None  # noqa: E731
        r_cuda = build_engine_recipe("llama.cpp", cuda, pathlib.Path(td) / "c", which=no_tools, have_nvcc=True)
        assert "-DGGML_CUDA=ON" in r_cuda["cmake_flags"] and r_cuda["note"] is None
        r_vk = build_engine_recipe("llama.cpp", cuda, pathlib.Path(td) / "c", which=only_glslc, have_nvcc=False)
        assert r_vk["cmake_flags"] == ["-DGGML_NATIVE=ON", "-DGGML_VULKAN=ON"] and "Vulkan" in r_vk["note"]
        r_cpu = build_engine_recipe("llama.cpp", cuda, pathlib.Path(td) / "c", which=no_tools, have_nvcc=False)
        assert r_cpu["cmake_flags"] == ["-DGGML_NATIVE=ON"] and "CPU only" in r_cpu["note"]
        assert build_engine_recipe("llama.cpp", {"build": {"llama_cpp_patch_sets": ["engram"]}},
                                   pathlib.Path(td) / "lc", patch_sets=["engram"])["patch_sets"] == ["engram"]
        for bad in (("ik_llama.cpp", ["engram"]), ("llama.cpp", ["nope"])):
            try:
                build_engine_recipe(bad[0], {}, pathlib.Path(td) / "x", patch_sets=bad[1])
                raise AssertionError(f"patch set {bad} accepted")
            except ValueError:
                pass
        apply_sh = llama_patch_dir("engram") / "apply.sh"
        assert apply_sh.is_file() and (apply_sh.parent / "engram-llama.patch").is_file()
        fake = pathlib.Path(td) / "fake" / "src" / "models"
        fake.mkdir(parents=True)
        (fake / "llama.cpp").write_text("// not b13018\n")
        for rel in ("llama-quant.cpp", "llama-model-loader.h", "llama-model-loader.cpp"):
            (fake.parent / rel).write_text("// not b13018\n")
        (fake.parents[1] / "ggml/src/ggml-vulkan").mkdir(parents=True)
        (fake.parents[1] / "ggml/src/ggml-vulkan/ggml-vulkan.cpp").write_text("// not b13018\n")
        rc, _, _ = _run_cmd(["bash", str(apply_sh), str(fake.parents[1])], timeout=20)
        assert rc == 3, f"apply.sh accepted a foreign llama.cpp (rc={rc})"
    results["llama_patch_sets"] = sorted(LLAMA_PATCH_SETS)

    results["synthetic_plans"] = {
        "dense_8b": plan_dense["tier"],
        "hybrid_swa": f"{plan_hyb['kv_cache']['gb']}GB KV",
        "moe_35b": plan_moe["tier"],
        "cpu_only_moe_tok_s": plan_cpu_moe["roofline"]["estimated_tok_s_high"],
        "deepseek_v41_iq1m": plan_ds["tier"],
        "rpc_ngl": plan_rpc["placement"]["gpu_layers"],
    }

    if test_native and shutil.which("g++") and (NATIVE_SRC_DIR / "test_patches.cpp").is_file():
        with tempfile.TemporaryDirectory(prefix="obuntu-llm-native-") as td:
            out_bin = pathlib.Path(td) / "test_patches"
            rc, _, err = _run_cmd([
                "g++", "-O3", "-march=native", "-std=c++17", "-pthread",
                f"-I{NATIVE_SRC_DIR}",
                str(NATIVE_SRC_DIR / "test_patches.cpp"),
                "-o", str(out_bin),
            ], timeout=30)
            if rc != 0:
                rc, _, err = _run_cmd([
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
