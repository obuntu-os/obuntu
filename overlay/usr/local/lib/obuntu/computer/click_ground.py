"""Click grounding for vision clicks: put a model's (x, y) on a real element before Pilot clicks.

A vision model (Actor Pro and friends) answers with a point. Most misses on small targets land a few
pixels outside the control, and on accessible apps the exact box of that control is already known from
the accessibility tree (AT-SPI), the browser DOM (CDP) or Obuntu's own UI. This module decides, for one
click, where Pilot really clicks:

  tree_hit   the point is inside a tree element: click (or invoke) that element from its exact box
  snap       the point is just outside an element (tree first, then detector / OCR boxes) within
             `snap_px`: move it onto that element
  raw        no element near: click the model's point as it is

Every decision keeps the other nearby elements as `alternates`, the candidates a no-change retry uses
(pilot_loop: one retry, never for a step the safety classifier gates).

Modes (env OBUNTU_PILOT_GROUND, or ground.mode in the Pilot policy): off | a11y | snap | retry.
`off` keeps the raw point but still logs what it would have hit, so the Gym can measure every arm on the
same log format. Pure functions over a ScreenState: no screen, no input, no network.
"""
from __future__ import annotations

import dataclasses
import json
import math
import os
import pathlib
import re
import time
from typing import Any

from . import Rect, ScreenState, UIElement

MODES = ("off", "a11y", "snap", "retry")
DEFAULT_MODE = "retry"   # Gym A/B (n=120 paired: train n=79 p=0.0309 + held-out n=41): 21.7% -> 30.8% (p=0.0266)
DEFAULT_SNAP_PX = 30
ALT_PX = 160   # how far a named retry target may be from the model's point

TREE_SOURCES = frozenset({"atspi", "cdp", "obuntu-ui"})
VISION_SOURCES = frozenset({"detector", "ocr"})
# Never a click target on its own: containers and the page itself.
_CONTAINER_ROLES = frozenset({
    "frame", "window", "panel", "filler", "document web", "document frame", "scroll pane", "viewport",
    "section", "application", "layered pane", "root pane", "split pane", "internal frame", "desktop frame",
    "redundant object", "unknown", "grouping", "form", "landmark", "table", "list", "tree", "tool bar",
    "menu bar", "status bar", "page tab list", "embedded",
})
# A box bigger than this share of the window is a container, whatever its role says.
_MAX_AREA_SHARE = 0.25
_BROWSERS = ("firefox", "chromium", "chrome", "brave", "vivaldi", "epiphany", "librewolf", "zen", "navigator")


def mode(policy: dict[str, Any] | None = None) -> str:
    env = os.environ.get("OBUNTU_PILOT_GROUND", "").strip().lower()
    if env in MODES:
        return env
    m = str(((policy or {}).get("computer") or {}).get("ground_mode") or "").strip().lower()
    return m if m in MODES else DEFAULT_MODE


def snap_px() -> int:
    try:
        return max(0, min(120, int(os.environ.get("OBUNTU_PILOT_SNAP_PX", DEFAULT_SNAP_PX))))
    except ValueError:
        return DEFAULT_SNAP_PX


def snap_vision() -> bool:
    """Snap onto detector / OCR boxes too? Off by default: offline on OSWorld-G (510) and groundcua-dev (741), snapping
    Actor Pro's point to the nearest detector box lost 0.98 points (0 wins, 5 losses), because the detector rarely boxes
    the small targets that get missed and the point usually sits in the neighbour's box. Tree / DOM boxes are exact."""
    return os.environ.get("OBUNTU_PILOT_SNAP_VISION", "").strip().lower() in ("1", "on", "yes", "true")


def edge_distance(r: Rect, x: float, y: float) -> float:
    """0 inside the box, else the distance from (x, y) to its nearest edge."""
    dx = max(r.x - x, 0.0, x - (r.x + r.w - 1))
    dy = max(r.y - y, 0.0, y - (r.y + r.h - 1))
    return math.hypot(dx, dy)


def _win_rect(state: ScreenState) -> Rect | None:
    aw = state.active_window or {}
    if int(aw.get("w") or 0) > 40 and int(aw.get("h") or 0) > 40:
        return Rect(int(aw.get("x") or 0), int(aw.get("y") or 0), int(aw["w"]), int(aw["h"]))
    return None


def _in_rect(r: Rect, outer: Rect | None) -> bool:
    return outer is None or edge_distance(outer, r.cx, r.cy) == 0


def target_ok(e: UIElement, win: Rect | None) -> bool:
    """Could this element be what a click meant? Visible, interactive-ish, not a container."""
    if e.rect.w <= 1 or e.rect.h <= 1 or e.sensitive:
        return False
    if e.source not in TREE_SOURCES and e.source not in VISION_SOURCES:
        return False
    if (e.role or "").lower() in _CONTAINER_ROLES:
        return False
    if win is not None and win.area and e.rect.area > _MAX_AREA_SHARE * win.area and e.source != "obuntu-ui":
        return False
    if e.source in TREE_SOURCES:
        return bool(e.clickable or e.editable)
    return True  # detector boxes and OCR words: whatever is drawn there


def app_kind(state: ScreenState) -> str:
    """browser | toolkit | pixel: what the click's app exposes (for the per-app-type numbers)."""
    cls = str((state.active_window or {}).get("class", "")).lower()
    win = _win_rect(state)
    tree = [e for e in state.elements if e.source in ("atspi", "cdp") and _in_rect(e.rect, win)]
    if any(b in cls for b in _BROWSERS):
        return "browser" if len(tree) >= 3 else "pixel"
    return "toolkit" if len(tree) >= 3 else "pixel"


@dataclasses.dataclass
class Grounding:
    x: int
    y: int
    how: str                         # tree_hit | snap | raw
    el: UIElement | None = None      # the element the click goes to (None = raw point)
    model_x: int = 0
    model_y: int = 0
    hit: UIElement | None = None     # element under the model's own point (any source), for the log
    nearest: UIElement | None = None
    nearest_px: float = -1.0
    alternates: list[UIElement] = dataclasses.field(default_factory=list)
    app: str = ""
    mode: str = "off"

    @property
    def moved_px(self) -> float:
        return math.hypot(self.x - self.model_x, self.y - self.model_y)


def _rank(cands: list[UIElement], x: float, y: float) -> list[tuple[float, int, int, UIElement]]:
    # tree before vision boxes at equal distance; then the smaller box (the more specific control)
    return sorted(((edge_distance(e.rect, x, y), 0 if e.source in TREE_SOURCES else 1, e.rect.area, e) for e in cands),
                  key=lambda t: (t[0], t[1], t[2]))


def ground(state: ScreenState, x: int, y: int, *, mode_: str = "off", radius: int | None = None,
           editable: bool = False) -> Grounding:
    """Where a click at the model's (x, y) should go. `editable`: the click is for typing (prefer fields)."""
    radius = snap_px() if radius is None else radius
    win = _win_rect(state)
    cands = [e for e in state.elements if target_ok(e, win)]
    if editable and any(e.editable for e in cands):
        cands = [e for e in cands if e.editable] + [e for e in cands if not e.editable and e.source in VISION_SOURCES]
    ranked = _rank(cands, x, y)
    g = Grounding(x=x, y=y, how="raw", model_x=x, model_y=y, app=app_kind(state), mode=mode_)
    inside = [t for t in ranked if t[0] == 0]
    if inside:
        g.hit = inside[0][3]
    outside = [t for t in ranked if t[0] > 0]
    if outside:
        g.nearest, g.nearest_px = outside[0][3], round(outside[0][0], 1)
    elif inside:
        g.nearest, g.nearest_px = inside[0][3], 0.0
    # Alternates for a retry: the controls around the point, nearest first. A retry only goes to one whose name the
    # model's caption names (retry_target), so this can reach further than a snap.
    near = [t[3] for t in ranked if t[0] <= ALT_PX]
    if mode_ == "off":
        g.alternates = near[:6]
        return g
    tree_inside = [t for t in inside if t[3].source in TREE_SOURCES]
    if tree_inside:
        el = tree_inside[0][3]
        g.el, g.how, g.x, g.y = el, "tree_hit", el.rect.cx, el.rect.cy
    elif not inside and mode_ in ("snap", "retry") and (snaps := [t for t in outside if t[0] <= radius and (
            t[3].source in TREE_SOURCES or snap_vision())]):
        el = snaps[0][3]
        g.el, g.how = el, "snap"
        # onto the box, a few px in from the side it was missed on (a centre click on a long field moves the caret)
        g.x = int(min(max(x, el.rect.x + min(6, el.rect.w // 2)), el.rect.x + el.rect.w - 1 - min(6, el.rect.w // 2)))
        g.y = int(min(max(y, el.rect.y + min(4, el.rect.h // 2)), el.rect.y + el.rect.h - 1 - min(4, el.rect.h // 2)))
        if el.source in TREE_SOURCES or el.rect.w <= 48:
            g.x, g.y = el.rect.cx, el.rect.cy
    g.alternates = [e for e in near if e is not g.el and e is not g.hit][:6]
    return g


_STOP = frozenset({"click", "clicking", "clicks", "press", "pressing", "tap", "select", "selecting", "choose", "open",
                   "opening", "the", "and", "for", "button", "icon", "link", "item", "tab", "menu", "field", "box", "into",
                   "onto", "with", "this", "that", "then", "now", "next", "again", "retrying", "toggle", "toggling"})


def _words(text: str) -> set[str]:
    import re
    return {w for w in re.findall(r"[a-z0-9]{3,}", (text or "").lower()) if w not in _STOP}


def retry_target(g: Grounding, say: str, detail: str) -> tuple[UIElement, tuple[int, int], str] | None:
    """The one retry after a click that changed nothing: (element, point, how) or None.

    pointer  the click went to a tree element through its accessibility / DOM action: press it with the mouse
             at the centre of its box instead (some widgets ignore the action)
    named    a nearby control whose name the model's own caption names, and the first target's name does not
    Never "just the next box over": a control the model did not mean is worse than no retry."""
    d = (detail or "").strip().lower()
    semantic = bool(d) and not d.startswith(("clicked (", "[dry-run]"))   # actuator.click says "clicked (x, y) [...]"
    # Browser AT-SPI invokes either already fired or target an inactive control (0/115 pointer retries worked in Gym),
    # and focusing an editable box barely changes pixels; toolkit pointer retries worked 5/9 (56%).
    if g.el is not None and g.el.source in TREE_SOURCES and semantic and g.app != "browser" and not g.el.editable:
        return g.el, (g.el.rect.cx, g.el.rect.cy), "pointer"
    want = _words(say)
    if not want:
        return None
    first = g.el or g.hit
    first_score = len(want & _words(first.name)) if first is not None else 0
    best: UIElement | None = None
    best_score = first_score
    for e in g.alternates:
        if e is first:
            continue
        sc = len(want & _words(e.name))
        if sc > best_score:
            best, best_score = e, sc
    if best is not None:
        return best, (best.rect.cx, best.rect.cy), "named"
    return None


_TYPE_STOP = frozenset({"type", "typing", "types", "enter", "entering", "write", "writing", "text", "input", "into", "field", "box",
                        "submitting", "submit", "filling", "fill", "the", "for", "and"})
_URLISH = re.compile(r"^\s*(https?://|www\.|localhost\b|[\w-]+(\.[\w-]+)+(/|:|\s*$))", re.I)


def type_focus_mode(policy: dict[str, Any] | None = None) -> bool:
    """Check that a `type` with no position has a field to go into: OBUNTU_PILOT_TYPE_FOCUS=1/0, else policy
    `computer.type_focus`, else on whenever click grounding is on."""
    env = (os.environ.get("OBUNTU_PILOT_TYPE_FOCUS") or "").strip()
    if env in ("0", "1"):
        return env == "1"
    v = ((policy or {}).get("computer") or {}).get("type_focus")
    return bool(v) if isinstance(v, bool) else mode(policy) != "off"


def _focused_page(state: ScreenState) -> UIElement | None:
    return next((e for e in state.elements if e.focused and e.source in TREE_SOURCES
                 and (e.role or "").lower().startswith("document")), None)


def _type_fields(state: ScreenState, text: str = "") -> list[UIElement]:
    """The text fields a `type` with no position could mean. In a web page only the page's fields count, not the
    browser's own bars, unless the text is an address."""
    tree = [e for e in state.elements if e.source in TREE_SOURCES]
    win = _win_rect(state)
    docs = [e for e in tree if (e.role or "").lower().startswith("document")]
    cands = [e for e in tree if e.editable and not e.sensitive and target_ok(e, win) and _in_rect(e.rect, win)
             and not any(e is d for d in docs)]
    page = _focused_page(state) or max(docs, key=lambda d: d.rect.w * d.rect.h, default=None)
    if page is not None and not _URLISH.match(text or ""):
        cands = [e for e in cands if _in_rect(e.rect, page.rect)]
    return cands


def unfocused_fields(state: ScreenState, text: str = "") -> list[UIElement]:
    """_type_fields when none of the window's fields has the keyboard, else []."""
    if any(e.focused and e.editable for e in state.elements if e.source in TREE_SOURCES):
        return []
    return _type_fields(state, text)


def type_focus_target(state: ScreenState, say: str, text: str = "", *, insist: bool = False) -> UIElement | None:
    """The field a `type` with no position clearly means, when that is not the one with the keyboard; else None.

    The field whose name shares the most words with the model's caption ("Typing the date into Date" while Title has the
    keyboard moves to Date; a date's Month, Day and Year parts count as one field, entered at the first). With no field
    focused, also the only field there is. `insist`: the model was told that nothing was typed and asked again, so take
    the first empty field in reading order."""
    fields = _type_fields(state, text)
    if not fields:
        return None
    focused = next((e for e in state.elements if e.focused and e.editable and e.source in TREE_SOURCES), None)
    if focused is not None and focused.sensitive:
        return None
    want = _words(say) - _TYPE_STOP - _words(text)     # words of the typed text say nothing about the field
    score = {id(e): len(want & _words(e.name)) for e in fields}
    best = max(score.values())
    top = sorted((e for e in fields if score[id(e)] == best), key=lambda e: (e.rect.y // 24, e.rect.x))
    if best > 0:
        row = all(abs(e.rect.cy - top[0].rect.cy) <= 12 and len(want & _words(e.name)) == best for e in top)
        if any(e is focused for e in top):
            return None                                # already in (a part of) the field it names
        if len(top) == 1 or (row and all((e.role or "").lower() in ("number", "spinbutton", "spin button") for e in top)):
            return top[0]
        return None
    if focused is not None:
        return None
    if len(fields) == 1:
        return fields[0]
    return next((e for e in top if not e.value), None) if insist else None


def not_typed_note(state: ScreenState, text: str = "") -> str:
    """What the model is told instead of "typed N chars" when a web page, and none of its fields, has the keyboard.
    "" = go ahead and type. Only web pages: elsewhere typing with a list focused can be meant (type to find a file)."""
    fields = unfocused_fields(state, text) if _focused_page(state) is not None else []
    if not fields:
        return ""
    names = ", ".join(f"'{(e.name or e.role)[:24]}'" for e in fields[:5])
    return f"Nothing was typed: no text field has the keyboard. Click the field first, then type. Fields here: {names}"


def element_log(e: UIElement | None) -> dict[str, Any] | None:
    if e is None:
        return None
    return {"id": e.id, "src": e.source, "role": e.role[:24], "name": (e.name or "")[:40],
            "rect": [e.rect.x, e.rect.y, e.rect.w, e.rect.h]}


def log_row(g: Grounding, *, n: int, kind: str, say: str, ok: bool, detail: str, ms: float) -> dict[str, Any]:
    return {"n": n, "ts": round(time.time(), 3), "kind": kind, "say": (say or "")[:80], "mode": g.mode, "app": g.app,
            "how": g.how, "model": [g.model_x, g.model_y], "click": [g.x, g.y], "moved_px": round(g.moved_px, 1),
            "hit": element_log(g.hit), "to": element_log(g.el), "nearest": element_log(g.nearest),
            "nearest_px": g.nearest_px, "n_alt": len(g.alternates), "ok": bool(ok), "detail": (detail or "")[:160],
            "ms": round(ms, 1)}


def append_jsonl(path: pathlib.Path, row: dict[str, Any]) -> None:
    try:
        fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_APPEND | getattr(os, "O_NOFOLLOW", 0), 0o600)
        with os.fdopen(fd, "a", encoding="utf-8") as f:
            f.write(json.dumps(row) + "\n")
    except Exception:
        pass


# ---------------------------------------------------------------- did the click do anything?

def region_signature(image_path: str, x: int, y: int, origin: Rect, half: int = 64) -> list[int] | None:
    """A 16x16 greyscale thumbnail of the screen around (x, y): enough to see a local change on canvas apps."""
    try:
        from PIL import Image  # type: ignore
        with Image.open(image_path) as im:
            sx = im.width / max(1, origin.w)
            sy = im.height / max(1, origin.h)
            ix, iy = (x - origin.x) * sx, (y - origin.y) * sy
            box = (int(max(0, ix - half * sx)), int(max(0, iy - half * sy)),
                   int(min(im.width, ix + half * sx)), int(min(im.height, iy + half * sy)))
            if box[2] - box[0] < 4 or box[3] - box[1] < 4:
                return None
            return list(im.crop(box).convert("L").resize((16, 16)).getdata())
    except Exception:
        return None


def region_changed(a: list[int] | None, b: list[int] | None, thresh: float = 6.0) -> bool | None:
    """Mean absolute grey difference over the 16x16 thumbnails; None when either is missing."""
    if not a or not b or len(a) != len(b):
        return None
    return sum(abs(p - q) for p, q in zip(a, b)) / len(a) >= thresh


def outcome(vd: dict[str, Any], local_change: bool | None, dhash_moved: bool | None) -> tuple[str, str]:
    """(effect, cause) for one click from the verifier verdict plus the pixel checks.
    effect: worked | no_effect | error | unknown. cause names why a click failed ('' when it worked)."""
    eff = str(vd.get("effect") or "")
    if eff == "error":
        return "error", "actuator"
    sig = vd.get("signals") or {}
    strong = any(sig.get(k) for k in ("active_changed", "title_changed", "url_changed", "windows_added", "windows_removed"))
    pixels_still = local_change is False and dhash_moved is False
    # The verifier's "worked" can come from the element list alone (a node renamed or re-ordered somewhere in the
    # page). For a click with both pixel checks saying nothing moved, that is not evidence it pressed anything:
    # measured on a scaled display, every click that hit empty space was logged "worked" that way.
    changed = (eff == "worked" and (strong or not pixels_still)) or bool(local_change) or bool(dhash_moved)
    if changed:
        if vd.get("not_progress"):
            return "worked", "wrong_effect"
        return "worked", ""
    if local_change is None and dhash_moved is None and float(vd.get("confidence") or 0) < 0.75:
        return "unknown", "cannot_tell"
    return "no_effect", "no_change"
