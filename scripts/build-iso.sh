#!/usr/bin/env bash
# Builds a zero-GNOME bootable Obuntu ISO (installs fully offline from bundled packages) for
# either Intel/AMD 64-bit (amd64) or ARM 64-bit (arm64) from official Ubuntu 26.04.1 LTS.
# Usage: ./scripts/build-iso.sh [amd64|arm64] [desktop|server|netinstall]
# "server" is Obuntu without a desktop: obuntu-server-26.04.1-<arch>.iso.
# "netinstall" is the normal desktop from a small image: text installer, packages downloaded during the install.
set -euo pipefail

ARCH="${1:-amd64}"
EDITION="${2:-desktop}"
case "${EDITION}" in
  desktop) SUFFIX="" ;;
  server) SUFFIX="-server" ;;
  netinstall) SUFFIX="-netinstall" ;;
  *) echo "Unsupported edition: ${EDITION} (expected desktop, server or netinstall)" >&2; exit 1 ;;
esac
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

case "${ARCH}" in
  amd64)
    UBUNTU_ISO_NAME="ubuntu-26.04.1-live-server-amd64.iso"
    UBUNTU_ISO_SHA256="cc8a95cde20f6ced61a322420de00f10cc3c90ced545daa46cb9c1a117f1d927"
    UBUNTU_ISO_URL="https://releases.ubuntu.com/26.04/${UBUNTU_ISO_NAME}"
    VOLID="OBUNTU_26_04_1_AMD64"
    GUM_ARCH="x86_64"
    GUM_SHA256="d842e06d93dbed90af48cb8dd10698db6f22e331fc40346bb37bbc753109edc2"
    ;;
  arm64)
    UBUNTU_ISO_NAME="ubuntu-26.04.1-live-server-arm64.iso"
    UBUNTU_ISO_SHA256="af78753c94b924c85c4964c670692a853f7c80299a4064e317edad95462e3168"
    UBUNTU_ISO_URL="https://cdimage.ubuntu.com/ubuntu/releases/26.04/release/${UBUNTU_ISO_NAME}"
    VOLID="OBUNTU_26_04_1_ARM64"
    GUM_ARCH="arm64"
    GUM_SHA256="8ebf8b54ec1e8c81f2bb58b59ff9b70998186a4d11375f0cf357b80e0ccfa1d5"
    ;;
  *)
    echo "Unsupported architecture: ${ARCH} (expected amd64 or arm64)" >&2
    exit 1
    ;;
esac

CACHE_DIR="${ROOT_DIR}/build/cache"
REPO_DIR="${ROOT_DIR}/build/apt-repo"
OFFLINE_DIR="${ROOT_DIR}/build/offline-pool${SUFFIX}-${ARCH}"
DIST_DIR="${ROOT_DIR}/dist"
OUT_NAME="obuntu${SUFFIX}-26.04.1-${ARCH}.iso"
OUT_ISO="${DIST_DIR}/${OUT_NAME}"
[[ "${EDITION}" == server ]] && VOLID="${VOLID/OBUNTU_/OBUNTU_SERVER_}"
[[ "${EDITION}" == netinstall ]] && VOLID="${VOLID/OBUNTU_/OBUNTU_NET_}"

mkdir -p "${CACHE_DIR}" "${DIST_DIR}"

if [[ ! -f "${CACHE_DIR}/${UBUNTU_ISO_NAME}" ]]; then
  echo "[obuntu:${ARCH}] Downloading official ${UBUNTU_ISO_NAME}..."
  curl -fSL --retry 3 -C - -o "${CACHE_DIR}/${UBUNTU_ISO_NAME}" "${UBUNTU_ISO_URL}"
fi

echo "[obuntu:${ARCH}] Verifying official Ubuntu 26.04.1 LTS ISO SHA256..."
echo "${UBUNTU_ISO_SHA256}  ${CACHE_DIR}/${UBUNTU_ISO_NAME}" | sha256sum -c -

# Guided installer (iso/installer) + a pinned, checksummed static gum binary for its UI.
GUM_VERSION="2.0.2"
GUM_TARBALL="gum_${GUM_VERSION}_Linux_${GUM_ARCH}.tar.gz"
if [[ ! -f "${CACHE_DIR}/${GUM_TARBALL}" ]]; then
  echo "[obuntu:${ARCH}] Downloading gum ${GUM_VERSION} for the guided installer..."
  curl -fSL --retry 3 -o "${CACHE_DIR}/${GUM_TARBALL}" \
    "https://github.com/charmbracelet/gum/releases/download/v${GUM_VERSION}/${GUM_TARBALL}"
fi
echo "${GUM_SHA256}  ${CACHE_DIR}/${GUM_TARBALL}" | sha256sum -c -
INSTALLER_STAGE="${ROOT_DIR}/build/stage/obuntu-installer${SUFFIX}-${ARCH}"
rm -rf "${INSTALLER_STAGE}"
mkdir -p "${INSTALLER_STAGE}/bin"
cp -a "${ROOT_DIR}/iso/installer/." "${INSTALLER_STAGE}/"
tar -xzf "${CACHE_DIR}/${GUM_TARBALL}" -C "${INSTALLER_STAGE}/bin" --strip-components=1 \
  "gum_${GUM_VERSION}_Linux_${GUM_ARCH}/gum" "gum_${GUM_VERSION}_Linux_${GUM_ARCH}/LICENSE"
mv "${INSTALLER_STAGE}/bin/gum" "${INSTALLER_STAGE}/bin/gum-${ARCH}"
mv "${INSTALLER_STAGE}/bin/LICENSE" "${INSTALLER_STAGE}/bin/gum-LICENSE"
chmod 0755 "${INSTALLER_STAGE}/obuntu-installer" "${INSTALLER_STAGE}/obuntu-installer-gui" "${INSTALLER_STAGE}/launch.sh" "${INSTALLER_STAGE}/bin/gum-${ARCH}"

if [[ ! -f "${REPO_DIR}/dists/resolute/InRelease" ]]; then
  echo "[obuntu:${ARCH}] Signed APT repository missing; building multi-arch repo..."
  "${ROOT_DIR}/scripts/build-apt-repo.sh"
fi

# Official Ubuntu debs the provisioner needs, so the install also works with no internet.
if [[ "${EDITION}" == netinstall ]]; then
  mkdir -p "${OFFLINE_DIR}"   # stays empty: this ISO downloads instead
elif [[ ! -f "${OFFLINE_DIR}/dists/resolute/InRelease" ]]; then
  echo "[obuntu:${ARCH}] Offline install pool missing; bundling official Ubuntu packages..."
  UBUNTU_ISO_NAME="${UBUNTU_ISO_NAME}" "${ROOT_DIR}/scripts/build-offline-pool.sh" "${ARCH}" "${EDITION}"
fi

echo "[obuntu:${ARCH}] Repacking zero-GNOME Ubuntu 26.04.1 (${ARCH}) ISO with Secure Boot..."
rm -f "${OUT_ISO}" "${OUT_ISO}.sha256"

BASE_IMAGE="$("${ROOT_DIR}/scripts/base-image.sh")"
docker run --rm \
  -e "UBUNTU_ISO_NAME=${UBUNTU_ISO_NAME}" \
  -e "OUT_NAME=${OUT_NAME}" \
  -e "EDITION=${EDITION}" \
  -e "VOLID=${VOLID}" \
  -v "${CACHE_DIR}:/cache:ro" \
  -v "${REPO_DIR}:/obuntu-repo:ro" \
  -v "${OFFLINE_DIR}:/obuntu-offline:ro" \
  -v "${ROOT_DIR}/overlay:/obuntu-overlay:ro" \
  -v "${ROOT_DIR}/iso:/iso-src:ro" \
  -v "${INSTALLER_STAGE}:/obuntu-installer:ro" \
  -v "${ROOT_DIR}/scripts/install-obuntu-overlay.sh:/install-obuntu-overlay.sh:ro" \
  -v "${ROOT_DIR}/scripts/slim-iso-base.sh:/slim-iso-base.sh:ro" \
  -e "SQUASH_JOBS=${SQUASH_JOBS:-}" \
  -v "${DIST_DIR}:/dist" \
  "${BASE_IMAGE}" bash -lc '
    set -euo pipefail
    export DEBIAN_FRONTEND=noninteractive
    for i in 1 2 3 4 5; do apt-get -o Acquire::Retries=3 update -qq && break; echo "apt index retry $i" >&2; sleep 30; done
    apt-get install -y -qq --no-install-recommends xorriso >/dev/null

    # Strip unused offline /pool/restricted (headless nvidia-*-server drivers, ~930 MiB)
    # and large server-only /pool/main extras (llvm/zfs/openvswitch) so BOTH amd64 and arm64
    # ISOs stay as small as possible (they also carry the offline install pool in /obuntu-offline).
    STRIP_DIRS="/pool/restricted /pool/main/l/llvm-toolchain-21 /pool/main/z/zfs-linux /pool/main/o/openvswitch /pool/main/s/s390-tools"

    GRUB_CFG=/iso-src/grub/grub.cfg
    EDITION_MAP=()
    if [[ "${EDITION}" == server ]]; then
      GRUB_CFG=/iso-src/grub/grub-server.cfg
      echo server > /tmp/obuntu-edition
      EDITION_MAP=(-map /tmp/obuntu-edition /obuntu-edition)
    fi
    REPO=/obuntu-repo
    LAYER=casper/ubuntu-server-minimal.squashfs
    OFFLINE_MAP=(-map /obuntu-offline /obuntu-offline)
    if [[ "${EDITION}" == netinstall ]]; then
      GRUB_CFG=/iso-src/grub/grub-netinstall.cfg
      apt-get install -y -qq --no-install-recommends squashfs-tools python3 >/dev/null
      bash /slim-iso-base.sh "/cache/${UBUNTU_ISO_NAME}" /work-slim
      # The kernel is already in the base; the graphics and font packages come from Ubuntu.
      STRIP_DIRS+=" /pool/main/l/linux /pool/main/l/linux-signed /pool/main/l/linux-main-signed /pool/main/m/mesa /pool/main/x/xfonts-base"
      REPO=/tmp/obuntu-repo
      mkdir "${REPO}" && cp -a /obuntu-repo/{dists,pool,obuntu-archive-keyring.gpg} "${REPO}/"
      EDITION_MAP=(-map /work-slim/obuntu-netinstall /obuntu-netinstall -update /work-slim/ubuntu-server-minimal.squashfs "/${LAYER}")
      OFFLINE_MAP=()
    fi

    # casper-md5check checks every file listed in /md5sum.txt at boot: drop the
    # stripped files, refresh the replaced grub.cfg and add the Obuntu files.
    xorriso -osirrox on -indev "/cache/${UBUNTU_ISO_NAME}" -extract /md5sum.txt /tmp/md5sum.txt >/dev/null 2>&1 \
      || : > /tmp/md5sum.txt
    chmod u+w /tmp/md5sum.txt
    for d in ${STRIP_DIRS}; do
      grep -v -F "  .${d}/" /tmp/md5sum.txt > /tmp/md5sum.new || true
      mv /tmp/md5sum.new /tmp/md5sum.txt
    done
    grep -v -E "  \./(boot/grub/grub\.cfg|autoinstall/|obuntu-overlay/|obuntu-installer/|obuntu-repo/|obuntu-offline/|install-obuntu-overlay\.sh)" /tmp/md5sum.txt > /tmp/md5sum.new || true
    mv /tmp/md5sum.new /tmp/md5sum.txt
    echo "$(md5sum < "${GRUB_CFG}" | cut -d" " -f1)  ./boot/grub/grub.cfg" >> /tmp/md5sum.txt
    echo "$(md5sum < /install-obuntu-overlay.sh | cut -d" " -f1)  ./install-obuntu-overlay.sh" >> /tmp/md5sum.txt
    [[ "${EDITION}" != server ]] || echo "$(md5sum < /tmp/obuntu-edition | cut -d" " -f1)  ./obuntu-edition" >> /tmp/md5sum.txt
    if [[ "${EDITION}" == netinstall ]]; then
      grep -v -F "  ./${LAYER}" /tmp/md5sum.txt > /tmp/md5sum.new || true
      mv /tmp/md5sum.new /tmp/md5sum.txt
      echo "$(md5sum < /work-slim/ubuntu-server-minimal.squashfs | cut -d" " -f1)  ./${LAYER}" >> /tmp/md5sum.txt
      echo "$(md5sum < /work-slim/obuntu-netinstall | cut -d" " -f1)  ./obuntu-netinstall" >> /tmp/md5sum.txt
    fi
    for pair in /iso-src/autoinstall:autoinstall /obuntu-overlay:obuntu-overlay /obuntu-installer:obuntu-installer "${REPO}:obuntu-repo" ${OFFLINE_MAP[0]:+/obuntu-offline:obuntu-offline}; do
      (cd "${pair%%:*}" && find . -type f -exec md5sum {} +) | sed "s|  \./|  ./${pair#*:}/|" >> /tmp/md5sum.txt
    done

    xorriso \
      -indev "/cache/${UBUNTU_ISO_NAME}" \
      -outdev "/dist/${OUT_NAME}" \
      -volid "${VOLID}" \
      -boot_image any replay \
      -rm_r ${STRIP_DIRS} -- \
      -update "${GRUB_CFG}" "/boot/grub/grub.cfg" \
      -update "/tmp/md5sum.txt" "/md5sum.txt" \
      -map "/iso-src/autoinstall" "/autoinstall" \
      -map "/obuntu-overlay" "/obuntu-overlay" \
      -map "/obuntu-installer" "/obuntu-installer" \
      -map "${REPO}" "/obuntu-repo" \
      "${OFFLINE_MAP[@]}" \
      -map "/install-obuntu-overlay.sh" "/install-obuntu-overlay.sh" \
      "${EDITION_MAP[@]}" \
      -commit
  '

(cd "${DIST_DIR}" && sha256sum "${OUT_NAME}" > "${OUT_NAME}.sha256")
ls -lh --si "${OUT_ISO}" "${OUT_ISO}.sha256"
cat "${OUT_ISO}.sha256"
