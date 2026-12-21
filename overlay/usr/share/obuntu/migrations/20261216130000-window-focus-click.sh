#!/usr/bin/env bash
# Window focus became a setting (Mouse & touchpad settings / obuntu-input focus) and new
# installs use click to focus: with "focus follows mouse" a brushed touchpad moved the
# keyboard to another window while typing. Users keep their own copy of hyprland.conf,
# which still has the old packaged follow_mouse = 1. That value was never a choice, so
# it moves to click to focus too. Anyone who set follow_mouse themselves (any other value
# in hyprland.conf, or any follow_mouse in user.conf) keeps it, and it is recorded as
# their setting.
set -euo pipefail
cfg="${XDG_CONFIG_HOME:-$HOME/.config}"
hc="${cfg}/hypr/hyprland.conf"
uc="${cfg}/hypr/user.conf"
state="${cfg}/obuntu/input.json"
[[ -f "$hc" ]] || exit 0
jq -e '.focus' "$state" >/dev/null 2>&1 && exit 0      # already chosen in the settings
val() { sed -nE 's/^[[:space:]]*(input:)?follow_mouse[[:space:]]*=[[:space:]]*([0-9]+).*/\2/p' "$1" 2>/dev/null | tail -n1; }
record() {
  mkdir -p "${cfg}/obuntu"
  jq -n --arg v "$1" '{focus: $v}' > "$state"
}
u="$(val "$uc")"
if [[ -n "$u" ]]; then              # set by hand in user.conf: that wins anyway
  [[ "$u" == 1 ]] && record mouse || record click
  exit 0
fi
h="$(val "$hc")"
if [[ -n "$h" && "$h" != 1 ]]; then  # changed from the packaged default: keep it
  record click
  exit 0
fi
# The old packaged default: click to focus, like new installs
obuntu-input focus click >/dev/null 2>&1 || {
  # obuntu-input missing or no session yet: write the same block it would
  mkdir -p "${cfg}/hypr"; touch "$uc"
  printf '%s\n' "# >>> obuntu window focus >>> (Mouse & touchpad settings; obuntu-input focus)" \
    "input {" "    follow_mouse = 2" "}" "# <<< obuntu window focus <<<" >> "$uc"
  record click
}
exit 0
