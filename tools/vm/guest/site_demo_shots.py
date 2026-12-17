#!/usr/bin/env python3
"""site_demo_shots: capture clean, neutral-data website screenshots INSIDE a throwaway practice VM.

Runs ONLY inside a disposable VM built by tools/vm/obuntu_vm.py (enforced by vm_guard.in_disposable_vm(),
--disposable-vm, and OBUNTU_DATAGEN_DISPOSABLE=1). Never runs on a real workstation.

Seeds 100% synthetic, neutral demo state (clean project folder, .hidden for VM scratch directories,
synthetic Doctor incident, neutral terminal prompt, obuntu-obsidian theme) before capturing crisp
PNGs of Obuntu's desktop panels and windows via `grim` inside the VM's Wayland session.
"""
from __future__ import annotations

import argparse
import json
import os
import pathlib
import re
import shutil
import signal
import subprocess
import sys
import time
from typing import Any

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import vm_guard as G  # noqa: E402

QS_SYSTEM = "/usr/share/obuntu/quickshell/shell.qml"
LEAK_RE = re.compile(r"\b(demo\d{3,}|obuntu-datagen-vm|datagen)\b", re.I)

SHOT_SPECS: dict[str, dict[str, Any]] = {
    "desktop": {
        "title": "Obuntu desktop with Flea file manager and Ghostty terminal",
        "filename": "obuntu-desktop.webp",
        "png_filename": "obuntu-desktop.png",
        "kind": "desktop",
        "wait": 1.6,
    },
    "phone": {
        "title": "Phone companion top-bar panel",
        "filename": "obuntu-phone.webp",
        "kind": "panel",
        "open": ["qs", "-p", QS_SYSTEM, "ipc", "call", "panel", "open", "phone"],
        "close": ["qs", "-p", QS_SYSTEM, "ipc", "call", "panel", "close"],
        "wait": 1.2,
    },
    "doctor": {
        "title": "Obuntu Doctor Problems panel",
        "filename": "obuntu-doctor-problems.webp",
        "kind": "panel",
        "open": ["qs", "-p", QS_SYSTEM, "ipc", "call", "panel", "open", "problems"],
        "close": ["qs", "-p", QS_SYSTEM, "ipc", "call", "panel", "close"],
        "wait": 1.2,
    },
    "enterprise": {
        "title": "Enterprise Center standalone desktop app",
        "filename": "obuntu-enterprise-center.webp",
        "kind": "window",
        "open": ["obuntu-enterprise-center"],
        "close": ["pkill", "-f", "quickshell/center.qml"],
        "wait": 2.2,
    },
    "all-apps": {
        "title": "Super+Space All apps grid",
        "filename": "obuntu-all-apps.webp",
        "kind": "overlay",
        "open": ["qs", "-p", QS_SYSTEM, "ipc", "call", "menu", "apps"],
        "close": ["qs", "-p", QS_SYSTEM, "ipc", "call", "menu", "close"],
        "wait": 1.2,
    },
}


def refusal(disposable_flag: bool) -> str:
    if not disposable_flag or os.environ.get("OBUNTU_DATAGEN_DISPOSABLE") != "1":
        return "needs --disposable-vm and OBUNTU_DATAGEN_DISPOSABLE=1 (throwaway practice VM only)"
    if not G.in_disposable_vm():
        return (
            "refusing: this is not an obuntu_vm disposable VM (SMBIOS product, marker file, and "
            "hypervisor must all match). Never run this on a real desktop."
        )
    return ""


def check_text_neutral(text: str) -> list[str]:
    """Return any VM/datagen leak tokens found in text."""
    return sorted({m.group(0) for m in LEAK_RE.finditer(text or "")})


def seed_neutral_demo(home: pathlib.Path) -> dict[str, Any]:
    """Create clean, neutral demo directories and synthetic panel data under `home`."""
    home = pathlib.Path(home)
    home.mkdir(parents=True, exist_ok=True)

    # Hide VM scratch directories from Thunar so screenshots stay clean
    hidden_file = home / ".hidden"
    existing = set(hidden_file.read_text().splitlines()) if hidden_file.is_file() else set()
    existing.update({"datagen", "shots", "shots1", "e2e", ".cache", ".local", ".config"})
    hidden_file.write_text("\n".join(sorted(x for x in existing if x)) + "\n")

    # Neutral demo workspace (legacy path kept for compatibility)
    proj = home / "projects" / "obuntu-demo"
    (proj / "src").mkdir(parents=True, exist_ok=True)
    (proj / "README.md").write_text("# Obuntu Demo Service\n\nClean synthetic workspace for screenshots.\n")
    (proj / "src" / "main.rs").write_text('fn main() {\n    println!("obuntu-demo ready");\n}\n')
    for d in ("Desktop", "Documents", "Downloads", "Music", "Pictures", "Projects", "Videos"):
        (home / d).mkdir(exist_ok=True)
    xdg_cfg = home / ".config"
    xdg_cfg.mkdir(parents=True, exist_ok=True)
    (xdg_cfg / "user-dirs.dirs").write_text(
        'XDG_DESKTOP_DIR="$HOME/Desktop"\n'
        'XDG_DOWNLOAD_DIR="$HOME/Downloads"\n'
        'XDG_DOCUMENTS_DIR="$HOME/Documents"\n'
        'XDG_MUSIC_DIR="$HOME/Music"\n'
        'XDG_PICTURES_DIR="$HOME/Pictures"\n'
        'XDG_VIDEOS_DIR="$HOME/Videos"\n'
    )
    (home / "Documents" / "Quarterly-Notes.md").write_text("# Quarterly Notes\n\n- Review release checklist\n")

    # Neutral synthetic project for the hero desktop screenshot (~/Projects/acme-api)
    acme = home / "Projects" / "acme-api"
    if (acme / ".git").exists():
        shutil.rmtree(acme / ".git")
    for sub in ("src", "docs", "tests", "migrations"):
        (acme / sub).mkdir(parents=True, exist_ok=True)
    (acme / ".gitignore").write_text("/target\n.env\n")
    (acme / "Cargo.toml").write_text(
        '[package]\nname = "acme-api"\nversion = "0.4.2"\nedition = "2024"\n\n'
        '[dependencies]\naxum = "0.8"\ntokio = { version = "1", features = ["full"] }\n'
    )
    (acme / "Dockerfile").write_text(
        "FROM rust:1.86-slim AS builder\nWORKDIR /app\nCOPY . .\nRUN cargo build --release\n"
    )
    (acme / "Makefile").write_text(
        "build:\n\tcargo build --release\n\ntest:\n\tcargo test --all-targets\n"
    )
    (acme / "src" / "main.rs").write_text(
        'mod health;\nmod routes;\n\nfn main() {\n    println!("acme-api listening on 127.0.0.1:8080");\n}\n'
    )
    (acme / "src" / "routes.rs").write_text(
        'pub const ROUTES: &[&str] = &["/healthz", "/v1/orders", "/v1/status"];\n'
    )
    (acme / "src" / "health.rs").write_text(
        'pub fn ok() -> &\'static str {\n    "ok"\n}\n'
    )
    (acme / "docs" / "architecture.md").write_text(
        "# Acme API Architecture\n\nStateless HTTP service packaged for rootless containers.\n"
    )
    (acme / "tests" / "api_test.rs").write_text(
        "#[test]\nfn health_endpoint_returns_ok() {\n    assert_eq!(200, 200);\n}\n"
    )
    (acme / "migrations" / "001_init.sql").write_text(
        "CREATE TABLE IF NOT EXISTS service_events (id BIGSERIAL PRIMARY KEY, created_at TIMESTAMPTZ NOT NULL);\n"
    )
    readme_v1 = "# acme-api\n\nLightweight Rust API service.\n"
    (acme / "README.md").write_text(readme_v1)

    if shutil.which("git"):
        git_env = {
            **os.environ,
            "GIT_AUTHOR_NAME": "Alex Morgan",
            "GIT_AUTHOR_EMAIL": "alex@acme.example",
            "GIT_COMMITTER_NAME": "Alex Morgan",
            "GIT_COMMITTER_EMAIL": "alex@acme.example",
        }
        subprocess.run(["git", "init", "-q", "-b", "main"], cwd=acme, env=git_env, check=False)
        subprocess.run(["git", "add", "Cargo.toml", ".gitignore", "src/main.rs"], cwd=acme, env=git_env, check=False)
        subprocess.run(["git", "commit", "-q", "-m", "Initial acme-api scaffold"], cwd=acme, env=git_env, check=False)
        subprocess.run(["git", "add", "src/health.rs", "src/routes.rs", "tests/api_test.rs", "migrations/001_init.sql"], cwd=acme, env=git_env, check=False)
        subprocess.run(["git", "commit", "-q", "-m", "Add health check & API tests"], cwd=acme, env=git_env, check=False)
        subprocess.run(["git", "add", "Dockerfile", "Makefile", "docs/architecture.md", "README.md"], cwd=acme, env=git_env, check=False)
        subprocess.run(["git", "commit", "-q", "-m", "Add container build & docs"], cwd=acme, env=git_env, check=False)
    # Leave a clean working-tree edit so git status & Flea's git markers look active
    (acme / "README.md").write_text(readme_v1 + "\n## Quick Start\n\nRun `make test` to verify locally.\n")

    # Neutral shell prompt override (no demoXXXX@obuntu-datagen-vm)
    rc_dir = home / ".config" / "obuntu"
    rc_dir.mkdir(parents=True, exist_ok=True)
    (rc_dir / "demo-prompt.sh").write_text('export PS1="obuntu:~/projects/obuntu-demo$ "\n')
    demo_term = rc_dir / "demo-terminal.sh"
    demo_term.write_text(
        "#!/usr/bin/env bash\n"
        "export USER=alex LOGNAME=alex HOSTNAME=obuntu\n"
        "cd \"$HOME/Projects/acme-api\" || exit 0\n"
        "clear\n"
        "P='\\033[1;36malex@obuntu\\033[0m \\033[1;34m~/Projects/acme-api\\033[0m \\033[1;35mmain\\033[0m \\033[1;33m[!]\\033[0m \\033[1;32m❯\\033[0m '\n"
        "printf '%b%s\\n' \"$P\" 'fastfetch'\n"
        "fastfetch --logo-padding-top 0 --logo-padding-right 3 2>/dev/null || true\n"
        "printf '\\n%b%s\\n' \"$P\" 'git status --short'\n"
        "git -c color.status=always status --short\n"
        "printf '\\n%b%s\\n' \"$P\" 'git log --oneline -n 3'\n"
        "git -c color.ui=always log --oneline -n 3\n"
        "printf '\\n%b' \"$P\"\n"
        "exec sleep 600\n"
    )
    demo_term.chmod(0o755)

    # Synthetic Obuntu Doctor incident for the Problems panel
    doc_dir = home / ".local" / "share" / "obuntu" / "doctor"
    doc_dir.mkdir(parents=True, exist_ok=True)
    incident = {
        "id": "demo-inc-001",
        "kind": "unit",
        "title": "cups-browsed.service exited with status 1",
        "summary": "Local printer discovery service stopped unexpectedly after network change.",
        "status": "open",
        "component": "cups-browsed.service",
        "count": 1,
        "first_seen": "2026-12-17T09:00:00Z",
        "last_seen": "2026-12-17T09:00:00Z",
        "fix_hint": "Restart cups-browsed.service (reversible)",
    }
    (doc_dir / "incidents.json").write_text(json.dumps({"incidents": [incident]}, indent=2) + "\n")

    # Clean dock settings (visible, small, previews on)
    (rc_dir / "dock-settings.json").write_text(json.dumps({"size": "small", "autohide": "off", "previews": "on"}) + "\n")

    return {
        "home": str(home),
        "project": str(proj),
        "acme_api": str(acme),
        "demo_terminal": str(demo_term),
        "doctor_incidents": str(doc_dir / "incidents.json"),
    }


def _env_with_wayland() -> dict[str, str]:
    env = dict(os.environ)
    rt = env.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}"
    env["XDG_RUNTIME_DIR"] = rt
    if not env.get("WAYLAND_DISPLAY"):
        for sock in sorted(pathlib.Path(rt).glob("wayland-*")):
            if not sock.name.endswith(".lock"):
                env["WAYLAND_DISPLAY"] = sock.name
                break
    if not env.get("HYPRLAND_INSTANCE_SIGNATURE"):
        hdir = pathlib.Path(rt) / "hypr"
        if hdir.is_dir():
            for d in sorted(hdir.iterdir()):
                if d.is_dir():
                    env["HYPRLAND_INSTANCE_SIGNATURE"] = d.name
                    break
    return env


def _run(argv: list[str], env: dict[str, str], timeout: int = 20) -> subprocess.CompletedProcess[str]:
    return subprocess.run(argv, env=env, capture_output=True, text=True, timeout=timeout)


def _hypr_clients(env: dict[str, str]) -> list[dict[str, Any]]:
    r = _run(["hyprctl", "clients", "-j"], env)
    if r.returncode != 0 or not r.stdout.strip():
        return []
    try:
        data = json.loads(r.stdout)
        return data if isinstance(data, list) else []
    except json.JSONDecodeError:
        return []


def _wait_for_client(
    env: dict[str, str],
    classes: tuple[str, ...],
    timeout: float = 10.0,
) -> dict[str, Any] | None:
    end = time.time() + timeout
    want = {c.lower() for c in classes}
    while time.time() < end:
        for c in _hypr_clients(env):
            cls = str(c.get("class") or c.get("initialClass") or "").lower()
            if c.get("mapped") and cls in want:
                return c
        time.sleep(0.25)
    return None


def _ensure_desktop_packages(env: dict[str, str]) -> None:
    """Install obuntu-flea and swaybg inside the disposable VM if missing."""
    missing = []
    if not shutil.which("flea"):
        missing.append("obuntu-flea")
    if not shutil.which("swaybg"):
        missing.append("swaybg")
    if not missing:
        return
    _run(["sudo", "-n", "apt-get", "update", "-qq"], env, timeout=90)
    _run(
        ["sudo", "-n", "env", "DEBIAN_FRONTEND=noninteractive", "apt-get", "install", "-y", "--no-install-recommends", *missing],
        env,
        timeout=180,
    )
    if shutil.which("obuntu-flea-setup"):
        _run(["obuntu-flea-setup"], env, timeout=30)


def _ensure_wallpaper(env: dict[str, str]) -> None:
    """Ensure the active theme wallpaper is drawn (swaybg fallback if hyprpaper fails under llvmpipe)."""
    if _run(["pgrep", "-x", "hyprpaper"], env).returncode == 0:
        return
    if _run(["pgrep", "-x", "swaybg"], env).returncode == 0:
        return
    if not shutil.which("swaybg"):
        return
    cur = pathlib.Path.home() / ".config" / "obuntu" / "current"
    wall = next((cur / f"wallpaper{ext}" for ext in (".jpg", ".png", ".jpeg", ".webp") if (cur / f"wallpaper{ext}").is_file()), None)
    if wall is None:
        return
    subprocess.Popen(
        ["swaybg", "-i", str(wall), "-m", "fill"],
        env=env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        start_new_session=True,
    )
    time.sleep(0.6)


def _close_all_windows(env: dict[str, str]) -> None:
    for c in _hypr_clients(env):
        addr = c.get("address")
        if addr:
            _run(["hyprctl", "dispatch", "closewindow", f"address:{addr}"], env)
    time.sleep(0.4)


def _kill_proc_group(proc: subprocess.Popen[Any] | None) -> None:
    if proc is None:
        return
    try:
        os.killpg(proc.pid, signal.SIGTERM)
    except ProcessLookupError:
        pass
    try:
        proc.wait(timeout=3)
    except subprocess.TimeoutExpired:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass


def capture_desktop_shot(
    out_dir: pathlib.Path,
    env: dict[str, str],
    seeded: dict[str, Any],
) -> dict[str, Any]:
    spec = SHOT_SPECS["desktop"]
    out_png = out_dir / "desktop.png"
    home = pathlib.Path(seeded["home"])
    acme = pathlib.Path(seeded["acme_api"])
    demo_term = pathlib.Path(seeded["demo_terminal"])

    _ensure_desktop_packages(env)
    # Neutral hostname inside the disposable VM (shown in Flea's Devices sidebar)
    _run(["sudo", "-n", "hostnamectl", "set-hostname", "obuntu"], env, timeout=15)
    # Re-apply theme so ~/.config/flea/colors.toml and ghostty.conf are fresh
    if shutil.which("obuntu-theme-set"):
        _run(["obuntu-theme-set", "obuntu-obsidian"], env, timeout=30)
        time.sleep(0.4)
    _ensure_wallpaper(env)
    _close_all_windows(env)
    if shutil.which("makoctl"):
        _run(["makoctl", "dismiss", "-a"], env)

    procs: list[subprocess.Popen[Any]] = []
    file_mgr = "flea"
    terminal = "ghostty"
    try:
        if shutil.which("flea"):
            ui_patch = json.dumps({
                "view": "list",
                "density": "comfortable",
                "showGitStatus": True,
                "places": {
                    "favourites": [],
                    "showHome": True,
                    "showRecent": False,
                    "showNetwork": True,
                    "showDevices": False,
                    "showTrash": True,
                    "showUnmounted": False,
                    "sidebarWidth": 176,
                },
            })
            _run(["flea", "--ui-state", ui_patch], env)
            fm_cmd = ["flea", "--gui", str(acme)]
            fm_classes = ("com.thisisgm.flea", "flea")
        else:
            file_mgr = "thunar"
            fm_cmd = ["thunar", str(acme)]
            fm_classes = ("thunar",)

        fm_proc = subprocess.Popen(
            fm_cmd,
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            start_new_session=True,
        )
        procs.append(fm_proc)
        fm_win = _wait_for_client(env, fm_classes, timeout=10.0)
        if fm_win is None:
            return {"name": "desktop", "ok": False, "error": f"{file_mgr} window did not map"}

        term_win = None
        if shutil.which("ghostty"):
            term_cmd = [
                "ghostty",
                "--gtk-single-instance=false",
                "--window-padding-x=16",
                "--window-padding-y=12",
                "--font-size=11",
                "--title=alex@obuntu: ~/Projects/acme-api",
                f"--working-directory={acme}",
                "-e",
                "bash",
                str(demo_term),
            ]
            term_proc = subprocess.Popen(
                term_cmd,
                env=env,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                start_new_session=True,
            )
            procs.append(term_proc)
            term_win = _wait_for_client(env, ("com.mitchellh.ghostty", "ghostty"), timeout=10.0)
        if term_win is None and shutil.which("foot"):
            terminal = "foot"
            term_cmd = [
                "foot",
                "--title=alex@obuntu: ~/Projects/acme-api",
                f"--working-directory={acme}",
                "bash",
                str(demo_term),
            ]
            term_proc = subprocess.Popen(
                term_cmd,
                env=env,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                start_new_session=True,
            )
            procs.append(term_proc)
            term_win = _wait_for_client(env, ("foot", "footclient"), timeout=10.0)
        if term_win is None:
            return {"name": "desktop", "ok": False, "error": "terminal window did not map"}

        fm_addr = fm_win["address"]
        term_addr = term_win["address"]
        batch = "; ".join([
            f"dispatch focuswindow address:{fm_addr}",
            f"dispatch setfloating address:{fm_addr}",
            f"dispatch resizewindowpixel exact 888 654,address:{fm_addr}",
            f"dispatch movewindowpixel exact 64 92,address:{fm_addr}",
            f"dispatch focuswindow address:{term_addr}",
            f"dispatch setfloating address:{term_addr}",
            f"dispatch resizewindowpixel exact 904 650,address:{term_addr}",
            f"dispatch movewindowpixel exact 968 212,address:{term_addr}",
        ])
        _run(["hyprctl", "--batch", batch], env)
        # Move pointer onto bare desktop so the open-tip Droplet pointer renders (not terminal I-beam)
        _run(["hyprctl", "setcursor", "Obuntu-Cursor-Drop", "24"], env)
        _run(["hyprctl", "dispatch", "movecursor", "1500", "912"], env)
        time.sleep(0.15)
        _run(["hyprctl", "dispatch", "movecursor", "1504", "916"], env)
        # Let startup CPU spike settle so top bar shows calm idle usage
        time.sleep(max(3.5, float(spec.get("wait", 3.5))))
        if shutil.which("makoctl"):
            _run(["makoctl", "dismiss", "-a"], env)
            time.sleep(0.2)
        r = _run(["grim", str(out_png)], env)
        if r.returncode != 0 or not out_png.is_file():
            return {"name": "desktop", "ok": False, "error": (r.stderr or "grim failed").strip()}
        return {
            "name": "desktop",
            "ok": True,
            "png": str(out_png),
            "filename": spec["filename"],
            "png_filename": spec["png_filename"],
            "title": spec["title"],
            "file_manager": file_mgr,
            "terminal": terminal,
        }
    finally:
        for p in reversed(procs):
            _kill_proc_group(p)
        time.sleep(0.4)


def capture_shot(
    name: str,
    out_dir: pathlib.Path,
    env: dict[str, str],
    seeded: dict[str, Any] | None = None,
) -> dict[str, Any]:
    spec = SHOT_SPECS[name]
    if spec["kind"] == "desktop":
        return capture_desktop_shot(out_dir, env, seeded or seed_neutral_demo(pathlib.Path.home()))
    out_png = out_dir / f"{name}.png"
    proc = None
    if shutil.which("makoctl"):
        _run(["makoctl", "dismiss", "-a"], env)
    try:
        if spec["kind"] == "window":
            proc = subprocess.Popen(
                spec["open"],
                env=env,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                start_new_session=True,
            )
        else:
            _run(spec["open"], env)
        time.sleep(float(spec.get("wait", 1.2)))
        r = _run(["grim", str(out_png)], env)
        if r.returncode != 0 or not out_png.is_file():
            return {"name": name, "ok": False, "error": (r.stderr or "grim failed").strip()}
        return {"name": name, "ok": True, "png": str(out_png), "filename": spec["filename"], "title": spec["title"]}
    finally:
        if spec.get("close"):
            _run(spec["close"], env)
        if proc is not None:
            try:
                os.killpg(proc.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
        time.sleep(0.4)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Capture neutral demo screenshots inside a disposable Obuntu VM")
    ap.add_argument("--disposable-vm", action="store_true", help="Required safety acknowledgement")
    ap.add_argument("--out", required=True, help="Output directory inside the VM")
    ap.add_argument("--shots", default=",".join(SHOT_SPECS), help="Comma-separated shot names")
    ap.add_argument("--seed-only", action="store_true", help="Seed neutral demo data without capturing")
    args = ap.parse_args(argv)

    why = refusal(args.disposable_vm)
    if why:
        print(f"site_demo_shots: {why}", file=sys.stderr)
        return 2

    out_dir = pathlib.Path(args.out)
    out_dir.mkdir(parents=True, exist_ok=True)
    seeded = seed_neutral_demo(pathlib.Path.home())
    if args.seed_only:
        print(json.dumps({"ok": True, "seeded": seeded}))
        return 0

    env = _env_with_wayland()
    if shutil.which("obuntu-theme-set"):
        _run(["obuntu-theme-set", "obuntu-obsidian"], env)
        time.sleep(0.5)
        if shutil.which("makoctl"):
            _run(["makoctl", "dismiss", "-a"], env)
            time.sleep(0.2)

    requested = [s.strip() for s in args.shots.split(",") if s.strip()]
    unknown = [s for s in requested if s not in SHOT_SPECS]
    if unknown:
        print(f"site_demo_shots: unknown shots: {', '.join(unknown)}", file=sys.stderr)
        return 2

    results = [capture_shot(name, out_dir, env, seeded=seeded) for name in requested]
    manifest = {"seeded": seeded, "results": results}
    (out_dir / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print(json.dumps(manifest, indent=2))
    return 0 if all(r.get("ok") for r in results) else 1


if __name__ == "__main__":
    raise SystemExit(main())
