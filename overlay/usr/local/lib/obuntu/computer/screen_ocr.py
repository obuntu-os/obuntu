"""Obuntu's own small text reader for screen boxes: reads the words inside a box the element finder
(screen_det.py) found, so a button with no accessibility name or OCR phrase still gets a label.

A tiny CRNN + CTC model (obuntu-ocr-rec-v1.onnx + its .json card: charset, height, mean/std), single-line
crops only. Optional and Experimental like screen_det: it runs only when the model file AND
python3-onnxruntime (+ numpy and Pillow) are installed and OBUNTU_SCREEN_OCR is not "off". Anything
missing or failing = "" and nothing changes. The screenshot never leaves the computer.

Model lookup: $OBUNTU_SCREEN_OCR (a .onnx path), ~/.local/share/obuntu/models/screen/,
/usr/share/obuntu/models/screen/, ~/obuntu-models/ocr/ (where a local training run exports it).

Importable without the Obuntu package (tools/training/ocr/evalrec.py loads this file directly), so the
pure parts (ctc_decode, crop geometry) need numpy only.
"""
from __future__ import annotations

import json
import os
import pathlib
import threading
from typing import Any

MODEL_NAME = "obuntu-ocr-rec-v1.onnx"
MAX_WIDTH = 320
PAD = 2


def disabled() -> bool:
    return os.environ.get("OBUNTU_SCREEN_OCR", "").strip().lower() in ("0", "off", "no", "false")


def model_paths() -> list[pathlib.Path]:
    out: list[pathlib.Path] = []
    env = os.environ.get("OBUNTU_SCREEN_OCR", "").strip()
    if env and env.lower() not in ("0", "off", "no", "false", "1", "on", "auto"):
        out.append(pathlib.Path(env).expanduser())
    home = pathlib.Path.home()
    xdg = os.environ.get("XDG_DATA_HOME", "").strip()
    if xdg:
        p_xdg = pathlib.Path(xdg).expanduser() / "obuntu/models/screen" / MODEL_NAME
        if p_xdg not in out:
            out.append(p_xdg)
    sys_dir = pathlib.Path(os.environ.get("OBUNTU_SYSTEM_MODELS_DIR", "/usr/share/obuntu/models"))
    for p in (home / ".local/share/obuntu/models/screen" / MODEL_NAME,
              sys_dir / "screen" / MODEL_NAME,
              home / "obuntu-models/ocr" / MODEL_NAME):
        if p not in out:
            out.append(p)
    return out


def find_model() -> pathlib.Path | None:
    for p in model_paths():
        if p.is_file():
            return p
    return None


def ctc_decode(logits: Any, charset: str) -> tuple[str, float]:
    """Greedy CTC over (T, C) logits, class 0 = blank, class i = charset[i-1]. Returns (text, confidence in 0..1:
    mean softmax probability of the emitted characters)."""
    import numpy as np
    lg = np.asarray(logits, dtype=np.float32)
    idx = lg.argmax(-1)
    z = lg - lg.max(-1, keepdims=True)
    p = np.exp(z)
    p /= p.sum(-1, keepdims=True)
    out: list[str] = []
    conf: list[float] = []
    prev = 0
    for t, i in enumerate(idx):
        i = int(i)
        if i != prev and i != 0 and i - 1 < len(charset):
            out.append(charset[i - 1])
            conf.append(float(p[t, i]))
        prev = i
    return "".join(out).strip(), (sum(conf) / len(conf) if conf else 0.0)


def crop_box(img: Any, box: tuple[float, float, float, float], height: int, pad: int = PAD) -> Any:
    """Grayscale uint8 array (height x W) of a box (image pixels) with a little context; W keeps the aspect
    (capped at MAX_WIDTH, squashed beyond that), or None for a degenerate box."""
    import numpy as np
    from PIL import Image  # type: ignore
    x0, y0, x1, y1 = box
    if x1 - x0 < 4 or y1 - y0 < 4:
        return None
    x0, y0 = max(0, int(x0) - pad), max(0, int(y0) - pad)
    x1, y1 = min(img.width, int(round(x1)) + pad), min(img.height, int(round(y1)) + pad)
    if x1 <= x0 or y1 <= y0:
        return None
    c = img.crop((x0, y0, x1, y1)).convert("L")
    w = max(4, round(c.width * height / c.height))
    return np.asarray(c.resize((min(w, MAX_WIDTH), height), Image.BICUBIC), dtype=np.uint8)


def one_line(w: float, h: float) -> bool:
    """A box worth reading: wide enough for a word, not a tall paragraph or a tiny glyph."""
    return h >= 7 and w >= 8 and w / max(1.0, h) >= 1.3 and h <= 80


class Reader:
    def __init__(self, model: pathlib.Path) -> None:
        import onnxruntime as ort  # type: ignore  # optional dependency
        so = ort.SessionOptions()
        so.intra_op_num_threads = 1            # tiny model, called per box: threads would only add overhead
        self.session = ort.InferenceSession(str(model), sess_options=so, providers=["CPUExecutionProvider"])
        self.meta = json.loads(model.with_suffix(".json").read_text())
        self.input = self.session.get_inputs()[0].name
        self.height = int(self.meta["height"])
        self.charset = str(self.meta["charset"])

    def read_array(self, a: Any) -> tuple[str, float]:
        import numpy as np
        w = (a.shape[1] + 3) // 4 * 4
        x = np.empty((1, 1, a.shape[0], w), np.float32)
        x[0, 0, :, :a.shape[1]] = (a.astype(np.float32) / 255.0 - float(self.meta["mean"])) / float(self.meta["std"])
        if w > a.shape[1]:
            x[0, 0, :, a.shape[1]:] = x[0, 0, :, a.shape[1] - 1:a.shape[1]]
        return ctc_decode(self.session.run(None, {self.input: x})[0][0], self.charset)

    def read_box(self, img: Any, box: tuple[float, float, float, float]) -> tuple[str, float]:
        a = crop_box(img, box, self.height)
        return ("", 0.0) if a is None else self.read_array(a)


_lock = threading.Lock()
_shared: Reader | None = None
_failed = ""


def shared() -> Reader | None:
    global _shared, _failed
    if disabled():
        return None
    with _lock:
        if _shared is not None or _failed:
            return _shared
        m = find_model()
        if not m:
            _failed = "no model"
            return None
        try:
            _shared = Reader(m)
        except Exception as e:  # noqa: BLE001  (onnxruntime/numpy/Pillow missing, card unreadable or bad model)
            _failed = f"{e.__class__.__name__}: {e}"[:160]
        return _shared


def status() -> dict[str, Any]:
    m = find_model()
    try:
        import onnxruntime  # type: ignore  # noqa: F401
        import numpy  # noqa: F401
        from PIL import Image  # type: ignore  # noqa: F401
        rt = True
    except Exception:  # noqa: BLE001
        rt = False
    return {"enabled": not disabled(), "model": str(m) if m else "", "runtime": rt,
            "ready": bool(m and rt and not disabled()), "error": _failed,
            "hint": "" if (m and rt) else ("Install python3-onnxruntime" if m else f"Model {MODEL_NAME} not installed")}
