"""
Curated, Live-Verified Open-Source Computer-Use & GUI-Grounding Model Catalog for Obuntu.

Every model tag and HuggingFace GGUF repository here is verified:
  - Native Ollama models (`ollama pull <tag>`): zero manual mmproj setup, instant vision/text support.
  - Specialized HuggingFace GUI-agent GGUFs: verified to include BOTH `Q4_K_M` weights AND
    an `mmproj` vision projector for `llama-server -hf <repo>:Q4_K_M` (auto-binds mmproj via libmtmd,
    loopback `http://127.0.0.1:8080/v1`, auto-detected by Obuntu's `local-openai` provider) or LM Studio.
"""
from __future__ import annotations

import os
import pathlib
import re
import shutil
import subprocess
import sys
from typing import Any

from ai import providers as ap
from . import local_models, pilot_engine, waypilot_bin  # noqa: E402


# Curated open-source Computer-Use & GUI-Grounding models, hardware-tiered.
COMPUTER_MODEL_CATALOG: list[dict[str, Any]] = [
    # --- First-Party On-Device Obuntu Models (100% local, zero cloud) ---
    {
        "id": "obuntu-pilot",
        "name": "Obuntu Pilot Actor 2B (Local GGUF + mmproj)",
        "engine": "obuntu-local",
        "fetch_target": "pilot",
        "aliases": ["obuntu-actor", "pilot"],
        "role": "both",
        "vision": True,
        "tier": "light",
        "min_vram_gb": 2.5,
        "size_gb": 2.8,
        "license": "Apache-2.0",
        "recommended_for": "First-party Obuntu Pilot Actor 2B GGUF + mmproj (& optional S2 planner) on loopback 127.0.0.1",
    },
    {
        "id": "obuntu-vision",
        "name": "Obuntu Screen Vision (Screen Detector + CRNN OCR ONNX)",
        "engine": "obuntu-onnx",
        "fetch_target": "vision",
        "aliases": ["obuntu-screen", "screen-det", "vision"],
        "role": "grounder",
        "vision": True,
        "tier": "light",
        "min_vram_gb": 0.0,
        "size_gb": 0.013,
        "license": "MIT",
        "recommended_for": "CPU-friendly (<15 MB) on-device CenterNet UI detector + CRNN text reader ONNX",
    },
    # --- Native Ollama Library (1-click `ollama pull`, zero mmproj hassle) ---
    {
        "id": "qwen3-4b",
        "name": "Qwen3 4B (Semantic Planner)",
        "engine": "ollama",
        "pull": "qwen3:4b",
        "role": "planner",
        "vision": False,
        "tier": "light",
        "min_vram_gb": 3.0,
        "size_gb": 2.5,
        "license": "Apache-2.0",
        "recommended_for": "CPU / 4 GB GPU laptops (pairs with Obuntu AT-SPI2 + CDP + OCR — no vision needed!)",
    },
    {
        "id": "qwen3-vl-2b",
        "name": "Qwen3-VL 2B Instruct (Fast Vision Grounder)",
        "engine": "ollama",
        "pull": "qwen3-vl:2b-instruct",
        "aliases": ["qwen3-vl:2b"],
        "role": "grounder",
        "vision": True,
        "tier": "light",
        "min_vram_gb": 2.5,
        "size_gb": 1.9,
        "license": "Apache-2.0",
        "recommended_for": "Fastest non-thinking local screenshot & icon grounder (~2s at 640px JPEG on 4 GB VRAM)",
    },
    {
        "id": "qwen3-vl-4b",
        "name": "Qwen3-VL 4B (Light Vision Agent)",
        "engine": "ollama",
        "pull": "qwen3-vl:4b",
        "role": "both",
        "vision": True,
        "tier": "light",
        "min_vram_gb": 4.0,
        "size_gb": 3.3,
        "license": "Apache-2.0",
        "recommended_for": "Best all-in-one compact vision + planning model for 4–6 GB GPUs",
    },
    {
        "id": "qwen3-8b",
        "name": "Qwen3 8B (Fast Semantic Planner)",
        "engine": "ollama",
        "pull": "qwen3:8b",
        "role": "planner",
        "vision": False,
        "tier": "mid",
        "min_vram_gb": 6.0,
        "size_gb": 5.2,
        "license": "Apache-2.0",
        "recommended_for": "High-speed multi-step semantic planner over AT-SPI2 + Browser CDP trees",
    },
    {
        "id": "qwen3-vl-8b",
        "name": "Qwen3-VL 8B (Best All-Round Ollama GUI)",
        "engine": "ollama",
        "pull": "qwen3-vl:8b",
        "role": "both",
        "vision": True,
        "tier": "mid",
        "min_vram_gb": 7.5,
        "size_gb": 6.1,
        "license": "Apache-2.0",
        "recommended_for": "Recommended default for 8–12 GB GPUs: native GUI grounding + JSON planning",
    },
    {
        "id": "qwen2.5vl-7b",
        "name": "Qwen2.5-VL 7B (Classic Vision Grounder)",
        "engine": "ollama",
        "pull": "qwen2.5vl:7b",
        "role": "grounder",
        "vision": True,
        "tier": "mid",
        "min_vram_gb": 7.0,
        "size_gb": 6.0,
        "license": "Apache-2.0",
        "recommended_for": "Battle-tested open coordinate & UI element grounder on 8 GB+ GPUs",
    },
    {
        "id": "qwen3-14b",
        "name": "Qwen3 14B (High-Accuracy Planner)",
        "engine": "ollama",
        "pull": "qwen3:14b",
        "role": "planner",
        "vision": False,
        "tier": "high",
        "min_vram_gb": 11.0,
        "size_gb": 9.3,
        "license": "Apache-2.0",
        "recommended_for": "Strong complex reasoning for multi-app desktop tasks on 12–16 GB GPUs",
    },
    {
        "id": "qwen3-vl-30b-a3b",
        "name": "Qwen3-VL 30B-A3B MoE (Workstation Fast)",
        "engine": "ollama",
        "pull": "qwen3-vl:30b",
        "role": "both",
        "vision": True,
        "tier": "high",
        "min_vram_gb": 20.0,
        "size_gb": 19.0,
        "license": "Apache-2.0",
        "recommended_for": "30B MoE (only 3B active params): frontier-class speed & GUI precision on 24 GB GPUs",
    },
    {
        "id": "qwen3-vl-32b",
        "name": "Qwen3-VL 32B Dense (Workstation Precision)",
        "engine": "ollama",
        "pull": "qwen3-vl:32b",
        "role": "both",
        "vision": True,
        "tier": "high",
        "min_vram_gb": 22.0,
        "size_gb": 21.0,
        "license": "Apache-2.0",
        "recommended_for": "Top dense Ollama vision computer-use accuracy on 24 GB+ GPUs",
    },
    # --- HuggingFace Specialized GUI-Agent GGUFs (verified Q4_K_M + mmproj; llama-server -hf / LM Studio) ---
    {
        "id": "gui-owl-1.5-4b",
        "name": "GUI-Owl-1.5 4B Instruct (Alibaba mPLUG)",
        "engine": "hf-gguf",
        "hf_repo": "mradermacher/GUI-Owl-1.5-4B-Instruct-GGUF",
        "quant": "Q4_K_M",
        "role": "both",
        "vision": True,
        "tier": "light",
        "min_vram_gb": 4.0,
        "size_gb": 3.1,
        "license": "Apache-2.0",
        "recommended_for": "Compact RL-trained desktop + browser + MCP GUI specialist (Qwen3-VL backbone)",
    },
    {
        "id": "fara-7b",
        "name": "Microsoft Fara-7B (Web & Desktop SLM)",
        "engine": "hf-gguf",
        "hf_repo": "bartowski/microsoft_Fara-7B-GGUF",
        "quant": "Q4_K_M",
        "role": "both",
        "vision": True,
        "tier": "mid",
        "min_vram_gb": 6.5,
        "size_gb": 5.3,
        "license": "MIT",
        "recommended_for": "Ultra-efficient MIT-licensed web & desktop computer-use specialist (40k+ HF pulls)",
    },
    {
        "id": "ui-tars-1.5-7b",
        "name": "UI-TARS-1.5 7B (ByteDance Seed)",
        "engine": "hf-gguf",
        "hf_repo": "mradermacher/UI-TARS-1.5-7B-GGUF",
        "quant": "Q4_K_M",
        "role": "both",
        "vision": True,
        "tier": "mid",
        "min_vram_gb": 6.5,
        "size_gb": 5.4,
        "license": "Apache-2.0",
        "recommended_for": "RL-trained native GUI grounding & click-precision specialist (21k+ HF pulls)",
    },
    {
        "id": "gui-owl-1.5-8b",
        "name": "GUI-Owl-1.5 8B Instruct (Top 8B GUI Agent)",
        "engine": "hf-gguf",
        "hf_repo": "mradermacher/GUI-Owl-1.5-8B-Instruct-GGUF",
        "quant": "Q4_K_M",
        "role": "both",
        "vision": True,
        "tier": "mid",
        "min_vram_gb": 8.0,
        "size_gb": 6.0,
        "license": "Apache-2.0",
        "recommended_for": "SOTA 8B open-source cross-platform GUI agent with native MCP & desktop grounding",
    },
    {
        "id": "mai-ui-8b",
        "name": "MAI-UI 8B (Tongyi-MAI GUI + MCP)",
        "engine": "hf-gguf",
        "hf_repo": "mradermacher/MAI-UI-8B-GGUF",
        "quant": "Q4_K_M",
        "role": "both",
        "vision": True,
        "tier": "mid",
        "min_vram_gb": 8.0,
        "size_gb": 6.0,
        "license": "Apache-2.0",
        "recommended_for": "Apache-2.0 GUI agent trained specifically for structured actions & MCP tools",
    },
    {
        "id": "holo2-8b",
        "name": "Holo2 8B (H Company UI Grounder)",
        "engine": "hf-gguf",
        "hf_repo": "mradermacher/Holo2-8B-GGUF",
        "quant": "Q4_K_M",
        "role": "grounder",
        "vision": True,
        "tier": "mid",
        "min_vram_gb": 8.0,
        "size_gb": 6.0,
        "license": "Apache-2.0",
        "recommended_for": "Dedicated high-accuracy UI element localization & click-target specialist",
    },
    {
        "id": "gui-owl-1.5-32b",
        "name": "GUI-Owl-1.5 32B Instruct (Flagship Open GUI)",
        "engine": "hf-gguf",
        "hf_repo": "mradermacher/GUI-Owl-1.5-32B-Instruct-GGUF",
        "quant": "Q4_K_M",
        "role": "both",
        "vision": True,
        "tier": "high",
        "min_vram_gb": 22.0,
        "size_gb": 20.5,
        "license": "Apache-2.0",
        "recommended_for": "Top open-weight OSWorld desktop accuracy for 24 GB+ workstation GPUs",
    },
]


def detect_local_hardware() -> dict[str, Any]:
    """Lightweight D3cold-safe RAM & VRAM detection (never passively wakes sleeping NVIDIA dGPU)."""
    ram_gb = 0.0
    try:
        for ln in pathlib.Path("/proc/meminfo").read_text().splitlines():
            if ln.startswith("MemTotal:"):
                ram_gb = round(int(ln.split()[1]) / (1024 * 1024), 1)
                break
    except Exception:
        pass

    vram_mb = 0
    gpu_name = "CPU / Integrated"
    nvidia_sleeping = False

    try:
        for dev in pathlib.Path("/sys/bus/pci/devices").glob("*"):
            try:
                vendor = (dev / "vendor").read_text().strip()
                cls = (dev / "class").read_text().strip()
                if vendor == "0x10de" and cls.startswith(("0x0300", "0x0302")):
                    rstat = (dev / "power/runtime_status").read_text().strip() if (dev / "power/runtime_status").is_file() else "active"
                    if rstat == "suspended":
                        nvidia_sleeping = True
            except Exception:
                pass
    except Exception:
        pass

    if shutil.which("nvidia-smi") and not nvidia_sleeping:
        try:
            r = subprocess.run(
                ["nvidia-smi", "--query-gpu=name,memory.total", "--format=csv,noheader,nounits"],
                capture_output=True, text=True, timeout=3,
            )
            if r.returncode == 0 and r.stdout.strip():
                parts = [p.strip() for p in r.stdout.strip().splitlines()[0].split(",")]
                if len(parts) >= 2:
                    try:
                        parsed_mb = int(float(parts[1]))
                        if parsed_mb > 0:
                            gpu_name = parts[0]
                            vram_mb = parsed_mb
                            try:
                                ap.USER_STATE_DIR.mkdir(parents=True, exist_ok=True)
                                (ap.USER_STATE_DIR / "gpu-vram-mb").write_text(str(vram_mb))
                            except Exception:
                                pass
                    except ValueError:
                        pass
        except Exception:
            pass
    elif nvidia_sleeping:
        gpu_name = "NVIDIA dGPU (D3cold)"
        cache = ap.USER_STATE_DIR / "gpu-vram-mb"
        if cache.is_file():
            try:
                vram_mb = int(cache.read_text().strip())
            except Exception:
                pass

    if vram_mb == 0 and not nvidia_sleeping:
        # Check AMD / Intel discrete VRAM via sysfs without waking external daemons
        try:
            for p in pathlib.Path("/sys/class/drm").glob("card*/device/mem_info_vram_total"):
                try:
                    mb = int(p.read_text().strip()) // (1024 * 1024)
                    if mb > vram_mb:
                        vram_mb = mb
                        gpu_name = "AMD / DRM GPU"
                except Exception:
                    pass
        except Exception:
            pass

    vram_gb = round(vram_mb / 1024.0, 1) if vram_mb > 0 else 0.0
    if vram_gb >= 20.0:
        tier = "high"
    elif vram_gb >= 7.0:
        tier = "mid"
    else:
        tier = "light"

    return {
        "ram_gb": ram_gb,
        "vram_gb": vram_gb,
        "gpu_name": gpu_name,
        "recommended_tier": tier,
    }


def _fit_badge(entry: dict[str, Any], hw: dict[str, Any]) -> str:
    vram = float(hw.get("vram_gb", 0.0))
    ram = float(hw.get("ram_gb", 0.0))
    need = float(entry["min_vram_gb"])
    tier = hw.get("recommended_tier", "light")
    if vram >= need and entry["tier"] == tier:
        return "RECOMMENDED"
    if vram >= need:
        return "FITS GPU"
    if vram <= 0.1 and ram >= entry["size_gb"] * 2.2 and entry["tier"] == "light":
        return "RECOMMENDED (CPU)"
    if vram <= 0.1 and ram >= entry["size_gb"] * 1.8:
        return "CPU ONLY"
    if vram > 0.1 and (vram + ram * 0.55) >= entry["size_gb"] * 1.35:
        return "HYBRID (GPU+RAM)"
    return "HEAVY"


def _ollama_tag_candidates(tag: str, aliases: list[str] | None = None) -> list[str]:
    out: list[str] = []
    for raw in [tag, *(aliases or [])]:
        t = (raw or "").strip()
        if not t:
            continue
        if t.endswith(":latest"):
            pair = [t, t[:-7]]
        elif ":" not in t:
            pair = [t, f"{t}:latest"]
        else:
            pair = [t]
        for c in pair:
            if c not in out:
                out.append(c)
    return out


def _match_route_ollama_model(route_spec: str, tag: str, aliases: list[str] | None = None) -> bool:
    if not route_spec or route_spec == "auto":
        return False
    prov, mdl = ap.parse_target_spec(route_spec)
    if prov not in (None, "ollama") or not mdl:
        return False
    return mdl in _ollama_tag_candidates(tag, aliases)


def build_model_catalog_report(cfg: dict[str, Any] | None = None) -> dict[str, Any]:
    cfg = cfg or ap.load_policy()
    hw = detect_local_hardware()
    is_local_mode = str(cfg.get("mode", "local")).lower() == "local"
    installed_ollama = {
        m.get("name", "")
        for m in ap.ollama_list_models(cfg.get("ollama_url", "http://127.0.0.1:11434"), exclude_cloud=is_local_mode)
        if m.get("name")
    }
    has_ollama = bool(shutil.which("ollama"))
    has_llama_server = bool(local_models.find_llama_server()[0])
    has_waypilot = bool(waypilot_bin())
    ucfg = ap.load_user_providers()
    routes = ucfg.get("routes", {})
    comp_route = str(routes.get("computer", "") or "")
    grd_route = str(routes.get("grounder", "") or "")

    pilot_info = local_models.find_pilot_model()
    vision_info = local_models.vision_status()

    items: list[dict[str, Any]] = []
    for raw in COMPUTER_MODEL_CATALOG:
        m = dict(raw)
        m["fit"] = _fit_badge(m, hw)
        if m["engine"] == "ollama":
            tag = m["pull"]
            aliases = m.get("aliases") or []
            cands = _ollama_tag_candidates(tag, aliases)
            m["installed"] = any(c in installed_ollama for c in cands)
            active_roles: list[str] = []
            if _match_route_ollama_model(comp_route, tag, aliases):
                active_roles.append("computer")
            if _match_route_ollama_model(grd_route, tag, aliases):
                active_roles.append("grounder")
            m["active_roles"] = active_roles
            m["active"] = bool(active_roles)
            m["install_cmd"] = f"ollama pull {tag}"
            m["hf_url"] = ""
        elif m["engine"] == "obuntu-local":
            m["installed"] = bool(pilot_info["ready"])
            m["active_roles"] = []
            m["active"] = False
            m["install_cmd"] = (
                " ".join(local_models.pilot_server_argv(info=pilot_info))
                if pilot_info["ready"]
                else "obuntu-model-fetch pilot --from-local ~/obuntu-models"
            )
            m["hf_url"] = ""
        elif m["engine"] == "obuntu-onnx":
            m["installed"] = bool(vision_info["ready"])
            m["active_roles"] = ["grounder"] if vision_info["ready"] else []
            m["active"] = bool(vision_info["ready"])
            m["install_cmd"] = "obuntu-model-fetch vision"
            m["hf_url"] = ""
        else:
            spec = f"{m['hf_repo']}:{m['quant']}"
            m["installed"] = False
            m["active_roles"] = []
            m["active"] = False
            m["install_cmd"] = f"llama-server -hf {spec} --host 127.0.0.1 --port 8080 --jinja"
            m["hf_url"] = f"https://huggingface.co/{m['hf_repo']}"
        items.append(m)

    return {
        "hardware": hw,
        "tools": {
            "ollama": has_ollama,
            "llama_server": has_llama_server,
            "waypilot_core": has_waypilot,
        },
        "routes": {
            "computer": comp_route or "auto",
            "grounder": grd_route or "auto",
        },
        "models": items,
    }


def lookup_catalog_model(query: str) -> dict[str, Any] | None:
    q = query.strip().lower()
    if not q:
        return None
    for m in COMPUTER_MODEL_CATALOG:
        keys = [
            m["id"].lower(),
            m.get("pull", "").lower(),
            m.get("hf_repo", "").lower(),
            *(a.lower() for a in (m.get("aliases") or [])),
        ]
        if q in keys:
            return dict(m)
    return None


def _apply_ollama_routes(tag: str, entry: dict[str, Any] | None) -> list[str]:
    ucfg = ap.load_user_providers()
    routes = ucfg.setdefault("routes", {})
    role = entry["role"] if entry else ("both" if ap.is_vision_model_name(tag) else "planner")
    is_vis = bool(entry["vision"]) if entry else ap.is_vision_model_name(tag)
    routed: list[str] = []
    if role in ("planner", "both"):
        routes["computer"] = f"ollama:{tag}"
        routed.append("computer")
    if is_vis:
        routes["grounder"] = f"ollama:{tag}"
        routes["vision"] = f"ollama:{tag}"
        routed.extend(["grounder", "vision"])
    ap.save_user_providers(ucfg)
    return routed


def use_installed_ollama(spec: str, cfg: dict[str, Any] | None = None) -> tuple[bool, str]:
    """Instantly activates an already-pulled Ollama model without re-running `ollama pull`."""
    raw = (spec or "").strip()
    if raw.lower().startswith("ollama:"):
        raw = raw[7:].strip()
    norm = raw[:-7] if raw.endswith(":latest") else raw
    entry = lookup_catalog_model(raw) or lookup_catalog_model(norm)
    if entry and entry["engine"] == "obuntu-local":
        return False, f"'{entry['id']}' is a local Obuntu GGUF+mmproj model — use `--serve {entry['id']}` or `obuntu-computer pilot-model status`."
    if entry and entry["engine"] == "obuntu-onnx":
        st = local_models.vision_status()
        if st["ready"]:
            return True, "Obuntu Screen Vision (detector + OCR ONNX) is installed and active automatically."
        return False, f"'{entry['id']}' is not ready yet ({st['hint']})."
    if entry and entry["engine"] != "ollama":
        return False, f"'{entry['id']}' is a HuggingFace GGUF model — use `--serve {entry['id']}`."

    tag = entry["pull"] if entry else raw
    if not tag or ".." in tag or not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._/:@-]{0,127}", tag):
        return False, f"Invalid Ollama model tag: {spec!r}"

    cfg = cfg or ap.load_policy()
    is_local_mode = str(cfg.get("mode", "local")).lower() == "local"
    if is_local_mode and (ap.is_ollama_cloud_tag(raw) or ap.is_ollama_cloud_tag(tag)):
        return False, f"Blocked Ollama cloud-proxied model '{raw or tag}' in mode=local (switch policy to hybrid to allow cloud)."

    installed = {
        m.get("name", "")
        for m in ap.ollama_list_models(cfg.get("ollama_url", "http://127.0.0.1:11434"), exclude_cloud=is_local_mode)
        if m.get("name")
    }
    aliases = (entry.get("aliases") or []) if entry else []
    if ":" in raw:
        cands = list(dict.fromkeys(_ollama_tag_candidates(raw) + _ollama_tag_candidates(tag, aliases)))
    else:
        cands = _ollama_tag_candidates(tag, aliases)
    matched = next((c for c in cands if c in installed), None)
    if not matched:
        hint = " (is the Ollama daemon running?)" if not installed else ""
        return False, f"Ollama model '{tag}' is not installed{hint}. Run `obuntu-computer models --pull {entry['id'] if entry else tag}` first."

    routed = _apply_ollama_routes(matched, entry)
    return True, f"Activated '{matched}' ({', '.join(routed)} -> ollama:{matched})"


def pull_and_route_ollama(spec: str, *, set_route: bool = True) -> tuple[bool, str]:
    """Pulls a verified Ollama model (catalog ID or raw Ollama tag) and wires computer/grounder routes."""
    if not shutil.which("ollama"):
        return False, "Ollama is not installed. Run `obuntu-install-item ollama --inline` first."

    raw = (spec or "").strip()
    if raw.lower().startswith("ollama:"):
        raw = raw[7:].strip()
    entry = lookup_catalog_model(raw)
    if entry and entry["engine"] in ("obuntu-local", "obuntu-onnx"):
        target = entry.get("fetch_target", entry["id"])
        source = "" if entry["engine"] == "obuntu-onnx" else " --from-local PATH"   # only the actor has no download yet
        return False, (
            f"'{entry['id']}' is a first-party local Obuntu model. "
            f"Install it with `obuntu-model-fetch {target}{source}`."
        )
    if entry and entry["engine"] != "ollama":
        return False, (
            f"'{entry['id']}' is a HuggingFace multimodal GGUF ({entry['hf_repo']}). "
            f"Run it with `obuntu-computer models --serve {entry['id']}` (llama-server auto-binds mmproj) "
            f"or load `{entry['hf_repo']}` in LM Studio."
        )

    tag = entry["pull"] if entry else raw
    if not tag or ".." in tag or not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._/:@-]{0,127}", tag):
        return False, f"Invalid Ollama model tag: {spec!r}"

    cfg = ap.load_policy()
    is_local_mode = str(cfg.get("mode", "local")).lower() == "local"
    if is_local_mode and ap.is_ollama_cloud_tag(tag):
        return False, f"Blocked pulling Ollama cloud-proxied model '{tag}' in mode=local (switch policy to hybrid to allow cloud)."

    print(f"Pulling Ollama model '{tag}'...", flush=True)
    r = subprocess.run(["ollama", "pull", tag])
    if r.returncode != 0:
        return False, f"`ollama pull {tag}` failed (exit {r.returncode})"

    if is_local_mode:
        info = ap.ollama_show_model(tag, cfg.get("ollama_url", "http://127.0.0.1:11434"))
        if info is not None and ap._ollama_info_is_remote(info):
            return False, f"Pulled '{tag}', but it is a remote/cloud-proxied model — refused to route in mode=local."

    if not set_route:
        return True, f"Pulled Ollama model '{tag}'."

    routed = _apply_ollama_routes(tag, entry)
    return True, f"Pulled '{tag}' and routed {', '.join(routed)} -> ollama:{tag}"


def serve_hf_gui_model(spec: str, *, port: int = 8080, dry_run: bool = False) -> tuple[bool, str]:
    """Launches a verified HuggingFace or local Obuntu Pilot GUI-agent GGUF (+ mmproj) via loopback llama-server."""
    entry = lookup_catalog_model(spec)
    if entry and entry["engine"] == "ollama":
        return False, f"'{entry['id']}' is a native Ollama model — use `obuntu-computer models --pull {entry['id']}`."
    if entry and entry["engine"] == "obuntu-onnx":
        return False, f"'{entry['id']}' runs in-process via ONNX Runtime (no server needed). Check `obuntu-computer vision status`."

    if not (1024 <= int(port) <= 65535):
        return False, f"Invalid loopback port: {port} (expected 1024..65535)"

    if entry and entry["engine"] == "obuntu-local":
        pinfo = local_models.find_pilot_model()
        if not pinfo["ready"]:
            return False, f"'{entry['id']}' is not installed yet. {pinfo['hint']}"
        cmd = local_models.pilot_server_argv(port=int(port), info=pinfo)
        label = entry["name"]
        hf_spec = ""
    elif entry:
        hf_spec = f"{entry['hf_repo']}:{entry['quant']}"
        label = entry["name"]
        cmd = [
            "llama-server",
            "-hf", hf_spec,
            "--host", "127.0.0.1",
            "--port", str(int(port)),
            "--jinja",
        ]
    else:
        raw = spec.strip()
        if (
            not raw
            or ".." in raw
            or not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,63}/[A-Za-z0-9][A-Za-z0-9._-]{0,127}(?::[A-Za-z0-9._-]{1,32})?", raw)
        ):
            return False, f"Unknown HuggingFace GGUF model '{spec}'. Pass a catalog ID (e.g. obuntu-pilot, gui-owl-1.5-8b, fara-7b, ui-tars-1.5-7b) or org/repo:Q4_K_M."
        hf_spec = raw
        label = raw
        cmd = [
            "llama-server",
            "-hf", hf_spec,
            "--host", "127.0.0.1",
            "--port", str(int(port)),
            "--jinja",
        ]

    if dry_run:
        return True, f"[dry-run] {' '.join(cmd)}"

    llama_bin, llama_env = local_models.find_llama_server()
    if not llama_bin:
        if not hf_spec:
            return False, (
                f"`llama-server` (llama.cpp) is not installed on PATH (your existing AI routes were left untouched).\n"
                f"Once llama.cpp is installed, run:\n  {' '.join(cmd)}"
            )
        return False, (
            f"`llama-server` (llama.cpp) is not installed on PATH (your existing AI routes were left untouched).\n"
            f"Options for {label}:\n"
            f"  1. Once llama.cpp is installed, run:\n     {' '.join(cmd)}\n"
            f"  2. Or download `{hf_spec.split(':')[0]}` in LM Studio (port 1234) and run:\n"
            f"     obuntu-ai connect local-openai --url http://127.0.0.1:1234/v1\n"
            f"  3. Or pull a native 1-click Ollama model right now:\n"
            f"     obuntu-computer models --pull qwen3-vl-8b"
        )
    if cmd and cmd[0] == "llama-server":
        cmd[0] = llama_bin
    if "--image-min-tokens" not in cmd and "--mmproj" in cmd:
        cmd.extend(["--image-min-tokens", "1024", "--parallel", "1"])

    # Configure local-openai provider to point at our loopback llama-server
    ucfg = ap.load_user_providers()
    pcfg = ucfg.setdefault("providers", {}).setdefault("local-openai", {})
    pcfg["base_url"] = f"http://127.0.0.1:{int(port)}/v1"
    pcfg["model"] = "default"
    pcfg["enabled"] = True
    routes = ucfg.setdefault("routes", {})
    routes["computer"] = "local-openai"
    routes["grounder"] = "local-openai"
    routes["vision"] = "local-openai"
    ap.save_user_providers(ucfg)

    print(f"Starting loopback llama-server for {label} ({llama_bin})...", flush=True)
    print(f"Routed computer + grounder + vision -> local-openai (http://127.0.0.1:{int(port)}/v1)", flush=True)
    print("Press Ctrl+C to stop the server.\n", flush=True)
    try:
        run_env = dict(os.environ)
        run_env.update(llama_env)
        code, engine = pilot_engine.run_server(cmd, run_env)
        return (code == 0), f"{engine} exited with code {code}"
    except KeyboardInterrupt:
        print()
        return True, "Stopped llama-server."


def print_catalog_table(report: dict[str, Any]) -> None:
    hw = report["hardware"]
    tools = report["tools"]
    print("=== Obuntu Open-Source Computer-Use & GUI-Grounding Models ===")
    print(
        f"Hardware: {hw['gpu_name']} ({hw['vram_gb']} GiB VRAM) | {hw['ram_gb']} GiB RAM "
        f"| Best tier: {hw['recommended_tier'].upper()}"
    )
    print(
        f"Runtimes: Ollama={'installed' if tools['ollama'] else 'not installed'} | "
        f"llama-server={'installed' if tools['llama_server'] else 'optional (for HF GUI GGUFs)'}\n"
    )

    obuntu_models = [m for m in report["models"] if m["engine"] in ("obuntu-local", "obuntu-onnx")]
    ollama_models = [m for m in report["models"] if m["engine"] == "ollama"]
    hf_models = [m for m in report["models"] if m["engine"] == "hf-gguf"]

    if obuntu_models:
        print("── First-Party On-Device Obuntu Models (100% local, zero cloud) ──")
        for idx, m in enumerate(obuntu_models, 1):
            badge = " [ACTIVE]" if m.get("active") else (" [INSTALLED]" if m["installed"] else "")
            sz = f"<{max(1, round(m['size_gb'] * 1024))} MB" if m["size_gb"] < 0.1 else f"{m['size_gb']:4.1f} GB"
            kind = "GGUF+mmproj" if m["engine"] == "obuntu-local" else "ONNX CPU"
            print(f"  {idx:2d}. {m['id']:17s} | {kind:20s} | {sz:>7s} | {m['license']:11s} | {m['fit']:17s}{badge}")
            print(f"      {m['name']} — {m['recommended_for']}")
        print()

    print("── 1-Click Native Ollama Models (auto-configures computer & grounder routes) ──")
    base_ollama = len(obuntu_models)
    for offset, m in enumerate(ollama_models, 1):
        idx = base_ollama + offset
        badge = " [ACTIVE]" if m.get("active") else (" [INSTALLED]" if m["installed"] else "")
        vis = "vision+GUI" if m["vision"] else "text/AT-SPI"
        print(
            f"  {idx:2d}. {m['id']:17s} | {m['pull']:20s} | {m['size_gb']:4.1f} GB | "
            f"{vis:11s} | {m['fit']:17s}{badge}"
        )
        print(f"      {m['name']} — {m['recommended_for']}")

    print("\n── HuggingFace Specialized GUI-Agent GGUFs (verified Q4_K_M + mmproj; llama-server -hf / LM Studio) ──")
    base = len(obuntu_models) + len(ollama_models)
    for offset, m in enumerate(hf_models, 1):
        idx = base + offset
        print(
            f"  {idx:2d}. {m['id']:17s} | {m['hf_repo']}:{m['quant']} ({m['size_gb']:.1f} GB) | {m['fit']}"
        )
        print(f"      {m['name']} ({m['license']}) — {m['recommended_for']}")

    print("\nQuick actions:")
    print("  Interactive picker:         obuntu-computer models --pick")
    print("  Activate installed model:   obuntu-computer models --use qwen3-8b")
    print("  1-click Ollama install:     obuntu-computer models --pull qwen3-vl-8b   (or qwen3-vl-4b / qwen3-4b)")
    print("  Serve HF GUI specialist:    obuntu-computer models --serve gui-owl-1.5-8b   (or fara-7b / ui-tars-1.5-7b)")
    print("  Benchmark installed models: obuntu-computer bench --apply")


def _gui_pick_model(report: dict[str, Any]) -> str | None:
    """Pick a model in a native Obuntu form when there is no terminal.

    Returns the chosen model id, "" if cancelled, or None to fall back to the
    terminal prompt (stdin is a tty, or no Obuntu shell is running)."""
    import json as _json
    import os as _os
    if sys.stdin.isatty() or not _os.environ.get("WAYLAND_DISPLAY") or not shutil.which("obuntu-form"):
        return None
    hw = report["hardware"]
    opts = []
    for m in report["models"]:
        tag = " (in use)" if m.get("active") else (" (installed)" if m.get("installed") else "")
        if m["engine"] == "ollama":
            kind = "Ollama, 1-click"
        elif m["engine"] == "obuntu-local":
            kind = "Obuntu local GGUF+mmproj"
        elif m["engine"] == "obuntu-onnx":
            kind = "Obuntu local ONNX (<15 MB)"
        else:
            kind = "Hugging Face GUI model"
        sz = f"{max(1, round(m['size_gb'] * 1024))} MB" if m["size_gb"] < 0.1 else f"{m['size_gb']:.1f} GB"
        opts.append({
            "value": m["id"],
            "label": f"{m['name']}{tag}",
            "hint": f"{sz} · {kind} · {m['fit']} · {m['recommended_for']}",
        })
    default = next((m["id"] for m in report["models"] if m.get("active")), opts[0]["value"] if opts else "")
    spec = {
        "title": "Computer-use models",
        "icon": "󰚩",
        "text": (f"Your machine: {hw['gpu_name']} ({hw['vram_gb']} GiB graphics memory), "
                 f"{hw['ram_gb']} GiB RAM. Pick a model to download and use for computer control."),
        "ok": "Download & use",
        "fields": [{"id": "model", "type": "choice", "options": opts, "value": default}],
    }
    r = subprocess.run(["obuntu-form", "--get", "model", _json.dumps(spec)], capture_output=True, text=True)
    if r.returncode == 2:
        return None
    if r.returncode != 0:
        return ""
    return r.stdout.strip()


def interactive_pick_model(cfg: dict[str, Any] | None = None) -> int:
    report = build_model_catalog_report(cfg)
    models = report["models"]
    choice = _gui_pick_model(report)
    if choice is None:
        print_catalog_table(report)
        print()
        try:
            choice = input(f"Enter model number (1-{len(models)}) or ID to install/configure [Enter to cancel]: ").strip()
        except (EOFError, KeyboardInterrupt):
            print()
            return 0
    if not choice:
        return 0

    selected: dict[str, Any] | None = None
    if choice.isdigit():
        idx = int(choice)
        if 1 <= idx <= len(models):
            selected = models[idx - 1]
    if selected is None:
        selected = lookup_catalog_model(choice)
    if selected is None:
        print(f"Unknown selection '{choice}'.", file=sys.stderr)
        return 1

    if selected["engine"] == "ollama":
        ok, msg = pull_and_route_ollama(selected["id"])
        print(msg)
        if ok:
            print("Test it now: obuntu-computer bench --apply")
        return 0 if ok else 1

    if selected["engine"] == "obuntu-onnx":
        ok, msg = use_installed_ollama(selected["id"], cfg)
        print(msg)
        return 0 if ok else 1

    if selected["engine"] == "obuntu-local":
        ok, msg = serve_hf_gui_model(selected["id"], port=8099)
        print(msg)
        return 0 if ok else 1

    ok, msg = serve_hf_gui_model(selected["id"])
    print(msg)
    return 0 if ok else 1
