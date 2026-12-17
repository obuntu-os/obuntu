#!/usr/bin/env bash
# Every `source =` file in the shipped hypridle.conf must exist in the overlay: hypridle exits on
# a missing one, and then `loginctl lock-session` and the idle lock silently do nothing.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
conf="$ROOT/overlay/usr/share/obuntu/hypr/hypridle.conf"
rc=0
while read -r _ _ path; do
  [[ "$path" == /* ]] || continue
  if [[ ! -f "$ROOT/overlay$path" ]]; then echo "hypridle.conf sources $path but the overlay doesn't ship it" >&2; rc=1; fi
done < <(grep -E '^[[:space:]]*source[[:space:]]*=' "$conf" | sed 's/^[[:space:]]*//')
# `loginctl lock-session` needs $XDG_SESSION_ID (hypridle has none: exits 0, locks nothing) and `lock-sessions` is refused for a
# normal user (polkit interactive authentication): lock with hyprlock directly instead.
if grep -En 'loginctl[[:space:]]+lock-sessions?([[:space:]]|$)' "$conf" | grep -v '^[0-9]*:[[:space:]]*#' >&2; then
  echo "hypridle.conf uses loginctl lock-session(s); lock with 'pidof hyprlock || hyprlock'" >&2; rc=1
fi
# before_sleep_cmd must hand hyprlock to the background (a foreground hyprlock never exits, so suspend would hang)
bs="$(grep -E '^[[:space:]]*before_sleep_cmd' "$conf" || true)"
if [[ "$bs" != *hyprlock* || "$bs" != *'&)'* ]]; then
  echo "hypridle.conf before_sleep_cmd must start hyprlock in the background" >&2; rc=1
fi
(( rc )) || echo "hypridle sources ok"
exit $rc
