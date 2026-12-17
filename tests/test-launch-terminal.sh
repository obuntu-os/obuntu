#!/usr/bin/env bash
# obuntu-launch terminal: every Obuntu tool opens Ghostty (foot only when Ghostty is
# missing), with class/title/cwd passed on and --wait returning the command's exit code.
# Uses stand-in ghostty/foot programs; nothing is drawn on screen.
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
LAUNCH="$ROOT/overlay/usr/local/bin/obuntu-launch"
T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT
mkdir -p "$T/bin" "$T/nog" "$T/run"; chmod 700 "$T/run"
export XDG_RUNTIME_DIR="$T/run" HOME="$T" XDG_CONFIG_HOME="$T/cfg"
fail=0
ok() { echo "ok - $1"; }
bad() { echo "not ok - $1"; fail=1; }

# Stand-in terminal: logs its argv, then runs whatever follows -e (like the real one)
stub() {
  cat > "$1" <<'SH'
#!/usr/bin/env bash
printf '%s\n' "$(basename "$0") $*" >> "$LOG"
while [[ $# -gt 0 ]]; do [[ "$1" == -e ]] && { shift; "$@"; exit 0; }; shift; done
SH
  chmod +x "$1"
}
stub "$T/bin/ghostty"; stub "$T/nog/foot"
export LOG="$T/log"
# Only basic tools on PATH (never the machine's real ghostty/foot)
mkdir -p "$T/sys"
for t in bash env cat rm mktemp pgrep basename grep wc; do ln -s "$(command -v "$t")" "$T/sys/$t"; done
SYS="$T/sys"

run() { : > "$LOG"; PATH="$1:$SYS" bash "$LAUNCH" terminal "${@:2}"; }

run "$T/bin" --float --title "Obuntu Test" -- echo hi >/dev/null
grep -q -- '^ghostty .*--class=dev.obuntu.float .*--title=Obuntu Test .*-e echo hi' "$LOG" \
  && ok "float + title go to Ghostty" || bad "float + title: $(cat "$LOG")"

run "$T/bin" --class dev.obuntu.ai --cwd /tmp bash -c true
grep -q -- '--class=dev.obuntu.ai .*--working-directory=/tmp' "$LOG" && grep -q -- '--gtk-single-instance=false' "$LOG" \
  && ok "class + cwd, own Ghostty process" || bad "class + cwd: $(cat "$LOG")"

run "$T/bin" --wait -- bash -c 'exit 7'; rc=$?
[[ $rc -eq 7 ]] && ok "--wait returns the command's exit code" || bad "--wait rc=$rc"
run "$T/bin" --wait -- true; rc=$?
[[ $rc -eq 0 ]] && ok "--wait success is 0" || bad "--wait success rc=$rc"
ls "$T/run"/obuntu-term-rc.* >/dev/null 2>&1 && bad "status file left behind" || ok "status file removed"

# No Ghostty: foot, with the older floating app-id; a failing command runs only once
run "$T/nog" --float --wait -- bash -c 'echo ran >> "$LOG.count"; exit 3'; rc=$?
grep -q -- '^foot .*--app-id=obuntu-float' "$LOG" && ok "foot fallback keeps obuntu-float" || bad "foot fallback: $(cat "$LOG")"
[[ $rc -eq 3 && "$(wc -l < "$LOG.count")" -eq 1 ]] && ok "foot fallback runs the command once" || bad "foot fallback rc=$rc runs=$(wc -l < "$LOG.count")"

# Plain window, no options (obuntu-default-apps absent here -> Ghostty): its own process,
# never through the D-Bus-activated desktop entry (Ghostty 1.3 then opens no window)
run "$T/bin"
grep -qx 'ghostty --gtk-single-instance=false' "$LOG" && ok "plain window is its own Ghostty process" || bad "plain: $(cat "$LOG")"

# Obuntu's own tools no longer start foot directly for windows the user sees
hits="$(grep -rnE "(\"|'|\[|^|[ =])(footclient|foot)\"?,? +(\"|')?(--app-id|-e|-D|--title|--( |\"|'|,|$))" \
  "$ROOT/overlay/usr/local/bin" "$ROOT/overlay/usr/local/lib/obuntu/sh" "$ROOT/overlay/usr/share/obuntu/quickshell" \
  "$ROOT/overlay/usr/share/obuntu/hypr" 2>/dev/null | grep -v 'obuntu-launch:' || true)"
[[ -z "$hits" ]] && ok "no tool opens foot directly" || { bad "tools still open foot directly:"; echo "$hits"; }

exit $fail
