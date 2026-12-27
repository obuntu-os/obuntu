#!/usr/bin/env bash
# Log rotation with fail2ban switched off: a real logrotate run on made-up logs, never the system's own.
set -euo pipefail
PATH="$PATH:/usr/sbin"; command -v logrotate >/dev/null || { echo "skip: logrotate is not installed here"; exit 0; }
ROOT="$(cd "$(dirname "$0")/.." && pwd)"; T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT
S="$ROOT/overlay/usr/local/lib/obuntu/sh/fail2ban-log-idle.sh"; mkdir "$T/bin" "$T/log"; chmod 755 "$T/log"; L="$T/log/fail2ban.log"
printf '#!/bin/sh\n[ -e "%s/on" ]\n' "$T" > "$T/bin/systemctl"; printf '#!/bin/sh\n[ -e "%s/on" ] || { echo "Is fail2ban running?" >&2; exit 255; }\n' "$T" > "$T/bin/fail2ban-client"; chmod +x "$T/bin/"*
export PATH="$T/bin:/usr/sbin:$PATH"
printf '%s {\n weekly\n rotate 4\n compress\n notifempty\n delaycompress\n missingok\n postrotate\n  fail2ban-client flushlogs 1>/dev/null\n endscript\n}\n' "$L" > "$T/conf"; chmod 644 "$T/conf"
rotate() { logrotate -f -s "$T/state" "$T/conf" 2>/dev/null; }
fail() { echo "FAIL: $*" >&2; exit 1; }
echo one > "$L"; rotate && fail "the problem is gone without the fix; this test proves nothing"
rm -f "$T/log/"* "$T/state"
"$S" "$L"; [ ! -e "$L.1" ] || fail "made a log out of nothing"
echo one > "$L"; "$S" "$L"; rotate || fail "rotation still fails"
echo two > "$L"; "$S" "$L"; rotate || fail "rotation fails the second time"
[ "$(cat "$L.1")" = "$(printf 'one\ntwo')" ] || fail "lines were lost"
[ ! -s "$L" ] || fail "the log is not empty"
[ "$(stat -c %a "$L.1")" = 640 ] || fail "others can read the old log"
touch "$T/on"; echo three > "$L"; "$S" "$L"; grep -q three "$L" || fail "touched the log of a running fail2ban"
rotate || fail "normal rotation"; grep -q three "$L.1" || fail "normal rotation lost a line"
echo "ok: fail2ban log rotation"
