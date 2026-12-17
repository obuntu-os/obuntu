#!/usr/bin/env bash
# Universal copy/paste (Super+C / Super+V) sends Ctrl+Insert / Shift+Insert.
# ~/.config/foot/foot.ini is copied once at first login, so existing users lack the [key-bindings]
# block added to /usr/share/obuntu/foot/foot.ini (Foot 1.25 otherwise ignores Ctrl+Insert and binds
# Shift+Insert to the primary selection). Append it when missing; personal [key-bindings] stay intact.
set -euo pipefail
cfg="${XDG_CONFIG_HOME:-$HOME/.config}/foot/foot.ini"
[[ -f "$cfg" && ! -L "$cfg" ]] || exit 0
grep -qE '^\[key-bindings\]|Control\+Insert' "$cfg" && exit 0
cp -p "$cfg" "$cfg.bak-$(date +%Y%m%d%H%M%S)"
cat >> "$cfg" <<'EOF'

[key-bindings]
# Super+C / Super+V send Ctrl+Insert / Shift+Insert; Foot's default maps Shift+Insert to the
# primary selection, so bind both pairs to the real clipboard.
clipboard-copy=Control+Shift+c XF86Copy Control+Insert
clipboard-paste=Control+Shift+v XF86Paste Shift+Insert
primary-paste=none
EOF
exit 0
