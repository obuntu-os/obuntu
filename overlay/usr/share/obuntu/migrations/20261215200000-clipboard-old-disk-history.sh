#!/usr/bin/env bash
# Clipboard history now lives in RAM ($XDG_RUNTIME_DIR/obuntu-clipboard, see
# obuntu_cliphist_env in common.sh). Older Obuntu kept it on disk in
# ~/.cache/cliphist/db, and that file was never removed: delete it, unless the user
# opted in to history that survives reboots (then the on-disk db is their history).
set -euo pipefail
cfg="${XDG_CONFIG_HOME:-$HOME/.config}"
[[ -e "${cfg}/obuntu/clipboard-keep-history" ]] && exit 0
cache="${XDG_CACHE_HOME:-$HOME/.cache}"
# Never the RAM copy (XDG_CACHE_HOME points there inside the clipboard tools)
[[ -n "${XDG_RUNTIME_DIR:-}" && "${cache}" == "${XDG_RUNTIME_DIR}"* ]] && cache="$HOME/.cache"
rm -rf -- "${cache}/cliphist"
