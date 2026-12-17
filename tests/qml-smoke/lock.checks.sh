# Sourced by qml-smoke.sh (QML_SMOKE_EXTRA) after the steps ran; uses its ipc/expect helpers.
LOCKF="$T/rt/fake-lock"
lock()   { : > "$LOCKF"; sleep 0.7; }
unlock() { rm -f "$LOCKF"; sleep 0.3; }
card() {  # an approval card (Pilot / AI agent) waiting for an answer
  printf '{"active":true,"status":"confirm","owner":"mcp","owner_label":"Zyxqa Agent","pid":1,"ts":%s,"confirm":{"nonce":"lk1","summary":"MCP click: Send","reason":"Irreversible or sensitive button","pid":1,"deadline":%s}}' \
    "$(date +%s)" "$(( $(date +%s) + 600 ))" > "$XDG_RUNTIME_DIR/obuntu/computer/hud.json"
}
mkdir -p "$T/rt/obuntu/computer"; chmod 700 "$T/rt/obuntu/computer"
export XDG_RUNTIME_DIR="$T/rt"

expect "nothing holds the keyboard to start with" [ -z "$(kb)" ]

# launcher + a panel: both go when the screen locks, and nothing holds the keyboard
ipc launcher open root >/dev/null; sleep 0.6
expect "the launcher takes the keyboard" has_kb "obuntu-launcher"
lock
expect "locking closes the launcher" no_vis "obuntu-launcher"
expect "locked: nothing of ours holds the keyboard" [ -z "$(kb)" ]
ipc launcher open root >/dev/null; sleep 0.6
expect "an IPC call can't open the launcher over the lock screen" no_vis "obuntu-launcher"
expect "locked: still nothing holds the keyboard (launcher asked)" [ -z "$(kb)" ]
ipc panel open network >/dev/null; sleep 0.6
expect "locked: a panel asked for over IPC does not take the keyboard" [ -z "$(kb)" ]
unlock; ipc panel close >/dev/null; sleep 0.4
expect "after unlocking nothing re-grabs the keyboard by itself" [ -z "$(kb)" ]
expect "after unlocking the launcher stays closed" no_vis "obuntu-launcher"

# a panel open before the lock
ipc panel open audio >/dev/null; sleep 0.5
expect "a panel takes the keyboard" has_kb "obuntu-panel"
lock
expect "locking closes the panel" no_vis "obuntu-panel"
expect "locking releases the panel's keyboard" [ -z "$(kb)" ]
expect "locking leaves no click catcher behind" no_vis "obuntu-panel-backdrop"
unlock

# an approval card keeps its pending state through the lock, but not the keyboard
card; sleep 1.2
expect "a pending approval card takes the keyboard" has_kb "obuntu-computer-hud"
lock
expect "locked: the card gives up the keyboard" no_kb "obuntu-computer-hud"
expect "locked: the card is still pending (state kept)" grep -q '"nonce":"lk1"' "$XDG_RUNTIME_DIR/obuntu/computer/hud.json"
unlock
expect "right after unlocking the card does not grab the keyboard yet" no_kb "obuntu-computer-hud"
sleep 1.6
expect "a moment later the pending card asks for the keyboard again" has_kb "obuntu-computer-hud"
rm -f "$XDG_RUNTIME_DIR/obuntu/computer/hud.json"; sleep 1.2
expect "answered/closed card: nothing holds the keyboard" [ -z "$(kb)" ]

# the screensaver ends on lock and never starts over a locked screen
ipc screensaver start >/dev/null; sleep 0.5
expect "the screensaver takes the keyboard" has_kb "obuntu-screensaver"
lock
expect "locking ends the screensaver" no_kb "obuntu-screensaver"
ipc screensaver start >/dev/null; sleep 0.4
expect "the screensaver does not start over the lock screen" [ "$(ipc screensaver isActive | tr -d '"')" = "false" ]
unlock
expect "the end: nothing holds the keyboard" [ -z "$(kb)" ]
