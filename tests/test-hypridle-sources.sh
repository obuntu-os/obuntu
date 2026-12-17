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
# bare `loginctl lock-session` needs $XDG_SESSION_ID, which hypridle doesn't have: it exits 0 and locks nothing.
if grep -En 'loginctl[[:space:]]+lock-session([[:space:]]|$)' "$conf" | grep -v '^[0-9]*:[[:space:]]*#' >&2; then
  echo "hypridle.conf uses bare 'loginctl lock-session'; use lock-sessions" >&2; rc=1
fi
(( rc )) || echo "hypridle sources ok"
exit $rc
