#!/usr/bin/env bash
# hypridle.conf and hyprlock.conf were copied into ~/.config/hypr at first login, so later
# fixes never reached anyone (e.g. the organisation screen-lock policy include, the
# screensaver, waiting for the lock before suspend). If a user's copy is still exactly one
# of Obuntu's own past defaults (never edited), replace it with a two-line file that
# sources the system default, so future updates apply. Edited copies are left alone.
set -euo pipefail
dir="${XDG_CONFIG_HOME:-$HOME/.config}/hypr"
declare -A known=(
  [hypridle]="0f7f816e281acd976aafbb7076942c6dd46e94b34f5e41eca8a900d3e652d7e3
19730daf5d4b698d9c851df1e2a560ec61960ca400cd4ade673b8038cb898218
5afb5ef607117d593d48078fb865e0691adbbfa7fdae8c2297a4a9f4fed7fb61
6fb071358d4371505bcad36764788063637ef4fb54cd4f561ada86bba9e7c3cb
aced69c39aa67c14e71783f259714fee00ce86a6fdda6f536e1386d5226b6809"
  [hyprlock]="2d86d7da307c6732e1657bc86cc94feaafcc0265e1d3e8f7b8b90644e82c4b9f
55cc84b1bd845b2fe34c62551431d35b43b9b82be7318b613a7db3d10a74ff38
d417aadbcfe816d0830fb5ce3285031c2df8c27e3a7ce6c4a49a0709f16a74a5"
)
for name in hypridle hyprlock; do
  usr="${dir}/${name}.conf" sys="/usr/share/obuntu/hypr/${name}.conf"
  [[ -f "$usr" && ! -L "$usr" && -f "$sys" ]] || continue
  sum="$(sha256sum "$usr" | cut -d' ' -f1)"
  # Same as the current default counts as unedited too
  if [[ "$sum" == "$(sha256sum "$sys" | cut -d' ' -f1)" ]] || grep -qx "$sum" <<<"${known[$name]}"; then
    cp -p "$usr" "$usr.bak-$(date +%Y%m%d%H%M%S)"
    printf '# Obuntu defaults (kept up to date by Obuntu updates). Add your own changes below.\nsource = %s\n' "$sys" > "$usr"
    continue
  fi
  # Edited hypridle.conf: keep the person's timeouts, add only what's missing
  [[ "$name" == hypridle ]] || continue
  grep -qF "$sys" "$usr" && continue     # already sources the default
  add=""
  grep -qF /etc/obuntu/managed/hypridle.conf "$usr" ||
    add+=$'\n# Organisation policy (obuntu-policy) can add a managed screen-lock listener here\nsource = /etc/obuntu/managed/hypridle.conf\n'
  grep -q obuntu-screensaver "$usr" ||
    add+=$'\n# Optional screensaver just before the lock (off by default: obuntu-screensaver on)\nlistener {\n    timeout = 280\n    on-timeout = obuntu-screensaver start\n    on-resume = obuntu-screensaver stop\n}\n'
  [[ -n "$add" ]] || continue
  cp -p "$usr" "$usr.bak-$(date +%Y%m%d%H%M%S)"
  printf '\n# Added by an Obuntu update%s' "$add" >> "$usr"
done
# hypridle reads its config once: restart it in a running session so the new one applies
if pgrep -u "$(id -u)" -x hypridle >/dev/null 2>&1 && [[ -n "${WAYLAND_DISPLAY:-}" ]]; then
  # through Hyprland when possible, so it gets the session's environment
  pkill -u "$(id -u)" -x hypridle && { hyprctl dispatch exec hypridle >/dev/null 2>&1 ||
    setsid -f hypridle >/dev/null 2>&1 </dev/null; } || true
fi
exit 0
