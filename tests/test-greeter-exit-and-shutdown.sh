#!/usr/bin/env bash
# Offline verification for:
#   1. obuntu-greeter cleanly terminates its temporary Hyprland compositor via PID-file
#      SIGKILL after quickshell finishes (avoiding upstream libaquamarine9 __cxa_finalize SIGSEGV).
#   2. 90-obuntu-shutdown.conf gives upower/tailscaled --cleanup 25s headroom.
#   3. xdg-desktop-portal-gtk.service.d/obuntu.conf treats Wayland Broken-pipe exit 1 cleanly.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT

# 1. Verify greeter config/wrapper syntax & fake Hyprland PID-file termination
bash -n "$ROOT/overlay/usr/local/bin/obuntu-greeter"
grep -Fq 'echo $$ > "$1"; shift; exec "$@"' "$ROOT/overlay/usr/local/bin/obuntu-greeter"
grep -Fq 'read -r hp < ${WORK}/hypr.pid' "$ROOT/overlay/usr/local/bin/obuntu-greeter"

# Exercise the exact wrapper + exec-once kill path with a fake compositor process
mkdir -p "$T/work"
cat > "$T/fake-hyprland.sh" <<'EOF'
#!/usr/bin/env bash
# Simulate Hyprland spawning exec-once (quickshell finishes -> kills compositor pid)
work="$1"
(
  sleep 0.05
  : > "${work}/launched"
  read -r hp < "${work}/hypr.pid"
  kill -KILL "$hp"
) &
# Stay alive until killed by exec-once
sleep 30
EOF
chmod +x "$T/fake-hyprland.sh"

rc=0
bash -c 'echo $$ > "$1"; shift; exec "$@"' _ "$T/work/hypr.pid" "$T/fake-hyprland.sh" "$T/work" || rc=$?
[[ "$rc" -eq 137 ]] || { echo "expected SIGKILL exit 137, got $rc"; exit 1; }
[[ -f "$T/work/launched" ]] || { echo "expected marker file"; exit 1; }

# 2. Verify shutdown timeout & portal-gtk drop-in
grep -Fqx 'DefaultTimeoutStopSec=25s' "$ROOT/overlay/etc/systemd/system.conf.d/90-obuntu-shutdown.conf"
grep -Fqx 'SuccessExitStatus=1' "$ROOT/overlay/etc/systemd/user/xdg-desktop-portal-gtk.service.d/obuntu.conf"

echo "ok: greeter exit workaround and shutdown teardown drop-ins"
