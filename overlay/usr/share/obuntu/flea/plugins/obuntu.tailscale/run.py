#!/usr/bin/env python3
"""Obuntu Tailscale file-sharing peers rail-section plugin for Flea (protocolVersion 1)."""
import concurrent.futures
import json
import os
import pathlib
import re
import shutil
import socket
import subprocess
import sys


def send(obj: dict) -> None:
    sys.stdout.write(json.dumps(obj, ensure_ascii=True) + "\n")
    sys.stdout.flush()


def cache_path() -> pathlib.Path:
    base = os.environ.get("XDG_CACHE_HOME") or str(pathlib.Path.home() / ".cache")
    return pathlib.Path(base) / "obuntu/tailscale-places.json"


def port_open(ip: str, port: int, timeout: float = 0.45) -> bool:
    try:
        with socket.create_connection((ip, port), timeout=timeout):
            return True
    except OSError:
        return False


def discover_peers() -> list[dict]:
    ts = shutil.which("tailscale")
    if not ts:
        return []
    try:
        r = subprocess.run([ts, "status", "--json"], capture_output=True, text=True, timeout=4)
    except Exception:
        return []
    if r.returncode != 0 or not r.stdout.strip():
        return []
    try:
        data = json.loads(r.stdout)
    except Exception:
        return []
    if data.get("BackendState") not in (None, "", "Running"):
        return []
    peers = []
    for _, p in (data.get("Peer") or {}).items():
        ips = p.get("TailscaleIPs") or []
        ipv4 = next((ip for ip in ips if "." in ip), ips[0] if ips else "")
        dns = (p.get("DNSName") or "").rstrip(".")
        host = (p.get("HostName") or (dns.split(".")[0] if dns else ipv4)).strip()
        if not host or not (dns or ipv4):
            continue
        peers.append({
            "host": host,
            "target": dns or ipv4,
            "ip": ipv4,
            "os": (p.get("OS") or "").lower(),
            "online": bool(p.get("Online")),
            "ssh": bool(p.get("SSH_HostKeys")),
        })
    return peers


def probe_uri(peer: dict, cached: dict[str, str]) -> str | None:
    if peer["host"] in cached and not peer["online"]:
        return cached[peer["host"]]
    if not peer["online"] or not peer["ip"]:
        return None
    target = peer["target"]
    smb = port_open(peer["ip"], 445)
    ssh = peer["ssh"] or port_open(peer["ip"], 22)
    if peer["os"] == "windows" and smb:
        return f"smb://{target}/"
    if ssh:
        return f"sftp://{target}/"
    if smb:
        return f"smb://{target}/"
    return cached.get(peer["host"])


def safe_id(label: str, used: set[str]) -> str:
    base = re.sub(r"[^a-zA-Z0-9._-]+", "-", label.lower()).strip("-") or "peer"
    cand = base[:240]
    n = 2
    while cand in used:
        cand = f"{base[:230]}-{n}"
        n += 1
    used.add(cand)
    return cand


def build_rows() -> list[dict]:
    try:
        cp = cache_path()
        cached = json.loads(cp.read_text(encoding="utf-8")) if cp.is_file() else {}
        if not isinstance(cached, dict):
            cached = {}
    except Exception:
        cached = {}

    peers = discover_peers()
    if not peers:
        return []

    with concurrent.futures.ThreadPoolExecutor(max_workers=6) as ex:
        uris = list(ex.map(lambda p: probe_uri(p, cached), peers))

    rows = []
    used: set[str] = set()
    items = []
    for peer, uri in zip(peers, uris):
        if not uri or not uri.startswith(("smb://", "sftp://", "dav://", "davs://")):
            continue
        items.append((not peer["online"], peer["host"].lower(), peer, uri))
    items.sort(key=lambda t: (t[0], t[1]))

    for _, _, peer, uri in items[:64]:
        rows.append({
            "id": safe_id(peer["host"], used),
            "label": peer["host"][:256],
            "glyph": "server",
            "state": "on" if peer["online"] else "off",
            "opens": uri,
        })
    return rows


def main() -> int:
    for raw in sys.stdin:
        line = raw.strip()
        if not line:
            continue
        try:
            msg = json.loads(line)
        except Exception:
            continue
        op = msg.get("op")
        if op == "hello":
            send({"op": "ready", "protocolVersion": 1})
        elif op == "section":
            send({"op": "section", "rows": build_rows()})
        elif op == "settings":
            send({"op": "done"})
        elif op == "cancel":
            return 0
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
