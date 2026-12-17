#!/usr/bin/env bash
# Offline boundary tests for obuntu-hardware-tune memory-profile and obuntu-power zram safety.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT

MEMINFO="$T/meminfo"
ZRAM_DIR="$T/etc/systemd/zram-generator.conf.d"
SYSCTL_DIR="$T/etc/sysctl.d"
SYSTEMD_DIR="$T/etc/systemd"

run_profile() {
  OBUNTU_MEMINFO="$MEMINFO" \
  OBUNTU_ZRAM_DIR="$ZRAM_DIR" \
  OBUNTU_SYSCTL_DIR="$SYSCTL_DIR" \
  OBUNTU_SYSTEMD_DIR="$SYSTEMD_DIR" \
    bash "$ROOT/overlay/usr/local/bin/obuntu-hardware-tune" memory-profile
}

floors=(
  "$SYSTEMD_DIR/system/user.slice.d/95-obuntu-low-memory.conf"
  "$SYSTEMD_DIR/system/user-.slice.d/95-obuntu-low-memory.conf"
  "$SYSTEMD_DIR/system/user@.service.d/95-obuntu-low-memory.conf"
  "$SYSTEMD_DIR/user/session.slice.d/95-obuntu-low-memory.conf"
)

# 8 GiB machine: gets both full-RAM zstd zram + swappiness=100 AND 12.5% memory floors
printf 'MemTotal:        8000000 kB\n' > "$MEMINFO"
run_profile
grep -Fqx 'zram-size = ram' "$ZRAM_DIR/95-obuntu-memory.conf"
grep -Fqx 'compression-algorithm = zstd' "$ZRAM_DIR/95-obuntu-memory.conf"
grep -Fqx 'vm.swappiness = 100' "$SYSCTL_DIR/99-obuntu-memory-ram.conf"
grep -Fqx '[Slice]' "${floors[0]}"
grep -Fqx '[Slice]' "${floors[1]}"
grep -Fqx '[Service]' "${floors[2]}"
grep -Fqx '[Slice]' "${floors[3]}"
grep -Fqx 'MemoryMin=12.5%' "${floors[0]}"

# 16 GiB machine: keeps compressed-swap profile, drops <=8 GiB memory floors
printf 'MemTotal:       16000000 kB\n' > "$MEMINFO"
run_profile
[[ -f "$ZRAM_DIR/95-obuntu-memory.conf" && -f "$SYSCTL_DIR/99-obuntu-memory-ram.conf" ]]
for f in "${floors[@]}"; do [[ ! -e "$f" ]]; done

# Exact boundaries: 9 GiB (9437184 KiB) and 17 GiB (17825792 KiB)
printf 'MemTotal:        9437184 kB\n' > "$MEMINFO"
run_profile
[[ -f "${floors[0]}" && -f "$ZRAM_DIR/95-obuntu-memory.conf" ]]

printf 'MemTotal:        9437185 kB\n' > "$MEMINFO"
run_profile
[[ ! -e "${floors[0]}" && -f "$ZRAM_DIR/95-obuntu-memory.conf" ]]

printf 'MemTotal:       17825792 kB\n' > "$MEMINFO"
run_profile
[[ ! -e "${floors[0]}" && -f "$ZRAM_DIR/95-obuntu-memory.conf" ]]

printf 'MemTotal:       17825793 kB\n' > "$MEMINFO"
run_profile
[[ ! -e "${floors[0]}" && ! -e "$ZRAM_DIR/95-obuntu-memory.conf" && ! -e "$SYSCTL_DIR/99-obuntu-memory-ram.conf" ]]

# 32 GiB workstation: removes stale overrides
printf 'MemTotal:       32000000 kB\n' > "$MEMINFO"
run_profile
[[ ! -e "$ZRAM_DIR/95-obuntu-memory.conf" && ! -e "$SYSCTL_DIR/99-obuntu-memory-ram.conf" ]]
for f in "${floors[@]}"; do [[ ! -e "$f" ]]; done

# obuntu-power must never live-restart systemd-zram-setup@zram0.service (udev race)
if grep -q 'systemctl restart systemd-zram-setup@zram0' "$ROOT/overlay/usr/local/bin/obuntu-power"; then
  echo "FAIL: obuntu-power must not live-restart zram0" >&2
  exit 1
fi
bash -n "$ROOT/overlay/usr/local/bin/obuntu-hardware-tune"
bash -n "$ROOT/overlay/usr/local/bin/obuntu-power"

echo "ok - memory-profile and zram safety tests passed"
