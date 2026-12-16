"""Goal planner: split a long request into ordered steps, then run each with the cheapest tool.

"Go to Teams, find Sam, tell them the release slips to Friday because QA found a crash,
then look up the Hyprland 0.54 changelog" is too much for one screen-by-screen loop: the
model loses the thread, burns steps and stops half way. The planner splits the work:

1. Decide: is this one action or several? (needs_plan: S1 route + wording, no LLM call)
2. Plan: one LLM call turns the goal into typed steps (make_plan, JSON schema).
3. Run each step with the cheapest tool that can do it:
     command  - a single OS action (S1 / deterministic routes, no LLM)
     compose  - write text with the LLM only (a message body, a summary); nothing on screen
     gui      - a bounded Pilot run inside one app ("in Teams, open the chat with Sam ...")
     lookup   - a bounded Pilot run in the browser that must finish with the answer
   Results flow forward: a step with output "draft" can be used later as {{draft}}.
4. If a step fails, ask the LLM once for a new plan for the rest (replan), else stop clearly.

Sending a message still goes through the Pilot's normal approval card: planning never
skips confirmation. Experimental: see docs/feature-status.json (obuntu-pilot-planner).
"""
from __future__ import annotations

import json
import os
import pathlib
import re
import time
from typing import Any, Callable

PREFS_PATH = pathlib.Path(os.environ.get("XDG_CONFIG_HOME") or (pathlib.Path.home() / ".config")) / "obuntu" / "pilot.json"

KINDS = ("command", "compose", "gui", "lookup", "ask")
MAX_STEPS = 8
STEP_PILOT_LIMIT = 25

PLAN_SCHEMA: dict[str, Any] = {
    "type": "object",
    "properties": {
        "steps": {
            "type": "array",
            "maxItems": MAX_STEPS,
            "items": {
                "type": "object",
                "properties": {
                    "kind": {"type": "string", "enum": list(KINDS)},
                    "app": {"type": "string"},
                    "instruction": {"type": "string"},
                    "output": {"type": "string"},
                    "sensitive": {"type": "boolean"},
                },
                "required": ["kind", "instruction"],
            },
        },
    },
    "required": ["steps"],
}

SYSTEM_PROMPT = """You plan tasks for Obuntu Pilot, which controls a Linux desktop like a person, on the
person's own screen while they watch. People talk loosely ("message John on Teams and order me a
nice top from that shop, then post about it"): work out the steps they left out yourself (open the
app or site, search, pick the person, read the page) - never ask them to spell those out.
Split the goal into the fewest ordered steps. Each step has a kind:
- command: one simple OS action said in plain words ("open Teams", "turn the volume down").
  Settings are commands too ("set dark mode", "volume 40%", "turn on do not disturb", "power saver
  mode", "night light on", "hide the dock"): Obuntu changes them directly through its system
  settings API and checks the result, with no clicking. A settings change is always one command
  step, never a gui step, and never "open Settings and find the toggle".
- compose: write text without touching the screen (a message body, an email, a summary). Set
  "output" to a short name (e.g. "draft") so a later step can use it as {{draft}}.
- gui: do something inside ONE app ("In Microsoft Teams, open the chat with Sam and send {{draft}}").
  Prefer installed apps over websites. Name the app in "app".
- lookup: find information on the web; the step must end by reporting the answer. Set "output".
- ask: ask the person one short question when you truly need their choice or a fact you cannot
  find (size, budget, which account or network, which of several Johns). Set "output" to use the
  answer later as {{name}}. Do NOT ask for things you can work out or look up.
Put the final send / buy / post / delete in its own sensitive step and do the getting-there (open the
app, find the person, open the page) in a separate earlier step, so Pilot can start while the person
is still talking and change course if they change their mind.
Shopping: search, pick good options, then ask the person to choose before anything is bought;
checkout and paying are always "sensitive". Posting publicly is always "sensitive".
Rules: keep the user's names, wording and facts exactly. Write long or careful text in a compose
step first, then paste it with {{name}} in the gui step. Mark steps that send, post, buy, delete
or share as "sensitive": true. At most 8 steps. Reply with JSON only."""

_SPLIT_RE = re.compile(r"\s*(?:,?\s*\band then\b|,?\s*\bthen\b|,?\s*\bafter that\b|,?\s*\bafterwards\b|;)\s*", re.I)
_MULTI_HINT_RE = re.compile(r"\b(?:then|after that|afterwards|and also|once (?:that'?s|you'?re) done)\b|;", re.I)
_ACTION_VERB_RE = re.compile(
    r"\b(?:open|go to|find|search|look up|message|send|reply|email|write|tell|ask|download|save|"
    r"copy|paste|play|book|order|post|share|call|install|close|check)\b", re.I)


def load_prefs() -> dict[str, Any]:
    """Pilot preferences the panel saves: mode (do | guide | background), backend, plan_long_tasks."""
    try:
        d = json.loads(PREFS_PATH.read_text())
        return d if isinstance(d, dict) else {}
    except (OSError, ValueError):
        return {}


def save_prefs(prefs: dict[str, Any]) -> None:
    PREFS_PATH.parent.mkdir(parents=True, exist_ok=True)
    tmp = PREFS_PATH.with_suffix(".tmp")
    tmp.write_text(json.dumps(prefs, indent=2) + "\n")
    os.replace(tmp, PREFS_PATH)


def enabled() -> bool:
    if os.environ.get("OBUNTU_PILOT_PLAN", "").lower() in ("0", "off", "no", "false"):
        return False
    return bool(load_prefs().get("plan_long_tasks", True))


class PlanBoard:
    """Live plan for the Pilot panel: $XDG_RUNTIME_DIR/obuntu/computer/plan.json, so the person
    sees every step, which one is running and what each produced."""

    def __init__(self, goal: str, path: pathlib.Path | None = None):
        if path is None:
            from . import RUNTIME_DIR
            path = pathlib.Path(RUNTIME_DIR) / "plan.json"
        self.path = path
        self.data: dict[str, Any] = {"goal": goal[:300], "state": "planning", "steps": [], "ts": time.time()}
        self._flush()

    def _flush(self) -> None:
        try:
            self.path.parent.mkdir(parents=True, exist_ok=True)
            tmp = self.path.with_suffix(".tmp")
            tmp.write_text(json.dumps(self.data))
            os.replace(tmp, self.path)
        except OSError:
            pass

    def event(self, ev: dict[str, Any]) -> None:
        t = ev.get("type")
        if t == "plan":
            keep = self.data["steps"][: int(ev.get("from", 0))]
            self.data["steps"] = keep + [{"kind": s["kind"], "app": s.get("app", ""), "text": s["instruction"][:200],
                                          "sensitive": bool(s.get("sensitive")), "state": "waiting"}
                                         for s in ev.get("steps", [])[len(keep):]]
            self.data["state"] = "running"
            self.data["source"] = ev.get("source", "")
        elif t == "plan_change":
            self.data["change"] = {"kind": ev.get("kind"), "text": str(ev.get("text", ""))[:200], "ts": time.time()}
            if ev.get("kind") == "cancel":
                for st in self.data["steps"]:
                    if st["state"] in ("waiting", "holding", "running"):
                        st["state"] = "cancelled"
        elif t == "plan_step":
            i = int(ev.get("index", -1))
            if 0 <= i < len(self.data["steps"]):
                self.data["steps"][i]["state"] = ev.get("state", "running")
                if ev.get("instruction"):
                    self.data["steps"][i]["text"] = str(ev["instruction"])[:200]
        self.data["ts"] = time.time()
        self._flush()

    def finish(self, res: dict[str, Any]) -> None:
        self.data["state"] = "done" if res.get("ok") else str(res.get("status") or "failed")
        self.data["summary"] = str(res.get("summary", ""))[:600]
        self.data["ts"] = time.time()
        self._flush()


def needs_plan(goal: str, suggest: Callable[[str], dict[str, Any] | None] | None = None) -> bool:
    """Cheap decision, no LLM: does this goal need splitting? Several actions joined by
    'then' / 'and' / commas, or long wording with two or more action verbs. A goal S1 can do
    in one action never needs a plan."""
    g = (goal or "").strip()
    if len(g) < 12:
        return False
    if suggest is not None:
        try:
            if suggest(g):
                return False
        except Exception:
            pass
    verbs = len(_ACTION_VERB_RE.findall(g))
    if _MULTI_HINT_RE.search(g) and verbs >= 2:
        return True
    if verbs >= 3:
        return True
    return verbs >= 2 and len(g.split()) >= 14 and bool(re.search(r",|\band\b", g, re.I))


def _clean_steps(raw: Any) -> list[dict[str, Any]]:
    steps = raw.get("steps") if isinstance(raw, dict) else raw
    out: list[dict[str, Any]] = []
    for s in steps if isinstance(steps, list) else []:
        if not isinstance(s, dict):
            continue
        kind = str(s.get("kind", "gui")).strip().lower()
        instr = str(s.get("instruction", "")).strip()
        if not instr:
            continue
        out.append({
            "kind": kind if kind in KINDS else "gui",
            "app": str(s.get("app", "") or "").strip(),
            "instruction": instr,
            "output": re.sub(r"[^a-z0-9_]", "", str(s.get("output", "") or "").lower())[:24],
            "sensitive": bool(s.get("sensitive", False)),
        })
    return out[:MAX_STEPS]


def _parse_json(text: str) -> Any:
    text = (text or "").strip()
    m = re.search(r"\{.*\}", text, re.S)
    try:
        return json.loads(m.group(0) if m else text)
    except (ValueError, AttributeError):
        return None


def fallback_plan(goal: str) -> list[dict[str, Any]]:
    """No AI reachable: split on 'then' / ';' and run every part as a GUI step."""
    parts = [p.strip(" ,.") for p in _SPLIT_RE.split(goal or "") if p and p.strip(" ,.")]
    return [{"kind": "gui", "app": "", "instruction": p, "output": "", "sensitive": False}
            for p in (parts or [goal])][:MAX_STEPS]


def default_complete(messages: list[dict[str, str]], system: str, schema: dict[str, Any] | None) -> str:
    """One planning call through the normal AI route (smart role: best model with usage left)."""
    from ai import providers as ap
    text, _label = ap.chat_complete(messages, system, role="smart", json_schema=schema,
                                    task="computer-plan", temperature=0.1, timeout=120)
    return text


def user_message(goal: str, context: str = "", hints: list[str] | None = None) -> str:
    """The planner's user turn. Training data (gen_plans, build_s2_mix), eval and runtime all build it here.

    hints: optional top-k guesses from the on-device decision model (cascade: the planner gets them only
    when that model is unsure). With no hints the text is exactly "Goal: ...", as S2 was trained.
    """
    user = f"Goal: {goal}"
    if hints:
        user += "\n\nHints from the on-device model (may be wrong; use one only if it fits the goal):\n" + \
            "\n".join(f"- {h}" for h in hints[:5])
    if context:
        user += f"\n\nAlready happened:\n{context}\n\nPlan only what is still left."
    return user


def make_plan(goal: str, complete: Callable[..., str] | None = None, *, context: str = "",
              hints: list[str] | None = None) -> tuple[list[dict[str, Any]], str]:
    """Returns (steps, source) with source 'ai' or 'fallback'."""
    complete = complete or default_complete
    user = user_message(goal, context, hints)
    try:
        steps = _clean_steps(_parse_json(complete([{"role": "user", "content": user}], SYSTEM_PROMPT, PLAN_SCHEMA)))
        if steps:
            return steps, "ai"
    except Exception:
        pass
    return fallback_plan(goal), "fallback"


def fill(text: str, outputs: dict[str, str]) -> str:
    return re.sub(r"\{\{\s*([a-z0-9_]+)\s*\}\}", lambda m: outputs.get(m.group(1), m.group(0)), text or "")


def step_goal(step: dict[str, Any], outputs: dict[str, str]) -> str:
    """The sub-goal handed to the Pilot loop for one gui / lookup step."""
    instr = fill(step["instruction"], outputs)
    app = step.get("app") or ""
    if step["kind"] == "ask":
        return f"Ask the person this and finish with done, putting their answer in the summary: {instr}"
    if app and app.lower() not in instr.lower():
        instr = f"In {app}: {instr}"
    if step["kind"] == "lookup":
        instr += (" Use an installed browser. Read the page text (extract_text) rather than guessing,"
                  " then finish with done and put the answer in the summary.")
    else:
        instr += " Only do this step, then finish with done."
    return instr


def _compose(step: dict[str, Any], outputs: dict[str, str], goal: str, complete: Callable[..., str]) -> str:
    prompt = (f"Overall goal: {goal}\n\nWrite exactly this, ready to paste, no preamble or quotes:\n"
              f"{fill(step['instruction'], outputs)}")
    return (complete([{"role": "user", "content": prompt}],
                     "You write short, natural messages exactly as the user asked. Output only the text.",
                     None) or "").strip()


def run_plan(goal: str, *, run_step: Callable[[str, dict[str, Any]], dict[str, Any]],
             complete: Callable[..., str] | None = None, ask: Callable[[str], str | None] | None = None,
             on_event: Callable[[dict[str, Any]], None] | None = None,
             steps: list[dict[str, Any]] | None = None, replans: int = 1,
             changes: Callable[[], list[dict[str, Any]]] | None = None,
             hold: Callable[[], bool] | None = None, hold_max_s: float = 45.0,
             sleep: Callable[[float], None] = time.sleep) -> dict[str, Any]:
    """Plan and run. run_step(sub_goal, step) runs one command/gui/lookup step through the Pilot
    and returns its result dict ({ok, status, summary, ...}).

    changes() returns the person's changes of mind since the last call ({"kind": "cancel"|"amend",
    "text"}): checked before every step and whenever a step hands back with status "amended";
    "cancel" stops, "amend" re-plans what is left from where the task is. hold() is True while the
    person is still talking: a task that started early waits before writing text (compose) or
    anything sensitive (send / buy / post) until they have finished."""
    complete = complete or default_complete
    emit = on_event or (lambda _e: None)
    source = "given"
    if steps is None:
        steps, source = make_plan(goal, complete)
    outputs: dict[str, str] = {}
    done_log: list[str] = []
    change_log: list[str] = []
    results: list[dict[str, Any]] = []
    buffered: list[dict[str, Any]] = []
    goal_now = goal
    i = 0
    emit({"type": "plan", "source": source, "steps": steps})

    def collect() -> list[dict[str, Any]]:
        items = buffered[:] + (changes() if changes else [])
        buffered.clear()
        return items

    while i < len(steps) or buffered:
        items = collect()
        if any(c.get("kind") == "cancel" for c in items):
            emit({"type": "plan_change", "kind": "cancel"})
            return _final(goal_now, steps, results, outputs, ok=False, status="cancelled",
                          why="Cancelled: you scrapped this." + (f" Already done: {len(results)} step(s)." if results else ""))
        if items:
            change_log.extend(str(c.get("text", "")) for c in items)
            goal_now = goal + "".join(f"\nChange from the person (this wins over the original): {t}" for t in change_log)
            emit({"type": "plan_change", "kind": "amend", "text": change_log[-1]})
            ctx = "\n".join(done_log) or "(nothing yet)"
            if outputs:
                ctx += "\nResults so far (rewrite any that no longer fit, e.g. a message drafted for the wrong person):"
                ctx += "".join(f"\n  {{{{{k}}}}} = {v[:200]!r}" for k, v in outputs.items())
            ctx += ("\nThe person changed their mind (see the goal). Plan only what is left; if something already "
                    "done no longer fits, add steps to undo it when that is possible.")
            new_steps, src = make_plan(goal_now, complete, context=ctx)
            if src != "ai" or not new_steps:
                return _final(goal_now, steps, results, outputs, ok=False, status="error",
                              why=f"I couldn't re-plan for your change ({change_log[-1][:80]}). Nothing more was done.")
            steps = steps[:i] + new_steps
            emit({"type": "plan", "source": "replan", "steps": steps, "from": i})
        if i >= len(steps):
            break
        step = steps[i]
        if hold is not None and (step["kind"] == "compose" or step.get("sensitive")):
            t0, held = time.monotonic(), False
            while hold() and time.monotonic() - t0 < hold_max_s:
                if not held:
                    held = True
                    emit({"type": "plan_step", "index": i, "total": len(steps), "kind": step["kind"],
                          "instruction": fill(step["instruction"], outputs)[:300], "state": "holding"})
                new = changes() if changes else []
                if new:
                    buffered.extend(new)
                    break
                sleep(0.3)
            if buffered:
                continue
        emit({"type": "plan_step", "index": i, "total": len(steps), "kind": step["kind"],
              "instruction": fill(step["instruction"], outputs)[:300], "state": "running"})
        try:
            if step["kind"] == "compose":
                text = _compose(step, outputs, goal_now, complete)
                res = {"ok": bool(text), "status": "done" if text else "error",
                       "summary": text or "The AI returned no text."}
            elif step["kind"] == "ask" and ask is not None:
                answer = ask(fill(step["instruction"], outputs))
                res = ({"ok": True, "status": "done", "summary": answer} if answer
                       else {"ok": False, "status": "aborted", "summary": "No answer; stopped."})
            else:
                sub = fill(step["instruction"], outputs) if step["kind"] == "command" else step_goal(step, outputs)
                res = run_step(sub, step) or {}
        except Exception as e:  # a step crash must not leave the plan half-reported
            res = {"ok": False, "status": "error", "summary": f"{type(e).__name__}: {e}"}
        status = str(res.get("status") or "error")
        if status == "amended":                 # the step handed back for a change of plan
            emit({"type": "plan_step", "index": i, "total": len(steps), "kind": step["kind"], "state": "changed"})
            done_log.append(f"- {step['kind']}: {step['instruction'][:160]} -> interrupted by a change of plan")
            continue
        results.append({"step": step, "result": res})
        ok = bool(res.get("ok")) and res.get("status") in (None, "done", "success", "ok")
        emit({"type": "plan_step", "index": i, "total": len(steps), "kind": step["kind"],
              "state": "done" if ok else status})
        if ok:
            if step.get("output"):
                outputs[step["output"]] = str(res.get("summary", "")).strip()
            done_log.append(f"- {step['kind']}: {fill(step['instruction'], outputs)[:160]} -> ok")
            i += 1
            continue
        # The person stopped it, or it is waiting on them: never replan around a human.
        if status in ("aborted", "stopped", "cancelled", "needs_you", "paused", "offline", "disabled") or replans <= 0:
            return _final(goal_now, steps, results, outputs, ok=False, status=status,
                          why=f"Step {i + 1} of {len(steps)} did not finish: {res.get('summary', status)}")
        replans -= 1
        done_log.append(f"- {step['kind']}: {step['instruction'][:160]} -> FAILED: {str(res.get('summary', ''))[:200]}")
        new_steps, src = make_plan(goal_now, complete, context="\n".join(done_log))
        if src != "ai" or not new_steps:
            return _final(goal_now, steps, results, outputs, ok=False, status=status,
                          why=f"Step {i + 1} failed and no new plan was possible: {res.get('summary', status)}")
        steps = steps[:i] + new_steps
        emit({"type": "plan", "source": "replan", "steps": steps, "from": i})
    return _final(goal_now, steps, results, outputs, ok=True, status="done", why="")


def _final(goal: str, steps: list[dict[str, Any]], results: list[dict[str, Any]], outputs: dict[str, str],
           *, ok: bool, status: str, why: str) -> dict[str, Any]:
    answers = [str(r["result"].get("summary", "")).strip() for r in results
               if r["step"]["kind"] == "lookup" and r["result"].get("ok")]
    if ok:
        summary = f"Done all {len(steps)} steps."
        if answers:
            summary += " " + " ".join(a for a in answers if a)[:1200]
    else:
        summary = why
    return {"ok": ok, "status": status, "summary": summary, "steps": len(results), "plan": steps,
            "outputs": outputs, "results": [{"kind": r["step"]["kind"], "instruction": r["step"]["instruction"],
                                             "ok": bool(r["result"].get("ok")), "status": r["result"].get("status"),
                                             "summary": str(r["result"].get("summary", ""))[:400]} for r in results],
            "backend": "planner", "history": []}
