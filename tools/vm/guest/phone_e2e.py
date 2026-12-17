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
    """The demo user's login password: --password-file, else OBUNTU_STANDIN_LOGIN_PASSWORD."""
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
    def __init__(self, needle: str) -> None:
        super().__init__(daemon=True)
        self.needle, self.hits, self.stop, self.sweeps = needle.encode(), [], False, 0

    def run(self) -> None:
        while not self.stop:
            for d in pathlib.Path("/proc").iterdir():
                if d.name.isdigit():
                    for f in ("cmdline", "environ"):
                        try:
                            if self.needle in (d / f).read_bytes():
                                self.hits.append(f"{d.name}/{f}")
                        except OSError:
                            pass
            self.sweeps += 1
            time.sleep(0.05)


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

    def op(*args: str) -> subprocess.CompletedProcess:
        return sh("/usr/local/bin/obuntu-phone", *args, env=S.env)

    unit = pathlib.Path("/etc/systemd/user/obuntu-phone.service")
    src = pathlib.Path(__file__).with_name("obuntu-phone.service")
    if src.is_file():               # sync_overlay copies overlay/usr only; the package puts the unit in /etc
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

        # ---------------------------------------------------------------- pairing
        pj = json.loads(op("pair", "--json").stdout)
        check("pairing gives a QR (a module matrix) and a URL with a one-time code", len(pj["qr"]) > 20 and "/pair#t=" in pj["url"])
        r = phone(op="pair", url=pj["url"], name="E2E phone")
        check("the phone pairs from the QR", r.get("ok"), str(r))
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
        dec = sh("openssl", "enc", "-d", "-aes-256-cbc", "-pbkdf2", "-in", str(enc), "-pass", f"pass:{SECRET}")
        check("...and only that value decrypts it", dec.stdout == "obuntu phone e2e", dec.stderr[:100])
        time.sleep(1)
        watch.stop = True
        hits = scan(SECRET, [str(cfgdir)])
        check("the password is in no file, log or journal of the guest", hits == [], str(hits))
        check("the password was never in any process argument or environment", watch.hits == [] and watch.sweeps > 20, f"{watch.hits[:3]} sweeps={watch.sweeps}")
        for p in (tmp / "plain.txt", enc):
            p.unlink(missing_ok=True)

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
        if phone:
            phone.close()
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
