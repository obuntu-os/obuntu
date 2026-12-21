#!/usr/bin/env bash
# Clicking an app in the dock (or any focus change) moved the pointer to the middle of the window. Obuntu's default now
# keeps the pointer where it is (cursor:no_warps). Users keep their own hyprland.conf, so add it there when it has no
# cursor setting of its own, and apply it to the running session.
set -euo pipefail
usr="${XDG_CONFIG_HOME:-$HOME/.config}/hypr/hyprland.conf"
if [[ -f "$usr" ]] && ! grep -qE '^\s*(no_warps\s*=|cursor:no_warps)' "$usr"; then
  cp -p "$usr" "$usr.bak-$(date +%Y%m%d%H%M%S)"
  printf '\n# Added by an Obuntu update: keep the pointer where it is when a window gets focus\ncursor {\n    no_warps = true\n}\n' >> "$usr"
fi
if [[ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]] && command -v hyprctl >/dev/null 2>&1; then
  hyprctl keyword cursor:no_warps true >/dev/null 2>&1 || true
fi
