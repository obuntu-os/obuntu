#!/usr/bin/env python3
"""This screen on a phone: a stand-in phone over the real signed HTTPS server. No desktop: the screen, Hyprland and the pointer
are stand-ins, so what is tested is who may watch, what is encrypted, when it stops, and how pictures are cut and sent.

    cd overlay/usr/local/lib/obuntu && python3 -m unittest -q companion.view_tests
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import http.client
import json
import os
import pathlib
import re
import shutil
import struct
import subprocess
import time
import unittest
import urllib.parse
from typing import Any
from unittest import mock

from cryptography.hazmat.primitives.asymmetric import ec

from companion import core, mlkem, view
from companion.native_app_tests import _LiveEnv

MON = {"name": "DP-1", "width": 1920, "height": 1200, "scale": 1.25, "x": 100, "y": 0, "transform": 0, "focused": True}
SPS, IDR = b"\0\0\0\1\x67AAAA", b"\0\0\0\1\x65\x88" + b"k" * 40


def P(n: int, size: int = 30) -> bytes:
    return b"\0\0\0\1\x41\x9a" + bytes([97 + n % 26]) * size


class FakeCapture:
    def __init__(self, chunks: list[Any]) -> None:
        self.chunks, self.closed = list(chunks), False

    def read(self, timeout: float) -> bytes | None:
        if self.closed:
            return b""
        if not self.chunks:
            time.sleep(min(timeout, 0.02))
            return None
        return self.chunks.pop(0)

    def close(self) -> None:
        self.closed = True


class FakeWatch:
    reload_now = False

    def ok(self) -> bool:
        return True

    def hit(self) -> bool:
        hit, FakeWatch.reload_now = FakeWatch.reload_now, False
        return hit

    def close(self) -> None:
        pass


class Vectors(unittest.TestCase):
    """The same numbers the Android and iPhone apps are tested with."""

    def test_keys_and_records_match_the_shared_vectors(self) -> None:
        f = next((d / "mobile/obuntu-companion/test-vectors.json" for d in pathlib.Path(__file__).resolve().parents
                  if (d / "mobile/obuntu-companion/test-vectors.json").is_file()), None)
        if f is None:
            self.skipTest("not in the source tree")
        v = json.loads(f.read_text())
        s, pq = v["screen_view"], v["post_quantum_password"]
        phone, pc = (ec.derive_private_key(int(s[k], 16), ec.SECP256R1()) for k in ("phone_ec_private_scalar_hex", "computer_ec_private_scalar_hex"))
        shared = phone.exchange(ec.ECDH(), pc.public_key())
        self.assertEqual(shared.hex(), s["ecdh_shared_hex"])
        transcript = core.pub_raw(phone) + core.unb64u(pq["mlkem768_public_b64u"]) + core.pub_raw(pc) + core.unb64u(pq["mlkem_ct_b64u"])
        down, up = view.session_keys(shared, bytes.fromhex(pq["mlkem_shared_hex"]), transcript, s["session"])
        self.assertEqual((down.hex(), up.hex()), (s["video_key_hex"], s["input_key_hex"]))
        box = view.Sealer(down, s["session"])
        self.assertEqual([core.b64u(box.seal(view.T_INFO, b'{"w":1280,"h":800}')), core.b64u(box.seal(view.T_KEY, b"\0\0\0\1\x67"))], s["video_records_b64u"])
        self.assertEqual(core.b64u(view.Sealer(up, s["session"]).seal(0, b'{"t":"click","x":0.5,"y":0.25}')), s["input_record_b64u"])


class Client:
    """What the app does: its own halves of both keys, a signed start, then the two streams."""

    def __init__(self, phone: Any) -> None:
        self.ph = phone

    def start(self, **extra: Any) -> tuple[int, Any]:
        eph = ec.generate_private_key(ec.SECP256R1())
        priv, kem_pub = self.kem()
        ec_pub = core.pub_raw(eph)
        st, r = self.ph.call("POST", "/api/view/start", {"ec": core.b64u(ec_pub), "kem": core.b64u(kem_pub), "quality": "auto", **extra})
        if st == 200:
            their, ct = core.unb64u(r["ec"]), core.unb64u(r["ct"])
            down, up = view.session_keys(eph.exchange(ec.ECDH(), core.pub_from_raw(their)), mlkem.decapsulate(priv, ct),
                                         ec_pub + kem_pub + their + ct, r["session"])
            self.sid, self.down, self.up = r["session"], view.Sealer(down, r["session"]), view.Sealer(up, r["session"])
        return st, r

    @staticmethod
    def kem() -> tuple[bytes, bytes]:
        a, b = mlkem.generate()
        return (a, b) if len(b) == mlkem.PUB_LEN else (b, a)

    def _open(self, method: str, path: str, sid: str, chunked: bool = False) -> http.client.HTTPSConnection:
        ph = self.ph
        u = urllib.parse.urlparse(ph.base)
        nonce, ts = core.b64u(os.urandom(16)), str(int(time.time()))
        c = ph._conn(u.hostname or "", u.port or 443)
        c.putrequest(method, path)
        for k, v in {"Authorization": "Bearer " + ph.session, "X-Device": ph.device, "X-Ts": ts, "X-Nonce": nonce, "X-View": sid,
                     "X-Sig": core.b64u(core.sign(ph.key, core.request_message(method, path, ts, nonce, b"", ph.session)))}.items():
            c.putheader(k, v)
        if chunked:
            c.putheader("Transfer-Encoding", "chunked")
        c.endheaders()
        return c

    def stream(self, sid: str | None = None) -> int:
        self.vc = self._open("GET", "/api/view/stream", sid or self.sid)
        self.vr = self.vc.getresponse()
        return self.vr.status

    def record(self, timeout: float = 4.0) -> tuple[int, bytes] | None:
        self.vc.sock.settimeout(timeout) if self.vc.sock else None
        head = self.vr.fp.read(4)
        if len(head) < 4:
            return None
        return self.down.open(self.vr.fp.read(struct.unpack(">I", head)[0]))

    def until(self, kind: int, timeout: float = 5.0) -> bytes:
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            r = self.record()
            if r is None:
                break
            if r[0] == kind:
                return r[1]
        raise AssertionError("no record of kind %d" % kind)

    def hands(self) -> None:
        self.ic = self._open("POST", "/api/view/input", self.sid, chunked=True)

    def send(self, raw: bytes) -> None:
        self.ic.sock.sendall(b"%x\r\n" % len(raw) + raw + b"\r\n")

    def act(self, **e: Any) -> bytes:
        rec = self.up.seal(0, json.dumps(e).encode())
        self.send(rec)
        return rec


@unittest.skipUnless(mlkem.available(), "this OpenSSL has no ML-KEM")
class Watching(unittest.TestCase):
    def setUp(self) -> None:
        FakeWatch.reload_now = False
        self.env = _LiveEnv(self)
        self.state: dict[str, Any] = {"locked": False}
        self.hidden: list[bool] = []
        self.log: list[str] = []
        self.done: list[dict] = []
        self.opened: list[str] = []
        self.chunks: list[Any] = [SPS + IDR, P(1), P(2)]
        test = self

        class Hands:
            def __init__(self, mon: dict) -> None:
                self.closed = False

            def do(self, e: dict) -> None:
                test.done.append(e)

            def close(self) -> None:
                test.log.append("released")

        def opener(mon: dict, quality: str) -> tuple[Any, bytes]:
            test.log.append("capture")
            test.opened.append(quality)
            test.cap = FakeCapture(test.chunks[1:])
            return test.cap, test.chunks[0]

        def hide(on: bool) -> bool:
            test.log.append("hide" if on else "show")
            test.hidden.append(on)
            return True
        self.view = view.Viewer(allowed=self.env.app._view_mode, locked=lambda: self.state["locked"], notify=lambda t, b: self.log.append("told"),
                                monitor=lambda: dict(MON), opener=opener, hide=hide, hands=Hands, state=self.env.run / "view.json", watch=FakeWatch)
        self.env.app.view = self.view
        p = mock.patch.object(view.shutil, "which", lambda n: "/usr/bin/" + n)
        p.start()
        self.addCleanup(p.stop)

    def phone(self, mode: str = "watch") -> Client:
        ph = self.env.pair_phone(allow_polkit=False)
        if mode != "off":
            self.env.devices.set_view(mode, ph.device)
        return Client(ph)

    def ended(self) -> str:
        for _ in range(100):
            if self.view.session and self.view.session.ended.is_set() and self.hidden and self.hidden[-1] is False:
                return self.view.session.reason
            time.sleep(0.03)
        self.fail("the session did not end")

    # ---- asking from the phone
    def test_only_a_person_at_the_computer_can_say_yes(self) -> None:
        c, now, asked, answers = self.phone("off"), [100.0], [], ["", "watch", "control"]
        jobs: list[Any] = []
        self.env.app.view_ask = view.Asker(self.env.devices.set_view, form=lambda n: (asked.append(n), answers.pop(0))[1], mono=lambda: now[0], thread=jobs.append)
        ask = lambda: c.ph.call("POST", "/api/view/ask", {})                               # noqa: E731
        info = lambda: c.ph.call("GET", "/api/native-info")[1]                             # noqa: E731
        self.assertEqual((ask()[0], info()["view_ask"], info()["view"]), (200, "waiting", "off"))
        self.assertEqual((ask()[0], len(jobs)), (200, 1))                                  # asking twice shows one card
        jobs.pop()()
        self.assertEqual((info()["view_ask"], info()["view"], ask()[0]), ("refused", "off", 429))
        now[0] += view.ASK_AGAIN + 1
        self.assertEqual(ask()[0], 200)
        jobs.pop()()
        self.assertEqual((info()["view_ask"], info()["view"]), ("", "watch"))
        self.assertEqual(asked, ["Native Phone"] * 2)
        self.env.state["locked"] = True
        self.assertEqual(ask()[0], 409)
        self.env.state["locked"] = False
        with mock.patch.object(core, "policy_allows_view", lambda: (False, "no")):
            self.assertEqual((ask()[0], info()["view_ask_path"]), (403, ""))

    def test_the_card_answers(self) -> None:
        from companion import insight
        for rc, out, want in ((0, '{"ok": true, "button": "ok"}', "control"), (0, '{"ok": true, "button": "watch"}', "watch"),
                              (1, '{"ok": false}', ""), (0, "junk", ""), (2, "", "")):
            with mock.patch.object(insight, "in_own_unit", lambda argv, **k: (rc, out)):
                self.assertEqual(view.ask_form("Phone"), want)

    # ---- who may watch
    def test_off_until_turned_on_for_this_phone(self) -> None:
        c = self.phone("off")
        self.assertEqual(c.ph.call("GET", "/api/native-info")[1]["view"], "off")
        self.assertEqual(c.start()[0], 403)
        self.assertEqual(self.log, [])
        self.env.devices.set_view("watch", c.ph.device)
        self.assertEqual(c.start()[0], 200)

    def test_abandoned_start_expires_so_another_phone_is_not_blocked(self) -> None:
        c1, c2 = self.phone("watch"), self.phone("watch")
        self.assertEqual(c1.start()[0], 200)
        self.assertEqual(c2.start()[0], 409)
        self.view.session.started -= view.START_TIMEOUT + 1
        self.assertEqual(c2.start()[0], 200)

    def test_input_stops_immediately_after_stop_or_revoked_permission(self) -> None:
        c = self.phone("control")
        self.assertEqual(c.start()[0], 200)
        s = self.view.session
        s.streaming = True
        self.view._shown(s, True)
        self.view._state_file().unlink()
        rec = c.up.seal(0, json.dumps({"t": "click", "x": 0.5, "y": 0.5}).encode())
        self.assertFalse(self.view.feed(s, rec))
        self.assertEqual(s.reason, "stopped")
        self.assertEqual(self.done, [])

    def test_organisation_policy_wins(self) -> None:
        c = self.phone("control")
        with mock.patch.object(core, "policy_allows_view", lambda: (False, "no")):
            self.assertEqual(c.start()[0], 403)
        self.assertEqual(core.policy_allows_view({"allow_phone_view": False})[0], False)
        self.assertEqual(core.policy_allows_view({})[0], True)

    def test_not_while_locked_and_it_stops_when_the_screen_locks(self) -> None:
        c = self.phone()
        self.state["locked"] = True
        self.assertEqual(c.start()[1]["error"], "locked")
        self.state["locked"] = False
        c.start()
        c.stream()
        c.until(view.T_KEY)
        self.state["locked"] = True
        self.assertEqual(json.loads(c.until(view.T_END))["reason"], "locked")
        self.ended()

    def test_another_phone_cannot_join_or_take_over(self) -> None:
        a, b = self.phone(), self.phone()
        a.start()
        self.assertEqual(b.start()[1]["error"], "busy")
        self.assertEqual(b.stream(a.sid), 409)
        self.assertEqual(a.stream(), 200)

    def test_unsigned_requests_get_nothing(self) -> None:
        c = self.phone()
        c.start()
        for m, p in (("GET", "/api/view/stream"), ("POST", "/api/view/input"), ("POST", "/api/view/start")):
            self.assertEqual(c.ph.raw(m, p, headers={"X-View": c.sid})[0], 401)
        self.assertNotIn("capture", self.log)

    # ---- encryption
    def test_no_post_quantum_key_no_session(self) -> None:
        c = self.phone()
        for bad in ("", core.b64u(b"\1" * 100)):
            self.assertEqual(c.start(kem=bad)[0], 400)
        with mock.patch.object(mlkem, "encapsulate", side_effect=mlkem.Unavailable("old")):
            self.assertEqual(c.start()[1]["error"], "pq")

    def test_every_session_has_new_keys_and_the_video_is_not_readable(self) -> None:
        c = self.phone()
        c.start()
        first = c.down
        c.stream()
        head = c.vr.fp.read(4)
        raw = c.vr.fp.read(struct.unpack(">I", head)[0])
        self.assertNotIn(b"quality", raw)
        self.assertEqual(first.open(raw)[0], view.T_INFO)
        c.start()
        self.assertNotEqual(first._aead, c.down._aead)

    # ---- the picture
    def test_private_windows_are_hidden_before_the_first_frame_and_shown_again_after(self) -> None:
        c = self.phone()
        c.start()
        c.stream()
        self.assertEqual(json.loads(c.until(view.T_INFO))["w"], 1920)
        self.assertEqual(c.until(view.T_KEY), SPS + IDR)
        self.assertEqual(c.until(view.T_DELTA), P(1))
        self.assertEqual(c.until(view.T_DELTA), P(2), "the last picture of a still screen is not held back")
        self.assertLess(self.log.index("hide"), self.log.index("capture"))
        self.assertIn("told", self.log)
        self.assertEqual(json.loads((self.env.run / "view.json").read_text())["name"], "Native Phone")
        c.vr.close()
        c.vc.close()
        (self.env.run / "view.json").unlink()                            # Stop on the computer
        self.assertIn(self.ended(), ("stopped", "closed"))
        self.assertTrue(self.cap.closed)

    def test_nothing_is_sent_when_hiding_fails(self) -> None:
        self.view._hide = lambda on: False
        c = self.phone()
        c.start()
        c.stream()
        self.assertEqual(json.loads(c.until(view.T_END))["reason"], "privacy")
        self.assertNotIn("capture", self.log)

    def test_a_settings_reload_hides_again_before_anything_else_is_sent(self) -> None:
        c = self.phone()
        c.start()
        c.stream()
        c.until(view.T_DELTA)
        c.until(view.T_DELTA)
        FakeWatch.reload_now = True
        self.cap.chunks.append(P(7))                                      # may show a private window
        self.assertEqual(c.record()[0], view.T_INFO, "not that picture: a fresh start")
        self.assertEqual(self.log[-3:].count("hide") + self.log[-2:].count("capture"), 2)

    def test_stop_and_turning_it_off_end_it(self) -> None:
        for how, reason in (("stop", "stopped"), ("off", "off"), ("unpair", "off")):
            c = self.phone()
            c.start()
            c.stream()
            c.until(view.T_KEY)
            if how == "stop":
                (self.env.run / "view.json").unlink()
            elif how == "off":
                self.env.devices.set_view("off", c.ph.device)
            else:
                self.env.devices.remove(c.ph.device)
            self.assertEqual(json.loads(c.until(view.T_END))["reason"], reason, how)
            self.ended()
            self.assertFalse((self.env.run / "view.json").exists())

    def test_a_slow_phone_gets_a_smaller_picture(self) -> None:
        s = view.Session({"id": "d", "name": "n"}, False, view.SHARP, True, MON, "s", b"1" * 32, b"2" * 32, None)
        self.view.session = s
        self.view._allowed = lambda d: "watch"
        self.chunks = [SPS + IDR, P(0), P(1)]
        it = self.view._run(s)
        for _ in range(2):
            next(it)
        self.cap.chunks += [P(i, 400_000) for i in range(12)]     # the phone is not reading; pictures pile up
        end = time.monotonic() + 10
        while self.cap.chunks and time.monotonic() < end:
            time.sleep(0.02)
        time.sleep(0.2)
        for _ in range(60):
            next(it)
            if len(self.opened) > 1:
                break
        it.close()
        self.assertEqual(self.opened[:2], [view.SHARP, view.BALANCED])

    def test_a_thin_stream_that_falls_behind_counts_as_slow_too(self) -> None:
        cap = FakeCapture([P(0), P(1), P(2)])
        r = view._Reader(cap, SPS + IDR)
        with mock.patch.object(view, "QUEUE_SECONDS", 0.2):
            time.sleep(0.5)
            self.assertTrue(r.get(1))
            self.assertTrue(r.behind())
            cap.chunks += [P(3), P(4)]
            self.assertTrue(r.get(1))
            self.assertFalse(r.behind())                                  # caught up
        r.stop()

    def test_the_phone_hears_the_end_before_the_recorder_is_stopped(self) -> None:
        c = self.phone("watch")
        c.start()
        c.stream()
        c.until(view.T_KEY)
        real = self.cap.close
        with mock.patch.object(self.cap, "close", lambda: (time.sleep(1.5), real())):
            t = time.monotonic()
            (self.env.run / "view.json").unlink()
            c.until(view.T_END)
            self.assertLess(time.monotonic() - t, 1.4)
            self.ended()

    # ---- using it
    def test_watching_never_allows_input(self) -> None:
        c = self.phone("watch")
        self.assertFalse(c.start()[1]["control"])
        c.stream()
        c.hands()
        c.ic.sock.settimeout(3)
        self.assertIn(b"409", c.ic.sock.recv(60))
        self.assertEqual(self.done, [])

    def test_input_arrives_in_order_and_tampering_ends_the_session(self) -> None:
        c = self.phone("control")
        self.assertTrue(c.start()[1]["control"])
        c.stream()
        c.until(view.T_KEY)
        c.hands()
        rec = c.act(t="click", x=0.5, y=0.5)
        c.act(t="text", s="hi")
        for _ in range(60):
            if len(self.done) == 2:
                break
            time.sleep(0.03)
        self.assertEqual([e["t"] for e in self.done], ["click", "text"])
        c.send(rec)                                                       # the same record again
        self.assertEqual(json.loads(c.until(view.T_END))["reason"], "tampered")
        self.ended()
        self.assertEqual(len(self.done), 2)
        self.assertIn("released", self.log, "no button stays held down")


class Pictures(unittest.TestCase):
    def test_cuts_a_stream_into_whole_pictures_however_it_arrives(self) -> None:
        pics = [SPS + IDR, P(1), P(2), SPS + IDR, P(3)]
        data = b"".join(pics)
        for step in (1, 2, 3, 7, 50, len(data)):
            f, out = view.Frames(), []
            for i in range(0, len(data), step):
                out += f.feed(data[i:i + step])
            out.append(f.flush())
            self.assertEqual([p for _k, p in out], pics, step)
            self.assertEqual([k for k, _p in out], [True, False, False, True, False], step)
        self.assertIsNone(view.Frames().flush())

    @unittest.skipUnless(shutil.which("ffmpeg") and shutil.which("ffprobe"), "ffmpeg not installed")
    def test_real_h264(self) -> None:
        r = subprocess.run(["ffmpeg", "-v", "error", "-f", "lavfi", "-i", "testsrc=size=320x240:rate=30", "-frames:v", "20", "-c:v", "libx264", "-preset", "ultrafast",
                            "-tune", "zerolatency", "-x264-params", "sliced-threads=0", "-g", "10", "-pix_fmt", "yuv420p", "-f", "h264", "-"], capture_output=True, timeout=60)
        if r.returncode:
            self.skipTest("no libx264 here")
        f = view.Frames()
        out = f.feed(r.stdout) + [f.flush()]
        self.assertEqual((len(out), [i for i, o in enumerate(out) if o[0]]), (20, [0, 10]))
        self.assertEqual(b"".join(o[1] for o in out), r.stdout)

    def test_sizes_and_commands(self) -> None:
        self.assertEqual(view.picture_size(MON, view.SHARP), (1920, 1200))
        self.assertEqual(view.picture_size(MON, view.BALANCED), (1280, 800))
        self.assertEqual(view.picture_size({"width": 1080, "height": 2400}, view.SAVER), (432, 960))
        a = view.capture_argv(MON, view.SAVER, ("h264_vaapi", "/dev/dri/renderD128"))
        self.assertIn("scale_vaapi=w=960:h=600:format=nv12:out_range=full", a)
        self.assertEqual(a[a.index("-o") + 1], "DP-1")
        self.assertIn("-D", a)
        self.assertEqual(a[a.index("-r") + 1], "20")
        self.assertIn("g=40", a)
        b = view.capture_argv(MON, view.SHARP, ("h264_vaapi", "/dev/dri/renderD128"))
        self.assertIn("-D", b)
        self.assertEqual(b[b.index("-r") + 1], "30")
        self.assertIn("g=60", b)
        u = view.in_unit(b)
        self.assertIn("KillSignal=SIGINT", u)
        self.assertIn("TimeoutStopSec=3s", u)
        self.assertIn("SuccessExitStatus=SIGINT SIGTERM SIGPIPE 130 141 143", u)

    def test_capture_close_stops_transient_unit(self) -> None:
        stopped = []

        class FakeProc:
            def terminate(self) -> None:
                pass

            def wait(self, _timeout: float) -> int:
                return 0

            def kill(self) -> None:
                pass

        with mock.patch.object(view.subprocess, "Popen", return_value=FakeProc()), \
                mock.patch.object(view.subprocess, "run", side_effect=lambda cmd, **kw: stopped.append(cmd)):
            cap = view.Capture(["wf-recorder"], wrap=lambda argv: ["systemd-run", "--unit=obuntu-phone-view-deadbeef", "--", *argv])
            self.assertEqual(cap.unit, "obuntu-phone-view-deadbeef")
            cap.close()
        self.assertEqual(stopped, [["systemctl", "--user", "stop", "--no-block", "obuntu-phone-view-deadbeef"]])

    def test_falls_back_to_an_encoder_that_works(self) -> None:
        tried = []

        def start(argv: list[str]) -> FakeCapture:
            tried.append(argv[argv.index("-c") + 1])
            return FakeCapture([b"x"] if tried[-1] == "libx264" else [b""])
        with mock.patch.object(view, "_good_encoder", None):
            _c, first = view.open_capture(MON, view.SHARP, start, lambda: [("h264_vaapi", "/dev/dri/renderD128"), ("libx264", "")])
            self.assertEqual((tried, first), (["h264_vaapi", "libx264"], b"x"))
            view.open_capture(MON, view.SHARP, start, lambda: [("h264_vaapi", "/dev/dri/renderD128"), ("libx264", "")])
            self.assertEqual(tried[2:], ["libx264"], "remembered")


class Private(unittest.TestCase):
    def test_the_patterns_need_no_look_around_and_match_the_same_windows(self) -> None:
        cls, title = view.private_patterns()
        for rx in (cls, title):
            self.assertNotRegex(rx, r"\(\?[=!<]", "Hyprland's RE2 has no look-around")
        full = lambda rx, s: re.fullmatch(rx, s, re.S) is not None       # noqa: E731
        for c in ("chrome-teams.microsoft.com__-Default", "teams-for-linux", "Slack", "org.keepassxc.KeePassXC", "Bitwarden", "org.mozilla.Thunderbird"):
            self.assertTrue(full(cls, c), c)
        for c in ("steam", "firefox", "com.mitchellh.ghostty", "org.gnome.Calculator"):
            self.assertFalse(full(cls, c), c)
        self.assertTrue(full(title, "Inbox (3) - Gmail - Zen"))
        self.assertFalse(full(title, "How teams work - Wikipedia"))
        self.assertIsNotNone(re.fullmatch(view.PRIVATE_LAYERS, "obuntu-computer-hud"))
        with mock.patch("ai.providers.load_full_policy", lambda: {"computer": {"cloud_screenshot_unblock_apps": ["Slack"]}}):
            cls2, _ = view.private_patterns()
            self.assertTrue(full(cls2, "Slack"), "cloud screenshot exceptions must not reveal chat windows on the phone")

    def test_hide_reports_failure(self) -> None:
        said = []
        self.assertTrue(view.hide_private(True, lambda *a: said.append(a) or True))
        self.assertTrue(any("no_screen_share" in a[1] for a in said))
        self.assertFalse(view.hide_private(True, lambda *a: "title" not in a[1]))


class Using(unittest.TestCase):
    def setUp(self) -> None:
        self.locked = False
        self.moves: list[str] = []
        self.ran: list[list[str]] = []
        self.h = view.Hands(MON, lambda: self.locked)
        self.h._ptr = self.ptr = mock.Mock()
        for p in (mock.patch("computer.hypr_ipc.hypr_dispatch", lambda a, *k: self.moves.append(a) or (True, "")),
                  mock.patch.object(view.subprocess, "run", lambda a, **k: self.ran.append(a))):
            p.start()
            self.addCleanup(p.stop)

    def test_points_land_on_the_right_monitor_and_scale(self) -> None:
        self.h.do({"t": "click", "x": 0.5, "y": 1.7})
        self.assertEqual(self.moves, ["movecursor 867 959"])              # 100 + half of 1920/1.25; clamped to 1200/1.25
        self.assertEqual([c.args for c in self.ptr.button.call_args_list], [("left", True), ("left", False)])

    def test_nothing_happens_on_the_lock_screen(self) -> None:
        self.locked = True
        for e in ({"t": "text", "s": "pw"}, {"t": "key", "k": "Return"}, {"t": "click", "x": 0, "y": 0}, {"t": "action", "a": "close"}):
            self.h.do(e)
        self.assertEqual((self.moves, self.ran, self.ptr.button.called), ([], [], False))

    def test_only_known_keys_and_actions(self) -> None:
        for e in ({"t": "key", "k": "F1"}, {"t": "key", "k": "a"}, {"t": "action", "a": "exec rm"}, {"t": "text", "s": "\x1b\n"}, {"t": "nope"}):
            self.h.do(e)
        self.assertEqual((self.ran, self.moves), ([], []))
        self.h.do({"t": "key", "k": "c", "m": ["ctrl", "super"]})
        self.assertEqual(self.ran, [["wtype", "-M", "ctrl", "-k", "c", "-m", "ctrl"]])
        self.h.do({"t": "text", "s": "--help; $(reboot)"})
        self.assertEqual(self.ran[-1], ["wtype", "--", "--help; $(reboot)"], "typed, never run")


if __name__ == "__main__":
    unittest.main()
