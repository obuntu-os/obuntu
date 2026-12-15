#!/usr/bin/env bash
# Users keep their own copy of hyprland.conf, so startup lines added to Obuntu's
# default later never reached them (OpenWhispr dictation autostart, X11 app
# scaling). Append any exec-once line from the default that the user's copy lacks.
set -euo pipefail
sys=/usr/share/obuntu/hypr/hyprland.conf
usr="${XDG_CONFIG_HOME:-$HOME/.config}/hypr/hyprland.conf"
[[ -f "$sys" && -f "$usr" ]] || exit 0
missing=()
while IFS= read -r line; do
  grep -qxF -- "$line" "$usr" || missing+=("$line")
done < <(grep -E '^exec-once *= *obuntu-' "$sys")
[[ ${#missing[@]} -gt 0 ]] || exit 0
cp -p "$usr" "$usr.bak-$(date +%Y%m%d%H%M%S)"
{
  printf '\n# Added by an Obuntu update (new startup items)\n'
  printf '%s\n' "${missing[@]}"
} >> "$usr"
