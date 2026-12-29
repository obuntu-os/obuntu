#!/usr/bin/env bash
# build.sh <folder>: makes exceptions-x86_64 and exceptions-arm64 there (uses clang, and the linker that comes with Rust)
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd); mkdir -p "$1"; cd "$1"
linker=$(find "$(rustc --print sysroot)" -name rust-lld | head -1); targets='[ x86_64-macos, arm64-macos ]'
stub() { printf -- "--- !tapi-tbd\ntbd-version: 4\ntargets: $targets\ninstall-name: '%s'\nexports:\n  - targets: $targets\n    symbols: [ %s ]\n...\n" "$2" "$3" > "$1.tbd"; }
stub System /usr/lib/libSystem.B.dylib 'dyld_stub_binder, _printf, _exit, _pthread_create, _pthread_join, _malloc, ___stack_chk_fail, ___stack_chk_guard, __Unwind_Resume, __tlv_bootstrap'
stub cxx /usr/lib/libc++.1.dylib '__ZTIi, __ZTIPKc, ___cxa_throw, ___cxa_rethrow, ___cxa_begin_catch, ___cxa_end_catch, ___cxa_allocate_exception, ___cxa_free_exception, ___gxx_personality_v0, __ZTVN10__cxxabiv117__class_type_infoE, __ZTVN10__cxxabiv120__si_class_type_infoE, __ZdlPv, __ZdlPvm, __ZSt9terminatev'
for arch in x86_64 arm64; do
  clang++ -target $arch-apple-macos12 -std=c++17 -O1 -fexceptions -c "$here/main.cpp" -o $arch.o
  "$linker" -flavor darwin -arch $arch -platform_version macos 12.0 12.0 $arch.o System.tbd cxx.tbd -o exceptions-$arch
  rm $arch.o
done
rm System.tbd cxx.tbd
