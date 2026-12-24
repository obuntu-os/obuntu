#!/usr/bin/env bash
# Offline unit tests for Obuntu's Flea file manager migration:
# - obuntu.appimage menu-action plugin protocol v1
# - obuntu.tailscale rail-section plugin protocol v1 (offline + mocked tailnet peers)
# - obuntu-launch files (Flea-first + Thunar fallback)
# - obuntu-connect SMB/SFTP bookmark sync + Flea launch
# - obuntu-flea-setup idempotence and preservation of custom user file-manager choices
# - obuntu-theme-set writing ~/.config/flea/colors.toml
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT

fail() { echo "FAIL: $*" >&2; exit 1; }

# 1. Validate manifests + live `flea plugin validate` when flea is installed
for pid in obuntu.appimage obuntu.android obuntu.tailscale; do
  pdir="$ROOT/overlay/usr/share/obuntu/flea/plugins/$pid"
  [[ -f "$pdir/manifest.json" ]] || fail "missing manifest for $pid"
  [[ -x "$pdir/run.py" ]] || fail "non-executable run.py for $pid"
  python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); assert d["schemaVersion"]==1 and d["id"]==sys.argv[2]' "$pdir/manifest.json" "$pid"
  if command -v flea >/dev/null 2>&1; then
    flea plugin validate "$pdir" || fail "flea plugin validate failed for $pid"
  fi
done

# 2. Test obuntu.appimage NDJSON protocol (hello -> ready, run add & sandbox -> done)
mkdir -p "$T/bin"
cat > "$T/bin/obuntu-appimage" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$FAKE_LOG"
exit 0
EOF
chmod +x "$T/bin/obuntu-appimage"

app_out="$(FAKE_LOG="$T/appimage.log" PATH="$T/bin:/usr/bin:/bin" python3 - "$ROOT/overlay/usr/share/obuntu/flea/plugins/obuntu.appimage/run.py" <<'PY'
import json, subprocess, sys
p = subprocess.Popen([sys.executable, sys.argv[1]], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
def rpc(obj):
    p.stdin.write(json.dumps(obj) + "\n")
    p.stdin.flush()
    out = []
    while True:
        line = p.stdout.readline()
        assert line, "unexpected EOF"
        msg = json.loads(line)
        out.append(msg)
        if msg.get("op") != "progress":
            return out
r0 = rpc({"op": "hello", "protocolVersion": 1, "flea": "0.5.1", "language": "en", "decimal": ".", "settings": {}, "kinds": ["menu-action"]})
assert r0[-1] == {"op": "ready", "protocolVersion": 1}, r0
r1 = rpc({"op": "run", "action": "add", "paths": ["/tmp/Demo.AppImage"], "settings": {}})
assert r1[-1]["op"] == "done", r1
r2 = rpc({"op": "run", "action": "sandbox", "paths": ["/tmp/Demo.AppImage"], "settings": {}})
assert r2[-1]["op"] == "done", r2
p.stdin.write(json.dumps({"op": "cancel"}) + "\n")
p.stdin.flush()
p.wait(timeout=5)
print("appimage-ok")
PY
)"
[[ "$app_out" == "appimage-ok" ]] || fail "appimage plugin protocol failed: $app_out"
sleep 0.2
grep -q "add --move /tmp/Demo.AppImage" "$T/appimage.log" || fail "appimage add did not call helper"
grep -q "run --sandbox /tmp/Demo.AppImage" "$T/appimage.log" || fail "appimage sandbox did not call helper"

# 2b. Test obuntu.android NDJSON protocol (hello -> ready, run install -> progress + done)
cat > "$T/bin/obuntu-android" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$FAKE_ANDROID_LOG"
echo "Installed Demo App (org.example.demo). Find it in Super+Space or the Dock."
exit 0
EOF
chmod +x "$T/bin/obuntu-android"

and_out="$(FAKE_ANDROID_LOG="$T/android.log" PATH="$T/bin:/usr/bin:/bin" python3 - "$ROOT/overlay/usr/share/obuntu/flea/plugins/obuntu.android/run.py" <<'PY'
import json, subprocess, sys
p = subprocess.Popen([sys.executable, sys.argv[1]], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
def rpc(obj):
    p.stdin.write(json.dumps(obj) + "\n")
    p.stdin.flush()
    out = []
    while True:
        line = p.stdout.readline()
        assert line, "unexpected EOF"
        msg = json.loads(line)
        out.append(msg)
        if msg.get("op") != "progress":
            return out
r0 = rpc({"op": "hello", "protocolVersion": 1, "flea": "0.5.1", "language": "en", "decimal": ".", "settings": {}, "kinds": ["menu-action"]})
assert r0[-1] == {"op": "ready", "protocolVersion": 1}, r0
r1 = rpc({"op": "run", "action": "install", "paths": ["/tmp/Demo.apk"], "settings": {}})
assert r1[0]["op"] == "progress" and r1[-1]["op"] == "done", r1
p.stdin.write(json.dumps({"op": "cancel"}) + "\n")
p.stdin.flush()
p.wait(timeout=5)
print("android-ok")
PY
)"
[[ "$and_out" == "android-ok" ]] || fail "android plugin protocol failed: $and_out"
grep -q "install /tmp/Demo.apk" "$T/android.log" || fail "android install did not call helper"

# 3. Test obuntu.tailscale NDJSON protocol (offline + mocked tailnet peers)
ts_off="$(PATH="/usr/bin:/bin" XDG_CACHE_HOME="$T/empty-cache" python3 - "$ROOT/overlay/usr/share/obuntu/flea/plugins/obuntu.tailscale/run.py" <<'PY'
import json, subprocess, sys
p = subprocess.Popen([sys.executable, sys.argv[1]], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
p.stdin.write(json.dumps({"op": "hello", "protocolVersion": 1}) + "\n")
p.stdin.flush()
assert json.loads(p.stdout.readline())["op"] == "ready"
p.stdin.write(json.dumps({"op": "section"}) + "\n")
p.stdin.flush()
sec = json.loads(p.stdout.readline())
assert sec["op"] == "section" and isinstance(sec["rows"], list)
p.stdin.write(json.dumps({"op": "cancel"}) + "\n")
p.stdin.flush()
p.wait(timeout=5)
print("ts-offline-ok")
PY
)"
[[ "$ts_off" == "ts-offline-ok" ]] || fail "tailscale plugin offline check failed"

cat > "$T/bin/tailscale" <<'EOF'
#!/usr/bin/env bash
cat <<'JSON'
{
  "BackendState": "Running",
  "Peer": {
    "k1": {"HostName": "nas-win", "DNSName": "nas-win.tail.example.", "TailscaleIPs": ["127.0.0.1"], "OS": "windows", "Online": false, "SSH_HostKeys": []},
    "k2": {"HostName": "dev-linux", "DNSName": "dev-linux.tail.example.", "TailscaleIPs": ["100.64.0.9"], "OS": "linux", "Online": true, "SSH_HostKeys": ["ssh-ed25519 AAAA"]}
  }
}
JSON
EOF
chmod +x "$T/bin/tailscale"
mkdir -p "$T/cache/obuntu"
printf '{"nas-win": "smb://nas-win.tail.example/"}\n' > "$T/cache/obuntu/tailscale-places.json"

ts_on="$(PATH="$T/bin:/usr/bin:/bin" XDG_CACHE_HOME="$T/cache" python3 - "$ROOT/overlay/usr/share/obuntu/flea/plugins/obuntu.tailscale/run.py" <<'PY'
import json, subprocess, sys
p = subprocess.Popen([sys.executable, sys.argv[1]], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
p.stdin.write(json.dumps({"op": "hello", "protocolVersion": 1}) + "\n")
p.stdin.flush()
assert json.loads(p.stdout.readline())["op"] == "ready"
p.stdin.write(json.dumps({"op": "section"}) + "\n")
p.stdin.flush()
sec = json.loads(p.stdout.readline())
rows = {r["label"]: r for r in sec["rows"]}
assert rows["dev-linux"]["opens"] == "sftp://dev-linux.tail.example/", rows
assert rows["dev-linux"]["state"] == "on", rows
assert rows["nas-win"]["opens"] == "smb://nas-win.tail.example/", rows
assert rows["nas-win"]["state"] == "off", rows
p.stdin.write(json.dumps({"op": "cancel"}) + "\n")
p.stdin.flush()
p.wait(timeout=5)
print("ts-online-ok")
PY
)"
[[ "$ts_on" == "ts-online-ok" ]] || fail "tailscale plugin online peers check failed"

# 4. Test obuntu-launch files prefers flea --gui, falls back to thunar
mkdir -p "$T/flea-bin" "$T/thunar-bin"
cat > "$T/flea-bin/flea" <<'EOF'
#!/usr/bin/env bash
echo "flea $*"
EOF
cat > "$T/flea-bin/thunar" <<'EOF'
#!/usr/bin/env bash
echo "thunar $*"
EOF
cp "$T/flea-bin/thunar" "$T/thunar-bin/thunar"
chmod +x "$T/flea-bin/flea" "$T/flea-bin/thunar" "$T/thunar-bin/thunar"

got_flea="$(PATH="$T/flea-bin:/usr/bin:/bin" "$ROOT/overlay/usr/local/bin/obuntu-launch" files)"
[[ "$got_flea" == "flea --gui" ]] || fail "obuntu-launch files expected 'flea --gui', got '$got_flea'"
# Exclude /usr/bin (which may have real /usr/bin/flea installed) when verifying Thunar fallback
ln -sf /usr/bin/env "$T/thunar-bin/env"
ln -sf /usr/bin/bash "$T/thunar-bin/bash"
got_fallback="$(PATH="$T/thunar-bin" "$ROOT/overlay/usr/local/bin/obuntu-launch" files)"
[[ "$got_fallback" == "thunar " || "$got_fallback" == "thunar" ]] || fail "obuntu-launch files fallback failed: '$got_fallback'"

# 5. Test obuntu-connect add writes gtk-3.0/bookmarks (read by Flea) & opens Flea
mkdir -p "$T/home/.config"
HOME="$T/home" XDG_CONFIG_HOME="$T/home/.config" PATH="$T/flea-bin:/usr/bin:/bin" \
  python3 "$ROOT/overlay/usr/local/bin/obuntu-connect" add "smb://files.local/media" "Media NAS" --no-open >/dev/null
grep -q '^smb://files.local/media Media NAS$' "$T/home/.config/gtk-3.0/bookmarks" || fail "obuntu-connect did not write bookmark"

# 6. Test obuntu-theme-set generates valid ~/.config/flea/colors.toml
if [[ -d "$ROOT/overlay/usr/share/obuntu/themes/obuntu-obsidian" ]]; then
  HOME="$T/home" XDG_CONFIG_HOME="$T/home/.config" PYTHONPATH="$ROOT/overlay/usr/local/lib/obuntu" python3 - "$ROOT" <<'PY'
import importlib.machinery, importlib.util, pathlib, sys
root = pathlib.Path(sys.argv[1])
loader = importlib.machinery.SourceFileLoader("obuntu_theme_set", str(root / "overlay/usr/local/bin/obuntu-theme-set"))
spec = importlib.util.spec_from_loader(loader.name, loader)
mod = importlib.util.module_from_spec(spec)
loader.exec_module(mod)
mod.THEMES_DIR = root / "overlay/usr/share/obuntu/themes"
mod.USER_THEMES_DIR = pathlib.Path.home() / ".config/obuntu/themes"
mod.CURRENT_DIR = pathlib.Path.home() / ".config/obuntu/current"
mod.STATE_DIR = pathlib.Path.home() / ".local/state/obuntu"
mod.PREV_FILE = mod.STATE_DIR / "previous-theme"
mod.CUR_FILE = mod.STATE_DIR / "current-theme"
mod.apply_theme("obuntu-obsidian", reload_apps=False)
flea_colors = (pathlib.Path.home() / ".config/flea/colors.toml").read_text()
for key in ("background", "dark_background", "foreground", "accent", "red", "green", "yellow", "cyan", "blue", "magenta"):
    assert f"{key} = \"#" in flea_colors, f"missing {key} in {flea_colors}"
PY
fi

# 7. Test obuntu-flea-setup preserves a deliberate non-Thunar default file manager
mkdir -p "$T/setup-bin" "$T/setup-home/.config/flea"
printf 'background = "#000000"\n' > "$T/setup-home/.config/flea/colors.toml"
cat > "$T/setup-bin/flea" <<'EOF'
#!/usr/bin/env bash
printf 'flea %s\n' "$*" >> "$SETUP_LOG"
[[ "$1" == "plugin" && "$2" == "list" ]] && echo '[]'
exit 0
EOF
cat > "$T/setup-bin/xdg-mime" <<'EOF'
#!/usr/bin/env bash
if [[ "$1" == "query" ]]; then
  echo "org.kde.dolphin.desktop"
  exit 0
fi
printf 'xdg-mime %s\n' "$*" >> "$SETUP_LOG"
EOF
chmod +x "$T/setup-bin/flea" "$T/setup-bin/xdg-mime"
SETUP_LOG="$T/setup.log" HOME="$T/setup-home" XDG_CONFIG_HOME="$T/setup-home/.config" XDG_STATE_HOME="$T/setup-home/.local/state" \
  PATH="$T/setup-bin:/usr/bin:/bin" "$ROOT/overlay/usr/local/bin/obuntu-flea-setup"
if grep -q "xdg-mime default com.thisisgm.flea.desktop" "$T/setup.log" 2>/dev/null; then
  fail "obuntu-flea-setup clobbered custom user file manager org.kde.dolphin.desktop"
fi

# 8. With Flea's own Tailnet list (0.6 and later) ours steps aside once, and machines that are switched off stay hidden
cat > "$T/setup-bin/flea" <<'EOF'
#!/usr/bin/env bash
printf 'flea %s\n' "$*" >> "$SETUP_LOG"
[[ "$1 $2" == "plugin list" ]] && printf 'flea.tailscale\tenabled\tTailscale\trail-section\n'
exit 0
EOF
printf '#!/usr/bin/env bash\nexit 0\n' > "$T/setup-bin/obuntu-connect"
chmod +x "$T/setup-bin/obuntu-connect"
: > "$T/setup.log"
SETUP_LOG="$T/setup.log" HOME="$T/setup-home" XDG_CONFIG_HOME="$T/setup-home/.config" XDG_STATE_HOME="$T/setup-home/.local/state" \
  PATH="$T/setup-bin:/usr/bin:/bin" "$ROOT/overlay/usr/local/bin/obuntu-flea-setup"
grep -q "flea plugin disable obuntu.tailscale" "$T/setup.log" || fail "Obuntu's Tailscale list did not step aside for Flea's own"
if grep -q "showOffline" "$T/setup.log"; then
  fail "obuntu-flea-setup changed Flea's choice to list only machines that are online"
fi

echo "flea integration tests ok"
