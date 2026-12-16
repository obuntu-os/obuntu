#!/usr/bin/env bash
# Offscreen smoke test for the Obuntu Quickshell config. Never touches a display,
# a compositor or the GPU: Qt's offscreen platform with software rendering, layer-shell
# windows swapped for plain windows (tests/qml-smoke/PanelWindowStub.qml), no Hyprland.
#
#   tests/qml-smoke.sh                     load the shell, open every panel by IPC, fail on QML errors
#   tests/qml-smoke.sh --shots DIR         also save a PNG of every visible window per step
#   tests/qml-smoke.sh --steps FILE        IPC steps to run instead of the default list
#                                          (one "target function args..." per line; "# name" = shot label;
#                                          "! command" runs a shell command with the harness HOME/PATH)
# Exit 0 = no QML errors. Needs qs (Quickshell) on PATH; skips (exit 0) without it.
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SRC="$ROOT/overlay/usr/share/obuntu/quickshell"
H="$ROOT/tests/qml-smoke"
shots=""; steps=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --shots) shots="$2"; shift 2 ;;
    --steps) steps="$2"; shift 2 ;;
    *) echo "unknown option $1" >&2; exit 2 ;;
  esac
done
command -v qs >/dev/null || { echo "qs not installed: skipped"; exit 0; }

T="$(mktemp -d /tmp/qsh.XXXXXX)"      # short: the IPC socket path must fit
pid=""
cleanup() { [[ -n "${QML_SMOKE_LOG:-}" ]] && cp "$T/log.txt" "$QML_SMOKE_LOG"; [[ -n "$pid" ]] && kill "$pid" 2>/dev/null; wait "$pid" 2>/dev/null; rm -rf "$T"; }
trap cleanup EXIT
mkdir -p "$T/home" "$T/rt/obuntu/computer"; chmod 700 "$T/rt" "$T/rt/obuntu" "$T/rt/obuntu/computer"   # the HUD watches hud.json there
# One app the user has launched before (launcher search must still filter it)
mkdir -p "$T/home/.local/share/applications" "$T/home/.local/state/obuntu"
printf '[Desktop Entry]\nType=Application\nName=Zyxqa Recent App\nExec=true\n' > "$T/home/.local/share/applications/zyxqa-recent.desktop"
printf '[Desktop Entry]\nType=Application\nName=Zyxqb Win App\nExec=true\nActions=new-window;\n[Desktop Action new-window]\nName=New Window\nExec=true\n' > "$T/home/.local/share/applications/zyxqb-win.desktop"
printf '[Desktop Entry]\nType=Application\nName=Zyxqc Core App\nExec=true\n' > "$T/home/.local/share/applications/zyxqc-core.desktop"
printf '{"zyxqa-recent":{"n":9,"t":%s000}}' "$(date +%s)" > "$T/home/.local/state/obuntu/launcher-recent.json"
# QML_SMOKE_THEME=<file>: a shell.json ({"colors":{...},"appearance":"light"}) in place before the shell starts
if [[ -n "${QML_SMOKE_THEME:-}" ]]; then
  mkdir -p "$T/home/.config/obuntu/current" && cp "$QML_SMOKE_THEME" "$T/home/.config/obuntu/current/shell.json"
fi
cp -r "$SRC" "$T/cfg"
# the launcher reads the menu from the repo, not the installed copy
mkdir -p "$T/share/menu" && cp "$ROOT/overlay/usr/share/obuntu/menu/obuntu-menu.json" "$T/share/menu/"
grep -rl "/usr/share/obuntu/menu/obuntu-menu.json" "$T/cfg" | xargs -r sed -i "s|/usr/share/obuntu/menu/obuntu-menu.json|$T/share/menu/obuntu-menu.json|g"
for d in "$T/cfg" "$T/cfg/controls" "$T/cfg/panels" "$T/cfg/overlays"; do
  cp "$H/StubEdges.qml" "$H/StubMargins.qml" "$H/PanelWindowStub.qml" "$d/"
done
cp "$H/HarnessReg.qml" "$T/cfg/theme/"
cp "$H/Harness.qml" "$T/cfg/"
find "$T/cfg" -name '*.qml' ! -name 'PanelWindowStub.qml' ! -name 'Stub*.qml' ! -name 'Harness*.qml' -print0 |
  xargs -0 python3 "$H/rewrite.py"
# Login shells (bash -lc) would put /usr/local/bin back on PATH via /etc/profile: use
# plain shells so the shell only ever reaches the stand-ins in fakebin
grep -rl '"bash", "-lc"' "$T/cfg" | xargs -r sed -i 's/"bash", "-lc"/"bash", "-c"/g'
# Add the harness IPC to the shell root (before its final closing brace)
python3 - "$T/cfg/shell.qml" <<'EOF'
import sys
p = sys.argv[1]; s = open(p).read(); i = s.rstrip().rfind("}")
open(p, "w").write(s[:i] + "    Harness { docks: docks }\n}\n")
EOF

# fakebin first and no /usr/local/bin: the harness never runs the real obuntu-* tools
# and never sees or changes the real network (nmcli, tailscale are stand-ins)
ENV=(env -i PATH="$H/fakebin:/usr/bin:/bin" HOME="$T/home" XDG_RUNTIME_DIR="$T/rt" LANG=C.UTF-8
     QT_QPA_PLATFORM=offscreen QT_QUICK_BACKEND=software LIBGL_ALWAYS_SOFTWARE=1
     ${QML_SMOKE_SCALE:+QT_SCALE_FACTOR=$QML_SMOKE_SCALE})   # QML_SMOKE_SCALE=2: 2x renders (site images)
"${ENV[@]}" qs -p "$T/cfg/shell.qml" >"$T/log.txt" 2>&1 &
pid=$!
ipc() { "${ENV[@]}" timeout 10 qs -p "$T/cfg/shell.qml" ipc call "$@" 2>&1; }
up=0
for _ in $(seq 1 60); do
  sleep 0.25
  kill -0 "$pid" 2>/dev/null || break
  if ipc harness count >/dev/null 2>&1; then up=1; break; fi
done
if (( ! up )); then echo "shell did not start"; sed 's/\x1b\[[0-9;]*m//g' "$T/log.txt" | tail -30; exit 1; fi

custom_steps="$steps"
if [[ -z "$steps" ]]; then
  steps="$T/steps.txt"
  {
    for s in audio network bluetooth power perf security secureboot malware session calendar titlebars display appearance tailscale share voice; do
      echo "# panel-$s"; echo "panel open $s"
    done
    for t in vpn wired; do echo "# network-$t"; echo "panel network $t"; done
    echo "# vpn-add"; echo "panel vpn add"
    echo "# vpn-import"; echo "panel vpn import"
    echo "panel close"
    echo "# barsettings"; echo "barsettings open"; echo "barsettings close"
    echo "# task"; echo "panel run Smoke\\ test echo\\ 42%"
  } >"$steps"
fi
[[ -n "$shots" ]] && mkdir -p "$shots"
label="start"
while IFS= read -r line; do
  [[ -z "$line" ]] && continue
  if [[ "$line" == "# "* ]]; then label="${line#\# }"; continue; fi
  if [[ "$line" == "! "* ]]; then "${ENV[@]}" bash -c "${line#! }"; continue; fi   # shell command in the harness env
  eval "args=($line)"
  ipc "${args[@]}" >/dev/null
  sleep 0.6
  if [[ -n "$shots" ]]; then ipc harness grab "$shots/$label" >/dev/null; sleep 0.8; fi
done <"$steps"
sleep 0.5

# Behaviour checks (default run only): popups close for a password prompt, one panel
# at a time, focus moves; a closed popup leaves nothing that takes the keyboard.
fails=()
expect() {  # description, then a command that must succeed
  local what="$1"; shift
  if ! "$@"; then fails+=("$what"); fi
}
kb() { ipc harness keyboard | tr -d '"'; }
has_vis() { [[ "$(vis)" == *"$1"* ]]; }
# state of the control with this exact name in ui describe ("none" when absent)
ui_state() { ipc ui describe | python3 -c 'import json,sys
for w in json.load(sys.stdin)["windows"]:
    for c in w["controls"]:
        if c["name"] == sys.argv[1]: print(c.get("state", "-")); sys.exit()
print("none")' "$1"; }
vis() { ipc harness describe | tr -d '"'; }
has_kb() { [[ "$(kb)" == *"$1"* ]]; }
no_kb() { [[ "$(kb)" != *"$1"* ]]; }
no_rows() { [[ "$(ipc launcher rows)" != *"$1"* ]]; }
no_vis() { [[ "$(vis)" != *"$1"* ]]; }
if [[ -z "${custom_steps:-}" ]]; then
  # Obuntu's own UI described for agents (UiDescribe.qml; merged by computer/perception.py)
  ipc aihub open search >/dev/null; sleep 0.8
  uid="$(ipc ui describe)"
  expect "ui describe lists the AI Hub search box" grep -q '"role":"entry","name":"Search models' <<<"$uid"
  expect "ui describe lists the dock" grep -q '"ns":"obuntu-dock"' <<<"$uid"
  expect "ui describe never lists the Pilot HUD / approval card" bash -c '! grep -q "obuntu-computer-hud" <<<"$0"' "$uid"
  ipc aihub close >/dev/null; sleep 0.3
  ipc panel close >/dev/null; sleep 0.4
  expect "nothing holds the keyboard when every popup is closed" [ -z "$(kb)" ]
  expect "no click catcher left behind" no_vis "obuntu-panel-backdrop"
  ipc panel open network >/dev/null; sleep 0.5
  expect "open panel takes the keyboard" has_kb "obuntu-panel"
  expect "a panel opened over IPC becomes visible" has_vis "obuntu-panel "
  ipc harness event openwindow "a1b2,1,hyprpolkitagent,Authenticate" >/dev/null; sleep 0.5
  expect "password prompt is seen" [ "$(ipc harness auth)" = "true" ]
  expect "password prompt closes the panel" no_vis "obuntu-panel"
  expect "password prompt: nothing of ours holds the keyboard" [ -z "$(kb)" ]
  ipc panel open audio >/dev/null; sleep 0.5
  expect "panels opened during a password prompt do not take the keyboard" no_kb "obuntu-panel"
  ipc harness event closewindow "a1b2" >/dev/null; sleep 0.3
  ipc panel close >/dev/null; sleep 0.3
  ipc panel open audio >/dev/null; sleep 0.4
  ipc barsettings open >/dev/null; sleep 0.5
  expect "opening another panel closes the first (one at a time)" [ "$(vis | grep -o 'obuntu-panel ' | wc -l)" = "1" ]
  ipc harness event activewindowv2 "c0ffee" >/dev/null; sleep 0.2
  ipc harness event activewindowv2 "beef01" >/dev/null; sleep 0.5
  expect "focus moving to another app closes the panel" no_vis "obuntu-panel"
  ipc panel open audio >/dev/null; sleep 0.4
  ipc harness event openwindow "d00d,1,com.mitchellh.ghostty,Terminal" >/dev/null; sleep 0.5
  expect "a new app window opening closes the panel (it gets the keyboard)" no_vis "obuntu-panel"
  ipc panel open audio >/dev/null; sleep 0.4
  ipc harness event openwindow "d00e,1,org.quickshell,Obuntu" >/dev/null; sleep 0.4
  expect "the shell's own windows do not close it" [ "$(vis | grep -o 'obuntu-panel ' | wc -l)" = "1" ]
  ipc panel open network >/dev/null; sleep 0.4
  ipc harness event workspacev2 "2,2" >/dev/null; sleep 0.5
  expect "workspace change closes the panel" no_vis "obuntu-panel"
  expect "and lets go of the keyboard" [ -z "$(kb)" ]
  ipc launcher search "night" >/dev/null; sleep 0.5
  expect "launcher search finds the matching action" grep -qi 'night light' <<<"$(ipc launcher rows)"
  expect "launcher search leaves out apps that don't match (even recent ones)" no_rows "Zyxqa"
  ipc launcher search "zyxqa" >/dev/null; sleep 0.5
  expect "launcher search finds the app by name" grep -q 'app|Zyxqa Recent App' <<<"$(ipc launcher rows)"
  ipc launcher search "window focus" >/dev/null; sleep 0.5
  expect "launcher finds the window focus setting" grep -q 'action|Window focus: click to focus / follow the mouse' <<<"$(ipc launcher rows)"
  # a launcher toggle's current state reaches the UI description (agents read it there)
  ipc launcher search "camera" >/dev/null; sleep 1.2
  expect "ui describe gives the Camera toggle its state" [ "$(ui_state "Camera")" = "On" ]
  expect "ui describe gives the keep-off toggle its state" [ "$(ui_state "Keep the camera off after a restart")" = "Off" ]
  ipc launcher search "zyxqas" >/dev/null; sleep 0.5
  expect "launcher search tolerates plurals (zyxqas finds Zyxqa Recent App)" grep -q 'app|Zyxqa Recent App' <<<"$(ipc launcher rows)"
  ipc launcher close >/dev/null; sleep 0.3
  nlog() { cat "$T/home/netinfo.log" 2>/dev/null | wc -l; }
  ipc panel close >/dev/null; sleep 1; n="$(nlog)"; sleep 6
  expect "closed Network panel reads no stats (no background polling)" [ "$(nlog)" = "$n" ]
  ipc panel network wired >/dev/null; sleep 2.5
  expect "open Network panel reads the active connection" [ "$(nlog)" -gt "$n" ]
  ipc panel close >/dev/null; sleep 0.5; n="$(wc -l < "$T/home/netinfo.log")"; sleep 6
  expect "stats stop when the panel closes" [ "$(wc -l < "$T/home/netinfo.log")" = "$n" ]
  ipc panel run "Installing Test" "echo 10%; sleep 2; echo 60%; sleep 2" >/dev/null; sleep 0.6
  expect "a background task does not open a window" no_vis "obuntu-panel"
  expect "a background task never takes the keyboard" [ -z "$(kb)" ]
  chip() { ipc panel chip; }
  expect "the bar chip shows the running task" grep -q '"state":"running".*"title":"Installing Test"' <<<"$(chip)"
  ipc panel run "Second task" "true" >/dev/null; sleep 0.3
  expect "a task started meanwhile waits its turn" grep -q '"queue":1' <<<"$(chip)"
  sleep 4.5
  expect "the queued task runs after the first and ends as done" grep -q '"state":"done".*"title":"Second task' <<<"$(chip)"
  ipc panel run "Broken task" "echo see https://example.org/mirror/notes; exit 3" >/dev/null; sleep 1
  expect "a failed task stays red in the bar" grep -q '"state":"failed"' <<<"$(chip)"

  # App options menu (right-click / Menu key / Shift+F10 on an app in Super+Space), stub apps and a stub obuntu-app
  ctx() { ipc launcher ctx | tr -d '"'; }
  ck() { ipc launcher ctxkey "$1" >/dev/null; sleep 0.3; }
  ipc launcher context zyxqa >/dev/null; sleep 0.9
  expect "app options: Open, Pin to dock, App info, Uninstall… (no new window for an app without one)" [ "$(ctx)" = "menu|0|Open;Pin to dock;App info;Uninstall…" ]
  ck down; ck down; ck enter; sleep 0.8
  expect "app options: App info names the source, package, version and size" bash -c '[[ "$0" == info\|*"Source: apt package"*"Package: zyxqa-pkg"*"Version: 1.2.3"*"Size: 2.0 MB"* ]]' "$(ctx)"
  ck esc
  expect "app options: Esc in App info goes back to the menu" [ "$(ctx)" = "menu|2|Open;Pin to dock;App info;Uninstall…" ]
  ck down; ck enter; sleep 1
  expect "app options: Uninstall asks first and says what is removed (package, extras, password)" bash -c '[[ "$0" == confirm\|0\|*"zyxqa-pkg"*"zyxqa-data"*password* ]]' "$(ctx)"
  ck enter
  expect "app options: Cancel (the default) backs out" [ "$(ctx | cut -c1-5)" = "menu|" ]
  expect "app options: nothing was removed yet" [ ! -e "$T/home/uninstall.log" ]
  ck enter; sleep 1; ck right
  expect "app options: Right moves to the Uninstall button" [ "$(ctx | cut -c1-10)" = "confirm|1|" ]
  ck enter; sleep 0.5
  expect "app options: Uninstall runs as a panel task with a progress chip" grep -q '"title":"Uninstalling Zyxqa Recent App"' <<<"$(chip)"
  expect "app options: the uninstall command got the app" grep -q zyxqa-recent "$T/home/uninstall.log"
  expect "app options: the menu and launcher closed" [ "$(ctx)" = "closed" ]
  sleep 2.5
  ipc launcher search zyxqa >/dev/null; sleep 0.6
  expect "app options: the app is gone from the list afterwards" no_rows "Zyxqa"
  ipc launcher search zyxqb >/dev/null; sleep 0.6; ck menu
  expect "app options: the Menu key opens it, with Open in new window for an app that has one" [ "$(ctx)" = "menu|0|Open;Open in new window;Pin to dock;App info;Uninstall…" ]
  ck esc
  expect "app options: Esc closes only the menu" [ "$(ctx)" = "closed" ]
  expect "app options: the launcher is still open after that Esc" grep -q 'app|Zyxqb Win App' <<<"$(ipc launcher rows)"
  ipc launcher context zyxqc >/dev/null; sleep 0.9
  ck end; ck enter; sleep 1
  expect "app options: a core app is refused with a plain reason" bash -c '[[ "$0" == confirm\|0\|*"file manager"*"can'"'"'t be removed"* ]]' "$(ctx)"
  ck enter
  expect "app options: Back from the refusal returns to the menu" [ "$(ctx | cut -c1-5)" = "menu|" ]
  ipc launcher close >/dev/null; sleep 0.3
  expect "app options: closing the launcher closes the menu" [ "$(ctx)" = "closed" ]
fi

# A suite's own extra checks (e.g. tests/qml-smoke-access.sh): sourced with ipc/expect/kb/vis available
[[ -n "${QML_SMOKE_EXTRA:-}" ]] && source "$QML_SMOKE_EXTRA"

log="$(sed 's/\x1b\[[0-9;]*m//g' "$T/log.txt" | grep -v 'pipewire\|qs.theme not installed\|locale\|Saving logs\|Launching config\|Shell ID\|Failed to start IPC\|HyprlandFocusGrab\|Hyprland IPC\|HYPRLAND_INSTANCE\|hyprland')"
bad="$(printf '%s\n' "$log" | grep -E 'ERROR|WARN.*(TypeError|ReferenceError|Cannot assign|non-existent|is not a function|Unable to assign|undefined)|qml:.*(Error|error)' )"
if [[ -n "$bad" ]]; then
  echo "QML problems:"; printf '%s\n' "$bad" | head -40; exit 1
fi
# Optional runtime files (dictate-hud.json, voice-listen.json, ...) are missing in the
# harness, as on a fresh login: they must not flood the log (one line per retry)
spam="$(grep -c 'File does not exist' "$T/log.txt")"
(( spam == 0 )) || fails+=("missing optional files are logged ($spam lines): set printErrors: false")
if (( ${#fails[@]} )); then
  echo "Behaviour checks failed:"; printf '  - %s\n' "${fails[@]}"; exit 1
fi
[[ -n "${QML_SMOKE_VERBOSE:-}" ]] && echo "visible: $(ipc harness describe)"
echo "qml smoke ok ($(ipc harness count) windows visible at the end)"
