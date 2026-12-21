"""Obuntu S1 client: the tiny on-device command model, for voice and Pilot.

`obuntu-s1` (Rust, ONNX Runtime, ~2 ms) picks a route and one of ~760 Obuntu actions; this module
fills the action's slots (numbers, on/off, app names, URLs, search words) with deterministic code
and builds the command line. It only answers when it is confident, the action is marked safe and
every slot was understood -- anything else returns None and the existing rules / AI handle it.

Experimental. Model bundle (s1.int8.onnx, tokenizer.json, labels.json, actions.jsonl) is looked up in
$OBUNTU_S1_DIR, ~/.local/share/obuntu/models/s1, /usr/share/obuntu/models/s1. Missing binary or model
= feature off, nothing else changes.
"""
from __future__ import annotations

import json
import os
import pathlib
import re
import shutil
import socket
import stat
import subprocess
import threading
import time
import urllib.parse
from typing import Any

MIN_P = 0.5           # below this the model abstains (see docs/models/obuntu-s1.md: 98.8% precision at 0.5)
TIMEOUT_S = 2.0

NUM = {"zero": 0, "one": 1, "two": 2, "three": 3, "four": 4, "five": 5, "six": 6, "seven": 7, "eight": 8,
       "nine": 9, "ten": 10, "twenty": 20, "thirty": 30, "forty": 40, "fifty": 50, "sixty": 60, "seventy": 70,
       "eighty": 80, "ninety": 90, "hundred": 100, "a hundred": 100, "one hundred": 100}
ENUM_ALIASES = {"wi-fi": "wifi", "wireless": "wifi", "blue tooth": "bluetooth", "night": "dark",
                "enable": "on", "disable": "off", "skip": "next", "resume": "play",
                "louder": "up", "higher": "up", "quieter": "down", "softer": "down", "lower": "down"}
URL_RE = re.compile(r"\b((?:https?://)?[a-z0-9-]+(?:\s?(?:\.|dot)\s?[a-z0-9-]+)+)\b", re.I)


def model_dirs() -> list[pathlib.Path]:
    out = []
    if os.environ.get("OBUNTU_S1_DIR"):
        out.append(pathlib.Path(os.environ["OBUNTU_S1_DIR"]))
    out.append(pathlib.Path.home() / ".local/share/obuntu/models/s1")
    out.append(pathlib.Path("/usr/share/obuntu/models/s1"))
    return out


def find_model() -> pathlib.Path | None:
    for d in model_dirs():
        if all((d / f).is_file() for f in ("s1.int8.onnx", "tokenizer.json", "labels.json", "actions.jsonl")):
            return d
    return None


# ------------------------------------------------------------------ slots (pure, unit-tested)

def _number(text: str) -> int | None:
    m = re.search(r"\b(\d{1,3})\b", text)
    if m:
        return int(m.group(1))
    low = text.lower()
    for w in sorted(NUM, key=len, reverse=True):
        if re.search(rf"\b{w}\b", low):
            base = NUM[w]
            m2 = re.search(rf"\b{w}[ -](one|two|three|four|five|six|seven|eight|nine)\b", low)
            return base + NUM[m2.group(1)] if m2 and base >= 20 else base
    return None


def fill(action: dict[str, Any], text: str) -> dict[str, Any]:
    low = " " + re.sub(r"[^\w\s.'%-]", " ", text.lower()) + " "
    for a, b in ENUM_ALIASES.items():
        low = low.replace(f" {a} ", f" {b} ")
    out: dict[str, Any] = {}
    for name, spec in (action.get("slots") or {}).items():
        if spec.get("enum"):
            hits = [v for v in spec["enum"] if re.search(rf"\b{re.escape(str(v).lower())}\b", low)]
            if name == "state" and not hits:
                hits = ["mute"] if " mute " in low else []
            if hits:
                out[name] = max(hits, key=lambda v: len(str(v)))
        elif spec.get("type") == "integer":
            n = _number(low)
            if n is not None:
                out[name] = max(int(spec.get("minimum", n)), min(int(spec.get("maximum", n)), n))
        elif name == "app":
            apps = sorted(spec.get("examples") or [], key=len, reverse=True)
            hit = next((a for a in apps if re.search(rf"\b{re.escape(a)}\b", low)), None)
            if not hit:
                m = re.search(r"\b(?:open|launch|start|close|quit|run|switch to)\s+(?:the\s+)?([\w .-]+?)"
                              r"(?:\s+(?:please|now|for me|app))?\s*$", low.strip())
                hit = m.group(1).strip() if m else None
            if hit:
                out[name] = hit
        elif name == "url":
            m = URL_RE.search(low)
            if m:
                out[name] = re.sub(r"\s?dot\s?", ".", m.group(1)).replace(" ", "")
        elif name == "query":
            m = re.search(r"\b(?:search(?: the web| online)? for|look up|google)\s+(.+?)(?:\s+(?:please|now|for me))?\s*$",
                          low.strip())
            if m:
                out[name] = m.group(1).strip()
    return out


def resolve_argv(a: dict[str, Any], slots: dict[str, Any]) -> list[str]:
    """Same rules as tools/datasets/gen_actions.resolve_argv (the training data was built with it)."""
    argv = list(a.get("argv") or [])
    vals = {k: str(v) for k, v in slots.items()}
    if a["id"] == "os.volume_step":
        vals["sign"] = "+" if slots.get("dir") == "up" else "-"
    if a["id"] == "os.mute":
        vals["v"] = "1" if slots.get("state") == "mute" else "0"
    if a["id"] == "os.radio":
        return (["nmcli", "radio", "wifi", str(slots.get("state"))] if slots.get("dev") == "wifi"
                else ["bluetoothctl", "power", str(slots.get("state"))])
    if a["id"] == "os.open_url":
        u = vals.get("url", "")
        vals["url"] = u if u.startswith("http") else "https://" + u
    if a["id"] == "os.web_search":
        vals["query"] = urllib.parse.quote_plus(vals.get("query", ""))
    out = []
    for t in argv:
        for k, v in vals.items():
            t = t.replace("{" + k + "}", v)
        out.append(t)
    return out


INSTALL_WORDS_RE = re.compile(r"\b(?:install|download|get me|set up|setup|add)\b", re.I)


def _tier(a: dict[str, Any]) -> str:
    try:
        from ai import cascade
        return cascade.risk_tier(a)
    except Exception:  # noqa: BLE001
        return "reversible"


def decide(pred: dict[str, Any], actions: dict[str, dict[str, Any]], text: str,
           min_p: float = MIN_P, tier_p: dict[str, float] | None = None) -> dict[str, Any] | None:
    """Turn a model prediction into a voice-router quick action, or None (= let the rules / AI decide).
    tier_p = optional per-risk-tier thresholds (ai/cascade.py: reversible / destructive / screen); a stricter
    tier needs a surer model before the action runs without asking."""
    if not pred or pred.get("route", {}).get("label") != "act":
        return None
    try:
        from ai import cascade
        if cascade.trap_reason(text):
            return None                  # "don't turn the volume up" / "how do I close firefox": not a command to run
    except Exception:  # noqa: BLE001
        pass
    intent = pred.get("intent") or {}
    a = actions.get(str(intent.get("label", "")))
    if not a or a.get("safety") != "safe":
        return None
    tier = _tier(a)
    need = max(min_p, float((tier_p or {}).get(tier, min_p)))
    if float(intent.get("p", 0)) < need:
        return None
    if ".install." in a["id"] and not INSTALL_WORDS_RE.search(text or ""):
        return None                      # "open firefox" must never install anything
    slots = fill(a, text)
    if not all(k in slots for k in (a.get("slots") or {})):
        return None                      # a detail was not understood: don't guess
    argv = resolve_argv(a, slots)
    if not argv or any("{" in t for t in argv):
        return None
    if a.get("source") == "bind" or not shutil.which(argv[0]):
        return None                      # key-binding actions need the compositor path; unknown tools never run
    return {"type": "quick", "argv": argv, "say": str(a.get("label") or "Done")[:80], "via": "s1",
            "action_id": a["id"], "p": round(float(intent.get("p", 0)), 3), "tier": tier, "slots": slots}


def calibrated_min_p() -> float:
    """The act threshold chosen on held-out dev data (ai/cascade.py: packaged value, user override), else MIN_P."""
    try:
        from ai import cascade
        return float(cascade.config()["act_min_p"])
    except Exception:  # noqa: BLE001
        return MIN_P


def calibrated_tier_p() -> dict[str, float] | None:
    try:
        from ai import cascade
        return cascade.tier_thresholds()
    except Exception:  # noqa: BLE001
        return None


# ------------------------------------------------------------------ runtime

DAEMON_IDLE_EXIT_S = 1800     # a daemon started on demand frees its ~100 MB after 30 idle minutes
DAEMON_RETRY_S = 30.0         # after a failed start, don't try again for this long


def socket_path() -> pathlib.Path:
    """The shared per-user model daemon (`obuntu-s1 daemon`): one resident model for the voice listener,
    Pilot, the task router and every CLI -- instead of ~400 ms of model loading in each new process."""
    if os.environ.get("OBUNTU_S1_SOCKET"):
        return pathlib.Path(os.environ["OBUNTU_S1_SOCKET"])
    rt = os.environ.get("XDG_RUNTIME_DIR", "").strip() or f"/run/user/{os.getuid()}"
    return pathlib.Path(rt) / "obuntu/s1.sock"


def _socket_trusted(p: pathlib.Path) -> bool:
    try:
        st = p.lstat()
    except OSError:
        return False
    return stat.S_ISSOCK(st.st_mode) and st.st_uid == os.getuid() and not (st.st_mode & 0o077)


def ask_socket(path: pathlib.Path, text: str, timeout: float = TIMEOUT_S) -> dict[str, Any] | None:
    """One line in, one JSON answer out. None when nothing answers (no daemon, wrong owner, timeout)."""
    if not _socket_trusted(path):
        return None
    try:
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as c:
            c.settimeout(timeout)
            c.connect(str(path))
            c.sendall(text.encode("utf-8") + b"\n")
            buf = b""
            while b"\n" not in buf:
                chunk = c.recv(65536)
                if not chunk:
                    break
                buf += chunk
        d = json.loads(buf.split(b"\n", 1)[0].decode("utf-8"))
    except (OSError, ValueError):
        return None
    return d if isinstance(d, dict) else None


class S1:
    """Asks the shared `obuntu-s1 daemon` (started on demand), and otherwise keeps its own
    `obuntu-s1 serve` process (model loaded once) and talks JSON lines to it."""

    def __init__(self, model_dir: pathlib.Path, binary: str, *, daemon: bool = False):
        self.model_dir = model_dir
        self.binary = binary
        self.daemon = daemon
        self._daemon_failed_at = 0.0
        self.actions = {}
        for line in (model_dir / "actions.jsonl").read_text().splitlines():
            if line.strip():
                a = json.loads(line)
                self.actions[a["id"]] = a
        self._proc: subprocess.Popen[str] | None = None
        self._lock = threading.Lock()

    def _ensure(self) -> subprocess.Popen[str]:
        if self._proc is not None and self._proc.poll() is not None:
            self.close()                 # died: release its pipes before starting a new one
        if self._proc is None:
            env = {**os.environ, "OBUNTU_S1_DIR": str(self.model_dir)}
            self._proc = subprocess.Popen([self.binary, "serve"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                          stderr=subprocess.DEVNULL, text=True, bufsize=1, env=env)
        return self._proc

    def _start_daemon(self) -> bool:
        """Start the shared daemon detached and wait (at most ~2 s) for its socket. Never raises."""
        if time.monotonic() - self._daemon_failed_at < DAEMON_RETRY_S and self._daemon_failed_at:
            return False
        try:
            proc = subprocess.Popen([self.binary, "daemon", "--idle-exit", str(DAEMON_IDLE_EXIT_S)],
                             stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                             start_new_session=True, env={**os.environ, "OBUNTU_S1_DIR": str(self.model_dir)})
        except OSError:
            self._daemon_failed_at = time.monotonic()
            return False
        t0 = time.monotonic()
        while time.monotonic() - t0 < 2.0:
            if ask_socket(socket_path(), '{"op":"ping"}', 0.5) is not None:
                return True
            if proc.poll() not in (None, 0):      # an older obuntu-s1 without `daemon`, or no model: give up now
                break
            time.sleep(0.03)
        self._daemon_failed_at = time.monotonic()
        return False

    def _via_daemon(self, text: str) -> dict[str, Any] | None:
        d = ask_socket(socket_path(), text)
        if d is None and self._start_daemon():
            d = ask_socket(socket_path(), text)
        if d is None or "error" in d:
            return None
        return d

    def predict(self, text: str) -> dict[str, Any] | None:
        text = " ".join(str(text).split())[:300]
        if not text:
            return None
        if self.daemon:
            d = self._via_daemon(text)
            if d is not None:
                return d
        with self._lock:
            try:
                p = self._ensure()
            except OSError:
                return None
            box: dict[str, Any] = {}

            def read() -> None:
                try:
                    assert p.stdin is not None and p.stdout is not None
                    p.stdin.write(text + "\n")
                    p.stdin.flush()
                    box["line"] = p.stdout.readline()
                except Exception:  # noqa: BLE001
                    box["line"] = ""
            t = threading.Thread(target=read, daemon=True)
            t.start()
            t.join(TIMEOUT_S)
            if t.is_alive():
                self.close()             # hung: restart next time
                return None
        try:
            d = json.loads(box.get("line") or "")
        except ValueError:
            return None
        return None if "error" in d else d

    def suggest(self, text: str) -> dict[str, Any] | None:
        """The fast-path action for one sentence: a follow-up of the last action ("a bit more", "undo that") or the model's."""
        from voice import followup
        q = followup.resolve(getattr(self, "_last", None), text, self.actions)
        if q is None:
            q = decide(self.predict(text) or {}, self.actions, text, min_p=calibrated_min_p(), tier_p=calibrated_tier_p())
        self._last = ({"action_id": q["action_id"], "slots": q.get("slots") or {}, "t": time.monotonic()} if q else None)
        return q

    def close(self) -> None:
        p, self._proc = self._proc, None
        if not p:
            return
        if p.poll() is None:
            p.kill()
            p.wait(timeout=2)
        for f in (p.stdin, p.stdout):
            try:
                if f:
                    f.close()
            except Exception:  # noqa: BLE001
                pass


_shared: S1 | None = None
_shared_failed = False


def shared() -> S1 | None:
    """The process-wide S1, or None when the binary or the model isn't installed (feature off)."""
    global _shared, _shared_failed
    if _shared is not None or _shared_failed:
        return _shared
    binary = shutil.which("obuntu-s1")
    d = find_model()
    if not binary or not d or os.environ.get("OBUNTU_S1_OFF"):
        _shared_failed = True
        return None
    try:
        _shared = S1(d, binary, daemon=os.environ.get("OBUNTU_S1_DAEMON", "") != "0")
    except Exception:  # noqa: BLE001
        _shared_failed = True
    return _shared


def suggest(text: str) -> dict[str, Any] | None:
    s = shared()
    return s.suggest(text) if s else None


# S1's "job" head -> the AI router's job names (ai/orchestrator.JOBS). "none" = no opinion.
JOB_MAP = {"fast": "fast", "chat": "chat", "summarize": "summarize", "smart": "smart", "deep": "deep",
           "coding": "coding"}
JOB_MIN_P = 0.8


def job_from_pred(pred: dict[str, Any] | None, min_p: float = JOB_MIN_P) -> str | None:
    """Pure: the router job S1 is confident about, or None."""
    j = (pred or {}).get("job") or {}
    lab = JOB_MAP.get(str(j.get("label", "")))
    return lab if lab and float(j.get("p", 0)) >= min_p else None


def job(text: str) -> str | None:
    """Which kind of AI job a request is (fast / summarize / deep / coding...), or None when S1 is
    off or unsure. Used by the AI router (ai/tasks/route.guess_job) when its own rules have no answer."""
    s = shared()
    if not s:
        return None
    try:
        return job_from_pred(s.predict(text))
    except Exception:  # noqa: BLE001
        return None
