#!/usr/bin/env bash
# Builds the optional obuntu-mac .deb (Obuntu Mac AOT engine, rust/obuntu-mac-aot) on
# ubuntu:26.04. Runs Intel x86_64 and Apple Silicon ARM64 Mac apps natively on x86_64 PCs.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${OBUNTU_MAC_VERSION:-0.2.0}"
BUNDLE_SWIFT="${BUNDLE_SWIFT_RUNTIME:-0}"
SWIFT_DIR="${OBUNTU_MAC_SWIFT_STAGE_DIR:-}"
OUT_DIR="${ROOT_DIR}/build/debs"
ENGINE="${CONTAINER_ENGINE:-docker}"
mkdir -p "${OUT_DIR}"

arch="$(dpkg --print-architecture 2>/dev/null || uname -m)"
if [[ "${arch}" != amd64 && "${arch}" != x86_64 ]]; then
  echo "[obuntu] obuntu-mac-aot targets x86_64 hosts; skipping obuntu-mac on ${arch}."
  exit 0
fi

CTX_DIR="$(mktemp -d)"
trap 'rm -rf "${CTX_DIR}"' EXIT
cp -a "${ROOT_DIR}/rust/obuntu-mac-aot/." "${CTX_DIR}/"
rm -rf "${CTX_DIR}/target"
if [[ -n "${SWIFT_DIR}" && -f "${SWIFT_DIR}/lib/libswiftCore.dylib" ]]; then
  mkdir -p "${CTX_DIR}/swift-runtime"
  cp -a "${SWIFT_DIR}/." "${CTX_DIR}/swift-runtime/"
fi

echo "[obuntu] Building obuntu-mac ${VERSION} (obuntu-mac-aot) .deb on official ubuntu:26.04..."
BASE_IMAGE="$("${ROOT_DIR}/scripts/base-image.sh")"
build_args=(
  --build-arg "BASE_IMAGE=${BASE_IMAGE}"
  --build-arg "OBUNTU_MAC_VERSION=${VERSION}"
  --build-arg "BUNDLE_SWIFT_RUNTIME=${BUNDLE_SWIFT}"
)
[[ "${ENGINE}" == docker ]] && build_args+=(--load)
[[ "${ENGINE}" == podman ]] && build_args+=(--network=host)
"${ENGINE}" build "${build_args[@]}" \
  -f "${ROOT_DIR}/docker/Dockerfile.obuntu-mac" \
  -t "obuntu-mac-builder:${VERSION}" \
  "${CTX_DIR}"

run_args=(--rm -v "${OUT_DIR}:/export")
[[ "${ENGINE}" == podman ]] && run_args+=(--network=none)
"${ENGINE}" run "${run_args[@]}" "obuntu-mac-builder:${VERSION}"

ls -lh "${OUT_DIR}"/obuntu-mac_*.deb
