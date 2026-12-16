"""Pilot step verifier (Experimental): "did the last step work? is a dialog in the way? is the goal done?"

Answers from cheap signals first (the window list, the accessibility / Obuntu-UI element list before and
after, what was typed, the app or URL asked for), so the LLM is only asked when this is unsure. The same
signals are the feature vector of a small learned verifier head: its label schema is fixed here (SCHEMA,
EFFECT, BLOCKER, GOAL_DONE) and `rows_from_episode` turns Gym trajectories (tools/gym/recorder.py,
schema obuntu-gym-traj/1) into weakly labelled training rows. Training comes later; nothing here learns.

    before = view(state_before); after = view(state_after)
    v = verdict(before, after, action={"type": "type", "text": "hello"}, result_ok=True)
    # {"effect": "worked", "blocker": "none", "goal_done": "unknown", "confidence": 0.8, "ask_llm": False, "why": "..."}
"""
from __future__ import annotations

import re
from typing import Any

try:                                   # the optional learned layer (verifier_model.py); the rules never need it
    from . import verifier_model as _model
except Exception:                      # run as a plain module, or damaged: rules only
    try:
        import verifier_model as _model  # type: ignore[no-redef]
    except Exception:
        _model = None  # type: ignore[assignment]

SCHEMA = "obuntu-verifier/1"
EFFECT = ("worked", "no_effect", "error")            # what the last action did
BLOCKER = ("none", "dialog", "error_message", "sign_in")   # what is now in the way
GOAL_DONE = ("yes", "no", "unknown")                 # "unknown" = only a model (or the person) can say
MIN_CONFIDENCE = 0.75                                # below this the cascade asks the LLM

_DIALOG_CLASS = re.compile(r"dialog|polkit|authent|popup|prompt|alert", re.I)
_ERROR_TITLE = re.compile(r"\b(?:error|failed|failure|cannot|can't|unable|not found|denied|crashed|problem)\b", re.I)
_SIGNIN = re.compile(r"\b(?:sign in|log in|login|password|two-factor|2fa|verification code|captcha)\b", re.I)
_OPEN_ONLY = re.compile(r"^(?:please\s+)?(?:open|launch|start|run|go to|navigate to|visit|switch to)\s+(?:the\s+)?(?P<what>.+?)"
                        r"(?:\s+(?:app|application|website|site|page|please|now))*\s*[.!]?$", re.I)


def _ticking(name: Any) -> bool:
    """The clock / CPU / alert-age readouts of the top bar change by themselves: never a sign that a step did something."""
    return bool(_model and _model._VOLATILE.match(str(name)))


def view(state: Any) -> dict[str, Any]:
    """A small comparable picture of a ScreenState (or None)."""
    if state is None:
        return {}
    aw = getattr(state, "active_window", None) or {}
    els = [e for e in (getattr(state, "elements", None) or []) if not _ticking(getattr(e, "name", ""))]
    return {
        "class": str(aw.get("class", "")).lower(), "title": str(aw.get("title", "")), "address": str(aw.get("address", "")),
        "url": str(aw.get("url", "")),
        "windows": sorted((str(w.get("class", "")).lower(), str(w.get("title", ""))[:60]) for w in (getattr(state, "windows", None) or [])),
        "elements": sorted({(str(getattr(e, "role", "")), str(getattr(e, "name", ""))[:50], str(getattr(e, "value", ""))[:50])
                            for e in els[:80]}),
    }


def signals(before: dict[str, Any], after: dict[str, Any], action: dict[str, Any], result_ok: bool) -> dict[str, Any]:
    """The cheap features (also the learned verifier's input)."""
    bw, aw = before.get("windows", []), after.get("windows", [])
    added = [w for w in aw if w not in bw]
    removed = [w for w in bw if w not in aw]
    be, ae = set(map(tuple, before.get("elements", []))), set(map(tuple, after.get("elements", [])))
    text = str(action.get("text") or "").strip().lower()
    haystack = " ".join(f"{n} {v}" for _r, n, v in ae).lower() + " " + str(after.get("title", "")).lower()
    target = str(action.get("target") or action.get("app") or "").strip().lower()
    return {
        "result_ok": bool(result_ok),
        "active_changed": before.get("address") != after.get("address") or before.get("class") != after.get("class"),
        "title_changed": before.get("title") != after.get("title"),
        "windows_added": added, "windows_removed": removed,
        "elements_added": len(ae - be), "elements_removed": len(be - ae),
        "screen_changed": bool(added or removed or ae != be or before.get("title") != after.get("title")),
        "typed_text_visible": bool(text) and len(text) >= 2 and text[:60] in haystack,
        "target_in_focus": bool(target) and (target in str(after.get("class", "")) or target in str(after.get("title", "")).lower()),
        "url_changed": before.get("url") != after.get("url") and bool(after.get("url")),
        "new_dialog": any(_DIALOG_CLASS.search(c) for c, _t in added),
        "error_title": any(_ERROR_TITLE.search(t) for _c, t in added) or bool(_ERROR_TITLE.search(str(after.get("title", "")))
                                                                               and not _ERROR_TITLE.search(str(before.get("title", "")))),
        "sign_in": any(_SIGNIN.search(f"{c} {t}") for c, t in added) or bool(_SIGNIN.search(str(after.get("title", ""))))
        and not _SIGNIN.search(str(before.get("title", ""))),
    }


def goal_is_open_only(goal: str) -> str:
    """'open firefox' -> 'firefox' (a goal with nothing after the app / site), else ''."""
    m = _OPEN_ONLY.match((goal or "").strip())
    if not m or re.search(r"\b(?:and|then|after|,)\b", goal or "", re.I):
        return ""
    return m.group("what").strip().lower()


def verdict(before: dict[str, Any], after: dict[str, Any], action: dict[str, Any], result_ok: bool, goal: str = "",
            start: dict[str, Any] | None = None, learned: bool = True) -> dict[str, Any]:
    """Rule verdict from the cheap signals; then, only when `start` (the task's first view) is given and a model file exists,
    the learned check may add a `not_progress` flag. ask_llm is True when it can't tell (confidence < MIN_CONFIDENCE)."""
    v = _rules(before, after, action, result_ok, goal)
    if learned and start is not None and goal and result_ok and v["effect"] != "error":
        try:
            _learned_check(v, before, after, action, goal, start)
        except Exception:
            pass
    return v


def _learned_check(v: dict[str, Any], before: dict[str, Any], after: dict[str, Any], action: dict[str, Any], goal: str,
                   start: dict[str, Any]) -> None:
    """Learned `step_worked` head (docs/models/cascade.md). Only its confident "no" is used (calibrated precision of "no" >= 95%
    on out-of-fold train, 96% on held-out families); its "yes" never reaches the precision a skipped LLM call needs. Observation-only
    actions and anything with a blocker are left to the rules."""
    kind = str(action.get("type") or action.get("kind") or "")
    if _model is None or kind in _OBSERVE_ONLY or v["blocker"] != "none":
        return
    m = _model.load()
    if m is None or "step_worked" not in m.heads:
        return
    says, p = m.decide("step_worked", _model.featurize(goal, start, before, action, after, True))
    if says == "no":
        v["not_progress"] = round(1.0 - p, 3)
        v["ask_llm"] = True
        v["why"] += "; a small on-device check thinks it did not get closer to the goal"


_OBSERVE_ONLY = ("wait", "screenshot", "extract_text", "zoom", "mouse_move", "hover")


def _rules(before: dict[str, Any], after: dict[str, Any], action: dict[str, Any], result_ok: bool, goal: str = "") -> dict[str, Any]:
    s = signals(before, after, action, result_ok)
    kind = str(action.get("type") or action.get("kind") or "")
    blocker = "none"
    if s["sign_in"]:
        blocker = "sign_in"
    elif s["error_title"]:
        blocker = "error_message"
    elif s["new_dialog"]:
        blocker = "dialog"
    if not result_ok:
        return _v("error", blocker, "unknown", 0.95, "the action itself reported a failure", s)
    if kind in _OBSERVE_ONLY:
        return _v("worked", blocker, "unknown", 0.9, "observation only", s)
    if kind in ("type", "type_text") and s["typed_text_visible"]:
        return _v("worked", blocker, "unknown", 0.9, "the typed text is on screen", s)
    what = goal_is_open_only(goal)
    if kind in ("open_app", "focus_window", "open_url", "launch") and s["target_in_focus"] and what:
        tgt = str(action.get("target") or action.get("app") or "").lower()
        if tgt and (tgt in what or what in tgt):
            return _v("worked", blocker, "yes", 0.9, f"{what} is in front, and that was the whole goal", s)
    if not s["screen_changed"] and len(after.get("elements", [])) < 3:
        return _v("no_effect", blocker, "unknown", 0.5, "almost nothing readable on screen: can't tell (games, canvas apps)", s)
    if not s["screen_changed"]:
        return _v("no_effect", blocker, "unknown", 0.8 if re.search(r"click|key|press|type|submit|select", kind) else 0.55,
                  "nothing on the screen changed", s)
    if s["target_in_focus"] or s["url_changed"] or s["active_changed"] or s["elements_added"] or s["elements_removed"]:
        return _v("worked", blocker, "unknown", 0.8 if blocker == "none" else 0.7, "the screen changed as expected", s)
    return _v("worked", blocker, "unknown", 0.6, "something changed, not clearly what was meant", s)


def _v(effect: str, blocker: str, done: str, conf: float, why: str, s: dict[str, Any]) -> dict[str, Any]:
    return {"effect": effect, "blocker": blocker, "goal_done": done, "confidence": conf, "ask_llm": conf < MIN_CONFIDENCE or blocker != "none",
            "why": why, "signals": s}


def note_for(v: dict[str, Any], action_caption: str = "") -> str:
    """One line for the LLM's history, only when the verifier saw something worth saying; else ''."""
    cap = f" ('{action_caption}')" if action_caption else ""
    if v["effect"] == "no_effect" and v["confidence"] >= MIN_CONFIDENCE:
        return f"Check: the last action{cap} changed nothing on the screen. Try something different."
    if v.get("not_progress") and v["effect"] != "no_effect":
        return (f"Check: the screen changed, but a small on-device check thinks the last action{cap} did not get closer to the goal "
                f"({int(v['not_progress'] * 100)}% sure; it can be wrong). Look again before going on.")
    if v["blocker"] == "dialog":
        return "Check: a dialog or pop-up appeared. Deal with it before going on."
    if v["blocker"] == "error_message":
        return "Check: an error message appeared on screen."
    if v["blocker"] == "sign_in":
        return "Check: a sign-in or verification step appeared. Ask the person; never type credentials."
    return ""


# ------------------------------------------------------------------ training rows (Gym trajectories)

def _obs_view(obs: Any) -> dict[str, Any]:
    """A recorder observation (compact element list + window info) as the same `view` shape."""
    if not isinstance(obs, dict):
        return {}
    els = obs.get("elements") or obs.get("els") or []
    out = []
    for e in els[:80]:
        if isinstance(e, dict):
            out.append((str(e.get("role", "")), str(e.get("name", ""))[:50], str(e.get("value", ""))[:50]))
        elif isinstance(e, (list, tuple)) and len(e) >= 2:
            out.append((str(e[0]), str(e[1])[:50], str(e[2])[:50] if len(e) > 2 else ""))
    aw = obs.get("active") or obs.get("active_window") or {}
    return {"class": str(aw.get("class", "")).lower(), "title": str(aw.get("title", "")), "address": str(aw.get("address", "")),
            "url": str(aw.get("url", "")), "windows": sorted((str(w.get("class", "")).lower(), str(w.get("title", ""))[:60])
                                                              for w in (obs.get("windows") or []) if isinstance(w, dict)),
            "elements": sorted(set(out))}


def rows_from_episode(ep: dict[str, Any]) -> list[dict[str, Any]]:
    """Weak labels from one recorded Gym episode (obuntu-gym-traj/1): for step n the pair (obs n, action n, obs n+1).
    effect: error when the step's own result failed, no_effect when the screen did not change, else worked.
    goal_done: yes only on the last step of an episode the checker passed ('success'); no everywhere else.
    Held-out (eval) episodes are refused: this never produces rows from them."""
    if ep.get("split") == "eval" or ep.get("eval_only"):
        return []
    steps = ep.get("steps") or []
    success = ep.get("status") == "success" or ep.get("success") is True
    rows = []
    for i, st in enumerate(steps):
        after_obs = steps[i + 1].get("obs") if i + 1 < len(steps) else st.get("obs_after")
        if not isinstance(st.get("obs"), dict) or not isinstance(after_obs, dict):
            continue
        action = st.get("action") or {}
        res = st.get("result") or {}
        ok = bool(res.get("ok", True))
        b, a = _obs_view(st["obs"]), _obs_view(after_obs)
        sig = signals(b, a, action, ok)
        effect = "error" if not ok else ("worked" if sig["screen_changed"] else "no_effect")
        rows.append({"schema": SCHEMA, "episode": ep.get("id") or ep.get("episode") or "", "n": st.get("n", i + 1),
                     "goal": ep.get("goal", ""), "action": {k: action.get(k) for k in ("type", "text", "target", "app", "keys") if action.get(k)},
                     "signals": sig, "label": {"effect": effect, "blocker": "none",
                                               "goal_done": "yes" if (success and i == len(steps) - 1) else "no"},
                     "label_source": "weak:trajectory"})
    return rows
