#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WAYPILOT_VERSION="${WAYPILOT_VERSION:-0.1.0}"
OUT_DIR="${ROOT_DIR}/build/debs"
mkdir -p "${OUT_DIR}"

echo "[obuntu] Building waypilot-core ${WAYPILOT_VERSION} .deb on official ubuntu:26.04..."
BASE_IMAGE="$("${ROOT_DIR}/scripts/base-image.sh")"
docker build \
  --load \
  --build-arg "BASE_IMAGE=${BASE_IMAGE}" \
  --build-arg "WAYPILOT_VERSION=${WAYPILOT_VERSION}" \
  -f "${ROOT_DIR}/docker/Dockerfile.waypilot-core" \
  -t "obuntu-waypilot-core-builder:${WAYPILOT_VERSION}" \
  "${ROOT_DIR}/rust/waypilot-core"

docker run --rm \
  -v "${OUT_DIR}:/export" \
  "obuntu-waypilot-core-builder:${WAYPILOT_VERSION}"

ls -lh "${OUT_DIR}"/waypilot-core_*.deb
