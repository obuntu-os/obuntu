"""obuntu-polkit-agent: Obuntu's polkit authentication agent (pkexec, system settings, updates) and the GUI `sudo -A`
askpass, both answerable from the paired phone as well as at the desk (see permission.py and docs/PHONE-COMPANION-PHASE2.md).

It registers `org.freedesktop.PolicyKit1.AuthenticationAgent` on the system bus at /org/obuntu/PolkitAgent for this
login session (Gio only: no libpolkit-agent needed). For each BeginAuthentication it runs polkit's own setuid helper
(`polkit-agent-helper-1`, directly, or through its systemd socket where the distribution ships it that way), shows the
password prompt at the desk and, when allowed, on the phone (card kind `system-auth`), and feeds whichever answer comes
first to the helper. The helper (root) tells polkitd the result itself, exactly as with any other agent.

Passwords: a phone's arrives only as an end-to-end encrypted blob bound (AES-GCM AAD) to card nonce + action id +
polkit cookie, is opened into a bytearray and zeroed right after it is written to the helper. Never in a file, an
argument, an environment variable or a log. PR_SET_DUMPABLE=0, no core dumps.
"""
from __future__ import annotations

import os
import pathlib
import pwd
import secrets
import signal
import socket
import stat
import subprocess
import sys
import threading
import time
from typing import Any, Callable

from . import core, permission
from .permission import Answer, BusClient, DeskPrompt

OBJECT_PATH = "/org/obuntu/PolkitAgent"
IFACE = "org.freedesktop.PolicyKit1.AuthenticationAgent"
HELPER_BIN = "/usr/lib/polkit-1/polkit-agent-helper-1"
HELPER_SOCKET = "/run/polkit/agent-helper.socket"
MAX_TRIES = 3
PHONE_CARD_S = 60.0
WRONG = "Wrong password, try again."
NODE_XML = """<node><interface name="org.freedesktop.PolicyKit1.AuthenticationAgent">
<method name="BeginAuthentication"><arg type="s" name="action_id" direction="in"/><arg type="s" name="message" direction="in"/>
<arg type="s" name="icon_name" direction="in"/><arg type="a{ss}" name="details" direction="in"/><arg type="s" name="cookie" direction="in"/>
<arg type="a(sa{sv})" name="identities" direction="in"/></method>
<method name="CancelAuthentication"><arg type="s" name="cookie" direction="in"/></method></interface></node>"""


# --------------------------------------------------------------------------- polkit's helper

def parse_helper_line(line: bytes | str) -> tuple[str, str]:
    """('prompt-off'|'prompt-on'|'error'|'info'|'success'|'failure'|'eof'|'unknown', text) for a line of
    polkit-agent-helper-1's protocol."""
    if not line:
        return "eof", ""
    t = line.decode("utf-8", "replace") if isinstance(line, (bytes, bytearray)) else line
    t = t.rstrip("\r\n")
    head, _, rest = t.partition(" ")
    kind = {"PAM_PROMPT_ECHO_OFF": "prompt-off", "PAM_PROMPT_ECHO_ON": "prompt-on", "PAM_ERROR_MSG": "error", "PAM_TEXT_INFO": "info",
            "SUCCESS": "success", "FAILURE": "failure"}.get(head, "unknown")
    return kind, rest


class Helper:
    """A running polkit-agent-helper conversation: read protocol lines, write one secret line."""

    def __init__(self, rfile: Any, write_fd: Callable[[Any], None], close: Callable[[], None]) -> None:
        self.rfile, self._write, self._close = rfile, write_fd, close

    def readline(self) -> bytes:
        return self.rfile.readline(4096)

    def write_secret(self, buf: bytearray) -> None:
        """Writes `buf` + newline from the caller's own bytearray (no immutable copy made here); the caller zeroes it."""
        buf.extend(b"\n")
        self._write(buf)

    def close(self) -> None:
        self._close()


def open_helper(user: str, cookie: str, *, helper_bin: str = HELPER_BIN, sock_path: str = HELPER_SOCKET) -> Helper:
    """Start the helper for `user` with `cookie`. When the helper is setuid root it is run directly (`helper USER`, cookie
    on its stdin). When it is not (polkit 126+ on systemd: socket-activated), the same conversation goes over its socket."""
    try:
        st = os.stat(helper_bin)
        setuid = bool(st.st_mode & stat.S_ISUID) and st.st_uid == 0
    except OSError:
        setuid = False
    if not setuid and os.path.exists(sock_path):
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        s.settimeout(10)
        s.connect(sock_path)
        s.settimeout(None)
        s.sendall(f"{user}\n{cookie}\n".encode())
        return Helper(s.makefile("rb"), lambda b: s.sendall(memoryview(b)), s.close)
    p = subprocess.Popen([helper_bin, user], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, bufsize=0)
    assert p.stdin and p.stdout
    fd = p.stdin.fileno()
    os.write(fd, f"{cookie}\n".encode())

    def write(b: bytearray) -> None:
        mv, n = memoryview(b), 0
        while n < len(mv):
            n += os.write(fd, mv[n:])

    def close() -> None:
        for f in (p.stdin, p.stdout):
            try:
                f.close()                                        # type: ignore[union-attr]
            except OSError:
                pass
        try:
            p.terminate()
            p.wait(timeout=2)
        except Exception:
            pass

    import io
    return Helper(io.BufferedReader(p.stdout), write, close)         # type: ignore[arg-type]


# --------------------------------------------------------------------------- the request

class Request:
    def __init__(self, action_id: str, message: str, icon: str, details: dict[str, str], cookie: str, identities: list[tuple[str, dict]]) -> None:
        self.action_id, self.message, self.icon = str(action_id), str(message), str(icon)
        self.details, self.cookie, self.identities = dict(details or {}), str(cookie), list(identities or [])
        self.cancel = threading.Event()


_RUN_RE = __import__("re").compile(r"run [`'\"]?(/[^`'\"\s]+)")


def program_of(details: dict[str, str], readlink: Callable[[str], str] = os.readlink, message: str = "") -> str:
    """The program that asked, as a plain name (never its arguments): pkexec's `program`, else the caller process,
    else the program named in polkit's own message ("... needed to run `/usr/bin/apt-get ...` as the super user")."""
    prog = details.get("program", "")
    if not prog:
        m = _RUN_RE.search(message or "")
        prog = m.group(1) if m else ""
    if not prog:
        pid = str(details.get("polkit.caller-pid", ""))
        if pid.isdigit():
            try:
                prog = readlink(f"/proc/{pid}/exe")
            except OSError:
                prog = ""
    words = prog.split(" (deleted)")[0].split()           # never the arguments: they may hold secrets
    name = os.path.basename(words[0]) if words else ""
    return name[:60] or "an unknown program"


_ACTION_NAMES = (
    ("org.obuntu.", None),                                   # org.obuntu.cooling.set -> "Obuntu Cooling"
    ("org.freedesktop.packagekit.", "Software updates"),
    ("org.freedesktop.NetworkManager.", "Network settings"),
    ("org.freedesktop.login1.", "Power and sessions"),
    ("org.freedesktop.systemd1.", "System services"),
    ("org.freedesktop.udisks2.", "Disks"),
    ("org.freedesktop.fwupd.", "Firmware updates"),
    ("org.opensuse.cupspkhelper.", "Printers"),
    ("org.freedesktop.timedate1.", "Date and time"),
    ("org.freedesktop.locale1.", "Language and keyboard"),
    ("org.freedesktop.hostname1.", "Computer name"),
    ("org.freedesktop.accounts.", "User accounts"),
    ("org.freedesktop.policykit.exec", None),
)


def action_owner(action_id: str) -> str:
    """Who is asking, from the polkit action when nothing else names it: Obuntu's own tools by name, the system
    parts by what they are. "" when unknown."""
    a = str(action_id or "")
    for prefix, name in _ACTION_NAMES:
        if a.startswith(prefix):
            if name:
                return name
            if prefix == "org.obuntu.":
                part = a[len(prefix):].split(".")[0].replace("-", " ").replace("_", " ").strip()
                return ("Obuntu " + part.title()) if part else "Obuntu"
    return ""


def program_label(details: dict[str, str], message: str = "", action_id: str = "") -> str:
    """For the cards: the program, else who the action belongs to, else "" (then the line is left out, never
    "an unknown program")."""
    p = program_of(details, message=message)
    if p != "an unknown program":
        return p
    return action_owner(action_id)


def choose_user(identities: list[tuple[str, dict]], uid: int | None = None, groups: list[int] | None = None) -> tuple[int, str] | None:
    """Which account to authenticate: this user when the identities include them (directly or through a group such as
    sudo / admin), otherwise the first listed user (usually root)."""
    uid = os.getuid() if uid is None else uid
    groups = os.getgroups() if groups is None else groups
    users, gids = [], []
    for kind, d in identities:
        if kind == "unix-user" and "uid" in d:
            users.append(int(d["uid"]))
        elif kind == "unix-group" and "gid" in d:
            gids.append(int(d["gid"]))
    pick = uid if uid in users or any(g in groups for g in gids) else (users[0] if users else None)
    if pick is None:
        return None
    try:
        return pick, pwd.getpwuid(pick).pw_name
    except KeyError:
        return None


# --------------------------------------------------------------------------- one authentication

class Authenticator:
    """BeginAuthentication, as a plain function of injectable parts (the unit tests give it a fake helper, desk and bus)."""

    def __init__(self, *, open_helper: Callable[[str, str], Helper] = open_helper, desk_factory: Callable[[], DeskPrompt] = DeskPrompt,
                 client_factory: Callable[[], BusClient] = BusClient, enc_key: Callable[[], Any] | None = None,
                 phone_enabled: Callable[[], bool] | None = None, admin_enabled: Callable[[], bool] | None = None, locked: Callable[[], bool] = core.screen_locked,
                 locked_ok: Callable[[], tuple[bool, str]] = core.locked_prompts_allowed, max_tries: int = MAX_TRIES,
                 uid: int | None = None, groups: list[int] | None = None, poll: float = 0.1) -> None:
        self.open_helper, self.desk_factory, self.client_factory = open_helper, desk_factory, client_factory
        self._enc_key = enc_key or (lambda: core.load_enc_keys())
        self.phone_enabled = phone_enabled or phone_ready
        self.admin_enabled = admin_enabled or admin_phone_ready
        self.locked, self.locked_ok, self.max_tries, self.uid, self.groups, self.poll = locked, locked_ok, max_tries, uid, groups, poll

    def authenticate(self, req: Request) -> str:
        """'ok' | 'cancelled' | 'failed'"""
        who = choose_user(req.identities, self.uid, self.groups)
        if not who:
            return "failed"
        _uid, user = who
        client: BusClient | None = None
        admin = req.action_id == core.ADMIN_EXEC_ACTION
        if (permission.phone_allowed_action(req.action_id) and self.phone_enabled()) or (admin and self.admin_enabled()):
            c = self.client_factory()
            client = c if c.connect() else None
        desk = self.desk_factory()
        try:
            notice = ""
            for _ in range(self.max_tries):
                if req.cancel.is_set():
                    return "cancelled"
                helper = self.open_helper(user, req.cookie)
                try:
                    outcome, notice = self._session(helper, req, user, desk, client, notice)
                finally:
                    helper.close()
                if outcome in ("ok", "cancelled"):
                    return outcome
            return "failed"
        finally:
            if client:
                client.close()
            desk.cancel()

    def _session(self, helper: Helper, req: Request, user: str, desk: DeskPrompt, client: BusClient | None, notice: str) -> tuple[str, str]:
        prog = program_label(req.details, req.message, req.action_id)
        message = core.redact_text(req.message)[:160]
        key = self._enc_key()
        last: Answer | None = None
        while True:
            kind, text = parse_helper_line(helper.readline())
            if kind in ("error", "info"):
                notice = text[:120]
                continue
            if kind == "success":
                if last and last.source == "phone" and client:
                    client.result(True)
                return "ok", ""
            if kind == "failure":
                if last and last.source == "phone" and client:
                    client.result(False, WRONG)
                return "failed", WRONG
            if kind not in ("prompt-off", "prompt-on"):
                if kind == "eof":
                    return "failed", notice
                continue
            nonce = secrets.token_urlsafe(12)
            bound = core.bind_id(nonce, req.action_id, req.cookie)       # what the phone's ciphertext is bound to
            card = {"kind": "system-auth", "id": bound, "summary": message, "action_id": req.action_id[:120], "program": prog,
                    "account": user, "notice": notice, "deadline": time.time() + PHONE_CARD_S}
            if req.action_id == core.ADMIN_EXEC_ACTION:                # show exactly what will run, and as whom
                card["details"] = [{"label": "Command", "value": core.command_for_phone(req.details, req.message)},
                                   {"label": "Runs as", "value": (req.details.get("user") or "root")[:30]}]
                card["warn"] = "This runs a command with full control of the computer. Approve only if you started it."
            label = (text or "Password").rstrip(": ") or "Password"
            body = f"{message}\n\nAccount: {user}" + (f"\n\n{notice}" if notice else "")
            ans = permission.ask_round(card=card if client else None, desk_fn=lambda d: d.password(f"{prog} needs your password" if prog else "Your password is needed", body, label),
                                       desk=desk, client=client, cancel=req.cancel, locked=self.locked, locked_ok=self.locked_ok,
                                       decrypt=lambda ct: self._open(key, ct, bound), poll=self.poll)
            if ans.kind != "value" or ans.value is None:
                return "cancelled", ""
            last = ans
            try:
                helper.write_secret(ans.value)
            finally:
                permission.zero(ans.value)                               # zeroed whatever happened, before anything else runs
            notice = ""

    @staticmethod
    def _open(key: Any, ct: str, bound: str) -> bytearray | None:
        try:
            rq = bool(getattr(key, "pq", False)) and core.require_pq()   # only when this computer offers ML-KEM
            return core.decrypt_password(key, core.unb64u(ct), bound, require_pq=rq)
        except Exception:
            return None


def admin_phone_ready() -> bool:
    """Can an admin command (pkexec of any program) go to a phone: phone prompts ready, organisation allows it and an
    eligible paired phone has both switches on."""
    try:
        return phone_ready() and core.policy_allows_admin_commands()[0] and any(
            core.device_polkit_eligible(d)[0] and d.get("allow_admin_commands") for d in core.Devices().list())
    except Exception:
        return False


def phone_ready() -> bool:
    """Cheap: is the phone companion on and does an eligible paired phone take root / permission prompts? (the real gate,
    with organisation policy and the lock screen, is checked by the phone service for every prompt)"""
    try:
        return bool(core.load_config().get("enabled")) and core.policy_allows()[0] and any(
            core.device_polkit_eligible(d)[0] for d in core.Devices().list())
    except Exception:
        return False


# --------------------------------------------------------------------------- the D-Bus agent (Gio)

def session_id() -> str:
    sid = os.environ.get("XDG_SESSION_ID", "").strip()
    if sid:
        return sid
    for argv in (["loginctl", "show-user", str(os.getuid()), "--property=Display", "--value"],):
        try:
            out = subprocess.run(argv, capture_output=True, text=True, timeout=5).stdout.strip()
            if out:
                return out
        except (OSError, subprocess.SubprocessError):
            pass
    return ""


class Agent:
    """The object polkitd calls. `dispatch` is plain Python (testable); `run()` wires it to Gio."""

    def __init__(self, auth: Authenticator | None = None, spawn: Callable[[Callable[[], None]], None] | None = None) -> None:
        self.auth = auth or Authenticator()
        self.spawn = spawn or (lambda fn: threading.Thread(target=fn, daemon=True).start())
        self.active: dict[str, Request] = {}
        self.lock = threading.Lock()

    def dispatch(self, method: str, params: tuple, reply: Callable[[str, str], None]) -> None:
        """reply(kind, text): kind 'ok' | 'error:<dbus error name>'"""
        if method == "CancelAuthentication":
            with self.lock:
                r = self.active.get(str(params[0]))
            if r:
                r.cancel.set()
            reply("ok", "")
            return
        if method != "BeginAuthentication" or len(params) != 6:
            reply("error:org.freedesktop.DBus.Error.UnknownMethod", "unknown method")
            return
        action_id, message, icon, details, cookie, identities = params
        req = Request(action_id, message, icon, dict(details), cookie, [(k, dict(v)) for k, v in identities])
        with self.lock:
            self.active[req.cookie] = req

        def work() -> None:
            try:
                out = self.auth.authenticate(req)
            except Exception as e:                               # never echo what failed
                print(f"obuntu-polkit-agent: internal error ({type(e).__name__})", file=sys.stderr, flush=True)
                out = "failed"
            finally:
                with self.lock:
                    self.active.pop(req.cookie, None)
            if out == "ok":
                reply("ok", "")
            elif out == "cancelled":
                reply("error:org.freedesktop.PolicyKit1.Error.Cancelled", "cancelled")
            else:
                reply("error:org.freedesktop.PolicyKit1.Error.Failed", "authentication failed")
        self.spawn(work)


def run_gio(agent: Agent, stop: threading.Event | None = None) -> int:
    import gi
    gi.require_version("Gio", "2.0")
    gi.require_version("GLib", "2.0")
    from gi.repository import Gio, GLib
    bus = Gio.bus_get_sync(Gio.BusType.SYSTEM, None)
    node = Gio.DBusNodeInfo.new_for_xml(NODE_XML)
    owner: list[str] = [""]

    def polkitd_owner() -> str:
        try:
            r = bus.call_sync("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "GetNameOwner",
                              GLib.Variant("(s)", ("org.freedesktop.PolicyKit1",)), None, Gio.DBusCallFlags.NONE, 3000, None)
            return r.unpack()[0]
        except GLib.Error:
            return ""

    def on_call(conn, sender, path, iface, method, params, invocation):
        if not sender or sender != polkitd_owner():              # only polkitd may ask this agent anything
            invocation.return_dbus_error("org.freedesktop.DBus.Error.AccessDenied", "only polkitd may call this agent")
            return

        def reply(kind: str, text: str) -> None:
            def done() -> bool:
                if kind == "ok":
                    invocation.return_value(GLib.Variant("()", ()))
                else:
                    invocation.return_dbus_error(kind.split(":", 1)[1], text)
                return False
            GLib.idle_add(done)
        agent.dispatch(method, params.unpack(), reply)

    sid = session_id()
    bus.register_object(OBJECT_PATH, node.interfaces[0], on_call, None, None)
    subject = GLib.Variant("((sa{sv})ss)", (("unix-session", {"session-id": GLib.Variant("s", sid)}), "en_US.UTF-8", OBJECT_PATH))
    for attempt in range(10):                                    # the desk's own agent may take a moment to let go
        try:
            bus.call_sync("org.freedesktop.PolicyKit1", "/org/freedesktop/PolicyKit1/Authority", "org.freedesktop.PolicyKit1.Authority",
                          "RegisterAuthenticationAgent", subject, None, Gio.DBusCallFlags.NONE, 5000, None)
            break
        except GLib.Error as e:
            if attempt == 9:
                print(f"obuntu-polkit-agent: could not register ({e.message})", file=sys.stderr, flush=True)
                return 1
            time.sleep(0.5)
    loop = GLib.MainLoop()
    for sig in (signal.SIGTERM, signal.SIGINT):
        GLib.unix_signal_add(GLib.PRIORITY_HIGH, int(sig), loop.quit)
    print("obuntu-polkit-agent: registered", file=sys.stderr, flush=True)
    try:
        loop.run()
    finally:
        try:
            bus.call_sync("org.freedesktop.PolicyKit1", "/org/freedesktop/PolicyKit1/Authority", "org.freedesktop.PolicyKit1.Authority",
                          "UnregisterAuthenticationAgent", GLib.Variant("((sa{sv})s)", (("unix-session", {"session-id": GLib.Variant("s", sid)}), OBJECT_PATH)),
                          None, Gio.DBusCallFlags.NONE, 3000, None)
        except GLib.Error:
            pass
    return 0


# --------------------------------------------------------------------------- the desk's own agent: step aside, and always come back

DESK_AGENT_RE = r"^(/usr/libexec/hyprpolkitagent|/usr/lib/polkit-kde-authentication-agent-1|hyprpolkitagent)( |$)"


def _state_dir() -> pathlib.Path:
    return pathlib.Path(os.environ.get("XDG_STATE_HOME") or (pathlib.Path.home() / ".local/state")) / "obuntu"


def shell_agent_registered(state: pathlib.Path | None = None) -> bool:
    """True while the Obuntu shell's own polkit prompt (PolkitPrompt.qml) is the registered agent: it keeps its PID in
    polkit-shell.pid, and that PID is still a running quickshell."""
    state = state or _state_dir()
    try:
        pid = int((state / "polkit-shell.pid").read_text().strip())
        return pathlib.Path(f"/proc/{pid}/comm").read_text().strip() == "quickshell"
    except (OSError, ValueError):
        return False


def _wait(cond: Callable[[], bool], secs: float, sleep: Callable[[float], None] = time.sleep) -> bool:
    for _ in range(int(secs / 0.25)):
        if cond():
            return True
        sleep(0.25)
    return cond()


def release_desk_agent(run: Callable[..., Any] = subprocess.run, state: pathlib.Path | None = None,
                       sleep: Callable[[float], None] = time.sleep) -> None:
    """Ask the desk's agent to step aside so this one can register: the Obuntu shell's prompt (a flag file it watches),
    and hyprpolkitagent (its unit, and the copy the compositor started)."""
    state = state or _state_dir()
    try:
        state.mkdir(parents=True, exist_ok=True)
        (state / "polkit-desk-off").write_text("obuntu-polkit-agent\n")
    except OSError:
        pass
    _wait(lambda: not shell_agent_registered(state), 4.0, sleep)
    for argv in (["systemctl", "--user", "stop", "hyprpolkitagent.service"], ["pkill", "-u", str(os.getuid()), "-f", DESK_AGENT_RE]):
        try:
            run(argv, capture_output=True, timeout=10)
        except (OSError, subprocess.SubprocessError):
            pass


def restore_desk_agent(run: Callable[..., Any] = subprocess.run, exists: Callable[[str], bool] = os.path.exists,
                       state: pathlib.Path | None = None, sleep: Callable[[float], None] = time.sleep,
                       shell_running: Callable[[], bool] | None = None) -> bool:
    """ExecStopPost: the desk is never left without a polkit prompt. The Obuntu shell's prompt takes over again when the
    shell runs; otherwise hyprpolkitagent's unit, else a transient copy."""
    state = state or _state_dir()
    try:
        (state / "polkit-desk-off").unlink()
    except OSError:
        pass
    if shell_running is None:
        shell_running = lambda: run(["pgrep", "-u", str(os.getuid()), "-x", "quickshell"], capture_output=True, timeout=5).returncode == 0
    try:
        if shell_running() and _wait(lambda: shell_agent_registered(state), 8.0, sleep):
            return True
    except (OSError, subprocess.SubprocessError):
        pass
    try:
        if run(["systemctl", "--user", "start", "hyprpolkitagent.service"], capture_output=True, timeout=15).returncode == 0:
            return True
    except (OSError, subprocess.SubprocessError):
        pass
    for binary in ("/usr/libexec/hyprpolkitagent", "/usr/lib/polkit-kde-authentication-agent-1"):
        if exists(binary):
            try:
                if run(["systemd-run", "--user", "--collect", "--quiet", "--unit=obuntu-desk-polkit-agent", binary], capture_output=True, timeout=15).returncode == 0:
                    return True
            except (OSError, subprocess.SubprocessError):
                pass
    return False


# --------------------------------------------------------------------------- GUI `sudo -A`

def _chain_name() -> str:
    """'<program> via sudo': the process that started sudo, as a plain name."""
    names = []
    pid = os.getppid()
    for _ in range(2):
        try:
            names.append(pathlib.Path(f"/proc/{pid}/comm").read_text().strip())
            pid = int(pathlib.Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[1])
        except (OSError, ValueError, IndexError):
            break
    return (f"{names[1]} via {names[0]}" if len(names) == 2 else (names[0] if names else "sudo"))[:60]


def askpass(prompt: str, *, desk: DeskPrompt | None = None, client: BusClient | None = None, out_fd: int = 1,
            locked: Callable[[], bool] = core.screen_locked, locked_ok: Callable[[], tuple[bool, str]] = core.locked_prompts_allowed,
            enc_key: Any = None, program: str | None = None) -> int:
    """sudo's SUDO_ASKPASS: desk prompt and (when on and allowed) a phone card; the first password is written to out_fd.
    0 = password written, 1 = cancelled. The phone is told 'sent' at once (sudo, not this program, checks it, and asks again if it was wrong)."""
    desk = desk or DeskPrompt()
    if client is None:
        client = BusClient()
        client.connect()
    user = core.login_user()
    nonce = secrets.token_urlsafe(12)
    bound = core.bind_id(nonce, "org.obuntu.sudo", prompt[:200])
    text = core.redact_text(prompt)[:160] or "Enter your password to continue"
    prog = program or _chain_name()
    card = {"kind": "system-auth", "id": bound, "summary": text, "action_id": "org.obuntu.sudo", "program": prog, "account": user,
            "deadline": time.time() + PHONE_CARD_S}
    key = enc_key or core.load_enc_keys()
    try:
        ans = permission.ask_round(card=card, desk_fn=lambda d: d.password("Obuntu", f"{text}\n\nAsked by: {prog}\nAccount: {user}", "Password"),
                                   desk=desk, client=client, locked=locked, locked_ok=locked_ok, decrypt=lambda ct: Authenticator._open(key, ct, bound))
        if ans.kind != "value" or ans.value is None:
            return 1
        try:
            mv = memoryview(ans.value)
            n = 0
            while n < len(mv):
                n += os.write(out_fd, mv[n:])
            os.write(out_fd, b"\n")
        finally:
            permission.zero(ans.value)
        if ans.source == "phone":
            client.result(True)
        return 0
    finally:
        client.close()


# --------------------------------------------------------------------------- command line

def allowed() -> bool:
    """The unit's ExecCondition: only while the phone companion is on and a phone takes root and permission prompts."""
    return phone_ready()


def main(argv: list[str]) -> int:
    cmd = argv[1] if len(argv) > 1 else "run"
    if cmd == "allowed":
        return 0 if allowed() else 1
    if cmd == "phone-ready":
        return 0 if phone_ready() else 1
    if cmd == "restore":
        return 0 if restore_desk_agent() else 1
    if cmd == "askpass":
        permission.harden_process()
        return askpass(argv[2] if len(argv) > 2 else "Enter your password to continue")
    if cmd == "run":
        permission.harden_process()
        release_desk_agent()
        try:
            return run_gio(Agent())
        except Exception as e:
            print(f"obuntu-polkit-agent: {type(e).__name__}", file=sys.stderr, flush=True)
            return 1
    print("Usage: obuntu-polkit-agent run | allowed | phone-ready | restore | askpass PROMPT", file=sys.stderr)
    return 2
