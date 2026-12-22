#!/usr/bin/env bash
# Add the signed "resolute-security-backports" suite to an APT repo tree.
#
#   assemble-suite.sh <repo-dir> <backports-dir> [signing-key-uid]
#
# <backports-dir> holds what build-backport.sh produced for every APPROVED recipe
# (.deb + .dsc + .debian.tar.* + .orig.tar.*). Runs where build-apt-repo.sh runs (inside its
# ubuntu:26.04 container, after the main suite, with the same GNUPGHOME), so the suite is
# signed by the same Obuntu archive key.
#
# The Release file says NotAutomatic/ButAutomaticUpgrades, and the client-side pin
# (/etc/apt/preferences.d/60-obuntu-security-backports) gives priority 1 to everything in
# this suite except the allow-listed binaries; together, apt only ever takes the exact
# packages we meant, and only while their version beats Ubuntu's.
set -euo pipefail
REPO="${1:?repo dir}"
BP="${2:?backports dir}"
KEY="${3:-security@obuntu.local}"
SUITE=resolute-security-backports

shopt -s nullglob
debs=("$BP"/*.deb)
if [[ ${#debs[@]} -eq 0 ]]; then
  echo "[security-backports] no approved backports; suite not generated"
  exit 0
fi

rm -rf "$REPO/pool/security-backports" "$REPO/dists/$SUITE"
mkdir -p "$REPO/pool/security-backports" \
  "$REPO/dists/$SUITE/main/binary-amd64" "$REPO/dists/$SUITE/main/binary-arm64" \
  "$REPO/dists/$SUITE/main/source"
# Binaries plus full source (the libraries are (L)GPL: source must be offered alongside).
cp -a "$BP"/*.deb "$BP"/*.dsc "$BP"/*.debian.tar.* "$BP"/*.orig.tar.* "$BP"/*.orig-*.tar.* "$REPO/pool/security-backports/" 2>/dev/null || true
bash "$(dirname "${BASH_SOURCE[0]}")/restore-source-names.sh" "$REPO/pool/security-backports"

cd "$REPO"
for arch in amd64 arm64; do
  apt-ftparchive --arch "$arch" packages pool/security-backports > "dists/$SUITE/main/binary-$arch/Packages"
  gzip -9kf "dists/$SUITE/main/binary-$arch/Packages"
done
apt-ftparchive sources pool/security-backports > "dists/$SUITE/main/source/Sources"
gzip -9kf "dists/$SUITE/main/source/Sources"
# The source has to be on offer with the packages built from it: stop when one is missing from the index.
dscs=(pool/security-backports/*.dsc)
[[ "$(grep -c '^Package: ' "dists/$SUITE/main/source/Sources")" == "${#dscs[@]}" ]] \
  || { echo "[security-backports] a .dsc is missing from the source index (see the errors above)" >&2; exit 1; }

cat > /tmp/aptftp-secbp.conf <<EOF
APT::FTPArchive::Release {
  Origin "Obuntu";
  Label "Obuntu Security Backports";
  Suite "$SUITE";
  Codename "$SUITE";
  Architectures "amd64 arm64 source";
  Components "main";
  Description "Obuntu-signed security backports for a few Ubuntu 26.04 universe packages whose fixes Ubuntu ships only in Ubuntu Pro. Rebuilt from Debian/upstream fixes; superseded automatically by any Ubuntu update.";
};
EOF
apt-ftparchive -c /tmp/aptftp-secbp.conf release "dists/$SUITE" > "dists/$SUITE/Release.tmp"
# apt-ftparchive has no option for these two fields.
{ cat "dists/$SUITE/Release.tmp"; echo "NotAutomatic: yes"; echo "ButAutomaticUpgrades: yes"; } > "dists/$SUITE/Release"
rm -f "dists/$SUITE/Release.tmp"
gpg --batch --yes --default-key "$KEY" -abs -o "dists/$SUITE/Release.gpg" "dists/$SUITE/Release"
gpg --batch --yes --default-key "$KEY" --clearsign -o "dists/$SUITE/InRelease" "dists/$SUITE/Release"
echo "[security-backports] $SUITE: $(grep -c '^Package:' "dists/$SUITE/main/binary-amd64/Packages") amd64 packages"
