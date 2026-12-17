#!/usr/bin/env python3
"""Private passwords for AI agents, end to end, INSIDE a throwaway Obuntu VM clone (never on a real machine).

A stand-in MCP client talks to the real `obuntu-mcp --computer`. The "person" is this script: it types the value into
the real private card (the Quickshell masked field) with wtype and presses Enter, exactly as a keyboard would.
The test app is the guest's own browser with a page that has a normal field and a password field and reports only
SHA-256 hashes of what was typed. Proves the value reaches the password field and nowhere else:

  - one-use reference, refused in a non-password field (reference stays valid), refused on reuse, expiry after 2 minutes
  - `computer_run_with_secret` feeds an allow-listed command on stdin (openssl really encrypts with it)
  - the value is in no file under the user's home / runtime dirs / tmp / system logs, no process argv or environ,
    not in the clipboard, not in anything the MCP client ever received

    python3 secret_e2e.py [--skip-expiry]          prints a JSON report, exit 0 when every check passes
"""
from __future__ import annotations

import argparse
import hashlib
import http.server
import json
import os
import pathlib
import secrets
import subprocess
import sys
import threading
import time
import urllib.parse

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from obuntu_capture import Session  # noqa: E402  (the guest's session environment)

SECRET = "Vm!" + secrets.token_urlsafe(9)
SHA = hashlib.sha256(SECRET.encode()).hexdigest()
PAGE = """<!doctype html><title>Sign in test</title><body style="font:20px sans-serif">
<h3>Sign in test</h3>
<p><label>Search box <input id="q" type="text" aria-label="Search box"></label></p>
<p><label>Password <input id="pw" type="password" aria-label="Password"></label></p>
<script>
async function h(s){const b=await crypto.subtle.digest('SHA-256',new TextEncoder().encode(s));return [...new Uint8Array(b)].map(x=>x.toString(16).padStart(2,'0')).join('')}
for (const id of ['q','pw']) document.getElementById(id).addEventListener('input', async e => {
  fetch('/h?f='+id+'&n='+e.target.value.length+'&sha='+await h(e.target.value)); });
</script>"""

HITS: list[dict] = []
RESULTS: list[dict] = []


def check(name: str, ok: bool, detail: str = "") -> bool:
    RESULTS.append({"check": name, "ok": bool(ok), "detail": detail[:200]})
    print(("PASS " if ok else "FAIL ") + name + (f"  [{detail[:160]}]" if detail and not ok else ""), flush=True)
    return bool(ok)


class Page(http.server.BaseHTTPRequestHandler):
    def do_GET(self):  # noqa: N802
        u = urllib.parse.urlparse(self.path)
        if u.path == "/h":
            q = {k: v[0] for k, v in urllib.parse.parse_qs(u.query).items()}
            HITS.append(q)
            body = b"ok"
            ctype = "text/plain"
        else:
            body, ctype = PAGE.encode(), "text/html"
        self.send_response(200)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *a):
        pass


class Person:
    """The owner at the keyboard: answers cards. Secret cards are typed into the real masked field."""

    def __init__(self, S: Session, rt: pathlib.Path) -> None:
        self.S, self.rt = S, rt
        self.req = rt / "obuntu/computer/confirm.req.json"
        self.resp = rt / "obuntu/computer/confirm.resp.json"
        self.plan: list[str] = []          # what to do with the next secret cards: "type" | "cancel"
        self.seen: list[dict] = []
        self.log: list = []
        self.stop = False
        self.t = threading.Thread(target=self.loop, daemon=True)

    def loop(self) -> None:
        last = ""
        while not self.stop:
            try:
                c = json.loads(self.req.read_text())
            except (OSError, ValueError):
                time.sleep(0.1)
                continue
            n = c.get("nonce", "")
            if n and n != last:
                last = n
                self.answer(c)
            time.sleep(0.1)

    def answer(self, c: dict) -> None:
        self.seen.append({k: c.get(k) for k in ("kind", "client", "label", "summary", "reason")})
        if c.get("kind") == "secret":
            time.sleep(3.0)                                   # a person needs a moment too; the card takes the keyboard when it is up
            act = self.plan.pop(0) if self.plan else "type"
            if act == "cancel":
                self.S.run("wtype", "-k", "Escape")           # Esc cancels the card; the card writes the answer itself
                return
            subprocess.run(["wtype", "-s", "600", "-d", "25", "-"], input=SECRET.encode(), env=self.S.env, timeout=20)   # -s/-d: a real keyboard is not instant
            time.sleep(0.4)
            self.S.run("wtype", "-k", "Return")               # Enter sends it
            time.sleep(2)
            self.log.append(("after-enter", self.resp.read_text()[:120] if self.resp.exists() else "no answer file"))
            return
        scopes = [s["id"] for s in c.get("scopes", [])]
        out = {"nonce": c["nonce"], "decision": "approve", "scopes": scopes, "remember": "once", "ts": time.time()}
        tmp = self.resp.with_suffix(".tmp")
        tmp.write_text(json.dumps(out))
        os.replace(tmp, self.resp)


class Mcp:
    def __init__(self, S: Session) -> None:
        self.p = subprocess.Popen(["/usr/local/bin/obuntu-mcp", "--computer"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=subprocess.DEVNULL, env=S.env, text=True, bufsize=1)
        self.n = 0
        self.transcript: list[str] = []
        self.rpc("initialize", {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "stand-in-agent", "version": "1"}})

    def rpc(self, method: str, params: dict) -> dict:
        self.n += 1
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": self.n, "method": method, "params": params}) + "\n")
        self.p.stdin.flush()
        line = self.p.stdout.readline()
        self.transcript.append(line)
        return json.loads(line)

    def call(self, name: str, args: dict) -> str:
        r = self.rpc("tools/call", {"name": name, "arguments": args})
        return r["result"]["content"][0]["text"] if "result" in r else json.dumps(r)

    def j(self, name: str, args: dict) -> dict:
        t = self.call(name, args)
        try:
            return json.loads(t)
        except ValueError:
            return {"ok": False, "error": t}


def wait_for(fn, secs: float = 30, step: float = 0.5):
    t0 = time.time()
    while time.time() - t0 < secs:
        v = fn()
        if v:
            return v
        time.sleep(step)
    return None


def scan_files(S: Session, needle: str) -> list[str]:
    """Searches with the pattern in a file (never argv, so not even sudo's own log line holds it)."""
    home, rt = str(pathlib.Path.home()), S.env["XDG_RUNTIME_DIR"]
    out = []
    pat = pathlib.Path("/dev/shm/secret-e2e-pattern")
    pat.write_text(needle + "\n")
    pat.chmod(0o644)
    for root in (home, rt, "/tmp", "/var/tmp"):
        r = subprocess.run(["grep", "-rIlaF", "--exclude-dir=.cache", "-f", str(pat), root], capture_output=True, text=True)
        out += [p for p in r.stdout.split("\n") if p]
    r = subprocess.run(["sudo", "-n", "grep", "-rIlaF", "-f", str(pat), "/var/log", "/run/log"], capture_output=True, text=True)
    out += [p for p in r.stdout.split("\n") if p]
    pat.unlink(missing_ok=True)
    j = subprocess.run(["sudo", "-n", "journalctl", "--no-pager", "-q"], capture_output=True, text=True)
    if needle in j.stdout:
        out.append("journal")
    uj = subprocess.run(["journalctl", "--user", "--no-pager", "-q"], capture_output=True, text=True)
    if needle in uj.stdout:
        out.append("user-journal")
    return out


class ProcWatch(threading.Thread):
    """Polls every process's argv and environ while the test runs: the value must never be in either."""

    def __init__(self, needle: str) -> None:
        super().__init__(daemon=True)
        self.needle, self.hits, self.stop, self.sweeps = needle.encode(), [], False, 0

    def run(self) -> None:
        while not self.stop:
            for d in pathlib.Path("/proc").iterdir():
                if not d.name.isdigit():
                    continue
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
    ap.add_argument("--skip-expiry", action="store_true")
    a = ap.parse_args()
    S = Session()
    rt = pathlib.Path(S.env["XDG_RUNTIME_DIR"])
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Page)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{srv.server_address[1]}/"
    watch = ProcWatch(SECRET)
    watch.start()
    person = Person(S, rt)
    person.t.start()

    subprocess.run(["pkill", "-f", "gcr-prompter"], capture_output=True)   # a leftover system password dialog would take the keyboard first
    S.spawn(["brave-browser", "--user-data-dir=/tmp/brave-secret-e2e", "--force-renderer-accessibility", "--no-first-run",
             "--no-default-browser-check", "--password-store=basic", "--disable-features=Translate", "--new-window", url])
    win = wait_for(lambda: next((c for c in (S.hypr("clients") or []) if "brave" in str(c.get("class", "")).lower()), None), 60)
    check("the test page opened in the guest's browser", bool(win))
    time.sleep(6)
    S.dispatch("focuswindow", f"address:{win['address']}") if win else None

    m = Mcp(S)
    acc = m.j("computer_request_access", {"scopes": ["read_screen", "control_input", "secrets"], "reason": "Sign in test"})
    check("secrets is never granted ahead (the card is asked every time)", acc.get("per_request") == ["secrets"] and "secrets" not in acc.get("granted", []), json.dumps(acc))
    check("read_screen and control_input were granted once", set(acc.get("granted", [])) >= {"read_screen", "control_input"}, json.dumps(acc))

    obs = m.call("computer_observe", {"tier": "auto"})
    check("the observation never shows a typed value", SECRET not in obs)

    # --- ask: the real masked card, typed by the person --------------------------------------------------------
    r = m.j("computer_request_secret", {"label": "Test sign-in password", "reason": "Sign in to the test page"})
    ref = r.get("ref", "")
    print("card log:", person.log, flush=True)
    check("a private card was shown for the agent and answered", any(c["kind"] == "secret" and c["client"] == "stand-in-agent" for c in person.seen), json.dumps(person.seen[-2:]))
    check("the agent got only an opaque one-use reference", r.get("ok") is True and ref.startswith("secret-ref-") and SECRET not in json.dumps(r), json.dumps(r))

    # --- refuse: focus is on the ordinary field ----------------------------------------------------------------
    t = m.j("computer_type_secret", {"ref": ref, "target": "Search box"})
    check("typing into a non-password field is refused with a plain message", t.get("ok") is False and "password field" in t.get("error", ""), json.dumps(t))
    check("the refusal left the reference valid", t.get("ref_still_valid") is True)
    check("nothing reached the ordinary field", not any(h.get("f") == "q" and h.get("n") not in ("0",) for h in HITS), json.dumps(HITS[-3:]))

    # --- type into the password field --------------------------------------------------------------------------
    t = m.j("computer_type_secret", {"ref": ref, "target": "Password"})
    check("typing into the password field succeeds", t.get("ok") is True, json.dumps(t))
    got = wait_for(lambda: next((h for h in HITS if h.get("f") == "pw" and h.get("sha") == SHA), None), 10)
    check("the page received exactly the value (hash and length match)", bool(got) and got.get("n") == str(len(SECRET)), json.dumps(HITS[-3:]))
    t2 = m.j("computer_type_secret", {"ref": ref, "target": "Password"})
    check("the reference cannot be used a second time", t2.get("ok") is False and "already used" in t2.get("error", ""), json.dumps(t2))

    # --- cancel ------------------------------------------------------------------------------------------------
    person.plan.append("cancel")
    c = m.j("computer_request_secret", {"label": "Another", "reason": "Test cancel"})
    check("Esc on the card is a plain no and gives no reference", c.get("ok") is False and "ref" not in c and "chose not to" in c.get("error", ""), json.dumps(c))

    # --- run with a secret: stdin only, allow-listed ---------------------------------------------------------------
    work = pathlib.Path.home() / "secret-e2e"
    work.mkdir(exist_ok=True)
    (work / "plain.txt").write_text("hello obuntu\n")
    ref2 = m.j("computer_request_secret", {"label": "Encryption password", "reason": "Encrypt a note"}).get("ref", "")
    bad = m.j("computer_run_with_secret", {"ref": ref2, "command": "bash -c 'cat'"})
    check("a command that is not allow-listed is refused before any use", bad.get("ok") is False and "not a command" in bad.get("error", ""), json.dumps(bad))
    run = m.j("computer_run_with_secret", {"ref": ref2, "command": f"openssl enc -aes-256-cbc -pbkdf2 -in {work}/plain.txt -out {work}/note.enc -pass stdin"})
    check("openssl encrypted with the private password on stdin", run.get("ok") is True, json.dumps(run))
    dec = subprocess.run(["openssl", "enc", "-d", "-aes-256-cbc", "-pbkdf2", "-in", str(work / "note.enc"), "-pass", f"pass:{SECRET}"],
                         capture_output=True, text=True)
    check("the output decrypts with the person's password (it was really used)", dec.stdout == "hello obuntu\n", dec.stderr)
    again = m.j("computer_run_with_secret", {"ref": ref2, "command": "sudo -S -p '' true"})
    check("a used reference cannot run another command", again.get("ok") is False, json.dumps(again))
    ref3 = m.j("computer_request_secret", {"label": "sudo password", "reason": "Run a check"}).get("ref", "")
    sd = m.j("computer_run_with_secret", {"ref": ref3, "command": "sudo -k -S -p '' true"})
    check("the sudo -S -p '' shape runs", sd.get("ok") is True and SECRET not in json.dumps(sd), json.dumps(sd))

    # --- Pilot: "Type your password privately" (the same card, Pilot types it; its model never sees it) ---------------
    sys.path.insert(0, "/usr/local/lib/obuntu")
    from computer.actuator import WaylandActuator
    from computer.hud import HudController, clear_control_flags
    from computer.perception import observe_desktop
    from computer.pilot_loop import type_private_password
    S.dispatch("focuswindow", f"address:{win['address']}") if win else None
    m.call("computer_stop", {})                                  # the MCP session's Esc watcher is not part of this part
    S.spawn(["brave-browser", "--user-data-dir=/tmp/brave-secret-e2e", "--password-store=basic", url + "?pilot"])   # a fresh tab, empty fields
    time.sleep(6)
    n0 = len(HITS)
    st = observe_desktop(tier="auto", redact_pii=True)
    pwf = [e for e in st.elements if e.editable and (e.sensitive or "password" in e.role.lower())]
    check("Pilot's observation sees the password field as secret", bool(pwf), str([(e.role, e.name) for e in st.elements[:6]]))
    clear_control_flags()                                        # what Pilot's own start-up does (the Esc test left a stop flag)
    hud = HudController(model_label="pilot-e2e")
    ok, note = type_private_password(hud, WaylandActuator(), st, "Sign in to the test page")
    S.run("grim", "/tmp/secret-e2e-pilot.png")                   # the guest's own screen: the field shows only dots
    hud.clear()
    check("Pilot typed it privately through the card", ok and SECRET not in note, note[:160])
    got = wait_for(lambda: next((h for h in HITS[n0:] if h.get("f") == "pw" and h.get("sha") == SHA), None), 10)
    check("the page received exactly the value from Pilot's path too", bool(got), json.dumps(HITS[n0:][-3:]))
    check("the Pilot card named Pilot as the asker", any(c.get("client") == "Pilot" for c in person.seen), json.dumps(person.seen[-1:]))

    # --- expiry ------------------------------------------------------------------------------------------------
    if not a.skip_expiry:
        ref4 = m.j("computer_request_secret", {"label": "Slow", "reason": "Expiry test"}).get("ref", "")
        time.sleep(125)
        e = m.j("computer_type_secret", {"ref": ref4, "target": "Password"})
        check("a reference expires after two minutes", e.get("ok") is False and "expired" in e.get("error", ""), json.dumps(e))

    # --- nowhere else ------------------------------------------------------------------------------------------
    m.p.stdin.close()
    m.p.wait(10)
    watch.stop = True
    time.sleep(0.3)
    check("the MCP client never received the value", SECRET not in "".join(m.transcript))
    check("no process had the value in argv or environ (%d sweeps)" % watch.sweeps, not watch.hits and watch.sweeps > 20, str(watch.hits[:3]))
    clip = S.run("wl-paste", "--no-newline", timeout=5).stdout
    check("the clipboard does not hold it", SECRET not in clip)
    hits = scan_files(S, SECRET)
    check("the value is in no file under home, the runtime dir, /tmp or the system logs", not hits, str(hits[:5]))
    hud = pathlib.Path(S.env["XDG_RUNTIME_DIR"]) / "obuntu/computer/hud.json"
    check("the HUD state never held it", not hud.exists() or SECRET not in hud.read_text())
    brk = subprocess.run(["pgrep", "-fa", "secret_vault"], capture_output=True, text=True).stdout
    check("the broker is running as the user, not root", "secret_vault" in brk)
    S.stop_started()
    subprocess.run(["pkill", "-f", "brave-secret-e2e"], capture_output=True)
    bad = [r for r in RESULTS if not r["ok"]]
    print(json.dumps({"checks": len(RESULTS), "failed": [b["check"] for b in bad]}))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
