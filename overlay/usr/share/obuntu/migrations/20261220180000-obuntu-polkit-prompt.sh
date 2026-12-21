#!/usr/bin/env bash
# Obuntu's own password prompt: the shell (PolkitPrompt.qml) is now the polkit agent.
#   1. Drop the old hyprpolkitagent autostart line from a copied ~/.config/hypr/hyprland.conf
#      (hyprpolkitagent.service stays as the fallback, gated by `obuntu-polkit-desk fallback-needed`).
#   2. Pick up the unit drop-in and hand over from a running hyprpolkitagent: restarting the shell
#      makes its prompt register (it stops the fallback itself if that got there first).
set -euo pipefail

usr="${XDG_CONFIG_HOME:-$HOME/.config}/hypr/hyprland.conf"
if [[ -f "$usr" && ! -L "$usr" ]] && grep -qE '^exec-once *= *(/usr/lib/polkit-kde-authentication-agent-1|/usr/libexec/hyprpolkitagent|hyprpolkitagent)' "$usr"; then
  cp -p "$usr" "$usr.bak-$(date +%Y%m%d%H%M%S)"
  sed -i -E 's#^exec-once *= *(/usr/lib/polkit-kde-authentication-agent-1|/usr/libexec/hyprpolkitagent|hyprpolkitagent)( .*)?$#\# Password prompts: the Obuntu shell is the polkit agent (PolkitPrompt.qml); hyprpolkitagent.service is the fallback.#' "$usr"
fi

if command -v systemctl >/dev/null 2>&1 && systemctl --user show-environment >/dev/null 2>&1; then
  systemctl --user daemon-reload >/dev/null 2>&1 || true
fi
# A copy the compositor started (not the unit) would keep the session's agent slot: the shell asks
# the unit to stop, so end only that exact program of this user's when the shell is running.
if pgrep -u "$(id -u)" -x quickshell >/dev/null 2>&1; then
  pkill -u "$(id -u)" -x hyprpolkitagent >/dev/null 2>&1 || true
  systemctl --user stop hyprpolkitagent.service >/dev/null 2>&1 || true
  command -v obuntu-restart >/dev/null 2>&1 && obuntu-restart bar >/dev/null 2>&1 || true
fi
