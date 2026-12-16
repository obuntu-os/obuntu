"""Obuntu Voice offline tests (`obuntu-voice self-test`).

- Router table: utterances x context -> expected kind (text / command / wake / stop / ignore),
  scored with the rules only (no model), so the number is what you get with no
  Assistant model installed. Ambiguous ones would additionally go to the model.
- VAD + wake-phrase gate on synthetic audio (no microphone).
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import math
import random

if not __package__:  # run as a file: import voice.* from lib/obuntu, not from this folder
    import pathlib
    import sys
    sys.path[0] = str(pathlib.Path(__file__).resolve().parents[1])
from voice import router as vr  # noqa: E402

E = {"editable": True, "app": "org.gnome.texteditor"}   # a text box is focused
N = {"editable": False, "app": "firefox"}                # nothing typeable focused
T = {"editable": True, "app": "foot"}                    # terminal
C = {"editable": True, "app": "discord"}                 # chat box
W = {"editable": False, "app": "", "wake_required": True}  # hands-free listening

# (utterance, context, expected kind, expected action type or None)
CASES = [
    # --- clear computer requests, even with a text box focused
    ("Open Firefox.", E, "command", "quick"),
    ("open firefox", N, "command", "quick"),
    ("Launch Spotify", E, "command", "quick"),
    ("Turn on dark mode.", E, "command", "quick"),
    ("Switch to light mode", N, "command", "quick"),
    ("Close this window.", E, "command", "quick"),
    ("Close Discord", C, "command", "quick"),
    ("Search the web for cheap flights to Lisbon.", E, "command", "quick"),
    ("Google how to bake sourdough", N, "command", "quick"),
    ("What's using my CPU?", E, "command", "ask"),
    ("How much battery do I have left?", N, "command", "ask"),
    ("Volume up", E, "command", "quick"),
    ("Mute", N, "command", "quick"),
    ("Set the volume to 40 percent", E, "command", "quick"),
    ("Turn off Bluetooth.", E, "command", "quick"),
    ("Turn the wifi on", N, "command", "quick"),
    ("Lock the screen", E, "command", "quick"),
    ("Take a screenshot", N, "command", "quick"),
    ("Go to workspace three", E, "command", "quick"),
    ("Go to github.com", N, "command", "quick"),
    ("Please open the file manager", E, "command", "quick"),
    ("Can you turn on the night light?", E, "command", "quick"),
    ("Maximize this window", E, "command", "quick"),
    ("What time is it?", N, "command", "ask"),
    ("Install VLC", N, "command", "agent"),
    ("Move this window to workspace 2", E, "command", "agent"),
    ("Show me my downloads folder", N, "command", None),
    ("Increase the brightness", E, "command", "quick"),
    ("Explain what zram does", N, "command", "ask"),
    ("Find the PDF I downloaded yesterday", N, "command", "agent"),
    # --- wake phrase forces a command; "type" forces text
    ("Hey Obuntu, what's the weather like today?", E, "command", "ask"),
    ("Obuntu open the terminal", E, "command", "quick"),
    ("Hey Ubuntu, close this window", E, "command", "quick"),
    ("Computer, mute", E, "command", "quick"),
    ("Hey Obuntu, type see you at five", N, "text", None),
    ("Type open Firefox", E, "text", None),
    ("Dictate turn on dark mode", N, "text", None),
    ("Hey Obuntu.", N, "wake", None),
    ("Cancel", E, "stop", None),
    # --- dictation into a focused text box
    ("I'll be about ten minutes late to the meeting.", E, "text", None),
    ("Thanks for sending the report, I'll review it tonight.", C, "text", None),
    ("Dear Sarah, I hope you're well.", E, "text", None),
    ("The quick brown fox jumps over the lazy dog.", E, "text", None),
    ("So I was thinking we could move the launch to next Thursday if everyone agrees.", E, "text", None),
    ("Can you send me the slides from yesterday?", C, "text", None),
    ("Let's grab lunch at noon.", C, "text", None),
    ("git status", T, "text", None),
    ("Make sure the tests pass before merging.", E, "text", None),
    ("Sounds good to me.", C, "text", None),
    ("Yes, that works.", C, "text", None),
    ("We should open a ticket for the login bug.", E, "text", None),
    ("Remember to buy milk, eggs and bread.", E, "text", None),
    ("Hi team, quick update on the migration. Everything is on track.", E, "text", None),
    ("Our computer science class starts at nine.", E, "text", None),
    ("Computer science is hard", E, "text", None),
    ("What do you think about the new design?", C, "text", None),
    ("Send it by Friday", C, "text", None),
    # --- hands-free (always-on): only addressed speech counts
    ("I'll call you back later", W, "ignore", None),
    ("Open Firefox", W, "ignore", None),
    ("Hey Obuntu, open Firefox", W, "command", "quick"),
    ("Thank you.", N, "ignore", None),
]


def run_router_table(classify=None, verbose: bool = False) -> dict:
    ok = 0
    fails = []
    for utt, ctx, want, want_action in CASES:
        r = vr.route(utt, ctx, classify=classify)
        good = r["kind"] == want and (want_action is None or (r.get("action") or {}).get("type") == want_action)
        if good:
            ok += 1
        else:
            fails.append({"utterance": utt, "context": ctx.get("app") + (" (text box)" if ctx.get("editable") else ""),
                          "want": want + (f"/{want_action}" if want_action else ""),
                          "got": r["kind"] + (f"/{(r.get('action') or {}).get('type')}" if r.get("action") else ""),
                          "reason": r["reason"], "score": r["score"]})
        if verbose:
            print(f"{'ok ' if good else 'BAD'} {want:8} {r['kind']:8} {r['score']:+.2f} {utt!r}  [{r['reason']}]")
    return {"total": len(CASES), "correct": ok, "accuracy": round(ok / len(CASES), 3), "failures": fails}


# ---------------------------------------------------------------- audio tests
def synth_tone_speech(seconds: float, rate: int = 16000, amp: float = 6000.0) -> bytes:
    """Speech-like signal: voiced harmonics with syllable-rate amplitude modulation."""
    import array
    out = array.array("h")
    n = int(seconds * rate)
    f0 = 130.0
    for i in range(n):
        t = i / rate
        env = 0.55 + 0.45 * math.sin(2 * math.pi * 4.0 * t)
        v = sum(math.sin(2 * math.pi * f0 * k * t) / k for k in range(1, 6))
        out.append(int(max(-32767, min(32767, amp * env * v / 2.3))))
    return out.tobytes()


def synth_noise(seconds: float, rate: int = 16000, amp: float = 120.0, seed: int = 1) -> bytes:
    import array
    rnd = random.Random(seed)
    return array.array("h", (int(rnd.gauss(0, amp)) for _ in range(int(seconds * rate)))).tobytes()


def run_vad_tests() -> list[str]:
    from voice.listen import EnergyVAD, CHUNK_BYTES
    problems = []
    # 3 s room noise, 1.5 s "speech", 2 s noise, 0.15 s click, 2 s noise
    audio = synth_noise(3) + synth_tone_speech(1.5) + synth_noise(2, seed=2) + synth_tone_speech(0.15) + synth_noise(2, seed=3)
    vad = EnergyVAD()
    segs = []
    for i in range(0, len(audio), CHUNK_BYTES):
        seg = vad.feed(audio[i:i + CHUNK_BYTES])
        if seg is not None:
            segs.append(len(seg) / 32000)
    if len(segs) != 1:
        problems.append(f"VAD: expected 1 speech segment (click ignored), got {len(segs)}: {segs}")
    elif not (1.3 <= segs[0] <= 2.8):
        problems.append(f"VAD: segment length {segs[0]:.2f}s not ~1.5s (+pre/post roll)")
    # Pure noise never triggers whisper
    vad2 = EnergyVAD()
    quiet = synth_noise(20, amp=200, seed=9)
    hits = sum(1 for i in range(0, len(quiet), CHUNK_BYTES) if vad2.feed(quiet[i:i + CHUNK_BYTES]) is not None)
    if hits:
        problems.append(f"VAD: {hits} segment(s) from pure noise")
    # Wake phrase gate (text level)
    for utt, want in [("Hey Obuntu, open Firefox", True), ("Oh bunto, mute", True), ("a buntu what time is it", True),
                      ("Hey Ubuntu", True), ("Computer, lock the screen", True), ("I love Ubuntu as a distro", False),
                      ("computer science homework", False), ("open firefox", False)]:
        got = vr.strip_wake(utt)[0]
        if got != want:
            problems.append(f"wake: {utt!r} -> {got}, want {want}")
    return problems


# Held-out cases, written after the rules were tuned on CASES and never tuned
# against: their score is the honest estimate of rule-only accuracy.
HELDOUT = [
    ("Open the calculator", E, "command", None),
    ("Start Steam", N, "command", None),
    ("Quit Spotify", E, "command", None),
    ("Turn the volume down", C, "command", None),
    ("Make the screen brighter", N, "command", None),
    ("Switch to workspace 4", E, "command", None),
    ("Open YouTube", E, "command", None),
    ("Go to bbc.co.uk", N, "command", None),
    ("How much disk space do I have?", E, "command", None),
    ("Is my wifi connected?", N, "command", None),
    ("Close all the windows on this workspace", E, "command", None),
    ("Enable do not disturb", E, "command", None),
    ("Look up the weather in London", N, "command", None),
    ("Shut down the computer", N, "command", None),
    ("Pause the music", E, "command", None),
    ("Who won the World Cup in 2022?", N, "command", None),
    ("Obuntu, what's on my calendar today?", C, "command", None),
    ("Hey Obuntu, write down buy more coffee", E, "text", None),
    ("I just pushed the fix, can you take a look?", C, "text", None),
    ("Meeting moved to 3pm, sorry for the short notice.", C, "text", None),
    ("Happy birthday! Hope you have a great day.", C, "text", None),
    ("The server keeps crashing whenever we deploy on Fridays.", E, "text", None),
    ("Could you review my pull request when you get a chance?", C, "text", None),
    ("Please find attached the invoice for November.", E, "text", None),
    ("Note to self: renew the domain before January.", E, "text", None),
    ("echo hello world", T, "text", None),
    ("Open the pod bay doors, said the astronaut, but the computer refused.", E, "text", None),
    ("Turn left at the second roundabout and the office is on your right.", C, "text", None),
    ("What time works for you tomorrow?", C, "text", None),
    ("Set up a call with the design team next week.", E, "text", None),
    ("Close the door when you leave.", C, "text", None),
    ("Mute the microphone", N, "command", None),
]


def run_heldout(classify=None) -> dict:
    global CASES
    saved = CASES
    try:
        CASES = HELDOUT
        return run_router_table(classify=classify)
    finally:
        CASES = saved


def run_power_tests() -> list[str]:
    """Hands-free pauses on battery per voice.json "on_battery" (simulated power states)."""
    from voice import engine as ve
    saved = (ve.on_ac_power, ve.battery_percent, ve.power_saver, ve.setting)
    problems = []
    try:
        for mode, ac, pct, saver, want in [
            ("pause-low", True, 10, False, ""), ("pause-low", False, 80, False, ""),
            ("pause-low", False, 20, False, "battery saver"), ("pause-low", False, 80, True, "battery saver"),
            ("pause", False, 95, False, "on battery"), ("run", False, 5, True, ""),
        ]:
            ve.on_ac_power = lambda ac=ac: ac
            ve.battery_percent = lambda pct=pct: pct
            ve.power_saver = lambda saver=saver: saver
            ve.setting = lambda k, mode=mode: mode if k == "on_battery" else ve.DEFAULTS.get(k)
            got = ve.always_on_pause_reason()
            if got != want:
                problems.append(f"power: {mode} ac={ac} {pct}% saver={saver} -> {got!r}, want {want!r}")
    finally:
        ve.on_ac_power, ve.battery_percent, ve.power_saver, ve.setting = saved
    return problems


def run_store_tests() -> list[str]:
    """Settings / dictionary / history in a throwaway folder (never touches the real files)."""
    import pathlib
    import tempfile
    import time as _t
    from voice import store as vs
    problems = []
    saved = (vs.CONFIG, vs.LEGACY_VOCAB, vs.DATA, vs.HISTORY)
    with tempfile.TemporaryDirectory() as d:
        root = pathlib.Path(d)
        vs.CONFIG, vs.LEGACY_VOCAB = root / "voice.json", root / "dictation-vocab.txt"
        vs.DATA = root / "data"
        vs.HISTORY = vs.DATA / "history.jsonl"
        try:
            vs.CONFIG.write_text('{"dictation": "m", "cleanup": "c"}')
            vs.update(language=vs.parse_value("language", "fr"))
            if vs.load().get("dictation") != "m" or vs.get("language") != "fr":
                problems.append("store: update lost a key")
            for k, v in (("language", "fr; rm"), ("history_days", "-1"), ("cleanup_preset", "nope"), ("nokey", "1")):
                try:
                    vs.parse_value(k, v)
                    problems.append(f"store: accepted {k}={v}")
                except (KeyError, ValueError):
                    pass
            vs.dictionary_add(["Hyprland", "hyprland", "Obuntu"])
            if vs.dictionary() != ["Hyprland", "Obuntu"]:
                problems.append(f"store: dictionary {vs.dictionary()}")
            vs.dictionary_remove(["obuntu"])
            a = vs.history_add({"kind": "text", "raw": "um hi", "text": "Hi"})
            vs.history_add({"kind": "command", "raw": "open x", "text": "open x"})
            e = vs._read()
            e[0]["ts"] = _t.time() - 40 * 86400
            vs._write(e)
            if [x["kind"] for x in vs.history()] != ["command"]:
                problems.append("store: retention didn't drop a 40-day-old entry")
            if vs.history(search="open")[0]["text"] != "open x" or vs.history(search="zzz"):
                problems.append("store: search")
            vs.update(history=False)
            if vs.history_add({"kind": "text", "text": "secret"}) is not None:
                problems.append("store: history off still saved")
            if (vs.HISTORY.stat().st_mode & 0o077) != 0:
                problems.append("store: history file readable by others")
            _ = a
        finally:
            vs.CONFIG, vs.LEGACY_VOCAB, vs.DATA, vs.HISTORY = saved
    return problems
