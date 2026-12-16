#!/usr/bin/env bash
# Touchpad gestures, wake-on-key after the screens turn off, lock-screen crash recovery and
# similar session settings now live in /usr/share/obuntu/hypr/input.conf. Users keep their
# own copy of hyprland.conf, so add the source line to it: just before the user.conf line
# (so user.conf still overrides it), or at the end if there's none.
set -euo pipefail
sys=/usr/share/obuntu/hypr/input.conf
usr="${XDG_CONFIG_HOME:-$HOME/.config}/hypr/hyprland.conf"
line="source = ${sys}"
[[ -f "$sys" && -f "$usr" ]] || exit 0
grep -qF -- "$sys" "$usr" && exit 0
cp -p "$usr" "$usr.bak-$(date +%Y%m%d%H%M%S)"
tmp="$(mktemp "${usr}.XXXXXX")"
if grep -qE '^source *= *~/\.config/hypr/user\.conf' "$usr"; then
  # before the "# User overrides" comment that heads the user.conf line, else the line itself
  awk -v l="$line" '!done && (/^# User overrides/ || /^source *= *~\/\.config\/hypr\/user\.conf/) {
      print "# Obuntu gestures & input/session behaviour (added by an Obuntu update)"; print l; print ""; done=1 }
    { print }' "$usr" > "$tmp"
else
  { cat "$usr"; printf '\n# Obuntu gestures & input/session behaviour (added by an Obuntu update)\n%s\n' "$line"; } > "$tmp"
fi
chmod --reference="$usr" "$tmp" 2>/dev/null || true
mv -f "$tmp" "$usr"
