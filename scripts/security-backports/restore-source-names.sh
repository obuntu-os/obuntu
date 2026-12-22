#!/usr/bin/env bash
# restore-source-names.sh DIR: give source files the names their .dsc uses.
# GitHub release assets cannot have "~" in a name (it becomes "."), and versions such as
# 6.10.2+dfsg-7ubuntu0.1~esm1+obuntu1 have one. apt-ftparchive then does not find the files a .dsc
# lists and leaves the package out of the source index, so "apt source" cannot offer it.
set -euo pipefail
cd "${1:?directory}"
shopt -s nullglob
for dsc in *.dsc; do
  while read -r name; do
    renamed="${name//\~/.}"
    if [[ ! -e "$name" && "$renamed" != "$name" && -e "$renamed" ]]; then mv -- "$renamed" "$name"; fi
  done < <(sed -nE 's/^ [0-9a-f]{64} [0-9]+ ([^[:space:]\/]+)$/\1/p' "$dsc")
done
