"""
Pure-Python Stdlib Wayland `zwlr_virtual_pointer_v1` Client for Obuntu.

Zero `/dev/uinput`, zero root/input-group privileges, zero background daemons,
zero third-party libraries — speaks the Wayland wire protocol directly over
`$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY` on-demand so Obuntu Computer Control gets:
  - True native Wayland mouse press, hold, drag-and-drop (`motion_absolute` / `motion`), and release
  - Left / right / middle single, double, and triple clicks
  - Smooth native pointer wheel scrolling (`axis_discrete` + `axis` + `axis_stop`)
  - Guaranteed button-release-on-close (`try/finally`) so an aborted drag NEVER
    leaves a mouse button stuck down!
"""
from __future__ import annotations

import os
import pathlib
import select
import socket
import struct
import time

# Linux evdev input button codes (standard across Wayland wl_pointer / zwlr_virtual_pointer_v1)
BTN_CODES = {
    "left": 0x110,    # 272 BTN_LEFT
    "right": 0x111,   # 273 BTN_RIGHT
    "middle": 0x112,  # 274 BTN_MIDDLE
}

STATE_RELEASED = 0
STATE_PRESSED = 1

# Wire protocol opcodes
WL_DISPLAY_ID = 1
WL_DISPLAY_SYNC = 0
WL_DISPLAY_GET_REGISTRY = 1
WL_DISPLAY_ERROR_EV = 0

WL_REGISTRY_BIND = 0
WL_REGISTRY_GLOBAL_EV = 0

WL_CALLBACK_DONE_EV = 0

ZWLR_MGR_CREATE_VIRTUAL_POINTER = 0
ZWLR_MGR_DESTROY = 1

ZWLR_VP_MOTION = 0
ZWLR_VP_MOTION_ABSOLUTE = 1
ZWLR_VP_BUTTON = 2
ZWLR_VP_AXIS = 3
ZWLR_VP_FRAME = 4
ZWLR_VP_AXIS_SOURCE = 5
ZWLR_VP_AXIS_STOP = 6
ZWLR_VP_AXIS_DISCRETE = 7
ZWLR_VP_DESTROY = 8


def _wl_str(s: str) -> bytes:
    raw = s.encode("utf-8") + b"\x00"
    pad = (4 - (len(raw) % 4)) % 4
    return struct.pack("=I", len(raw)) + raw + (b"\x00" * pad)


def _wl_msg(obj_id: int, opcode: int, payload: bytes = b"") -> bytes:
    size = 8 + len(payload)
    return struct.pack("=II", obj_id, (size << 16) | (opcode & 0xFFFF)) + payload


def _wl_fixed(val: float) -> int:
    """Converts float to Wayland 24.8 signed fixed-point integer."""
    return int(round(val * 256.0))


def wayland_socket_path() -> pathlib.Path | None:
    disp = os.environ.get("WAYLAND_DISPLAY", "").strip()
    if not disp:
        return None
    p = pathlib.Path(disp)
    if p.is_absolute():
        return p if p.is_socket() else None
    xdg = os.environ.get("XDG_RUNTIME_DIR", "").strip()
    if not xdg:
        return None
    full = pathlib.Path(xdg) / disp
    return full if full.is_socket() else None


class WaylandVirtualPointer:
    """
    On-demand Wayland `zwlr_virtual_pointer_v1` session (0 MB idle RAM).
    Always use as a context manager (`with WaylandVirtualPointer() as vp:`) so
    pressed buttons are released and the socket is closed cleanly on exit/abort.
    """

    def __init__(self, timeout_s: float = 1.5):
        self._timeout = timeout_s
        self._sock: socket.socket | None = None
        self._buf = bytearray()
        self._next_id = 2
        self._registry_id: int | None = None
        self._mgr_id: int | None = None
        self._vp_id: int | None = None
        self._held_buttons: set[int] = set()

    def _alloc_id(self) -> int:
        oid = self._next_id
        self._next_id += 1
        return oid

    def _now_ms(self) -> int:
        """Event time: the system's monotonic clock, like a real mouse. Never relative to this connection: each click
        opens a new one, so every click would claim to come milliseconds after the last. GTK menus then ignore the
        click as part of the one that opened them, and two separate clicks can count as a double-click."""
        return int(time.monotonic() * 1000.0) & 0xFFFFFFFF

    def _send(self, data: bytes) -> None:
        if self._sock is None:
            raise RuntimeError("WaylandVirtualPointer not connected")
        self._sock.sendall(data)

    def _read_events_until_callback(self, cb_id: int, globals_out: dict[str, tuple[int, int]] | None = None) -> None:
        assert self._sock is not None
        deadline = time.monotonic() + self._timeout
        while True:
            while len(self._buf) >= 8:
                obj_id, size_op = struct.unpack_from("=II", self._buf, 0)
                size = size_op >> 16
                opcode = size_op & 0xFFFF
                if size < 8:
                    raise RuntimeError("Malformed Wayland message header")
                if len(self._buf) < size:
                    break
                payload = bytes(self._buf[8:size])
                del self._buf[:size]

                if obj_id == WL_DISPLAY_ID and opcode == WL_DISPLAY_ERROR_EV and len(payload) >= 12:
                    err_obj, err_code, slen = struct.unpack_from("=III", payload, 0)
                    err_msg = payload[12:12 + max(0, slen - 1)].decode("utf-8", errors="ignore")
                    raise RuntimeError(f"Wayland protocol error (obj={err_obj}, code={err_code}): {err_msg}")

                if globals_out is not None and obj_id == self._registry_id and opcode == WL_REGISTRY_GLOBAL_EV and len(payload) >= 12:
                    g_name, slen = struct.unpack_from("=II", payload, 0)
                    iface = payload[8:8 + max(0, slen - 1)].decode("utf-8", errors="ignore")
                    off = 8 + ((slen + 3) & ~3)
                    if off + 4 <= len(payload):
                        g_ver = struct.unpack_from("=I", payload, off)[0]
                        globals_out[iface] = (g_name, g_ver)

                if obj_id == cb_id and opcode == WL_CALLBACK_DONE_EV:
                    return

            rem = deadline - time.monotonic()
            if rem <= 0:
                raise TimeoutError("Timed out waiting for Wayland roundtrip")
            rlist, _, _ = select.select([self._sock], [], [], rem)
            if not rlist:
                raise TimeoutError("Timed out waiting for Wayland roundtrip")
            chunk = self._sock.recv(8192)
            if not chunk:
                raise RuntimeError("Wayland compositor closed connection")
            self._buf.extend(chunk)

    def connect(self) -> bool:
        sock_path = wayland_socket_path()
        if sock_path is None:
            return False
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        s.settimeout(self._timeout)
        try:
            s.connect(str(sock_path))
            self._sock = s
            self._registry_id = self._alloc_id()
            cb_id = self._alloc_id()
            self._send(
                _wl_msg(WL_DISPLAY_ID, WL_DISPLAY_GET_REGISTRY, struct.pack("=I", self._registry_id))
                + _wl_msg(WL_DISPLAY_ID, WL_DISPLAY_SYNC, struct.pack("=I", cb_id))
            )
            globals_map: dict[str, tuple[int, int]] = {}
            self._read_events_until_callback(cb_id, globals_out=globals_map)
            mgr_entry = globals_map.get("zwlr_virtual_pointer_manager_v1")
            if mgr_entry is None:
                self.close()
                return False

            g_name, g_ver = mgr_entry
            self._mgr_id = self._alloc_id()
            self._vp_id = self._alloc_id()
            cb2 = self._alloc_id()
            bind_payload = (
                struct.pack("=I", g_name)
                + _wl_str("zwlr_virtual_pointer_manager_v1")
                + struct.pack("=II", min(g_ver, 2), self._mgr_id)
            )
            create_payload = struct.pack("=II", 0, self._vp_id)
            self._send(
                _wl_msg(self._registry_id, WL_REGISTRY_BIND, bind_payload)
                + _wl_msg(self._mgr_id, ZWLR_MGR_CREATE_VIRTUAL_POINTER, create_payload)
                + _wl_msg(WL_DISPLAY_ID, WL_DISPLAY_SYNC, struct.pack("=I", cb2))
            )
            self._read_events_until_callback(cb2)
            return True
        except Exception:
            self.close()
            return False

    def roundtrip(self) -> None:
        if self._sock is None:
            return
        cb = self._alloc_id()
        self._send(_wl_msg(WL_DISPLAY_ID, WL_DISPLAY_SYNC, struct.pack("=I", cb)))
        self._read_events_until_callback(cb)

    def motion(self, dx: float, dy: float) -> None:
        assert self._vp_id is not None
        payload = struct.pack("=Iii", self._now_ms(), _wl_fixed(dx), _wl_fixed(dy))
        self._send(_wl_msg(self._vp_id, ZWLR_VP_MOTION, payload) + _wl_msg(self._vp_id, ZWLR_VP_FRAME))

    def motion_absolute(self, x: int, y: int, x_extent: int, y_extent: int) -> None:
        """Absolute logical motion (0..x_extent, 0..y_extent) — immune to pointer acceleration drift!"""
        assert self._vp_id is not None
        xe = max(1, int(x_extent))
        ye = max(1, int(y_extent))
        ax = max(0, min(xe, int(x)))
        ay = max(0, min(ye, int(y)))
        payload = struct.pack("=IIIII", self._now_ms(), ax, ay, xe, ye)
        self._send(_wl_msg(self._vp_id, ZWLR_VP_MOTION_ABSOLUTE, payload) + _wl_msg(self._vp_id, ZWLR_VP_FRAME))

    def button(self, btn: str, pressed: bool) -> None:
        assert self._vp_id is not None
        code = BTN_CODES.get(btn, BTN_CODES["left"])
        state = STATE_PRESSED if pressed else STATE_RELEASED
        payload = struct.pack("=III", self._now_ms(), code, state)
        self._send(_wl_msg(self._vp_id, ZWLR_VP_BUTTON, payload) + _wl_msg(self._vp_id, ZWLR_VP_FRAME))
        if pressed:
            self._held_buttons.add(code)
        else:
            self._held_buttons.discard(code)

    def scroll(self, dy_steps: int = 0, dx_steps: int = 0) -> None:
        """Native wheel scrolling via axis_discrete + axis_stop (zero subprocess forks)."""
        assert self._vp_id is not None
        t = self._now_ms()
        msgs = bytearray()
        msgs.extend(_wl_msg(self._vp_id, ZWLR_VP_AXIS_SOURCE, struct.pack("=I", 0)))
        if dy_steps:
            msgs.extend(_wl_msg(self._vp_id, ZWLR_VP_AXIS_DISCRETE, struct.pack("=IIii", t, 0, _wl_fixed(dy_steps * 15.0), int(dy_steps))))
            msgs.extend(_wl_msg(self._vp_id, ZWLR_VP_AXIS_STOP, struct.pack("=II", t, 0)))
        if dx_steps:
            msgs.extend(_wl_msg(self._vp_id, ZWLR_VP_AXIS_DISCRETE, struct.pack("=IIii", t, 1, _wl_fixed(dx_steps * 15.0), int(dx_steps))))
            msgs.extend(_wl_msg(self._vp_id, ZWLR_VP_AXIS_STOP, struct.pack("=II", t, 1)))
        msgs.extend(_wl_msg(self._vp_id, ZWLR_VP_FRAME))
        self._send(bytes(msgs))
        self.roundtrip()

    def release_all(self) -> None:
        if self._sock is None or self._vp_id is None or not self._held_buttons:
            return
        try:
            msgs = bytearray()
            t = self._now_ms()
            for code in list(self._held_buttons):
                msgs.extend(_wl_msg(self._vp_id, ZWLR_VP_BUTTON, struct.pack("=III", t, code, STATE_RELEASED)))
            msgs.extend(_wl_msg(self._vp_id, ZWLR_VP_FRAME))
            self._send(bytes(msgs))
            self._held_buttons.clear()
            self.roundtrip()
        except Exception:
            self._held_buttons.clear()

    def close(self) -> None:
        try:
            self.release_all()
            if self._sock is not None:
                msgs = bytearray()
                if self._vp_id is not None:
                    msgs.extend(_wl_msg(self._vp_id, ZWLR_VP_DESTROY))
                if self._mgr_id is not None:
                    msgs.extend(_wl_msg(self._mgr_id, ZWLR_MGR_DESTROY))
                if msgs:
                    try:
                        self._send(bytes(msgs))
                    except Exception:
                        pass
                try:
                    self._sock.close()
                except Exception:
                    pass
        finally:
            self._sock = None
            self._vp_id = None
            self._mgr_id = None
            self._registry_id = None
            self._held_buttons.clear()

    def __enter__(self) -> "WaylandVirtualPointer":
        return self

    def __exit__(self, *_exc) -> None:
        self.close()
