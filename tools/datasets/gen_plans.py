#!/usr/bin/env python3
"""gen_plans: training data for Obuntu's on-device planner model (S2). CPU only, no LLM, no personal data.

    python3 tools/datasets/gen_plans.py --out DIR [--seed 7] [--n 20000]

The Pilot planner (overlay/usr/local/lib/obuntu/computer/planner.py) turns a loosely worded goal
("message John on Teams that the demo moved and order me a nice top, then post about it") into
typed steps:

    {"steps": [{"kind": "command" | "compose" | "gui" | "lookup" | "ask",
                "app": str, "instruction": str, "output": str, "sensitive": bool}, ...]}

Today a cloud AI writes those plans. S2 is a small local model fine-tuned to write them, so long
tasks also work offline and without spending AI usage. This script builds the supervised data:
each goal is 1-4 everyday sub-requests joined the way people talk, and the target plan follows the
planner's rules exactly:

- fill in steps people leave out (no "open Teams" needed);
- long or careful text is written in a compose step first and pasted with {{name}};
- a look-up whose result is used later ("... then send what you find to Sam") feeds {{name}};
- ask only for real choices (which item / size, which social network) and never for things the
  plan can work out;
- buying, sending, posting, sharing, deleting and inviting are "sensitive".

Writes plans.jsonl (chat format: system / user / assistant), plans_stats.json, and splits
train / dev / test by template family so test goals use combinations not seen in training.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import pathlib
import random
import re
import sys
from typing import Any, Callable

ROOT = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "overlay/usr/local/lib/obuntu"))
from computer import planner as PL  # noqa: E402  (the real prompt and schema: data and runtime never drift)

NAMES = ["Sam", "Alex", "Priya", "Tom", "Maria", "Chen", "Fatima", "Jake", "Olivia", "Ben", "Aisha", "Lucas",
         "Emma", "Noah", "Zara", "Leo", "Grace", "Omar", "Hannah", "Ravi", "my manager", "the team", "mum", "dad"]
CHAT_APPS = {"teams": "Microsoft Teams", "slack": "Slack", "discord": "Discord", "signal": "Signal",
             "telegram": "Telegram", "whatsapp": "WhatsApp"}
SHORT_MSGS = ["I'm running ten minutes late", "thanks for today", "can we move our call to 3",
              "I'm stuck in traffic, be there by half five", "cheers for sorting that", "fancy a brew at 11?",
              "can we push it to next fortnight", "I'll pop round after work",
              "the build is green", "I'll send the report tomorrow", "happy birthday", "on my way",
              "lunch at 1?", "I've pushed the fix"]
LONG_MSGS = ["the release moves to Friday because QA found a crash in the installer and we want a full retest",
             "I can't make the meeting tomorrow, could you cover the budget part and send me the notes after",
             "the client liked the demo but wants the dashboard in dark mode and a CSV export before signing",
             "something nice to say thank you for covering my shift last weekend",
             "an apology that the invoice was late, with a note that it is paid now",
             "that we need to decide on the venue by Thursday and list the two options we found",
             "a short explanation of why the server was down this morning and that it is fixed"]
LOOKUPS = ["the weather in Manchester tomorrow", "when the bin collection is this week",
           "the next train from Leeds to York", "what time the chippy closes", "the price of a TV licence", "the opening hours of the nearest post office",
           "the Hyprland 0.54 changelog", "how to reset a router to factory settings",
           "the price of a Raspberry Pi 5", "who won the match last night", "train times from Leeds to York",
           "the best rated budget headphones", "a recipe for vegan lasagne", "the exchange rate from pounds to euros",
           "the release date of Ubuntu 27.04", "how long to boil an egg"]
SHOPS = ["amazon", "the shop I usually use", "zalando", "asos", "ebay", "argos", "the website"]
ITEMS = [("a nice top", True), ("a phone case", False), ("some running shoes", True), ("a USB-C charger", False),
         ("a new jumper", True), ("some trainers", True), ("a pair of trousers", True), ("a kettle", False),
         ("a birthday present for my sister", False), ("a black hoodie", True), ("printer ink", False),
         ("a desk lamp", False), ("a summer dress", True), ("some socks", True)]
NETWORKS = ["Mastodon", "LinkedIn", "Bluesky", "X", "Facebook", "Instagram"]
POSTS = ["I love it", "my new setup is finally done", "we shipped the new release today",
         "it's a lovely day out", "how happy I am with my new top", "thanks to everyone who came to the meetup"]
COMMANDS = [("turn the volume down", "turn the volume down"), ("mute the sound", "mute"),
            ("switch to dark mode", "switch to dark mode"), ("turn the brightness up", "turn the brightness up"),
            ("go to workspace 2", "go to workspace 2"), ("turn on do not disturb", "turn on do not disturb"),
            ("lock the screen", "lock the screen"), ("take a screenshot", "take a screenshot")]
FILES = [("move the newest pdf in Downloads to Documents", "Move the newest PDF in Downloads to Documents", False),
         ("delete the screenshots on my desktop", "Delete the screenshots on the Desktop", True),
         ("make a folder called Taxes 2026 in Documents", "Create a folder named \"Taxes 2026\" in Documents", False),
         ("zip up the photos folder", "Compress the Pictures/photos folder into a zip", False)]
CAL = [("book a meeting with {n} tomorrow at 3", "Create a meeting with {n} tomorrow at 15:00 and send the invite"),
       ("set up a call with {n} on Friday morning", "Create a call with {n} on Friday at 10:00 and send the invite")]
PREFIX = ["", "", "", "please ", "can you ", "could you ", "hey, ", "i need you to ", "go and ",
          # British English
          "would you mind ", "could you be a love and ", "can you just ", "right, ", "go on then, "]
JOIN = [" and ", ", then ", " then ", " and then ", ". After that ", ", and ", ". Also ", " and also ", "; ",
        ", and once that's done ", ", oh and "]


class Ctx:
    def __init__(self, rng: random.Random):
        self.rng = rng
        self.used: dict[str, int] = {}
        self.last_output = ""

    def name(self, base: str) -> str:
        self.used[base] = self.used.get(base, 0) + 1
        return base if self.used[base] == 1 else f"{base}{self.used[base]}"


def step(kind: str, instruction: str, *, app: str = "", output: str = "", sensitive: bool = False) -> dict[str, Any]:
    return {"kind": kind, "app": app, "instruction": instruction, "output": output, "sensitive": sensitive}


# --------------------------------------------------------------- sub-requests (text, steps, family)

def sub_message(c: Ctx, uses: str = "") -> tuple[str, list[dict], str]:
    key = c.rng.choice(list(CHAT_APPS))
    app, who = CHAT_APPS[key], c.rng.choice(NAMES)
    verb = c.rng.choice(["message", "send a message to", "tell", "text", "ping", "drop a note to"])
    where = c.rng.choice([f" on {key}", f" in {key}", f" on {app}", f" over {key}"])
    if uses:
        text = f"{verb} {who}{where} " + c.rng.choice(["with what you find", "with the result", "and tell them what you found", "the answer"])
        return text, [step("gui", f"Open the chat with {who} and send {{{{{uses}}}}}", app=app, sensitive=True)], "message+use"
    if c.rng.random() < 0.45:
        m = c.rng.choice(SHORT_MSGS)
        joiner = c.rng.choice([" saying ", " that ", ": "])
        return f"{verb} {who}{where}{joiner}{m}", [step("gui", f"Open the chat with {who} and send \"{m}\"", app=app, sensitive=True)], "message-short"
    m = c.rng.choice(LONG_MSGS)
    out = c.name("draft")
    joiner = c.rng.choice([" saying ", " that ", " about ", " and explain "])
    return (f"{verb} {who}{where}{joiner}{m}",
            [step("compose", f"A clear, friendly message to {who}: {m}.", output=out),
             step("gui", f"Open the chat with {who} and send {{{{{out}}}}}", app=app, sensitive=True)], "message-long")


def sub_email(c: Ctx, uses: str = "") -> tuple[str, list[dict], str]:
    who = c.rng.choice(NAMES)
    if uses:
        return (f"email {who} " + c.rng.choice(["the result", "what you found", "the details"]),
                [step("gui", f"Write an email to {who} with {{{{{uses}}}}} and send it", app="Thunderbird", sensitive=True)], "email+use")
    m = c.rng.choice(LONG_MSGS)
    out = c.name("email")
    attach = c.rng.random() < 0.3
    text = f"email {who} " + c.rng.choice(["about ", "saying ", "to say "]) + m + (" and attach the newest pdf from downloads" if attach else "")
    instr = f"Write an email to {who} with {{{{{out}}}}}" + (", attach the newest PDF from Downloads," if attach else "") + " and send it"
    return text, [step("compose", f"An email to {who}: {m}. Include a subject line.", output=out),
                  step("gui", instr, app="Thunderbird", sensitive=True)], "email"


def sub_lookup(c: Ctx, feeds: bool = False) -> tuple[str, list[dict], str]:
    q = c.rng.choice(LOOKUPS)
    out = c.name("answer")
    c.last_output = out
    verb = c.rng.choice(["look up", "find out", "check", "search for", "go to a website and look up", "google", "find"])
    return f"{verb} {q}", [step("lookup", f"Look up {q} and report the answer", app="browser", output=out)], "lookup"


def sub_shop(c: Ctx) -> tuple[str, list[dict], str]:
    item, sized = c.rng.choice(ITEMS)
    shop = c.rng.choice(SHOPS)
    size = c.rng.choice(["", "", " in medium", " size 10", " in large"]) if sized else ""
    verb = c.rng.choice(["order me", "buy me", "get me", "find and order", "go to {s} and order me", "pick me up"])
    where = "" if "{s}" in verb else c.rng.choice([f" from {shop}", f" on {shop}", ""])
    text = verb.replace("{s}", shop) + f" {item}{size}{where}"
    site = shop if shop not in ("the shop I usually use", "the website") else "the usual shop"
    opts, choice = c.name("options"), c.name("choice")
    q = "Which of these do you want" + ("" if (size or not sized) else ", and in what size") + "? {{" + opts + "}}"
    return text, [step("lookup", f"On {site}, search for {item}{size} and list the three best-rated options with prices",
                       app="browser", output=opts),
                  step("ask", q, output=choice),
                  step("gui", f"On {site}, add {{{{{choice}}}}} to the basket and go through checkout", app="browser", sensitive=True)], "shop"


def sub_post(c: Ctx) -> tuple[str, list[dict], str]:
    msg = c.rng.choice(POSTS)
    named = c.rng.random() < 0.5
    net = c.rng.choice(NETWORKS)
    where = f" on {net}" if named else c.rng.choice([" on social media", " online", " on my socials"])
    text = c.rng.choice(["post", "put up a post", "share a post", "tweet" if net == "X" and named else "post"]) + where + c.rng.choice([" saying ", " that ", " about "]) + msg
    out = c.name("post")
    steps = []
    if not named:
        nv = c.name("network")
        steps.append(step("ask", "Which social network should I post on?", output=nv))
        app = "{{" + nv + "}}"
    else:
        app = net
    steps.append(step("compose", f"A short, upbeat social media post: {msg}.", output=out))
    steps.append(step("gui", f"In {app}, create a new post with {{{{{out}}}}} and publish it", app="" if not named else net, sensitive=True))
    return text, steps, "post"


def sub_command(c: Ctx) -> tuple[str, list[dict], str]:
    said, instr = c.rng.choice(COMMANDS)
    return said, [step("command", instr)], "command"


def sub_files(c: Ctx) -> tuple[str, list[dict], str]:
    said, instr, sens = c.rng.choice(FILES)
    return said, [step("gui", instr, app="Files", sensitive=sens)], "files"


def sub_calendar(c: Ctx) -> tuple[str, list[dict], str]:
    said, instr = c.rng.choice(CAL)
    n = c.rng.choice(NAMES[:20])
    return said.format(n=n), [step("gui", instr.format(n=n), app="Calendar", sensitive=True)], "calendar"


PLAIN: list[Callable[[Ctx], tuple[str, list[dict], str]]] = [sub_message, sub_email, sub_lookup, sub_shop, sub_post,
                                                              sub_command, sub_files, sub_calendar]
WEIGHTS = [5, 2, 4, 3, 3, 2, 1, 1]


def make_goal(rng: random.Random) -> tuple[str, list[dict], str]:
    c = Ctx(rng)
    k = rng.choices([1, 2, 3, 4], weights=[1, 4, 4, 2])[0]
    parts, steps, fams = [], [], []
    i = 0
    while i < k:
        # a look-up whose answer is sent on ("... and send what you find to Sam")
        if i + 1 < k and rng.random() < 0.2:
            t1, s1, _ = sub_lookup(c)
            t2, s2, f2 = (sub_message if rng.random() < 0.7 else sub_email)(c, uses=c.last_output)
            parts += [t1, t2]
            steps += s1 + s2
            fams.append("lookup>" + f2)
            i += 2
            continue
        fn = rng.choices(PLAIN, weights=WEIGHTS)[0]
        t, s, f = fn(c)
        parts.append(t)
        steps += s
        fams.append(f)
        i += 1
    text = parts[0]
    for p in parts[1:]:
        text += rng.choice(JOIN) + p
    text = rng.choice(PREFIX) + text
    if rng.random() < 0.15:               # dictated: no punctuation
        text = re.sub(r"[,.;:]", "", text)
    if rng.random() < 0.3:
        text = text[0].upper() + text[1:]
    return text, steps, "+".join(sorted(set(fams)))


def to_row(goal: str, steps: list[dict]) -> dict[str, Any]:
    return {"messages": [{"role": "system", "content": PL.SYSTEM_PROMPT},
                         {"role": "user", "content": f"Goal: {goal}"},
                         {"role": "assistant", "content": json.dumps({"steps": steps}, ensure_ascii=False)}],
            "goal": goal}


def split_of(family: str) -> str:
    h = int(hashlib.sha256(family.encode()).hexdigest(), 16) % 100
    return "test" if h < 8 else ("dev" if h < 14 else "train")


def generate(out: pathlib.Path, *, seed: int = 7, n: int = 20000) -> dict[str, Any]:
    rng = random.Random(seed)
    out.mkdir(parents=True, exist_ok=True)
    seen: set[str] = set()
    counts: dict[str, int] = {"train": 0, "dev": 0, "test": 0}
    kinds: dict[str, int] = {}
    files = {s: (out / f"plans_{s}.jsonl").open("w") for s in counts}
    try:
        tries = 0
        while sum(counts.values()) < n and tries < n * 5:
            tries += 1
            goal, steps, fam = make_goal(rng)
            if goal.lower() in seen or not steps or len(steps) > PL.MAX_STEPS:
                continue
            seen.add(goal.lower())
            assert PL._clean_steps({"steps": steps}) == steps, steps   # the runtime accepts it unchanged
            sp = split_of(fam)
            row = to_row(goal, steps)
            row["family"] = fam
            files[sp].write(json.dumps(row, ensure_ascii=False) + "\n")
            counts[sp] += 1
            for s in steps:
                kinds[s["kind"]] = kinds.get(s["kind"], 0) + 1
    finally:
        for f in files.values():
            f.close()
    stats = {"rows": counts, "step_kinds": kinds, "seed": seed}
    (out / "plans_stats.json").write_text(json.dumps(stats, indent=2))
    return stats


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", required=True, type=pathlib.Path)
    ap.add_argument("--seed", type=int, default=7)
    ap.add_argument("--n", type=int, default=20000)
    a = ap.parse_args(argv)
    print(json.dumps(generate(a.out, seed=a.seed, n=a.n)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
