#!/usr/bin/env bash
# Packages upstream Flea (github.com/thisisgm/flea, MIT) — fast native Rust/GPUI
# file manager — into a multi-arch Ubuntu 26.04 .deb (obuntu-flea_<ver>_<arch>.deb)
# from official GitHub release tarballs verified against pinned SHA-256 digests.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
FLEA_TAG="${FLEA_TAG:-v0.6.0}"
FLEA_VER="${FLEA_TAG#v}"
# A test build (v0.6.0-nightly.20261223.7) must sort before the finished 0.6.0: Debian does that with "~", never with "-"
FLEA_DEB_VER="${FLEA_VER/-/\~}"
FLEA_PKG_REV="${FLEA_PKG_REV:-1}"
OUT_DIR="${1:-${ROOT_DIR}/build/debs}"
mkdir -p "${OUT_DIR}"

# Pinned upstream SHASUMS256.txt digests for thisisgm/flea v0.6.0
FLEA_SHA256_AMD64="${FLEA_SHA256_AMD64:-8dbfb4e63e851ffc23d5bcf6cf4da22681aeab6113128d4702e21f39afa66927}"
FLEA_SHA256_ARM64="${FLEA_SHA256_ARM64:-9068b76b596bb39b6b92e906c8cec90e5d429f7de0e536872f1e5ba45a9b639d}"

raw_arch="${FLEA_ARCH:-$(dpkg --print-architecture 2>/dev/null || uname -m)}"
case "${raw_arch}" in
  amd64|x86_64)
    DEB_ARCH="amd64"
    UPSTREAM_ARCH="x86_64"
    EXPECTED_SHA="${FLEA_SHA256_AMD64}"
    ;;
  arm64|aarch64)
    DEB_ARCH="arm64"
    UPSTREAM_ARCH="aarch64"
    EXPECTED_SHA="${FLEA_SHA256_ARM64}"
    ;;
  *)
    echo "[obuntu] Unsupported architecture for obuntu-flea: ${raw_arch}" >&2
    exit 1
    ;;
esac

TARBALL="flea-${FLEA_TAG}-linux-${UPSTREAM_ARCH}.tar.gz"
URL="https://github.com/thisisgm/flea/releases/download/${FLEA_TAG}/${TARBALL}"

WORK="$(mktemp -d)"
trap 'rm -rf "${WORK}"' EXIT

echo "[obuntu] Fetching ${TARBALL} from thisisgm/flea (${FLEA_TAG})..."
for i in 1 2 3 4 5; do
  if curl -fsSL --retry 3 --retry-delay 2 -o "${WORK}/${TARBALL}" "${URL}"; then
    break
  fi
  if [[ "$i" -eq 5 ]]; then
    echo "ERROR: failed to download ${URL}" >&2
    exit 1
  fi
  sleep 5
done

ACTUAL_SHA="$(sha256sum "${WORK}/${TARBALL}" | awk '{print $1}')"
if [[ "${ACTUAL_SHA}" != "${EXPECTED_SHA}" ]]; then
  echo "ERROR: SHA-256 mismatch for ${TARBALL}!" >&2
  echo "  expected: ${EXPECTED_SHA}" >&2
  echo "  actual:   ${ACTUAL_SHA}" >&2
  exit 1
fi

tar -xzf "${WORK}/${TARBALL}" -C "${WORK}"
SRC="${WORK}/flea-${FLEA_VER}-linux-${UPSTREAM_ARCH}"
if [[ ! -d "${SRC}" ]]; then
  SRC="$(find "${WORK}" -mindepth 1 -maxdepth 1 -type d | head -n 1)"
fi
if [[ ! -x "${SRC}/flea" || ! -x "${SRC}/flea-gui" ]]; then
  echo "ERROR: extracted tarball missing flea/flea-gui binaries in ${SRC}" >&2
  exit 1
fi

PKG="${WORK}/pkg"
mkdir -p \
  "${PKG}/DEBIAN" \
  "${PKG}/usr/bin" \
  "${PKG}/usr/lib/flea" \
  "${PKG}/usr/share/applications" \
  "${PKG}/usr/share/dbus-1/services" \
  "${PKG}/usr/share/xdg-desktop-portal/portals" \
  "${PKG}/usr/share/metainfo" \
  "${PKG}/usr/share/icons/hicolor/scalable/apps" \
  "${PKG}/usr/share/doc/obuntu-flea" \
  "${PKG}/usr/share/flea/i18n"

# Binaries
install -Dm755 "${SRC}/flea" "${PKG}/usr/bin/flea"
install -Dm755 "${SRC}/flea-gui" "${PKG}/usr/bin/flea-gui"

# Helpers (GIO SMB/SFTP/WebDAV auth, UDisks2 volumes/flasher, FileChooser portal, FileManager1, MPRIS)
install -Dm755 "${SRC}/tools/flea-gio-auth" "${PKG}/usr/lib/flea/flea-gio-auth"
install -Dm755 "${SRC}/tools/flea-udisks" "${PKG}/usr/lib/flea/flea-udisks"
install -Dm755 "${SRC}/tools/flea-portal" "${PKG}/usr/lib/flea/flea-portal"
install -Dm755 "${SRC}/tools/flea-filemanager1" "${PKG}/usr/lib/flea/flea-filemanager1"
install -Dm755 "${SRC}/tools/flea-mpris" "${PKG}/usr/lib/flea/flea-mpris"
for py in "${SRC}"/tools/*.py; do
  [[ -f "${py}" ]] && install -Dm644 "${py}" "${PKG}/usr/lib/flea/$(basename "${py}")"
done

# Desktop entry, D-Bus services, FileChooser portal, icons, metainfo, licenses
install -Dm644 "${SRC}/packaging/com.thisisgm.flea.desktop" "${PKG}/usr/share/applications/com.thisisgm.flea.desktop"
install -Dm644 "${SRC}/packaging/com.thisisgm.flea.FileManager1.service" "${PKG}/usr/share/dbus-1/services/com.thisisgm.flea.FileManager1.service"
install -Dm644 "${SRC}/packaging/org.freedesktop.impl.portal.desktop.flea.service" "${PKG}/usr/share/dbus-1/services/org.freedesktop.impl.portal.desktop.flea.service"
install -Dm644 "${SRC}/packaging/flea.portal" "${PKG}/usr/share/xdg-desktop-portal/portals/flea.portal"
install -Dm644 "${SRC}/packaging/com.thisisgm.flea.metainfo.xml" "${PKG}/usr/share/metainfo/com.thisisgm.flea.metainfo.xml"
install -Dm644 "${SRC}/packaging/com.thisisgm.flea.svg" "${PKG}/usr/share/icons/hicolor/scalable/apps/com.thisisgm.flea.svg"
install -Dm644 "${SRC}/packaging/com.thisisgm.flea-logo.svg" "${PKG}/usr/share/icons/hicolor/scalable/apps/com.thisisgm.flea-logo.svg"
install -Dm644 "${SRC}/LICENSE" "${PKG}/usr/share/doc/obuntu-flea/LICENSE"
install -Dm644 "${SRC}/THIRD-PARTY-LICENSES.txt" "${PKG}/usr/share/doc/obuntu-flea/THIRD-PARTY-LICENSES.txt"

# Translations (50 languages)
for catalog in "${SRC}"/i18n/*/flea.json; do
  [[ -f "${catalog}" ]] || continue
  lang="$(basename "$(dirname "${catalog}")")"
  install -Dm644 "${catalog}" "${PKG}/usr/share/flea/i18n/${lang}/flea.json"
done

# Optional shelf & UI data assets (if present in tarball)
if [[ -d "${SRC}/shelf" ]]; then
  mkdir -p "${PKG}/usr/share/flea/shelf"
  cp -a "${SRC}/shelf/." "${PKG}/usr/share/flea/shelf/"
fi
if [[ -d "${SRC}/ui" ]]; then
  mkdir -p "${PKG}/usr/share/flea/ui"
  cp -a "${SRC}/ui/." "${PKG}/usr/share/flea/ui/"
fi

# Cloud drives and icon packs that come with Flea (0.6 and later): added from its settings, off until then
if [[ -f "${SRC}/packaging/install-bundled-plugins.sh" && -d "${SRC}/examples/plugins" ]]; then
  sh "${SRC}/packaging/install-bundled-plugins.sh" "${SRC}/examples/plugins" "${PKG}/usr/share/flea/plugins"
fi

# AirDrop (0.6 and later): off until switched on in Settings > Plugins. Its radio service runs only while AirDrop is in use
# (D-Bus starts it on demand; nothing is enabled at start-up).
if [[ -x "${SRC}/flea-airdrop" && -x "${SRC}/flea-airdropd" ]]; then
  AD="${SRC}/packaging/airdrop"
  install -Dm755 "${SRC}/flea-airdrop" "${PKG}/usr/bin/flea-airdrop"
  install -Dm755 "${SRC}/flea-airdropd" "${PKG}/usr/lib/flea/flea-airdropd"
  install -Dm644 "${AD}/flea-airdropd.service" -t "${PKG}/usr/lib/systemd/system"
  install -Dm644 "${AD}/com.thisisgm.flea.AirDrop.conf" -t "${PKG}/usr/share/dbus-1/system.d"
  install -Dm644 "${AD}/com.thisisgm.flea.AirDrop.service" -t "${PKG}/usr/share/dbus-1/system-services"
  install -Dm644 "${AD}/com.thisisgm.flea.airdrop.policy" -t "${PKG}/usr/share/polkit-1/actions"
  install -Dm644 "${AD}/10-flea-awdl0.link" -t "${PKG}/usr/lib/systemd/network"
  install -Dm644 "${AD}/90-flea-airdrop-unmanaged.conf" -t "${PKG}/usr/lib/NetworkManager/conf.d"
fi

SIZE_KB="$(du -sk "${PKG}" | awk '{print $1}')"

cat > "${PKG}/DEBIAN/control" <<EOF
Package: obuntu-flea
Version: ${FLEA_DEB_VER}-${FLEA_PKG_REV}
Section: utils
Priority: optional
Architecture: ${DEB_ARCH}
Installed-Size: ${SIZE_KB}
Provides: flea
Maintainer: Obuntu <security@obuntu.local>
Homepage: https://github.com/thisisgm/flea
Depends: expect, gvfs-backends, gvfs-fuse, udisks2, wl-clipboard, xdg-utils, python3, python3-gi, libxcb1, libfontconfig1, libxkbcommon0, libxkbcommon-x11-0
Recommends: sshfs, libturbojpeg0, libheif1, poppler-utils, ffmpegthumbnailer, bubblewrap, ripgrep, jq, bat
Description: Fast native Rust/GPUI file manager for Obuntu (upstream Flea)
 Flea (github.com/thisisgm/flea, MIT) packaged for Ubuntu 26.04 LTS / Obuntu.
 Includes list, columns, grid, dual-pane and TUI views, Quick Look previews,
 tags, instant search, archive extract/compress, USB image flasher, FileChooser
 portal, and GVFS SMB/SFTP/FTPS/WebDAV/NFS/Taildrop network sharing.
EOF

cat > "${PKG}/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
# Upstream Flea's GVFS FUSE bridge falls back to /usr/lib/gvfsd-fuse (Arch path),
# whereas Ubuntu 26.04 ships gvfsd-fuse at /usr/libexec/gvfsd-fuse.
if [ ! -e /usr/lib/gvfsd-fuse ] && [ -x /usr/libexec/gvfsd-fuse ]; then
  ln -s /usr/libexec/gvfsd-fuse /usr/lib/gvfsd-fuse
fi
if [ -d /run/systemd/system ]; then
  systemctl daemon-reload || true          # the AirDrop service, started on demand only
fi
# Receiving over AirDrop: one port, only on AirDrop's own direct link, which exists only while it is in use
if [ -x /usr/lib/flea/flea-airdropd ] && command -v ufw >/dev/null 2>&1; then
  ufw allow in on awdl0 proto tcp from fe80::/10 to any port 8770 comment 'AirDrop (Flea)' >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database -q /usr/share/applications || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor || true
fi
exit 0
EOF
chmod 0755 "${PKG}/DEBIAN/postinst"

cat > "${PKG}/DEBIAN/prerm" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = "remove" ] && command -v ufw >/dev/null 2>&1; then
  ufw delete allow in on awdl0 proto tcp from fe80::/10 to any port 8770 >/dev/null 2>&1 || true
fi
if [ "$1" = "remove" ] && [ -L /usr/lib/gvfsd-fuse ]; then
  if [ "$(readlink /usr/lib/gvfsd-fuse 2>/dev/null || true)" = "/usr/libexec/gvfsd-fuse" ]; then
    rm -f /usr/lib/gvfsd-fuse
  fi
fi
exit 0
EOF
chmod 0755 "${PKG}/DEBIAN/prerm"

# Enforce strict 0755 on directories and strip group/other write bits (CE+ hygiene)
find "${PKG}" -type d -exec chmod 0755 {} +
chmod -R go-w "${PKG}"

OUT_DEB="${OUT_DIR}/obuntu-flea_${FLEA_DEB_VER}-${FLEA_PKG_REV}_${DEB_ARCH}.deb"
dpkg-deb --root-owner-group --build "${PKG}" "${OUT_DEB}" >/dev/null
ls -lh "${OUT_DEB}"
