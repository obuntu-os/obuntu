#!/usr/bin/env python3
"""Offline tests for voice.duplex (talk-over / echo cancellation). One test class starts a PRIVATE PipeWire
daemon with fake (null) devices in a temp directory -- no sound card, no microphone, never the real session."""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import os
import pathlib
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
import unittest.mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from voice import duplex as D  # noqa: E402


def dump_with(*sources):
    return [{"id": i, "type": "PipeWire:Interface:Node", "info": {"props": {"media.class": "Audio/Source", "node.name": n}}}
            for i, n in enumerate(sources, 10)]


class ConfTests(unittest.TestCase):
    def test_never_touches_gain_and_never_changes_the_default_mic(self):
        t = D.module_args("voice_mic")
        for needle in ("webrtc.gain_control = false", "webrtc.noise_suppression = false", "webrtc.high_pass_filter = false",
                       "monitor.mode = true", 'target.object = "voice_mic"', "libspa-aec-webrtc"):
            self.assertIn(needle, t)
        self.assertNotIn("priority.session = 2000", t)                  # the Voice Mic chain keeps its higher priority
        self.assertIn("priority.session = 100", t)
        self.assertNotIn("default", t.lower().replace("node.description", ""))

    def test_no_voice_mic_means_the_default_source_is_used(self):
        self.assertNotIn("target.object", D.module_args(None).split("source.props")[0])

    def test_hostile_node_names_are_stripped(self):
        self.assertNotIn('"; ', D.module_args('x"; bad = "y'))

    def test_drop_in_and_client_conf(self):
        self.assertIn("libpipewire-module-echo-cancel", D.conf_text("voice_mic"))
        c = D.client_conf_text(None)
        self.assertIn("libpipewire-module-protocol-native", c)
        self.assertIn("libpipewire-module-echo-cancel", c)

    def test_status_and_mic_choice(self):
        objs = dump_with("alsa_input.x", "voice_mic")
        st = D.status(objs)
        self.assertFalse(st["active"])
        self.assertTrue(st["voice_mic_chain"])
        self.assertTrue(D.status(dump_with(D.NODE))["active"])


class StateTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.env = unittest.mock.patch.dict(os.environ, {"XDG_CONFIG_HOME": self.tmp + "/cfg", "XDG_RUNTIME_DIR": self.tmp + "/rt"})
        self.env.start()
        self.addCleanup(self.env.stop)

    def test_persistent_drop_in_written_and_removed(self):
        with unittest.mock.patch.object(D, "_launch", return_value=True), \
                unittest.mock.patch.object(D, "dump", return_value=dump_with(D.NODE)):
            r = D.enable(persistent=True, objs=dump_with("voice_mic"))
        self.assertTrue(r["ok"])
        p = D.user_conf_path()
        self.assertTrue(p.is_file())
        self.assertIn('target.object = "voice_mic"', p.read_text())
        D.disable()
        self.assertFalse(p.exists())

    def test_failure_to_start_is_reported(self):
        with unittest.mock.patch.object(D, "_launch", return_value=False):
            self.assertFalse(D.enable(objs=[])["ok"])

    def test_record_target_only_when_setting_on_and_node_exists(self):
        from voice import store as vs
        self.assertIsNone(D.record_target(dump_with(D.NODE)))             # setting off
        vs.update(talk_over=True)
        self.assertEqual(D.record_target(dump_with(D.NODE)), D.NODE)
        self.assertIsNone(D.record_target(dump_with("alsa_input.x")))     # never a dead target
        with unittest.mock.patch.object(D, "dump", return_value=dump_with(D.NODE)):
            self.assertIn("--target=" + D.NODE, vs.record_cmd())
        vs.update(talk_over=False)
        self.assertNotIn("--target=" + D.NODE, vs.record_cmd())


@unittest.skipUnless(shutil.which("pipewire") and shutil.which("pw-dump"), "pipewire not installed")
class PrivateDaemonTests(unittest.TestCase):
    """The module arguments really load in PipeWire and make the extra microphone (private daemon, null devices)."""

    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp(prefix="obpw.", dir="/tmp")             # short path: the socket name must fit in 108 bytes
        (pathlib.Path(cls.tmp) / "rt").mkdir(mode=0o700)
        conf = pathlib.Path(cls.tmp) / "home/.config/pipewire/pipewire.conf.d"
        conf.mkdir(parents=True)
        (conf / "10-null.conf").write_text(
            'context.objects = [\n'
            '  { factory = adapter args = { factory.name = support.null-audio-sink node.name = "test_sink" media.class = Audio/Sink audio.position = [ FL FR ] object.linger = true } }\n'
            '  { factory = adapter args = { factory.name = support.null-audio-sink node.name = "voice_mic" media.class = Audio/Source audio.position = [ MONO ] object.linger = true } }\n]\n')
        cls.env = {**os.environ, "XDG_RUNTIME_DIR": cls.tmp + "/rt", "PIPEWIRE_RUNTIME_DIR": cls.tmp + "/rt", "HOME": cls.tmp + "/home",
                   "XDG_CONFIG_HOME": cls.tmp + "/home/.config", "OBUNTU_DUPLEX_NO_SYSTEMD": "1"}
        cls.daemon = subprocess.Popen(["pipewire"], env=cls.env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        cls.patch = unittest.mock.patch.dict(os.environ, cls.env)
        cls.patch.start()
        for _ in range(30):
            if "voice_mic" in D.node_names(D.dump(), "Audio/Source"):
                return
            time.sleep(0.2)
        cls.tearDownClass()
        raise unittest.SkipTest("private PipeWire did not start")

    @classmethod
    def tearDownClass(cls):
        D.disable()
        cls.patch.stop()
        cls.daemon.send_signal(signal.SIGTERM)                              # by pid, never by name
        try:
            cls.daemon.wait(timeout=5)
        except subprocess.TimeoutExpired:
            cls.daemon.kill()
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def test_enable_creates_the_echo_free_mic_and_disable_removes_it(self):
        self.assertFalse(D.status()["active"])
        r = D.enable()
        self.assertTrue(r["ok"], r)
        self.assertTrue(D.status()["active"])
        self.assertTrue(D.status()["voice_mic_chain"])                       # the Voice Mic chain is untouched and still there
        D.disable()
        for _ in range(20):
            if not D.status()["active"]:
                break
            time.sleep(0.2)
        self.assertFalse(D.status()["active"])
        self.assertIn("voice_mic", D.node_names(D.dump(), "Audio/Source"))


if __name__ == "__main__":
    unittest.main()
