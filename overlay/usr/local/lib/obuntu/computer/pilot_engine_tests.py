"""The pilot must always end up with a working model server, whichever engine is picked,
and release GPU VRAM back to 0 MB when idle."""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import concurrent.futures
import json
import os
import pathlib
import socket
import subprocess
import sys
import tempfile
import time
import unittest
import unittest.mock
import urllib.request

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
from ai import providers as ap  # noqa: E402
from computer import pilot_engine as PE  # noqa: E402

# Stand-in engines: argv is what the real ones get.
HEALTHY = """import http.server, sys, threading, os
port = int(sys.argv[sys.argv.index('--port') + 1])
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200); self.end_headers(); self.wfile.write(b'{"status":"ok","engine":"obuntu-inferd"}')
        threading.Timer(0.3, os._exit, (%d,)).start()
    def log_message(self, *a): pass
http.server.HTTPServer(('127.0.0.1', port), H).serve_forever()
"""

# Persistent stand-in backend for on-demand proxy tests: writes PID + argv to a log file,
# serves /health, JSON /v1/chat/completions, and SSE streaming when stream=true.
PERSISTENT_SERVER = """import http.server, json, os, signal, sys, time
if '--help' in sys.argv:
    print(%r)
    raise SystemExit(0)
port = int(sys.argv[sys.argv.index('--port') + 1])
log_path = %r
engine_name = %r
with open(log_path, 'a', encoding='utf-8') as f:
    f.write(json.dumps({'pid': os.getpid(), 'port': port, 'argv': sys.argv[1:]}) + '\\n')
signal.signal(signal.SIGTERM, lambda *a: os._exit(0))
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        if self.path == '/health':
            body = json.dumps({'status': 'ok', 'engine': engine_name}).encode()
            self.send_response(200); self.send_header('Content-Type', 'application/json'); self.send_header('Content-Length', str(len(body))); self.end_headers(); self.wfile.write(body)
            return
        self.send_response(404); self.end_headers()
    def do_POST(self):
        n = int(self.headers.get('Content-Length', '0') or '0')
        raw = self.rfile.read(n) if n else b'{}'
        req = json.loads(raw.decode() or '{}')
        if req.get('delay'):
            time.sleep(float(req['delay']))
        if req.get('stream'):
            self.send_response(200)
            self.send_header('Content-Type', 'text/event-stream')
            self.send_header('Connection', 'close')
            self.end_headers()
            for chunk in (b'data: {"choices":[{"delta":{"content":"hi "}}]}\\n\\n',
                          b'data: {"choices":[{"delta":{"content":"there"}}]}\\n\\n',
                          b'data: [DONE]\\n\\n'):
                self.wfile.write(chunk); self.wfile.flush()
            return
        body = json.dumps({'engine': engine_name, 'pid': os.getpid(), 'echo': req.get('prompt', '')}).encode()
        self.send_response(200); self.send_header('Content-Type', 'application/json'); self.send_header('Content-Length', str(len(body))); self.end_headers(); self.wfile.write(body)
http.server.ThreadingHTTPServer(('127.0.0.1', port), H).serve_forever()
"""


def _get_json(url: str) -> dict:
    with urllib.request.urlopen(url, timeout=5) as r:
        return json.loads(r.read().decode("utf-8"))


def _post_json(url: str, payload: dict) -> dict:
    req = urllib.request.Request(url, data=json.dumps(payload).encode("utf-8"),
                                 headers={"Content-Type": "application/json"}, method="POST")
    with urllib.request.urlopen(req, timeout=10) as r:
        return json.loads(r.read().decode("utf-8"))


class PilotEngineTests(unittest.TestCase):
    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = pathlib.Path(tmp.name)
        self.lib = self.base / "obuntu/llm-engines/llama-cuda"
        self.lib.mkdir(parents=True)
        PE._INFERD_CAPS_CACHE.clear()
        env = {k: v for k, v in os.environ.items()
               if k not in ("OBUNTU_PILOT_ENGINE", "OBUNTU_PILOT_IDLE_TIMEOUT",
                            "OBUNTU_INFERD", "OBUNTU_INFERD_IDLE_EVICT", "LD_LIBRARY_PATH")}
        for p in (unittest.mock.patch.dict(os.environ, {**env, "XDG_DATA_HOME": str(self.base)}, clear=True),
                  unittest.mock.patch.object(ap, "USER_CFG_DIR", self.base / "cfg"),
                  unittest.mock.patch.object(ap, "PROVIDERS_CFG_PATH", self.base / "cfg/providers.toml"),
                  unittest.mock.patch.object(PE, "START_TIMEOUT_S", 5.0)):
            p.start()
            self.addCleanup(p.stop)
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            self.port = s.getsockname()[1]
        self.marker = self.base / "llama-ran"
        self.server = [str(self.script("llama-server", f"open({str(self.marker)!r}, 'w').close()")), "-m", "a.gguf", "--mmproj", "m.gguf",
                       "--host", "127.0.0.1", "--port", str(self.port), "--threads", "4", "--ctx-size", "4096",
                       "--n-gpu-layers", "99", "--image-min-tokens", "1024", "--image-max-tokens", "2116", "--alias", "obuntu-actor-vl", "--jinja"]

    def script(self, name: str, body: str) -> pathlib.Path:
        p = self.lib / name
        p.write_text(f"#!{sys.executable}\n{body}\n")
        p.chmod(0o755)
        return p

    def run_server(self) -> tuple[int, str]:
        with unittest.mock.patch.object(sys, "stderr"):
            return PE.run_server(self.server, dict(os.environ))

    def test_choice_is_saved_and_env_wins(self) -> None:
        self.assertEqual(PE.configured_engine(), "llama-server")
        ap.save_user_providers({"routes": {"vision": "local-openai"}, "providers": {"local-openai": {"model": "default"}}})
        PE.set_engine("inferd")
        self.assertEqual(PE.configured_engine(), "inferd")
        saved = ap.load_user_providers()
        self.assertEqual(saved["routes"], {"vision": "local-openai"})
        self.assertEqual(saved["providers"]["local-openai"]["model"], "default")
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_PILOT_ENGINE": "llama-server"}):
            self.assertEqual(PE.configured_engine(), "llama-server")
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_PILOT_ENGINE": "nonsense"}):
            self.assertEqual(PE.configured_engine(), "inferd")
        with self.assertRaises(ValueError):
            PE.set_engine("ollama")

    def test_idle_timeout_config_and_env_override(self) -> None:
        self.assertEqual(PE.configured_idle_timeout(), PE.DEFAULT_IDLE_TIMEOUT_S)
        PE.set_idle_timeout(240)
        self.assertEqual(PE.configured_idle_timeout(), 240)
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_PILOT_IDLE_TIMEOUT": "0"}):
            self.assertEqual(PE.configured_idle_timeout(), 0)
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_PILOT_IDLE_TIMEOUT": "bogus"}):
            self.assertEqual(PE.configured_idle_timeout(), 240)
        with self.assertRaises(ValueError):
            PE.set_idle_timeout(-5)

    def test_default_never_starts_inferd(self) -> None:
        self.script("obuntu-inferd", "raise SystemExit('must not run')")
        self.assertEqual(self.run_server(), (0, "llama-server"))

    def test_argv_keeps_model_port_and_picture_budget(self) -> None:
        argv = PE.inferd_argv(self.server, "/x/obuntu-inferd")
        assert argv is not None
        for flag, want in (("-m", "a.gguf"), ("--mmproj", "m.gguf"), ("--port", str(self.port)), ("--ngl", "99"), ("--threads", "4"),
                           ("--ctx", "8192"), ("--guess", "10"), ("--image-min-tokens", "640"), ("--image-max-tokens", "2116")):
            self.assertEqual(argv[argv.index(flag) + 1], want, flag)
        self.assertNotIn("--idle-evict", argv)

    def test_argv_passes_idle_evict_when_inferd_supports_it(self) -> None:
        bin_evict = self.script("obuntu-inferd", "print('usage: obuntu-inferd [--idle-evict SECONDS]')")
        self.assertTrue(PE.inferd_supports_idle_evict(str(bin_evict)))
        argv = PE.inferd_argv(self.server, str(bin_evict), idle_timeout=180)
        assert argv is not None
        self.assertEqual(argv[argv.index("--idle-evict") + 1], "180")
        bin_plain = self.script("obuntu-inferd-plain", "print('usage: obuntu-inferd -m MODEL')")
        self.assertFalse(PE.inferd_supports_idle_evict(str(bin_plain)))
        argv2 = PE.inferd_argv(self.server, str(bin_plain), idle_timeout=180)
        assert argv2 is not None
        self.assertNotIn("--idle-evict", argv2)

    def test_smaller_picture_budgets_are_kept(self) -> None:
        argv = PE.inferd_argv([a if a != "1024" else "512" for a in self.server])
        assert argv is not None
        self.assertEqual(argv[argv.index("--image-min-tokens") + 1], "512")

    def test_own_folder_with_newer_libraries_comes_first(self) -> None:
        old = self.script("obuntu-inferd", "")
        self.assertEqual(PE.find_inferd(), str(old))
        own = self.base / "obuntu/llm-engines/inferd"
        own.mkdir()
        (own / "obuntu-inferd").write_text("#!/bin/sh\n")
        self.assertEqual(PE.find_inferd(), str(old))  # not executable
        (own / "obuntu-inferd").chmod(0o755)
        self.assertEqual(PE.find_inferd(), str(own / "obuntu-inferd"))
        env = PE._inferd_env(PE.find_inferd(), {"LD_LIBRARY_PATH": "/old"})
        self.assertEqual((env["LD_LIBRARY_PATH"], env["OBUNTU_BACKEND_DIR"]), (f"{own.resolve()}:/old", str(own.resolve())))

    def test_argv_refuses_what_inferd_cannot_serve(self) -> None:
        self.assertIsNone(PE.inferd_argv(["llama-server", "-hf", "org/repo:Q4", "--host", "127.0.0.1", "--port", "8080"]))
        cpu = [a if a != "99" else "0" for a in self.server]
        self.assertIsNone(PE.inferd_argv(cpu))
        self.assertIsNone(PE.inferd_argv([a if a != "127.0.0.1" else "0.0.0.0" for a in self.server]))

    def test_falls_back_when_missing_failing_or_crashing(self) -> None:
        PE.set_engine("inferd")
        cases = {"missing": None, "exits at once": "raise SystemExit(1)", "crashes later": HEALTHY % 1}
        for name, body in cases.items():
            with self.subTest(name):
                self.marker.unlink(missing_ok=True)
                if body:
                    self.script("obuntu-inferd", body)
                self.assertEqual(self.run_server(), (0, "llama-server"))
                self.assertTrue(self.marker.exists())

    def test_never_ready_is_stopped_before_falling_back(self) -> None:
        PE.set_engine("inferd")
        pid = self.base / "pid"
        self.script("obuntu-inferd", f"import os, time; open({str(pid)!r}, 'w').write(str(os.getpid())); time.sleep(60)")
        self.assertEqual(self.run_server(), (0, "llama-server"))
        with self.assertRaises(ProcessLookupError):
            os.kill(int(pid.read_text()), 0)

    def test_clean_stop_does_not_start_another_engine(self) -> None:
        PE.set_engine("inferd")
        self.script("obuntu-inferd", HEALTHY % 0)
        self.assertEqual(self.run_server(), (0, "obuntu-inferd"))
        self.assertFalse(self.marker.exists())

    def test_serve_command_uses_the_engine_setting(self) -> None:
        PE.set_engine("inferd")
        seen = self.base / "argv"
        self.script("obuntu-inferd", f"import sys; open({str(seen)!r}, 'w').write(' '.join(sys.argv[1:]))\n" + HEALTHY % 0)
        models = self.base / "obuntu/models/pilot"
        models.mkdir(parents=True)
        for name in ("obuntu-actor-pro-IQ4_XS.gguf", "obuntu-actor-pro-mmproj-q8_0.gguf"):
            (models / name).write_bytes(b"GGUF")
        cfg = self.base / "home/.config/obuntu"
        cfg.mkdir(parents=True)
        (cfg / "providers.toml").write_text('[providers.local-openai]\nengine = "inferd"\n')
        env = {**os.environ, "HOME": str(self.base / "home"), "XDG_CONFIG_HOME": str(self.base / "home/.config"),
               "OBUNTU_PILOT_TIER": "gpu", "OBUNTU_PILOT_ENGINE": "inferd", "PYTHONDONTWRITEBYTECODE": "1"}
        cli = pathlib.Path(__file__).resolve().parents[3] / "bin/obuntu-computer"
        r = subprocess.run([sys.executable, str(cli), "pilot-model", "serve", "--port", str(self.port), "--idle-timeout", "0"],
                           env=env, capture_output=True, text=True, timeout=60)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn(f"--port {self.port}", seen.read_text())
        self.assertIn("--alias obuntu-actor-vl", seen.read_text())

    def test_on_demand_proxy_probes_without_waking_then_wakes_streams_and_evicts(self) -> None:
        log = self.base / "starts.jsonl"
        llama = self.script("llama-server", PERSISTENT_SERVER % ("usage: llama-server", str(log), "llama-server"))
        argv = [str(llama), *self.server[1:]]
        proxy = PE.OnDemandPilotProxy(argv, dict(os.environ), idle_timeout=0.4, public_port=0)
        port = proxy.start(background=True)
        self.addCleanup(proxy.shutdown)

        # 1. At boot: 0 backends started; /health, /v1/models, /props answer without waking GPU
        h = _get_json(f"http://127.0.0.1:{port}/health")
        self.assertEqual(h["state"], "idle")
        self.assertTrue(h["on_demand"])
        m = _get_json(f"http://127.0.0.1:{port}/v1/models")
        self.assertEqual([x["id"] for x in m["data"]], ["obuntu-actor-vl"])
        self.assertEqual(m["data"][0]["state"], "idle")
        props = _get_json(f"http://127.0.0.1:{port}/props")
        self.assertTrue(props["is_sleeping"])
        self.assertFalse(log.exists(), "read-only probes must never start the backend")

        # 2. Concurrent POSTs share one backend launch
        with concurrent.futures.ThreadPoolExecutor(max_workers=3) as ex:
            futs = [ex.submit(_post_json, f"http://127.0.0.1:{port}/v1/chat/completions", {"prompt": f"p{i}"}) for i in range(3)]
            results = [f.result() for f in futs]
        self.assertEqual(len({r["pid"] for r in results}), 1)
        pid1 = results[0]["pid"]
        self.assertEqual(_get_json(f"http://127.0.0.1:{port}/health")["state"], "running")

        # 3. Streaming SSE passes through cleanly
        req = urllib.request.Request(f"http://127.0.0.1:{port}/v1/chat/completions",
                                     data=json.dumps({"stream": True}).encode(),
                                     headers={"Content-Type": "application/json"}, method="POST")
        with urllib.request.urlopen(req, timeout=10) as r:
            sse = r.read().decode("utf-8")
        self.assertIn("hi ", sse)
        self.assertIn("there", sse)
        self.assertIn("[DONE]", sse)

        # 4. After idle_timeout (0.4 s), backend is terminated (0 MB VRAM)
        deadline = time.monotonic() + 4.0
        while time.monotonic() < deadline and proxy.is_running:
            time.sleep(0.05)
        self.assertFalse(proxy.is_running, "idle backend was not evicted")
        with self.assertRaises(ProcessLookupError):
            os.kill(pid1, 0)
        self.assertEqual(_get_json(f"http://127.0.0.1:{port}/health")["state"], "idle")

        # 5. Next request transparently starts a fresh backend, and manual unload stops it immediately
        r2 = _post_json(f"http://127.0.0.1:{port}/v1/chat/completions", {"prompt": "wake-again"})
        self.assertEqual(r2["echo"], "wake-again")
        self.assertNotEqual(r2["pid"], pid1)
        ok_u, data_u = PE.unload_running(port=port)
        self.assertTrue(ok_u, data_u)
        self.assertFalse(proxy.is_running)
        with self.assertRaises(ProcessLookupError):
            os.kill(r2["pid"], 0)

    def test_on_demand_proxy_falls_back_from_broken_inferd_to_llama(self) -> None:
        PE.set_engine("inferd")
        self.script("obuntu-inferd", "raise SystemExit(1)")
        log = self.base / "fb.jsonl"
        llama = self.script("llama-server", PERSISTENT_SERVER % ("usage: llama-server", str(log), "llama-server"))
        argv = [str(llama), *self.server[1:]]
        proxy = PE.OnDemandPilotProxy(argv, dict(os.environ), idle_timeout=60, public_port=0)
        port = proxy.start(background=True)
        self.addCleanup(proxy.shutdown)
        with unittest.mock.patch.object(sys, "stderr"):
            res = _post_json(f"http://127.0.0.1:{port}/v1/chat/completions", {"prompt": "hello"})
        self.assertEqual(res["engine"], "llama-server")
        self.assertEqual(res["echo"], "hello")

    def test_on_demand_proxy_passes_native_idle_evict_to_inferd(self) -> None:
        PE.set_engine("inferd")
        log = self.base / "inferd.jsonl"
        self.script("obuntu-inferd", PERSISTENT_SERVER % ("usage: obuntu-inferd [--idle-evict SECONDS]", str(log), "obuntu-inferd"))
        proxy = PE.OnDemandPilotProxy(self.server, dict(os.environ), idle_timeout=120, public_port=0)
        port = proxy.start(background=True)
        self.addCleanup(proxy.shutdown)
        res = _post_json(f"http://127.0.0.1:{port}/v1/chat/completions", {"prompt": "click"})
        self.assertEqual(res["engine"], "obuntu-inferd")
        entry = json.loads(log.read_text().splitlines()[0])
        self.assertIn("--idle-evict", entry["argv"])
        self.assertEqual(entry["argv"][entry["argv"].index("--idle-evict") + 1], "120")
        self.assertTrue(_get_json(f"http://127.0.0.1:{port}/health")["native_idle_evict"])


if __name__ == "__main__":
    unittest.main()
