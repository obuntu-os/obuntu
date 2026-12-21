"""Private passwords for AI agents: the person types a password on a private card, the agent gets
only an opaque one-use reference ("secret-ref-..."), never the value.

The value lives only in the memory of a small per-user broker process (`obuntu-secret serve`, no root).
It listens on a 0600 socket in the person's 0700 runtime directory and checks the caller's user id.
It cannot be ptrace'd or dumped (PR_SET_DUMPABLE=0, no core files). A value is

  * submitted once, by the private card (its masked field -> `obuntu-secret submit NONCE`, value on stdin),
  * used at most once (typed into a password field, or fed on stdin to an allow-listed command),
  * gone after 2 minutes unused, and zeroed in memory either way.

Nothing here writes a value to a file, a log, the task history, the training recorder, the HUD state,
the clipboard, argv or the environment. Callers only ever see {ok, message, label, kind}.

Two ways to use a reference (the broker does both itself, so the value never reaches the model's process):
  type  -> `wtype -` with the value on stdin (the caller checks a password field has the focus first)
  run   -> an allow-listed command shape with the value on stdin (see check_command)
"""
from __future__ import annotations

import json
import os
import pathlib
import re
import secrets as _secrets
import shlex
import socket
import socketserver
import struct
import subprocess
import sys
import threading
import time
from typing import Any


def _ensure_lib_on_path() -> None:
    """The broker runs as `python3 -I secret_vault.py`: isolated mode leaves the script's directory off sys.path
    (and ignores PYTHON* variables), so sibling modules such as lockstate would not import. Add only the fixed,
    code-derived lib dir (never anything from the environment)."""
    for d in (pathlib.Path(__file__).resolve().parent.parent, pathlib.Path("/usr/local/lib/obuntu")):
        if (d / "lockstate.py").is_file():
            if str(d) not in sys.path:
                sys.path.append(d.as_posix())
            return


if __name__ == "__main__":
    _ensure_lib_on_path()

TTL_S = 120.0            # an unused value is dropped after this
REQUEST_S = 120.0        # how long a card may stay open
IDLE_EXIT_S = 600.0      # the broker exits when nothing is waiting for this long
MAX_VALUE = 1024
MAX_OUT = 4000
KINDS = ("password", "code")
REF_RE = re.compile(r"^secret-ref-[0-9a-f]{32}$")
ANY = "*"              # the command line (`obuntu-secret run`) holds no client identity; never allowed to type
ENV_KEYS = ("WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "HYPRLAND_INSTANCE_SIGNATURE")


def zero(b: bytearray | None) -> None:
    if b is not None:
        for i in range(len(b)):
            b[i] = 0


# --------------------------------------------------------------------------- the store (no I/O)

class Vault:
    """Pending cards and live references. Everything in memory; the clock is injectable for tests."""

    def __init__(self, clock=time.monotonic) -> None:
        self._now = clock
        self._lock = threading.Lock()
        self._pending: dict[str, dict] = {}   # nonce -> {owner, label, kind, due, value}
        self._refs: dict[str, dict] = {}      # ref -> {owner, label, kind, due, value}

    def _sweep(self) -> None:
        t = self._now()
        for d in (self._pending, self._refs):
            for k in [k for k, v in d.items() if v["due"] <= t]:
                zero(d.pop(k)["value"])

    def request(self, owner: str, label: str, kind: str, wait_s: float = REQUEST_S) -> str:
        with self._lock:
            self._sweep()
            nonce = _secrets.token_hex(16)
            self._pending[nonce] = {"owner": owner, "label": label[:80], "kind": kind if kind in KINDS else "password",
                                    "due": self._now() + wait_s, "value": None}
            return nonce

    def submit(self, nonce: str, value: bytes | bytearray) -> bool:
        """The private card hands the typed value over. Only a live, unanswered card takes one."""
        v = bytearray(value[:MAX_VALUE])
        with self._lock:
            self._sweep()
            p = self._pending.get(nonce)
            if p is None or p["value"] is not None or not v:
                zero(v)
                return False
            p["value"] = v
            return True

    def cancel(self, nonce: str) -> None:
        with self._lock:
            p = self._pending.pop(nonce, None)
            if p:
                zero(p["value"])

    def answered(self, nonce: str) -> bool:
        with self._lock:
            self._sweep()
            p = self._pending.get(nonce)
            return bool(p and p["value"] is not None)

    def claim(self, nonce: str, owner: str) -> dict | None:
        """The asker trades the answered card for a one-use reference. {ref,label,kind,expires_in} or None."""
        with self._lock:
            self._sweep()
            p = self._pending.get(nonce)
            if p is None or p["value"] is None or p["owner"] != owner:
                return None
            del self._pending[nonce]
            ref = "secret-ref-" + _secrets.token_hex(16)
            self._refs[ref] = {"owner": owner, "label": p["label"], "kind": p["kind"],
                               "due": self._now() + TTL_S, "value": p["value"]}
            return {"ref": ref, "label": p["label"], "kind": p["kind"], "expires_in": int(TTL_S)}

    def peek(self, ref: str, owner: str) -> dict | None:
        """What a reference is, never its value."""
        with self._lock:
            self._sweep()
            r = self._refs.get(ref)
            if r is None or owner not in (ANY, r["owner"]):
                return None
            return {"label": r["label"], "kind": r["kind"], "expires_in": max(0, int(r["due"] - self._now()))}

    def take(self, ref: str, owner: str) -> bytearray | None:
        """The value, once. The caller zeroes it. A wrong owner neither gets it nor burns it."""
        with self._lock:
            self._sweep()
            r = self._refs.get(ref)
            if r is None or owner not in (ANY, r["owner"]):
                return None
            del self._refs[ref]
            return r["value"]

    def clear(self) -> None:
        with self._lock:
            for d in (self._pending, self._refs):
                for v in d.values():
                    zero(v["value"])
                d.clear()

    def busy(self) -> bool:
        with self._lock:
            self._sweep()
            return bool(self._pending or self._refs)


# --------------------------------------------------------------------------- which commands may read a password

def _base(a: str) -> str:
    return os.path.basename(a)


def check_command(argv: list[str]) -> tuple[bool, str]:
    """(allowed, plain reason). Only commands that read the password from STANDARD INPUT in a known shape:
    sudo -S -p '' ..., nmcli ... --ask, obuntu-network wifi-connect SSID, docker/podman ... --password-stdin,
    gpg --batch --passphrase-fd 0, openssl ... -passin stdin, cryptsetup --key-file -.
    Never a shell, never the value in argv or the environment."""
    if not argv or not all(isinstance(a, str) for a in argv):
        return False, "No command given."
    cmd = _base(argv[0])
    rest = argv[1:]
    if cmd == "sudo":
        saw_s = saw_p = False
        i = 0
        while i < len(rest) and rest[i].startswith("-") and rest[i] != "--":
            f = rest[i]
            if f in ("-S", "--stdin"):
                saw_s = True
            elif f == "-p" and i + 1 < len(rest) and rest[i + 1] == "":
                saw_p = True
                i += 1
            elif f == "--prompt=":
                saw_p = True
            elif f in ("-k", "-H", "-v"):
                pass
            elif f in ("-u", "--user") and i + 1 < len(rest):
                i += 1
            else:
                return False, f"sudo option '{f[:20]}' is not allowed with a private password."
            i += 1
        if i < len(rest) and rest[i] == "--":
            i += 1
        if not (saw_s and saw_p):
            return False, "Use sudo -S -p '' COMMAND so sudo reads the password from standard input."
        if i >= len(rest) and "-v" not in rest:
            return False, "sudo needs a command to run."
        return True, ""
    if cmd == "nmcli":
        if "--ask" in rest or "-a" in rest:
            return True, ""
        return False, "nmcli must be run with --ask for a private password."
    if cmd == "obuntu-network":
        if rest[:1] == ["wifi-connect"] and len(rest) >= 2:
            return True, ""
        return False, "Only obuntu-network wifi-connect SSID reads a password."
    if cmd in ("docker", "podman", "buildah", "skopeo", "helm", "oras"):
        if "--password-stdin" in rest:
            return True, ""
        return False, f"{cmd} must be run with --password-stdin."
    if cmd == "gpg":
        if "--batch" in rest and any(rest[i] == "--passphrase-fd" and rest[i + 1] == "0" for i in range(len(rest) - 1)):
            return True, ""
        return False, "gpg must be run with --batch --passphrase-fd 0."
    if cmd == "openssl":
        if any(rest[i] in ("-passin", "-pass") and rest[i + 1] == "stdin" for i in range(len(rest) - 1)):
            return True, ""
        return False, "openssl must be run with -passin stdin."
    if cmd == "cryptsetup":
        if any(rest[i] in ("--key-file", "-d") and rest[i + 1] == "-" for i in range(len(rest) - 1)):
            return True, ""
        return False, "cryptsetup must be run with --key-file -."
    return False, (f"'{cmd[:30]}' is not a command that may receive a private password. Allowed: sudo -S -p '', "
                   "nmcli --ask, obuntu-network wifi-connect, docker/podman --password-stdin, gpg --passphrase-fd 0, "
                   "openssl -passin stdin, cryptsetup --key-file -.")


def parse_command(command: Any) -> list[str]:
    """A command line (text) or a list of words -> argv. No shell ever sees it."""
    if isinstance(command, (list, tuple)):
        return [str(a) for a in command]
    try:
        return shlex.split(str(command or ""))
    except ValueError:
        return []


def redact(text: str, value: bytes | bytearray) -> str:
    """Remove the value (and its line) from output a command might echo back."""
    try:
        v = bytes(value).decode("utf-8", "replace")
    except Exception:
        return text
    return text.replace(v, "[secret]") if v else text


# --------------------------------------------------------------------------- broker process

def runtime_dir() -> pathlib.Path:
    base = os.environ.get("XDG_RUNTIME_DIR")
    d = pathlib.Path(base) / "obuntu" / "secret" if base else pathlib.Path(f"/tmp/obuntu-{os.getuid()}-secret")
    return d


def sock_path() -> pathlib.Path:
    return pathlib.Path(os.environ.get("OBUNTU_SECRET_SOCK") or runtime_dir() / "broker.sock")


def _harden() -> None:
    """No core dump, no ptrace / /proc/PID/mem by other processes of the same user."""
    try:
        import resource
        resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    except Exception:
        pass
    try:
        import ctypes
        ctypes.CDLL(None).prctl(4, 0, 0, 0, 0)   # PR_SET_DUMPABLE = 0
    except Exception:
        pass


def _peer_uid(sock: socket.socket) -> int:
    creds = sock.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, struct.calcsize("3i"))
    return struct.unpack("3i", creds)[2]


class _Handler(socketserver.StreamRequestHandler):
    def handle(self) -> None:
        try:
            if _peer_uid(self.request) != os.getuid():
                return
            line = self.rfile.readline(MAX_VALUE * 6 + 4096)
            req = json.loads(line.decode("utf-8", "replace"))
            resp = self.server.dispatch(req)       # type: ignore[attr-defined]
        except Exception as e:                     # never echo the request back
            resp = {"ok": False, "error": f"bad request ({type(e).__name__})"}
        try:
            self.wfile.write((json.dumps(resp) + "\n").encode())
        except OSError:
            pass


class Broker(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True
    allow_reuse_address = True

    def __init__(self, path: pathlib.Path, vault: Vault | None = None) -> None:
        path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        if path.parent.stat().st_uid == os.getuid():
            os.chmod(path.parent, 0o700)
        path.unlink(missing_ok=True)
        old = os.umask(0o177)
        try:
            super().__init__(str(path), _Handler)
        finally:
            os.umask(old)
        os.chmod(path, 0o600)
        self.vault = vault or Vault()
        self.last_busy = time.monotonic()

    def dispatch(self, req: dict) -> dict:
        v = self.vault
        op = str(req.get("op", ""))
        owner = str(req.get("owner", ""))[:64]
        self.last_busy = time.monotonic()
        if op == "ping":
            return {"ok": True}
        if op == "request":
            return {"ok": True, "nonce": v.request(owner, str(req.get("label", "")), str(req.get("kind", "password")))}
        if op == "submit":
            value = str(req.get("value", "")).encode()
            ok = v.submit(str(req.get("nonce", "")), value)
            return {"ok": ok} if ok else {"ok": False, "error": "no card is waiting for that"}
        if op == "cancel":
            v.cancel(str(req.get("nonce", "")))
            return {"ok": True}
        if op == "answered":
            return {"ok": True, "answered": v.answered(str(req.get("nonce", "")))}
        if op == "claim":
            c = v.claim(str(req.get("nonce", "")), owner)
            return {"ok": True, **c} if c else {"ok": False, "error": "nothing was typed"}
        if op == "status":
            c = v.peek(str(req.get("ref", "")), owner)
            return {"ok": True, **c} if c else {"ok": False, "error": "unknown or expired reference"}
        if op == "type":
            return self._type(req, owner)
        if op == "run":
            return self._run(req, owner)
        if op == "clear":
            v.clear()
            return {"ok": True}
        return {"ok": False, "error": "unknown request"}

    def _type(self, req: dict, owner: str) -> dict:
        ref = str(req.get("ref", ""))
        if owner == ANY or not REF_RE.fullmatch(ref):
            return {"ok": False, "error": "that is not a secret reference"}
        import lockstate
        if lockstate.is_locked():      # before take(): the one-use reference is not spent, and a password never goes to the lock screen
            return {"ok": False, "error": lockstate.refusal()}
        val = self.vault.take(ref, owner)
        if val is None:
            return {"ok": False, "error": "unknown, expired or already used reference"}
        env = dict(os.environ)
        env.update({k: str(req["env"][k]) for k in ENV_KEYS if isinstance(req.get("env"), dict) and k in req["env"]})
        try:
            r = subprocess.run(["wtype", "-"], input=bytes(val), capture_output=True, timeout=10, env=env)
            if r.returncode != 0:
                return {"ok": False, "error": "typing failed", "used": True}
            return {"ok": True, "used": True}
        except (OSError, subprocess.SubprocessError):
            return {"ok": False, "error": "typing failed (wtype)", "used": True}
        finally:
            zero(val)

    def _run(self, req: dict, owner: str) -> dict:
        ref = str(req.get("ref", ""))
        argv = req.get("argv")
        if not (isinstance(argv, list) and argv and all(isinstance(a, str) for a in argv)):
            return {"ok": False, "error": "no command"}
        ok, why = check_command(argv)
        if not ok:
            return {"ok": False, "error": why}               # the reference is NOT used up
        val = self.vault.take(ref, owner)
        if val is None:
            return {"ok": False, "error": "unknown, expired or already used reference"}
        env = {k: os.environ[k] for k in ("PATH", "HOME", "LANG", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS") if k in os.environ}
        try:
            r = subprocess.run(argv, input=bytes(val) + b"\n", capture_output=True, timeout=float(req.get("timeout", 60) or 60),
                               env=env, cwd=str(pathlib.Path.home()))
            out = redact(r.stdout.decode("utf-8", "replace"), val)[-MAX_OUT:]
            err = redact(r.stderr.decode("utf-8", "replace"), val)[-MAX_OUT:]
            return {"ok": r.returncode == 0, "rc": r.returncode, "stdout": out, "stderr": err, "used": True}
        except subprocess.TimeoutExpired:
            return {"ok": False, "error": "the command took too long", "used": True}
        except OSError as e:
            return {"ok": False, "error": f"could not start the command ({e.strerror})", "used": True}
        finally:
            zero(val)


def serve(path: pathlib.Path | None = None) -> None:
    _harden()
    path = path or sock_path()
    srv = Broker(path)
    srv.timeout = 5.0
    try:
        while True:
            srv.handle_request()
            if srv.vault.busy():
                srv.last_busy = time.monotonic()
            elif time.monotonic() - srv.last_busy > IDLE_EXIT_S:
                break
    finally:
        srv.vault.clear()
        srv.server_close()
        path.unlink(missing_ok=True)


# --------------------------------------------------------------------------- client

def _call(req: dict, timeout: float = 15.0, path: pathlib.Path | None = None) -> dict:
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(timeout)
    try:
        s.connect(str(path or sock_path()))
        s.sendall((json.dumps(req) + "\n").encode())
        buf = b""
        while not buf.endswith(b"\n"):
            chunk = s.recv(65536)
            if not chunk:
                break
            buf += chunk
        return json.loads(buf.decode() or "{}")
    finally:
        s.close()


def ensure_broker() -> bool:
    """Start the per-user broker when it is not running. True when it answers."""
    try:
        if _call({"op": "ping"}, timeout=2).get("ok"):
            return True
    except (OSError, ValueError):
        pass
    subprocess.Popen([sys.executable, "-I", str(pathlib.Path(__file__).resolve())], stdin=subprocess.DEVNULL,
                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True, close_fds=True)
    for _ in range(40):
        time.sleep(0.1)
        try:
            if _call({"op": "ping"}, timeout=1).get("ok"):
                return True
        except (OSError, ValueError):
            continue
    return False


def begin(owner: str, label: str, kind: str) -> str | None:
    if not ensure_broker():
        return None
    r = _call({"op": "request", "owner": owner, "label": label, "kind": kind})
    return r.get("nonce") if r.get("ok") else None


def submit(nonce: str, value: str) -> bool:
    return bool(_call({"op": "submit", "nonce": nonce, "value": value}).get("ok"))


def cancel(nonce: str) -> None:
    try:
        _call({"op": "cancel", "nonce": nonce}, timeout=3)
    except (OSError, ValueError):
        pass


def claim(nonce: str, owner: str) -> dict | None:
    r = _call({"op": "claim", "nonce": nonce, "owner": owner})
    return {k: r[k] for k in ("ref", "label", "kind", "expires_in")} if r.get("ok") else None


def status(ref: str, owner: str) -> dict | None:
    try:
        r = _call({"op": "status", "ref": ref, "owner": owner}, timeout=3)
    except (OSError, ValueError):
        return None
    return r if r.get("ok") else None


def type_ref(ref: str, owner: str) -> tuple[bool, str]:
    env = {k: os.environ[k] for k in ENV_KEYS if k in os.environ}
    try:
        r = _call({"op": "type", "ref": ref, "owner": owner, "env": env}, timeout=20)
    except (OSError, ValueError):
        return False, "The private password service is not running."
    return bool(r.get("ok")), "" if r.get("ok") else str(r.get("error", "failed"))


def run_ref(ref: str, owner: str, argv: list[str], timeout: float = 60) -> dict:
    try:
        return _call({"op": "run", "ref": ref, "owner": owner, "argv": argv, "timeout": timeout}, timeout=timeout + 10)
    except (OSError, ValueError):
        return {"ok": False, "error": "The private password service is not running."}


def ask(confirm, owner: str, requester: str, label: str, reason: str, kind: str = "password") -> tuple[dict | None, str]:
    """Show the private card and trade the answer for a reference. `confirm` is a HUD confirmation function
    (summary, reason, extra=..., timeout_s=...) -> 'approve' | 'deny' | 'abort'.
    Returns ({ref, label, kind, expires_in}, "") or (None, plain reason). The value never passes through here."""
    kind = kind if kind in KINDS else "password"
    label = re.sub(r"[^\w .@+/:-]", "", label or "")[:60].strip() or "a password"
    nonce = begin(owner, label, kind)
    if not nonce:
        return None, "The private password service could not start."
    try:
        dec = confirm(f"{requester} needs a {kind}", (reason or "An AI agent needs it to carry on")[:160],
                      extra={"kind": "secret", "client": requester[:40], "label": label, "secret_kind": kind,
                             "secret_nonce": nonce, "agent_reason": re.sub(r"[^\w .,;:!?@+/'()-]", "", reason or "")[:200]},
                      timeout_s=REQUEST_S)
        if dec == "abort":
            return None, "The person stopped the session instead of typing it."
        if dec != "approve":
            return None, "The person chose not to give it. Do not ask again; carry on another way or tell them what you need."
        got = claim(nonce, owner)
        return (got, "") if got else (None, "Nothing was typed.")
    finally:
        cancel(nonce)


# --------------------------------------------------------------------------- focus check

def secret_focus_refusal(target: dict | None, focus: dict, active: dict | None, *,
                         atspi_focus: dict | None = None) -> str:
    """'' when the next key press goes to a password field of the app the agent aimed at, else a plain refusal.

    focus: perception.keyboard_focus() (an Obuntu panel control carries role + `secret`, an app window carries its address);
    atspi_focus: {"role", "pid", "secret"} of the AT-SPI element holding focus, or None when unknown."""
    if target is None:
        return "Refused: nothing was clicked or named first. Click the password field, then ask again."
    fk = focus.get("kind")
    if target.get("kind") == "obuntu-ui":
        if fk == "obuntu-ui" and focus.get("secret"):
            return ""
        return "Refused: keyboard focus is not on a password field. Nothing was typed."
    if fk != "window" or focus.get("address") != target.get("address"):
        return "Refused: keyboard focus is not on the app you were working in. Nothing was typed."
    a = atspi_focus or {}
    if not a:
        return "Refused: I cannot confirm that a password field has the keyboard focus. Nothing was typed."
    pid = int((active or {}).get("pid", 0) or 0)
    if pid and int(a.get("pid", 0) or 0) != pid:
        return "Refused: the focused field belongs to a different app. Nothing was typed."
    if not a.get("secret"):
        return "Refused: keyboard focus is not on a password field. Nothing was typed."
    return ""


def atspi_focused(pid: int = 0) -> dict | None:
    """{"role", "pid", "secret"} of the control that holds keyboard focus in the app with this pid (AT-SPI),
    or None when it cannot be told. secret = the toolkit says it is a password field."""
    try:
        import gi  # type: ignore
        gi.require_version("Atspi", "2.0")
        from gi.repository import Atspi  # type: ignore
        Atspi.set_timeout(400, 2000)
        desk = Atspi.get_desktop(0)
        count = desk.get_child_count()
    except Exception:
        return None
    deadline = time.monotonic() + 1.5

    def walk(node: Any, app_pid: int, depth: int) -> dict | None:
        if depth > 22 or time.monotonic() > deadline:
            return None
        try:
            st = node.get_state_set()
            if st.contains(Atspi.StateType.DEFUNCT):
                return None
            if st.contains(Atspi.StateType.FOCUSED):
                role = (node.get_role_name() or "").lower()
                return {"role": role, "pid": app_pid, "secret": role == "password text"}
            if depth > 1 and not st.contains(Atspi.StateType.SHOWING):
                return None
            for i in range(node.get_child_count()):
                hit = walk(node.get_child_at_index(i), app_pid, depth + 1)
                if hit:
                    return hit
        except Exception:
            return None
        return None

    for i in range(count):
        try:
            app = desk.get_child_at_index(i)
            app_pid = app.get_process_id() or 0
        except Exception:
            continue
        if pid and app_pid != pid:
            continue
        hit = walk(app, app_pid, 0)
        if hit:
            return hit
    return None


if __name__ == "__main__":
    serve()
