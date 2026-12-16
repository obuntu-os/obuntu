"""Tests for computer.planner (no AI calls, no desktop: fake complete() and run_step())."""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import json
import os
import pathlib
import tempfile
import unittest
from unittest import mock

from computer import planner as P

TEAMS_GOAL = ("go to teams, find Sam and message them that the release moves to Friday because QA found "
              "a crash in the installer, then go to a website and look up the Hyprland 0.54 changelog")

PLAN = {"steps": [
    {"kind": "compose", "instruction": "A short friendly Teams message to Sam: the release moves to Friday because QA found an installer crash.", "output": "draft"},
    {"kind": "gui", "app": "Microsoft Teams", "instruction": "Open the chat with Sam and send {{draft}}", "sensitive": True},
    {"kind": "lookup", "app": "browser", "instruction": "Look up the Hyprland 0.54 changelog", "output": "changelog"},
]}


class FakeAI:
    def __init__(self, *plans, draft="Hi Sam, the release moves to Friday."):
        self.plans = list(plans)
        self.draft = draft
        self.calls = []

    def __call__(self, messages, system, schema):
        self.calls.append((messages, schema))
        if schema is not None:
            nxt = self.plans.pop(0) if self.plans else {"steps": []}
            return nxt if isinstance(nxt, str) else json.dumps(nxt)
        return self.draft


class NeedsPlanTests(unittest.TestCase):
    def test_long_multi_app_goal_is_planned(self):
        self.assertTrue(P.needs_plan(TEAMS_GOAL))
        self.assertTrue(P.needs_plan("open the downloads folder then email the newest pdf to my manager"))

    def test_loose_everyday_wording_is_planned(self):
        self.assertTrue(P.needs_plan("message John on Teams and go to the shop and order me a nice top "
                                     "and then post on social media saying I love it"))

    def test_single_actions_are_not_planned(self):
        for g in ("open firefox", "turn the volume up", "make the screen brighter", "click the save button"):
            self.assertFalse(P.needs_plan(g), g)

    def test_something_s1_can_do_alone_is_never_planned(self):
        self.assertFalse(P.needs_plan("open files then close it", suggest=lambda t: {"argv": ["x"]}))


class MakePlanTests(unittest.TestCase):
    def test_user_message_without_hints_is_the_trained_prompt(self):
        self.assertEqual(P.user_message("lock the screen"), "Goal: lock the screen")
        u = P.user_message("x", context="did A", hints=["command: mute", "gui: Slack"])
        self.assertTrue(u.startswith("Goal: x\n\nHints from the on-device model"))
        self.assertIn("- gui: Slack", u)
        self.assertTrue(u.endswith("Plan only what is still left."))

    def test_ai_plan_is_cleaned(self):
        steps, src = P.make_plan(TEAMS_GOAL, FakeAI({"steps": PLAN["steps"] + [{"kind": "weird", "instruction": "x"}, {"kind": "gui"}]}))
        self.assertEqual(src, "ai")
        self.assertEqual([s["kind"] for s in steps], ["compose", "gui", "lookup", "gui"])
        self.assertTrue(steps[1]["sensitive"])

    def test_no_ai_falls_back_to_splitting_on_then(self):
        def broken(*a):
            raise RuntimeError("offline")
        steps, src = P.make_plan("open teams then message Sam hello; then look up the weather", broken)
        self.assertEqual(src, "fallback")
        self.assertEqual([s["instruction"] for s in steps], ["open teams", "message Sam hello", "look up the weather"])

    def test_ai_reply_wrapped_in_prose_still_parses(self):
        steps, _ = P.make_plan("x then y", FakeAI("Sure! " + json.dumps(PLAN) + " Hope that helps"))
        self.assertEqual(len(steps), 3)


class RunPlanTests(unittest.TestCase):
    def test_outputs_flow_into_later_steps_and_answers_are_reported(self):
        seen = []

        def run_step(sub, step):
            seen.append((step["kind"], sub))
            if step["kind"] == "lookup":
                return {"ok": True, "status": "done", "summary": "0.54 adds a new layout."}
            return {"ok": True, "status": "done", "summary": "sent"}

        events = []
        res = P.run_plan(TEAMS_GOAL, run_step=run_step, complete=FakeAI(PLAN), on_event=events.append)
        self.assertTrue(res["ok"])
        self.assertEqual([k for k, _ in seen], ["gui", "lookup"])          # compose never touched the screen
        self.assertIn("Hi Sam, the release moves to Friday.", seen[0][1])  # {{draft}} filled in
        self.assertTrue(seen[0][1].startswith("In Microsoft Teams"))
        self.assertIn("extract_text", seen[1][1])
        self.assertIn("0.54 adds a new layout.", res["summary"])
        self.assertEqual(events[0]["type"], "plan")
        self.assertEqual(sum(1 for e in events if e.get("state") == "done"), 3)

    def test_failed_step_replans_once_for_the_rest(self):
        calls = []

        def run_step(sub, step):
            calls.append(sub)
            if len(calls) == 1:
                return {"ok": False, "status": "error", "summary": "Teams was not open"}
            return {"ok": True, "status": "done", "summary": "ok"}

        replan = {"steps": [{"kind": "command", "instruction": "open Microsoft Teams"},
                            {"kind": "gui", "app": "Microsoft Teams", "instruction": "Send {{draft}} to Sam"}]}
        ai = FakeAI({"steps": PLAN["steps"][:2]}, replan)
        res = P.run_plan(TEAMS_GOAL, run_step=run_step, complete=ai)
        self.assertTrue(res["ok"], res)
        self.assertEqual(calls[1], "open Microsoft Teams")
        self.assertIn("Hi Sam", calls[2])
        self.assertIn("FAILED: Teams was not open", ai.calls[-1][0][0]["content"])

    def test_never_replans_around_the_person_stopping_it(self):
        ai = FakeAI(PLAN, PLAN)
        res = P.run_plan(TEAMS_GOAL, run_step=lambda s, st: {"ok": False, "status": "aborted", "summary": "Stopped"},
                         complete=ai)
        self.assertFalse(res["ok"])
        self.assertEqual(res["status"], "aborted")
        self.assertEqual(sum(1 for c in ai.calls if c[1] is not None), 1)
        self.assertIn("Step 2 of 3", res["summary"])

    def test_ask_steps_use_the_question_box_and_feed_later_steps(self):
        plan = {"steps": [{"kind": "ask", "instruction": "Which size?", "output": "size"},
                          {"kind": "gui", "app": "Firefox", "instruction": "Add the top in size {{size}} to the basket", "sensitive": True}]}
        seen = []
        res = P.run_plan("order me a nice top then post about it", complete=FakeAI(plan), ask=lambda q: "M",
                         run_step=lambda sub, st: seen.append(sub) or {"ok": True, "status": "done", "summary": "ok"})
        self.assertTrue(res["ok"])
        self.assertIn("size M", seen[0])

    def test_no_answer_stops_without_replanning(self):
        plan = {"steps": [{"kind": "ask", "instruction": "Which network?", "output": "net"}]}
        ai = FakeAI(plan, plan)
        res = P.run_plan("post it", complete=ai, ask=lambda q: None, run_step=lambda s, st: {"ok": True})
        self.assertEqual(res["status"], "aborted")

    def test_prompt_tells_the_ai_to_fill_in_implied_steps_and_guard_buying(self):
        self.assertIn("steps they left out", P.SYSTEM_PROMPT)
        self.assertIn("before anything is bought", P.SYSTEM_PROMPT)

    def test_step_crash_is_reported_not_raised(self):
        def boom(sub, step):
            raise OSError("no display")
        res = P.run_plan("a then b", run_step=boom, complete=FakeAI({"steps": [{"kind": "gui", "instruction": "a"}]}), replans=0)
        self.assertFalse(res["ok"])
        self.assertIn("no display", res["summary"])


class ChangeOfMindTests(unittest.TestCase):
    def test_change_before_a_step_replans_from_there(self):
        queue_ = [[], [{"kind": "amend", "text": "no, Priya instead"}]]
        newplan = {"steps": [{"kind": "compose", "instruction": "The same message, written to Priya.", "output": "draft2"},
                             {"kind": "gui", "app": "Microsoft Teams", "instruction": "Open the chat with Priya and send {{draft2}}", "sensitive": True}]}
        ai = FakeAI(PLAN, newplan, draft="Hi Priya, the release moves to Friday.")
        seen = []
        res = P.run_plan(TEAMS_GOAL, complete=ai, changes=lambda: queue_.pop(0) if queue_ else [],
                         run_step=lambda sub, st: seen.append(sub) or {"ok": True, "status": "done", "summary": "ok"})
        self.assertTrue(res["ok"], res)
        self.assertIn("Priya", seen[0])
        self.assertNotIn("Sam", " ".join(seen))
        replan_prompt = [c for c in ai.calls if c[1] is not None][-1][0][0]["content"]
        self.assertIn("no, Priya instead", replan_prompt)
        self.assertIn("undo", replan_prompt)
        self.assertIn("{{draft}}", replan_prompt)          # it sees the stale draft and can rewrite it

    def test_scrap_that_cancels_without_running_more(self):
        queue_ = [[], [{"kind": "cancel", "text": "scrap that"}]]
        ran = []
        res = P.run_plan(TEAMS_GOAL, complete=FakeAI(PLAN), changes=lambda: queue_.pop(0) if queue_ else [],
                         run_step=lambda sub, st: ran.append(sub) or {"ok": True, "status": "done", "summary": "ok"})
        self.assertEqual(res["status"], "cancelled")
        self.assertEqual(ran, [])                   # compose ran (no screen), nothing on screen did

    def test_step_interrupted_mid_way_hands_back_and_replans(self):
        calls = {"n": 0}
        pend = []

        def run_step(sub, st):
            calls["n"] += 1
            if calls["n"] == 1:
                pend.append({"kind": "amend", "text": "make it Friday not Thursday"})
                return {"ok": False, "status": "amended", "summary": "plan changed"}
            return {"ok": True, "status": "done", "summary": "ok"}

        def changes():
            out = pend[:]
            pend.clear()
            return out

        plan = {"steps": [{"kind": "gui", "app": "Calendar", "instruction": "Create a meeting Thursday", "sensitive": True}]}
        fixed = {"steps": [{"kind": "gui", "app": "Calendar", "instruction": "Create the meeting on Friday", "sensitive": True}]}
        res = P.run_plan("book a meeting thursday", complete=FakeAI(plan, fixed), changes=changes, run_step=run_step)
        self.assertTrue(res["ok"], res)
        self.assertEqual(calls["n"], 2)
        self.assertEqual(res["plan"][0]["instruction"], "Create the meeting on Friday")

    def test_waits_before_writing_or_sending_while_you_are_still_talking(self):
        talking = [True, True, True, False]
        sleeps = []
        events = []
        res = P.run_plan(TEAMS_GOAL, complete=FakeAI(PLAN), hold=lambda: talking.pop(0) if talking else False,
                         sleep=sleeps.append, on_event=events.append,
                         run_step=lambda sub, st: {"ok": True, "status": "done", "summary": "ok"})
        self.assertTrue(res["ok"])
        self.assertEqual(len(sleeps), 3)
        self.assertIn("holding", [e.get("state") for e in events])

    def test_cancel_marks_the_board(self):
        with tempfile.TemporaryDirectory() as d:
            b = P.PlanBoard("goal", path=pathlib.Path(d) / "plan.json")
            b.event({"type": "plan", "steps": P._clean_steps(PLAN)})
            b.event({"type": "plan_change", "kind": "cancel"})
            self.assertEqual({s["state"] for s in json.loads(b.path.read_text())["steps"]}, {"cancelled"})


class AmendChannelTests(unittest.TestCase):
    def setUp(self):
        from computer import amend
        self.am = amend
        self.tmp = tempfile.TemporaryDirectory()
        d = pathlib.Path(self.tmp.name)
        self.p = [mock.patch.object(amend, n, d / f) for n, f in
                  (("AMEND", "amend.jsonl"), ("CURSOR", "amend.cursor"), ("SPEAKING", "speaking.json"))]
        for x in self.p:
            x.start()

    def tearDown(self):
        for x in self.p:
            x.stop()
        self.tmp.cleanup()

    def test_classify(self):
        for t in ("scrap that", "actually, cancel that", "never mind", "no wait, forget it", "don't send it"):
            self.assertEqual(self.am.classify(t), "cancel", t)
        for t in ("no, Priya instead", "actually make it Friday", "make it a blue one", "and also book a room",
                  "not Sam but Priya", "wait, use my work email"):
            self.assertEqual(self.am.classify(t), "amend", t)
        self.assertEqual(self.am.classify("what's the weather"), "new")

    def test_take_consumes_once_and_clear_keeps_newer(self):
        import time as _t
        self.am.post("old change", "amend")
        cut = _t.time() + 0.001
        _t.sleep(0.01)
        self.am.post("said while Pilot was starting", "amend")
        self.am.clear(before=cut)
        self.assertEqual([c["text"] for c in self.am.take()], ["said while Pilot was starting"])
        self.assertEqual(self.am.take(), [])

    def test_still_speaking_window(self):
        import time as _t
        self.am.set_speaking(True, _t.time())
        self.assertTrue(self.am.still_speaking())
        self.assertFalse(self.am.still_speaking(now=_t.time() + 5))
        self.am.set_speaking(False)
        self.assertFalse(self.am.still_speaking())


class BoardAndPrefsTests(unittest.TestCase):
    def test_board_tracks_steps_for_the_panel(self):
        with tempfile.TemporaryDirectory() as d:
            path = pathlib.Path(d) / "plan.json"
            b = P.PlanBoard("goal", path=path)
            b.event({"type": "plan", "steps": P._clean_steps(PLAN)})
            b.event({"type": "plan_step", "index": 0, "state": "done"})
            b.event({"type": "plan_step", "index": 1, "state": "running", "instruction": "Open the chat with Sam"})
            data = json.loads(path.read_text())
            self.assertEqual([s["state"] for s in data["steps"]], ["done", "running", "waiting"])
            b.finish({"ok": True, "summary": "Done"})
            self.assertEqual(json.loads(path.read_text())["state"], "done")

    def test_prefs_default_on_and_can_be_turned_off(self):
        with tempfile.TemporaryDirectory() as d:
            with mock.patch.object(P, "PREFS_PATH", pathlib.Path(d) / "pilot.json"):
                self.assertTrue(P.enabled())
                P.save_prefs({"plan_long_tasks": False, "mode": "do"})
                self.assertFalse(P.enabled())
            with mock.patch.dict(os.environ, {"OBUNTU_PILOT_PLAN": "off"}):
                self.assertFalse(P.enabled())


class AgentHookTests(unittest.TestCase):
    def test_long_goal_runs_each_step_as_its_own_visible_pilot_run(self):
        from computer import agent as A
        sub_calls = []
        real = A.run_computer_task

        def fake_task(goal, **kw):
            if kw.get("plan") is False:
                sub_calls.append((goal, kw))
                return {"ok": True, "status": "done", "summary": "ok"}
            return real(goal, **kw)

        pol = {"ai": {}, "computer": {"enabled": True}}
        with tempfile.TemporaryDirectory() as d, \
                mock.patch.object(A.ap, "load_full_policy", return_value=pol), \
                mock.patch.object(A, "run_computer_task", side_effect=fake_task), \
                mock.patch.object(P, "RUNTIME_DIR", d, create=True), \
                mock.patch.object(P, "default_complete", FakeAI(PLAN)), \
                mock.patch.object(P, "PREFS_PATH", pathlib.Path(d) / "pilot.json"), \
                mock.patch.object(A, "log_computer_audit"), \
                mock.patch("computer.RUNTIME_DIR", d):
            res = real(TEAMS_GOAL, backend="auto")
        self.assertTrue(res["ok"], res)
        self.assertEqual(res["backend"], "planner")
        self.assertEqual(len(sub_calls), 2)
        for _g, kw in sub_calls:
            self.assertFalse(kw["background"])          # on the real desktop, in view
            self.assertLessEqual(kw["max_steps"], P.STEP_PILOT_LIMIT)


if __name__ == "__main__":
    unittest.main()
