"""Diagnosis = context pack + known-fix rules (always) + a local AI explanation (only when asked).
The AI only ever EXPLAINS in words; it never runs anything. Fixes come from the rules, and each one needs approval."""
from __future__ import annotations

import time
from typing import Any, Callable

from . import context as cx
from . import core, fixes
from .redact import redact
from .store import Store

SYSTEM_PROMPT = ("You are Obuntu Doctor on Ubuntu 26.04 LTS + Hyprland. Something went wrong on this computer. "
                 "Explain the most likely cause in plain words (2-4 sentences), say how sure you are, and what the "
                 "person could safely try next. Prefer Obuntu's own menu/panel actions; never suggest a destructive "
                 "command. If a known fix is listed, say whether it fits. Names and addresses were hidden on purpose.")


def diagnose(p: dict[str, Any], store: Store, runner: Callable[[list[str]], str] = core._run, **kw) -> dict[str, Any]:
    """Build the context, run the rules, keep the result with the problem. Changes nothing on the system."""
    ctx = cx.build_context(p, runner, **{k: v for k, v in kw.items() if k in ("history", "release", "now")})
    fx = fixes.propose(p, ctx, runner, home=kw.get("home"), now=kw.get("now"))
    diag = {"ts": int(time.time()), "fixes": fx, "advice": fixes.advice(ctx), "rules": [f["rule"] for f in fx],
            "context": ctx["sections"], "facts": {k: ctx["facts"].get(k) for k in ("unit_state", "package", "versions")},
            "ai": (p.get("diagnosis") or {}).get("ai")}
    fields: dict[str, Any] = {"diagnosis": diag}
    if p.get("status") == "new":
        fields["status"] = "diagnosed"
    store.update(p["id"], **fields)
    return diag


def ai_preview(p: dict[str, Any], ctx_sections: list[dict[str, str]], cfg: dict[str, Any] | None = None) -> dict[str, Any]:
    """What the AI would be given and where it goes (the owner sees this first)."""
    from ai import explain as ex
    text = redact(cx.render({"sections": ctx_sections})) + "\n\nQuestion: What most likely went wrong, and what should I try?"
    return {"route": ex.route_note(cfg), "text": text, "bytes": len(text.encode())}


def ai_explain(p: dict[str, Any], store: Store, *, allow_cloud: bool = False, cfg: dict[str, Any] | None = None,
               infer: Callable[..., tuple[str, str]] | None = None, text: str | None = None) -> dict[str, Any]:
    """Ask the AI the policy allows. A cloud route needs allow_cloud (the owner agreed in the preview);
    the local model is the default. `text` is the (possibly edited) preview text and is redacted again."""
    from ai import explain as ex
    from ai import providers as ap
    diag = p.get("diagnosis") or {}
    if not diag:
        return {"ok": False, "error": "Diagnose first."}
    route = ex.route_note(cfg)
    if not route["ok"]:
        return {"ok": False, "error": route["note"], "route": route}
    if not route["local"] and not allow_cloud:
        return {"ok": False, "needs_consent": True, "error": route["note"], "route": route}
    prompt = redact(text if text is not None else ai_preview(p, diag.get("context", []), cfg)["text"])[:ex.CAP_TOTAL + 600]
    fn = infer or (lambda pr, sy, **kw: ap.chat_complete([{"role": "user", "content": pr}], system_prompt=sy, cfg=cfg or ap.load_policy(), task="doctor", **kw))
    ans, backend = fn(prompt, SYSTEM_PROMPT, role="default", provider=route["provider"], model=route["model"])
    ai = {"ts": int(time.time()), "answer": redact(ans or "")[:3000], "backend": backend, "local": route["local"]}
    diag["ai"] = ai
    store.update(p["id"], diagnosis=diag)
    return {"ok": True, **ai, "route": route}
