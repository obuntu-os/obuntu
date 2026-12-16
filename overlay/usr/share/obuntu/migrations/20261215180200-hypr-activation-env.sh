#!/usr/bin/env bash
# Users keep their own copy of hyprland.conf, so variables added later to the default's
# dbus-update-activation-environment / systemctl --user import-environment lines (e.g.
# LIBVA_DRIVER_NAME for video acceleration, ELECTRON_OZONE_PLATFORM_HINT for Wayland
# Electron apps) never reached D-Bus/systemd-started apps. Add the missing variable names
# to the user's lines (theirs are kept, nothing removed). Applies from the next login.
set -euo pipefail
sys=/usr/share/obuntu/hypr/hyprland.conf
usr="${XDG_CONFIG_HOME:-$HOME/.config}/hypr/hyprland.conf"
[[ -f "$sys" && -f "$usr" ]] || exit 0
changed=0
tmp="$(mktemp "${usr}.XXXXXX")"
cp -p "$usr" "$tmp"
for prefix in 'exec-once = dbus-update-activation-environment --systemd' 'exec-once = systemctl --user import-environment'; do
  want="$(grep -m1 -F -- "$prefix " "$sys" | sed "s|^${prefix} *||")" || true
  [[ -n "$want" ]] || continue
  grep -qF -- "$prefix " "$tmp" || continue
  have="$(grep -m1 -F -- "$prefix " "$tmp" | sed "s|^${prefix} *||")"
  missing=()
  for v in $want; do [[ " $have " == *" $v "* ]] || missing+=("$v"); done
  [[ ${#missing[@]} -gt 0 ]] || continue
  awk -v p="$prefix " -v add=" ${missing[*]}" 'index($0, p) == 1 && !done { print $0 add; done=1; next } { print }' "$tmp" > "$tmp.n"
  cat "$tmp.n" > "$tmp"; rm -f "$tmp.n"
  changed=1
done
if (( changed )); then
  cp -p "$usr" "$usr.bak-$(date +%Y%m%d%H%M%S)"
  cat "$tmp" > "$usr"
fi
rm -f "$tmp"
