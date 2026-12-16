"""Phone companion server: a small per-user HTTPS server for a paired phone. Off unless the person turned it on
(Super+Space, Connect, Phone companion) and organisation policy allows it.

What it serves: the phone web app (static files), pairing, a signed session, the redacted notification list, the
card that is waiting, an answer to that card, a password for a password card. Nothing else: no shell, no files,
no commands. Every API request is signed by the paired phone's key and every answer is signed by this
computer's identity key (so a phone can tell a real answer even over a self-signed certificate).

Listens only on the private addresses of the interfaces the person chose (Tailscale by default), never on
0.0.0.0, and refuses clients that are not on a private / VPN address.
"""
from __future__ import annotations

import http.server
import json
import os
import pathlib
import socket
import socketserver
import ssl
import subprocess
import sys
import threading
import time
from typing import Any, Callable

from . import cards, core

STATIC = {
    "/": ("index.html", "text/html; charset=utf-8"),
    "/pair": ("index.html", "text/html; charset=utf-8"),
    "/app.js": ("app.js", "text/javascript; charset=utf-8"),
    "/crypto.js": ("crypto.js", "text/javascript; charset=utf-8"),
    "/client.js": ("client.js", "text/javascript; charset=utf-8"),
    "/sw.js": ("sw.js", "text/javascript; charset=utf-8"),
    "/style.css": ("style.css", "text/css; charset=utf-8"),
    "/manifest.webmanifest": ("manifest.webmanifest", "application/manifest+json"),
    "/icon.svg": ("icon.svg", "image/svg+xml"),
}
CSP = ("default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; "
       "manifest-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'")
BASE_HEADERS = {"Content-Security-Policy": CSP, "X-Content-Type-Options": "nosniff", "Referrer-Policy": "no-referrer",
                "Cross-Origin-Resource-Policy": "same-origin", "X-Frame-Options": "DENY", "Cache-Control": "no-store"}
MAX_CONNECTIONS = 16


def web_root() -> pathlib.Path:
    env = os.environ.get("OBUNTU_PHONE_WEB")
    if env:
        return pathlib.Path(env)
    for p in (pathlib.Path("/usr/share/obuntu/phone"), pathlib.Path(__file__).resolve().parents[3] / "share" / "obuntu" / "phone"):
        if p.is_dir():
            return p
    return pathlib.Path("/usr/share/obuntu/phone")


def _json(status: int, obj: Any) -> tuple[int, dict[str, str], bytes]:
    return status, {"Content-Type": "application/json"}, json.dumps(obj, separators=(",", ":")).encode()


class App:
    """Everything the server decides, as a function of (method, path, headers, body, client address): testable without sockets."""

    def __init__(self, *, devices: core.Devices | None = None, identity=None, enc_key=None, desk: cards.Desk | None = None,
                 config: Callable[[], dict] = core.load_config, policy: Callable[[], tuple[bool, str]] = core.policy_allows,
                 clock: Callable[[], float] = time.time, mono: Callable[[], float] = time.monotonic,
                 allow_loopback: bool = False, run: pathlib.Path | None = None, web: pathlib.Path | None = None) -> None:
        cd = core.config_dir()
        self.devices = devices or core.Devices()
        self.identity = identity or core.load_or_create_key(cd / "identity.pem")
        self.enc_key = enc_key or core.load_or_create_key(cd / "enc.pem")
        self.desk = desk or cards.Desk()
        self.config, self.policy_fn, self.now = config, policy, clock
        self.allow_loopback = allow_loopback
        self.run_dir = run or core.run_dir()
        self.web = web or web_root()
        self.replay = core.ReplayGuard(clock)
        self.sessions = core.Sessions(clock)
        self.per_ip = core.Buckets(10, 30, mono)
        self.answers = core.Buckets(1 / 6, 10, mono)         # 10 answers, then one every 6 s, per phone
        self.lockout = core.Lockout(clock=mono)
        self.pair_global = core.Buckets(10 / 60, 10, mono)   # 10 pairing attempts a minute across every address
        self._gate: tuple[float, bool, str] = (0.0, False, "")
        self.id_pub = core.pub_raw(self.identity)
        self.enc_pub = core.pub_raw(self.enc_key)
        self.enc_sig = core.sign(self.identity, core.enc_message(self.enc_pub))

    # ---- gates
    def gate(self) -> tuple[bool, str]:
        t = self.now()
        if t - self._gate[0] > 3:
            ok, why = self.policy_fn()
            if ok and not self.config().get("enabled"):
                ok, why = False, "The phone companion is off."
            self._gate = (t, ok, why)
        return self._gate[1], self._gate[2]

    def _signed(self, status: int, obj: Any, nonce: str) -> tuple[int, dict[str, str], bytes]:
        st, h, b = _json(status, obj)
        if nonce:
            h["X-Srv-Sig"] = core.b64u(core.sign(self.identity, core.response_message(nonce, status, b)))
        return st, h, b

    # ---- entry
    def handle(self, method: str, path: str, headers: dict[str, str], body: bytes, ip: str) -> tuple[int, dict[str, str], bytes]:
        path = path.split("?", 1)[0]
        if not core.client_allowed(ip, self.allow_loopback):
            return _json(403, {"error": "not allowed"})
        if self.lockout.blocked(ip) or not self.per_ip.allow(ip):
            return _json(429, {"error": "slow down"})
        ok, why = self.gate()
        if not ok:
            return _json(403, {"error": "off"})
        if len(body) > core.MAX_BODY:
            return _json(413, {"error": "too large"})
        if method == "GET" and path in STATIC:
            return self._static(path)
        try:
            if method == "POST" and path == "/api/pair":
                return self._pair(ip, body)
            if method == "POST" and path == "/api/session":
                return self._session(ip, headers, body)
            if path.startswith("/api/"):
                return self._api(ip, method, path, headers, body)
        except Exception as e:                                   # never echo what failed
            print(f"companion: internal error ({type(e).__name__})", file=sys.stderr, flush=True)
            return _json(500, {"error": "failed"})
        return _json(404, {"error": "not found"})

    def _static(self, path: str):
        name, ctype = STATIC[path]
        try:
            data = (self.web / name).read_bytes()
        except OSError:
            return _json(404, {"error": "missing"})
        h = {"Content-Type": ctype}
        if name == "sw.js":
            h["Service-Worker-Allowed"] = "/"
        return 200, h, data

    # ---- pairing
    def _pair(self, ip: str, body: bytes):
        def refuse():
            self.lockout.fail(ip)
            return _json(401, {"error": "not allowed"})
        if not self.pair_global.allow("all"):
            return _json(429, {"error": "slow down"})
        try:
            d = json.loads(body)
            token, nonce = str(d["token"]), str(d["nonce"])
            name = core.clean_name(d.get("name"))
            pub = core.unb64u(d["pub"])
            sig = core.unb64u(d["sig"])
            core.pub_from_raw(pub)
        except Exception:
            return refuse()
        if not core._NONCE_RE.match(nonce) or not core.verify_sig(pub, core.pair_message(token, str(d.get("name", "")), nonce), sig):
            return refuse()
        if not core.consume_pairing(token, self.run_dir, self.now()):
            return refuse()
        dev = self.devices.add(name, pub, self.now())
        if dev is None:
            return self._signed(409, {"error": "Too many phones are paired. Remove one first."}, nonce)
        self.desk.paired(dev["name"])
        return self._signed(200, {"device": dev["id"], "name": dev["name"], "srv_pub": core.b64u(self.id_pub),
                                  "enc_pub": core.b64u(self.enc_pub), "enc_sig": core.b64u(self.enc_sig)}, nonce)

    # ---- sessions and signed requests
    def _verify(self, ip: str, method: str, path: str, headers: dict[str, str], body: bytes, session: str):
        """The paired device whose key signed this request, or None (and a strike against the address)."""
        did, ts, nonce, sig = (headers.get(k, "") for k in ("x-device", "x-ts", "x-nonce", "x-sig"))
        dev = self.devices.get(did) if core._ID_RE.match(did) else None
        ok = False
        if dev:
            try:
                ok = core.verify_sig(core.unb64u(dev["pub"]), core.request_message(method, path, ts, nonce, body, session), core.unb64u(sig))
            except Exception:
                ok = False
        if not ok or not self.replay.check(did, ts, nonce):
            self.lockout.fail(ip)
            return None, nonce
        return dev, nonce

    def _session(self, ip: str, headers: dict[str, str], body: bytes):
        dev, nonce = self._verify(ip, "POST", "/api/session", headers, body, "")
        if not dev:
            return _json(401, {"error": "not allowed"})
        self.devices.touch(dev["id"], self.now())
        tok = self.sessions.new(dev["id"])
        return self._signed(200, {"session": tok, "ttl": int(core.SESSION_TTL_S), "name": dev["name"],
                                  "enc_pub": core.b64u(self.enc_pub), "enc_sig": core.b64u(self.enc_sig)}, nonce)

    def _api(self, ip: str, method: str, path: str, headers: dict[str, str], body: bytes):
        auth = headers.get("authorization", "")
        tok = auth[7:] if auth.startswith("Bearer ") else ""
        did = self.sessions.device(tok) if tok else None
        if not did:
            return _json(401, {"error": "session"})          # expired: the app signs in again (not a strike)
        dev, nonce = self._verify(ip, method, path, headers, body, tok)
        if not dev or dev["id"] != did:                       # a removed phone stops working at once
            if not dev:
                self.sessions.drop_device(did)
            return _json(401, {"error": "not allowed"})
        S = lambda st, o: self._signed(st, o, nonce)          # noqa: E731
        try:
            req = json.loads(body) if method == "POST" and body else {}
            if not isinstance(req, dict):
                raise ValueError
        except ValueError:
            return S(400, {"error": "bad request"})
        if method == "GET" and path == "/api/cards":
            return S(200, {"card": self.desk.public(self.desk.pending())})
        if method == "GET" and path == "/api/notifications":
            return S(200, {"items": self.desk.notifications()})
        if method == "POST" and path == "/api/unpair":
            self.devices.remove(dev["id"])
            self.sessions.drop_device(dev["id"])
            return S(200, {"ok": True})
        if method == "POST" and path in ("/api/answer", "/api/password"):
            if not self.answers.allow(dev["id"]):
                return S(429, {"error": "slow down"})
            cid = str(req.get("id", ""))
            if path == "/api/answer":
                st, out = self.desk.answer(cid, req, dev)
                return S(st, out)
            try:
                blob = core.unb64u(req.get("ct", ""))
            except Exception:
                return S(400, {"error": "bad request"})
            value = core.decrypt_password(self.enc_key, blob, cid)
            if value is None:
                return S(400, {"error": "That could not be read. Try again."})
            st, out = self.desk.password(cid, str(req.get("seen", "")), value, dev)
            return S(st, out)
        return S(404, {"error": "not found"})


# --------------------------------------------------------------------------- HTTP plumbing

class _Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.0"
    server_version = "obuntu-phone"
    sys_version = ""
    timeout = 10

    def setup(self) -> None:
        ctx = getattr(self.server, "tls", None)
        if ctx is not None:
            self.request.settimeout(10)
            self.request = ctx.wrap_socket(self.request, server_side=True)
        super().setup()

    def finish(self) -> None:
        try:
            super().finish()
        finally:
            try:
                self.request.close()        # the TLS socket replaced the accepted one in setup()
            except OSError:
                pass

    def _go(self, method: str) -> None:
        n = 0
        if method == "POST":
            try:
                n = int(self.headers.get("Content-Length", "0"))
            except ValueError:
                n = -1
            if n < 0 or n > core.MAX_BODY:
                self.send_error(413)
                return
        body = self.rfile.read(n) if n else b""
        hdrs = {k.lower(): v for k, v in self.headers.items()}
        st, h, out = self.server.app.handle(method, self.path, hdrs, body, self.client_address[0])   # type: ignore[attr-defined]
        self.send_response(st)
        for k, v in {**BASE_HEADERS, **h}.items():
            self.send_header(k, v)
        self.send_header("Content-Length", str(len(out)))
        self.end_headers()
        self.wfile.write(out)

    def do_GET(self) -> None:  # noqa: N802
        self._go("GET")

    def do_POST(self) -> None:  # noqa: N802
        self._go("POST")

    def do_PUT(self) -> None:  # noqa: N802
        self.send_error(405)

    do_DELETE = do_PATCH = do_PUT

    def log_message(self, fmt: str, *args: Any) -> None:
        pass            # nothing about phones, paths or bodies in logs; the app logs only failures


class Listener(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    request_queue_size = 16

    def __init__(self, addr: str, port: int, app: App, tls: ssl.SSLContext | None) -> None:
        self.address_family = socket.AF_INET6 if ":" in addr else socket.AF_INET
        self.app, self.tls = app, tls
        self._slots = threading.BoundedSemaphore(MAX_CONNECTIONS)
        super().__init__((addr, port), _Handler)

    def server_bind(self) -> None:
        self.socket.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        super().server_bind()

    def process_request(self, request, client_address) -> None:
        if not self._slots.acquire(blocking=False):
            self.shutdown_request(request)
            return
        super().process_request(request, client_address)

    def process_request_thread(self, request, client_address) -> None:
        try:
            super().process_request_thread(request, client_address)
        finally:
            self._slots.release()

    def handle_error(self, request, client_address) -> None:
        pass            # a failed handshake or a dropped phone is not news


def tls_context(cert: pathlib.Path, key: pathlib.Path) -> ssl.SSLContext:
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.minimum_version = ssl.TLSVersion.TLSv1_2
    ctx.load_cert_chain(str(cert), str(key))
    return ctx


# --------------------------------------------------------------------------- Tailscale's own HTTPS certificate (when available)

def tailscale_https(directory: pathlib.Path, runner: Callable[[list[str]], tuple[int, str]] | None = None) -> tuple[str, pathlib.Path, pathlib.Path] | None:
    """(dns name, cert, key) from `tailscale cert` when the tailnet has HTTPS on; None otherwise (the self-signed
    certificate, pinned by the phone's app-level check, is used then)."""
    def _run(argv: list[str]) -> tuple[int, str]:
        try:
            r = subprocess.run(argv, capture_output=True, text=True, timeout=30)
            return r.returncode, r.stdout
        except (OSError, subprocess.SubprocessError):
            return 127, ""
    run = runner or _run
    rc, out = run(["tailscale", "status", "--json"])
    try:
        dns = str(json.loads(out)["Self"]["DNSName"]).rstrip(".")
    except Exception:
        return None
    if rc != 0 or not dns or not all(c.isalnum() or c in ".-" for c in dns):
        return None
    cert, key = directory / "ts-cert.pem", directory / "ts-key.pem"
    rc, _ = run(["tailscale", "cert", "--cert-file", str(cert), "--key-file", str(key), dns])
    return (dns, cert, key) if rc == 0 and cert.is_file() and key.is_file() else None


# --------------------------------------------------------------------------- the service

def write_status(urls: list[dict[str, str]], fp: str) -> None:
    core.write_private(core.run_dir() / "status.json", json.dumps({"pid": os.getpid(), "urls": urls, "fp": fp, "ts": time.time()}).encode())


def read_status() -> dict[str, Any]:
    try:
        st = json.loads((core.run_dir() / "status.json").read_text())
        os.kill(int(st["pid"]), 0)
        return st
    except (OSError, ValueError, KeyError, TypeError):
        return {}


def serve(allow_loopback: bool = False, interval: float = 15.0, stop: threading.Event | None = None) -> int:
    stop = stop or threading.Event()
    app = App(allow_loopback=allow_loopback)
    cd = core.config_dir()
    listeners: dict[tuple[str, str], tuple[Listener, threading.Thread]] = {}
    ts_cache: tuple[float, Any] = (0.0, None)
    current: tuple = ()
    fp = core.fingerprint(app.id_pub)
    status = 0
    try:
        while not stop.is_set():
            cfg = core.load_config()
            ok, why = core.policy_allows()
            if not cfg["enabled"] or not ok:
                print(f"companion: stopping ({why or 'turned off'})", file=sys.stderr, flush=True)
                break
            binds = core.select_binds(cfg["interfaces"], core.list_interfaces(), allow_loopback)
            want = (tuple(binds), cfg["port"])
            if want != current:
                for lis, th in listeners.values():
                    lis.shutdown()
                    lis.server_close()
                listeners.clear()
                current = want
                urls: list[dict[str, str]] = []
                failed = False
                if binds:
                    if time.monotonic() - ts_cache[0] > 86400 and any(n.startswith("tailscale") for n, _ in binds):
                        ts_cache = (time.monotonic(), tailscale_https(cd))
                    ts = ts_cache[1] if any(n.startswith("tailscale") for n, _ in binds) else None
                    cert = core.ensure_cert(app.identity, [a for _, a in binds], cd / "server-cert.pem")
                    ctx_self = tls_context(cert, cd / "identity.pem")
                    ctx_ts = tls_context(ts[1], ts[2]) if ts else None
                    failed = False
                    for name, addr in binds:
                        use_ts = bool(ts and ctx_ts and name.startswith("tailscale"))
                        try:
                            lis = Listener(addr, cfg["port"], app, ctx_ts if use_ts else ctx_self)
                        except OSError as e:
                            print(f"companion: cannot listen on {name}:{cfg['port']} ({e.strerror})", file=sys.stderr, flush=True)
                            failed = True
                            continue
                        th = threading.Thread(target=lis.serve_forever, kwargs={"poll_interval": 0.5}, daemon=True)
                        th.start()
                        listeners[(name, addr)] = (lis, th)
                        host = ts[0] if use_ts else (f"[{addr}]" if ":" in addr else addr)
                        urls.append({"iface": name, "url": f"https://{host}:{cfg['port']}", "trusted": "tailscale" if use_ts else "pinned"})
                write_status(urls, fp)
                if binds and failed:
                    current = ()                    # try again next round (the port may have been busy)
                print(f"companion: listening on {len(listeners)} private address(es)", file=sys.stderr, flush=True)
            stop.wait(interval)
    finally:
        for lis, _ in listeners.values():
            lis.shutdown()
            lis.server_close()
        (core.run_dir() / "status.json").unlink(missing_ok=True)
    return status
