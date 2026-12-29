#!/usr/bin/env bash
# check.sh <obuntu-mac-aot> [clang]   Compiles the same programs for Apple's chips and for this
# processor, runs both, and compares what they print. Needs a clang that can make arm64 code and
# the linker that comes with Rust.
#   conf.c    loops the compiler turns into vector instructions, floating point, atomics
#   vec.c     about 1,100 operations on short vectors, one by one
#   throw.cpp exceptions thrown by one image and caught in another (compared with an Intel build)
#   life.cpp  threads, exceptions, longjmp, signals, exit handlers (compared with an Intel build)
set -euo pipefail
engine=$1 clang=${2:-clang} here=$(cd "$(dirname "$0")" && pwd)
linker=$(find "$(rustc --print sysroot)" -name rust-lld | head -1)
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
mac() { # source, processor, output, flags
  "$clang" -target "$2-apple-macos14" -ffreestanding -ffp-contract=off -I"$here/inc" "${@:4}" -c "$here/$1" -o "$work/o"
  symbols=$(nm -u "$work/o" 2>/dev/null | awk '{print $NF}' | paste -sd, || true)
  [ -n "$symbols" ] || symbols=$(llvm-nm -u "$work/o" | awk '{print $NF}' | paste -sd,)
  printf -- '--- !tapi-tbd\ntbd-version: 4\ntargets: [ x86_64-macos, arm64-macos ]\ninstall-name: /usr/lib/libSystem.B.dylib\nexports:\n  - targets: [ x86_64-macos, arm64-macos ]\n    symbols: [ dyld_stub_binder, %s ]\n...\n' "$symbols" > "$work/System.tbd"
  "$linker" -flavor darwin -arch "$2" -platform_version macos 14.0 14.0 "$work/o" "$work/System.tbd" -o "$work/$3"
}
cd "$work"
for f in conf vec; do
  clang -O1 -w -ffp-contract=off "$here/$f.c" -o "$f-here" -lm
  "./$f-here" > "$f.want"
  for o in -O1 -O3; do
    mac $f.c arm64 $f-mac $o -mcpu=apple-m1
    "$engine" exec "$work/$f-mac" --arch arm64 > "$f.got"
    if d=$(diff "$f.want" "$f.got" | grep '^>'); then echo "$f $o differs:"; echo "$d"; else echo "$f $o: the same, $(wc -l < "$f.want") results"; fi
  done
done
mac life.cpp arm64 life-arm -O2 -fexceptions -std=c++17
mac life.cpp x86_64 life-intel -O2 -fexceptions -std=c++17
"$engine" exec "$work/life-arm" --arch arm64 > a; "$engine" exec "$work/life-intel" --arch x86_64 > b
diff a b && echo "life: the same"
for p in arm64 x86_64; do
  mkdir -p "$p"
  "$clang" -target "$p-apple-macos14" -ffreestanding -O2 -fexceptions -std=c++17 -c "$here/far.cpp" -o far.o
  "$clang" -target "$p-apple-macos14" -ffreestanding -O2 -fexceptions -std=c++17 -c "$here/throw.cpp" -o throw.o
  names=$(for o in far.o throw.o; do nm -u $o 2>/dev/null || llvm-nm -u $o; done | awk '{print $NF}' | grep -v '_thrower\|_call_back' | sort -u | paste -sd,)
  printf -- '--- !tapi-tbd\ntbd-version: 4\ntargets: [ x86_64-macos, arm64-macos ]\ninstall-name: /usr/lib/libSystem.B.dylib\nexports:\n  - targets: [ x86_64-macos, arm64-macos ]\n    symbols: [ dyld_stub_binder, %s ]\n...\n' "$names" > System.tbd
  "$linker" -flavor darwin -arch $p -platform_version macos 14.0 14.0 -dylib -install_name @executable_path/libfar.dylib far.o System.tbd -o $p/libfar.dylib
  "$linker" -flavor darwin -arch $p -platform_version macos 14.0 14.0 throw.o $p/libfar.dylib System.tbd -o $p/throw
  "$engine" exec "$work/$p/throw" --arch $p > "$p.throw" || echo "throw $p ended with $?"
done
diff arm64.throw x86_64.throw && echo "throw: the same, $(cat arm64.throw)"
