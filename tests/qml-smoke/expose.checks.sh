# Sourced by qml-smoke.sh (QML_SMOKE_EXTRA) after the steps ran; uses its ipc/expect helpers.
st_json() {
  ipc expose status | python3 -c 'import json,sys
s = sys.stdin.read().strip()
v = json.loads(s)
if isinstance(v, str): v = json.loads(v)
print(json.dumps(v))'
}
jq_check() {  # python expression against parsed status dict `d`
  st_json | python3 -c "import json,sys; d=json.load(sys.stdin); sys.exit(0 if ($1) else 1)"
}

# 1. HotCornersOverlay starts with ONLY topLeft active (zero sensors for "off" corners) and takes no keyboard
corners="$(ipc harness exposecorners | tr -d '"')"
expect "HotCornersOverlay creates only the enabled topLeft sensor" [ "$corners" = "obuntu-hotcorner-topLeft" ]
expect "HotCornersOverlay never holds keyboard focus" [ -z "$(kb)" ]

# 2. Inject mock windows across workspaces 1 & 2, including a minimized window, a floating window, and a CE+ sensitive window
MOCK_WINS='{"activeWorkspace":1,"activeClass":"zen","workspaces":[1,2],"windows":[
  {"address":"0x100","title":"Architecture Docs","appClass":"zen","workspaceId":1,"activated":true,"focusHistoryID":0},
  {"address":"0x200","title":"Ghostty Terminal","appClass":"com.mitchellh.ghostty","workspaceId":1,"floating":true,"focusHistoryID":1},
  {"address":"0x300","title":"KeepassXC Vault","appClass":"keepassxc","workspaceId":2,"focusHistoryID":2},
  {"address":"0x400","title":"Release Notes","appClass":"zen","workspaceId":2,"minimized":true,"focusHistoryID":3}
]}'
ipc harness exposewins "$MOCK_WINS" >/dev/null; sleep 0.3

# 3. Open Exposé in all mode: visible, takes keyboard, renders all 4 windows & workspace strip
ipc expose all >/dev/null; sleep 0.5
expect "Exposé overlay opens and becomes visible" has_vis "obuntu-expose"
expect "Exposé overlay takes keyboard focus" has_kb "obuntu-expose"
expect "Exposé reports active=true, mode=all, 4 windows, workspaces [1,2], nextEmptyWs=3" \
  jq_check 'd["active"] and d["mode"] == "all" and d["windowCount"] == 4 and d["workspaces"] == [1, 2] and d["nextEmptyWs"] == 3'
expect "KeePassXC window is flagged sensitive for CE+ privacy blur" \
  jq_check 'any(w["appClass"] == "keepassxc" and w["sensitive"] for w in d["windows"])'
expect "Minimized window is included and flagged minimized" \
  jq_check 'any(w["address"] == "0x400" and w["minimized"] for w in d["windows"])'

# 4. Type-to-search filters live; Esc clears search first without closing Exposé
ipc harness exposesearch "Ghostty" >/dev/null; sleep 0.3
expect "Search filters down to matching Ghostty window" \
  jq_check 'd["windowCount"] == 1 and d["windows"][0]["address"] == "0x200"'
ipc harness exposekey Esc >/dev/null; sleep 0.3
expect "First Esc clears search while keeping Exposé open" \
  jq_check 'd["active"] and d["query"] == "" and d["windowCount"] == 4'

# 5. Tab toggles workspace scope (All windows <-> Current workspace)
ipc harness exposekey Tab >/dev/null; sleep 0.3
expect "Tab toggles to current workspace scope (2 non-minimized WS 1 windows)" \
  jq_check 'd["scope"] == "workspace" and d["windowCount"] == 2'
ipc harness exposekey Tab >/dev/null; sleep 0.3
expect "Tab toggles back to all windows scope" \
  jq_check 'd["scope"] == "all" and d["windowCount"] == 4'

# 6. Quick Look (Space & Shift+Space): enlarges selected card; Esc/Space restores without closing Exposé
ipc harness exposekey Space >/dev/null; sleep 0.3
expect "Space opens Quick Look on selected window" \
  jq_check 'd["active"] and d["quickLook"] == "0x100" and not d["quickLookSlow"]'
ipc harness exposekey Esc >/dev/null; sleep 0.3
expect "Esc closes Quick Look while keeping Exposé open" \
  jq_check 'd["active"] and d["quickLook"] == ""'
ipc harness exposekey Shift+Space >/dev/null; sleep 0.3
expect "Shift+Space opens Quick Look with slow animation" \
  jq_check 'd["active"] and d["quickLook"] == "0x100" and d["quickLookSlow"]'
ipc harness exposekey Space >/dev/null; sleep 0.3
expect "Space closes Quick Look cleanly" \
  jq_check 'd["active"] and d["quickLook"] == ""'

# 7. Drag-and-drop window card onto workspace + (WS 3) moves window while keeping Exposé open
ipc harness exposedrop 0x200 3 >/dev/null; sleep 0.3
expect "Drag-to-workspace moves window to WS 3 while keeping Exposé open" \
  jq_check 'd["active"] and 3 in d["workspaces"] and any(w["address"] == "0x200" and w["workspaceId"] == 3 for w in d["windows"]) and "move 0x200 -> 3" in d["stubLog"]'

# 8. Keyboard navigation + Shift+Q closes selected window while keeping Exposé open
ipc harness exposekey Right >/dev/null; sleep 0.2
ipc harness exposekey Shift+Q >/dev/null; sleep 0.3
expect "Shift+Q closes the selected window while keeping Exposé open" \
  jq_check 'd["active"] and d["windowCount"] == 3 and any(s.startswith("close ") for s in d["stubLog"])'

# 9. App Windows mode filters to active app class
ipc harness exposewins "$MOCK_WINS" >/dev/null; sleep 0.2
ipc expose app >/dev/null; sleep 0.4
expect "App Windows mode shows only active app (zen) windows" \
  jq_check 'd["active"] and d["mode"] == "app" and d["appFilter"] == "zen" and d["windowCount"] == 2'

# 10. Selecting floating window activates with alterzorder top and releases keyboard
ipc expose all >/dev/null; sleep 0.4
ipc harness exposekey Right >/dev/null; sleep 0.2
ipc harness exposekey Enter >/dev/null; sleep 0.4
expect "Enter on floating window closes Exposé, focuses with top zorder, and releases keyboard" \
  jq_check 'not d["active"] and "activate 0x200 top" in d["stubLog"]'
expect "Keyboard focus released after activation" [ -z "$(kb)" ]

# 11. Selecting minimized window restores it cleanly
ipc expose all >/dev/null; sleep 0.4
ipc harness exposekey End >/dev/null; sleep 0.2
ipc harness exposekey Enter >/dev/null; sleep 0.4
expect "Enter on minimized window logs restore and closes Exposé" \
  jq_check 'not d["active"] and "restore 0x400" in d["stubLog"]'

# 12. Config hot-reload updates HotCornersOverlay sensors dynamically
mkdir -p "$T/home/.config/obuntu"
cat > "$T/home/.config/obuntu/expose.json" <<'JSON'
{
  "livePreviews": false,
  "workspaceStrip": true,
  "defaultScope": "all",
  "showCloseButton": true,
  "hotCornerDelayMs": 150,
  "disableHotCornersInFullscreen": true,
  "hotCorners": {
    "topLeft": "all",
    "topRight": "lock",
    "bottomLeft": "off",
    "bottomRight": "off"
  }
}
JSON
ipc expose reload >/dev/null; sleep 0.6
corners2="$(ipc harness exposecorners | tr -d '"')"
expect "Config reload adds topRight hot-corner sensor and keeps off corners uncreated" \
  [ "$corners2" = "obuntu-hotcorner-topLeft,obuntu-hotcorner-topRight" ]
expect "Config reload updates livePreviews=false" jq_check 'not d["livePreviews"]'

# 13. Lock screen closes Exposé immediately, releases keyboard, and blocks reopening
LOCKF="$T/rt/fake-lock"
ipc expose all >/dev/null; sleep 0.4
expect "Exposé open before lock" has_kb "obuntu-expose"
: > "$LOCKF"; sleep 0.7
expect "Lock screen closes Exposé" no_vis "obuntu-expose"
expect "Lock screen releases all keyboard focus" [ -z "$(kb)" ]
ipc expose all >/dev/null; sleep 0.4
expect "IPC expose all cannot open while locked" no_vis "obuntu-expose"
rm -f "$LOCKF"; sleep 0.3
