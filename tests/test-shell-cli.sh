#!/usr/bin/env bash
# Desktop-shell command-line helpers: usage text, and every script that talks to the
# shell names its config (qs without -p fails with "Could not find default config").
# Runs no shell, compositor or display.
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
B="$ROOT/overlay/usr/local/bin"
fail=0
ok() { echo "ok - $1"; }
bad() { echo "not ok - $1"; fail=1; }

out="$(env -u WAYLAND_DISPLAY python3 "$B/obuntu-menu" --help 2>&1)"; rc=$?
[[ $rc -eq 0 && "$out" == usage:* && "$out" == *"--dump"* ]] && ok "obuntu-menu --help prints usage" || bad "obuntu-menu --help: rc=$rc ${out:0:80}"
out="$(env -u WAYLAND_DISPLAY python3 "$B/obuntu-menu" --nonsense 2>&1)"; rc=$?
[[ $rc -eq 2 && "$out" == *"unknown option --nonsense"* ]] && ok "obuntu-menu rejects an unknown option" || bad "obuntu-menu --nonsense: rc=$rc"

# Any qs ... ipc call in scripts, hypr config or code must pass -p <shell.qml> (or a
# variable holding it); comments in QML may show the short form only with -p too
hits="$(grep -rnE '(^|[^-])\bqs( |", ")ipc' "$ROOT/overlay" "$ROOT/tools/vm/guest" 2>/dev/null | grep -v '\-p' || true)"
[[ -z "$hits" ]] && ok "every qs ipc call names the shell config (-p)" || { bad "qs ipc without -p:"; echo "$hits" | head; }
# obuntu-input: the menu asks "status" and "present" every time it opens, so neither
# may pop up a notification; with no device the row is hidden ("present" fails)
T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT
mkdir -p "$T/bin" "$T/run"
sed "s|/usr/local/lib/obuntu/sh/common.sh|$ROOT/overlay/usr/local/lib/obuntu/sh/common.sh|" "$B/obuntu-input" > "$T/obuntu-input"
printf '#!/bin/sh\necho "$*" >> "%s/notified"\n' "$T" > "$T/bin/notify-send"
printf '#!/bin/sh\ncat "%s/devices.json"\n' "$T" > "$T/bin/hyprctl"
chmod +x "$T/bin/"* "$T/obuntu-input"
inp() { env PATH="$T/bin:/usr/bin:/bin" XDG_RUNTIME_DIR="$T/run" WAYLAND_DISPLAY=wayland-9 bash "$T/obuntu-input" "$@" 2>/dev/null; }
echo '{"mice":[],"touch":[],"tablets":[]}' > "$T/devices.json"
inp touchscreen present && bad "present succeeds without a touchscreen" || ok "no touchscreen: present fails (row hidden)"
[[ "$(inp touchscreen status)" == none ]] && ok "no touchscreen: status says none" || bad "status without a touchscreen"
[[ ! -e "$T/notified" ]] && ok "status/present never notify" || bad "status/present notified: $(cat "$T/notified")"
echo '{"mice":[],"touch":[{"name":"elan-touchscreen"}],"tablets":[]}' > "$T/devices.json"
inp touchscreen present && ok "touchscreen present" || bad "present fails with a touchscreen"
[[ "$(inp touchscreen status)" == on ]] && ok "touchscreen status on" || bad "touchscreen status"
[[ ! -e "$T/notified" ]] && ok "still no notification" || bad "notified: $(cat "$T/notified")"

# Menu toggles & grouped choice rows read the right state helpers / files
python3 - "$ROOT/overlay/usr/share/obuntu/menu/obuntu-menu.json" <<'PY' && ok "menu toggle states read the right files" || bad "menu toggle states"
import json, sys
items = {i.get("id"): i for m in json.load(open(sys.argv[1]))["menus"].values() for i in m.get("items", [])}
assert items["dock"]["state"] == "obuntu-dock visibility status", items["dock"]
assert items["bar_toggle"]["state"] == "obuntu-bar visibility status", items["bar_toggle"]
assert items["camera"]["state"] == "obuntu-privacy camera mode", items["camera"]
assert items["notif_dnd"]["state"] == "obuntu-notify-ctl quiet status", items["notif_dnd"]
for k in ("touchpad", "touchscreen"):
    assert items[k]["when"] == f"obuntu-input {k} present", items[k]
PY
# Dock & top bar visibility helpers read/write dock-settings.json, dock-hidden and bar.json
V="$T/vis"; mkdir -p "$V/cfg"
venv() { env XDG_CONFIG_HOME="$V/cfg" HOME="$V" "$@"; }
[[ "$(venv python3 "$B/obuntu-dock" visibility status)" == always ]] \
  && venv python3 "$B/obuntu-dock" visibility smart && [[ "$(venv python3 "$B/obuntu-dock" visibility status)" == smart ]] \
  && venv python3 "$B/obuntu-dock" visibility off && [[ "$(venv python3 "$B/obuntu-dock" visibility status)" == off ]] \
  && venv python3 "$B/obuntu-dock" visibility autohide && [[ "$(venv python3 "$B/obuntu-dock" visibility status)" == autohide ]] \
  && [[ "$(venv python3 "$B/obuntu-dock" get style)" == obuntu ]] \
  && ok "obuntu-dock visibility and get style helpers work" || bad "obuntu-dock visibility helper"
[[ "$(venv python3 "$B/obuntu-bar" visibility status)" == always ]] \
  && venv python3 "$B/obuntu-bar" visibility autohide && [[ "$(venv python3 "$B/obuntu-bar" visibility status)" == autohide ]] \
  && venv python3 "$B/obuntu-bar" visibility off && [[ "$(venv python3 "$B/obuntu-bar" visibility status)" == off ]] \
  && venv python3 "$B/obuntu-bar" visibility always && [[ "$(venv python3 "$B/obuntu-bar" visibility status)" == always ]] \
  && ok "obuntu-bar visibility helper works" || bad "obuntu-bar visibility helper"
# Mako configs copied before Do not disturb existed get its mode (and the history size)
mig="$ROOT/overlay/usr/share/obuntu/migrations/20261216120000-mako-dnd-history.sh"
mkdir -p "$T/xdg/mako"
printf 'include=~/.config/obuntu/current/mako-colors\nfont=Inter 11\n\n[urgency=high]\nborder-color=#ff0000\n' > "$T/xdg/mako/config"
env PATH="/usr/bin:/bin" XDG_CONFIG_HOME="$T/xdg" bash "$mig" && \
python3 - "$T/xdg/mako/config" <<'PY' && ok "mako migration adds DND mode and history before any section" || bad "mako migration: $(cat "$T/xdg/mako/config")"
import sys
t = open(sys.argv[1]).read()
assert "[mode=do-not-disturb]\ninvisible=1" in t and "[app-name=obuntu-osd]" in t
assert t.index("max-history=50") < t.index("[urgency=high]"), t
assert "border-color=#ff0000" in t and "font=Inter 11" in t
PY
n1="$(ls "$T/xdg/mako" | grep -c bak-)"
env PATH="/usr/bin:/bin" XDG_CONFIG_HOME="$T/xdg" bash "$mig"
[[ "$(ls "$T/xdg/mako" | grep -c bak-)" == "$n1" && "$(grep -c 'mode=do-not-disturb' "$T/xdg/mako/config")" == 1 ]] \
  && ok "mako migration is a no-op the second time" || bad "mako migration ran twice"
# Window focus: click to focus / follow the mouse (obuntu-input focus + migration)
F="$T/focus"; mkdir -p "$F/bin" "$F/cfg/hypr"
cat > "$F/bin/hyprctl" <<SH
#!/bin/sh
if [ "\$1" = getoption ]; then v=\$(cat "$F/live" 2>/dev/null); [ -n "\$v" ] && echo "{\"int\": \$v}"; exit 0; fi
[ "\$1" = keyword ] && echo "\$3" > "$F/live"
exit 0
SH
chmod +x "$F/bin/hyprctl"
sed "s|/usr/local/lib/obuntu/sh/common.sh|$ROOT/overlay/usr/local/lib/obuntu/sh/common.sh|" "$B/obuntu-input" > "$F/bin/obuntu-input"; chmod +x "$F/bin/obuntu-input"
fenv() { env PATH="$F/bin:/usr/bin:/bin" XDG_RUNTIME_DIR="$T/run" XDG_CONFIG_HOME="$F/cfg" HOME="$F" "$@"; }
echo 1 > "$F/live"
[[ "$(fenv obuntu-input focus status)" == mouse ]] && ok "focus status reads Hyprland (1 = follow the mouse)" || bad "focus status"
fenv obuntu-input focus toggle >/dev/null; fenv obuntu-input focus click >/dev/null
[[ "$(cat "$F/live")" == 2 && "$(fenv obuntu-input focus status)" == click ]] && ok "click to focus applies live (follow_mouse 2)" || bad "focus click live=$(cat "$F/live")"
[[ "$(grep -c '>>> obuntu window focus' "$F/cfg/hypr/user.conf")" == 1 && "$(grep -c 'follow_mouse = 2' "$F/cfg/hypr/user.conf")" == 1 ]] \
  && ok "kept in one managed user.conf block (survives reloads)" || bad "user.conf: $(cat "$F/cfg/hypr/user.conf")"
[[ "$(jq -r .focus "$F/cfg/obuntu/input.json")" == click ]] && ok "choice stored in ~/.config/obuntu/input.json" || bad "input.json"
fenv obuntu-input focus mouse >/dev/null
[[ "$(cat "$F/live")" == 1 && "$(grep -c 'follow_mouse = 1' "$F/cfg/hypr/user.conf")" == 1 && "$(grep -c '>>> obuntu window focus' "$F/cfg/hypr/user.conf")" == 1 ]] \
  && ok "follow the mouse replaces the block" || bad "focus mouse"

fmig="$ROOT/overlay/usr/share/obuntu/migrations/20261216130000-window-focus-click.sh"
case_mig() {   # <hyprland.conf follow_mouse> <user.conf line or ""> -> prints "<input.json focus> <managed blocks> <live>"
  rm -rf "$F/cfg" "$F/live"; mkdir -p "$F/cfg/hypr"
  printf 'input {\n    follow_mouse = %s\n}\n' "$1" > "$F/cfg/hypr/hyprland.conf"
  printf '%s\n' "$2" > "$F/cfg/hypr/user.conf"
  fenv bash "$fmig"
  echo "$(jq -r .focus "$F/cfg/obuntu/input.json" 2>/dev/null) $(grep -c '>>> obuntu window focus' "$F/cfg/hypr/user.conf") $(cat "$F/live" 2>/dev/null || echo -)"
}
[[ "$(case_mig 1 "")" == "click 1 2" ]] && ok "migration: old packaged default moves to click to focus" || bad "migration default: $(case_mig 1 "")"
[[ "$(case_mig 2 "")" == "click 0 -" ]] && ok "migration: click already set in hyprland.conf is kept" || bad "migration hc=2: $(case_mig 2 "")"
[[ "$(case_mig 1 "input:follow_mouse = 1")" == "mouse 0 -" && "$(case_mig 1 "    follow_mouse = 1")" == "mouse 0 -" ]] \
  && ok "migration: follow the mouse chosen in user.conf is kept" || bad "migration uc=1: $(case_mig 1 "    follow_mouse = 1")"
out="$(case_mig 1 "")"; fenv bash "$fmig"
[[ "$(grep -c '>>> obuntu window focus' "$F/cfg/hypr/user.conf")" == 1 ]] && ok "migration is a no-op the second time" || bad "migration twice"
# "Started from the desktop" detection: forms, not terminals. Hyprland's own stdin is the
# login VT (/dev/ttyN), so key bindings inherit it; only a pty means a terminal window.
gfn="$(grep -m1 '^gui()' "$B/obuntu-setup")"
[[ "$(WAYLAND_DISPLAY=w bash -c "$gfn; gui && echo gui" </dev/null)" == gui ]] && ok "menu launch (no stdin) counts as desktop" || bad "gui() with /dev/null"
if command -v script >/dev/null; then
  r="$(WAYLAND_DISPLAY=w script -qc "bash -c '$gfn; gui && echo gui || echo term'" /dev/null | tr -d '\r')"
  [[ "$r" == term ]] && ok "a terminal window (pty) still gets the terminal flow" || bad "gui() in a pty: $r"
fi
[[ "$gfn" == *'/dev/tty[0-9]*'* ]] && ok "a key binding (stdin = login VT) counts as desktop" || bad "gui() ignores the VT case"
# Speed test (Network panel): runs without a ping program and prints what the panel reads
SP="$T/speed"; mkdir -p "$SP"
printf '#!/bin/sh\necho 3125000\n' > "$SP/curl"
printf '#!/bin/sh\necho "{\\"ok\\": true, \\"ms\\": 12.0}"\n' > "$SP/obuntu-netinfo"
chmod +x "$SP/curl" "$SP/obuntu-netinfo"
sed "s|/usr/local/lib/obuntu/sh/common.sh|$ROOT/overlay/usr/local/lib/obuntu/sh/common.sh|" "$B/obuntu-speedtest" > "$SP/obuntu-speedtest"
out="$(env PATH="$SP:/usr/bin:/bin" HOME="$T" bash "$SP/obuntu-speedtest" network --plain 2>&1)"; rc=$?
[[ $rc -eq 0 && "$out" == *"Ping: 12 ms"* && "$out" == *"Download: 25.0 Mbit/s"* && "$out" == *"Upload: 25.0 Mbit/s"* && "$out" == *"100%"* ]] \
  && ok "speed test prints ping, download and upload" || bad "speed test: rc=$rc $out"
exit $fail
