#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
QUICKSHELL_VERSION="${QUICKSHELL_VERSION:-v0.3.2}"
OUT_DIR="${ROOT_DIR}/build/debs"
mkdir -p "${OUT_DIR}"

echo "[obuntu] Building quickshell ${QUICKSHELL_VERSION} .deb on official ubuntu:26.04..."
BASE_IMAGE="$("${ROOT_DIR}/scripts/base-image.sh")"
docker build \
  --load \
  --build-arg "BASE_IMAGE=${BASE_IMAGE}" \
  --build-arg "QUICKSHELL_VERSION=${QUICKSHELL_VERSION}" \
  -f "${ROOT_DIR}/docker/Dockerfile.quickshell" \
  -t "obuntu-quickshell-builder:${QUICKSHELL_VERSION}" \
  "${ROOT_DIR}/docker"

docker run --rm \
  -v "${OUT_DIR}:/export" \
  "obuntu-quickshell-builder:${QUICKSHELL_VERSION}"

ls -lh "${OUT_DIR}"/quickshell_*.deb
