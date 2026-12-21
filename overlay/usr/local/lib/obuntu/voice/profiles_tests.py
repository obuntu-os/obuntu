"""Tests for voice profiles: several people, who is speaking, per-person replies and permissions.
No microphone, no speaker model and nothing is run: a fake embedding backend turns synthetic
tones into embeddings (each "person" speaks at their own pitch), WAVs are generated here."""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import math
import os
import pathlib
import queue
import stat
import struct
import tempfile
import threading
import time
import unittest
import wave
from unittest import mock

from voice import enrol as en
from voice import profiles as vp

RATE = 16000


def tone(freq: float, seconds: float = 2.0, amp: float = 0.3, lead: float = 0.3) -> bytes:
    """Synthetic 'speech': a tone with a little silence around it (16 kHz s16 mono PCM)."""
    out = bytearray()
    n_lead = int(lead * RATE)
    for i in range(int(seconds * RATE) + 2 * n_lead):
        v = 0.0 if i < n_lead or i >= n_lead + int(seconds * RATE) else amp * math.sin(2 * math.pi * freq * i / RATE)
        out += struct.pack("<h", max(-32768, min(32767, int(v * 32767))))
    return bytes(out)


def write_wav(path: pathlib.Path, pcm: bytes) -> str:
    with wave.open(str(path), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(RATE)
        w.writeframes(pcm)
    return str(path)


class FakeBackend:
    """Embedding = a bump at the tone's pitch (zero-crossing rate): same pitch, same 'voice'."""
    name = "fake test backend"
    DIMS = 24

    def embed(self, pcm: bytes):
        n = len(pcm) // 2
        if n < 0.8 * RATE:
            return None
        s = struct.unpack(f"<{n}h", pcm[: n * 2])
        loud = [x for x in s if abs(x) > 200]
        if len(loud) < 0.5 * RATE:
            return None
        zc = sum(1 for a, b in zip(loud, loud[1:]) if (a < 0) != (b < 0))
        f = zc / 2 / (len(loud) / RATE)
        c = f / 60.0
        return [math.exp(-((i - c) ** 2) / 1.5) for i in range(self.DIMS)]


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        d = pathlib.Path(self.tmp.name)
        rt = d / "run"
        rt.mkdir(mode=0o700)
        self.patches = [
            mock.patch.object(vp, "ROOT", d / "voice-profiles"),
            mock.patch.object(vp, "RUNTIME", rt),
            mock.patch.object(vp, "SPEAKER_FILE", rt / "voice-speaker.json"),
            mock.patch.object(vp, "TASK_OWNER_FILE", rt / "voice-task-owner.json"),
            mock.patch.object(vp, "BACKEND", FakeBackend()),
            mock.patch.object(en, "LEVEL_FILE", rt / "voice-enrol.json"),
            mock.patch.object(en, "STOP_FILE", rt / "voice-enrol.stop"),
        ]
        from voice import store as vs
        self.patches += [mock.patch.object(vs, "DATA", d / "voice"), mock.patch.object(vs, "HISTORY", d / "voice/history.jsonl"),
                         mock.patch.object(vs, "CONFIG", d / "voice.json")]
        for p in self.patches:
            p.start()
        vp._mean_cache.clear()
        self.dir = d

    def tearDown(self):
        for p in self.patches:
            p.stop()
        vp._mean_cache.clear()
        self.tmp.cleanup()

    def enrol(self, name: str, freq: float, role: str | None = None, takes: int = 4) -> dict:
        p = vp.create(name, role)
        prog = en.start(p["id"])
        for i in range(takes):
            pid = prog["next"]["id"]
            wav = write_wav(self.dir / f"{p['id']}-{i}.wav", tone(freq, 1.6 + 0.1 * i))
            take = en.record_prompt(p["id"], pid, source_wav=wav)
            self.assertEqual(take["status"], "ok", take["quality"])
            prog = take["progress"]
        res = en.finish(p["id"])
        self.assertTrue(res["ok"], res)
        return vp.get(p["id"])


class ProfileCrudTests(Base):
    def test_first_is_owner_then_members(self):
        a = vp.create("Priya")
        b = vp.create("Sam")
        c = vp.create("Alex", "guest")
        self.assertEqual((a["role"], b["role"], c["role"]), ("owner", "member", "guest"))
        self.assertTrue(all(a["permissions"].values()))
        self.assertFalse(b["permissions"]["allow_sensitive"])
        self.assertTrue(b["permissions"]["allow_pilot"])
        self.assertFalse(any(c["permissions"].values()))
        self.assertEqual(a["respond"]["address_as"], "Priya")
        self.assertEqual([p["id"] for p in vp.list_profiles()], [a["id"], b["id"], c["id"]])
        with self.assertRaises(ValueError):
            vp.create("priya")                         # names are unique (case-insensitive)
        with self.assertRaises(ValueError):
            vp.create("   ")

    def test_update_and_validation(self):
        a = vp.create("Priya")
        b = vp.create("Sam")
        b = vp.update(b["id"], style="friendly", address_as="Sammy", language="de", allow_sensitive="on",
                      vocab="Kubernetes, Obsidian")
        self.assertEqual(b["respond"], {"address_as": "Sammy", "style": "friendly", "language": "de"})
        self.assertTrue(b["permissions"]["allow_sensitive"])
        self.assertEqual(b["asr"]["vocab"], ["Kubernetes", "Obsidian"])
        for bad in ({"style": "loud"}, {"role": "admin"}, {"language": "english!"}, {"allow_pilot": "maybe"}):
            with self.assertRaises(ValueError, msg=bad):
                vp.update(b["id"], **bad)
        with self.assertRaises(KeyError):
            vp.update(b["id"], colour="red")
        with self.assertRaises(ValueError):
            vp.update(a["id"], role="guest")           # the only owner can't be demoted
        with self.assertRaises(ValueError):
            vp.update(a["id"], allow_pilot="off")      # the owner can always do everything
        vp.update(b["id"], role="owner")
        self.assertEqual(vp.update(a["id"], role="guest")["role"], "guest")
        g = vp.get(a["id"])
        self.assertFalse(any(g["permissions"].values()))   # a role change resets permissions

    def test_file_modes(self):
        a = self.enrol("Priya", 150)
        d = vp.ROOT / a["id"]
        self.assertEqual(stat.S_IMODE(vp.ROOT.stat().st_mode), 0o700)
        self.assertEqual(stat.S_IMODE(d.stat().st_mode), 0o700)
        for f in ("profile.json", "embeddings.json", "enrol/prompts.jsonl", "enrol/takes.jsonl"):
            self.assertEqual(stat.S_IMODE((d / f).stat().st_mode), 0o600, f)
        for w in (d / "enrol/recordings").iterdir():
            self.assertEqual(stat.S_IMODE(w.stat().st_mode), 0o600, w)
        self.assertEqual(stat.S_IMODE((d / "enrol/recordings").stat().st_mode), 0o700)

    def test_delete_wipes_everything(self):
        a = self.enrol("Priya", 150)
        b = self.enrol("Sam", 330)
        vp.publish(vp.identify(FakeBackend().embed(tone(330))))
        self.assertEqual(vp.current_speaker()["id"], b["id"])
        self.assertTrue(vp.delete(b["id"]))
        self.assertFalse((vp.ROOT / b["id"]).exists())
        self.assertIsNone(vp.current_speaker())            # the speaker file named them: cleared
        self.assertEqual([p["id"] for p in vp.list_profiles()], [a["id"]])
        self.assertFalse(vp.delete(b["id"]))
        with self.assertRaises(KeyError):
            vp.get("../etc")

    def test_deleting_the_owner_hands_over(self):
        a = vp.create("Priya")
        b = vp.create("Sam")
        vp.create("Alex", "guest")
        vp.delete(a["id"])
        self.assertEqual(vp.get(b["id"])["role"], "owner")


class IdentifyTests(Base):
    def test_synthetic_embeddings(self):
        a = {"id": "priya", "display_name": "Priya", "role": "owner", "created": 0,
             "respond": {"address_as": "Priya", "style": "short", "language": "auto"},
             "permissions": dict(vp.DEFAULT_PERMS["owner"]), "asr": {"vocab": [], "adapter": None}}
        b = {**a, "id": "sam", "display_name": "Sam", "role": "member", "permissions": dict(vp.DEFAULT_PERMS["member"]),
             "respond": {"address_as": "Sam", "style": "friendly", "language": "auto"}}
        cands = [(a, [1.0, 0.0, 0.0], 0.45), (b, [0.0, 1.0, 0.0], 0.45)]
        r = vp.identify([0.9, 0.1, 0.05], cands)
        self.assertEqual((r["id"], r["known"], r["role"]), ("priya", True, "owner"))
        self.assertGreater(r["p"], 0.9)
        r = vp.identify([0.1, 0.1, 1.0], cands)           # nobody we know
        self.assertFalse(r["known"])
        self.assertEqual(r["role"], "guest")
        self.assertFalse(any(r["permissions"].values()))
        r = vp.identify([0.7, 0.68, 0.0], cands)          # sounds like both: not sure = unknown
        self.assertFalse(r["known"])
        self.assertIn("not sure", r["reason"])
        self.assertFalse(vp.identify([], cands)["known"])
        self.assertFalse(vp.identify([1, 0, 0], [])["known"])

    def test_threshold_calibration(self):
        self.assertEqual(vp.threshold_for({}), vp.THRESHOLD)
        self.assertEqual(vp.threshold_for({"self_mean": 0.9, "self_std": 0.01}), vp.THRESHOLD)    # capped
        self.assertEqual(vp.threshold_for({"self_mean": 0.5, "self_std": 0.1}), vp.THRESHOLD_MIN)  # floor

    def test_enrol_then_recognise_from_audio(self):
        a = self.enrol("Priya", 150)
        b = self.enrol("Sam", 330)
        self.assertTrue(vp.active())
        r = en.identify_file(write_wav(self.dir / "t1.wav", tone(152, 1.3)))
        self.assertEqual(r["id"], a["id"])
        r = en.identify_file(write_wav(self.dir / "t2.wav", tone(325, 2.5)))
        self.assertEqual(r["id"], b["id"])
        r = en.identify_file(write_wav(self.dir / "t3.wav", tone(900, 2.0)))
        self.assertFalse(r["known"])                       # a stranger gets guest behaviour
        r = en.identify_file(write_wav(self.dir / "t4.wav", tone(150, 0.4)))
        self.assertFalse(r["known"])                       # too short to tell

    def test_tracker_keeps_speaker_for_short_phrases_and_switches_people(self):
        a = self.enrol("Priya", 150)
        b = self.enrol("Sam", 330)
        t = vp.Tracker()
        self.assertTrue(t.on)
        self.assertEqual(t.phrase(tone(150, 1.5))["id"], a["id"])
        self.assertEqual(t.phrase(tone(150, 0.3))["id"], a["id"])   # "yes": too short, same person
        self.assertEqual(t.phrase(tone(330, 1.5))["id"], b["id"])   # someone else spoke up
        self.assertEqual(vp.current_speaker()["id"], b["id"])

    def test_no_backend_means_off(self):
        self.enrol("Priya", 150)
        with mock.patch.object(vp, "BACKEND", None), \
                mock.patch("voice.speaker.backend", return_value=None), \
                mock.patch("voice.speaker.status", return_value={"available": False, "model": "", "path": "", "reason": "x"}):
            self.assertFalse(vp.active())
            self.assertFalse(vp.Tracker().on)
            self.assertIsNone(vp.Tracker().phrase(tone(150)))

    def test_switched_off_in_settings(self):
        self.enrol("Priya", 150)
        from voice import store as vs
        vs.update(speaker_id=False)
        self.assertFalse(vp.active())


class EnrolTests(Base):
    def test_prompts_resumable_and_quality(self):
        p = vp.create("Priya")
        vp.update(p["id"], vocab=["Kubernetes"])
        prog = en.start(p["id"])
        self.assertEqual(prog["total"], 30)
        prompts = en.read_prompts(vp.ROOT / p["id"] / "enrol")
        self.assertEqual(len({x["text"] for x in prompts}), 30)
        self.assertTrue({"command", "phonetic", "app", "number", "vocab"} <= {x["category"] for x in prompts})
        self.assertTrue(any("Kubernetes" in x["text"] for x in prompts))
        self.assertEqual([x["split"] for x in prompts].count("heldout"), 3)
        first = prog["next"]["id"]
        quiet = en.record_prompt(p["id"], first, source_wav=write_wav(self.dir / "q.wav", tone(150, amp=0.005)))
        self.assertEqual(quiet["status"], "rerecord")
        self.assertTrue(any(x.startswith("too quiet") for x in quiet["quality"]["problems"]))
        loud = en.record_prompt(p["id"], first, source_wav=write_wav(self.dir / "l.wav", tone(150, amp=1.4)))
        self.assertTrue(any(x.startswith("too loud") for x in loud["quality"]["problems"]))
        silent = en.record_prompt(p["id"], first, source_wav=write_wav(self.dir / "s.wav", b"\0\0" * RATE * 2))
        self.assertEqual(silent["status"], "rerecord")
        self.assertEqual(en.progress(p["id"])["next"]["id"], first)     # still waiting for a good take
        self.assertTrue(en.progress(p["id"])["last_problem"])
        ok = en.record_prompt(p["id"], first, source_wav=write_wav(self.dir / "g.wav", tone(150)))
        self.assertEqual(ok["status"], "ok")
        self.assertEqual(en.start(p["id"])["done"], 1)                  # resumes, keeps the list
        en.skip(p["id"], en.progress(p["id"])["next"]["id"])
        self.assertEqual(en.progress(p["id"])["done"], 2)
        self.assertEqual(en.more(p["id"])["total"], 70)

    def test_recording_stops_after_speech(self):
        p = vp.create("Priya")
        prog = en.start(p["id"])
        pcm = tone(150, 1.5) + b"\0\0" * RATE * 4                        # 1.5 s talk then 4 s silence
        take = en.record_prompt(p["id"], prog["next"]["id"], source_wav=write_wav(self.dir / "x.wav", pcm))
        self.assertLess(take["quality"]["seconds"], 3.5)
        self.assertEqual(take["status"], "ok")

    def test_finish_needs_takes_and_model(self):
        p = vp.create("Priya")
        en.start(p["id"])
        self.assertFalse(en.finish(p["id"])["ok"])
        with mock.patch.object(vp, "BACKEND", None), \
                mock.patch("voice.speaker.status", return_value={"available": False, "model": "", "path": "", "reason": "missing"}):
            for i in range(3):
                nxt = en.progress(p["id"])["next"]["id"]
                en.record_prompt(p["id"], nxt, source_wav=write_wav(self.dir / f"f{i}.wav", tone(150)))
            res = en.finish(p["id"])
            self.assertFalse(res["ok"])
            self.assertTrue(res.get("need_model"))


def route(payload: str, action: dict) -> dict:
    return {"kind": "command", "payload": payload, "action": action, "forced": True, "score": 1.0, "text": payload,
            "reason": "test"}


QUICK_VOL = {"type": "quick", "argv": ["wpctl", "set-volume", "@DEFAULT_AUDIO_SINK@", "10%+"], "say": "Volume up"}
QUICK_DARK = {"type": "quick", "argv": ["obuntu-theme-set", "--mode", "dark"], "say": "Switching to dark mode"}


class PermissionTests(Base):
    def speakers(self):
        owner = vp._speaker_from(vp.get(vp.create("Priya")["id"]), 0.8, 0.3, 0.45)
        member = vp._speaker_from(vp.get(vp.create("Sam")["id"]), 0.8, 0.3, 0.45)
        guest = vp._speaker_from(vp.get(vp.create("Alex", "guest")["id"]), 0.8, 0.3, 0.45)
        return owner, member, guest, vp.unknown(0.2)

    def test_categories(self):
        self.assertEqual(vp.categories(route("volume up", QUICK_VOL)), [])
        self.assertEqual(vp.categories(route("dark mode", QUICK_DARK)), ["settings"])
        self.assertEqual(vp.categories(route("what's the time", {"type": "ask", "question": "x", "local": "time"})), [])
        self.assertEqual(sorted(vp.categories(route("send an email to my manager", {"type": "agent", "goal": "send an email to my manager"}))),
                         ["pilot", "sensitive"])
        self.assertEqual(vp.categories(route("tidy my desktop", {"type": "agent", "goal": "tidy my desktop"})), ["pilot"])
        for g in ("buy a new charger", "post this on my blog", "delete the old photos", "order me a pizza", "message my manager"):
            self.assertIn("sensitive", vp.categories(route(g, {"type": "agent", "goal": g})), g)
        self.assertEqual(vp.categories({"kind": "text", "payload": "send it by friday"}), [])

    def test_gate(self):
        owner, member, guest, stranger = self.speakers()
        send = route("send an email to my manager", {"type": "agent", "goal": "send an email to my manager"})
        tidy = route("tidy my desktop", {"type": "agent", "goal": "tidy my desktop"})
        dark = route("dark mode", QUICK_DARK)
        vol = route("volume up", QUICK_VOL)
        self.assertEqual(vp.check(owner, send)["decision"], "allow")
        self.assertEqual(vp.check(None, send)["decision"], "allow")          # recognition off: as before
        c = vp.check(member, send)
        self.assertEqual((c["decision"], c["needs"]), ("approve", ["sensitive"]))
        self.assertIn("Sam needs the owner's OK", c["message"])
        self.assertEqual(vp.check(member, tidy)["decision"], "allow")
        self.assertEqual(vp.check(member, dark)["decision"], "allow")
        for who in (guest, stranger):
            self.assertEqual(vp.check(who, vol)["decision"], "allow")         # harmless things just happen
            self.assertEqual(vp.check(who, dark)["decision"], "approve")
            self.assertEqual(vp.check(who, tidy)["decision"], "approve")
            self.assertEqual(sorted(vp.check(who, send)["needs"]), ["pilot", "sensitive"])
        self.assertIn("This voice", vp.check(stranger, send)["message"])
        vp.update(member["id"], allow_sensitive=True)
        self.assertEqual(vp.check(vp.resolve({"id": member["id"], "score": 0.8}), send)["decision"], "allow")
        # a stranger claiming extra permissions in the hand-off gets them from disk, not the message
        fake = vp.resolve({"id": guest["id"], "score": 0.9, "permissions": {"allow_sensitive": True}})
        self.assertEqual(vp.check(fake, send)["decision"], "approve")
        self.assertFalse(vp.resolve({"id": "", "score": 0.1})["known"])
        self.assertFalse(vp.resolve({"id": "nobody", "score": 0.9})["known"])

    def test_amend_rules(self):
        owner, member, guest, stranger = self.speakers()
        self.assertTrue(vp.may_amend(owner, {"id": member["id"], "known": True}))
        self.assertTrue(vp.may_amend(member, {"id": member["id"], "known": True}))
        self.assertFalse(vp.may_amend(member, {"id": owner["id"], "known": True}))
        self.assertFalse(vp.may_amend(guest, {"id": owner["id"], "known": True}, "scrap that"))
        self.assertFalse(vp.may_amend(stranger, {"id": owner["id"], "known": True}, "no, make it Priya instead"))
        self.assertTrue(vp.may_amend(stranger, {"id": owner["id"], "known": True}, "stop"))   # "stop" always works
        self.assertTrue(vp.may_amend(None, {"id": owner["id"], "known": True}))
        self.assertTrue(vp.may_amend(guest, None))

    def test_spoken_approval_only_from_the_owner(self):
        owner, member, guest, stranger = self.speakers()
        self.assertEqual(vp.spoken_decision("yes, go ahead", {**owner, "p": 0.97}), "approve")
        self.assertEqual(vp.spoken_decision("Hey Obuntu, approve", {**owner, "p": 0.97}), "approve")
        self.assertEqual(vp.spoken_decision("no", {**owner, "p": 0.97}), "deny")
        self.assertEqual(vp.spoken_decision("yes", {**owner, "p": 0.6}), "")      # not sure it's them
        self.assertEqual(vp.spoken_decision("yes", member), "")
        self.assertEqual(vp.spoken_decision("yes", stranger), "")
        self.assertEqual(vp.spoken_decision("open firefox", {**owner, "p": 0.99}), "")


class RespondTests(Base):
    def test_personalise_and_persona(self):
        p = vp._speaker_from(vp.get(vp.create("Priya")["id"]), 0.8, 0.3, 0.45)
        self.assertEqual(vp.personalise("Volume up", p), "Volume up, Priya")
        self.assertEqual(vp.done_word(p), "Done, Priya")
        self.assertEqual(vp.personalise("Volume up", None), "Volume up")
        self.assertEqual(vp.personalise("Volume up", vp.unknown()), "Volume up")
        f = {**p, "style": "friendly"}
        self.assertIn("All done, Priya!", vp.personalise("Volume up", f))
        self.assertTrue(vp.personalise("Couldn't run it", f, ok=False).startswith("Sorry Priya"))
        self.assertIn("one short sentence", vp.persona_prompt(p))
        self.assertIn("'de'", vp.persona_prompt({**p, "style": "detailed", "language": "de"}))
        self.assertEqual(vp.persona_prompt(vp.unknown()), "")

    def test_speaker_file_for_pilot(self):
        p = vp._speaker_from(vp.get(vp.create("Priya")["id"]), 0.8, 0.3, 0.45)
        vp.publish(p)
        self.assertEqual(stat.S_IMODE(vp.SPEAKER_FILE.stat().st_mode), 0o600)
        cur = vp.current_speaker()
        self.assertEqual((cur["id"], cur["display_name"], cur["role"]), (p["id"], "Priya", "owner"))
        self.assertGreater(cur["p"], 0.5)
        self.assertNotIn("vocab", cur)
        env = vp.speaker_env(p)
        self.assertEqual(env["OBUNTU_VOICE_SPEAKER_ID"], p["id"])
        self.assertEqual(env["OBUNTU_VOICE_SPEAKER"], str(vp.SPEAKER_FILE))
        self.assertEqual(vp.speaker_env(vp.unknown())["OBUNTU_VOICE_SPEAKER_ROLE"], "unknown")
        self.assertEqual(vp.history_tag(p)["speaker"], p["id"])
        self.assertEqual(vp.history_tag(vp.unknown())["speaker"], "unknown")


class DaemonTests(Base):
    """The voice service's handle_text with a fake route/execute: approval card, names, history."""

    def setUp(self):
        super().setUp()
        from voice import dictate_daemon as dd
        self.dd = dd
        rt = self.dir / "run"
        self.patches2 = [mock.patch.object(dd, "RUNTIME", rt), mock.patch.object(dd, "HUD", rt / "dictate-hud.json"),
                         mock.patch.object(dd.ve, "make_classifier", return_value=None),
                         mock.patch.object(dd.ve, "setting", side_effect=lambda k: {"approval_seconds": 5.0, "grace_seconds": 0.1,
                                                                                     "followup_seconds": 0, "assistant_enabled": True}.get(k)),
                         mock.patch.object(dd, "DRY_RUN", True)]
        for p in self.patches2:
            p.start()
        self.d = dd.Dictation()
        self.d.cleaner = mock.Mock()
        self.d.assistant = mock.Mock()
        self.d._idle_later = lambda *_a: None
        self.ran = []

        def fake_exec(r, dry_run=False, assistant=None, persona="", env=None, allow_agent=True):
            self.ran.append({"route": r, "persona": persona, "env": env or {}})
            return {"ok": True, "say": "Working on it", "answer": "", "argv": []}
        self.patches2.append(mock.patch.object(dd.ve, "execute", side_effect=fake_exec))
        self.patches2[-1].start()
        self.owner = vp._speaker_from(vp.get(vp.create("Priya")["id"]), 0.8, 0.3, 0.45)
        self.owner["p"] = 0.97
        self.guest = vp._speaker_from(vp.get(vp.create("Alex", "guest")["id"]), 0.8, 0.3, 0.45)

    def tearDown(self):
        for p in self.patches2:
            p.stop()
        super().tearDown()

    def focus(self):
        return {"editable": False, "app": "", "password": False}

    def answer_card(self, how):
        """Wait for the approval card, then answer it like the panel / the owner would."""
        def go():
            for _ in range(200):
                if self.d.approval is not None:
                    break
                time.sleep(0.01)
            how(self.d.approval)
        t = threading.Thread(target=go)
        t.start()
        return t

    def history(self):
        from voice import store as vs
        return vs.history()

    def test_owner_runs_directly_and_is_named(self):
        res = self.d.handle_text("open firefox and read the news", self.focus(), "voice-live", speaker=self.owner)
        self.assertEqual(res, "command")
        self.assertEqual(len(self.ran), 1)
        self.assertEqual(self.ran[0]["env"]["OBUNTU_VOICE_SPEAKER_ID"], self.owner["id"])
        self.assertIn("Priya", self.d.hud.state["message"])
        self.assertEqual(self.history()[0]["speaker"], self.owner["id"])

    def test_guest_sensitive_declined_by_card(self):
        t = self.answer_card(lambda ap: self.d.decide_approval(ap.token, "deny"))
        res = self.d.handle_text("send an email to my manager saying I'm late", self.focus(), "voice-live", speaker=self.guest)
        t.join()
        self.assertEqual(res, "refused")
        self.assertEqual(self.ran, [])
        self.assertIn("Not done", self.d.hud.state["message"])
        self.assertIn("owner's OK", self.d.hud.state["message"])
        h = self.history()[0]
        self.assertEqual((h["speaker"], h["ok"]), (self.guest["id"], False))

    def test_guest_sensitive_approved_by_card_token_only(self):
        def approve(ap):
            self.assertEqual(self.d.decide_approval("wrong-token", "approve"), "no such request")
            self.assertEqual(self.d.hud.state["state"], "approval")
            self.d.decide_approval(ap.token, "approve")
        t = self.answer_card(approve)
        res = self.d.handle_text("send an email to my manager saying I'm late", self.focus(), "voice-live", speaker=self.guest)
        t.join()
        self.assertEqual(res, "command")
        self.assertEqual(len(self.ran), 1)

    def test_owner_approves_by_voice(self):
        t = self.answer_card(lambda ap: self.d.handle_text("yes, go ahead", self.focus(), "wake", speaker=self.owner))
        res = self.d.handle_text("buy a new phone charger", self.focus(), "voice-live", speaker=vp.unknown(0.2))
        t.join()
        self.assertEqual(res, "command")

    def test_guest_cannot_approve_own_request_by_voice(self):
        def try_self(ap):
            self.assertEqual(vp.spoken_decision("yes, go ahead", self.guest), "")
            self.assertFalse(ap.event.is_set())
            self.d.decide_approval(ap.token, "deny")
        t = self.answer_card(try_self)
        res = self.d.handle_text("delete my old photos", self.focus(), "voice-live", speaker=self.guest)
        t.join()
        self.assertEqual(res, "refused")

    def test_no_recognition_no_gate(self):
        res = self.d.handle_text("send an email to my manager", self.focus(), "voice-live", speaker=None)
        self.assertEqual(res, "command")
        self.assertEqual(len(self.ran), 1)


class SessionAmendTests(Base):
    """A guest can't change or cancel the owner's running Pilot task; "stop" always works."""

    def setUp(self):
        super().setUp()
        from computer import amend
        from voice import dictate_daemon as dd
        self.am = amend
        rt = self.dir / "run"
        self.p2 = [mock.patch.object(amend, n, rt / f) for n, f in
                   (("AMEND", "amend.jsonl"), ("CURSOR", "amend.cursor"), ("SPEAKING", "speaking.json"))]
        self.p2.append(mock.patch.object(amend, "task_running", return_value=True))
        for p in self.p2:
            p.start()
        owner = vp._speaker_from(vp.get(vp.create("Priya")["id"]), 0.8, 0.3, 0.45)
        vp.set_task_owner(owner)
        s = dd.Session.__new__(dd.Session)
        s.focus = {"editable": True, "app": "x"}
        s.pending, s.acted, s.busy, s.flash_until = "", False, False, 0.0
        s.task_started, s.last_speak_note = False, 0.0
        s.hud = mock.Mock()
        s.cmd_q = queue.Queue()
        s.stop_ev = threading.Event()
        s.speaker = vp.unknown(0.1)
        self.s = s

    def tearDown(self):
        for p in self.p2:
            p.stop()
        super().tearDown()

    def posted(self):
        return [i["kind"] for i in self.am._read_all()]

    def test_guest_cannot_amend_or_cancel(self):
        self.s._voice_phrase("no, make it Sam instead")
        self.s._voice_phrase("scrap that")
        self.assertEqual(self.posted(), [])
        self.assertIn("can change that task", self.s.hud.set.call_args.kwargs["message"])

    def test_stop_always_works(self):
        self.s._voice_phrase("stop it")
        self.assertEqual(self.posted(), ["cancel"])

    def test_owner_can_amend(self):
        self.s.speaker = vp.resolve({"id": vp.list_profiles()[0]["id"], "score": 0.9})
        self.s._voice_phrase("no, make it Sam instead")
        self.assertEqual(self.posted(), ["amend"])

    def test_different_speaker_starts_a_new_request(self):
        owner = vp.resolve({"id": vp.list_profiles()[0]["id"], "score": 0.9})
        with mock.patch.object(self.am, "task_running", return_value=False):
            self.s.speaker = owner
            self.s._voice_phrase("I want the")
            self.s.speaker = vp.unknown(0.1)
            self.s._voice_phrase("weather for tomorrow")
            text, focus = self.s.cmd_q.get_nowait()
        self.assertEqual(text, "I want the")
        self.assertEqual(focus["_speaker"]["id"], owner["id"])
        self.assertEqual(self.s.pending, "weather for tomorrow")
        self.assertFalse(self.s.pending_speaker["known"])


class SessionIdentifyTests(Base):
    def test_each_phrase_is_identified_and_uses_that_persons_words(self):
        from voice import dictate_daemon as dd
        a = self.enrol("Priya", 150)
        vp.update(a["id"], vocab=["Kubernetes"])
        self.enrol("Sam", 330)
        s = dd.Session.__new__(dd.Session)
        s.focus, s.hud, s.speaker, s.tracker, s.tracker_checked = {"context_tail": ""}, mock.Mock(), None, None, False
        s.vocab = ""
        self.assertEqual(s._identify(tone(150))["display_name"], "Priya")
        self.assertIn("Kubernetes", s.vocab)
        s.hud.set.assert_called_with(speaker="Priya")
        self.assertEqual(s._identify(tone(330))["display_name"], "Sam")
        self.assertNotIn("Kubernetes", s.vocab)
        self.assertEqual(s._identify(tone(900))["known"], False)
        s.hud.set.assert_called_with(speaker="Guest")


class TuneLightTests(Base):
    """On-device tuning without PyTorch (voice/tune_light.py): synthetic WAVs, a fake recogniser,
    no network, no microphone. Learn on train prompts, judge on held-out ones, roll back if not better."""

    def record_all(self, name: str = "Priya", total: int = 70) -> dict:
        p = vp.create(name)
        prog = en.start(p["id"], count=total)
        n = 0
        while prog.get("next"):
            wav = write_wav(self.dir / f"t{n}.wav", tone(150 + n % 7, 2.6))
            take = en.record_prompt(p["id"], prog["next"]["id"], source_wav=wav)
            self.assertEqual(take["status"], "ok", take["quality"])
            prog = take["progress"]
            n += 1
        return p

    def fake(self, pid: str, mode: str):
        from collections import Counter
        takes = en.good_takes(pid)
        text_of = {str(w): p["text"] for w, p in takes}
        train_c = Counter(w for _p, m in takes if m.get("split") != "heldout"
                          for w in m["text"].lower().split() if len(w) > 3 and w.isalpha())
        held_c = Counter(w for _p, m in takes if m.get("split") == "heldout"
                         for w in m["text"].lower().split() if len(w) > 3 and w.isalpha())
        shared = [w for w, n in train_c.most_common() if n >= 2 and held_c.get(w, 0) >= 1]
        if shared:
            word = shared[0]
        else:
            # Fallback if a random prompt draw shares no >3-char alpha word across splits:
            # pick the most common alpha word of length >= 2 present in both train (>=2) and heldout (>=1).
            t2 = Counter(w for _p, m in takes if m.get("split") != "heldout"
                         for w in m["text"].lower().split() if len(w) >= 2 and w.isalpha())
            h2 = Counter(w for _p, m in takes if m.get("split") == "heldout"
                         for w in m["text"].lower().split() if len(w) >= 2 and w.isalpha())
            word = next((w for w, n in t2.most_common() if n >= 2 and h2.get(w, 0) >= 1),
                        t2.most_common(1)[0][0])
        calls = {"n": 0}

        def transcribe(path, prompt=""):
            t = text_of[str(path)]
            if mode == "perfect":
                return t
            if mode == "systematic":     # always mishears one word, unless the prompt carries it
                return t if word in prompt.split() or word + "," in prompt.split() else \
                    " ".join("zzq" if w.lower() == word else w for w in t.split())
            calls["n"] += 1              # random, never repeating mistakes
            return " ".join(f"junk{calls['n']}_{i}" if i % 3 == 0 else w for i, w in enumerate(t.split()))
        return transcribe, word

    def test_end_to_end_improves_and_is_adopted(self):
        from voice import tune_light as tl
        from voice import tune_asr as ta
        p = self.record_all()
        pid = p["id"]
        self.assertTrue(ta.readiness(pid)["ready"], ta.readiness(pid))
        tr, word = self.fake(pid, "systematic")
        res = tl.run(pid, tr)
        self.assertEqual(res["state"], "done", res)
        self.assertGreater(res["wer_before"], res["wer_after"])
        self.assertTrue(res["adopted"])
        st = ta.status(pid)
        self.assertEqual(st["state"], "done")
        self.assertEqual({st["wer_before"], st["wer_after"]}, {res["wer_before"], res["wer_after"]})
        asr = vp.get(pid)["asr"]
        self.assertEqual(asr["corrections"].get("zzq"), word)
        speaker = vp._speaker_from(vp.get(pid), 0.9, 0.5, 0.5)
        self.assertEqual(vp.apply_corrections("a zzq here", speaker["corrections"]), f"a {word} here")
        self.assertEqual(vp.apply_corrections("zzqx stays", speaker["corrections"]), "zzqx stays")

    def test_no_improvement_rolls_back(self):
        from voice import tune_light as tl
        from voice import tune_asr as ta
        pid = self.record_all()["id"]
        vp.update(pid, vocab=["Keep"], corrections={"foo": "bar"})
        before = vp.get(pid)
        for mode in ("perfect", "random"):
            tr, _w = self.fake(pid, mode)
            res = tl.run(pid, tr)
            self.assertEqual(res["state"], "not-better", (mode, res))
            self.assertFalse(res["adopted"])
            self.assertEqual(ta.status(pid)["state"], "not-better")
            self.assertEqual(vp.get(pid)["asr"], before["asr"])          # profile untouched

    def test_not_enough_recordings_is_an_error_not_a_change(self):
        from voice import tune_light as tl
        from voice import tune_asr as ta
        pid = self.enrol("Sam", 200)["id"]
        res = tl.run(pid, lambda *_a: self.fail("must not transcribe"))
        self.assertEqual(res["state"], "error")
        self.assertEqual(ta.status(pid)["state"], "error")
        self.assertIn("minutes", ta.status(pid)["message"])

    def test_recordings_are_private_and_delete_wipes_everything(self):
        from voice import tune_light as tl
        pid = self.record_all()["id"]
        root = vp.ROOT / pid
        self.assertEqual(stat.S_IMODE(os.stat(root / "enrol").st_mode), 0o700)
        wavs = list((root / "enrol").rglob("*.wav"))
        self.assertTrue(wavs)
        self.assertTrue(all(stat.S_IMODE(os.stat(w).st_mode) == 0o600 for w in wavs[:5]))
        tr, _w = self.fake(pid, "systematic")
        tl.run(pid, tr)
        self.assertEqual(stat.S_IMODE(os.stat(root / "tune").st_mode), 0o700)
        self.assertEqual(stat.S_IMODE(os.stat(root / "tune/status.json").st_mode), 0o600)
        self.assertTrue(vp.delete(pid))
        self.assertFalse(root.exists())

    def test_rerecording_a_prompt_replaces_the_take(self):
        pid = vp.create("Priya")["id"]
        prog = en.start(pid)
        first = prog["next"]["id"]
        bad = en.record_prompt(pid, first, source_wav=write_wav(self.dir / "b.wav", b"\0\0" * RATE * 2))
        self.assertEqual(bad["status"], "rerecord")
        good = en.record_prompt(pid, first, source_wav=write_wav(self.dir / "g.wav", tone(150)))
        self.assertEqual(good["status"], "ok")
        again = en.record_prompt(pid, first, source_wav=write_wav(self.dir / "g2.wav", tone(160, 2.4)))   # re-record a good one
        self.assertEqual(again["status"], "ok")
        self.assertEqual(len([1 for _w, p in en.good_takes(pid) if p["id"] == first]), 1)

    def test_launch_falls_back_to_light_without_nvidia_or_torch(self):
        from voice import tune_asr as ta
        pid = self.record_all()["id"]
        with mock.patch.object(ta, "nvidia_available", return_value=False), \
                mock.patch.object(ta, "find_light_python", return_value=None), \
                mock.patch("subprocess.Popen") as popen:
            res = ta.launch(pid)
            self.assertFalse(res["ok"])
            self.assertIn("faster-whisper", res["message"])
            popen.assert_not_called()
        with mock.patch.object(ta, "nvidia_available", return_value=False), \
                mock.patch.object(ta, "find_light_python", return_value="/usr/bin/python3"), \
                mock.patch("subprocess.Popen") as popen:
            res = ta.launch(pid)
            self.assertTrue(res["ok"], res)
            argv = popen.call_args[0][0]
            self.assertTrue(any(a.endswith("tune_light.py") for a in argv))
            self.assertEqual(ta.status(pid)["state"], "running")

    def test_recorder_fallbacks_and_missing_tools(self):
        def which(avail):
            return lambda n: f"/usr/bin/{n}" if n in avail else None
        with mock.patch("shutil.which", which({"arecord", "ffmpeg"})):
            self.assertEqual(en.recorder_cmd()[0], "arecord")
        with mock.patch("shutil.which", which({"ffmpeg"})):
            self.assertEqual(en.recorder_cmd()[0], "ffmpeg")
        with mock.patch("shutil.which", which({"pw-record", "arecord"})):
            self.assertEqual(en.recorder_cmd()[0], "pw-record")
        pid = vp.create("Priya")["id"]
        first = en.start(pid)["next"]["id"]
        with mock.patch("shutil.which", which(set())):
            with self.assertRaises(RuntimeError) as cm:
                en.record_prompt(pid, first)
            self.assertIn("no recording tool", str(cm.exception))
        import json as _json
        self.assertEqual(_json.loads(en.LEVEL_FILE.read_text())["state"], "error")
        self.assertEqual(en.progress(pid)["done"], 0)

    def test_launcher_and_menu_entry_are_shipped(self):
        root = next((p for p in pathlib.Path(__file__).resolve().parents if (p / "scripts/build-obuntu-debs.sh").is_file()), None)
        if root is not None:
            script = root / "overlay/usr/local/bin/obuntu-voice-profiles"
            self.assertIn('"usr/local/bin/obuntu-voice-profiles"', (root / "scripts/build-obuntu-debs.sh").read_text())
            menu = (root / "overlay/usr/share/obuntu/menu/obuntu-menu.json").read_text()
        else:
            script = pathlib.Path("/usr/local/bin/obuntu-voice-profiles")
            menu = pathlib.Path("/usr/share/obuntu/menu/obuntu-menu.json").read_text()
        self.assertTrue(os.access(script, os.X_OK), f"missing executable {script}")
        self.assertIn("Train Obuntu on my voice", menu)

    def test_tune_asr_no_longer_points_at_missing_training_tools(self):
        here = pathlib.Path(__file__).parent
        for name in ("tune_asr.py", "tune_light.py", "profiles.py", "enrol.py"):
            code = (here / name).read_text(encoding="utf-8")
            for line in code.splitlines():
                if "train_asr_adapter.py" in line:
                    self.assertTrue(line.lstrip().startswith(("Same method", "#")), line)    # docs only, never a path to run

    def test_learn_ignores_one_off_slips(self):
        from voice import tune_light as tl
        vocab, corr = tl.learn([("open the browser", "open the brouser"), ("close it", "close it")])
        self.assertEqual(corr, {})
        self.assertIn("browser", vocab)
        _v, corr = tl.learn([("open the browser", "open the brouser")] * 2)
        self.assertEqual(corr, {"brouser": "browser"})


class FeatureTests(unittest.TestCase):
    def test_fbank_matches_kaldi_shape(self):
        try:
            import numpy as np
        except ImportError:
            self.skipTest("numpy not installed here (the voice venv has it)")
        from voice import speaker as sp
        t = np.arange(16000) / 16000
        f = sp.fbank((0.3 * np.sin(2 * np.pi * 220 * t)).astype(np.float32))
        self.assertEqual(f.shape, (98, 80))
        self.assertLess(float(abs(f.mean(axis=0)).max()), 1e-4)          # mean-normalised
        self.assertEqual(sp.fbank(np.zeros(100, dtype=np.float32)).shape, (0, 80))

    def test_status_without_model(self):
        from voice import speaker as sp
        with mock.patch.object(sp, "find_model", return_value=None), mock.patch.object(sp, "_backend", None):
            st = sp.status()
        self.assertFalse(st["available"])


def run_quick() -> list[str]:
    """For `obuntu-voice self-test`: the profile suite, as a list of problems."""
    import contextlib
    import io
    import sys
    suite = unittest.defaultTestLoader.loadTestsFromModule(sys.modules[__name__])
    with contextlib.redirect_stderr(io.StringIO()):
        res = unittest.TextTestRunner(stream=io.StringIO(), verbosity=0).run(suite)
    return [f"profiles: {t.id().split('.')[-1]}: {str(e).strip().splitlines()[-1]}" for t, e in res.failures + res.errors]


if __name__ == "__main__":
    os.environ.setdefault("OBUNTU_DICTATE_DRY_RUN", "1")
    unittest.main()
