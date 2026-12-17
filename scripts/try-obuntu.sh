#!/usr/bin/env bash
# Try Obuntu on Linux — Native Hardware-Accelerated KVM/QEMU VM (zero browser lag)
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/obuntu-os/obuntu/master/scripts/try-obuntu.sh | bash
# Options:
#   OBUNTU_RAM_MB=6144 OBUNTU_CPUS=4 ./scripts/try-obuntu.sh [--reset] [--dry-run]
set -euo pipefail

ARCH_RAW="$(uname -m)"
case "$ARCH_RAW" in
  x86_64|amd64)   ARCH="amd64"; QEMU="qemu-system-x86_64" ;;
  aarch64|arm64)  ARCH="arm64"; QEMU="qemu-system-aarch64" ;;
  *) echo "Unsupported architecture: $ARCH_RAW" >&2; exit 1 ;;
esac

ISO_NAME="obuntu-26.04.1-${ARCH}.iso"
ISO_URL="https://assets.obuntu.dev/iso/latest/${ISO_NAME}"
SUMS_URL="https://assets.obuntu.dev/iso/latest/SHA256SUMS"
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/obuntu-vm"
ISO_PATH="${DATA_DIR}/${ISO_NAME}"
DISK_PATH="${DATA_DIR}/obuntu-disk-${ARCH}.qcow2"
NV_PATH="${DATA_DIR}/ovmf-vars-${ARCH}.fd"

RESET=0
DRY_RUN=0
for arg in "$@"; do
  case "$arg" in
    --reset)   RESET=1 ;;
    --dry-run) DRY_RUN=1 ;;
    -h|--help)
      cat <<'USAGE'
Usage: try-obuntu.sh [--reset] [--dry-run] [-h|--help]

Download Obuntu and boot it in a KVM/QEMU virtual machine.

  --reset     delete the VM disk and start fresh
  --dry-run   print what would run (architecture, CPUs, RAM, ISO path) and exit
  -h, --help  show this help

Environment: OBUNTU_RAM_MB (default 4096), OBUNTU_CPUS (default: half the host's)
USAGE
      exit 0 ;;
  esac
done

HOST_CPUS="$(nproc 2>/dev/null || echo 4)"
CPUS="${OBUNTU_CPUS:-$(( HOST_CPUS > 4 ? HOST_CPUS / 2 : 2 ))}"
(( CPUS > 8 )) && CPUS=8
RAM_MB="${OBUNTU_RAM_MB:-4096}"

if [[ "$DRY_RUN" -eq 1 ]]; then
  echo "DRY-RUN OK: arch=${ARCH} qemu=${QEMU} cpus=${CPUS} ram=${RAM_MB}MB iso=${ISO_PATH}"
  exit 0
fi

if ! command -v "$QEMU" >/dev/null 2>&1; then
  echo "QEMU (${QEMU}) is not installed."
  echo "Install on Ubuntu/Debian: sudo apt update && sudo apt install -y $([[ $ARCH == arm64 ]] && echo qemu-system-arm || echo qemu-system-x86) qemu-utils ovmf"
  exit 1
fi

mkdir -p "$DATA_DIR"

if [[ ! -f "$ISO_PATH" ]]; then
  echo "[obuntu] Downloading ${ISO_NAME}..."
  curl -fL --progress-bar "$ISO_URL" -o "${ISO_PATH}.part"
  echo "[obuntu] Verifying SHA-256 checksum..."
  expected="$(curl -fsSL "$SUMS_URL" 2>/dev/null | awk -v f="$ISO_NAME" '$2==f{print $1; exit}' || true)"
  if [[ ${#expected} -eq 64 ]]; then
    actual="$(sha256sum "${ISO_PATH}.part" | awk '{print $1}')"
    if [[ "$actual" != "$expected" ]]; then
      rm -f "${ISO_PATH}.part"
      echo "ERROR: SHA-256 mismatch! Expected ${expected}, got ${actual}" >&2
      exit 1
    fi
    echo "[obuntu] SHA-256 verified OK."
  else
    rm -f "${ISO_PATH}.part"
    echo "ERROR: could not fetch a checksum for ${ISO_NAME} from ${SUMS_URL}; refusing to boot an unverified ISO." >&2
    exit 1
  fi
  mv -f "${ISO_PATH}.part" "$ISO_PATH"
fi

[[ "$RESET" -eq 1 ]] && rm -f "$DISK_PATH" "$NV_PATH"
if [[ ! -f "$DISK_PATH" ]]; then
  echo "[obuntu] Creating 32 GB thin virtual disk..."
  qemu-img create -f qcow2 "$DISK_PATH" 32G >/dev/null
fi

ACCEL_ARGS=()
if [[ -r /dev/kvm && -w /dev/kvm ]]; then
  ACCEL_ARGS=(-enable-kvm -cpu host)
else
  echo "[obuntu] /dev/kvm not accessible — falling back to software TCG (add yourself to 'kvm' group for full speed)."
  ACCEL_ARGS=(-cpu max)
fi

UEFI_ARGS=()
if [[ "$ARCH" == "amd64" ]]; then
  for code in /usr/share/OVMF/OVMF_CODE_4M.fd /usr/share/OVMF/OVMF_CODE.fd /usr/share/edk2/x64/OVMF_CODE.fd; do
    if [[ -f "$code" ]]; then
      UEFI_ARGS=(-drive "if=pflash,format=raw,readonly=on,file=${code}")
      break
    fi
  done
  MACHINE_ARGS=(-machine q35 -device virtio-vga-gl -display gtk,gl=on)
else
  for code in /usr/share/AAVMF/AAVMF_CODE.fd /usr/share/qemu-efi-aarch64/QEMU_EFI.fd; do
    if [[ -f "$code" ]]; then
      UEFI_ARGS=(-drive "if=pflash,format=raw,readonly=on,file=${code}")
      break
    fi
  done
  MACHINE_ARGS=(-machine virt -device virtio-gpu-gl -display gtk,gl=on)
fi

echo "[obuntu] Launching Obuntu 26.04.1 LTS VM (${ARCH}, ${CPUS} vCPUs, ${RAM_MB} MB RAM)..."
exec "$QEMU" \
  -name "Obuntu 26.04.1 LTS" \
  "${MACHINE_ARGS[@]}" \
  "${ACCEL_ARGS[@]}" \
  -smp "$CPUS" \
  -m "$RAM_MB" \
  "${UEFI_ARGS[@]}" \
  -drive "file=${DISK_PATH},if=virtio,format=qcow2" \
  -cdrom "$ISO_PATH" \
  -boot menu=on \
  -nic user,model=virtio-net-pci \
  -device qemu-xhci -device usb-kbd -device usb-tablet \
  -audiodev pipewire,id=snd0 -device ich9-intel-hda -device hda-duplex,audiodev=snd0
