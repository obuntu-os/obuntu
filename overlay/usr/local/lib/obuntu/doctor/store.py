"""The problem history: ~/.local/state/obuntu/doctor/problems.json (0600, redacted, size-capped, deletable).

Repeats of one problem are grouped (same fingerprint: count goes up, nothing new is shown). A problem
that was marked fixed and comes back counts as new again. Pure data + files: no desktop, no network."""
from __future__ import annotations

import fcntl
import hashlib
import json
import os
import pathlib
import re
import tempfile
import time
from typing import Any

MAX_PROBLEMS = 200
MAX_BYTES = 1_000_000
MAX_EVIDENCE = 6000          # characters of one problem's redacted evidence
KEEP_DAYS = 30
STATUSES = ("new", "diagnosed", "fixed", "dismissed", "reported")


def state_dir() -> pathlib.Path:
    base = os.environ.get("OBUNTU_DOCTOR_DIR")
    if base:
        return pathlib.Path(base)
    return pathlib.Path(os.environ.get("XDG_STATE_HOME") or os.path.expanduser("~/.local/state")) / "obuntu" / "doctor"


def config_path() -> pathlib.Path:
    return pathlib.Path(os.environ.get("XDG_CONFIG_HOME") or os.path.expanduser("~/.config")) / "obuntu" / "doctor.json"


def load_config() -> dict[str, Any]:
    cfg = {"enabled": True, "notify": True, "keep_days": KEEP_DAYS}
    try:
        cfg.update({k: v for k, v in json.loads(config_path().read_text()).items() if k in cfg})
    except Exception:
        pass
    return cfg


def save_config(cfg: dict[str, Any]) -> None:
    p = config_path()
    p.parent.mkdir(parents=True, exist_ok=True)
    _atomic(p, json.dumps({k: cfg[k] for k in ("enabled", "notify", "keep_days") if k in cfg}, indent=1))


def _atomic(path: pathlib.Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    fd, tmp = tempfile.mkstemp(dir=path.parent, prefix=".tmp-")
    try:
        with os.fdopen(fd, "w") as f:
            f.write(text)
        os.chmod(tmp, 0o600)
        os.replace(tmp, path)
    except Exception:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise


def normalise(text: str) -> str:
    """Make 'Update 42 failed at 10:31' and 'Update 43 failed at 11:02' the same problem."""
    t = re.sub(r"0x[0-9a-fA-F]+|\b\d+\b", "#", (text or "").lower())
    return re.sub(r"\s+", " ", t).strip()[:120]


def fingerprint(kind: str, subject: str, extra: str = "") -> str:
    return hashlib.sha1(f"{kind}|{subject.lower()}|{normalise(extra)}".encode()).hexdigest()[:10]


class Store:
    def __init__(self, root: pathlib.Path | None = None):
        self.root = pathlib.Path(root) if root else state_dir()
        self.file = self.root / "problems.json"
        self.lock = self.root / ".lock"

    # -- locking + io -------------------------------------------------------
    def _locked(self):
        self.root.mkdir(parents=True, exist_ok=True, mode=0o700)
        os.chmod(self.root, 0o700)
        fd = os.open(self.lock, os.O_RDWR | os.O_CREAT, 0o600)
        fcntl.flock(fd, fcntl.LOCK_EX)
        return fd

    def _read(self) -> dict[str, Any]:
        try:
            d = json.loads(self.file.read_text())
            if isinstance(d, dict) and isinstance(d.get("problems"), dict):
                return d
        except Exception:
            pass
        return {"version": 1, "problems": {}, "meta": {}}

    def _write(self, d: dict[str, Any]) -> None:
        self._trim(d)
        _atomic(self.file, json.dumps(d, separators=(",", ":")))

    def _trim(self, d: dict[str, Any]) -> None:
        probs = d["problems"]
        cutoff = time.time() - int(load_config().get("keep_days", KEEP_DAYS)) * 86400
        for pid in [k for k, p in probs.items() if p.get("last_seen", 0) < cutoff and p.get("status") != "new"]:
            self._drop_files(pid)
            del probs[pid]
        # size caps: oldest handled problems go first, new ones last
        order = sorted(probs, key=lambda k: (probs[k].get("status") == "new", probs[k].get("last_seen", 0)))
        while len(probs) > MAX_PROBLEMS or (len(probs) > 1 and len(json.dumps(d)) > MAX_BYTES):
            victim = order.pop(0)
            self._drop_files(victim)
            del probs[victim]

    # -- API ----------------------------------------------------------------
    def all(self) -> list[dict[str, Any]]:
        return sorted(self._read()["problems"].values(), key=lambda p: p.get("last_seen", 0), reverse=True)

    def get(self, pid: str) -> dict[str, Any] | None:
        d = self._read()["problems"]
        if pid in d:
            return d[pid]
        hits = [v for k, v in d.items() if k.startswith(pid)] if len(pid) >= 4 else []
        return hits[0] if len(hits) == 1 else None

    def record(self, ev: dict[str, Any], now: float | None = None) -> tuple[dict[str, Any], bool]:
        """Add one (already redacted) event. Returns (problem, is_new): is_new is True for a problem
        never seen, or one that was fixed/dismissed-as-fixed and has come back."""
        now = now or time.time()
        fd = self._locked()
        try:
            d = self._read()
            pid = ev["fp"]
            p = d["problems"].get(pid)
            is_new = p is None or p.get("status") == "fixed"
            if p is None:
                p = {"id": pid, "first_seen": now, "count": 0, "status": "new", "fixes_applied": [], "reports": []}
            elif p["status"] == "fixed":
                p.update(status="new", regressed=p.get("regressed", 0) + 1, diagnosis=None)
            p.update({k: ev[k] for k in ("kind", "title", "subject", "unit", "origin", "source") if k in ev})
            p["last_seen"] = now
            p["count"] = int(p.get("count", 0)) + int(ev.get("count", 1))
            if ev.get("evidence") is not None:
                p["evidence"] = {k: str(v)[:MAX_EVIDENCE] for k, v in ev["evidence"].items()}
            d["problems"][pid] = p
            self._write(d)
            return p, is_new
        finally:
            os.close(fd)

    def update(self, pid: str, **fields: Any) -> dict[str, Any] | None:
        fd = self._locked()
        try:
            d = self._read()
            p = d["problems"].get(pid)
            if not p:
                return None
            p.update(fields)
            self._write(d)
            return p
        finally:
            os.close(fd)

    def append(self, pid: str, key: str, item: dict[str, Any]) -> None:
        p = self.get(pid)
        if p:
            self.update(pid, **{key: (p.get(key) or [])[-19:] + [item]})

    def meta(self, key: str, default: Any = None) -> Any:
        return self._read().get("meta", {}).get(key, default)

    def set_meta(self, key: str, value: Any) -> None:
        fd = self._locked()
        try:
            d = self._read()
            d.setdefault("meta", {})[key] = value
            self._write(d)
        finally:
            os.close(fd)

    def _drop_files(self, pid: str) -> None:
        for f in (self.root / "drafts").glob(f"{pid}.*") if (self.root / "drafts").is_dir() else []:
            try:
                f.unlink()
            except OSError:
                pass

    def forget(self, pid: str | None = None) -> int:
        """Delete one problem (and its drafts), or everything when pid is None. Returns how many."""
        fd = self._locked()
        try:
            d = self._read()
            ids = list(d["problems"]) if pid is None else [pid] if pid in d["problems"] else []
            for i in ids:
                self._drop_files(i)
                del d["problems"][i]
            if pid is None:
                d["meta"] = {}
            self._write(d)
            return len(ids)
        finally:
            os.close(fd)

    # -- drafts (report text the owner may edit) ------------------------------
    def save_draft(self, pid: str, name: str, text: str) -> pathlib.Path:
        p = self.root / "drafts" / f"{pid}.{name}"
        _atomic(p, text)
        return p

    def load_draft(self, pid: str, name: str) -> str | None:
        try:
            return (self.root / "drafts" / f"{pid}.{name}").read_text()
        except OSError:
            return None
