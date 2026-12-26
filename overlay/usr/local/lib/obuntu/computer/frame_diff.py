"""Adaptive visual token reduction & frame-diff dirty-region tracking for Pilot.

Between consecutive Pilot steps, 75-95% of desktop pixels are usually unchanged, and on
accessible toolkits/browsers AT-SPI2/CDP already supply exact interactive boxes (used by
accessibility-first click grounding & snap). When enabled (opt-in via
`OBUNTU_PILOT_ADAPTIVE_VISION=1` or `policy["computer"]["adaptive_vision"] = true`), this
module:

  1. Tracks a compact 320x180 grayscale thumbnail of the previous (post-blackout) frame in RAM
     (~57 KB, never written to disk, cleared at task end) and computes the changed fraction and
     normalized (0..1000) dirty bounding box.
  2. Uses a lower global image edge (`OBUNTU_PILOT_RICH_EDGE`, default 768 px) when the
     accessibility tree is rich (`>= RICH_TREE` elements) or the screen is unchanged — while
     keeping full-resolution `obs.screenshot_path` untouched for GroundCascade zoom crops and
     immediately reverting to full `be.max_image_edge` on thin trees (games/canvas/Electron)
     or after any failed/repeated step (`look_next=True`).
  3. Annotates localized frame diffs (`0.3%..30%` pixels changed) with a one-line
     `CHANGED REGION` hint inside `<screen untrusted>`.
"""
from __future__ import annotations

import dataclasses
import os
from typing import Any

DEFAULT_RICH_EDGE = 768
RICH_TREE_MIN = 8
THUMB_SIZE = (320, 180)
PIXEL_DIFF_THRESH = 14     # ignores minor JPEG/anti-aliasing jitter
UNCHANGED_MAX_RATIO = 0.003
LOCALIZED_MAX_RATIO = 0.30


def enabled(policy: dict[str, Any] | None = None) -> bool:
    """Opt-in flag: OBUNTU_PILOT_ADAPTIVE_VISION=1/0, else policy computer.adaptive_vision, default False."""
    env = (os.environ.get("OBUNTU_PILOT_ADAPTIVE_VISION") or "").strip().lower()
    if env in ("1", "on", "yes", "true"):
        return True
    if env in ("0", "off", "no", "false"):
        return False
    v = ((policy or {}).get("computer") or {}).get("adaptive_vision")
    return bool(v) if isinstance(v, bool) else False


def rich_edge() -> int:
    try:
        raw = int(os.environ.get("OBUNTU_PILOT_RICH_EDGE", DEFAULT_RICH_EDGE))
        return max(384, min(1280, raw))
    except (TypeError, ValueError):
        return DEFAULT_RICH_EDGE


@dataclasses.dataclass(frozen=True)
class DiffSummary:
    changed_ratio: float = 1.0
    bbox_norm: tuple[int, int, int, int] | None = None  # (x0, y0, x1, y1) on 0..1000 grid
    has_prev: bool = False

    @property
    def unchanged(self) -> bool:
        return self.has_prev and self.changed_ratio < UNCHANGED_MAX_RATIO

    @property
    def localized(self) -> bool:
        return self.has_prev and UNCHANGED_MAX_RATIO <= self.changed_ratio <= LOCALIZED_MAX_RATIO and self.bbox_norm is not None

    def note(self) -> str:
        if not self.localized or self.bbox_norm is None:
            return ""
        x0, y0, x1, y1 = self.bbox_norm
        pct = max(1, int(round(self.changed_ratio * 100)))
        return f"CHANGED REGION: ({x0},{y0})-({x1},{y1}) on 0..1000 grid ({pct}% of screen changed since last step)"


class FrameTracker:
    """In-memory previous-frame thumbnail tracker (post-blackout only, zero disk writes)."""

    def __init__(self) -> None:
        self._prev: Any = None

    def clear(self) -> None:
        self._prev = None

    def compare(self, image_path: str) -> DiffSummary:
        if not image_path:
            return DiffSummary()
        try:
            from PIL import Image, ImageChops  # type: ignore
            with Image.open(image_path) as raw:
                cur = raw.convert("L").resize(THUMB_SIZE, Image.Resampling.BILINEAR)
        except Exception:
            return DiffSummary()

        prev = self._prev
        self._prev = cur
        if prev is None or prev.size != cur.size:
            return DiffSummary(changed_ratio=1.0, bbox_norm=None, has_prev=False)

        diff = ImageChops.difference(prev, cur)
        mask = diff.point(lambda p: 255 if p > PIXEL_DIFF_THRESH else 0)
        hist = mask.histogram()
        total = max(1, cur.width * cur.height)
        changed = hist[255] if len(hist) > 255 else 0
        ratio = changed / total
        bbox = mask.getbbox()
        if bbox is None or ratio < UNCHANGED_MAX_RATIO:
            return DiffSummary(changed_ratio=round(ratio, 5), bbox_norm=None, has_prev=True)
        x0, y0, x1, y1 = bbox
        bn = (
            max(0, min(1000, int(round(x0 * 1000 / cur.width)))),
            max(0, min(1000, int(round(y0 * 1000 / cur.height)))),
            max(0, min(1000, int(round(x1 * 1000 / cur.width)))),
            max(0, min(1000, int(round(y1 * 1000 / cur.height)))),
        )
        return DiffSummary(changed_ratio=round(ratio, 5), bbox_norm=bn, has_prev=True)


def is_rich_tree(state: Any) -> bool:
    els = getattr(state, "elements", None) or ()
    return sum(
        1 for e in els
        if getattr(e, "source", "") in ("atspi", "cdp")
        and (getattr(e, "clickable", False) or getattr(e, "editable", False))
    ) >= RICH_TREE_MIN


def choose_max_edge(
    be: Any,
    state: Any,
    *,
    look_next: bool = False,
    diff: DiffSummary | None = None,
    policy: dict[str, Any] | None = None,
) -> int:
    """Pick screenshot max edge for this step: compact on rich trees or unchanged frames, full on thin/retry steps.

    Only applies to resolution-independent (`normalized`) non-native backends; image-pixel native
    backends (e.g. Anthropic/OpenAI computer use) keep a fixed `max_image_edge` so cached earlier
    screenshots in multi-turn conversations always match `obs.geometry`.
    """
    base_edge = int(getattr(be, "max_image_edge", 1280) or 1280)
    if not enabled(policy) or look_next:
        return base_edge
    if getattr(be, "native", False) or getattr(be, "coordinate_space", "") != "normalized":
        return base_edge
    if is_rich_tree(state) or (diff is not None and diff.unchanged):
        return min(base_edge, rich_edge())
    return base_edge
