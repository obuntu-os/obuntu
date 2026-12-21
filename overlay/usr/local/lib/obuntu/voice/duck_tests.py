#!/usr/bin/env python3
"""Offline tests for voice.duck: a fake stream table stands in for pactl (nothing is played, nothing is recorded)."""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import json
import pathlib
import subprocess
import sys
import tempfile
import unittest
import unittest.mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from voice import duck as D  # noqa: E402


class Fake:
    """a tiny stand-in for the sound server: streams by id"""
    def __init__(self, streams):
        self.streams = {s["id"]: dict(s) for s in streams}
        self.sets = []

    def list(self):
        return [dict(s) for s in self.streams.values() if not s.get("paused")]

    def set(self, sid, values):
        self.sets.append((sid, list(values)))
        if sid in self.streams:
            self.streams[sid]["values"] = list(values)
        return sid in self.streams


def mk(tmp, streams, **kw):
    f = Fake(streams)
    return f, D.Ducker(lister=f.list, setter=f.set, state=pathlib.Path(tmp) / "duck.json", **kw)


class DuckTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()

    def test_duck_and_exact_restore_per_channel(self):
        f, d = mk(self.tmp, [{"id": 1, "values": [65536, 52000], "own": False}, {"id": 2, "values": [30000, 30000], "own": False}])
        self.assertEqual(d.duck(), 2)
        self.assertEqual(f.streams[1]["values"], [16384, 13000])
        self.assertEqual(d.restore(), 2)
        self.assertEqual(f.streams[1]["values"], [65536, 52000])         # not 100% / 100%: the exact balance comes back
        self.assertEqual(f.streams[2]["values"], [30000, 30000])
        self.assertFalse((pathlib.Path(self.tmp) / "duck.json").exists())

    def test_own_streams_are_never_touched(self):
        f, d = mk(self.tmp, [{"id": 1, "values": [65536], "own": True}, {"id": 2, "values": [65536], "own": False}])
        d.duck()
        self.assertEqual([s[0] for s in f.sets], [2])

    def test_a_volume_the_user_changed_is_kept(self):
        f, d = mk(self.tmp, [{"id": 1, "values": [65536, 65536], "own": False}])
        d.duck()
        f.streams[1]["values"] = [40000, 40000]                          # the user moved the slider while it was ducked
        self.assertEqual(d.restore(), 0)
        self.assertEqual(f.streams[1]["values"], [40000, 40000])

    def test_streams_that_start_while_ducked_are_ducked_and_restored(self):
        f, d = mk(self.tmp, [{"id": 1, "values": [65536], "own": False}])
        d.duck()
        f.streams[9] = {"id": 9, "values": [50000], "own": False}
        d.refresh(every=0)
        self.assertEqual(f.streams[9]["values"], [12500])
        d.restore()
        self.assertEqual((f.streams[1]["values"], f.streams[9]["values"]), ([65536], [50000]))

    def test_a_finished_stream_is_forgotten(self):
        f, d = mk(self.tmp, [{"id": 1, "values": [65536], "own": False}])
        d.duck()
        del f.streams[1]
        self.assertEqual(d.restore(), 0)

    def test_second_duck_does_not_duck_twice(self):
        f, d = mk(self.tmp, [{"id": 1, "values": [65536], "own": False}])
        d.duck()
        d.duck()
        self.assertEqual(f.streams[1]["values"], [16384])
        d.restore()
        self.assertEqual(f.streams[1]["values"], [65536])

    def test_crash_recovery(self):
        f, d = mk(self.tmp, [{"id": 1, "values": [65536], "own": False}])
        d.duck()                                                          # ... the process dies here, state file stays
        f2 = Fake([{"id": 1, "values": [16384], "own": False}])
        d2 = D.Ducker(lister=f2.list, setter=f2.set, state=pathlib.Path(self.tmp) / "duck.json")
        self.assertEqual(d2.restore_stale(), 1)
        self.assertEqual(f2.streams[1]["values"], [65536])

    def test_corrupt_state_file_is_ignored(self):
        (pathlib.Path(self.tmp) / "duck.json").write_text("{nope")
        _, d = mk(self.tmp, [])
        self.assertEqual(d.restore_stale(), 0)

    def test_listing_parses_pactl_json_and_skips_paused_and_own(self):
        sample = [
            {"index": 5, "mute": False, "corked": False, "volume": {"front-left": {"value": 65536}, "front-right": {"value": 60000}},
             "properties": {"application.process.binary": "firefox"}},
            {"index": 6, "mute": False, "corked": True, "volume": {"mono": {"value": 65536}}, "properties": {}},
            {"index": 7, "mute": False, "corked": False, "volume": {"mono": {"value": 65536}},
             "properties": {"application.process.binary": "/usr/local/bin/obuntu-voice"}},
        ]
        out = subprocess.CompletedProcess([], 0, stdout=json.dumps(sample), stderr="")
        with unittest.mock.patch.object(D.subprocess, "run", return_value=out):
            got = D.list_streams()
        self.assertEqual([(s["id"], s["values"], s["own"]) for s in got], [(5, [65536, 60000], False), (7, [65536], True)])

    def test_no_pactl_means_nothing_happens(self):
        with unittest.mock.patch.object(D.subprocess, "run", side_effect=FileNotFoundError):
            self.assertEqual(D.list_streams(), [])


if __name__ == "__main__":
    unittest.main()
