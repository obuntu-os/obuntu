"""Phone companion <-> the desktop's approval and password cards.

The phone is one more way to answer the card that is on screen, never a stronger one:
  * it answers only the live card, by its nonce (the same nonce the on-screen card uses), once;
  * the answer goes into the same confirm.resp.json the on-screen card writes, created exclusively, so whoever
    answers first wins (the desk's own write happens within the asker's 80 ms poll; the phone sees "answered
    at the desk" instead of overwriting it);
  * an access card's scopes are cut down to the offered ones and "remember" only when the card offers it
    (computer/grants.read_decision, the desk's own rule); a password card can only be answered with a password
    (approve without one is refused), which goes straight into the per-user broker (computer/secret_vault);
  * nothing is approved for later: no "approve all", no auto-answer; each card is a separate, signed request.
Desktop access is injectable so the unit tests need no desktop.
"""
from __future__ import annotations

import hashlib
import json
import os
import pathlib
import re
import secrets
import subprocess
import threading
import time
from typing import Any, Callable

from . import core


def _paths() -> tuple[pathlib.Path, pathlib.Path]:
    from computer import CONFIRM_REQ_PATH, CONFIRM_RESP_PATH
    return CONFIRM_REQ_PATH, CONFIRM_RESP_PATH


def _run_json(argv: list[str]) -> Any:
    try:
        r = subprocess.run(argv, capture_output=True, text=True, timeout=8)
        return json.loads(r.stdout or "[]") if r.returncode == 0 else []
    except (OSError, subprocess.SubprocessError, ValueError):
        return []


CLEAN_KEEP = 600.0
NOTES_LIMIT = 30


class Desk:
    def __init__(self, *, req_path: pathlib.Path | None = None, resp_path: pathlib.Path | None = None,
                 broker_submit: Callable[[str, str], bool] | None = None,
                 notifier: Callable[[str, str], None] | None = None,
                 audit: Callable[[dict], None] | None = None,
                 notify_rows: Callable[[], Any] | None = None,
                 redactor: Callable[[str], str] = core.redact_text) -> None:
        rq, rs = (req_path, resp_path) if req_path and resp_path else _paths()
        self.req_path, self.resp_path = rq, rs
        self._submit = broker_submit
        self._notify = notifier or self._notify_send
        self._audit = audit or self._audit_file
        self._rows = notify_rows or (lambda: _run_json(["obuntu-notify-ctl", "history", "--json"]))
        self.redactor = redactor
        self._clean: dict[str, list[dict[str, Any]]] = {}
        self._clean_since = time.monotonic()

    # ---- reading
    def pending(self) -> dict[str, Any] | None:
        """The card on screen right now: a live asker and time left (computer/hud.card_is_live)."""
        try:
            if self.req_path.is_symlink() or not self.req_path.is_file():
                return None
            req = json.loads(self.req_path.read_text())
        except (OSError, ValueError):
            return None
        try:
            from computer.hud import card_is_live
        except Exception:
            return None
        return req if isinstance(req, dict) and card_is_live(req) else None

    @staticmethod
    def seen_tag(req: dict) -> str:
        """Binds an answer to the exact card text the phone displayed."""
        return hashlib.sha256((str(req.get("nonce")) + "\n" + str(req.get("summary")) + "\n" + str(req.get("reason"))).encode()).hexdigest()[:16]

    def public(self, req: dict | None) -> dict[str, Any] | None:
        """The card as the phone may see it: the on-screen words, never the broker's nonce or the asker's pid."""
        if not req:
            return None
        kind = str(req.get("kind") or "plain")
        kind = kind if kind in ("access", "secret") else "plain"
        card: dict[str, Any] = {"id": str(req["nonce"]), "kind": kind, "seen": self.seen_tag(req),
                                "summary": str(req.get("summary", ""))[:160], "reason": str(req.get("reason", ""))[:160],
                                "client": str(req.get("client", ""))[:40], "deadline": float(req.get("deadline") or 0)}
        if kind == "access":
            card["scopes"] = [{"id": str(s.get("id", ""))[:40], "label": str(s.get("label", ""))[:80],
                              "detail": str(s.get("detail", ""))[:200], "checked": bool(s.get("checked"))}
                             for s in req.get("scopes", []) if isinstance(s, dict)]
            card["can_remember"] = bool(req.get("can_remember"))
            card["remember_note"] = str(req.get("remember_note", ""))[:160]
            card["agent_reason"] = str(req.get("agent_reason", ""))[:200]
        if kind == "secret":
            card["label"] = str(req.get("label", ""))[:60]
            card["secret_kind"] = str(req.get("secret_kind", "password"))[:12]
            card["agent_reason"] = str(req.get("agent_reason", ""))[:200]
        return card

    def notifications(self) -> list[dict[str, Any]]:
        """Asked for every few seconds while a phone is connected: an alert is cleaned once, then remembered."""
        rows, all_apps = self._rows(), bool(core.load_prefs().get("all_alerts", False))
        now = time.monotonic()
        if now - self._clean_since > CLEAN_KEEP:      # names to hide can change (a new Wi-Fi network): start again now and then
            self._clean, self._clean_since = {}, now
        out, used = [], {}
        for r in rows if isinstance(rows, list) else []:
            if len(out) >= NOTES_LIMIT:
                break
            key = json.dumps([r, all_apps], sort_keys=True, default=str)
            used[key] = self._clean[key] if key in self._clean else core.clean_notifications([r], self.redactor, all_apps=all_apps)
            out += used[key]
        self._clean = used
        return [dict(n) for n in out]

    # ---- answering
    def _write_resp(self, payload: dict) -> bool:
        """Create confirm.resp.json for this card unless somebody answered it first."""
        tmp = self.resp_path.with_name(f"{self.resp_path.name}.{os.getpid()}.{secrets.token_hex(4)}.tmp")
        fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0), 0o600)
        try:
            with os.fdopen(fd, "w") as f:
                f.write(json.dumps(payload, separators=(",", ":")))
            for _ in range(2):
                try:
                    os.link(tmp, self.resp_path)
                    return True
                except FileExistsError:
                    try:
                        cur = json.loads(self.resp_path.read_text())
                    except (OSError, ValueError):
                        cur = {}
                    if cur.get("nonce") == payload["nonce"]:
                        return False
                    self.resp_path.unlink(missing_ok=True)      # a leftover from a card long gone
            return False
        finally:
            tmp.unlink(missing_ok=True)

    def answer(self, nonce: str, body: dict, device: dict) -> tuple[int, dict]:
        req = self.pending()
        if not req or str(req.get("nonce")) != str(nonce):
            return 409, {"error": "That card is no longer waiting."}
        if str(body.get("seen")) != self.seen_tag(req):
            return 409, {"error": "The card changed. Look again."}
        dec = str(body.get("decision", "")).lower()
        if dec not in ("approve", "deny", "abort"):
            return 400, {"error": "Choose approve, deny or stop."}
        kind = str(req.get("kind") or "plain")
        extra: dict[str, Any] = {}
        if kind == "secret" and dec == "approve":
            return 400, {"error": "A password card is answered by sending the password."}
        if kind == "access":
            from computer import grants
            offered = [str(s.get("id")) for s in req.get("scopes", []) if isinstance(s, dict)]
            d = grants.read_decision(body, offered, bool(req.get("can_remember")))
            dec = d["decision"]
            if dec == "approve":
                extra = {"scopes": d["scopes"], "remember": d["remember"]}
        elif kind == "plain" and (body.get("scopes") or body.get("remember")):
            return 400, {"error": "This card has no scopes."}
        payload = {"nonce": str(req["nonce"]), "decision": dec, "ts": time.time(), "via": "phone", "device": device["name"], **extra}
        if not self._write_resp(payload):
            return 409, {"error": "Already answered at the desk."}
        self._announce(device, dec, kind, str(req.get("summary", "")))
        return 200, {"ok": True, "decision": dec}

    def password(self, nonce: str, seen: str, value: bytearray, device: dict) -> tuple[int, dict]:
        """`value` is zeroed whatever happens. It goes to the broker as one line, exactly as the on-screen field does."""
        try:
            req = self.pending()
            if not req or str(req.get("nonce")) != str(nonce) or req.get("kind") != "secret":
                return 409, {"error": "That card is no longer waiting."}
            if str(seen) != self.seen_tag(req):
                return 409, {"error": "The card changed. Look again."}
            if not value or b"\n" in value or b"\r" in value or len(value) > 1024:
                return 400, {"error": "That password cannot be used."}
            try:
                text = value.decode("utf-8")
            except UnicodeDecodeError:
                return 400, {"error": "That password cannot be used."}
            submit = self._submit
            if submit is None:
                from computer import secret_vault
                submit = secret_vault.submit
            try:
                ok = bool(submit(str(req.get("secret_nonce", "")), text))
            except Exception:
                ok = False
            del text
            if not ok:
                return 409, {"error": "The password service could not take it."}
            payload = {"nonce": str(req["nonce"]), "decision": "approve", "ts": time.time(), "via": "phone", "device": device["name"]}
            if not self._write_resp(payload):
                return 409, {"error": "Already answered at the desk."}
            self._announce(device, "approve", "secret", str(req.get("summary", "")))
            return 200, {"ok": True}
        finally:
            for i in range(len(value)):
                value[i] = 0

    # ---- telling the desk
    def paired(self, name: str) -> None:
        try:
            self._notify("Phone paired", f"{name} can now see notifications and answer cards. Remove it in Super+Space, Connect, Phone companion.")
        except Exception:
            pass
        try:
            self._audit({"ts": round(time.time(), 3), "event": "phone-paired", "device": name})
        except Exception:
            pass

    def _announce(self, device: dict, decision: str, kind: str, summary: str) -> None:
        verb = {"approve": "approved", "deny": "denied", "abort": "stopped"}.get(decision, decision)
        what = "a password was sent" if kind == "secret" else f"{verb}: {summary[:80]}"
        try:
            self._notify(f"Answered from {device['name']}", what)
        except Exception:
            pass
        try:
            self._audit({"ts": round(time.time(), 3), "event": "phone-answer", "device": device["name"], "kind": kind, "decision": decision})
        except Exception:
            pass

    @staticmethod
    def _notify_send(title: str, body: str) -> None:
        subprocess.run(["notify-send", "-a", "Obuntu", "-u", "low", "--", title, body], capture_output=True, timeout=5)

    @staticmethod
    def _audit_file(row: dict) -> None:
        from computer import COMPUTER_AUDIT_LOG
        COMPUTER_AUDIT_LOG.parent.mkdir(parents=True, exist_ok=True)
        with COMPUTER_AUDIT_LOG.open("a") as f:
            f.write(json.dumps(row) + "\n")


# --------------------------------------------------------------------------- the operating-system permission bus
#
# Everything that needs the owner's yes/no or password at the operating-system level uses ONE path, so the phone and
# the desk see the same prompt, the first answer wins, and the same limits apply:
#
#   requester (obuntu-polkit-agent for pkexec / system settings / updates, `sudo -A` askpass, obuntu-phone usb-prompt
#   for USB devices, any future kernel / privacy hook)
#        |  one line of JSON each way over a 0600 unix socket in the per-user runtime directory
#   PermissionBus (the phone service, this file)  <--- signed, rate-limited requests --->  paired phone
#
# Card kinds:  system-auth    a password is needed (polkit, sudo): answered with an end-to-end encrypted password
#              usb-auth       a USB device wants access: Allow / Block
#              os-permission  any other yes/no permission: Approve / Deny
# The bus never sees a password: it passes the phone's ciphertext to the requester, which alone holds the key.

BUS_KINDS = {"system-auth": "password", "usb-auth": "decision", "os-permission": "decision"}
_BUS_ID = re.compile(r"^[A-Za-z0-9_-]{8,64}$")
BUS_MAX_LIFE_S = 120.0
LID_LIFE_S = 300.0              # "the lid is closed, keep going?" waits longer: nobody is standing at the computer


def _s(v: Any, n: int) -> str:
    return str(v if v is not None else "")[:n]


class PermissionBus:
    def __init__(self, *, gate: Callable[[], tuple[bool, str]] | None = None, clock: Callable[[], float] = time.time,
                 mono: Callable[[], float] = time.monotonic, notifier: Callable[[str, str], None] | None = None,
                 audit: Callable[[dict], None] | None = None,
                 min_pair_age: Callable[[], int] | None = None) -> None:
        self.gate, self.now = gate or (lambda: (True, "")), clock
        self._min_pair_age = min_pair_age or (lambda: 0)
        self.pw_tries = core.Buckets(3 / 60, 3, mono)           # 3 password tries a minute per phone, as the design asks
        self._notify = notifier or Desk._notify_send
        self._audit = audit or Desk._audit_file
        self.cur: dict[str, Any] | None = None
        self.lock = threading.RLock()

    # ---- requester side
    def post(self, conn: Any, req: dict) -> tuple[bool, str]:
        kind = str(req.get("kind", "system-auth"))
        cid = str(req.get("id", ""))
        if kind not in BUS_KINDS or not _BUS_ID.match(cid):
            return False, "bad request"
        ok, why = self.gate()
        if not ok:
            return False, why or "phone prompts are not available"
        life = LID_LIFE_S if req.get("action_id") == "obuntu.lid" else BUS_MAX_LIFE_S
        deadline = min(float(req.get("deadline") or 0) or self.now() + 60, self.now() + life)
        card: dict[str, Any] = {"id": cid, "kind": kind, "summary": _s(req.get("summary"), 160), "action_id": _s(req.get("action_id"), 120),
                                "program": _s(req.get("program"), 80), "account": _s(req.get("account"), 40), "notice": _s(req.get("notice"), 120),
                                "warn": _s(req.get("warn"), 160), "deadline": deadline, "allow_label": _s(req.get("allow_label"), 16),
                                "deny_label": _s(req.get("deny_label"), 16),
                                "details": [{"label": _s(d.get("label"), 30), "value": _s(d.get("value"), 120)}
                                            for d in (req.get("details") or [])[:8] if isinstance(d, dict)]}
        card["seen"] = hashlib.sha256(json.dumps(card, sort_keys=True).encode()).hexdigest()[:16]
        with self.lock:
            if self.cur and self.cur["conn"] is not conn and self.cur["deadline"] > self.now():
                return False, "busy"
            self.cur = {"conn": conn, "card": card, "deadline": deadline, "verdict": None, "ev": threading.Event(), "waiting": False}
        return True, ""

    def withdraw(self, conn: Any) -> None:
        with self.lock:
            if self.cur and self.cur["conn"] is conn:
                self.cur["ev"].set()
                self.cur = None

    def verdict(self, conn: Any, ok: bool, error: str = "") -> None:
        with self.lock:
            if self.cur and self.cur["conn"] is conn:
                self.cur["verdict"] = (bool(ok), _s(error, 120))
                self.cur["ev"].set()

    # ---- phone side
    def _live(self) -> dict[str, Any] | None:
        with self.lock:
            c = self.cur
            if c and c["deadline"] <= self.now():
                try:
                    c["conn"].send({"event": "expired"})
                except Exception:
                    pass
                c["ev"].set()
                self.cur = None
                return None
            return c

    def owns(self, cid: str) -> bool:
        c = self._live()
        return bool(c and c["card"]["id"] == cid)

    def _may_see(self, card: dict, dev: dict) -> bool:
        """Only phones with root & permission prompts on that also meet any pairing cooling-off age;
        an admin command (pkexec of any program) also needs that phone's "Admin commands" switch."""
        ok, _ = core.device_polkit_eligible(dev, min_age_hours=self._min_pair_age(), now=self.now())
        if not ok:
            return False
        return card.get("action_id") != core.ADMIN_EXEC_ACTION or bool(dev.get("allow_admin_commands"))

    def public(self, dev: dict | None) -> dict[str, Any] | None:
        c = self._live()
        if not c or not dev or not self._may_see(c["card"], dev) or not self.gate()[0]:
            return None
        return {k: v for k, v in c["card"].items()}

    def _mine(self, cid: str, seen: str, dev: dict) -> tuple[dict | None, tuple[int, dict] | None]:
        c = self._live()
        if not c or c["card"]["id"] != cid or not self._may_see(c["card"], dev) or not self.gate()[0]:
            return None, (409, {"error": "That prompt is no longer waiting."})
        if str(seen) != c["card"]["seen"]:
            return None, (409, {"error": "The prompt changed. Look again."})
        return c, None

    def answer(self, cid: str, body: dict, dev: dict) -> tuple[int, dict]:
        c, err = self._mine(cid, str(body.get("seen", "")), dev)
        if err or not c:
            return err or (409, {"error": "That prompt is no longer waiting."})
        dec = str(body.get("decision", "")).lower()
        kind = c["card"]["kind"]
        if dec not in ("approve", "deny", "abort") or (kind == "system-auth" and dec == "approve"):
            return 400, {"error": "A password prompt is answered by sending the password, or cancelled."}
        if not c["conn"].send({"event": "decision" if kind != "system-auth" else "cancel", "decision": dec, "device": dev["name"]}):
            return 409, {"error": "That prompt is no longer waiting."}
        self._announce(dev, kind, c["card"], "cancelled" if kind == "system-auth" else dec)
        with self.lock:
            if self.cur is c:
                self.cur = None
        return 200, {"ok": True, "decision": dec}

    def password(self, cid: str, seen: str, ct: str, dev: dict) -> tuple[int, dict]:
        c, err = self._mine(cid, seen, dev)
        if err or not c:
            return err or (409, {"error": "That prompt is no longer waiting."})
        if c["card"]["kind"] != "system-auth":
            return 409, {"error": "That prompt does not take a password."}
        if not self.pw_tries.allow(dev["id"]):
            return 429, {"error": "Too many tries. Wait a minute."}
        with self.lock:
            if c["waiting"]:
                return 409, {"error": "Already checking a password."}
            c["waiting"], c["verdict"] = True, None
            c["ev"].clear()
        if not c["conn"].send({"event": "password", "id": cid, "ct": str(ct), "device": dev["name"]}):
            return 409, {"error": "That prompt is no longer waiting."}
        c["ev"].wait(25)
        with self.lock:
            c["waiting"] = False
            v = c["verdict"]
        if v is None:
            return 409, {"error": "That prompt is no longer waiting."}
        ok, why = v
        self._announce(dev, "system-auth", c["card"], "password sent" if ok else "wrong password")
        if ok:
            with self.lock:
                if self.cur is c:
                    self.cur = None
            return 200, {"ok": True}
        return 403, {"error": why or "Wrong password, try again."}

    def _announce(self, dev: dict, kind: str, card: dict, what: str) -> None:
        try:
            self._notify(f"Answered from {dev['name']}", f"{kind}: {what}")
        except Exception:
            pass
        try:   # who, what kind, which action and the outcome: never the password, never card text
            self._audit({"ts": round(time.time(), 3), "event": "phone-permission", "device": dev["name"], "kind": kind,
                         "action_id": card.get("action_id", ""), "outcome": what})
        except Exception:
            pass
