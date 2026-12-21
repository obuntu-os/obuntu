"""Reach a self-hosted Obuntu Directory from anywhere through a Cloudflare Tunnel (server side only). Experimental.

Nothing here runs unless an administrator picks it. It sets up `cloudflared` on the DIRECTORY SERVER so
the server makes an outbound connection to Cloudflare and no inbound port is opened to the internet:

  plan                    show exactly what would change
  setup                   token on stdin -> /etc/obuntu/cloudflared/tunnel.env (0600) + obuntu-cloudflared.service
  status / remove

The tunnel itself (its public host names or private-network routes) is configured in Cloudflare's
dashboard ("remotely-managed tunnel"): this tool only runs the connector. Samba AD speaks LDAP,
Kerberos and SMB, not HTTP, so clients reach those through Cloudflare WARP / `cloudflared access`
(private network) or, simpler, Tailscale. See docs/OBUNTU-CLOUD.md.

The tunnel token is a secret: it is read from stdin, kept in a root-only file, never put on a command
line or printed. The cloudflared package comes from Cloudflare's own repository; Obuntu does not add
third-party sources by itself, so install it first (docs/OBUNTU-CLOUD.md says how).
"""
from __future__ import annotations

import os
import pathlib
import re
import shutil
import subprocess

from enterprise import policy as op

ENV_FILE = "/etc/obuntu/cloudflared/tunnel.env"
UNIT = "/etc/systemd/system/obuntu-cloudflared.service"
TOKEN_RE = re.compile(r"^[A-Za-z0-9+/=_-]{40,2048}$")


class TunnelError(Exception):
    pass


class Root:
    def __init__(self, root=None):
        self.root = pathlib.Path(root or os.environ.get("OBUNTU_ENTERPRISE_ROOT") or "/")

    def p(self, path: str) -> pathlib.Path:
        return self.root / path.lstrip("/")

    @property
    def is_real(self) -> bool:
        return str(self.root) == "/"


def unit_text(binary: str) -> str:
    return f"""[Unit]
Description=Cloudflare Tunnel connector for the Obuntu Directory (Experimental)
Documentation=file:///usr/share/doc/obuntu/OBUNTU-CLOUD.md
After=network-online.target
Wants=network-online.target

[Service]
Type=notify
EnvironmentFile={ENV_FILE}
ExecStart={binary} --no-autoupdate tunnel run
Restart=on-failure
RestartSec=5s
DynamicUser=yes
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectControlGroups=yes
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX
MemoryMax=256M

[Install]
WantedBy=multi-user.target
"""


def preflight(root: Root, which=shutil.which) -> list[dict]:
    out = []
    binary = which("cloudflared")
    out.append({"id": "cloudflared", "status": "ok" if binary else "fail",
                "label": "cloudflared is installed", "detail": binary or "install it from Cloudflare's package repository first"})
    out.append({"id": "systemd", "status": "ok" if (not root.is_real or which("systemctl")) else "fail",
                "label": "systemd is available", "detail": ""})
    samba = bool(which("samba")) or root.p("/etc/samba/smb.conf").exists()
    out.append({"id": "directory", "status": "ok" if samba or not root.is_real else "warn",
                "label": "this looks like a directory server (Samba)",
                "detail": "" if samba else "no Samba found here: run this on the Obuntu Directory server, not on a client"})
    return out


def plan_text(root: Root, which=shutil.which) -> str:
    lines = ["Connect this Obuntu Directory server to Cloudflare Tunnel", ""]
    for c in preflight(root, which):
        lines.append(f"[{c['status'].upper():<4}] {c['label']}" + (f": {c['detail']}" if c["detail"] else ""))
    lines += ["", "This will:",
              f"  1. store the tunnel token in {ENV_FILE} (root only)",
              f"  2. create {UNIT} (outbound connection only, sandboxed, no inbound port is opened)",
              "  3. enable and start it", "",
              "It does NOT: change the firewall, expose LDAP/Kerberos/SMB to the internet, install packages,",
              "or touch any client. Create the tunnel and its private-network route in Cloudflare Zero Trust first;",
              "clients then connect with Cloudflare WARP (or use Tailscale instead: see docs/OBUNTU-CLOUD.md)."]
    return "\n".join(lines)


def run(argv: list[str]) -> tuple[int, str]:
    try:
        r = subprocess.run(argv, capture_output=True, text=True, timeout=60)
        return r.returncode, r.stdout + r.stderr
    except (OSError, subprocess.TimeoutExpired) as e:
        return 127, str(e)


def setup(root: Root, token: str, which=shutil.which, runner=None, log=print) -> None:
    runner = runner or (run if root.is_real else (lambda argv: (0, "not run: test root")))
    token = token.strip()
    if not TOKEN_RE.match(token):
        raise TunnelError("that does not look like a Cloudflare tunnel token (a long string from the tunnel's Install page)")
    binary = which("cloudflared")
    if not binary:
        raise TunnelError("cloudflared is not installed: install it first (see docs/OBUNTU-CLOUD.md)")
    if root.is_real and os.geteuid() != 0:
        raise TunnelError("needs root (pkexec)")
    env = root.p(ENV_FILE)
    env.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    fd = os.open(env, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as fh:
        fh.write(f"TUNNEL_TOKEN={token}\n")
    os.chmod(env, 0o600)
    op.atomic_write(root.p(UNIT), unit_text(binary), 0o644)
    for argv in (["systemctl", "daemon-reload"], ["systemctl", "enable", "--now", "obuntu-cloudflared.service"]):
        log("run: " + " ".join(argv))
        rc, out = runner(argv)
        if rc:
            raise TunnelError(f"{' '.join(argv)} failed: {out.strip()[-200:]}")
    log("The tunnel connector is running. Finish the routes in Cloudflare Zero Trust.")


def status(root: Root, runner=None) -> dict:
    runner = runner or (run if root.is_real else (lambda argv: (0, "inactive")))
    rc, out = runner(["systemctl", "is-active", "obuntu-cloudflared.service"])
    return {"configured": root.p(UNIT).exists(), "token_file": root.p(ENV_FILE).exists(), "active": out.strip() == "active"}


def remove(root: Root, runner=None, log=print) -> None:
    runner = runner or (run if root.is_real else (lambda argv: (0, "not run: test root")))
    for argv in (["systemctl", "disable", "--now", "obuntu-cloudflared.service"],):
        log("run: " + " ".join(argv))
        runner(argv)
    for f in (UNIT, ENV_FILE):
        root.p(f).unlink(missing_ok=True)
    runner(["systemctl", "daemon-reload"])
    log("Removed the tunnel connector and its token. Delete the tunnel in Cloudflare Zero Trust as well.")
