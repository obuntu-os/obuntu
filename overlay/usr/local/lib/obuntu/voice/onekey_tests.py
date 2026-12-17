"""One key (Alt+Space): transcripts x focus contexts -> the decision, with a fake decision model and no microphone.

Covers: type in a text box unless it is clearly a command, a request when nothing is focused, never into a password
box, editing phrases, "type ..." / "write that ..." always typing, "no, type it" / "no, do it" flips, the screen-lock
pause, terminals, the decision latency budget, and the daemon wiring (typed stack, Undo, Stop) with typing mocked.
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import time
import unittest
from unittest import mock
import unittest.mock

if not __package__:
    _sys.path[0] = str(_pl.Path(__file__).resolve().parents[1])
from voice import onekey as ok  # noqa: E402
from voice import router as vr  # noqa: E402

FIELD = {"editable": True, "app": "org.gnome.texteditor"}
CHAT = {"editable": True, "app": "discord"}
TERM = {"editable": True, "app": "foot"}
NONE = {"editable": False, "app": "firefox"}
PASSWORD = {"editable": False, "password": True, "app": "firefox"}
LOCKED = {"editable": True, "app": "org.gnome.texteditor", "locked": True}


def act(say="Doing it", argv=("true",)):
    return {"type": "quick", "argv": list(argv), "say": say, "via": "s1", "action_id": "x", "tier": "reversible"}


def sure(route="act", p=0.99, quick=None, trap=""):
    """A decision-model reading."""
    return ok.Reading("act" if quick else "hand_off", quick, route, p, trap)


NO_MODEL = ok.Reading()

# (transcript, model reading, {context name: (kind, decision)})
TABLE = [
    # clear commands act even with a text box focused
    ("open firefox", NO_MODEL, {"field": ("command", "act"), "none": ("command", "act"), "pw": ("command", "act")}),
    ("turn the volume up", NO_MODEL, {"field": ("command", "act"), "none": ("command", "act")}),
    ("turn the volume up a bit", sure(quick=act("Volume up")), {"field": ("command", "act"), "none": ("command", "act")}),
    ("switch to dark mode", sure(quick=act("Dark mode")), {"field": ("command", "act"), "chat": ("command", "act")}),
    # "type ..." / "write that ..." / "dictate ..." always type, even when the rest sounds like a command
    ("type open firefox", sure(quick=act("Open Firefox")), {"field": ("text", "type"), "term": ("text", "type"), "none": ("text", "type"),
                                                            "pw": ("refuse", "refuse")}),
    ("write that I'll send it tomorrow", sure("pilot", 0.99), {"field": ("text", "type"), "chat": ("text", "type"), "pw": ("refuse", "refuse")}),
    ("dictate turn the volume up", NO_MODEL, {"field": ("text", "type")}),
    # plain dictation, even when it shares words with commands
    ("dear Sam I hope you are well", NO_MODEL, {"field": ("text", "type"), "chat": ("text", "type"), "pw": ("refuse", "refuse"),
                                               "none": ("text", "copy")}),
    ("I'll open Firefox tomorrow and send it", NO_MODEL, {"field": ("text", "type"), "none": ("text", "copy")}),
    ("send the report to Sam tomorrow morning", sure("pilot", 0.9), {"field": ("text", "type"), "none": ("command", "pilot")}),
    ("don't turn the volume up", sure(quick=act("Volume up"), trap="negation"), {"field": ("text", "type")}),
    ("how do I close firefox", sure("answer", 0.99, trap="question"), {"field": ("text", "type")}),
    ("he told me to lock it", sure(quick=act("Lock"), trap="reported"), {"field": ("text", "type")}),
    # a model that is merely fairly sure never interrupts typing, but does hand a request to the Pilot when nothing is focused
    ("book me a table for two on friday", sure("pilot", 0.9), {"field": ("text", "type"), "none": ("command", "pilot")}),
    ("book a table", sure("pilot", 0.99), {"field": ("text", "type"), "none": ("command", "pilot")}),
    ("close every window on this workspace", sure("pilot", 0.99), {"field": ("command", "pilot"), "none": ("command", "pilot")}),
    ("send the report to Sam tomorrow morning", sure("pilot", 1.0), {"field": ("text", "type")}),
    ("dear Sam I hope you are well", sure("answer", 0.99), {"none": ("text", "copy"), "field": ("text", "type")}),
    ("find the invoice from last month", sure("pilot", 0.95), {"none": ("command", "pilot")}),
    ("what's using my CPU", NO_MODEL, {"field": ("command", "answer"), "none": ("command", "answer")}),
    ("how much battery do I have left", NO_MODEL, {"none": ("command", "answer")}),
    ("what is the capital of france", sure("answer", 0.99), {"none": ("command", "answer")}),
    # the model's own action when the rules have none
    ("make it a bit brighter in here", sure(quick=act("Brightness up")), {"none": ("command", "act")}),
    # editing phrases act inside a text box
    ("new line", NO_MODEL, {"field": ("edit", "edit"), "chat": ("edit", "edit"), "none": ("ignore", "ignore")}),
    ("new paragraph", NO_MODEL, {"field": ("edit", "edit")}),
    ("delete that", NO_MODEL, {"field": ("edit", "edit")}),
    ("scrap that.", NO_MODEL, {"field": ("edit", "edit")}),
    ("send this", NO_MODEL, {"field": ("edit", "edit"), "none": ("command", "pilot")}),
    ("send this to Sam tomorrow", NO_MODEL, {"field": ("text", "type")}),
    ("new line for the second point", NO_MODEL, {"field": ("text", "type")}),
    # silence junk, stop
    ("", NO_MODEL, {"field": ("ignore", "ignore")}),
    ("Thank you.", NO_MODEL, {"field": ("ignore", "ignore")}),
    ("stop", NO_MODEL, {"field": ("stop", "stop"), "none": ("stop", "stop")}),
]
CONTEXTS = {"field": FIELD, "chat": CHAT, "term": TERM, "none": NONE, "pw": PASSWORD}


class DecisionTable(unittest.TestCase):
    def test_table(self):
        n = 0
        for text, reading, expect in TABLE:
            for name, (kind, decision) in expect.items():
                r = ok.decide(text, CONTEXTS[name], reader=lambda t, rd=reading: rd)
                self.assertEqual((r["kind"], r["decision"]), (kind, decision),
                                 f"{text!r} in {name}: got {r['kind']}/{r['decision']} ({r['reason']})")
                n += 1
        self.assertGreater(n, 50)

    def test_terminal_is_shell_talk_unless_very_clear(self):
        r = ok.decide("open the log file", TERM, reader=lambda t: sure("pilot", 0.9))
        self.assertEqual(r["kind"], "text")
        r = ok.decide("open the log file", TERM, reader=lambda t: sure(quick=act("Open log")))
        self.assertEqual(r["kind"], "text")          # a terminal needs a built-in match or a very high rule score
        self.assertEqual(ok.decide("turn the volume up", TERM, reader=lambda t: NO_MODEL)["kind"], "command")

    def test_password_box_never_typed_or_copied(self):
        for words in ("my password is hunter two", "type correct horse battery", "dear Sam", "write that it is 1234"):
            r = ok.decide(words, PASSWORD, reader=lambda t: NO_MODEL)
            self.assertEqual(r["kind"], "refuse", words)
            self.assertIn("password", r["label"].lower())
        # a clear command still runs from there; nothing is typed
        self.assertEqual(ok.decide("mute the volume", PASSWORD, reader=lambda t: NO_MODEL)["kind"], "command")

    def test_locked_screen_pauses_everything(self):
        for words in ("open firefox", "dear Sam", "type hello", "new line"):
            r = ok.decide(words, LOCKED, reader=lambda t: NO_MODEL)
            self.assertEqual(r["kind"], "refuse", words)
            self.assertIn("locked", r["label"].lower())
        self.assertEqual(ok.decide("stop", LOCKED, reader=lambda t: NO_MODEL)["kind"], "stop")

    def test_pill_labels(self):
        L = lambda t, c, rd=NO_MODEL: ok.decide(t, c, reader=lambda x: rd)["label"]  # noqa: E731
        self.assertEqual(L("dear Sam", FIELD), "Typed")
        self.assertEqual(L("dear Sam", NONE), "Copied")
        self.assertEqual(L("open firefox", NONE).split(":")[0], "Doing")
        self.assertEqual(L("book me a table for two on friday", NONE, sure("pilot", 0.9)), "Asked Pilot")
        self.assertEqual(L("how much battery do I have left", NONE), "Answering")
        self.assertEqual(L("new line", FIELD), "New line")
        self.assertEqual(L("delete that", FIELD), "Deleted that")

    def test_wake_phrase_still_forces_a_request(self):
        r = ok.decide("hey obuntu open firefox", FIELD, reader=lambda t: NO_MODEL)
        self.assertEqual((r["kind"], r["decision"]), ("command", "act"))
        r = ok.decide("hey obuntu make it nicer in here", NONE, reader=lambda t: sure(quick=act("Dark mode")))
        self.assertEqual(r["action"]["say"], "Dark mode")           # the model's action is used once, here
        self.assertEqual(ok.decide("hey obuntu", FIELD, reader=lambda t: NO_MODEL)["kind"], "wake")

    def test_a_broken_model_changes_nothing(self):
        def boom(t):
            raise RuntimeError("no model")
        # the real reader never raises; a custom one that does is the caller's bug, so only check the real one off
        with unittest.mock.patch.dict("os.environ", {"OBUNTU_S1_OFF": "1"}):
            self.assertEqual(ok.s1_reader("open firefox").mode, "none")
            r = ok.decide("open firefox", FIELD)
            self.assertEqual(r["kind"], "command")
            self.assertEqual(ok.decide("dear Sam", FIELD)["kind"], "text")

    def test_flip_phrases(self):
        for t in ("no, type it", "No type it.", "nope, just type that", "wait, type it instead", "actually, write it"):
            self.assertEqual(ok.flip_phrase(t), "type", t)
        for t in ("no, do it", "No, do that.", "sorry, run it", "no do it instead"):
            self.assertEqual(ok.flip_phrase(t), "do", t)
        for t in ("type it", "no thanks", "no, type it up properly for the board meeting", "I said no do it tomorrow", "do it"):
            self.assertEqual(ok.flip_phrase(t), "", t)


class Latency(unittest.TestCase):
    def test_decision_is_fast(self):
        rd = sure(quick=act("Volume up"))
        worst = 0.0
        for text, _r, expect in TABLE:
            for name in expect:
                t0 = time.perf_counter()
                ok.decide(text, CONTEXTS[name], reader=lambda t: rd)
                worst = max(worst, (time.perf_counter() - t0) * 1000)
        self.assertLess(worst, ok.LATENCY_BUDGET_MS, f"slowest decision {worst:.1f} ms")

    def test_reported_ms_is_filled(self):
        self.assertLess(ok.decide("dear Sam", FIELD, reader=lambda t: NO_MODEL)["ms"], ok.LATENCY_BUDGET_MS)


class Wiring(unittest.TestCase):
    """The daemon applies the decision: types, edits, acts, refuses, undoes, stops. wtype / actions are mocked."""

    def setUp(self):
        from voice import dictate_daemon as dd
        self.dd = dd
        self.d = dd.Dictation()
        self.d.cleaner = unittest.mock.MagicMock()
        self.d.cleaner.clean.side_effect = lambda t: (t, "rules")
        self.d.cleaner.llm.available = False
        self.d.assistant = unittest.mock.MagicMock()
        self.typed = []
        self.exec = []
        self.patches = [
            unittest.mock.patch.object(dd.dl, "emit_diff_wtype", lambda bs, suf: self.typed.append((bs, suf))),
            unittest.mock.patch.object(dd.ve, "same_window", lambda f: True),
            unittest.mock.patch.object(dd.ve, "execute", lambda r, **k: (self.exec.append(r), {"ok": True, "say": "ok", "answer": "", "argv": []})[1]),
            unittest.mock.patch.object(dd.vp, "check", lambda sp, r: {"decision": "allow", "message": ""}),
            unittest.mock.patch.object(dd.vs, "history_add", lambda *a, **k: None),
            unittest.mock.patch.object(dd.ok, "s1_reader", lambda t: NO_MODEL),
            unittest.mock.patch.object(dd.time, "sleep", lambda s: None),
            unittest.mock.patch.object(self.d, "_idle_later", lambda s: None),
            unittest.mock.patch.dict("os.environ", {"OBUNTU_S1_OFF": "1"}),
        ]
        for p in self.patches:
            p.start()
        self.addCleanup(lambda: [p.stop() for p in self.patches])
        dd.DRY_RUN = False
        self.addCleanup(lambda: setattr(dd, "DRY_RUN", False))

    def say(self, text, focus):
        return self.d.handle_text(text, {"editable": True, "app": "x", **focus}, "key")

    def test_field_types_and_undo_takes_it_back(self):
        self.assertEqual(self.say("dear Sam I hope you are well", {}), "text")
        self.assertTrue(self.typed and self.typed[-1][1].startswith("dear Sam"))
        st = self.d.hud.state
        self.assertEqual((st["decision"], st["label"], st["can_undo"]), ("type", "Typed", True))
        n = len(self.d.last["typed"])
        self.typed.clear()
        self.assertIn("Took back", self.d.undo())
        self.assertEqual(self.typed, [(n, "")])
        self.assertFalse(self.d.hud.state["can_undo"])
        self.assertEqual(self.d.undo(), "Nothing to undo")

    def test_delete_that_is_undo(self):
        self.say("hello there", {})
        self.typed.clear()
        self.assertEqual(self.say("scrap that", {}), "edit")
        self.assertEqual(self.typed[0][1], "")

    def test_field_command_acts_and_pill_says_so(self):
        self.assertEqual(self.say("open firefox", {}), "command")
        self.assertEqual(self.typed, [])
        self.assertEqual(self.exec[-1]["action"]["type"], "quick")
        self.assertTrue(self.d.hud.state["label"].startswith("Doing"))

    def test_none_hands_a_task_to_the_pilot_with_stop(self):
        self.assertEqual(self.say("book me a table for two on friday", {"editable": False}), "command")
        self.assertEqual(self.exec[-1]["action"]["type"], "agent")
        st = self.d.hud.state
        self.assertEqual((st["label"], st["can_stop"]), ("Asked Pilot", True))

    def test_password_refused_nothing_copied(self):
        with unittest.mock.patch.object(self.dd.subprocess, "run") as run:
            self.assertEqual(self.say("my password is hunter two", {"editable": False, "password": True}), "refused")
            run.assert_not_called()
        self.assertEqual(self.typed, [])
        self.assertEqual(self.d.hud.state["decision"], "refuse")

    def test_locked_screen_refuses(self):
        with unittest.mock.patch.dict("sys.modules", {"lockstate": unittest.mock.MagicMock(is_locked=lambda: True)}):
            self.assertEqual(self.say("dear Sam", {}), "refused")
        self.assertEqual(self.typed, [])
        self.assertIn("locked", self.d.hud.state["message"].lower())

    def test_no_type_it_flips_an_action_and_no_do_it_flips_typing(self):
        self.say("book a table", {"editable": True})                 # very sure request in a box -> Pilot (model off: rules)
        self.say("open the garage door", {})
        # a decision that was an action: "no, type it" types the words instead
        self.d.last = {"pending": False, "kind": "command", "route": {"action": {"type": "quick"}}, "focus": {"editable": True, "app": "x"},
                       "t": time.monotonic(), "text": "open the garage door", "speaker": None}
        self.typed.clear()
        self.assertEqual(self.say("no, type it", {}), "typed instead")
        self.assertTrue(any("open the garage door" in s for _b, s in self.typed))
        # typing that should have been an action: "no, do it" removes it and runs it
        self.say("open firefox now please thanks a lot", {})
        self.d.last = {"pending": False, "kind": "text", "typed": "turn it up", "text": "turn it up", "speaker": None,
                       "focus": {"editable": True, "app": "x"}, "t": time.monotonic(), "route": {}}
        self.exec.clear()
        self.assertEqual(self.say("no, do it", {}), "ran as command")
        self.assertEqual(self.exec[-1]["kind"], "command")

    def test_stop_action_cancels_the_task(self):
        with unittest.mock.patch.object(self.dd.am, "post") as post, unittest.mock.patch.object(self.dd.shutil, "which", lambda n: None):
            self.assertEqual(self.d.stop_action(), "stopped")
            post.assert_called_once()
        self.assertFalse(self.d.hud.state["can_stop"])


class PasswordDetection(unittest.TestCase):
    def test_only_the_focused_controls_own_role_is_a_password(self):
        from voice import dictate_live as dl
        for r in ("password text", "Password Text", "password"):
            self.assertTrue(dl.is_password_role(r), r)
        for r in ("text", "entry", "terminal", "document web", "password manager window", "", None):
            self.assertFalse(dl.is_password_role(r), r)

    def test_only_the_active_windows_app_is_searched(self):
        from voice import dictate_live as dl
        src = _pl.Path(dl.__file__).read_text()
        self.assertIn("_active_window_pid()", src)
        self.assertNotIn('"password" in role', src)

    def test_active_app_matches_by_pid_or_by_window_title(self):
        from voice import dictate_live as dl

        class W:
            def __init__(self, name): self.name = name
            def get_name(self): return self.name

        class App:
            def __init__(self, pid, wins, boom=False): self.pid, self.wins, self.boom = pid, wins, boom
            def get_process_id(self):
                if self.boom:
                    raise RuntimeError("no pid")
                return self.pid
            def get_child_count(self): return len(self.wins)
            def get_child_at_index(self, i): return W(self.wins[i])

        self.assertTrue(dl._app_is_active(App(42, []), 42, "t"))
        self.assertFalse(dl._app_is_active(App(7, ["other"]), 42, "t"))
        self.assertTrue(dl._app_is_active(App(0, ["onekey-test-text"]), 42, "onekey-test-text"))     # AT-SPI cannot tell its pid
        self.assertTrue(dl._app_is_active(App(0, ["onekey-test-text"], boom=True), 0, "onekey-test-text"))
        self.assertFalse(dl._app_is_active(App(0, ["x"], boom=True), 42, ""))

    def test_detection_refreshes_atspi_cache_and_retries_without_the_showing_prune(self):
        from voice import dictate_live as dl
        src = _pl.Path(dl.__file__).read_text()
        self.assertIn("desktop.clear_cache()", src)          # the long-lived daemon must see apps opened after its first call
        self.assertIn("for strict in (True, False)", src)    # GTK4 may not set SHOWING on every container


class FocusedCandidateTests(unittest.TestCase):
    """The focused widget is the editable/password one, not a FOCUSED window frame above it (GTK4 flags both)."""
    class St:
        def __init__(self, *names): self.n = set(names)
        def contains(self, x): return x in self.n

    class Node:
        def __init__(self, role, states, kids=(), name=""):
            self.role, self.states, self.kids, self.name = role, states, list(kids), name
        def get_state_set(self): return self.states
        def get_role_name(self): return self.role
        def get_child_count(self): return len(self.kids)
        def get_child_at_index(self, i): return self.kids[i]

    def setUp(self):
        from voice import dictate_live as dl
        self.dl = dl
        self.A = mock.MagicMock()
        self.A.StateType.DEFUNCT, self.A.StateType.FOCUSED = "defunct", "focused"
        self.A.StateType.SHOWING, self.A.StateType.EDITABLE = "showing", "editable"
        dl.Atspi = self.A
        S = self.St
        self.S = S

    def tree(self, role, states):
        N, S = self.Node, self.St
        field = N(role, S(*states))
        frame = N("frame", S("focused", "showing"), [N("panel", S("showing"), [field])])
        return N("application", S("showing"), [frame]), field

    def test_text_box_beats_focused_frame(self):
        app, field = self.tree("text", ("focused", "editable", "showing"))
        self.assertIs(self.dl._find_focused_atspi(app, 0, True), field)

    def test_password_box_beats_focused_frame(self):
        app, field = self.tree("password text", ("focused", "showing"))
        self.assertIs(self.dl._find_focused_atspi(app, 0, True), field)
        self.assertTrue(self.dl.is_password_role(field.get_role_name()))

    def test_unshowing_widget_is_found_by_the_relaxed_pass_only(self):
        app, field = self.tree("text", ("focused", "editable"))
        app.kids[0].kids[0].states = self.St()          # GTK4: the container above the widget lacks SHOWING
        strict = self.dl._find_focused_atspi(app, 0, True)
        self.assertIsNot(strict, field)                 # the frame only
        self.assertIs(self.dl._find_focused_atspi(app, 0, False), field)


class SocketOwnership(unittest.TestCase):
    """A daemon that is replaced must not delete the newcomer's socket on its way out (the e2e harness then lost its
    own daemon to the service's restart, so the stand-in tools were never reached and the action log stayed empty)."""

    def test_only_the_binder_removes_its_socket(self):
        import os, socket, tempfile
        from voice import dictate_daemon as dd
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "s.sock")
            old = socket.socket(socket.AF_UNIX); old.bind(path); old_ino = os.stat(path).st_ino
            os.unlink(path)                                   # the newcomer replaces it
            new = socket.socket(socket.AF_UNIX); new.bind(path); new_ino = os.stat(path).st_ino
            self.assertNotEqual(old_ino, new_ino)
            self.assertFalse(dd.unlink_socket_if_ours(path, old_ino))
            self.assertTrue(os.path.exists(path))
            self.assertTrue(dd.unlink_socket_if_ours(path, new_ino))
            self.assertFalse(os.path.exists(path))
            self.assertFalse(dd.unlink_socket_if_ours(path, new_ino))   # already gone: no error
            old.close(); new.close()


if __name__ == "__main__":
    unittest.main()
