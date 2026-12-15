#!/usr/bin/env bash
# Shortcuts changed in the Keyboard Shortcuts panel (Super+K) are written to
# ~/.config/hypr/obuntu-keys.conf. Users keep their own copy of hyprland.conf, so create the
# file and add its source line: after the packaged bindings.conf (so it can override them)
# and before the user.conf line (so hand edits there still win), or at the end if there's
# no user.conf line. Hyprland reloads by itself when hyprland.conf changes.
set -euo pipefail
dir="${XDG_CONFIG_HOME:-$HOME/.config}/hypr"
usr="${dir}/hyprland.conf"
keys="${dir}/obuntu-keys.conf"
line="source = ~/.config/hypr/obuntu-keys.conf"
[[ -f "$usr" ]] || exit 0
# The file first: a source line to a missing file is a config error
if [[ ! -f "$keys" ]]; then
  printf '%s\n' "# Obuntu keyboard shortcuts you changed (Super+K > Change shortcut)." \
    "# Written by obuntu-hotkeys: edits here are replaced. Put hand-written binds in user.conf," \
    "# which is read after this file and wins." > "$keys"
fi
grep -qF -- "obuntu-keys.conf" "$usr" && exit 0
cp -p "$usr" "$usr.bak-$(date +%Y%m%d%H%M%S)"
tmp="$(mktemp "${usr}.XXXXXX")"
if grep -qE '^source *= *~/\.config/hypr/user\.conf' "$usr"; then
  # before the "# User overrides" comment that heads the user.conf line, else the line itself
  awk -v l="$line" '!done && (/^# User overrides/ || /^source *= *~\/\.config\/hypr\/user\.conf/) {
      print "# Keyboard shortcuts you changed in Super+K (added by an Obuntu update)"; print l; print ""; done=1 }
    { print }' "$usr" > "$tmp"
else
  { cat "$usr"; printf '\n# Keyboard shortcuts you changed in Super+K (added by an Obuntu update)\n%s\n' "$line"; } > "$tmp"
fi
chmod --reference="$usr" "$tmp" 2>/dev/null || true
mv -f "$tmp" "$usr"
