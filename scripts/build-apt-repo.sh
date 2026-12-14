#!/usr/bin/env bash
# Generate a multi-arch (amd64 + arm64) GPG-signed APT repository (Ubuntu 26.04 resolute)
# shipping ONLY quickshell & waypilot-core (all other software comes straight from official Ubuntu 26.04 LTS repos)
# plus a signed overlay tarball for instant upstream config updates.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DEBS_DIR="${ROOT_DIR}/build/debs"
REPO_DIR="${ROOT_DIR}/build/apt-repo"
KEY_DIR="${ROOT_DIR}/build/gpg"

mkdir -p "${REPO_DIR}" "${KEY_DIR}"

tar -czf "${REPO_DIR}/obuntu-overlay.tar.gz" -C "${ROOT_DIR}" overlay

if [[ -n "${OBUNTU_GPG_PRIVATE_KEY:-}" ]]; then
  printf '%s\n' "${OBUNTU_GPG_PRIVATE_KEY}" > "${KEY_DIR}/ci-signing.key"
  chmod 0600 "${KEY_DIR}/ci-signing.key"
fi

docker run --rm \
  -v "${DEBS_DIR}:/debs:ro" \
  -v "${REPO_DIR}:/repo" \
  -v "${ROOT_DIR}/site:/site:ro" \
  -v "${KEY_DIR}:/gpg" \
  ubuntu:26.04 bash -lc '
    set -euo pipefail
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq
    apt-get install -y -qq --no-install-recommends apt-utils gnupg >/dev/null

    export GNUPGHOME=/gpg/gnupg
    mkdir -p "$GNUPGHOME"
    chmod 700 "$GNUPGHOME"

    if [[ -s /gpg/ci-signing.key ]]; then
      gpg --batch --import /gpg/ci-signing.key || base64 -d /gpg/ci-signing.key | gpg --batch --import
      rm -f /gpg/ci-signing.key
    fi

    if ! gpg --list-secret-keys "security@obuntu.local" >/dev/null 2>&1; then
      cat > /tmp/gpg-batch <<EOF
%no-protection
Key-Type: RSA
Key-Length: 4096
Name-Real: Obuntu APT Release Signing Key
Name-Email: security@obuntu.local
Expire-Date: 2y
%commit
EOF
      gpg --batch --gen-key /tmp/gpg-batch
    fi

    gpg --armor --export "security@obuntu.local" > /repo/obuntu-archive-keyring.asc
    gpg --export "security@obuntu.local" > /repo/obuntu-archive-keyring.gpg
    gpg --batch --yes --default-key "security@obuntu.local" --detach-sign --armor -o /repo/obuntu-overlay.tar.gz.asc /repo/obuntu-overlay.tar.gz

    rm -rf /repo/pool /repo/dists
    mkdir -p /repo/pool/main \
      /repo/dists/resolute/main/binary-amd64 \
      /repo/dists/resolute/main/binary-arm64

    shopt -s nullglob
    qs_debs=(/debs/quickshell_*.deb)
    wp_debs=(/debs/waypilot-core_*.deb)
    if [[ ${#qs_debs[@]} -eq 0 ]]; then
      echo "ERROR: no quickshell_*.deb packages found in /debs" >&2
      exit 1
    fi
    if [[ ${#wp_debs[@]} -eq 0 ]]; then
      echo "ERROR: no waypilot-core_*.deb packages found in /debs" >&2
      exit 1
    fi
    cp -a "${qs_debs[@]}" "${wp_debs[@]}" /repo/pool/main/

    cd /repo
    apt-ftparchive --arch amd64 packages pool/main > dists/resolute/main/binary-amd64/Packages
    gzip -9kf dists/resolute/main/binary-amd64/Packages
    apt-ftparchive --arch arm64 packages pool/main > dists/resolute/main/binary-arm64/Packages
    gzip -9kf dists/resolute/main/binary-arm64/Packages

    cat > /tmp/aptftp.conf <<EOF
APT::FTPArchive::Release {
  Origin "Obuntu";
  Label "Obuntu";
  Suite "resolute";
  Codename "resolute";
  Architectures "amd64 arm64";
  Components "main";
  Description "Obuntu Multi-Arch Signed Upstream APT Repository (Quickshell & waypilot-core for Official Ubuntu 26.04 LTS)";
};
EOF

    apt-ftparchive -c /tmp/aptftp.conf release dists/resolute > dists/resolute/Release
    gpg --batch --yes --default-key "security@obuntu.local" -abs -o dists/resolute/Release.gpg dists/resolute/Release
    gpg --batch --yes --default-key "security@obuntu.local" --clearsign -o dists/resolute/InRelease dists/resolute/Release

    # Marketing landing page (site/index.html) doubles as the APT repo front page
    cp /site/index.html /repo/index.html

    echo "[apt-repo] Multi-arch (amd64 + arm64) signed APT repository generated in /repo"
    ls -la /repo/pool/main/ /repo/dists/resolute/
  '
