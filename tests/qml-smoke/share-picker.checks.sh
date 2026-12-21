# Sourced by qml-smoke.sh (QML_SMOKE_EXTRA) after the steps ran; uses its ipc/expect helpers.
like() { [[ "$1" == $2 ]]; }
st() { ipc harness sharestate | tr -d '"'; }
key() { ipc harness sharekey "$1" >/dev/null; sleep 0.25; }
click() { ipc harness shareclick "$1" "${2:-}" >/dev/null; sleep 0.3; }
shot() { [[ -n "${shots:-}" ]] && { ipc harness grab "$shots/share-$1" >/dev/null; sleep 1; }; }
RES="$T/rt/obuntu/share-test.json"
jget() { python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); v=d
for k in sys.argv[2].split("."): v=v.get(k) if isinstance(v,dict) else None
print("" if v is None else str(v).lower() if isinstance(v,bool) else v)' "$RES" "$1"; }
# ask <nonce> [extra spec json fields]: the request the way obuntu-share-picker sends it
ask() {
  rm -f "$RES"
  local spec
  spec="$(python3 - "$1" "$RES" "${2:-}" <<'PY'
import base64, json, sys
nonce, res, extra = sys.argv[1:4]
spec = {"nonce": nonce, "result": res, "stub": True, "app": "org.mozilla.firefox", "appLabel": "firefox", "remember": True, "rememberable": True,
        "screens": [{"name": "eDP-1", "desc": "Built-in", "w": 1920, "h": 1080, "x": 0, "y": 0, "focused": True},
                    {"name": "HDMI-A-1", "desc": "Dell U2720Q", "w": 2560, "h": 1440, "x": 1920, "y": 0, "focused": False}],
        "windows": [{"handle": 4101, "class": "thunar", "title": "Documents", "addr": "a1"},
                    {"handle": 4102, "class": "foot", "title": "Terminal", "addr": "a2"},
                    {"handle": 4103, "class": "zyxqb-win", "title": "Home page", "addr": "a3"}]}
if extra: spec.update(json.loads(extra))
print("b64:" + base64.b64encode(json.dumps(spec).encode()).decode())
PY
)"
  ipc sharepicker ask "$spec" >/dev/null; sleep 0.8
}
waitres() { for _ in $(seq 1 30); do [[ -s "$RES" ]] && return 0; sleep 0.2; done; return 1; }

# --- 1. opens on Screens, focused screen chosen, remember on (the portal's allow-token setting), keyboard held
ask n1
expect "opens: Screens tab, the focused screen chosen, remember on, asking app named" like "$(st)" 'open|screens|eDP-1|remember|*|ready'
expect "asking app is named (firefox when no launcher entry is known)" like "$(st)" '*|firefox|*'
expect "it takes the keyboard while open" has_kb "obuntu-share-picker"
expect "one tile per screen, the chosen one marked" [ "$(ipc harness sharecells | tr -d '"')" = "*eDP-1;HDMI-A-1" ]
shot screens
key Right
expect "Right chooses the next screen" like "$(st)" 'open|screens|HDMI-A-1|*'
key Right
expect "Right stops at the last screen" like "$(st)" 'open|screens|HDMI-A-1|*'
key Home
expect "Home chooses the first screen" like "$(st)" 'open|screens|eDP-1|*'

# --- 2. Windows tab (key 2): first window chosen, arrows move, empty list can't be shared
key 2
expect "2 switches to Windows with the first window chosen" like "$(st)" 'open|windows|4101|*|ready'
key Right; key Right
expect "arrows move through the windows" like "$(st)" 'open|windows|4103|*'
expect "windows are listed by title" [ "$(ipc harness sharecells | tr -d '"')" = "Documents;Terminal;*Home page" ]
shot windows
key PageDown
expect "Page Down goes on to Region" like "$(st)" 'open|region|*'
key PageUp
expect "Page Up goes back to Windows (selection kept)" like "$(st)" 'open|windows|4103|*'

# --- 3. Region: starts as the centre half of the screen, drag draws a new one, arrows move, Shift+arrows resize
key 3
expect "Region starts with the middle half of the chosen screen" like "$(st)" 'open|region|eDP-1@480,270,960,540|*|ready'
click drag "0.25,0.25,0.75,0.5"
expect "dragging on the preview chooses that area (in the screen's own pixels)" like "$(st)" 'open|region|eDP-1@480,270,960,270|*'
key Right; key Down
expect "arrows move the area" like "$(st)" 'open|region|eDP-1@504,294,960,270|*'
key Shift+Right; key Shift+Down
expect "Shift+arrows resize it" like "$(st)" 'open|region|eDP-1@504,294,984,294|*'
click drag "0.5,0.5,0.5,0.5"
expect "an empty drag can't be shared" like "$(st)" '*|empty'
click drag "0.1,0.1,0.9,0.9"
click screen HDMI-A-1
expect "choosing another screen restarts the area on it" like "$(st)" 'open|region|HDMI-A-1@640,360,1280,720|*'
shot region
click drag "0.5,0.25,1.5,0.75"
expect "a drag past the edge stays on the screen" like "$(st)" 'open|region|HDMI-A-1@1280,360,1280,720|*'

# --- 4. Share a region: answer carries the request's nonce, the screen and screen-relative coordinates, remember on
key Enter; sleep 0.5
waitres
expect "closed after Share" like "$(st)" 'closed*'
expect "nothing holds the keyboard afterwards" [ -z "$(kb)" ]
expect "answer: ok, kind region, nonce echoed" [ "$(jget ok)/$(jget kind)/$(jget nonce)" = "true/region/n1" ]
expect "answer: region is on HDMI-A-1, in that screen's pixels" [ "$(jget region.screen) $(jget region.x),$(jget region.y),$(jget region.w),$(jget region.h)" = "HDMI-A-1 1280,360,1280,720" ]
expect "answer: remember was on" [ "$(jget remember)" = true ]
expect "the answer file is private (0600)" [ "$(stat -c %a "$RES")" = 600 ]

# --- 5. Share a window with Remember switched off; Enter on the Windows tab
ask n2
key 2; key Right
click remember
expect "remember toggles off" like "$(st)" 'open|windows|4102|once|*'
click share; waitres
expect "answer: window 4102, remember off" [ "$(jget kind)/$(jget handle)/$(jget remember)/$(jget nonce)" = "window/4102/false/n2" ]

# --- 6. Share a screen (click a tile) and Esc = share nothing
ask n3
click cell HDMI-A-1
expect "clicking a tile chooses it" like "$(st)" 'open|screens|HDMI-A-1|*'
key Enter; waitres
expect "answer: screen HDMI-A-1" [ "$(jget kind)/$(jget screen)/$(jget remember)" = "screen/HDMI-A-1/true" ]
ask n4
key Esc; waitres
expect "Esc answers ok:false with the nonce, nothing chosen" [ "$(jget ok)/$(jget nonce)/$(jget kind)" = "false/n4/" ]
expect "Esc closes the picker" like "$(st)" 'closed*'
ask n5
click cancel; waitres
expect "Cancel answers ok:false" [ "$(jget ok)" = false ]

# --- 7. Apps that can't be remembered (no id): no remember box, answer never says remember
ask n6 '{"app":"","appLabel":"","rememberable":false,"remember":true}'
expect "unknown app: remember is off" like "$(st)" 'open|screens|eDP-1|once|An app|ready'
shot unknown-app
click share; waitres
expect "answer for an unknown app: remember false" [ "$(jget remember)" = false ]

# --- 8. No windows open: the Windows tab is empty and Enter shares nothing
ask n7 '{"windows":[]}'
key 2
expect "empty Windows tab can't be shared" like "$(st)" 'open|windows|0|*|empty'
shot no-windows
key Enter; sleep 0.4
expect "Enter on an empty choice does nothing (still open)" like "$(st)" 'open|windows|*'
key Esc; waitres

# --- 9. A second request replaces the first: the first is answered Cancel with its own nonce
ask n8
cp "$RES" "$RES.keep" 2>/dev/null
RES8="$T/rt/obuntu/share-test8.json"
ask n9 "{\"result\":\"$RES8\"}" 
sleep 0.5
expect "the replaced request is answered ok:false" bash -c 'python3 -c "import json,sys; d=json.load(open(sys.argv[1])); sys.exit(0 if d[\"nonce\"]==\"n8\" and not d[\"ok\"] else 1)" "$0"' "$T/rt/obuntu/share-test.json"
expect "the new request is open" like "$(st)" 'open|*'
expect "active reports the open request's nonce" [ "$(ipc sharepicker active | tr -d '"')" = n9 ]
ipc sharepicker cancel "wrong" >/dev/null; sleep 0.3
expect "cancel with another nonce does nothing" like "$(st)" 'open|*'
ipc sharepicker cancel n9 >/dev/null; sleep 0.5
expect "cancel with its nonce closes it" like "$(st)" 'closed*'
expect "cancelled by nonce: answered ok:false at its own path" [ "$(python3 -c "import json,sys; d=json.load(open(sys.argv[1])); print(d['nonce'], d['ok'])" "$RES8")" = "n9 False" ]

# --- 10. A password prompt hides it and takes the keyboard; the choices are still there afterwards
ask n10
click cell HDMI-A-1
ipc harness event openwindow "a1b2,1,hyprpolkitagent,Authenticate" >/dev/null; sleep 0.5
expect "password prompt hides the picker" no_vis "obuntu-share-picker"
expect "and nothing of ours holds the keyboard" [ -z "$(kb)" ]
ipc harness event closewindow "a1b2" >/dev/null; sleep 0.5
expect "after it, the picker is back with the same choice" like "$(st)" 'open|screens|HDMI-A-1|*'
click cancel; waitres

# --- 11. Privacy & security > Screen sharing: the remembered apps, each with Forget
ipc panel open security >/dev/null; sleep 0.8
expect "the Security panel has a Screen sharing row" grep -q '"name":"Screen sharing' <<<"$(ipc ui describe)"
ipc panel open screenshare >/dev/null; sleep 1.2
d="$(ipc ui describe)"
expect "the remembered apps are listed (by launcher name, or program name)" bash -c 'grep -q "Zyxqa Recent App" <<<"$0" && grep -q "zyxqc core" <<<"$0"' "$d"
expect "each has a Forget button named for it" grep -q '"name":"Forget Zyxqa Recent App: ask every time"' <<<"$d"
expect "there is a Forget all" grep -q '"name":"Forget all apps: ask every time"' <<<"$d"
shot manager
ipc panel close >/dev/null
