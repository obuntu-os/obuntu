#!/usr/bin/env bash
# obuntu-titlebars used to leave an empty titlebars.conf.XXXX temp file behind when
# writing the config failed or was interrupted. Remove those (only empty ones).
set -euo pipefail
dir="${XDG_CONFIG_HOME:-$HOME/.config}/obuntu"
[[ -d "$dir" ]] || exit 0
find "$dir" -maxdepth 1 -type f -name 'titlebars.conf.????' -empty -delete
