#!/usr/bin/env bash
# Desktop-shell command-line helpers: usage text, and every script that talks to the
# shell names its config (qs without -p fails with "Could not find default config").
# Runs no shell, compositor or display.
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
B="$ROOT/overlay/usr/local/bin"
fail=0
ok() { echo "ok - $1"; }
bad() { echo "not ok - $1"; fail=1; }

out="$(env -u WAYLAND_DISPLAY python3 "$B/obuntu-menu" --help 2>&1)"; rc=$?
[[ $rc -eq 0 && "$out" == usage:* && "$out" == *"--dump"* ]] && ok "obuntu-menu --help prints usage" || bad "obuntu-menu --help: rc=$rc ${out:0:80}"
out="$(env -u WAYLAND_DISPLAY python3 "$B/obuntu-menu" --nonsense 2>&1)"; rc=$?
[[ $rc -eq 2 && "$out" == *"unknown option --nonsense"* ]] && ok "obuntu-menu rejects an unknown option" || bad "obuntu-menu --nonsense: rc=$rc"

# Any qs ... ipc call in scripts, hypr config or code must pass -p <shell.qml> (or a
# variable holding it); comments in QML may show the short form only with -p too
hits="$(grep -rnE '(^|[^-])\bqs( |", ")ipc' "$ROOT/overlay" "$ROOT/tools/vm/guest" 2>/dev/null | grep -v '\-p' || true)"
[[ -z "$hits" ]] && ok "every qs ipc call names the shell config (-p)" || { bad "qs ipc without -p:"; echo "$hits" | head; }
exit $fail
