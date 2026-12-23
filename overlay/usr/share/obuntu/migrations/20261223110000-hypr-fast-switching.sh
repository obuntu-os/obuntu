#!/usr/bin/env bash
# Switching windows felt slow. The window border's colours turned round in an endless loop, which redrew the screen all
# the time, and the switching animations took 0.3 to 0.4 seconds. The border now stands still and they take about half.
# Users keep their own hyprland.conf: only lines that are still exactly Obuntu's old defaults are changed.
set -euo pipefail
usr="${XDG_CONFIG_HOME:-$HOME/.config}/hypr/hyprland.conf"
[[ -f "$usr" ]] || exit 0
edit=(
  -e 's/^(\s*)animation = borderangle, 1, 90, obuntuLinear, loop\s*$/\1animation = borderangle, 0/'
  -e 's/^(\s*)animation = windows, 1, 4, obuntuEase, slide\s*$/\1animation = windows, 1, 2, obuntuEase, slide/'
  -e 's/^(\s*)animation = windowsIn, 1, 4, obuntuEase, popin 90%\s*$/\1animation = windowsIn, 1, 2, obuntuEase, popin 90%/'
  -e 's/^(\s*)animation = windowsOut, 1, 3, obuntuQuick, popin 85%\s*$/\1animation = windowsOut, 1, 1.5, obuntuQuick, popin 85%/'
  -e 's/^(\s*)animation = fade, 1, 3, obuntuQuick\s*$/\1animation = fade, 1, 1.5, obuntuQuick/'
  -e 's/^(\s*)animation = workspaces, 1, 4, obuntuEase, slide\s*$/\1animation = workspaces, 1, 2, obuntuEase, slide/'
  -e 's/^(\s*)animation = specialWorkspace, 1, 4, obuntuEase, slidevert\s*$/\1animation = specialWorkspace, 1, 2, obuntuEase, slidevert/'
)
if ! sed -E "${edit[@]}" "$usr" | cmp -s - "$usr"; then
  cp -p "$usr" "$usr.bak-$(date +%Y%m%d%H%M%S)"
  sed -E -i --follow-symlinks "${edit[@]}" "$usr"       # Hyprland sees the change and loads it by itself
fi
