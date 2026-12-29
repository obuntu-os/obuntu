"""
Obuntu Pilot: the native computer-use loop and the task store behind the Pilot panel.

  * run_native_task(): drives a computer.providers backend (Claude / OpenAI / Gemini computer
    use, Claude / ChatGPT plans, local vision models, text-only planner). Every action still goes
    through Obuntu's safety classifier, the click-only approval card, the audit log and the
    Wayland actuator. Provider-raised safety checks use the same approval card.
  * Take over = pause: physical input pauses the run; "Hand back" (pause flag removed) resumes
    with a fresh look at the screen and tells the model what happened.
  * Background mode (text-only planner): works through AT-SPI and hidden windows on
    `special:pilot`; when a step needs the mouse or keyboard it asks to come to the foreground.
  * TaskRecorder: $XDG_RUNTIME_DIR/obuntu/computer/tasks/index.json + <id>/steps.jsonl (+ local
    thumbnails when a screenshot was taken anyway). Read by PilotPanel.qml. 0700/0600, never
    uploaded, removed after 24 h.
"""
from __future__ import annotations

import base64
import hashlib
import io
import json
import os
import pathlib
import re
import secrets
import shutil
import time
from typing import Any, Callable

from . import click_ground as CG
from . import cloud_guard
from . import episodic_memory
from . import frame_diff
from . import verifier
from . import PAUSE_FLAG_PATH, RUNTIME_DIR, Rect, ScreenState, UIElement, control, get_runtime_dir
from .browser_cdp import activate_tab
from .hypr_ipc import HoldFocus, hypr_dispatch, hypr_request
from .macros import play_macro
from .perception import (
    _blackout_sensitive_rects,
    atspi_invoke_click,
    atspi_set_text,
    capture_screenshot,
    capture_settled,
    cleanup_state_files,
    compute_dhash,
    collect_atspi_elements,
    dhash_distance,
    extract_screen_text,
    focused_monitor_rect,
    format_for_model,
    get_hyprland_context,
    observe_desktop,
    select_model_elements,
)
from .providers import (
    ActionOutcome,
    EscalatingProvider,
    Geometry,
    Observation,
    PilotAction,
    PilotProvider,
    ProviderError,
    ProviderUnavailable,
    StepResult,
    TextOnlyPlanner,
    choose,
    for_route,
    make,
    normalize_usage,
)
from .providers import escalating as _escalating
from .providers.local_vlm import LocalVisionPilot
from .recipes import run_recipe
import lockstate
from .safety import classify_action_safety, detect_handoff, log_computer_audit

TASKS_DIR = RUNTIME_DIR / "tasks"
TASK_INDEX = TASKS_DIR / "index.json"
REPLY_PATH = RUNTIME_DIR / "reply.json"
MAX_FINISHED = 20
TASK_TTL_S = 24 * 3600
REMIND_AFTER_S = 15 * 60   # a gentle reminder only: nothing resumes or stops on a timer
LIVE_STATUSES = ("running", "paused", "needs_you", "needs_foreground", "handoff")
MAX_HANDOFFS = 8          # per task; stops a confused page from bouncing control back and forth
STUCK_TURNS = 2           # turns in a row with a failed action before Pilot asks the person
REPEAT_NUDGE = 3          # same action on the same window this many times: tell the model it changed nothing
REPEAT_HANDOFF = 5        # ...and this many: hand control to the person instead of burning steps
EXTEND_STEPS = 20         # "Keep going" at the step limit adds this many steps
MAX_EXTENSIONS = 3
SPECIAL_WS = "special:pilot"


# ---------------------------------------------------------------------------
# Task store (Python -> QML contract)
# ---------------------------------------------------------------------------

def _write_json(path: pathlib.Path, data: Any) -> None:
    get_runtime_dir()
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(path.suffix + f".{os.getpid()}.tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | getattr(os, "O_NOFOLLOW", 0), 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as f:
        f.write(json.dumps(data, separators=(",", ":")))
    os.replace(tmp, path)


def _pid_alive(pid: Any) -> bool:
    try:
        os.kill(int(pid), 0)
    except ProcessLookupError:
        return False
    except (PermissionError, ValueError, TypeError):
        return pid not in (None, "", 0)
    return True


def load_tasks(*, reap: bool = True) -> list[dict[str, Any]]:
    """The task index. Live-looking tasks whose Pilot process is gone are marked stopped."""
    try:
        data = json.loads(TASK_INDEX.read_text())
        tasks = data if isinstance(data, list) else []
    except Exception:
        return []
    if reap:
        changed = False
        now = time.time()
        for t in tasks:
            if t.get("status") not in LIVE_STATUSES:
                continue
            pid = t.get("pid")
            gone = (not _pid_alive(pid)) if pid else (now - float(t.get("updated", 0) or 0) > 600)
            if gone:
                t.update(status="aborted", summary=t.get("summary") or "Stopped: Pilot closed before finishing.",
                         caption="Stopped", question="")
                changed = True
        if changed:
            _write_json(TASK_INDEX, tasks)
    return tasks


def prune_tasks(now: float | None = None) -> None:
    now = now or time.time()
    keep = []
    for t in load_tasks():
        if t.get("status") in LIVE_STATUSES or now - float(t.get("updated", 0)) < TASK_TTL_S:
            keep.append(t)
        else:
            shutil.rmtree(TASKS_DIR / str(t.get("id", "_none")), ignore_errors=True)
    finished = [t for t in keep if t.get("status") not in LIVE_STATUSES]
    for t in finished[MAX_FINISHED:]:
        shutil.rmtree(TASKS_DIR / str(t.get("id", "_none")), ignore_errors=True)
        keep.remove(t)
    if TASKS_DIR.is_dir():
        known = {str(t.get("id")) for t in keep}
        for d in TASKS_DIR.iterdir():
            if d.is_dir() and d.name not in known:
                shutil.rmtree(d, ignore_errors=True)
    _write_json(TASK_INDEX, keep)


def clear_history() -> int:
    tasks = load_tasks()
    live = [t for t in tasks if t.get("status") in LIVE_STATUSES]
    for t in tasks:
        if t not in live:
            shutil.rmtree(TASKS_DIR / str(t.get("id", "_none")), ignore_errors=True)
    _write_json(TASK_INDEX, live)
    return len(tasks) - len(live)


def keep_frames_enabled() -> bool:
    """Full-size frames per turn are kept only on a throwaway VM: OBUNTU_PILOT_KEEP_FRAMES=1 is ignored
    unless OBUNTU_DATAGEN_DISPOSABLE=1 is set as well (the Gym guest sets both)."""
    return os.environ.get("OBUNTU_PILOT_KEEP_FRAMES") == "1" and os.environ.get("OBUNTU_DATAGEN_DISPOSABLE") == "1"


class TaskRecorder:
    """One Pilot run. Never stores screenshots beyond small local thumbnails with sensitive fields blacked out
    (the one exception: full-size frames on a disposable Gym VM, see keep_frames_enabled)."""

    def __init__(self, goal: str, *, backend: dict[str, Any], mode: str = "foreground", max_steps: int = 20,
                 task_id: str | None = None) -> None:
        self.id = task_id or time.strftime("%Y%m%d-%H%M%S-") + secrets.token_hex(3)
        self.dir = TASKS_DIR / self.id
        self.goal = goal
        self.row: dict[str, Any] = {
            "id": self.id, "goal": goal[:300], "status": "running", "mode": mode, "backend": backend, "pid": os.getpid(),
            "step": 0, "max_steps": max_steps, "started": time.time(), "updated": time.time(),
            "caption": "Starting", "summary": "", "question": "", "note": "", "thumb": "",
        }
        try:
            get_runtime_dir()
            TASKS_DIR.mkdir(parents=True, exist_ok=True)
            os.chmod(TASKS_DIR, 0o700)
            self.dir.mkdir(parents=True, exist_ok=True)
            os.chmod(self.dir, 0o700)
        except Exception:
            pass
        self._n = 0
        self.keep_frames = keep_frames_enabled()
        self._flush()  # register before pruning, or prune would treat our new dir as orphaned
        try:
            prune_tasks()
        except Exception:
            pass

    def _flush(self) -> None:
        try:
            tasks = [t for t in load_tasks() if t.get("id") != self.id]
            self.row["updated"] = time.time()
            _write_json(TASK_INDEX, [dict(self.row)] + tasks)
        except Exception:
            pass

    def update(self, **kw: Any) -> None:
        self.row.update({k: v for k, v in kw.items() if v is not None})
        self._flush()

    def step(self, caption: str, kind: str, *, ok: bool, detail: str = "", target: str = "",
             approval: str = "", thumb: str = "") -> None:
        self._n += 1
        line = {
            "n": self._n, "ts": time.time(), "caption": caption[:120], "kind": kind, "target": target[:60],
            "ok": bool(ok), "detail": _mask(detail)[:240], "approval": approval[:160], "thumb": thumb,
        }
        try:
            p = self.dir / "steps.jsonl"
            fd = os.open(p, os.O_WRONLY | os.O_CREAT | os.O_APPEND | getattr(os, "O_NOFOLLOW", 0), 0o600)
            with os.fdopen(fd, "a", encoding="utf-8") as f:
                f.write(json.dumps(line) + "\n")
        except Exception:
            pass
        self.update(caption=caption[:120])

    def thumbnail(self, image_path: str, origin: Rect, elements: list[UIElement]) -> str:
        """320 px JPEG of a capture Pilot already made (sensitive fields blacked out first)."""
        if not image_path or not pathlib.Path(image_path).is_file():
            return ""
        try:
            from PIL import Image  # type: ignore
            _blackout_sensitive_rects(image_path, origin, elements)
            out = self.dir / f"t{self._n + 1:03d}.jpg"
            with Image.open(image_path) as im:
                im = im.convert("RGB")
                im.thumbnail((320, 200))
                fd = os.open(out, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | getattr(os, "O_NOFOLLOW", 0), 0o600)
                with os.fdopen(fd, "wb") as f:
                    im.save(f, format="JPEG", quality=70)
            self.update(thumb=str(out))
            return str(out)
        except Exception:
            return ""

    def frame(self, turn: int, image_path: str, a11y_text: str) -> None:
        """Disposable Gym VMs only (keep_frames_enabled): the full-size picture (sensitive fields already
        blacked out) and the accessibility text the model saw on this turn, as f<turn>.jpg / f<turn>.txt,
        so plan and grounding changes can be replayed offline. A no-op everywhere else."""
        if not self.keep_frames:
            return
        try:
            txt = self.dir / f"f{turn:03d}.txt"
            fd = os.open(txt, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | getattr(os, "O_NOFOLLOW", 0), 0o600)
            with os.fdopen(fd, "w", encoding="utf-8") as f:
                f.write(a11y_text)
            if image_path and pathlib.Path(image_path).is_file():
                from PIL import Image  # type: ignore
                out = self.dir / f"f{turn:03d}.jpg"
                with Image.open(image_path) as im:
                    fd = os.open(out, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | getattr(os, "O_NOFOLLOW", 0), 0o600)
                    with os.fdopen(fd, "wb") as f:
                        im.convert("RGB").save(f, format="JPEG", quality=90)
        except Exception:
            pass

    def add_tokens(self, usage: dict[str, Any]) -> dict[str, Any]:
        """Adds one model call's token counts (normalised, counts only) to this task's row."""
        t = dict(self.row.get("tokens") or {"in": 0, "out": 0, "cached": 0, "calls": 0, "estimated": False})
        t["in"] += int(usage.get("in", 0))
        t["out"] += int(usage.get("out", 0))
        t["cached"] += int(usage.get("cached", 0))
        t["calls"] += 1
        t["estimated"] = bool(t["estimated"] or usage.get("estimated"))
        self.update(tokens=t)
        return t

    def finish(self, status: str, summary: str) -> None:
        self.update(status=status, summary=summary[:300], caption=summary[:120], question="")


def _mask(text: str) -> str:
    try:
        from ai import providers as ap  # type: ignore
        return ap.redact_text(text or "")
    except Exception:
        return text or ""


# ---------------------------------------------------------------------------
# Backend resolution
# ---------------------------------------------------------------------------

def resolve_backend(backend: str | None, provider: str | None, model: str | None,
                    policy: dict[str, Any]) -> tuple[PilotProvider | None, str]:
    """Returns (backend, note). (None, note) means: use the legacy semantic loop.

    auto: native only when the user's route (explicit --provider or AI Hub "computer" route)
    maps to a native computer-use, plan or local-vision backend that can run under the policy.
    Text-only routes keep the proven legacy loop (OCR escalation, visual grounder, recipes).
    """
    spec = f"{provider}:{model}" if provider and model else (provider or "")
    if backend in (None, "", "auto"):
        if not spec:
            try:
                from ai import providers as ap  # type: ignore
                spec = str((ap.load_user_providers().get("routes") or {}).get("computer") or "")
            except Exception:
                spec = ""
        if not spec:
            return None, ""
        try:
            be, note = choose(spec, policy)
        except ProviderUnavailable as e:
            return None, str(e)
        if isinstance(be, TextOnlyPlanner):
            return None, note
        return _maybe_wrap_cpu_first(be, policy), note
    if backend == "legacy":
        return None, ""
    if backend == "text":
        return TextOnlyPlanner(route_provider=provider or None, model=model or None), ""
    be = make(backend, model=model or None)
    if backend == "local-vlm" and provider in ("ollama", "local-openai"):
        routed = for_route(spec or provider)
        if routed.id == "local-vlm":
            be = routed
    ok, why = be.available(policy)
    if not ok:
        if "screenshot" in why.lower():
            return TextOnlyPlanner(route_provider=be.route_provider or provider or None), f"{be.label}: {why}"
        raise ProviderUnavailable(why)
    return _maybe_wrap_cpu_first(be, policy), ""


def _maybe_wrap_cpu_first(be: PilotProvider, policy: dict[str, Any]) -> PilotProvider:
    """When opt-in CPU-first escalation is enabled, place a verified loopback CPU planner in front of LocalVisionPilot."""
    if not _escalating.enabled(policy) or not isinstance(be, LocalVisionPilot):
        return be
    pid, cpu_model = _escalating.cpu_spec(policy)
    fast = _escalating.build_local_cpu_planner(pid, cpu_model, policy=policy)
    if fast is None:
        return be
    return EscalatingProvider(fast, be)


def _cloud_bound(be: PilotProvider) -> bool:
    """True when what this backend is shown (picture or text) leaves the computer."""
    if isinstance(be, TextOnlyPlanner):
        return be.route not in (None, "", "ollama", "local-openai")
    return be.sends_screenshots_off_device()


def _memory_hint_allowed(be: PilotProvider, policy: dict[str, Any]) -> bool:
    """Saved episodic memories stay strictly on-device: only verified local routes receive hints."""
    if isinstance(be, TextOnlyPlanner):
        if be.route in ("ollama", "local-openai"):
            return True
        if be.route in (None, ""):
            return str((policy.get("ai") or {}).get("mode", "local")).lower() == "local"
        return False
    return be.kind == "local" and not be.sends_screenshots_off_device()


def privacy_label(be: PilotProvider, policy: dict[str, Any] | None = None) -> str:
    """Plain words for the panel: who sees what."""
    if isinstance(be, TextOnlyPlanner):
        return "on this computer" if (be.route in (None, "", "ollama", "local-openai")) else "text to cloud"
    if be.kind == "local":
        return "on this computer"
    if be.needs_screenshot:
        return "screenshots to cloud"
    shots = bool((policy or {}).get("computer", {}).get("allow_cloud_screenshots", False))
    return "screenshots to cloud" if shots else "text to cloud"


def backend_info(be: PilotProvider) -> dict[str, Any]:
    return {"id": be.id, "label": be.label, "model": be.model or "", "privacy": privacy_label(be), "native": be.native}


# ---------------------------------------------------------------------------
# Observation
# ---------------------------------------------------------------------------

def _encode_for_backend(path: str, be: PilotProvider, *, max_edge: int | None = None) -> tuple[str, int, int, str]:
    from PIL import Image  # type: ignore
    with Image.open(path) as raw:
        im = raw.convert("RGB")
        tok = getattr(be, "max_visual_tokens", 0)
        edge = int(max_edge) if max_edge else be.max_image_edge
        w, h = Geometry.fit(im.width, im.height, edge, tok)
        if (w, h) != im.size:
            im = im.resize((w, h), Image.Resampling.LANCZOS)
        buf = io.BytesIO()
        im.save(buf, format="JPEG", quality=82)
        return base64.b64encode(buf.getvalue()).decode("ascii"), w, h, "image/jpeg"


# A screenshot costs ~1-1.6k input tokens per step; a rich accessibility tree says the same in a
# few hundred. Backends that can plan from elements only get a picture when the tree is thin.
RICH_TREE = 8


def _wants_image(be: PilotProvider, policy: dict[str, Any], state: ScreenState | None = None, *,
                 need_look: bool = False, sticky: bool = False) -> bool:
    """Screenshot for this step? Native computer-use tools always need one. Others: only when policy
    allows it AND (the tree is thin, the last step failed, or this task already uses pictures:
    switching modes would restart the provider's session and lose its prompt cache)."""
    if isinstance(be, TextOnlyPlanner):
        return False
    if be.needs_screenshot:
        return True
    if not policy.get("computer", {}).get("allow_cloud_screenshots", False) and be.sends_screenshots_off_device():
        return False
    if sticky or state is None or need_look:
        return True
    return sum(1 for e in state.elements if e.source in ("atspi", "cdp")) < RICH_TREE


_UI_LINE_RE = re.compile(r'^\s*\[u\d+\]\s+\S+\s+"([^"]*)"')


def screen_signature(a11y_text: str, dhash: str = "") -> str:
    stable = "\n".join(ln for ln in (a11y_text or "").splitlines()
                       if not ((m := _UI_LINE_RE.match(ln)) and verifier._ticking(m.group(1))))
    return hashlib.sha1(f"{stable}\x00{dhash}".encode("utf-8", "replace")).hexdigest()


def _record_tokens(be: PilotProvider, task: "TaskRecorder", res: StepResult, ms: float) -> None:
    """Per-task token counts: on the task row (Pilot panel) and in the usage log tagged with the
    task id (Usage tab: what each task cost). Counts only; never prompt or reply text."""
    u = normalize_usage(res.usage)
    if not u:
        return
    task.add_tokens(u)
    if (res.usage or {}).get("recorded"):
        return
    model = res.label.split(":", 1)[1] if ":" in (res.label or "") else (be.model or "")
    try:
        from ai import usage as au  # type: ignore
        au.record(be.route_provider or be.id, model, u["in"], u["out"], int(ms), True, "computer",
                  estimated=bool(u.get("estimated")), session=task.id, source="pilot")
    except Exception:
        pass


def _log_timing(task: "TaskRecorder", step: int, t_turn: float, t_seen: float, t_think: float, t_thought: float,
                res: StepResult, shot_path: str) -> None:
    """One row per model turn in the task folder's timing.jsonl: where the turn's time went (observe = screen
    read, last action's check and screenshot; think = the model call; act = running its actions). Counts only."""
    try:
        u = normalize_usage(res.usage) or {}
        row = {"n": step, "observe_ms": round((t_seen - t_turn) * 1000), "think_ms": round((t_thought - t_think) * 1000),
               "act_ms": round((time.monotonic() - t_thought) * 1000), "image": bool(shot_path),
               "actions": len(res.actions), "tok_in": u.get("in"), "tok_out": u.get("out")}
        with (task.dir / "timing.jsonl").open("a") as f:
            f.write(json.dumps(row) + "\n")
    except Exception:
        pass


def element_at(state: ScreenState, x: int | None, y: int | None) -> UIElement | None:
    if x is None or y is None:
        return None
    hits = [e for e in state.elements if e.rect.x <= x < e.rect.x + e.rect.w and e.rect.y <= y < e.rect.y + e.rect.h]
    return min(hits, key=lambda e: e.rect.area) if hits else None


# ---------------------------------------------------------------------------
# Native loop
# ---------------------------------------------------------------------------


def _remind(title: str, body: str) -> None:
    exe = shutil.which("notify-send")
    if exe:
        try:
            import subprocess
            subprocess.Popen([exe, "-a", "Pilot", "-u", "normal", title, body],
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        except Exception:
            pass


def _reclaim_after_handback() -> None:
    """The pause flag is gone (handed back): make sure the control record says Pilot again."""
    cur = control.read()
    if cur and cur.get("owner") == control.USER and int(cur.get("yielded_by") or 0) == os.getpid():
        control.hand_back()
    elif not cur:
        control.acquire(control.PILOT, "handed back", wait=False)


def wait_for_control(monitor: Any, hud: Any, task: "TaskRecorder | None", step: int, steps_limit: int,
                     sleep: Callable[[float], None] = time.sleep) -> bool:
    """Pilot never fights for control: wait (no timeout) while anyone else holds it. False if stopped."""
    shown = {"v": False}

    def on_wait(rec: dict[str, Any]) -> None:
        who = rec.get("owner", "")
        line = "You're in control. Hand back when ready" if who == control.USER else f"Waiting: {control.friendly(who)} is in control"
        hud.extra["control"] = who
        hud.update(status="paused", caption=line, step=step, max_steps=steps_limit)
        if task:
            task.update(status="paused", caption=line)
        shown["v"] = True
    ok = control.acquire(control.PILOT, "running a task", should_stop=lambda: bool(monitor.aborted),
                         on_wait=on_wait, sleep=lambda s: sleep(min(s, 0.25)))
    if ok:
        hud.extra["control"] = control.PILOT
        if shown["v"] and task:
            task.update(status="running")
    return ok

def wait_paused(monitor: Any, hud: Any, task: "TaskRecorder | None", step: int, steps_limit: int,
                sleep: Callable[[float], None] = time.sleep,
                private_typer: "Callable[[], tuple[bool, str]] | None" = None) -> str:
    """Blocks while paused. Returns a history note when the user handed back after taking over."""
    info = monitor.pause_info() if hasattr(monitor, "pause_info") else ({"reason": "user"} if monitor.is_paused() else {})
    reason = str(info.get("reason", "")) if info else ""
    if not reason:
        return ""
    t0 = time.monotonic()
    detail = str(info.get("detail", ""))
    hud.extra["control"] = control.USER
    captions = {
        "takeover": "Pilot is waiting and keeps its plan. Hand back when ready",
        "needs_foreground": "Needs the foreground for the next step. Bring it forward or stop",
        "question": "Waiting for your answer",
        "handoff": f"Something needs you: {detail}",
        "user": "Pilot is waiting and keeps its plan. Hand back when ready",
    }
    hud.extra["paused_reason"] = reason
    if reason == "handoff":
        hud.extra["handoff"] = {"kind": str(info.get("kind", "")), "reason": detail, "accepted": bool(info.get("accepted")),
                                "secret_offer": bool(info.get("secret_offer")) and private_typer is not None}
    status = {"needs_foreground": "needs_foreground", "handoff": "handoff"}.get(reason, "paused")
    if task:
        task.update(status=status, question=detail if reason == "handoff" else "")
    hud.update(status="paused", caption=captions.get(reason, "Pilot is waiting and keeps its plan. Hand back when ready")[:160], step=step, max_steps=steps_limit)
    accepted = False   # also when the answer came before this wait began: the loop announces it once
    reminded = False
    private_note = ""
    asked_private = False
    while monitor.is_paused() and not monitor.aborted:
        if not reminded and time.monotonic() - t0 > REMIND_AFTER_S:
            reminded = True
            _remind("Pilot is still waiting for you", "You're in control. Hand back when you're ready, or stop the task.")
        if reason == "handoff" and not accepted:
            now_info = monitor.pause_info()
            if now_info.get("private") and private_typer is not None and not asked_private:
                # "Type your password privately": the card asks, Pilot types it, the model never sees it (secret_vault.py)
                asked_private = True
                hud.update(status="paused", caption="Waiting for your private answer", step=step, max_steps=steps_limit)
                ok_p, msg_p = private_typer()
                if ok_p:
                    private_note = msg_p
                    handback()
                    break
                accepted = True   # it did not work out: the card steps aside and it is the person's turn, as with "I'll handle it"
                hud.extra["handoff"] = dict(hud.extra.get("handoff") or {}, accepted=True, secret_offer=False)
                hud.update(status="paused", caption=f"Your turn: {msg_p}"[:160], step=step, max_steps=steps_limit)
                detail = msg_p
            elif now_info.get("accepted"):
                accepted = True  # "I'll handle it": the card steps aside, Pilot stays hands-off
                hud.extra["handoff"] = dict(hud.extra.get("handoff") or {}, accepted=True)
                hud.update(status="paused", caption=f"Your turn: {detail}"[:160], step=step, max_steps=steps_limit)
        sleep(0.1)
    hud.extra["paused_reason"] = ""
    hud.extra.pop("handoff", None)
    if task:
        task.update(status="running", question="")
    if monitor.aborted:
        return ""
    _reclaim_after_handback()
    hud.extra["control"] = control.PILOT
    secs = int(time.monotonic() - t0)
    if private_note:
        return private_note
    if reason == "handoff":
        return (f"The user dealt with this themselves ({detail}) in {secs}s. Your plan and the earlier steps still "
                "stand: look at the screen again and carry on from where you left off. Do not start over, and never "
                "type passwords or codes yourself.")
    if reason == "takeover":
        return f"The user took over for {secs}s and handed back; the screen may have changed. Look again before acting."
    if reason == "needs_foreground":
        return "The task is now in the foreground."
    return f"Paused by the user for {secs}s."


def run_native_task(
    goal: str,
    be: PilotProvider,
    note: str,
    *,
    hud: Any,
    monitor: Any,
    actuator: Any,
    policy: dict[str, Any],
    steps_limit: int,
    confirm_enabled: bool,
    dry_run: bool = False,
    background: bool = False,
    on_event: Callable[[dict[str, Any]], None] | None = None,
    observe_override: Callable[..., ScreenState] | None = None,
    task_id: str | None = None,
    sleep: Callable[[float], None] = time.sleep,
    system_state: Callable[[ScreenState], str] | None = None,
    capture: Callable[[Any], tuple[str, Any]] | None = None,
) -> dict[str, Any]:
    ai_cfg = policy.get("ai", {})
    if system_state is None:
        # Live runs show the model a short SYSTEM STATE line (theme, volume, DND...); tests that
        # inject observations get none unless they pass their own.
        system_state = _system_state_line if observe_override is None else (lambda _s: "")
    redact = bool(ai_cfg.get("redact_pii", True))
    obs_fn = observe_override or observe_desktop
    mode = "background" if background else "foreground"
    if background and not isinstance(be, TextOnlyPlanner):
        return {"ok": False, "status": "error", "steps": 0, "backend": be.tag, "history": [],
                "summary": "Background tasks use the text-only planner (no mouse, no screenshots). Choose 'Text only' for background runs."}
    task = TaskRecorder(goal, backend=backend_info(be), mode=mode, max_steps=steps_limit, task_id=task_id)
    if note:
        task.update(note=note)
    hud.extra = {"task_id": task.id, "backend": backend_info(be), "mode": mode, "paused_reason": ""}
    if background:
        monitor.enable_mouse_takeover = False

    def emit(ev: dict[str, Any]) -> None:
        if on_event:
            on_event(ev)

    try:
        from .apps import inventory_text
        apps_ctx = inventory_text()
    except Exception:
        apps_ctx = ""
    # Decision-model pre-read (ai/cascade.py): S1's route / perception / top action guesses become one short
    # line for the LLM, and "text-only look is enough" skips the first screenshot. S1 missing = nothing changes.
    cascade_hint, text_only_first, verify_cfg = "", False, {"verify": False}
    try:
        from ai import cascade as _cascade
        verify_cfg = _cascade.config()
        if verify_cfg.get("enabled", True) and not background:
            _d = _cascade.decide(goal)
            if _d.mode == "hand_off":
                cascade_hint, text_only_first = _d.hint, _d.skip_image
    except Exception:
        pass
    _ctx = "\n\n".join(x for x in (cascade_hint, apps_ctx) if x)
    session = be.start(f"{goal}\n\n{_ctx}" if _ctx else goal)
    pending_verify: dict[str, Any] | None = None
    ground_mode = CG.mode(policy)
    type_focus = CG.type_focus_mode(policy)
    click_check: dict[str, Any] | None = None   # last turn's pointer click, judged once the new screen is captured
    first_view: dict[str, Any] | None = None   # the task's first screen, for the optional learned verifier layer
    from . import verifier
    try:   # opt-in "Help train Obuntu's model": steps on Obuntu's own UI only (computer/trainrec.py)
        from .trainrec import SessionRecorder
        from .trainrec import titles_of as trainrec_titles
        trec: Any = SessionRecorder("pilot")
    except Exception:
        trec = None
    try:
        actuator.task_goal = goal  # open_url: a site the person named stays a website
    except Exception:
        pass
    bg_window: dict[str, Any] | None = None
    final_status, final_summary = "max_steps", f"Reached the step limit ({steps_limit}) before finishing."
    steps_taken = 0
    history_out: list[str] = []
    retries = 0

    def stopped() -> bool:
        return bool(monitor.aborted)

    def wait_while_paused(step: int) -> str:
        typer = None
        if not dry_run and private_password_allowed():
            def typer() -> tuple[bool, str]:
                try:
                    latest = state                    # the latest observation
                except NameError:
                    latest = None
                return type_private_password(hud, actuator, latest, goal)
        return wait_paused(monitor, hud, task, step, steps_limit, sleep, private_typer=typer)

    def wait_while_locked(step: int) -> bool:
        """The lock screen is up: pause (the agent can't see it and must never type into it), resume after unlock."""
        if dry_run or not lockstate.is_locked(0):
            return False

        def locked_now() -> None:
            hud.extra["paused_reason"] = "locked"
            hud.update(status="paused", caption=lockstate.PAUSED_TEXT, step=step, max_steps=steps_limit)
            if task:
                task.update(status="paused", caption=lockstate.PAUSED_TEXT)
            log_computer_audit("paused", {"reason": "screen locked"}, model=be.tag, status="paused")

        did = lockstate.wait_while_locked(on_locked=locked_now, should_stop=stopped, sleep=sleep)
        hud.extra["paused_reason"] = ""
        if did and not stopped():
            if task:
                task.update(status="running", caption="Screen unlocked: carrying on")
            hud.update(status="active", caption="Screen unlocked: carrying on", step=step, max_steps=steps_limit)
            try:
                monitor.sync_cursor_baseline()          # the pointer moved while locked: that is not a take-over
            except Exception:
                pass
        return did

    handoffs_seen: set[tuple[str, str]] = set()
    handoff_count = 0
    stuck_turns = 0
    last_sig: tuple[str, ...] | None = None
    prev_screen = ""
    guard_noted: list[str] = []   # blocked apps already announced on the HUD / task log
    image_mode = False      # once a task sends pictures it keeps doing so (one provider session per mode)
    look_next = False       # the last step failed or repeated: show the model the picture
    repeat_count = 0
    empty_turns = 0
    extensions = 0
    hold = None if background else HoldFocus()
    frame_tracker = frame_diff.FrameTracker() if frame_diff.enabled(policy) else None
    mem_on = not dry_run and episodic_memory.enabled(policy)
    mem_blocked = False
    memory_hint = ""
    if mem_on and _memory_hint_allowed(be, policy):
        try:
            _ep, _sim = episodic_memory.retrieve(goal)
            if _ep is not None:
                memory_hint = episodic_memory.format_hint(_ep)
        except Exception:
            memory_hint = ""
    mem_windows: list[dict[str, Any]] = []
    mem_win_seen: set[tuple[str, str, str]] = set()
    mem_steps: list[dict[str, Any]] = []

    def hand_off(kind: str, reason: str, step: int, key: str = "") -> bool:
        """Pause and show "Something needs you". Returns False when this exact situation was already handed off."""
        nonlocal handoff_count, mem_blocked
        if kind != "stuck":
            mem_blocked = True
        sig = (kind, key)
        if (key and sig in handoffs_seen) or handoff_count >= MAX_HANDOFFS:
            return False
        handoffs_seen.add(sig)
        handoff_count += 1
        monitor.request_pause("handoff", reason, kind=kind, accepted=False,
                              secret_offer=kind in ("sign_in", "password_prompt") and private_password_allowed())
        task.step(f"Needs you: {reason}", "handoff", ok=True, detail=kind)
        history_out.append(f"Step {step}: handed to the user: {reason}")
        log_computer_audit("handoff", {"kind": kind, "reason": reason}, model=be.tag, status="paused")
        return True

    try:
        if hold is not None and not dry_run and observe_override is None:
            hold.__enter__()
        hud.update(status="active", caption=f"Starting: {goal[:90]}", step=0, max_steps=steps_limit, model_label=be.tag)
        if not wait_for_control(monitor, hud, task, 0, steps_limit, sleep):
            final_status, final_summary = "aborted", f"Stopped: {monitor.reason or 'stopped while waiting for control'}"
        step = 0 if final_status != "aborted" else steps_limit
        from . import amend
        if not amend.IN_PLAN:
            amend.clear()                    # changes meant for an earlier task never leak in
        while True:
            if step >= steps_limit:
                # Out of steps but not finished: ask instead of silently giving up.
                if final_status == "max_steps":
                    final_summary = f"Reached the step limit ({steps_limit}) before finishing."
                if final_status != "max_steps" or stopped() or extensions >= MAX_EXTENSIONS or dry_run:
                    break
                answer = _ask_user(f"I've used {steps_limit} steps and I'm not finished. Keep going? (yes / no)",
                                   hud, task, monitor, step, steps_limit, sleep)
                if not answer or not answer.strip().lower().startswith(("y", "ok", "keep", "go", "continue", "sure")):
                    break
                extensions += 1
                steps_limit += EXTEND_STEPS
                task.update(max_steps=steps_limit)
                session.history.append(f"The user said keep going: {answer[:120]}")
            step += 1
            if stopped():
                break
            # Change of plan from the person (voice / panel / CLI)
            if amend.IN_PLAN:
                if amend.pending():
                    final_status, final_summary = "amended", "Stopped this step: the plan changed."
                    break
            else:
                changes = amend.take()
                if any(c["kind"] == "cancel" for c in changes):
                    final_status, final_summary = "cancelled", "Cancelled: you scrapped this task."
                    break
                for c in changes:
                    mem_blocked = True
                    memory_hint = ""
                    session.goal = f"{session.goal}\n\nCHANGE FROM THE PERSON (follow this over the original): {c['text']}"
                    note = (f"The person changed the request: \"{c['text']}\". Adapt from where you are; "
                            "undo anything already done that no longer fits, if it can be undone.")
                    session.history.append(note)
                    history_out.append(note)
                    task.step(f"Change of plan: {c['text'][:120]}", "amend", ok=True)
                    hud.update(status="active", caption=f"Changing plan: {c['text'][:90]}", step=step, max_steps=steps_limit)
            wait_while_locked(step)
            if stopped():
                break
            if not monitor.is_paused() and control.blocks(control.read(), control.PILOT):
                if not wait_for_control(monitor, hud, task, step, steps_limit, sleep):
                    break
            back_note = wait_while_paused(step)
            if back_note:
                session.history.append(back_note)
                history_out.append(back_note)
                if monitor.pause_reason() == "" and background and "foreground" in back_note:
                    background = False
                    mode = "foreground"
                    hud.extra["mode"] = mode
                    task.update(mode=mode)
                    monitor.enable_mouse_takeover = True
                    if bg_window and bg_window.get("address"):
                        hypr_dispatch(f"focuswindow address:{bg_window['address']}")
                    monitor.sync_cursor_baseline()
            if stopped():
                break

            # --- observe -------------------------------------------------------------
            t_turn = time.monotonic()
            state = _observe(obs_fn, background, bg_window, redact, hud if observe_override is None else None)
            if mem_on:
                try:
                    for _w in [state.active_window] + cloud_guard.visible_windows(
                            state.windows, state.active_window, state.monitors):
                        if not isinstance(_w, dict):
                            continue
                        _k = (str(_w.get("class") or ""), str(_w.get("title") or ""), str(_w.get("url") or ""))
                        if _k not in mem_win_seen:
                            mem_win_seen.add(_k)
                            mem_windows.append({
                                "class": _k[0], "initialClass": str(_w.get("initialClass") or ""),
                                "app_id": str(_w.get("app_id") or ""), "title": _k[1], "url": _k[2],
                            })
                except Exception:
                    pass
            ho = detect_handoff(state.active_window, state.elements, state.windows)
            if ho:
                aw = state.active_window or {}
                if hand_off(ho[0], ho[1], step, key=str(aw.get("address") or aw.get("title") or "")):
                    cleanup_state_files(state)
                    step -= 1  # handing off is not a step
                    continue
            if first_view is None:
                first_view = verifier.view(state)
            if pending_verify is not None:
                pv, pending_verify = pending_verify, None
                try:    # cheap "did it work / is something in the way / is the goal done" before asking the LLM
                    vd = verifier.verdict(pv["before"], verifier.view(state), pv["action"], pv["ok"], goal,
                                         start=first_view, learned=bool(verify_cfg.get("verify_model", True)))
                    if pv.get("click"):
                        click_check = dict(pv["click"], vd=vd)
                    if vd["goal_done"] == "yes" and vd["confidence"] >= 0.9 and verify_cfg.get("verify_finish", True):
                        final_status, final_summary = "done", f"{pv['caption']}: {vd['why']}."
                        task.step(f"Checked: {vd['why']}", "verify", ok=True, detail="goal done (no model call needed)")
                        log_computer_audit("done", {"summary": final_summary, "by": "verifier"}, model="verifier",
                                           window=state.active_window.get("title", ""))
                        cleanup_state_files(state)
                        break
                    vnote = verifier.note_for(vd, pv["caption"])
                    if click_check is not None and vd["effect"] == "no_effect":
                        click_check["vnote"] = vnote   # held back until the click check below decides on a retry
                        vnote = ""
                    if vnote:
                        session.history.append(vnote)
                        look_next = True
                except Exception:
                    pass
            shot_path = ""
            try:
                # Privacy guard: a confidential app (Teams, chat, mail, password manager...) on the
                # captured workspace means no picture and no text from it reaches a cloud model.
                guard_apps = cloud_guard.blocked_in_state(state, policy) if _cloud_bound(be) else []
                view = cloud_guard.redact_state(state, policy) if guard_apps else state
                if guard_apps:
                    note_txt = cloud_guard.status_note(guard_apps)
                    if guard_apps != guard_noted:
                        guard_noted = list(guard_apps)
                        task.step(note_txt, "privacy", ok=True,
                                  detail="blocked sensitive app visible: " + ", ".join(guard_apps))
                        emit({"step": step, "privacy": note_txt})
                    hud.update(status="active", caption=note_txt, step=step, max_steps=steps_limit, model_label=be.tag)
                    if be.needs_screenshot and be.sends_screenshots_off_device():
                        final_status = "needs_user"
                        final_summary = (f"{note_txt}. This model needs screenshots, so it cannot continue: "
                                         "move or close the app, or choose Text only.")
                        cleanup_state_files(state)
                        break
                els = select_model_elements(view, compact=True, goal_hint=goal)
                try:
                    sys_line = system_state(state)
                except Exception:
                    sys_line = ""
                a11y = format_for_model(view, compact=True, goal_hint=goal, elements=els, redact=redact,
                                        system_state=sys_line)
                if guard_apps:
                    a11y = a11y.replace("<screen untrusted>", "<screen untrusted>\n" + cloud_guard.model_note(guard_apps), 1)
                obs = Observation(
                    a11y_text=a11y,
                    element_ids=[e.id for e in els], active_window=view.active_window,
                    url=str(view.active_window.get("url", "")), cursor=state.cursor, blocked_apps=list(guard_apps),
                    memory_hint=memory_hint,
                )
                mon = focused_monitor_rect(state.monitors)
                obs.geometry = Geometry(mon.x, mon.y, mon.w, mon.h)
                want_img = not background and _wants_image(be, policy, state, need_look=look_next, sticky=image_mode)
                if guard_apps and be.sends_screenshots_off_device():
                    want_img = False   # hard block: never captured, never encoded, never sent
                    if frame_tracker is not None:
                        frame_tracker.clear()
                if want_img and text_only_first and step <= 1 and not look_next and not be.needs_screenshot and not image_mode:
                    want_img = False   # S1 is sure the accessibility tree is enough; a failure still brings the picture
                need_full_look = look_next
                look_next = False
                diff_note = ""
                if want_img and (observe_override is None or capture is not None):
                    image_mode = image_mode or not be.needs_screenshot
                    hud.hide_for_capture(True)
                    try:
                        shot_path, region = (capture or capture_settled)(mon)
                    finally:
                        hud.hide_for_capture(False)
                    if shot_path:
                        _blackout_sensitive_rects(shot_path, region, state.elements)
                        try:
                            fdiff = frame_tracker.compare(shot_path) if frame_tracker is not None else None
                            diff_note = fdiff.note() if fdiff is not None else ""
                            max_edge = frame_diff.choose_max_edge(
                                be, state, look_next=need_full_look, diff=fdiff, policy=policy,
                            )
                            b64, iw, ih, mime = _encode_for_backend(shot_path, be, max_edge=max_edge)
                            obs.screenshot_b64, obs.screenshot_mime = b64, mime
                            if not be.sends_screenshots_off_device():
                                obs.screenshot_path = shot_path
                            obs.geometry = Geometry(region.x, region.y, region.w, region.h, iw, ih)
                        except Exception:
                            pass
                        task.thumbnail(shot_path, region, state.elements)
                cur_dhash = state.dhash or (compute_dhash(shot_path) if shot_path else "")
                sig = screen_signature(obs.a11y_text, cur_dhash)
                obs.screen_unchanged = bool(prev_screen) and sig == prev_screen
                prev_screen = sig
                if diff_note:
                    if "</screen>" in obs.a11y_text:
                        obs.a11y_text = obs.a11y_text.replace("</screen>", diff_note + "\n</screen>", 1)
                    else:
                        obs.a11y_text = (obs.a11y_text + "\n" + diff_note).strip()
                task.frame(step, shot_path, obs.a11y_text)

                t_seen = time.monotonic()
                # --- did last turn's click do anything? one retry on a nearby element if not --------------
                if click_check is not None:
                    cc, click_check = click_check, None
                    retried = _check_click(cc, state, shot_path, obs.geometry, cur_dhash, task, session, history_out,
                                           ground_mode=ground_mode, step=step, stopped=stopped() or monitor.is_paused(),
                                           run=lambda ract, rclicks, gm: _run_one(
                                               ract, state, be, actuator, hud, monitor, task, step, steps_limit,
                                               confirm_enabled, dry_run, background, redact, "retry",
                                               ground_mode=gm, clicks=rclicks))
                    if retried is not None:
                        if mem_on and not mem_blocked and retried.get("ok"):
                            try:
                                ract = retried["act"]
                                rtgt = getattr(retried.get("g"), "el", None)
                                rstep = {
                                    "kind": ract.kind,
                                    "target": (rtgt.name if rtgt and rtgt.name else ract.target),
                                    "text": "",
                                    "keys": ract.keys,
                                    "direction": ract.direction,
                                    "submit": False,
                                    "sensitive": bool(rtgt and rtgt.sensitive),
                                    "say": ract.say,
                                }
                                midx = cc.get("mem_idx")
                                if isinstance(midx, int) and 0 <= midx < len(mem_steps):
                                    mem_steps[midx] = rstep
                                else:
                                    mem_steps.append(rstep)
                            except Exception:
                                pass
                        if verify_cfg.get("verify", True):
                            pending_verify = {"before": verifier.view(state), "ok": retried["ok"],
                                              "caption": retried["act"].caption(), "click": retried,
                                              "action": {"type": retried["act"].kind, "text": "", "target": "", "keys": ""}}
                        step -= 1   # Pilot's own retry is not a model step
                        continue

                # --- think -----------------------------------------------------------
                hud.update(status="active", caption=f"Thinking (step {step}/{steps_limit})", step=step,
                           max_steps=steps_limit, model_label=be.tag)
                gen = session.steps
                t_think = time.monotonic()
                try:
                    res: StepResult = be.step(session, obs, policy)
                except ProviderUnavailable as e:
                    final_status, final_summary = "offline", str(e)
                    break
                except ProviderError as e:
                    retries += 1
                    if be.escalate(session, "unusable answer"):
                        look_next = True
                        task.step("Using a stronger model for the rest of this task", "escalate", ok=True,
                                  detail="the last answer was unusable")
                    history_out.append(f"Step {step}: model error: {e}")
                    session.history.append(f"Previous reply was unusable: {str(e)[:160]}")
                    if retries >= 3:
                        final_status, final_summary = "error", f"The model gave three unusable answers in a row ({e})."
                        break
                    continue
                retries = 0
                _record_tokens(be, task, res, (time.monotonic() - t_think) * 1000)
                t_thought = time.monotonic()
                if stopped() or monitor.is_paused() or lockstate.is_locked():
                    # Late reply after Stop / take over / the screen locking: drop it (the provider sees the actions as not run).
                    why_not = "the screen locked" if lockstate.is_locked() and not stopped() else "the user took over"
                    session.record([ActionOutcome(a.call_id, ok=False, skipped=True,
                                                  detail=f"Not executed: {why_not} before this ran.") for a in res.actions])
                    continue
                steps_taken = step
                if res.done:
                    final_status, final_summary = "done", res.message or "Finished."
                    log_computer_audit("done", {"summary": final_summary}, model=res.label, window=state.active_window.get("title", ""))
                    break
                if res.question:
                    answer = _ask_user(res.question, hud, task, monitor, step, steps_limit, sleep)
                    if answer is None:
                        final_status, final_summary = ("aborted", f"Stopped: {monitor.reason}") if stopped() else ("needs_user", res.question)
                        break
                    session.history.append(f"Asked the user: {res.question} / User answered: {answer}")
                    continue

                # --- act -------------------------------------------------------------
                outcomes: list[ActionOutcome] = []
                turn_clicks: list[dict[str, Any]] = []
                act_mem_idx: dict[int, int] = {}
                stop_all = False
                batch_focused = False
                batch_ran = False
                for i, act in enumerate(res.actions):
                    if stopped() or monitor.is_paused() or lockstate.is_locked():
                        reason = ("the user stopped the task" if stopped() else
                                  "the screen locked, so it is paused until the owner unlocks" if lockstate.is_locked() else "the user took over")
                        outcomes += [ActionOutcome(a.call_id, ok=False, skipped=True, detail=f"Not executed: {reason}.")
                                     for a in res.actions[i:]]
                        break
                    use_type_focus = type_focus and not batch_focused
                    if batch_ran and act.kind == "type" and type_focus and not dry_run and observe_override is None:
                        # Refresh live focus after earlier batched clicks/shortcuts instead of guessing.
                        try:
                            sleep(0.08)
                            new_state = _observe(obs_fn, background, bg_window, redact, None)
                            cleanup_state_files(state)
                            state = new_state
                            use_type_focus = True
                        except Exception:
                            pass
                        if stopped() or monitor.is_paused() or lockstate.is_locked():
                            reason = ("the user stopped the task" if stopped() else
                                      "the screen locked, so it is paused until the owner unlocks" if lockstate.is_locked() else "the user took over")
                            outcomes += [ActionOutcome(a.call_id, ok=False, skipped=True, detail=f"Not executed: {reason}.")
                                         for a in res.actions[i:]]
                            break
                    emit({"step": step, "backend": res.label, "action": act.to_agent_action()})
                    outcome, stop_all = _run_one(act, state, be, actuator, hud, monitor, task, step, steps_limit,
                                                 confirm_enabled, dry_run, background, redact, res.label,
                                                 ground_mode=ground_mode, type_focus=use_type_focus,
                                                 clicks=turn_clicks)
                    if outcome.ok and not outcome.skipped:
                        batch_ran = True
                        if _batch_focuses_input(act):
                            batch_focused = True
                        elif act.kind == "key" and (act.keys or "").strip().lower() == "escape":
                            batch_focused = False
                    if outcome.detail.startswith("HANDOFF:"):
                        why = outcome.detail[len("HANDOFF:"):].strip()
                        hand_off("sign_in", why, step)
                        outcome.detail = "Not executed: the user is entering this themselves."
                        outcomes.append(outcome)
                        outcomes += [ActionOutcome(a.call_id, ok=False, skipped=True,
                                                   detail="Not executed: waiting for the user.") for a in res.actions[i + 1:]]
                        break
                    if outcome.detail.startswith("NEEDS_FOREGROUND"):
                        outcome.detail = "Not executed yet: this step needs the foreground."
                        monitor.request_pause("needs_foreground", act.caption())
                        outcomes.append(outcome)
                        outcomes += [ActionOutcome(a.call_id, ok=False, skipped=True,
                                                   detail="Not executed: waiting for the foreground.") for a in res.actions[i + 1:]]
                        break
                    if trec is not None:
                        try:
                            tgt = _find_el(state, act.element_id) if act.element_id else element_at(state, act.x, act.y)
                            trec.step(state.elements, {"type": act.kind, "text": act.text, "keys": act.keys},
                                      tgt, outcome.ok, outcome.detail, titles=trainrec_titles(state))
                        except Exception:
                            pass
                    if act.kind in ("open_app", "focus_window") and background and outcome.ok:
                        bg_window = _adopt_background_window(act.target, bg_window)
                    if mem_on and not mem_blocked and outcome.ok and not outcome.skipped:
                        try:
                            if act.kind in ("type", "element_type") and episodic_memory.text_is_blocked(act.text):
                                mem_blocked = True
                            else:
                                _mtgt = _find_el(state, act.element_id) if act.element_id else element_at(state, act.x, act.y)
                                mem_steps.append({
                                    "kind": act.kind,
                                    "target": (_mtgt.name if _mtgt and _mtgt.name else act.target),
                                    "text": act.text if act.kind in ("set", "open_url", "key") else "",
                                    "keys": act.keys,
                                    "direction": act.direction,
                                    "submit": bool(act.submit),
                                    "sensitive": bool(_mtgt and _mtgt.sensitive),
                                    "say": act.say,
                                })
                                act_mem_idx[id(act)] = len(mem_steps) - 1
                        except Exception:
                            pass
                    outcomes.append(outcome)
                    history_out.append(f"Step {step}: {act.caption()} -> {'ok' if outcome.ok else outcome.detail[:120]}")
                    if stop_all or not outcome.ok:
                        outcomes += [ActionOutcome(a.call_id, ok=False, skipped=True,
                                                   detail="Not executed: an earlier action in this turn failed.")
                                     for a in res.actions[i + 1:]]
                        break
                session.record(outcomes)
                _log_timing(task, step, t_turn, t_seen, t_think, t_thought, res, shot_path)
                if verify_cfg.get("verify", True) and not dry_run and not background:
                    ran = [(a, o) for a, o in zip(res.actions, outcomes) if not o.skipped]
                    if ran:
                        la = ran[-1][0]
                        pending_verify = {"before": verifier.view(state), "ok": all(o.ok for _a, o in ran), "caption": la.caption(),
                                          "action": {"type": la.kind, "text": la.text, "target": la.target, "keys": la.keys}}
                        lc = turn_clicks[-1] if turn_clicks and turn_clicks[-1]["act"] is la else None
                        if lc is not None:
                            lc["before_region"] = (CG.region_signature(shot_path, lc["g"].x, lc["g"].y, _geo_rect(obs.geometry))
                                                   if shot_path else None)
                            lc["before_dhash"] = cur_dhash
                            lc["retried"] = False
                            lc["mem_idx"] = act_mem_idx.get(id(la))
                            pending_verify["click"] = lc
                aw_key = str((state.active_window or {}).get("address") or (state.active_window or {}).get("title") or "")
                sig = tuple([aw_key] + [
                    f"{a.kind}|{a.target}|{a.text}|{a.x // 16 if a.x is not None else None}|{a.y // 16 if a.y is not None else None}"
                    for a in res.actions
                ])
                repeat_count = repeat_count + 1 if sig == last_sig else 1
                last_sig = sig
                if repeat_count >= REPEAT_HANDOFF and res.actions and not stop_all and not monitor.is_paused():
                    repeat_count = 0
                    hand_off("stuck", "Pilot kept repeating the same step without the screen changing. "
                             "Sort it out on screen, then Continue.", step)
                elif repeat_count >= REPEAT_NUDGE and res.actions:
                    look_next = True
                    if be.escalate(session, "repeating"):
                        task.step("Using a stronger model for the rest of this task", "escalate", ok=True,
                                  detail="the same step kept repeating")
                    session.history.append(f"Note: you have done '{res.actions[0].caption()}' {repeat_count} times "
                                           "and the screen did not change. Do something different, or ask_user.")
                failed = [o for o in outcomes if not o.ok and not o.skipped and "declined" not in o.detail
                          and not o.detail.startswith("Not executed")]
                stuck_turns = stuck_turns + 1 if failed else 0
                look_next = look_next or bool(failed)
                if failed and be.escalate(session, "step failed"):
                    task.step("Using a stronger model for the rest of this task", "escalate", ok=True,
                              detail=failed[-1].detail[:120])
                if stuck_turns >= STUCK_TURNS and not stop_all and not monitor.is_paused():
                    stuck_turns = 0
                    hand_off("stuck", f"Pilot got stuck ({failed[-1].detail[:90]}). Sort it out on screen, then Continue.", step)
                if stop_all:
                    final_status, final_summary = "aborted", "Stopped at the approval card."
                    break
                if session.steps == gen:  # provider returned nothing to do: retry, never stop silently
                    empty_turns += 1
                    session.history.append("Your last reply had no action. Reply with exactly one action, "
                                           "or done / ask_user.")
                    if empty_turns >= 3:
                        final_status, final_summary = "error", "The model stopped giving actions before the task was finished."
                        break
                    continue
                empty_turns = 0
                if not dry_run and not monitor.is_paused():
                    sleep(0.25)
            finally:
                cleanup_state_files(state)
                if shot_path:
                    pathlib.Path(shot_path).unlink(missing_ok=True)

        if stopped() and final_status not in ("done",):
            final_status, final_summary = "aborted", f"Stopped: {monitor.reason}"
    finally:
        if frame_tracker is not None:
            frame_tracker.clear()
        if hold is not None:
            hold.__exit__(None, None, None)
        try:
            be.close(session)
        except Exception:
            pass
        task.finish(final_status, final_summary)
        if mem_on and not mem_blocked and final_status == "done" and steps_taken > 0 and mem_steps:
            try:
                episodic_memory.record_episode(goal, mem_steps, windows=mem_windows)
            except Exception:
                pass
        if trec is not None:
            try:
                trec.finish()
            except Exception:
                pass
        control.release(control.PILOT)
        hud.extra = {}
        if final_status == "done":
            hud.flash_and_clear("done", f"Done: {final_summary[:90]}", hold_s=1.6)
        elif final_status in ("aborted", "offline", "error", "cancelled"):
            hud.flash_and_clear("aborted", final_summary[:100], hold_s=1.6)
        else:
            hud.flash_and_clear("done", final_summary[:100], hold_s=1.4)

    return {
        "ok": final_status == "done", "status": final_status, "summary": final_summary,
        "steps": steps_taken, "backend": be.tag, "backend_id": be.id, "privacy": privacy_label(be),
        "task_id": task.id, "history": history_out, **({"note": note} if note else {}),
    }


def _geo_rect(geo: Any) -> Rect:
    return Rect(int(geo.origin_x), int(geo.origin_y), int(geo.width), int(geo.height))


RETRY_KINDS = ("click", "double_click", "right_click")
_FILE_MANAGERS = ("thunar", "nautilus", "nemo", "dolphin", "pcmanfm")


def _check_click(cc: dict[str, Any], state: ScreenState, shot_path: str, geo: Any, cur_dhash: str, task: TaskRecorder,
                 session: Any, history_out: list[str], *, ground_mode: str, step: int, stopped: bool,
                 run: Callable[[PilotAction, list[dict[str, Any]], str], tuple[ActionOutcome, bool]]) -> dict[str, Any] | None:
    """Judge last turn's pointer click on the new screen and log it (clicks.jsonl). In `retry` mode, a click that changed
    nothing is tried once more on the next nearby element; returns that retry's click record, or None for no retry.
    Never retries a click the safety classifier gated (sends, purchases, deletes...), a click that already was a retry,
    or anything while the person has control."""
    g: CG.Grounding = cc["g"]
    vd = cc.get("vd") or {}
    after = CG.region_signature(shot_path, g.x, g.y, _geo_rect(geo)) if shot_path else None
    local = CG.region_changed(cc.get("before_region"), after)
    dd = dhash_distance(cc.get("before_dhash") or "", cur_dhash)
    effect, cause = CG.outcome(vd, local, None if dd is None else dd >= 4)
    if effect == "no_effect" and g.hit is None and g.el is None:
        cause = "off_element"
    CG.append_jsonl(task.dir / "clicks.jsonl", {
        "n": cc["n"], "check": effect, "cause": cause, "local_change": local, "dhash_d": dd,
        "verify": vd.get("effect"), "verify_conf": vd.get("confidence"), "not_progress": vd.get("not_progress"),
        "retry_of": cc.get("retry_of")})
    act: PilotAction = cc["act"]
    vnote = cc.get("vnote") or ""
    ract: PilotAction | None = None
    alt: UIElement | None = None
    how = ""
    if (ground_mode == "retry" and effect == "no_effect" and not cc.get("retried") and not cc.get("gated")
            and not stopped and act.kind in RETRY_KINDS):
        pick = CG.retry_target(g, act.say, str(cc.get("detail") or ""))
        if pick is not None:
            alt, (rx, ry), how = pick
            probe = PilotAction(kind=act.kind, x=rx, y=ry, say=act.say)
            pa = probe.to_agent_action()
            gated, _why = classify_action_safety(pa["action"], pa, active_window=state.active_window,
                                                 target_element=alt, dest_element=None)
            still_there = element_at(state, rx, ry) is not None or how == "pointer"
            if not gated and still_there:   # a send / buy / delete is the model's call, with the person's OK
                ract = PilotAction(kind=act.kind, x=rx, y=ry, call_id="",
                                   say=(f"Retrying on {alt.name[:40]}" if how == "named" and alt.name else act.say))
        elif (act.kind == "click" and g.el is None and g.hit is None
              and any(fm in str((state.active_window or {}).get("class") or "").lower() for fm in _FILE_MANAGERS)):
            probe = PilotAction(kind="double_click", x=g.x, y=g.y, say=act.say)
            pa = probe.to_agent_action()
            gated, _why = classify_action_safety(pa["action"], pa, active_window=state.active_window,
                                                 target_element=None, dest_element=None)
            if not gated:
                how = "double_click"
                ract = PilotAction(kind="double_click", x=g.x, y=g.y, call_id="", say=act.say)
    if ract is None:
        if not vnote and effect == "no_effect":
            cls = str((state.active_window or {}).get("class") or "").lower()
            hint = (" (in a file manager, double-click a folder or file to open it)"
                    if act.kind == "click" and g.el is None and g.hit is None
                    and any(fm in cls for fm in _FILE_MANAGERS) else "")
            vnote = f"Check: the last click ('{act.caption()}') changed nothing on the screen. Try something different{hint}."
        if vnote:
            session.history.append(vnote)
        return None
    rclicks: list[dict[str, Any]] = []
    outcome, _stop = run(ract, rclicks, "a11y" if how == "named" else "off")
    if not rclicks:
        if vnote:
            session.history.append(vnote)
        return None
    rc = rclicks[-1]
    rc["retried"] = True
    rc["retry_of"] = cc["n"]
    rc["before_region"] = CG.region_signature(shot_path, rc["g"].x, rc["g"].y, _geo_rect(geo)) if shot_path else None
    rc["before_dhash"] = cur_dhash
    what = f"“{alt.name[:40]}”" if alt is not None and alt.name else "it"
    how_txt = ("with a double-click" if how == "double_click"
               else "with the mouse" if how == "pointer" else "on the matching control nearby")
    note = (f"Pilot: the click for '{act.caption()}' changed nothing, so Pilot clicked {what} again "
            f"{how_txt} ({'ok' if outcome.ok else outcome.detail[:80]}). Check the screen before going on.")
    session.history.append(note)
    history_out.append(f"Step {step}: {note}")
    return rc


def _system_state_line(state: ScreenState) -> str:
    """SYSTEM STATE for the model, reusing this step's window list (no second hyprctl call)."""
    from system.agent_api import state_line  # type: ignore
    return state_line(windows=state.windows, active_window=state.active_window or {})


def _run_set(act: PilotAction, dry_run: bool) -> tuple[bool, str]:
    """A settings change through the Obuntu Agent API. The approval card (if this capability is
    confirm-class) already ran in _run_one, so the change counts as approved here."""
    try:
        from system import agent_api  # type: ignore
    except Exception:
        return False, "Obuntu Agent API is not installed; change this setting on screen"
    res = agent_api.apply(act.target, act.text, approved=True, dry_run=dry_run)
    return bool(res.get("ok")), "SET " + agent_api.summarize_result(res)


def _observe(obs_fn: Callable[..., ScreenState], background: bool, bg_window: dict[str, Any] | None,
             redact: bool, hud: Any) -> ScreenState:
    if not background:
        kw: dict[str, Any] = {"tier": "atspi", "redact_pii": redact}
        if hud is not None:
            kw["hud"] = hud
        return obs_fn(**kw)
    monitors, windows, _active, cursor = get_hyprland_context()
    win = bg_window or {}
    if win.get("address"):
        win = next((w for w in windows if w.get("address") == win["address"]), win)
    els = collect_atspi_elements(win, redact_pii=redact) if win else []
    return ScreenState(timestamp=time.time(), monitors=monitors, windows=windows, active_window=win,
                       cursor=cursor, elements=els, tiers_used=["hyprland", "atspi-background"])


def _ask_user(question: str, hud: Any, task: TaskRecorder, monitor: Any, step: int, steps_limit: int,
              sleep: Callable[[float], None]) -> str | None:
    REPLY_PATH.unlink(missing_ok=True)
    task.update(status="needs_you", question=question[:300])
    hud.extra["paused_reason"] = "question"
    hud.update(status="paused", caption=f"Question: {question[:120]}", step=step, max_steps=steps_limit)
    t0 = time.monotonic()
    try:
        reminded = False
        while not monitor.aborted:
            if not reminded and time.monotonic() - t0 > REMIND_AFTER_S:
                reminded = True
                _remind("Pilot has a question", question[:120])
            if REPLY_PATH.is_file():
                try:
                    data = json.loads(REPLY_PATH.read_text())
                    if data.get("task_id") in (task.id, None, ""):
                        txt = str(data.get("text", "")).strip()
                        if txt:
                            return txt[:500]
                except Exception:
                    pass
                REPLY_PATH.unlink(missing_ok=True)
            sleep(0.2)
        return None
    finally:
        REPLY_PATH.unlink(missing_ok=True)
        hud.extra["paused_reason"] = ""
        task.update(status="running", question="")


def _adopt_background_window(query: str, current: dict[str, Any] | None) -> dict[str, Any] | None:
    q = (query or "").strip().lower()
    deadline = time.monotonic() + 4.0
    while time.monotonic() < deadline:
        clients = hypr_request("clients", as_json=True) or []
        for c in clients if isinstance(clients, list) else []:
            cls, tit = str(c.get("class", "")).lower(), str(c.get("title", "")).lower()
            if q and (q in cls or q in tit):
                addr = c.get("address", "")
                ws = str((c.get("workspace") or {}).get("name", ""))
                if addr and ws != SPECIAL_WS:
                    hypr_dispatch(f"movetoworkspacesilent {SPECIAL_WS},address:{addr}")
                at, sz = c.get("at") or [0, 0], c.get("size") or [0, 0]
                return {"address": addr, "class": c.get("class", ""), "title": c.get("title", ""),
                        "pid": int(c.get("pid", 0) or 0), "workspace": SPECIAL_WS,
                        "x": int(at[0]), "y": int(at[1]), "w": int(sz[0]), "h": int(sz[1])}
        time.sleep(0.3)
    return current


CG_KINDS = ("click", "double_click", "triple_click", "right_click", "type")


def _scroll_pos(act: PilotAction, state: ScreenState) -> tuple[int, int] | None:
    """Where a wheel scroll goes: the requested point if it sits inside a window on this workspace, else the centre
    of the active window. Models often scroll at (500, 500), which lands in the gap between two tiled windows."""
    aw = state.active_window or {}
    aw_w, aw_h = int(aw.get("w") or 0), int(aw.get("h") or 0)
    aw_centre = (int(aw.get("x") or 0) + aw_w // 2, int(aw.get("y") or 0) + aw_h // 2) if aw_w > 40 and aw_h > 40 else None
    if act.x is None or act.y is None:
        return aw_centre
    x, y = int(act.x), int(act.y)
    ws = str(aw.get("workspace") or "")
    wins = [w for w in (state.windows or []) if not ws or not w.get("workspace") or str(w.get("workspace")) == ws]
    if aw_w > 40 and aw_h > 40 and aw not in wins:
        wins.append(aw)
    if not wins:
        return (x, y)
    for w in wins:
        wx, wy, ww, wh = int(w.get("x") or 0), int(w.get("y") or 0), int(w.get("w") or 0), int(w.get("h") or 0)
        if ww > 40 and wh > 40 and wx <= x < wx + ww and wy <= y < wy + wh:
            return (x, y)
    return aw_centre or (x, y)


def _find_el(state: ScreenState, el_id: str) -> UIElement | None:
    low = (el_id or "").strip().lower()
    return next((e for e in state.elements if e.id.lower() == low), None)


_FOCUS_KEYS = frozenset({
    "tab", "shift+tab", "iso_left_tab", "ctrl+l", "ctrl+t", "ctrl+n", "ctrl+f", "ctrl+k", "alt+d", "f6", "slash", "/",
})


def _batch_focuses_input(act: PilotAction) -> bool:
    if act.kind in ("click", "double_click", "triple_click", "element_click", "open_app", "focus_window"):
        return True
    if act.kind == "key":
        return (act.keys or "").strip().lower() in _FOCUS_KEYS
    return False


def _run_one(act: PilotAction, state: ScreenState, be: PilotProvider, actuator: Any, hud: Any, monitor: Any,
             task: TaskRecorder, step: int, steps_limit: int, confirm_enabled: bool, dry_run: bool,
             background: bool, redact: bool, label: str, ground_mode: str = "off", type_focus: bool = False,
             clicks: list[dict[str, Any]] | None = None) -> tuple[ActionOutcome, bool]:
    """Safety gate + execution for one action. Returns (outcome, stop_everything).

    Pointer clicks from a vision model go through click_ground first: on a tree element under the point
    Pilot clicks (or invokes) that element from its exact box, and a point just outside one snaps onto it.
    `clicks` (when given) receives one record per pointer click for the post-click check."""
    g: CG.Grounding | None = None
    if act.kind in CG_KINDS and act.x is not None and act.y is not None and not background:
        try:
            g = CG.ground(state, act.x, act.y, mode_=ground_mode, editable=act.kind == "type")
            if g.el is not None:
                act.x, act.y = g.x, g.y
        except Exception:
            g = None
    a = act.to_agent_action()
    name = a["action"]
    target_el = _find_el(state, act.element_id) if act.element_id else element_at(state, act.x, act.y)
    if g is not None and g.el is not None:
        target_el = g.el
    focus_field = None
    if act.kind == "type" and act.x is None and type_focus and not background:
        note = ""
        try:
            again = getattr(task, "not_typed", None) == act.text and not act.submit   # told once already; never submit a guess
            focus_field = CG.type_focus_target(state, act.caption(), act.text, insist=again)
            note = "" if focus_field is not None else CG.not_typed_note(state, act.text)
        except Exception:
            focus_field = None
        task.not_typed = act.text if note else None
        if note:    # typing now would go nowhere, and "typed N chars" would tell the model it worked
            task.step(act.caption(), act.kind, ok=False, detail="not typed: no field has the keyboard")
            return ActionOutcome(act.call_id, ok=False, detail=note), False
        if focus_field is not None:
            target_el = focus_field     # the safety check sees the field the text goes into
    dest_el = element_at(state, act.x2, act.y2) if act.kind == "drag" else None
    rect = target_el.rect if target_el else (Rect(act.x - 18, act.y - 18, 36, 36) if act.x is not None else None)
    say = act.caption()

    # 0. Passwords and codes are the person's job: hand off instead of asking to approve.
    if act.kind in ("type", "element_type"):
        field = target_el or next((e for e in state.elements if e.focused and e.editable), None)
        if field is not None and (field.sensitive or "password" in field.role.lower()):
            task.step(say, act.kind, ok=False, detail="handed to the user (password field)")
            return ActionOutcome(act.call_id, ok=False,
                                 detail=f"HANDOFF: “{(field.name or 'This field')[:40]}” is a password field. Type it in yourself; Pilot never types passwords."), False

    # 1. Gate: Obuntu's classifier, plus any provider-raised safety check.
    gated, why = (False, "")
    if name not in ("wait",):
        gated, why = classify_action_safety(name, a, active_window=state.active_window,
                                            target_element=target_el, dest_element=dest_el)
    if act.approval_reason:
        gated, why = True, act.approval_reason
    approved = False
    if gated and (confirm_enabled or act.approval_reason):
        monitor.suspend_mouse_takeover(True)
        try:
            dec = hud.request_confirmation(_describe(act, target_el), why, target_rect=rect)
        finally:
            monitor.suspend_mouse_takeover(False)
        task.step(say, act.kind, ok=dec == "approve", detail=f"approval: {dec}", approval=why)
        if dec == "abort":
            log_computer_audit(name, a, model=label, status="denied", window=state.active_window.get("title", ""))
            return ActionOutcome(act.call_id, ok=False, detail="The user stopped the task at the approval card."), True
        if dec != "approve":
            log_computer_audit(name, a, model=label, status="denied", window=state.active_window.get("title", ""))
            return ActionOutcome(act.call_id, ok=False, detail="The user declined this step. Choose a different approach or ask."), False
        approved = True

    # 2. Execute.
    hud.update(status="active", caption=say, step=step, max_steps=steps_limit, target_rect=rect,
               target_label=(target_el.name if target_el else "")[:60],
               ripple=(act.x, act.y) if act.x is not None and act.kind != "move" else None, model_label=label)
    t_exec = time.monotonic()
    if focus_field is not None and not dry_run:
        fok, fdet = actuator.click_element(focus_field.rect.cx, focus_field.rect.cy, el=focus_field,
                                           expected_window_addr=str(state.active_window.get("address", "")))
        if not fok:
            return ActionOutcome(act.call_id, ok=False, detail=f"could not focus {focus_field.name[:40]!r}: {fdet}"), False
    ok, detail = _execute(act, state, actuator, monitor, dry_run, background, redact, target_el,
                          ground=g if g is not None and g.el is not None else None)
    if focus_field is not None:
        detail = f"focused {focus_field.name[:40]!r} first; {detail}"
    if g is not None:
        row = CG.log_row(g, n=task._n + 1, kind=act.kind, say=say, ok=ok, detail=detail,
                         ms=(time.monotonic() - t_exec) * 1000)
        row["gated"] = bool(gated)
        CG.append_jsonl(task.dir / "clicks.jsonl", row)
        if clicks is not None:
            clicks.append({"g": g, "n": row["n"], "act": act, "gated": bool(gated), "ok": ok, "detail": detail})
    if detail.startswith("NEEDS_FOREGROUND"):
        return ActionOutcome(act.call_id, ok=False, detail=detail), False
    log_computer_audit(name, a, model=label, status="ok" if ok else "err",
                       window=state.active_window.get("title", ""), confirmed=approved)
    if not approved:
        task.step(say, act.kind, ok=ok, detail=detail, target=(target_el.name if target_el else ""))
    else:
        task.step(f"{say} (approved)", act.kind, ok=ok, detail=detail)
    return ActionOutcome(act.call_id, ok=ok, detail=detail or ("OK" if ok else "failed"), acknowledged=approved), False


def _describe(act: PilotAction, el: UIElement | None) -> str:
    where = f" on “{el.name[:40]}”" if el and el.name else ""
    if act.kind in ("type", "element_type"):
        return f"Type “{act.text[:60]}”{' and press Enter' if act.submit else ''}{where}"
    if act.kind == "key":
        return f"Press {act.keys}{where}"
    if act.kind == "open_url":
        return f"Open {act.text[:80]}"
    if act.kind == "set":
        return f"Change the setting {act.target[:40]} to “{act.text[:40]}”"
    return f"{act.caption()}{where}"


def _execute(act: PilotAction, state: ScreenState, actuator: Any, monitor: Any, dry_run: bool,
             background: bool, redact: bool, target_el: UIElement | None,
             ground: CG.Grounding | None = None) -> tuple[bool, str]:
    addr = str(state.active_window.get("address", ""))
    k = act.kind
    if background:
        return _execute_background(act, state, dry_run, target_el)
    if k == "set":
        return _run_set(act, dry_run)
    if k == "screenshot":
        return True, "OK"
    if k == "noop":
        return False, f"Obuntu cannot do '{act.raw.get('name') or act.raw.get('type') or 'this'}' yet"
    if act.modifiers and k in ("click", "double_click", "triple_click", "right_click", "middle_click", "scroll", "drag"):
        return False, f"Holding {act.modifiers} during a mouse action is not supported yet; use a keyboard shortcut"
    if k in ("click", "double_click", "triple_click", "right_click", "middle_click"):
        if act.x is None:
            return False, "click without a position"
        btn = {"right_click": "right", "middle_click": "middle"}.get(k, "left")
        if monitor is not None:
            monitor.mark_ai_cursor_move(act.x, act.y, grace_s=1.2)
        if ground is not None and ground.el is not None and ground.el.source in CG.TREE_SOURCES and btn != "middle":
            # exact element: CDP / AT-SPI action first, the pointer at the box centre as the fallback
            return actuator.click_element(act.x, act.y, el=ground.el, button=btn, double=k == "double_click",
                                          triple=k == "triple_click", expected_window_addr=addr)
        return actuator.click(act.x, act.y, button=btn, double=k == "double_click", triple=k == "triple_click",
                              expected_window_addr=addr)
    if k == "element_click":
        el = _find_el(state, act.element_id)
        if not el:
            return False, f"{act.element_id} is no longer on screen"
        if monitor is not None:
            monitor.mark_ai_cursor_move(el.rect.cx, el.rect.cy, grace_s=1.2)
        return actuator.click_element(el.rect.cx, el.rect.cy, el=el, expected_window_addr=addr)
    if k in ("move", "hover"):
        el = _find_el(state, act.element_id) if act.element_id else None
        x, y = (el.rect.cx, el.rect.cy) if el else (act.x, act.y)
        if x is None:
            return False, "hover without a position"
        if monitor is not None:
            monitor.mark_ai_cursor_move(x, y, grace_s=1.2)
        return actuator.hover(x, y)
    if k == "drag":
        if None in (act.x, act.y, act.x2, act.y2):
            return False, "drag needs two positions"
        if monitor is not None:
            monitor.mark_ai_cursor_move(act.x2, act.y2, grace_s=2.0)
        return actuator.drag(act.x, act.y, act.x2, act.y2, expected_window_addr=addr)
    if k == "scroll":
        pos = _scroll_pos(act, state)
        return actuator.scroll(act.direction or "down", max(1, min(15, act.amount or 3)), pos=pos)
    if k == "type":
        if act.x is not None:  # Gemini type_text_at: click the field first
            ok, d = actuator.click(act.x, act.y, expected_window_addr=addr)
            if not ok:
                return ok, d
        return actuator.type_text(act.text, expected_window_addr=addr, submit=act.submit)
    if k == "element_type":
        el = _find_el(state, act.element_id)
        if not el:
            return False, f"{act.element_id} is no longer on screen"
        return actuator.type_into_element(act.text, target_pos=(el.rect.cx, el.rect.cy), el=el,
                                          expected_window_addr=addr, submit=act.submit)
    if k == "key":
        ok, d = True, ""
        for _ in range(max(1, min(20, act.repeat))):
            ok, d = actuator.press_key(act.keys)
            if not ok:
                break
        return ok, d
    if k == "wait":
        if not dry_run:
            time.sleep(max(0.2, min(5.0, act.seconds or 1.0)))
        return True, "waited"
    if k == "open_app":
        return actuator.open_app(act.target, state.windows)
    if k == "open_url":
        return actuator.open_url(act.text or act.target)
    if k == "focus_window":
        return actuator.focus_window(act.target, state.windows)
    if k == "switch_tab":
        return (True, f"[dry-run] switch_tab({act.target})") if dry_run else activate_tab(act.target)
    if k == "recipe":
        return run_recipe(act.target, act.text, str(state.active_window.get("class", "")), actuator,
                          expected_window_addr=addr)
    if k == "macro":
        return play_macro(act.target, act.text, actuator=actuator, monitor=monitor, redact_pii=redact)
    if k == "extract_text":
        if dry_run:
            return True, "[dry-run] read the window text"
        ok, txt = extract_screen_text(state, redact_pii=redact, max_chars=900)
        return (ok, f"WINDOW TEXT:\n{txt[:700]}") if ok else (False, "no readable text found")
    return False, f"unsupported action {k}"


def _execute_background(act: PilotAction, state: ScreenState, dry_run: bool,
                        target_el: UIElement | None) -> tuple[bool, str]:
    """Semantic-only execution that never touches the user's pointer or keyboard focus."""
    k = act.kind
    if k == "set":  # settings never need the pointer or keyboard
        return _run_set(act, dry_run)
    if k == "open_app":
        q = (act.target or "").strip().lower()
        if any(q and (q in str(w.get("class", "")).lower() or q in str(w.get("title", "")).lower()) for w in state.windows):
            return True, f"using the open {act.target} window (moved out of sight)"
        from .actuator import resolve_app_command
        from .app_resolve import not_an_app_message
        found = resolve_app_command(q)
        if not found:
            return False, not_an_app_message(act.target, state.windows)
        exe = found[0]
        if dry_run:
            return True, f"[dry-run] open {act.target} on the hidden Pilot workspace"
        ok, _ = hypr_dispatch(f"exec [workspace {SPECIAL_WS} silent] {exe}")
        return (True, f"opened {act.target} out of sight") if ok else (False, "Hyprland refused to start the app")
    if k == "focus_window":
        return True, f"working in {act.target} out of sight"
    if k == "open_url":
        url = (act.text or act.target).strip()
        if not url.lower().startswith(("http://", "https://")):
            url = "https://" + url
        if dry_run:
            return True, f"[dry-run] open {url} out of sight"
        ok, _ = hypr_dispatch(f"exec [workspace {SPECIAL_WS} silent] xdg-open {json.dumps(url)}")
        return (True, f"opened {url}") if ok else (False, "could not open the address")
    if k == "element_click":
        el = _find_el(state, act.element_id)
        if not el:
            return False, f"{act.element_id} is no longer on screen"
        if dry_run:
            return True, f"[dry-run] activate {el.name[:40]}"
        ok, msg = atspi_invoke_click(el)
        return (True, msg) if ok else (False, "NEEDS_FOREGROUND: this control can only be clicked with the mouse")
    if k == "element_type" and not act.submit:
        el = _find_el(state, act.element_id)
        if not el:
            return False, f"{act.element_id} is no longer on screen"
        if dry_run:
            return True, f"[dry-run] fill {el.name[:40]}"
        status, msg, _focused = atspi_set_text(el, act.text)
        return (True, msg) if status == "ok" else (False, "NEEDS_FOREGROUND: this field needs real typing")
    if k == "extract_text":
        names = [f"{e.role}: {e.name}" + (f" = {e.value}" if e.value else "") for e in state.elements[:60] if e.name or e.value]
        return True, "WINDOW TEXT:\n" + "\n".join(names)[:700]
    if k in ("wait", "screenshot"):
        return True, "OK"
    return False, f"NEEDS_FOREGROUND: '{act.caption()}' needs the mouse or keyboard"


def handback() -> bool:
    """The person hands control back: Pilot takes a fresh look and carries on with its plan."""
    from . import hud as _hud
    existed = PAUSE_FLAG_PATH.exists()
    control.hand_back()
    PAUSE_FLAG_PATH.unlink(missing_ok=True)
    _hud.sync_external_pause(False)
    return existed


def private_password_allowed() -> bool:
    """Organisation policy ([computer] allow_secret_requests) and the master computer switch."""
    try:
        from ai import providers as ap  # type: ignore
        c = ap.load_full_policy()["computer"]
        return bool(c.get("enabled", True)) and bool(c.get("allow_secret_requests", True))
    except Exception:
        return True


def request_private_password() -> bool:
    """"Type your password privately": Pilot shows the private card and types it. False when no sign-in is waiting."""
    try:
        d = json.loads(PAUSE_FLAG_PATH.read_text())
    except Exception:
        return False
    if not isinstance(d, dict) or d.get("reason") != "handoff" or not d.get("secret_offer"):
        return False
    d["private"] = True
    PAUSE_FLAG_PATH.write_text(json.dumps(d) + "\n")
    os.chmod(PAUSE_FLAG_PATH, 0o600)
    return True


def type_private_password(hud: Any, actuator: Any, state: Any, goal: str = "") -> tuple[bool, str]:
    """Ask for the password on the private card, then type it into the password field that has the focus.
    The value goes card -> broker -> wtype; Pilot, its model, its history and the task record never hold it.
    Returns (typed, history note for the model | plain reason it could not)."""
    from . import secret_vault as sv
    from .perception import focus_target_of, keyboard_focus

    def live() -> dict:
        a = hypr_request("activewindow", as_json=True)
        return dict(a) if isinstance(a, dict) and a.get("address") else {}

    field = next((e for e in (getattr(state, "elements", None) or []) if e.editable and (e.sensitive or "password" in e.role.lower())), None)

    def refusal() -> tuple[str, dict]:
        win = live()
        target = focus_target_of(field, win) if field is not None else ({"kind": "window", "address": win.get("address", ""),
                                                                           "class": win.get("class", "")} if win else None)
        return sv.secret_focus_refusal(target, keyboard_focus(active=win), win,
                                       atspi_focus=sv.atspi_focused(int(win.get("pid", 0) or 0)) if win else None), win

    if field is not None and field.rect is not None:
        cx, cy = field.rect.x + field.rect.w // 2, field.rect.y + field.rect.h // 2
        actuator.click(cx, cy)
        time.sleep(0.25)
    why, win = refusal()
    if why:
        return False, "Pilot could not find the password field to type into. " + why.replace("Refused: ", "")
    label = (field.name if field is not None and field.name else str(win.get("title") or win.get("class") or "sign-in"))[:50]
    got, why = sv.ask(hud.request_confirmation, "pilot", "Pilot", label,
                      f"Pilot needs your password to carry on: {goal[:100]}", "password")
    if not got:
        return False, why
    hud.update(status="active", caption="Typing your password privately")   # takes the card down; it held the keyboard
    time.sleep(0.6)
    why, win = refusal()                       # the screen may have changed while the card was open
    if why:
        return False, why
    from .actuator import agent_typing
    with agent_typing(40):
        ok, err = sv.type_ref(got["ref"], "pilot")
    if not ok:
        return False, err or "typing failed"
    log_computer_audit("secret_type", {"target": str(win.get("class", ""))[:40]}, model="pilot", status="ok", window=str(win.get("title", "")))
    return True, ("The user typed their password privately and Pilot entered it into the password field; you never see it. "
                  "Look at the screen again and carry on from where you left off (for example press Return or click the sign-in "
                  "button). Never type passwords or codes yourself.")


def accept_handoff() -> bool:
    """"I'll handle it": keep Pilot paused and let the card step aside. False when nothing is waiting."""
    try:
        d = json.loads(PAUSE_FLAG_PATH.read_text())
    except Exception:
        return False
    if not isinstance(d, dict) or d.get("reason") != "handoff":
        return False
    d["accepted"] = True
    PAUSE_FLAG_PATH.write_text(json.dumps(d) + "\n")
    os.chmod(PAUSE_FLAG_PATH, 0o600)
    return True


def pause(reason: str = "user") -> None:
    from . import hud as _hud
    get_runtime_dir()
    control.yield_to_user("You took over" if reason == "takeover" else "Paused")
    PAUSE_FLAG_PATH.write_text(json.dumps({"ts": time.time(), "reason": reason}) + "\n")
    os.chmod(PAUSE_FLAG_PATH, 0o600)
    _hud.sync_external_pause(True, reason)


def reply(text: str, task_id: str = "") -> None:
    _write_json(REPLY_PATH, {"task_id": task_id, "text": text[:500], "ts": time.time()})
