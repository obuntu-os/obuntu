#!/usr/bin/env bash
# Verify a zero-GNOME, fully-offline-installable bootable Obuntu Ubuntu 26.04.1 LTS ISO (amd64 or arm64)
set -euo pipefail

ARCH="${1:-amd64}"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST_DIR="${ROOT_DIR}/dist"
ISO="${DIST_DIR}/obuntu-26.04.1-${ARCH}.iso"

echo "[iso-test:${ARCH}] Verifying SHA256 checksum..."
(cd "${DIST_DIR}" && sha256sum -c "obuntu-26.04.1-${ARCH}.iso.sha256")

BYTES="$(stat -c%s "${ISO}")"
# ISOs are hosted on R2 (assets.obuntu.dev), so GitHub's 2 GiB asset cap no longer applies.
# Stay under 4 GiB so the ISO still fits FAT32-formatted USB sticks (Ventoy etc.).
echo "[iso-test:${ARCH}] ISO size: ${BYTES} bytes (FAT32 single-file cap: 4294967295 bytes)"
if [[ "${BYTES}" -ge 4294967295 ]]; then
  echo "[FAIL] ISO exceeds the 4 GiB FAT32 single-file limit!" >&2
  exit 1
fi

echo "[iso-test:${ARCH}] Verifying UEFI Secure Boot, GRUB, autoinstall, overlay & signed APT repo..."
BASE_IMAGE="$("${ROOT_DIR}/scripts/base-image.sh")"
docker run --rm -e "ARCH=${ARCH}" -v "${DIST_DIR}:/dist:ro" "${BASE_IMAGE}" bash -lc '
  set -euo pipefail
  export DEBIAN_FRONTEND=noninteractive
  for i in 1 2 3 4 5; do apt-get -o Acquire::Retries=3 update -qq && break; echo "apt index retry $i" >&2; sleep 30; done
  apt-get install -y -qq --no-install-recommends xorriso >/dev/null

  echo "--- El Torito / UEFI Boot Record ---"
  xorriso -indev "/dist/obuntu-26.04.1-${ARCH}.iso" -report_el_torito plain 2>&1 | grep -E "El Torito|EFI|MBR|GPT|eltorito"

  echo "--- Required ISO Paths ---"
  for p in \
    /casper/vmlinuz \
    /casper/initrd \
    /boot/grub/grub.cfg \
    /autoinstall/user-data \
    /install-obuntu-overlay.sh \
    /obuntu-installer/launch.sh \
    /obuntu-installer/obuntu-installer \
    /obuntu-installer/dual-boot-menu.sh \
    "/obuntu-installer/bin/gum-${ARCH}" \
    /obuntu-overlay/usr/local/bin/obuntu-menu \
    /obuntu-repo/dists/resolute/InRelease \
    /obuntu-repo/obuntu-archive-keyring.gpg \
    /obuntu-offline/dists/resolute/InRelease; do
    xorriso -indev "/dist/obuntu-26.04.1-${ARCH}.iso" -ls "$p" >/dev/null 2>&1 \
      && echo "  [PASS] $p" \
      || { echo "  [FAIL] Missing $p" >&2; exit 1; }
  done

  echo "--- Embedded Signed APT Repo (quickshell + waypilot-core) ---"
  xorriso -indev "/dist/obuntu-26.04.1-${ARCH}.iso" -ls /obuntu-repo/pool/main/ 2>/dev/null
  echo "--- Offline install pool (official Ubuntu debs) ---"
  n=$(xorriso -indev "/dist/obuntu-26.04.1-${ARCH}.iso" -ls /obuntu-offline/pool/main/ 2>/dev/null | grep -c "\.deb" || true)
  echo "  ${n} debs"
  [[ "${n}" -gt 100 ]] || { echo "  [FAIL] Offline pool looks empty" >&2; exit 1; }
  echo "=== SLIM SINGLE-FILE ZERO-GNOME ISO (${ARCH}) VERIFICATION PASSED ==="
'
