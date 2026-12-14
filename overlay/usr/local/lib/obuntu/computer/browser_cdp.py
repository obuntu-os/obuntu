"""
Zero-Dependency Pure-Python Chrome DevTools Protocol (CDP) Bridge for Obuntu.

Works seamlessly with Chromium-family browsers installed on Obuntu (Brave, Chromium,
Google Chrome) using ONLY Python 3 stdlib (RFC 6455 loopback WebSocket + JSON HTTP):
  - ZERO Playwright/Node/pip dependencies, ZERO background daemons, 0 MB idle RAM!
  - Strictly loopback-only (`127.0.0.1` / `localhost` / `::1`) with proxy bypass (`ProxyHandler({})`).
  - Strict HTTP/HTTPS allowlist (never reads `chrome-extension://` password managers, `chrome://`,
    `brave://`, `about:`, `file://`, `blob:`, or `javascript:`).
  - Chromium 136+ safe: always uses a dedicated `0700` Obuntu automation profile when enabling
    `--remote-debugging-port` so Chromium honors the flag AND never exposes the user's primary profile.
  - Exposes live DOM interactive elements (`b1..bN`) ONLY when a matching Chromium window is focused,
    clearing stale `data-obuntu-id` tags on every snapshot and redacting password/OTP/card inputs!
"""
from __future__ import annotations

import base64
import hashlib
import json
import os
import pathlib
import re
import shlex
import shutil
import socket
import struct
import subprocess
import sys
import time
import urllib.parse
import urllib.request
from typing import Any

from . import CDP_PORT_PATH, Rect, UIElement
from .hypr_ipc import hypr_dispatch, hypr_request

for _lib in (
    pathlib.Path("/usr/local/lib/obuntu"),
    pathlib.Path(__file__).resolve().parent.parent,
):
    if _lib.is_dir() and str(_lib) not in sys.path:
        sys.path.insert(0, str(_lib))

import ai_providers as ap  # noqa: E402

WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
DEFAULT_CDP_PORT = 9222
MAX_WS_PAYLOAD = 4 * 1024 * 1024
CDP_OPT_IN_FLAG = pathlib.Path(os.environ.get("XDG_CONFIG_HOME", pathlib.Path.home() / ".config")) / "obuntu" / "browser-cdp-enabled"
CDP_PROFILE_DIR = pathlib.Path(os.environ.get("XDG_DATA_HOME", pathlib.Path.home() / ".local/share")) / "obuntu" / "browser-cdp-profile"

CHROMIUM_BROWSERS = (
    "brave-browser",
    "chromium",
    "chromium-browser",
    "google-chrome-stable",
    "google-chrome",
)

CHROMIUM_WINDOW_CLASSES = {
    "brave", "brave-browser", "chromium", "chromium-browser",
    "google-chrome", "google-chrome-stable", "chrome",
    "vivaldi", "vivaldi-stable",
}

_NO_PROXY_OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def is_chromium_window(win_class: str) -> bool:
    """True strictly for Chromium/Brave/Chrome/Vivaldi windows (NEVER Firefox/Zen/LibreWolf/Epiphany)."""
    cls = (win_class or "").strip().lower()
    if not cls:
        return False
    base = cls.split(".")[-1]
    return (
        cls in CHROMIUM_WINDOW_CLASSES
        or base in CHROMIUM_WINDOW_CLASSES
        or cls.startswith(("brave-", "chromium-", "google-chrome-", "vivaldi-"))
    )


def _cdp_policy_enabled() -> bool:
    pol = ap.load_computer_policy()
    return bool(pol.get("enabled", True)) and str(pol.get("browser_cdp", "auto")).strip().lower() != "off"


def _is_safe_http_url(url: str) -> bool:
    """Strict allowlist: ONLY http:// and https:// pages are ever exposed or navigated via CDP."""
    u = (url or "").strip().lower()
    return u.startswith(("http://", "https://"))


def _http_json(url: str, *, method: str = "GET", timeout: float = 0.6) -> Any:
    parsed = urllib.parse.urlparse(url)
    if (parsed.hostname or "").lower() not in ("127.0.0.1", "localhost", "::1"):
        raise ValueError("CDP bridge strictly restricted to loopback")
    req = urllib.request.Request(url, method=method)
    with _NO_PROXY_OPENER.open(req, timeout=timeout) as resp:
        raw = resp.read().decode("utf-8", errors="ignore").strip()
        return json.loads(raw) if raw else {}


def _http_text(url: str, *, method: str = "GET", timeout: float = 0.8) -> str:
    parsed = urllib.parse.urlparse(url)
    if (parsed.hostname or "").lower() not in ("127.0.0.1", "localhost", "::1"):
        raise ValueError("CDP bridge strictly restricted to loopback")
    req = urllib.request.Request(url, method=method)
    with _NO_PROXY_OPENER.open(req, timeout=timeout) as resp:
        return resp.read().decode("utf-8", errors="ignore").strip()


def discover_cdp_port() -> int | None:
    """Fast (~5-50ms) loopback probe for an active local Chromium/Brave/Chrome CDP port."""
    if not _cdp_policy_enabled():
        return None
    candidates: list[int] = []
    env_p = os.environ.get("OBUNTU_CDP_PORT", "").strip()
    if env_p.isdigit():
        p = int(env_p)
        if 1024 <= p <= 65535:
            candidates.append(p)
    try:
        if CDP_PORT_PATH.is_file() and not CDP_PORT_PATH.is_symlink():
            raw = CDP_PORT_PATH.read_text().strip()
            if raw.isdigit():
                p = int(raw)
                if 1024 <= p <= 65535 and p not in candidates:
                    candidates.append(p)
    except Exception:
        pass
    if DEFAULT_CDP_PORT not in candidates:
        candidates.append(DEFAULT_CDP_PORT)

    for port in candidates:
        try:
            ver = _http_json(f"http://127.0.0.1:{port}/json/version", timeout=0.22)
            if isinstance(ver, dict) and ver.get("webSocketDebuggerUrl"):
                return port
        except Exception:
            continue
    return None


class _LoopbackWebSocket:
    """Minimal RFC 6455 loopback-only WebSocket client (pure stdlib)."""

    def __init__(self, ws_url: str, timeout: float = 3.0):
        parsed = urllib.parse.urlparse(ws_url)
        if parsed.scheme != "ws" or (parsed.hostname or "").lower() not in ("127.0.0.1", "localhost", "::1"):
            raise ValueError(f"Refusing non-loopback CDP WebSocket: {ws_url[:60]}")
        self._host = parsed.hostname or "127.0.0.1"
        self._port = parsed.port or 80
        self._path = parsed.path or "/"
        if parsed.query:
            self._path += "?" + parsed.query
        self._timeout = timeout
        self._sock: socket.socket | None = None
        self._rx = bytearray()
        self._msg_id = 1

    def connect(self) -> None:
        s = socket.create_connection((self._host, self._port), timeout=self._timeout)
        s.settimeout(self._timeout)
        try:
            key = base64.b64encode(os.urandom(16)).decode("ascii")
            host_hdr = f"[{self._host}]:{self._port}" if ":" in self._host else f"{self._host}:{self._port}"
            req = (
                f"GET {self._path} HTTP/1.1\r\n"
                f"Host: {host_hdr}\r\n"
                "Upgrade: websocket\r\n"
                "Connection: Upgrade\r\n"
                f"Sec-WebSocket-Key: {key}\r\n"
                "Sec-WebSocket-Version: 13\r\n\r\n"
            )
            s.sendall(req.encode("ascii"))
            buf = bytearray()
            while b"\r\n\r\n" not in buf:
                chunk = s.recv(4096)
                if not chunk:
                    raise RuntimeError("CDP WebSocket closed during handshake")
                buf.extend(chunk)
                if len(buf) > 32768:
                    raise RuntimeError("CDP handshake header too large")
            hdr_end = buf.index(b"\r\n\r\n")
            hdr_lines = buf[:hdr_end].decode("latin-1", errors="ignore").splitlines()
            self._rx.extend(buf[hdr_end + 4:])
            if not hdr_lines or " 101 " not in hdr_lines[0]:
                raise RuntimeError(f"CDP WebSocket rejected: {hdr_lines[0] if hdr_lines else 'empty'}")
            headers: dict[str, str] = {}
            for ln in hdr_lines[1:]:
                if ":" in ln:
                    k, v = ln.split(":", 1)
                    headers[k.strip().lower()] = v.strip()
            expected = base64.b64encode(hashlib.sha1((key + WS_GUID).encode("ascii")).digest()).decode("ascii")
            if headers.get("sec-websocket-accept") != expected:
                raise RuntimeError("CDP WebSocket Sec-WebSocket-Accept mismatch")
            self._sock = s
        except Exception:
            try:
                s.close()
            except Exception:
                pass
            raise

    def _recv_exact(self, n: int) -> bytes:
        assert self._sock is not None
        while len(self._rx) < n:
            chunk = self._sock.recv(max(4096, n - len(self._rx)))
            if not chunk:
                raise RuntimeError("CDP WebSocket EOF")
            self._rx.extend(chunk)
        out = bytes(self._rx[:n])
        del self._rx[:n]
        return out

    def _send_frame(self, opcode: int, payload: bytes) -> None:
        assert self._sock is not None
        mask = os.urandom(4)
        length = len(payload)
        hdr = bytearray([0x80 | (opcode & 0x0F)])
        if length < 126:
            hdr.append(0x80 | length)
        elif length < 65536:
            hdr.append(0x80 | 126)
            hdr.extend(struct.pack("!H", length))
        else:
            hdr.append(0x80 | 127)
            hdr.extend(struct.pack("!Q", length))
        hdr.extend(mask)
        masked = bytes(b ^ mask[i & 3] for i, b in enumerate(payload))
        self._sock.sendall(bytes(hdr) + masked)

    def _recv_message(self) -> str:
        chunks: list[bytes] = []
        total_bytes = 0
        is_binary = False
        while True:
            b1, b2 = self._recv_exact(2)
            fin = bool(b1 & 0x80)
            op = b1 & 0x0F
            masked = bool(b2 & 0x80)
            ln = b2 & 0x7F
            if ln == 126:
                ln = struct.unpack("!H", self._recv_exact(2))[0]
            elif ln == 127:
                ln = struct.unpack("!Q", self._recv_exact(8))[0]
            if ln > MAX_WS_PAYLOAD or total_bytes + ln > MAX_WS_PAYLOAD:
                raise RuntimeError("CDP WebSocket message exceeds safety size cap")
            mask = self._recv_exact(4) if masked else b""
            data = self._recv_exact(ln)
            if masked:
                data = bytes(b ^ mask[i & 3] for i, b in enumerate(data))
            if op == 0x8:  # Close
                raise RuntimeError("CDP WebSocket closed by browser")
            if op == 0x9:  # Ping
                self._send_frame(0xA, data)
                continue
            if op == 0xA:  # Pong
                continue
            if op == 0x2:  # Binary frame — discard
                is_binary = True
            if not is_binary:
                chunks.append(data)
                total_bytes += len(data)
            if fin:
                if is_binary:
                    chunks.clear()
                    total_bytes = 0
                    is_binary = False
                    continue
                return b"".join(chunks).decode("utf-8", errors="ignore")

    def call(self, method: str, params: dict[str, Any] | None = None) -> dict[str, Any]:
        assert self._sock is not None
        cid = self._msg_id
        self._msg_id += 1
        req = {"id": cid, "method": method}
        if params:
            req["params"] = params
        self._send_frame(0x1, json.dumps(req).encode("utf-8"))
        deadline = time.monotonic() + self._timeout
        while True:
            rem = deadline - time.monotonic()
            if rem <= 0:
                raise TimeoutError(f"CDP {method} timed out")
            self._sock.settimeout(max(0.05, rem))
            msg = json.loads(self._recv_message())
            if msg.get("id") == cid:
                if "error" in msg:
                    raise RuntimeError(f"CDP {method} error: {msg['error']}")
                return msg.get("result") or {}

    def close(self) -> None:
        if self._sock is not None:
            try:
                self._send_frame(0x8, b"")
            except Exception:
                pass
            try:
                self._sock.close()
            except Exception:
                pass
            self._sock = None

    def __enter__(self) -> "_LoopbackWebSocket":
        self.connect()
        return self

    def __exit__(self, *_exc) -> None:
        self.close()


# ---------------------------------------------------------------------------
# Tab Discovery, Switching, Opening, Closing & Window Focus
# ---------------------------------------------------------------------------

def focus_cdp_browser_window(tab_title: str = "") -> bool:
    """Brings the matching Chromium/Brave/Chrome window to foreground in Hyprland."""
    clients = hypr_request("clients", as_json=True) or []
    if not isinstance(clients, list):
        return False
    tl = (tab_title or "").strip().lower()
    best_addr = ""
    fallback_addr = ""
    for c in clients:
        cls = str(c.get("class") or "")
        if not is_chromium_window(cls):
            continue
        addr = str(c.get("address") or "")
        if not addr:
            continue
        if not fallback_addr:
            fallback_addr = addr
        wt = str(c.get("title") or "").lower()
        if tl and len(tl) >= 4 and tl in wt:
            best_addr = addr
            break
    target = best_addr or fallback_addr
    if not target:
        return False
    ok, _ = hypr_dispatch(f"focuswindow address:{target}")
    if ok:
        time.sleep(0.12)
    return ok


def list_tabs(port: int | None = None) -> list[dict[str, Any]]:
    p = port or discover_cdp_port()
    if p is None:
        return []
    try:
        raw = _http_json(f"http://127.0.0.1:{p}/json/list", timeout=0.6)
    except Exception:
        return []
    tabs: list[dict[str, Any]] = []
    idx = 1
    for item in raw if isinstance(raw, list) else []:
        if item.get("type") != "page":
            continue
        url = str(item.get("url") or "")
        if not _is_safe_http_url(url) and url not in ("", "about:blank"):
            continue
        tabs.append({
            "index": idx,
            "id": str(item.get("id") or ""),
            "title": str(item.get("title") or ""),
            "url": url,
            "ws": str(item.get("webSocketDebuggerUrl") or ""),
            "port": p,
        })
        idx += 1
    return tabs


def _strip_browser_suffix(title: str) -> str:
    t = (title or "").strip().lower()
    # Strip trailing profile/incognito/browser suffixes iteratively
    for _ in range(3):
        nt = re.sub(
            r"\s*(?:\((?:incognito|private|guest)\)|[-—–]\s*(?:brave|chromium|google chrome|vivaldi|profile\s*\d+|incognito|guest))$",
            "",
            t,
        ).strip()
        if nt == t:
            break
        t = nt
    return t


def find_active_tab(active_window: dict[str, Any], tabs: list[dict[str, Any]]) -> dict[str, Any] | None:
    """
    Matches the focused Chromium window to its corresponding CDP tab.
    Security invariant: when `active_window` has a non-empty title that matches NO CDP tab
    (e.g., user has a separate non-CDP Brave window focused), returns `None` — NEVER hijacks
    an unrelated background CDP tab!
    """
    if not tabs:
        return None
    win_title = str((active_window or {}).get("title") or "").strip().lower()
    if win_title:
        clean_wt = _strip_browser_suffix(win_title)
        for t in tabs:
            tt = _strip_browser_suffix(t["title"])
            if tt and clean_wt and tt == clean_wt:
                return t
        for t in tabs:
            tt = _strip_browser_suffix(t["title"])
            if len(tt) >= 4 and (tt in clean_wt or (len(clean_wt) >= 4 and clean_wt in tt)):
                return t
        return None
    for t in tabs:
        if _is_safe_http_url(t["url"]):
            return t
    return None


def activate_tab(query: str, port: int | None = None) -> tuple[bool, str]:
    p = port or discover_cdp_port()
    if p is None:
        return False, "No CDP-enabled browser running (launch one with: obuntu-computer browser launch)"
    tabs = list_tabs(p)
    if not tabs:
        return False, "No open browser tabs found"
    q = (query or "").strip()
    target = None
    if q.isdigit():
        idx = int(q)
        target = next((t for t in tabs if t["index"] == idx), None)
    if target is None:
        ql = q.lower()
        target = next((t for t in tabs if ql == t["id"].lower() or ql in t["title"].lower() or ql in t["url"].lower()), None)
    if target is None:
        return False, f"No open browser tab matching '{query}'"
    try:
        _http_text(f"http://127.0.0.1:{p}/json/activate/{urllib.parse.quote(target['id'])}", timeout=0.8)
        focus_cdp_browser_window(target["title"])
        return True, f"switched to tab {target['index']}: \"{target['title'][:50]}\""
    except Exception as e:
        return False, f"tab switch failed: {e}"


def open_tab(url: str = "", port: int | None = None) -> tuple[bool, str]:
    p = port or discover_cdp_port()
    if p is None:
        return False, "No CDP-enabled browser running"
    u = (url or "").strip()
    if u:
        if not re.match(r"^[a-zA-Z][a-zA-Z0-9+.-]*://", u):
            u = "https://" + u
        if not _is_safe_http_url(u):
            return False, f"blocked non-HTTP URL scheme: {u[:40]}"

    # Prefer browser-level Target.createTarget over WS (preserves URL #fragments cleanly)
    try:
        ver = _http_json(f"http://127.0.0.1:{p}/json/version", timeout=0.5)
        bws = str(ver.get("webSocketDebuggerUrl") or "")
        if bws:
            with _LoopbackWebSocket(bws, timeout=2.5) as ws:
                res = ws.call("Target.createTarget", {"url": u or "about:blank"})
            if res.get("targetId"):
                focus_cdp_browser_window()
                return True, f"opened browser tab {u or '(blank)'}"
    except Exception:
        pass

    endpoint = f"http://127.0.0.1:{p}/json/new" + (f"?{urllib.parse.quote(u, safe='')}" if u else "")
    for method in ("PUT", "GET"):
        try:
            res = _http_json(endpoint, method=method, timeout=1.2)
            if isinstance(res, dict) and res.get("id"):
                focus_cdp_browser_window()
                return True, f"opened browser tab {u or '(blank)'}"
        except Exception:
            continue
    return False, "could not open new tab via CDP"


def close_tab(query: str, port: int | None = None) -> tuple[bool, str]:
    p = port or discover_cdp_port()
    if p is None:
        return False, "No CDP-enabled browser running"
    tabs = list_tabs(p)
    q = (query or "").strip()
    target = None
    if not q and tabs:
        target = tabs[0]
    elif q.isdigit():
        idx = int(q)
        target = next((t for t in tabs if t["index"] == idx), None)
    else:
        ql = q.lower()
        target = next((t for t in tabs if ql == t["id"].lower() or ql in t["title"].lower() or ql in t["url"].lower()), None)
    if target is None:
        return False, f"No browser tab matching '{query}'"
    try:
        _http_text(f"http://127.0.0.1:{p}/json/close/{urllib.parse.quote(target['id'])}", timeout=0.8)
        return True, f"closed tab {target['index']}: \"{target['title'][:50]}\""
    except Exception as e:
        return False, f"tab close failed: {e}"


def cdp_navigate(url: str, active_window: dict[str, Any] | None = None, port: int | None = None) -> tuple[bool, str]:
    u = (url or "").strip()
    if not u:
        return False, "empty URL"
    if not re.match(r"^[a-zA-Z][a-zA-Z0-9+.-]*://", u):
        u = "https://" + u
    if not _is_safe_http_url(u):
        return False, f"blocked non-HTTP URL scheme: {u[:40]}"
    p = port or discover_cdp_port()
    if p is None:
        return False, "No CDP-enabled browser running"
    tabs = list_tabs(p)
    tab = find_active_tab(active_window or {}, tabs)
    if not tab or not tab.get("ws"):
        return open_tab(u, port=p)
    try:
        with _LoopbackWebSocket(tab["ws"], timeout=3.0) as ws:
            ws.call("Page.navigate", {"url": u})
        focus_cdp_browser_window()
        return True, f"navigated tab to {u}"
    except Exception as e:
        return False, f"CDP navigate failed: {e}"


# ---------------------------------------------------------------------------
# Live DOM Perception (`b1..bN`), Direct Click, React-Safe Fill & Page Reader
# ---------------------------------------------------------------------------

_DOM_COLLECT_JS = r"""(() => {
  document.querySelectorAll('[data-obuntu-id]').forEach(n => n.removeAttribute('data-obuntu-id'));
  const vw = window.innerWidth || 1280;
  const vh = window.innerHeight || 720;
  const outerW = window.outerWidth || vw;
  const outerH = window.outerHeight || vh;
  const sensRe = /(?:password|passwd|passcode|cvv|cvc|otp|one.?time|pin|secret|card.?number|cc-)/i;
  const sel = 'a[href],button,input,textarea,select,[role="button"],[role="link"],[role="tab"],[role="menuitem"],[role="checkbox"],[role="switch"],[role="combobox"],[contenteditable="true"]';
  const nodes = Array.from(document.querySelectorAll(sel));
  const out = [];
  let idx = 1;
  for (const el of nodes) {
    if (out.length >= 60) break;
    const st = window.getComputedStyle(el);
    if (!st || st.display === 'none' || st.visibility === 'hidden' || parseFloat(st.opacity || '1') < 0.05) continue;
    const r = el.getBoundingClientRect();
    if (r.width < 4 || r.height < 4) continue;
    if (r.bottom < 0 || r.top > vh || r.right < 0 || r.left > vw) continue;
    const tag = el.tagName.toLowerCase();
    const itype = (el.getAttribute('type') || '').toLowerCase();
    if (tag === 'input' && itype === 'hidden') continue;
    const ac = (el.getAttribute('autocomplete') || '').toLowerCase();
    const metaBlob = [ac, el.getAttribute('name') || '', el.id || '', el.getAttribute('aria-label') || '', el.getAttribute('placeholder') || ''].join(' ');
    const sensitive = (tag === 'input' && itype === 'password') || (tag === 'input' && sensRe.test(metaBlob));
    const editable = (tag === 'textarea' || el.isContentEditable || (tag === 'input' && !['button','submit','reset','checkbox','radio','file','image'].includes(itype)));
    const roleAttr = (el.getAttribute('role') || '').toLowerCase();
    let role = roleAttr || (tag === 'a' ? 'link' : tag === 'button' ? 'button' : tag === 'select' ? 'dropdown' : editable ? (sensitive ? 'password' : 'textbox') : itype || tag);
    const aria = el.getAttribute('aria-label') || el.getAttribute('title') || el.getAttribute('placeholder') || '';
    const txt = (el.innerText || el.textContent || '').replace(/\s+/g, ' ').trim();
    let label = (aria || txt || el.getAttribute('name') || role).trim().slice(0, 80);
    let val = '';
    if (sensitive) {
      val = '<HIDDEN_PASSWORD>';
    } else if (editable) {
      val = String(el.isContentEditable ? (el.innerText || '') : (el.value || '')).replace(/\s+/g, ' ').trim().slice(0, 80);
    } else if (tag === 'select' && el.selectedOptions && el.selectedOptions[0]) {
      val = String(el.selectedOptions[0].textContent || '').trim().slice(0, 60);
    }
    let checked = null;
    if (itype === 'checkbox' || itype === 'radio') checked = Boolean(el.checked);
    else if (el.hasAttribute('aria-checked')) checked = el.getAttribute('aria-checked') === 'true';
    const bid = 'b' + (idx++);
    el.setAttribute('data-obuntu-id', bid);
    out.push({
      id: bid,
      role: role.slice(0, 20),
      name: label,
      value: val,
      x: Math.round(r.left),
      y: Math.round(r.top),
      w: Math.round(r.width),
      h: Math.round(r.height),
      focused: document.activeElement === el,
      checked: checked,
      sensitive: sensitive,
      editable: editable
    });
  }
  return { title: document.title || '', url: location.href || '', vw, vh, outerW, outerH, items: out };
})()"""


def collect_cdp_elements(
    active_window: dict[str, Any],
    *,
    max_elements: int = 50,
    redact_pii: bool = True,
    port: int | None = None,
) -> tuple[list[UIElement], dict[str, Any]]:
    """
    Extracts live DOM elements (`b1..bN`) ONLY when the active window is a Chromium-family
    browser matching a real HTTP(S) CDP tab. Returns (elements, meta_info).
    """
    if not is_chromium_window(str((active_window or {}).get("class", ""))):
        return [], {}
    p = port or discover_cdp_port()
    if p is None:
        return [], {}
    tabs = list_tabs(p)
    tab = find_active_tab(active_window, tabs)
    if not tab or not tab.get("ws"):
        return [], {}
    if not _is_safe_http_url(tab["url"]):
        return [], {"port": p, "tabs": tabs, "active_tab": tab}

    try:
        with _LoopbackWebSocket(tab["ws"], timeout=2.2) as ws:
            res = ws.call("Runtime.evaluate", {"expression": _DOM_COLLECT_JS, "returnByValue": True})
        val = (res.get("result") or {}).get("value")
        if not isinstance(val, dict):
            return [], {"port": p, "tabs": tabs, "active_tab": tab}
    except Exception:
        return [], {}

    wx = int(active_window.get("x", 0))
    wy = int(active_window.get("y", 0))
    wh = int(active_window.get("h", 0))
    vh = int(val.get("vh", 0) or 0)
    vw = int(val.get("vw", 0) or 0)
    outer_h = int(val.get("outerH", vh) or vh)
    outer_w = int(val.get("outerW", vw) or vw)

    # Wayland/Ozone often reports outerHeight == innerHeight; cross-check against Hyprland window height
    top_chrome = max(0, outer_h - vh)
    if top_chrome == 0 and wh > vh and (wh - vh) <= 220:
        top_chrome = wh - vh
    diff_w = outer_w - vw
    left_chrome = (diff_w // 2) if 0 < diff_w <= 16 else 0

    els: list[UIElement] = []
    for item in (val.get("items") or [])[:max_elements]:
        name = str(item.get("name") or "")
        ev = str(item.get("value") or "")
        sensitive = bool(item.get("sensitive"))
        if redact_pii:
            name = ap.redact_text(name)
            if not sensitive and ev:
                ev = ap.redact_text(ev)
        rect = Rect(
            wx + left_chrome + int(item.get("x", 0)),
            wy + top_chrome + int(item.get("y", 0)),
            max(6, int(item.get("w", 10))),
            max(6, int(item.get("h", 10))),
        )
        score = 2.6 + (1.5 if item.get("focused") else 0.0) + (1.0 if item.get("editable") else 0.0)
        els.append(UIElement(
            id=str(item.get("id") or f"b{len(els) + 1}"),
            role=str(item.get("role") or "widget"),
            name=name[:80] or str(item.get("role") or "widget"),
            rect=rect,
            source="cdp",
            value=ev[:80],
            focused=bool(item.get("focused")),
            checked=item.get("checked"),
            sensitive=sensitive,
            editable=bool(item.get("editable")),
            clickable=True,
            score=score,
            _cdp_meta={"port": p, "ws": tab["ws"], "tab_id": tab["id"], "obuntu_id": str(item.get("id") or "")},
        ))
    return els, {"port": p, "tabs": tabs, "active_tab": tab, "url": str(val.get("url") or tab["url"])}


def cdp_click_element(el: UIElement | None, *, double: bool = False, right: bool = False) -> tuple[bool, str]:
    """Dispatches a native Chromium CDP mouse click directly onto a non-sensitive DOM element."""
    if el is None or el.source != "cdp" or not el._cdp_meta or el.sensitive:
        return False, "not a clickable non-sensitive CDP DOM element"
    ws_url = el._cdp_meta.get("ws", "")
    bid = el._cdp_meta.get("obuntu_id", "")
    if not ws_url or not bid:
        return False, "missing CDP element metadata"
    expr = (
        f"(() => {{ const el = document.querySelector('[data-obuntu-id={json.dumps(bid)}]');"
        " if (!el) return null;"
        " if (el.tagName === 'INPUT' && (el.type || '').toLowerCase() === 'password') return null;"
        " el.scrollIntoView({block:'center', inline:'center', behavior:'instant'});"
        " const r = el.getBoundingClientRect();"
        " return {x: r.left + r.width/2, y: r.top + r.height/2}; })()"
    )
    try:
        with _LoopbackWebSocket(ws_url, timeout=2.5) as ws:
            res = ws.call("Runtime.evaluate", {"expression": expr, "returnByValue": True})
            pos = (res.get("result") or {}).get("value")
            if not isinstance(pos, dict):
                return False, f"DOM element [{el.id}] no longer present"
            vx, vy = float(pos["x"]), float(pos["y"])
            btn = "right" if right else "left"
            clicks = 2 if double else 1
            ws.call("Input.dispatchMouseEvent", {"type": "mouseMoved", "x": vx, "y": vy})
            for c in range(1, clicks + 1):
                ws.call("Input.dispatchMouseEvent", {"type": "mousePressed", "x": vx, "y": vy, "button": btn, "clickCount": c})
                ws.call("Input.dispatchMouseEvent", {"type": "mouseReleased", "x": vx, "y": vy, "button": btn, "clickCount": c})
        return True, f"CDP clicked {el.name} [{el.id}]"
    except Exception as e:
        return False, f"CDP click failed: {e}"


def cdp_fill_element(el: UIElement | None, text: str, *, submit: bool = False) -> tuple[bool, str]:
    """
    Focuses & fills a DOM input/textarea/contenteditable using native CDP Input.insertText
    (compatible with React/Vue/Angular/SPAs), clearing ONLY when non-empty and using
    keyDown + keyUp for Enter form submission.
    """
    if el is None or el.source != "cdp" or not el._cdp_meta or el.sensitive:
        return False, "not a fillable non-sensitive CDP element"
    ws_url = el._cdp_meta.get("ws", "")
    bid = el._cdp_meta.get("obuntu_id", "")
    if not ws_url or not bid:
        return False, "missing CDP metadata"
    clean = re.sub(r"[\x00-\x08\x0b-\x1f\x7f]", "", text or "")
    prep_js = (
        f"(() => {{ const el = document.querySelector('[data-obuntu-id={json.dumps(bid)}]');"
        " if (!el) return {ok:false};"
        " const tag = el.tagName.toUpperCase();"
        " if (tag === 'SELECT') return {ok:false};"
        " if (tag === 'INPUT' && (el.type || '').toLowerCase() === 'password') return {ok:false};"
        " el.scrollIntoView({block:'center', inline:'center', behavior:'instant'});"
        " el.focus();"
        " if (document.activeElement !== el) return {ok:false};"
        " let hasText = false;"
        " if (el.isContentEditable) {"
        "   hasText = (el.textContent || '').length > 0;"
        "   if (hasText) { const rg = document.createRange(); rg.selectNodeContents(el); const s = window.getSelection(); s.removeAllRanges(); s.addRange(rg); }"
        " } else {"
        "   hasText = String(el.value || '').length > 0;"
        "   if (hasText && typeof el.select === 'function') el.select();"
        " }"
        " return {ok:true, hasText}; })()"
    )
    try:
        with _LoopbackWebSocket(ws_url, timeout=3.0) as ws:
            res = ws.call("Runtime.evaluate", {"expression": prep_js, "returnByValue": True})
            st = (res.get("result") or {}).get("value")
            if not isinstance(st, dict) or not st.get("ok"):
                return False, f"DOM element [{el.id}] could not be focused/filled"
            if st.get("hasText"):
                ws.call("Input.dispatchKeyEvent", {"type": "keyDown", "key": "Backspace", "code": "Backspace", "windowsVirtualKeyCode": 8, "nativeVirtualKeyCode": 8})
                ws.call("Input.dispatchKeyEvent", {"type": "keyUp", "key": "Backspace", "code": "Backspace", "windowsVirtualKeyCode": 8, "nativeVirtualKeyCode": 8})
            if clean:
                ws.call("Input.insertText", {"text": clean})
            if submit:
                ws.call("Input.dispatchKeyEvent", {"type": "keyDown", "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13, "nativeVirtualKeyCode": 13, "text": "\r", "unmodifiedText": "\r"})
                ws.call("Input.dispatchKeyEvent", {"type": "keyUp", "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13, "nativeVirtualKeyCode": 13})
        return True, f"CDP filled {len(clean)} chars in {el.name} [{el.id}]" + (" + Enter" if submit else "")
    except Exception as e:
        return False, f"CDP fill failed: {e}"


def cdp_extract_page_text(
    active_window: dict[str, Any] | None = None,
    *,
    redact_pii: bool = True,
    max_chars: int = 3500,
    port: int | None = None,
) -> tuple[bool, str]:
    """Reads structured page title, URL, headings, and visible body text from a matched HTTP(S) tab."""
    if not is_chromium_window(str((active_window or {}).get("class", ""))):
        return False, ""
    p = port or discover_cdp_port()
    if p is None:
        return False, ""
    tabs = list_tabs(p)
    tab = find_active_tab(active_window or {}, tabs)
    if not tab or not tab.get("ws") or not _is_safe_http_url(tab["url"]):
        return False, ""
    js = r"""(() => {
      const headings = Array.from(document.querySelectorAll('h1,h2,h3'))
        .map(h => (h.innerText || '').replace(/\s+/g, ' ').trim()).filter(Boolean).slice(0, 12);
      const body = (document.body ? (document.body.innerText || '') : '').replace(/\n{3,}/g, '\n\n').trim();
      return { title: document.title || '', url: location.href || '', headings, body: body.slice(0, 4500) };
    })()"""
    try:
        with _LoopbackWebSocket(tab["ws"], timeout=2.5) as ws:
            res = ws.call("Runtime.evaluate", {"expression": js, "returnByValue": True})
        val = (res.get("result") or {}).get("value")
        if not isinstance(val, dict):
            return False, ""
        hdr = f"PAGE: {val.get('title', '')}\nURL: {val.get('url', '')}"
        if val.get("headings"):
            hdr += "\nHEADINGS: " + " | ".join(str(h)[:60] for h in val["headings"])
        txt = f"{hdr}\n\n{val.get('body', '')}"
        if redact_pii:
            txt = ap.redact_text(txt)
        return True, txt[:max_chars]
    except Exception:
        return False, ""


# ---------------------------------------------------------------------------
# Browser CDP Launcher & Opt-In Toggle (Chromium 136+ Safe Dedicated Profile)
# ---------------------------------------------------------------------------

def detect_chromium_browser(preferred: str = "") -> str | None:
    if preferred and shutil.which(preferred):
        return preferred
    for b in CHROMIUM_BROWSERS:
        if shutil.which(b):
            return b
    return None


def launch_cdp_browser(
    url: str = "",
    *,
    browser: str = "",
    port: int = DEFAULT_CDP_PORT,
) -> tuple[bool, str]:
    """
    Ensures a local-only CDP-enabled browser is running:
      1. If a loopback CDP browser is already active, reuses it immediately (opening `url` if given).
      2. Otherwise launches the user's installed Brave/Chromium/Chrome bound strictly to 127.0.0.1
         using a dedicated 0700 automation profile (required by Chromium 136+ AND keeps the user's
         primary daily browser profile cookies isolated).
    """
    if not _cdp_policy_enabled():
        return False, "Browser CDP disabled in /etc/obuntu/ai-policy.toml ([computer].browser_cdp = 'off')"

    existing = discover_cdp_port()
    if existing is not None:
        if url:
            return open_tab(url, port=existing)
        focus_cdp_browser_window()
        return True, f"CDP browser already active on 127.0.0.1:{existing}"

    b = detect_chromium_browser(browser)
    if not b:
        return False, "No Chromium-family browser installed (Brave, Chromium, or Chrome). Firefox continues working via AT-SPI2 + OCR!"

    if url:
        if not re.match(r"^[a-zA-Z][a-zA-Z0-9+.-]*://", url):
            url = "https://" + url
        if not _is_safe_http_url(url):
            return False, f"blocked non-HTTP URL scheme: {url[:40]}"

    CDP_PROFILE_DIR.mkdir(parents=True, exist_ok=True)
    os.chmod(CDP_PROFILE_DIR, 0o700)
    cmd = [
        b,
        f"--remote-debugging-port={port}",
        "--remote-debugging-address=127.0.0.1",
        f"--user-data-dir={CDP_PROFILE_DIR}",
        "--force-renderer-accessibility",
    ]
    if url:
        cmd.append(url)

    ok, _ = hypr_dispatch(f"exec {shlex.join(cmd)}")
    if not ok:
        subprocess.run(["bash", "-c", 'nohup "$@" >/dev/null 2>&1 &', "_", *cmd], capture_output=True, timeout=2)

    deadline = time.monotonic() + 6.0
    while time.monotonic() < deadline:
        try:
            ver = _http_json(f"http://127.0.0.1:{port}/json/version", timeout=0.25)
            if isinstance(ver, dict) and ver.get("webSocketDebuggerUrl"):
                try:
                    CDP_PORT_PATH.write_text(f"{port}\n")
                except Exception:
                    pass
                return True, f"launched {b} with loopback CDP on 127.0.0.1:{port} (isolated 0700 profile)"
        except Exception:
            pass
        time.sleep(0.25)

    return False, f"started {b}, but loopback CDP port 127.0.0.1:{port} did not become ready within 6s"


def set_browser_cdp_opt_in(enabled: bool) -> str:
    CDP_OPT_IN_FLAG.parent.mkdir(parents=True, exist_ok=True)
    if enabled:
        CDP_OPT_IN_FLAG.write_text("1\n")
        return f"Enabled loopback CDP (isolated 0700 profile) for `obuntu-launch browser` ({CDP_OPT_IN_FLAG})."
    CDP_OPT_IN_FLAG.unlink(missing_ok=True)
    return "Disabled default loopback CDP on `obuntu-launch browser` (still available on-demand via `obuntu-computer browser launch`)."
