#!/usr/bin/env python3
"""Obuntu AI threads: sandboxes. A thread works in a sandbox by default so your folder
changes only when you press Apply:
  * git project  -> a detached `git worktree` of HEAD in the thread's state folder, with
                    your uncommitted changes and untracked files copied in
  * other folder -> a private copy (cp --reflink=auto) with its own git baseline
  * direct       -> the folder itself (no Apply step)
Every sandbox has a baseline commit; the diff is everything since the baseline (or the
last Apply). Uses git only; no other dependencies.
"""
from __future__ import annotations

import contextlib
import os
import pathlib
import shutil
import subprocess
from typing import Any

GIT_ID = ["-c", "user.name=Obuntu AI", "-c", "user.email=ai-threads@obuntu.invalid",
          "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"]


class SandboxError(RuntimeError):
    pass


def git(args: list[str], cwd: str | pathlib.Path, inp: bytes | None = None, check: bool = True,
        timeout: int = 300) -> subprocess.CompletedProcess:
    r = subprocess.run(["git", *GIT_ID, *args], cwd=str(cwd), input=inp, capture_output=True, timeout=timeout,
                       env={**os.environ, "GIT_TERMINAL_PROMPT": "0", "LC_ALL": "C"})
    if check and r.returncode != 0:
        raise SandboxError((r.stderr or r.stdout).decode(errors="replace").strip()[:300] or f"git {args[0]} failed")
    return r


def git_top(path: str) -> str | None:
    if not shutil.which("git"):
        return None
    r = subprocess.run(["git", "-C", path, "rev-parse", "--show-toplevel"], capture_output=True, text=True)
    return r.stdout.strip() if r.returncode == 0 and r.stdout.strip() else None


def _du_mb(path: str, cap_mb: float) -> float:
    total = 0
    for root, _dirs, files in os.walk(path):
        for f in files:
            with contextlib.suppress(OSError):
                total += os.lstat(os.path.join(root, f)).st_size
        if total / 1024 ** 2 > cap_mb:
            break
    return total / 1024 ** 2


def prepare(project: str, work: pathlib.Path, max_mb: float) -> dict[str, Any]:
    """Make the sandbox in `work`. Returns {kind, path, root, sub, base}; cwd = path/sub."""
    if not shutil.which("git"):
        raise SandboxError("git is needed for sandboxes; install git or choose “Work directly in folder”")
    top = git_top(project)
    if top and git(["rev-parse", "--verify", "-q", "HEAD"], top, check=False).returncode == 0:
        sub = os.path.relpath(project, top)
        git(["worktree", "add", "--detach", "-q", str(work), "HEAD"], top)
        dirty = git(["diff", "--binary", "HEAD"], top).stdout
        if dirty.strip():
            git(["apply", "--whitespace=nowarn", "-"], work, inp=dirty, check=False)
        untracked = git(["ls-files", "--others", "--exclude-standard", "-z"], top).stdout.decode(errors="surrogateescape")
        for rel in [x for x in untracked.split("\0") if x]:
            src, dst = pathlib.Path(top) / rel, work / rel
            if src.is_file() and not src.is_symlink():
                dst.parent.mkdir(parents=True, exist_ok=True)
                with contextlib.suppress(OSError):
                    shutil.copy2(src, dst)
        kind, root = "worktree", top
    else:
        if top:
            raise SandboxError("this git repository has no commits yet; commit once or choose “Work directly in folder”")
        size = _du_mb(project, max_mb + 1)
        if size > max_mb:
            raise SandboxError(f"the folder is over {max_mb / 1024:.1f} GB, too big to copy into a sandbox; "
                               "choose “Work directly in folder” or raise sandbox_max_mb")
        work.mkdir(parents=True, exist_ok=True)
        r = subprocess.run(["cp", "-a", "--reflink=auto", f"{project}/.", str(work)], capture_output=True, text=True)
        if r.returncode != 0:
            raise SandboxError("couldn't copy the folder: " + r.stderr.strip()[:200])
        git(["init", "-q"], work)
        kind, root, sub = "copy", project, "."
    git(["add", "-A"], work)
    git(["commit", "-q", "--no-verify", "--allow-empty", "-m", "Obuntu AI: starting point"], work)
    base = git(["rev-parse", "HEAD"], work).stdout.decode().strip()
    return {"kind": kind, "path": str(work), "root": root, "sub": sub, "base": base}


def cwd_of(ws: dict[str, Any]) -> str:
    return ws["path"] if ws.get("sub", ".") == "." else os.path.join(ws["path"], ws["sub"])


_STATUS = {"A": "added", "M": "modified", "D": "deleted", "R": "renamed", "C": "copied", "T": "modified"}


def diff(ws: dict[str, Any], max_patch: int = 150_000) -> dict[str, Any]:
    """{sandbox, files:[{path, status, add, del, patch}], truncated}."""
    if not ws or ws.get("kind") not in ("worktree", "copy"):
        return {"sandbox": False, "files": [], "truncated": False}
    work = ws["path"]
    if not os.path.isdir(work):
        return {"sandbox": True, "files": [], "truncated": False, "error": "the sandbox is gone"}
    git(["add", "-A"], work)
    stats = {}
    for ln in git(["diff", "--cached", "--numstat", "-M", ws["base"]], work).stdout.decode(errors="replace").splitlines():
        a, d, path = (ln.split("\t", 2) + ["", ""])[:3]
        stats[path.split("\t")[-1]] = (None if a == "-" else int(a), None if d == "-" else int(d))
    files = []
    for ln in git(["diff", "--cached", "--name-status", "-M", ws["base"]], work).stdout.decode(errors="replace").splitlines():
        parts = ln.split("\t")
        if len(parts) < 2:
            continue
        path = parts[-1]
        a, d = stats.get(path, (None, None))
        files.append({"path": path, "status": _STATUS.get(parts[0][:1], "modified"), "add": a, "del": d,
                      "patch": ""})
    truncated, budget = False, max_patch
    for f in files:
        if budget <= 0:
            truncated = True
            break
        p = git(["diff", "--cached", "-M", ws["base"], "--", f["path"]], work).stdout.decode(errors="replace")
        f["patch"] = p[:budget]
        truncated = truncated or len(p) > budget
        budget -= len(p)
    return {"sandbox": True, "kind": ws["kind"], "path": work, "files": files, "truncated": truncated}


def apply(ws: dict[str, Any]) -> int:
    """Apply the sandbox changes to the real folder; atomically or not at all. Returns files."""
    d = diff(ws, max_patch=0)
    if not d["sandbox"]:
        raise SandboxError("this thread works directly in the folder: nothing to apply")
    if not d["files"]:
        raise SandboxError("no changes to apply")
    patch = git(["diff", "--cached", "--binary", ws["base"]], ws["path"]).stdout
    chk = git(["apply", "--check", "--whitespace=nowarn", "-"], ws["root"], inp=patch, check=False)
    if chk.returncode != 0:
        raise SandboxError("your folder changed in the same places since the thread started, so nothing was "
                           "applied. Open the sandbox folder and copy what you need: " + ws["path"])
    git(["apply", "--whitespace=nowarn", "-"], ws["root"], inp=patch)
    git(["commit", "-q", "--no-verify", "--allow-empty", "-m", "Obuntu AI: applied"], ws["path"])
    ws["base"] = git(["rev-parse", "HEAD"], ws["path"]).stdout.decode().strip()
    return len(d["files"])


def discard(ws: dict[str, Any]) -> None:
    if not ws or ws.get("kind") not in ("worktree", "copy"):
        raise SandboxError("this thread works directly in the folder: there is no sandbox to discard")
    git(["reset", "-q", "--hard", ws["base"]], ws["path"])
    git(["clean", "-q", "-fd"], ws["path"])


def drop(ws: dict[str, Any]) -> None:
    if ws and ws.get("kind") == "worktree" and ws.get("root"):
        git(["worktree", "remove", "--force", ws["path"]], ws["root"], check=False)
        git(["worktree", "prune"], ws["root"], check=False)
