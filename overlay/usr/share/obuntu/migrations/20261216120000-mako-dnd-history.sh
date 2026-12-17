#!/usr/bin/env bash
# ~/.config/mako/config is a copy made at first login, so configs from before the
# notification history and Do not disturb lack what they need: Do not disturb flipped a
# mako mode with no [mode=do-not-disturb] section (pop-ups kept appearing), and without
# max-history the bell's history stays short. Add only what is missing; the user's own
# settings stay as they are.
set -euo pipefail
cfg="${XDG_CONFIG_HOME:-$HOME/.config}/mako/config"
[[ -f "$cfg" ]] || exit 0
grep -q '^max-history' "$cfg" && grep -q '^\[app-name=obuntu-osd\]' "$cfg" \
  && grep -q '^\[mode=do-not-disturb\]' "$cfg" && exit 0
cp -p "$cfg" "$cfg.bak-$(date +%Y%m%d%H%M%S)"
if ! grep -q '^max-history' "$cfg"; then
  # a global option: it must come before the first [criteria] section
  tmp="$(mktemp "${cfg}.XXXXXX")"
  awk '!done && /^\[/ { print "# Keep recent notifications for the history panel (bell in the bar)"; print "max-history=50"; print ""; done=1 }
       { print }
       END { if (!done) { print ""; print "# Keep recent notifications for the history panel (bell in the bar)"; print "max-history=50" } }' "$cfg" > "$tmp"
  chmod --reference="$cfg" "$tmp" 2>/dev/null || true
  mv -f "$tmp" "$cfg"
fi
if ! grep -q '^\[app-name=obuntu-osd\]' "$cfg"; then
  printf '\n%s\n%s\n%s\n%s\n' "# Volume / brightness pop-ups replace each other and stay out of the history" \
    "[app-name=obuntu-osd]" "history=0" "default-timeout=1500" >> "$cfg"
fi
if ! grep -q '^\[mode=do-not-disturb\]' "$cfg"; then
  printf '\n%s\n%s\n%s\n' "# Do not disturb (obuntu-notify-ctl dnd): pop-ups hidden, still listed in history" \
    "[mode=do-not-disturb]" "invisible=1" >> "$cfg"
fi
command -v makoctl >/dev/null && makoctl reload >/dev/null 2>&1 || true
exit 0
