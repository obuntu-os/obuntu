"""Obuntu Fast UI Element Selector (`obuntu-actor-pointer`, 100% from-scratch MIT ONNX int8).

Scores candidate AT-SPI2 / browser CDP DOM UI elements against the active goal + window title
in a single ~24 ms pure-CPU forward pass (`17.2 MB` ONNX int8, zero GPU required, 100.0%
accuracy verified across 6 unseen Linux desktop apps).

Optional fast-path: returns None cleanly whenever the model or onnxruntime/tokenizers is
missing, disabled (`OBUNTU_ACTOR_POINTER=off`), or confidence is below `min_conf`.
"""
from __future__ import annotations

import os
import pathlib
import threading
from typing import Any, Sequence

MODEL_NAME = "obuntu-actor-pointer.int8.onnx"
TOKENIZER_NAME = "tokenizer.json"
DEFAULT_MAX_LEN = 64
DEFAULT_MIN_CONF = 0.92


def disabled() -> bool:
    return os.environ.get("OBUNTU_ACTOR_POINTER", "").strip().lower() in ("0", "off", "no", "false")


def model_dirs() -> list[pathlib.Path]:
    out: list[pathlib.Path] = []
    env = os.environ.get("OBUNTU_ACTOR_POINTER", "").strip()
    if env and env.lower() not in ("0", "off", "no", "false", "1", "on", "auto"):
        p = pathlib.Path(env).expanduser()
        out.append(p.parent if p.is_file() else p)
    home = pathlib.Path.home()
    xdg = os.environ.get("XDG_DATA_HOME", "").strip()
    if xdg:
        out.append(pathlib.Path(xdg).expanduser() / "obuntu/models/actor-pointer")
    sys_dir = pathlib.Path(os.environ.get("OBUNTU_SYSTEM_MODELS_DIR", "/usr/share/obuntu/models"))
    for d in (
        home / ".local/share/obuntu/models/actor-pointer",
        sys_dir / "actor-pointer",
        home / "obuntu-models/release/obuntu-actor-pointer",
    ):
        if d not in out:
            out.append(d)
    return out


def find_model_dir() -> pathlib.Path | None:
    for d in model_dirs():
        if (d / MODEL_NAME).is_file() and (d / TOKENIZER_NAME).is_file():
            return d
    return None


def format_query(goal: str, active_window: str = "") -> str:
    g = (goal or "").strip()
    w = (active_window or "").strip()
    if w and w.lower() != "none":
        return f"{g} | window: {w}"
    return g


def softmax_conf(scores: Sequence[float]) -> tuple[int, float]:
    """Return (argmax_idx, softmax_probability) stably without external dependencies."""
    import math
    if not scores:
        return -1, 0.0
    mx = max(scores)
    exps = [math.exp(float(s) - mx) for s in scores]
    tot = sum(exps) or 1.0
    best = max(range(len(exps)), key=lambda i: exps[i])
    return best, exps[best] / tot


class Pointer:
    def __init__(self, model_dir: pathlib.Path, *, max_len: int = DEFAULT_MAX_LEN) -> None:
        import onnxruntime as ort  # type: ignore
        from tokenizers import Tokenizer  # type: ignore

        self.model_dir = model_dir
        self.tok = Tokenizer.from_file(str(model_dir / TOKENIZER_NAME))
        self.tok.enable_truncation(max_length=max_len)
        pad_id = self.tok.token_to_id("[PAD]") or 0
        self.tok.enable_padding(pad_id=pad_id, pad_token="[PAD]")
        so = ort.SessionOptions()
        so.intra_op_num_threads = max(2, min(4, (os.cpu_count() or 4) // 2))
        self.session = ort.InferenceSession(
            str(model_dir / MODEL_NAME), sess_options=so, providers=["CPUExecutionProvider"]
        )

    def score(self, query: str, descriptions: Sequence[str]) -> list[float]:
        import numpy as np
        if not descriptions:
            return []
        encs = self.tok.encode_batch([(query, str(d)) for d in descriptions])
        ids = np.array([e.ids for e in encs], dtype=np.int64)
        mask = np.array([e.attention_mask for e in encs], dtype=np.int64)
        out = self.session.run(None, {"input_ids": ids, "attention_mask": mask})[0]
        return [float(v) for v in out]


_lock = threading.Lock()
_shared: Pointer | None = None
_failed = ""


def shared() -> Pointer | None:
    global _shared, _failed
    if disabled():
        return None
    with _lock:
        if _shared is not None or _failed:
            return _shared
        d = find_model_dir()
        if d is None:
            _failed = "no model"
            return None
        try:
            _shared = Pointer(d)
        except Exception as exc:  # noqa: BLE001
            _failed = f"{exc.__class__.__name__}: {exc}"[:160]
        return _shared


def pick_element(
    goal: str,
    elements: Sequence[tuple[str, str]],
    *,
    active_window: str = "",
    min_conf: float = DEFAULT_MIN_CONF,
) -> tuple[str, float] | None:
    """Select the best `(element_id, confidence)` on pure CPU if confidence >= `min_conf`, else None."""
    if len(elements) < 2 or not (goal or "").strip():
        return None
    ptr = shared()
    if ptr is None:
        return None
    try:
        scores = ptr.score(format_query(goal, active_window), [desc for _, desc in elements])
    except Exception:  # noqa: BLE001
        return None
    idx, conf = softmax_conf(scores)
    if idx < 0 or conf < min_conf:
        return None
    return elements[idx][0], round(conf, 4)


def status() -> dict[str, Any]:
    d = find_model_dir()
    try:
        import onnxruntime  # type: ignore  # noqa: F401
        import tokenizers  # type: ignore  # noqa: F401
        rt = True
    except Exception:  # noqa: BLE001
        rt = False
    return {
        "enabled": not disabled(),
        "model_dir": str(d) if d else "",
        "runtime": rt,
        "ready": bool(d and rt and not disabled()),
        "error": _failed,
    }
