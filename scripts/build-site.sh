#!/usr/bin/env bash
# Assemble the marketing site with the in-browser Obuntu demo.
#
#   scripts/build-site.sh [OUT_DIR]        default: build/site
#
# OUT_DIR/index.html          the landing page (site/index.html)
# OUT_DIR/try/index.html      the full-page desktop (site/try/index.html)
# OUT_DIR/try/obuntu-desktop.erofs
#                             Ubuntu 26.04.1 arm64 + the Obuntu desktop and CLI
#                             (DESKTOP=1 site/try/build-image.sh). The landing
#                             page terminal and the desktop share this one image;
#                             the browser fetches only the blocks it reads.
# OUT_DIR/try/vendor/...      unkernel (Linux on WebAssembly) and xterm.js, pinned from npm
#
# SKIP_IMAGE=1 reuses build/try/obuntu-desktop.erofs when it exists.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${1:-${ROOT_DIR}/build/site}"
CACHE="${ROOT_DIR}/build/try-cache/npm"

UNKERNEL_VERSION="0.3.0-261211-8c60aa6"
XTERM_VERSION="6.0.0"
XTERM_FIT_VERSION="0.11.0"

# The committed pages can carry an old total after two pull requests merged; publish the right one.
python3 "$ROOT_DIR/scripts/gen-feature-status.py"

mkdir -p "$OUT/try/vendor" "$CACHE"
cp "$ROOT_DIR/site/index.html" "$ROOT_DIR/site/style.css" "$ROOT_DIR/site/theme.js" \
  "$ROOT_DIR/site/fonts.css" "$ROOT_DIR/site/home.css" "$ROOT_DIR/site/home.js" "$ROOT_DIR/site/skin.css" "$ROOT_DIR/site/design.css" "$ROOT_DIR/site/design.js" \
  "$ROOT_DIR/site/coi-serviceworker.js" "$ROOT_DIR/site/_headers" "$ROOT_DIR/site/_redirects" \
  "$ROOT_DIR/site/robots.txt" "$ROOT_DIR/site/googleabf537489c67afd3.html" "$ROOT_DIR/site/sitemap.xml" "$ROOT_DIR/site/site.webmanifest" \
  "$ROOT_DIR"/site/obuntu-logo.svg "$ROOT_DIR"/site/obuntu-logo-512.png \
  "$ROOT_DIR"/site/obuntu-wordmark-light.svg "$ROOT_DIR"/site/obuntu-wordmark-dark.svg \
  "$ROOT_DIR"/site/osmund-logo.svg "$ROOT_DIR"/site/osmund-logo-512.png \
  "$ROOT_DIR"/site/osmund-wordmark-light.svg "$ROOT_DIR"/site/osmund-wordmark-dark.svg "$OUT/"
for sub in desktop security enterprise download share status hardware benchmarks ai about hyprland-on-ubuntu img fonts; do
  if [ -d "$ROOT_DIR/site/$sub" ]; then
    rm -rf "$OUT/$sub" && cp -a "$ROOT_DIR/site/$sub" "$OUT/$sub"
  fi
done
# Stamp the current version and today's real ISO sizes into the pages (theme.js also checks sizes live).
python3 "$ROOT_DIR/scripts/stamp-site.py" "$OUT"
cp "$ROOT_DIR/site/try/index.html" "$OUT/try/index.html"
# Short repair one-liner for broken installs, typed by hand at a TTY:
#   curl -fsSL obuntu.dev/fix | sudo bash
cp "$ROOT_DIR/scripts/obuntu-repair.sh" "$OUT/fix"
cp "$ROOT_DIR/scripts/obuntu-repair.sh" "$OUT/repair.sh"
[ -f "$ROOT_DIR/site/404.html" ] && cp "$ROOT_DIR/site/404.html" "$OUT/404.html"

fetch() { # name version -> extracted dir
  local name=$1 ver=$2 dir="$CACHE/${1//\//-}-$2"
  if [ ! -d "$dir/package" ]; then
    mkdir -p "$dir"
    (cd "$dir" && npm pack --silent "$name@$ver" >/dev/null && tar -xzf ./*.tgz)
  fi
  echo "$dir/package"
}

uk=$(fetch unkernel "$UNKERNEL_VERSION")
rm -rf "$OUT/try/vendor/unkernel" && mkdir -p "$OUT/try/vendor/unkernel/_chunks"
cp "$uk"/dist/{web.mjs,virgl.mjs,unkernel.wasm,virgl.wasm,kwvk-naga.wasm} "$OUT/try/vendor/unkernel/"
cp "$uk"/dist/_chunks/*.mjs "$OUT/try/vendor/unkernel/_chunks/"
rm -f "$OUT/try/vendor/unkernel/_chunks/"{node,cli-imports}.mjs
cp "$uk"/{LICENSE,LICENSE-MIT,THIRD-PARTY.md} "$OUT/try/vendor/unkernel/"

xt=$(fetch @xterm/xterm "$XTERM_VERSION")
fit=$(fetch @xterm/addon-fit "$XTERM_FIT_VERSION")
rm -rf "$OUT/try/vendor/xterm" && mkdir -p "$OUT/try/vendor/xterm"
cp "$xt/lib/xterm.mjs" "$xt/css/xterm.css" "$fit/lib/addon-fit.mjs" "$OUT/try/vendor/xterm/"
cp "$xt/LICENSE" "$OUT/try/vendor/xterm/LICENSE"

if [ "${SKIP_IMAGE:-0}" != 1 ] || [ ! -f "$ROOT_DIR/build/try/obuntu-desktop.erofs" ]; then
  DESKTOP=1 "$ROOT_DIR/site/try/build-image.sh"
fi
rm -f "$OUT/try/obuntu.erofs"
cp "$ROOT_DIR/build/try/obuntu-desktop.erofs" "$OUT/try/obuntu-desktop.erofs"
du -sh "$OUT"
