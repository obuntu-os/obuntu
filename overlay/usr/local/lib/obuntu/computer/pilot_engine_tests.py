"""The pilot must always end up with a working model server, whichever engine is picked."""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import os
import pathlib
import socket
import subprocess
import sys
import tempfile
import unittest
import unittest.mock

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


class PilotEngineTests(unittest.TestCase):
    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = pathlib.Path(tmp.name)
        self.lib = self.base / "obuntu/llm-engines/llama-cuda"
        self.lib.mkdir(parents=True)
        env = {k: v for k, v in os.environ.items() if k not in ("OBUNTU_PILOT_ENGINE", "OBUNTU_INFERD", "LD_LIBRARY_PATH")}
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
                       "--n-gpu-layers", "99", "--image-min-tokens", "1024", "--image-max-tokens", "2116", "--jinja"]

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

    def test_default_never_starts_inferd(self) -> None:
        self.script("obuntu-inferd", "raise SystemExit('must not run')")
        self.assertEqual(self.run_server(), (0, "llama-server"))

    def test_argv_keeps_model_port_and_picture_budget(self) -> None:
        argv = PE.inferd_argv(self.server, "/x/obuntu-inferd")
        assert argv is not None
        for flag, want in (("-m", "a.gguf"), ("--mmproj", "m.gguf"), ("--port", str(self.port)), ("--ngl", "99"), ("--threads", "4"),
                           ("--ctx", "8192"), ("--guess", "10"), ("--image-min-tokens", "1024"), ("--image-max-tokens", "2116")):
            self.assertEqual(argv[argv.index(flag) + 1], want, flag)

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
        r = subprocess.run([sys.executable, str(cli), "pilot-model", "serve", "--port", str(self.port)], env=env,
                           capture_output=True, text=True, timeout=60)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn(f"--port {self.port}", seen.read_text())
        self.assertIn("--alias obuntu-actor-vl", seen.read_text())


if __name__ == "__main__":
    unittest.main()
