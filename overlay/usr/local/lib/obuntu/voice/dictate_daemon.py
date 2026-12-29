#!/usr/bin/env python3
"""Obuntu dictation service: keeps Whisper loaded so Alt+Space starts instantly.

Started on demand by `obuntu-dictate` (systemd --user obuntu-dictate.service, or
directly). Listens on $XDG_RUNTIME_DIR/obuntu/dictate.sock for one-line commands:
    start | stop | toggle | cancel | status | quit
and writes the HUD state the shell's recording pill shows to
$XDG_RUNTIME_DIR/obuntu/dictate-hud.json:
    {"state": "loading|listening|finishing|done|error|idle", "level": 0..1,
     "levels": [...], "seconds": n, "text": "...", "app": "...", "target": "field|clipboard",
     "device": "cuda|cpu", "message": "..."}

- Recording starts the moment you press the key, even while the model is still
  loading, so no words are lost.
- Speech is committed phrase by phrase at pauses, so long dictation stays fast
  (the old live mode re-transcribed the whole recording every second).
- GPU on mains power, CPU on battery (CUDA keeps the NVIDIA GPU awake).
- Exits after IDLE_EXIT seconds unused, freeing the model and letting the GPU sleep.

Obuntu Voice (one key for everything, `obuntu-voice`): a "voice" session records
without typing, then voice.router decides what the words were for -- text for
the focused box (cleaned up, then typed) or a request to the computer (run or
answered in this pill). Extra commands:
    vstart [wake] | vtoggle | flip | handle {"text": ...}
"flip" is "I meant the other one": it deletes what was just typed and runs it as
a command, or types the words of a command that was about to run.
"""
from __future__ import annotations

import array
import json
import math
import queue
import os
import pathlib
import signal
import socket
import subprocess
import sys
import shutil
import threading
import time

if not __package__:  # run as a file: import voice.* from lib/obuntu, not from this folder
    sys.path[0] = str(pathlib.Path(__file__).resolve().parents[1])
from voice import dictate_live as dl  # noqa: E402  (focus detection, voice edits, typing)
from voice import engine as ve  # noqa: E402  (Obuntu Voice: models, cleanup, actions)
from voice import router as vr  # noqa: E402
from voice import onekey as ok  # noqa: E402  (one key, no modes: type / edit / act / Pilot in one local step)
from voice import store as vs  # noqa: E402
from voice import profiles as vp  # noqa: E402  (who is speaking; per-person replies and permissions)
from voice import turn as vt  # noqa: E402  (end-of-turn detection: optional)
from voice import duck as vd  # noqa: E402  (turn other apps down while listening: optional)
from computer import amend as am  # noqa: E402  (change of plan while Pilot works)

try:  # fast on-device command model (Experimental; off unless obuntu-s1 + its model are installed)
    from voice import s1 as _s1
    vr.QUICK_MODEL = _s1.suggest
except Exception:  # noqa: BLE001
    pass

RUNTIME = pathlib.Path(os.environ.get("XDG_RUNTIME_DIR", "/tmp")) / "obuntu"
SOCK = RUNTIME / "dictate.sock"
HUD = RUNTIME / "dictate-hud.json"
IDLE_EXIT = int(os.environ.get("OBUNTU_DICTATE_IDLE_EXIT", "300"))
# Testing: transcribe and show the pill, but never type or touch the clipboard
DRY_RUN = os.environ.get("OBUNTU_DICTATE_DRY_RUN") == "1"
MAX_SEC = 300
RATE = 16000
CHUNK = 1600                 # 100 ms of s16 mono
PAUSE_COMMIT = 0.7           # seconds of silence that ends a phrase
PREVIEW_EVERY = 0.9          # seconds between previews of the current phrase


def on_ac_power() -> bool:
    supplies = list(pathlib.Path("/sys/class/power_supply").glob("*"))
    mains = [p for p in supplies if (p / "type").exists() and (p / "type").read_text().strip() == "Mains"]
    if not mains:
        return True          # desktops: no battery
    return any((p / "online").exists() and (p / "online").read_text().strip() == "1" for p in mains)


def focus_ctx(focus: dict) -> dict:
    """The one-key context from a focus reading: text box? password box? terminal? is the screen locked?"""
    locked = False
    try:
        import lockstate
        locked = bool(lockstate.is_locked())
    except Exception:  # noqa: BLE001
        pass
    return {"editable": bool(focus.get("editable")), "password": bool(focus.get("password")),
            "app": focus.get("app", ""), "locked": locked,
            "app_kind": vr.app_kind(focus.get("window_class") or focus.get("app", ""))}


class Hud:
    def __init__(self):
        self.state = {"state": "idle", "level": 0.0, "levels": [], "seconds": 0, "text": "",
                      "app": "", "target": "", "device": "", "message": "",
                      "decision": "", "label": "", "can_undo": False, "can_stop": False}
        self.lock = threading.Lock()
        self.last_write = 0.0

    def set(self, force: bool = False, **kw):
        with self.lock:
            self.state.update(kw)
            now = time.monotonic()
            if not force and now - self.last_write < 0.06:
                return
            self.last_write = now
            data = json.dumps(self.state)
        try:
            RUNTIME.mkdir(parents=True, exist_ok=True)
            tmp = HUD.with_suffix(".tmp")
            tmp.write_text(data)
            os.replace(tmp, HUD)
        except OSError:
            pass


class Dictation:
    def __init__(self):
        self.hud = Hud()
        self.model = None
        self.model_name = ""
        self.device = ""
        self.model_ready = threading.Event()
        self.model_error = ""
        self.loading = False
        self.session: Session | None = None
        self.last_used = time.monotonic()
        self.lock = threading.Lock()
        # Obuntu Voice
        self.cleaner: ve.Cleaner | None = None
        self.assistant: ve.LLM | None = None
        self.last: dict = {}
        self.flip_ev = threading.Event()
        # Voice profiles: a pending owner approval, and per-person tuned speech models
        self.approval: vp.Approval | None = None
        self.adapters: dict = {}
        self.adapter_loading = ""
        # Loaded on first use (not at start-up): a wake-word hand-off that needs no
        # Whisper never wakes the NVIDIA GPU.

    def ensure_model(self):
        """Load Whisper in the background; reload when the chosen model changed."""
        name = ve.model_for("dictation") or "base.en"
        with self.lock:
            if self.loading or (self.model is not None and name == self.model_name):
                return
            self.loading = True
            self.model_ready.clear()
        threading.Thread(target=self._load, args=(name,), daemon=True).start()

    def _load(self, name: str):
        # GPU when the model finder (or our detection) says CUDA and we're on mains; CPU on battery
        try:
            self.model = ve.load_speech(log=lambda m: print(m, file=sys.stderr))
            self.model_name = name
            self.device = self.model.device
            self.model_error = ""
        except Exception as e:  # noqa: BLE001
            self.model_error = str(e)
            print(f"dictate_daemon: model load failed: {e}", file=sys.stderr)
        self.loading = False
        self.model_ready.set()

    def _adapter_model(self, speaker: dict | None):
        """The speech model tuned to this person's voice (voice profiles), loaded in the background
        the first time they speak; None (= the normal model) until it is ready or when there is none."""
        path = (speaker or {}).get("adapter") or ""
        if not path or not (pathlib.Path(path) / "model.bin").exists():
            return None
        if path in self.adapters:
            return self.adapters[path]
        if self.adapter_loading != path:
            self.adapter_loading = path

            def load():
                try:
                    m = ve.SpeechModel(path, "auto" if self.device == "cuda" else "cpu")
                    self.adapters.clear()           # one tuned model in memory at a time
                    self.adapters[path] = m
                except Exception as e:  # noqa: BLE001
                    print(f"dictate_daemon: tuned model {path} failed: {e}", file=sys.stderr)
                    self.adapters[path] = None
            threading.Thread(target=load, daemon=True).start()
        return None

    def transcribe(self, pcm: bytes, vocab: str, speaker: dict | None = None) -> str:
        self.model_ready.wait()
        if self.model is None or len(pcm) < RATE // 2 * 2:
            return ""
        import numpy as np
        audio = np.frombuffer(pcm, dtype=np.int16).astype(np.float32) / 32768.0
        try:
            return vp.apply_corrections((self._adapter_model(speaker) or self.model).transcribe(audio, vocab),
                                        (speaker or {}).get("corrections"))
        except Exception as e:  # noqa: BLE001
            print(f"dictate_daemon: transcribe failed: {e}", file=sys.stderr)
            return ""

    # ---- commands ----
    def start(self, mode: str = "dictate", autostop: bool = False, followup: bool = False) -> str:
        self.ensure_model()
        with self.lock:
            if self.session and self.session.alive():
                return "already listening"
            self.last_used = time.monotonic()
            self.session = Session(self, mode=mode, autostop=autostop)
            if followup:
                self.session.acted = True    # quiet follow-up window: no "didn't catch that"
            self.session.begin()
            return "listening" if self.session.alive() else "failed"

    def vtoggle(self) -> str:
        with self.lock:
            busy = self.session and self.session.alive()
        if busy:
            return self.stop()
        if self.last.get("pending"):          # Alt+Space during the "Type instead" window = flip
            return self.flip()
        return self.start(mode="voice")

    # ---- Obuntu Voice: route, clean up, type / act ----
    def _llms(self):
        if self.assistant is None:
            self.assistant = ve.LLM("assistant")
        if self.cleaner is None:
            self.cleaner = ve.Cleaner(assistant=self.assistant)

    def should_warm_cleanup(self, editable: bool = True) -> bool:
        """Only warm the cleanup LLM when dictation cleanup will actually run (avoid waking VRAM for commands)."""
        if not editable or not ve.setting("cleanup_enabled"):
            return False
        if str(ve.setting("cleanup_preset") or "default") in ("raw", "light"):
            return False
        if not (self.cleaner and self.cleaner.llm.available):
            return False
        if (ve.setting("cleanup_share_assistant")
                and self.assistant is not None
                and self.assistant.available
                and self.assistant.is_running()):
            return False
        return True

    def unload_llms(self) -> str:
        """Immediately stop local voice cleanup/assistant llama-server processes to free VRAM."""
        stopped = 0
        for llm in (self.cleaner.llm if self.cleaner else None, self.assistant):
            if llm is not None and llm.close():
                stopped += 1
        return f"unloaded ({stopped})" if stopped else "already idle"

    def decide_approval(self, token: str, decision: str) -> str:
        ap = self.approval
        if not ap or not token or not secrets_eq(ap.token, token):
            return "no such request"
        ap.decide("approve" if decision == "approve" else "deny")
        return "approved" if decision == "approve" else "declined"

    def _ask_owner(self, speaker: dict, r: dict, gate: dict) -> bool:
        """Show the owner's approval card in the voice pill; wait for Approve (pointer only) or the
        owner's recognised voice saying "approve" / "no". Ignored = not done."""
        ap = vp.Approval(speaker, r, gate["message"])
        self.approval = ap
        self.hud.set(force=True, state="approval", route="command", can_flip=False, answer="",
                     message=f"{gate['message']}: {ve.describe(r)}"[:220], approval_token=ap.token,
                     approval_owner=vp.owner_name(), speaker=speaker.get("display_name") or "")
        try:
            dec = ap.wait(float(ve.setting("approval_seconds") or 45))
        finally:
            self.approval = None
            self.hud.set(force=True, approval_token="")
        return dec == "approve"

    def handle_text(self, text: str, focus: dict | None = None, source: str = "key",
                    speaker: dict | None = None) -> str:
        """Route words heard by a voice session or the wake-word listener and act on them.
        speaker: who said it (voice profiles; None = recognition not in use)."""
        self._llms()
        self.last_used = time.monotonic()
        if speaker is not None:
            vp.publish(speaker)
            if self.approval is not None:      # the owner answering a pending approval by voice
                dec = vp.spoken_decision(text, speaker)
                if dec:
                    self.approval.decide(dec)
                    return "approval"
        if focus is None:
            focus = ve.focus_context()
        flipped = ok.flip_phrase(text)
        if flipped and self.last and time.monotonic() - self.last.get("t", 0) <= 30 and not self.last.get("pending"):
            return self._flip_by_voice(flipped)
        ctx = self._ctx(focus)
        self.hud.set(force=True, state="thinking", mode="voice", text=text[-120:], message="Thinking…",
                     route="", answer="", can_flip=False, level=0.0, decision="", label="", can_undo=False, can_stop=False)
        if ve.setting("assistant_enabled") is False:
            r = {"kind": "text", "payload": text, "action": None, "forced": True, "score": -1.0, "text": text,
                 "reason": "voice commands are off", "decision": "type", "label": "Typed", "edit": "", "s1": "", "ms": 0}
        else:
            r = ok.decide(text, ctx)
        print(f"obuntu-voice: {source}: {r['kind']} ({r['reason']}) {text!r}", file=sys.stderr, flush=True)
        if r["kind"] == "text" and self.should_warm_cleanup(editable=True):
            self.cleaner.llm.warm()
        if r["kind"] in ("ignore", "stop"):
            if r["kind"] == "stop":
                try:
                    from voice import speak as vsp
                    vsp.stop_all()                                   # "stop" also silences a spoken reply
                except Exception:  # noqa: BLE001
                    pass
            self.hud.set(force=True, state="done", route="", message="Didn't catch that" if r["kind"] == "ignore" else "Stopped")
            self._idle_later(2.0)
            return r["kind"]
        if r["kind"] == "wake":
            threading.Thread(target=lambda: self.start(mode="voice", autostop=True), daemon=True).start()
            return "wake"
        if r["kind"] == "refuse":
            self.hud.set(force=True, state="error", route="", answer="", can_flip=False, decision="refuse",
                         label=r.get("label", ""), message=(r.get("note") or "Not done")[:200])
            self._idle_later(4.0)
            return "refused"
        if r["kind"] == "edit":
            return self._edit(r["edit"], focus, r)
        if r["kind"] == "text":
            return self._type(r["payload"], focus, r, speaker)
        # a command: no question asked, the pill says what was decided and "Type it instead" flips it
        self.last = {"pending": False, "kind": "command", "route": r, "focus": focus, "t": time.monotonic(), "text": text,
                     "speaker": speaker}
        res = self._run_command(r, speaker)
        if res is None:                                     # the owner said no (or didn't answer)
            vs.history_add({"kind": "command", "raw": text, "text": r["payload"], "action": ve.describe(r),
                            "result": "needs the owner's OK: not done", "ok": False, "source": source,
                            "app": ctx.get("app", ""), "reason": r["reason"], **vp.history_tag(speaker)})
            return "refused"
        answer = res.get("answer") or ""
        vs.history_add({"kind": "command", "raw": text, "text": r["payload"], "action": ve.describe(r),
                        "result": (res.get("say") or "")[:600], "ok": res.get("ok"), "source": source,
                        "app": ctx.get("app", ""), "reason": r["reason"], **vp.history_tag(speaker)})
        self.hud.set(force=True, state="answer" if answer else ("done" if res["ok"] else "error"), route="command",
                     decision=r.get("decision", ""), label=r.get("label", ""),
                     can_stop=bool(res.get("ok") and (r.get("action") or {}).get("type") == "agent" and not res.get("dry_run")),
                     message=vp.personalise(res["say"], speaker, bool(res["ok"]), "answer" if answer else "quick")[:200],
                     answer=answer[:600], can_flip=bool(ctx["editable"] and not r["forced"]),
                     speaker=(speaker or {}).get("display_name") or "")
        self._idle_later(14.0 if answer else 4.0)
        # "Hey Obuntu, make it louder": keep listening for the next thing, no wake word needed
        if source == "wake" and res.get("ok") and float(ve.setting("followup_seconds") or 0) > 0 \
                and r.get("action", {}) and (r.get("action") or {}).get("type") == "quick":
            threading.Thread(target=lambda: self.start(mode="voice", autostop=True, followup=True), daemon=True).start()
        return "command"

    def _run_command(self, r: dict, speaker: dict | None) -> dict | None:
        """Permission check (voice profiles), then do it. None = refused (message already shown)."""
        gate = vp.check(speaker, r)
        approved = False
        if gate["decision"] != "allow":
            if not self._ask_owner(speaker or vp.unknown(), r, gate):
                self.hud.set(force=True, state="error", route="command", answer="", can_flip=False,
                             message=f"Not done: {gate['message'][0].lower() + gate['message'][1:]}"[:200])
                self._idle_later(5.0)
                return None
            approved = True                                  # the owner approved this one request
        # a quick action whose tool is missing falls back to Pilot: only when Pilot is allowed too
        agent_ok = approved or vp.check(speaker, {**r, "action": {"type": "agent", "goal": r.get("payload", "")}})["decision"] == "allow"
        self.hud.set(force=True, state="working", route="command", message=ve.describe(r), can_flip=False)
        res = ve.execute(r, dry_run=DRY_RUN, assistant=self.assistant, persona=vp.persona_prompt(speaker),
                         env=vp.speaker_env(speaker), allow_agent=agent_ok)
        if (r.get("action") or {}).get("type") == "agent" and res.get("ok") and not res.get("dry_run"):
            vp.set_task_owner(speaker)
        return res

    def _type(self, words: str, focus: dict, r: dict, speaker: dict | None = None) -> str:
        # Never type into a different window than the one you were talking to
        if focus.get("password"):                 # never typed, never copied
            self.hud.set(force=True, state="error", route="", answer="", can_flip=False, decision="refuse",
                         label="Not typed: password field", message="Won't type into a password field", text="")
            self._idle_later(4.0)
            return "refused"
        editable = bool(focus.get("editable")) and ve.same_window(focus)
        edited = dl.apply_voice_edits(words)
        self.hud.set(force=True, state="thinking", route="text", message="Cleaning up…" if self.cleaner and self.cleaner.llm.available else "Typing…")
        cleaned, how = self.cleaner.clean(edited) if self.cleaner else (ve.rule_cleanup(edited), "rules")
        tail = focus.get("context_tail", "")
        out = (" " + cleaned) if tail and not tail[-1:].isspace() and cleaned[:1] not in ",.!?" else cleaned
        if not out.strip():
            self.hud.set(force=True, state="done", message="Nothing to type")
            self._idle_later(2.0)
            return "text"
        if editable and not DRY_RUN:
            time.sleep(0.2)        # let go of Alt before typing (held modifiers garble wtype)
            if ve.setting("insert_mode") == "paste":
                paste_text(out, terminal=vr.app_kind(focus.get("window_class") or focus.get("app", "")) == "terminal",
                           restore=bool(ve.setting("restore_clipboard")))
            else:
                dl.emit_diff_wtype(0, out)
        elif not DRY_RUN:
            subprocess.run(["wl-copy"], input=cleaned, text=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        vs.history_add({"kind": "text", "raw": words, "text": cleaned, "cleanup": how, "app": focus.get("app", ""),
                        "typed": bool(editable and not DRY_RUN), "preset": ve.setting("cleanup_preset"),
                        **vp.history_tag(speaker)})
        self.last = {"pending": False, "kind": "text", "typed": out if editable else "", "text": words, "speaker": speaker,
                     "focus": focus, "t": time.monotonic(), "route": r}
        if editable and out and not DRY_RUN:
            self.typed_stack = (getattr(self, "typed_stack", []) + [(out, focus, time.monotonic())])[-8:]
        msg = ("Test run: nothing typed" if DRY_RUN else vp.personalise(f"Typed ({how})", speaker) if editable
               else "No text box focused: copied, paste with Ctrl+V")
        self.hud.set(force=True, state="done", route="text", text=out.strip()[-120:], message=msg,
                     decision="type" if editable else "copy", label="Typed" if editable else "Copied",
                     can_undo=bool(editable and not DRY_RUN), can_stop=False, can_flip=not r.get("forced"))
        self._idle_later(6.0 if not r.get("forced") else 2.5)
        return "text"

    # ---- one key: context, editing phrases, undo, stop, "no, type it" ----
    def _ctx(self, focus: dict) -> dict:
        return focus_ctx(focus)

    def _edit(self, op: str, focus: dict, r: dict) -> str:
        """An editing phrase acts inside the text box: new line, new paragraph, send, delete that."""
        if op == "undo_last":
            res = self.undo()
            self.hud.set(force=True, state="done", route="text", decision="edit", label=r.get("label", ""), message=res,
                         can_undo=bool(getattr(self, "typed_stack", [])), can_flip=False)
            self._idle_later(3.0)
            return "edit"
        if ve.same_window(focus) and not DRY_RUN and shutil.which("wtype"):
            time.sleep(0.15)
            keys = {"newline": [["-M", "shift", "-k", "Return", "-m", "shift"]],
                    "paragraph": [["-M", "shift", "-k", "Return", "-m", "shift"]] * 2,
                    "send": [["-k", "Return"]]}.get(op, [])
            for k in keys:
                subprocess.run(["wtype", *k], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.hud.set(force=True, state="done", route="text", decision="edit", label=r.get("label", ""),
                     message="Test run: nothing typed" if DRY_RUN else r.get("label", "Done"), can_undo=False, can_flip=False)
        self._idle_later(2.5)
        return "edit"

    def undo(self) -> str:
        """Take back the last text typed (pill Undo, "delete that"): only in the window it went into."""
        stack = getattr(self, "typed_stack", [])
        if not stack or time.monotonic() - stack[-1][2] > 600:
            return "Nothing to undo"
        out, focus, _t = stack[-1]
        if not ve.same_window(focus):
            return "That window isn't in front any more"
        stack.pop()
        if not DRY_RUN:
            dl.emit_diff_wtype(len(out), "")
        self.last = {}
        self.hud.set(force=True, can_undo=bool(stack))
        return "Took back what I typed"

    def stop_action(self) -> str:
        """Stop what the last request started (the Pilot task)."""
        try:
            am.post("cancel", "cancel")
        except Exception:  # noqa: BLE001
            pass
        exe = shutil.which("obuntu-computer")
        if exe and not DRY_RUN:
            subprocess.Popen([exe, "stop"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        self.hud.set(force=True, state="done", can_stop=False, decision="", label="", message="Stopped")
        self._idle_later(2.0)
        return "stopped"

    def _flip_by_voice(self, want: str) -> str:
        """"no, type it" after an action / "no, do it" after typing."""
        kind = self.last.get("kind")
        if want == "type" and kind == "command" or want == "do" and kind == "text":
            return self.flip()
        return "nothing to flip"

    def flip(self) -> str:
        """'I meant the other one' for the last voice result."""
        last = self.last
        if not last or time.monotonic() - last.get("t", 0) > 30:
            return "nothing to flip"
        if last.get("pending"):
            self.flip_ev.set()
            return "typing instead"
        if last.get("kind") == "text":
            typed = last.get("typed", "")
            if typed and not DRY_RUN and ve.same_window(last.get("focus", {})):
                dl.emit_diff_wtype(len(typed), "")
                if getattr(self, "typed_stack", []):
                    self.typed_stack.pop()
            r = vr._command(last["text"], {"payload": last["text"], "text": last["text"], "score": 1.0}, forced=True, reason="you said it was a command")
            self.last = {}
            res = self._run_command(r, last.get("speaker"))
            if res is None:
                return "needs the owner's OK"
            self.hud.set(force=True, state="answer" if res.get("answer") else "done", route="command",
                         message=vp.personalise(res["say"], last.get("speaker"), bool(res.get("ok")),
                                                "answer" if res.get("answer") else "quick")[:200],
                         answer=(res.get("answer") or "")[:600])
            self._idle_later(14.0 if res.get("answer") else 4.0)
            return "ran as command"
        if last.get("kind") == "command":
            self.last = {}
            if (last.get("route", {}).get("action") or {}).get("type") == "agent":
                self.stop_action()                 # it was already handed to the Pilot: stop that first
            self._type(last["text"], last["focus"], {"forced": True}, last.get("speaker"))
            return "typed instead"
        return "nothing to flip"

    def _idle_later(self, secs: float):
        stamp = time.monotonic()
        self._idle_stamp = stamp

        def go():
            if getattr(self, "_idle_stamp", None) == stamp and not (self.session and self.session.alive()):
                self.hud.set(force=True, state="idle", can_flip=False, answer="")
        t = threading.Timer(secs, go)
        t.daemon = True
        t.start()

    def stop(self, cancel: bool = False) -> str:
        with self.lock:
            s = self.session
        if not s or not s.alive():
            return "not listening"
        s.finish(cancel=cancel)
        return "cancelled" if cancel else "finishing"

    def toggle(self) -> str:
        with self.lock:
            busy = self.session and self.session.alive()
        return self.stop() if busy else self.start()

    def status(self) -> str:
        return json.dumps({"listening": bool(self.session and self.session.alive()),
                           "mode": self.session.mode if self.session and self.session.alive() else "",
                           "model_ready": self.model_ready.is_set() and self.model is not None,
                           "model": self.model_name, "device": self.device, "error": self.model_error})


def secrets_eq(a: str, b: str) -> bool:
    import hmac
    return hmac.compare_digest(a.encode(), b.encode())


def paste_text(text: str, terminal: bool = False, restore: bool = True):
    """Put text in the focused field via the clipboard + Ctrl+V (Ctrl+Shift+V in terminals),
    then give the clipboard back (OpenWhispr's paste mode: fast for long text)."""
    old = None
    if restore:
        try:
            r = subprocess.run(["wl-paste", "-n"], capture_output=True, timeout=1)
            old = r.stdout if r.returncode == 0 else None
        except (OSError, subprocess.TimeoutExpired):
            pass
    subprocess.run(["wl-copy"], input=text, text=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(0.05)
    keys = ["wtype", "-M", "ctrl"] + (["-M", "shift"] if terminal else []) + ["-k", "v", "-m", "ctrl"] + (["-m", "shift"] if terminal else [])
    subprocess.run(keys, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if old is not None:
        def give_back():
            time.sleep(0.6)
            subprocess.run(["wl-copy"], input=old, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        threading.Thread(target=give_back, daemon=True).start()


class Session:
    def __init__(self, d: Dictation, mode: str = "dictate", autostop: bool = False):
        self.d = d
        self.mode = mode            # "dictate" types as you speak; "voice" routes at the end
        self.autostop = autostop    # wake-word sessions end by themselves after a pause
        self.hud = d.hud
        self.stop_ev = threading.Event()
        self.cancel = False
        self.proc: subprocess.Popen | None = None
        self.done = threading.Event()
        self.typed = ""            # everything typed so far this session
        self.committed = ""        # text of finished phrases
        self.phrase = bytearray()  # audio of the phrase in progress
        self.phrase_text = ""      # what's typed for that phrase so far
        self.levels: list[float] = []
        # voice mode: instant commands run the moment a phrase ends, on a worker thread, while
        # the microphone keeps listening; longer requests build up in `pending` until a real pause
        self.pending = ""
        self.acted = False
        self.busy = False
        self.flash_until = 0.0
        self.cmd_q: queue.Queue = queue.Queue()
        self.task_started = False   # this session started a Pilot task early; later words change it
        self.last_speak_note = 0.0
        # voice profiles: who said the latest phrase (re-identified every phrase; several people
        # can share one session) and who said the words waiting in `pending`
        self.tracker: vp.Tracker | None = None
        self.speaker: dict | None = None
        self.pending_speaker: dict | None = None

    def alive(self) -> bool:
        return not self.done.is_set()

    def begin(self):
        self.focus = ve.focus_context() if self.mode == "voice" else dl.detect_focused_input()
        if self.focus.get("password") and self.mode != "voice":
            self.hud.set(force=True, state="error", message="Won't dictate into a password field", text="")
            self.done.set()
            threading.Timer(2.5, lambda: self.hud.set(force=True, state="idle")).start()
            return
        self.editable = bool(self.focus.get("editable")) and not self.focus.get("password")
        if self.mode == "voice":
            self.d._llms()
            if self.d.should_warm_cleanup(self.editable):
                self.d.cleaner.llm.warm()            # ready by the time you stop talking (only when typing into a field)
            threading.Thread(target=ok.warm, daemon=True).start()   # so is the decision model
        self.vocab = vs.vocab_prompt(self.focus.get("context_tail", ""))
        self.tracker = None              # set up on the first phrase, never in the way of recording
        self.tracker_checked = False
        try:
            vs.play_cue("start")
            self.proc = subprocess.Popen(vs.record_cmd(RATE),
                                         stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        except OSError as e:
            self.hud.set(force=True, state="error", message=f"Microphone unavailable: {e}")
            self.done.set()
            return
        loading = not self.d.model_ready.is_set()
        self.hud.set(force=True, state="loading" if loading else "listening", text="", seconds=0,
                     app=self.focus.get("app", ""), target="field" if self.editable else "clipboard",
                     device=self.d.device, message="Loading voice model…" if loading else "", levels=[], level=0.0,
                     mode=self.mode, route="", answer="", can_flip=False, speaker="", approval_token="",
                     decision="", label="", can_undo=False, can_stop=False)
        dl.write_live_state(True, "daemon", self.focus.get("app", ""), 0)   # top bar dot
        if self.mode == "voice":
            threading.Thread(target=self._worker, daemon=True).start()
        threading.Thread(target=self._run, daemon=True).start()

    # ---- voice mode: act while listening ----
    def _worker(self):
        while True:
            item = self.cmd_q.get()
            if item is None:
                self.cmd_q.task_done()
                return
            text, focus = item
            self.busy = True
            try:
                who = (focus or {}).get("_speaker")
                if who is None:
                    self.d.handle_text(text, focus, "voice-live")
                else:
                    self.d.handle_text(text, focus, "voice-live", speaker=who)
            except Exception as e:  # noqa: BLE001
                print(f"obuntu-voice: {e}", file=sys.stderr, flush=True)
                self.hud.set(force=True, state="error", message=f"Voice failed: {e}"[:160])
            finally:
                self.busy = False
                self.flash_until = time.monotonic() + 1.6     # let the result show before "listening"
                self.cmd_q.task_done()

    def _dispatch(self, text: str, focus: dict | None = None, speaker: dict | None = None):
        self.acted = True
        focus = dict(focus if focus is not None else self.focus)
        speaker = speaker if speaker is not None else getattr(self, "speaker", None)
        if speaker is not None:
            focus["_speaker"] = speaker          # who asked travels with the request
        self.cmd_q.put((text, focus))

    def _voice_phrase(self, text: str):
        """A phrase just ended. Instant commands run now; a task-like request starts Pilot now
        (it holds before writing or sending until you finish); what you say while that task runs
        changes it ("saying I'm late", "no, Priya instead", "scrap that")."""
        text = (text or "").strip()
        if not text:
            return
        speaker = getattr(self, "speaker", None)
        d = getattr(self, "d", None)
        if d is not None and getattr(d, "approval", None) is not None:
            dec = vp.spoken_decision(text, speaker)     # the owner answering the approval card
            if dec:
                d.approval.decide(dec)
                return
        flipped = ok.flip_phrase(text)
        if flipped and d is not None and getattr(d, "last", None) and not self.pending:
            if time.monotonic() - d.last.get("t", 0) <= 30:
                self._dispatch_flip(flipped)                   # "no, type it" / "no, do it" right after a decision
                return
        kind = am.classify(text)
        owner = vp.task_owner() if speaker is not None else None
        foreign = not vp.may_amend(speaker, owner, text)    # someone else's running task
        if foreign and kind in ("cancel", "amend") and (self.task_started or am.task_running()):
            # only the person who asked (or the computer's owner) changes or cancels it; "stop" always works
            self.hud.set(force=True, state="error",
                         message=f"Only {(owner or {}).get('display_name') or vp.owner_name()} can change that task. Saying \"stop\" always works."[:200])
            self.flash_until = time.monotonic() + 2.5
            return
        if not foreign and (self.task_started or (kind != "new" and am.task_running())):
            if kind == "cancel":
                am.post(text, "cancel")
                self.task_started = False
                self.hud.set(force=True, state="done", message="Cancelled. Anything else?")
                self.flash_until = time.monotonic() + 1.6
                return
            if self.task_started or kind == "amend":
                if kind == "new" and vr.instant_action(text) and not self.task_started:
                    pass                        # an unrelated quick command: just run it below
                else:
                    am.post(text if kind == "amend" else f"(they kept talking) {text}", "amend")
                    self.hud.set(force=True, state="working", message=f"Got it: {text}"[:160])
                    self.flash_until = time.monotonic() + 1.6
                    return
        if vr.ends_session(text):
            self.pending = ""
            self.stop_ev.set()
            return
        if not self.pending and vr.instant_action(text) and (
                not self.focus.get("editable") or ok.decide(text, focus_ctx(self.focus))["kind"] == "command"):
            # an instant command never types into a text box; in a text box it needs the one-key rule to say "clear command"
            self._dispatch(text, {**self.focus, "editable": False})
            return
        prev = getattr(self, "pending_speaker", None)
        if self.pending and speaker is not None and prev is not None and \
                (prev.get("id"), prev.get("known")) != (speaker.get("id"), speaker.get("known")):
            self._flush_pending()                       # someone else started talking: theirs is a new request
        if not self.pending:
            self.pending_speaker = speaker
        self.pending = (self.pending + " " + text).strip()
        if vr.early_task(self.pending):
            # "message Sam on Teams ..." : start now; the rest of what you say refines it
            pend, self.pending = self.pending, ""
            self.task_started = True
            self._dispatch(pend, {**self.focus, "editable": False}, getattr(self, "pending_speaker", None))

    def _dispatch_flip(self, want: str):
        self.acted = True
        threading.Thread(target=lambda: self.d._flip_by_voice(want), daemon=True).start()

    def _flush_pending(self):
        if self.pending:
            text, self.pending = self.pending, ""
            self._dispatch(text, None, getattr(self, "pending_speaker", None))

    def finish(self, cancel: bool = False):
        self.cancel = cancel
        self.stop_ev.set()

    # ---- the session loop ----
    def _type_phrase(self, new_text: str):
        """Replace the current phrase's typed text with new_text (live correction)."""
        if not self.editable or DRY_RUN or self.mode == "voice":
            self.phrase_text = new_text
            return
        bs, suffix = dl.compute_text_diff(self.phrase_text, new_text)
        if bs or suffix:
            dl.emit_diff_wtype(bs, suffix)
        self.phrase_text = new_text

    def _identify(self, pcm: bytes) -> dict | None:
        """Who said this phrase (cheap, CPU); the last answer is kept for very short phrases."""
        if not getattr(self, "tracker_checked", True):
            self.tracker_checked = True
            try:
                self.tracker = vp.Tracker() if vp.active() else None
            except Exception as e:  # noqa: BLE001  (recognition is optional: never break voice)
                print(f"obuntu-voice: speaker recognition off: {e}", file=sys.stderr, flush=True)
        if getattr(self, "tracker", None) is None:
            return None
        try:
            before = (self.speaker or {}).get("id"), (self.speaker or {}).get("known")
            self.speaker = self.tracker.phrase(pcm)
            if self.speaker:
                self.hud.set(speaker=self.speaker.get("display_name") or "Guest")
                if (self.speaker.get("id"), self.speaker.get("known")) != before:   # their own words
                    self.vocab = vs.vocab_prompt(self.focus.get("context_tail", ""), self.speaker.get("vocab") or [])
        except Exception as e:  # noqa: BLE001
            print(f"obuntu-voice: speaker recognition failed: {e}", file=sys.stderr, flush=True)
        return self.speaker

    def _commit_phrase(self) -> str:
        text = ""
        if len(self.phrase) >= RATE // 2 * 2:
            self._identify(bytes(self.phrase))
            raw = self.d.transcribe(bytes(self.phrase), self.vocab + " " + self.committed[-200:], self.speaker)
            text = raw.strip() if self.mode == "voice" else dl.apply_voice_edits(raw)
            if text:
                sep = "" if not self.committed or text.startswith((",", ".", "!", "?", "\n")) or self.committed.endswith("\n") else " "
                self._type_phrase(sep + text)
                self.committed += sep + text
            else:
                self._type_phrase("")
        self.phrase = bytearray()
        self.phrase_text = ""
        self.hud.set(text=self.committed[-120:])
        return text

    def _run(self):
        t0 = time.monotonic()
        ambient: list[float] = []
        last_voice = 0.0
        heard = False
        last_preview = 0.0
        voice = self.mode == "voice"
        pause_commit = float(ve.setting("voice_pause") or PAUSE_COMMIT) if voice else PAUSE_COMMIT
        followup = float(ve.setting("followup_seconds") or 0) if voice else 0.0
        # Silero VAD + Smart Turn when installed (voice sessions only): waits through a pause mid-sentence, answers fast at a real end.
        eot = vt.EndOfTurn.load() if voice and ve.setting("turn_detection") != "off" else None
        if voice and vs.get("speak_replies"):
            try:
                from voice import speak as vsp
                vsp.warm()                                           # load the voice while you are still talking
            except Exception:  # noqa: BLE001
                pass
        ducker = vd.Ducker.from_settings() if voice else None       # setting duck_media (off by default)
        if ducker is not None:
            ducker.duck()
        assert self.proc and self.proc.stdout
        try:
            while not self.stop_ev.is_set() and time.monotonic() - t0 < MAX_SEC:
                buf = self.proc.stdout.read(CHUNK * 2)
                if not buf:
                    break
                samples = array.array("h")
                samples.frombytes(buf[: len(buf) // 2 * 2])
                rms = math.sqrt(sum(s * s for s in samples) / max(1, len(samples)))
                if len(ambient) < 5:
                    ambient.append(rms)
                floor = max(220.0, (sum(ambient) / len(ambient)) * 2.2)
                level = min(1.0, math.log10(1 + rms / 30) / 3)
                self.levels = (self.levels + [round(level, 3)])[-28:]
                now = time.monotonic()
                if ducker is not None:
                    ducker.refresh()
                speaking = rms >= floor
                if eot is not None:
                    try:
                        speaking = eot.feed(buf) or (speaking and not eot.heard)    # the VAD decides once it has heard speech
                    except Exception:  # noqa: BLE001
                        eot = None                                                 # a broken model never stops listening
                if speaking:
                    last_voice, heard = now, True
                    if voice and now - self.last_speak_note > 0.5:
                        self.last_speak_note = now
                        am.set_speaking(True, time.time())
                if heard:
                    self.phrase += buf
                ready = self.d.model_ready.is_set()
                if self.busy or now < self.flash_until:
                    self.hud.set(level=level, levels=self.levels)          # keep the result on screen
                else:
                    self.hud.set(state="listening" if ready else "loading", level=level, levels=self.levels,
                                 seconds=int(now - t0), device=self.d.device,
                                 message=("" if ready else "Loading voice model… keep talking")
                                 or ("Listening for the next thing…" if self.acted else ""))
                if voice and self.pending and not self.phrase and (
                        eot.done(legacy_pause=1.2) if eot is not None and not speaking else now - last_voice >= 1.2):
                    self._flush_pending()           # a longer request is finished: run it, keep listening
                if self.autostop and not self.stop_ev.is_set():
                    if followup > 0 and self.acted:
                        if (now - last_voice >= followup and not self.busy and self.cmd_q.empty()
                                and not self.phrase and not self.pending):
                            self.stop_ev.set()      # follow-up window over
                    elif heard and now - last_voice >= 1.2:
                        self.stop_ev.set()          # wake session: the request is over
                    elif not heard and not self.committed and now - t0 > 6:
                        self.cancel = True          # woken but nothing said
                        self.stop_ev.set()
                if not ready or not self.phrase:
                    continue
                if not speaking and (eot.done(legacy_pause=pause_commit) if eot is not None else now - last_voice >= pause_commit):
                    said = self._commit_phrase()
                    heard = False
                    if voice:
                        self._voice_phrase(said)
                elif now - last_preview >= PREVIEW_EVERY and len(self.phrase) > RATE:
                    last_preview = now
                    preview = dl.apply_voice_edits(self.d.transcribe(bytes(self.phrase), self.vocab + " " + self.committed[-200:], self.speaker))
                    sep = "" if not self.committed else " "
                    self._type_phrase((sep + preview) if preview else "")
                    self.hud.set(text=(self.committed + (sep + preview if preview else ""))[-120:])
        finally:
            if ducker is not None:
                ducker.restore()
            if voice:
                am.set_speaking(False)
            vs.play_cue("stop")
            if self.proc.poll() is None:
                self.proc.terminate()
                try:
                    self.proc.wait(timeout=1)
                except subprocess.TimeoutExpired:
                    self.proc.kill()
        if self.cancel:
            self._type_phrase("")       # remove the unfinished phrase
            self.hud.set(force=True, state="done", message="Cancelled", level=0.0)
        elif self.mode == "voice":
            if self.phrase:
                said = self._commit_phrase()
                if said and not vr.ends_session(said):
                    self.pending = (self.pending + " " + said).strip()
            self.cmd_q.join()                       # let instant commands finish in order
            self.cmd_q.put(None)
            if not self.busy:
                self.hud.set(force=True, state="finishing", message="Finishing…", level=0.0)
            dl.write_live_state(False, "idle", "", 0)
            self.d.last_used = time.monotonic()
            self.done.set()
            if self.acted and not self.pending:
                self.d._idle_later(4.0)
                return
            if self.pending.strip():
                try:
                    self.d.handle_text(self.pending.strip(), self.focus, "key", speaker=self.pending_speaker or self.speaker)
                except Exception as e:  # noqa: BLE001
                    print(f"obuntu-voice: {e}", file=sys.stderr, flush=True)
                    self.hud.set(force=True, state="error", message=f"Voice failed: {e}"[:160])
                    self.d._idle_later(4.0)
            elif self.committed.strip():           # only "thanks" / "that's all" was said
                self.hud.set(force=True, state="done", message="Okay", level=0.0)
                self.d._idle_later(1.5)
            else:
                self.hud.set(force=True, state="done" if self.d.model else "error",
                             message="Didn't catch any speech" if self.d.model else (self.d.model_error or "Voice model isn't installed")[:160])
                self.d._idle_later(2.5)
            return
        else:
            self.hud.set(force=True, state="finishing", message="Finishing…", level=0.0)
            if self.phrase:
                self._commit_phrase()
            if self.committed and not DRY_RUN:
                subprocess.run(["wl-copy"], input=self.committed, text=True,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            if self.committed.strip():
                vs.history_add({"kind": "text", "raw": self.committed, "text": self.committed, "cleanup": "none",
                                "app": self.focus.get("app", ""), "typed": bool(self.editable and not DRY_RUN),
                                "source": "dictate", **vp.history_tag(self.speaker)})
            msg = ("Test run: nothing typed" if DRY_RUN else f"Typed {len(self.committed)} characters" if self.editable else "Copied to clipboard") if self.committed \
                else ("Didn't catch any speech. Check the microphone level" if self.d.model is not None
                      else "Voice typing isn't installed yet")
            self.hud.set(force=True, state="done" if self.committed or self.d.model else "error",
                         message=msg, text=self.committed[-120:])
        dl.write_live_state(False, "idle", "", len(self.committed))
        self.d.last_used = time.monotonic()
        self.done.set()
        threading.Timer(2.2, lambda: (not (self.d.session and self.d.session.alive())) and self.hud.set(force=True, state="idle")).start()


def unlink_socket_if_ours(path, ino: int) -> bool:
    """Remove the socket file only if it is still the one this daemon bound. A daemon that is replaced
    (another one bound the same path) must not delete the newcomer's socket on its way out."""
    try:
        if os.stat(path).st_ino != ino:
            return False
        os.unlink(path)
        return True
    except OSError:
        return False


def serve():
    RUNTIME.mkdir(parents=True, exist_ok=True)
    try:
        SOCK.unlink()
    except FileNotFoundError:
        pass
    srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    srv.bind(str(SOCK))
    os.chmod(SOCK, 0o600)
    my_ino = os.stat(SOCK).st_ino
    srv.listen(4)
    srv.settimeout(5)
    d = Dictation()
    running = True

    def bye(*_a):
        nonlocal running
        running = False
    signal.signal(signal.SIGTERM, bye)
    signal.signal(signal.SIGINT, bye)

    while running:
        try:
            conn, _ = srv.accept()
        except socket.timeout:
            for llm in (d.cleaner.llm if d.cleaner else None, d.assistant):
                if llm is not None:
                    llm.evict_if_idle()
            idle = not (d.session and d.session.alive())
            if idle and time.monotonic() - d.last_used > IDLE_EXIT:
                break
            continue
        except OSError:
            break
        with conn:
            conn.settimeout(2)
            try:
                data = b""
                while not data.endswith(b"\n") and len(data) < 16384:
                    chunk = conn.recv(4096)
                    if not chunk:
                        break
                    data += chunk
                line = data.decode(errors="ignore").strip()
            except OSError:
                continue
            cmd, _, arg = line.partition(" ")
            if cmd == "handle":
                # wake-word hand-off: answer now, act in the background
                try:
                    req = json.loads(arg)
                    text = req.get("text", "")
                    speaker = vp.resolve(req.get("speaker")) if req.get("speaker") is not None else None
                except (ValueError, AttributeError, TypeError):
                    text, speaker = "", None
                threading.Thread(target=d.handle_text, args=(text, None, "wake"), kwargs={"speaker": speaker},
                                 daemon=True).start()
                try:
                    conn.sendall(b"handling\n")
                except OSError:
                    pass
                continue
            reply = {"start": d.start, "stop": d.stop, "toggle": d.toggle, "status": d.status,
                     "cancel": lambda: d.stop(cancel=True), "vtoggle": d.vtoggle, "flip": d.flip,
                     "undo": d.undo, "stop-action": d.stop_action, "unload": d.unload_llms,
                     "vstart": lambda: d.start(mode="voice", autostop=(arg == "wake"))}.get(cmd)
            if cmd in ("approve", "deny"):          # the owner's approval card (voice profiles)
                try:
                    conn.sendall((d.decide_approval(arg.strip(), cmd) + "\n").encode())
                except OSError:
                    pass
                continue
            if cmd == "quit":
                conn.sendall(b"bye\n")
                break
            try:
                conn.sendall(((reply() if reply else f"unknown command: {cmd}") + "\n").encode())
            except OSError:
                pass
    if d.session and d.session.alive():
        d.session.finish()
        d.session.done.wait(10)
    unlink_socket_if_ours(SOCK, my_ino)
    for llm in (d.cleaner.llm if d.cleaner else None, d.assistant):
        if llm:
            llm.close()           # stop a llama-server we started (frees GPU memory)
    d.hud.set(force=True, state="idle")


if __name__ == "__main__":
    serve()
