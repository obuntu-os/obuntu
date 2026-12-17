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
(( rc )) || echo "hypridle sources ok"
exit $rc
