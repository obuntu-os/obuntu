#!/usr/bin/env bash
# Copy changed overlay files onto this machine's live install, atomically, one file at a time.
#   scripts/deploy-live.sh --list              # show overlay files that differ from the live copy
#   sudo scripts/deploy-live.sh overlay/usr/...  # install only these
# Files are written as <dst>.obnew then renamed, so Quickshell never reads a half-written file.
# Executables keep 755, everything else 644. Nothing is deleted.
set -euo pipefail
cd "$(dirname "$0")/.."
if [ "${1:-}" = --list ] || [ $# = 0 ]; then
    find overlay -type f ! -name '*.pyc' ! -path '*/__pycache__/*' | while read -r src; do
        dst="/${src#overlay/}"; [ -f "$dst" ] && cmp -s "$src" "$dst" || echo "$src"
    done
    exit 0
fi
[ "$(id -u)" = 0 ] || { echo "run with sudo" >&2; exit 1; }
files=("$@")
n=0
for src in "${files[@]}"; do
    case "$src" in overlay/*) ;; *) echo "skip (not under overlay/): $src" >&2; continue ;; esac
    [ -f "$src" ] || { echo "skip (missing): $src" >&2; continue; }
    dst="/${src#overlay/}"
    if [ -f "$dst" ] && cmp -s "$src" "$dst"; then continue; fi
    mode=644; [ -x "$src" ] && mode=755
    install -D -m "$mode" "$src" "$dst.obnew" && mv -f "$dst.obnew" "$dst"
    echo "updated $dst"; n=$((n + 1))
done
echo "$n file(s) updated"
