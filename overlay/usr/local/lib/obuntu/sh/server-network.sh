#!/usr/bin/env bash
# Obuntu without a desktop: keep the network the installer set up, on systemd-networkd.
#
# The desktop hands every interface to NetworkManager (network-handover.sh). This edition has no
# NetworkManager, and removing cloud-init would also remove the network settings Ubuntu's installer
# leaves in its folder, so the machine could start with no network at all. Run this BEFORE cloud-init
# is purged: it moves those settings (Wi-Fi included) into netplan, or falls back to DHCP on any cable.
set -euo pipefail

NETPLAN_DIR="${NETPLAN_DIR:-/etc/netplan}"
CLOUD_DIR="${CLOUD_DIR:-/etc/cloud/cloud.cfg.d}"
mkdir -p "$NETPLAN_DIR"

python3 - "$NETPLAN_DIR" "$CLOUD_DIR" <<'PY'
import glob, os, sys, yaml

netplan, cloud = sys.argv[1:3]


def load(path):
    try:
        with open(path) as fp:
            return yaml.safe_load(fp) or {}
    except (OSError, yaml.YAMLError) as err:
        print(f"[obuntu] skipping {path}: {err}", file=sys.stderr)
        return {}


def usable(net):
    return isinstance(net, dict) and any(net.get(k) for k in ("ethernets", "wifis", "bonds", "bridges", "vlans"))


def write(name, net):
    path = os.path.join(netplan, name)
    with open(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "w") as fp:  # may hold a Wi-Fi password
        yaml.safe_dump({"network": net}, fp, sort_keys=False)
    os.chmod(path, 0o600)
    print(f"[obuntu] network settings: {path}")


present = [p for p in glob.glob(os.path.join(netplan, "*.y*ml")) if usable(load(p).get("network"))]
if present:
    for p in present:
        os.chmod(p, 0o600)
    print("[obuntu] keeping the installer's network settings: " + ", ".join(present))
else:
    for p in sorted(glob.glob(os.path.join(cloud, "*.cfg"))):
        net = load(p).get("network")
        if usable(net):
            net["renderer"] = "networkd"
            write("50-obuntu.yaml", net)
            break
    else:
        write("50-obuntu.yaml", {"version": 2, "renderer": "networkd", "ethernets": {
            "wired": {"match": {"name": "e*"}, "dhcp4": True, "dhcp6": True, "optional": True}}})
PY

# cloud-init must not write its own network file again.
if [[ -d "$CLOUD_DIR" ]]; then
  echo 'network: {config: disabled}' > "$CLOUD_DIR/99-obuntu-disable-network-config.cfg"
fi
if command -v systemctl >/dev/null 2>&1; then
  systemctl enable systemd-networkd.service systemd-resolved.service >/dev/null 2>&1 || true
fi
exit 0
