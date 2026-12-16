"""Turn other apps' sound down while the assistant listens or speaks, then put it back EXACTLY (Experimental).

Per playing stream (a PulseAudio/PipeWire "sink input"): remember its volume per channel, set it to a
fraction, and later restore the remembered numbers -- but only if the stream is still at the level we set.
If you changed that stream's volume yourself in the meantime, your change is kept. Streams that appear
while ducked are ducked too; streams that end are forgotten. The assistant's own streams, paused streams
and the microphone are never touched. A small state file lets the next start restore anything a crash left
turned down. Off by default (setting `duck_media`).
"""
from __future__ import annotations

import json
import os
import pathlib
import subprocess
import time
from typing import Any, Callable

FACTOR = 0.25
OWN_BINARIES = ("obuntu-voice", "obuntu-dictate", "obuntu-speak", "pw-play", "paplay")
OWN_ROLES = ("obuntu-assistant",)


def state_path() -> pathlib.Path:
    return pathlib.Path(os.environ.get("XDG_RUNTIME_DIR") or "/tmp") / "obuntu/duck.json"


def list_streams() -> list[dict[str, Any]]:
    """Playing streams as {"id", "values": [raw volume per channel], "own": bool}. [] when pactl is missing."""
    try:
        r = subprocess.run(["pactl", "--format=json", "list", "sink-inputs"], capture_output=True, text=True, timeout=3)
        data = json.loads(r.stdout or "[]")
    except (OSError, ValueError, subprocess.TimeoutExpired):
        return []
    out = []
    for s in data if isinstance(data, list) else []:
        try:
            props = s.get("properties") or {}
            vol = s.get("volume") or {}
            vals = [int(v["value"]) for v in vol.values()]
            if not vals or s.get("corked") or s.get("mute"):
                continue
            own = (os.path.basename(str(props.get("application.process.binary", ""))) in OWN_BINARIES
                   or props.get("media.role") in OWN_ROLES or props.get("obuntu.assistant") == "1")
            out.append({"id": int(s["index"]), "values": vals, "own": own})
        except (KeyError, TypeError, ValueError):
            continue
    return out


def set_volume(stream_id: int, values: list[int]) -> bool:
    try:
        return subprocess.run(["pactl", "set-sink-input-volume", str(stream_id), *[str(v) for v in values]],
                              capture_output=True, timeout=3).returncode == 0
    except (OSError, subprocess.TimeoutExpired):
        return False


class Ducker:
    def __init__(self, factor: float = FACTOR, lister: Callable[[], list[dict[str, Any]]] = list_streams,
                 setter: Callable[[int, list[int]], bool] = set_volume, state: pathlib.Path | None = None):
        self.factor = max(0.05, min(1.0, factor))
        self.list, self.set = lister, setter
        self.saved: dict[int, dict[str, list[int]]] = {}     # id -> {"orig": [...], "ducked": [...]}
        self.state = state or state_path()
        self._last_refresh = 0.0

    @classmethod
    def from_settings(cls) -> "Ducker | None":
        try:
            from voice import store as vs
            if not vs.get("duck_media"):
                return None
        except Exception:  # noqa: BLE001
            return None
        d = cls()
        d.restore_stale()
        return d

    def _persist(self) -> None:
        try:
            self.state.parent.mkdir(parents=True, exist_ok=True)
            if self.saved:
                tmp = self.state.with_name(f".duck.{os.getpid()}.tmp")
                tmp.write_text(json.dumps({str(k): v for k, v in self.saved.items()}))
                os.replace(tmp, self.state)
            else:
                self.state.unlink(missing_ok=True)
        except OSError:
            pass

    def duck(self) -> int:
        """Turn down every playing stream not already ducked. Returns how many were turned down."""
        n = 0
        for s in self.list():
            if s["own"] or s["id"] in self.saved:
                continue
            ducked = [max(0, int(v * self.factor)) for v in s["values"]]
            if self.set(s["id"], ducked):
                self.saved[s["id"]] = {"orig": list(s["values"]), "ducked": ducked}
                n += 1
        self._persist()
        return n

    def refresh(self, every: float = 1.0) -> None:
        """Duck streams that started after duck() (cheap enough to call from a loop)."""
        now = time.monotonic()
        if self.saved is not None and now - self._last_refresh >= every:
            self._last_refresh = now
            self.duck()

    def restore(self, saved: dict[int, dict[str, list[int]]] | None = None) -> int:
        """Put back what was turned down. A stream you changed yourself is left as you set it. Returns how many were restored."""
        saved = self.saved if saved is None else saved
        now = {s["id"]: s for s in self.list()}
        n = 0
        for sid, v in list(saved.items()):
            cur = now.get(sid)
            if cur is None:
                continue                                        # the stream ended (or is paused / muted): nothing to restore
            if len(cur["values"]) == len(v["ducked"]) and all(abs(a - b) <= 1 for a, b in zip(cur["values"], v["ducked"])):
                if self.set(sid, v["orig"]):
                    n += 1
        saved.clear()
        self._persist()
        return n

    def restore_stale(self) -> int:
        """After a crash: restore what the previous run left turned down."""
        try:
            raw = json.loads(self.state.read_text())
            stale = {int(k): v for k, v in raw.items() if isinstance(v, dict) and "orig" in v and "ducked" in v}
        except (OSError, ValueError):
            return 0
        n = self.restore(stale)
        self._persist()
        return n
