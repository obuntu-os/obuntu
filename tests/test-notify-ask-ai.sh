#!/usr/bin/env bash
# obuntu_notify: a critical error notification offers "Ask AI" (click = obuntu-ai explain with the
# message and the calling program); ordinary and "restart needed" notices do not. Stand-ins only:
# a fake notify-send (the "user" clicks at once) and a fake obuntu-ai that records its arguments.
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT
mkdir -p "$T/bin" "$T/home"
cat >"$T/bin/notify-send" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"$HOME/notify.log"
for a in "$@"; do [[ "$a" == -A || "$a" == --action* ]] && { echo default; exit 0; }; done
EOF
cat >"$T/bin/obuntu-ai" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"$HOME/ai.log"
EOF
cat >"$T/bin/obuntu-doctor" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"$HOME/doctor.log"
EOF
chmod +x "$T/bin/"*
fail=0
ok() { if "$@"; then :; else echo "FAIL: $*"; fail=1; fi; }
run() {  # title urgency [component]
  : >"$T/home/notify.log"; : >"$T/home/ai.log"
  env -i PATH="$T/bin:/usr/bin:/bin" HOME="$T/home" WAYLAND_DISPLAY=wayland-smoke OBUNTU_NO_ASK_AI="${OBUNTU_NO_ASK_AI:-}" bash -c \
    'source "$1/overlay/usr/local/lib/obuntu/sh/common.sh"; obuntu_notify "$2" "Some body" "$3" ${4:+"$4"}' _ "$ROOT" "$1" "$2" "${3:-}"
  sleep 1
}
run "Capture failed" critical obuntu-capture
ok grep -q -- "-A default=Ask AI" "$T/home/notify.log"
ok grep -q "Click to ask AI" "$T/home/notify.log"
ok grep -q -- "explain --from notification --title Capture failed --body Some body --component obuntu-capture" "$T/home/ai.log"
sleep 0.5
ok grep -q -- "record --source notification --title Capture failed --body Some body --component obuntu-capture" "$T/home/doctor.log"
: >"$T/home/doctor.log"
run "Reboot Required" critical
ok grep -q "Reboot Required" "$T/home/notify.log"
ok test ! -s "$T/home/ai.log"
ok bash -c '! grep -q -- "-A" "$1"' _ "$T/home/notify.log"
run "Saved" normal
ok bash -c '! grep -q -- "-A" "$1"' _ "$T/home/notify.log"
ok test ! -s "$T/home/ai.log"
sleep 0.5
ok test ! -s "$T/home/doctor.log"      # reboot notices and ordinary ones are not problems
OBUNTU_NO_ASK_AI=1 run "Capture failed" critical
ok test ! -s "$T/home/ai.log"
(( fail )) && exit 1
echo "notify ask-ai ok"
