# Sourced by qml-smoke.sh (QML_SMOKE_EXTRA) after the steps ran; uses its ipc/expect helpers.
cap_json() {
  ipc capturePicker status | python3 -c 'import json,sys
s = sys.stdin.read().strip()
v = json.loads(s)
if isinstance(v, str): v = json.loads(v)
print(json.dumps(v))'
}
cap_check() {
  cap_json | python3 -c "import json,sys; d=json.load(sys.stdin); sys.exit(0 if ($1) else 1)"
}
CAP_DIR="$T/rt/obuntu-capture"
mkdir -p "$CAP_DIR"
chmod 700 "$CAP_DIR"

write_req() {
  local id="$1" freeze="${2:-false}" fpath="${3:-}"
  cat > "$CAP_DIR/pick-req.json" <<JSON
{
  "id": "${id}",
  "freeze": ${freeze},
  "mode": "region",
  "resultDir": "${CAP_DIR}",
  "monitors": {
    "eDP-1": { "x": 0, "y": 0, "w": 1280, "h": 800, "scale": 1.0, "freezePath": "${fpath}" }
  },
  "boxes": [
    { "x": 200, "y": 150, "w": 500, "h": 350, "label": "Terminal" },
    { "x": 0, "y": 0, "w": 1280, "h": 800, "label": "FullMonitorShouldBeIgnored" }
  ]
}
JSON
}

wait_res() {
  local f="$CAP_DIR/pick-res-$1.json" i
  for i in $(seq 1 40); do
    [[ -s "$f" ]] && return 0
    sleep 0.05
  done
  return 1
}

# 1. Native capturePicker IPC is ready
expect "capturePicker isReady returns true" [ "$(ipc capturePicker isReady | tr -d '"\r\n ')" = "true" ]

# 2. HotCornersOverlay hides & suppresses when FocusGuard.capturing == true
expect "HotCornersOverlay topLeft sensor is visible before capture" [ "$(ipc harness hotcornervis | tr -d '"')" = "obuntu-hotcorner-topLeft" ]
expect "HotCornersOverlay does not suppress topLeft before capture" [ "$(ipc harness hotcornersuppress topLeft | tr -d '"\r\n ')" = "false" ]
ipc capture begin >/dev/null; sleep 0.2
expect "HotCornersOverlay hides sensors when FocusGuard.capturing is true" [ -z "$(ipc harness hotcornervis | tr -d '"')" ]
expect "HotCornersOverlay shouldSuppress returns true while FocusGuard.capturing is true" [ "$(ipc harness hotcornersuppress topLeft | tr -d '"\r\n ')" = "true" ]
ipc capture end >/dev/null; sleep 0.2
expect "HotCornersOverlay restores topLeft sensor after capture end" [ "$(ipc harness hotcornervis | tr -d '"')" = "obuntu-hotcorner-topLeft" ]

# 3. Open CaptureOverlay from pick-req.json (with real RAM freeze PNG to exercise freeze Image path)
FREEZE_PNG="$CAP_DIR/freeze-smoke.png"
python3 - "$FREEZE_PNG" <<'PY'
import sys
from PIL import Image
Image.new("RGB", (64, 40), (20, 30, 40)).save(sys.argv[1], format="PNG")
PY
write_req "req-1" true "$FREEZE_PNG"
expect "capturePicker open returns true" [ "$(ipc capturePicker open "$CAP_DIR/pick-req.json" | tr -d '"\r\n ')" = "true" ]
sleep 0.4
expect "CaptureOverlay becomes visible" has_vis "obuntu-capture-picker"
expect "CaptureOverlay takes exclusive keyboard focus" has_kb "obuntu-capture-picker"
expect "CaptureOverlay reports open=true, freeze=true and 2 boxes" cap_check 'd["open"] and d["freeze"] and d["id"] == "req-1" and d["boxCount"] == 2'

# 4. Touchpad ergonomics: right-click and middle-click NEVER cancel
ipc harness captureptr click 40 40 right >/dev/null; sleep 0.15
expect "Right-click while idle does NOT cancel CaptureOverlay" cap_check 'd["open"] and d["id"] == "req-1"'
expect "Right-click writes no result file" [ ! -e "$CAP_DIR/pick-res-req-1.json" ]
ipc harness captureptr click 40 40 middle >/dev/null; sleep 0.15
expect "Middle-click while idle does NOT cancel CaptureOverlay" cap_check 'd["open"] and d["id"] == "req-1"'

# 5. Right-click mid-drag cancels ONLY the in-progress drag box, keeping session open
ipc harness captureptr press 10 10 left >/dev/null; sleep 0.1
ipc harness captureptr move 120 120 left >/dev/null; sleep 0.1
expect "Left press + move starts dragging" cap_check 'd["open"] and d["dragging"]'
ipc harness captureptr press 120 120 right >/dev/null; sleep 0.15
expect "Right-click mid-drag clears drag but keeps CaptureOverlay open" cap_check 'd["open"] and not d["dragging"]'
ipc harness captureptr release 120 120 left >/dev/null; sleep 0.15
expect "Left release after right-click drag reset does not confirm or cancel" cap_check 'd["open"] and not d["dragging"]'
expect "Still no result file after mid-drag right-click" [ ! -e "$CAP_DIR/pick-res-req-1.json" ]

# 6. Tiny touchpad slip (< 8x8) on empty background NEVER cancels
ipc harness capturedrag 20 20 23 23 left >/dev/null; sleep 0.2
expect "Tiny slip on empty desktop keeps CaptureOverlay open with hint" cap_check 'd["open"] and "Drag an area" in d["hint"]'
expect "Tiny slip writes no result file" [ ! -e "$CAP_DIR/pick-res-req-1.json" ]

# 7. Real drag starting right at (0, 0) (>= 8x8) confirms region and writes atomic result file
ipc harness capturedrag 0 0 320 240 left >/dev/null
expect "Real drag from (0,0) writes pick-res-req-1.json" wait_res "req-1"
expect "CaptureOverlay closes after real drag" no_vis "obuntu-capture-picker"
expect "CaptureOverlay releases keyboard after real drag" [ -z "$(kb)" ]
expect "Result JSON has status=ok, mode=region, geom=0,0 320x240" python3 -c '
import json, sys
d = json.load(open(sys.argv[1]))
assert d["status"] == "ok", d
assert d["mode"] == "region", d
assert d["geom"] == "0,0 320x240", d
assert d["monitor"] == "eDP-1", d
assert (d["localX"], d["localY"], d["localW"], d["localH"]) == (0, 0, 320, 240), d
' "$CAP_DIR/pick-res-req-1.json"

# 8. Click inside a known window box snap-captures that window (mode=window)
write_req "req-2"
ipc capturePicker open "$CAP_DIR/pick-req.json" >/dev/null; sleep 0.4
ipc harness capturedrag 300 250 302 251 left >/dev/null
expect "Click inside window box writes pick-res-req-2.json" wait_res "req-2"
expect "Window click result has status=ok, mode=window, geom=200,150 500x350" python3 -c '
import json, sys
d = json.load(open(sys.argv[1]))
assert d["status"] == "ok", d
assert d["mode"] == "window", d
assert d["geom"] == "200,150 500x350", d
' "$CAP_DIR/pick-res-req-2.json"

# 9. F key immediately captures full monitor (mode=monitor)
write_req "req-3"
ipc capturePicker open "$CAP_DIR/pick-req.json" >/dev/null; sleep 0.4
ipc harness capturekey F >/dev/null
expect "F key writes pick-res-req-3.json" wait_res "req-3"
expect "F key result has status=ok, mode=monitor, geom=0,0 1280x800" python3 -c '
import json, sys
d = json.load(open(sys.argv[1]))
assert d["status"] == "ok", d
assert d["mode"] == "monitor", d
assert d["geom"] == "0,0 1280x800", d
' "$CAP_DIR/pick-res-req-3.json"

# 10. Escape cancels cleanly and releases keyboard
write_req "req-4"
ipc capturePicker open "$CAP_DIR/pick-req.json" >/dev/null; sleep 0.4
ipc harness capturekey Esc >/dev/null
expect "Esc writes pick-res-req-4.json" wait_res "req-4"
expect "Esc closes CaptureOverlay and releases keyboard" no_vis "obuntu-capture-picker"
expect "Esc leaves no keyboard grab" [ -z "$(kb)" ]
expect "Esc result has status=cancelled" python3 -c '
import json, sys
d = json.load(open(sys.argv[1]))
assert d["status"] == "cancelled", d
' "$CAP_DIR/pick-res-req-4.json"

# 11. Lock screen auto-cancels open CaptureOverlay, releases keyboard, and blocks reopening
LOCKF="$T/rt/fake-lock"
write_req "req-5"
ipc capturePicker open "$CAP_DIR/pick-req.json" >/dev/null; sleep 0.4
expect "CaptureOverlay open before lock" has_kb "obuntu-capture-picker"
: > "$LOCKF"; sleep 0.7
expect "Lock screen auto-cancels CaptureOverlay and writes result" wait_res "req-5"
expect "Lock screen closes CaptureOverlay" no_vis "obuntu-capture-picker"
expect "Lock screen releases all keyboard focus" [ -z "$(kb)" ]
expect "Lock cancel result has status=cancelled, reason=locked" python3 -c '
import json, sys
d = json.load(open(sys.argv[1]))
assert d["status"] == "cancelled" and d.get("reason") == "locked", d
' "$CAP_DIR/pick-res-req-5.json"
write_req "req-6"
ipc capturePicker open "$CAP_DIR/pick-req.json" >/dev/null; sleep 0.4
expect "CaptureOverlay cannot open while locked" no_vis "obuntu-capture-picker"
expect "Blocked open while locked still writes cancelled result" wait_res "req-6"
rm -f "$LOCKF"; sleep 0.3
