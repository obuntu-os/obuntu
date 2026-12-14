"""
Pure-Wayland, Zero-Daemon Input Actuator & Deterministic OS Helpers for Hyprland.

Security & CE+ design:
  - ZERO /dev/uinput, ZERO ydotoold, ZERO evdev, ZERO kernel-level TTY key injection!
  - Pointer: direct Hyprland UNIX socket `movecursor X Y` + Wayland-native `wlrctl pointer click/scroll`
    (`zwlr_virtual_pointer_v1`, scoped strictly to the Wayland compositor, 0 MB idle RAM).
  - Text: native Wayland `wtype` (zwp_virtual_keyboard — UK `gb` & Unicode safe) in focus-verified
    32-char chunks, stripping ASCII control characters.
  - Keys: Hyprland `sendshortcut` targeted to active window; blocks SUPER, VT-switching, and
    Super_*/XF86Switch_VT_*; normalizes letter case when modifiers are held; rate-limits Escape >=750ms.
  - App launches: restricted strictly to curated alias_map + installed `.desktop` GUI entries
    (never arbitrary PATH system binaries like poweroff/reboot), with per-process a11y env.
"""
from __future__ import annotations

import configparser
import pathlib
import re
import shutil
import subprocess
import time
from typing import Any

from . import UIElement
from .hypr_ipc import hypr_dispatch, hypr_request
from .perception import atspi_invoke_click, atspi_set_text
from .safety import HumanOverrideMonitor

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
A11Y_ENV_PREFIX = "env ACCESSIBILITY_ENABLED=1 GNOME_ACCESSIBILITY=1 QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1"


class WaylandActuator:
    def __init__(self, monitor: HumanOverrideMonitor | None = None, dry_run: bool = False):
        self.monitor = monitor
        self.dry_run = dry_run
        self._last_escape_sent = 0.0

    def close(self) -> None:
        pass

    def move_cursor(self, x: int, y: int) -> tuple[bool, str]:
        if self.dry_run:
            return True, f"[dry-run] move_cursor({x}, {y})"
        if self.monitor:
            self.monitor.mark_ai_cursor_move(x, y, grace_s=0.35)
        ok, _ = hypr_dispatch(f"movecursor {x} {y}")
        if ok:
            time.sleep(0.03)
            if self.monitor:
                self.monitor.mark_ai_cursor_move(x, y, grace_s=0.22)
            return True, f"moved cursor to ({x}, {y})"
        return False, "Hyprland movecursor failed (not running under Hyprland?)"

    def click(self, x: int, y: int, *, button: str = "left", double: bool = False) -> tuple[bool, str]:
        ok, msg = self.move_cursor(x, y)
        if not ok:
            return False, msg
        if self.dry_run:
            return True, f"[dry-run] click({x}, {y}, button={button}, double={double})"

        btn = button if button in ("left", "right", "middle") else "left"
        if not shutil.which("wlrctl"):
            return False, "wlrctl not installed (install with: sudo apt install -y wlrctl)"

        clicks = 2 if double else 1
        for i in range(clicks):
            r = subprocess.run(["wlrctl", "pointer", "click", btn], capture_output=True, text=True, timeout=2.5)
            if r.returncode != 0:
                return False, f"wlrctl pointer click failed: {(r.stderr or r.stdout).strip()}"
            if i + 1 < clicks:
                time.sleep(0.08)
        return True, f"clicked ({x}, {y}) [{btn}{', double' if double else ''}]"

    def click_element(
        self,
        x: int,
        y: int,
        *,
        el: UIElement | None = None,
        button: str = "left",
        double: bool = False,
        expected_window_addr: str = "",
    ) -> tuple[bool, str]:
        """
        Unified focus-safe click: tries direct AT-SPI2 semantic action for single left-clicks
        first (immune to HiDPI/pixel drift), then seamlessly falls back to Wayland pointer click.
        """
        if not self.dry_run and self.window_changed(expected_window_addr):
            return False, "active window changed before click — aborted safely"
        if not self.dry_run and button == "left" and not double and el is not None and el.source == "atspi":
            ok, msg = atspi_invoke_click(el)
            if ok:
                return True, msg
        return self.click(x, y, button=button, double=double)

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
        Unified focus-safe text entry: tries direct AT-SPI2 EditableText with read-back
        verification (plus focus confirmation before submit), safely clears partial mutations
        before falling back to pointer click + `wtype`.
        """
        if not self.dry_run and self.window_changed(expected_window_addr):
            return False, "active window changed before typing — aborted safely"

        if target_pos is not None:
            cx, cy = target_pos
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
            self.move_cursor(pos[0], pos[1])
        if self.dry_run:
            return True, f"[dry-run] scroll({direction}, {amount})"
        amount = max(1, min(int(amount), 15))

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
                if self.monitor and self.monitor.aborted:
                    return False, "aborted during typing"
                if self.window_changed(expected_window_addr):
                    return False, "active window changed mid-typing — aborted safely"
                chunk = line[offset:offset + 32]
                r = subprocess.run(["wtype", "--", chunk], capture_output=True, text=True, timeout=4)
                if r.returncode != 0:
                    return False, f"wtype failed: {(r.stderr or r.stdout).strip()}"
            if li + 1 < len(lines):
                if self.window_changed(expected_window_addr):
                    return False, "active window changed before newline — aborted safely"
                subprocess.run(["wtype", "-k", "Return"], capture_output=True, timeout=2)

        if submit:
            if self.window_changed(expected_window_addr):
                return False, "active window changed before submit — aborted safely"
            time.sleep(0.05)
            self.press_key("Return")
        return True, f"typed {len(clean)} chars" + (" + Return" if submit else "")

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

        # Rate-limit Escape presses so the agent can never trigger its own Double-Escape kill switch
        if key_norm == "Escape":
            now = time.monotonic()
            if now - self._last_escape_sent < 0.75:
                time.sleep(0.75 - (now - self._last_escape_sent))
            self._last_escape_sent = time.monotonic()

        aw = hypr_request("activewindow", as_json=True) or {}
        addr = aw.get("address", "") if isinstance(aw, dict) else ""
        hmods = " ".join(sorted(norm_mods))
        if addr:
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
        if best.get("address"):
            ok, _ = hypr_dispatch(f"focuswindow address:{best['address']}")
            if ok:
                time.sleep(0.15)
                return True, f"focused {best['class']} (\"{best['title'][:40]}\")"
        return False, f"failed to focus '{query}'"

    def open_app(self, name: str, windows: list[dict[str, Any]]) -> tuple[bool, str]:
        q = name.strip().lower()
        if not q:
            return False, "empty app name"

        ok, msg = self.focus_window(q, windows)
        if ok:
            return True, f"already running -> {msg}"

        alias_map = {
            "browser": "obuntu-launch browser",
            "web": "obuntu-launch browser",
            "brave": f"{A11Y_ENV_PREFIX} brave-browser --force-renderer-accessibility",
            "firefox": f"{A11Y_ENV_PREFIX} firefox",
            "chrome": f"{A11Y_ENV_PREFIX} google-chrome-stable --force-renderer-accessibility",
            "chromium": f"{A11Y_ENV_PREFIX} chromium-browser --force-renderer-accessibility",
            "terminal": "footclient || foot",
            "foot": "footclient || foot",
            "files": f"{A11Y_ENV_PREFIX} thunar",
            "file manager": f"{A11Y_ENV_PREFIX} thunar",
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
        exec_cmd = alias_map.get(q)

        # Restrict app launches to curated aliases + installed GUI .desktop files (never arbitrary PATH binaries!)
        if not exec_cmd:
            desk = self._find_desktop_exec(q)
            if desk:
                exec_cmd = f"{A11Y_ENV_PREFIX} {desk}"

        if not exec_cmd:
            return False, f"could not find desktop app '{name}'"
        if self.dry_run:
            return True, f"[dry-run] open_app({exec_cmd})"

        ok, _ = hypr_dispatch(f"exec {exec_cmd}")
        if not ok:
            subprocess.Popen(["bash", "-lc", exec_cmd], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(0.75)
        return True, f"launched '{name}'"

    def open_url(self, url: str) -> tuple[bool, str]:
        u = url.strip()
        if not u:
            return False, "empty URL"
        if not re.match(r"^[a-zA-Z][a-zA-Z0-9+.-]*://", u):
            u = "https://" + u
        if not u.lower().startswith(("http://", "https://")):
            return False, f"blocked non-HTTP URL scheme: {u[:40]}"
        if self.dry_run:
            return True, f"[dry-run] open_url({u})"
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
