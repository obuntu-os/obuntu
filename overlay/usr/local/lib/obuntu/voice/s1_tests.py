"""Tests for voice/s1.py (no model, no ONNX Runtime needed: a fake `obuntu-s1 serve`)."""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import json
import os
import pathlib
import stat
import sys
import tempfile
import unittest
import unittest.mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from voice import router as vr  # noqa: E402
from voice import s1  # noqa: E402

VOL = {"id": "os.volume_step", "source": "voice", "label": "Volume up or down", "safety": "safe",
       "argv": ["wpctl", "set-volume", "-l", "1.0", "@DEFAULT_AUDIO_SINK@", "10%{sign}"],
       "slots": {"dir": {"type": "string", "enum": ["up", "down"]}}}
MUTE = {"id": "os.mute", "source": "voice", "label": "Mute or unmute", "safety": "safe",
        "argv": ["wpctl", "set-mute", "@DEFAULT_AUDIO_SINK@", "{v}"],
        "slots": {"state": {"type": "string", "enum": ["mute", "unmute"]}}}
FF = {"id": "menu.install.browser.brw_ff", "source": "menu", "label": "Firefox", "safety": "confirm",
      "argv": ["obuntu-install-item", "firefox"], "slots": {}}
BIND = {"id": "bind.x", "source": "bind", "label": "Zoom", "safety": "safe", "argv": ["true"], "slots": {}}
ACTIONS = {a["id"]: a for a in (VOL, MUTE, FF, BIND)}


def pred(route="act", intent="os.volume_step", p=0.97):
    return {"route": {"label": route, "p": 0.99}, "intent": {"label": intent, "p": p}}


def which_all(name):
    return "/usr/bin/" + name


class DecideTests(unittest.TestCase):
    def setUp(self):
        self.w = unittest.mock.patch.object(s1.shutil, "which", which_all)
        self.w.start()

    def tearDown(self):
        self.w.stop()

    def test_confident_safe_action_with_slots_runs(self):
        a = s1.decide(pred(), ACTIONS, "turn the volume up")
        self.assertEqual(a["argv"][-1], "10%+")
        self.assertEqual(a["via"], "s1")

    def test_missing_slot_never_guesses(self):
        self.assertIsNone(s1.decide(pred(), ACTIONS, "change the volume"))

    def test_low_confidence_abstains(self):
        self.assertIsNone(s1.decide(pred(p=0.3), ACTIONS, "turn the volume up"))

    def test_actions_needing_confirmation_are_not_auto_run(self):
        self.assertIsNone(s1.decide(pred(intent=FF["id"]), ACTIONS, "open firefox"))

    def test_install_actions_need_an_install_word(self):
        safe_ff = dict(FF, safety="safe")
        acts = dict(ACTIONS, **{FF["id"]: safe_ff})
        self.assertIsNone(s1.decide(pred(intent=FF["id"]), acts, "open firefox"))
        self.assertIsNotNone(s1.decide(pred(intent=FF["id"]), acts, "install firefox"))

    def test_non_act_routes_and_binds_and_unknown_tools_fall_through(self):
        self.assertIsNone(s1.decide(pred(route="pilot"), ACTIONS, "turn the volume up"))
        self.assertIsNone(s1.decide(pred(intent="bind.x"), ACTIONS, "zoom in"))
        self.assertIsNone(s1.decide(pred(intent="nope"), ACTIONS, "x"))
        with unittest.mock.patch.object(s1.shutil, "which", lambda n: None):
            self.assertIsNone(s1.decide(pred(), ACTIONS, "turn the volume up"))

    def test_mute_slot(self):
        a = s1.decide(pred(intent="os.mute"), ACTIONS, "mute the sound")
        self.assertEqual(a["argv"][-1], "1")

    def test_numbers_in_words(self):
        self.assertEqual(s1._number("set it to forty five"), 45)
        self.assertEqual(s1._number("level 7 please"), 7)


class RouterHookTests(unittest.TestCase):
    def tearDown(self):
        vr.QUICK_MODEL = None

    def test_rules_first_then_model_then_ai(self):
        calls = []

        def model(text):
            calls.append(text)
            return {"type": "quick", "argv": ["true"], "say": "ok", "via": "s1"}
        vr.QUICK_MODEL = model
        r = vr.route("hey obuntu turn the volume up")          # rules already know this one
        self.assertNotEqual(r["action"].get("via"), "s1")
        r = vr.route("hey obuntu do the zoomy thing")           # rules don't: the model answers
        self.assertEqual(r["action"].get("via"), "s1")
        vr.QUICK_MODEL = lambda t: None
        r = vr.route("hey obuntu do the zoomy thing")           # model abstains: AI path as before
        self.assertIn(r["action"]["type"], ("ask", "agent"))

    def test_next_song_is_media_not_an_app(self):
        self.assertEqual(vr.quick_action("switch to the next song")["argv"], ["playerctl", "next"])
        self.assertEqual(vr.quick_action("switch to firefox")["argv"][:2], ["obuntu-computer", "open-app"])

    def test_model_crash_is_harmless(self):
        vr.QUICK_MODEL = lambda t: 1 / 0
        r = vr.route("hey obuntu do the zoomy thing")
        self.assertIn(r["action"]["type"], ("ask", "agent"))


class PilotFastRouteTests(unittest.TestCase):
    """Pilot's zero-AI fast route asks S1 last, and never for multi-step goals."""

    def test_command_kind_and_multistep_guard(self):
        from computer import agent
        act = {"type": "quick", "argv": ["obuntu-osd", "brightness", "up"], "say": "Brightness up", "via": "s1",
               "action_id": "os.brightness"}
        from ai import cascade
        dec = lambda t, **k: cascade.Decision(mode="act", quick=act)   # noqa: E731
        none = lambda t, **k: cascade.Decision()   # noqa: E731
        with unittest.mock.patch.object(cascade, "decide", dec), unittest.mock.patch.object(cascade, "record", lambda *a, **k: None):
            r = agent.try_deterministic_route("make the screen brighter")
            self.assertEqual(r["kind"], "command")
            self.assertEqual(r["argv"], act["argv"])
            self.assertIsNone(agent.try_deterministic_route("open my mail and then reply to the last message"))
        with unittest.mock.patch.object(cascade, "decide", none):
            self.assertIsNone(agent.try_deterministic_route("make the screen brighter"))


class ZeroCloudTokenTests(unittest.TestCase):
    """Token saving: everyday commands never reach any AI model, local or cloud."""

    PHRASES = ("turn the volume up", "mute", "open firefox", "make the screen brighter", "next song",
               "go to workspace 3", "pause the music", "lock the screen", "take a screenshot")

    def test_simple_commands_use_rules_with_no_model_call(self):
        from ai import providers as ap
        from computer import agent

        def no_ai(*a, **k):
            raise AssertionError("a simple command must not call an AI model")
        with unittest.mock.patch.object(ap, "chat_complete", no_ai), \
                unittest.mock.patch.object(s1, "suggest", no_ai), \
                unittest.mock.patch.object(vr, "QUICK_MODEL", None):
            for t in self.PHRASES:
                a = vr.instant_action(t)
                self.assertTrue(a and a.get("argv"), t)
            for t in ("mute", "open firefox", "go to workspace 3",
                      "take a screenshot"):          # Pilot's own no-model route (S1 adds more when installed)
                self.assertIsNotNone(agent.try_deterministic_route(t), t)


class AiRouterJobTests(unittest.TestCase):
    """The AI router asks S1's job head only when its own rules have no answer."""

    def test_job_from_pred(self):
        self.assertEqual(s1.job_from_pred({"job": {"label": "summarize", "p": 0.99}}), "summarize")
        self.assertIsNone(s1.job_from_pred({"job": {"label": "summarize", "p": 0.5}}))
        self.assertIsNone(s1.job_from_pred({"job": {"label": "none", "p": 0.99}}))
        self.assertIsNone(s1.job_from_pred(None))

    def test_guess_job_rules_first_then_s1(self):
        from ai.tasks import route
        with unittest.mock.patch.object(s1, "job", lambda t: "deep"):
            self.assertEqual(route.guess_job("summarise this file"), "fast")       # rule wins
            self.assertEqual(route.guess_job("fix the failing test"), "coding")    # rule wins
            self.assertEqual(route.guess_job("what changed in the kernel lately"), "deep")
        with unittest.mock.patch.object(s1, "job", lambda t: "fast"):
            self.assertEqual(route.guess_job("what is the capital of france"), "fast")
        with unittest.mock.patch.object(s1, "job", lambda t: None):
            self.assertEqual(route.guess_job("what is the capital of france"), "coding")
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_S1_OFF": "1"}), \
                unittest.mock.patch.object(s1, "job", lambda t: "fast"):
            self.assertEqual(route.guess_job("what is the capital of france"), "coding")


class ProcessTests(unittest.TestCase):
    """The persistent `obuntu-s1 serve` plumbing, with a fake binary."""

    def test_serve_roundtrip_and_restart(self):
        with tempfile.TemporaryDirectory() as t:
            d = pathlib.Path(t)
            (d / "actions.jsonl").write_text("\n".join(json.dumps(a) for a in ACTIONS.values()))
            fake = d / "obuntu-s1"
            fake.write_text("#!/usr/bin/env python3\nimport sys, json\n"
                            "for line in sys.stdin:\n"
                            "    t = line.strip()\n"
                            "    if t == 'boom': sys.exit(1)\n"
                            "    print(json.dumps({'route': {'label': 'act', 'p': 1.0},"
                            " 'intent': {'label': 'os.volume_step', 'p': 0.97}, 'text': t}), flush=True)\n")
            fake.chmod(fake.stat().st_mode | stat.S_IEXEC)
            m = s1.S1(d, str(fake))
            try:
                # A loaded CI box can take more than the 2 s answer budget just to start the
                # fake (a fresh Python); give the plumbing test room, the budget isn't under test.
                with unittest.mock.patch.object(s1.shutil, "which", which_all), \
                        unittest.mock.patch.object(s1, "TIMEOUT_S", 15.0):
                    self.assertEqual(m.suggest("volume down")["argv"][-1], "10%-")
                    self.assertIsNone(m.predict("boom"))            # child died: no answer, no crash
                    self.assertEqual(m.suggest("volume up")["argv"][-1], "10%+")  # restarted
            finally:
                m.close()

    def test_feature_off_without_binary_or_model(self):
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_S1_DIR": "/nonexistent"}), \
             unittest.mock.patch.object(s1, "_shared", None), unittest.mock.patch.object(s1, "_shared_failed", False), \
             unittest.mock.patch.object(s1.shutil, "which", lambda n: None):
            self.assertIsNone(s1.suggest("volume up"))


class DaemonClientTests(unittest.TestCase):
    """The shared per-user daemon: answered over its unix socket, no process started per command."""

    def setUp(self):
        import socket
        import threading
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = pathlib.Path(self.tmp.name)
        (self.dir / "actions.jsonl").write_text("\n".join(json.dumps(a) for a in ACTIONS.values()))
        self.sock = self.dir / "s1.sock"
        self.srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.srv.bind(str(self.sock))
        self.sock.chmod(0o600)
        self.srv.listen(4)
        self.seen: list[str] = []
        self.stop = False

        def serve():
            while not self.stop:
                try:
                    c, _ = self.srv.accept()
                except OSError:
                    return
                with c:
                    line = c.makefile().readline().strip()
                    self.seen.append(line)
                    if line.startswith('{"op"'):
                        c.sendall(b'{"ok": true}\n')
                    else:
                        c.sendall(json.dumps({"route": {"label": "act", "p": 1.0}, "text": line,
                                              "intent": {"label": "os.volume_step", "p": 0.97}}).encode() + b"\n")
        self.t = threading.Thread(target=serve, daemon=True)
        self.t.start()
        self.env = unittest.mock.patch.dict(os.environ, {"OBUNTU_S1_SOCKET": str(self.sock)})
        self.env.start()

    def tearDown(self):
        self.stop = True
        self.env.stop()
        self.srv.close()
        self.tmp.cleanup()

    def test_answers_come_from_the_daemon_without_starting_a_process(self):
        m = s1.S1(self.dir, "/nonexistent/obuntu-s1", daemon=True)   # would fail if it spawned anything
        with unittest.mock.patch.object(s1.shutil, "which", which_all):
            self.assertEqual(m.suggest("volume up")["argv"][-1], "10%+")
        self.assertEqual(self.seen, ["volume up"])
        self.assertIsNone(m._proc)

    def test_a_socket_others_can_reach_is_not_trusted(self):
        self.sock.chmod(0o666)
        m = s1.S1(self.dir, "/nonexistent/obuntu-s1", daemon=True)
        self.assertIsNone(m.predict("volume up"))
        self.assertEqual(self.seen, [])

    def test_missing_daemon_and_binary_is_harmless_and_does_not_retry_every_call(self):
        self.sock.unlink()
        m = s1.S1(self.dir, "/nonexistent/obuntu-s1", daemon=True)
        self.assertIsNone(m.predict("volume up"))
        first = m._daemon_failed_at
        self.assertGreater(first, 0)
        self.assertIsNone(m.predict("volume down"))
        self.assertEqual(m._daemon_failed_at, first)                    # inside the retry back-off

    def test_off_by_default_for_direct_construction(self):
        m = s1.S1(self.dir, "/nonexistent/obuntu-s1")
        self.assertFalse(m.daemon)


if __name__ == "__main__":
    unittest.main()
