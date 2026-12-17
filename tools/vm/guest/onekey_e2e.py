#!/usr/bin/env python3
"""One key (Alt+Space) end to end, INSIDE a throwaway Obuntu VM clone: what the words are for, decided from what has focus.

No microphone: the transcript goes through `obuntu-voice route "<words>"`, i.e. the daemon's own post-transcript entry
point (the one the wake word uses), which reads the real keyboard focus (AT-SPI + Hyprland) and then types with the
real wtype, or acts, exactly as after a spoken Alt+Space. `obuntu-computer` is a stand-in that only logs what it was
asked, so "Pilot" proves the hand-off without starting the agent; nothing leaves the guest.

The test window is a small GTK program with one multi-line text box, or one password box, or nothing editable.

  A  text box focused: plain words are TYPED (clean punctuation); Undo takes them back
  B  "type open firefox" types it; "write that I'll send it tomorrow" types the rest; neither acts
  C  "open firefox" in a text box ACTS (nothing typed); "no, type it" right after types the words instead
  D  editing phrases act inside the box: "new line", "delete that"
  E  password box focused: nothing typed, nothing copied, even for "type ..."; a clear command still acts
  F  nothing editable focused: a request acts (open firefox) or goes to the Pilot (ambiguous), a question is answered
  G  "no, do it" right after typing removes it and hands the words to the Pilot

  python3 onekey_e2e.py [--out DIR]        prints PASS/FAIL lines and a JSON report, exit 0 when every check passes
"""
from __future__ import annotations

import argparse
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import textwrap
import time



class Session:
    """The guest user's Hyprland session environment (the same recipe as obuntu_capture.Session, without its imports)."""

    def __init__(self) -> None:
        rt = pathlib.Path(f"/run/user/{os.getuid()}")
        hyprs = sorted((rt / "hypr").glob("*/.socket.sock"), key=lambda p: p.stat().st_mtime)
        if not hyprs:
            sys.exit("no Hyprland session of this user is running in the guest")
        socks = sorted(p.name for p in rt.glob("wayland-*") if not p.name.endswith(".lock"))
        self.env = dict(os.environ, XDG_RUNTIME_DIR=str(rt), HYPRLAND_INSTANCE_SIGNATURE=hyprs[-1].parent.name,
                        WAYLAND_DISPLAY=socks[-1] if socks else "wayland-1", DBUS_SESSION_BUS_ADDRESS=f"unix:path={rt}/bus",
                        XDG_SESSION_TYPE="wayland", QT_LINUX_ACCESSIBILITY_ALWAYS_ON="1", GNOME_ACCESSIBILITY="1",
                        GTK_A11Y="atspi", NO_AT_BRIDGE="0", LANG=os.environ.get("LANG") or "C.UTF-8")
        os.environ.update(self.env)

    def hypr(self, *args: str):
        r = subprocess.run(["hyprctl", "-j", *args], env=self.env, capture_output=True, text=True, timeout=15)
        try:
            return json.loads(r.stdout or "null")
        except json.JSONDecodeError:
            return None

    def dispatch(self, *args: str) -> None:
        subprocess.run(["hyprctl", "dispatch", *args], env=self.env, capture_output=True, timeout=15)

RESULTS: list[dict] = []
APP = textwrap.dedent('''
    import sys, pathlib, gi
    gi.require_version("Gtk", "4.0")
    from gi.repository import Gtk, GLib
    kind, out = sys.argv[1], pathlib.Path(sys.argv[2])
    app = Gtk.Application()          # no application id: every window is its own process, never forwarded to an old one
    def on_activate(a):
        w = Gtk.ApplicationWindow(application=a, title="onekey-test-" + kind, default_width=420, default_height=200)
        if kind == "text":
            tv = Gtk.TextView(accepts_tab=False); tv.set_wrap_mode(Gtk.WrapMode.WORD)
            b = tv.get_buffer()
            def save(*_):
                out.write_text(b.get_text(b.get_start_iter(), b.get_end_iter(), False))
            b.connect("changed", save); save()
            w.set_child(tv); w.present(); tv.grab_focus()
        elif kind == "password":
            e = Gtk.PasswordEntry(show_peek_icon=False)
            e.connect("changed", lambda *_: out.write_text(e.get_text())); out.write_text("")
            w.set_child(e); w.present(); e.grab_focus()
        else:
            w.set_child(Gtk.Label(label="Nothing to type into here")); w.present()
    app.connect("activate", on_activate)
    app.run([])
''')
STANDIN = '#!/bin/sh\necho "$@" >> "$ONEKEY_LOG"\nexit 0\n'


def check(name: str, ok: bool, detail: str = "") -> bool:
    RESULTS.append({"check": name, "ok": bool(ok), "detail": str(detail)[:300]})
    print(("PASS " if ok else "FAIL ") + name + (f"  [{str(detail)[:200]}]" if detail and not ok else ""), flush=True)
    return bool(ok)


class Rig:
    def __init__(self, out: pathlib.Path) -> None:
        self.S = Session()
        self.work = pathlib.Path(tempfile.mkdtemp(prefix="onekey-"))
        self.out = out
        out.mkdir(parents=True, exist_ok=True)
        self.field = self.work / "field.txt"
        self.log = self.work / "computer.log"
        self.log.write_text("")
        bindir = self.work / "bin"
        bindir.mkdir()
        for n in ("obuntu-computer", "obuntu-osd"):
            (bindir / n).write_text(STANDIN)
            (bindir / n).chmod(0o755)
        (self.work / "app.py").write_text(APP)
        self.env = dict(self.S.env, PATH=f"{bindir}:{os.environ.get('PATH', '')}", ONEKEY_LOG=str(self.log),
                        OBUNTU_S1_DAEMON="0")
        self.hud = pathlib.Path(self.env["XDG_RUNTIME_DIR"]) / "obuntu" / "dictate-hud.json"
        self.app: subprocess.Popen | None = None
        self.daemon: subprocess.Popen | None = None
        self.clip = "OBUNTU-CLIP-SENTINEL"
        subprocess.run(["wl-copy"], input=self.clip, text=True, env=self.env)

    def start_daemon(self) -> None:
        # The packaged service would be restarted on the next `obuntu-voice route` with the real PATH (no stand-in):
        # stop it, and wait until every old daemon has really exited (it takes up to 5 s to notice SIGTERM).
        subprocess.run(["systemctl", "--user", "stop", "obuntu-dictate.service"], env=self.env, capture_output=True, timeout=30)
        old = []
        for pid in [n for n in os.listdir("/proc") if n.isdigit() and int(n) != os.getpid()]:    # no stale voice daemon of ours
            try:
                cmd = pathlib.Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")
                if any(a.endswith(b"dictate_daemon.py") for a in cmd) and os.stat(f"/proc/{pid}").st_uid == os.getuid():
                    os.kill(int(pid), 15)
                    old.append(pid)
            except OSError:
                pass
        for _ in range(40):
            if not any(os.path.exists(f"/proc/{p}") for p in old):
                break
            time.sleep(0.25)
        (pathlib.Path(self.env["XDG_RUNTIME_DIR"]) / "obuntu" / "dictate.sock").unlink(missing_ok=True)
        self.daemon = subprocess.Popen([sys.executable, "/usr/local/lib/obuntu/voice/dictate_daemon.py"], env=self.env,
                                       stdout=subprocess.DEVNULL, stderr=open(self.work / "daemon.log", "w"), start_new_session=True)
        for _ in range(40):
            if (pathlib.Path(self.env["XDG_RUNTIME_DIR"]) / "obuntu" / "dictate.sock").exists():
                return
            time.sleep(0.25)

    def clients(self, kind: str) -> list[dict]:
        return [c for c in (self.S.hypr("clients") or []) if c.get("title") == f"onekey-test-{kind}"]

    def detect(self) -> dict:
        r = subprocess.run([sys.executable, "-c", "import sys; sys.path.insert(0, '/usr/local/lib/obuntu'); "
                            "from voice import engine as ve; import json; print(json.dumps(ve.focus_context()))"],
                           env=self.env, capture_output=True, text=True, timeout=30)
        try:
            return json.loads(r.stdout.strip().splitlines()[-1])
        except (ValueError, IndexError):
            return {}

    def window(self, kind: str) -> None:
        self.close()
        for _ in range(40):                                  # the old window is really gone
            if not any(self.clients(k) for k in ("text", "password", "none")):
                break
            time.sleep(0.25)
        self.field.write_text("")
        self.app = subprocess.Popen([sys.executable, str(self.work / "app.py"), kind, str(self.field)], env=self.env,
                                    stdout=subprocess.DEVNULL, stderr=open(self.work / "app.log", "a"), start_new_session=True)
        want = {"text": (True, False), "password": (False, True), "none": (False, False)}[kind]
        for _ in range(40):
            for c in self.clients(kind):
                self.S.dispatch("focuswindow", f"address:{c['address']}")
            time.sleep(0.5)
            f = self.detect()
            if (bool(f.get("editable")), bool(f.get("password"))) == want and f.get("window_class") is not None:
                return
        print(f"   (focus for the {kind} window never settled: {self.detect()})", flush=True)

    def close(self) -> None:
        if self.app and self.app.poll() is None:
            self.app.terminate()
            try:
                self.app.wait(5)
            except subprocess.TimeoutExpired:
                self.app.kill()
        self.app = None
        time.sleep(0.5)

    def say(self, words: str, wait: float = 6.0) -> dict:
        """Hand a transcript to the daemon the way the wake word does, wait for the pill to settle, return its state."""
        try:
            before = json.loads(self.hud.read_text())
        except (OSError, ValueError):
            before = {}
        r = subprocess.run(["obuntu-voice", "route", words], env=self.env, capture_output=True, text=True, timeout=20)
        t0 = time.time()
        st: dict = {}
        while time.time() - t0 < wait:
            time.sleep(0.3)
            try:
                st = json.loads(self.hud.read_text())
            except (OSError, ValueError):
                continue
            if st.get("state") in ("done", "error", "answer") and st != before:
                break
        time.sleep(0.4)
        print(f"   heard {words!r} -> {st.get('decision')!r} {st.get('label')!r} {st.get('message')!r}", flush=True)
        return {**st, "_cli": (r.stdout + r.stderr).strip()}

    def voice(self, *cmd: str) -> str:
        r = subprocess.run(["obuntu-voice", *cmd], env=self.env, capture_output=True, text=True, timeout=15)
        time.sleep(0.6)
        return (r.stdout + r.stderr).strip()

    def typed(self) -> str:
        try:
            return self.field.read_text()
        except OSError:
            return ""

    def calls(self) -> str:
        return self.log.read_text()

    def clipboard(self) -> str:
        r = subprocess.run(["wl-paste", "-n"], env=self.env, capture_output=True, text=True, timeout=5)
        return r.stdout

    def shot(self, name: str) -> None:
        subprocess.run(["grim", str(self.out / f"{name}.png")], env=self.env, capture_output=True, timeout=20)

    def stop(self) -> None:
        self.close()
        try:
            shutil.copy(self.work / "daemon.log", self.out / "daemon.log")
        except OSError:
            pass
        if self.daemon and self.daemon.poll() is None:
            self.daemon.terminate()
        shutil.rmtree(self.work, ignore_errors=True)


def run(R: Rig) -> None:
    # the guest is idle between runs: stop its idle lock / blank (hypridle) and unlock, so the keyboard is ours
    for want, sig in (("hypridle", 15), ("hyprlock", 10)):     # stop the idle timer first, then SIGUSR1 = hyprlock unlocks
        for pid in [n for n in os.listdir("/proc") if n.isdigit()]:
            try:
                if pathlib.Path(f"/proc/{pid}/comm").read_text().strip() == want and os.stat(f"/proc/{pid}").st_uid == os.getuid():
                    os.kill(int(pid), sig)
            except OSError:
                pass
    time.sleep(2)
    for c in R.S.hypr("clients") or []:                        # the first-boot welcome terminal would take the keyboard mid-test
        if c.get("class") == "obuntu-float" or str(c.get("title", "")).startswith("Welcome to Obuntu"):
            R.S.dispatch("closewindow", f"address:{c['address']}")
    cfg = pathlib.Path.home() / ".config/obuntu/voice.json"      # the guest has no microphone: no follow-up listening after an action
    cfg.parent.mkdir(parents=True, exist_ok=True)
    try:
        c = json.loads(cfg.read_text())
    except (OSError, ValueError):
        c = {}
    cfg.write_text(json.dumps({**c, "followup_seconds": 0}))
    R.start_daemon()
    check("the voice daemon is up", R.daemon is not None and R.daemon.poll() is None, (R.work / "daemon.log").read_text()[-300:])

    # ---- A: a text box is focused
    R.window("text")
    st = R.say("dear Sam I hope you are well")
    check("A: plain words are typed into the focused text box", "dear sam i hope you are well" in R.typed().lower(), R.typed())
    check("A: the pill says Typed and offers Undo", st.get("label") == "Typed" and st.get("can_undo") is True, st)
    check("A: nothing was handed to the Pilot", "run" not in R.calls(), R.calls())
    R.shot("A-typed")
    R.voice("undo")
    check("A: Undo takes the typed words back", R.typed().strip() == "", R.typed())

    # ---- B: "type ..." and "write that ..." always type
    R.say("type open firefox")
    check('B: "type open firefox" types it and does not open anything', "open firefox" in R.typed().lower() and "open-app" not in R.calls(), (R.typed(), R.calls()))
    R.field.write_text("")
    R.voice("undo")
    R.window("text")
    R.say("write that I'll send it tomorrow")
    t = R.typed().lower()
    check('B: "write that I\'ll send it tomorrow" types the sentence (without "write that")',
          "i'll send it tomorrow" in t and "write that" not in t and "run" not in R.calls(), (R.typed(), R.calls()))

    # ---- C: a clear command acts even in a text box; "no, type it" flips it
    R.window("text")
    st = R.say("open firefox")
    check("C: a clear command in a text box acts and types nothing", R.typed().strip() == "" and "open-app" in R.calls(), (R.typed(), R.calls(), st))
    check("C: the pill says what it is doing", str(st.get("label", "")).startswith("Doing"), st.get("label"))
    R.say("no, type it")
    check('C: "no, type it" types the words instead', "open firefox" in R.typed().lower(), R.typed())

    # ---- D: editing phrases act inside the box
    R.window("text")
    R.say("remember to call the bank")
    R.say("new line")
    R.say("buy milk")
    check('D: "new line" puts a line break in the box', "\n" in R.typed().strip("\n") and "buy milk" in R.typed().lower(), repr(R.typed()))
    R.say("delete that")
    check('D: "delete that" takes back the last words', "buy milk" not in R.typed().lower() and "call the bank" in R.typed().lower(), repr(R.typed()))

    # ---- E: a password box
    R.window("password")
    for words in ("my password is hunter two", "type correct horse battery", "write that it is one two three four"):
        st = R.say(words)
        check(f"E: nothing typed into a password box for {words!r}", R.typed() == "" and st.get("decision") == "refuse", (R.typed(), st.get("decision"), st.get("message")))
    check("E: nothing was copied either", R.clipboard() == R.clip, R.clipboard())
    R.shot("E-password")
    n = R.calls().count("open-app")
    R.say("open firefox")
    check("E: a clear command still acts from there, with nothing typed", R.typed() == "" and R.calls().count("open-app") == n + 1, (R.typed(), R.calls()))

    # ---- F: nothing editable focused
    R.window("none")
    n = R.calls().count("open-app")
    st = R.say("open firefox")
    check("F: a request acts", R.calls().count("open-app") == n + 1 and str(st.get("label", "")).startswith("Doing"), (R.calls(), st.get("label")))
    st = R.say("book me a table for two on friday")
    check("F: an ambiguous request goes to the Pilot with Stop on the pill",
          "run book me a table" in R.calls() and st.get("label") == "Asked Pilot" and st.get("can_stop") is True, (R.calls(), st))
    R.shot("F-pilot")
    R.voice("stop-action")
    check("F: Stop on the pill asks the Pilot to stop", "stop" in R.calls().split("run book me a table")[-1], R.calls())
    st = R.say("how much battery do I have left")
    check("F: a question is answered, not typed or run", st.get("label") == "Answering", st)

    # ---- G: "no, do it" after typing
    R.window("text")
    R.say("renew the car insurance this week")
    check("G: ambiguous words in a text box are typed", "renew the car insurance" in R.typed().lower(), R.typed())
    R.say("no, do it")
    check('G: "no, do it" removes the typed words and hands them to the Pilot',
          "renew the car insurance" not in R.typed().lower() and "run renew the car insurance" in R.calls().lower(), (R.typed(), R.calls()))


def ensure_gtk4() -> bool:
    """The stand-in window needs GTK 4 introspection (gir1.2-gtk-4.0), which the Obuntu image does not carry (nothing
    in the product uses it): install it into this throwaway guest when missing."""
    probe = [sys.executable, "-c", "import gi; gi.require_version('Gtk', '4.0')"]
    if subprocess.run(probe, capture_output=True).returncode == 0:
        return True
    for cmd in (["apt-get", "install", "-y", "--no-install-recommends", "gir1.2-gtk-4.0"],):
        subprocess.run(["sudo", "-n", *cmd], capture_output=True, timeout=600)
    return subprocess.run(probe, capture_output=True).returncode == 0


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", default="/tmp/onekey-shots")
    a = ap.parse_args()
    if not ensure_gtk4():
        print("FAIL the GTK 4 stand-in window needs gir1.2-gtk-4.0 in the guest (sudo apt-get install gir1.2-gtk-4.0)")
        return 1
    R = Rig(pathlib.Path(a.out))
    try:
        run(R)
    finally:
        R.stop()
    ok = all(r["ok"] for r in RESULTS)
    print(json.dumps({"ok": ok, "passed": sum(r["ok"] for r in RESULTS), "total": len(RESULTS), "results": RESULTS}, indent=1))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
