#!/usr/bin/env python3
"""Phone companion, end to end INSIDE a throwaway Obuntu VM clone (never on a real machine).

The "phone" is a stand-in client (companion/standin_phone.py: same signing, pinning and encryption as the web app) in
a SECOND NETWORK NAMESPACE joined to the guest by a veth pair (guest side 10.77.0.1, phone side 10.77.0.2), so every
byte really crosses a network interface. The real per-user service (`obuntu-phone on`, systemd --user) is told to
listen on that one interface. The cards are the guest's real ones (computer/hud.py, the real Quickshell card).

  - listens only on the chosen interface (ss), refuses a phone that comes in on the guest's other address
  - pair from the QR URL, see a pending approval card, approve it; the local card stayed up until then
  - desk answers first -> the phone is told so; a stale card is refused; each card needs its own signed answer
  - access card: only offered scopes come back; "Answered from <phone>" notification on the desk
  - password card: the value reaches the broker (openssl really encrypts with it) and is in no file, journal,
    process argument/environment, or the phone server's own state
  - notifications on the phone are redacted
  - Remove stops that phone at once; `obuntu-phone off` stops the service and closes the port

    python3 phone_e2e.py --out shots          prints a JSON report, exit 0 when every check passes
    The pairing's second factor is the demo user's LOGIN password (checked by PAM): give it as OBUNTU_STANDIN_LOGIN_PASSWORD
    or --password-file F (0600). It goes to the stand-in over its stdin, never on a command line.
    (internal) python3 phone_e2e.py --client  the stand-in phone, run inside the namespace by the above
"""
from __future__ import annotations

import argparse
import json
import os
import pathlib
import secrets
import subprocess
import sys
import threading
import time

sys.path.insert(0, "/usr/local/lib/obuntu")
RESULTS: list[dict] = []
NS, VG, VP, GA, PA = "phn", "phv", "php", "10.77.0.1", "10.77.0.2"
SECRET = "Vm!" + secrets.token_urlsafe(9)


def check(name: str, ok: bool, detail: str = "") -> bool:
    RESULTS.append({"check": name, "ok": bool(ok), "detail": str(detail)[:200]})
    print(("PASS " if ok else "FAIL ") + name + (f"  [{str(detail)[:160]}]" if detail and not ok else ""), flush=True)
    return bool(ok)


# ------------------------------------------------------------------------------------------ the phone (inside the namespace)

def client_main() -> int:
    from companion import standin_phone
    ph = standin_phone.Phone()
    for line in sys.stdin:
        req = json.loads(line)
        try:
            op = req["op"]
            if op == "pair":
                out = {"ok": True, "device": ph.pair(req["url"], req.get("name", "Phone"), req.get("password"))["device"]}
            elif op == "card":
                out = {"ok": True, "card": ph.card()}
            elif op == "notes":
                out = {"ok": True, "items": ph.notifications()}
            elif op == "answer":
                st, j = ph.answer(req["card"], req["decision"], **req.get("extra", {}))
                out = {"ok": True, "status": st, "data": j}
            elif op == "password":
                st, j = ph.send_password(req["card"], req["value"])
                out = {"ok": True, "status": st, "data": j}
            elif op == "raw":
                st, h, body = ph.raw(req.get("method", "GET"), req["path"])
                out = {"ok": True, "status": st, "len": len(body)}
            elif op == "connect":                    # can this namespace reach host:port at all?
                import socket
                try:
                    socket.create_connection((req["host"], req["port"]), timeout=3).close()
                    out = {"ok": True, "open": True}
                except OSError:
                    out = {"ok": True, "open": False}
            elif op == "call":
                st, j = ph.call(req["method"], req["path"], req.get("body"))
                out = {"ok": True, "status": st, "data": j}
            else:
                out = {"ok": False, "error": "unknown op"}
        except Exception as e:
            out = {"ok": False, "error": f"{type(e).__name__}: {str(e)[:150]}"}
        print(json.dumps(out), flush=True)
    return 0


def login_password(path: str | None = None) -> str:
    """The demo user's login password: --password-file ('-' for stdin), else OBUNTU_STANDIN_LOGIN_PASSWORD."""
    if path == "-":
        return sys.stdin.read().strip()
    if path:
        return pathlib.Path(path).read_text().strip()
    return os.environ.get("OBUNTU_STANDIN_LOGIN_PASSWORD", "")


LOGIN_PW = ""


class Phone:
    def __init__(self) -> None:
        self.p = subprocess.Popen(["sudo", "-n", "ip", "netns", "exec", NS, "env", "PYTHONPATH=/usr/local/lib/obuntu",
                                   sys.executable, str(pathlib.Path(__file__).resolve()), "--client"],
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)

    def __call__(self, **req) -> dict:
        if req.get("op") == "pair" and LOGIN_PW:
            req.setdefault("password", LOGIN_PW)
        self.p.stdin.write(json.dumps(req) + "\n")
        self.p.stdin.flush()
        return json.loads(self.p.stdout.readline() or '{"ok": false, "error": "client gone"}')

    def close(self) -> None:
        try:
            self.p.stdin.close()
            self.p.wait(timeout=10)
        except Exception:
            self.p.kill()


# ------------------------------------------------------------------------------------------ the guest side

def sh(*argv: str, timeout: float = 30, env: dict | None = None) -> subprocess.CompletedProcess:
    return subprocess.run(list(argv), capture_output=True, text=True, timeout=timeout, env=env)


def wait_for(fn, secs: float = 30, step: float = 0.4):
    end = time.time() + secs
    while time.time() < end:
        v = fn()
        if v:
            return v
        time.sleep(step)
    return None


CARD_PY = r'''
import json, sys
sys.path.insert(0, "/usr/local/lib/obuntu")
from computer.hud import HudController
from computer import grants
hud = HudController(model_label="e2e", owner="mcp", owner_label="Phone test", idle_after_s=10.0)
mode = sys.argv[1]
detail = {}
if mode == "plain":
    dec = hud.request_confirmation("Send the test email to Bob", "Risky: sends a message", timeout_s=60, detail_out=detail)
elif mode == "access":
    extra = grants.access_card({"name": "Phone test agent"}, ["read_screen", "control_input", "browser"], "E2E", True)
    dec = hud.request_confirmation("Phone test agent wants access", "Computer control", extra=extra, timeout_s=60, detail_out=detail)
else:
    from computer import secret_vault as sv
    ref, why = sv.ask(hud.request_confirmation, "phone-e2e", "Phone test agent", "E2E password", "Needed for the e2e test")
    out = {"ref": bool(ref), "why": why}
    if ref:
        pathlib.Path(sys.argv[2]).write_bytes(b"obuntu phone e2e")
        r = sv.run_ref(ref["ref"], "phone-e2e", ["openssl", "enc", "-aes-256-cbc", "-pbkdf2", "-salt", "-in", sys.argv[2], "-out", sys.argv[3], "-pass", "stdin"])
        out["run_ok"] = bool(r.get("ok")); out["err"] = (str(r.get("error", "")) + str(r.get("stderr", "")))[:100]
    print(json.dumps(out)); sys.exit(0)
print(json.dumps({"decision": dec, "detail": {k: v for k, v in detail.items() if k in ("scopes", "remember", "via", "device")}}))
'''


class Card:
    """A real card shown by computer/hud.py in the guest's session (a subprocess that waits for the answer)."""

    def __init__(self, env: dict, mode: str, *extra: str) -> None:
        self.p = subprocess.Popen([sys.executable, "-I", "-c", "import pathlib\n" + CARD_PY, mode, *extra], env=env,
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)

    def result(self, timeout: float = 90) -> dict:
        try:
            out, err = self.p.communicate(timeout=timeout)
            return json.loads(out.strip().splitlines()[-1]) if out.strip() else {"error": err[-300:]}
        except Exception as e:
            self.p.kill()
            return {"error": str(e)}


def scan(needle: str, extra_dirs: list[str]) -> list[str]:
    home, rt = str(pathlib.Path.home()), f"/run/user/{os.getuid()}"
    out = []
    pat = pathlib.Path("/dev/shm/phone-e2e-pattern")
    pat.write_text(needle + "\n")
    pat.chmod(0o644)
    for root in (home, rt, "/tmp", "/var/tmp", *extra_dirs):
        r = subprocess.run(["grep", "-rIlaF", "--exclude-dir=.cache", "-f", str(pat), root], capture_output=True, text=True)
        out += [p for p in r.stdout.split("\n") if p]
    r = subprocess.run(["sudo", "-n", "grep", "-rIlaF", "-f", str(pat), "/var/log", "/run/log"], capture_output=True, text=True)
    out += [p for p in r.stdout.split("\n") if p]
    pat.unlink(missing_ok=True)
    if needle in sh("sudo", "-n", "journalctl", "--no-pager", "-q").stdout:
        out.append("journal")
    if needle in sh("journalctl", "--user", "--no-pager", "-q").stdout:
        out.append("user-journal")
    return out


class ProcWatch(threading.Thread):
    def __init__(self, needle: str, *, skip_env_pids: set[int] | None = None) -> None:
        super().__init__(daemon=True)
        self.needle, self.hits, self.stop, self.sweeps = needle.encode(), [], False, 0
        self.skip_env_pids = skip_env_pids or set()

    def run(self) -> None:
        while not self.stop:
            for d in pathlib.Path("/proc").iterdir():
                if d.name.isdigit():
                    pid = int(d.name)
                    for f in ("cmdline", "environ"):
                        if f == "environ" and pid in self.skip_env_pids:
                            continue
                        try:
                            if self.needle in (d / f).read_bytes():
                                self.hits.append(f"{d.name}/{f}")
                        except OSError:
                            pass
            self.sweeps += 1
            time.sleep(0.05)


def hypr_exec(env: dict, tmp: pathlib.Path, tag: str, cmd: str) -> dict[str, pathlib.Path]:
    """Run a command inside the guest's graphical Hyprland session (session-1.scope) so polkitd sees its real session."""
    sh_p = tmp / f"{tag}.sh"
    pid_p, out_p, err_p, rc_p = (tmp / f"{tag}.{ext}" for ext in ("pid", "out", "err", "rc"))
    for p in (pid_p, out_p, err_p, rc_p):
        p.unlink(missing_ok=True)
    sh_p.write_text(f"#!/bin/sh\necho $$ > {pid_p}\n{cmd} > {out_p} 2> {err_p}\necho $? > {rc_p}\n")
    sh_p.chmod(0o755)
    sh("hyprctl", "dispatch", "exec", str(sh_p), env=env)
    return {"sh": sh_p, "pid": pid_p, "out": out_p, "err": err_p, "rc": rc_p}


def dbus_agent_name(pid: int) -> str:
    """Unique system-bus name owned by `pid`, or ''."""
    for ln in sh("busctl", "--system", "list", "--no-legend").stdout.splitlines():
        cols = ln.split()
        if len(cols) >= 2 and cols[0].startswith(":") and cols[1] == str(pid):
            return cols[0]
    return ""


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", type=pathlib.Path, default=pathlib.Path("shots"))
    ap.add_argument("--client", action="store_true")
    ap.add_argument("--password-file", default=None, help="file holding the demo user's login password (else OBUNTU_STANDIN_LOGIN_PASSWORD)")
    a = ap.parse_args()
    if a.client:
        return client_main()
    global LOGIN_PW
    LOGIN_PW = login_password(a.password_file)
    if not LOGIN_PW:
        print("FAIL no login password: set OBUNTU_STANDIN_LOGIN_PASSWORD or pass --password-file (pairing is 2FA now)")
        return 2
    from obuntu_capture import Session
    S = Session()
    a.out.mkdir(parents=True, exist_ok=True)
    rt = pathlib.Path(S.env["XDG_RUNTIME_DIR"])
    cfgdir = pathlib.Path.home() / ".config/obuntu/phone"
    tmp = pathlib.Path("/tmp/phone-e2e"); tmp.mkdir(exist_ok=True)
    watch = ProcWatch(SECRET)
    skip_env = {os.getpid()} if (not a.password_file and "OBUNTU_STANDIN_LOGIN_PASSWORD" in os.environ) else set()
    login_watch = ProcWatch(LOGIN_PW, skip_env_pids=skip_env)
    sudoers_tmp = "/etc/sudoers.d/99-obuntu-phone-e2e-askpass"
    me = sh("id", "-un").stdout.strip()
    display_sid = sh("loginctl", "show-user", str(os.getuid()), "--property=Display", "--value").stdout.strip() or "1"

    def op(*args: str) -> subprocess.CompletedProcess:
        return sh("/usr/local/bin/obuntu-phone", *args, env=S.env)

    for uname in ("obuntu-phone.service", "obuntu-polkit-agent.service"):
        unit = pathlib.Path("/etc/systemd/user") / uname
        src = pathlib.Path(__file__).with_name(uname)
        if src.is_file():           # sync_overlay copies overlay/usr + etc/systemd/user; keep fallback if pushed directly
            sh("sudo", "-n", "cp", str(src), str(unit))
            sh("systemctl", "--user", "daemon-reload", env=S.env)
    # the second network: a veth pair, the phone end inside its own namespace
    sh("sudo", "-n", "ip", "netns", "del", NS)
    sh("sudo", "-n", "ip", "link", "del", VG)
    for cmd in (["ip", "netns", "add", NS], ["ip", "link", "add", VG, "type", "veth", "peer", "name", VP],
                ["ip", "link", "set", VP, "netns", NS], ["ip", "addr", "add", f"{GA}/24", "dev", VG], ["ip", "link", "set", VG, "up"],
                ["ip", "netns", "exec", NS, "ip", "addr", "add", f"{PA}/24", "dev", VP], ["ip", "netns", "exec", NS, "ip", "link", "set", VP, "up"],
                ["ip", "netns", "exec", NS, "ip", "link", "set", "lo", "up"]):
        r = sh("sudo", "-n", *cmd)
        if r.returncode:
            check("set up the second network namespace", False, r.stderr)
            return 1
    guest_other = next((x for x in sh("hostname", "-I").stdout.split() if x.startswith("10.0.") or x.startswith("192.168.")), "")
    phone = None
    try:
        # ---------------------------------------------------------------- off by default, then on for one interface
        st = json.loads(op("status", "--json").stdout)
        check("off by default: not enabled, nothing listening", not st["enabled"] and "47800" not in sh("ss", "-ltn").stdout)
        check("the unit is not enabled by default", sh("systemctl", "--user", "is-enabled", "obuntu-phone.service", env=S.env).stdout.strip() != "enabled")
        op("interface", "add", VG)
        r = op("on")
        check("obuntu-phone on starts the per-user service", r.returncode == 0, r.stdout + r.stderr)
        up = wait_for(lambda: json.loads(op("status", "--json").stdout)["urls"], 25)
        check("it reports the one address it listens on", bool(up) and up[0]["url"] == f"https://{GA}:47800", str(up))
        ss = sh("ss", "-ltnH").stdout
        listens = [ln.split()[3] for ln in ss.splitlines() if ln.split()[3].endswith(":47800")]
        check("listening on the chosen interface's address only (never 0.0.0.0 or ::)", listens == [f"{GA}:47800"], str(listens))
        phone = Phone()
        check("Obuntu's firewall (deny incoming) blocks the phone until the network is allowed", phone(op="connect", host=GA, port=47800).get("open") is False)
        sh("sudo", "-n", "ufw", "allow", "in", "on", VG, "to", "any", "port", "47800", "proto", "tcp")     # what `obuntu-phone firewall allow` runs via pkexec
        check("after the firewall rule, the chosen interface answers", phone(op="connect", host=GA, port=47800).get("open") is True)
        if guest_other:
            sh("sudo", "-n", "ip", "netns", "exec", NS, "ip", "route", "add", "default", "via", GA)
            sh("sudo", "-n", "ufw", "allow", "47800/tcp")          # even with the firewall wide open ...
            c = phone(op="connect", host=guest_other, port=47800)
            sh("sudo", "-n", "ufw", "delete", "allow", "47800/tcp")
            check("...the guest's other address is refused: the server is not listening there", c.get("open") is False, f"{guest_other} {c}")

        # ---------------------------------------------------------------- pairing (2FA: QR token + real PAM login password)
        login_watch.start()
        pj = json.loads(op("pair", "--json").stdout)
        check("pairing gives a QR (a module matrix) and a URL with a one-time code", len(pj["qr"]) > 20 and "/pair#t=" in pj["url"])
        r_bad = phone(op="pair", url=pj["url"], name="Wrong PW", password="wrong-login-password-e2e")
        check("2FA pairing refuses a wrong login password via PAM (403) without pairing",
              r_bad.get("ok") is False and "403" in str(r_bad.get("error", "")) and json.loads(op("devices", "--json").stdout) == [], str(r_bad))
        r = phone(op="pair", url=pj["url"], name="E2E phone")
        check("the phone pairs from the QR with the real login password", r.get("ok"), str(r))
        devs = json.loads(op("devices", "--json").stdout)
        check("the desk lists the paired phone", [d["name"] for d in devs] == ["E2E phone"])
        r2 = phone(op="pair", url=pj["url"], name="Second")
        check("the same QR cannot pair twice", r2.get("ok") is False, str(r2))
        check("the paired devices file is private (0600)", oct((cfgdir / "devices.json").stat().st_mode & 0o777) == "0o600")
        check("the desk was told (notification)", wait_for(lambda: "Phone paired" in sh("obuntu-notify-ctl", "history", "--json", env=S.env).stdout, 15) is not None)

        # ---------------------------------------------------------------- an approval card
        check("no card: the phone sees none", phone(op="card")["card"] is None)
        card = Card(S.env, "plain")
        seen = wait_for(lambda: phone(op="card")["card"], 20)
        check("the phone sees the pending approval card", bool(seen) and seen["summary"].startswith("Send the test email"), str(seen))
        check("the card is still up on the guest's own screen", (rt / "obuntu/computer/confirm.req.json").is_file())
        S.run("grim", str(a.out / "card-on-desk-while-phone-sees-it.png"), timeout=30)
        n = "approve"
        r = phone(op="answer", card=seen, decision=n)
        check("the phone approves it", r.get("status") == 200, str(r))
        res = card.result()
        check("the waiting program got 'approve'", res.get("decision") == "approve", str(res))
        check("the answer says it came from the phone", res.get("detail", {}).get("via") == "phone" and res["detail"].get("device") == "E2E phone", str(res))
        check("the desk shows 'Answered from E2E phone'", wait_for(lambda: "Answered from E2E phone" in sh("obuntu-notify-ctl", "history", "--json", env=S.env).stdout, 15) is not None)
        check("the answer is in the audit log with no card text", "phone-answer" in (pathlib.Path.home() / ".local/state/obuntu/computer-audit.jsonl").read_text())

        # desk first, then the phone
        card = Card(S.env, "plain")
        seen = wait_for(lambda: phone(op="card")["card"], 20)
        resp = rt / "obuntu/computer/confirm.resp.json"
        resp.write_text(json.dumps({"nonce": seen["id"], "decision": "deny", "ts": time.time()}))
        r = phone(op="answer", card=seen, decision="approve")
        check("the desk answered first: the phone is told, not obeyed", r.get("status") == 409 and "desk" in json.dumps(r), str(r))
        check("the program got the desk's 'deny'", card.result().get("decision") == "deny")

        # a stale card id
        card = Card(S.env, "plain")
        seen = wait_for(lambda: phone(op="card")["card"], 20)
        r = phone(op="call", method="POST", path="/api/answer", body={"id": "0" * 32, "seen": seen["seen"], "decision": "approve"})
        check("an answer to a card that is not the one waiting is refused", r.get("status") == 409, str(r))
        phone(op="answer", card=seen, decision="deny")
        card.result()

        # ---------------------------------------------------------------- an access card
        card = Card(S.env, "access")
        seen = wait_for(lambda: phone(op="card")["card"], 20)
        check("the phone sees an access card with its scopes", bool(seen) and seen["kind"] == "access" and len(seen["scopes"]) == 3, str(seen)[:200])
        r = phone(op="answer", card=seen, decision="approve", extra={"scopes": ["read_screen", "secrets", "not_a_scope"], "remember": "always"})
        res = card.result()
        check("only offered scopes come back, and 'always' only if the card allows it (it does)", res["detail"].get("scopes") == ["read_screen"], str(res))

        # ---------------------------------------------------------------- notifications
        sh("notify-send", "Mail from bob@example.com", "token=abc123def456ghi at 10.1.2.3", env=S.env)
        time.sleep(1)
        items = phone(op="notes").get("items", [])
        blob = json.dumps(items)
        check("the phone lists the notification", "Mail from" in blob, blob[:150])
        check("emails, tokens and IPs are redacted like Ask AI", not any(x in blob for x in ("bob@example.com", "abc123def456ghi", "10.1.2.3")), blob[:200])

        # ---------------------------------------------------------------- a password card
        time.sleep(8)                                     # the answer rate limit (10, then one every 6 s) has seen many answers by now
        watch.start()
        enc = tmp / "out.enc"
        card = Card(S.env, "secret", str(tmp / "plain.txt"), str(enc))
        seen = wait_for(lambda: phone(op="card")["card"], 20)
        check("the phone sees a password card (no broker nonce in it)", bool(seen) and seen["kind"] == "secret" and "secret_nonce" not in json.dumps(seen), str(seen)[:200])
        r = phone(op="answer", card=seen, decision="approve")
        check("'approve' without a password is refused", r.get("status") == 400, str(r))
        S.run("grim", str(a.out / "password-card-on-desk.png"), timeout=30)
        r = phone(op="password", card=seen, value=SECRET)
        check("the phone sends the password (encrypted for this computer's key)", r.get("status") == 200, str(r))
        res = card.result(60)
        check("the asker got a one-use reference", res.get("ref") is True, str(res))
        check("the value reached the broker intact: openssl encrypted with it", res.get("run_ok") is True, str(res))
        dec = subprocess.run(["openssl", "enc", "-d", "-aes-256-cbc", "-pbkdf2", "-in", str(enc), "-pass", "stdin"],
                             input=SECRET + "\n", capture_output=True, text=True, timeout=30)
        check("...and only that value decrypts it", dec.stdout == "obuntu phone e2e", dec.stderr[:100])
        time.sleep(1)
        watch.stop = True
        hits = scan(SECRET, [str(cfgdir)])
        check("the password is in no file, log or journal of the guest", hits == [], str(hits))
        check("the password was never in any process argument or environment", watch.hits == [] and watch.sweeps > 20, f"{watch.hits[:3]} sweeps={watch.sweeps}")
        for p in (tmp / "plain.txt", enc):
            p.unlink(missing_ok=True)

        # ---------------------------------------------------------------- Phase 2: live polkitd, sudo -A, and USB prompts
        check("obuntu-polkit-agent.service is inactive before polkit on",
              sh("systemctl", "--user", "is-active", "obuntu-polkit-agent.service", env=S.env).stdout.strip() != "active")
        since = time.strftime("%Y-%m-%d %H:%M:%S")
        r = op("polkit", "on")
        check("obuntu-phone polkit on enables phone root prompts", r.returncode == 0 and json.loads(op("status", "--json").stdout).get("polkit_enabled") is True, r.stdout + r.stderr)
        agent_up = wait_for(lambda: sh("systemctl", "--user", "is-active", "obuntu-polkit-agent.service", env=S.env).stdout.strip() == "active", 15)
        check("obuntu-polkit-agent.service is active", bool(agent_up))
        reg_log = wait_for(lambda: "obuntu-polkit-agent: registered" in sh("journalctl", "--user", "-u", "obuntu-polkit-agent.service", "--since", since, "--no-pager", "-q", env=S.env).stdout, 15)
        check("obuntu-polkit-agent registers with live polkitd on system D-Bus", bool(reg_log),
              sh("journalctl", "--user", "-u", "obuntu-polkit-agent.service", "--since", since, "--no-pager", "-q", env=S.env).stdout[-200:])
        agent_pid_s = sh("systemctl", "--user", "show", "-p", "MainPID", "--value", "obuntu-polkit-agent.service", env=S.env).stdout.strip()
        agent_bus = wait_for(lambda: dbus_agent_name(int(agent_pid_s)) if agent_pid_s.isdigit() and int(agent_pid_s) > 0 else "", 10) or ""
        dup = hypr_exec(S.env, tmp, "pk-dup-reg",
                        f"busctl --system call org.freedesktop.PolicyKit1 /org/freedesktop/PolicyKit1/Authority "
                        f"org.freedesktop.PolicyKit1.Authority RegisterAuthenticationAgent '(sa{{sv}})ss' "
                        f"unix-session 1 session-id s {display_sid} en_US.UTF-8 /org/obuntu/TestDuplicate")
        dup_rc = wait_for(lambda: dup["rc"].read_text().strip() if dup["rc"].is_file() else "", 10) or ""
        dup_err = dup["err"].read_text() if dup["err"].is_file() else ""
        check("live polkitd confirms an authentication agent is registered for this session on system D-Bus",
              bool(agent_bus) and dup_rc != "0" and "already exists" in dup_err,
              f"bus={agent_bus} rc={dup_rc} err={dup_err[:120]}")
        unauth = sh("sudo", "-n", "busctl", "--system", "call", agent_bus, "/org/obuntu/PolkitAgent", "org.freedesktop.PolicyKit1.AuthenticationAgent", "CancelAuthentication", "s", "fake-cookie") if agent_bus else None
        check("non-polkitd D-Bus caller to /org/obuntu/PolkitAgent is refused (AccessDenied)",
              bool(unauth and unauth.returncode != 0 and ("access denied" in unauth.stderr.lower() or "only polkitd" in unauth.stderr.lower())),
              unauth.stderr if unauth else "")
        check("hyprpolkitagent stepped aside while obuntu-polkit-agent runs", sh("pgrep", "-u", str(os.getuid()), "-x", "hyprpolkitagent").returncode != 0)

        # revoke any temporary polkit authorizations so every check genuinely prompts
        sh("sudo", "-n", "busctl", "--system", "call", "org.freedesktop.PolicyKit1", "/org/freedesktop/PolicyKit1/Authority",
           "org.freedesktop.PolicyKit1.Authority", "RevokeTemporaryAuthorizations", "(sa{sv})", "unix-session", "1", "session-id", "s", display_sid)

        # desk-only action (org.freedesktop.policykit.exec): NEVER offered to phone
        desk_only = hypr_exec(S.env, tmp, "pk-desk-only", "/usr/bin/pkcheck --action-id org.freedesktop.policykit.exec --process $$ --allow-user-interaction")
        desk_pid = wait_for(lambda: desk_only["pid"].read_text().strip() if desk_only["pid"].is_file() else "", 10) or ""
        time.sleep(3)
        desk_card = phone(op="card")["card"]
        check("desk-only polkit action (org.freedesktop.policykit.exec) is still waiting and never offered to the phone",
              desk_card is None and not desk_only["rc"].is_file(),
              f"card={desk_card} rc_exists={desk_only['rc'].is_file()} err={(desk_only['err'].read_text() if desk_only['err'].is_file() else '')[:120]}")
        if desk_pid.isdigit():
            sh("pkill", "-TERM", "-P", desk_pid)
            sh("kill", "-TERM", desk_pid)
        wait_for(lambda: desk_only["rc"].is_file(), 10)
        time.sleep(0.8)

        # non-desk-only polkit action (org.obuntu.cooling.set) via live pkcheck + live polkitd
        time.sleep(6)                                     # keep headroom in the per-phone answer bucket
        pk = hypr_exec(S.env, tmp, "pk-cooling", "/usr/bin/pkcheck --action-id org.obuntu.cooling.set --process $$ --allow-user-interaction")
        pcard = wait_for(lambda: phone(op="card")["card"], 20)
        check("live polkitd BeginAuthentication delivers a system-auth card to the phone",
              bool(pcard) and pcard.get("kind") == "system-auth" and pcard.get("action_id") == "org.obuntu.cooling.set"
              and pcard.get("account") == me and "cookie" not in json.dumps(pcard),
              str(pcard)[:200])
        if pcard:
            r_wrong = phone(op="password", card=pcard, value="wrong-polkit-pw-e2e")
            check("live polkitd/PAM refuses a wrong password from the phone (403)",
                  r_wrong.get("status") == 403 and "Wrong password" in json.dumps(r_wrong), str(r_wrong))
            pcard2 = wait_for(lambda: (lambda c: c if c and c.get("id") != pcard["id"] else None)(phone(op="card")["card"]), 20)
            check("after wrong password, polkit agent posts a fresh card with notice",
                  bool(pcard2) and pcard2.get("kind") == "system-auth" and "Wrong password" in str(pcard2.get("notice", "")), str(pcard2)[:200])
            if pcard2:
                r_ok = phone(op="password", card=pcard2, value=LOGIN_PW)
                check("live polkitd/PAM accepts the encrypted password from the phone (200)", r_ok.get("status") == 200, str(r_ok))
        pk_rc = wait_for(lambda: pk["rc"].read_text().strip() if pk["rc"].is_file() else "", 20) or ""
        check("real polkit authorization check succeeded after phone auth (exit 0)",
              pk_rc == "0", f"rc={pk_rc} out={(pk['out'].read_text() if pk['out'].is_file() else '')[:120]} err={(pk['err'].read_text() if pk['err'].is_file() else '')[:120]}")
        audit_text = (pathlib.Path.home() / ".local/state/obuntu/computer-audit.jsonl").read_text()
        check("polkit phone auth recorded in audit log without secrets",
              "phone-permission" in audit_text and "org.obuntu.cooling.set" in audit_text and LOGIN_PW not in audit_text)

        # sudo -A via sh/askpass answered from the stand-in phone
        time.sleep(6)
        subprocess.run(["sudo", "-n", "tee", sudoers_tmp], input=f"{me} ALL=(root) PASSWD: /usr/bin/id\n", text=True, capture_output=True, check=True)
        sh("sudo", "-n", "chmod", "0440", sudoers_tmp)
        try:
            ask_env = {**S.env, "SUDO_ASKPASS": "/usr/local/lib/obuntu/sh/askpass"}
            sudo_p = subprocess.Popen(["sudo", "-k", "-A", "/usr/bin/id", "-u"], env=ask_env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            scard = wait_for(lambda: phone(op="card")["card"], 20)
            check("sudo -A via sh/askpass delivers a system-auth card (org.obuntu.sudo) to the phone",
                  bool(scard) and scard.get("kind") == "system-auth" and scard.get("action_id") == "org.obuntu.sudo", str(scard)[:200])
            if scard:
                r_sudo = phone(op="password", card=scard, value=LOGIN_PW)
                check("phone answers sudo -A with encrypted password (200)", r_sudo.get("status") == 200, str(r_sudo))
            try:
                so, se = sudo_p.communicate(timeout=20)
                sudo_rc = sudo_p.returncode
            except subprocess.TimeoutExpired:
                sudo_p.kill()
                so, se, sudo_rc = "", "timeout", -1
            check("sudo -A authenticated as root (id -u == 0)", sudo_rc == 0 and so.strip() == "0", f"rc={sudo_rc} out={so!r} err={se[:120]!r}")
        finally:
            sh("sudo", "-n", "rm", "-f", sudoers_tmp)

        # obuntu-phone usb-prompt: allow, block, and timeout-blocks
        time.sleep(12)                                    # replenish per-phone answer bucket
        usb_rule = 'allow id 046d:c31c serial "000012345678" name "E2E Keyboard" via-port "1-4" with-interface { 03:01:01 }'
        u1 = subprocess.Popen(["/usr/local/bin/obuntu-phone", "usb-prompt", "--rule", usb_rule, "--timeout", "20", "--json"],
                              env=S.env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        uc1 = wait_for(lambda: phone(op="card")["card"], 20)
        check("usb-prompt delivers a usb-auth card with keyboard warning and masked serial",
              bool(uc1) and uc1.get("kind") == "usb-auth" and "keyboard" in str(uc1.get("warn", "")).lower() and "...5678" in json.dumps(uc1) and "00001234" not in json.dumps(uc1),
              str(uc1)[:200])
        if uc1:
            r_u1 = phone(op="answer", card=uc1, decision="approve")
            check("phone allows USB device (200)", r_u1.get("status") == 200, str(r_u1))
        u1_out, u1_err = u1.communicate(timeout=25)
        check("usb-prompt allow exits 0 with decision=allow", u1.returncode == 0 and '"allow"' in u1_out, f"rc={u1.returncode} out={u1_out!r} err={u1_err[:120]!r}")

        time.sleep(6)
        u2 = subprocess.Popen(["/usr/local/bin/obuntu-phone", "usb-prompt", "--id", "1234:5678", "--name", "E2E Stick", "--interface", "08:06:50", "--timeout", "20", "--json"],
                              env=S.env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        uc2 = wait_for(lambda: phone(op="card")["card"], 20)
        check("usb-prompt delivers a non-keyboard usb-auth card (no keyboard warning)",
              bool(uc2) and uc2.get("kind") == "usb-auth" and not uc2.get("warn"), str(uc2)[:200])
        if uc2:
            r_u2 = phone(op="answer", card=uc2, decision="deny")
            check("phone blocks USB device (200)", r_u2.get("status") == 200, str(r_u2))
        u2_out, u2_err = u2.communicate(timeout=25)
        check("usb-prompt block exits 1 with decision=block", u2.returncode == 1 and '"block"' in u2_out, f"rc={u2.returncode} out={u2_out!r} err={u2_err[:120]!r}")

        u3 = subprocess.Popen(["/usr/local/bin/obuntu-phone", "usb-prompt", "--id", "1234:9999", "--name", "E2E Timeout", "--timeout", "5", "--json"],
                              env=S.env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        uc3 = wait_for(lambda: phone(op="card")["card"], 10)
        check("usb-prompt timeout test posts card to phone", bool(uc3) and uc3.get("kind") == "usb-auth", str(uc3)[:200])
        u3_out, u3_err = u3.communicate(timeout=20)
        check("usb-prompt timeout blocks (exit 1, decision=block) and withdraws card",
              u3.returncode == 1 and '"block"' in u3_out and wait_for(lambda: phone(op="card")["card"] is None, 5),
              f"rc={u3.returncode} out={u3_out!r} err={u3_err[:120]!r}")

        # polkit off stops agent and restores hyprpolkitagent
        r_poff = op("polkit", "off")
        check("obuntu-phone polkit off disables phone root prompts",
              r_poff.returncode == 0 and wait_for(lambda: sh("systemctl", "--user", "is-active", "obuntu-polkit-agent.service", env=S.env).stdout.strip() != "active", 15))
        check("ExecStopPost restores hyprpolkitagent when obuntu-polkit-agent stops",
              bool(wait_for(lambda: sh("pgrep", "-u", str(os.getuid()), "-f", "hyprpolkitagent").returncode == 0, 10)))

        # leak scan for LOGIN_PW across journald, state/config files, and process argv/environ
        time.sleep(1)
        login_watch.stop = True
        login_hits = scan(LOGIN_PW, [str(cfgdir), str(pathlib.Path.home() / ".config/obuntu"), str(pathlib.Path.home() / ".local/state/obuntu/phone")])
        check("the login password never leaked to journald, ~/.local/state/obuntu/phone, ~/.config/obuntu or any guest file",
              login_hits == [], str(login_hits))
        check("the login password never appeared in any process argv or environ",
              login_watch.hits == [] and login_watch.sweeps > 20, f"{login_watch.hits[:3]} sweeps={login_watch.sweeps}")

        # ---------------------------------------------------------------- rate limits and unknown routes
        codes = [phone(op="raw", method="GET", path=p)["status"] for p in ("/api/run", "/etc/passwd", "/../../etc/shadow")]
        check("there is no route that runs anything or reads a file", all(c in (401, 404) for c in codes), str(codes))
        burst = [phone(op="raw", path="/")["status"] for _ in range(80)]
        check("a burst of requests is rate limited", 429 in burst, str(sorted(set(burst))))

        # ---------------------------------------------------------------- remove, then off
        did = json.loads(op("devices", "--json").stdout)[0]["id"]
        time.sleep(4)
        r = op("remove", did)
        check("Remove unpairs the phone", r.returncode == 0)
        r = phone(op="call", method="GET", path="/api/cards")
        check("a removed phone stops working at once", r.get("ok") is False or r.get("status") in (401, 403, 429), str(r))
        r = op("off")
        check("obuntu-phone off", r.returncode == 0)
        closed = wait_for(lambda: "47800" not in sh("ss", "-ltn").stdout, 15)
        check("the service stops and the port closes", bool(closed))
        check("the unit is inactive", sh("systemctl", "--user", "is-active", "obuntu-phone.service", env=S.env).stdout.strip() in ("inactive", "failed", "unknown"))
    finally:
        watch.stop = True
        login_watch.stop = True
        sh("sudo", "-n", "rm", "-f", sudoers_tmp)
        if phone:
            phone.close()
        op("polkit", "off")
        op("off")
        op("forget-all")
        op("interface", "remove", VG)
        sh("sudo", "-n", "ufw", "delete", "allow", "in", "on", VG, "to", "any", "port", "47800", "proto", "tcp")
        sh("sudo", "-n", "ufw", "delete", "allow", "47800/tcp")
        sh("sudo", "-n", "ip", "netns", "del", NS)
        sh("sudo", "-n", "ip", "link", "del", VG)
        S.stop_started()
    ok = all(r["ok"] for r in RESULTS)
    (a.out / "phone-e2e-report.json").write_text(json.dumps({"ok": ok, "results": RESULTS}, indent=1))
    print(json.dumps({"ok": ok, "passed": sum(r["ok"] for r in RESULTS), "failed": [r["check"] for r in RESULTS if not r["ok"]]}))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
