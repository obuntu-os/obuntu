#!/usr/bin/env bash
# Generate a multi-arch (amd64 + arm64) GPG-signed APT repository (Ubuntu 26.04 resolute)
# shipping Obuntu's own APT packages (obuntu-core, obuntu-desktop, obuntu-security, obuntu-ai,
# obuntu-phone [optional], obuntu-workstation) plus compiled quickshell & waypilot-core. All base OS & security packages
# stay 100% genuine official Ubuntu 26.04 LTS.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DEBS_DIR="${ROOT_DIR}/build/debs"
REPO_DIR="${ROOT_DIR}/build/apt-repo"
KEY_DIR="${ROOT_DIR}/build/gpg"

mkdir -p "${REPO_DIR}" "${KEY_DIR}" "${DEBS_DIR}" "${ROOT_DIR}/build/security-backports/published"

# Build the 6 signed-ready obuntu-* Debian packages directly from overlay/
"${ROOT_DIR}/scripts/build-obuntu-debs.sh" "${DEBS_DIR}"

tar -czf "${REPO_DIR}/obuntu-overlay.tar.gz" -C "${ROOT_DIR}" overlay

if [[ -z "${OBUNTU_GPG_PRIVATE_KEY:-}" && "${GITHUB_ACTIONS:-}" == "true" && "${GITHUB_EVENT_NAME:-}" != "pull_request" ]]; then
  echo "ERROR: OBUNTU_GPG_PRIVATE_KEY is not set; refusing to sign the published repo with a throwaway key." >&2
  exit 1
fi
if [[ -n "${OBUNTU_GPG_PRIVATE_KEY:-}" ]]; then
  printf '%s\n' "${OBUNTU_GPG_PRIVATE_KEY}" > "${KEY_DIR}/ci-signing.key"
  chmod 0600 "${KEY_DIR}/ci-signing.key"
fi

BASE_IMAGE="$("${ROOT_DIR}/scripts/base-image.sh")"
docker run --rm \
  -v "${DEBS_DIR}:/debs:ro" \
  -v "${REPO_DIR}:/repo" \
  -v "${ROOT_DIR}/site:/site:ro" \
  -v "${KEY_DIR}:/gpg" \
  -v "${ROOT_DIR}/build/security-backports/published:/secbp:ro" \
  -v "${ROOT_DIR}/scripts/security-backports:/sb:ro" \
  "${BASE_IMAGE}" bash -lc '
    set -euo pipefail
    export DEBIAN_FRONTEND=noninteractive
    for i in 1 2 3 4 5; do apt-get -o Acquire::Retries=3 update -qq && break; echo "apt index retry $i" >&2; sleep 30; done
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
    ob_debs=(/debs/obuntu-*.deb)
    if [[ ${#qs_debs[@]} -eq 0 ]]; then
      echo "ERROR: no quickshell_*.deb packages found in /debs" >&2
      exit 1
    fi
    if [[ ${#wp_debs[@]} -eq 0 ]]; then
      echo "ERROR: no waypilot-core_*.deb packages found in /debs" >&2
      exit 1
    fi
    # obuntu-ai-studio (optional native AI window) is picked up by the obuntu-*.deb glob.
    as_debs=(/debs/obuntu-ai-studio_*.deb)
    if [[ ${#as_debs[@]} -eq 0 ]]; then
      echo "WARNING: no obuntu-ai-studio_*.deb in /debs; the optional Obuntu AI window will not be in this repo" >&2
    fi
    gl_debs=(/debs/obuntu-gliff_*.deb)   # optional Gliff remote desktop (amd64 only)
    if [[ ${#gl_debs[@]} -eq 0 ]]; then
      echo "WARNING: no obuntu-gliff_*.deb in /debs; the optional Gliff remote desktop will not be in this repo" >&2
    fi
    mac_debs=(/debs/obuntu-mac_*.deb)   # optional Mac app compatibility (amd64 only)
    if [[ ${#mac_debs[@]} -eq 0 ]]; then
      echo "WARNING: no obuntu-mac_*.deb in /debs; optional Mac app compatibility will not be in this repo" >&2
    fi
    s1_debs=(/debs/obuntu-s1_*.deb)
    if [[ ${#s1_debs[@]} -eq 0 ]]; then
      echo "WARNING: no obuntu-s1_*.deb in /debs; the on-device command model runner will not be in this repo" >&2
    fi
    # obuntu-doctor (native Doctor) is a hard Depends of obuntu-core, so a repo without it could not install obuntu-core.
    # The obuntu-*.deb glob above already picks it up; the explicit check is there to fail loudly when it is missing.
    doc_debs=(/debs/obuntu-doctor_*.deb)
    if [[ ${#doc_debs[@]} -eq 0 ]]; then
      echo "ERROR: no obuntu-doctor_*.deb in /debs (obuntu-core depends on it; build it with scripts/build-ai-studio-deb.sh)" >&2
      exit 1
    fi
    flea_debs=(/debs/obuntu-flea_*.deb)
    if [[ ${#flea_debs[@]} -eq 0 ]]; then
      echo "WARNING: no obuntu-flea_*.deb in /debs; Flea file manager will not be in this repo (build it with scripts/build-flea-deb.sh)" >&2
    fi
    phone_debs=(/debs/obuntu-phone_*.deb)
    if [[ ${#phone_debs[@]} -eq 0 ]]; then
      echo "ERROR: no obuntu-phone_*.deb in /debs (build it with scripts/build-obuntu-debs.sh)" >&2
      exit 1
    fi
    if [[ ${#ob_debs[@]} -lt 6 ]]; then
      echo "ERROR: expected at least 6 obuntu-*.deb packages in /debs, found ${#ob_debs[@]}" >&2
      exit 1
    fi
    cp -a "${qs_debs[@]}" "${wp_debs[@]}" "${ob_debs[@]}" /repo/pool/main/   # ob_debs includes obuntu-ai-studio, obuntu-s1 and obuntu-doctor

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
  Description "Obuntu Multi-Arch Signed Upstream APT Repository (obuntu-* workstation packages, Quickshell & waypilot-core for Official Ubuntu 26.04 LTS)";
};
EOF

    apt-ftparchive -c /tmp/aptftp.conf release dists/resolute > dists/resolute/Release
    gpg --batch --yes --default-key "security@obuntu.local" -abs -o dists/resolute/Release.gpg dists/resolute/Release
    gpg --batch --yes --default-key "security@obuntu.local" --clearsign -o dists/resolute/InRelease dists/resolute/Release

    # Optional pinned suite with human-approved security backports (none yet = skipped)
    bash /sb/assemble-suite.sh /repo /secbp "security@obuntu.local"

    # Marketing landing page (site/index.html) doubles as the APT repo front page
    cp /site/index.html /repo/index.html

    echo "[apt-repo] Multi-arch (amd64 + arm64) signed APT repository generated in /repo"
    ls -la /repo/pool/main/ /repo/dists/resolute/
  '
