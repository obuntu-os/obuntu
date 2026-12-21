#!/usr/bin/env bash
# Ask AI on any app's error pop-up: mako's right-click rules. Checks (no display, no session bus, never
# the running mako): the shipped config parses in mako itself, the patterns pick failure-looking text and
# leave ordinary text alone, and the migration adds the rules once to an older copy of the user's config.
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CFG="$ROOT/overlay/usr/share/obuntu/mako/config"
MIG="$ROOT/overlay/usr/share/obuntu/migrations/20261216160000-mako-ask-ai.sh"
T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT
fail=0
ok() { if "$@"; then :; else echo "FAIL: $*"; fail=1; fi; }

# 1. mako parses the shipped config (it stops at the missing session bus, after the config is read)
if command -v mako >/dev/null; then
  mkdir -p "$T/h/.config/obuntu/current"; : >"$T/h/.config/obuntu/current/mako-colors"
  out="$(env -i PATH=/usr/bin:/bin HOME="$T/h" XDG_RUNTIME_DIR="$T" WAYLAND_DISPLAY=none-smoke timeout 5 mako --config "$CFG" 2>&1)"
  ok bash -c '! grep -qi "invalid\|failed to parse" <<<"$1"' _ "$out"
fi

# 2. the patterns (POSIX extended, as mako compiles them)
pat() { sed -n "s/^\[$1~=\"\(.*\)\"\]\$/\1/p" "$CFG"; }
SUM="$(pat summary)"; BODY="$(pat body)"
ok test -n "$SUM"; ok test -n "$BODY"
for t in "Zyxqa App stopped" "Zyxqa crashed" "Sync failed" "Disk error" "Couldn't connect" "Zyxqa Fatal"; do
  ok grep -Eq "$SUM" <<<"$t"
done
for t in "Mia" "Download complete" "Meeting at 3" "Updated"; do
  ok bash -c '! grep -Eq "$1" <<<"$2"' _ "$SUM" "$t"
done
ok grep -Eq "$BODY" <<<"libc++abi: terminating due to uncaught exception of type std::runtime_error"
ok bash -c '! grep -Eq "$1" <<<"see you at lunch"' _ "$BODY"
ok grep -q '^\[urgency=critical\]' "$CFG"
ok bash -c '[ "$(grep -c "^on-button-right=exec obuntu-notify-ctl ask-ai" "$1")" = 3 ]' _ "$CFG"

# 3. the migration: older copy gets the rules once, a symlinked config is left alone
mkdir -p "$T/m/.config/mako"
printf 'font=Inter 11\n[mode=do-not-disturb]\ninvisible=1\n' >"$T/m/.config/mako/config"
for _ in 1 2; do env -i PATH=/usr/bin:/bin HOME="$T/m" bash "$MIG"; done
ok bash -c '[ "$(grep -c "obuntu-notify-ctl ask-ai" "$1")" = 3 ]' _ "$T/m/.config/mako/config"
ok grep -q '^font=Inter 11' "$T/m/.config/mako/config"
ok test -n "$(ls "$T/m/.config/mako"/config.bak-* 2>/dev/null | head -1)"
mkdir -p "$T/s/.config/mako"; ln -s "$CFG" "$T/s/.config/mako/config"
env -i PATH=/usr/bin:/bin HOME="$T/s" bash "$MIG"
ok test -L "$T/s/.config/mako/config"
(( fail )) && exit 1
echo "mako ask-ai ok"
