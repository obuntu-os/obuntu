#!/usr/bin/env bash
# Boot a disposable KVM/QEMU Windows 11 VM on Obuntu Linux for testing Obuntu for Windows
# (with UEFI OVMF + optional VirtIO share containing dist/windows/*.exe).
#
# Usage:
#   ./windows/scripts/run-win-vm.sh --iso /path/to/Win11.iso [--disk ./win11-test.qcow2] [--ram 8192] [--cpus 4]
set -euo pipefail

ISO=""
DISK="${HOME}/.local/share/obuntu/win11-test.qcow2"
RAM_MB=8192
CPUS=4
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
DIST_WIN="${ROOT_DIR}/dist/windows"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --iso)  ISO="${2:-}"; shift 2 ;;
    --disk) DISK="${2:-}"; shift 2 ;;
    --ram)  RAM_MB="${2:-8192}"; shift 2 ;;
    --cpus) CPUS="${2:-4}"; shift 2 ;;
    -h|--help)
      sed -n '2,6p' "$0"
      exit 0
      ;;
    *) echo "Unknown arg: $1" >&2; exit 2 ;;
  esac
done

if ! command -v qemu-system-x86_64 >/dev/null 2>&1; then
  echo "ERROR: qemu-system-x86_64 not installed." >&2
  exit 1
fi

OVMF_CODE="/usr/share/OVMF/OVMF_CODE_4M.ms.fd"
OVMF_VARS_SRC="/usr/share/OVMF/OVMF_VARS_4M.ms.fd"
if [[ ! -f "$OVMF_CODE" ]]; then
  OVMF_CODE="/usr/share/OVMF/OVMF_CODE_4M.fd"
  OVMF_VARS_SRC="/usr/share/OVMF/OVMF_VARS_4M.fd"
fi

mkdir -p "$(dirname "$DISK")"
OVMF_VARS="${DISK}.ovmf-vars.fd"
if [[ ! -f "$OVMF_VARS" && -f "$OVMF_VARS_SRC" ]]; then
  cp "$OVMF_VARS_SRC" "$OVMF_VARS"
fi

if [[ ! -f "$DISK" ]]; then
  echo "[win-vm] Creating thin 64G QCOW2 disk at $DISK ..."
  qemu-img create -f qcow2 "$DISK" 64G
fi

# Bundle dist/windows/*.exe + scripts/obuntu-windows.ps1 into a tiny FAT/ISO helper disc
HELPER_ISO="${DISK}.obuntu-tools.iso"
if command -v xorriso >/dev/null 2>&1 && [[ -d "$DIST_WIN" ]]; then
  STAGE="$(mktemp -d)"
  trap 'rm -rf "$STAGE"' EXIT
  cp -a "$DIST_WIN/." "$STAGE/" 2>/dev/null || true
  cp -a "$ROOT_DIR/scripts/obuntu-windows.ps1" "$STAGE/" 2>/dev/null || true
  xorriso -as mkisofs -R -J -V OBUNTU_WIN_TOOLS -o "$HELPER_ISO" "$STAGE" >/dev/null 2>&1 || true
fi

ARGS=(
  -name "Obuntu Windows Test VM"
  -machine q35,accel=kvm
  -cpu host,hv_relaxed,hv_spinlocks=0x1fff,hv_vapic,hv_time
  -smp "$CPUS"
  -m "$RAM_MB"
  -drive "if=pflash,format=raw,readonly=on,file=$OVMF_CODE"
  -drive "if=pflash,format=raw,file=$OVMF_VARS"
  -drive "file=$DISK,format=qcow2,if=ide"
  -device virtio-vga
  -nic user,model=e1000e
  -usb -device usb-tablet
)
if [[ -n "$ISO" && -f "$ISO" ]]; then
  ARGS+=(-drive "file=$ISO,media=cdrom,index=1")
fi
if [[ -f "$HELPER_ISO" ]]; then
  ARGS+=(-drive "file=$HELPER_ISO,media=cdrom,index=2")
fi

echo "[win-vm] Booting disposable Windows VM ($CPUS vCPUs, ${RAM_MB} MB RAM)..."
exec qemu-system-x86_64 "${ARGS[@]}"
