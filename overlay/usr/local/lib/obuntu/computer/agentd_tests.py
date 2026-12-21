"""Unit tests for obuntu-agentd (computer/agentd.py) and its client, with fake Hyprland, fake
AT-SPI walker and fake actions. Nothing here touches a display, Hyprland, AT-SPI or the network.

    cd overlay/usr/local/lib/obuntu && python3 -m unittest -q computer.agentd_tests
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import json
import os
import pathlib
import socket
import tempfile
import threading
import time
import unittest
from unittest import mock

from computer import Rect, UIElement, agentd, agentd_client, perception


def raw_client(addr: str, cls: str, title: str, pid: int, x: int, y: int, w: int = 800, h: int = 600, ws: str = "1"):
    return {"address": addr, "class": cls, "title": title, "pid": pid, "at": [x, y], "size": [w, h],
            "workspace": {"id": int(ws) if ws.isdigit() else -1, "name": ws}}


class FakeHypr:
    def __init__(self) -> None:
        self.clients = [raw_client("0xaa", "org.example.Editor", "notes for someone@example.com", 101, 100, 50),
                        raw_client("0xbb", "org.example.Files", "Files", 202, 1000, 50)]
        self.active_addr = "0xaa"
        self.ws = "1"
        self.calls: list[str] = []

    def __call__(self, cmd: str):
        self.calls.append(cmd)
        if cmd == "monitors":
            return [{"name": "M1", "x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "transform": 0,
                     "focused": True, "activeWorkspace": {"id": 1, "name": self.ws}}]
        if cmd == "clients":
            return [dict(c) for c in self.clients]
        if cmd == "activewindow":
            return next((dict(c) for c in self.clients if c["address"] == self.active_addr), {})
        if cmd == "cursorpos":
            return {"x": 5, "y": 6}
        return None


class FakeWalker:
    """Returns global-coordinate elements for the window it is given (like Pilot's walker)."""

    def __init__(self) -> None:
        self.calls = 0
        self.extra: dict[int, list[tuple[str, str]]] = {}

    def __call__(self, win, max_elements, budget_s):
        self.calls += 1
        x, y = win["x"], win["y"]
        els = [
            UIElement(id="e1", role="button", name="Save", rect=Rect(x + 10, y + 20, 60, 24), clickable=True,
                      _atspi_ref=(":1.42", "/org/a11y/atspi/accessible/7")),
            UIElement(id="e2", role="textbox", name="Mail someone@example.com", rect=Rect(x + 10, y + 60, 300, 24),
                      editable=True, value="private draft text"),
            UIElement(id="e3", role="password", name="Password", rect=Rect(x + 10, y + 100, 300, 24),
                      editable=True, sensitive=True, value="<HIDDEN_PASSWORD>"),
        ]
        for i, (role, name) in enumerate(self.extra.get(win["pid"], []), 4):
            els.append(UIElement(id=f"e{i}", role=role, name=name, rect=Rect(x + 10, y + 100 + 40 * i, 80, 24)))
        return els[:max_elements]


class FakeActions(agentd.Actions):
    def __init__(self) -> None:
        self.log: list[tuple] = []

    def invoke(self, el):
        self.log.append(("invoke", el.id, el.rect.x, el.rect.y))
        return True, f"pressed {el.name}"

    def set_text(self, el, text, focus):
        self.log.append(("set_text", el.id, text, focus))
        return "ok", "set", focus

    def grab_focus(self, el):
        self.log.append(("focus", el.id))
        return True

    def dispatch(self, args):
        self.log.append(("dispatch", args))
        return True, "ok"


class Clock:
    def __init__(self) -> None:
        self.t = 1000.0

    def __call__(self) -> float:
        return self.t


# ---------------------------------------------------------------------------
# Pure parts
# ---------------------------------------------------------------------------

class PressureTests(unittest.TestCase):
    def test_parse_and_levels(self):
        txt = "some avg10=12.50 avg60=1.00 avg300=0.00 total=1\nfull avg10=3.00 avg60=0 avg300=0 total=2\n"
        self.assertEqual(agentd.parse_pressure(txt), {"some": 12.5, "full": 3.0})
        self.assertEqual(agentd.backoff_level({}), 0)
        self.assertEqual(agentd.backoff_level({"cpu": {"some": 45}}), 1)
        self.assertEqual(agentd.backoff_level({"io": {"some": 50, "full": 10}}), 1)
        self.assertEqual(agentd.backoff_level({"cpu": {"some": 80}}), 2)
        self.assertEqual(agentd.backoff_level({"memory": {"some": 30, "full": 12}}), 2)

    def test_read_pressure_from_dir(self):
        with tempfile.TemporaryDirectory() as d:
            pathlib.Path(d, "cpu").write_text("some avg10=41.00 avg60=0 avg300=0 total=0\n")
            p = agentd.read_pressure(d)
        self.assertEqual(p, {"cpu": {"some": 41.0}})


class EventParseTests(unittest.TestCase):
    def test_parse_event(self):
        self.assertEqual(agentd.parse_event("activewindowv2>>55d0c1"), ("activewindowv2", ["55d0c1"]))
        self.assertEqual(agentd.parse_event("windowtitlev2>>aa,a, b"), ("windowtitlev2", ["aa", "a", " b"]))
        self.assertEqual(agentd.norm_addr("55D0"), "0x55d0")
        self.assertEqual(agentd.norm_addr("0xab"), "0xab")
        self.assertEqual(agentd.norm_addr(""), "")

    def test_find_instance_prefers_live_env(self):
        with tempfile.TemporaryDirectory() as d:
            rt = pathlib.Path(d)
            for sig in ("old", "new"):
                (rt / "hypr" / sig).mkdir(parents=True)
                (rt / "hypr" / sig / ".socket2.sock").touch()
            os.utime(rt / "hypr" / "old" / ".socket2.sock", (1, 1))
            with mock.patch.dict(os.environ, {"HYPRLAND_INSTANCE_SIGNATURE": ""}):
                self.assertEqual(agentd.find_hypr_instance(rt), "new")
            with mock.patch.dict(os.environ, {"HYPRLAND_INSTANCE_SIGNATURE": "old"}):
                self.assertEqual(agentd.find_hypr_instance(rt), "old")
            self.assertIsNone(agentd.find_hypr_instance(rt / "nothing"))


class ModelTests(unittest.TestCase):
    def setUp(self):
        self.h, self.w, self.clk = FakeHypr(), FakeWalker(), Clock()
        self.m = agentd.DesktopModel(self.h, self.w, clock=self.clk)
        self.assertTrue(self.m.refresh_hypr())

    def test_windows_and_active(self):
        self.assertEqual(list(self.m.windows), ["0xaa", "0xbb"])
        self.assertEqual(self.m.active["class"], "org.example.Editor")
        self.assertTrue(self.m.windows["0xaa"]["focused"])
        self.assertEqual(self.m.active_workspace, "1")

    def test_cached_walk_and_stitching_after_move(self):
        e, walked = self.m.elements_entry("0xaa")
        self.assertTrue(walked)
        self.assertEqual(e.elements[0].rect.x, 10)            # stored window-relative
        _, walked = self.m.elements_entry("0xaa")
        self.assertFalse(walked)
        self.assertEqual(self.w.calls, 1)
        self.h.clients[0]["at"] = [400, 300]                   # window moved: no new walk needed
        self.m.refresh_hypr()
        _, walked = self.m.elements_entry("0xaa")
        self.assertFalse(walked)
        self.assertEqual(self.m.stitched("0xaa")[0].rect.x, 410)
        self.assertEqual(self.m.stitched("0xaa")[0].rect.y, 320)

    def test_resize_and_atspi_dirty_rewalk(self):
        self.m.elements_entry("0xaa")
        self.h.clients[0]["size"] = [900, 600]
        self.m.refresh_hypr()
        self.assertFalse(self.m.entry_fresh("0xaa"))
        _, walked = self.m.elements_entry("0xaa")
        self.assertTrue(walked)
        self.assertEqual(self.m.mark_pid_dirty(101), ["0xaa"])
        self.assertEqual(self.m.mark_pid_dirty(999), [])
        _, walked = self.m.elements_entry("0xaa")
        self.assertTrue(walked)
        self.assertEqual(self.w.calls, 3)

    def test_stale_ok_serves_recent_cache_under_pressure(self):
        self.m.elements_entry("0xaa")
        self.m.mark_pid_dirty(101)
        _, walked = self.m.elements_entry("0xaa", stale_ok_s=5.0)
        self.assertFalse(walked)
        self.clk.t += 6
        _, walked = self.m.elements_entry("0xaa", stale_ok_s=5.0)
        self.assertTrue(walked)

    def test_focus_and_title_events_need_no_request(self):
        n = len(self.h.calls)
        self.assertEqual(self.m.on_hypr_event("activewindowv2", ["bb"]), "focus")
        self.assertEqual(self.m.active["address"], "0xbb")
        self.assertTrue(self.m.windows["0xbb"]["focused"])
        self.assertFalse(self.m.windows["0xaa"]["focused"])
        self.assertEqual(self.m.on_hypr_event("windowtitlev2", ["bb", "New, title"]), "title")
        self.assertEqual(self.m.windows["0xbb"]["title"], "New, title")
        self.assertEqual(self.m.active["title"], "New, title")
        self.assertEqual(len(self.h.calls), n)
        self.assertEqual(self.m.on_hypr_event("activewindowv2", ["ffff"]), "refresh")   # unknown window
        self.assertEqual(self.m.on_hypr_event("bell", []), "ignore")

    def test_close_drops_cache_and_refs_go_stale(self):
        e, _ = self.m.elements_entry("0xaa")
        ref = f"0xaa/{e.gen}/e1"
        addr, el, err = self.m.find(ref)
        self.assertEqual((addr, el.id, err), ("0xaa", "e1", ""))
        self.m.mark_pid_dirty(101)
        self.m.elements_entry("0xaa")
        self.assertIn("stale", self.m.find(ref)[2])
        self.assertEqual(self.m.on_hypr_event("closewindow", ["aa"]), "refresh")
        self.h.clients.pop(0)
        self.h.active_addr = "0xbb"
        self.m.ensure_hypr()
        self.assertNotIn("0xaa", self.m.cache)
        self.assertEqual(self.m.find("garbage")[2], "bad ref")

    def test_lru_limit(self):
        self.m.max_windows = 1
        self.m.elements_entry("0xaa")
        self.m.elements_entry("0xbb")
        self.assertEqual(list(self.m.cache), ["0xbb"])

    def test_layer_close_resets_settled_ms(self):
        # A closing layer (AI Hub) is still fading out on screen after it leaves `hyprctl layers`;
        # snapshots say how long the picture has been still so OCR can wait for it.
        self.clk.t += 10
        self.assertGreaterEqual(agentd.build_view(self.m, elements=False, remote=False)["settled_ms"], 10_000)
        self.assertEqual(self.m.on_hypr_event("closelayer", ["quickshell"]), "ignore")
        self.clk.t += 0.1
        self.assertEqual(agentd.build_view(self.m, elements=False, remote=False)["settled_ms"], 100)
        self.m.on_hypr_event("windowtitlev2", ["aa", "x"])               # a title change: no repaint wait
        self.assertEqual(agentd.build_view(self.m, elements=False, remote=False)["settled_ms"], 100)

    def test_hyprland_down(self):
        m = agentd.DesktopModel(lambda cmd: None, self.w)
        self.assertFalse(m.refresh_hypr())
        self.assertFalse(m.ensure_hypr())


class ViewAndConditionTests(unittest.TestCase):
    def setUp(self):
        self.m = agentd.DesktopModel(FakeHypr(), FakeWalker(), clock=Clock())
        self.m.refresh_hypr()
        self.m.elements_entry("0xaa")

    def test_local_view_keeps_refs_and_redacts_pii(self):
        v = agentd.build_view(self.m, elements=True, remote=False)
        self.assertIn("someone@example.com", v["active"]["title"])        # titles: local callers see them
        e1, e2, e3 = v["elements"]
        self.assertEqual(e1["atspi_ref"], [":1.42", "/org/a11y/atspi/accessible/7"])
        self.assertTrue(e1["ref"].startswith("0xaa/"))
        self.assertNotIn("someone@example.com", e2["name"])               # PII-redacted by default
        self.assertEqual(e3["value"], "<HIDDEN_PASSWORD>")

    def test_remote_view_hides_titles_values_and_refs(self):
        v = agentd.build_view(self.m, elements=True, remote=True)
        self.assertEqual(v["active"]["title"], agentd.HIDDEN)
        self.assertTrue(all(w["title"] == agentd.HIDDEN for w in v["windows"]))
        self.assertTrue(all("atspi_ref" not in e for e in v["elements"]))
        self.assertEqual(v["elements"][1]["value"], agentd.HIDDEN)
        self.assertEqual(v["elements"][0]["name"], "Save")                 # UI labels stay usable

    def test_conditions(self):
        v = agentd.build_view(self.m, elements=True, remote=False)
        ev = agentd.evaluate
        self.assertTrue(ev({"window": {"class": "org.example.files"}}, v)[0])
        self.assertFalse(ev({"window": {"class": "org.example.Files"}, "state": "focused"}, v)[0])
        self.assertTrue(ev({"window": {"class": "org.example.Editor"}, "state": "focused"}, v)[0])
        self.assertTrue(ev({"window": {"class": "nope"}, "state": "gone"}, v)[0])
        self.assertTrue(ev({"element": {"name": "save", "role": "button"}}, v)[0])
        self.assertTrue(ev({"element": {"name_contains": "pass"}}, v)[0])
        self.assertTrue(ev({"element": {"name": "Open"}, "state": "gone"}, v)[0])
        self.assertTrue(ev({"workspace": "1"}, v)[0])
        rv = agentd.build_view(self.m, elements=False, remote=True)
        self.assertFalse(ev({"window": {"title_contains": "notes"}}, rv)[0])   # remote cannot probe titles
        for bad in ({}, {"window": {"colour": 1}}, {"element": {"name": "x"}, "state": "focused"}, "x", {"window": {}}):
            with self.assertRaises(ValueError):
                agentd.validate_condition(bad)


class GuardTests(unittest.TestCase):
    def test_vsock_peer_must_be_host(self):
        self.assertTrue(agentd.Agentd.peer_allowed(None, (agentd.VMADDR_CID_HOST, 1234), remote=True))
        self.assertFalse(agentd.Agentd.peer_allowed(None, (3, 1234), remote=True))
        self.assertFalse(agentd.Agentd.peer_allowed(None, "x", remote=True))

    def test_vsock_refused_outside_vm(self):
        d = agentd.Agentd(agentd.DesktopModel(FakeHypr(), FakeWalker()), loop=None,
                          socket_path=pathlib.Path("/nonexistent/x.sock"))
        with mock.patch.object(agentd, "log"):
            self.assertFalse(d.listen_vsock(7351, vm_check=lambda: False))
        self.assertEqual(d.listeners, [])
        self.assertIsNone(d.vsock_port)


# ---------------------------------------------------------------------------
# The running daemon over a real unix socket (GLib loop in a thread, all backends fake)
# ---------------------------------------------------------------------------

class DaemonTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        rt = pathlib.Path(self.tmp.name)
        self.sock = rt / "obuntu" / "agentd.sock"
        self.abort, self.pause = rt / "abort", rt / "pause"
        self.patches = [mock.patch.object(agentd, "ABORT_FLAG_PATH", self.abort),
                        mock.patch.object(agentd, "PAUSE_FLAG_PATH", self.pause),
                        mock.patch.object(agentd, "log")]
        for p in self.patches:
            p.start()
        self.h, self.w, self.acts = FakeHypr(), FakeWalker(), FakeActions()
        self.loop = agentd.GLibLoop()
        self.model = agentd.DesktopModel(self.h, self.w)
        self.pressure = {"cpu": {"some": 0.0}}
        self.d = agentd.Agentd(self.model, self.loop, socket_path=self.sock, actions=self.acts,
                               pressure=lambda: self.pressure, runtime=rt)
        self.d.start(atspi=False, hypr=False)
        self.model.refresh_hypr()
        self.th = threading.Thread(target=self.loop.run, daemon=True)
        self.th.start()

    def tearDown(self):
        done = threading.Event()
        self.loop.call_later(0, lambda: (self.d.close(), self.loop.quit(), done.set()))
        done.wait(3)
        self.th.join(3)
        for p in self.patches:
            p.stop()
        self.tmp.cleanup()

    def call(self, method, **params):
        return agentd_client.call(method, path=self.sock, timeout=params.pop("_t", 3.0), **params)

    def on_loop(self, fn):
        self.loop.call_later(0, fn)

    def test_socket_is_private(self):
        st = self.sock.stat()
        self.assertEqual(st.st_mode & 0o777, 0o600)
        self.assertEqual(self.sock.parent.stat().st_mode & 0o777, 0o700)
        self.assertEqual(self.call("ping")["ok"], True)

    def test_bad_requests_do_not_kill_it(self):
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
            s.settimeout(3)
            s.connect(str(self.sock))
            s.sendall(b"not json\n[1]\n" + json.dumps({"id": 7, "method": "nope"}).encode() + b"\n")
            buf = b""
            while buf.count(b"\n") < 3:
                buf += s.recv(4096)
        answers = [json.loads(x) for x in buf.decode().splitlines()]
        self.assertEqual([a["ok"] for a in answers], [False, False, False])
        self.assertEqual(answers[2]["id"], 7)
        self.assertTrue(self.call("ping")["ok"])

    def test_snapshot_is_cached_between_calls(self):
        a = self.call("snapshot")
        self.assertTrue(a["ok"])
        self.assertEqual(len(a["elements"]), 3)
        self.assertEqual(a["cursor"], [5, 6])
        self.assertEqual(a["elements"][0]["rect"]["x"], 110)
        self.call("snapshot")
        self.assertEqual(self.w.calls, 1)
        self.assertEqual(self.call("snapshot", as_remote=True)["active"]["title"], agentd.HIDDEN)
        self.assertEqual(len(self.call("elements", window="0xbb")["elements"]), 3)
        self.assertFalse(self.call("elements", window="0xdead")["ok"])

    def test_act_through_refs(self):
        snap = self.call("snapshot")
        ref_save = snap["elements"][0]["ref"]
        r = self.call("act", op="invoke", ref=ref_save)
        self.assertTrue(r["ok"], r)
        self.assertEqual(self.acts.log[-1], ("invoke", "e1", 110, 70))
        r = self.call("act", op="set_text", ref=snap["elements"][1]["ref"], text="hello", focus=True)
        self.assertEqual((r["ok"], r["status"]), (True, "ok"))
        # acting marks the tree dirty: the old refs go stale after the next walk
        self.call("snapshot")
        self.assertIn("stale", self.call("act", op="invoke", ref=ref_save)["error"])
        snap = self.call("snapshot")
        self.assertIn("password", self.call("act", op="set_text", ref=snap["elements"][2]["ref"], text="x")["error"])
        self.assertIn("not editable", self.call("act", op="set_text", ref=snap["elements"][0]["ref"], text="x")["error"])
        self.assertTrue(self.call("act", op="focus", ref=snap["elements"][1]["ref"])["ok"])
        r = self.call("act", op="invoke", ref=snap["elements"][0]["ref"], as_remote=True)
        self.assertNotIn("detail", r)      # remote answers never echo element names

    def test_dispatch_allowlist(self):
        self.assertTrue(self.call("act", op="dispatch", dispatcher="workspace", arg="2")["ok"])
        self.assertEqual(self.acts.log[-1], ("dispatch", "workspace 2"))
        for disp, arg in (("exec", "foot"), ("pass", ""), ("sendshortcut", "SUPER,Q"), ("exit", ""),
                          ("workspace", "2; exec foot"), ("focuswindow", "class:a\nexec x")):
            self.assertFalse(self.call("act", op="dispatch", dispatcher=disp, arg=arg)["ok"], disp)
        self.assertEqual(len([x for x in self.acts.log if x[0] == "dispatch"]), 1)
        self.assertTrue(self.call("act", op="focus", window="0xbb")["ok"])
        self.assertEqual(self.acts.log[-1], ("dispatch", "focuswindow address:0xbb"))
        self.assertFalse(self.call("act", op="focus", window="0xdead")["ok"])

    def test_abort_and_pause_block_actions(self):
        snap = self.call("snapshot")
        self.abort.write_text("{}")
        self.assertIn("stopped", self.call("act", op="invoke", ref=snap["elements"][0]["ref"])["error"])
        self.abort.unlink()
        self.pause.touch()
        self.assertIn("paused", self.call("act", op="dispatch", dispatcher="workspace", arg="1")["error"])
        self.assertEqual(self.acts.log, [])

    def test_wait_for_window_is_event_driven(self):
        out = {}

        def waiter():
            out["r"] = agentd_client.call("wait_for", path=self.sock, timeout=5,
                                          condition={"window": {"class": "org.example.Files"}, "state": "focused"},
                                          within=4)
        t = threading.Thread(target=waiter)
        t0 = time.monotonic()
        t.start()
        time.sleep(0.2)
        self.on_loop(lambda: self.d.feed_hypr_lines(["activewindowv2>>bb"]))
        t.join(5)
        self.assertTrue(out["r"]["ok"], out)
        self.assertEqual(out["r"]["matched"]["address"], "0xbb")
        self.assertLess(time.monotonic() - t0, 1.5)

    def test_wait_for_new_window_after_refresh_event(self):
        out = {}
        t = threading.Thread(target=lambda: out.setdefault("r", agentd_client.call(
            "wait_for", path=self.sock, timeout=5, condition={"window": {"class": "org.example.New"}}, within=4)))
        t.start()
        time.sleep(0.15)
        self.h.clients.append(raw_client("0xcc", "org.example.New", "N", 303, 0, 0))
        self.on_loop(lambda: self.d.feed_hypr_lines(["openwindow>>cc,1,org.example.New,N"]))
        t.join(5)
        self.assertTrue(out["r"]["ok"], out)

    def test_wait_for_element_after_atspi_event(self):
        self.call("snapshot")
        out = {}
        t = threading.Thread(target=lambda: out.setdefault("r", agentd_client.call(
            "wait_for", path=self.sock, timeout=5, condition={"element": {"name": "Done", "role": "label"}}, within=4)))
        t.start()
        time.sleep(0.2)
        self.assertNotIn("r", out)
        self.w.extra[101] = [("label", "Done")]
        self.on_loop(lambda: self.d.on_app_changed(101))
        t.join(5)
        self.assertTrue(out["r"]["ok"], out)
        self.assertEqual(out["r"]["matched"]["name"], "Done")
        self.assertLess(out["r"]["waited_ms"], 1500)

    def test_wait_for_timeout_and_bad_condition(self):
        r = self.call("wait_for", condition={"window": {"class": "never"}}, within=0.2)
        self.assertEqual(r["error"], "timeout")
        self.assertFalse(self.call("wait_for", condition={"bogus": 1})["ok"])
        r = self.call("wait_for", condition={"workspace": "1"}, within=1)          # already true: answers at once
        self.assertTrue(r["ok"])

    def test_warm_rewalk_and_pressure_backoff(self):
        self.call("snapshot")
        n = self.w.calls
        self.on_loop(lambda: self.d.on_app_changed(101))
        time.sleep(0.8)
        self.assertEqual(self.w.calls, n + 1)            # warm: re-walked in the background
        self.pressure = {"cpu": {"some": 90.0}}
        done = threading.Event()
        self.on_loop(lambda: (self.d.poll_pressure(), done.set()))
        done.wait(2)
        self.assertEqual(self.call("status")["backoff"], 2)
        self.on_loop(lambda: self.d.on_app_changed(101))
        time.sleep(0.8)
        self.assertEqual(self.w.calls, n + 1)            # starved: no background walk
        self.call("snapshot")
        self.assertEqual(self.w.calls, n + 1)            # ...and a recent stale cache is served
        self.assertTrue(self.call("snapshot")["elements_stale"])

    def test_status_has_counts_only(self):
        s = self.call("status")
        self.assertTrue(s["ok"])
        self.assertGreater(s["rss_kb"], 0)
        blob = json.dumps(s)
        self.assertNotIn("someone@example.com", blob)
        self.assertNotIn("Save", blob)

    def test_atspi_event_pid_does_not_poison_cache_and_falls_back_to_source(self):
        class _App:
            def __init__(self, bus):
                self.bus_name = bus

        class _Obj:
            def __init__(self, bus, pid):
                self.app = _App(bus)
                self._pid = pid

            def get_process_id(self):
                return self._pid

        class _Ev:
            def __init__(self, sender, source=None):
                self.sender = sender
                self.source = source

        # A transient 0-PID event must never poison _pid_by_app for that bus name.
        self.assertEqual(self.d._event_pid(_Ev(_Obj(":1.9", 0))), 0)
        self.assertNotIn(":1.9", self.d._pid_by_app)
        # Falls back to ev.source when ev.sender has pid 0.
        self.assertEqual(self.d._event_pid(_Ev(_Obj(":1.9", 0), _Obj(":1.9", 4321))), 4321)
        self.assertEqual(self.d._pid_by_app[":1.9"], 4321)
        # Subscribes to GTK3/Qt dynamic widget and label-change events.
        self.assertIn("object:bounds-changed", agentd.ATSPI_EVENTS)
        self.assertIn("object:property-change:accessible-name", agentd.ATSPI_EVENTS)

    def test_element_waiter_accelerates_pending_warm_walk(self):
        self.call("snapshot")
        # Trigger a background warm walk (400 ms min interval) while no waiter exists,
        # then immediately start wait_for(element) and fire another event; it should
        # preempt the slower warm timer instead of waiting the full 400 ms.
        self.on_loop(lambda: self.d.on_app_changed(101))
        time.sleep(0.05)
        self.w.extra[101] = [("label", "Fast")]
        out = {}
        t0 = time.monotonic()
        t = threading.Thread(target=lambda: out.setdefault("r", agentd_client.call(
            "wait_for", path=self.sock, timeout=5, condition={"element": {"name": "Fast", "role": "label"}}, within=4)))
        t.start()
        time.sleep(0.03)
        self.on_loop(lambda: self.d.on_app_changed(101))
        t.join(5)
        elapsed_ms = (time.monotonic() - t0) * 1000.0
        self.assertTrue(out["r"]["ok"], out)
        self.assertLess(elapsed_ms, 280.0)


# ---------------------------------------------------------------------------
# Client + perception/actuator integration (daemon faked at the client boundary)
# ---------------------------------------------------------------------------

class ClientTests(unittest.TestCase):
    def test_self_and_off_switch(self):
        with mock.patch.dict(os.environ, {"OBUNTU_AGENTD_SELF": "1"}):
            self.assertFalse(agentd_client.available(refresh=True))
        with mock.patch.dict(os.environ, {"OBUNTU_AGENTD": "0"}):
            self.assertFalse(agentd_client.available(refresh=True))

    def test_refuses_non_private_socket(self):
        with tempfile.TemporaryDirectory() as d:
            p = pathlib.Path(d) / "s.sock"
            s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            s.bind(str(p))
            os.chmod(p, 0o666)
            try:
                with self.assertRaises(agentd_client.AgentdError):
                    agentd_client.call("ping", path=p)
            finally:
                s.close()

    def test_element_roundtrip(self):
        el = agentd_client.element_from_wire({"id": "e1", "role": "button", "name": "Save", "source": "atspi",
                                              "rect": {"x": 1, "y": 2, "w": 3, "h": 4}, "ref": "0xaa/3/e1",
                                              "atspi_ref": [":1.2", "/p"], "clickable": True})
        self.assertEqual((el._agentd_ref, el._atspi_ref, el.rect.x), ("0xaa/3/e1", (":1.2", "/p"), 1))


class PerceptionIntegrationTests(unittest.TestCase):
    SNAP = {"ok": True, "monitors": [{"name": "M1", "x": 0, "y": 0, "w": 1920, "h": 1080, "scale": 1.0, "focused": True}],
            "windows": [{"address": "0xaa", "class": "org.example.Editor", "title": "t", "pid": 1, "workspace": "1",
                         "x": 0, "y": 0, "w": 800, "h": 600, "focused": True}],
            "active": {"address": "0xaa", "class": "org.example.Editor", "title": "t", "pid": 1, "workspace": "1",
                       "x": 0, "y": 0, "w": 800, "h": 600},
            "cursor": [3, 4],
            "elements": [{"id": f"e{i}", "role": "button", "name": f"B{i}", "source": "atspi", "clickable": True,
                          "rect": {"x": 10 * i, "y": 10, "w": 8, "h": 8}, "ref": f"0xaa/1/e{i}"} for i in range(1, 10)]}

    def test_observe_uses_daemon_and_skips_walk(self):
        calls = []

        def fake_call(method, **kw):
            calls.append((method, kw.get("elements")))
            return self.SNAP
        with mock.patch.object(agentd_client, "available", return_value=True), \
                mock.patch.object(agentd_client, "call", side_effect=fake_call), \
                mock.patch.object(perception, "collect_atspi_elements", side_effect=AssertionError("walked")), \
                mock.patch.object(perception, "hypr_request", side_effect=AssertionError("direct hypr")), \
                mock.patch.dict(os.environ, {"WAYLAND_DISPLAY": ""}):
            st = perception.observe_desktop(tier="atspi")
        self.assertEqual(calls, [("snapshot", True)])
        self.assertEqual(st.cursor, (3, 4))
        self.assertEqual(len(st.elements), 9)
        self.assertEqual(st.elements[0]._agentd_ref, "0xaa/1/e1")
        self.assertIn("atspi", st.tiers_used)

    def test_falls_back_when_daemon_off(self):
        with mock.patch.object(agentd_client, "available", return_value=False), \
                mock.patch.object(perception, "collect_atspi_elements", return_value=[]) as walk, \
                mock.patch.object(perception, "hypr_request", return_value=None), \
                mock.patch.dict(os.environ, {"WAYLAND_DISPLAY": ""}):
            perception.observe_desktop(tier="atspi")
        walk.assert_called_once()

    def test_actions_route_through_daemon(self):
        el = agentd_client.element_from_wire(self.SNAP["elements"][0])
        el.editable = True
        sent = []

        def fake_call(method, **kw):
            sent.append((method, kw.get("op")))
            return {"ok": True, "status": "ok", "msg": "AT-SPI action", "focused": False}
        with mock.patch.object(agentd_client, "available", return_value=True), \
                mock.patch.object(agentd_client, "call", side_effect=fake_call):
            ok, _ = perception.atspi_invoke_click(el)
            st, _, _ = perception.atspi_set_text(el, "hi")
        self.assertTrue(ok)
        self.assertEqual(st, "ok")
        self.assertEqual(sent, [("act", "invoke"), ("act", "set_text")])

    def test_focus_window_waits_on_events_not_polling(self):
        from computer import actuator
        polls = []

        def fake_req(cmd, **kw):
            polls.append(cmd)
            return {"address": "0xaa", "class": "org.example.Editor"}
        waits = []
        with mock.patch.object(agentd_client, "available", return_value=True), \
                mock.patch.object(agentd_client, "wait_for", side_effect=lambda c, w: waits.append(c) or {"ok": True}), \
                mock.patch.object(actuator, "hypr_dispatch", return_value=(True, "ok")), \
                mock.patch.object(actuator, "hypr_request", side_effect=fake_req):
            ok, _ = actuator.WaylandActuator().focus_window("editor", self.SNAP["windows"])
        self.assertTrue(ok)
        self.assertEqual(waits, [{"window": {"address": "0xaa"}, "state": "focused"}])
        self.assertEqual(polls, ["activewindow"])          # one confirmation read, no 50 ms poll loop


if __name__ == "__main__":
    unittest.main()
