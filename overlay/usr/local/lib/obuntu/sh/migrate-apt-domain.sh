#!/usr/bin/env bash
# Safely migrate existing Obuntu APT sources from https://obuntu.dev -> https://osmund.uk.
# Called automatically from obuntu-core.postinst on `apt upgrade` / unattended-upgrades.
#
# Safety guarantees:
#   - Instant no-op if no obuntu*.sources / obuntu*.list file references OLD_URI.
#   - Probes NEW_URI's signed Release index first (5s timeout) so offline chroots,
#     ISO builds, or pre-DNS hosts are NEVER switched to an unreachable mirror.
#   - Preserves Signed-By keyrings, file permissions, and unrelated APT repos.
set -euo pipefail

SOURCES_DIR="${OSMUND_APT_SOURCES_DIR:-/etc/apt/sources.list.d}"
OLD_URI="${OSMUND_OLD_APT_URI:-https://obuntu.dev}"
NEW_URI="${OSMUND_NEW_APT_URI:-https://osmund.uk}"
PROBE_URL="${OSMUND_MIGRATE_PROBE_URL:-${NEW_URI}/dists/resolute/Release}"

[ -d "$SOURCES_DIR" ] || exit 0

targets=()
for f in \
  "$SOURCES_DIR/obuntu.sources" \
  "$SOURCES_DIR/obuntu.list" \
  "$SOURCES_DIR/obuntu-security-backports.sources"; do
  [ -f "$f" ] || continue
  if grep -Fq "$OLD_URI" "$f" 2>/dev/null; then
    targets+=("$f")
  fi
done

[ "${#targets[@]}" -gt 0 ] || exit 0

if [ "${OSMUND_SKIP_PROBE:-0}" != "1" ]; then
  command -v curl >/dev/null 2>&1 || exit 0
  if ! curl -fsSI --max-time 5 "$PROBE_URL" >/dev/null 2>&1; then
    exit 0
  fi
fi

for f in "${targets[@]}"; do
  tmp="$(mktemp "${f}.migrate.XXXXXX")"
  chmod --reference="$f" "$tmp" 2>/dev/null || chmod 0644 "$tmp"
  python3 - "$f" "$tmp" "$OLD_URI" "$NEW_URI" <<'PY'
import pathlib, sys
src, dst, old, new = sys.argv[1:5]
text = pathlib.Path(src).read_text(encoding="utf-8")
pathlib.Path(dst).write_text(text.replace(old, new), encoding="utf-8")
PY
  mv -f "$tmp" "$f"
done
