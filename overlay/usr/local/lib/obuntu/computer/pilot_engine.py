"""Which engine serves the on-device pilot model, and falling back when it cannot.

  llama-server   llama.cpp's own server (default, works everywhere)
  inferd         obuntu-inferd (obuntu-ai tools/inferd): same model files, port and API, less waiting per click

The choice is `obuntu-computer pilot-model engine [llama-server|inferd]`. Picking inferd never leaves the
pilot without a server: when it is missing, does not start or stops with an error, llama-server takes over.

On-demand idle VRAM release (`idle_timeout > 0`, default 180 s for `pilot-model serve`):
  - A tiny loopback HTTP gate binds the public port while keeping the model unloaded (0 MB VRAM at boot).
  - Read-only probes (`GET /health`, `GET /v1/models`, `GET /models`, `GET /props`) answer immediately
    without starting the backend or waking the GPU.
  - Real inference requests start the configured engine transparently (with `inferd` -> `llama-server`
    fallback), wait until it is healthy, and stream the response back.
  - After `idle_timeout` seconds with no active requests, the backend is cleanly terminated to return
    GPU VRAM to 0 MB (or, when `obuntu-inferd` supports `--idle-evict`, passes that flag directly).
  - `POST /obuntu/unload` or `SIGUSR1` releases VRAM immediately when idle.
"""
from __future__ import annotations

import http.client
import http.server
import json
import os
import pathlib
import signal
import socket
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from typing import Any

from ai import providers as ap

from . import local_models

ENGINES = ("llama-server", "inferd")
DEFAULT_ENGINE = "llama-server"
DEFAULT_IDLE_TIMEOUT_S = 180
# The screenshot is read at its own size instead of being enlarged to 1024 tokens. Zoomed crops still get the full
# detail: the client enlarges those itself (local_vlm.enlarge_crop).
INFERD_IMAGE_MIN_TOKENS = 640
START_TIMEOUT_S = 120.0  # a cold disk can take a minute to read the model

_HOP_BY_HOP = frozenset({
    "connection", "keep-alive", "proxy-authenticate", "proxy-authorization",
    "te", "trailers", "transfer-encoding", "upgrade", "host",
})
_INFERD_CAPS_CACHE: dict[tuple[str, int], bool] = {}


def configured_engine() -> str:
    """OBUNTU_PILOT_ENGINE, else the saved choice, else the default."""
    saved = (ap.load_user_providers().get("providers", {}).get("local-openai") or {}).get("engine", "")
    for name in (os.environ.get("OBUNTU_PILOT_ENGINE", ""), str(saved)):
        if name.strip().lower() in ENGINES:
            return name.strip().lower()
    return DEFAULT_ENGINE


def set_engine(name: str) -> None:
    if name not in ENGINES:
        raise ValueError(f"unknown engine '{name}' (choose {' or '.join(ENGINES)})")
    cfg = ap.load_user_providers()
    cfg.setdefault("providers", {}).setdefault("local-openai", {})["engine"] = name
    ap.save_user_providers(cfg)


def configured_idle_timeout() -> int:
    """Seconds of idleness before unloading the pilot model from VRAM (0 = always loaded)."""
    env_raw = os.environ.get("OBUNTU_PILOT_IDLE_TIMEOUT", "").strip()
    if env_raw:
        try:
            v = int(env_raw)
            if v >= 0:
                return v
        except ValueError:
            pass
    saved = (ap.load_user_providers().get("providers", {}).get("local-openai") or {}).get("idle_timeout")
    if saved is not None and not isinstance(saved, bool):
        try:
            v = int(saved)
            if v >= 0:
                return v
        except (TypeError, ValueError):
            pass
    return DEFAULT_IDLE_TIMEOUT_S


def set_idle_timeout(seconds: int) -> None:
    val = int(seconds)
    if val < 0:
        raise ValueError("idle timeout must be >= 0 seconds (0 disables idle unload)")
    cfg = ap.load_user_providers()
    cfg.setdefault("providers", {}).setdefault("local-openai", {})["idle_timeout"] = val
    ap.save_user_providers(cfg)


def configured_port(default: int = 8080) -> int:
    """Configured loopback port for local-openai (from providers.toml), else default."""
    base_url = str((ap.load_user_providers().get("providers", {}).get("local-openai") or {}).get("base_url") or "")
    if base_url:
        try:
            p = urllib.parse.urlparse(base_url).port
            if p and 1024 <= p <= 65535:
                return int(p)
        except ValueError:
            pass
    return default


def find_inferd() -> str:
    """obuntu-inferd lives next to the llama.cpp libraries it was built against: in its own folder when it has newer
    ones, else beside llama-server."""
    xdg = os.environ.get("XDG_DATA_HOME", "").strip()
    data_root = pathlib.Path(xdg).expanduser() if xdg else pathlib.Path.home() / ".local/share"
    override = os.environ.get("OBUNTU_INFERD", "").strip()
    paths = [pathlib.Path(override).expanduser()] if override else []
    paths += [data_root / "obuntu/llm-engines" / d / "obuntu-inferd" for d in ("inferd", "llama-cuda")]
    return next((str(p) for p in paths if p.is_file() and os.access(p, os.X_OK)), "")


def inferd_supports_idle_evict(binary: str) -> bool:
    """True when `obuntu-inferd` advertises native `--idle-evict` support."""
    override = os.environ.get("OBUNTU_INFERD_IDLE_EVICT", "").strip().lower()
    if override in ("1", "true", "yes", "on"):
        return True
    if override in ("0", "false", "no", "off"):
        return False
    if not binary or not os.path.isfile(binary) or not os.access(binary, os.X_OK):
        return False
    try:
        mtime_ns = os.stat(binary).st_mtime_ns
    except OSError:
        return False
    key = (binary, mtime_ns)
    if key in _INFERD_CAPS_CACHE:
        return _INFERD_CAPS_CACHE[key]
    supported = False
    try:
        r = subprocess.run([binary, "--help"], capture_output=True, text=True, timeout=5)
        supported = "--idle-evict" in ((r.stdout or "") + "\n" + (r.stderr or ""))
    except (OSError, subprocess.SubprocessError):
        supported = False
    _INFERD_CAPS_CACHE[key] = supported
    return supported


def _flag_val(argv: list[str], flag: str, default: str = "") -> str:
    try:
        idx = argv.index(flag)
        return argv[idx + 1] if idx + 1 < len(argv) else default
    except ValueError:
        return default


def _replace_port(argv: list[str], port: int) -> list[str]:
    out = list(argv)
    if "--port" in out:
        idx = out.index("--port")
        if idx + 1 < len(out):
            out[idx + 1] = str(port)
            return out
    return [*out, "--port", str(port)]


def _pick_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind((local_models.LOOPBACK_HOST, 0))
        return int(s.getsockname()[1])


def inferd_argv(server_argv: list[str], binary: str = "obuntu-inferd", *,
                idle_timeout: int = 0) -> list[str] | None:
    """The same model, port and picture budget as this llama-server command, or None when inferd cannot serve it."""
    val = lambda flag: _flag_val(server_argv, flag)  # noqa: E731
    if not val("-m") or not val("--mmproj") or val("--host") != local_models.LOOPBACK_HOST:
        return None
    if val("--n-gpu-layers") in ("", "0"):
        return None  # only measured on a GPU
    argv = [binary, "-m", val("-m"), "--mmproj", val("--mmproj"), "--port", val("--port"), "--ngl", val("--n-gpu-layers"),
            "--threads", val("--threads") or "4",
            # Two pictures stay in memory (the screen and the zoomed crop), each with llama-server's context size.
            "--slots", "2", "--ctx", str(2 * int(val("--ctx-size") or 4096)),
            # Check wording repeated from earlier answers several tokens at a time: about 0.2 s less per click,
            # same accuracy (741 screens, 2 answers better and 2 worse).
            "--guess", "10"]
    for flag in ("--image-max-tokens", "--alias"):
        if val(flag):
            argv += [flag, val(flag)]
    if val("--image-min-tokens"):
        argv += ["--image-min-tokens", str(min(INFERD_IMAGE_MIN_TOKENS, int(val("--image-min-tokens"))))]
    if idle_timeout > 0 and inferd_supports_idle_evict(binary):
        argv += ["--idle-evict", str(int(idle_timeout))]
    return argv


def _is_inferd_up(port: int) -> bool:
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{port}/health", timeout=1.0) as r:
            return r.status == 200 and json.loads(r.read().decode("utf-8")).get("engine") == "obuntu-inferd"
    except (OSError, ValueError, AttributeError):
        return False


def _is_http_healthy(port: int) -> bool:
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{port}/health", timeout=1.0) as r:
            return r.status == 200
    except (OSError, ValueError):
        return False


def _terminate_proc(proc: subprocess.Popen | None, timeout: float = 10.0) -> None:
    if proc is None or proc.poll() is not None:
        return
    proc.terminate()
    try:
        proc.wait(timeout=timeout)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait()


def _inferd_env(binary: str, env: dict[str, str]) -> dict[str, str]:
    prev = env.get("LD_LIBRARY_PATH", "")
    lib = str(pathlib.Path(binary).resolve().parent)
    return {**env, "LD_LIBRARY_PATH": f"{lib}:{prev}" if prev else lib, "OBUNTU_BACKEND_DIR": lib}


def _run_inferd(argv: list[str], env: dict[str, str], port: int) -> bool:
    """Run until it ends. True when it was asked to stop, False when llama-server should take over."""
    try:
        proc = subprocess.Popen(argv, env=env)
    except OSError as e:
        print(f"obuntu-inferd could not start: {e}", file=sys.stderr, flush=True)
        return False
    try:
        give_up = time.monotonic() + START_TIMEOUT_S
        while proc.poll() is None and not _is_inferd_up(port):
            if time.monotonic() > give_up:
                print("obuntu-inferd did not become ready in time.", file=sys.stderr, flush=True)
                return False
            time.sleep(0.25)
        code = proc.wait()
        print(f"obuntu-inferd stopped with code {code}.", file=sys.stderr, flush=True)
        return code == 0
    finally:  # also on Ctrl+C: the GPU memory must be free before anything else loads
        _terminate_proc(proc)


class _ReusableThreadingHTTPServer(http.server.ThreadingHTTPServer):
    allow_reuse_address = True
    daemon_threads = True


class OnDemandPilotProxy:
    """Loopback HTTP proxy that keeps the Pilot model unloaded (0 MB VRAM) when idle.

    - Read-only probes (`/health`, `/v1/models`, `/models`, `/props`) never launch the backend.
    - Inference requests start the configured engine (`obuntu-inferd`, falling back to `llama-server`)
      on an internal ephemeral loopback port, wait for `/health`, and proxy the response.
    - After `idle_timeout` seconds with zero in-flight requests, the backend is stopped cleanly
      (unless `obuntu-inferd` was started with its own native `--idle-evict` flag).
    """

    def __init__(self, server_argv: list[str], env: dict[str, str], *,
                 idle_timeout: float = DEFAULT_IDLE_TIMEOUT_S,
                 public_port: int | None = None) -> None:
        self.server_argv = list(server_argv)
        self.env = dict(env)
        self.idle_timeout = float(idle_timeout)
        self.public_port = int(public_port if public_port is not None else (_flag_val(server_argv, "--port", "8080") or 8080))
        self.alias = _flag_val(server_argv, "--alias", "obuntu-actor-vl") or "obuntu-actor-vl"

        self._lock = threading.Lock()
        self._start_lock = threading.Lock()
        self._stop_ev = threading.Event()
        self._proc: subprocess.Popen | None = None
        self._backend_port: int = 0
        self._active_engine: str = ""
        self._native_idle_evict: bool = False
        self._in_flight: int = 0
        self._unloading: bool = False
        self._last_activity: float = 0.0
        self._starts: int = 0
        self._evictions: int = 0
        self._httpd: _ReusableThreadingHTTPServer | None = None
        self._serving: bool = False
        self._serve_thread: threading.Thread | None = None
        self._reaper: threading.Thread | None = None

    @property
    def is_running(self) -> bool:
        with self._lock:
            return self._proc is not None and not self._unloading and self._proc.poll() is None and self._backend_port > 0

    def health_payload(self) -> dict[str, Any]:
        with self._lock:
            running = self._proc is not None and not self._unloading and self._proc.poll() is None and self._backend_port > 0
            state = "unloading" if self._unloading else ("running" if running else "idle")
            eng = self._active_engine if running else configured_engine()
            return {
                "status": "ok",
                "state": state,
                "engine": eng,
                "model": self.alias,
                "on_demand": True,
                "idle_timeout": self.idle_timeout,
                "native_idle_evict": self._native_idle_evict if running else False,
                "in_flight": self._in_flight,
                "starts": self._starts,
                "evictions": self._evictions,
            }

    def _spawn_and_wait(self, argv: list[str], env: dict[str, str], port: int, *,
                        expect_inferd: bool) -> subprocess.Popen | None:
        try:
            proc = subprocess.Popen(argv, env=env)
        except OSError as e:
            print(f"{argv[0]} could not start: {e}", file=sys.stderr, flush=True)
            return None
        give_up = time.monotonic() + START_TIMEOUT_S
        check = _is_inferd_up if expect_inferd else _is_http_healthy
        while proc.poll() is None and not self._stop_ev.is_set():
            if check(port):
                return proc
            if time.monotonic() > give_up:
                print(f"{argv[0]} did not become ready in time.", file=sys.stderr, flush=True)
                _terminate_proc(proc)
                return None
            time.sleep(0.15)
        _terminate_proc(proc)
        return None

    def ensure_backend(self) -> tuple[int, str]:
        with self._lock:
            if self._proc is not None and not self._unloading and self._proc.poll() is None and self._backend_port > 0:
                return self._backend_port, self._active_engine
        with self._start_lock:
            with self._lock:
                if self._proc is not None and self._proc.poll() is None and self._backend_port > 0:
                    return self._backend_port, self._active_engine
                self._proc = None
                self._backend_port = 0
                self._active_engine = ""
                self._native_idle_evict = False

            if self._stop_ev.is_set():
                raise RuntimeError("proxy is shutting down")

            proc: subprocess.Popen | None = None
            engine = ""
            backend_port = 0
            native_evict = False

            if configured_engine() == "inferd":
                binary = find_inferd()
                cand_port = _pick_free_port()
                idle_arg = int(self.idle_timeout) if self.idle_timeout >= 1 else 0
                argv = inferd_argv(_replace_port(self.server_argv, cand_port), binary, idle_timeout=idle_arg) if binary else None
                if argv is None:
                    why = "it is not installed" if not binary else "it does not support this model or machine"
                    print(f"obuntu-inferd is selected but {why}; using llama-server.", file=sys.stderr, flush=True)
                else:
                    proc = self._spawn_and_wait(argv, _inferd_env(binary, self.env), cand_port, expect_inferd=True)
                    if proc is not None:
                        engine = "obuntu-inferd"
                        backend_port = cand_port
                        native_evict = "--idle-evict" in argv
                    else:
                        print("Falling back to llama-server.", file=sys.stderr, flush=True)

            if proc is None:
                cand_port = _pick_free_port()
                argv = _replace_port(self.server_argv, cand_port)
                proc = self._spawn_and_wait(argv, self.env, cand_port, expect_inferd=False)
                if proc is None:
                    raise RuntimeError("local pilot model server failed to start")
                engine = "llama-server"
                backend_port = cand_port
                native_evict = False

            with self._lock:
                self._proc = proc
                self._backend_port = backend_port
                self._active_engine = engine
                self._native_idle_evict = native_evict
                self._last_activity = time.monotonic()
                self._starts += 1
            return backend_port, engine

    def unload(self, *, force: bool = False, reason: str = "requested") -> tuple[bool, str]:
        with self._start_lock:
            with self._lock:
                if self._proc is None:
                    return True, "already idle"
                if self._in_flight > 0 and not force:
                    return False, "request in progress"
                proc = self._proc
                eng = self._active_engine
                self._unloading = True
            was_alive = proc.poll() is None
            try:
                _terminate_proc(proc)
            finally:
                with self._lock:
                    self._proc = None
                    self._backend_port = 0
                    self._active_engine = ""
                    self._native_idle_evict = False
                    self._unloading = False
                    if was_alive:
                        self._evictions += 1
            if was_alive:
                print(f"pilot-engine: unloaded {eng or 'backend'} ({reason}) to free GPU memory.", file=sys.stderr, flush=True)
                return True, "unloaded"
            return True, "already idle"

    def _reaper_loop(self) -> None:
        step = min(5.0, max(0.05, self.idle_timeout / 4.0)) if self.idle_timeout > 0 else 5.0
        while not self._stop_ev.wait(step):
            if self.idle_timeout <= 0:
                continue
            should_unload = False
            with self._lock:
                if self._proc is not None and not self._native_idle_evict and self._in_flight == 0:
                    if self._proc.poll() is not None:
                        self._proc = None
                        self._backend_port = 0
                        self._active_engine = ""
                    elif time.monotonic() - self._last_activity >= self.idle_timeout:
                        should_unload = True
            if should_unload:
                self.unload(force=False, reason=f"idle {self.idle_timeout:g}s")

    def _make_handler(self):
        proxy = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, fmt: str, *args: Any) -> None:  # noqa: ARG002
                pass

            def _send_json(self, code: int, payload: dict[str, Any]) -> None:
                raw = json.dumps(payload).encode("utf-8")
                self.send_response(code)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(raw)))
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(raw)

            def _handle_probe(self, path: str) -> bool:
                if path == "/health":
                    self._send_json(200, proxy.health_payload())
                    return True
                if path in ("/v1/models", "/models"):
                    running = proxy.is_running
                    self._send_json(200, {
                        "object": "list",
                        "data": [{
                            "id": proxy.alias,
                            "object": "model",
                            "owned_by": "obuntu",
                            "state": "running" if running else "idle",
                        }],
                    })
                    return True
                if path == "/props":
                    self._send_json(200, {
                        "is_sleeping": not proxy.is_running,
                        "model_alias": proxy.alias,
                        "on_demand": True,
                        "idle_timeout": proxy.idle_timeout,
                    })
                    return True
                return False

            def _forward(self) -> None:
                parsed = urllib.parse.urlsplit(self.path)
                if self.command == "GET" and self._handle_probe(parsed.path):
                    return
                if self.command == "POST" and parsed.path == "/obuntu/unload":
                    qs = urllib.parse.parse_qs(parsed.query)
                    force = (qs.get("force", ["0"])[0]).lower() in ("1", "true", "yes")
                    ok, msg = proxy.unload(force=force, reason="manual unload")
                    self._send_json(200 if ok else 409, {"ok": ok, "message": msg, "state": "running" if proxy.is_running else "idle"})
                    return

                length_hdr = self.headers.get("Content-Length")
                body: bytes | None = None
                if length_hdr is not None:
                    try:
                        n = max(0, int(length_hdr))
                    except ValueError:
                        n = 0
                    body = self.rfile.read(n) if n else b""

                fwd_headers = {k: v for k, v in self.headers.items() if k.lower() not in _HOP_BY_HOP}
                if body is not None:
                    fwd_headers["Content-Length"] = str(len(body))
                fwd_headers["Connection"] = "close"

                with proxy._lock:
                    proxy._in_flight += 1
                    proxy._last_activity = time.monotonic()
                conn: http.client.HTTPConnection | None = None
                try:
                    backend_port, _ = proxy.ensure_backend()
                    conn = http.client.HTTPConnection(local_models.LOOPBACK_HOST, backend_port, timeout=300)
                    conn.request(self.command, self.path, body=body, headers=fwd_headers)
                    resp = conn.getresponse()

                    self.send_response(resp.status, resp.reason)
                    resp_len = None
                    is_sse = False
                    for k, v in resp.getheaders():
                        kl = k.lower()
                        if kl in _HOP_BY_HOP:
                            continue
                        if kl == "content-length":
                            resp_len = v
                        if kl == "content-type" and "text/event-stream" in v.lower():
                            is_sse = True
                        self.send_header(k, v)
                    self.send_header("Connection", "close")
                    self.end_headers()
                    self.close_connection = True

                    if is_sse:
                        while True:
                            line = resp.readline()
                            if not line:
                                break
                            self.wfile.write(line)
                            self.wfile.flush()
                    else:
                        chunk_sz = 65536 if resp_len is not None else 4096
                        while True:
                            chunk = resp.read(chunk_sz)
                            if not chunk:
                                break
                            self.wfile.write(chunk)
                            self.wfile.flush()
                except (OSError, http.client.HTTPException, RuntimeError) as e:
                    try:
                        self._send_json(503, {"error": {"message": f"local pilot server unavailable: {e}", "type": "server_error"}})
                    except OSError:
                        pass
                finally:
                    if conn is not None:
                        try:
                            conn.close()
                        except OSError:
                            pass
                    with proxy._lock:
                        proxy._in_flight = max(0, proxy._in_flight - 1)
                        proxy._last_activity = time.monotonic()

            do_GET = _forward
            do_POST = _forward
            do_PUT = _forward
            do_DELETE = _forward
            do_OPTIONS = _forward

        return Handler

    def start(self, *, background: bool = False) -> int:
        self._httpd = _ReusableThreadingHTTPServer((local_models.LOOPBACK_HOST, self.public_port), self._make_handler())
        self.public_port = int(self._httpd.server_address[1])
        self._reaper = threading.Thread(target=self._reaper_loop, name="pilot-idle-reaper", daemon=True)
        self._reaper.start()
        if background:
            self._serving = True
            self._serve_thread = threading.Thread(target=self._serve_loop, name="pilot-proxy-http", daemon=True)
            self._serve_thread.start()
        return self.public_port

    def _serve_loop(self) -> None:
        assert self._httpd is not None
        try:
            self._httpd.serve_forever(poll_interval=0.1)
        finally:
            self._serving = False

    def serve_forever(self) -> None:
        if self._httpd is None:
            self.start()
        self._serving = True
        try:
            self._serve_loop()
        finally:
            self.shutdown()

    def shutdown(self) -> None:
        self._stop_ev.set()
        httpd = self._httpd
        self._httpd = None
        if httpd is not None:
            try:
                if self._serving:
                    httpd.shutdown()
                httpd.server_close()
            except OSError:
                pass
        if self._serve_thread is not None and self._serve_thread is not threading.current_thread():
            self._serve_thread.join(timeout=2.0)
            self._serve_thread = None
        self.unload(force=True, reason="shutdown")


def serve_on_demand(server_argv: list[str], env: dict[str, str], *,
                    idle_timeout: float = DEFAULT_IDLE_TIMEOUT_S) -> tuple[int, str]:
    """Run the on-demand loopback proxy until SIGTERM/SIGINT, freeing GPU VRAM when idle."""
    proxy = OnDemandPilotProxy(server_argv, env, idle_timeout=idle_timeout)
    try:
        port = proxy.start()
    except OSError as e:
        print(f"pilot-engine: cannot bind 127.0.0.1:{proxy.public_port}: {e}", file=sys.stderr, flush=True)
        return 1, "on-demand"

    def _stop(_sig: int, _frame: Any) -> None:
        threading.Thread(target=proxy.shutdown, daemon=True).start()

    def _unload(_sig: int, _frame: Any) -> None:
        threading.Thread(target=lambda: proxy.unload(force=False, reason="SIGUSR1"), daemon=True).start()

    prev_term = signal.signal(signal.SIGTERM, _stop)
    prev_int = signal.signal(signal.SIGINT, _stop)
    prev_usr1 = signal.signal(signal.SIGUSR1, _unload) if hasattr(signal, "SIGUSR1") else None
    print(f"pilot-engine: on-demand loopback ready on 127.0.0.1:{port} (idle unload: {idle_timeout:g}s, 0 MB VRAM idle)",
          file=sys.stderr, flush=True)
    try:
        proxy.serve_forever()
    finally:
        signal.signal(signal.SIGTERM, prev_term)
        signal.signal(signal.SIGINT, prev_int)
        if prev_usr1 is not None:
            signal.signal(signal.SIGUSR1, prev_usr1)
    return 0, "on-demand"


def unload_running(port: int | None = None, *, force: bool = False) -> tuple[bool, dict[str, Any]]:
    """Ask a running on-demand pilot server to unload its model from GPU VRAM immediately."""
    p = int(port if port is not None else configured_port())
    url = f"http://{local_models.LOOPBACK_HOST}:{p}/obuntu/unload" + ("?force=1" if force else "")
    req = urllib.request.Request(url, data=b"", method="POST")
    try:
        with urllib.request.urlopen(req, timeout=15) as r:
            data = json.loads(r.read().decode("utf-8"))
            return bool(data.get("ok", True)), data
    except urllib.error.HTTPError as e:
        try:
            data = json.loads(e.read().decode("utf-8"))
        except Exception:
            data = {"ok": False, "message": f"HTTP {e.code}"}
        return False, data
    except (OSError, ValueError) as e:
        return False, {"ok": False, "message": f"No on-demand pilot server reachable on 127.0.0.1:{p} ({e})"}


def run_server(server_argv: list[str], env: dict[str, str], *, idle_timeout: float = 0.0) -> tuple[int, str]:
    """Serve with the configured engine. `server_argv` is the llama-server command. Returns (exit code, engine)."""
    if idle_timeout > 0:
        return serve_on_demand(server_argv, env, idle_timeout=idle_timeout)
    if configured_engine() == "inferd":
        binary = find_inferd()
        argv = inferd_argv(server_argv, binary) if binary else None
        if argv is None:
            why = "it is not installed" if not binary else "it does not support this model or machine"
            print(f"obuntu-inferd is selected but {why}; using llama-server.", file=sys.stderr, flush=True)
        else:
            if _run_inferd(argv, _inferd_env(binary, env), int(_flag_val(argv, "--port", "8080"))):
                return 0, "obuntu-inferd"
            print("Falling back to llama-server.", file=sys.stderr, flush=True)
    try:
        return subprocess.run(server_argv, env=env).returncode, "llama-server"
    except OSError as e:
        print(f"llama-server could not start: {e}", file=sys.stderr, flush=True)
        return 127, "llama-server"


def status() -> dict[str, Any]:
    inferd = find_inferd()
    return {
        "engine": configured_engine(),
        "engines": list(ENGINES),
        "inferd": inferd,
        "inferd_idle_evict": inferd_supports_idle_evict(inferd) if inferd else False,
        "idle_timeout": configured_idle_timeout(),
        "llama_server": local_models.find_llama_server()[0],
    }
