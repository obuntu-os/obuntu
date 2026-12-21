"""Decision model + LLM cascade (Experimental).

The on-device decision model (S1: calibrated route / perception / intent heads, ~5 ms) reads every
request first. One of three things happens:

  act        S1 is confident, the action is safe and every detail was understood -> run it now, no LLM.
  hand_off   anything else -> the LLM planner/actor gets the request WITH S1's reading as a short hint
             (route, what it needs to look at, its top guesses with confidences), so it can skip the
             exploring and the screenshot when S1 already knows.
  none       S1 isn't installed / failed: exactly the old behaviour.

All thresholds live in one place and are calibrated on held-out DEV data only (tools/bench/cascade_calibrate.py,
never a benchmark); packaged defaults in /usr/share/obuntu/ai/cascade.json, per-user overrides in
~/.config/obuntu/cascade.json. A counter file shows how often each branch is taken.
"""
from __future__ import annotations

import json
import os
import pathlib
import re
import threading
import time
from typing import Any, Callable

DEFAULTS: dict[str, Any] = {
    "act_min_p": 0.5,            # intent probability needed to act without the LLM (reversible actions)
    "act_min_p_destructive": 0.9,  # ... for actions that are hard to undo (close, lock, power, wipe, roll back...)
    "act_min_p_screen": 0.8,     # ... for actions that read or drive the screen (capture, clipboard, dictation, remote)
    "act_min_route_p": 0.5,      # and the route head must say "act" at least this surely
    "hint_min_p": 0.15,          # a candidate action below this is not passed to the LLM
    "hint_max": 3,               # at most this many candidates
    "route_hint_min_p": 0.6,     # route/perception are only mentioned when S1 is at least this sure
    "skip_image_min_p": 0.9,     # perception head says "no screenshot needed" this surely -> text only first
    "enabled": True,
    "verify": True,              # after each Pilot step: cheap check of "did it work / is a dialog in the way"
    "verify_finish": True,       # let the verifier end a task when it is certain the goal is done (no extra LLM call)
}
TIERS = ("reversible", "destructive", "screen")
# Risk tiers (what a wrong guess costs), decided from the action's own id/argv, never from the request text:
# reversible = volume, theme, open something, show a panel...  (you can just say the opposite)
# destructive = closes, locks, powers off, wipes, rolls back, turns protection off  (a wrong guess loses work or access)
# screen = captures or reads the screen, the clipboard or what you type, remote control  (a wrong guess leaks or types into the wrong place)
_TOKEN_SPLIT = re.compile(r"[._\-\s]+")
_DESTRUCTIVE_TOKENS = {"close", "closeall", "kill", "quit", "rollback", "wipe", "purge", "logout", "shutdown", "poweroff", "reboot",
                       "suspend", "hibernate", "lock", "forget", "delete", "remove", "uninstall", "reset", "format", "erase",
                       "disable"}
_DESTRUCTIVE_IDS = {"cli.obuntu-recovery.restore", "cli.obuntu-sync.restore", "cli.obuntu-privacy.off", "menu.setup.privacy.priv_harden",
                    "menu.trigger.toggle.clip_wipe", "menu.trigger.toggle.win_closeall", "menu.trigger.reminder.rem_clear",
                    "menu.trigger.toggle.notif_clear", "cli.obuntu-mem.trim"}
_DESTRUCTIVE_ARGV0 = {"rm", "kill", "killall", "pkill", "poweroff", "reboot", "shutdown"}
_DESTRUCTIVE_ARG_WORDS = {"poweroff", "reboot", "suspend", "hibernate", "killactive", "terminate-session", "lock-session", "kill",
                          "closewindow", "forcequit"}
_SCREEN_TOKENS = {"capture", "screenshot", "screencast", "clipboard", "dictate", "transcribe", "ocr", "remote", "pilot", "computer"}
_SCREEN_IDS_PREFIX = ("menu.trigger.capture.", "menu.trigger.ai_cua", "menu.trigger.ai.ai_cua", "menu.trigger.ai_voice", "menu.trigger.dictate",
                      "menu.trigger.clipboard", "menu.setup.privacy.priv_redact")
# Lexical traps: sentences that contain command words but are not a command to run now. The decision model is
# confidently wrong on these (measured: ~35% of "don't turn the volume up"-style sentences ran the action), so a
# small deterministic guard looks for the grammar of "not a command" first: negation, a question about it,
# reported speech / the past, a hypothetical, talk about reading or teaching it.
_TRAPS: tuple[tuple[str, re.Pattern[str]], ...] = tuple((k, re.compile(v, re.I)) for k, v in (
    ("negation", r"\b(?:do not|don'?t|dont|never|must not|mustn'?t|should not|shouldn'?t|cannot|can'?t|won'?t|no need to|not to)\b"),
    ("question", r"^(?:\W*(?:ok(?:ay)?|so|and|hey|um|uh)\W+)?(?:how|what|why|when|where|who|whom|whose|which|is|are|was|were|does|did|do you know|"
                 r"explain|teach me|tell me (?:about|how|why|what)|describe)\b|\b(?:why would|how (?:do|does|did|can|could|would|should|to)|what (?:does|do|happens|is|are)|"
                 r"is it (?:safe|ok|okay|possible|bad|good)|would it be|do you think)\b"),
    ("past or reported", r"\b(?:yesterday|last (?:week|night|month|year|time)|earlier today|this morning|used to|had to|have to|has to|was going to|were going to|"
                         r"kept (?:saying|telling)|keeps? (?:saying|telling)|told (?:me|him|her|us|them|people)|asked (?:me|him|her|us|them)|said (?:to|that)|"
                         r"remember(?:ed)? (?:when|to)|when i was|(?:he|she|they) (?:say|says|said|wrote|writes))\b"),
    ("hypothetical", r"\b(?:if (?:i|you|we|they|someone|he|she|it)\b|what if|suppose|imagine|pretend|let'?s say|in case i)"),
    ("about it", r"\b(?:read|reading|saw|watched|heard|wrote) (?:an?|the|some) \w+ (?:about|on)\b|\bthe (?:manual|instructions?|phrase|word|sentence) (?:says?|said|tells?|told)\b|"
                 r"\b(?:means?|meaning of|learn(?:ing)? (?:how )?to|lesson)\b"),
))


def trap_reason(text: str) -> str:
    """"" when the sentence can be a command, else why it is probably not (negation / question / past or reported / hypothetical / about it)."""
    t = (text or "").strip()
    for name, rx in _TRAPS:
        if rx.search(t):
            return name
    return ""


_MULTISTEP_RE = re.compile(r"\b(?:and|then|after|before|also|afterwards)\b|[,;]", re.I)
LLM_PROMPT_TOKENS = 900       # rough size of what one LLM-planned first step sends (system prompt + goal + apps)

_lock = threading.Lock()


def _packaged_path() -> pathlib.Path:
    # .../usr/local/lib/obuntu/ai/cascade.py -> .../usr/share/obuntu/ai/cascade.json (also in the source overlay)
    return pathlib.Path(__file__).resolve().parents[4] / "share/obuntu/ai/cascade.json"


def _user_path() -> pathlib.Path:
    return pathlib.Path(os.environ.get("XDG_CONFIG_HOME") or pathlib.Path.home() / ".config") / "obuntu/cascade.json"


def _clean(raw: Any) -> dict[str, Any]:
    out: dict[str, Any] = {}
    if not isinstance(raw, dict):
        return out
    for k, dv in DEFAULTS.items():
        if k not in raw:
            continue
        v = raw[k]
        if isinstance(dv, bool):
            out[k] = bool(v)
        elif isinstance(dv, int):
            try:
                out[k] = max(0, min(10, int(v)))
            except (TypeError, ValueError):
                pass
        elif isinstance(v, (int, float)) and not isinstance(v, bool):
            out[k] = max(0.0, min(1.0, float(v)))
    return out


_cache: tuple[float, dict[str, Any]] = (0.0, {})


def config() -> dict[str, Any]:
    """defaults < packaged calibrated values < the user's own file (re-read at most every 5 s)."""
    global _cache
    now = time.monotonic()
    if _cache[1] and now - _cache[0] < 5.0:
        return dict(_cache[1])
    cfg = dict(DEFAULTS)
    for p in (_packaged_path(), _user_path()):
        try:
            cfg.update(_clean(json.loads(p.read_text())))
        except (OSError, ValueError):
            pass
    _cache = (now, cfg)
    return dict(cfg)


# ------------------------------------------------------------------ decision (pure given a prediction)

class Decision:
    """(a plain class: this module is imported by every CLI, so it avoids dataclasses' import cost)"""

    def __init__(self, mode: str = "none", quick: dict[str, Any] | None = None, route: str = "", route_p: float = 0.0,
                 perception: str = "", perception_p: float = 0.0, candidates: list[tuple[str, float]] | None = None,
                 hint: str = "", skip_image: bool = False, ms: float = 0.0) -> None:
        self.mode = mode                    # act | hand_off | none
        self.quick = quick                  # voice-router style quick action when mode == "act"
        self.route, self.route_p = route, route_p
        self.perception, self.perception_p = perception, perception_p
        self.candidates = candidates if candidates is not None else []   # (action id, p), best first, p >= hint_min_p
        self.hint = hint
        self.skip_image = skip_image        # S1 is sure a text-only look is enough
        self.trap = ""                      # why the sentence is probably not a command ("" = it can be)
        self.ms = ms


def risk_tier(action: dict[str, Any] | None) -> str:
    """reversible | destructive | screen for one action record (actions.jsonl), from its id and argv only."""
    a = action or {}
    aid = str(a.get("id") or "")
    argv = [str(t) for t in (a.get("argv") or [])]
    toks = set(_TOKEN_SPLIT.split(aid.lower()))
    if aid in _DESTRUCTIVE_IDS or toks & _DESTRUCTIVE_TOKENS:
        return "destructive"
    if argv and (os.path.basename(argv[0]) in _DESTRUCTIVE_ARGV0 or any(t.lower() in _DESTRUCTIVE_ARG_WORDS for t in argv[1:])):
        return "destructive"
    if aid.startswith(_SCREEN_IDS_PREFIX) or (aid.startswith("cli.") and toks & _SCREEN_TOKENS):
        return "screen"
    return "reversible"


def tier_thresholds(cfg: dict[str, Any] | None = None) -> dict[str, float]:
    """Act threshold per tier. Never looser than the reversible one, so raising act_min_p raises all of them."""
    cfg = cfg or config()
    base = float(cfg["act_min_p"])
    return {"reversible": base,
            "destructive": max(base, float(cfg.get("act_min_p_destructive", DEFAULTS["act_min_p_destructive"]))),
            "screen": max(base, float(cfg.get("act_min_p_screen", DEFAULTS["act_min_p_screen"])))}


def _label(actions: dict[str, dict[str, Any]], aid: str) -> str:
    a = actions.get(aid) or {}
    return str(a.get("label") or aid)[:40]


def _pick(d: Any) -> tuple[str, float]:
    if isinstance(d, dict):
        try:
            return str(d.get("label", "")), float(d.get("p", 0.0))
        except (TypeError, ValueError):
            pass
    return "", 0.0


def from_prediction(pred: dict[str, Any] | None, text: str, actions: dict[str, dict[str, Any]],
                    cfg: dict[str, Any] | None = None) -> Decision:
    """Pure: S1's prediction -> what the cascade does with it."""
    cfg = cfg or config()
    if not pred or not cfg.get("enabled", True):
        return Decision()
    route, rp = _pick(pred.get("route"))
    perc, pp = _pick(pred.get("perception"))
    d = Decision(mode="hand_off", route=route, route_p=rp, perception=perc, perception_p=pp)
    cands = [_pick(pred.get("intent"))] + [_pick(a) for a in pred.get("alternatives") or []]
    d.candidates = [(a, p) for a, p in cands if a and a != "none" and p >= float(cfg["hint_min_p"])][: int(cfg["hint_max"])]
    d.skip_image = perc in ("none", "atspi") and pp >= float(cfg["skip_image_min_p"]) and route in ("act", "type", "answer", "pilot")
    d.trap = trap_reason(text)
    if route == "act" and rp >= float(cfg["act_min_route_p"]) and not d.trap and not _MULTISTEP_RE.search(text or ""):
        from voice import s1
        q = s1.decide(pred, actions, text, min_p=float(cfg["act_min_p"]), tier_p=tier_thresholds(cfg))
        if q:
            d.mode, d.quick = "act", q
            return d
    d.hint = prompt_hint(d, actions, cfg)
    return d


def prompt_hint(d: Decision, actions: dict[str, dict[str, Any]], cfg: dict[str, Any] | None = None) -> str:
    """A short, honest pre-read for the LLM (~40 tokens), or "" when S1 has nothing useful to say."""
    cfg = cfg or config()
    bits = []
    if d.trap:
        bits.append(f"the sentence looks like {'a negation' if d.trap == 'negation' else 'a ' + d.trap + ' sentence'}, so it may NOT be a request to do something now")
    if d.route and d.route_p >= float(cfg["route_hint_min_p"]):
        meaning = {"act": "one known action", "pilot": "needs several steps on the screen", "escalate": "needs a bigger model",
                   "answer": "a question to answer, no screen action", "type": "text to type", "stop": "a stop request",
                   "describe": "describe the screen", "ground": "find something on the screen"}.get(d.route, d.route)
        bits.append(f"looks like: {meaning} ({d.route_p:.0%})")
    if d.perception and d.perception != "none" and d.perception_p >= float(cfg["route_hint_min_p"]):
        bits.append(f"needs: {'a screenshot' if d.perception == 'vision' else 'the accessibility tree'}")
    elif d.perception == "none" and d.perception_p >= float(cfg["skip_image_min_p"]) and d.route in ("act", "answer"):
        bits.append("needs: no screen")
    if d.candidates:
        bits.append("closest Obuntu actions: " + ", ".join(f"{_label(actions, a)} ({p:.0%})" for a, p in d.candidates))
    if not bits:
        return ""
    return "On-device pre-read (a small model, may be wrong; check the screen): " + "; ".join(bits) + "."


# ------------------------------------------------------------------ live use

def decide(text: str, *, cfg: dict[str, Any] | None = None, count: bool = True) -> Decision:
    """Ask the resident S1 and decide. Never raises: any failure is mode "none" (old behaviour)."""
    t0 = time.perf_counter()
    try:
        from voice import s1
        m = s1.shared()
        if m is None:
            return Decision()
        d = from_prediction(m.predict(text), text, m.actions, cfg)
    except Exception:  # noqa: BLE001
        return Decision()
    d.ms = (time.perf_counter() - t0) * 1000.0
    if count:
        record(d.mode, d.skip_image)
    return d


def hint_for(goal: str) -> str:
    """The pre-read line to put after a goal, or "" (also "" when S1 handled it, which never reaches an LLM)."""
    d = decide(goal, count=False)
    return d.hint if d.mode == "hand_off" else ""


# ------------------------------------------------------------------ counters (what the cascade saves)

def _stats_path() -> pathlib.Path:
    return pathlib.Path(os.environ.get("XDG_STATE_HOME") or pathlib.Path.home() / ".local/state") / "obuntu/cascade-stats.json"


def stats() -> dict[str, Any]:
    try:
        d = json.loads(_stats_path().read_text())
        return d if isinstance(d, dict) else {}
    except (OSError, ValueError):
        return {}


def record(mode: str, skip_image: bool = False) -> None:
    """Count one request. act = answered without an LLM (saves ~LLM_PROMPT_TOKENS of prompt and one model call)."""
    p = _stats_path()
    try:
        with _lock:
            d = stats()
            d[mode] = int(d.get(mode, 0)) + 1
            if mode == "act":
                d["llm_prompt_tokens_saved"] = int(d.get("llm_prompt_tokens_saved", 0)) + LLM_PROMPT_TOKENS
            if skip_image and mode == "hand_off":
                d["screenshots_skippable"] = int(d.get("screenshots_skippable", 0)) + 1
            p.parent.mkdir(parents=True, exist_ok=True)
            tmp = p.with_name(f".cascade-{os.getpid()}.tmp")
            tmp.write_text(json.dumps(d))
            os.replace(tmp, p)
    except OSError:
        pass
