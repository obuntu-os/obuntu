#!/usr/bin/env python3
"""Simultaneous isolated Tailscale accounts on one computer.

Your primary Tailscale account keeps using the system tailscaled service.
Each extra account added here runs in its own unprivileged userspace-networking
tailscaled instance (obuntu-tailscale-profile@<slug>.service) with:
  - its own state directory (~/.local/state/obuntu/tailscale-profiles/<slug>/)
  - its own Unix socket ($XDG_RUNTIME_DIR/obuntu-tailscale/<slug>.sock)
  - its own loopback SOCKS5 + HTTP proxy (127.0.0.1:<port>)

Because each extra daemon uses --tun=userspace-networking, its routes and DNS
never mix with the host routing table, your primary Tailnet, or other profiles.
"""
from __future__ import annotations

import argparse
import json
import os
import pathlib
import re
import shutil
import socket
import subprocess
import sys

SLUG_RE = re.compile(r"^[a-z0-9][a-z0-9-]{0,31}$")
SOCKS_BASE = 10550
HTTP_BASE = 10650
MAX_SLOTS = 50


def slugify(name: str) -> str:
    s = re.sub(r"[^a-z0-9]+", "-", name.strip().lower()).strip("-")[:32].rstrip("-")
    if not s or not SLUG_RE.match(s):
        raise ValueError("Profile name must contain letters or digits (e.g. work, client-a).")
    return s


def config_dir() -> pathlib.Path:
    base = os.environ.get("XDG_CONFIG_HOME") or str(pathlib.Path.home() / ".config")
    return pathlib.Path(base) / "obuntu" / "tailscale-profiles"


def state_dir(slug: str) -> pathlib.Path:
    base = os.environ.get("XDG_STATE_HOME") or str(pathlib.Path.home() / ".local" / "state")
    return pathlib.Path(base) / "obuntu" / "tailscale-profiles" / slug


def socket_path(slug: str) -> pathlib.Path:
    rt = os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}"
    return pathlib.Path(rt) / "obuntu-tailscale" / f"{slug}.sock"


def profile_file(slug: str) -> pathlib.Path:
    return config_dir() / f"{slug}.json"


def load_profiles() -> list[dict]:
    d = config_dir()
    if not d.is_dir():
        return []
    out = []
    for f in sorted(d.glob("*.json")):
        try:
            data = json.loads(f.read_text(encoding="utf-8"))
            if isinstance(data, dict) and SLUG_RE.match(str(data.get("slug", ""))):
                out.append(data)
        except (OSError, ValueError):
            continue
    return out


def _port_free(port: int) -> bool:
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
            s.bind(("127.0.0.1", port))
            return True
    except OSError:
        return False


def allocate_ports(existing: list[dict]) -> tuple[int, int]:
    used_socks = {int(p.get("socks_port", 0)) for p in existing}
    used_http = {int(p.get("http_port", 0)) for p in existing}
    for i in range(MAX_SLOTS):
        sp, hp = SOCKS_BASE + i, HTTP_BASE + i
        if sp not in used_socks and hp not in used_http and _port_free(sp) and _port_free(hp):
            return sp, hp
    raise RuntimeError("No free loopback ports available for another Tailscale profile.")


def create_profile(name: str) -> dict:
    slug = slugify(name)
    pf = profile_file(slug)
    if pf.exists():
        return json.loads(pf.read_text(encoding="utf-8"))
    sp, hp = allocate_ports(load_profiles())
    meta = {
        "slug": slug,
        "label": name.strip()[:48] or slug,
        "socks_port": sp,
        "http_port": hp,
    }
    pf.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    pf.write_text(json.dumps(meta, indent=2) + "\n", encoding="utf-8")
    os.chmod(pf, 0o600)
    sd = state_dir(slug)
    sd.mkdir(parents=True, exist_ok=True, mode=0o700)
    return meta


def require_profile(slug: str) -> dict:
    s = slugify(slug)
    pf = profile_file(s)
    if not pf.is_file():
        raise RuntimeError(f"Unknown Tailscale profile: {s}")
    return json.loads(pf.read_text(encoding="utf-8"))


def daemon_cmd(meta: dict) -> list[str]:
    slug = meta["slug"]
    sd = state_dir(slug)
    sd.mkdir(parents=True, exist_ok=True, mode=0o700)
    sock = socket_path(slug)
    sock.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    ts_bin = shutil.which("tailscaled") or "/usr/sbin/tailscaled"
    return [
        ts_bin,
        "--tun=userspace-networking",
        f"--statedir={sd}",
        f"--state={sd / 'tailscaled.state'}",
        f"--socket={sock}",
        "--port=0",
        f"--socks5-server=127.0.0.1:{meta['socks_port']}",
        f"--outbound-http-proxy-listen=127.0.0.1:{meta['http_port']}",
        "--no-logs-no-support",
    ]


def proxy_env(meta: dict, base_env: dict[str, str] | None = None) -> dict[str, str]:
    env = dict(base_env if base_env is not None else os.environ)
    socks = f"socks5h://127.0.0.1:{meta['socks_port']}"
    http = f"http://127.0.0.1:{meta['http_port']}"
    env["ALL_PROXY"] = socks
    env["all_proxy"] = socks
    env["HTTP_PROXY"] = http
    env["http_proxy"] = http
    env["HTTPS_PROXY"] = http
    env["https_proxy"] = http
    env["NO_PROXY"] = "localhost,127.0.0.1,::1"
    env["no_proxy"] = "localhost,127.0.0.1,::1"
    env["OBUNTU_TAILSCALE_PROFILE"] = meta["slug"]
    env["OBUNTU_TAILSCALE_SOCKET"] = str(socket_path(meta["slug"]))
    return env


def unit_name(slug: str) -> str:
    return f"obuntu-tailscale-profile@{slug}.service"


def _run(cmd: list[str], timeout: float = 15) -> tuple[int, str, str]:
    try:
        r = subprocess.run(cmd, capture_output=True, text=True, errors="replace", timeout=timeout, stdin=subprocess.DEVNULL)
        return r.returncode, r.stdout.strip(), r.stderr.strip()
    except (OSError, subprocess.SubprocessError) as e:
        return -1, "", str(e)


def profile_status(meta: dict, runner=_run) -> dict:
    slug = meta["slug"]
    sock = socket_path(slug)
    rc_svc, svc_state, _ = runner(["systemctl", "--user", "is-active", unit_name(slug)])
    running = rc_svc == 0 and svc_state == "active"
    backend = "Stopped"
    ip = ""
    tailnet = ""
    online_peers = 0
    if sock.exists():
        rc, out, _ = runner(["tailscale", f"--socket={sock}", "status", "--json"])
        if rc == 0 and out:
            try:
                d = json.loads(out)
                backend = d.get("BackendState") or "Unknown"
                ips = (d.get("Self") or {}).get("TailscaleIPs") or []
                ip = ips[0] if ips else ""
                tailnet = (d.get("CurrentTailnet") or {}).get("Name") or ""
                peers = d.get("Peer") or {}
                online_peers = sum(1 for p in peers.values() if isinstance(p, dict) and p.get("Online"))
            except ValueError:
                pass
    return {
        **meta,
        "running": running,
        "backend": backend,
        "ip": ip,
        "tailnet": tailnet,
        "online_peers": online_peers,
        "socket": str(sock),
        "socks_proxy": f"socks5h://127.0.0.1:{meta['socks_port']}",
        "http_proxy": f"http://127.0.0.1:{meta['http_port']}",
    }


def start_profile(slug: str, login: bool = False) -> dict:
    meta = require_profile(slug)
    rc, _, err = _run(["systemctl", "--user", "enable", "--now", unit_name(meta["slug"])])
    if rc != 0:
        raise RuntimeError(f"Could not start {unit_name(meta['slug'])}: {err}")
    sock = socket_path(meta["slug"])
    if login:
        # Wait briefly for socket creation, then run interactive tailscale up
        import time
        for _ in range(30):
            if sock.exists():
                break
            time.sleep(0.2)
        r = subprocess.run(["tailscale", f"--socket={sock}", "up", "--timeout=5m"])
        if r.returncode != 0:
            raise RuntimeError("Tailscale sign-in did not finish.")
    return profile_status(meta)


def stop_profile(slug: str) -> dict:
    meta = require_profile(slug)
    sock = socket_path(meta["slug"])
    if sock.exists():
        _run(["tailscale", f"--socket={sock}", "down"])
    _run(["systemctl", "--user", "disable", "--now", unit_name(meta["slug"])])
    return profile_status(meta)


def remove_profile(slug: str) -> None:
    meta = require_profile(slug)
    stop_profile(meta["slug"])
    pf = profile_file(meta["slug"])
    pf.unlink(missing_ok=True)
    sd = state_dir(meta["slug"])
    if sd.is_dir():
        shutil.rmtree(sd, ignore_errors=True)
    sock = socket_path(meta["slug"])
    sock.unlink(missing_ok=True)


def add_gui() -> int:
    spec = {
        "title": "Add simultaneous Tailscale account",
        "icon": "network",
        "text": "Runs in its own isolated user service with its own local proxy, completely separate from your main Tailscale account.",
        "ok": "Create and sign in",
        "cancel": "Cancel",
        "fields": [
            {"id": "name", "type": "text", "label": "Profile name", "placeholder": "e.g. work or client", "required": True},
        ],
    }
    r = subprocess.run([os.environ.get("OBUNTU_FORM", "obuntu-form"), json.dumps(spec)], capture_output=True, text=True)
    if r.returncode != 0:
        return 0
    try:
        ans = json.loads(r.stdout or "{}")
    except ValueError:
        return 0
    if not ans.get("ok"):
        return 0
    name = str((ans.get("values") or {}).get("name", "")).strip()
    if not name:
        return 0
    meta = create_profile(name)
    subprocess.Popen(
        ["obuntu-task", f"Signing in to Tailscale ({meta['label']})", f"obuntu-tailscale multi up {meta['slug']} --login"],
        start_new_session=True,
    )
    return 0


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(prog="obuntu-tailscale multi", description="Manage simultaneous isolated Tailscale accounts.")
    sub = p.add_subparsers(dest="cmd")

    s_ls = sub.add_parser("list", help="List isolated simultaneous Tailscale profiles")
    s_ls.add_argument("--json", action="store_true")

    s_add = sub.add_parser("add", help="Create a new isolated Tailscale profile and sign in")
    s_add.add_argument("name", help="Short label (e.g. work, client)")
    s_add.add_argument("--no-login", action="store_true", help="Create profile without starting login yet")

    sub.add_parser("add-gui", help="Prompt for a profile name with obuntu-form and sign in")

    s_up = sub.add_parser("up", help="Start and connect an isolated profile")
    s_up.add_argument("slug")
    s_up.add_argument("--login", action="store_true")

    s_dn = sub.add_parser("down", help="Disconnect and stop an isolated profile")
    s_dn.add_argument("slug")

    s_rm = sub.add_parser("remove", help="Stop and delete an isolated profile and its local state")
    s_rm.add_argument("slug")

    s_st = sub.add_parser("status", help="Show tailscale status for one profile")
    s_st.add_argument("slug")

    s_d = sub.add_parser("daemon", help="Exec tailscaled for a profile (used by systemd user template)")
    s_d.add_argument("slug")

    s_run = sub.add_parser("run", help="Run a command routed through a profile's isolated proxy")
    s_run.add_argument("slug")
    s_run.add_argument("command", nargs=argparse.REMAINDER)

    s_ssh = sub.add_parser("ssh", help="Connect via Tailscale SSH on a specific profile")
    s_ssh.add_argument("slug")
    s_ssh.add_argument("args", nargs=argparse.REMAINDER)

    a = p.parse_args(argv)
    try:
        if a.cmd in (None, "list"):
            rows = [profile_status(m) for m in load_profiles()]
            if getattr(a, "json", False):
                print(json.dumps(rows, indent=2))
            elif not rows:
                print("No simultaneous Tailscale profiles yet. Add one with: obuntu-tailscale multi add <name>")
            else:
                for r in rows:
                    st = f"{r['backend']} ({r['ip']})" if r["ip"] else r["backend"]
                    print(f"{r['slug']:<16} {st:<26} socks5=127.0.0.1:{r['socks_port']} http=127.0.0.1:{r['http_port']}")
            return 0
        if a.cmd == "add":
            meta = create_profile(a.name)
            if a.no_login:
                print(json.dumps(meta, indent=2))
            else:
                st = start_profile(meta["slug"], login=True)
                print(f"Connected {st['label']} ({st['ip'] or st['backend']}). Proxy: {st['socks_proxy']}")
            return 0
        if a.cmd == "add-gui":
            return add_gui()
        if a.cmd == "up":
            st = start_profile(a.slug, login=a.login)
            print(f"{st['label']}: {st['backend']} ({st['socks_proxy']})")
            return 0
        if a.cmd == "down":
            stop_profile(a.slug)
            print(f"Stopped {a.slug}.")
            return 0
        if a.cmd == "remove":
            remove_profile(a.slug)
            print(f"Removed {a.slug}.")
            return 0
        if a.cmd == "status":
            meta = require_profile(a.slug)
            return subprocess.call(["tailscale", f"--socket={socket_path(meta['slug'])}", "status"])
        if a.cmd == "daemon":
            meta = require_profile(a.slug)
            cmd = daemon_cmd(meta)
            os.execvp(cmd[0], cmd)
        if a.cmd == "run":
            meta = require_profile(a.slug)
            cmd = [c for c in a.command if c != "--"] if a.command[:1] == ["--"] else a.command
            if not cmd:
                raise ValueError("Give a command to run, e.g. obuntu-tailscale multi run work curl http://host")
            os.execvpe(cmd[0], cmd, proxy_env(meta))
        if a.cmd == "ssh":
            meta = require_profile(a.slug)
            args = a.args[1:] if a.args[:1] == ["--"] else a.args
            if not args:
                raise ValueError("Give a Tailscale SSH target, e.g. obuntu-tailscale multi ssh work server")
            os.execvp("tailscale", ["tailscale", f"--socket={socket_path(meta['slug'])}", "ssh", *args])
    except (RuntimeError, ValueError) as e:
        print(f"obuntu-tailscale multi: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
