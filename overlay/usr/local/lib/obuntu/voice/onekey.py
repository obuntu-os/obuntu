"""One key, no modes: what Alt+Space words are FOR, decided in one fast local step.

    decide(text, ctx, reader=None) -> dict       (same shape as router.route, plus:)
        kind     text | edit | command | refuse | wake | stop | ignore
        edit     for kind "edit": newline | paragraph | send | undo_last
        decision type | edit | act | pilot | answer | refuse | copy | ignore | stop | wake   (what the pill says)
        label    the tiny pill note: "Typed", "Doing: open Firefox", "Asked Pilot", "Answering", ...
        s1       short reading of the decision model: route, probability, act-or-hand-off (or "" when it is off)
        ms       how long deciding took

ctx: editable (a text box has keyboard focus: AT-SPI editable role, terminal, browser text input), password
(a password box has focus), app, app_kind, locked (screen lock is up).

The rules (the whole policy lives here, so it is testable without a microphone):
  * the screen is locked                  -> refuse (nothing is typed or done; the Pilot is paused the same way)
  * you said "type ..." / "write that ..." -> type the rest, whatever it says ("type open firefox" types it)
  * in a text box                         -> TYPE the words, unless they are clearly a command for the computer:
        the decision model is sure of one safe known action (risk-tiered threshold, negations / questions /
        reported speech never count), or the rules match a built-in action exactly, or the model is
        very sure it is a request and the sentence starts like one.  Editing phrases act inside the box
        ("new line", "delete that", "send this").
  * not in a text box                     -> it is a request: instant action when the model is sure and the action is
        safe, a question -> answer, anything else -> Computer use (Pilot) with the model's pre-read.
        Plain chat sentences with nowhere to go are copied (no extra prompt).
  * password box                          -> never typed, never copied; a clear command still runs, the rest is refused.

Pure stdlib; the only I/O is the optional S1 reader (resident decision model, ~5 ms).
"""
from __future__ import annotations

import re
import time
from typing import Any, Callable

from voice import router as vr

LATENCY_BUDGET_MS = 150.0
CLEAR_COMMAND_WORDS = 9          # in a text box a "clear command" is a short sentence
VERY_SURE = 0.97                 # model confidence that lets a Pilot / answer request interrupt typing
MIN_STARTS_LIKE_REQUEST = 0.35   # rule score for "starts like a request" (a command verb)

# phrases that act inside the text box (whole sentence only, so "send this to Sam tomorrow" is just text)
_P = r"[\s.,!?]*$"
EDIT_PHRASES: list[tuple[str, re.Pattern]] = [
    ("paragraph", re.compile(r"^(?:new|next) paragraph" + _P, re.I)),
    ("newline", re.compile(r"^(?:new ?line|next line|line break)" + _P, re.I)),
    ("undo_last", re.compile(r"^(?:(?:please )?(?:delete|scrap|scratch|remove|undo|erase) (?:that|it|this|the last (?:bit|part|thing|phrase))|"
                             r"(?:take|go) that back|never ?mind that)" + _P, re.I)),
    ("send", re.compile(r"^(?:(?:please )?send (?:this|it|that)(?: now)?|press (?:enter|return)|hit (?:enter|return)|submit (?:this|it))" + _P, re.I)),
]
# "type ..." forms the router does not already know ("write that I'll send it tomorrow")
WRITE_THAT_RE = re.compile(r"^\s*(?:please\s+)?(?:write|type|put|say)\s+that\s+(?P<rest>.+)$", re.I | re.S)
# right after a decision: "no, type it" / "no, do it" flips it
_FLIP_TYPE = re.compile(r"^(?:no|nope|wait|sorry|actually)[,.! ]+(?:just |please )?(?:type|write)(?: (?:it|that|this))?(?: (?:out|in|instead))?[.! ]*$", re.I)
_FLIP_DO = re.compile(r"^(?:no|nope|wait|sorry|actually)[,.! ]+(?:just |please )?(?:do|run|act on|execute)(?: (?:it|that|this))?(?: instead)?[.! ]*$", re.I)


def flip_phrase(text: str) -> str:
    """'type' for "no, type it", 'do' for "no, do it", else ''. Whole sentence only."""
    t = " ".join((text or "").split())
    if _FLIP_TYPE.match(t):
        return "type"
    if _FLIP_DO.match(t):
        return "do"
    return ""


def edit_phrase(text: str) -> str:
    t = " ".join((text or "").split())
    for op, rx in EDIT_PHRASES:
        if rx.match(t):
            return op
    return ""


# ---------------------------------------------------------------- the decision model's reading
class Reading:
    """What S1 (the on-device decision model) thinks, boiled down. All fields optional: no model = no reading."""

    def __init__(self, mode: str = "none", quick: dict | None = None, route: str = "", route_p: float = 0.0,
                 trap: str = "", hint: str = "") -> None:
        self.mode, self.quick, self.route, self.route_p, self.trap, self.hint = mode, quick, route, route_p, trap, hint

    def summary(self) -> str:
        if self.mode == "none" and not self.route:
            return ""
        return f"{self.mode}:{self.route or '?'}:{self.route_p:.2f}" + (f":{self.trap}" if self.trap else "")


def s1_reader(text: str) -> Reading:
    """The resident S1 through the cascade (risk tiers, trap guard). Never raises; no model = empty reading."""
    try:
        from ai import cascade
        d = cascade.decide(text, count=False)
        return Reading(d.mode, d.quick, d.route, d.route_p, d.trap, d.hint)
    except Exception:  # noqa: BLE001
        return Reading()


def warm() -> None:
    """Wake the resident decision model while the person is still talking, so the decision after the release is ~3 ms."""
    try:
        from voice import s1
        m = s1.shared()
        if m is not None:
            m.predict("open firefox")
    except Exception:  # noqa: BLE001
        pass


def _pretty(say: str) -> str:
    say = (say or "").strip()
    return say[:1].lower() + say[1:] if len(say) > 1 and say[1].islower() else say


def label_for(r: dict) -> str:
    k, a = r.get("kind"), r.get("action") or {}
    if k == "text":
        return "Typed" if r.get("typed", True) else "Copied"
    if k == "edit":
        return {"newline": "New line", "paragraph": "New paragraph", "send": "Sent", "undo_last": "Deleted that"}.get(r.get("edit"), "Edited")
    if k == "refuse":
        return r.get("note") or "Not done"
    if k == "command":
        if a.get("type") == "quick":
            return "Doing: " + _pretty(a.get("say") or "that")
        if a.get("type") == "ask":
            return "Answering"
        return "Asked Pilot"
    return ""


def _out(base: dict, kind: str, decision: str, reason: str, t0: float, reading: Reading, **kw) -> dict:
    r = {**base, "kind": kind, "decision": decision, "reason": reason, "s1": reading.summary(), **kw}
    r["label"] = label_for({**r, "typed": decision == "type"})
    r["ms"] = round((time.perf_counter() - t0) * 1000.0, 1)
    return r


def _quick_from_rules(payload: str) -> dict | None:
    try:
        return vr.quick_action(payload)
    except Exception:  # noqa: BLE001
        return None


def _command_action(payload: str, reading: Reading) -> dict:
    return _quick_from_rules(payload) or (reading.quick if reading.mode == "act" and reading.quick else None) \
        or vr.ask_or_agent(payload)


def decide(text: str, ctx: dict | None = None, reader: Callable[[str], Reading] | None = None) -> dict:
    t0 = time.perf_counter()
    ctx = dict(ctx or {})
    ctx.setdefault("app_kind", vr.app_kind(ctx.get("app", "")))
    password = bool(ctx.get("password"))
    editable = bool(ctx.get("editable")) and not password
    raw = " ".join((text or "").split())
    base = {"payload": raw, "text": raw, "action": None, "forced": False, "score": 0.0, "edit": ""}
    none = Reading()

    r0 = vr.route(raw, {**ctx, "editable": editable}, classify=None, use_model=False)      # wake phrase / stop / type... / hallucinations
    if r0["kind"] in ("ignore", "stop", "wake"):
        return _out({**base, **{k: r0[k] for k in ("payload", "forced")}}, r0["kind"], r0["kind"], r0["reason"], t0, none)
    if ctx.get("locked"):
        return _out(base, "refuse", "refuse", "screen locked", t0, none, note="Paused: screen is locked")

    low = vr._low(raw).strip(" .")
    m = WRITE_THAT_RE.match(raw)
    if m and not r0["forced"]:
        r0 = {**r0, "kind": "text", "payload": m.group("rest").strip(), "forced": True, "reason": "said 'write that'"}
    if r0["kind"] == "text" and r0["forced"]:                       # "type ..." / "dictate ..." / "write that ..."
        if password:
            return _out(base, "refuse", "refuse", "password box", t0, none, note="Won't type into a password field")
        return _out({**base, "payload": r0["payload"], "forced": True}, "text", "type", r0["reason"], t0, none)
    if r0["kind"] == "command" and r0["forced"]:                    # "Hey Obuntu, ..." / "command ..."
        act = r0["action"]
        reading = none
        if (act or {}).get("type") != "quick":              # the router skipped the model on purpose: ask it once, here
            reading = (reader or s1_reader)(r0["payload"])
            if reading.mode == "act" and reading.quick and not reading.trap:
                act = reading.quick
        return _out({**base, "payload": r0["payload"], "action": act, "forced": True}, "command", _cmd_decision(act),
                    r0["reason"], t0, reading)

    op = edit_phrase(raw)
    if op:
        if editable:
            return _out(base, "edit", "edit", f"editing phrase: {op}", t0, none, edit=op)
        if op != "send":                                            # "new line" with nowhere to put it
            return _out(base, "ignore", "ignore", "no text box for an editing phrase", t0, none, note="No text box focused")

    reading = (reader or s1_reader)(raw) if low else none
    s, why = vr.score_command(raw, ctx)
    base["score"] = round(s, 2)
    words = len(low.split())
    one_clause = not vr._MULTI_RE.search(low)
    short = words <= CLEAR_COMMAND_WORDS and one_clause
    trap = reading.trap or _trap(raw)

    if editable:
        hi = 0.85 if ctx.get("app_kind") == "terminal" else 0.75       # in a terminal "open the log file" is shell talk
        qa = _quick_from_rules(raw.rstrip(".!?")) if short else None
        sure_act = reading.mode == "act" and reading.quick is not None and short and not trap and s >= MIN_STARTS_LIKE_REQUEST \
            and (ctx.get("app_kind") != "terminal" or s >= hi)
        sure_req = reading.route in ("pilot", "answer") and reading.route_p >= VERY_SURE and not trap and short \
            and s >= 0.55                                   # and it opens like an order (a non-weak command verb), not like prose
        if (qa and not trap and ctx.get("app_kind") != "terminal") or sure_act:
            action = qa or reading.quick
            return _out({**base, "payload": raw.rstrip(".")}, "command", "act", f"clear command in a text box ({why})", t0, reading,
                        action=action)
        if s >= hi and short:
            a = _command_action(raw.rstrip("."), reading)
            if not trap or a.get("type") == "ask":          # a question about this computer is still answered
                return _out({**base, "payload": raw.rstrip(".")}, "command", _cmd_decision(a),
                            f"clear command in a text box ({why})", t0, reading, action=a)
        if sure_req:
            a = vr.ask_or_agent(raw.rstrip("."))
            return _out({**base, "payload": raw.rstrip(".")}, "command", _cmd_decision(a), "model is sure it is a request", t0, reading, action=a)
        return _out(base, "text", "type", f"text box focused ({why})", t0, reading)

    # no text box (or a password box): it is a request
    dictation = s <= -0.45 and reading.mode != "act" and not trap   # prose with nowhere to go (the model over-trusts "answer" here)
    if dictation or reading.route == "type" and reading.route_p >= VERY_SURE and s <= 0:
        if password:
            return _out(base, "refuse", "refuse", "password box", t0, reading, note="Won't type into a password field")
        return _out(base, "text", "copy", f"chat with nowhere to type ({why})", t0, reading, typed=False)
    if password and s < MIN_STARTS_LIKE_REQUEST and not (reading.mode == "act" and reading.quick):
        return _out(base, "refuse", "refuse", "password box and not a clear command", t0, reading, note="Won't type into a password field")
    payload = raw.rstrip(".")
    if trap:                                                        # never run alone; the Pilot / assistant gets it with the pre-read
        a = vr.ask_or_agent(payload)
    else:
        a = _command_action(payload, reading)
    return _out({**base, "payload": payload}, "command", _cmd_decision(a), why if not password else f"{why}; password box", t0, reading, action=a)


def _cmd_decision(a: dict | None) -> str:
    t = (a or {}).get("type")
    return {"quick": "act", "ask": "answer"}.get(t, "pilot")


def _trap(text: str) -> str:
    try:
        from ai import cascade
        return cascade.trap_reason(text)
    except Exception:  # noqa: BLE001
        return ""
