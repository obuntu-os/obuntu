#!/usr/bin/env bash
# Builds the optional obuntu-gliff .deb (Gliff remote desktop for Hyprland over ssh,
# github.com/omacom/gliff, MIT) on ubuntu:26.04 from a pinned upstream tag + commit.
# Upstream only targets x86_64, so other architectures are skipped.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
GLIFF_TAG="${GLIFF_TAG:-v0.5.1}"
GLIFF_COMMIT="${GLIFF_COMMIT:-fc8cb3bf7e940ac8820ca16efb3735c150283061}"
OUT_DIR="${ROOT_DIR}/build/debs"
ENGINE="${CONTAINER_ENGINE:-docker}"
mkdir -p "${OUT_DIR}"

arch="$(dpkg --print-architecture 2>/dev/null || uname -m)"
if [[ "${arch}" != amd64 && "${arch}" != x86_64 ]]; then
  echo "[obuntu] Gliff is x86_64-only upstream; skipping obuntu-gliff on ${arch}."
  exit 0
fi

echo "[obuntu] Building obuntu-gliff ${GLIFF_TAG} (${GLIFF_COMMIT}) .deb on official ubuntu:26.04..."
BASE_IMAGE="$("${ROOT_DIR}/scripts/base-image.sh")"
build_args=(--build-arg "BASE_IMAGE=${BASE_IMAGE}" --build-arg "GLIFF_TAG=${GLIFF_TAG}" --build-arg "GLIFF_COMMIT=${GLIFF_COMMIT}"
            --build-arg "CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4}")
[[ "${ENGINE}" == docker ]] && build_args+=(--load)
# Local podman builds: the host network avoids needing netavark/nftables
[[ "${ENGINE}" == podman ]] && build_args+=(--network=host)
"${ENGINE}" build "${build_args[@]}" \
  -f "${ROOT_DIR}/docker/Dockerfile.gliff" \
  -t "obuntu-gliff-builder:${GLIFF_TAG}" \
  "${ROOT_DIR}/docker/gliff"

run_args=(--rm -v "${OUT_DIR}:/export")
[[ "${ENGINE}" == podman ]] && run_args+=(--network=none)   # copying the .deb out needs no network
"${ENGINE}" run "${run_args[@]}" "obuntu-gliff-builder:${GLIFF_TAG}"

ls -lh "${OUT_DIR}"/obuntu-gliff_*.deb
