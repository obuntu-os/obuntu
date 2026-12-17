#!/usr/bin/env bash
# Universal copy/paste (Super+C / Super+V) sends Ctrl+Insert / Shift+Insert.
# Existing users' ~/.config/foot/foot.ini and ~/.config/obuntu/current/ghostty.conf were created
# before the clipboard bindings were added (both Foot 1.25 and Ghostty default Shift+Insert to
# PRIMARY selection, and Foot ignores Ctrl+Insert). Update both idempotently; personal overrides stay.
set -euo pipefail
cfg_root="${XDG_CONFIG_HOME:-$HOME/.config}"

foot_cfg="${cfg_root}/foot/foot.ini"
if [[ -f "$foot_cfg" && ! -L "$foot_cfg" ]] && ! grep -qE '^\[key-bindings\]|Control\+Insert' "$foot_cfg"; then
  cp -p "$foot_cfg" "$foot_cfg.bak-$(date +%Y%m%d%H%M%S)"
  cat >> "$foot_cfg" <<'EOF'

[key-bindings]
# Super+C / Super+V send Ctrl+Insert / Shift+Insert; Foot's default maps Shift+Insert to the
# primary selection, so bind both pairs to the real clipboard.
clipboard-copy=Control+Shift+c XF86Copy Control+Insert
clipboard-paste=Control+Shift+v XF86Paste Shift+Insert
primary-paste=none
EOF
fi

# Ghostty: ensure ~/.config/obuntu/current/ghostty.conf maps Shift+Insert / Ctrl+Insert to clipboard
# and that Ghostty's user config includes it.
ginc="${cfg_root}/obuntu/current/ghostty.conf"
if [[ -f "$ginc" && ! -L "$ginc" ]]; then
  if ! grep -q 'shift+insert=paste_from_clipboard' "$ginc"; then
    printf '\nkeybind = shift+insert=paste_from_clipboard\nkeybind = ctrl+insert=copy_to_clipboard\n' >> "$ginc"
  fi
fi
gdir="${cfg_root}/ghostty"
if [[ -d "$gdir" || -f "$ginc" ]]; then
  mkdir -p "$gdir" "$(dirname "$ginc")"
  if [[ ! -f "$ginc" ]]; then
    printf 'keybind = shift+insert=paste_from_clipboard\nkeybind = ctrl+insert=copy_to_clipboard\n' > "$ginc"
  fi
  gcfg="${gdir}/config"
  [[ -f "${gdir}/config.ghostty" && ! -f "${gdir}/config" ]] && gcfg="${gdir}/config.ghostty"
  if [[ ! -f "$gcfg" ]] || ! grep -q 'obuntu/current/ghostty.conf' "$gcfg"; then
    printf 'config-file = ?%s\n' "$ginc" >> "$gcfg"
  fi
fi
exit 0
