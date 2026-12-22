#!/usr/bin/env bash
# Builds the signed offline APT pool that ships on the ISO as /obuntu-offline, so the
# autoinstall works with no internet. It holds the official Ubuntu 26.04 debs that
# install-obuntu-overlay.sh needs (plus their dependencies) which are NOT already part of
# the ISO's ubuntu-server-minimal base. The debs are byte-for-byte official Ubuntu; only the
# index (Packages/Release) is signed with the Obuntu archive key.
#
# Usage: ./scripts/build-offline-pool.sh [amd64|arm64] [desktop|server]
# Needs: build/apt-repo (scripts/build-apt-repo.sh), build/gpg/gnupg and the cached Ubuntu ISO.
set -euo pipefail

ARCH="${1:-amd64}"
EDITION="${2:-desktop}"
case "${EDITION}" in
  desktop) TIER=all; SUFFIX="" ;;
  server) TIER=server; SUFFIX="-server" ;;
  *) echo "Unsupported edition: ${EDITION} (desktop or server)" >&2; exit 1 ;;
esac
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CACHE_DIR="${ROOT_DIR}/build/cache"
REPO_DIR="${ROOT_DIR}/build/apt-repo"
KEY_DIR="${ROOT_DIR}/build/gpg"
OUT_DIR="${ROOT_DIR}/build/offline-pool${SUFFIX}-${ARCH}"
UBUNTU_ISO_NAME="${UBUNTU_ISO_NAME:-ubuntu-26.04.1-live-server-${ARCH}.iso}"

case "${ARCH}" in
  amd64) MIRROR="http://archive.ubuntu.com/ubuntu" ;;
  arm64) MIRROR="http://ports.ubuntu.com/ubuntu-ports" ;;
  *) echo "Unsupported architecture: ${ARCH}" >&2; exit 1 ;;
esac

for need in "${REPO_DIR}/dists/resolute/InRelease" "${KEY_DIR}/gnupg" "${CACHE_DIR}/${UBUNTU_ISO_NAME}"; do
  if [[ ! -e "${need}" ]]; then
    echo "ERROR: missing ${need} (run build-apt-repo.sh and fetch the Ubuntu ISO first)" >&2
    exit 1
  fi
done

rm -rf "${OUT_DIR}"
mkdir -p "${OUT_DIR}"
"${ROOT_DIR}/scripts/install-obuntu-overlay.sh" --print-packages "${ARCH}" all "${TIER}" > "${OUT_DIR}/.packages"

BASE_IMAGE="$("${ROOT_DIR}/scripts/base-image.sh")"
docker run --rm \
  -e "ARCH=${ARCH}" -e "MIRROR=${MIRROR}" -e "UBUNTU_ISO_NAME=${UBUNTU_ISO_NAME}" \
  -v "${CACHE_DIR}:/cache:ro" \
  -v "${REPO_DIR}:/obuntu-repo:ro" \
  -v "${KEY_DIR}:/gpg" \
  -v "${OUT_DIR}:/out" \
  "${BASE_IMAGE}" bash -lc '
    set -euo pipefail
    export DEBIAN_FRONTEND=noninteractive
    for i in 1 2 3 4 5; do apt-get -o Acquire::Retries=3 update -qq && break; echo "apt index retry $i" >&2; sleep 30; done
    apt-get install -y -qq --no-install-recommends xorriso apt-utils gnupg ca-certificates >/dev/null

    # 1. What the installer already lays down: the server-minimal layer manifest from the ISO.
    mkdir -p /work/iso
    # ubuntu-server-minimal is the autoinstall "source" id; its .manifest.full lists the whole layer
    # (the plain .manifest is only a diff against the layer below).
    manifest=ubuntu-server-minimal.manifest.full
    if ! xorriso -indev "/cache/${UBUNTU_ISO_NAME}" -ls "/casper/${manifest}" >/dev/null 2>&1; then
      echo "ERROR: /casper/${manifest} not found in ${UBUNTU_ISO_NAME}" >&2
      exit 1
    fi
    xorriso -osirrox on -indev "/cache/${UBUNTU_ISO_NAME}" -extract "/casper/${manifest}" /work/iso/base.manifest >/dev/null 2>&1
    echo "[offline-pool:${ARCH}] Base layer: ${manifest} ($(wc -l < /work/iso/base.manifest) packages)"

    # 2. A throwaway APT root for the target arch whose dpkg status = that base layer.
    root=/work/aptroot
    mkdir -p "${root}/etc/apt/sources.list.d" "${root}/etc/apt/preferences.d" "${root}/etc/apt/trusted.gpg.d" \
      "${root}/var/lib/apt/lists/partial" "${root}/var/cache/apt/archives/partial" "${root}/var/lib/dpkg"
    awk -v arch="${ARCH}" "NF>=2 && \$1 !~ /^(---|\\+\\+\\+|snap:)/ {
      split(\$1, a, \":\"); pkg=a[1]; pa=(a[2] != \"\" ? a[2] : arch);
      ma=(a[2] != \"\" ? \"Multi-Arch: same\n\" : \"\");
      printf \"Package: %s\nStatus: install ok installed\nVersion: %s\nArchitecture: %s\n%s\n\", pkg, \$2, pa, ma
    }" /work/iso/base.manifest > "${root}/var/lib/dpkg/status"

    cat > "${root}/etc/apt/sources.list.d/ubuntu.sources" <<EOF
Types: deb
URIs: ${MIRROR}
Suites: resolute resolute-updates resolute-security
Components: main restricted universe multiverse
Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg

Types: deb
URIs: file:/obuntu-repo
Suites: resolute
Components: main
Signed-By: /obuntu-repo/obuntu-archive-keyring.gpg
EOF
    # Same GNOME pin as the provisioner so the closure matches what really gets installed.
    cat > "${root}/etc/apt/preferences.d/99-obuntu-no-gnome" <<EOF
Package: ubuntu-desktop ubuntu-desktop-minimal ubuntu-session gnome-shell gdm3 mutter xubuntu-desktop xubuntu-desktop-minimal xubuntu-core xfce4 xfce4-session xfce4-panel xfwm4 xfdesktop4 lightdm
Pin: release *
Pin-Priority: -1
EOF

    APT=(apt-get -q -o "Dir=${root}" -o "Dir::State::status=${root}/var/lib/dpkg/status"
         -o "APT::Architecture=${ARCH}" -o "APT::Architectures::=${ARCH}"
         -o "Dir::Etc::trusted=/etc/apt/trusted.gpg" -o "Dir::Etc::trustedparts=/etc/apt/trusted.gpg.d"
         -o Debug::NoLocking=1 -o APT::Sandbox::User=root)
    "${APT[@]}" update
    mapfile -t pkgs < /out/.packages
    "${APT[@]}" install -y --download-only --no-install-recommends "${pkgs[@]}"

    # 3. Keep only official Ubuntu debs (obuntu-* / quickshell / waypilot-core come from /obuntu-repo).
    mkdir -p /out/pool/main
    shopt -s nullglob
    for deb in "${root}"/var/cache/apt/archives/*.deb; do
      cp "${deb}" /out/pool/main/
    done
    count=$(ls /out/pool/main | wc -l)
    if [[ "${count}" -eq 0 ]]; then
      echo "ERROR: no packages downloaded for the offline pool" >&2
      exit 1
    fi

    # 4. Index + sign with the Obuntu archive key (same key the ISO already trusts for /obuntu-repo).
    cd /out
    mkdir -p "dists/resolute/main/binary-${ARCH}"
    apt-ftparchive --arch "${ARCH}" packages pool/main > "dists/resolute/main/binary-${ARCH}/Packages"
    gzip -9kf "dists/resolute/main/binary-${ARCH}/Packages"
    cat > /tmp/aptftp.conf <<EOF
APT::FTPArchive::Release {
  Origin "Obuntu";
  Label "Obuntu Offline Install Pool";
  Suite "resolute";
  Codename "resolute";
  Architectures "${ARCH}";
  Components "main";
  Description "Official Ubuntu 26.04 LTS debs bundled on the Obuntu ISO for offline installs";
};
EOF
    apt-ftparchive -c /tmp/aptftp.conf release dists/resolute > dists/resolute/Release
    export GNUPGHOME=/gpg/gnupg
    gpg --batch --yes --default-key "security@obuntu.local" -abs -o dists/resolute/Release.gpg dists/resolute/Release
    gpg --batch --yes --default-key "security@obuntu.local" --clearsign -o dists/resolute/InRelease dists/resolute/Release
    rm -f /out/.packages
    echo "[offline-pool:${ARCH}] ${count} official Ubuntu debs, $(du -sh --si /out/pool | cut -f1) total"
  '
