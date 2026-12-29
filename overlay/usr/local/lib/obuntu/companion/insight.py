#!/usr/bin/env python3
"""What a paired phone can see and ask beyond cards and alerts: the security report, one fix at a time, and "Ask AI".

Nothing new is decided here. The report is `obuntu-security center` (plain words, read-only). A fix is the same
`obuntu-security fix-all --only ID` the Security Center window starts, so it still needs an administrator's approval on
the normal password card. Ask AI is `ai/explain.py`: the phone first gets the exact redacted text and where it would go
(this computer or a cloud AI), and only a second, explicit request sends it.
"""
from __future__ import annotations

import json
import re
import subprocess
import threading
import time
from typing import Any, Callable

from companion import core

REPORT_TTL = 20.0        # seconds a report is reused: opening the screen twice does not run it twice
ANSWER_KEEP = 3600.0
ANSWER_CAP = 6000
MAX_ASKS = 10


def _collect() -> dict[str, Any]:
    from security import center
    return center.collect(cached=True)


def _explain():
    from ai import explain
    return explain


def in_own_unit(argv: list[str], data: str | None = None, timeout: int = 1800) -> tuple[int, str]:
    """Runs a desktop command outside this service's own small memory limit (an AI tool or a package update would not fit)."""
    try:
        p = subprocess.run(["systemd-run", "--user", "--quiet", "--collect", "--wait", "--pipe", "--description=Obuntu: asked from your phone",
                            "-p", "MemoryMax=3G", "-p", "RuntimeMaxSec=%d" % timeout, "--", *argv],
                           input=data, stdin=None if data is not None else subprocess.DEVNULL, stdout=subprocess.PIPE,
                           stderr=subprocess.DEVNULL, text=True, timeout=timeout + 10)
        return p.returncode, p.stdout
    except (OSError, subprocess.SubprocessError):
        return 1, ""


def send_question(pack: dict[str, Any], text: str) -> dict[str, Any]:
    """`obuntu-ai explain --send`, exactly what the desktop card runs on Send: the AI policy decides again there."""
    ex = _explain()
    ex.save_pack(pack)
    _rc, out = in_own_unit(["obuntu-ai", "explain", "--send", pack["id"], "--stdin", "--json"], text, timeout=400)
    try:
        r = json.loads(out.strip().splitlines()[-1])
        return r if isinstance(r, dict) else {"ok": False}
    except (ValueError, IndexError):
        return {"ok": False}
    finally:
        if '"fix": "' not in out:                # kept for "Let AI fix it" only when there is an answer to go on from
            ex.discard_pack(pack["id"])


FIX_OPS = {"start": 1, "show": 1, "approve": 2, "answer": 2, "retry": 1, "undo": 1, "upstream": 1, "post": 2}


def fix_cli(args: list[str]) -> dict[str, Any]:
    """`obuntu-ai fix ...`, exactly what the desktop card runs."""
    _rc, out = in_own_unit(["obuntu-ai", "fix", *args], timeout=600)
    try:
        r = json.loads(out.strip().splitlines()[-1])
        return r if isinstance(r, dict) else {"error": "The computer did not answer."}
    except (ValueError, IndexError):
        return {"error": "The computer did not answer."}


def _texts(v: Any, n: int, cap: int, red: Callable[[str], str]) -> list[str]:
    return [red(str(x))[:cap] for x in (v if isinstance(v, list) else [])[:n]]


def slim_report(rep: dict[str, Any], red: Callable[[str], str]) -> dict[str, Any]:
    """The report without what a phone does not need (icons, scores), redacted like alerts are."""
    areas = []
    for a in rep.get("areas") or []:
        finds = []
        for f in a.get("findings") or []:
            fx = f.get("fix") if isinstance(f.get("fix"), dict) else None
            finds.append({
                "id": str(f.get("id", ""))[:24], "title": red(str(f.get("title", "")))[:120], "state": str(f.get("state", "info")),
                "text": red(str(f.get("text") or f.get("manual") or ""))[:500], "why": str(f.get("why", ""))[:240],
                "detail": red(str(f.get("detail", "")))[:500],
                "fix": {"changes": _texts(fx.get("changes"), 8, 300, red), "commands": _texts(fx.get("commands"), 8, 240, red)} if fx else None})
        areas.append({"id": str(a.get("id", "")), "title": str(a.get("title", "")), "state": str(a.get("state", "ok")),
                      "summary": str(a.get("summary", "")), "findings": finds})
    return {"headline": str(rep.get("headline", "")), "subline": str(rep.get("subline", "")), "state": str(rep.get("state", "ok")),
            "actions": core._int(rep.get("actions")), "restart": bool((rep.get("reboot") or {}).get("required")),
            "next_update": str((rep.get("background") or {}).get("next_run_text", "")), "checked": core._int(rep.get("checked")), "areas": areas}


class Insight:
    def __init__(self, *, collect: Callable[[], dict] = _collect, explain: Any = None, notes: Callable[[], list[dict]] = lambda: [],
                 redactor: Callable[[str], str] = core.redact_text, wake: Callable[[], None] = lambda: None,
                 spawn: Callable[[list[str]], int] | None = None,
                 ask: Callable[[dict[str, Any], str], dict[str, Any]] = send_question, mono: Callable[[], float] = time.monotonic,
                 thread: Callable[[Callable[[], None]], None] | None = None, fix: Callable[[list[str]], dict[str, Any]] | None = None) -> None:
        self._collect, self._explain_mod, self._notes, self._red, self._wake, self._mono = collect, explain, notes, redactor, wake, mono
        self._spawn = spawn or (lambda argv: in_own_unit(argv)[0])
        self._ask = ask
        self._fix_cli = fix or fix_cli
        self._thread = thread or (lambda fn: threading.Thread(target=fn, daemon=True).start())
        self._lock = threading.Lock()
        self._report_lock = threading.Lock()
        self._report: tuple[float, dict[str, Any]] | None = None
        self._fix: dict[str, str] = {}
        self._asks: dict[str, dict[str, Any]] = {}
        self.seq = 0              # goes up whenever a phone should hear about a change

    def _changed(self) -> None:
        with self._lock:
            self.seq += 1
        self._wake()

    # ---- security report and fixes
    def security(self) -> dict[str, Any]:
        with self._report_lock:
            if self._report is None or self._mono() - self._report[0] > REPORT_TTL:
                self._report = (self._mono(), slim_report(self._collect(), self._red))
            rep = self._report[1]
        with self._lock:
            return {**rep, "fixing": dict(self._fix)}

    def fix(self, fid: str) -> tuple[int, dict[str, Any]]:
        rep = self.security()
        ok = any(f["id"] == fid and f["fix"] and f["state"] in ("action", "auto") for a in rep["areas"] for f in a["findings"])
        if not ok:
            return 404, {"error": "That is already fixed, or has no automatic fix."}
        with self._lock:
            if self._fix.get("state") == "running":
                return 409, {"error": "A fix is already running."}
            self._fix = {"id": fid, "state": "running"}
        self._changed()

        def work() -> None:
            rc = self._spawn(["obuntu-security", "fix-all", "--only", fid])
            with self._report_lock:
                self._report = None
            with self._lock:
                self._fix = {"id": fid, "state": "done" if rc == 0 else "failed"}
            self._changed()
        self._thread(work)
        return 200, {"ok": True}

    # ---- Ask AI: preview, then send
    def _ex(self):
        return self._explain_mod or _explain()

    def ask_preview(self, req: dict[str, Any], owner: str) -> tuple[int, dict[str, Any]]:
        ex = self._ex()
        if "check" in req:
            fid = str(req["check"])
            f = next((f for a in self.security()["areas"] for f in a["findings"] if f["id"] == fid), None)
            if not f:
                return 404, {"error": "That check is no longer there."}
            pack = ex.build_pack("check", fid, title=f["title"], body="\n".join(x for x in (f["text"], f["detail"]) if x))
        else:
            # Only an alert this phone can already see: never a way to read other apps' notifications
            n = next((n for n in self._notes() if n["id"] == core._int(req.get("alert"), -1)), None)
            if not n:
                return 404, {"error": "That alert is no longer on the computer."}
            pack = ex.build_pack("notification", str(n["id"]), title=n["title"], body=n["body"], component=n["app"])
        p = ex.preview(pack)
        now = self._mono()
        with self._lock:
            self._asks = {k: v for k, v in self._asks.items() if now - v["at"] < ANSWER_KEEP}
            while len(self._asks) >= MAX_ASKS:
                self._asks.pop(min(self._asks, key=lambda k: self._asks[k]["at"]))
            self._asks[p["id"]] = {"id": p["id"], "title": p["title"], "state": "preview", "at": now, "owner": owner, "send": p["text"], "pack": pack, "text": ""}
        r = p["route"]
        return 200, {"ask": p["id"], "title": p["title"], "text": p["text"], "ready": bool(r["ok"]), "local": bool(r["local"]), "note": r["note"]}

    def ask_send(self, ask: str, owner: str) -> tuple[int, dict[str, Any]]:
        with self._lock:
            a = self._asks.get(ask)
            if not a or a["owner"] != owner or a["state"] != "preview":
                return 404, {"error": "That question has expired. Ask again."}
            if any(x["state"] == "thinking" for x in self._asks.values()):
                return 409, {"error": "Still answering the last question."}
            a["state"] = "thinking"
            text, pack = a["send"], a["pack"]
        self._changed()

        def work() -> None:
            r: dict[str, Any] = {}
            try:
                r = self._ask(pack, text)
                state, out = ("done", str(r.get("response") or "")) if r.get("ok") else ("failed", str(r.get("error") or ""))
            except Exception:
                state, out = "failed", ""
            with self._lock:
                a["fix"] = str(r.get("fix") or "") if state == "done" else ""
                a.update(state=state if out.strip() else "failed", text=(out.strip() or "The AI did not answer. Try again.")[:ANSWER_CAP])
            self._changed()
        self._thread(work)
        return 200, {"ok": True}

    # ---- let AI fix it (ai/fixer.py): the phone sees the same steps and approves the same hash as the desktop card
    def ai_fix(self, req: dict[str, Any], owner: str) -> tuple[int, dict[str, Any]]:
        op, arg = str(req.get("op", "")), [str(req.get("id", ""))]
        if op not in FIX_OPS or not re.fullmatch(r"[0-9a-f]{12}", arg[0]):
            return 400, {"error": "bad request"}
        ask_id = arg[0]
        if op == "start":
            with self._lock:
                a = self._asks.get(ask_id)
                if not a or a["owner"] != owner or not a.get("fix"):
                    return 404, {"error": "That question has expired. Ask again."}
                a["fix"], arg = "", [a["fix"]]
        if FIX_OPS[op] == 2:
            v = str(req.get("hash" if op in ("approve", "post") else "answer", ""))
            if not re.fullmatch(r"[0-9a-f]{32}" if op in ("approve", "post") else r"gone|still", v):
                return 400, {"error": "bad request"}
            arg.append(v)
        r = self._fix_cli([op, *arg])
        if r.get("error") and "stage" not in r:
            return 409, {"error": str(r["error"])[:400]}
        if op == "start" and r.get("id"):
            with self._lock:
                a = self._asks.get(ask_id)
                if a:
                    a["fix_job"] = str(r["id"])
            self._changed()
        return 200, {"fix": r}

    def answers(self, owner: str) -> list[dict[str, Any]]:
        """This phone's own questions, newest first."""
        with self._lock:
            mine = [a for a in self._asks.values() if a["owner"] == owner and a["state"] != "preview"]
            return [{**{k: a[k] for k in ("id", "title", "state", "text")}, "can_fix": bool(a.get("fix")),
                     "fix_id": str(a.get("fix_job") or "")} for a in sorted(mine, key=lambda a: -a["at"])]
