"""
Pure-Wayland, Zero-Daemon Input Actuator & Deterministic OS Helpers for Hyprland.

Security & CE+ design:
  - ZERO /dev/uinput, ZERO ydotoold, ZERO evdev, ZERO kernel-level TTY key injection!
  - Pointer: direct Hyprland UNIX socket `movecursor X Y` + native pure-Wayland
    `zwlr_virtual_pointer_v1` socket (clicks, drag-and-drop, scroll) with `wlrctl` fallback
    (scoped strictly to the Wayland compositor, 0 MB idle RAM).
  - Text: native Wayland `wtype` (zwp_virtual_keyboard — UK `gb` & Unicode safe) in focus-verified
    32-char chunks, stripping ASCII control characters.
  - Keys: Hyprland `sendshortcut` targeted to active window; blocks SUPER, VT-switching, and
    Super_*/XF86Switch_VT_*; normalizes letter case when modifiers are held; rate-limits Escape >=750ms.
  - App launches: restricted strictly to curated alias_map + installed `.desktop` GUI entries
    (never arbitrary PATH system binaries like poweroff/reboot), with per-process a11y env.
"""
from __future__ import annotations

import configparser
import os
import pathlib
import re
import shutil
import subprocess
import time
from typing import Any

from . import AGENT_TYPING_PATH, UIElement, waypilot_bin
from .browser_cdp import cdp_click_element, cdp_fill_element
from .hypr_ipc import cursor_pos, hypr_dispatch, hypr_request
from .perception import atspi_invoke_click, atspi_set_text
from .safety import HumanOverrideMonitor
from .wl_pointer import WaylandVirtualPointer

KEY_ALIASES = {
    "enter": "Return",
    "return": "Return",
    "ret": "Return",
    "esc": "Escape",
    "escape": "Escape",
    "tab": "Tab",
    "space": "space",
    "backspace": "BackSpace",
    "bs": "BackSpace",
    "del": "Delete",
    "delete": "Delete",
    "up": "Up",
    "down": "Down",
    "left": "Left",
    "right": "Right",
    "home": "Home",
    "end": "End",
    "pageup": "Prior",
    "pgup": "Prior",
    "page_up": "Prior",
    "pagedown": "Next",
    "pgdn": "Next",
    "page_down": "Next",
    "plus": "plus",
    "minus": "minus",
}

MOD_WTYPE = {
    "ctrl": "ctrl",
    "control": "ctrl",
    "alt": "alt",
    "shift": "shift",
}

MOD_HYPR = {
    "ctrl": "CTRL",
    "control": "CTRL",
    "alt": "ALT",
    "shift": "SHIFT",
}

BLOCKED_MODS = {"super", "meta", "win", "logo"}
PRIVATE_PROMPT = ("a question for the person at the computer is open (a password, a confirmation or a screen share): "
                  "nothing was typed, wait until they have answered it")
A11Y_ENV_PREFIX = "env ACCESSIBILITY_ENABLED=1 GNOME_ACCESSIBILITY=1 QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1"


def _agentd_wait_focused(addr: str, within: float) -> bool | None:
    """Event-driven focus wait through obuntu-agentd (agent layer on). None: daemon off, poll instead."""
    try:
        from . import agentd_client
        if not agentd_client.available():
            return None
        return bool(agentd_client.wait_for({"window": {"address": addr}, "state": "focused"}, within).get("ok"))
    except Exception:
        return None



AGENT_TYPING_GRACE_MS = 400


def _mark_agent_typing(ms_from_now: int) -> None:
    """Escape presses until then are Pilot's own wtype keystrokes, not the person (see safety.agent_typing_active).
    wtype uploads its own keymap; the first key it uses lands on keycode 9, which Hyprland reports as Escape."""
    try:
        AGENT_TYPING_PATH.parent.mkdir(parents=True, exist_ok=True)
        if AGENT_TYPING_PATH.is_symlink():
            return
        tmp = AGENT_TYPING_PATH.with_suffix(f".{os.getpid()}.tmp")
        tmp.write_text(f"{int(time.time() * 1000) + max(0, ms_from_now)}\n")
        os.chmod(tmp, 0o600)
        os.replace(tmp, AGENT_TYPING_PATH)
    except OSError:
        pass


class agent_typing:
    """with agent_typing(len(text)): ... wtype ...   (expiry, so a crash never disables Esc Esc for long)"""

    def __init__(self, chars: int = 1) -> None:
        self.ms = 1500 + 40 * max(1, chars)

    def __enter__(self) -> "agent_typing":
        _mark_agent_typing(self.ms)
        return self

    def __exit__(self, *_exc: object) -> None:
        _mark_agent_typing(AGENT_TYPING_GRACE_MS)

class WaylandActuator:
    def __init__(self, monitor: HumanOverrideMonitor | None = None, dry_run: bool = False):
        self.monitor = monitor
        self.dry_run = dry_run
        self._last_escape_sent = 0.0

    def close(self) -> None:
        pass

    def _monitor_bounds(self) -> tuple[list[tuple[int, int, int, int]], tuple[int, int, int, int]]:
        """Returns (monitor_rects, (min_x, min_y, total_w, total_h)), accounting for rotated monitors."""
        mons = hypr_request("monitors", as_json=True)
        if not isinstance(mons, list) or not mons:
            return [(0, 0, 1919, 1079)], (0, 0, 1920, 1080)
        rects: list[tuple[int, int, int, int]] = []
        min_x = min_y = 10**9
        max_x = max_y = -10**9
        for m in mons:
            scale = float(m.get("scale", 1.0) or 1.0)
            mx = int(m.get("x", 0))
            my = int(m.get("y", 0))
            raw_w = int(m.get("width", 1920))
            raw_h = int(m.get("height", 1080))
            if int(m.get("transform", 0) or 0) in (1, 3, 5, 7):
                raw_w, raw_h = raw_h, raw_w
            mw = max(1, int(round(raw_w / scale)))
            mh = max(1, int(round(raw_h / scale)))
            rects.append((mx, my, mx + mw - 1, my + mh - 1))
            min_x = min(min_x, mx)
            min_y = min(min_y, my)
            max_x = max(max_x, mx + mw)
            max_y = max(max_y, my + mh)
        return rects, (min_x, min_y, max(1, max_x - min_x), max(1, max_y - min_y))

    @staticmethod
    def _clamp_point(x: int, y: int, rects: list[tuple[int, int, int, int]]) -> tuple[int, int]:
        for r in rects:
            if r[0] <= x <= r[2] and r[1] <= y <= r[3]:
                return int(x), int(y)
        best = min(
            rects,
            key=lambda r: (max(r[0] - x, 0, x - r[2]) ** 2 + max(r[1] - y, 0, y - r[3]) ** 2),
        )
        return max(best[0], min(int(x), best[2])), max(best[1], min(int(y), best[3]))

    def _clamp_to_monitors(self, x: int, y: int) -> tuple[int, int]:
        rects, _ = self._monitor_bounds()
        return self._clamp_point(x, y, rects)

    def _check_human_takeover(self, expected_x: int, expected_y: int, label: str) -> bool:
        """Detects abort or physical user mouse movement even mid-glide or mid-drag."""
        if self.monitor is None:
            return False
        if self.monitor.aborted:
            return True
        if not self.monitor.enable_mouse_takeover:
            return False
        cur = cursor_pos()
        if cur is not None:
            dist = ((cur[0] - expected_x) ** 2 + (cur[1] - expected_y) ** 2) ** 0.5
            thr = max(self.monitor.threshold_px, 16.0)
            if dist >= thr:
                # Confirm it: Hyprland can lag a movecursor by a frame or snap to a monitor edge.
                time.sleep(0.04)
                cur2 = cursor_pos()
                if cur2 is None:
                    return False
                dist = ((cur2[0] - expected_x) ** 2 + (cur2[1] - expected_y) ** 2) ** 0.5
            if dist >= thr:
                if getattr(self.monitor, "pause_on_takeover", False):
                    self.monitor.request_pause("takeover", f"You moved the mouse during {label} ({int(dist)}px)")
                else:
                    self.monitor.trigger_abort(f"Physical mouse takeover during {label} ({int(dist)}px moved)")
                return True
        return False

    def move_cursor(
        self,
        x: int,
        y: int,
        *,
        smooth: bool = True,
        mon_rects: list[tuple[int, int, int, int]] | None = None,
    ) -> tuple[bool, str]:
        if self.dry_run:
            return True, f"[dry-run] move_cursor({x}, {y})"
        rects = mon_rects if mon_rects is not None else self._monitor_bounds()[0]
        tx, ty = self._clamp_point(x, y, rects)
        start = cursor_pos() if smooth else None
        if start is not None:
            dx = tx - start[0]
            dy = ty - start[1]
            dist = (dx * dx + dy * dy) ** 0.5
            if dist >= 36.0:
                steps = max(4, min(9, int(dist // 140) + 4))
                last_x, last_y = start[0], start[1]
                for i in range(1, steps):
                    if self._check_human_takeover(last_x, last_y, "cursor glide"):
                        return False, "aborted during cursor move"
                    t = i / steps
                    # Smooth ease-out cubic trajectory so pointer glides visibly & naturally
                    e = 1.0 - (1.0 - t) ** 3
                    ix = int(round(start[0] + dx * e))
                    iy = int(round(start[1] + dy * e))
                    if self.monitor:
                        self.monitor.mark_ai_cursor_move(ix, iy, grace_s=0.18)
                    ok_step, _ = hypr_dispatch(f"movecursor {ix} {iy}")
                    if ok_step:
                        last_x, last_y = ix, iy
                    time.sleep(0.008)
                if self._check_human_takeover(last_x, last_y, "cursor glide"):
                    return False, "aborted during cursor move"
        if self.monitor and self.monitor.aborted:
            return False, "aborted during cursor move"
        if self.monitor:
            self.monitor.mark_ai_cursor_move(tx, ty, grace_s=0.30)
        ok, _ = hypr_dispatch(f"movecursor {tx} {ty}")
        if ok:
            time.sleep(0.03)
            if self.monitor:
                self.monitor.mark_ai_cursor_move(tx, ty, grace_s=0.20)
            self._tell_window_below(tx, rects)
            return True, f"moved cursor to ({tx}, {ty})"
        if self.monitor:
            self.monitor.sync_cursor_baseline()
        return False, "Hyprland movecursor failed (not running under Hyprland?)"

    @staticmethod
    def _tell_window_below(x: int, rects: list[tuple[int, int, int, int]]) -> bool:
        """`movecursor` moves the pointer but sends no motion to the window under it, so nothing there hovers and a
        button shown on hover is not yet there when it is clicked. One real pixel away and back tells the window."""
        step = 1 if any(x == int(r[0]) for r in rects) else -1       # never pushes against a monitor's left edge
        try:
            with WaylandVirtualPointer() as vp:
                if not vp.connect():
                    return False
                vp.motion(step, 0)
                vp.motion(-step, 0)
                vp.roundtrip()
            time.sleep(0.03)                                         # a frame for the window to react
            return True
        except Exception:
            return False

    def hover(self, x: int, y: int, *, hold_s: float = 0.35) -> tuple[bool, str]:
        """Glides the cursor onto (x, y) without clicking to reveal hover menus/tooltips."""
        ok, msg = self.move_cursor(x, y, smooth=True)
        if not ok:
            return False, msg
        if self.dry_run:
            return True, f"[dry-run] hover({x}, {y})"
        time.sleep(max(0.05, min(float(hold_s), 2.0)))
        return True, f"hovered ({x}, {y})"

    def click(
        self,
        x: int,
        y: int,
        *,
        button: str = "left",
        double: bool = False,
        triple: bool = False,
        expected_window_addr: str = "",
    ) -> tuple[bool, str]:
        ok, msg = self.move_cursor(x, y, smooth=True)
        if not ok:
            return False, msg
        clicks = 3 if triple else (2 if double else 1)
        if self.dry_run:
            return True, f"[dry-run] click({x}, {y}, button={button}, clicks={clicks})"
        if self.window_changed(expected_window_addr):
            return False, "active window changed after cursor move — aborted safely"

        btn = button if button in ("left", "right", "middle") else "left"
        kind_s = f"{btn}, triple" if triple else (f"{btn}, double" if double else btn)

        # Prefer pure-Wayland virtual pointer socket (zero subprocess forks); fall back to wlrctl on error
        try:
            with WaylandVirtualPointer() as vp:
                if vp.connect():
                    for i in range(clicks):
                        if self.monitor and self.monitor.aborted:
                            return False, "aborted during click"
                        vp.button(btn, True)
                        time.sleep(0.02)
                        vp.button(btn, False)
                        vp.roundtrip()
                        if i + 1 < clicks:
                            time.sleep(0.07)
                    return True, f"clicked ({x}, {y}) [{kind_s}]"
        except Exception:
            pass

        if self.monitor and self.monitor.aborted:
            return False, "aborted during click"

        wp = waypilot_bin()
        if wp:
            try:
                r = subprocess.run(
                    [wp, "pointer", "click", "--button", btn, "--count", str(clicks)],
                    capture_output=True, text=True, timeout=2.5,
                )
                if r.returncode == 0:
                    return True, f"clicked ({x}, {y}) [{kind_s}]"
                err = (r.stderr or r.stdout).strip()
                if "aborted" in err.lower():
                    if self.monitor:
                        self.monitor.trigger_abort(err)
                    return False, err
            except Exception:
                pass

        if self.monitor and self.monitor.aborted:
            return False, "aborted during click"

        if not shutil.which("wlrctl"):
            return False, "wlrctl not installed and Wayland virtual pointer unavailable"

        for i in range(clicks):
            r = subprocess.run(["wlrctl", "pointer", "click", btn], capture_output=True, text=True, timeout=2.5)
            if r.returncode != 0:
                return False, f"wlrctl pointer click failed: {(r.stderr or r.stdout).strip()}"
            if i + 1 < clicks:
                time.sleep(0.08)
        return True, f"clicked ({x}, {y}) [{kind_s}]"

    def drag(
        self,
        x1: int,
        y1: int,
        x2: int,
        y2: int,
        *,
        button: str = "left",
        duration_s: float = 0.35,
        expected_window_addr: str = "",
    ) -> tuple[bool, str]:
        """
        Native pure-Wayland drag-and-drop (`zwlr_virtual_pointer_v1`):
        clamps endpoints to monitors once, glides smoothly to (x1, y1), verifies window focus,
        presses button, interpolates absolute logical motion (immune to libinput pointer accel!)
        while checking human mouse takeover on EVERY step, and guarantees release on exit!
        """
        if self.dry_run:
            return True, f"[dry-run] drag(({x1},{y1}) -> ({x2},{y2}), button={button})"
        if self.window_changed(expected_window_addr):
            return False, "active window changed before drag — aborted safely"

        rects, (gx0, gy0, gw, gh) = self._monitor_bounds()
        sx, sy = self._clamp_point(x1, y1, rects)
        ex, ey = self._clamp_point(x2, y2, rects)
        ok, msg = self.move_cursor(sx, sy, smooth=True, mon_rects=rects)
        if not ok:
            return False, msg
        if self.window_changed(expected_window_addr):
            return False, "active window changed after cursor move — aborted safely"

        btn = button if button in ("left", "right", "middle") else "left"

        # Prefer zero-unsafe native Rust drag with Drop-guaranteed release & live takeover polling
        wp = waypilot_bin()
        if wp:
            if self.monitor and self.monitor.aborted:
                return False, "aborted before drag"
            dur_ms = int(max(80, min(2000, round(float(duration_s) * 1000))))
            cmd = [
                wp, "pointer", "drag",
                "--from", f"{sx},{sy}",
                "--to", f"{ex},{ey}",
                "--extent", f"{gx0},{gy0},{gw},{gh}",
                "--button", btn,
                "--duration-ms", str(dur_ms),
            ]
            if self.monitor and self.monitor.enable_mouse_takeover:
                cmd.extend(["--watch-takeover", "--threshold-px", str(max(self.monitor.threshold_px, 16.0))])
            if self.monitor:
                self.monitor.suspend_mouse_takeover(True)
            try:
                r = subprocess.run(cmd, capture_output=True, text=True, timeout=max(3.5, float(duration_s) + 2.5))
            except Exception:
                r = None
            finally:
                if self.monitor:
                    self.monitor.suspend_mouse_takeover(False)
            if self.monitor and self.monitor.aborted:
                return False, self.monitor.reason or "aborted during drag (mouse button safely released)"
            if r is not None:
                if r.returncode == 0:
                    return True, f"dragged ({sx}, {sy}) -> ({ex}, {ey}) [{btn}]"
                err = (r.stderr or r.stdout).strip()
                if "takeover" in err.lower() or "aborted" in err.lower():
                    if self.monitor:
                        self.monitor.trigger_abort(err)
                    return False, err

        if self.monitor and self.monitor.aborted:
            return False, "aborted during drag"

        steps = max(10, min(32, int(max(abs(ex - sx), abs(ey - sy)) // 25) + 10))
        step_sleep = max(0.008, min(0.04, float(duration_s) / steps))

        try:
            with WaylandVirtualPointer() as vp:
                if not vp.connect():
                    return False, "Wayland zwlr_virtual_pointer_v1 unavailable for drag"
                if self.monitor:
                    self.monitor.mark_ai_cursor_move(sx, sy, grace_s=0.30)
                vp.button(btn, True)
                vp.roundtrip()
                time.sleep(0.05)

                last_x, last_y = sx, sy
                for i in range(1, steps + 1):
                    if self._check_human_takeover(last_x, last_y, "drag"):
                        return False, "aborted during drag (mouse button safely released)"
                    t = i / steps
                    # Smoothstep ease-in-out curve for reliable drag threshold detection
                    e = t * t * (3.0 - 2.0 * t)
                    ix = int(round(sx + (ex - sx) * e))
                    iy = int(round(sy + (ey - sy) * e))
                    if self.monitor:
                        self.monitor.mark_ai_cursor_move(ix, iy, grace_s=0.22)
                    vp.motion_absolute(ix - gx0, iy - gy0, gw, gh)
                    last_x, last_y = ix, iy
                    time.sleep(step_sleep)

                if self._check_human_takeover(last_x, last_y, "drag"):
                    return False, "aborted during drag (mouse button safely released)"
                vp.button(btn, False)
                vp.roundtrip()
                if self.monitor:
                    self.monitor.mark_ai_cursor_move(ex, ey, grace_s=0.22)
        except Exception as e:
            return False, f"Wayland drag failed: {e}"
        return True, f"dragged ({sx}, {sy}) -> ({ex}, {ey}) [{btn}]"

    def click_element(
        self,
        x: int,
        y: int,
        *,
        el: UIElement | None = None,
        button: str = "left",
        double: bool = False,
        triple: bool = False,
        expected_window_addr: str = "",
    ) -> tuple[bool, str]:
        """
        Unified focus-safe click: tries direct CDP DOM or AT-SPI2 semantic action first
        (immune to HiDPI/pixel drift), then seamlessly falls back to Wayland pointer click.
        """
        if not self.dry_run and self.window_changed(expected_window_addr):
            return False, "active window changed before click — aborted safely"
        if not self.dry_run and not triple and el is not None and el.source == "cdp" and button in ("left", "right"):
            ok, msg = cdp_click_element(el, double=double, right=(button == "right"))
            if ok:
                return True, msg
        if not self.dry_run and button == "left" and not double and not triple and el is not None and el.source == "atspi":
            ok, msg = atspi_invoke_click(el)
            if ok:
                return True, msg
        return self.click(x, y, button=button, double=double, triple=triple, expected_window_addr=expected_window_addr)

    def type_into_element(
        self,
        text: str,
        *,
        target_pos: tuple[int, int] | None = None,
        el: UIElement | None = None,
        expected_window_addr: str = "",
        submit: bool = False,
    ) -> tuple[bool, str]:
        """
        Unified focus-safe text entry: tries direct CDP DOM fill (React/SPA safe) or AT-SPI2
        EditableText with read-back verification (plus focus confirmation before submit), safely
        clears partial mutations before falling back to pointer click + `wtype`.
        """
        if not self.dry_run and self.window_changed(expected_window_addr):
            return False, "active window changed before typing — aborted safely"

        if target_pos is not None:
            cx, cy = target_pos
            if not self.dry_run and el is not None and el.source == "cdp" and el.editable and not el.sensitive:
                ok_cdp, msg_cdp = cdp_fill_element(el, text, submit=submit)
                if ok_cdp:
                    return True, msg_cdp
            if not self.dry_run and el is not None and el.source == "atspi" and el.editable and not el.sensitive:
                st, msg, focused = atspi_set_text(el, text, focus=submit)
                if st == "ok":
                    if not submit:
                        return True, msg
                    if not focused:
                        ok_c, msg_c = self.click(cx, cy)
                        if not ok_c:
                            return False, f"{msg}; could not focus for submit: {msg_c}"
                        time.sleep(0.06)
                    if self.window_changed(expected_window_addr):
                        return False, "active window changed before submit — aborted safely"
                    time.sleep(0.04)
                    ok_ret, msg_ret = self.press_key("Return")
                    if not ok_ret:
                        return False, f"{msg}; submit Return failed: {msg_ret}"
                    return True, f"{msg} + Return"
                if st == "mutated":
                    # Field partially mutated (e.g. autocomplete/maxlength) — clear before wtype to prevent double text!
                    ok_c, msg_c = self.click(cx, cy)
                    if not ok_c:
                        return False, msg_c
                    time.sleep(0.08)
                    self.press_key("Ctrl+a")
                    time.sleep(0.03)
                    self.press_key("BackSpace")
                    time.sleep(0.03)
                else:
                    ok_c, msg_c = self.click(cx, cy)
                    if not ok_c:
                        return False, msg_c
                    time.sleep(0.1)
            else:
                ok_c, msg_c = self.click(cx, cy)
                if not ok_c:
                    return False, msg_c
                if not self.dry_run:
                    time.sleep(0.1)

        return self.type_text(text, expected_window_addr=expected_window_addr, submit=submit)

    def scroll(self, direction: str = "down", amount: int = 4, pos: tuple[int, int] | None = None) -> tuple[bool, str]:
        if direction not in ("up", "down", "left", "right"):
            direction = "down"
        if pos is not None:
            ok_m, msg_m = self.move_cursor(pos[0], pos[1], smooth=True)
            if not ok_m:
                return False, msg_m
        if self.dry_run:
            return True, f"[dry-run] scroll({direction}, {amount})"
        amount = max(1, min(int(amount), 15))

        # Prefer pure-Wayland virtual pointer wheel scroll (zero forks), falling back to wlrctl
        try:
            with WaylandVirtualPointer() as vp:
                if vp.connect():
                    dy = -amount if direction == "up" else (amount if direction == "down" else 0)
                    dx = -amount if direction == "left" else (amount if direction == "right" else 0)
                    vp.scroll(dy_steps=dy, dx_steps=dx)
                    return True, f"scrolled {direction} ({amount})"
        except Exception:
            pass

        wp = waypilot_bin()
        if wp:
            try:
                dy = -amount if direction == "up" else (amount if direction == "down" else 0)
                dx = -amount if direction == "left" else (amount if direction == "right" else 0)
                r = subprocess.run(
                    [wp, "pointer", "scroll", "--dy", str(dy), "--dx", str(dx)],
                    capture_output=True, text=True, timeout=2.5,
                )
                if r.returncode == 0:
                    return True, f"scrolled {direction} ({amount})"
            except Exception:
                pass

        if shutil.which("wlrctl"):
            # wlrctl pointer scroll <dy> <dx> (positive dy=down, positive dx=right)
            step = amount * 40
            if direction == "up":
                cmd = ["wlrctl", "pointer", "scroll", str(-step), "0"]
            elif direction == "down":
                cmd = ["wlrctl", "pointer", "scroll", str(step), "0"]
            elif direction == "left":
                cmd = ["wlrctl", "pointer", "scroll", "0", str(-step)]
            else:
                cmd = ["wlrctl", "pointer", "scroll", "0", str(step)]
            r = subprocess.run(cmd, capture_output=True, text=True, timeout=2.5)
            if r.returncode == 0:
                return True, f"scrolled {direction} ({amount})"

        key_name = {"up": "Prior", "down": "Next", "left": "Left", "right": "Right"}.get(direction, "Next")
        return self.press_key(key_name)

    def window_changed(self, expected_window_addr: str) -> bool:
        if not expected_window_addr:
            return False
        aw = hypr_request("activewindow", as_json=True) or {}
        return isinstance(aw, dict) and bool(aw.get("address")) and aw["address"] != expected_window_addr

    def type_text(self, text: str, *, expected_window_addr: str = "", submit: bool = False) -> tuple[bool, str]:
        clean = re.sub(r"[\x00-\x08\x0b-\x1f\x7f]", "", text or "")
        if self.dry_run:
            return True, f"[dry-run] type_text({len(clean)} chars, submit={submit})"
        if not shutil.which("wtype"):
            return False, "wtype not installed (install with: sudo apt install -y wtype)"

        lines = clean.split("\n")
        for li, line in enumerate(lines):
            for offset in range(0, len(line), 32):
                if self._private_prompt():
                    return False, PRIVATE_PROMPT
                if self.monitor and self.monitor.aborted:
                    return False, "aborted during typing"
                if self.window_changed(expected_window_addr):
                    return False, "active window changed mid-typing — aborted safely"
                chunk = line[offset:offset + 32]
                with agent_typing(len(chunk)):
                    r = subprocess.run(["wtype", "--", chunk], capture_output=True, text=True, timeout=4)
                if r.returncode != 0:
                    return False, f"wtype failed: {(r.stderr or r.stdout).strip()}"
            if li + 1 < len(lines):
                if self.window_changed(expected_window_addr):
                    return False, "active window changed before newline — aborted safely"
                with agent_typing():
                    subprocess.run(["wtype", "-k", "Return"], capture_output=True, timeout=2)

        if submit:
            if self.window_changed(expected_window_addr):
                return False, "active window changed before submit — aborted safely"
            time.sleep(0.05)
            self.press_key("Return")
        return True, f"typed {len(clean)} chars" + (" + Return" if submit else "")

    def _private_prompt(self) -> bool:
        """A password prompt, form or screen-share question has the keyboard: it is the person's to answer."""
        try:
            from .perception import private_prompt
            return bool(private_prompt())
        except Exception:
            return False

    def _layer_has_keyboard(self) -> bool:
        try:
            from .perception import keyboard_focus
            return keyboard_focus(active={}).get("kind") in ("obuntu-ui", "obuntu-layer")
        except Exception:
            return False

    def press_key(self, combo: str) -> tuple[bool, str]:
        if self.dry_run:
            return True, f"[dry-run] press_key({combo})"
        parts = [p.strip() for p in re.split(r"[+\s]+", combo.strip()) if p.strip()]
        if not parts:
            return False, "empty key combo"

        mods_raw = [p.lower() for p in parts[:-1]]
        key_raw = parts[-1]
        key_norm = KEY_ALIASES.get(key_raw.lower(), key_raw)
        if re.fullmatch(r"f(?:[1-9]|1[0-2])", key_raw.lower()):
            key_norm = key_raw.upper()
        # Normalize single ASCII letters when modifiers are present (Ctrl+L -> ctrl + l)
        elif mods_raw and len(key_norm) == 1 and key_norm.isalpha():
            key_norm = key_norm.lower()

        norm_mods = {MOD_HYPR[m] for m in mods_raw if m in MOD_HYPR}

        # Security policy: block SUPER compositor escapes, VT switching & privileged keysyms
        if any(m in BLOCKED_MODS for m in mods_raw):
            return False, f"blocked compositor-privileged shortcut '{combo}'"
        if key_norm.lower().startswith(("super_", "meta_", "xf86switch_vt_", "xf86poweroff")):
            return False, f"blocked privileged keysym '{combo}'"
        if "CTRL" in norm_mods and "ALT" in norm_mods and re.fullmatch(r"F(?:[1-9]|1[0-2])", key_norm):
            return False, f"blocked VT-switch shortcut '{combo}'"

        if self._private_prompt():
            return False, PRIVATE_PROMPT

        # Rate-limit Escape presses so the agent can never trigger its own Double-Escape kill switch
        if key_norm == "Escape":
            now = time.monotonic()
            if now - self._last_escape_sent < 0.75:
                time.sleep(0.75 - (now - self._last_escape_sent))
            self._last_escape_sent = time.monotonic()

        aw = hypr_request("activewindow", as_json=True) or {}
        addr = aw.get("address", "") if isinstance(aw, dict) else ""
        hmods = " ".join(sorted(norm_mods))
        # Hyprland's sendshortcut goes to a WINDOW (the active one), but while an Obuntu panel holds
        # the keyboard the active window is the app underneath: Ctrl+A / Backspace meant for the AI
        # Hub search box went to that app. Keys then go through wtype, which types into whatever
        # surface really has the keyboard.
        if addr and self._layer_has_keyboard():
            addr = ""
        if addr:
            # Every key the agent sends (Pilot, or an MCP client closing a popup with Escape) is
            # marked: Hyprland's non-consuming Escape bind sees synthetic keys too, and they must
            # never count toward the person's Esc Esc emergency stop.
            with agent_typing():
                ok, _ = hypr_dispatch(f"sendshortcut {hmods}, {key_norm}, address:{addr}")
            if ok:
                return True, f"sent shortcut {combo}"

        if shutil.which("wtype"):
            cmd = ["wtype"]
            wmods = [MOD_WTYPE[m] for m in mods_raw if m in MOD_WTYPE]
            for wm in wmods:
                cmd.extend(["-M", wm])
            cmd.extend(["-k", key_norm])
            for wm in reversed(wmods):
                cmd.extend(["-m", wm])
            with agent_typing():
                r = subprocess.run(cmd, capture_output=True, text=True, timeout=3)
            if r.returncode == 0:
                return True, f"pressed {combo}"

        return False, f"could not send key combo '{combo}'"

    # ------------------------------------------------------------------
    # Deterministic Weak-Model Helpers (1-step OS actions!)
    # ------------------------------------------------------------------

    def focus_window(self, query: str, windows: list[dict[str, Any]]) -> tuple[bool, str]:
        q = query.strip().lower()
        if not q:
            return False, "empty window query"
        best = None
        for w in windows:
            cls = str(w.get("class", "")).lower()
            tit = str(w.get("title", "")).lower()
            if q == cls or q in cls or q in tit:
                best = w
                break
        if not best:
            return False, f"no open window matching '{query}'"
        if self.dry_run:
            return True, f"[dry-run] focus_window({best['class']})"
        addr = best.get("address")
        if addr:
            # Hyprland answers "ok" even when something steals focus straight back, so check
            # what is really active instead of trusting the dispatch (a false "ok" made Pilot loop).
            thief = ""
            for _attempt in range(2):
                ok, _ = hypr_dispatch(f"focuswindow address:{addr}")
                if not ok:
                    break
                if _agentd_wait_focused(addr, 0.3) is not None:
                    time.sleep(0.05)  # a thief usually strikes within a frame or two: re-check once
                    aw = hypr_request("activewindow", as_json=True) or {}
                    if isinstance(aw, dict) and aw.get("address") == addr:
                        return True, f"focused {best['class']} (\"{best['title'][:40]}\")"
                    thief = str(aw.get("class", "") if isinstance(aw, dict) else "")
                    continue
                for _ in range(6):
                    time.sleep(0.05)
                    aw = hypr_request("activewindow", as_json=True) or {}
                    if isinstance(aw, dict) and aw.get("address") == addr:
                        return True, f"focused {best['class']} (\"{best['title'][:40]}\")"
                    thief = str(aw.get("class", "") if isinstance(aw, dict) else "")
            if thief:
                # The agent's own host window grabbed focus back. One more try after a short pause
                # (no loop), then say plainly what happened.
                time.sleep(0.25)
                hypr_dispatch(f"focuswindow address:{addr}")
                time.sleep(0.15)
                aw = hypr_request("activewindow", as_json=True) or {}
                if isinstance(aw, dict) and aw.get("address") == addr:
                    return True, f"focused {best['class']} (\"{best['title'][:40]}\") on the second try"
                return False, (f"'{best['class']}' was focused but '{thief}' took focus straight back (tried twice); "
                               "do not retry focus_window, click inside the target window instead")
        return False, f"failed to focus '{query}'"

    def open_app(self, name: str, windows: list[dict[str, Any]]) -> tuple[bool, str]:
        q = name.strip().lower()
        if not q:
            return False, "empty app name"

        # Apps first: mail / calendar / music / chat / notes / settings resolve to what is installed
        # (native app, then Obuntu web app, then an obuntu-* panel; a website only if nothing fits).
        choice = None
        try:
            from .apps import resolve as _resolve_app
            choice = _resolve_app(q)
        except Exception:
            choice = None
        if choice is not None:
            if choice.kind in ("app", "webapp"):
                ok, msg = self.focus_window(choice.label.lower(), windows)
                if ok:
                    return True, f"already running -> {msg}"
            if choice.kind == "url":
                return self.open_url(choice.argv[-1])
            if self.dry_run:
                return True, f"[dry-run] open_app({choice.shell()}) ({choice.reason})"
            ok, _ = hypr_dispatch(f"exec {A11Y_ENV_PREFIX} {choice.shell()}")
            if not ok:
                subprocess.Popen(choice.argv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                 start_new_session=True)
            time.sleep(0.75)
            # `hyprctl dispatch exec` succeeds even when the launcher then fails (gtk-launch exits
            # without a window): if no new window shows up, start the entry's own Exec line directly.
            if choice.kind in ("app", "webapp") and choice.argv[:1] == ["gtk-launch"] and not self._window_appeared(windows):
                fallback = self._direct_launch_argv(choice)
                if fallback:
                    subprocess.Popen(["env", "ACCESSIBILITY_ENABLED=1", "GNOME_ACCESSIBILITY=1",
                                      "QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1", *fallback],
                                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                     stdin=subprocess.DEVNULL, start_new_session=True)
                    time.sleep(0.75)
                    return True, f"launched {choice.label} directly ({choice.reason})"
            return True, f"launched {choice.label} ({choice.reason})"

        ok, msg = self.focus_window(q, windows)
        if ok:
            return True, f"already running -> {msg}"

        exec_cmd = APP_ALIASES.get(q)

        # Restrict app launches to curated aliases + installed GUI .desktop files (never arbitrary PATH binaries!)
        if not exec_cmd:
            desk = self._find_desktop_exec(q)
            if desk:
                exec_cmd = f"{A11Y_ENV_PREFIX} {desk}"

        if not exec_cmd:
            from .app_resolve import not_an_app_message
            return False, not_an_app_message(name, windows)
        if self.dry_run:
            return True, f"[dry-run] open_app({exec_cmd})"

        ok, _ = hypr_dispatch(f"exec {exec_cmd}")
        if not ok:
            subprocess.Popen(["bash", "-lc", exec_cmd], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(0.75)
        return True, f"launched '{name}'"

    @staticmethod
    def _window_appeared(before: list[dict[str, Any]], wait: float = 3.0) -> bool:
        """True once Hyprland reports a window that was not in `before` (waits up to `wait` s)."""
        known = {w.get("address") for w in (before or [])}
        end = time.time() + wait
        while True:
            try:
                now = hypr_request("clients", as_json=True) or []
            except Exception:
                return True   # cannot tell: do not start a second copy
            if not isinstance(now, list):
                return True
            if any(w.get("address") not in known for w in now):
                return True
            if time.time() >= end:
                return False
            time.sleep(0.4)

    @staticmethod
    def _direct_launch_argv(choice) -> list[str]:
        try:
            from .apps import scan_apps, direct_argv
            stem = choice.argv[-1]
            for a in scan_apps():
                if a.id == f"{stem}.desktop" or a.id == stem:
                    return direct_argv(a)
        except Exception:
            pass
        return []

    def open_url(self, url: str) -> tuple[bool, str]:
        u = url.strip()
        if not u:
            return False, "empty URL"
        if not re.match(r"^[a-zA-Z][a-zA-Z0-9+.-]*://", u):
            u = "https://" + u
        if not u.lower().startswith(("http://", "https://")):
            return False, f"blocked non-HTTP URL scheme: {u[:40]}"
        # Apps first: a site's home page opens its installed app / Obuntu web app instead, unless
        # the person named the site in the task (task_goal is set by the Pilot loops).
        goal = str(getattr(self, "task_goal", "") or "").lower()
        if goal:
            try:
                from urllib.parse import urlparse as _up
                from .apps import app_for_url
                host = (_up(u).hostname or "").lower().removeprefix("www.")
                choice = app_for_url(u)
                if choice is not None and host and host not in goal:
                    if self.dry_run:
                        return True, f"[dry-run] open_app({choice.shell()}) ({choice.reason})"
                    ok_a, _ = hypr_dispatch(f"exec {A11Y_ENV_PREFIX} {choice.shell()}")
                    if not ok_a:
                        subprocess.Popen(choice.argv, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                    time.sleep(0.75)
                    return True, f"opened {choice.label} ({choice.reason})"
            except Exception:
                pass
        if self.dry_run:
            return True, f"[dry-run] open_url({u})"
        # Route into active loopback CDP browser when it is focused or no competing non-CDP browser is focused
        try:
            from .browser_cdp import discover_cdp_port, is_chromium_window, open_tab
            from .recipes import window_group
            port = discover_cdp_port()
            if port is not None:
                aw = hypr_request("activewindow", as_json=True) or {}
                cls = str(aw.get("class", "")) if isinstance(aw, dict) else ""
                # Only reuse CDP when the user is looking at a normal Chromium *browser*
                # window. Never open into a web-app window (Teams, Outlook: class has
                # "__" like brave-teams.microsoft.com__-Default) or when another app is
                # focused: then the link goes to the user's default browser (Zen).
                is_app_window = "__" in cls or cls.endswith("-Default") and "." in cls
                if window_group(cls) == "browser" and is_chromium_window(cls) and not is_app_window:
                    ok_t, msg_t = open_tab(u, port=port)
                    if ok_t:
                        time.sleep(0.55)
                        return True, msg_t
        except Exception:
            pass
        subprocess.Popen(["xdg-open", u], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(0.8)
        return True, f"opened URL {u}"

    @staticmethod
    def _find_desktop_exec(query: str) -> str | None:
        dirs = [
            pathlib.Path.home() / ".local/share/applications",
            pathlib.Path("/usr/local/share/applications"),
            pathlib.Path("/usr/share/applications"),
        ]
        for d in dirs:
            if not d.is_dir():
                continue
            for fp in d.glob("*.desktop"):
                try:
                    cp = configparser.ConfigParser(interpolation=None, strict=False)
                    cp.read(fp, encoding="utf-8")
                    if not cp.has_section("Desktop Entry"):
                        continue
                    ent = cp["Desktop Entry"]
                    if ent.get("NoDisplay", "").lower() == "true":
                        continue
                    nm = ent.get("Name", "").lower()
                    gen = ent.get("GenericName", "").lower()
                    stem = fp.stem.lower()
                    if query == stem or query == nm or query in nm or query in stem or (gen and query in gen):
                        ex = ent.get("Exec", "")
                        ex = re.sub(r"\s+%[a-zA-Z]", "", ex).strip()
                        if ex:
                            return ex
                except Exception:
                    continue
        return None


# Curated launch commands for generic app names the models use ("browser", "settings", "terminal" ...).
APP_ALIASES: dict[str, str] = {
    "browser": "obuntu-launch browser",
    "web": "obuntu-launch browser",
    "brave": f"{A11Y_ENV_PREFIX} brave-browser --force-renderer-accessibility",
    "firefox": f"{A11Y_ENV_PREFIX} firefox",
    "chrome": f"{A11Y_ENV_PREFIX} google-chrome-stable --force-renderer-accessibility",
    "chromium": f"{A11Y_ENV_PREFIX} chromium-browser --force-renderer-accessibility",
    "terminal": "footclient || foot",
    "foot": "footclient || foot",
    "files": "obuntu-launch files",
    "file manager": "obuntu-launch files",
    "flea": "flea --gui",
    "thunar": f"{A11Y_ENV_PREFIX} thunar",
    "editor": "footclient -e nvim",
    "nvim": "footclient -e nvim",
    "vscode": f"{A11Y_ENV_PREFIX} code --force-renderer-accessibility",
    "code": f"{A11Y_ENV_PREFIX} code --force-renderer-accessibility",
    "settings": "obuntu-menu setup",
    "menu": "obuntu-menu",
    "ai hub": "obuntu-ai panel",
    "monitor": "footclient --app-id=obuntu-float -e btop",
    "btop": "footclient --app-id=obuntu-float -e btop",
}


def resolve_app_command(query: str) -> tuple[str, str] | None:
    """Shell command + label for `query`: installed-app intents (apps.resolve), then the curated aliases,
    then installed GUI .desktop entries. Never arbitrary PATH binaries. Shared by the foreground and the
    background (out-of-sight) Pilot so both understand "browser", "settings", "mail", ..."""
    q = str(query or "").strip().lower()
    if not q:
        return None
    try:
        from .apps import resolve as _resolve_app
        choice = _resolve_app(q)
    except Exception:
        choice = None
    if choice is not None and choice.kind in ("app", "webapp", "command"):
        return f"{A11Y_ENV_PREFIX} {choice.shell()}", choice.label
    if q in APP_ALIASES:
        return APP_ALIASES[q], q
    desk = WaylandActuator._find_desktop_exec(q)
    if desk:
        return f"{A11Y_ENV_PREFIX} {desk}", q
    return None


# ---- Pilot's own input never counts as the person taking over ---------------------------
def _as_own_input(fn):
    import functools

    @functools.wraps(fn)
    def wrapper(self, *a, **kw):
        mon = getattr(self, "monitor", None)
        if mon is None or not hasattr(mon, "own_input"):
            return fn(self, *a, **kw)
        with mon.own_input():
            return fn(self, *a, **kw)
    return wrapper


# ---- never act on a locked screen -------------------------------------------------------------
# hyprlock hides every other surface: a key or a click would land in the password box or nowhere. Every
# input method refuses while the lock screen is up (even in dry-run, so the answer is the same everywhere)
# and says why; nothing is queued, the agent is told it is paused and resumes after the owner unlocks.
def _refuse_when_locked(fn):
    import functools

    @functools.wraps(fn)
    def wrapper(self, *a, **kw):
        import lockstate
        if lockstate.is_locked():
            return False, lockstate.refusal()
        return fn(self, *a, **kw)
    return wrapper


for _name in ("move_cursor", "hover", "click", "drag", "click_element", "type_into_element", "scroll",
              "type_text", "press_key", "focus_window", "open_app", "open_url"):
    if hasattr(WaylandActuator, _name):
        setattr(WaylandActuator, _name, _refuse_when_locked(_as_own_input(getattr(WaylandActuator, _name))))
