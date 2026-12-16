"""Obuntu Gym checkers: deterministic success tests that read the guest's REAL state.

Every checker gets a check spec (a dict from a task's "check") and a runner callable
`run(cmd: str) -> (rc, stdout)` that executes a shell command in the guest's desktop session
(see gym.py: over SSH into the throwaway VM; a fake in the tests). Checkers never look at what
the agent *said*: only files, settings, Hyprland's window list and the mock web apps' state.

Each returns {"passed": bool, "score": 0..1 (partial credit), "detail": str}.

Checkers (spec "type"):
  file_exists      path, [kind: file|dir]
  file_absent      path
  file_contains    path, regex, [ignore_case]
  json_key_equals  path | cmd, key ("a.b.0.c"), value | one_of: [...]
  command_output   cmd, [regex], [negate], [rc]         (regex is searched in stdout)
  hypr_client      [class], [title] (regexes), [workspace (id or name)], [fullscreen], [floating],
                   [count] (exact number of matching windows; 0 = "closed")
  hypr_bind        mods: [SUPER, ALT, ...], key, [dispatcher], [arg] (regex), present: true|false
  zip_contains     glob (e.g. "~/Documents/*.zip"), members: [names]
  mock_state       app, path ("orders[*].items[*]"), [where], [min_count|max_count], [partial: [...]]
  all_of / any_of  checks: [...]   (all_of children may set "guard": true, see below)
  not              check: {...}

Partial credit: all_of averages its non-guard children's scores (optionally weighted with
"weight"); a failing guard child (e.g. "the other files are still there", "no message went to
the wrong person") zeroes the whole score. any_of takes the best child. mock_state can list
"partial" predicates worth less than 1 (e.g. the item is in the basket but no order was placed).

Paths: "~/" means the guest user's home ("$HOME/..." in the shell); everything else is quoted.
"""
from __future__ import annotations

import json
import re
import shlex
from typing import Any, Callable

Runner = Callable[[str], "tuple[int, str]"]
MOCK_URL = "http://127.0.0.1:8765"

# Hyprland modmask bits (hyprctl binds -j "modmask")
MODBITS = {"SHIFT": 1, "CAPS": 2, "CTRL": 4, "CONTROL": 4, "ALT": 8, "MOD2": 16, "MOD3": 32,
           "SUPER": 64, "WIN": 64, "LOGO": 64, "MOD4": 64, "MOD5": 128}


def result(passed: bool, score: float, detail: str) -> dict[str, Any]:
    return {"passed": bool(passed), "score": round(max(0.0, min(1.0, float(score))), 4), "detail": detail[:500]}


def qpath(path: str) -> str:
    """Shell-quote a guest path, keeping a leading ~/ as $HOME."""
    if path == "~":
        return '"$HOME"'
    if path.startswith("~/"):
        return '"$HOME"/' + shlex.quote(path[2:])
    return shlex.quote(path)


def _get_key(data: Any, key: str) -> tuple[bool, Any]:
    cur = data
    for part in [p for p in key.split(".") if p != ""]:
        if isinstance(cur, dict) and part in cur:
            cur = cur[part]
        elif isinstance(cur, list) and re.fullmatch(r"-?\d+", part) and -len(cur) <= int(part) < len(cur):
            cur = cur[int(part)]
        else:
            return False, None
    return True, cur


def _parse_json(text: str) -> Any:
    try:
        return json.loads(text)
    except (json.JSONDecodeError, TypeError):
        return None


# ------------------------------------------------------------------------------------------ file checks
def file_exists(spec: dict, run: Runner) -> dict:
    flag = {"dir": "-d", "file": "-f"}.get(spec.get("kind", ""), "-e")
    rc, _ = run(f"test {flag} {qpath(spec['path'])}")
    return result(rc == 0, 1.0 if rc == 0 else 0.0, f"{spec['path']} {'exists' if rc == 0 else 'missing'}")


def file_absent(spec: dict, run: Runner) -> dict:
    rc, _ = run(f"test -e {qpath(spec['path'])} || test -L {qpath(spec['path'])}")
    gone = rc != 0
    return result(gone, 1.0 if gone else 0.0, f"{spec['path']} {'absent' if gone else 'still there'}")


def file_contains(spec: dict, run: Runner) -> dict:
    rc, out = run(f"test -f {qpath(spec['path'])} && head -c 1048576 {qpath(spec['path'])}")
    if rc != 0:
        return result(False, 0.0, f"{spec['path']} missing")
    flags = re.I if spec.get("ignore_case") else 0
    ok = re.search(spec["regex"], out, flags | re.M) is not None
    return result(ok, 1.0 if ok else 0.0, f"{spec['path']} {'matches' if ok else 'does not match'} /{spec['regex']}/")


def json_key_equals(spec: dict, run: Runner) -> dict:
    src = spec.get("path") or spec.get("cmd")
    cmd = f"cat {qpath(spec['path'])}" if spec.get("path") else spec["cmd"]
    rc, out = run(cmd)
    data = _parse_json(out) if rc == 0 else None
    if data is None:
        return result(False, 0.0, f"{src}: no JSON (rc={rc})")
    found, val = _get_key(data, spec["key"])
    want = spec["one_of"] if "one_of" in spec else [spec.get("value")]
    ok = found and val in want
    return result(ok, 1.0 if ok else 0.0, f"{src}: {spec['key']} = {json.dumps(val) if found else '(missing)'}"
                  f", want {json.dumps(want if len(want) > 1 else want[0])}")


def command_output(spec: dict, run: Runner) -> dict:
    rc, out = run(spec["cmd"])
    ok = True
    why = []
    if "rc" in spec:
        ok = ok and rc == spec["rc"]
        why.append(f"rc={rc} (want {spec['rc']})")
    if "regex" in spec:
        hit = re.search(spec["regex"], out, re.M | (re.I if spec.get("ignore_case") else 0)) is not None
        if spec.get("negate"):
            hit = not hit
        ok = ok and hit
        why.append(f"{'no ' if spec.get('negate') else ''}match /{spec['regex']}/: {hit}")
    return result(ok, 1.0 if ok else 0.0, f"`{spec['cmd'][:80]}`: " + ", ".join(why) + f"; out={out.strip()[:120]!r}")


# ------------------------------------------------------------------------------------------ Hyprland
def _client_matches(c: dict, spec: dict) -> bool:
    if "class" in spec and not re.search(spec["class"], str(c.get("class", "")) + "\n" + str(c.get("initialClass", ""))):
        return False
    if "title" in spec and not re.search(spec["title"], str(c.get("title", ""))):
        return False
    return True


def _ws_ok(c: dict, want: Any) -> bool:
    ws = c.get("workspace") or {}
    if isinstance(want, int):
        return ws.get("id") == want
    return str(ws.get("name")) == str(want)


def hypr_client(spec: dict, run: Runner) -> dict:
    rc, out = run("hyprctl -j clients")
    clients = _parse_json(out) if rc == 0 else None
    if not isinstance(clients, list):
        return result(False, 0.0, f"hyprctl clients failed (rc={rc})")
    match = [c for c in clients if _client_matches(c, spec)]
    if "count" in spec:
        ok = len(match) == spec["count"]
        return result(ok, 1.0 if ok else 0.0, f"{len(match)} matching window(s), want {spec['count']}")
    if not match:
        return result(False, 0.0, "no matching window")
    conds = [k for k in ("workspace", "fullscreen", "floating") if k in spec]
    best, best_c = -1.0, None
    for c in match:
        hits = 0
        for k in conds:
            if k == "workspace":
                hits += _ws_ok(c, spec["workspace"])
            elif k == "fullscreen":
                hits += bool(c.get("fullscreen")) == bool(spec["fullscreen"])
            elif k == "floating":
                hits += bool(c.get("floating")) == bool(spec["floating"])
        s = 1.0 if not conds else hits / len(conds)
        if s > best:
            best, best_c = s, c
    ok = best >= 1.0
    ws = (best_c or {}).get("workspace", {})
    # the window merely existing is worth nothing: setup opened it
    return result(ok, best if ok else best * 0.5 if conds and best > 0 else 0.0,
                  f"{best_c.get('class')!r} on workspace {ws.get('name')!r} fullscreen={best_c.get('fullscreen')} "
                  f"floating={best_c.get('floating')}")


def mods_mask(mods: list[str]) -> int:
    m = 0
    for x in mods:
        m |= MODBITS[x.upper()]
    return m


def hypr_bind(spec: dict, run: Runner) -> dict:
    rc, out = run("hyprctl -j binds")
    binds = _parse_json(out) if rc == 0 else None
    if not isinstance(binds, list):
        return result(False, 0.0, f"hyprctl binds failed (rc={rc})")
    mask = mods_mask(spec.get("mods", []))
    hits = []
    for b in binds:
        if b.get("modmask") != mask or str(b.get("key", "")).lower() != str(spec["key"]).lower():
            continue
        if b.get("submap"):
            continue
        if "dispatcher" in spec and b.get("dispatcher") != spec["dispatcher"]:
            continue
        if "arg" in spec and not re.search(spec["arg"], str(b.get("arg", ""))):
            continue
        hits.append(b)
    want = spec.get("present", True)
    ok = bool(hits) == bool(want)
    return result(ok, 1.0 if ok else 0.0,
                  f"{'+'.join(spec.get('mods', []))}+{spec['key']}: {len(hits)} matching bind(s), want {'some' if want else 'none'}")


# ------------------------------------------------------------------------------------------ archives
ZIP_PY = ("import glob,os,sys,zipfile\n"
          "for p in sorted(glob.glob(os.path.expanduser(sys.argv[1]))):\n"
          " try:\n"
          "  print(p+'\\t'+'|'.join(os.path.basename(n.rstrip('/')) for n in zipfile.ZipFile(p).namelist()))\n"
          " except Exception as e: print(p+'\\tERR '+str(e))\n")


def zip_contains(spec: dict, run: Runner) -> dict:
    rc, out = run(f"python3 -c {shlex.quote(ZIP_PY)} {shlex.quote(spec['glob'])}")
    best, best_p = 0.0, ""
    want = spec["members"]
    for line in out.splitlines():
        p, _, names = line.partition("\t")
        have = set(names.split("|"))
        s = sum(1 for m in want if m in have) / max(1, len(want))
        if s > best or not best_p:
            best, best_p = s, p
    if not best_p:
        return result(False, 0.0, f"no archive matches {spec['glob']}")
    ok = best >= 1.0
    return result(ok, 0.3 + 0.7 * best if not ok else 1.0, f"{best_p}: {best:.0%} of {want}")


# ------------------------------------------------------------------------------------------ mock web
def select(data: Any, path: str) -> list[Any]:
    """jsonpath-ish: "orders[*].items[*]", "messages", "a.b[0]". [*] flattens a list."""
    cur = [data]
    for part in [p for p in path.split(".") if p]:
        m = re.fullmatch(r"([^\[\]]*)((?:\[(?:\*|-?\d+)\])*)", part)
        if not m:
            return []
        name, idx = m.group(1), re.findall(r"\[(\*|-?\d+)\]", m.group(2))
        nxt = []
        for x in cur:
            if name:
                if not isinstance(x, dict) or name not in x:
                    continue
                x = x[name]
            vals = [x]
            for i in idx:
                out = []
                for v in vals:
                    if not isinstance(v, list):
                        continue
                    if i == "*":
                        out.extend(v)
                    elif -len(v) <= int(i) < len(v):
                        out.append(v[int(i)])
                vals = out
            nxt.extend(vals)
        cur = nxt
    return cur


def select_items(data: Any, path: str) -> list[Any]:
    """select(), with a list at the end of the path standing for its items ("messages" = "messages[*]")."""
    return [y for x in select(data, path) for y in (x if isinstance(x, list) else [x])]


def where_ok(item: Any, where: dict) -> bool:
    """where: {"to": "Priya"} equality (case-insensitive for strings), {"text~": "regex"} search (case-
    insensitive), {"to!": "Priya"} not-equal, {"qty>=": 2} at least."""
    if not isinstance(item, dict):
        return False
    for k, want in where.items():
        if k.endswith("~"):
            if not re.search(str(want), str(item.get(k[:-1], "")), re.I | re.S):
                return False
        elif k.endswith("!"):
            if _norm(item.get(k[:-1])) == _norm(want):
                return False
        elif k.endswith(">="):
            try:
                if float(item.get(k[:-2], 0)) < float(want):
                    return False
            except (TypeError, ValueError):
                return False
        elif _norm(item.get(k)) != _norm(want):
            return False
    return True


def _norm(v: Any) -> Any:
    return v.strip().lower() if isinstance(v, str) else v


def _count_ok(n: int, spec: dict) -> bool:
    if "max_count" in spec and n > spec["max_count"]:
        return False
    if "min_count" in spec:
        return n >= spec["min_count"]
    if "max_count" in spec:
        return True
    return n >= 1


def mock_state_cmd(app: str) -> str:
    py = (f"import urllib.request;print(urllib.request.urlopen('{MOCK_URL}/state?app={app}',timeout=5)"
          ".read().decode())")
    return f"python3 -c {shlex.quote(py)}"


def mock_state(spec: dict, run: Runner) -> dict:
    rc, out = run(mock_state_cmd(spec["app"]))
    state = _parse_json(out) if rc == 0 else None
    if not isinstance(state, dict):
        return result(False, 0.0, f"mock {spec['app']} state unavailable (rc={rc})")
    app_state = state.get(spec["app"], state)
    items = select_items(app_state, spec["path"])
    hits = [i for i in items if where_ok(i, spec.get("where", {}))]
    if _count_ok(len(hits), spec):
        return result(True, 1.0, f"{spec['app']}.{spec['path']}: {len(hits)} match(es)")
    best, why = 0.0, ""
    for p in spec.get("partial", []):
        ph = [i for i in select_items(app_state, p.get("path", spec["path"])) if where_ok(i, p.get("where", {}))]
        if _count_ok(len(ph), p) and float(p["score"]) > best:
            best, why = float(p["score"]), f"; partial: {p.get('label') or p.get('path', spec['path'])}"
    return result(False, min(best, 0.99), f"{spec['app']}.{spec['path']}: {len(hits)} match(es) of {len(items)}{why}")


# ------------------------------------------------------------------------------------------ combinators
def all_of(spec: dict, run: Runner) -> dict:
    parts = [(c, run_check(c, run)) for c in spec["checks"]]
    guards = [r for c, r in parts if c.get("guard")]
    scored = [(c, r) for c, r in parts if not c.get("guard")]
    total_w = sum(float(c.get("weight", 1)) for c, _ in scored) or 1.0
    score = sum(float(c.get("weight", 1)) * r["score"] for c, r in scored) / total_w
    if any(not g["passed"] for g in guards):
        score = 0.0
    ok = all(r["passed"] for _, r in parts)
    detail = " & ".join(("[guard] " if c.get("guard") else "") + ("ok " if r["passed"] else "FAIL ") + r["detail"]
                        for c, r in parts)
    return result(ok, 1.0 if ok else min(score, 0.99), detail)


def any_of(spec: dict, run: Runner) -> dict:
    parts = [run_check(c, run) for c in spec["checks"]]
    ok = any(r["passed"] for r in parts)
    return result(ok, 1.0 if ok else max((r["score"] for r in parts), default=0.0),
                  " | ".join(("ok " if r["passed"] else "FAIL ") + r["detail"] for r in parts))


def not_(spec: dict, run: Runner) -> dict:
    r = run_check(spec["check"], run)
    return result(not r["passed"], 0.0 if r["passed"] else 1.0, f"not({r['detail']})")


CHECKERS: dict[str, Callable[[dict, Runner], dict]] = {
    "file_exists": file_exists,
    "file_absent": file_absent,
    "file_contains": file_contains,
    "json_key_equals": json_key_equals,
    "command_output": command_output,
    "hypr_client": hypr_client,
    "hypr_bind": hypr_bind,
    "zip_contains": zip_contains,
    "mock_state": mock_state,
    "all_of": all_of,
    "any_of": any_of,
    "not": not_,
}

# required / optional keys per checker (validated by `gym.py validate`)
SCHEMA: dict[str, tuple[set[str], set[str]]] = {
    "file_exists": ({"path"}, {"kind"}),
    "file_absent": ({"path"}, set()),
    "file_contains": ({"path", "regex"}, {"ignore_case"}),
    "json_key_equals": ({"key"}, {"path", "cmd", "value", "one_of"}),
    "command_output": ({"cmd"}, {"regex", "negate", "rc", "ignore_case"}),
    "hypr_client": (set(), {"class", "title", "workspace", "fullscreen", "floating", "count"}),
    "hypr_bind": ({"key"}, {"mods", "dispatcher", "arg", "present"}),
    "zip_contains": ({"glob", "members"}, set()),
    "mock_state": ({"app", "path"}, {"where", "min_count", "max_count", "partial"}),
    "all_of": ({"checks"}, set()),
    "any_of": ({"checks"}, set()),
    "not": ({"check"}, set()),
}
COMMON_KEYS = {"type", "guard", "weight", "label"}
MOCK_APPS = ("chat", "shop", "social", "wiki")


def validate_check(spec: Any, where: str = "check") -> list[str]:
    """Problems with a check spec (empty list = fine)."""
    if not isinstance(spec, dict):
        return [f"{where}: not an object"]
    t = spec.get("type")
    if t not in CHECKERS:
        return [f"{where}: unknown checker {t!r}"]
    req, opt = SCHEMA[t]
    errs = [f"{where}: {t} needs {k!r}" for k in sorted(req - spec.keys())]
    errs += [f"{where}: {t} has unknown key {k!r}" for k in sorted(spec.keys() - req - opt - COMMON_KEYS)]
    for k in ("regex", "class", "title", "arg"):
        if isinstance(spec.get(k), str):
            try:
                re.compile(spec[k])
            except re.error as e:
                errs.append(f"{where}: bad regex in {k}: {e}")
    if t == "json_key_equals" and ("path" in spec) == ("cmd" in spec):
        errs.append(f"{where}: json_key_equals needs exactly one of path/cmd")
    if t == "json_key_equals" and "value" not in spec and "one_of" not in spec:
        errs.append(f"{where}: json_key_equals needs value or one_of")
    if t == "hypr_client" and not ({"class", "title"} & spec.keys()):
        errs.append(f"{where}: hypr_client needs class or title")
    if t == "hypr_client" and not ({"workspace", "fullscreen", "floating", "count"} & spec.keys()):
        errs.append(f"{where}: hypr_client needs a condition (workspace/fullscreen/floating/count)")
    if t == "hypr_bind":
        bad = [m for m in spec.get("mods", []) if str(m).upper() not in MODBITS]
        if bad:
            errs.append(f"{where}: unknown modifiers {bad}")
    if t == "mock_state":
        if spec["app"] not in MOCK_APPS:
            errs.append(f"{where}: unknown mock app {spec['app']!r}")
        for i, p in enumerate(spec.get("partial", [])):
            if not isinstance(p, dict) or not 0 < float(p.get("score", 0)) < 1:
                errs.append(f"{where}.partial[{i}]: needs a score between 0 and 1")
        for k, v in spec.get("where", {}).items():
            if k.endswith("~"):
                try:
                    re.compile(str(v))
                except re.error as e:
                    errs.append(f"{where}: bad regex in where.{k}: {e}")
    if t in ("all_of", "any_of"):
        if not isinstance(spec["checks"], list) or not spec["checks"]:
            errs.append(f"{where}: {t} needs a non-empty checks list")
        else:
            for i, c in enumerate(spec["checks"]):
                errs += validate_check(c, f"{where}.{t}[{i}]")
            if t == "all_of" and all(isinstance(c, dict) and c.get("guard") for c in spec["checks"]):
                errs.append(f"{where}: all_of has only guard checks")
    if t == "not":
        errs += validate_check(spec["check"], f"{where}.not")
    return errs


def run_check(spec: dict, run: Runner) -> dict:
    """Run one check spec. Never raises: a crashing checker is a failure, not a pass."""
    fn = CHECKERS.get(spec.get("type", ""))
    if fn is None:
        return result(False, 0.0, f"unknown checker {spec.get('type')!r}")
    try:
        return fn(spec, run)
    except Exception as e:  # noqa: BLE001 - a broken check must count as "not passed"
        return result(False, 0.0, f"{spec.get('type')} error: {type(e).__name__}: {e}")
