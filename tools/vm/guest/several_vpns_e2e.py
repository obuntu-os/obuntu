#!/usr/bin/env python3
"""Several VPNs at once, inside a throwaway Obuntu VM clone: real NetworkManager and WireGuard, real routes and name lookup rules.
No VPN server is needed: a WireGuard interface comes up, with its routes, before anyone answers.

  python3 several_vpns_e2e.py        exit 0 when every check passes. Pictures: /tmp/ncp/vpn-*.png
"""
from __future__ import annotations

import json
import os
import pathlib
import subprocess
import sys
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from obuntu_capture import Session  # noqa: E402

S = Session()
os.environ.update({k: v for k, v in S.env.items() if isinstance(v, str)})
bad = 0


def check(name: str, ok: object, detail: object = "") -> None:
    global bad
    bad += not ok
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f"  [{str(detail)[:400]}]"), flush=True)


def sh(cmd: str) -> str:
    return subprocess.run(["sh", "-c", cmd], capture_output=True, text=True, timeout=40).stdout.strip()


def vpn(*args: str, **answer: str) -> dict:
    r = subprocess.run(["obuntu-vpn", *args, "--panel"], input=json.dumps(answer) + "\n", capture_output=True, text=True, timeout=60)
    return json.loads((r.stdout.strip().splitlines() or ["{}"])[-1])


def dev(name: str) -> str:
    return sh(f"nmcli -g connection.interface-name connection show '{name}'")


def picture(name: str) -> None:
    sh("mkdir -p /tmp/ncp")
    time.sleep(2.5)
    sh(f"grim /tmp/ncp/vpn-{name}.png")


def make(name: str, address: str, allowed: str, dns: str = "") -> None:
    key, pub = sh("wg genkey"), sh("wg genkey | wg pubkey")
    f = pathlib.Path(f"/tmp/{name}.conf")
    f.write_text(f"[Interface]\nPrivateKey = {key}\nAddress = {address}\n" + (f"DNS = {dns}\n" if dns else "")
                 + f"[Peer]\nPublicKey = {pub}\nEndpoint = 192.0.2.1:51820\nAllowedIPs = {allowed}\n")
    r = vpn("import", str(f), "--name", name)
    check(f"added {name}", r.get("ok"), r)


def way(ip: str) -> str:
    return sh(f"ip route get {ip} | head -1")


def main() -> int:
    if not sh("command -v wg"):
        sh("sudo apt-get install -y wireguard-tools")
    # This runs over SSH, which is not the desktop session NetworkManager trusts: allow it here, in the throwaway clone only
    sh("""echo 'polkit.addRule(function(a, s) { if (a.id.indexOf("org.freedesktop.NetworkManager.") == 0) return "yes"; });' | sudo tee /etc/polkit-1/rules.d/00-vm-test.rules >/dev/null; sleep 1""")
    for n in ("Office", "Lab", "Privacy", "Clash"):
        sh(f"nmcli connection delete '{n}'")
    make("Office", "10.50.0.2/24", "10.1.0.0/16, 10.50.0.0/24", "10.1.0.53")
    make("Lab", "10.60.0.2/24", "0.0.0.0/0, 10.2.0.0/16", "10.2.0.53")
    make("Privacy", "10.70.0.2/32", "0.0.0.0/0")
    make("Clash", "10.80.0.2/32", "10.1.2.0/24")
    r = vpn("edit", "Office", "--domains", "corp.example")
    check("company names saved", r.get("ok"), r)
    vpn("edit", "Lab", "--traffic", "own", "--domains", "lab.internal")
    for n in ("Office", "Lab"):
        r = vpn("connect", n)
        check(f"{n} connects without a question", r.get("ok"), r)
    o, la = dev("Office"), dev("Lab")
    check("each network goes to its own VPN", o in way("10.1.5.5") and la in way("10.2.5.5"), way("10.1.5.5") + way("10.2.5.5"))
    check("the internet stays outside both", o not in way("1.1.1.1") and la not in way("1.1.1.1"), way("1.1.1.1"))
    dom = sh("resolvectl domain")
    check("company names are looked up in their own VPN", "~corp.example" in sh(f"resolvectl domain {o}") and "~lab.internal" in sh(f"resolvectl domain {la}"), dom)
    check("other names are not", "default-route: no" in sh(f"resolvectl default-route {o}").replace("): no", ") default-route: no") or sh(f"resolvectl default-route {o}").endswith("no"), sh(f"resolvectl default-route {o}"))
    r = vpn("connect", "Clash")
    check("the same addresses are asked about", r.get("code") == "confirm" and "10.1.2.0/24" in r.get("text", ""), r)
    r = vpn("connect", "Privacy")
    check("a VPN for everything joins two that are not", r.get("ok"), r)
    check("the internet goes through it", dev("Privacy") in way("1.1.1.1"), way("1.1.1.1"))
    check("company addresses still go to the office", o in way("10.1.5.5"), way("10.1.5.5"))
    r = vpn("edit", "Privacy", "--traffic", "own")
    vpn("disconnect", "Privacy")
    vpn("connect", "Privacy")
    check("switched to its own network only, it takes nothing else", dev("Privacy") not in way("1.1.1.1"), way("1.1.1.1"))
    vpn("disconnect", "Privacy")
    vpn("edit", "Privacy", "--traffic", "all")
    vpn("connect", "Privacy")
    vpn("disconnect", "Lab")
    vpn("edit", "Lab", "--traffic", "all")
    sh("qs -p /usr/share/obuntu/quickshell/shell.qml ipc call panel network vpn")
    r = vpn("connect", "Lab")
    check("two for everything: asked, with two ways out", [c["id"].split(":")[0] for c in r.get("choices", [])] == ["own", "switch"], r)
    r = vpn("connect", "Lab", choice="own")
    check("connected for its own network", r.get("ok") and la in way("10.2.5.5") and dev("Privacy") in way("1.1.1.1"), r)
    r = vpn("connect", "Clash", choice="both")
    check("connected anyway", r.get("ok"), r)
    notes = {v["name"]: v["note"] for v in json.loads(sh("obuntu-vpn panel"))["vpns"]}
    check("both rows say so", notes["Office"] and notes["Clash"], notes)
    picture("list")
    print("all good" if not bad else f"{bad} failed")
    return int(bool(bad))


if __name__ == "__main__":
    sys.exit(main())
