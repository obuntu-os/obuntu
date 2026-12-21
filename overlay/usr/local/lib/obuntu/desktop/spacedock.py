"""Obuntu integration for priard/spacedock (MIT-licensed Hyprland workspace dock).

Installs upstream priard/spacedock (pinned tag by default) into
~/.local/share/obuntu/spacedock/upstream and runs it inside Obuntu's
Quickshell host (/usr/share/obuntu/quickshell/spacedock/shell.qml) with:
  - qs.Commons synced live to ~/.config/obuntu/current/shell.json (all 25 themes)
  - A scoped Omarchy-to-Obuntu helper bridge on PATH only inside Spacedock
  - Live per-app window previews (AppWindowPreview.qml) on hover, keeping
    Spacedock revealed while hovering a preview card

Obuntu's default thin monochrome Dock.qml remains the default (`style: "obuntu"`);
when `style` is `"spacedock"`, Dock.qml hides cleanly so two docks never overlap.
"""

from __future__ import annotations

import hashlib
import json
import os
import pathlib
import shutil
import signal
import subprocess
import sys
import tarfile
import tempfile
import urllib.request

UPSTREAM_REPO = "https://github.com/priard/spacedock.git"
UPSTREAM_OWNER_REPO = "priard/spacedock"
PINNED_REF = "v0.13.2"
PINNED_SHA256 = "94854ed83187fa873ba9efcff9eec6ddb2fdde95a7bb33e00e7dd90cc060d738"
REQUIRED_FILES = ("Spacedock.qml", "manifest.json", "DockWindow.qml", "Model.js")

# High-contrast readable defaults seeded into ~/.config/omarchy/spacedock.json
# when the user has not explicitly configured those keys. Upstream defaults to
# 36% opacity without a border, which washes out into unreadable grey over
# bright web pages.
DEFAULT_SPACEDOCK_PREFS = {
    "background": "bar",
    "opacity": 94,
    "border": True,
}


def _home(env: dict[str, str]) -> pathlib.Path:
    return pathlib.Path(env.get("HOME", str(pathlib.Path.home())))


def _xdg_config(env: dict[str, str]) -> pathlib.Path:
    return pathlib.Path(env.get("XDG_CONFIG_HOME") or (_home(env) / ".config"))


def _xdg_data(env: dict[str, str]) -> pathlib.Path:
    return pathlib.Path(env.get("XDG_DATA_HOME") or (_home(env) / ".local/share"))


def _xdg_state(env: dict[str, str]) -> pathlib.Path:
    return pathlib.Path(env.get("XDG_STATE_HOME") or (_home(env) / ".local/state"))


def _runtime_dir(env: dict[str, str]) -> pathlib.Path:
    rt = env.get("XDG_RUNTIME_DIR")
    if rt and pathlib.Path(rt).is_dir():
        return pathlib.Path(rt)
    return pathlib.Path(tempfile.gettempdir())


def _wayland_display(env: dict[str, str]) -> str:
    return env.get("WAYLAND_DISPLAY") or "wayland-0"


def _repo_overlay() -> pathlib.Path | None:
    here = pathlib.Path(__file__).resolve()
    for p in here.parents:
        if (p / "overlay/usr/share/obuntu/quickshell/spacedock/shell.qml").is_file():
            return p / "overlay"
    return None


def install_dir(env: dict[str, str] | None = None) -> pathlib.Path:
    e = os.environ if env is None else env
    override = e.get("OBUNTU_SPACEDOCK_DIR")
    if override:
        return pathlib.Path(override)
    user_dir = _xdg_data(e) / "obuntu/spacedock/upstream"
    if (user_dir / "Spacedock.qml").is_file():
        return user_dir
    sys_dir = pathlib.Path("/usr/share/obuntu/spacedock/upstream")
    if (sys_dir / "Spacedock.qml").is_file():
        return sys_dir
    return user_dir


def host_qml(env: dict[str, str] | None = None) -> pathlib.Path:
    e = os.environ if env is None else env
    if e.get("OBUNTU_SPACEDOCK_HOST"):
        return pathlib.Path(e["OBUNTU_SPACEDOCK_HOST"])
    sys_qml = pathlib.Path("/usr/share/obuntu/quickshell/spacedock/shell.qml")
    if sys_qml.is_file():
        return sys_qml
    ov = _repo_overlay()
    if ov:
        return ov / "usr/share/obuntu/quickshell/spacedock/shell.qml"
    return sys_qml


def bridge_bin(env: dict[str, str] | None = None) -> pathlib.Path:
    e = os.environ if env is None else env
    if e.get("OBUNTU_SPACEDOCK_BRIDGE_BIN"):
        return pathlib.Path(e["OBUNTU_SPACEDOCK_BRIDGE_BIN"])
    sys_bin = pathlib.Path("/usr/local/lib/obuntu/spacedock/bin")
    if sys_bin.is_dir():
        return sys_bin
    ov = _repo_overlay()
    if ov:
        return ov / "usr/local/lib/obuntu/spacedock/bin"
    return sys_bin


def omarchy_dir(env: dict[str, str] | None = None) -> pathlib.Path:
    e = os.environ if env is None else env
    if e.get("OBUNTU_SPACEDOCK_OMARCHY"):
        return pathlib.Path(e["OBUNTU_SPACEDOCK_OMARCHY"])
    sys_dir = pathlib.Path("/usr/share/obuntu/quickshell/spacedock/omarchy")
    if sys_dir.is_dir():
        return sys_dir
    ov = _repo_overlay()
    if ov:
        return ov / "usr/share/obuntu/quickshell/spacedock/omarchy"
    return sys_dir


def dock_settings_path(env: dict[str, str] | None = None) -> pathlib.Path:
    e = os.environ if env is None else env
    return _xdg_config(e) / "obuntu/dock-settings.json"


def read_dock_settings(env: dict[str, str] | None = None) -> dict:
    defaults = {"size": "small", "autohide": "off", "previews": "on", "style": "obuntu", "apps_button": "on"}
    p = dock_settings_path(env)
    try:
        data = json.loads(p.read_text(encoding="utf-8"))
        if isinstance(data, dict):
            return {**defaults, **data}
    except Exception:
        pass
    return defaults


def spacedock_config_path(env: dict[str, str] | None = None) -> pathlib.Path:
    e = os.environ if env is None else env
    return _home(e) / ".config/omarchy/spacedock.json"


def seed_readable_defaults(env: dict[str, str] | None = None) -> dict:
    """Seed high-contrast SpaceDock defaults without overriding user choices.

    Upstream priard/spacedock reads ~/.config/omarchy/spacedock.json via
    scripts/state.py (which requires the directory not be group/world-writable
    and regular files owned by the current user). When opacity/background/border
    are unset, seed solid-feel readable defaults (94% bar background + border)
    so workspace numbers and icons remain legible over white windows.
    """
    cfg_path = spacedock_config_path(env)
    cfg_dir = cfg_path.parent
    cfg_dir.mkdir(parents=True, exist_ok=True)
    try:
        st = cfg_dir.stat()
        if st.st_mode & 0o022:
            cfg_dir.chmod(st.st_mode & ~0o022)
    except OSError:
        pass

    data: dict = {}
    if cfg_path.exists():
        try:
            loaded = json.loads(cfg_path.read_text(encoding="utf-8"))
            if not isinstance(loaded, dict):
                return {"ok": False, "changed": False, "path": str(cfg_path)}
            data = loaded
        except Exception:
            return {"ok": False, "changed": False, "path": str(cfg_path)}

    changed = False
    for k, v in DEFAULT_SPACEDOCK_PREFS.items():
        if k not in data:
            data[k] = v
            changed = True

    if changed:
        tmp = cfg_path.with_name(".spacedock-seed.tmp")
        fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        try:
            with os.fdopen(fd, "w", encoding="utf-8") as fh:
                fh.write(json.dumps(data, indent=2) + "\n")
                fh.flush()
                os.fsync(fh.fileno())
        except Exception:
            try:
                tmp.unlink()
            except OSError:
                pass
            raise
        os.replace(tmp, cfg_path)

    return {"ok": True, "changed": changed, "path": str(cfg_path), "config": data}


def write_dock_style(style: str, env: dict[str, str] | None = None) -> dict:
    if style not in ("obuntu", "spacedock"):
        raise ValueError(f"unknown dock style: {style}")
    cfg = read_dock_settings(env)
    cfg["style"] = style
    p = dock_settings_path(env)
    p.parent.mkdir(parents=True, exist_ok=True)
    tmp = p.with_suffix(".tmp")
    tmp.write_text(json.dumps(cfg, indent=2) + "\n", encoding="utf-8")
    tmp.replace(p)
    return cfg


def sup_pidfile(env: dict[str, str] | None = None) -> pathlib.Path:
    e = os.environ if env is None else env
    return _runtime_dir(e) / f"obuntu-spacedock-{_wayland_display(e)}.pid"


def logfile(env: dict[str, str] | None = None) -> pathlib.Path:
    e = os.environ if env is None else env
    return _runtime_dir(e) / f"obuntu-spacedock-{_wayland_display(e)}.log"


def validate_tree(path: pathlib.Path) -> tuple[bool, str]:
    missing = [name for name in REQUIRED_FILES if not (path / name).is_file()]
    if missing:
        return False, f"incomplete Spacedock tree (missing: {', '.join(missing)})"
    try:
        manifest = json.loads((path / "manifest.json").read_text(encoding="utf-8"))
    except Exception as exc:
        return False, f"invalid manifest.json: {exc}"
    if manifest.get("id") != "priard.spacedock":
        return False, f"unexpected manifest id: {manifest.get('id')!r}"
    return True, str(manifest.get("version") or "")


def read_manifest(path: pathlib.Path) -> dict:
    try:
        return json.loads((path / "manifest.json").read_text(encoding="utf-8"))
    except Exception:
        return {}


def sync_wallpaper_link(env: dict[str, str] | None = None) -> None:
    """Expose Obuntu's active wallpaper where Spacedock's backdrop.sh looks for it."""
    e = os.environ if env is None else env
    cfg = _xdg_config(e) / "obuntu/current"
    wp = None
    for cand in (cfg / "wallpaper", cfg / "background"):
        if cand.exists():
            wp = cand.resolve()
            break
    if not wp:
        wp_json = _xdg_config(e) / "obuntu/wallpaper.json"
        if wp_json.is_file():
            try:
                p = json.loads(wp_json.read_text(encoding="utf-8")).get("path", "")
                if p and pathlib.Path(p).is_file():
                    wp = pathlib.Path(p).resolve()
            except Exception:
                pass
    if not wp:
        return
    dst = _xdg_state(e) / "omarchy/current/background"
    dst.parent.mkdir(parents=True, exist_ok=True)
    try:
        if dst.is_symlink() or dst.exists():
            dst.unlink()
        dst.symlink_to(wp)
    except OSError:
        pass


def _copy_local_tree(src: pathlib.Path, dst: pathlib.Path) -> None:
    shutil.copytree(
        src,
        dst,
        ignore=shutil.ignore_patterns(".git", "__pycache__", "*.pyc"),
    )


def _sha256_file(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(65536), b""):
            h.update(chunk)
    return h.hexdigest().lower()


def _verify_tarball_sha256(
    tgz: pathlib.Path,
    ref: str,
    expected_sha256: str | None = None,
) -> str:
    """Compute tarball SHA-256 and enforce digest match before extraction."""
    digest = _sha256_file(tgz)
    if expected_sha256 is not None:
        expected = expected_sha256.strip().lower()
    elif ref == PINNED_REF:
        expected = PINNED_SHA256.strip().lower()
        if not expected:
            raise ValueError(f"missing PINNED_SHA256 for pinned ref {ref}")
    else:
        return digest

    if len(expected) != 64 or any(c not in "0123456789abcdef" for c in expected):
        raise ValueError(f"invalid SHA-256 pin for {ref}: {expected!r}")
    if digest != expected:
        raise ValueError(
            f"SHA-256 mismatch for Spacedock {ref}: expected {expected}, got {digest}"
        )
    return digest


def _download_tarball(
    ref: str,
    dst: pathlib.Path,
    expected_sha256: str | None = None,
) -> str:
    url = f"https://github.com/{UPSTREAM_OWNER_REPO}/archive/refs/tags/{ref}.tar.gz"
    req = urllib.request.Request(url, headers={"User-Agent": "obuntu-spacedock"})
    with tempfile.TemporaryDirectory(prefix="obuntu-spacedock-dl-") as td:
        tgz = pathlib.Path(td) / "spacedock.tar.gz"
        with urllib.request.urlopen(req, timeout=30) as resp, tgz.open("wb") as out:
            shutil.copyfileobj(resp, out)
        # Verify tarball SHA-256 BEFORE opening or extracting anything.
        digest = _verify_tarball_sha256(tgz, ref, expected_sha256=expected_sha256)
        extract = pathlib.Path(td) / "extract"
        extract.mkdir()
        with tarfile.open(tgz, "r:gz") as tf:
            # Reject absolute paths or path traversal entries
            for m in tf.getmembers():
                p = pathlib.PurePosixPath(m.name)
                if p.is_absolute() or ".." in p.parts:
                    raise ValueError(f"unsafe tarball entry: {m.name}")
                if m.issym() or m.islnk():
                    lp = pathlib.PurePosixPath(m.linkname)
                    if lp.is_absolute() or ".." in lp.parts:
                        raise ValueError(f"unsafe tarball link: {m.name} -> {m.linkname}")
            tf.extractall(extract)
        children = [c for c in extract.iterdir() if c.is_dir()]
        if len(children) != 1:
            raise ValueError("unexpected archive layout")
        _copy_local_tree(children[0], dst)
        return digest


def install(
    ref: str = PINNED_REF,
    source: str | None = None,
    force: bool = False,
    env: dict[str, str] | None = None,
) -> dict:
    e = os.environ if env is None else env
    effective_ref = ref or PINNED_REF
    target = _xdg_data(e) / "obuntu/spacedock/upstream"
    if e.get("OBUNTU_SPACEDOCK_DIR"):
        target = pathlib.Path(e["OBUNTU_SPACEDOCK_DIR"])
    ok_existing, ver_existing = validate_tree(target)
    if ok_existing and not force:
        sync_wallpaper_link(e)
        seed_readable_defaults(e)
        return {"ok": True, "already_installed": True, "version": ver_existing, "path": str(target)}

    target.parent.mkdir(parents=True, exist_ok=True)
    verified_sha256 = ""
    with tempfile.TemporaryDirectory(prefix=".spacedock-stage-", dir=str(target.parent)) as td:
        stage = pathlib.Path(td) / "upstream"
        if source and pathlib.Path(source).is_dir():
            _copy_local_tree(pathlib.Path(source), stage)
        elif source and source != UPSTREAM_REPO:
            git = shutil.which("git")
            if not git:
                return {"ok": False, "error": f"git is required to clone {source}"}
            cmd = [git, "clone", "--depth", "1"]
            if effective_ref:
                cmd += ["--branch", effective_ref]
            cmd += [source, str(stage)]
            r = subprocess.run(cmd, capture_output=True, text=True)
            if r.returncode != 0:
                return {"ok": False, "error": f"git clone failed for {source}"}
            shutil.rmtree(stage / ".git", ignore_errors=True)
        elif effective_ref == PINNED_REF:
            # Always use the SHA-256-verified release tarball for the pinned ref (fail closed).
            try:
                verified_sha256 = _download_tarball(effective_ref, stage, expected_sha256=PINNED_SHA256)
            except Exception as exc:
                return {"ok": False, "error": f"failed to download Spacedock {effective_ref}: {exc}"}
        else:
            downloaded = False
            dl_err: Exception | None = None
            try:
                verified_sha256 = _download_tarball(effective_ref, stage)
                downloaded = True
            except Exception as exc:
                dl_err = exc
            if not downloaded:
                git = shutil.which("git")
                cloned = False
                if git:
                    cmd = [git, "clone", "--depth", "1", "--branch", effective_ref, UPSTREAM_REPO, str(stage)]
                    r = subprocess.run(cmd, capture_output=True, text=True)
                    if r.returncode == 0:
                        shutil.rmtree(stage / ".git", ignore_errors=True)
                        cloned = True
                if not cloned:
                    return {"ok": False, "error": f"failed to download Spacedock {effective_ref}: {dl_err}"}

        ok, info = validate_tree(stage)
        if not ok:
            return {"ok": False, "error": info}
        backup = target.with_name(target.name + ".old")
        if backup.exists():
            shutil.rmtree(backup, ignore_errors=True)
        if target.exists():
            target.rename(backup)
        try:
            stage.rename(target)
        except Exception:
            if backup.exists() and not target.exists():
                backup.rename(target)
            raise
        if backup.exists():
            shutil.rmtree(backup, ignore_errors=True)

    sync_wallpaper_link(e)
    seed_readable_defaults(e)
    res = {"ok": True, "already_installed": False, "version": info, "ref": effective_ref, "path": str(target)}
    if verified_sha256:
        res["sha256"] = verified_sha256
    return res


def update(
    ref: str = PINNED_REF,
    source: str | None = None,
    force: bool = False,
    env: dict[str, str] | None = None,
) -> dict:
    """Update an installed Spacedock tree to ``ref`` (default PINNED_REF) and restart if running."""
    e = os.environ if env is None else env
    effective_ref = ref or PINNED_REF
    target = _xdg_data(e) / "obuntu/spacedock/upstream"
    if e.get("OBUNTU_SPACEDOCK_DIR"):
        target = pathlib.Path(e["OBUNTU_SPACEDOCK_DIR"])
    ok_existing, ver_existing = validate_tree(target)
    target_ver = effective_ref.lstrip("v")

    if ok_existing and not force and source is None and ver_existing == target_ver:
        sync_wallpaper_link(e)
        return {
            "ok": True,
            "updated": False,
            "already_up_to_date": True,
            "previous_version": ver_existing,
            "version": ver_existing,
            "ref": effective_ref,
            "restarted": False,
            "path": str(target),
        }

    was_running = is_running(e)
    res = install(ref=effective_ref, source=source, force=True, env=e)
    if not res.get("ok"):
        return res

    restarted = False
    if was_running:
        st = start(e)
        restarted = bool(st.get("ok"))
        if not restarted:
            res["restart_error"] = st.get("error", "restart failed")

    res["updated"] = True
    res["already_up_to_date"] = False
    res["previous_version"] = ver_existing if ok_existing else ""
    res["restarted"] = restarted
    return res


def _matching_pids(env: dict[str, str]) -> list[int]:
    """Return PIDs of Spacedock quickshell processes belonging to this WAYLAND_DISPLAY."""
    wl = _wayland_display(env)
    hq = str(host_qml(env))
    uid = os.getuid()
    pids: list[int] = []
    proc = pathlib.Path("/proc")
    if not proc.is_dir():
        return pids
    for entry in proc.iterdir():
        if not entry.name.isdigit():
            continue
        try:
            if entry.stat().st_uid != uid:
                continue
            cmdline = (entry / "cmdline").read_bytes().decode("utf-8", errors="ignore")
            if "quickshell" not in cmdline or hq not in cmdline:
                continue
            environ = (entry / "environ").read_bytes().decode("utf-8", errors="ignore").split("\0")
            if f"WAYLAND_DISPLAY={wl}" in environ:
                pids.append(int(entry.name))
        except OSError:
            continue
    return pids


def is_running(env: dict[str, str] | None = None) -> bool:
    e = os.environ if env is None else env
    if _matching_pids(e):
        return True
    pf = sup_pidfile(e)
    if pf.is_file():
        try:
            pid = int(pf.read_text(encoding="utf-8").strip())
            os.kill(pid, 0)
            return True
        except Exception:
            pass
    return False


def stop(env: dict[str, str] | None = None) -> dict:
    e = os.environ if env is None else env
    stopped: list[int] = []
    pf = sup_pidfile(e)
    if pf.is_file():
        try:
            pid = int(pf.read_text(encoding="utf-8").strip())
            os.kill(pid, signal.SIGTERM)
            stopped.append(pid)
        except Exception:
            pass
        try:
            pf.unlink()
        except OSError:
            pass
    for pid in _matching_pids(e):
        try:
            os.kill(pid, signal.SIGTERM)
            stopped.append(pid)
        except OSError:
            pass
    return {"ok": True, "stopped": stopped}


def build_launch_env(env: dict[str, str] | None = None) -> dict[str, str]:
    e = dict(os.environ if env is None else env)
    bdir = str(bridge_bin(e))
    cur_path = e.get("PATH", "/usr/local/bin:/usr/bin:/bin")
    parts = [p for p in cur_path.split(":") if p and p != bdir]
    e["PATH"] = ":".join([bdir] + parts)
    e["QT_QPA_PLATFORM"] = e.get("OBUNTU_SPACEDOCK_QPA", "wayland")
    e["OBUNTU_SPACEDOCK_DIR"] = str(install_dir(e))
    e["OBUNTU_SPACEDOCK_OMARCHY"] = str(omarchy_dir(e))
    e["OBUNTU_SPACEDOCK_HOST"] = str(host_qml(e))
    return e


def start(env: dict[str, str] | None = None, auto_install: bool = False) -> dict:
    e = os.environ if env is None else env
    idir = install_dir(e)
    ok, info = validate_tree(idir)
    if not ok:
        if auto_install:
            res = install(env=e)
            if not res.get("ok"):
                return res
            idir = pathlib.Path(res["path"])
        else:
            return {"ok": False, "error": f"Spacedock is not installed ({info}). Run: obuntu-spacedock install"}

    hq = host_qml(e)
    if not hq.is_file():
        return {"ok": False, "error": f"Spacedock host QML missing: {hq}"}
    qs = shutil.which("quickshell") or shutil.which("qs")
    if not qs:
        return {"ok": False, "error": "quickshell is not installed"}

    sync_wallpaper_link(e)
    seed_readable_defaults(e)
    stop(e)

    launch_env = build_launch_env(e)
    log = logfile(e)
    pf = sup_pidfile(e)
    wl = _wayland_display(e)
    sock = _runtime_dir(e) / wl
    supervisor = (
        "set +e; "
        "trap 'kill \"$qs_pid\" 2>/dev/null; exit 0' TERM INT; "
        "fails=0; "
        "while :; do "
        "  t0=$(date +%s); "
        f"  {qs} -p \"{hq}\" >>\"{log}\" 2>&1 & "
        "  qs_pid=$!; wait \"$qs_pid\"; "
        f"  [ -S \"{sock}\" ] || exit 0; "
        "  if [ $(( $(date +%s) - t0 )) -lt 8 ]; then fails=$((fails+1)); else fails=0; fi; "
        "  [ \"$fails\" -ge 5 ] && exit 1; "
        "  sleep 1; "
        "done"
    )
    proc = subprocess.Popen(
        ["bash", "-c", supervisor],
        env=launch_env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        start_new_session=True,
    )
    pf.parent.mkdir(parents=True, exist_ok=True)
    pf.write_text(f"{proc.pid}\n", encoding="utf-8")
    return {"ok": True, "pid": proc.pid, "host": str(hq), "upstream": str(idir), "log": str(log)}


def ipc_call(method: str, *args: str, env: dict[str, str] | None = None) -> dict:
    e = os.environ if env is None else env
    qs = shutil.which("qs") or shutil.which("quickshell")
    if not qs:
        return {"ok": False, "error": "quickshell is not installed"}
    hq = host_qml(e)
    cmd = [qs, "-p", str(hq), "ipc", "call", "spacedock", method, *args]
    r = subprocess.run(cmd, env=build_launch_env(e), capture_output=True, text=True)
    return {"ok": r.returncode == 0, "stdout": r.stdout.strip(), "stderr": r.stderr.strip(), "returncode": r.returncode}


def status(env: dict[str, str] | None = None) -> dict:
    e = os.environ if env is None else env
    idir = install_dir(e)
    ok, info = validate_tree(idir)
    dcfg = read_dock_settings(e)
    tools = {
        name: bool(shutil.which(name))
        for name in ("quickshell", "hyprctl", "inotifywait", "magick", "vipsthumbnail", "ffmpegthumbnailer", "bsdtar")
    }
    try:
        import gi  # noqa: F401
        tools["python3_gi"] = True
    except Exception:
        tools["python3_gi"] = False
    return {
        "installed": ok,
        "version": info if ok else "",
        "pinned_ref": PINNED_REF,
        "pinned_sha256": PINNED_SHA256,
        "update_available": bool(ok and info != PINNED_REF.lstrip("v")),
        "path": str(idir),
        "host": str(host_qml(e)),
        "running": is_running(e),
        "style": dcfg.get("style", "obuntu"),
        "previews": dcfg.get("previews", "on"),
        "autohide": dcfg.get("autohide", "off"),
        "tools": tools,
    }


def remove(env: dict[str, str] | None = None) -> dict:
    e = os.environ if env is None else env
    stop(e)
    if read_dock_settings(e).get("style") == "spacedock":
        write_dock_style("obuntu", e)
    user_dir = _xdg_data(e) / "obuntu/spacedock/upstream"
    if e.get("OBUNTU_SPACEDOCK_DIR"):
        user_dir = pathlib.Path(e["OBUNTU_SPACEDOCK_DIR"])
    removed = False
    if user_dir.exists():
        shutil.rmtree(user_dir)
        removed = True
    return {"ok": True, "removed": removed, "path": str(user_dir), "style": "obuntu"}


def main(argv: list[str] | None = None) -> int:
    args = list(sys.argv[1:] if argv is None else argv)
    as_json = "--json" in args
    args = [a for a in args if a != "--json"]
    cmd = args[0] if args else "status"
    rest = args[1:]

    if cmd in ("-h", "--help", "help"):
        print(
            "obuntu-spacedock — optional priard/spacedock workspace dock for Obuntu\n"
            "\n"
            "  obuntu-spacedock status [--json]       show installation, running state & tools\n"
            "  obuntu-spacedock install [--ref TAG]   install priard/spacedock (default " + PINNED_REF + ")\n"
            "  obuntu-spacedock update [--ref TAG]    update upstream priard/spacedock (alias: upgrade)\n"
            "  obuntu-spacedock on                    install if needed, switch dock to Spacedock & start\n"
            "  obuntu-spacedock off                   stop Spacedock and restore Obuntu's dock\n"
            "  obuntu-spacedock toggle                switch between Obuntu dock and Spacedock\n"
            "  obuntu-spacedock start|stop|restart    control the Spacedock host process\n"
            "  obuntu-spacedock settings [page]       open Spacedock's native Settings window\n"
            "  obuntu-spacedock apps                  toggle Spacedock's apps launcher\n"
            "  obuntu-spacedock remove                stop, restore Obuntu dock & delete upstream files\n"
        )
        return 0

    if cmd == "status":
        st = status()
        if as_json:
            print(json.dumps(st, indent=2))
        else:
            print(f"Dock style: {st['style']} (window previews: {st['previews']})")
            print(f"Spacedock:  {'installed ' + st['version'] if st['installed'] else 'not installed'} ({'running' if st['running'] else 'stopped'})")
            print(f"Path:       {st['path']}")
            missing = [k for k, v in st["tools"].items() if not v and k not in ("quickshell", "hyprctl")]
            if missing:
                print(f"Optional helpers not installed: {', '.join(missing)}")
        return 0

    if cmd in ("install", "update", "upgrade"):
        ref = PINNED_REF
        source = None
        force = False
        i = 0
        while i < len(rest):
            if rest[i] == "--ref" and i + 1 < len(rest):
                ref = rest[i + 1]
                i += 2
            elif rest[i] == "--source" and i + 1 < len(rest):
                source = rest[i + 1]
                i += 2
            elif rest[i] == "--force":
                force = True
                i += 1
            else:
                i += 1
        if cmd in ("update", "upgrade"):
            res = update(ref=ref, source=source, force=force)
        else:
            was_running = is_running()
            res = install(ref=ref, source=source, force=force)
            if res.get("ok") and not res.get("already_installed") and was_running:
                st = start()
                res["restarted"] = bool(st.get("ok"))
                if not res["restarted"]:
                    res["restart_error"] = st.get("error", "restart failed")
        if as_json:
            print(json.dumps(res))
        elif res.get("ok"):
            if res.get("already_up_to_date"):
                print(f"Spacedock {res.get('version', '')} is already up to date at {res['path']}")
            else:
                print(f"Spacedock {res.get('version', '')} ready at {res['path']}")
        else:
            print(res.get("error", "install failed"), file=sys.stderr)
        return 0 if res.get("ok") else 1

    if cmd == "on":
        res = install()
        if not res.get("ok"):
            if as_json:
                print(json.dumps(res))
            else:
                print(res.get("error", "install failed"), file=sys.stderr)
            return 1
        write_dock_style("spacedock")
        st = start()
        if as_json:
            print(json.dumps(st))
        elif st.get("ok"):
            print("Spacedock enabled (Obuntu dock hidden; window previews stay active).")
        else:
            print(st.get("error", "start failed"), file=sys.stderr)
        return 0 if st.get("ok") else 1

    if cmd == "off":
        stop()
        write_dock_style("obuntu")
        if as_json:
            print(json.dumps({"ok": True, "style": "obuntu"}))
        else:
            print("Spacedock stopped; Obuntu dock restored.")
        return 0

    if cmd == "toggle":
        cur = read_dock_settings().get("style", "obuntu")
        return main(["off"] + (["--json"] if as_json else [])) if cur == "spacedock" else main(["on"] + (["--json"] if as_json else []))

    if cmd == "start":
        res = start(auto_install="--auto-install" in rest)
        if as_json:
            print(json.dumps(res))
        elif not res.get("ok"):
            print(res.get("error", "start failed"), file=sys.stderr)
        return 0 if res.get("ok") else 1

    if cmd == "stop":
        res = stop()
        if as_json:
            print(json.dumps(res))
        return 0

    if cmd == "restart":
        stop()
        res = start()
        if as_json:
            print(json.dumps(res))
        elif not res.get("ok"):
            print(res.get("error", "restart failed"), file=sys.stderr)
        return 0 if res.get("ok") else 1

    if cmd == "settings":
        if rest:
            res = ipc_call("settingsPage", rest[0])
        else:
            res = ipc_call("settings")
        if as_json:
            print(json.dumps(res))
        elif not res.get("ok"):
            print(res.get("stderr") or res.get("error") or "Spacedock is not running.", file=sys.stderr)
        return 0 if res.get("ok") else 1

    if cmd == "apps":
        res = ipc_call("apps")
        if as_json:
            print(json.dumps(res))
        elif not res.get("ok"):
            print(res.get("stderr") or res.get("error") or "Spacedock is not running.", file=sys.stderr)
        return 0 if res.get("ok") else 1

    if cmd == "remove":
        res = remove()
        if as_json:
            print(json.dumps(res))
        else:
            print("Spacedock removed; Obuntu dock restored (your pins remain in ~/.config/omarchy/spacedock.json).")
        return 0

    print(f"unknown command: {cmd}", file=sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
