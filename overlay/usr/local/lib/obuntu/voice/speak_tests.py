#!/usr/bin/env python3
"""Offline tests for voice.speak (spoken replies) and the streaming chat call: fake voice, fake player, a local fake
OpenAI-style server. Nothing is played, no model is loaded, no microphone is opened."""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import http.server
import json
import os
import pathlib
import sys
import tempfile
import threading
import time
import unittest
import unittest.mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from voice import engine as ve  # noqa: E402
from voice import speak as S  # noqa: E402


class SplitTests(unittest.TestCase):
    def test_sentences_and_a_long_comma(self):
        c, rest = S.split_clauses("Sure, I can help with that. The volume is now at sixty percent, and the music is playing. Next", final=False)
        self.assertEqual(c, ["Sure, I can help with that.", "The volume is now at sixty percent, and the music is playing."])
        self.assertEqual(rest.strip(), "Next")

    def test_nothing_is_cut_where_it_could_be_a_number_or_abbreviation(self):
        self.assertEqual(S.split_clauses("The answer is 3.", final=False), ([], "The answer is 3."))
        self.assertEqual(S.split_clauses("It costs 3.5 pounds. Fine", final=False)[0], ["It costs 3.5 pounds."])
        self.assertEqual(S.split_clauses("Ask Dr. Smith about it. Then", final=False)[0], ["Ask Dr. Smith about it."])
        self.assertEqual(S.split_clauses("Open file.txt now. Ok", final=False)[0], ["Open file.txt now."])

    def test_first_clause_may_be_short_so_speech_starts_early(self):
        c, _ = S.split_clauses("Okay, turning it down. Done", final=False, first=True)
        self.assertEqual(c[0], "Okay, turning it down.")                  # "Okay," alone is too short to be worth a clause
        c, _ = S.split_clauses("Right, I will do that now, and then some. Done", final=False, first=True)
        self.assertEqual(c[0], "Right, I will do that now,")             # the first clause may end at a comma once it is 12+ chars
        c, _ = S.split_clauses("Right, I will do that now, and then some. Done", final=False, first=False)
        self.assertEqual(c[0], "Right, I will do that now, and then some.")   # later clauses wait for the full sentence

    def test_final_flushes_the_rest(self):
        self.assertEqual(S.split_clauses("No ending punctuation here", final=True), (["No ending punctuation here"], ""))
        self.assertEqual(S.split_clauses("", final=True), ([], ""))

    def test_markdown_and_urls_are_not_read_out(self):
        t = S.clean_for_speech("## Title\n- **bold** item with `code` and [a link](http://x.y) see https://a.b/c\n```py\nprint(1)\n```\nDone")
        self.assertEqual(t, "Title bold item with code and a link see a link Done")


class FakeSynth:
    def __init__(self, delay=0.05):
        self.calls, self.delay = [], delay

    def generate(self, text):
        time.sleep(self.delay)
        self.calls.append(text)
        return text.encode(), 24000


class FakePlayer:
    made: list = []

    def __init__(self, rate):
        self.rate, self.chunks, self.killed, self.finished = rate, [], False, False
        FakePlayer.made.append(self)

    def write(self, pcm):
        self.chunks.append(pcm.decode())
        return True

    def finish(self):
        self.finished = True

    def kill(self):
        self.killed = True


class StreamTests(unittest.TestCase):
    def setUp(self):
        FakePlayer.made = []

    def test_speech_starts_before_the_answer_is_finished_and_stays_in_order(self):
        sp = S.Speaker(FakeSynth(), FakePlayer)
        st = sp.stream()
        words = "Sure, I can help with that. The volume is now at sixty percent. If you want it quieter, just say so.".split(" ")
        playing_before_end = False
        for i, w in enumerate(words):
            st.feed(w + " ")
            time.sleep(0.02)
            if i == len(words) - 3:
                playing_before_end = bool(FakePlayer.made and FakePlayer.made[0].chunks)    # audio started while text is still arriving
        self.assertTrue(playing_before_end, "the first clause should be playing before the answer is complete")
        st.finish("")
        self.assertTrue(st.wait(5))
        self.assertTrue(FakePlayer.made[0].finished)
        spoken = " ".join(FakePlayer.made[0].chunks)
        self.assertTrue(spoken.startswith("Sure, I can help with that."))
        self.assertIn("just say so", spoken)
        self.assertLess(spoken.index("volume"), spoken.index("quieter"))

    def test_a_model_that_cannot_stream_is_spoken_whole_at_the_end(self):
        sp = S.Speaker(FakeSynth(0.0), FakePlayer)
        st = sp.stream()
        st.finish("Done. It worked.")
        self.assertTrue(st.wait(5))
        self.assertEqual(" ".join(FakePlayer.made[0].chunks), "Done. It worked.")

    def test_stop_silences_at_once_and_kills_the_player(self):
        sp = S.Speaker(FakeSynth(0.3), FakePlayer)
        st = sp.stream()
        st.feed("This is a long first sentence that takes a while. And a second one follows it. ")
        time.sleep(0.45)
        sp.stop()
        self.assertTrue(st.wait(5))
        self.assertTrue(FakePlayer.made[0].killed)
        self.assertLessEqual(len(FakeSynth.calls if hasattr(FakeSynth, "calls") else []), 5)

    def test_ducking_wraps_the_reply(self):
        class D:
            ev = []

            def duck(self):
                D.ev.append("duck")

            def restore(self):
                D.ev.append("restore")
        sp = S.Speaker(FakeSynth(0.0), FakePlayer, ducker=D())
        sp.say("Hello there. Bye now.").wait(5)
        self.assertEqual(D.ev, ["duck", "restore"])

    def test_barge_in_watch_starts_and_stops_with_the_reply(self):
        class W:
            ev = []

            def start(self, cb):
                W.ev.append("start")

            def stop(self):
                W.ev.append("stop")
        sp = S.Speaker(FakeSynth(0.0), FakePlayer, watcher=W())
        sp.say("Hello there. Bye now.").wait(5)
        self.assertEqual(W.ev, ["start", "stop"])

    def test_the_hud_flag_is_set_while_speaking_and_cleared_after(self):
        seen = []

        class P(FakePlayer):
            def write(self, pcm):
                seen.append(S.speaking_flag_path().read_text())
                return super().write(pcm)
        sp = S.Speaker(FakeSynth(0.0), P)
        sp.say("Hello there. Bye now.").wait(5)
        self.assertEqual(set(seen), {'{"speaking": true}'})
        self.assertEqual(S.speaking_flag_path().read_text(), '{"speaking": false}')

    def test_no_voice_installed_means_silence_not_an_error(self):
        with tempfile.TemporaryDirectory() as d, unittest.mock.patch.dict(os.environ, {"OBUNTU_TTS_DIR": d}):
            self.assertIsNone(S.find_model())
            self.assertIsNone(S.Speaker.from_settings())
            self.assertFalse(S.speak_text("hello"))


class PokkaTests(unittest.TestCase):
    """Pokka Mini through a fake pokka module: the bundle is recognised, the CPU backend and a 4-thread pool are
    used, its own voices are offered, and the audio comes back as s16le at the model's rate."""

    @staticmethod
    def bundle(d):
        d = pathlib.Path(d)
        for f in ("model.safetensors", "tokenizer-v5.json", "voices/voices.json"):
            (d / f).parent.mkdir(parents=True, exist_ok=True)
            (d / f).write_text("x")
        return d

    def test_bundle_kind_and_voices(self):
        with tempfile.TemporaryDirectory() as td:
            d = self.bundle(td)
            self.assertEqual(S._kind(d), "pokka")
            self.assertIn("en-gb-m", S.voices_for(d))
            self.assertNotIn("af_heart", S.voices_for(d))
            self.assertEqual(S.default_voice(d), S.POKKA_DEFAULT_VOICE)
            self.assertEqual(S.default_voice(None), S.DEFAULT_VOICE)
            self.assertIn("af_heart", S.voices_for(None))
            with unittest.mock.patch.dict(os.environ, {"OBUNTU_TTS_DIR": td}):
                self.assertEqual(S.find_model(), d)

    @unittest.skipUnless(__import__("importlib.util").util.find_spec("numpy"), "numpy is in the voice venv, not here")
    def test_a_runaway_clip_is_retried_then_trimmed(self):
        import types
        import numpy as np
        calls = []

        class LoopTTS:
            SAMPLE_RATE = 1000

            @classmethod
            def from_pretrained(cls, path, backend="auto", **k):
                return cls()

            def generate(self, text, lang="en", voice=None, seed=None, **k):
                calls.append(seed)
                n = 900 if seed == 3 else 30000                     # the default and seed 2 run away, seed 3 is normal
                return np.ones(n, dtype=np.float32), {}

        with tempfile.TemporaryDirectory() as td, \
             unittest.mock.patch.dict(sys.modules, {"pokka": types.SimpleNamespace(PokkaTTS=LoopTTS)}):
            syn = S.Synth(self.bundle(td))
            self.assertEqual(len(syn._pokka_bounded("Hello there.")), 900)
            self.assertEqual(calls, [None, 2, 3])
            LoopTTS.generate = lambda self, text, **k: (np.ones(30000, dtype=np.float32), {})   # never stops
            out = syn._pokka_bounded("Hello there.")
        cap = int((S.Synth.POKKA_S_PER_CHAR * 12 + S.Synth.POKKA_SLACK_S) * 1000)
        self.assertEqual(len(out), cap)
        self.assertAlmostEqual(float(out[-1]), 0.0)                  # faded, no click

    def test_speech_language_follows_the_setting_then_the_locale(self):
        from voice import store as vs
        from voice import models as vm
        for setting, locale_langs, want in (("de", ["en"], "de"), ("pt-BR", ["en"], "pt"), ("auto", ["fr", "en"], "fr"),
                                            ("auto", ["nl"], "en"), ("sv", ["en"], "en")):
            with unittest.mock.patch.object(vs, "get", side_effect=lambda k, *a: setting if k == "language" else None), \
                 unittest.mock.patch.object(vm, "_system_languages", return_value=locale_langs):
                self.assertEqual(S.speech_language(), want, (setting, locale_langs))

    @unittest.skipUnless(__import__("importlib.util").util.find_spec("numpy"), "numpy is in the voice venv, not here")
    def test_synth_uses_the_cpu_and_its_own_voice(self):
        import types
        import numpy as np
        seen = {}

        class FakeTTS:
            SAMPLE_RATE = 24000

            @classmethod
            def from_pretrained(cls, path, backend="auto", **k):
                seen["load"] = (str(path), backend, os.environ.get("RAYON_NUM_THREADS"))
                return cls()

            def generate(self, text, lang="en", voice=None, **k):
                seen["gen"] = (text, lang, voice)
                return np.full(2400, 2.0, dtype=np.float32), {}      # out of range: must be clipped

        with tempfile.TemporaryDirectory() as td, \
             unittest.mock.patch.dict(sys.modules, {"pokka": types.SimpleNamespace(PokkaTTS=FakeTTS)}), \
             unittest.mock.patch.dict(os.environ, {}, clear=False):
            os.environ.pop("RAYON_NUM_THREADS", None)
            d = self.bundle(td)
            syn = S.Synth(d, voice="af_heart")          # a Kokoro voice id falls back to Pokka's default
            pcm, rate = syn.generate("Hello there.")
        self.assertEqual(seen["load"], (str(d), "cpu", "4"))
        self.assertEqual(seen["gen"], ("Hello there.", "en", S.POKKA_DEFAULT_VOICE))
        with tempfile.TemporaryDirectory() as td, \
             unittest.mock.patch.dict(sys.modules, {"pokka": types.SimpleNamespace(PokkaTTS=FakeTTS)}), \
             unittest.mock.patch.object(S, "speech_language", return_value="de"):
            S.Synth(self.bundle(td), voice="en-gb-m").generate("Guten Tag.")
        self.assertEqual(seen["gen"], ("Guten Tag.", "de", None))     # the bundle picks its German voice
        self.assertEqual((rate, len(pcm)), (24000, 4800))
        self.assertEqual(int.from_bytes(pcm[:2], "little", signed=True), 32767)


class SSEHandler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.send_response(200)
        if body.get("stream"):
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            for piece in ["Hello", " there.", " Fine."]:
                self.wfile.write(("data: " + json.dumps({"choices": [{"delta": {"content": piece}}]}) + "\n\n").encode())
                self.wfile.flush()
            self.wfile.write(b"data: [DONE]\n\n")
        else:
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(json.dumps({"choices": [{"message": {"content": "Hello there. Fine."}}]}).encode())


class StreamingChatTests(unittest.TestCase):
    def test_openai_chat_streams_deltas_in_order_and_still_returns_the_whole_answer(self):
        srv = http.server.HTTPServer(("127.0.0.1", 0), SSEHandler)
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        self.addCleanup(lambda: (srv.shutdown(), srv.server_close()))
        base = f"http://127.0.0.1:{srv.server_port}"
        got = []
        full = ve._openai_chat(base, "m", "sys", "hi", 5, 50, on_delta=got.append)
        self.assertEqual(got, ["Hello", " there.", " Fine."])
        self.assertEqual(full, "Hello there. Fine.")
        self.assertEqual(ve._openai_chat(base, "m", "sys", "hi", 5, 50), "Hello there. Fine.")     # no callback: as before

    def test_a_broken_callback_never_breaks_the_answer(self):
        srv = http.server.HTTPServer(("127.0.0.1", 0), SSEHandler)
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        self.addCleanup(lambda: (srv.shutdown(), srv.server_close()))
        def boom(_):
            raise RuntimeError("x")
        self.assertEqual(ve._openai_chat(f"http://127.0.0.1:{srv.server_port}", "m", "s", "h", 5, 50, on_delta=boom), "Hello there. Fine.")


if __name__ == "__main__":
    unittest.main()
