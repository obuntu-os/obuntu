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
ENTRY="${QML_SMOKE_ENTRY:-shell.qml}"       # another app's root file (e.g. center.qml: the Enterprise Center)
while [[ $# -gt 0 ]]; do
  case "$1" in
    --shots) shots="$2"; shift 2 ;;
    --steps) steps="$2"; shift 2 ;;
    *) echo "unknown option $1" >&2; exit 2 ;;
  esac
done
command -v qs >/dev/null || { echo "qs not installed: skipped"; exit 0; }

T="$(mktemp -d "${TMPDIR:-/tmp}/qsh.XXXXXX")"      # short: the IPC socket path must fit
pid=""
cleanup() { [[ -n "${QML_SMOKE_LOG:-}" ]] && cp "$T/log.txt" "$QML_SMOKE_LOG"; [[ -n "$pid" ]] && kill "$pid" 2>/dev/null; wait "$pid" 2>/dev/null; rm -rf "$T"; }
trap cleanup EXIT
mkdir -p "$T/home" "$T/rt/obuntu/computer"; chmod 700 "$T/rt" "$T/rt/obuntu" "$T/rt/obuntu/computer"   # the HUD watches hud.json there
# One app the user has launched before (launcher search must still filter it)
mkdir -p "$T/home/.local/share/applications" "$T/home/.local/state/obuntu"
printf '[Desktop Entry]\nType=Application\nName=Zyxqa Recent App\nExec=true\n' > "$T/home/.local/share/applications/zyxqa-recent.desktop"
printf '[Desktop Entry]\nType=Application\nName=Zyxqb Win App\nExec=true\nActions=new-window;\n[Desktop Action new-window]\nName=New Window\nExec=true\n' > "$T/home/.local/share/applications/zyxqb-win.desktop"
printf '[Desktop Entry]\nType=Application\nName=Zyxqc Core App\nExec=true\n' > "$T/home/.local/share/applications/zyxqc-core.desktop"
printf '[Desktop Entry]\nType=Application\nName=Zyxqd Web App\nExec=true\n' > "$T/home/.local/share/applications/obuntu-webapp-zyxqd.desktop"
printf 'notes' > "$T/home/zyxq-notes.txt"
printf '{"zyxqa-recent":{"n":9,"t":%s000}}' "$(date +%s)" > "$T/home/.local/state/obuntu/launcher-recent.json"
# QML_SMOKE_THEME=<file>: a shell.json ({"colors":{...},"appearance":"light"}) in place before the shell starts
if [[ -n "${QML_SMOKE_THEME:-}" ]]; then
  mkdir -p "$T/home/.config/obuntu/current" && cp "$QML_SMOKE_THEME" "$T/home/.config/obuntu/current/shell.json"
fi
cp -r "$SRC" "$T/cfg"
# the launcher reads the menu from the repo, not the installed copy
mkdir -p "$T/share/menu" && cp "$ROOT/overlay/usr/share/obuntu/menu/obuntu-menu.json" "$T/share/menu/"
grep -rl "/usr/share/obuntu/menu/obuntu-menu.json" "$T/cfg" | xargs -r sed -i "s|/usr/share/obuntu/menu/obuntu-menu.json|$T/share/menu/obuntu-menu.json|g"
for d in "$T/cfg" "$T/cfg/controls" "$T/cfg/panels" "$T/cfg/overlays" "$T/cfg/installer"; do
  [[ -d "$d" ]] && cp "$H/StubEdges.qml" "$H/StubMargins.qml" "$H/PanelWindowStub.qml" "$d/"
done
cp "$H/HarnessReg.qml" "$T/cfg/theme/"
cp "$H/Harness.qml" "$T/cfg/"
find "$T/cfg" -name '*.qml' ! -name 'PanelWindowStub.qml' ! -name 'Stub*.qml' ! -name 'Harness*.qml' -print0 |
  xargs -0 python3 "$H/rewrite.py"
# Login shells (bash -lc) would put /usr/local/bin back on PATH via /etc/profile: use
# plain shells so the shell only ever reaches the stand-ins in fakebin
grep -rl '"bash", "-lc"' "$T/cfg" | xargs -r sed -i 's/"bash", "-lc"/"bash", "-c"/g'
# Add the harness IPC to the shell root (before its final closing brace)
python3 - "$T/cfg/$ENTRY" "$ENTRY" <<'EOF'
import sys
p = sys.argv[1]; s = open(p).read(); i = s.rstrip().rfind("}")
open(p, "w").write(s[:i] + ("    Harness { docks: docks }\n}\n" if sys.argv[2] == "shell.qml" else "    Harness {}\n}\n"))
EOF

# fakebin first and no /usr/local/bin: the harness never runs the real obuntu-* tools
# and never sees or changes the real network (nmcli, tailscale are stand-ins)
ENV=(env -i PATH="$H/fakebin:/usr/bin:/bin" HOME="$T/home" XDG_RUNTIME_DIR="$T/rt" LANG=C.UTF-8 OBUNTU_QML_SMOKE=1
     QT_QPA_PLATFORM=offscreen QT_QUICK_BACKEND=software LIBGL_ALWAYS_SOFTWARE=1
     ${QML_SMOKE_SCALE:+QT_SCALE_FACTOR=$QML_SMOKE_SCALE})   # QML_SMOKE_SCALE=2: 2x renders (site images)
"${ENV[@]}" qs -p "$T/cfg/$ENTRY" >"$T/log.txt" 2>&1 &
pid=$!
ipc() { "${ENV[@]}" timeout 10 qs -p "$T/cfg/$ENTRY" ipc call "$@" 2>&1; }
up=0
for _ in $(seq 1 60); do
  sleep 0.25
  kill -0 "$pid" 2>/dev/null || break
  if ipc harness count >/dev/null 2>&1; then up=1; break; fi
done
if (( ! up )); then echo "shell did not start"; sed 's/\x1b\[[0-9;]*m//g' "$T/log.txt" | tail -30; exit 1; fi
# shell.qml paints TopBar and Dock first, then loads Late.qml asynchronously; wait for Late.qml before calling panel IPC.
if [[ "$ENTRY" == "shell.qml" ]]; then
  for _ in $(seq 1 40); do
    [[ "$(ipc shell ready 2>/dev/null | tr -d '[:space:]')" == "true" ]] && break
    sleep 0.25
  done
fi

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
expect() {  # description, then a command that must succeed; a busy machine gets about 2 s to catch up
  local what="$1" _; shift
  for _ in 1 2 3 4 5 6; do
    if "$@"; then return 0; fi
    sleep 0.35
  done
  fails+=("$what")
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
  nf="$(ipc ui describe | python3 -c 'import json,sys
print(next((c["name"] for w in json.load(sys.stdin)["windows"] for c in w["controls"] if c.get("focused") and w["ns"]=="obuntu-panel"), "none"))')"
  expect "network panel: the keyboard starts on a tab, never on Aeroplane mode (got: $nf)" [ "$nf" != "Aeroplane mode" ] && [ "$nf" != none ]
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
  expect "launcher finds the window focus setting" grep -q 'action|Window focus|' <<<"$(ipc launcher rows)"
  # a grouped choice row renders its segmented pills, reflects live state, and switches cleanly (both click and keyboard)
  ipc launcher search "camera" >/dev/null; sleep 1.2
  expect "ui describe gives the Camera choice row its live state" [ "$(ui_state "Camera")" = "On" ]
  expect "ui describe exposes Camera choice pills as radio buttons" bash -c 'ipc_json="$0"; grep -q "\"role\":\"radio button\",\"name\":\"Always off\"" <<<"$ipc_json"' "$(ipc ui describe)"
  expect "launcher exposes Camera segmented pills with active=on" [ "$(ipc launcher choices | tr -d '"')" = "active=on|sel=-1|on:On;off:Off now;kept_off:Always off" ]
  expect "clicking Always off pill runs camera off --keep and stays open" [ "$(ipc launcher clickchoice Camera "Always off" | tr -d '"')" = "ok" ]
  sleep 0.6
  expect "launcher stays open after switching state-backed choice pill" grep -q '^true|' <<<"$(ipc launcher state | tr -d '"')"
  expect "Camera pill state switches live to kept_off (Always off)" [ "$(ui_state "Camera")" = "Always off" ]
  expect "clicking Always off ran obuntu-privacy camera off --keep" grep -q '^camera off --keep$' "$T/home/calls-obuntu-privacy.log"
  # keyboard Left/Right/Enter across choice pills: reset back to On via Right + Enter
  ipc launcher search "camera" >/dev/null; sleep 0.6
  ipc launcher ctxkey right >/dev/null; sleep 0.2
  expect "Right focuses the first choice pill (sel=0)" grep -q '|sel=0|' <<<"$(ipc launcher choices | tr -d '"')"
  ipc launcher ctxkey enter >/dev/null; sleep 0.6
  expect "Enter on focused On pill switches Camera back to On" [ "$(ui_state "Camera")" = "On" ]
  ipc launcher search "zyxqas" >/dev/null; sleep 0.5
  expect "launcher search tolerates plurals (zyxqas finds Zyxqa Recent App)" grep -q 'app|Zyxqa Recent App' <<<"$(ipc launcher rows)"
  ipc launcher search "tailscale" >/dev/null; sleep 0.5
  expect "launcher search hides destructive actions without destructive intent" no_rows "Remove Tailscale"
  ipc launcher search "hibernate" >/dev/null; sleep 0.5
  expect "launcher search hides Turn hibernation off without destructive intent" no_rows "Turn hibernation off"
  expect "launcher search finds grouped Hibernation row" grep -q 'action|Hibernation|' <<<"$(ipc launcher rows)"
  ipc launcher search "remove tailscale" >/dev/null; sleep 0.5
  expect "launcher search surfaces Remove Tailscale on explicit remove intent" grep -q 'action|Remove Tailscale' <<<"$(ipc launcher rows)"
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
  # Options on a "Recent apps" row of the top level (the owner's report: nothing happened there)
  ipc launcher open root >/dev/null; sleep 0.6
  expect "recent apps: the top level lists them" grep -q 'header|Recent apps' <<<"$(ipc launcher rows)"
  ipc launcher contextrow root "" app Zyxqa >/dev/null; sleep 0.9
  expect "recent apps: a row there has the app options" [ "$(ctx)" = "menu|0|Open;Add to favourites;Pin to dock;App info;Uninstall…" ]
  ck esc
  ipc launcher context zyxqa >/dev/null; sleep 0.9
  expect "app options: Open, Add to favourites, Pin to dock, App info, Uninstall… (no new window for an app without one)" [ "$(ctx)" = "menu|0|Open;Add to favourites;Pin to dock;App info;Uninstall…" ]
  ck down; ck down; ck down; ck enter; sleep 0.8
  expect "app options: App info names the source, package, version and size" bash -c '[[ "$0" == info\|*"Source: apt package"*"Package: zyxqa-pkg"*"Version: 1.2.3"*"Size: 2.0 MB"* ]]' "$(ctx)"
  ck esc
  expect "app options: Esc in App info goes back to the menu" [ "$(ctx)" = "menu|3|Open;Add to favourites;Pin to dock;App info;Uninstall…" ]
  ck down; ck enter; sleep 1
  expect "app options: Uninstall asks first and says what is removed (package, extras, password)" bash -c '[[ "$0" == confirm\|0\|*"zyxqa-pkg"*"zyxqa-data"*password* ]]' "$(ctx)"
  expect "app options: Uninstall says personal files and settings are kept" bash -c '[[ "$0" == *"Your personal files, settings, and project folders are kept."* ]]' "$(ctx)"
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
  expect "app options: the Menu key opens it, with Open in new window for an app that has one" [ "$(ctx)" = "menu|0|Open;Open in new window;Add to favourites;Pin to dock;App info;Uninstall…" ]
  ck esc
  expect "app options: Esc closes only the menu" [ "$(ctx)" = "closed" ]
  expect "app options: the launcher is still open after that Esc" grep -q 'app|Zyxqb Win App' <<<"$(ipc launcher rows)"
  # A setting row: Down / Down / Enter reach the menu (not the result list behind it) and pick Assign keyboard shortcut…
  ipc launcher contextrow root "night light" action "Night light" >/dev/null; sleep 0.9
  expect "setting options: Open, Pin to favourites, Assign keyboard shortcut…, Copy command" [ "$(ctx)" = "menu|0|Open;Pin to favourites;Assign keyboard shortcut…;Copy command" ]
  ck down; ck down
  expect "setting options: two Down keys land on Assign keyboard shortcut…" [ "$(ctx | cut -c1-7)" = "menu|2|" ]
  ck enter; sleep 0.8
  expect "setting options: Enter picks it: the menu and launcher close for the shortcut panel" [ "$(ctx)" = "closed" ]
  expect "setting options: the launcher closed to make way for it" grep -q '^false|' <<<"$(ipc launcher state | tr -d '"')"
  ipc launcher context zyxqc >/dev/null; sleep 0.9
  ck end; ck enter; sleep 1
  expect "app options: a core app is refused with a plain reason" bash -c '[[ "$0" == confirm\|0\|*"file manager"*"can'"'"'t be removed"* ]]' "$(ctx)"
  ck enter
  expect "app options: Back from the refusal returns to the menu" [ "$(ctx | cut -c1-5)" = "menu|" ]
  ipc launcher close >/dev/null; sleep 0.3
  expect "app options: closing the launcher closes the menu" [ "$(ctx)" = "closed" ]

  # ----- an options menu on every kind of row -----
  fav() { ipc launcher favs | tr -d '"'; }
  no_uninstalled() { ! grep -q "$1" "$T/home/uninstall.log" 2>/dev/null; }
  calls() { cat "$T/home/calls-$1.log" 2>/dev/null; }
  ipc launcher contextrow root "" action Connect >/dev/null; sleep 0.9
  expect "menu group: Open, Pin to favourites, Assign keyboard shortcut…, Copy command" [ "$(ctx)" = "menu|0|Open;Pin to favourites;Assign keyboard shortcut…;Copy command" ]
  ck down; ck down; ck down; ck enter
  expect "menu group: Copy command copies the command that opens it" grep -q 'obuntu-menu setup.network' <<<"$(calls wl-copy)"
  expect "menu group: the menu closed after the choice" [ "$(ctx)" = "closed" ]
  ipc launcher contextnow action Connect >/dev/null; sleep 0.5; ck down; ck down; ck enter; sleep 0.8
  expect "menu group: Assign keyboard shortcut… opens Super+K asking for keys for that action" [ "$(ipc shortcuts state | tr -d '"')" = "true|capture|Connect|obuntu-menu setup.network" ]
  sleep 1.0
  expect "menu group: Super+K is still in key-capture mode a second later (not dropped back to browsing)" [ "$(ipc shortcuts state | tr -d '"')" = "true|capture|Connect|obuntu-menu setup.network" ]
  ipc shortcuts close >/dev/null; sleep 0.3
  ipc launcher open root >/dev/null; sleep 0.6
  ipc launcher contextnow action Connect >/dev/null; sleep 0.5; ck down; ck enter
  expect "menu group: Pin to favourites stores it" [ "$(fav)" = "action:connect" ]
  expect "menu group: a Favourites section tops the menu" bash -c '[[ "$0" == header\|Favourites\|*action\|Connect\|*header\|Menu* ]]' "$(ipc launcher rows | head -3 | tr "\n" "*")"
  ipc launcher contextrow root "" action Connect >/dev/null; sleep 0.9
  expect "menu group: a favourite offers Unpin from favourites" [ "$(ctx)" = "menu|0|Open;Unpin from favourites;Assign keyboard shortcut…;Copy command" ]
  ck down; ck enter
  expect "menu group: Unpin from favourites removes it" [ -z "$(fav)" ]
  ipc launcher search "camera" >/dev/null; sleep 1.2
  ipc launcher contextnow action Camera >/dev/null; sleep 0.5
  expect "setting / toggle: the same options as a menu group" [ "$(ctx)" = "menu|0|Open;Pin to favourites;Assign keyboard shortcut…;Copy command" ]
  ck esc
  ipc launcher search "zyxq-notes" >/dev/null; ipc launcher search "/ zyxq-notes" >/dev/null; sleep 1.5
  expect "file result: found by the file search" grep -q 'file|zyxq-notes.txt' <<<"$(ipc launcher rows)"
  ipc launcher contextnow file zyxq >/dev/null; sleep 0.5
  expect "file result: Open, Open with…, Open containing folder, Copy path" [ "$(ctx)" = "menu|0|Open;Open with…;Open containing folder;Copy path" ]
  ck down; ck down; ck down; ck enter
  expect "file result: Copy path copies the full path" grep -q "$T/home/zyxq-notes.txt" <<<"$(calls wl-copy)"
  ipc launcher contextnow file zyxq >/dev/null; sleep 0.5; ck down; ck enter; sleep 0.3
  expect "file result: Open with… invokes obuntu-open --choose" grep -qx -- "--choose $T/home/zyxq-notes.txt" <<<"$(calls obuntu-open)"
  ipc launcher search "/ zyxq-notes" >/dev/null; sleep 1.5
  ipc launcher contextnow file zyxq >/dev/null; sleep 0.5; ck down; ck down; ck enter; sleep 0.3
  expect "file result: Open containing folder opens the folder" grep -qx "$T/home" <<<"$(calls xdg-open)"
  ipc launcher contextrow root "zyxqd" app Zyxqd >/dev/null; sleep 0.9
  expect "web app: Open, Add to favourites, Pin to dock, Remove web app…" [ "$(ctx)" = "menu|0|Open;Add to favourites;Pin to dock;Remove web app…" ]
  ck end; ck enter; sleep 1
  expect "web app: Remove asks first and says what goes" bash -c '[[ "$0" == confirm\|0\|*"web app"* ]]' "$(ctx)"
  ck enter
  expect "web app: Cancel backs out" [ "$(ctx | cut -c1-5)" = "menu|" ]
  expect "web app: nothing was removed" no_uninstalled zyxqd
  ck esc
  ipc launcher search "2+2" >/dev/null; sleep 0.6; ipc launcher contextnow calc "" >/dev/null; sleep 0.4
  expect "calculator row: Copy result" [ "$(ctx)" = "menu|0|Copy result" ]
  ck enter
  expect "calculator row: Copy result copies the value" grep -qx 4 <<<"$(calls wl-copy)"
  # Spotlight instant answers: unit conversion, world time, URL detection, automatic file search, compact bar mode
  ipc launcher search "100 km to mi" >/dev/null; sleep 0.5
  expect "spotlight: unit conversion row appears at top" grep -q '^calc|62.14 mi|100 km = 62.14 mi' <<<"$(ipc launcher rows)"
  ipc launcher search "time in tokyo" >/dev/null; sleep 0.5
  expect "spotlight: world time row shows JST and Tokyo" grep -q '^calc|[0-9][0-9]:[0-9][0-9] JST|Tokyo (Asia/Tokyo)' <<<"$(ipc launcher rows)"
  ipc launcher search "obuntu.dev/docs" >/dev/null; sleep 0.5
  expect "spotlight: bare domain shows Open in browser row" grep -q '^url|Open in browser: obuntu.dev/docs|https://obuntu.dev/docs' <<<"$(ipc launcher rows)"
  ipc launcher search "zyxq-notes" >/dev/null; sleep 0.9
  expect "spotlight: automatic file search finds home files without / prefix" grep -q 'file|zyxq-notes.txt' <<<"$(ipc launcher rows)"
  mkdir -p "$T/home/.config/obuntu"
  printf '{"compact": true}\n' > "$T/home/.config/obuntu/launcher.json"
  ipc launcher open root >/dev/null; sleep 0.6
  expect "spotlight: compact mode opens collapsed on root" [ "$(ipc launcher compact | tr -d '"')" = "true|false|true" ]
  ck down
  expect "spotlight: pressing Down in compact mode expands the grouped menu" [ "$(ipc launcher compact | tr -d '"')" = "true|true|false" ]
  rm -f "$T/home/.config/obuntu/launcher.json"
  ipc launcher open root >/dev/null; sleep 0.5
  ipc launcher search "zyxqe thing" >/dev/null; sleep 0.6; ipc launcher contextnow ai "" >/dev/null; sleep 0.4
  expect "Ask AI row: Ask AI, Copy text" [ "$(ctx)" = "menu|0|Ask AI;Copy text" ]
  ck esc
  ipc launcher contextnow files "" >/dev/null; sleep 0.4
  expect "file-search row: Search files, Copy text" [ "$(ctx)" = "menu|0|Search files;Copy text" ]
  ck esc

  # ----- pointer rules (the same handler the real mouse calls) -----
  ipc launcher open root >/dev/null; sleep 0.6
  ipc launcher clickrow right Connect >/dev/null; sleep 0.4
  expect "pointer: right-click opens the options menu on that row" [ "$(ctx | cut -c1-5)" = "menu|" ]
  ipc launcher clickrow left Look >/dev/null; sleep 0.4
  expect "pointer: a left-click elsewhere only dismisses the menu" [ "$(ctx)" = "closed" ]
  expect "pointer: and opened nothing (still on the top level)" [ "$(ipc launcher state | tr -d '"')" = "true|root|" ]
  ipc launcher clickelsewhere left >/dev/null; sleep 0.3
  expect "pointer: a click on the card with no menu open does nothing" [ "$(ipc launcher state | tr -d '"')" = "true|root|" ]
  ipc launcher clickrow right Connect >/dev/null; sleep 0.4
  ipc launcher clickrow right Devices >/dev/null; sleep 0.4
  expect "pointer: right-click on another row moves the menu there" [ "$(ctx | cut -c1-5)" = "menu|" ]
  ipc launcher clickelsewhere left >/dev/null; sleep 0.3
  expect "pointer: a click on empty card space dismisses it" [ "$(ctx)" = "closed" ]
  ipc launcher clickrow left Connect >/dev/null; sleep 0.4
  expect "pointer: a plain left-click still opens the group" [ "$(ipc launcher state | tr -d '"')" = "true|setup.network|" ]
  ipc launcher close >/dev/null; sleep 0.3

  # ----- integrated visual App Icon Grid inside MenuOverlay (Apps + Back + Unified Spotlight) -----
  ipc launcher open root >/dev/null; sleep 0.6
  ipc launcher clickrow left Apps >/dev/null; sleep 0.5
  expect "apps grid in MenuOverlay: clicking Apps stays inside MenuOverlay on apps" [ "$(ipc launcher state | tr -d '"')" = "true|apps|" ]
  expect "apps grid in MenuOverlay: does not launch a separate AppGrid window" [ "$(ipc appgrid state | tr -d '"' | cut -d'|' -f1)" = "false" ]
  expect "apps grid in MenuOverlay: appsGridActive is true with root in menuHistory" grep -q '^true|All|0|[1-9][0-9]*|root$' <<<"$(ipc launcher gridstate | tr -d '"')"
  mchips="$(ipc launcher gridchips | tr -d '"')"
  expect "apps grid in MenuOverlay: category chips start with All" [ "${mchips%%;*}" = All ]
  expect "apps grid in MenuOverlay: lists installed app tiles" grep -q 'app|Zyxqb Win App|' <<<"$(ipc launcher gridtiles)"
  expect "apps grid in MenuOverlay: quick actions strip exposes Get/Remove/Default/Windows/Android/More" [ "$(ipc launcher gridquickactions | tr -d '"')" = "get:Get apps;remove:Remove apps;default:Default apps;windows:Windows;android:Android;more:More…" ]
  mlay="$(ipc launcher gridlayout | tr -d '"')"
  expect "apps grid in MenuOverlay: GridView fills the card body (not clipped): $mlay" python3 -c 'import sys; g,c,n=map(int,sys.argv[1].split("|")); sys.exit(0 if g>=c*0.4 and n>0 else 1)' "$mlay"
  # Right-click context menu on a tile right inside MenuOverlay
  ipc launcher gridclicktile right Zyxqb >/dev/null; sleep 0.4
  expect "apps grid in MenuOverlay: right-click on a tile opens AppContextMenu" [ "$(ctx)" = "menu|0|Open;Open in new window;Add to favourites;Pin to dock;App info;Uninstall…" ]
  ck esc
  expect "apps grid in MenuOverlay: Esc closes only AppContextMenu while keeping apps grid open" [ "$(ctx)" = "closed" ] && [ "$(ipc launcher state | tr -d '"')" = "true|apps|" ]
  # Typing seamlessly switches to full Unified Spotlight (not locked to apps only!)
  ipc launcher setquery "100 km in miles" >/dev/null; sleep 0.5
  expect "apps grid in MenuOverlay: typing hides grid and activates Unified Spotlight" grep -q '^false|' <<<"$(ipc launcher gridstate | tr -d '"')"
  expect "apps grid in MenuOverlay: unit conversion works while inside Apps" grep -q '^calc|62.14 mi|100 km = 62.14 mi' <<<"$(ipc launcher rows)"
  ipc launcher setquery "camera" >/dev/null; sleep 0.6
  expect "apps grid in MenuOverlay: settings with choice pills work while inside Apps" grep -q 'action|Camera|' <<<"$(ipc launcher rows)"
  ipc launcher setquery "" >/dev/null; sleep 0.5
  expect "apps grid in MenuOverlay: clearing search restores the visual App Icon Grid" grep -q '^true|' <<<"$(ipc launcher gridstate | tr -d '"')"
  # Quick actions navigate inside MenuOverlay and goBack() returns smoothly to Apps
  ipc launcher gridrunquick get >/dev/null; sleep 0.4
  expect "apps grid in MenuOverlay: Get apps opens apps.get inside MenuOverlay" [ "$(ipc launcher state | tr -d '"')" = "true|apps.get|" ]
  ck backspace
  expect "apps grid in MenuOverlay: Backspace in apps.get returns smoothly to Apps grid" [ "$(ipc launcher state | tr -d '"')" = "true|apps|" ] && grep -q '^true|' <<<"$(ipc launcher gridstate | tr -d '"')"
  ipc launcher gridrunquick more >/dev/null; sleep 0.4
  expect "apps grid in MenuOverlay: More… opens apps.menu inside MenuOverlay" [ "$(ipc launcher state | tr -d '"')" = "true|apps.menu|" ]
  ck esc
  expect "apps grid in MenuOverlay: Esc in apps.menu returns to Apps grid" [ "$(ipc launcher state | tr -d '"')" = "true|apps|" ]
  ck esc
  expect "apps grid in MenuOverlay: Esc in Apps goes back to root menu first" [ "$(ipc launcher state | tr -d '"')" = "true|root|" ]
  ck esc
  expect "apps grid in MenuOverlay: second Esc on root closes MenuOverlay" grep -q '^false|' <<<"$(ipc launcher state | tr -d '"')"
  # Left on tile 0 in Apps goes back to root even when opened directly via obuntu-menu apps
  ipc launcher open apps >/dev/null; sleep 0.5
  expect "apps grid in MenuOverlay: direct open apps shows visual grid" [ "$(ipc launcher state | tr -d '"')" = "true|apps|" ] && grep -q '^true|' <<<"$(ipc launcher gridstate | tr -d '"')"
  ck left
  expect "apps grid in MenuOverlay: Left on tile 0 goes back to root" [ "$(ipc launcher state | tr -d '"')" = "true|root|" ]
  ipc launcher close >/dev/null; sleep 0.3

  # ----- All apps (icon grid) -----
  ipc appgrid open >/dev/null; sleep 0.8
  expect "all apps: the grid lists the installed apps" grep -q 'app|Zyxqb Win App' <<<"$(ipc appgrid rows)"
  chips="$(ipc appgrid chips | tr -d '"')"
  expect "all apps: category chips (All first)" [ "${chips%%;*}" = All ]
  lay="$(ipc appgrid layout | tr -d '"')"
  expect "all apps: the grid fills the card body (not a clipped strip): $lay" python3 -c 'import sys; g,c,n=map(int,sys.argv[1].split("|")); sys.exit(0 if g>=c*0.5 and n>0 else 1)' "$lay"
  ipc appgrid search zyxqb >/dev/null; sleep 0.5
  expect "all apps: search narrows the grid" [ "$(ipc appgrid rows | wc -l)" = "1" ]
  ipc appgrid context zyxqb >/dev/null; sleep 0.9
  expect "all apps: the same options on a tile (new window for an app that has one)" [ "$(ipc appgrid ctx | tr -d '"')" = "menu|0|Open;Open in new window;Add to favourites;Pin to dock;App info;Uninstall…" ]
  ipc appgrid ctxkey down >/dev/null; ipc appgrid ctxkey down >/dev/null; ipc appgrid ctxkey enter >/dev/null; sleep 0.4
  expect "all apps: Add to favourites from a tile" [ "$(fav)" = "app:zyxqb-win" ]
  ipc appgrid category Favourites >/dev/null; sleep 0.4
  expect "all apps: the Favourites chip lists it" [ "$(ipc appgrid rows | tr -d '"')" = "app|Zyxqb Win App|Utilities" ]
  ipc appgrid search "" >/dev/null; sleep 0.4
  ipc appgrid clicktile right Zyxqc >/dev/null; sleep 0.4
  expect "all apps: right-click on a tile opens its options" [ "$(ipc appgrid ctx | tr -d '"' | cut -c1-5)" = "menu|" ]
  ipc appgrid clicktile left Zyxqb >/dev/null; sleep 0.4
  expect "all apps: a left-click elsewhere only dismisses (nothing launched, grid still open)" [ "$(ipc appgrid ctx | tr -d '"')" = "closed" ] && [ "$(ipc appgrid state | tr -d '"' | cut -c1-4)" = "true" ]
  ipc appgrid close >/dev/null; sleep 0.3
  ipc appgrid open >/dev/null; sleep 0.6
  ipc appgrid ctxkey down >/dev/null; ipc appgrid ctxkey menu >/dev/null; sleep 0.4
  expect "all apps: the Menu key opens options for the picked tile" [ "$(ipc appgrid ctx | tr -d '"' | cut -c1-5)" = "menu|" ]
  ipc appgrid ctxkey esc >/dev/null; sleep 0.3
  expect "all apps: Esc closes the options only" [ "$(ipc appgrid state | tr -d '"' | cut -c1-4)" = "true" ]
  ipc appgrid close >/dev/null; sleep 0.3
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
