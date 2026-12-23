#!/usr/bin/env bash
# build.sh <where to put Gallery.app>   (uses clang, and the linker that comes with Rust)
# Makes the gallery for both kinds of Mac, with no Apple files: what it needs from the
# system is only named, in text stubs written here.
set -euo pipefail
out=$1/Gallery.app/Contents here=$(cd "$(dirname "$0")" && pwd)
linker=$(find "$(rustc --print sysroot)" -name rust-lld | head -1)
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT; mkdir -p "$out/MacOS"
classes=$(grep -oE '@interface (NS|CA)[A-Za-z]+' "$here/appkit.h" | awk '{print $2}' | sort -u | paste -sd, | sed 's/,/, /g')
stub() { # file, install name, symbols, classes
  printf -- '--- !tapi-tbd\ntbd-version: 4\ntargets: [ x86_64-macos, arm64-macos ]\ninstall-name: %s\nexports:\n  - targets: [ x86_64-macos, arm64-macos ]\n    symbols: [ %s ]\n    objc-classes: [ %s ]\n...\n' "'$2'" "$3" "$4" > "$work/$1.tbd"; }
stub AppKit /System/Library/Frameworks/AppKit.framework/Versions/C/AppKit '_NSLog, ___CFConstantStringClassReference, _NSFontAttributeName, _NSForegroundColorAttributeName, _NSUnderlineStyleAttributeName, _NSStrikethroughStyleAttributeName, _CGPathCreateWithEllipseInRect, _CATransform3DMakeRotation, _CTLineCreateWithAttributedString, _CTLineDraw, _CTLineGetTypographicBounds, _CTLineCreateTruncatedLine, _CTLineGetGlyphRuns, _CTRunGetTypographicBounds, _CTRunGetPositionsPtr, _CTFramesetterCreateWithAttributedString, _CTFramesetterCreateFrame, _CTFrameDraw, _CTFrameGetLines, _CTParagraphStyleCreate, _CGPathCreateWithRect, _CGContextSetTextPosition, _CFRelease, _kCTFontAttributeName, _kCTForegroundColorAttributeName, _kCTParagraphStyleAttributeName, _kCTUnderlineStyleAttributeName' "$classes"
stub objc /usr/lib/libobjc.A.dylib '_objc_msgSend, _objc_msgSend_stret, _objc_msgSendSuper2, _objc_alloc, _objc_alloc_init, _objc_opt_new, _objc_opt_class, __objc_empty_cache, _objc_release, _objc_retain, _objc_enumerationMutation' ''
stub System /usr/lib/libSystem.B.dylib 'dyld_stub_binder, __NSConcreteStackBlock, __NSConcreteGlobalBlock, __Block_object_assign, __Block_object_dispose, _memcpy, _memset, ___stack_chk_fail, ___stack_chk_guard' ''
for arch in x86_64 arm64; do
  objects=()
  for f in main lists grid layers words; do
    clang -target $arch-apple-macos12 -fno-objc-arc -O1 -Wall -Wno-objc-method-access -Wno-incompatible-pointer-types -c "$here/$f.m" -o "$work/$arch-$f.o"
    objects+=("$work/$arch-$f.o")
  done
  "$linker" -flavor darwin -arch $arch -platform_version macos 12.0 12.0 "${objects[@]}" "$work"/{AppKit,objc,System}.tbd -o "$out/MacOS/Gallery-$arch"
done
cp "$out/MacOS/Gallery-${ARCH:-x86_64}" "$out/MacOS/Gallery"
cat > "$out/Info.plist" <<'P'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>CFBundleExecutable</key><string>Gallery</string><key>CFBundleIdentifier</key><string>org.obuntu.Gallery</string><key>CFBundleName</key><string>Gallery</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>
P
