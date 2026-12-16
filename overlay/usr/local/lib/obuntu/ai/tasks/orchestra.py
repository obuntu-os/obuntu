#!/usr/bin/env python3
"""Obuntu AI threads: orchestration. Several threads at once, threads that start
sub-threads, groups, and tidy-up.

  * A thread can delegate a sub-task (`delegate`): the child is an ordinary thread with
    its own sandbox, provider and model, linked by `parent`. By default it starts on the
    cheapest model that can do the job (local -> small -> medium -> large, see
    route.pick_tier) and moves up only on a retry (`escalate`).
  * When the child ends, its result goes back to the parent as a `child` event. A parent
    that finished its own turn while children were still working is "waiting"; when the
    last child reports, the parent continues with all the results (up to 3 automatic
    resumes). A parent that is still running gets each result through its inbox.
  * `queue` adds a message that is sent when the current run ends; `steer` interrupts the
    run now and continues with the message; `cancel` stops a thread and its sub-threads.
  * `settle` archives a finished thread (and its finished sub-threads) and frees its sandbox.
  * Token counts are counts only (in / out, estimated when the CLI doesn't say).

Everything is stored in the thread files (ai.tasks.store); nothing here talks to a
network. Limits: [tasks] max_children, max_depth in ai-usage.toml.
"""
from __future__ import annotations

import contextlib
import os
import shutil
import time
from typing import Any

from ai import usage as au
from ai.tasks import route as rt
from ai.tasks import store

MAX_AUTO_RESUMES = 3
RESULT_CHARS = 1500
REPORT_HINT = ("\n\nWhen you finish, end with a short report for the thread that asked you: what you did, "
               "what changed, and anything it must know.")


class Error(ValueError):
    pass


def _cli():
    from ai.tasks import cli
    return cli


def _get(tid: str) -> dict[str, Any]:
    return _cli()._get(tid)


def _spawn(tid: str) -> None:
    if not os.environ.get("OBUNTU_AI_TASKS_NO_SPAWN"):
        from ai.tasks import runner
        runner.spawn(tid)


# ---- the tree ---------------------------------------------------------------------------

def child_index(tasks: list[dict[str, Any]] | None = None) -> dict[str, list[dict[str, Any]]]:
    out: dict[str, list[dict[str, Any]]] = {}
    for t in sorted(tasks if tasks is not None else store.all_tasks(), key=lambda x: x.get("created") or ""):
        if t.get("parent"):
            out.setdefault(t["parent"], []).append(t)
    return out


def descendants(tid: str, idx: dict[str, list[dict[str, Any]]] | None = None) -> list[dict[str, Any]]:
    idx = idx if idx is not None else child_index()
    out: list[dict[str, Any]] = []
    stack = list(idx.get(tid, []))
    seen = {tid}
    while stack:
        t = stack.pop(0)
        if t["id"] in seen:
            continue
        seen.add(t["id"])
        out.append(t)
        stack.extend(idx.get(t["id"], []))
    return out


def depth_of(t: dict[str, Any]) -> int:
    d, seen = 0, {t["id"]}
    while t.get("parent") and t["parent"] not in seen:
        seen.add(t["parent"])
        t = store.load(t["parent"]) or {}
        if not t:
            break
        d += 1
    return d


def is_active(t: dict[str, Any]) -> bool:
    return t.get("status") in store.ACTIVE or t.get("status") == "waiting"


def tokens_total(t: dict[str, Any], idx: dict[str, list[dict[str, Any]]] | None = None) -> dict[str, Any]:
    """This thread's token counts plus all its sub-threads' (counts only)."""
    tin = tout = 0
    est = False
    for x in [t] + descendants(t["id"], idx):
        k = x.get("tokens") or {}
        tin += int(k.get("in", 0))
        tout += int(k.get("out", 0))
        est = est or bool(k.get("estimated"))
    return {"in": tin, "out": tout, "estimated": est}


def add_tokens(t: dict[str, Any], tin: int, tout: int, exact: bool) -> None:
    k = t.setdefault("tokens", {"in": 0, "out": 0, "estimated": False})
    k["in"] = int(k.get("in", 0)) + int(tin)
    k["out"] = int(k.get("out", 0)) + int(tout)
    k["estimated"] = bool(k.get("estimated")) or not exact


# ---- sub-threads ------------------------------------------------------------------------

def delegate(parent_id: str, prompt: str, provider: str | None = None, account: str | None = None,
             model: str | None = None, tier: str | None = None, title: str | None = None,
             mode: str | None = None, group: str | None = None, spawn: bool = True) -> dict[str, Any]:
    """Start a sub-thread of `parent_id` on the same project. Cheapest capable model unless you
    name a provider/model or a size (local|small|medium|large)."""
    cli = _cli()
    parent = _get(parent_id)
    prompt = (prompt or "").strip()
    if not prompt:
        raise Error("describe the sub-task first")
    if parent.get("archived"):
        raise Error("that thread is archived")
    if parent.get("cancelled"):
        raise Error("that thread was cancelled")
    c = rt.cfg()
    if depth_of(parent) + 1 > int(c["max_depth"]):
        raise Error(f"sub-threads may nest {c['max_depth']} levels deep at most")
    if len(child_index().get(parent["id"], [])) >= int(c["max_children"]):
        raise Error(f"a thread may start {c['max_children']} sub-threads at most")
    if tier is not None and tier not in ("auto", "off") + rt.TIERS_ORDER:
        raise Error("size is auto, local, small, medium or large")
    named = provider not in (None, "", "auto") or bool(model)
    t = cli.new(prompt + REPORT_HINT, project=parent.get("project"), provider=provider, account=account,
                model=model, workspace=parent.get("workspace_mode"), mode=mode or parent.get("mode"),
                title=title or prompt.splitlines()[0].strip()[:80], spawn=False,
                extra={"parent": parent["id"], "group": group or parent.get("group"),
                       "tier": tier or ("off" if named else "auto")})
    if parent.get("status") == "done" and not store.supervisor_alive(parent):
        with store.lock():                       # an idle parent waits for the report, then continues by itself
            cur = store.load(parent["id"]) or parent
            if cur.get("status") == "done":
                store.set_status(cur, "waiting", "waiting for 1 sub-thread")
                store.save(cur)
    if spawn:
        _spawn(t["id"])
    return t


def result_text(t: dict[str, Any]) -> str:
    """What a parent sees of a finished sub-thread."""
    last = next((e for e in reversed(t.get("events", [])) if e["kind"] == "assistant"), None)
    body = ((last or {}).get("text") or "").strip()
    who = rt.provider_label(t.get("key")) + (f" · {t['model']}" if t.get("model") else "")
    st = {"done": "finished", "failed": "failed", "stopped": "was stopped", "limited": "hit its limit"}.get(
        t.get("status") or "", t.get("status") or "ended")
    head = f"Sub-thread “{t.get('title')}” {st}" + (f" ({who})" if t.get("key") else "")
    if t.get("status") != "done" and t.get("reason"):
        head += f": {t['reason']}"
    return head + (":\n" + body[-RESULT_CHARS:] if body else ".")


def handback(t: dict[str, Any]) -> None:
    """A sub-thread ended: give its result to the parent."""
    pid = t.get("parent")
    parent = store.load(pid) if pid else None
    if not parent:
        return
    data = {"child": t["id"], "child_status": t.get("status"), "provider": t.get("provider"),
            "model": t.get("model"), "tokens": t.get("tokens"), "pending": True}
    text = result_text(t)
    if parent.get("status") in store.ACTIVE and store.supervisor_alive(parent):
        store.inbox_push(pid, {"kind": "child", "text": text, "data": data})      # its helper writes it
        return
    with store.lock():
        parent = store.load(pid) or parent
        store.add_event(parent, "child", text, **data)
        store.save(parent)
    maybe_resume(pid)


def maybe_resume(tid: str) -> bool:
    """A parent that finished while sub-threads worked continues once all of them reported."""
    t = store.load(tid)
    if not t or t.get("status") not in ("waiting", "done") or t.get("cancelled"):
        return False
    if not any(e["kind"] == "child" and e["data"].get("pending") for e in t.get("events", [])):
        return False
    if any(is_active(k) for k in child_index().get(tid, [])):
        return False
    if int(t.get("auto_resumes", 0)) >= MAX_AUTO_RESUMES:
        return False
    with store.lock():
        t = store.load(tid) or t
        t["auto_resumes"] = int(t.get("auto_resumes", 0)) + 1
        t["needs_user"] = None
        store.set_status(t, "queued", "sub-thread results are in")
        store.save(t)
    _spawn(tid)
    return True


def on_finish(tid: str) -> None:
    """Called by the helper when a run ends (after the thread file is saved)."""
    t = store.load(tid)
    if not t:
        return
    kids = child_index().get(tid, [])
    if t.get("status") == "done" and any(is_active(k) for k in kids):
        n = sum(1 for k in kids if is_active(k))
        store.set_status(t, "waiting", f"waiting for {n} sub-thread{'s' if n != 1 else ''}")
        store.save(t)
    elif t.get("status") == "done":
        maybe_resume(tid)
    if t.get("parent"):
        handback(t)


# ---- queue, steer, cancel, retry --------------------------------------------------------

def _live(t: dict[str, Any]) -> bool:
    return t.get("status") in store.ACTIVE and store.supervisor_alive(t)


def queue(tid: str, text: str) -> dict[str, Any]:
    """Send `text` when the current run ends (or now when the thread is idle)."""
    t = _get(tid)
    text = (text or "").strip()
    if not text:
        raise Error("write a message first")
    if _live(t):
        store.inbox_push(t["id"], {"kind": "queue", "text": text})
        return {"queued": True, "id": t["id"]}
    _cli().send(t["id"], text)
    return {"queued": False, "id": t["id"]}


def steer(tid: str, text: str) -> dict[str, Any]:
    """Interrupt the running thread now and continue with `text` (same session where possible)."""
    t = _get(tid)
    text = (text or "").strip()
    if not text:
        raise Error("write a message first")
    if _live(t):
        store.inbox_push(t["id"], {"kind": "steer", "text": text})
        return {"steered": True, "id": t["id"]}
    _cli().send(t["id"], text)
    return {"steered": False, "id": t["id"]}


def cancel(tid: str, cascade: bool = True) -> dict[str, Any]:
    """Stop a thread and (default) everything it started."""
    cli = _cli()
    t = _get(tid)
    victims = [t] + (descendants(t["id"]) if cascade else [])
    stopped = []
    for v in victims:
        v = store.load(v["id"]) or v
        if v.get("status") in store.ACTIVE:
            cli.stop(v["id"], cancel=True)
        elif v.get("status") == "waiting":
            with store.lock():
                v = store.load(v["id"]) or v
                store.set_status(v, "stopped", "cancelled by you")
                store.save(v)
        else:
            continue
        v = store.load(v["id"]) or v
        if not store.supervisor_alive(v):        # a live helper records the flag itself when it stops
            v["cancelled"] = True
            v["needs_user"] = None
            store.save(v)
        stopped.append(v["id"])
    return {"cancelled": stopped}


def escalate(tid: str, spawn: bool = True) -> dict[str, Any]:
    """Run an ended thread again one model size up (after a failure or a weak answer)."""
    t = _get(tid)
    if _live(t) or t.get("status") == "waiting":
        raise Error("wait for the thread to finish (or stop it) first")
    cur = t.get("tier") if t.get("tier") in rt.TIERS_ORDER else rt.pick_tier(
        t.get("job") or "coding", au.estimate_tokens(t.get("prompt", "")), t.get("prompt", ""))
    t["tier"] = rt.next_tier(cur)
    t["model_pref"] = None
    t["force_key"] = None
    t["needs_user"] = None
    t["cancelled"] = False
    t["handoff_reason"] = f"retrying on a larger model ({t['tier']})"
    store.set_status(t, "queued", f"retrying on a larger model ({t['tier']})")
    store.save(t)
    if spawn:
        _spawn(t["id"])
    return t


# ---- groups, archive, settle ------------------------------------------------------------

def set_group(tid: str, name: str | None, with_children: bool = True) -> dict[str, Any]:
    name = (name or "").strip()[:60] or None
    t = _get(tid)
    changed = [t] + (descendants(t["id"]) if with_children else [])
    for v in changed:
        v = store.load(v["id"]) or v
        if v.get("status") in store.ACTIVE and store.supervisor_alive(v):
            store.inbox_push(v["id"], {"kind": "group", "text": name or ""})    # its helper saves it
        else:
            v["group"] = name
            store.save(v)
    return {"group": name, "threads": [v["id"] for v in changed]}


def groups(tasks: list[dict[str, Any]] | None = None) -> list[dict[str, Any]]:
    out: dict[str, dict[str, Any]] = {}
    for t in tasks if tasks is not None else store.all_tasks():
        g = t.get("group")
        if not g or t.get("archived"):
            continue
        row = out.setdefault(g, {"name": g, "threads": [], "running": 0, "waiting": 0, "failed": 0, "done": 0})
        row["threads"].append(t["id"])
        row[store.state_of(t)] += 1
    return sorted(out.values(), key=lambda r: r["name"].lower())


def archive(tid: str, on: bool = True, with_children: bool = True) -> dict[str, Any]:
    """Hide a finished thread from the list (kept on disk until you delete it)."""
    t = _get(tid)
    victims = [t] + (descendants(t["id"]) if with_children else [])
    if on and any(is_active(v) for v in victims):
        raise Error("stop the thread (and its sub-threads) before archiving")
    for v in victims:
        v = store.load(v["id"]) or v
        v["archived"] = au.iso(time.time()) if on else None
        store.save(v)
    return {"archived": on, "threads": [v["id"] for v in victims]}


def settle(tid: str, force: bool = False) -> dict[str, Any]:
    """Archive a finished thread and its sub-threads and free their sandboxes. Refuses while
    a sandbox still has changes you haven't applied or discarded (unless force)."""
    from ai.tasks import sandbox as sbx
    t = _get(tid)
    victims = [t] + descendants(t["id"])
    if any(is_active(v) for v in victims):
        raise Error("stop the thread (and its sub-threads) before settling")
    if not force:
        for v in victims:
            d: dict[str, Any] = {}
            with contextlib.suppress(Exception):
                d = sbx.diff(v.get("workspace") or {}, max_patch=0)
            if d.get("files"):
                raise Error(f"“{v.get('title')}” has changes you haven't applied: apply or discard them first")
    freed = 0
    for v in victims:
        v = store.load(v["id"]) or v
        if (v.get("workspace") or {}).get("kind") in ("worktree", "copy"):
            with contextlib.suppress(Exception):
                sbx.drop(v["workspace"])
                shutil.rmtree(v["workspace"].get("path") or "", ignore_errors=True)
                v["workspace"] = {"kind": "settled", "ready": False}
                freed += 1
        v["archived"] = au.iso(time.time())
        v["needs_user"] = None
        store.save(v)
    return {"settled": [v["id"] for v in victims], "sandboxes_freed": freed}
