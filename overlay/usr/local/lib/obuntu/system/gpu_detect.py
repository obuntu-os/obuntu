#!/usr/bin/env python3
"""gpu_detect: what this machine's GPUs can do, for every Obuntu tool that asks.

    from system.gpu_detect import detect
    info = detect()          # fast, no root, never wakes a sleeping NVIDIA GPU
    info = detect(refresh=True)

Returns
  {"gpus": [{"vendor": "intel|amd|nvidia|other", "name", "vram_mb" (int|None),
             "driver", "render_node", "is_igpu", "pci", "suspended"}],
   "cuda": bool, "vulkan": bool, "rocm": bool, "nvenc": bool,
   "vaapi": {"device", "driver", "vendor", "decode": [codecs], "encode": [codecs]},
   "on_battery": bool, "hybrid": bool,
   # extras
   "desktop_gpu": pci of the GPU the compositor draws on (or None),
   "prime_mode": "on-demand|nvidia|intel|" (Ubuntu nvidia-prime), "vulkan_icds": [...],
   "tools": {"vainfo", "vulkaninfo", "nvidia_smi", "ffmpeg"}: bool}

Everything except on_battery is cached in $XDG_RUNTIME_DIR/obuntu/gpu.json and
reused while the GPU set, their drivers and the installed packages are unchanged.
VA-API is probed through libva in a child process (a crashing driver can't take
the caller down), and only on a GPU that's already awake. NVIDIA VRAM comes from
nvidia-smi when the GPU is awake, else from ~/.local/state/obuntu/gpu-caps.json
(shared with ai.llm_engine) so a D3cold-sleeping GPU stays asleep.
"""
from __future__ import annotations

import ctypes
import ctypes.util
import glob
import hashlib
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys

VERSION = 1
PCI = pathlib.Path("/sys/bus/pci/devices")
VENDORS = {"0x8086": "intel", "0x1002": "amd", "0x10de": "nvidia"}
STATE = pathlib.Path(os.environ.get("XDG_STATE_HOME") or pathlib.Path.home() / ".local/state") / "obuntu"

# libva VAProfile / VAEntrypoint values (va/va.h)
_PROFILES = {0: "mpeg2", 1: "mpeg2", 5: "h264", 6: "h264", 7: "h264", 13: "h264",
             8: "vc1", 9: "vc1", 10: "vc1", 12: "jpeg", 14: "vp8",
             17: "hevc", 18: "hevc-10bit", 19: "vp9", 21: "vp9-10bit",
             32: "av1", 33: "av1", 37: "vvc"}
_EP_VLD = 1
_EP_ENC = {6, 8}          # EncSlice, EncSliceLP
_EP_ENC_PICTURE = 7       # JPEG encode
_ORDER = ["h264", "hevc", "hevc-10bit", "vp8", "vp9", "vp9-10bit", "av1", "vvc", "mpeg2", "vc1", "jpeg"]


def _read(p, default=""):
    try:
        return pathlib.Path(p).read_text().strip()
    except Exception:
        return default


def _runtime_dir() -> pathlib.Path:
    rt = os.environ.get("XDG_RUNTIME_DIR") or f"/tmp/obuntu-{os.getuid()}"
    return pathlib.Path(rt) / "obuntu"


# ---------------------------------------------------------------- PCI scan (cheap)
def _pci_gpus() -> list[dict]:
    out = []
    for dev in sorted(PCI.glob("*")):
        cls = _read(dev / "class")
        if not cls.startswith(("0x0300", "0x0302", "0x0380")):
            continue
        vid = _read(dev / "vendor")
        drv = os.path.basename(os.path.realpath(dev / "driver")) if (dev / "driver").exists() else ""
        render = sorted(glob.glob(str(dev / "drm/renderD*")))
        cards = sorted(glob.glob(str(dev / "drm/card[0-9]*")))
        out.append({
            "pci": dev.name, "vendor_id": vid, "device_id": _read(dev / "device"),
            "vendor": VENDORS.get(vid, "other"), "driver": drv,
            "render_node": "/dev/dri/" + os.path.basename(render[0]) if render else None,
            "card": "/dev/dri/" + os.path.basename(cards[0]) if cards else None,
            "suspended": _read(dev / "power/runtime_status") == "suspended",
            "boot_vga": _read(dev / "boot_vga") == "1",
        })
    return out


def on_battery() -> bool:
    """True when running on battery (a laptop with no mains/USB-C power online)."""
    mains, bat = None, False
    for ps in pathlib.Path("/sys/class/power_supply").glob("*"):
        t = _read(ps / "type")
        if t == "Battery" and _read(ps / "scope", "System") != "Device":
            bat = True
        elif t in ("Mains", "USB") and (ps / "online").exists():
            if _read(ps / "online") == "1":
                mains = True
            elif mains is None:
                mains = False
    return bool(bat and mains is False)


def _ldconfig() -> str:
    try:
        return subprocess.run(["ldconfig", "-p"], capture_output=True, text=True, timeout=5).stdout
    except Exception:
        try:
            return subprocess.run(["/sbin/ldconfig", "-p"], capture_output=True, text=True, timeout=5).stdout
        except Exception:
            return ""


def _cache_key(pci: list[dict]) -> str:
    parts = [str(VERSION)]
    for g in pci:
        parts.append(f"{g['pci']}:{g['vendor_id']}:{g['device_id']}:{g['driver']}:{g['render_node']}")
    for f in ("/var/lib/dpkg/status", "/etc/prime-discrete", "/etc/ld.so.cache"):
        try:
            parts.append(str(int(os.stat(f).st_mtime)))
        except OSError:
            parts.append("-")
    parts.append(",".join(m for m in ("nvidia", "amdgpu", "i915", "xe", "nouveau") if os.path.isdir(f"/sys/module/{m}")))
    return hashlib.sha1("|".join(parts).encode()).hexdigest()[:16]


# ---------------------------------------------------------------- names / VRAM
def _names(pci: list[dict]) -> dict:
    """Marketing names from pci.ids. Not lspci: it reads PCI config space, which
    wakes a runtime-suspended NVIDIA GPU (seconds of latency and battery)."""
    want = {(g["vendor_id"][2:].lower(), g["device_id"][2:].lower()): g["pci"] for g in pci}
    vendors = {v for v, _ in want}
    names = {}
    for f in ("/usr/share/misc/pci.ids", "/usr/share/hwdata/pci.ids"):
        try:
            fh = open(f, encoding="utf-8", errors="replace")
        except OSError:
            continue
        cur = None
        with fh:
            for line in fh:
                if not line or line[0] == "#":
                    continue
                if line[0] != "\t":
                    cur = line[:4].lower() if line[:4].lower() in vendors else None
                    if line.startswith("C "):
                        break
                elif cur and line[1] != "\t":
                    slot = want.get((cur, line[1:5].lower()))
                    if slot:
                        dev = line[5:].strip()
                        b = re.search(r"\[([^\]]+)\]", dev)
                        names[slot] = b.group(1) if b else dev
        if names:
            break
    return names


def _nvidia_caps(g: dict, wake: bool) -> dict:
    """VRAM etc. for an NVIDIA GPU: nvidia-smi only when it's awake (or wake=True)."""
    caps_file = STATE / "gpu-caps.json"
    cached = {}
    try:
        cached = json.loads(caps_file.read_text())
    except Exception:
        pass
    if shutil.which("nvidia-smi") and g["driver"] == "nvidia" and (wake or not g["suspended"]):
        try:
            r = subprocess.run(["nvidia-smi", "-i", g["pci"].lower(), "--query-gpu=name,memory.total,compute_cap,driver_version",
                                "--format=csv,noheader,nounits"], capture_output=True, text=True, timeout=8)
            p = [x.strip() for x in r.stdout.splitlines()[0].split(",")] if r.returncode == 0 and r.stdout.strip() else []
            if len(p) >= 4:
                vram = int(float(p[1]))
                new = dict(cached, name=p[0], vram_total_mib=vram, cuda_arch=p[2].replace(".", ""),
                           compute_cap=p[2], driver_version=p[3])
                try:
                    STATE.mkdir(parents=True, exist_ok=True)
                    if new != cached:
                        caps_file.write_text(json.dumps(new))
                    (STATE / "gpu-vram-mb").write_text(str(vram))
                except Exception:
                    pass
                return new
        except Exception:
            pass
    if not cached.get("vram_total_mib"):
        v = _read(STATE / "gpu-vram-mb")
        if v.isdigit():
            cached["vram_total_mib"] = int(v)
    return cached


def _vram_mb(g: dict, wake: bool) -> int | None:
    dev = PCI / g["pci"]
    if g["vendor"] == "amd":
        v = _read(dev / "mem_info_vram_total")
        return int(v) // (1024 * 1024) if v.isdigit() else None
    if g["vendor"] == "nvidia":
        return _nvidia_caps(g, wake).get("vram_total_mib") or None
    return None


def _is_igpu(g: dict, vram: int | None) -> bool:
    if g["vendor"] == "intel":
        # Intel integrated graphics always sits at 00:02.0; Arc cards are behind a PCIe bridge.
        return g["pci"].endswith(":00:02.0")
    if g["vendor"] == "amd":
        # APUs carve out a small "VRAM" from system RAM; discrete Radeons have >= 4 GiB.
        return vram is not None and vram < 4096
    return False


# ---------------------------------------------------------------- VA-API (child process)
def _vaapi_probe_here(node: str) -> dict:
    """Runs in a child process: libva on one render node -> decode/encode codecs."""
    os.environ["LIBVA_MESSAGING_LEVEL"] = "0"
    va = ctypes.CDLL("libva.so.2")
    vadrm = ctypes.CDLL("libva-drm.so.2")
    vadrm.vaGetDisplayDRM.restype = ctypes.c_void_p
    vadrm.vaGetDisplayDRM.argtypes = [ctypes.c_int]
    va.vaInitialize.argtypes = [ctypes.c_void_p, ctypes.POINTER(ctypes.c_int), ctypes.POINTER(ctypes.c_int)]
    va.vaMaxNumProfiles.argtypes = [ctypes.c_void_p]
    va.vaMaxNumEntrypoints.argtypes = [ctypes.c_void_p]
    va.vaQueryConfigProfiles.argtypes = [ctypes.c_void_p, ctypes.POINTER(ctypes.c_int), ctypes.POINTER(ctypes.c_int)]
    va.vaQueryConfigEntrypoints.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.POINTER(ctypes.c_int), ctypes.POINTER(ctypes.c_int)]
    va.vaQueryVendorString.restype = ctypes.c_char_p
    va.vaQueryVendorString.argtypes = [ctypes.c_void_p]
    va.vaTerminate.argtypes = [ctypes.c_void_p]
    fd = os.open(node, os.O_RDWR)
    dpy = vadrm.vaGetDisplayDRM(fd)
    major, minor = ctypes.c_int(), ctypes.c_int()
    if not dpy or va.vaInitialize(dpy, ctypes.byref(major), ctypes.byref(minor)) != 0:
        return {"ok": False}
    vendor = (va.vaQueryVendorString(dpy) or b"").decode(errors="replace")
    n = va.vaMaxNumProfiles(dpy)
    profs = (ctypes.c_int * max(n, 1))()
    cnt = ctypes.c_int()
    va.vaQueryConfigProfiles(dpy, profs, ctypes.byref(cnt))
    ne = va.vaMaxNumEntrypoints(dpy)
    dec, enc = set(), set()
    for i in range(cnt.value):
        p = profs[i]
        name = _PROFILES.get(p)
        if not name:
            continue
        eps = (ctypes.c_int * max(ne, 1))()
        ecnt = ctypes.c_int()
        if va.vaQueryConfigEntrypoints(dpy, p, eps, ctypes.byref(ecnt)) != 0:
            continue
        es = {eps[j] for j in range(ecnt.value)}
        if _EP_VLD in es:
            dec.add(name)
        if es & _EP_ENC or (name == "jpeg" and _EP_ENC_PICTURE in es):
            enc.add(name)
    va.vaTerminate(dpy)
    os.close(fd)
    key = lambda c: _ORDER.index(c) if c in _ORDER else 99
    return {"ok": True, "vendor": vendor, "decode": sorted(dec, key=key), "encode": sorted(enc, key=key)}


def _vaapi_probe(node: str, driver_name: str | None) -> dict:
    env = dict(os.environ, LIBVA_MESSAGING_LEVEL="0")
    env.pop("LIBVA_DRIVER_NAME", None)
    if driver_name:
        env["LIBVA_DRIVER_NAME"] = driver_name
    try:
        r = subprocess.run([sys.executable, "-I", os.path.abspath(__file__), "--vaapi-probe", node],
                           capture_output=True, text=True, timeout=8, env=env)
        out = json.loads(r.stdout.strip().splitlines()[-1]) if r.stdout.strip() else {"ok": False}
    except Exception:
        out = {"ok": False}
    return out


def _va_driver_for(g: dict) -> str | None:
    """libva driver name Obuntu uses for this GPU (None = let libva choose)."""
    d = "/usr/lib/x86_64-linux-gnu/dri" if os.path.isdir("/usr/lib/x86_64-linux-gnu/dri") else "/usr/lib/aarch64-linux-gnu/dri"
    have = lambda n: os.path.exists(f"{d}/{n}_drv_video.so")
    if g["vendor"] == "intel":
        # iHD (intel-media-driver) for Broadwell and newer; i965 only for older chips.
        return "iHD" if have("iHD") else ("i965" if have("i965") else None)
    if g["vendor"] == "amd":
        return "radeonsi" if have("radeonsi") else None
    if g["vendor"] == "nvidia":
        if g["driver"] == "nvidia":
            return "nvidia" if have("nvidia") else None
        return "nouveau" if have("nouveau") else None
    return None


# ---------------------------------------------------------------- compute
def _vulkan(gpus: list[dict], ld: str) -> tuple[bool, list[str]]:
    if "libvulkan.so.1" not in ld:
        return False, []
    icds = set()
    for d in ("/usr/share/vulkan/icd.d", "/etc/vulkan/icd.d", os.path.expanduser("~/.local/share/vulkan/icd.d")):
        for f in glob.glob(f"{d}/*.json"):
            icds.add(os.path.basename(f))
    want = {"i915": ["intel_icd"], "xe": ["intel_icd"], "amdgpu": ["radeon_icd"], "radeon": ["radeon_icd"],
            "nvidia": ["nvidia_icd", "nvidia_layers"], "nouveau": ["nouveau_icd"]}
    hits = []
    for g in gpus:
        for stem in want.get(g["driver"], []):
            if any(i.startswith(stem) for i in icds):
                hits.append(f"{g['vendor']}:{stem}")
                break
    return bool(hits), hits


def _desktop_gpu(pci: list[dict]) -> str | None:
    """PCI address of the GPU Hyprland draws on: first AQ_DRM_DEVICES entry, else boot VGA."""
    aq = os.environ.get("AQ_DRM_DEVICES", "")
    if not aq:
        for pid in os.listdir("/proc"):
            if not pid.isdigit():
                continue
            try:
                if _read(f"/proc/{pid}/comm") != "Hyprland":
                    continue
                env = pathlib.Path(f"/proc/{pid}/environ").read_bytes().split(b"\0")
                aq = next((e.split(b"=", 1)[1].decode() for e in env if e.startswith(b"AQ_DRM_DEVICES=")), "")
                break
            except Exception:
                continue
    first = aq.split(":")[0] if aq else ""
    if first:
        real = os.path.realpath(first)
        for g in pci:
            if g["card"] and os.path.realpath(g["card"]) == real:
                return g["pci"]
    for g in pci:
        if g["boot_vga"]:
            return g["pci"]
    return pci[0]["pci"] if pci else None


# ---------------------------------------------------------------- main entry
def detect(refresh: bool = False, wake: bool = False) -> dict:
    pci = _pci_gpus()
    key = _cache_key(pci)
    cache = _runtime_dir() / "gpu.json"
    if not refresh and not wake:
        try:
            c = json.loads(cache.read_text())
            if c.get("_key") == key:
                c["on_battery"] = on_battery()
                for g in c["gpus"]:
                    g["suspended"] = _read(PCI / g["pci"] / "power/runtime_status") == "suspended"
                return c
        except Exception:
            pass

    ld = _ldconfig()
    names = _names(pci)
    gpus = []
    for g in pci:
        vram = _vram_mb(g, wake)
        name = names.get(g["pci"]) or f"{g['vendor']} GPU"
        if g["vendor"] == "nvidia":
            name = _nvidia_caps(g, False).get("name") or name
        gpus.append({"vendor": g["vendor"], "name": name, "vram_mb": vram, "driver": g["driver"],
                     "render_node": g["render_node"], "is_igpu": _is_igpu(g, vram), "pci": g["pci"],
                     "suspended": g["suspended"]})

    igpus = [g for g in gpus if g["is_igpu"]]
    dgpus = [g for g in gpus if not g["is_igpu"]]
    nv = [g for g in gpus if g["vendor"] == "nvidia" and g["driver"] == "nvidia"]
    driver_loaded = os.path.isdir("/sys/module/nvidia")

    # VA-API: the integrated GPU first (saves battery on hybrids), else the only/first GPU.
    # Never probe a sleeping GPU (opening its render node wakes it).
    vaapi = {"device": None, "driver": None, "vendor": "", "decode": [], "encode": []}
    for g in igpus + dgpus:
        if not g["render_node"] or (g["suspended"] and not wake):
            continue
        drv = _va_driver_for(g)
        if g["vendor"] == "nvidia" and not drv:
            continue
        r = _vaapi_probe(g["render_node"], drv)
        if r.get("ok") and (r["decode"] or r["encode"]):
            vaapi = {"device": g["render_node"], "driver": drv, "vendor": r.get("vendor", ""),
                     "decode": r["decode"], "encode": r["encode"]}
            break

    vk, icds = _vulkan(gpus, ld)
    out = {
        "gpus": gpus,
        "cuda": bool(nv and driver_loaded and "libcuda.so.1" in ld),
        "vulkan": vk,
        "vaapi": vaapi,
        "nvenc": bool(nv and driver_loaded and "libnvidia-encode.so.1" in ld),
        "rocm": bool(os.path.exists("/dev/kfd") and any(g["driver"] == "amdgpu" for g in gpus)
                     and ("libamdhip64.so" in ld or os.path.isdir("/opt/rocm"))),
        "on_battery": on_battery(),
        "hybrid": bool(igpus and dgpus),
        "desktop_gpu": _desktop_gpu(pci),
        "prime_mode": {"on-demand": "on-demand", "on": "nvidia", "off": "intel"}.get(_read("/etc/prime-discrete"), ""),
        "vulkan_icds": icds,
        "cuda_libs": {"cublas12": "libcublas.so.12" in ld, "cudnn9": "libcudnn.so.9" in ld},
        "tools": {"vainfo": bool(shutil.which("vainfo")), "vulkaninfo": bool(shutil.which("vulkaninfo")),
                  "nvidia_smi": bool(shutil.which("nvidia-smi")), "ffmpeg": bool(shutil.which("ffmpeg"))},
        "_key": key,
    }
    try:
        cache.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        tmp = cache.with_suffix(".tmp")
        tmp.write_text(json.dumps(out))
        tmp.replace(cache)
    except Exception:
        pass
    return out


def gpu_by_pci(info: dict, pci: str | None) -> dict | None:
    return next((g for g in info["gpus"] if g["pci"] == pci), None)


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--vaapi-probe":
        try:
            print(json.dumps(_vaapi_probe_here(sys.argv[2])))
        except Exception as e:
            print(json.dumps({"ok": False, "error": str(e)}))
        sys.exit(0)
    print(json.dumps(detect(refresh="--refresh" in sys.argv, wake="--wake" in sys.argv), indent=2))
