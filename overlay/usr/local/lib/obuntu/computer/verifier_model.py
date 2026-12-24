"""Learned Pilot verifier (Experimental): a tiny model on screen-diff features, optional, off when its file is missing.

Two heads, both from the same features (`featurize`): `goal_done` (is the whole goal now true on screen?) and
`step_worked` (did the last step do what the goal needed?). Rules in verifier.py go first; this answers the cases
they leave "unknown" and only with a calibrated probability past a threshold chosen on a dev split of the training
families (never on held-out data). Pure Python inference (a few hundred multiplications, well under 1 ms), no numpy.

    m = load()                         # None when /usr/share/obuntu/models/verifier/verifier-v1.json is missing
    p = m.predict("goal_done", featurize(goal, start_view, cur_view, action, cur_view, result_ok=True))

Views are `verifier.view()` dicts. Training code: tools/training/verifier/. Weights are never in git.
"""
from __future__ import annotations

import json
import math
import os
import re
from pathlib import Path
from typing import Any

MODEL_SCHEMA = "obuntu-verifier-model/1"
MODEL_PATHS = (os.environ.get("OBUNTU_VERIFIER_MODEL", ""), str(Path.home() / ".local/share/obuntu/models/verifier/verifier-v1.json"),
               "/usr/share/obuntu/models/verifier/verifier-v1.json")

# parts of the shell that tick by themselves (clock, CPU, Pilot step counter, alerts): never evidence that a step did something
_VOLATILE = re.compile(r"^(?:performance|processor\b|clock and calendar|security alert|stop computer pilot\b|\d+\s+ai tasks? running)", re.I)
_TOKEN = re.compile(r"[a-z0-9][a-z0-9_.\-]*")
_STOP = frozenset("a an the to of in on at for and or my me i it is this that with from into please can you could would just then "
                  "up out as be do make get put set turn use all some new one its by are was were will your our their".split())
_REMOVE_VERB = re.compile(r"\b(?:close|delete|remove|uninstall|trash|erase|clear|kill|quit|exit|minimi[sz]e|hide)\b", re.I)
_OPEN_VERB = re.compile(r"\b(?:open|launch|start|show|bring up|go to|visit|switch to|find|look up|browse)\b", re.I)


def _stem(t: str) -> str:
    return t[:-1] if len(t) > 3 and t.endswith("s") and not t.endswith("ss") else t


# what people say -> what the window is called (window classes of the apps Obuntu ships or recommends)
_ALIAS = {"browser": "brave chrom firefox zen librewolf epiphany", "terminal": "foot ghostty kitty alacritty konsole",
          "file": "nautilus thunar nemo dolphin pcmanfm", "folder": "nautilus thunar nemo dolphin pcmanfm",
          "archive": "xarchiver file-roller", "zip": "xarchiver file-roller", "picture": "imv loupe eog", "image": "imv loupe eog",
          "photo": "imv loupe eog", "video": "mpv vlc celluloid", "music": "mpv vlc rhythmbox", "player": "mpv vlc",
          "editor": "mousepad gedit kate", "text": "mousepad gedit kate", "calculator": "gnome-calculator qalculate",
          "pdf": "evince zathura okular", "document": "evince zathura okular", "monitor": "btop htop gnome-system-monitor",
          "manager": "", "email": "thunderbird geary", "mail": "thunderbird geary"}


def _tokens(text: str, aliases: bool = False) -> set[str]:
    out: set[str] = set()
    for t in _TOKEN.findall(str(text).lower()):
        t = t.strip(".-_")
        out.add(_stem(t))
        if "-" in t or "_" in t:
            out.update(_stem(x) for x in re.split(r"[-_]", t) if x)
    if aliases:
        for t in list(out):
            for a in _ALIAS.get(t, "").split():
                out.add(a)
    return out - _STOP - {""}


def _items(view: dict[str, Any]) -> dict[str, set[str]]:
    """Normalised item sets of a view: windows 'class title', elements 'role name', field values 'name value'."""
    w, e, v = set(), set(), set()
    for c, t in view.get("windows", []) or []:
        w.add(f"{c} {t}")
    for r, n, val in (tuple(x) for x in view.get("elements", []) or []):
        if _VOLATILE.match(str(n)):
            continue
        e.add(f"{r} {n}")
        if val:
            v.add(f"{n} {val}")
    title = str(view.get("title", ""))
    if title:
        w.add(f"{view.get('class', '')} {title}")
    return {"w": w, "e": e, "v": v}


def _toks(items: set[str]) -> set[str]:
    out: set[str] = set()
    for x in items:
        out |= _tokens(x)
    return out


def _specials(goal: str) -> set[str]:
    """Goal words that name something specific (a file, a name, a number): long words, digits, capitals."""
    out = set()
    for raw in re.findall(r"[A-Za-z0-9][A-Za-z0-9_.\-']*", goal or ""):
        t = _stem(raw.lower().strip(".-_'"))
        if t and t not in _STOP and (len(t) >= 5 or any(ch.isdigit() for ch in t) or (raw[0].isupper() and len(t) >= 3)):
            out.add(t)
    return out


def _delta(goal_t: set[str], spec: set[str], x: dict[str, set[str]], y: dict[str, set[str]], pre: str) -> dict[str, float]:
    f: dict[str, float] = {}
    added = {k: y[k] - x[k] for k in "wev"}
    removed = {k: x[k] - y[k] for k in "wev"}
    at, rt = _toks(set().union(*added.values())), _toks(set().union(*removed.values()))
    xt, yt = _toks(set().union(*x.values())), _toks(set().union(*y.values()))
    n = max(1, len(goal_t))
    ns = max(1, len(spec))
    f[pre + "n_added_w"] = float(len(added["w"]))
    f[pre + "n_removed_w"] = float(len(removed["w"]))
    f[pre + "n_added_e"] = float(min(len(added["e"]), 20))
    f[pre + "n_removed_e"] = float(min(len(removed["e"]), 20))
    f[pre + "n_added_v"] = float(len(added["v"]))
    f[pre + "n_removed_v"] = float(len(removed["v"]))
    f[pre + "changed"] = float(any(added.values()) or any(removed.values()))
    f[pre + "cov_added"] = len(goal_t & at) / n
    f[pre + "cov_removed"] = len(goal_t & rt) / n
    f[pre + "cov_state"] = len(goal_t & yt) / n
    f[pre + "cov_gain"] = (len(goal_t & yt) - len(goal_t & xt)) / n
    f[pre + "spec_added"] = len(spec & at) / ns
    f[pre + "spec_removed"] = len(spec & rt) / ns
    f[pre + "spec_state"] = len(spec & yt) / ns
    f[pre + "spec_gain"] = (len(spec & yt) - len(spec & xt)) / ns
    f[pre + "spec_lost"] = (len(spec & xt) - len(spec & yt)) / ns
    # how much of what appeared is about the goal (a window nobody asked for is not progress)
    items_added = list(added["w"] | added["e"] | added["v"])
    hit = [i for i in items_added if _tokens(i) & goal_t]
    f[pre + "added_relevant"] = len(hit) / max(1, len(items_added)) if items_added else 0.0
    f[pre + "added_best"] = max((len(_tokens(i) & goal_t) / max(1, len(_tokens(i))) for i in items_added), default=0.0)
    return f


def featurize(goal: str, start: dict[str, Any], before: dict[str, Any], action: dict[str, Any] | None, after: dict[str, Any],
              result_ok: bool = True) -> dict[str, float]:
    """One feature dict for (goal, the task's first view, the view before the step, the step, the view after).
    For the goal_done head give before = start-or-previous and after = the current view."""
    action = action or {}
    goal_t, spec = _tokens(goal, aliases=True), _specials(goal)
    s, b, a = _items(start or {}), _items(before or {}), _items(after or {})
    f: dict[str, float] = {}
    f.update(_delta(goal_t, spec, s, a, "g_"))        # whole task so far: start -> now
    f.update(_delta(goal_t, spec, b, a, "s_"))        # this step: before -> after
    act_t = _tokens(" ".join(str(action.get(k) or "") for k in ("cmd", "text", "target", "app", "keys", "type")))
    adds_t = _toks(set().union(*[a[k] - b[k] for k in "wev"]))
    f["act_cov"] = len(act_t & adds_t) / max(1, len(act_t))
    f["act_goal"] = len(act_t & goal_t) / max(1, len(act_t))
    f["act_n"] = float(min(len(act_t), 30))
    f["result_ok"] = float(bool(result_ok))
    f["goal_n"] = float(min(len(goal_t), 20))
    f["spec_n"] = float(min(len(spec), 6))
    f["verb_remove"] = float(bool(_REMOVE_VERB.search(goal or "")))
    f["verb_open"] = float(bool(_OPEN_VERB.search(goal or "")))
    f["remove_x_removed"] = f["verb_remove"] * min(f["g_n_removed_w"] + f["g_n_removed_e"], 5.0)
    f["open_x_added_w"] = f["verb_open"] * min(f["g_n_added_w"], 3.0)
    f["n_windows"] = float(min(len(after.get("windows", []) or []), 10))
    f["n_elements"] = float(min(len(after.get("elements", []) or []), 80) / 10.0)
    f["thin"] = float(len(after.get("elements", []) or []) < 3)
    f["same_as_start"] = float(not f["g_changed"])
    return f


class Head:
    def __init__(self, d: dict[str, Any]):
        self.names = d["features"]
        self.mean, self.std = d["mean"], d["std"]
        self.layers = d["layers"]          # [{"w": [[...out]...in], "b": [...]}...]; relu between, logistic out
        self.platt = d["platt"]            # p = sigmoid(a * logit + b)
        self.threshold = float(d.get("threshold", 0.9))
        self.threshold_no = float(d.get("threshold_no", 1.0 - self.threshold))   # p <= this -> "no"
        self.meta = d.get("meta", {})

    def logit(self, feats: dict[str, float]) -> float:
        x = [(float(feats.get(n, 0.0)) - m) / s for n, m, s in zip(self.names, self.mean, self.std)]
        for li, layer in enumerate(self.layers):
            w, b = layer["w"], layer["b"]
            y = list(b)
            for i, xi in enumerate(x):
                if xi:
                    row = w[i]
                    for j in range(len(y)):
                        y[j] += xi * row[j]
            x = [max(0.0, v) for v in y] if li < len(self.layers) - 1 else y
        return x[0]

    def prob(self, feats: dict[str, float]) -> float:
        z = self.platt[0] * self.logit(feats) + self.platt[1]
        return 1.0 / (1.0 + math.exp(-max(-30.0, min(30.0, z))))


class VerifierModel:
    def __init__(self, d: dict[str, Any]):
        if d.get("schema") != MODEL_SCHEMA:
            raise ValueError("not a verifier model file")
        self.heads = {k: Head(v) for k, v in d["heads"].items()}
        self.version = d.get("version", "")

    def predict(self, head: str, feats: dict[str, float]) -> float:
        return self.heads[head].prob(feats)

    def decide(self, head: str, feats: dict[str, float]) -> tuple[str, float]:
        """('yes'|'no'|'unknown', p): yes when p >= threshold, no when p <= threshold_no, else unknown."""
        h = self.heads[head]
        p = h.prob(feats)
        return ("yes" if p >= h.threshold else "no" if p <= h.threshold_no else "unknown"), p


_CACHE: dict[str, Any] = {}


def load(path: str | None = None) -> VerifierModel | None:
    """The model, or None when no file exists / it is unreadable (the rules then work alone)."""
    for p in ([path] if path else MODEL_PATHS):
        if not p or not os.path.isfile(p):
            continue
        key = f"{p}:{os.path.getmtime(p)}"
        if key not in _CACHE:
            try:
                _CACHE[key] = VerifierModel(json.loads(Path(p).read_text()))
            except Exception:
                _CACHE[key] = None
        if _CACHE[key] is not None:
            return _CACHE[key]
    return None
