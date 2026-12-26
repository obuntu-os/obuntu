"""First-party on-device Obuntu computer-use models: Screen Vision (detector + OCR ONNX)
and Obuntu Pilot (obuntu-actor GGUF + mmproj vision projector & optional obuntu-s2 planner).

Everything here runs 100% locally on this machine:
  - Screen Vision runs in-process on CPU via ONNX Runtime (<15 MB total weights).
  - Obuntu Pilot serves via llama.cpp `llama-server` strictly bound to loopback `127.0.0.1`
    (never `0.0.0.0`).
"""
from __future__ import annotations

import os
import pathlib
import re
import shutil
import subprocess
import time
from typing import Any

from . import UIElement, screen_det, screen_ocr

LOOPBACK_HOST = "127.0.0.1"


def _runtime_readiness() -> dict[str, bool]:
    has_ort = False
    has_np = False
    has_pil = False
    try:
        import onnxruntime  # type: ignore  # noqa: F401
        has_ort = True
    except Exception:  # noqa: BLE001
        pass
    try:
        import numpy  # noqa: F401
        has_np = True
    except Exception:  # noqa: BLE001
        pass
    try:
        from PIL import Image  # type: ignore  # noqa: F401
        has_pil = True
    except Exception:  # noqa: BLE001
        pass
    return {
        "onnxruntime": has_ort,
        "numpy": has_np,
        "pil": has_pil,
        "ready": bool(has_ort and has_np and has_pil),
    }


def vision_status() -> dict[str, Any]:
    """Report detector & OCR ONNX availability, paths, onnxruntime/numpy/PIL readiness, and overall ready bool."""
    rt = _runtime_readiness()
    det_path = screen_det.find_model()
    det_card = det_path.with_suffix(".json") if det_path and det_path.with_suffix(".json").is_file() else None
    det_enabled = not screen_det.disabled()
    det_ready = bool(det_path and rt["ready"] and det_enabled and not screen_det._failed)

    ocr_path = screen_ocr.find_model()
    ocr_card = ocr_path.with_suffix(".json") if ocr_path and ocr_path.with_suffix(".json").is_file() else None
    ocr_enabled = not screen_ocr.disabled()
    ocr_ready = bool(ocr_path and ocr_card and rt["ready"] and ocr_enabled and not screen_ocr._failed)

    ready = bool(det_ready and ocr_ready)
    hints: list[str] = []
    if not det_enabled:
        hints.append("Screen detector disabled via OBUNTU_SCREEN_DET")
    elif not det_path:
        hints.append(f"Detector model {screen_det.MODEL_NAME} not installed (run: obuntu-model-fetch vision)")
    elif screen_det._failed:
        hints.append(f"Detector error: {screen_det._failed}")

    if not ocr_enabled:
        hints.append("Screen OCR disabled via OBUNTU_SCREEN_OCR")
    elif not ocr_path:
        hints.append(f"OCR model {screen_ocr.MODEL_NAME} not installed (run: obuntu-model-fetch vision)")
    elif not ocr_card:
        hints.append(f"OCR metadata card {ocr_path.with_suffix('.json').name} missing")
    elif screen_ocr._failed:
        hints.append(f"OCR error: {screen_ocr._failed}")

    if not rt["ready"]:
        missing_pkgs = [pkg for pkg, ok in (("python3-onnxruntime", rt["onnxruntime"]),
                                            ("python3-numpy", rt["numpy"]),
                                            ("python3-pil", rt["pil"])) if not ok]
        hints.append(f"Missing Python runtime packages: {', '.join(missing_pkgs)}")

    return {
        "ready": ready,
        "detector": {
            "enabled": det_enabled,
            "available": bool(det_path),
            "path": str(det_path) if det_path else "",
            "card": str(det_card) if det_card else "",
            "ready": det_ready,
            "error": screen_det._failed,
        },
        "ocr": {
            "enabled": ocr_enabled,
            "available": bool(ocr_path),
            "path": str(ocr_path) if ocr_path else "",
            "card": str(ocr_card) if ocr_card else "",
            "ready": ocr_ready,
            "error": screen_ocr._failed,
        },
        "onnxruntime": rt["onnxruntime"],
        "numpy": rt["numpy"],
        "pil": rt["pil"],
        "runtime": rt,
        "hint": "; ".join(hints),
    }


def _summarize_elements(elements: list[dict[str, Any]]) -> str:
    if not elements:
        return "No UI elements detected."
    controls = [e for e in elements if e.get("clickable") or e.get("editable")]
    static = [e for e in elements if not (e.get("clickable") or e.get("editable"))]
    parts: list[str] = []
    for e in elements[:8]:
        role = str(e.get("role") or "element")
        name = str(e.get("name") or "").strip()
        if name and not (name.startswith("(") and name.endswith(")")):
            parts.append(f"{role} '{name}'")
        else:
            parts.append(role)
    tail = f" (+{len(elements) - 8} more)" if len(elements) > 8 else ""
    return (
        f"{len(elements)} element(s) ({len(controls)} interactive, {len(static)} text/static): "
        f"{', '.join(parts)}{tail}"
    )


def vision_analyze(image_path: str) -> dict[str, Any]:
    """Run screen_det.detect_image() (which invokes screen_ocr) on a screenshot and return structured JSON."""
    p = pathlib.Path(image_path).expanduser() if image_path else None
    if p is None or not p.is_file():
        st = vision_status()
        return {
            "ok": False,
            "ready": st["ready"],
            "error": f"Screenshot file not found: {image_path or '(empty)'}",
            "elements": [],
            "summary": "",
        }

    t0 = time.monotonic()
    raw_els: list[UIElement] = screen_det.detect_image(str(p))
    elapsed_ms = round((time.monotonic() - t0) * 1000)

    if not raw_els:
        st = vision_status()
        if not st["detector"]["ready"]:
            err = st["hint"] or f"Detector model {screen_det.MODEL_NAME} or ONNX Runtime is not ready."
            return {
                "ok": False,
                "ready": False,
                "error": err,
                "ms": elapsed_ms,
                "elements": [],
                "summary": "",
            }
        return {
            "ok": True,
            "ready": st["ready"],
            "error": "",
            "ms": elapsed_ms,
            "elements": [],
            "summary": "No UI elements detected.",
        }

    items: list[dict[str, Any]] = []
    for e in raw_els:
        items.append({
            "id": e.id,
            "role": e.role,
            "name": e.name,
            "bbox": [e.rect.x, e.rect.y, e.rect.x + e.rect.w, e.rect.y + e.rect.h],
            "score": round(float(e.score), 3),
            "clickable": bool(e.clickable),
            "editable": bool(e.editable),
        })

    st = vision_status()
    return {
        "ok": True,
        "ready": bool(st["ready"] or items),
        "error": "",
        "ms": elapsed_ms,
        "elements": items,
        "summary": _summarize_elements(items),
    }


def find_llama_server() -> tuple[str, dict[str, str]]:
    """Locate `llama-server` (including Obuntu's CUDA engine & Ollama's bundled binary) + env overrides."""
    home = pathlib.Path.home()
    xdg = os.environ.get("XDG_DATA_HOME", "").strip()
    data_root = pathlib.Path(xdg).expanduser() if xdg else (home / ".local/share")
    env_override = os.environ.get("OBUNTU_LLAMA_SERVER", "").strip()

    candidates: list[tuple[pathlib.Path, str]] = []
    if env_override:
        p = pathlib.Path(env_override).expanduser()
        candidates.append((p, str(p.parent)))
    cuda_engine = data_root / "obuntu/llm-engines/llama-cuda/llama-server"
    candidates.append((cuda_engine, str(cuda_engine.parent)))
    which = shutil.which("llama-server")
    if which:
        candidates.append((pathlib.Path(which), ""))
    candidates.extend([
        (pathlib.Path("/usr/local/lib/ollama/llama-server"), "/usr/local/lib/ollama:/usr/local/lib/ollama/cuda_v12"),
        (pathlib.Path("/usr/lib/ollama/llama-server"), "/usr/lib/ollama:/usr/lib/ollama/cuda_v12"),
        (pathlib.Path("/opt/llama.cpp/bin/llama-server"), "/opt/llama.cpp/bin"),
    ])

    for path, ld_dir in candidates:
        if path.is_file() and os.access(path, os.X_OK):
            extra_env: dict[str, str] = {}
            if ld_dir:
                prev = os.environ.get("LD_LIBRARY_PATH", "")
                extra_env["LD_LIBRARY_PATH"] = f"{ld_dir}:{prev}" if prev else ld_dir
            return str(path), extra_env
    return "", {}


_GIB = 1024 ** 3


def _probe_vram_gb() -> float:
    """Total VRAM of the largest NVIDIA GPU in GiB (0.0 when none or nvidia-smi is missing)."""
    smi = shutil.which("nvidia-smi")
    if not smi:
        return 0.0
    try:
        out = subprocess.run(
            [smi, "--query-gpu=memory.total", "--format=csv,noheader,nounits"],
            capture_output=True, text=True, timeout=5, check=False,
        ).stdout
        vals = [float(x) for x in out.split() if x.strip().replace(".", "", 1).isdigit()]
        return round(max(vals) / 1024.0, 1) if vals else 0.0
    except (OSError, subprocess.SubprocessError, ValueError):
        return 0.0


def _probe_ram_gb() -> float:
    try:
        for line in pathlib.Path("/proc/meminfo").read_text().splitlines():
            if line.startswith("MemTotal:"):
                return round(int(line.split()[1]) * 1024 / _GIB, 1)
    except (OSError, ValueError, IndexError):
        pass
    return 0.0


PILOT_TIERS = ("gpu", "small-gpu", "cpu")


def pilot_profile(*, vram_gb: float | None = None, ram_gb: float | None = None,
                  cpus: int | None = None) -> dict[str, Any]:
    """Pick llama-server settings for the local pilot that fit this machine.

    Most of a pilot step is prefilling the screenshot's image tokens, so smaller machines get the
    2B actor, fewer image tokens, and all of their CPU threads instead of the 4B defaults.
    `OBUNTU_PILOT_TIER` (gpu | small-gpu | cpu) overrides the probe.
    """
    vram = _probe_vram_gb() if vram_gb is None else float(vram_gb)
    ram = _probe_ram_gb() if ram_gb is None else float(ram_gb)
    if cpus is None:
        try:
            cpus = len(os.sched_getaffinity(0))
        except (AttributeError, OSError):
            cpus = os.cpu_count() or 4
    forced = os.environ.get("OBUNTU_PILOT_TIER", "").strip().lower()
    if forced in PILOT_TIERS:
        tier = forced
    elif vram >= 6.0:
        tier = "gpu"
    elif vram >= 3.0:
        tier = "small-gpu"
    else:
        tier = "cpu"
    if tier == "gpu":
        prof = {"prefer_pro": True, "gpu_layers": 99, "image_min_tokens": 1024, "image_max_tokens": 2116,
                "threads": 4, "flash_attn": True}
    elif tier == "small-gpu":
        prof = {"prefer_pro": False, "gpu_layers": 99, "image_min_tokens": 512, "image_max_tokens": 1024,
                "threads": 4, "flash_attn": True}
    else:
        # CPU prefill is ~20-50x slower than GPU: keep the picture small and use the cores.
        prof = {"prefer_pro": False, "gpu_layers": 0, "image_min_tokens": 256, "image_max_tokens": 768,
                "threads": max(2, min(int(cpus), 16)), "flash_attn": False}
    prof.update({"tier": tier, "vram_gb": vram, "ram_gb": ram, "cpus": int(cpus)})
    min_tok_env = (os.environ.get("OBUNTU_PILOT_IMAGE_MIN_TOKENS") or "").strip()
    if min_tok_env:
        try:
            prof["image_min_tokens"] = max(64, min(int(prof["image_max_tokens"]), int(min_tok_env)))
        except ValueError:
            pass
    return prof


def _actor_quant_rank(path: pathlib.Path, *, prefer_pro: bool = True) -> tuple[int, int, str]:
    low = path.name.lower()
    # Prefer obuntu-actor-pro (4B MIT) on machines that can run it, else the 2B obuntu-actor
    is_pro = "actor-pro" in low
    tier = 0 if is_pro == prefer_pro else 1
    for idx, q in enumerate(("q8_0", "q6_k", "q5_k_m", "q4_k_m", "iq4_xs", "q4_0")):
        if q in low:
            return (tier, idx, path.name)
    if "f16" in low or "bf16" in low:
        return (tier, 99, path.name)
    return (tier, 50, path.name)


def _pick_actor_in_dir(directory: pathlib.Path, *, allow_any_gguf: bool = False,
                      prefer_pro: bool = True) -> pathlib.Path | None:
    if not directory.is_dir():
        return None
    cands = [
        p for p in directory.glob("obuntu-actor*.gguf")
        if p.is_file() and "mmproj" not in p.name.lower()
    ]
    if not cands and allow_any_gguf:
        cands = [
            p for p in directory.glob("*.gguf")
            if p.is_file() and "mmproj" not in p.name.lower() and not p.name.lower().startswith("obuntu-s2")
        ]
    if not cands:
        return None
    return sorted(cands, key=lambda c: _actor_quant_rank(c, prefer_pro=prefer_pro))[0]


_QUANT_SUFFIX_RE = re.compile(r"[-_.](?:i?q\d[\w]*|f16|bf16|f32)$", re.IGNORECASE)


def _model_family(name: str) -> str:
    """`obuntu-actor-pro-IQ4_XS.gguf` -> `obuntu-actor-pro`; `obuntu-actor-pro-mmproj-q8_0.gguf` -> `obuntu-actor-pro`."""
    stem = name.lower()
    if stem.endswith(".gguf"):
        stem = stem[: -len(".gguf")]
    if "mmproj" in stem:
        stem = stem.split("mmproj", 1)[0]
    else:
        stem = _QUANT_SUFFIX_RE.sub("", stem)
    return stem.rstrip("-_.")


def _pick_mmproj_in_dir(directory: pathlib.Path, actor: pathlib.Path | None = None) -> pathlib.Path | None:
    """Pick the vision projector that belongs to `actor`.

    A projector from another model family (e.g. the 2B `obuntu-actor-mmproj` next to the
    4B `obuntu-actor-pro` weights) has a different embedding width and makes llama-server
    refuse to start, so family-tagged projectors for other models are never paired.
    """
    if not directory.is_dir():
        return None
    cands = [p for p in directory.glob("*mmproj*.gguf") if p.is_file()]
    if not cands:
        return None
    if actor is not None:
        family = _model_family(actor.name)
        same = [p for p in cands if _model_family(p.name) == family]
        if same:
            return sorted(same, key=lambda p: p.name)[0]
        # Only untagged projectors (e.g. `mmproj-q8_0.gguf`) may be paired with an unknown family.
        untagged = [p for p in cands if not _model_family(p.name)]
        return sorted(untagged, key=lambda p: p.name)[0] if untagged else None
    return sorted(cands, key=lambda p: (0 if p.name.lower().startswith("obuntu-actor") else 1, p.name))[0]


def _pick_s2_in_dir(directory: pathlib.Path) -> pathlib.Path | None:
    if not directory.is_dir():
        return None
    cands = [p for p in directory.glob("obuntu-s2*.gguf") if p.is_file() and "mmproj" not in p.name.lower()]
    if not cands:
        return None
    return sorted(cands, key=_actor_quant_rank)[0]


def _pilot_search_roots() -> list[tuple[str, pathlib.Path]]:
    home = pathlib.Path.home()
    sys_dir = pathlib.Path(os.environ.get("OBUNTU_SYSTEM_MODELS_DIR", "/usr/share/obuntu/models"))
    roots: list[tuple[str, pathlib.Path]] = []

    xdg = os.environ.get("XDG_DATA_HOME", "").strip()
    if xdg:
        xdg_models = pathlib.Path(xdg).expanduser() / "obuntu/models"
        roots.append(("user", xdg_models / "pilot"))
        roots.append(("user", xdg_models / "actor-pro"))
        roots.append(("user", xdg_models / "actor"))

    home_models = home / ".local/share/obuntu/models"
    for p in (home_models / "pilot", home_models / "actor-pro", home_models / "actor"):
        if all(existing != p for _, existing in roots):
            roots.append(("user", p))

    for p in (sys_dir / "pilot", sys_dir / "actor-pro", sys_dir / "actor"):
        if all(existing != p for _, existing in roots):
            roots.append(("system", p))

    for rel in (home / "obuntu-models/release/obuntu-actor-pro", home / "obuntu-models/release/obuntu-actor"):
        if all(existing != rel for _, existing in roots):
            roots.append(("release", rel))
    return roots


def _s2_search_dirs(env_pilot: pathlib.Path | None) -> list[pathlib.Path]:
    home = pathlib.Path.home()
    sys_dir = pathlib.Path(os.environ.get("OBUNTU_SYSTEM_MODELS_DIR", "/usr/share/obuntu/models"))
    dirs: list[pathlib.Path] = []

    if env_pilot is not None:
        d = env_pilot if env_pilot.is_dir() else env_pilot.parent
        dirs.append(d)

    xdg = os.environ.get("XDG_DATA_HOME", "").strip()
    if xdg:
        xdg_models = pathlib.Path(xdg).expanduser() / "obuntu/models"
        dirs.extend([xdg_models / "pilot", xdg_models / "s2"])

    home_models = home / ".local/share/obuntu/models"
    dirs.extend([
        home_models / "pilot",
        home_models / "s2",
        sys_dir / "pilot",
        sys_dir / "s2",
        home / "obuntu-models/release/obuntu-s2",
    ])
    deduped: list[pathlib.Path] = []
    for d in dirs:
        if d not in deduped:
            deduped.append(d)
    return deduped


def find_pilot_model(*, prefer_pro: bool | None = None) -> dict[str, Any]:
    """Discover installed local obuntu-actor GGUF + mmproj and optional obuntu-s2 planner GGUF.

    `prefer_pro` picks the 4B actor-pro over the 2B actor when both are installed; by default it
    follows `pilot_profile()` for this machine.
    """
    if prefer_pro is None:
        prefer_pro = bool(pilot_profile()["prefer_pro"])
    actor_path: pathlib.Path | None = None
    mmproj_path: pathlib.Path | None = None
    partial_actor: pathlib.Path | None = None
    partial_mmproj: pathlib.Path | None = None
    partial_source = ""
    source = ""

    env_raw = os.environ.get("OBUNTU_PILOT_MODEL", "").strip()
    env_mmproj_raw = os.environ.get("OBUNTU_PILOT_MMPROJ", "").strip()
    env_pilot = pathlib.Path(env_raw).expanduser() if env_raw else None
    explicit_mmproj = pathlib.Path(env_mmproj_raw).expanduser() if env_mmproj_raw else None
    if explicit_mmproj is not None and not explicit_mmproj.is_file():
        explicit_mmproj = None

    if env_pilot is not None:
        if env_pilot.is_file():
            mm = explicit_mmproj or _pick_mmproj_in_dir(env_pilot.parent, env_pilot)
            if mm is not None:
                actor_path, mmproj_path, source = env_pilot, mm, "env"
            else:
                partial_actor, partial_source = env_pilot, "env"
        elif env_pilot.is_dir():
            ac = _pick_actor_in_dir(env_pilot, allow_any_gguf=True, prefer_pro=prefer_pro)
            mm = explicit_mmproj or _pick_mmproj_in_dir(env_pilot, ac)
            if ac is not None and mm is not None:
                actor_path, mmproj_path, source = ac, mm, "env"
            else:
                partial_actor = partial_actor or ac
                partial_mmproj = partial_mmproj or mm
                if ac or mm:
                    partial_source = "env"

    if actor_path is None or mmproj_path is None:
        for src_label, root_dir in _pilot_search_roots():
            ac = _pick_actor_in_dir(root_dir, prefer_pro=prefer_pro)
            mm = explicit_mmproj or _pick_mmproj_in_dir(root_dir, ac)
            if ac is not None and mm is not None:
                actor_path, mmproj_path, source = ac, mm, src_label
                break
            if ac is not None and partial_actor is None:
                partial_actor = ac
                partial_source = partial_source or src_label
            if mm is not None and partial_mmproj is None:
                partial_mmproj = mm
                partial_source = partial_source or src_label

    if actor_path is None and partial_actor is not None:
        actor_path = partial_actor
        source = source or partial_source
    if mmproj_path is None and partial_mmproj is not None:
        mmproj_path = partial_mmproj
        source = source or partial_source

    s2_path: pathlib.Path | None = None
    env_s2_raw = os.environ.get("OBUNTU_S2_MODEL", "").strip()
    if env_s2_raw:
        p_s2 = pathlib.Path(env_s2_raw).expanduser()
        if p_s2.is_file():
            s2_path = p_s2
        elif p_s2.is_dir():
            s2_path = _pick_s2_in_dir(p_s2)
    if s2_path is None:
        for d in _s2_search_dirs(env_pilot):
            s2_path = _pick_s2_in_dir(d)
            if s2_path is not None:
                break

    ready = bool(actor_path and mmproj_path)
    if ready:
        hint = ""
    elif actor_path and not mmproj_path:
        hint = f"Found {actor_path.name}, but vision projector (*mmproj*.gguf) is missing."
    elif mmproj_path and not actor_path:
        hint = f"Found {mmproj_path.name}, but language weights (obuntu-actor*.gguf) are missing."
    else:
        hint = "Obuntu Pilot model not installed (run: obuntu-model-fetch pilot --from-local PATH)"

    return {
        "ready": ready,
        "actor_gguf": str(actor_path) if actor_path else "",
        "mmproj_gguf": str(mmproj_path) if mmproj_path else "",
        "s2_gguf": str(s2_path) if s2_path else "",
        "model": str(actor_path) if actor_path else "",
        "mmproj": str(mmproj_path) if mmproj_path else "",
        "planner": str(s2_path) if s2_path else "",
        "source": source,
        "llama_server": find_llama_server()[0],
        "hint": hint,
    }


def pilot_server_argv(port: int = 8099, threads: int | None = None, *, info: dict[str, Any] | None = None,
                      profile: dict[str, Any] | None = None) -> list[str]:
    """Return loopback-only (--host 127.0.0.1) llama-server command for discovered obuntu-pilot GGUF + --mmproj.

    Flags follow `pilot_profile()` (GPU layers, image-token budget, threads) unless `profile` is given;
    an explicit `threads` wins over the profile.
    """
    p = int(port)
    if not (1024 <= p <= 65535):
        raise ValueError(f"Invalid loopback port {port} (expected 1024..65535)")
    prof = profile if profile is not None else pilot_profile()
    t = int(threads) if threads is not None else int(prof["threads"])
    if t < 1:
        raise ValueError(f"Invalid thread count {threads} (expected >= 1)")

    resolved = info if info is not None else find_pilot_model(prefer_pro=bool(prof["prefer_pro"]))
    actor = str(resolved.get("actor_gguf") or resolved.get("model") or "").strip()
    mmproj = str(resolved.get("mmproj_gguf") or resolved.get("mmproj") or "").strip()
    if not resolved.get("ready") or not actor or not mmproj:
        raise FileNotFoundError(
            str(resolved.get("hint") or "Obuntu Pilot model (obuntu-actor GGUF + mmproj) is not installed.")
        )

    argv = [
        "llama-server",
        "-m", actor,
        "--mmproj", mmproj,
        "--host", LOOPBACK_HOST,
        "--port", str(p),
        "--threads", str(t),
        "--ctx-size", "4096",
        "--parallel", "1",
        "--n-gpu-layers", str(int(prof["gpu_layers"])),
        "--image-min-tokens", str(int(prof["image_min_tokens"])),
        "--image-max-tokens", str(int(prof["image_max_tokens"])),
        "--jinja",
    ]
    if prof.get("flash_attn"):
        # Quantised KV only pays off (and is only supported for V) with flash attention.
        argv += ["--flash-attn", "on", "--cache-type-k", "q8_0", "--cache-type-v", "q8_0"]
    return argv
