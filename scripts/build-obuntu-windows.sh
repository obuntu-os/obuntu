#!/usr/bin/env bash
# Cross-compiles all four native Rust Obuntu for Windows binaries (x86_64 MSVC, +crt-static)
# into dist/windows/ with SHA256SUMS, and runs the Obuntu for Windows unit test suite.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WIN_WS="${ROOT_DIR}/rust/obuntu-win"
OUT_DIR="${ROOT_DIR}/dist/windows"

python3 "${ROOT_DIR}/windows/scripts/sync-themes.py" --check
python3 "${ROOT_DIR}/tests/test-obuntu-windows.py"

if ! command -v cargo-xwin >/dev/null 2>&1; then
  echo "ERROR: cargo-xwin not found on PATH (install from https://github.com/rust-cross/cargo-xwin)." >&2
  exit 1
fi

SYS="$(rustc --print sysroot)"
export PATH="${SYS}/lib/rustlib/x86_64-unknown-linux-gnu/bin:${PATH}"
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER="${SYS}/lib/rustlib/x86_64-unknown-linux-gnu/bin/rust-lld"

(
  cd "${WIN_WS}"
  RUSTFLAGS="-C target-feature=+crt-static" \
    cargo xwin build --release --workspace --target x86_64-pc-windows-msvc --xwin-arch x86_64 --xwin-variant desktop
)

mkdir -p "${OUT_DIR}"
cp "${WIN_WS}/target/x86_64-pc-windows-msvc/release/"obuntu-win*.exe "${OUT_DIR}/"
(cd "${OUT_DIR}" && sha256sum obuntu-win*.exe > SHA256SUMS)
ls -lh "${OUT_DIR}"
cat "${OUT_DIR}/SHA256SUMS"
