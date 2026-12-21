#!/usr/bin/env python3
"""
Obuntu AI threads: several AI coding CLIs working at once (Claude Code, Codex, Gemini
CLI, Antigravity `agy`, OpenCode, local models through Ollama), each thread a
conversation about one project folder. Obuntu routes every run across all your
providers and accounts by job type, plan size and quota left; when one runs low the
thread moves on (another account of the same provider first) and takes its context
with it. Threads work in a sandbox by default, so your folder changes only on Apply.

The CLI below is the contract every front end uses (docs/AI-THREADS-API.md): the AI
Hub's Threads tab and the optional native app obuntu-ai-studio. All commands print JSON
and exit 0; errors exit 1 with {"error": "..."}.

  obuntu-ai threads list [--json]
  obuntu-ai threads show ID --json
  obuntu-ai threads new --project DIR --prompt TEXT|- [--provider auto|ID] [--account ID]
                        [--model M] [--sandbox|--direct] [--mode edit|plan] [--pin] --json
  obuntu-ai threads send ID --prompt TEXT|- --json
  obuntu-ai threads switch ID [--provider P] [--account A] [--model M] --json
  obuntu-ai threads pin ID [--provider P] [--account A] [--model M] | --unpin
  obuntu-ai threads stop|apply|discard|delete ID
  obuntu-ai threads delegate ID --prompt TEXT|- [--provider P] [--model M] [--tier auto|local|small|medium|large]
  obuntu-ai threads queue|steer ID --prompt TEXT|-     (queue: after this run; steer: interrupt and continue)
  obuntu-ai threads cancel ID [--no-children]   obuntu-ai threads retry ID   (one model size up)
  obuntu-ai threads group ID [NAME]   obuntu-ai threads groups --json
  obuntu-ai threads archive|unarchive|settle ID [--force]
  obuntu-ai threads import --from claude|codex|gemini|grok|opencode [--list] [--id ID …] [--project DIR]
  obuntu-ai threads diff ID --json
  obuntu-ai threads watch --jsonl
  obuntu-ai threads providers --json      (provider x account readiness, for pickers)
  obuntu-ai threads open                  (AI Hub, Threads tab)
  obuntu-ai accounts --json
(`obuntu-ai tasks ...` is the same command.)

Modules: ai.tasks.store (state + events), ai.tasks.route (pure routing decisions),
ai.tasks.orchestra (sub-threads, groups, queue/steer/cancel, settle), ai.tasks.importers (read-only
import of Claude Code / Codex / Gemini / Grok / OpenCode sessions),
ai.tasks.sandbox (worktree / copy, diff, apply), ai.tasks.runner (the helper that runs
a CLI). Pure stdlib + git. Files: ~/.local/state/obuntu/ai-tasks/<id>/ (0700/0600).
"""
from __future__ import annotations

import argparse
import contextlib
import json
import os
import pathlib
import re
import secrets
import signal
import subprocess
import sys
import time
from typing import Any

if not __package__:  # run as a file: import ai.* from lib/obuntu, not from this folder
    sys.path[0] = str(pathlib.Path(__file__).resolve().parents[2])
from ai import usage as au  # noqa: E402
from ai.tasks import route as rt  # noqa: E402
from ai.tasks import runner  # noqa: E402
from ai.tasks import sandbox as sbx  # noqa: E402
from ai.tasks import store  # noqa: E402
from ai.tasks import orchestra  # noqa: E402

HUB_TRIGGER = pathlib.Path("/tmp/obuntu-qs-ai-hub.trigger")
MAX_KEEP = 100
HARNESS = rt.HARNESS
Supervisor = runner.Supervisor
UNSAFE = {"/", "/home", "/root", "/etc", "/usr", "/var", "/tmp", "/opt", "/boot", "/srv"}


class Error(ValueError):
    pass


def _get(tid: str) -> dict[str, Any]:
    rid = store.resolve_id(tid)
    t = store.load(rid) if rid else None
    if not t:
        raise Error(f"no thread {tid!r}")
    return t


def _target(provider: str | None, account: str | None) -> str | None:
    """provider + account -> routing key ("claude-sub", "claude-sub@work"); None = auto."""
    if provider in (None, "", "auto"):
        if account not in (None, "", "default", "auto"):
            a = rt_account_lookup(account)
            if a:
                return a
            raise Error(f"no account {account!r}; see obuntu-ai accounts --json")
        return None
    pid, acct = rt.split_key(provider)
    if pid not in HARNESS:
        raise Error(f"{provider} can't run threads; use auto or one of: {', '.join(HARNESS)}")
    acct = account if account not in (None, "") else acct
    try:
        acct = rt.normalize_account(pid, acct)
    except ValueError as e:
        raise Error(str(e)) from None
    return rt.make_key(pid, acct)


def rt_account_lookup(account: str) -> str | None:
    """An account id alone ("claude@work" or "claude-sub@work") -> its routing key."""
    for pid in HARNESS:
        for a in rt.accounts(pid):
            if account in (a.get("ref"), a.get("usage_id")):
                return rt.make_key(pid, a["id"])
    return None


def _account_ref(pid: str | None, acct: str | None) -> str | None:
    if not pid:
        return None
    return next((a.get("ref") for a in rt.accounts(pid) if a["id"] == acct), None)


# ---------------------------------------------------------------------------
# Thread objects for front ends
# ---------------------------------------------------------------------------

def public(t: dict[str, Any], full: bool = False, tail: int = 6,
           idx: dict[str, list[dict[str, Any]]] | None = None) -> dict[str, Any]:
    t = store.reap(t)
    idx = idx if idx is not None else orchestra.child_index()
    ws = t.get("workspace") or {}
    kind = ws.get("kind") or ("direct" if t.get("workspace_mode") == "direct" else "sandbox")
    pk = t.get("pinned")
    ppid, pacct = rt.split_key(pk)
    evs = t.get("events", [])
    last = next((e for e in reversed(evs) if e["kind"] in ("assistant", "user")), None)
    out = {
        "id": t["id"], "title": t.get("title"), "project": t.get("project"),
        "provider": t.get("provider"), "account": _account_ref(t.get("provider"), t.get("account")),
        "model": t.get("model"), "status": t.get("status"), "updated_at": t.get("updated"),
        "sandbox": kind in ("worktree", "copy", "sandbox"), "needs_user": t.get("needs_user") or None,
        # extras (not in the minimal contract)
        "created_at": t.get("created"), "key": t.get("key"), "provider_label": rt.provider_label(t.get("key")),
        "reason": t.get("reason"), "job": t.get("job"), "mode": t.get("mode"), "cwd": t.get("cwd"),
        "sandbox_kind": kind, "sandbox_path": ws.get("path"), "handoffs": t.get("handoffs", 0),
        "running": t.get("status") in store.ACTIVE,
        "pinned": ({"provider": ppid, "account": _account_ref(ppid, pacct), "label": rt.provider_label(pk),
                    "model": (t.get("model_pref") or {}).get("model")} if pk else None),
        "last_text": (last or {}).get("text", "")[:200], "last_seq": t.get("seq", 0),
        "tail": store.tail_lines(t["id"], tail),
        # orchestration
        "state": store.state_of(t), "parent": t.get("parent"), "children": [c["id"] for c in idx.get(t["id"], [])],
        "group": t.get("group"), "archived": bool(t.get("archived")), "tier": t.get("tier") or "off",
        "tokens": t.get("tokens") or {"in": 0, "out": 0, "estimated": False},
        "tokens_total": orchestra.tokens_total(t, idx),
        "queued": sum(1 for e in evs if e["kind"] in ("user", "child") and e["data"].get("pending")),
        "imported": t.get("imported"), "cancelled": bool(t.get("cancelled")),
    }
    if full:
        out["prompt"] = t.get("prompt")
        out["events"] = [{k: e.get(k) for k in ("seq", "ts", "kind", "text", "data")} for e in evs]
        out["attempts"] = [{k: a.get(k) for k in ("key", "provider", "account", "model", "started", "ended",
                                                  "exit", "kind", "result", "resumed")}
                           for a in t.get("attempts") or []]
    return out


def list_threads(include_archived: bool = False) -> list[dict[str, Any]]:
    tasks = store.all_tasks()
    idx = orchestra.child_index(tasks)
    return [public(t, idx=idx) for t in tasks if include_archived or not t.get("archived")]


def providers() -> list[dict[str, Any]]:
    """Every provider x account with readiness, quota and free slots (for pickers)."""
    inp = rt.gather()
    snap, c = inp["usage"], inp["cfg"]
    mode = str((inp.get("policy") or {}).get("mode", "local")).lower()
    by = {p["id"]: p for p in inp["providers_status"]}
    out = []
    for pid, h in HARNESS.items():
        p = by.get(pid, {})
        why = ""
        if not inp["installed"].get(pid):
            why = f"{h['bin']} not installed"
        elif mode == "local" and p.get("kind") != "local":
            why = "AI policy is local only"
        elif not p.get("ready"):
            why = "not signed in" if p.get("kind") == "subscription" else "not running"
        for a in rt.accounts(pid):
            key = rt.make_key(pid, a["id"])
            u = rt.usage_entry(key, snap)
            lim = rt.limited_why(key, snap, inp["limits"], inp["now"])
            signed_out = bool(a["id"]) and u.get("signed_in") is False
            ready = not why and not signed_out
            out.append({"id": key, "provider": pid, "account": a.get("ref"), "account_label": a.get("label"),
                        "label": rt.provider_label(key), "ready": ready,
                        "why": why or ("not signed in" if signed_out else lim),
                        "limited": bool(lim), "remaining_pct": u.get("remaining_pct"),
                        "plan": u.get("plan") or a.get("plan"), "capacity": rt.plan_capacity(key, snap, inp["account_info"]),
                        "running": inp["counts"].get(key, 0), "slots": rt.slot_limit(key, snap, c) if ready else 0,
                        "model": p.get("model")})
    return out


def accounts_json() -> list[dict[str, Any]]:
    """`obuntu-ai accounts --json`: ai.accounts.list_accounts() + signed_in from usage rows."""
    snap = rt.usage_snapshot()
    rows = {p.get("id"): p for p in snap.get("providers", [])}
    out = []
    aa = rt._accounts_mod()
    if aa is not None:
        try:
            for a in aa.list_accounts():
                u = rows.get(a.get("usage_id")) or {}
                pid = next((p for p, n in rt.ACCOUNT_PROVIDER.items() if n == a.get("provider")), a.get("provider"))
                out.append({"id": a["id"], "provider": pid, "label": a.get("short") or a.get("label"),
                            "signed_in": u.get("signed_in") if u else None, "default": bool(a.get("default")),
                            "usage_id": a.get("usage_id"), "plan": u.get("plan") or a.get("plan")})
        except Exception:
            out = []
    have = {o["provider"] for o in out}
    for pid in HARNESS:            # providers ai.accounts doesn't cover: their CLI's own sign-in
        if pid not in have:
            u = rows.get(pid) or {}
            out.append({"id": pid, "provider": pid, "label": HARNESS[pid]["label"],
                        "signed_in": u.get("signed_in") if u else None, "default": True, "usage_id": pid,
                        "plan": u.get("plan")})
    return out


# ---------------------------------------------------------------------------
# Actions
# ---------------------------------------------------------------------------

def _new_id(prompt: str) -> str:
    slug = re.sub(r"[^a-z0-9]+", "-", (prompt or "thread").lower()).strip("-")[:24].strip("-") or "thread"
    return time.strftime("%m%d-%H%M%S") + "-" + slug + "-" + secrets.token_hex(2)


def new(prompt: str, project: str | None = None, provider: str | None = None, account: str | None = None,
        model: str | None = None, workspace: str | None = None, mode: str | None = None, pin: bool = False,
        job: str | None = None, title: str | None = None, spawn: bool = True,
        extra: dict[str, Any] | None = None, group: str | None = None, tier: str | None = None) -> dict[str, Any]:
    prompt = (prompt or "").strip()
    if not prompt:
        raise Error("describe the task first")
    c = rt.cfg()
    target = _target(provider, account)
    tid = _new_id(prompt)
    if project:
        wd = pathlib.Path(os.path.expanduser(project)).resolve()
        if not wd.is_dir():
            raise Error(f"folder not found: {wd}")
        if str(wd) in UNSAFE or wd == au.HOME:
            raise Error("pick a project folder, not your whole home or a system folder")
        ws_mode = workspace or c["default_workspace"]
    else:
        wd = au.HOME / "AI Threads" / tid
        wd.mkdir(parents=True, exist_ok=True)
        ws_mode = "direct"            # a brand-new empty folder needs no sandbox
    if ws_mode not in ("sandbox", "direct"):
        raise Error("workspace is sandbox or direct")
    mode = mode or c["default_mode"]
    if mode not in ("edit", "plan"):
        raise Error("mode is edit or plan")
    t = {"id": tid, "title": (title or prompt.splitlines()[0].strip())[:80], "prompt": prompt,
         "project": str(wd), "cwd": str(wd), "workspace_mode": ws_mode, "workspace": None,
         "job": job or rt.guess_job(prompt), "mode": mode, "pinned": target if (pin and target) else None,
         "force_key": target if not pin else None,
         "model_pref": {"provider": rt.split_key(target)[0], "model": model} if (target and model) else None,
         "status": "queued", "reason": "starting", "key": None, "provider": None, "account": None, "model": None,
         "created": au.iso(time.time()), "attempts": [], "handoffs": 0, "sessions": {}, "needs_user": None,
         "seq": 0, "events": []}
    t["tier"] = tier or c["default_tier"]
    if group:
        t["group"] = group[:60]
    t.update(extra or {})
    store.add_event(t, "user", prompt, pending=True)
    store.add_event(t, "status", "queued", status="queued", job=t["job"], mode=mode, workspace=ws_mode,
                    target=target, pinned=bool(pin and target))
    store.TASKS_DIR.mkdir(parents=True, exist_ok=True, mode=0o700)
    store.task_dir(tid).mkdir(mode=0o700)
    store.save(t)
    store.append_private(store.task_dir(tid) / "output.log", "")
    prune()
    if spawn:
        runner.spawn(tid)
    return store.load(tid) or t


def send(tid: str, text: str, spawn: bool = True) -> dict[str, Any]:
    t = _get(tid)
    text = (text or "").strip()
    if not text:
        raise Error("write a message first")
    if t.get("status") in store.ACTIVE and store.supervisor_alive(t):
        raise Error("the thread is still working: wait for it, stop it, or queue the message (threads queue)")
    store.add_event(t, "user", text, pending=True)
    t["needs_user"] = None
    store.set_status(t, "queued", "new message")
    store.save(t)
    if spawn:
        runner.spawn(t["id"])
    return t


def _send_control(t: dict[str, Any], ctl: dict[str, Any]) -> None:
    store.write_private(store.task_dir(t["id"]) / "control.json", json.dumps(ctl))


def stop(tid: str, cancel: bool = False) -> dict[str, Any]:
    t = _get(tid)
    if t.get("status") not in store.ACTIVE:
        return t
    _send_control(t, {"action": "stop", "cancel": cancel})
    spid = t.get("supervisor_pid")
    if spid == os.getpid() and t.get("_in_process"):
        return t                            # in-process helper (tests, --wait) reads the control file
    if spid and store.supervisor_alive(t):
        with contextlib.suppress(OSError):
            os.kill(int(spid), signal.SIGTERM)
        for _ in range(80):                 # the helper stops its CLI and records "stopped"
            time.sleep(0.1)
            t = store.load(t["id"]) or t
            if t.get("status") not in store.ACTIVE:
                return t
        if t.get("unit"):
            with contextlib.suppress(Exception):
                subprocess.run(["systemctl", "--user", "stop", t["unit"]], capture_output=True, timeout=15)
    if store.pid_alive(t.get("child_pid")):
        with contextlib.suppress(OSError):
            os.killpg(int(t["child_pid"]), signal.SIGKILL)
    t = store.load(t["id"]) or t
    if t.get("status") in store.ACTIVE:
        t["ended"] = au.iso(time.time())
        store.set_status(t, "stopped", "stopped by you")
        store.save(t)
    return t


def switch(tid: str, provider: str | None = None, account: str | None = None,
           model: str | None = None, spawn: bool = True) -> dict[str, Any]:
    """Move a thread to another provider / account / model now. Running: the current CLI
    stops and the next one gets the context. Idle: it continues there right away."""
    t = _get(tid)
    target = _target(provider, account)
    if model is not None:
        pid = rt.split_key(target)[0] if target else t.get("provider")
        t["model_pref"] = {"provider": pid, "model": model or None}
        if not target and t.get("key"):
            target = t["key"]                # model only: same provider and account
    if t.get("pinned") and target and target != t["pinned"]:
        t["pinned"] = target                 # switching a pinned thread moves the pin with it
    t["needs_user"] = None
    if t.get("status") in store.RUNNING and store.supervisor_alive(t):
        store.save(t)
        _send_control(t, {"action": "switch", "key": target, "model": model})
        return t
    t["force_key"] = target
    t["handoff_reason"] = (f"you switched it to {rt.provider_label(target)}" + (f" · {model}" if model else "")
                           if target else "you asked for another AI")
    if t.get("status") == "queued" and store.supervisor_alive(t):
        store.save(t)
        return t
    store.set_status(t, "queued", "switching", to=target or "auto")
    store.save(t)
    if spawn:
        runner.spawn(t["id"])
    return t


def pin(tid: str, provider: str | None = None, account: str | None = None, model: str | None = None,
        unpin: bool = False) -> dict[str, Any]:
    t = _get(tid)
    if unpin:
        t["pinned"] = None
        store.add_event(t, "status", "unpinned: Obuntu may move it to another account or provider",
                        status=t.get("status"), pinned=None)
        store.save(t)
        return t
    target = _target(provider, account) or t.get("key")
    if not target:
        raise Error("say which provider to pin to (it hasn't run yet)")
    t["pinned"] = target
    if model is not None:
        t["model_pref"] = {"provider": rt.split_key(target)[0], "model": model or None}
    store.add_event(t, "status", f"pinned to {rt.provider_label(target)}", status=t.get("status"), pinned=target)
    store.save(t)
    if t.get("status") in store.RUNNING and store.supervisor_alive(t) and \
            not (t.get("key") == target or t.get("provider") == target):
        _send_control(t, {"action": "switch", "key": target})
    return t


def diff(tid: str) -> dict[str, Any]:
    t = _get(tid)
    try:
        d = sbx.diff(t.get("workspace") or {})
    except sbx.SandboxError as e:
        raise Error(str(e)) from None
    return {"sandbox": d.get("sandbox", False), "path": d.get("path"), "truncated": d.get("truncated", False),
            "files": [{"path": f["path"], "status": f["status"], "add": f["add"], "del": f["del"],
                       "patch": f["patch"]} for f in d.get("files", [])], **({"error": d["error"]} if d.get("error") else {})}


def apply(tid: str) -> dict[str, Any]:
    t = _get(tid)
    if t.get("status") in store.RUNNING and store.supervisor_alive(t):
        raise Error("wait for the thread to finish (or stop it) before applying")
    try:
        n = sbx.apply(t.get("workspace") or {})
    except sbx.SandboxError as e:
        raise Error(str(e)) from None
    store.add_event(t, "diff", f"Applied {n} changed file{'s' if n != 1 else ''} to {t['workspace']['root']}",
                    applied=n)
    t["needs_user"] = None
    store.save(t)
    return {"applied": n, "root": t["workspace"]["root"]}


def discard(tid: str) -> dict[str, Any]:
    t = _get(tid)
    if t.get("status") in store.RUNNING and store.supervisor_alive(t):
        raise Error("stop the thread before discarding its changes")
    try:
        sbx.discard(t.get("workspace") or {})
    except sbx.SandboxError as e:
        raise Error(str(e)) from None
    store.add_event(t, "diff", "Discarded the sandbox changes", discarded=True)
    t["needs_user"] = None
    store.save(t)
    return {"discarded": True}


def delete(tid: str) -> None:
    t = _get(tid)
    kids = orchestra.descendants(t["id"])
    for x in [t] + kids:
        if x.get("status") in store.ACTIVE and store.supervisor_alive(x):
            raise Error("stop the thread first" if x is t else "stop its sub-threads first")
    import shutil
    for x in reversed(kids) if kids else []:
        with contextlib.suppress(Exception):
            sbx.drop(x.get("workspace") or {})
        shutil.rmtree(store.task_dir(x["id"]), ignore_errors=True)
    with contextlib.suppress(Exception):
        sbx.drop(t.get("workspace") or {})
    shutil.rmtree(store.task_dir(t["id"]), ignore_errors=True)


def prune(keep: int = MAX_KEEP) -> None:
    idx = orchestra.child_index()
    for t in store.all_tasks()[keep:]:
        if t.get("status") in store.ACTIVE or any(orchestra.is_active(k) for k in idx.get(t["id"], [])):
            continue
        with contextlib.suppress(Exception):
            if sbx.diff(t.get("workspace") or {}, max_patch=0).get("files"):
                continue                     # never throw away unapplied work
        with contextlib.suppress(Exception):
            delete(t["id"])


def watch(out=sys.stdout, interval: float = 0.3, once: bool = False) -> None:
    """One JSON line per new event: {thread_id, event}. Deleted threads get a status
    event "deleted". Polls file mtimes (cheap), so it reacts within `interval`."""
    seen: dict[str, int] = {}
    mtimes: dict[str, float] = {}
    first = True
    while True:
        try:
            dirs = {p.name: p for p in store.TASKS_DIR.iterdir() if p.is_dir()}
        except OSError:
            dirs = {}
        for tid, d in dirs.items():
            try:
                m = (d / "task.json").stat().st_mtime
            except OSError:
                continue
            if mtimes.get(tid) == m:
                continue
            mtimes[tid] = m
            t = store.load(tid)
            if not t:
                continue
            last = seen.get(tid, -1)
            if first:
                seen[tid] = int(t.get("seq", 0))
                continue
            for e in t.get("events", []):
                if e["seq"] > last:
                    out.write(json.dumps({"thread_id": tid, "event": e}) + "\n")
            seen[tid] = int(t.get("seq", 0))
        for tid in [x for x in seen if x not in dirs]:
            out.write(json.dumps({"thread_id": tid, "event": {"seq": seen[tid] + 1, "ts": au.iso(time.time()),
                                                              "kind": "status", "text": "deleted",
                                                              "data": {"status": "deleted"}}}) + "\n")
            seen.pop(tid)
            mtimes.pop(tid, None)
        out.flush()
        first = False
        if once:
            return
        time.sleep(interval)


def open_hub() -> None:
    HUB_TRIGGER.write_text(json.dumps({"tab": "threads", "ts": time.time()}) + "\n")


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------

def _prompt_arg(v: str | None) -> str:
    if v == "-":
        return sys.stdin.read()
    return v or ""


def _human_list(ts: list[dict[str, Any]]) -> None:
    if not ts:
        print("No AI threads yet. Start one: obuntu-ai threads new --project ~/code/app --prompt \"fix the failing test\"")
        return
    for t in ts:
        flag = f"  ! {t['needs_user']}" if t.get("needs_user") else ""
        print(f"{t['id']}  [{t['status']}]  {t['provider_label']}{(' · ' + t['model']) if t.get('model') else ''}{flag}")
        print(f"  {t['title']}  ·  {t['project']}  ·  {t['sandbox_kind']}")


def main(argv: list[str] | None = None) -> int:
    ap_ = argparse.ArgumentParser(prog="obuntu-ai threads", description="Obuntu AI threads: several AI coding "
                                  "threads at once, routed across your providers and accounts, sandboxed.")
    sub = ap_.add_subparsers(dest="cmd")
    ls = sub.add_parser("list", help="All threads")
    ls.add_argument("--json", action="store_true")
    ls.add_argument("--all", action="store_true", help="include archived threads")
    sh = sub.add_parser("show", help="One thread with its events")
    sh.add_argument("id")
    sh.add_argument("--json", action="store_true")
    nw = sub.add_parser("new", aliases=["start"], help="Start a thread")
    nw.add_argument("words", nargs="*", help=argparse.SUPPRESS)
    nw.add_argument("--project", "--cwd", "-C", dest="project")
    nw.add_argument("--prompt", help="text, or - to read stdin")
    nw.add_argument("--provider", "-p", default="auto")
    nw.add_argument("--account", "-a")
    nw.add_argument("--model", "-m")
    g = nw.add_mutually_exclusive_group()
    g.add_argument("--sandbox", dest="workspace", action="store_const", const="sandbox")
    g.add_argument("--direct", dest="workspace", action="store_const", const="direct")
    nw.add_argument("--mode", choices=("edit", "plan"))
    nw.add_argument("--job")
    nw.add_argument("--pin", action="store_true")
    nw.add_argument("--title")
    nw.add_argument("--group")
    nw.add_argument("--orchestrate", action="store_true", help="the AI may hand sub-tasks to helper threads")
    nw.add_argument("--tier", choices=("off", "auto") + rt.TIERS_ORDER, help="model size: cheapest capable first")
    nw.add_argument("--json", action="store_true")
    nw.add_argument("--wait", action="store_true", help="run in the foreground until it ends")
    nw.add_argument("--open", action="store_true", help="also open the Threads tab")
    sd = sub.add_parser("send", aliases=["reply"], help="Next message in a thread")
    sd.add_argument("id")
    sd.add_argument("words", nargs="*", help=argparse.SUPPRESS)
    sd.add_argument("--prompt")
    sd.add_argument("--json", action="store_true")
    for name in ("switch", "pin"):
        x = sub.add_parser(name, aliases=["handoff"] if name == "switch" else [],
                           help="Move a thread now" if name == "switch" else "Keep a thread on one provider/account")
        x.add_argument("id")
        x.add_argument("--provider", "-p")
        x.add_argument("--account", "-a")
        x.add_argument("--model", "-m")
        x.add_argument("--json", action="store_true")
        if name == "pin":
            x.add_argument("--unpin", action="store_true")
    for name in ("stop", "apply", "discard", "delete"):
        x = sub.add_parser(name, aliases=["remove"] if name == "delete" else [])
        x.add_argument("id")
        x.add_argument("--json", action="store_true")
    dg = sub.add_parser("delegate", aliases=["spawn-child"], help="Start a sub-thread of a thread")
    dg.add_argument("id")
    dg.add_argument("words", nargs="*", help=argparse.SUPPRESS)
    dg.add_argument("--prompt")
    dg.add_argument("--provider", "-p", default="auto")
    dg.add_argument("--account", "-a")
    dg.add_argument("--model", "-m")
    dg.add_argument("--tier", choices=("auto", "off") + rt.TIERS_ORDER)
    dg.add_argument("--mode", choices=("edit", "plan"))
    dg.add_argument("--title")
    dg.add_argument("--group")
    dg.add_argument("--json", action="store_true")
    for name in ("queue", "steer"):
        x = sub.add_parser(name, help="Send after this run ends" if name == "queue" else "Interrupt and continue")
        x.add_argument("id")
        x.add_argument("words", nargs="*", help=argparse.SUPPRESS)
        x.add_argument("--prompt")
        x.add_argument("--json", action="store_true")
    cn = sub.add_parser("cancel", help="Stop a thread and its sub-threads")
    cn.add_argument("id")
    cn.add_argument("--no-children", action="store_true")
    cn.add_argument("--json", action="store_true")
    for name in ("retry", "archive", "unarchive"):
        x = sub.add_parser(name, aliases=["escalate"] if name == "retry" else [])
        x.add_argument("id")
        x.add_argument("--json", action="store_true")
    st = sub.add_parser("settle", help="Archive a finished thread and free its sandbox")
    st.add_argument("id")
    st.add_argument("--force", action="store_true")
    st.add_argument("--json", action="store_true")
    gr = sub.add_parser("group", help="Put a thread (and its sub-threads) in a group; no name removes it")
    gr.add_argument("id")
    gr.add_argument("name", nargs="?", default="")
    gr.add_argument("--json", action="store_true")
    gs = sub.add_parser("groups", help="Thread groups")
    gs.add_argument("--json", action="store_true")
    im = sub.add_parser("import", help="Import sessions from another AI CLI (read-only, you choose)")
    im.add_argument("--from", dest="src", required=True, choices=("claude", "codex", "gemini", "grok", "opencode"))
    im.add_argument("--list", action="store_true", help="only list what can be imported")
    im.add_argument("--id", action="append", dest="ids", help="session id to import (repeatable); none = all listed")
    im.add_argument("--all", action="store_true", help="import every listed session")
    im.add_argument("--project", help="only sessions from this folder")
    im.add_argument("--limit", type=int, default=200)
    im.add_argument("--root", help="the CLI's own folder (default: its usual place in your home)")
    im.add_argument("--json", action="store_true")
    df = sub.add_parser("diff", help="Changes in a thread's sandbox")
    df.add_argument("id")
    df.add_argument("--json", action="store_true")
    w = sub.add_parser("watch", help="Stream events as JSON lines")
    w.add_argument("--jsonl", action="store_true")
    w.add_argument("--interval", type=float, default=0.3)
    pv = sub.add_parser("providers", help="Providers x accounts that can take threads")
    pv.add_argument("--json", action="store_true")
    sub.add_parser("accounts", help="Accounts (same as obuntu-ai accounts --json)").add_argument("--json", action="store_true")
    sub.add_parser("open", help="Open the Threads tab in the AI Hub")
    sv = sub.add_parser("_supervise")
    sv.add_argument("id")
    a = ap_.parse_args(argv)
    emit = lambda obj: print(json.dumps(obj))  # noqa: E731
    try:
        cmd = a.cmd
        if cmd == "_supervise":
            return Supervisor(a.id).run()
        if cmd in (None, "list"):
            ts = list_threads(include_archived=getattr(a, "all", False))
            emit(ts) if getattr(a, "json", False) else _human_list(ts)
        elif cmd == "show":
            emit(public(_get(a.id), full=True, tail=20))
        elif cmd in ("new", "start"):
            prompt = _prompt_arg(a.prompt) or " ".join(a.words) or ("" if sys.stdin.isatty() else sys.stdin.read())
            t = new(prompt, a.project, a.provider, a.account, a.model, a.workspace, a.mode, a.pin, a.job, a.title,
                    spawn=not a.wait, group=a.group, tier=a.tier,
                    extra={"orchestrate": True} if a.orchestrate else None)
            if a.open:
                open_hub()
            if a.wait:
                Supervisor(t["id"], in_process=True).run()
                t = store.load(t["id"]) or t
                emit({"id": t["id"], "status": t["status"]})
                return 0 if t["status"] == "done" else 1
            emit({"id": t["id"]})
        elif cmd in ("delegate", "spawn-child"):
            t = orchestra.delegate(a.id, _prompt_arg(a.prompt) or " ".join(a.words), a.provider, a.account, a.model,
                                   a.tier, a.title, a.mode, a.group)
            emit({"id": t["id"], "parent": a.id, "tier": t.get("tier")})
        elif cmd == "queue":
            emit({"ok": True, **orchestra.queue(a.id, _prompt_arg(a.prompt) or " ".join(a.words))})
        elif cmd == "steer":
            emit({"ok": True, **orchestra.steer(a.id, _prompt_arg(a.prompt) or " ".join(a.words))})
        elif cmd == "cancel":
            emit({"ok": True, **orchestra.cancel(_get(a.id)["id"], cascade=not a.no_children)})
        elif cmd in ("retry", "escalate"):
            t = orchestra.escalate(a.id)
            emit({"ok": True, "tier": t.get("tier")})
        elif cmd in ("archive", "unarchive"):
            emit({"ok": True, **orchestra.archive(a.id, on=cmd == "archive")})
        elif cmd == "settle":
            emit({"ok": True, **orchestra.settle(a.id, force=a.force)})
        elif cmd == "group":
            emit({"ok": True, **orchestra.set_group(a.id, a.name)})
        elif cmd == "groups":
            emit(orchestra.groups())
        elif cmd == "import":
            from ai.tasks import importers
            emit(importers.run_cli(a.src, list_only=a.list, ids=a.ids, import_all=a.all, project=a.project,
                                   limit=a.limit, root=a.root))
        elif cmd in ("send", "reply"):
            send(a.id, _prompt_arg(a.prompt) or " ".join(a.words))
            emit({"ok": True})
        elif cmd in ("switch", "handoff"):
            switch(a.id, a.provider, a.account, a.model)
            emit({"ok": True})
        elif cmd == "pin":
            pin(a.id, a.provider, a.account, a.model, unpin=a.unpin)
            emit({"ok": True})
        elif cmd == "stop":
            emit({"ok": True, "status": stop(a.id).get("status")})
        elif cmd == "apply":
            emit({"ok": True, **apply(a.id)})
        elif cmd == "discard":
            emit({"ok": True, **discard(a.id)})
        elif cmd in ("delete", "remove"):
            delete(a.id)
            emit({"ok": True})
        elif cmd == "diff":
            emit(diff(a.id))
        elif cmd == "watch":
            watch(interval=max(0.1, a.interval))
        elif cmd == "providers":
            emit(providers())
        elif cmd == "accounts":
            emit(accounts_json())
        elif cmd == "open":
            open_hub()
            emit({"ok": True})
        return 0
    except (Error, orchestra.Error, ValueError, RuntimeError) as e:
        emit({"error": str(e)})
        return 1
    except KeyboardInterrupt:
        return 0
    except BrokenPipeError:
        return 0


def accounts_main(argv: list[str] | None = None) -> int:
    """`obuntu-ai accounts [--json]`."""
    rows = accounts_json()
    if argv and "--json" in argv:
        print(json.dumps(rows))
    else:
        for r in rows:
            s = {True: "signed in", False: "signed out", None: "unknown"}[r["signed_in"]]
            print(f"{r['id']:24s} {r['label'] or '':28s} {s}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
