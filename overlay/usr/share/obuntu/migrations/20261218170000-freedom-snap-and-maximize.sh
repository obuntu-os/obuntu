#!/usr/bin/env bash
# Migrate existing Obuntu users onto:
#   1. Non-click-through Freedom maximize (`obuntu-window maximize`) in ~/.config/obuntu/titlebars.conf
#   2. Persistent systemd --user `obuntu-window-gestures.service` (Aero Snap & Aero Shake)
#   3. Updated `exec-once` startup lines in ~/.config/hypr/hyprland.conf
set -euo pipefail

# 1. Regenerate ~/.config/obuntu/titlebars.conf so Maximise dot & double-click use `obuntu-window maximize`
if command -v obuntu-titlebars >/dev/null 2>&1; then
  obuntu-titlebars write >/dev/null 2>&1 || true
fi

# 2. Update ~/.config/hypr/hyprland.conf autostart lines (preserving user edits)
usr="${XDG_CONFIG_HOME:-$HOME/.config}/hypr/hyprland.conf"
if [[ -f "$usr" ]]; then
  changed=0
  if grep -qxE 'exec-once *= *hypridle' "$usr"; then
    cp -p "$usr" "$usr.bak-$(date +%Y%m%d%H%M%S)"
    sed -i 's/^exec-once *= *hypridle$/exec-once = obuntu-idle-lock start/' "$usr"
    changed=1
  fi
  if ! grep -qF 'obuntu-window-gestures.service' "$usr" && ! grep -qF 'obuntu-window gestures' "$usr"; then
    (( changed )) || cp -p "$usr" "$usr.bak-$(date +%Y%m%d%H%M%S)"
    printf '\n# Added by an Obuntu update (Freedom mode Aero Snap & Aero Shake)\nexec-once = systemctl --user start obuntu-window-gestures.service || obuntu-window gestures start\n' >> "$usr"
  fi
fi

# 3. Enable & start the persistent user service (if systemd --user is running)
if command -v systemctl >/dev/null 2>&1 && systemctl --user show-environment >/dev/null 2>&1; then
  systemctl --user daemon-reload >/dev/null 2>&1 || true
  if [[ -f /etc/systemd/user/obuntu-window-gestures.service ]]; then
    systemctl --user enable --now obuntu-window-gestures.service >/dev/null 2>&1 || true
  fi
fi

# 4. Reload Hyprland live if running in this session
if [[ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]] && command -v hyprctl >/dev/null 2>&1; then
  hyprctl reload >/dev/null 2>&1 || true
fi
