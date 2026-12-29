#!/usr/bin/env bash
# Offline boundary tests for obuntu-hardware-tune memory-profile, zram safety,
# SSD/I/O, desktop responsiveness, CE+ kernel security sysctls, and systemd drop-ins.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT

MEMINFO="$T/meminfo"
ZRAM_DIR="$T/etc/systemd/zram-generator.conf.d"
SYSCTL_DIR="$T/etc/sysctl.d"
SYSTEMD_DIR="$T/etc/systemd"
USER_RUNTIME_DIR="$T/run/systemd/user"

run_profile() {
  OBUNTU_MEMINFO="$MEMINFO" \
  OBUNTU_ZRAM_DIR="$ZRAM_DIR" \
  OBUNTU_SYSCTL_DIR="$SYSCTL_DIR" \
  OBUNTU_SYSTEMD_DIR="$SYSTEMD_DIR" \
  OBUNTU_USER_RUNTIME_DIR="$USER_RUNTIME_DIR" \
    bash "$ROOT/overlay/usr/local/bin/obuntu-hardware-tune" memory-profile
}

floors=(
  "$SYSTEMD_DIR/system/user.slice.d/95-obuntu-low-memory.conf"
  "$SYSTEMD_DIR/system/user-.slice.d/95-obuntu-low-memory.conf"
  "$SYSTEMD_DIR/system/user@.service.d/95-obuntu-low-memory.conf"
  "$SYSTEMD_DIR/user/session.slice.d/95-obuntu-low-memory.conf"
)
HIGH_MEM_APP_CONF="$USER_RUNTIME_DIR/app.slice.d/10-obuntu-high-memory.conf"
HIGH_MEM_CONF="$USER_RUNTIME_DIR/app-graphical.slice.d/10-obuntu-high-memory.conf"
WATERMARK_CONF="$SYSCTL_DIR/99-obuntu-watermark.conf"

assert_no_high_mem() {
  [[ ! -e "$HIGH_MEM_APP_CONF" && ! -e "$HIGH_MEM_CONF" ]]
}

assert_high_mem() {
  local want_high="$1" want_max="$2" f
  for f in "$HIGH_MEM_APP_CONF" "$HIGH_MEM_CONF"; do
    grep -Fqx '[Slice]' "$f"
    grep -Fqx "MemoryHigh=${want_high}" "$f"
    grep -Fqx "MemoryMax=${want_max}" "$f"
    grep -Fqx 'MemorySwapMax=16384M' "$f"
  done
}

# 1) 8 GiB machine: gets full-RAM zstd zram + discard=pages + swappiness=100 AND 12.5% memory floors
printf 'MemTotal:        8000000 kB\n' > "$MEMINFO"
run_profile
grep -Fqx 'zram-size = ram' "$ZRAM_DIR/95-obuntu-memory.conf"
grep -Fqx 'compression-algorithm = zstd' "$ZRAM_DIR/95-obuntu-memory.conf"
grep -Fqx 'options = discard=pages' "$ZRAM_DIR/95-obuntu-memory.conf"
grep -Fqx 'vm.swappiness = 100' "$SYSCTL_DIR/99-obuntu-memory-ram.conf"
[[ ! -e "$WATERMARK_CONF" ]]
assert_no_high_mem
grep -Fqx '[Slice]' "${floors[0]}"
grep -Fqx '[Slice]' "${floors[1]}"
grep -Fqx '[Service]' "${floors[2]}"
grep -Fqx '[Slice]' "${floors[3]}"
grep -Fqx 'MemoryMin=12.5%' "${floors[0]}"

# 2) 16 GiB machine: keeps full-RAM zstd + swappiness=100, drops <=8 GiB memory floors
printf 'MemTotal:       16000000 kB\n' > "$MEMINFO"
run_profile
grep -Fqx 'zram-size = ram' "$ZRAM_DIR/95-obuntu-memory.conf"
grep -Fqx 'compression-algorithm = zstd' "$ZRAM_DIR/95-obuntu-memory.conf"
grep -Fqx 'options = discard=pages' "$ZRAM_DIR/95-obuntu-memory.conf"
grep -Fqx 'vm.swappiness = 100' "$SYSCTL_DIR/99-obuntu-memory-ram.conf"
[[ ! -e "$WATERMARK_CONF" ]]
assert_no_high_mem
for f in "${floors[@]}"; do [[ ! -e "$f" ]]; done

# 3) Exact low/zram boundaries: 9 GiB (9437184 KiB) and 17 GiB (17825792 KiB)
printf 'MemTotal:        9437184 kB\n' > "$MEMINFO"
run_profile
[[ -f "${floors[0]}" && -f "$ZRAM_DIR/95-obuntu-memory.conf" ]]

printf 'MemTotal:        9437185 kB\n' > "$MEMINFO"
run_profile
[[ ! -e "${floors[0]}" && -f "$ZRAM_DIR/95-obuntu-memory.conf" ]]

printf 'MemTotal:       17825792 kB\n' > "$MEMINFO"
run_profile
[[ ! -e "${floors[0]}" && -f "$ZRAM_DIR/95-obuntu-memory.conf" && ! -e "$WATERMARK_CONF" ]]

printf 'MemTotal:       17825793 kB\n' > "$MEMINFO"
run_profile
[[ ! -e "${floors[0]}" && ! -e "$ZRAM_DIR/95-obuntu-memory.conf" && ! -e "$SYSCTL_DIR/99-obuntu-memory-ram.conf" ]]
grep -Fqx 'vm.watermark_scale_factor = 50' "$WATERMARK_CONF"
assert_no_high_mem

# 4) 32 GiB workstation: removes <=16 GiB overrides, sets watermark_scale_factor=50, no high-memory cap
printf 'MemTotal:       32000000 kB\n' > "$MEMINFO"
run_profile
[[ ! -e "$ZRAM_DIR/95-obuntu-memory.conf" && ! -e "$SYSCTL_DIR/99-obuntu-memory-ram.conf" ]]
for f in "${floors[@]}"; do [[ ! -e "$f" ]]; done
grep -Fqx 'vm.watermark_scale_factor = 50' "$WATERMARK_CONF"
assert_no_high_mem

# 5) 56 GiB high-memory boundary (58720256 KiB): activates app.slice + app-graphical.slice caps + watermark=25
printf 'MemTotal:       58720255 kB\n' > "$MEMINFO"
run_profile
grep -Fqx 'vm.watermark_scale_factor = 25' "$WATERMARK_CONF"
assert_no_high_mem

printf 'MemTotal:       58720256 kB\n' > "$MEMINFO"
run_profile
grep -Fqx 'vm.watermark_scale_factor = 25' "$WATERMARK_CONF"
assert_high_mem 53248M 55296M

# 6) 64 GiB workstation: watermark_scale_factor=25 + app.slice & app-graphical.slice MemoryHigh/MemoryMax/MemorySwapMax
printf 'MemTotal:       67108864 kB\n' > "$MEMINFO"
run_profile
grep -Fqx 'vm.watermark_scale_factor = 25' "$WATERMARK_CONF"
assert_high_mem 61440M 63488M

# 7) 128 GiB & 188 GiB workstations: watermark_scale_factor=10 + scaled MemoryHigh/MemoryMax on both app slices
printf 'MemTotal:      134217728 kB\n' > "$MEMINFO"
run_profile
grep -Fqx 'vm.watermark_scale_factor = 10' "$WATERMARK_CONF"
assert_high_mem 126976M 129024M

printf 'MemTotal:      197132288 kB\n' > "$MEMINFO"
run_profile
grep -Fqx 'vm.watermark_scale_factor = 10' "$WATERMARK_CONF"
assert_high_mem 188416M 190464M

# Verify downgrading back to 32 GiB and 16 GiB cleans up both app.slice and app-graphical.slice drop-ins
printf 'MemTotal:       32000000 kB\n' > "$MEMINFO"
run_profile
grep -Fqx 'vm.watermark_scale_factor = 50' "$WATERMARK_CONF"
assert_no_high_mem

printf 'MemTotal:       67108864 kB\n' > "$MEMINFO"
run_profile
assert_high_mem 61440M 63488M

printf 'MemTotal:       16000000 kB\n' > "$MEMINFO"
run_profile
[[ ! -e "$WATERMARK_CONF" ]]
assert_no_high_mem

# 8) ZRAM safety & base config checks
if grep -q 'systemctl restart systemd-zram-setup@zram0' "$ROOT/overlay/usr/local/bin/obuntu-power"; then
  echo "FAIL: obuntu-power must not live-restart zram0" >&2
  exit 1
fi
grep -Fqx 'options = discard=pages' "$ROOT/overlay/etc/systemd/zram-generator.conf"
grep -Fqx 'w! /sys/module/zswap/parameters/enabled - - - - N' "$ROOT/overlay/etc/tmpfiles.d/obuntu-zswap.conf"
grep -Fqx 'ntsync' "$ROOT/overlay/etc/modules-load.d/obuntu-ntsync.conf"

# 9) SSD / udev rule checks + udevadm verify when available
UDEV_RULE="$ROOT/overlay/etc/udev/rules.d/60-obuntu-nvme.rules"
grep -Fq 'KERNEL=="sd*|mmcblk*|vd*", ATTR{queue/rotational}=="0", ATTR{queue/scheduler}="kyber"' "$UDEV_RULE"
grep -Fq 'ACTION=="add|change", SUBSYSTEM=="nvme", KERNEL=="nvme[0-9]*", TEST=="power/pm_qos_latency_tolerance_us", ATTR{power/pm_qos_latency_tolerance_us}=="100000", ATTR{power/pm_qos_latency_tolerance_us}="15000"' "$UDEV_RULE"
if command -v udevadm >/dev/null 2>&1; then
  udevadm verify "$UDEV_RULE" >/dev/null
fi

# 10) Sysctl drop-in assertions: memory, desktop/network, and CE+ kernel security
MEM_SYSCTL="$ROOT/overlay/etc/sysctl.d/98-obuntu-memory.conf"
for line in \
  'vm.swappiness = 60' \
  'vm.page-cluster = 0' \
  'vm.vfs_cache_pressure = 50' \
  'vm.watermark_boost_factor = 0' \
  'vm.watermark_scale_factor = 125' \
  'vm.dirty_background_bytes = 67108864' \
  'vm.dirty_bytes = 268435456' \
  'vm.dirty_writeback_centisecs = 1500' \
  'vm.stat_interval = 10'; do
  grep -Fqx -- "$line" "$MEM_SYSCTL"
done
if grep -qE '^vm\.dirty(_background)?_ratio' "$MEM_SYSCTL"; then
  echo "FAIL: 98-obuntu-memory.conf must use fixed dirty byte caps, not ratios" >&2
  exit 1
fi

DESK_SYSCTL="$ROOT/overlay/etc/sysctl.d/98-obuntu-desktop.conf"
for line in \
  'fs.inotify.max_user_watches = 524288' \
  'fs.inotify.max_user_instances = 1024' \
  '-kernel.nmi_watchdog = 0' \
  '-kernel.split_lock_mitigate = 0' \
  'net.core.default_qdisc = fq' \
  'net.ipv4.tcp_congestion_control = bbr' \
  'net.ipv4.tcp_mtu_probing = 1' \
  'net.ipv4.tcp_slow_start_after_idle = 0' \
  'net.ipv4.tcp_notsent_lowat = 131072' \
  'net.core.rmem_max = 16777216' \
  'net.core.wmem_max = 16777216' \
  'net.ipv4.tcp_wmem = 4096 16384 16777216' \
  'net.ipv4.conf.all.arp_ignore = 1' \
  'net.ipv4.conf.default.arp_ignore = 1' \
  'net.ipv4.conf.all.arp_announce = 2' \
  'net.ipv4.conf.default.arp_announce = 2'; do
  grep -Fqx -- "$line" "$DESK_SYSCTL"
done

CEPLUS_SYSCTL="$ROOT/overlay/etc/sysctl.d/99-obuntu-ceplus.conf"
for line in \
  'kernel.kptr_restrict = 2' \
  'kernel.dmesg_restrict = 1' \
  'kernel.yama.ptrace_scope = 1' \
  'kernel.unprivileged_bpf_disabled = 1' \
  'net.core.bpf_jit_harden = 2' \
  'kernel.perf_event_paranoid = 3' \
  'kernel.kexec_load_disabled = 1' \
  'kernel.sysrq = 0' \
  '-dev.tty.ldisc_autoload = 0' \
  'net.ipv4.tcp_rfc1337 = 1' \
  '-vm.mmap_rnd_bits = 32' \
  '-vm.mmap_rnd_compat_bits = 16'; do
  grep -Fqx -- "$line" "$CEPLUS_SYSCTL"
done

# 11) Static systemd drop-ins & shutdown timeouts
grep -Fqx 'DefaultTimeoutStopSec=25s' "$ROOT/overlay/etc/systemd/system.conf.d/90-obuntu-shutdown.conf"
grep -Fqx 'TimeoutStopSec=5s' "$ROOT/overlay/etc/systemd/system/user@.service.d/90-obuntu-shutdown.conf"
grep -Fqx 'MemoryMin=1G' "$ROOT/overlay/etc/systemd/system/user.slice.d/10-obuntu-memory.conf"
grep -Fqx 'MemoryMin=1G' "$ROOT/overlay/etc/systemd/system/user-.slice.d/10-obuntu-memory.conf"
grep -Fqx 'MemoryMin=1G' "$ROOT/overlay/etc/systemd/system/user@.service.d/20-obuntu-memory.conf"
grep -Fqx 'MemoryMin=1G' "$ROOT/overlay/etc/systemd/user/session.slice.d/10-obuntu-memory.conf"
grep -Fqx 'MemorySwapMax=0' "$ROOT/overlay/etc/systemd/user/session.slice.d/10-obuntu-memory.conf"
grep -Fqx 'ManagedOOMMemoryPressure=kill' "$ROOT/overlay/etc/systemd/user/app.slice.d/10-obuntu-oomd.conf"

# 12) FUSE system-sleep hook: executable, valid bash, and mock pre-unmount works cleanly
FUSE_HOOK="$ROOT/overlay/usr/lib/systemd/system-sleep/obuntu-unmount-fuse"
[[ -x "$FUSE_HOOK" ]]
bash -n "$FUSE_HOOK"
bash -n "$ROOT/overlay/usr/local/bin/obuntu-hardware-tune"
bash -n "$ROOT/overlay/usr/local/bin/obuntu-power"

MOCK_BIN="$T/mock-bin"
mkdir -p "$MOCK_BIN"
cat > "$MOCK_BIN/findmnt" <<'EOF'
#!/usr/bin/env bash
printf '/run/user/1000/gvfs\n'
EOF
cat > "$MOCK_BIN/fusermount3" <<EOF
#!/usr/bin/env bash
printf '%s\n' "\$*" >> "$T/fusermount.log"
EOF
chmod +x "$MOCK_BIN/findmnt" "$MOCK_BIN/fusermount3"
PATH="$MOCK_BIN:$PATH" bash "$FUSE_HOOK" pre suspend
grep -Fqx -- '-uz /run/user/1000/gvfs' "$T/fusermount.log"

# 13) Verify systemd unit drop-ins via systemd-analyze verify when available
if command -v systemd-analyze >/dev/null 2>&1; then
  printf 'MemTotal:       67108864 kB\n' > "$MEMINFO"
  run_profile

  VER_DIR="$T/verify-units"
  mkdir -p "$VER_DIR/sys" "$VER_DIR/usr"
  cp -r "$ROOT/overlay/etc/systemd/system/user.slice.d" "$VER_DIR/sys/"
  cp -r "$ROOT/overlay/etc/systemd/system/user-.slice.d" "$VER_DIR/sys/"
  cp -r "$ROOT/overlay/etc/systemd/system/user@.service.d" "$VER_DIR/sys/"
  printf '[Unit]\nDescription=User Slice\n[Slice]\n' > "$VER_DIR/sys/user.slice"
  printf '[Unit]\nDescription=User 1000 Slice\n[Slice]\n' > "$VER_DIR/sys/user-1000.slice"
  printf '[Unit]\nDescription=User Manager\n[Service]\nExecStart=/usr/bin/true\n' > "$VER_DIR/sys/user@1000.service"

  sys_out="$(systemd-analyze verify --man=no "$VER_DIR/sys/user.slice" "$VER_DIR/sys/user-1000.slice" "$VER_DIR/sys/user@1000.service" 2>&1)"
  if printf '%s\n' "$sys_out" | grep -Fq "$VER_DIR"; then
    echo "FAIL: systemd-analyze reported errors in system drop-ins:" >&2
    printf '%s\n' "$sys_out" | grep -F "$VER_DIR" >&2
    exit 1
  fi

  cp -r "$ROOT/overlay/etc/systemd/user/session.slice.d" "$VER_DIR/usr/"
  cp -r "$ROOT/overlay/etc/systemd/user/app.slice.d" "$VER_DIR/usr/"
  cp "$USER_RUNTIME_DIR/app.slice.d/10-obuntu-high-memory.conf" "$VER_DIR/usr/app.slice.d/"
  cp -r "$USER_RUNTIME_DIR/app-graphical.slice.d" "$VER_DIR/usr/"
  printf '[Unit]\nDescription=Session Slice\n[Slice]\n' > "$VER_DIR/usr/session.slice"
  printf '[Unit]\nDescription=App Slice\n[Slice]\n' > "$VER_DIR/usr/app.slice"
  printf '[Unit]\nDescription=Graphical App Slice\n[Slice]\n' > "$VER_DIR/usr/app-graphical.slice"

  usr_out="$(systemd-analyze --user verify --man=no "$VER_DIR/usr/session.slice" "$VER_DIR/usr/app.slice" "$VER_DIR/usr/app-graphical.slice" 2>&1)"
  if printf '%s\n' "$usr_out" | grep -Fq "$VER_DIR"; then
    echo "FAIL: systemd-analyze reported errors in user drop-ins:" >&2
    printf '%s\n' "$usr_out" | grep -F "$VER_DIR" >&2
    exit 1
  fi
fi

echo "ok - memory-profile, SSD/I/O, desktop, CE+ security, and systemd drop-in tests passed"
