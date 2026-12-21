#!/usr/bin/env bash
# Unit & stand-in integration tests for overlay/usr/local/bin/obuntu-capture:
# - bash syntax check
# - rects() excludes obuntu-hotcorner-*, obuntu-computer-hud, obuntu-osd, backdrop/desktop/capture
# - save-mode RAM-only default and persistence
# - native picker end-to-end: RAM freeze PNG -> pick-req.json -> pick-res-<id>.json -> PIL crop -> wl-copy -> cleanup
# - hardened slurp fallback: hyprpicker mapped poll, slurp -d flag, detailed cancel log
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CAP="$ROOT/overlay/usr/local/bin/obuntu-capture"
COMMON="$ROOT/overlay/usr/local/lib/obuntu/sh/common.sh"

fail=0
ok() { echo "ok - $1"; }
bad() { echo "not ok - $1"; fail=1; }

# 1. Syntax check
if bash -n "$CAP"; then
  ok "obuntu-capture passes bash -n"
else
  bad "obuntu-capture failed bash -n"
fi

T="$(mktemp -d)"
cleanup() { rm -rf "$T"; }
trap cleanup EXIT
mkdir -p "$T/bin" "$T/home" "$T/run" "$T/cfg"
chmod 700 "$T/run"

# Stand-in hyprctl returning 1 monitor, 1 client window, and multiple obuntu-* layers including hotcorners/hud/osd
cat > "$T/bin/hyprctl" <<'SH'
#!/usr/bin/env bash
case "${1:-}" in
  monitors)
    cat <<'JSON'
[{"id":0,"name":"eDP-1","x":0,"y":0,"width":1920,"height":1200,"scale":1.0,"transform":0,"focused":true,"mirrorOf":"none","activeWorkspace":{"id":1}}]
JSON
    ;;
  clients)
    cat <<'JSON'
[{"address":"0x1","at":[100,80],"size":[800,600],"workspace":{"id":1},"hidden":false,"mapped":true,"title":"Editor","class":"dev.editor"}]
JSON
    ;;
  layers)
    cat <<'JSON'
{"eDP-1":{"levels":{"2":[{"namespace":"obuntu-panel","x":1500,"y":30,"w":340,"h":420},{"namespace":"obuntu-panel-backdrop","x":0,"y":0,"w":1920,"h":1200},{"namespace":"obuntu-desktop","x":0,"y":0,"w":1920,"h":1200}],"3":[{"namespace":"obuntu-hotcorner-topLeft","x":0,"y":0,"w":3,"h":3},{"namespace":"obuntu-computer-hud","x":0,"y":0,"w":1920,"h":1200},{"namespace":"obuntu-osd","x":860,"y":1080,"w":200,"h":40},{"namespace":"obuntu-capture-picker","x":0,"y":0,"w":1920,"h":1200},{"namespace":"hyprpicker","x":0,"y":0,"w":1920,"h":1200}]}}}
JSON
    ;;
esac
SH

# Stand-in grim that writes a real PNG with distinct RGB regions so PIL crop can be pixel-verified
cat > "$T/bin/grim" <<'SH'
#!/usr/bin/env bash
echo "$*" >> "$TEST_DIR/grim.log"
out="${@: -1}"
python3 - "$out" <<'PY'
import sys
from PIL import Image
img = Image.new("RGB", (1920, 1200), (10, 20, 30))
# Paint a bright green marker inside (100..500, 80..380)
for y in range(80, 380):
    for x in range(100, 500):
        img.putpixel((x, y), (40, 200, 90))
img.save(sys.argv[1], format="PNG")
PY
SH

# Stand-in wl-copy that saves stdin PNG to a file for verification
cat > "$T/bin/wl-copy" <<'SH'
#!/usr/bin/env bash
cat > "$TEST_DIR/clipboard.png"
SH

cat > "$T/bin/notify-send" <<'SH'
#!/usr/bin/env bash
echo "$*" >> "$TEST_DIR/notify.log"
SH

cat > "$T/bin/logger" <<'SH'
#!/usr/bin/env bash
echo "$*" >> "$TEST_DIR/journal.log"
SH

# Stand-in qs: handles capture begin/end, capturePicker isReady/open/cancel
cat > "$T/bin/qs" <<'SH'
#!/usr/bin/env bash
echo "$*" >> "$TEST_DIR/qs.log"
# Expect: -p <shell> ipc call <target> <fn> [arg]
target="${5:-}"
fn="${6:-}"
arg="${7:-}"
if [[ "$target" == "capturePicker" && "$fn" == "isReady" ]]; then
  echo "true"
  exit 0
fi
if [[ "$target" == "capturePicker" && "$fn" == "open" ]]; then
  cp "$arg" "$TEST_DIR/captured-req.json"
  python3 - "$arg" <<'PY'
import json, os, sys
req = json.load(open(sys.argv[1]))
res_path = os.path.join(req["resultDir"], f"pick-res-{req['id']}.json")
res = {
    "status": "ok",
    "geom": "100,80 400x300",
    "monitor": "eDP-1",
    "localX": 100,
    "localY": 80,
    "localW": 400,
    "localH": 300,
    "mode": "region",
}
tmp = res_path + ".tmp"
open(tmp, "w").write(json.dumps(res))
os.replace(tmp, res_path)
PY
  echo "true"
  exit 0
fi
exit 0
SH

# Stand-in slurp & hyprpicker for fallback test
cat > "$T/bin/slurp" <<'SH'
#!/usr/bin/env bash
echo "$*" > "$TEST_DIR/slurp-args.log"
cat > "$TEST_DIR/slurp-stdin.log"
echo "selection cancelled" >&2
exit 1
SH

cat > "$T/bin/hyprpicker" <<'SH'
#!/usr/bin/env bash
sleep 5
SH

chmod +x "$T/bin/"*

run_cap() {
  env PATH="$T/bin:/usr/bin:/bin" HOME="$T/home" XDG_CONFIG_HOME="$T/cfg" XDG_RUNTIME_DIR="$T/run" \
      OBUNTU_COMMON_SH="$COMMON" TEST_DIR="$T" WAYLAND_DISPLAY="" \
      "$@" bash "$CAP"
}

# 2. RAM-only save-mode default & switching
m0="$(env PATH="$T/bin:/usr/bin:/bin" HOME="$T/home" XDG_CONFIG_HOME="$T/cfg" XDG_RUNTIME_DIR="$T/run" OBUNTU_COMMON_SH="$COMMON" TEST_DIR="$T" bash "$CAP" save-mode status)"
[[ "$m0" == "clipboard" ]] && ok "save-mode defaults to clipboard (RAM-only)" || bad "save-mode default was: $m0"
env PATH="$T/bin:/usr/bin:/bin" HOME="$T/home" XDG_CONFIG_HOME="$T/cfg" XDG_RUNTIME_DIR="$T/run" OBUNTU_COMMON_SH="$COMMON" TEST_DIR="$T" bash "$CAP" save-mode save >/dev/null
m1="$(env PATH="$T/bin:/usr/bin:/bin" HOME="$T/home" XDG_CONFIG_HOME="$T/cfg" XDG_RUNTIME_DIR="$T/run" OBUNTU_COMMON_SH="$COMMON" TEST_DIR="$T" bash "$CAP" save-mode status)"
[[ "$m1" == "save" ]] && ok "save-mode save persists" || bad "save-mode save failed: $m1"
env PATH="$T/bin:/usr/bin:/bin" HOME="$T/home" XDG_CONFIG_HOME="$T/cfg" XDG_RUNTIME_DIR="$T/run" OBUNTU_COMMON_SH="$COMMON" TEST_DIR="$T" bash "$CAP" save-mode clipboard >/dev/null
m2="$(env PATH="$T/bin:/usr/bin:/bin" HOME="$T/home" XDG_CONFIG_HOME="$T/cfg" XDG_RUNTIME_DIR="$T/run" OBUNTU_COMMON_SH="$COMMON" TEST_DIR="$T" bash "$CAP" save-mode status)"
[[ "$m2" == "clipboard" ]] && ok "save-mode clipboard restores RAM-only default" || bad "save-mode clipboard failed: $m2"

# 3. Native backend end-to-end: freeze PNG + pick-req.json + PIL crop + RAM-only + full cleanup
env PATH="$T/bin:/usr/bin:/bin" HOME="$T/home" XDG_CONFIG_HOME="$T/cfg" XDG_RUNTIME_DIR="$T/run" \
    OBUNTU_COMMON_SH="$COMMON" OBUNTU_CAPTURE_BACKEND=native TEST_DIR="$T" WAYLAND_DISPLAY="" \
    bash "$CAP" region

if [[ -s "$T/captured-req.json" ]]; then
  ok "pick_native writes pick-req.json"
else
  bad "pick_native did not write pick-req.json"
fi

if python3 - "$T/captured-req.json" <<'PY'
import json, sys
req = json.load(open(sys.argv[1]))
assert req["freeze"] is True, req
assert "eDP-1" in req["monitors"], req
assert req["monitors"]["eDP-1"]["freezePath"].endswith(".png"), req
labels = [b["label"] for b in req["boxes"]]
assert "Editor" in labels, labels
assert "obuntu-panel" in labels, labels
for forbidden in ("obuntu-hotcorner-topLeft", "obuntu-computer-hud", "obuntu-osd", "obuntu-panel-backdrop", "obuntu-desktop", "obuntu-capture-picker"):
    assert forbidden not in labels, f"forbidden box leaked: {forbidden}"
PY
then
  ok "pick-req.json has freezePath, window/panel boxes, and excludes hotcorner/hud/osd/backdrop"
else
  bad "pick-req.json validation failed"
fi

if python3 - "$T/clipboard.png" <<'PY'
import sys
from PIL import Image
im = Image.open(sys.argv[1])
assert im.size == (400, 300), im.size
assert im.getpixel((10, 10)) == (40, 200, 90), im.getpixel((10, 10))
PY
then
  ok "shoot crops RAM freeze PNG to exact 400x300 pixels and copies to clipboard"
else
  bad "cropped clipboard PNG verification failed"
fi

if [[ ! -d "$T/home/Pictures/Obuntu-Captures" ]]; then
  ok "RAM-only default writes nothing to Pictures/Obuntu-Captures"
else
  bad "RAM-only default unexpectedly created Pictures/Obuntu-Captures"
fi

leftover="$(find "$T/run/obuntu-capture" -maxdepth 1 \( -name 'freeze-*.png' -o -name 'pick-req.json' -o -name 'pick-res-*.json' \) 2>/dev/null || true)"
if [[ -z "$leftover" ]]; then
  ok "EXIT trap cleaned up all freeze-*.png, pick-req.json, and pick-res-*.json"
else
  bad "leftover temp files in RAM_CAP_DIR: $leftover"
fi

if grep -q "ipc call capture begin" "$T/qs.log" && grep -q "ipc call capture end" "$T/qs.log"; then
  ok "native capture calls shell_capture begin and end"
else
  bad "shell_capture begin/end missing in qs.log"
fi

# 4. Hardened slurp fallback: rects() filtering, -d flag, detailed cancel log
rm -f "$T/journal.log" "$T/slurp-args.log" "$T/slurp-stdin.log"
env PATH="$T/bin:/usr/bin:/bin" HOME="$T/home" XDG_CONFIG_HOME="$T/cfg" XDG_RUNTIME_DIR="$T/run" \
    OBUNTU_COMMON_SH="$COMMON" OBUNTU_CAPTURE_BACKEND=slurp TEST_DIR="$T" WAYLAND_DISPLAY="" \
    bash "$CAP" region

grep -q -- "-d" "$T/slurp-args.log" && ok "slurp fallback passes -d (dimensions)" || bad "slurp fallback missing -d"
if grep -q "100,80 800x600" "$T/slurp-stdin.log" \
   && grep -q "1500,30 340x420" "$T/slurp-stdin.log" \
   && ! grep -q "0,0 3x3" "$T/slurp-stdin.log" \
   && ! grep -q "860,1080 200x40" "$T/slurp-stdin.log"; then
  ok "slurp rects() includes window + panel and excludes hotcorner (3x3) and osd"
else
  bad "slurp rects() box filtering failed: $(cat "$T/slurp-stdin.log")"
fi

if grep -q "cancelled (region) rc=1 msg=selection cancelled" "$T/journal.log"; then
  ok "slurp cancel logs exact rc and msg"
else
  bad "slurp cancel log missing rc/msg: $(cat "$T/journal.log")"
fi

echo
if (( fail )); then
  echo "obuntu-capture checks FAILED"
  exit 1
fi
echo "all obuntu-capture checks passed"
