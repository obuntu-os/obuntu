#!/usr/bin/env bash
# Build Try-Obuntu-macOS-arm64.dmg on Apple Silicon macOS (macOS 14+)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
APP_SRC="$ROOT/apps/try-obuntu-macos"
OUT_DIR="${1:-$ROOT/dist}"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

mkdir -p "$OUT_DIR" "$WORK/Try Obuntu.app/Contents/MacOS" "$WORK/Try Obuntu.app/Contents/Resources"

swiftc -O -target arm64-apple-macos14.0 \
  "$APP_SRC/main.swift" \
  -framework AppKit -framework Virtualization -framework CryptoKit \
  -o "$WORK/Try Obuntu.app/Contents/MacOS/TryObuntu"

cp "$APP_SRC/Info.plist" "$WORK/Try Obuntu.app/Contents/Info.plist"

# Generate native .icns icon from site/obuntu-logo-512.png if sips/iconutil are present
if command -v sips >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1 && [[ -f "$ROOT/site/obuntu-logo-512.png" ]]; then
  ICONSET="$WORK/AppIcon.iconset"
  mkdir -p "$ICONSET"
  for sz in 16 32 128 256 512; do
    sips -z "$sz" "$sz" "$ROOT/site/obuntu-logo-512.png" --out "$ICONSET/icon_${sz}x${sz}.png" >/dev/null
    dbl=$((sz * 2))
    [[ $dbl -le 512 ]] && sips -z "$dbl" "$dbl" "$ROOT/site/obuntu-logo-512.png" --out "$ICONSET/icon_${sz}x${sz}@2x.png" >/dev/null
  done
  iconutil -c icns "$ICONSET" -o "$WORK/Try Obuntu.app/Contents/Resources/AppIcon.icns"
  /usr/libexec/PlistBuddy -c "Add :CFBundleIconFile string AppIcon" "$WORK/Try Obuntu.app/Contents/Info.plist" || true
fi

codesign --force --sign - --entitlements "$APP_SRC/TryObuntu.entitlements" "$WORK/Try Obuntu.app"

DMG_STAGE="$WORK/dmg"
mkdir -p "$DMG_STAGE"
cp -a "$WORK/Try Obuntu.app" "$DMG_STAGE/"
ln -s /Applications "$DMG_STAGE/Applications"

hdiutil create -volname "Try Obuntu" -srcfolder "$DMG_STAGE" -ov -format UDZO \
  "$OUT_DIR/Try-Obuntu-macOS-arm64.dmg"
ls -lh "$OUT_DIR/Try-Obuntu-macOS-arm64.dmg"
