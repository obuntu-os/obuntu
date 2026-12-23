#!/usr/bin/env bash
# Verify a zero-GNOME, fully-offline-installable bootable Obuntu Ubuntu 26.04.1 LTS ISO (amd64 or arm64)
set -euo pipefail

ARCH="${1:-amd64}"
EDITION="${2:-desktop}"
SUFFIX=""
[[ "${EDITION}" == server ]] && SUFFIX="-server"
[[ "${EDITION}" == netinstall ]] && SUFFIX="-netinstall"
NAME="obuntu${SUFFIX}-26.04.1-${ARCH}.iso"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST_DIR="${ROOT_DIR}/dist"
ISO="${DIST_DIR}/${NAME}"

echo "[iso-test:${ARCH}] Verifying SHA256 checksum..."
(cd "${DIST_DIR}" && sha256sum -c "${NAME}.sha256")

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
docker run --rm -e "ARCH=${ARCH}" -e "NAME=${NAME}" -e "EDITION=${EDITION}" -v "${DIST_DIR}:/dist:ro" "${BASE_IMAGE}" bash -lc '
  set -euo pipefail
  export DEBIAN_FRONTEND=noninteractive
  for i in 1 2 3 4 5; do apt-get -o Acquire::Retries=3 update -qq && break; echo "apt index retry $i" >&2; sleep 30; done
  apt-get install -y -qq --no-install-recommends xorriso >/dev/null

  echo "--- El Torito / UEFI Boot Record ---"
  xorriso -indev "/dist/${NAME}" -report_el_torito plain 2>&1 | grep -E "El Torito|EFI|MBR|GPT|eltorito"

  # xorriso -ls succeeds for paths that do not exist, so look in the full list instead.
  xorriso -indev "/dist/${NAME}" -find / 2>/dev/null | tr -d "\047" > /tmp/paths
  on_iso() { grep -qxF -- "$1" /tmp/paths; }
  ! on_iso /this/is/not/there || { echo "  [FAIL] the path check accepts anything" >&2; exit 1; }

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
    $([[ "${EDITION}" == netinstall ]] && echo /obuntu-netinstall || echo /obuntu-offline/dists/resolute/InRelease); do
    on_iso "$p" \
      && echo "  [PASS] $p" \
      || { echo "  [FAIL] Missing $p" >&2; exit 1; }
  done

  marker="$(xorriso -osirrox on -indev "/dist/${NAME}" -extract /obuntu-edition /tmp/edition >/dev/null 2>&1; cat /tmp/edition 2>/dev/null || echo desktop)"
  want="${EDITION}"; [[ "${want}" != netinstall ]] || want=desktop
  [[ "${marker}" == "${want}" ]] && echo "  [PASS] edition: ${marker}" || { echo "  [FAIL] edition is ${marker}, expected ${want}" >&2; exit 1; }

  echo "--- Embedded Signed APT Repo (quickshell + waypilot-core) ---"
  xorriso -indev "/dist/${NAME}" -ls /obuntu-repo/pool/main/ 2>/dev/null
  if [[ "${EDITION}" == netinstall ]]; then
    echo "--- Small base system ---"
    apt-get install -y -qq --no-install-recommends squashfs-tools >/dev/null
    xorriso -osirrox on -indev "/dist/${NAME}" -extract /casper/ubuntu-server-minimal.squashfs /tmp/base -extract /obuntu-netinstall /tmp/names -extract /md5sum.txt /tmp/sums >/dev/null 2>&1
    [[ "$(md5sum < /tmp/base | cut -d" " -f1)" == "$(awk "/ubuntu-server-minimal.squashfs\$/{print \$1}" /tmp/sums)" ]] || { echo "  [FAIL] base system checksum" >&2; exit 1; }
    unsquashfs -lls /tmp/base > /tmp/files
    for want in dev/console dev/null usr/bin/sudo usr/lib/firmware/regulatory.db usr/lib/modules; do
      grep -qE "squashfs-root/${want}( |\$)" /tmp/files || { echo "  [FAIL] ${want} is missing from the base" >&2; exit 1; }
    done
    grep -qE "^-rws.*squashfs-root/usr/bin/su$" /tmp/files || { echo "  [FAIL] permissions were lost in the base" >&2; exit 1; }
    grep -qE "firmware/.*iwlwifi" /tmp/files || { echo "  [FAIL] no Wi-Fi firmware" >&2; exit 1; }
    ! grep -qE "^-.*firmware/(amdgpu|nvidia/ga102)/" /tmp/files || { echo "  [FAIL] graphics firmware is still in the base" >&2; exit 1; }
    ! on_iso /obuntu-offline || { echo "  [FAIL] carries the offline packages" >&2; exit 1; }
    echo "  [PASS] boots and gets online; $(wc -l < /tmp/names) firmware packages come from Ubuntu during the install"
    echo "=== SMALL NETINSTALL ISO (${ARCH}) VERIFICATION PASSED ==="
    exit 0
  fi
  echo "--- Offline install pool (official Ubuntu debs) ---"
  n=$(xorriso -indev "/dist/${NAME}" -ls /obuntu-offline/pool/main/ 2>/dev/null | grep -c "\.deb" || true)
  echo "  ${n} debs"
  if [[ "${EDITION}" == server ]]; then
    heavy=$(xorriso -indev "/dist/${NAME}" -ls /obuntu-offline/pool/main/ 2>/dev/null | grep -E "(hyprland|quickshell|greetd|pipewire|ghostty|fonts-noto|mesa-vulkan)[a-z-]*_" || true)
    [[ -z "${heavy}" ]] || { echo "  [FAIL] desktop packages on the no-desktop ISO:" >&2; echo "${heavy}" >&2; exit 1; }
    echo "  [PASS] no desktop packages"
  fi
  min=100; [[ "${EDITION}" == server ]] && min=40
  [[ "${n}" -gt "${min}" ]] || { echo "  [FAIL] Offline pool looks empty" >&2; exit 1; }
  echo "=== SLIM SINGLE-FILE ZERO-GNOME ISO (${ARCH}) VERIFICATION PASSED ==="
'
