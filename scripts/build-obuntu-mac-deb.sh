#!/usr/bin/env bash
# Builds the optional obuntu-mac .deb (native macOS app runtime, tools/macnative) on
# ubuntu:26.04. Mac apps' Intel code runs natively, so this is x86_64 only.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${OBUNTU_MAC_VERSION:-0.1.0}"
OUT_DIR="${ROOT_DIR}/build/debs"
ENGINE="${CONTAINER_ENGINE:-docker}"
mkdir -p "${OUT_DIR}"

arch="$(dpkg --print-architecture 2>/dev/null || uname -m)"
if [[ "${arch}" != amd64 && "${arch}" != x86_64 ]]; then
  echo "[obuntu] Mac app compatibility runs Intel Mac code natively; skipping obuntu-mac on ${arch}."
  exit 0
fi

echo "[obuntu] Building obuntu-mac ${VERSION} .deb on official ubuntu:26.04..."
BASE_IMAGE="$("${ROOT_DIR}/scripts/base-image.sh")"
build_args=(--build-arg "BASE_IMAGE=${BASE_IMAGE}" --build-arg "OBUNTU_MAC_VERSION=${VERSION}")
[[ "${ENGINE}" == docker ]] && build_args+=(--load)
[[ "${ENGINE}" == podman ]] && build_args+=(--network=host)
"${ENGINE}" build "${build_args[@]}" \
  -f "${ROOT_DIR}/docker/Dockerfile.obuntu-mac" \
  -t "obuntu-mac-builder:${VERSION}" \
  "${ROOT_DIR}/tools/macnative"

run_args=(--rm -v "${OUT_DIR}:/export")
[[ "${ENGINE}" == podman ]] && run_args+=(--network=none)
"${ENGINE}" run "${run_args[@]}" "obuntu-mac-builder:${VERSION}"

ls -lh "${OUT_DIR}"/obuntu-mac_*.deb
