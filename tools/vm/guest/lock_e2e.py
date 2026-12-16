#!/usr/bin/env python3
"""The lock screen always gets the keyboard, and AI control pauses behind it. INSIDE a throwaway Obuntu VM clone.

Reproduces the report (the idle lock came up while the Super+Space launcher layer and an approval card were open, and
the owner's typing never reached the password box), then proves the fix with the real hyprlock, the real Hyprland, the
real shell and real keys (wtype):

  A  open the launcher + an approval card, lock (loginctl lock-session), type the demo user's password with real keys
     -> hyprlock goes away (it unlocked); nothing of Obuntu's holds the keyboard afterwards
  B  an AI agent (the real obuntu-mcp, stdio) is mid-session: lock -> its type/key calls answer "PAUSED: screen locked", NOTHING
     reaches wtype while locked (wtype is wrapped and logged), the pill (hud.json) says "Paused: screen locked";
     `obuntu-computer type` refuses too; owner unlocks -> the same calls work again
  D  the report's shape: a keyboard layer (launcher, approval card) appears while the screen is already locked, or the
     screensaver is up when the lock arrives -> the typed password must still unlock
  E  the likely cause: an AI agent keeps acting while the screen is locked and its keys fill the lock screen's password box
  C  the optional "don't lock while an AI agent is working" (off by default): idle-lock waits only when on, the agent
     is working and the lid is open; locks at once otherwise

  python3 lock_e2e.py --password-file /tmp/pwfile --out shots [--label before|after]       exit 0 when every check passes
The password file is the throwaway demo account's (never a real account); it is deleted by the runner.
"""
from __future__ import annotations

import argparse
import json
import os
import pathlib
import subprocess
import sys
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from obuntu_capture import Session  # noqa: E402  (the guest's session environment)

RESULTS: list[dict] = []


def check(name: str, ok: bool, detail: str = "") -> bool:
    RESULTS.append({"check": name, "ok": bool(ok), "detail": str(detail)[:300]})
    print(("PASS " if ok else "FAIL ") + name + (f"  [{str(detail)[:200]}]" if detail and not ok else ""), flush=True)
    return bool(ok)


class Rig:
    def __init__(self, out: pathlib.Path, password: str) -> None:
        self.S = Session()
        self.out = out
        out.mkdir(parents=True, exist_ok=True)
        self.pw = password
        self.rt = pathlib.Path(self.S.env["XDG_RUNTIME_DIR"])
        self.hud = self.rt / "obuntu/computer/hud.json"
        self.sleeper = subprocess.Popen(["sleep", "3000"])          # the "requester" of the approval card
        # hypridle reads its config once: restart it so the overlay's current hypridle.conf is the one in force
        self.S.run("pkill", "-x", "hypridle")
        time.sleep(0.5)
        self.S.dispatch("exec", "hypridle")
        time.sleep(2.0)

    # --- helpers
    def shot(self, name: str) -> None:
        self.S.run("grim", str(self.out / f"{name}.png"), timeout=30)

    def sh(self, cmd: str, timeout: float = 20) -> str:
        r = self.S.run("sh", "-c", cmd, timeout=timeout)
        return (r.stdout or "") + (r.stderr or "")

    def ipc(self, *a: str) -> str:
        r = self.S.run("qs", "-p", self.S.qs, "ipc", "call", *a, timeout=10)
        return r.stdout.strip().strip('"')

    def layers(self) -> list[dict]:
        d = self.S.hypr("layers") or {}
        out = []
        for mon in d.values():
            for lv in (mon.get("levels") or {}).values():
                out += lv
        return out

    def layer_names(self) -> list[str]:
        return [str(l.get("namespace", "")) for l in self.layers()]

    def locked(self) -> bool:
        return self.S.run("pgrep", "-x", "hyprlock").returncode == 0

    def wait(self, cond, secs: float = 20, step: float = 0.3) -> bool:
        end = time.time() + secs
        while time.time() < end:
            if cond():
                return True
            time.sleep(step)
        return cond()

    def card(self, nonce: str = "lk1") -> None:
        """An approval card (what an AI agent's risky click shows), alive as long as the sleeper runs."""
        self.hud.parent.mkdir(parents=True, exist_ok=True)
        now = int(time.time())
        self.hud.write_text(json.dumps({"active": True, "status": "confirm", "owner": "mcp", "owner_label": "Test agent",
                                        "pid": self.sleeper.pid, "ts": now, "step": 0, "max_steps": 0,
                                        "confirm": {"nonce": nonce, "summary": "MCP click: Send", "reason": "Irreversible or sensitive button",
                                                    "pid": self.sleeper.pid, "deadline": now + 3000}}))

    def clear_card(self) -> None:
        self.hud.unlink(missing_ok=True)

    def type_password(self) -> None:
        self.S.run("wtype", self.pw)
        time.sleep(0.4)
        self.S.run("wtype", "-k", "Return")

    def session(self) -> str:
        """The logind session on the seat: the one hypridle listens to (greetd's autologin)."""
        for line in self.sh("loginctl list-sessions --no-legend").splitlines():
            f = line.split()
            if len(f) >= 4 and f[3].startswith("seat"):
                return f[0]
        return "1"

    def lock(self) -> bool:
        self.S.run("loginctl", "lock-session", self.session())      # the graphical session (this ssh login has its own)
        return self.wait(self.locked, 15)

    def unlock_with_password(self, secs: float = 25) -> bool:
        time.sleep(1.0)
        self.type_password()
        return self.wait(lambda: not self.locked(), secs)

    def force_unlock(self) -> None:
        if self.locked():
            self.S.run("loginctl", "unlock-session", self.session())
            if not self.wait(lambda: not self.locked(), 5):
                self.S.run("sh", "-c", "pkill -USR1 -x hyprlock")        # hyprlock's own "unlock now" signal (guest only)
                self.wait(lambda: not self.locked(), 5)

    def holds_keyboard(self) -> list[str]:
        """Obuntu layer surfaces that ask for the keyboard right now (hyprctl layers has no field for it: use the shell's own answer)."""
        return [n for n in self.layer_names() if n.startswith("obuntu-") and n in ("obuntu-launcher", "obuntu-form", "obuntu-share-picker", "obuntu-screensaver")]


def part_a(r: Rig, label: str) -> None:
    print(f"--- A: launcher + approval card, then the lock screen ({label})", flush=True)
    r.force_unlock()
    r.ipc("launcher", "close")
    r.clear_card()
    time.sleep(1)
    r.ipc("launcher", "open", "root")
    r.card()
    time.sleep(2.0)
    names = r.layer_names()
    check("the launcher layer is up before the lock", "obuntu-launcher" in names, names)
    check("the approval card layer is up before the lock", "obuntu-computer-hud" in names, names)
    r.shot(f"{label}-A1-launcher-and-card")
    check("lock-session brings up hyprlock", r.lock())
    time.sleep(2.0)
    r.shot(f"{label}-A2-locked")
    names = r.layer_names()
    check("locked: the launcher layer is gone (or can't take keys)", "obuntu-launcher" not in names, names)
    ok = r.unlock_with_password()
    r.shot(f"{label}-A3-after-password")
    check("typing the password with real keys unlocks", ok)
    if not ok:
        r.force_unlock()
    time.sleep(2.5)
    names = r.layer_names()
    check("after unlock the launcher did not come back", "obuntu-launcher" not in names, names)
    check("after unlock the card is still pending (state kept)", r.hud.exists() and "lk1" in r.hud.read_text())
    r.clear_card()
    r.ipc("launcher", "close")


def part_d(r: Rig, label: str) -> None:
    """The report's shape: something opens a layer that takes the keyboard while the screen is already locked
    (a script, an AI agent's check, IPC), or the screensaver is up when the lock arrives."""
    print(f"--- D: a keyboard layer appears over / under the lock screen ({label})", flush=True)
    for what, opener in (("launcher opened while locked", lambda: r.ipc("launcher", "open", "root")),
                         ("approval card shown while locked", lambda: r.card("lk2")),
                         ("screensaver running when the lock arrives", None)):
        r.force_unlock()
        r.ipc("launcher", "close")
        r.ipc("screensaver", "stop")
        r.clear_card()
        time.sleep(1.5)
        if opener is None:
            r.ipc("screensaver", "start")
            time.sleep(2.5)
        check(f"[{what}] hyprlock comes up", r.lock())
        time.sleep(2.0)
        if opener is not None:
            opener()
            time.sleep(2.5)
        r.shot(f"{label}-D-{what.split()[0]}-locked")
        names = r.layer_names()
        gone = all(n not in names for n in ("obuntu-launcher", "obuntu-screensaver"))
        check(f"[{what}] no Obuntu keyboard layer is left over the lock screen", gone, names)
        ok = r.unlock_with_password()
        check(f"[{what}] the owner's typed password unlocks", ok, "the password went somewhere else" if not ok else "")
        if not ok:
            r.force_unlock()
        time.sleep(2.0)
    r.ipc("screensaver", "stop")
    r.ipc("launcher", "close")
    r.clear_card()


class Mcp:
    """The real obuntu-mcp --computer over stdio, with wtype wrapped so every injection is logged."""

    def __init__(self, r: Rig) -> None:
        self.r = r
        wrap = pathlib.Path("/tmp/lockwrap")
        wrap.mkdir(exist_ok=True)
        self.log = wrap / "wtype.log"
        self.log.write_text("")
        real = r.sh("command -v wtype").strip().splitlines()[0]
        w = wrap / "wtype"
        w.write_text(f'#!/bin/sh\necho "$(date +%s.%N) $*" >> {self.log}\nexec {real} "$@"\n')
        w.chmod(0o755)
        env = dict(r.S.env, PATH=f"{wrap}:{os.environ.get('PATH', '')}")
        self.p = subprocess.Popen(["/usr/local/bin/obuntu-mcp", "--computer"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=subprocess.DEVNULL, text=True, env=env)
        self.n = 0
        self.rpc("initialize", {"clientInfo": {"name": "lock-e2e"}})

    def rpc(self, method: str, params: dict) -> str:
        self.n += 1
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": self.n, "method": method, "params": params}) + "\n")
        self.p.stdin.flush()
        line = self.p.stdout.readline()
        try:
            res = json.loads(line)["result"]
            return res["content"][0]["text"] if "content" in res else json.dumps(res)
        except Exception:
            return line

    def call(self, tool: str, **args) -> str:
        return self.rpc("tools/call", {"name": tool, "arguments": args})

    def wtype_lines(self) -> list[str]:
        return [l for l in self.log.read_text().splitlines() if l.strip()]

    def close(self) -> None:
        try:
            self.p.stdin.close()
            self.p.wait(timeout=5)
        except Exception:
            self.p.kill()


def part_e(r: Rig, label: str) -> None:
    """The likely cause of the report: an AI agent's check keeps acting while the screen is locked, so its keys land in
    the lock screen's password box and the owner's real password then comes after that junk and is refused."""
    print(f"--- E: an AI agent types while the screen is locked, then the owner types the password ({label})", flush=True)
    r.force_unlock()
    r.sh("sudo mkdir -p /etc/obuntu && printf '[computer]\\nrequire_confirmation = false\\n' | sudo tee /etc/obuntu/ai-policy.toml >/dev/null")
    m = Mcp(r)
    try:
        check("lock while the agent's session is live", r.lock())
        time.sleep(2.0)
        n0 = len(m.wtype_lines())
        out = m.call("computer_type", text="agent-typed-junk")
        injected = len(m.wtype_lines()) - n0
        check("the agent's typing never reaches the lock screen", injected == 0, f"{injected} wtype calls reached the lock screen; reply: {out[:120]}")
        ok = r.unlock_with_password(secs=12)
        check("the owner's password (typed right after) unlocks on the first try", ok,
              "refused: the agent's junk is in the password box before the owner's characters" if not ok else "")
        if not ok:
            r.force_unlock()
    finally:
        m.close()
        r.sh("sudo rm -f /etc/obuntu/ai-policy.toml")


def part_b(r: Rig, label: str) -> None:
    print(f"--- B: an AI agent working while the screen locks ({label})", flush=True)
    r.force_unlock()
    # a disposable VM: no approval cards for scopes, so the agent can act straight away
    r.sh("sudo mkdir -p /etc/obuntu && printf '[computer]\\nrequire_confirmation = false\\n' | sudo tee /etc/obuntu/ai-policy.toml >/dev/null")
    r.ipc("launcher", "open", "root")           # a text box the agent can type into, visible through the shell
    time.sleep(1.5)
    m = Mcp(r)
    try:
        out = m.call("computer_type", text="calc")
        check("agent types normally while unlocked", "typed" in out.lower() and "PAUSED" not in out, out)
        check("... and it reached wtype", len(m.wtype_lines()) >= 1, m.wtype_lines())
        n_before = len(m.wtype_lines())
        check("lock-session while the agent works", r.lock())
        time.sleep(1.5)
        outs = [m.call("computer_type", text="SECRET-NOT-FOR-LOCK"), m.call("computer_key", combo="Return"),
                m.call("computer_click", x=200, y=200)]
        check("locked: every agent action answers PAUSED: screen locked", all(o.startswith("PAUSED:") and "screen locked" in o for o in outs), outs)
        check("locked: NOTHING reached wtype", len(m.wtype_lines()) == n_before, m.wtype_lines()[n_before:])
        hud = json.loads(r.hud.read_text()) if r.hud.exists() else {}
        check("the pill says Paused: screen locked", hud.get("status") == "paused" and "Paused: screen locked" in str(hud.get("caption")), hud)
        cli = r.sh("obuntu-computer type 'SECRET-NOT-FOR-LOCK' 2>&1; echo rc=$?", timeout=60)
        check("obuntu-computer type refuses while locked", "screen locked" in cli.lower() and "rc=0" not in cli, cli)
        check("... and still nothing reached wtype", len(m.wtype_lines()) == n_before)
        r.shot(f"{label}-B1-locked-agent-paused")
        ok = r.unlock_with_password()
        check("the owner unlocks with real keys while the agent was waiting", ok)
        if not ok:
            r.force_unlock()
        time.sleep(3.5)                         # the settle moment
        out = m.call("computer_key", combo="shift")
        check("after unlock the same agent session works again (resumed)", not out.startswith("PAUSED") and "locked" not in out.lower(), out)
        r.shot(f"{label}-B2-resumed")
    finally:
        m.close()
        r.ipc("launcher", "close")
        r.sh("sudo rm -f /etc/obuntu/ai-policy.toml")


def part_c(r: Rig, label: str) -> None:
    print(f"--- C: idle lock and AI activity ({label})", flush=True)
    r.force_unlock()
    time.sleep(1)
    cmds = {"off": "obuntu-idle-lock off", "on": "obuntu-idle-lock on"}
    r.sh(cmds["off"])
    r.sh("python3 - <<'PY'\nimport json,time,os\np=os.environ['XDG_RUNTIME_DIR']+'/obuntu/computer/hud.json'\nos.makedirs(os.path.dirname(p),exist_ok=True)\n"
         "open(p,'w').write(json.dumps({'status':'active','ts':time.time(),'active':True,'owner':'mcp','pid':1}))\nPY")
    r.S.dispatch("exec", "obuntu-idle-lock run")          # inside the graphical session, as hypridle runs it
    check("default (setting off): an agent working does NOT hold the lock off", r.wait(r.locked, 15))
    r.force_unlock()
    time.sleep(2)
    r.sh(cmds["on"])
    r.S.dispatch("exec", "obuntu-idle-lock run")
    time.sleep(5)
    check("setting on + an agent working: the lock waits", not r.locked())
    r.sh("rm -f $XDG_RUNTIME_DIR/obuntu/computer/hud.json")        # the agent finished
    check("... and the lock comes when the agent stops", r.wait(r.locked, 40))
    r.force_unlock()
    r.sh(cmds["off"])


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--password-file", required=True)
    ap.add_argument("--out", default="lock-shots")
    ap.add_argument("--label", default="after")
    ap.add_argument("--parts", default="abcde")
    a = ap.parse_args()
    pw = pathlib.Path(a.password_file).read_text().strip()
    r = Rig(pathlib.Path(a.out), pw)
    try:
        for p, fn in (("a", part_a), ("b", part_b), ("c", part_c), ("d", part_d), ("e", part_e)):
            if p in a.parts:
                fn(r, a.label)
    finally:
        r.force_unlock()
        r.clear_card()
        r.sleeper.kill()
        (pathlib.Path(a.out) / "results.json").write_text(json.dumps(RESULTS, indent=1))
    bad = [x for x in RESULTS if not x["ok"]]
    print(f"{len(RESULTS) - len(bad)}/{len(RESULTS)} checks passed", flush=True)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
