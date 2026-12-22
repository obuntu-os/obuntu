#!/usr/bin/env bash
# Prints the name of an official Ubuntu 26.04 container image that can be used right now.
# Registries limit how much anonymous users (such as GitHub's shared runners) may download,
# so one that refuses is retried once and then the next is used. All three serve Docker's
# official "ubuntu" image: AWS's mirror, Docker Hub itself and Google's mirror.
# OBUNTU_BASE_IMAGE, when set, is used as it is.
set -euo pipefail
[[ -n "${OBUNTU_BASE_IMAGE:-}" ]] && { echo "${OBUNTU_BASE_IMAGE}"; exit 0; }
ENGINE="${CONTAINER_ENGINE:-docker}"
WAIT="${OBUNTU_BASE_IMAGE_WAIT:-10}"
IMAGES=(public.ecr.aws/docker/library/ubuntu:26.04 docker.io/library/ubuntu:26.04 mirror.gcr.io/library/ubuntu:26.04)

for img in "${IMAGES[@]}"; do
  "${ENGINE}" image inspect "${img}" >/dev/null 2>&1 && { echo "${img}"; exit 0; }
done
for img in "${IMAGES[@]}"; do
  for try in 1 2; do
    "${ENGINE}" pull -q "${img}" >/dev/null && { echo "${img}"; exit 0; }
    echo "[obuntu] ${img}: download refused (try ${try})" >&2
    [[ "${try}" == 1 ]] && sleep "${WAIT}"
  done
done
echo "[obuntu] No registry would give us the Ubuntu 26.04 image." >&2
exit 1
