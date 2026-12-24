"""Unit tests for local voice LLM idle VRAM release, orphan reaping, smart warming, and assistant sharing."""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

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

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
from voice import dictate_daemon as dd  # noqa: E402
from voice import engine as ve  # noqa: E402
from voice import store as vs  # noqa: E402

FAKE_LLAMA = """import http.server, json, os, signal, sys, time
port = int(sys.argv[sys.argv.index('--port') + 1])
log_path = %r
delay_s = float(%r)
with open(log_path, 'a', encoding='utf-8') as f:
    f.write(json.dumps({'pid': os.getpid(), 'port': port, 'model': sys.argv[sys.argv.index('-m') + 1]}) + '\\n')
signal.signal(signal.SIGTERM, lambda *a: os._exit(0))
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        if self.path == '/health':
            self.send_response(200); self.end_headers(); self.wfile.write(b'{"status":"ok"}')
            return
        self.send_response(404); self.end_headers()
    def do_POST(self):
        n = int(self.headers.get('Content-Length', '0') or '0')
        raw = self.rfile.read(n) if n else b'{}'
        req = json.loads(raw.decode() or '{}')
        if delay_s > 0:
            time.sleep(delay_s)
        user_msg = (req.get('messages') or [{}])[-1].get('content', '')
        cleaned = user_msg.replace('<transcript>', '').replace('</transcript>', '').strip()
        cleaned = cleaned.replace('um ', '').strip()
        if cleaned and cleaned[0].islower():
            cleaned = cleaned[0].upper() + cleaned[1:]
        body = json.dumps({'choices': [{'message': {'content': cleaned}}]}).encode()
        self.send_response(200); self.send_header('Content-Type', 'application/json'); self.send_header('Content-Length', str(len(body))); self.end_headers(); self.wfile.write(body)
http.server.ThreadingHTTPServer(('127.0.0.1', port), H).serve_forever()
"""


def _free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


class VoiceLLMIdleTests(unittest.TestCase):
    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = pathlib.Path(tmp.name)
        self.runtime = self.base / "runtime/obuntu"
        self.runtime.mkdir(parents=True)
        self.cfg_path = self.base / "cfg/obuntu/voice.json"
        self.cfg_path.parent.mkdir(parents=True)
        self.cfg_path.write_text("{}\n")
        for p in (
            unittest.mock.patch.object(ve, "RUNTIME", self.runtime),
            unittest.mock.patch.object(ve, "CONFIG", self.cfg_path),
            unittest.mock.patch.object(vs, "CONFIG", self.cfg_path),
            unittest.mock.patch.object(ve, "llama_args", lambda role: ["-c", "2048", "-ngl", "0"]),
        ):
            p.start()
            self.addCleanup(p.stop)

    def _make_fake_llama(self, name: str = "llama-server", delay_s: float = 0.0) -> tuple[pathlib.Path, pathlib.Path]:
        log = self.base / f"{name}.jsonl"
        exe = self.base / name
        exe.write_text(f"#!{sys.executable}\n" + (FAKE_LLAMA % (str(log), delay_s)))
        exe.chmod(0o755)
        return exe, log

    def test_llm_idle_evicts_and_restarts_transparently(self) -> None:
        exe, log = self._make_fake_llama()
        model_path = str(self.base / "openwhispr-text-edit-2b-v1-Q4_K_M.gguf")
        pathlib.Path(model_path).write_bytes(b"GGUF")
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_LLAMA_SERVER": str(exe)}), \
                unittest.mock.patch.object(ve, "model_for", lambda role: model_path if role == "cleanup" else None):
            llm = ve.LLM("cleanup", idle_seconds=0.35)
            llm.port = _free_port()
            self.addCleanup(llm.close)

            out1 = llm.chat("sys", "<transcript>um ship this release</transcript>", timeout=10)
            self.assertEqual(out1, "Ship this release")
            pid1 = llm.proc.pid
            self.assertTrue(ve._llm_pid_file("cleanup").is_file())

            # Wait past idle_seconds -> process must be terminated (0 MB VRAM)
            deadline = time.monotonic() + 3.0
            while time.monotonic() < deadline and llm.is_running():
                time.sleep(0.05)
            self.assertFalse(llm.is_running(), "voice LLM was not evicted after idle timeout")
            with self.assertRaises(ProcessLookupError):
                os.kill(pid1, 0)

            # Next chat call transparently restarts a fresh server
            out2 = llm.chat("sys", "<transcript>um test again</transcript>", timeout=10)
            self.assertEqual(out2, "Test again")
            self.assertIsNotNone(llm.proc)
            self.assertNotEqual(llm.proc.pid, pid1)
            self.assertEqual(len(log.read_text().splitlines()), 2)

    def test_llm_does_not_evict_while_request_in_flight(self) -> None:
        exe, _log = self._make_fake_llama("llama-server", delay_s=0.45)
        model_path = str(self.base / "openwhispr-text-edit-2b.gguf")
        pathlib.Path(model_path).write_bytes(b"GGUF")
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_LLAMA_SERVER": str(exe)}), \
                unittest.mock.patch.object(ve, "model_for", lambda role: model_path if role == "cleanup" else None):
            llm = ve.LLM("cleanup", idle_seconds=0.15)
            llm.port = _free_port()
            self.addCleanup(llm.close)
            # Even though request takes 0.45 s (> 0.15 s idle timeout), it completes cleanly
            out = llm.chat("sys", "<transcript>um keep going</transcript>", timeout=10)
            self.assertEqual(out, "Keep going")

    def test_orphan_reaping_and_unrelated_pid_safety(self) -> None:
        exe, _log = self._make_fake_llama()
        port = _free_port()
        orphan = subprocess.Popen([str(exe), "-m", "m.gguf", "--host", "127.0.0.1", "--port", str(port)],
                                  stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        self.addCleanup(lambda: orphan.poll() is None and orphan.kill())
        ve._write_pid_file("cleanup", orphan.pid, port, "m.gguf")

        # Wait until /proc/<pid>/cmdline is visible and server is listening
        deadline = time.monotonic() + 5.0
        while time.monotonic() < deadline and not ve._http_ok(f"http://127.0.0.1:{port}/health"):
            time.sleep(0.05)

        # A brand-new LLM instance with self.proc == None must still reap the tracked orphan on close()
        with unittest.mock.patch.object(ve, "model_for", lambda role: None):
            llm = ve.LLM("cleanup")
            llm.port = port
            self.assertTrue(llm.close())
        orphan.wait(timeout=3)
        self.assertIsNotNone(orphan.poll())

        # Unrelated process (not llama-server on that port) must NEVER be killed
        innocent = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(30)"],
                                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.addCleanup(lambda: (innocent.terminate(), innocent.wait(timeout=3)))
        ve._write_pid_file("cleanup", innocent.pid, port, "m.gguf")
        self.assertFalse(ve._stop_tracked_pid("cleanup", port))
        self.assertIsNone(innocent.poll(), "unrelated process must not be signalled")

    def test_command_route_does_not_warm_cleanup_llm(self) -> None:
        d = dd.Dictation()
        d.assistant = unittest.mock.MagicMock()
        d.cleaner = unittest.mock.MagicMock()
        d.cleaner.llm.available = True
        d.cleaner.clean.side_effect = lambda t: (t, "rules")
        with unittest.mock.patch.object(dd.ok, "decide", return_value={
            "kind": "command", "payload": "volume up", "action": {"type": "quick", "say": "Louder", "argv": ["true"]},
            "forced": False, "score": 1.0, "text": "volume up", "reason": "quick", "decision": "act", "label": "Louder",
        }), unittest.mock.patch.object(d, "_run_command", return_value={"ok": True, "say": "Louder", "answer": "", "argv": ["true"]}), \
                unittest.mock.patch.object(dd.vs, "history_add"):
            res = d.handle_text("volume up", focus={"editable": False, "app": "foot"}, source="wake")
        self.assertEqual(res, "command")
        d.cleaner.llm.warm.assert_not_called()

    def test_cleanup_can_share_already_running_assistant(self) -> None:
        exe, log = self._make_fake_llama()
        cleanup_gguf = str(self.base / "openwhispr-text-edit-2b-v1-Q4_K_M.gguf")
        assist_gguf = str(self.base / "Qwen_Qwen3.5-4B-Q4_K_M.gguf")
        pathlib.Path(cleanup_gguf).write_bytes(b"GGUF")
        pathlib.Path(assist_gguf).write_bytes(b"GGUF")
        vs.update(cleanup_share_assistant=True, cleanup_enabled=True, cleanup_preset="default")

        def fake_model_for(role: str) -> str | None:
            return cleanup_gguf if role == "cleanup" else (assist_gguf if role == "assistant" else None)

        with unittest.mock.patch.dict(os.environ, {"OBUNTU_LLAMA_SERVER": str(exe)}), \
                unittest.mock.patch.object(ve, "model_for", fake_model_for):
            assistant = ve.LLM("assistant", idle_seconds=30)
            assistant.port = _free_port()
            self.addCleanup(assistant.close)
            # Wake assistant first
            self.assertEqual(assistant.chat("sys", "hello world", timeout=10), "Hello world")

            cleaner = ve.Cleaner(assistant=assistant)
            cleaner.llm.port = _free_port()
            self.addCleanup(cleaner.llm.close)
            cleaned, how = cleaner.clean("um please send it by Friday", budget=10)
            self.assertEqual(how, "model")
            self.assertEqual(cleaned, "Please send it by Friday")
            # Only ONE llama-server (assistant) was ever spawned; cleanup never started a second server
            entries = [json.loads(line) for line in log.read_text().splitlines()]
            self.assertEqual(len(entries), 1)
            self.assertEqual(entries[0]["model"], assist_gguf)
            self.assertFalse(cleaner.llm.is_running())


if __name__ == "__main__":
    unittest.main()
