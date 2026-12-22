#!/usr/bin/env bash
# Builds the optional obuntu-ai-studio .deb (Rust + GPUI "Obuntu AI" window) and obuntu-s1
# (on-device command model runner) and obuntu-doctor (native Doctor: crash/failed-service watcher) on ubuntu:26.04,
# from the rust/ workspace.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
AI_STUDIO_VERSION="${AI_STUDIO_VERSION:-0.1.0}"
OUT_DIR="${ROOT_DIR}/build/debs"
mkdir -p "${OUT_DIR}"

echo "[obuntu] Building obuntu-ai-studio ${AI_STUDIO_VERSION} .deb on official ubuntu:26.04..."
BASE_IMAGE="$("${ROOT_DIR}/scripts/base-image.sh")"
docker build \
  --load \
  --build-arg "BASE_IMAGE=${BASE_IMAGE}" \
  --build-arg "AI_STUDIO_VERSION=${AI_STUDIO_VERSION}" \
  -f "${ROOT_DIR}/docker/Dockerfile.ai-studio" \
  -t "obuntu-ai-studio-builder:${AI_STUDIO_VERSION}" \
  "${ROOT_DIR}/rust"

docker run --rm \
  -v "${OUT_DIR}:/export" \
  "obuntu-ai-studio-builder:${AI_STUDIO_VERSION}"

ls -lh "${OUT_DIR}"/obuntu-ai-studio_*.deb "${OUT_DIR}"/obuntu-s1_*.deb "${OUT_DIR}"/obuntu-doctor_*.deb
