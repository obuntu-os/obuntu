#!/usr/bin/env bash
# Screen sharing remembers approvals per app: the portal's picker is Obuntu's wrapper
# (obuntu-share-picker), which re-uses a screen you allowed for that app before (you
# ticked "Allow a restore token") instead of asking again. Apps like T3 Code start a new
# share request every time and never reuse the portal's own restore token.
# Adds the picker to ~/.config/hypr/xdph.conf unless the user set their own picker.
set -euo pipefail
cfg="${XDG_CONFIG_HOME:-$HOME/.config}/hypr/xdph.conf"
command -v obuntu-share-picker >/dev/null 2>&1 || exit 0
mkdir -p "$(dirname "$cfg")"
touch "$cfg"
grep -q 'custom_picker_binary' "$cfg" && exit 0
if grep -qE '^[[:space:]]*screencopy[[:space:]]*\{' "$cfg"; then
  sed -i -E '0,/^[[:space:]]*screencopy[[:space:]]*\{/s//&\n    custom_picker_binary = \/usr\/local\/bin\/obuntu-share-picker/' "$cfg"
else
  printf '\nscreencopy {\n    custom_picker_binary = /usr/local/bin/obuntu-share-picker\n}\n' >> "$cfg"
fi
systemctl --user try-restart xdg-desktop-portal-hyprland.service >/dev/null 2>&1 || true
