#!/usr/bin/env python3
"""Obuntu AI threads: the runner. One helper process per running thread: it picks the
provider/account (ai.tasks.route.decide), runs the CLI headless in the thread's folder,
turns its output into events, watches for limits and hands off with the context.

Context travels in one of two ways:
  * native  : same CLI and account (Claude Code): `--resume <session>`; a model change
              on the same account also resumes (`--model`)
  * replay  : another account or provider: the original request, the recent turns and
              the end of the activity log, as a handoff prompt. Session files live in
              each account's own config dir, so replay is what works across accounts.
"""
from __future__ import annotations

import contextlib
import json
import os
import pathlib
import queue
import re
import shutil
import signal
import subprocess
import sys
import threading
import time
import uuid
from typing import Any

from ai import usage as au
from ai.tasks import orchestra
from ai.tasks import route as rt
from ai.tasks import sandbox as sbx
from ai.tasks import store

SOURCE = "ai-tasks"
HANDOFF_ON = ("rate_limit", "quota", "overloaded", "auth")
# Strong signals only, so a model talking *about* rate limits doesn't trigger a handoff
LIVE_LIMIT = re.compile(
    r"usage limit (?:reached|exceeded)|hit your (?:usage )?limit|limit reached\|\d{9,}|resource_exhausted|"
    r"quota exceeded|exceeded your current quota|insufficient_quota|out of credits|"
    r"\b429\b.{0,60}(?:too many|rate|quota|exhaust)|too many requests|rate.?limit(?:ed| exceeded| reached)", re.I)
RESUME_FAILED = re.compile(r"no conversation found|session .{0,40}not found|could not (?:find|resume)", re.I)


# ---- commands --------------------------------------------------------------------------

def _ollama_url() -> str:
    try:
        from ai import providers as ap  # type: ignore
        return str(ap.load_policy().get("ollama_url") or "http://127.0.0.1:11434").rstrip("/")
    except Exception:
        return "http://127.0.0.1:11434"


def uses_claude_cli(pid: str) -> bool:
    return pid == "claude-sub" or (pid == "ollama" and bool(shutil.which("claude")))


def build_cmd(pid: str, model: str | None, mode: str, prompt: str, cwd: str,
              session: str | None = None, resume: bool = False) -> dict[str, Any]:
    """argv, stdin text, extra env and output format for one headless run."""
    plan = mode == "plan"
    env: dict[str, str] = {}
    stdin: str | None = None
    fmt = "text"
    if uses_claude_cli(pid):
        argv = ["claude", "-p", "--output-format", "stream-json", "--verbose",
                "--permission-mode", "plan" if plan else "acceptEdits"]
        if model:
            argv += ["--model", model]
        if session:
            argv += ["--resume", session] if resume else ["--session-id", session]
        stdin, fmt = prompt, "claude-stream"
        if pid == "ollama":   # Claude Code's harness on a local model (Ollama's Anthropic API)
            env = {"ANTHROPIC_BASE_URL": _ollama_url(), "ANTHROPIC_AUTH_TOKEN": "ollama", "ANTHROPIC_API_KEY": "ollama"}
    elif pid == "ollama":
        argv, stdin = ["ollama", "run", model or "llama3.2"], prompt
    elif pid == "grok-sub":     # Grok Build: -p reads the prompt from stdin; --cwd is its working folder
        argv = ["grok", "--cwd", cwd, "-p", "--permission-mode", "plan" if plan else "acceptEdits"]
        if model:
            argv += ["-m", model]
        stdin = prompt
    elif pid in ("codex-sub", "openai"):     # openai = the same CLI, signed in with an API key
        argv = ["codex", "exec", "--skip-git-repo-check", "--color", "never",
                "--sandbox", "read-only" if plan else "workspace-write", "-C", cwd]
        if model:
            argv += ["-m", model]
        argv.append("-")
        stdin = prompt
    elif pid == "gemini-sub":
        argv = ["gemini", "--skip-trust", "--approval-mode", "plan" if plan else "auto_edit", "-o", "text"]
        if model:
            argv += ["-m", model]
        argv += ["-p", prompt]
    elif pid == "antigravity-sub":
        argv = ["agy", "--mode", "plan" if plan else "accept-edits", "--disable-slash-commands"]
        if model:
            argv += ["--model", model]
        argv += ["-p", prompt]
    elif pid == "opencode-sub":
        argv = ["opencode", "run"] + (["-m", model] if model else []) + ["--", prompt]
    else:
        raise ValueError(f"{pid} can't run threads")
    return {"argv": argv, "stdin": stdin, "env": env, "fmt": fmt}


def provider_env(pid: str) -> dict[str, str]:
    """Secrets a CLI needs that live in the keyring, not in its own sign-in. Never logged or stored."""
    try:
        from ai import providers as ap  # type: ignore
        if pid == "openai":
            k = ap.get_api_key("openai")
            return {"CODEX_API_KEY": k, "OPENAI_API_KEY": k} if k else {}
        if pid == "grok-sub" and not os.environ.get("XAI_API_KEY"):
            home = pathlib.Path(os.environ.get("GROK_HOME") or pathlib.Path.home() / ".grok")
            if not (home / "auth.json").is_file():          # not signed in: use a saved xAI key instead
                k = ap.get_api_key("xai")
                return {"XAI_API_KEY": k} if k else {}
    except Exception:  # noqa: BLE001
        pass
    return {}


def _short_input(inp: Any) -> str:
    if not isinstance(inp, dict):
        return ""
    for k in ("file_path", "path", "command", "pattern", "url", "description", "query"):
        v = inp.get(k)
        if isinstance(v, str) and v:
            return v.splitlines()[0][:140]
    return ""


class ClaudeStream:
    """Claude Code's --output-format stream-json -> readable lines + tool events."""

    def __init__(self) -> None:
        self.result: str | None = None
        self.is_error = False
        self.tokens = (0, 0)
        self.texts: list[str] = []
        self.tools: list[tuple[str, str]] = []

    def feed(self, line: str) -> list[str]:
        try:
            ev = json.loads(line)
        except ValueError:
            return [line]
        if not isinstance(ev, dict):
            return []
        typ = ev.get("type")
        if typ == "system" and ev.get("subtype") == "init":
            return [f"· started ({ev.get('model') or 'model'})"]
        if typ == "assistant":
            out = []
            for c in ((ev.get("message") or {}).get("content") or []):
                if c.get("type") == "text" and c.get("text"):
                    self.texts.append(str(c["text"]))
                    out.extend(str(c["text"]).splitlines())
                elif c.get("type") == "tool_use":
                    arg = _short_input(c.get("input"))
                    self.tools.append((str(c.get("name") or "tool"), arg))
                    out.append(f"→ {c.get('name', 'tool')}" + (f" {arg}" if arg else ""))
            return out
        if typ == "result":
            self.result = str(ev.get("result") or "")
            self.is_error = bool(ev.get("is_error")) or ev.get("subtype") not in (None, "success")
            u = ev.get("usage") or {}
            tin = int(u.get("input_tokens") or 0) + int(u.get("cache_creation_input_tokens") or 0)
            self.tokens = (tin, int(u.get("output_tokens") or 0))
            return ["✗ " + (self.result or str(ev.get("subtype") or "error"))[:400]] if self.is_error else ["✓ done"]
        return []


# ---- prompts ---------------------------------------------------------------------------

def build_prompt(t: dict[str, Any], why: str = "", native: bool = False) -> str:
    """native: the CLI resumes its own session, send only what's new. Otherwise replay
    the original request, the recent turns and the end of the activity log."""
    evs = t.get("events", [])
    pending = store.pending_user(t)
    ran = any(e["kind"] == "assistant" for e in evs) or any(a.get("kind") for a in t.get("attempts", []))
    if not ran:
        first = "\n\n".join(pending) if pending else t["prompt"]
        if t.get("orchestrate"):
            first += ("\n\nYou may hand a self-contained sub-task to a cheaper helper thread by running: "
                      "obuntu-ai threads delegate \"$OBUNTU_THREAD_ID\" --prompt \"<the sub-task>\" --json . "
                      "Its report comes back to you as a message when it finishes; don't wait for it, "
                      "finish your own part and end your turn.")
        return first
    if native:
        if pending:
            return "\n\n".join(pending)
        return f"Continue the task ({why}). Check what is already done before changing anything." if why \
            else "Continue and finish the task."
    prev = next((a for a in reversed(t.get("attempts", [])) if a.get("kind")), {})
    head = [f"You are taking over a conversation another AI assistant ({rt.provider_label(prev.get('key'))}) was "
            f"having about the project in this folder: {t['cwd']}. Reason for the switch: {why}." if why else
            f"You are continuing a conversation about the project in this folder: {t['cwd']}.",
            "Files here may already contain changes from that work: look at the current state first "
            "(for example git status and git diff) and don't redo finished work."]
    parts = ["\n".join(head), "ORIGINAL REQUEST:\n" + t["prompt"]]
    turns = []
    for e in [e for e in evs if e["kind"] in ("user", "assistant") and not e["data"].get("pending")][-8:]:
        who = "USER" if e["kind"] == "user" else f"ASSISTANT ({rt.provider_label(e['data'].get('key'))})"
        turns.append(f"{who}:\n{e['text'][:1500]}")
    if turns:
        parts.append("CONVERSATION SO FAR (most recent turns):\n" + "\n\n".join(turns))
    tr = store.activity_tail(t["id"]).strip()
    if tr:
        parts.append("RECENT ACTIVITY (end of the tool log):\n" + tr)
    if pending:
        parts.append("NEW MESSAGE FROM THE USER:\n" + "\n\n".join(pending))
        parts.append("Answer the new message, using the context above. If you change files, end with a short summary.")
    else:
        parts.append("Continue from where it left off and finish the original request. "
                     "End with a short summary of what changed.")
    return "\n\n".join(parts)


# ---- notifications ("Something needs you", like Pilot's hand-offs) ---------------------

def notify(t: dict[str, Any], title: str, body: str) -> None:
    if os.environ.get("OBUNTU_AI_TASKS_NOTIFY") == "0" or not rt.cfg()["notify"]:
        return
    exe = shutil.which("notify-send")
    if exe:
        with contextlib.suppress(OSError):
            subprocess.Popen([exe, "-a", "Obuntu AI", "-u", "normal", "-h", f"string:x-obuntu-ai-thread:{t['id']}",
                              title, body[:300]], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                             start_new_session=True)


# ---- the helper ------------------------------------------------------------------------

class Supervisor:
    def __init__(self, tid: str, in_process: bool = False) -> None:
        self.tid = tid
        self.in_process = in_process
        self.stop_flag = False
        self.cancel = False
        self.child: subprocess.Popen | None = None

    def control(self) -> dict[str, Any] | None:
        p = store.task_dir(self.tid) / "control.json"
        try:
            d = json.loads(p.read_text())
            p.unlink()
            if isinstance(d, dict) and d.get("action") == "stop" and d.get("cancel"):
                self.cancel = True
            return d if isinstance(d, dict) else None
        except (OSError, ValueError):
            return None

    def log(self, text: str) -> None:
        store.append_private(store.task_dir(self.tid) / "output.log", store.redact(text))

    def drain_inbox(self, t: dict[str, Any]) -> list[dict[str, Any]]:
        """Messages that arrived while this helper runs (queue, steer, sub-thread results, group)."""
        got = store.inbox_pop(self.tid)
        for it in got:
            kind, text = it.get("kind"), str(it.get("text") or "")
            if kind in ("queue", "steer") and text.strip():
                store.add_event(t, "user", text, pending=True, queued=kind == "queue", steered=kind == "steer")
            elif kind == "child":
                store.add_event(t, "child", text, **(it.get("data") if isinstance(it.get("data"), dict) else {}))
            elif kind == "group":
                t["group"] = text or None
        if got:
            store.save(t)
        return got

    def _kill_child(self) -> None:
        ch = self.child
        if not ch or ch.poll() is not None:
            return
        for sig, wait in ((signal.SIGTERM, 5.0), (signal.SIGKILL, 2.0)):
            with contextlib.suppress(OSError):
                os.killpg(ch.pid, sig)
            try:
                ch.wait(timeout=wait)
                return
            except subprocess.TimeoutExpired:
                continue

    def _prepare(self, t: dict[str, Any]) -> None:
        if (t.get("workspace") or {}).get("ready"):
            return
        if t.get("workspace_mode", "sandbox") != "sandbox":
            t["workspace"] = {"kind": "direct", "ready": True}
            t["cwd"] = t["project"]
            return
        store.set_status(t, "preparing", "making the sandbox")
        store.save(t)
        ws = sbx.prepare(t["project"], store.task_dir(self.tid) / "work", float(rt.cfg()["sandbox_max_mb"]))
        ws["ready"] = True
        t["workspace"] = ws
        t["cwd"] = sbx.cwd_of(ws)
        kind = "a git worktree" if ws["kind"] == "worktree" else "a private copy"
        store.add_event(t, "status", f"Working in a sandbox ({kind}); your folder changes only when you press Apply",
                        status="preparing", sandbox=ws["kind"])

    def run(self) -> int:
        t = store.load(self.tid)
        if not t:
            return 1
        t["supervisor_pid"] = os.getpid()
        t["_in_process"] = self.in_process
        force: str | None = t.pop("force_key", None)
        why_switch = t.pop("handoff_reason", "") or ""
        t["needs_user"] = None
        if t.get("status") not in store.ACTIVE:
            store.set_status(t, "queued", "starting")
        store.save(t)
        if not self.in_process:
            signal.signal(signal.SIGTERM, lambda *_: setattr(self, "stop_flag", True))
            signal.signal(signal.SIGHUP, lambda *_: setattr(self, "stop_flag", True))
        c = rt.cfg()
        try:
            self._prepare(t)
            store.save(t)
        except Exception as e:  # noqa: BLE001
            return self.finish("failed", f"couldn't make the sandbox: {e}", needs=True)
        avoid: set[str] = set()
        handoffs = 0
        last = next((a for a in reversed(t.get("attempts", [])) if a.get("kind")), {})
        prefer = None if (force or why_switch) else last.get("key")
        while True:
            while True:   # pick an account / provider; wait while every candidate is busy
                ctl = self.control() or {}
                if self.stop_flag or ctl.get("action") == "stop":
                    return self.finish("stopped", "stopped by you")
                if ctl.get("action") == "switch":
                    force = ctl.get("key")
                    why_switch = why_switch or (f"you switched it to {rt.provider_label(force)}" if force else "")
                with store.lock():
                    t = store.load(self.tid) or t
                    r = rt.decide(t.get("job") or "coding", au.estimate_tokens(t.get("prompt", "")),
                                  rt.gather(exclude=self.tid), avoid=avoid, force=force, prefer=prefer,
                                  pinned=t.get("pinned"), model_pref=t.get("model_pref"),
                                  tier=rt.resolve_tier(t))
                    if r["pick"]:
                        t.update(key=r["pick"], provider=r["provider"], account=r["account"], model=r["model"])
                        store.set_status(t, "starting", r["why"], key=r["pick"], model=r["model"])
                        store.save(t)
                        break
                    if not r["queue_reason"]:
                        st = "limited" if t.get("pinned") else "failed"
                        return self.finish(st, "No AI can take this thread now: " + r["why"], needs=True)
                    store.set_status(t, "queued", "waiting: " + r["queue_reason"])
                    store.save(t)
                time.sleep(float(os.environ.get("OBUNTU_AI_TASKS_POLL", "3")))
            key, pid, acct, model = r["pick"], r["provider"], r["account"], r["model"]
            sessions = t.setdefault("sessions", {})
            prev = next((a for a in reversed(t.get("attempts", [])) if a.get("kind")), None)
            native = bool(uses_claude_cli(pid) and sessions.get(key))
            if prev and (prev.get("key"), prev.get("model")) != (key, model):
                how = "native" if native else "replay"
                frm = rt.provider_label(prev.get("key")) + (f" · {prev['model']}" if prev.get("model") else "")
                to = rt.provider_label(key) + (f" · {model}" if model else "")
                note = why_switch or ("you chose it" if force else "continuing")
                store.add_event(t, "swap", f"Context swapped: {frm} → {to} ({note}); context: "
                                + ("same session, resumed" if native else "handoff summary + recent turns"),
                                frm=prev.get("key"), to=key, model=model, how=how, reason=note)
            session = sessions.get(key) if native else (str(uuid.uuid4()) if uses_claude_cli(pid) else None)
            prompt = build_prompt(t, why_switch, native=native)
            if prev:
                store.write_private(store.task_dir(self.tid) / f"handoff-{len(t.get('attempts', []))}.md", prompt)
            sent = [e["seq"] for e in t.get("events", []) if e["kind"] == "user" and e["data"].get("pending")]
            store.mark_sent(t)
            if session:
                sessions[key] = session
            store.save(t)
            out = self.attempt(t, key, pid, acct, model, prompt, c, session, native)
            t = store.load(self.tid) or t
            kind, detail = out["kind"], out["detail"]
            if kind == "ok":
                self.drain_inbox(t)
                if store.pending_user(t):                 # queued messages / sub-thread results: carry on
                    prefer, why_switch = key, ""
                    store.set_status(t, "starting", "continuing with a queued message")
                    store.save(t)
                    continue
                return self.finish("done", out.get("summary") or "finished")
            if kind == "steer":
                prefer, why_switch = key, ""
                store.set_status(t, "starting", "continuing with your message")
                store.save(t)
                continue
            if kind == "stop":
                return self.finish("stopped", "stopped by you")
            if kind == "timeout":
                return self.finish("failed", f"{rt.provider_label(key)}: {detail}", needs=True)
            if kind == "resume_failed":
                t.setdefault("sessions", {}).pop(key, None)   # replay the context on the same account
                for e in t.get("events", []):
                    if e["seq"] in sent:
                        e["data"]["pending"] = True
                store.save(t)
                why_switch = why_switch or "its saved session couldn't be resumed"
                prefer = key
                continue
            if kind == "switch":
                force = out.get("to")
                why_switch = f"you switched it to {rt.provider_label(force)}" if force else "you asked for another AI"
                if not force:
                    avoid.add(key)
                prefer = None
                store.set_status(t, "handing_off", why_switch)
                store.save(t)
                continue
            if kind in HANDOFF_ON:
                pinned = t.get("pinned")
                single = pinned == pid and len(rt.accounts(pid)) == 1
                if pinned and (pinned == key or single):
                    return self.finish("limited", f"{rt.provider_label(key)}: {detail}. Pinned, so it was not "
                                                  "moved: switch provider or unpin to continue.", needs=True)
                if handoffs >= int(c["max_handoffs"]):
                    return self.finish("failed", f"{rt.provider_label(key)}: {detail} (gave up after {handoffs} "
                                                 "handoffs)", needs=True)
                handoffs += 1
                avoid.add(key)
                force, prefer = (pid if pinned == pid else None), None
                why_switch = f"{rt.provider_label(key)} hit a limit ({detail})"
                t["handoffs"] = int(t.get("handoffs", 0)) + 1
                store.set_status(t, "handing_off", why_switch, frm=key, why=kind)
                store.save(t)
                self.log(f"\n── {rt.provider_label(key)} hit a limit ({detail}); moving on ──\n")
                continue
            store.add_event(t, "error", f"{rt.provider_label(key)}: {detail}", key=key, error_kind=kind)
            store.save(t)
            return self.finish("failed", f"{rt.provider_label(key)}: {detail}", needs=True)

    def finish(self, status: str, reason: str, needs: bool = False) -> int:
        t = store.load(self.tid) or {"id": self.tid}
        t["ended"] = au.iso(time.time())
        t["_in_process"] = False             # this helper is done: the thread is idle
        t["child_pid"] = None
        with contextlib.suppress(OSError, ValueError):       # SIGTERM can arrive before the control file is read
            if json.loads((store.task_dir(self.tid) / "control.json").read_text()).get("cancel"):
                self.cancel = True
        if self.cancel and status == "stopped":
            t["cancelled"], t["needs_user"] = True, None
        store.set_status(t, status, reason)
        title = t.get("title", "AI thread")
        if status == "done":
            d = {}
            with contextlib.suppress(Exception):
                d = sbx.diff(t.get("workspace") or {}, max_patch=0)
            n = len(d.get("files") or [])
            if n:
                msg = f"{n} file{'s' if n != 1 else ''} changed in the sandbox: review, then Apply or Discard"
                t["needs_user"] = msg
                store.add_event(t, "diff", msg, files=[{"path": f["path"], "status": f["status"]} for f in d["files"]][:50])
                notify(t, f"Ready to review: {title}", msg)
            else:
                notify(t, f"Thread finished: {title}", reason)
        elif needs:
            t["needs_user"] = reason
            store.add_event(t, "needs_user", f"Something needs you: {reason}")
            notify(t, f"Something needs you: {title}", reason)
        store.save(t)
        for it in store.inbox_pop(self.tid):      # a message that arrived as the run ended: start again
            if str(it.get("kind")) == "child":    # a sub-thread's report: kept; the parent continues if it can
                t = store.load(self.tid) or t
                store.add_event(t, "child", str(it.get("text") or ""), **(it.get("data") if isinstance(it.get("data"), dict) else {}))
                store.save(t)
            elif str(it.get("kind")) in ("queue", "steer") and str(it.get("text") or "").strip() and status != "stopped":
                t = store.load(self.tid) or t
                store.add_event(t, "user", str(it["text"]), pending=True, queued=True)
                t["needs_user"] = None
                store.set_status(t, "queued", "new message")
                store.save(t)
                if not self.in_process:
                    spawn(self.tid)
        with contextlib.suppress(Exception):
            orchestra.on_finish(self.tid)
        return 0 if status == "done" else 1

    def attempt(self, t: dict[str, Any], key: str, pid: str, acct: str | None, model: str | None, prompt: str,
                c: dict[str, Any], session: str | None, native: bool) -> dict[str, Any]:
        spec = build_cmd(pid, model, t.get("mode", "edit"), prompt, t["cwd"], session, resume=native)
        try:
            env = rt.account_env(pid, acct, dict(os.environ))
        except Exception as e:  # noqa: BLE001
            return {"kind": "auth", "detail": f"account {acct} isn't set up ({e})"}
        env.update(spec["env"])
        env.update(provider_env(pid))
        env["OBUNTU_THREAD_ID"] = self.tid
        self.log(f"\n── {rt.provider_label(key)}{(' · ' + model) if model else ''} · {time.strftime('%H:%M:%S')} ──\n")
        started = time.time()
        rec = {"key": key, "provider": pid, "account": acct, "model": model, "started": au.iso(started),
               "ended": None, "exit": None, "result": None, "kind": None, "resumed": native}
        t.setdefault("attempts", []).append(rec)
        t.update(key=key, provider=pid, account=acct, model=model)
        store.set_status(t, "running", f"{rt.provider_label(key)} is working" + (f" · {model}" if model else ""))
        try:
            self.child = subprocess.Popen(
                spec["argv"], cwd=t["cwd"], env=env, text=True, bufsize=1, errors="replace",
                stdin=subprocess.PIPE if spec["stdin"] is not None else subprocess.DEVNULL,
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
        except OSError as e:
            rec.update(ended=au.iso(time.time()), kind="unavailable", result=str(e)[:200])
            store.save(t)
            return {"kind": "unavailable", "detail": f"could not start {spec['argv'][0]}"}
        t["child_pid"] = self.child.pid
        store.save(t)
        q: queue.Queue = queue.Queue()

        def pump(stream, name):
            with contextlib.suppress(ValueError, OSError):
                for line in iter(stream.readline, ""):
                    q.put((name, line.rstrip("\n")))
            with contextlib.suppress(OSError):
                stream.close()
            q.put((name, None))

        threading.Thread(target=pump, args=(self.child.stdout, "out"), daemon=True).start()
        threading.Thread(target=pump, args=(self.child.stderr, "err"), daemon=True).start()
        if spec["stdin"] is not None:
            def feed():
                with contextlib.suppress(OSError, ValueError):
                    self.child.stdin.write(spec["stdin"])
                with contextlib.suppress(OSError, ValueError):
                    self.child.stdin.close()
            threading.Thread(target=feed, daemon=True).start()

        cs = ClaudeStream() if spec["fmt"] == "claude-stream" else None
        err_tail: list[str] = []
        out_all: list[str] = []
        open_streams, live_hit, user = 2, "", None
        timeout = float(c["timeout_min"]) * 60
        next_watch = time.time() + float(c["watch_interval"])
        tools_seen = 0
        dirty = False
        while open_streams or self.child.poll() is None:
            try:
                name, line = q.get(timeout=0.4)
                if line is None:
                    open_streams -= 1
                    continue
                if name == "out" and cs:
                    shown = cs.feed(line)
                    if cs.is_error and cs.result and LIVE_LIMIT.search(cs.result):
                        live_hit = cs.result
                    for tool, arg in cs.tools[tools_seen:]:
                        store.add_event(t, "tool", f"{tool} {arg}".strip(), tool=tool, key=key)
                        dirty = True
                    tools_seen = len(cs.tools)
                else:
                    shown = [line]
                    if name == "err":
                        err_tail = (err_tail + [line])[-40:]
                        if LIVE_LIMIT.search(line):
                            live_hit = line
                    else:
                        out_all.append(line)
                        if len(out_all) > 400:
                            del out_all[:100]
                if shown:
                    self.log("\n".join(shown) + "\n")
            except queue.Empty:
                if dirty:
                    store.save(t)
                    dirty = False
            if user is None:
                ctl = self.control()
                got = self.drain_inbox(t)
                if self.stop_flag or (ctl or {}).get("action") == "stop":
                    user = {"kind": "stop", "detail": "stopped"}
                elif ctl and ctl.get("action") == "switch":
                    user = {"kind": "switch", "detail": "switched", "to": ctl.get("key")}
                elif any(g.get("kind") == "steer" for g in got):
                    user = {"kind": "steer", "detail": "steered"}
                if user:
                    self._kill_child()
                    continue
            if live_hit and self.child.poll() is None:
                self._kill_child()       # CLIs like Gemini keep retrying on 429; move on now
            now = time.time()
            if user is None and self.child.poll() is None and now - started > timeout:
                user = {"kind": "timeout", "detail": f"ran longer than {c['timeout_min']:.0f} min"}
                self._kill_child()
            if now >= next_watch and self.child.poll() is None and pid != "ollama":
                next_watch = now + float(c["watch_interval"])
                why = rt.should_move_on(key, t.get("pinned"), rt.usage_snapshot(), au.active_limits(), c, now)
                if why and not live_hit:
                    live_hit = why
                    self._kill_child()
        code = self.child.returncode if self.child else -1
        ms = int((time.time() - started) * 1000)
        rec.update(ended=au.iso(time.time()), exit=code)
        if cs:
            reply = (cs.result if cs.result and not cs.is_error else "\n\n".join(cs.texts)).strip()
        else:
            reply = "\n".join(out_all).strip()
        reply = store.redact(reply)[-4000:]
        tin, tout = cs.tokens if cs else (0, 0)
        exact = bool(tin and tout)
        if not exact:
            tin, tout = au.estimate_tokens(prompt), au.estimate_tokens(reply)
        # usage is recorded per account ("claude-sub@work"); a rate_limit/quota error marks it limited
        orchestra.add_tokens(t, tin, tout, exact)
        if user and user["kind"] in ("stop", "switch", "timeout", "steer"):
            rec["kind"] = user["kind"]
            if reply:
                store.add_event(t, "assistant", reply + "\n\n(interrupted)", key=key, model=model, partial=True)
            store.save(t)
            au.record(key, model, tin, tout, ms, user["kind"] != "timeout", t.get("job", ""),
                      error="timeout" if user["kind"] == "timeout" else None, estimated=not exact,
                      session=self.tid, source=SOURCE)
            return user
        failed = code != 0 or (cs is not None and cs.is_error) or bool(live_hit)
        if not failed:
            rec.update(kind="ok", result=reply[:300])
            store.add_event(t, "assistant", reply or "(done, no text reply)", key=key, model=model)
            store.save(t)
            au.record(key, model, tin, tout, ms, True, t.get("job", ""), estimated=not exact,
                      session=self.tid, source=SOURCE)
            return {"kind": "ok", "detail": "", "summary": (reply.splitlines() or [""])[-1][:300]}
        err_text = live_hit or (cs.result if cs and cs.is_error and cs.result else "") or "\n".join(err_tail[-12:])
        if native and not live_hit and RESUME_FAILED.search(err_text):
            rec.update(kind="resume_failed", result="session not found")
            store.save(t)
            return {"kind": "resume_failed", "detail": "session not found"}
        kind = au.classify_error(err_text)
        if live_hit and kind not in ("rate_limit", "quota"):
            kind = "rate_limit"
        if code == 127:
            kind = "unavailable"
        detail = {"rate_limit": "usage limit / rate limit", "quota": "out of quota", "overloaded": "service overloaded",
                  "auth": "not signed in", "unavailable": "not available", "timeout": "timed out"}.get(kind)
        if not detail:
            lastl = next((ln for ln in reversed(err_tail) if ln.strip()), "") or (reply.splitlines() or [""])[-1]
            detail = f"exited with code {code}" + (f": {store.redact(lastl)[:160]}" if lastl else "")
        rec.update(kind=kind, result=detail[:300])
        if reply:
            store.add_event(t, "assistant", reply, key=key, model=model, partial=True)
        store.save(t)
        au.record(key, model, tin, tout, ms, False, t.get("job", ""), error=err_text or kind,
                  estimated=not exact, session=self.tid, source=SOURCE)
        return {"kind": kind, "detail": detail}


def spawn(tid: str) -> None:
    """Start the helper for a thread, in its own systemd --user scope when possible."""
    import pathlib
    import secrets
    me = pathlib.Path(__file__).resolve().with_name("cli.py")
    cmd = [sys.executable or "python3", str(me), "_supervise", tid]
    use_scope = os.environ.get("OBUNTU_AI_TASKS_SCOPE", "1") != "0" and shutil.which("systemd-run") \
        and os.environ.get("XDG_RUNTIME_DIR")
    kw = dict(stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
              start_new_session=True, close_fds=True)
    if use_scope:
        unit = f"obuntu-ai-thread-{re.sub(r'[^A-Za-z0-9_-]', '', tid)[:60]}-{secrets.token_hex(2)}"
        p = subprocess.Popen(["systemd-run", "--user", "--scope", "--quiet", "--collect", f"--unit={unit}",
                              "--description=Obuntu AI thread", *cmd], **kw)
        for _ in range(30):                     # did the scope start the helper?
            time.sleep(0.1)
            t = store.load(tid) or {}
            if t.get("supervisor_pid") and store.pid_alive(t["supervisor_pid"], tid):
                t["unit"] = unit + ".scope"
                store.save(t)
                return
            if p.poll() is not None:
                break
        t = store.load(tid) or {}
        if t.get("supervisor_pid") and store.pid_alive(t["supervisor_pid"], tid):
            return
    subprocess.Popen(cmd, **kw)
