#!/usr/bin/env bash
# Obuntu: hand every network interface to NetworkManager, and only NetworkManager.
#
# Ubuntu Server (the base Obuntu installs on) ships systemd-networkd, and the
# installer / cloud-init write their own netplan file (50-cloud-init.yaml or
# 00-installer-config*.yaml). When that file says "renderer: networkd", or
# cloud-init rewrites it at boot, Wi-Fi is set up by networkd + a netplan
# wpa_supplicant unit first and NetworkManager only gets it later (or never).
# The result is Wi-Fi that takes ages to appear after login, or a bar stuck on
# "Offline" until NetworkManager wins the race.
#
# Usage: network-handover.sh [--apply]
#   (no flag)  write config only: safe inside the installer chroot
#   --apply    also apply it to the running system (repair / customize)
set -u

APPLY=0
[[ "${1:-}" == "--apply" ]] && APPLY=1
NETPLAN_DIR="${NETPLAN_DIR:-/etc/netplan}"

mkdir -p "$NETPLAN_DIR"
cat > "$NETPLAN_DIR/01-network-manager-all.yaml" <<'EOF'
network:
  version: 2
  renderer: NetworkManager
EOF
chmod 0600 "$NETPLAN_DIR/01-network-manager-all.yaml"

# Installer files sort after 01-*, so a "renderer: networkd" in them wins.
# Keep their Wi-Fi/ethernet definitions (netplan turns them into NM
# connections) but point them at NetworkManager.
for f in "$NETPLAN_DIR"/*.yaml "$NETPLAN_DIR"/*.yml; do
  [[ -f "$f" ]] || continue
  [[ "$f" == */01-network-manager-all.yaml ]] && continue
  if grep -qE '^[[:space:]]*renderer:[[:space:]]*networkd[[:space:]]*$' "$f"; then
    [[ -e "$f.obuntu-orig" ]] || cp -a "$f" "$f.obuntu-orig"
    chmod 0600 "$f.obuntu-orig"
    sed -i -E 's/^([[:space:]]*renderer:[[:space:]]*)networkd[[:space:]]*$/\1NetworkManager/' "$f"
    echo "[obuntu] netplan: $f now uses NetworkManager (original kept as $(basename "$f").obuntu-orig)"
  fi
  chmod 0600 "$f"
done

# Stop cloud-init regenerating 50-cloud-init.yaml with networkd on every boot.
if [[ -d /etc/cloud ]]; then
  mkdir -p /etc/cloud/cloud.cfg.d
  echo 'network: {config: disabled}' > /etc/cloud/cloud.cfg.d/99-obuntu-disable-network-config.cfg
fi

command -v netplan >/dev/null 2>&1 && netplan generate 2>/dev/null || true

if command -v systemctl >/dev/null 2>&1; then
  # networkd and its boot-time "wait for network" step (up to 2 minutes) are
  # not needed once NetworkManager owns every interface.
  systemctl disable systemd-networkd.service systemd-networkd.socket \
    systemd-networkd-wait-online.service 2>/dev/null || true
  systemctl mask systemd-networkd-wait-online.service 2>/dev/null || true
  systemctl enable NetworkManager.service 2>/dev/null || true

  if [[ "$APPLY" -eq 1 && -d /run/systemd/system ]]; then
    systemctl stop 'netplan-wpa-*.service' 2>/dev/null || true
    systemctl stop systemd-networkd.socket systemd-networkd.service 2>/dev/null || true
    command -v netplan >/dev/null 2>&1 && netplan apply 2>/dev/null || true
    systemctl restart NetworkManager.service 2>/dev/null || true
    command -v rfkill >/dev/null 2>&1 && rfkill unblock wifi 2>/dev/null || true
    command -v nmcli >/dev/null 2>&1 && { nmcli radio wifi on 2>/dev/null; nmcli device wifi rescan 2>/dev/null; } || true
  fi
fi
exit 0
