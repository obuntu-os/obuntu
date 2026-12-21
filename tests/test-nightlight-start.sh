#!/usr/bin/env bash
# obuntu-toggle nightlight: wlsunset gets up to 3 s to start (a slow first start is still enabled),
# and a tool that never starts is reported as a failure. Stand-in programs only: no display,
# no compositor, nothing on this machine is changed.
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
B="$ROOT/overlay/usr/local/bin"
fail=0
ok() { echo "ok - $1"; }
bad() { echo "not ok - $1"; fail=1; }

# pgrep -x wlsunset would see a real night light and switch it off: do not test then
if pgrep -x wlsunset >/dev/null 2>&1; then
  echo "skip - a wlsunset is already running on this machine"; exit 0
fi

T="$(mktemp -d)"
cleanup() { pkill -f "$T/real/wlsunset" 2>/dev/null || true; rm -rf "$T"; }
trap cleanup EXIT
mkdir -p "$T/bin" "$T/real" "$T/home" "$T/state" "$T/run"
chmod 700 "$T/run"
cp -L /bin/sh "$T/real/wlsunset"                      # a long-running process that is named wlsunset (dash)
sed "s|/usr/local/lib/obuntu/sh/common.sh|$ROOT/overlay/usr/local/lib/obuntu/sh/common.sh|" "$B/obuntu-toggle" > "$T/obuntu-toggle"
printf '#!/bin/sh\necho "$*" >> "%s/notified"\n' "$T" > "$T/bin/notify-send"
# The fake wlsunset waits $DELAY seconds (as a python3 process, so nothing is named wlsunset yet),
# then execs the long-running copy (a dash named wlsunset; coreutils picks its applet by file name), which is.
# Run a compound command with an explicit TERM trap so dash never tail-call execs `sleep` (which would
# replace /proc/PID/comm from `wlsunset` to `sleep`) and exits cleanly on SIGTERM without orphaning sleep.
PY="$(command -v python3)"
cat > "$T/bin/wlsunset" <<SH
#!/bin/sh
PY="$PY"
REAL="$T/real/wlsunset"
SH
cat >> "$T/bin/wlsunset" <<'SH'
exec "$PY" -c 'import os, sys, time; time.sleep(float(sys.argv[1])); os.execv(sys.argv[2], [sys.argv[2], "-c", sys.argv[3]])' "${DELAY:-0}" "$REAL" "trap 'kill \$pid 2>/dev/null; exit 0' TERM; sleep 30 & pid=\$!; wait \$pid; true"
SH
printf '#!/bin/sh\nexit 1\n' > "$T/bin/hyprsunset"
chmod +x "$T/bin/"* "$T/obuntu-toggle"

toggle() {  # toggle <DELAY>: run the nightlight action with the stand-ins on PATH
  env PATH="$T/bin:/usr/bin:/bin" HOME="$T/home" XDG_STATE_HOME="$T/state" XDG_RUNTIME_DIR="$T/run" \
      WAYLAND_DISPLAY=wayland-test DELAY="$1" bash "$T/obuntu-toggle" nightlight
}
# Only the long-running stand-in itself (its command line starts with its path), never the delaying python3
# that merely carries that path as an argument.
running() { pgrep -r R,S,D -f "^$T/real/wlsunset" >/dev/null 2>&1; }
wait_running() { for _ in $(seq 1 50); do running && return 0; sleep 0.1; done; return 1; }

# 1. a slow first start (1.5 s before the process appears) is reported as enabled
# (the toggle may see the stand-in's first milliseconds, while its launcher script is still named wlsunset, so wait
# for the real process before going on: otherwise step 2 would run while it is still starting and start another)
out="$(toggle 1.5 2>&1)"; rc=$?
[[ $rc -eq 0 ]] && wait_running && ok "slow start (1.5 s) is enabled" || bad "slow start: rc=$rc out=${out:0:120}"
[[ -e "$T/state/obuntu/toggles/nightlight" ]] && ok "slow start leaves the nightlight state set" \
  || bad "slow start: no state file"
grep -q "Enabled" "$T/notified" 2>/dev/null && ok "slow start says Enabled" || bad "slow start did not say Enabled"

# 2. switch it off again (the process is running, so the same action disables it)
rm -f "$T/notified"
toggle 0 >/dev/null 2>&1
for _ in $(seq 1 20); do ! running && break; sleep 0.1; done
! running && [[ ! -e "$T/state/obuntu/toggles/nightlight" ]] && ok "second run switches it off" \
  || bad "second run did not switch night light off"

# 3. a tool that never comes up (exits at once) is reported as a failure, after the 3 s wait
printf '#!/bin/sh\nexec "%s" -c "import sys; sys.exit(1)"\n' "$PY" > "$T/bin/wlsunset"; chmod +x "$T/bin/wlsunset"
start=$(date +%s)
out="$(toggle 0 2>&1)"; rc=$?
took=$(( $(date +%s) - start ))
[[ $rc -eq 1 ]] && ok "a tool that never starts exits 1" || bad "never-starting tool: rc=$rc out=${out:0:120}"
grep -q "Could not start wlsunset" "$T/notified" 2>/dev/null && ok "failure is reported plainly" \
  || bad "no failure notice: $(cat "$T/notified" 2>/dev/null)"
[[ ! -e "$T/state/obuntu/toggles/nightlight" ]] && ok "failed start leaves the state unset" || bad "failed start set the state"
(( took >= 2 && took <= 6 )) && ok "gave up after about 3 s (${took} s)" || bad "gave up after ${took} s"

echo
[[ $fail -eq 0 ]] && echo "all night-light start checks passed" || echo "night-light start checks FAILED"
exit $fail
