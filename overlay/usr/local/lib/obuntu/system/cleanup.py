"""Obuntu laptop disk-space guardrail and post-merge cleanup engine.

Safely reclaims space from:
  1. Clean, inactive, already-merged git worktrees past a grace period (default 24h)
     under configured developer worktree roots (e.g. ~/.t3/worktrees).
  2. Stale /var/tmp/obuntu-* scratch build directories owned by the current user.
  3. Regenerable user package caches (pip, uv, old thumbnails) under disk pressure
     (when / is >= 90% full or < 15 GB free).

Never touches dirty worktrees, unmerged branches, worktrees with active processes,
worktrees newer than the grace window, user documents, models, or databases.
"""
from __future__ import annotations

import datetime as dt
import json
import os
import pathlib
import shutil
import subprocess
import time

DEFAULT_CONFIG = {
    "auto_clean_merged_worktrees": True,
    "worktree_roots": ["~/.t3/worktrees"],
    "worktree_min_age_hours": 24,
    "scratch_min_age_hours": 24,
    "pressure_scratch_min_age_hours": 1,
    "warn_pct": 85.0,
    "pressure_pct": 90.0,
    "pressure_free_gb": 15.0,
}

PROTECTED_BRANCHES = frozenset({"main", "master", "develop", "dev"})


def config_path(home: pathlib.Path | None = None) -> pathlib.Path:
    base = home if home is not None else pathlib.Path.home()
    return base / ".config" / "obuntu" / "cleanup.json"


def receipt_path(home: pathlib.Path | None = None) -> pathlib.Path:
    base = home if home is not None else pathlib.Path.home()
    return base / ".local" / "state" / "obuntu" / "cleanup-last.json"


def load_config(home: pathlib.Path | None = None) -> dict:
    cfg = dict(DEFAULT_CONFIG)
    p = config_path(home)
    if p.is_file():
        try:
            raw = json.loads(p.read_text(encoding="utf-8"))
            if isinstance(raw, dict):
                cfg.update(raw)
        except (OSError, ValueError):
            pass
    return cfg


def disk_status(mount: str = "/") -> dict:
    du = shutil.disk_usage(mount)
    used_pct = round((du.used / du.total) * 100, 1) if du.total else 0.0
    return {
        "mount": mount,
        "total_gb": round(du.total / (1024 ** 3), 1),
        "used_gb": round(du.used / (1024 ** 3), 1),
        "free_gb": round(du.free / (1024 ** 3), 1),
        "used_pct": used_pct,
    }


def active_cwds(proc_root: pathlib.Path = pathlib.Path("/proc")) -> set[str]:
    out: set[str] = set()
    if not proc_root.is_dir():
        return out
    for entry in proc_root.iterdir():
        if not entry.name.isdigit():
            continue
        try:
            out.add(str((entry / "cwd").resolve()))
        except OSError:
            continue
    return out


def _path_is_active(path: pathlib.Path, active: set[str]) -> bool:
    s = str(path.resolve(strict=False))
    prefix = s + os.sep
    return any(a == s or a.startswith(prefix) for a in active)


def _dir_size_bytes(path: pathlib.Path) -> int:
    total = 0
    if not path.exists():
        return 0
    for root, _dirs, files in os.walk(path, onerror=lambda _e: None):
        for name in files:
            try:
                st = os.lstat(os.path.join(root, name))
                total += st.st_blocks * 512
            except OSError:
                continue
    return total


def _default_run(argv: list[str], timeout: int = 15) -> tuple[int, str]:
    try:
        r = subprocess.run(argv, capture_output=True, text=True, timeout=timeout)
        return r.returncode, (r.stdout or "").strip()
    except (OSError, subprocess.TimeoutExpired) as e:
        return 127, str(e)


def _worktree_parent_from_git_file(wt: pathlib.Path) -> pathlib.Path | None:
    gf = wt / ".git"
    if not gf.is_file():
        return None
    try:
        first = gf.read_text(encoding="utf-8", errors="replace").splitlines()[0].strip()
    except (OSError, IndexError):
        return None
    if not first.startswith("gitdir:"):
        return None
    raw = first.split(":", 1)[1].strip()
    gd = pathlib.Path(raw)
    if not gd.is_absolute():
        gd = (wt / gd).resolve(strict=False)
    if gd.parent.name != "worktrees":
        return None
    git_common = gd.parent.parent
    if git_common.name == ".git":
        parent = git_common.parent
        return parent if parent.is_dir() else None
    return git_common if git_common.is_dir() else None


def _worktree_mtime(wt: pathlib.Path) -> float:
    mtimes = []
    for cand in (wt, wt / ".git"):
        try:
            mtimes.append(cand.stat().st_mtime)
        except OSError:
            pass
    return max(mtimes) if mtimes else 0.0


def _detect_base_ref(parent: pathlib.Path, runner) -> str | None:
    rc, sym = runner(["git", "-C", str(parent), "symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"])
    if rc == 0 and sym.startswith("refs/remotes/"):
        ref = sym[len("refs/remotes/"):]
        rc2, _ = runner(["git", "-C", str(parent), "rev-parse", "--verify", ref])
        if rc2 == 0:
            return ref
    for ref in ("origin/main", "origin/master"):
        rc2, _ = runner(["git", "-C", str(parent), "rev-parse", "--verify", ref])
        if rc2 == 0:
            return ref
    return None


def find_clean_merged_worktrees(
    roots: list[str | pathlib.Path],
    min_age_hours: float = 24.0,
    now: float | None = None,
    active: set[str] | None = None,
    home: pathlib.Path | None = None,
    runner=None,
) -> list[dict]:
    """Return candidate clean, inactive, already-merged worktrees older than min_age_hours."""
    now_ts = time.time() if now is None else now
    active_set = active_cwds() if active is None else active
    run = _default_run if runner is None else runner
    base_home = home if home is not None else pathlib.Path.home()
    cutoff = now_ts - max(0.0, float(min_age_hours)) * 3600.0

    # Group candidate directories by parent repository so we query git worktree list once per repo
    by_parent: dict[pathlib.Path, list[pathlib.Path]] = {}
    for raw_root in roots:
        s = str(raw_root)
        if s.startswith("~/"):
            root = base_home / s[2:]
        else:
            root = pathlib.Path(s)
        if not root.is_dir():
            continue
        # Support either root/<project>/<worktree> or root/<worktree>
        for child in sorted(root.iterdir()):
            if not child.is_dir() or child.is_symlink():
                continue
            parent = _worktree_parent_from_git_file(child)
            if parent is not None:
                by_parent.setdefault(parent, []).append(child)
                continue
            for grand in sorted(child.iterdir()):
                if not grand.is_dir() or grand.is_symlink():
                    continue
                parent = _worktree_parent_from_git_file(grand)
                if parent is not None:
                    by_parent.setdefault(parent, []).append(grand)

    candidates: list[dict] = []
    for parent, wt_dirs in by_parent.items():
        base_ref = _detect_base_ref(parent, run)
        if not base_ref:
            continue
        rc, porcelain = run(["git", "-C", str(parent), "worktree", "list", "--porcelain"])
        if rc != 0:
            continue
        reg: dict[str, dict] = {}
        cur: dict = {}
        for line in porcelain.splitlines():
            if not line:
                if "path" in cur:
                    reg[str(pathlib.Path(cur["path"]).resolve(strict=False))] = cur
                cur = {}
            elif line.startswith("worktree "):
                cur["path"] = line[9:]
            elif line.startswith("HEAD "):
                cur["head"] = line[5:]
            elif line.startswith("branch "):
                cur["branch"] = line[7:].replace("refs/heads/", "")
        if "path" in cur:
            reg[str(pathlib.Path(cur["path"]).resolve(strict=False))] = cur

        for wt in wt_dirs:
            resolved = str(wt.resolve(strict=False))
            meta = reg.get(resolved)
            if not meta or not meta.get("head"):
                continue
            branch = meta.get("branch", "")
            if branch in PROTECTED_BRANCHES:
                continue
            if _path_is_active(wt, active_set):
                continue
            if _worktree_mtime(wt) > cutoff:
                continue
            rc_st, st_out = run(["git", "-C", str(wt), "status", "--porcelain"])
            if rc_st != 0 or st_out:
                continue
            rc_anc, _ = run(["git", "-C", str(parent), "merge-base", "--is-ancestor", meta["head"], base_ref])
            if rc_anc != 0:
                continue
            candidates.append({
                "path": str(wt),
                "parent": str(parent),
                "branch": branch,
                "base_ref": base_ref,
                "bytes": _dir_size_bytes(wt),
            })
    return candidates


def find_stale_scratch_dirs(
    var_tmp: pathlib.Path = pathlib.Path("/var/tmp"),
    uid: int | None = None,
    min_age_hours: float = 24.0,
    now: float | None = None,
    active: set[str] | None = None,
) -> list[dict]:
    """Find stale /var/tmp/obuntu-* scratch build directories owned by uid."""
    now_ts = time.time() if now is None else now
    my_uid = os.getuid() if uid is None else uid
    active_set = active_cwds() if active is None else active
    cutoff = now_ts - max(0.0, float(min_age_hours)) * 3600.0
    out: list[dict] = []
    if not var_tmp.is_dir():
        return out
    for p in sorted(var_tmp.glob("obuntu-*")):
        if p.is_symlink() or not p.is_dir():
            continue
        if p.name == "obuntu-phone-apk":
            continue
        try:
            st = p.stat()
        except OSError:
            continue
        if st.st_uid != my_uid or st.st_mtime > cutoff:
            continue
        if _path_is_active(p, active_set):
            continue
        out.append({"path": str(p), "bytes": _dir_size_bytes(p)})
    return out


def find_pressure_caches(home: pathlib.Path | None = None) -> list[dict]:
    """Regenerable user caches safe to clear under disk pressure (>= 90% or < 15 GB free)."""
    base = home if home is not None else pathlib.Path.home()
    out: list[dict] = []
    for rel in (".cache/pip", ".cache/uv", ".cache/thumbnails"):
        p = base / rel
        if p.is_dir() and not p.is_symlink():
            sz = _dir_size_bytes(p)
            if sz > 0:
                out.append({"path": str(p), "kind": rel, "bytes": sz})
    return out


def run_cleanup(
    *,
    dry_run: bool = False,
    auto: bool = True,
    pressure: bool = False,
    worktrees_only: bool = False,
    min_age_hours: float | None = None,
    home: pathlib.Path | None = None,
    var_tmp: pathlib.Path = pathlib.Path("/var/tmp"),
    proc_root: pathlib.Path = pathlib.Path("/proc"),
    mount: str = "/",
    now: float | None = None,
    runner=None,
) -> dict:
    cfg = load_config(home)
    run = _default_run if runner is None else runner
    active = active_cwds(proc_root)
    wt_age = float(cfg["worktree_min_age_hours"]) if min_age_hours is None else float(min_age_hours)
    sc_age = float(
        cfg["pressure_scratch_min_age_hours"] if pressure else cfg["scratch_min_age_hours"]
    )
    if min_age_hours is not None and not worktrees_only:
        sc_age = float(min_age_hours)

    report = {
        "timestamp": dt.datetime.now(dt.timezone.utc).isoformat(),
        "dry_run": dry_run,
        "pressure": pressure,
        "disk_before": disk_status(mount),
        "worktrees_removed": [],
        "branches_deleted": [],
        "scratch_removed": [],
        "caches_cleared": [],
        "errors": [],
        "freed_bytes": 0,
    }

    if worktrees_only or (auto and cfg.get("auto_clean_merged_worktrees", True)):
        wts = find_clean_merged_worktrees(
            cfg.get("worktree_roots", DEFAULT_CONFIG["worktree_roots"]),
            min_age_hours=wt_age,
            now=now,
            active=active,
            home=home,
            runner=run,
        )
        pruned_parents: set[str] = set()
        for item in wts:
            if dry_run:
                report["worktrees_removed"].append(item)
                report["freed_bytes"] += item["bytes"]
                continue
            rc, out = run(["git", "-C", item["parent"], "worktree", "remove", item["path"]], timeout=30)
            if rc == 0:
                report["worktrees_removed"].append(item)
                report["freed_bytes"] += item["bytes"]
                pruned_parents.add(item["parent"])
                br = item.get("branch")
                if br and br not in PROTECTED_BRANCHES:
                    rc_b, _ = run(["git", "-C", item["parent"], "branch", "-d", br])
                    if rc_b == 0:
                        report["branches_deleted"].append(f"{item['parent']}:{br}")
            else:
                report["errors"].append(f"worktree remove {item['path']}: {out}")
        for parent in sorted(pruned_parents):
            run(["git", "-C", parent, "worktree", "prune"])

    if not worktrees_only:
        for item in find_stale_scratch_dirs(var_tmp=var_tmp, min_age_hours=sc_age, now=now, active=active):
            if dry_run:
                report["scratch_removed"].append(item)
                report["freed_bytes"] += item["bytes"]
                continue
            try:
                shutil.rmtree(item["path"])
                report["scratch_removed"].append(item)
                report["freed_bytes"] += item["bytes"]
            except OSError as e:
                report["errors"].append(f"rm {item['path']}: {e}")

        if pressure:
            for item in find_pressure_caches(home=home):
                if dry_run:
                    report["caches_cleared"].append(item)
                    report["freed_bytes"] += item["bytes"]
                    continue
                try:
                    shutil.rmtree(item["path"])
                    pathlib.Path(item["path"]).mkdir(parents=True, exist_ok=True)
                    report["caches_cleared"].append(item)
                    report["freed_bytes"] += item["bytes"]
                except OSError as e:
                    report["errors"].append(f"clear {item['path']}: {e}")

    report["disk_after"] = disk_status(mount)
    report["freed_mb"] = round(report["freed_bytes"] / (1024 * 1024), 1)
    if not dry_run:
        rp = receipt_path(home)
        try:
            rp.parent.mkdir(parents=True, exist_ok=True)
            rp.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        except OSError:
            pass
    return report
