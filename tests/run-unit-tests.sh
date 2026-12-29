#!/usr/bin/env bash
# Run every Obuntu unit-test suite, each in its own Python process with a throwaway
# HOME and XDG_RUNTIME_DIR (and OBUNTU_TESTING=1; see overlay/usr/local/lib/obuntu/obuntu_testenv.py) (several suites point HOME/XDG_* at temp dirs when they are
# imported, so sharing one process lets one suite's settings leak into the next).
# Also runs the dataset/Gym/VM tool tests, the stand-in shell tests and the
# feature-status consistency check. Nothing here touches a display, a microphone or the network.
#
#   tests/run-unit-tests.sh            all suites
#   tests/run-unit-tests.sh voice      only suites whose name contains "voice"
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
LIB="$ROOT/overlay/usr/local/lib/obuntu"
FILTER="${1:-}"
fail=0; ran=0
declare -a FAILED=()

scratch() { local d; d="$(mktemp -d)"; chmod 700 "$d"; echo "$d"; }

run() {  # name, then the command
  local name="$1"; shift
  [[ -n "$FILTER" && "$name" != *"$FILTER"* ]] && return 0
  local h r out
  h="$(scratch)"; r="$(scratch)"
  ran=$((ran + 1))
  # OBUNTU_TESTING=1: obuntu_testenv accepts this sandbox, and computer/ refuses a real
  # /run/user/<uid> runtime dir, so no test can reach the live shell (tasks, HUD, cards, Esc flags).
  if out="$(env -u XDG_CONFIG_HOME -u XDG_DATA_HOME -u XDG_STATE_HOME -u XDG_CACHE_HOME \
            -u HYPRLAND_INSTANCE_SIGNATURE -u WAYLAND_DISPLAY -u DISPLAY -u DBUS_SESSION_BUS_ADDRESS -u SWAYSOCK \
            OBUNTU_TESTING=1 HOME="$h" XDG_RUNTIME_DIR="$r" PYTHONDONTWRITEBYTECODE=1 PYTHONFAULTHANDLER=1 \
            timeout -s ABRT -k 10 600 "$@" 2>&1)"; then   # a hung Python suite prints every thread's stack
    printf 'ok   %s\n' "$name"
  else
    printf 'FAIL %s\n' "$name"; printf '%s\n' "$out" | tail -25 | sed 's/^/     /'
    fail=$((fail + 1)); FAILED+=("$name")
  fi
  rm -rf "$h" "$r"
}

# Python suites under overlay/usr/local/lib/obuntu (run as modules from there)
declare -A SEEN_PY_MODS=()
while IFS= read -r f; do
  mod="${f#./}"; mod="${mod%.py}"; mod="${mod//\//.}"
  SEEN_PY_MODS["$mod"]=1
  if [[ "$mod" == "voice.voice_tests" ]]; then
    run "$mod" bash -c "cd '$LIB' && PYTHONPATH=. python3 ../../bin/obuntu-voice self-test"
  else
    run "$mod" bash -c "cd '$LIB' && exec python3 -m unittest -q '$mod'"
  fi
done < <(cd "$LIB" && find . -name '*_tests.py' -not -path '*/__pycache__/*' | sort)
for req_mod in companion.native_app_tests; do
  if [[ -z "${SEEN_PY_MODS[$req_mod]:-}" ]]; then
    run "$req_mod" bash -c "cd '$LIB' && exec python3 -m unittest -q '$req_mod'"
  fi
done

# Tool tests (practice VM)
while IFS= read -r f; do
  run "${f#"$ROOT"/}" python3 "$f"
done < <(find "$ROOT/tools" -path '*/tests/test_*.py' | sort)

# MCP server self-test (no AI calls)
run "obuntu-mcp self-test" bash -c "cd '$LIB' && python3 ../../bin/obuntu-mcp --self-test"

# Design-token lint for the shell QML (hard-coded colours/sizes where a token exists; theme contrast)
run "test-qml-design-tokens.py" python3 "$ROOT/tests/test-qml-design-tokens.py"

# Package lists that install the desktop name every runtime tool (night light needs wlsunset)
run "test-package-lists.py" python3 "$ROOT/tests/test-package-lists.py"
run "test-system-tuning.py" python3 "$ROOT/tests/test-system-tuning.py"
run "test-safe-remove.py" python3 "$ROOT/tests/test-safe-remove.py"
run "test-upstream-sync.py" python3 "$ROOT/tests/test-upstream-sync.py"
run "test-setup-gui.py" python3 "$ROOT/tests/test-setup-gui.py"
run "test-installer-alongside.sh" bash "$ROOT/tests/test-installer-alongside.sh"
run "test-hypridle-sources.sh" bash "$ROOT/tests/test-hypridle-sources.sh"
run "test-kernel-series.sh" bash "$ROOT/tests/test-kernel-series.sh"
run "test-setup-signin.sh" bash "$ROOT/tests/test-setup-signin.sh"
run "test-keep-awake-nolock.sh" bash "$ROOT/tests/test-keep-awake-nolock.sh"

# Shell tests that use stand-in programs only
for t in test-launch-terminal.sh test-connect-remote.sh test-scaffold.sh test-shell-cli.sh test-greeter-directory-user.sh test-model-fetch-turn.sh test-model-fetch-pilot.sh test-notify-ask-ai.sh test-mako-ask-ai.sh test-clipboard-redact.sh test-memory-profile.sh test-flea-integration.sh test-capture.sh test-base-image.sh test-ai-sandbox.sh; do
  [[ -f "$ROOT/tests/$t" ]] && run "$t" bash "$ROOT/tests/$t"
done

# Offscreen QML smoke + popup behaviour checks (software rendering, no compositor;
# skips itself when Quickshell isn't installed)
run "test-nightlight-start.sh" bash "$ROOT/tests/test-nightlight-start.sh"
run "qml-smoke" bash "$ROOT/tests/qml-smoke.sh"
run "qml-smoke-aihub" bash "$ROOT/tests/qml-smoke-aihub.sh"
run "qml-smoke-access" bash "$ROOT/tests/qml-smoke-access.sh"
run "qml-smoke-cooling" bash "$ROOT/tests/qml-smoke-cooling.sh"
run "qml-smoke-ask-ai" bash "$ROOT/tests/qml-smoke-ask-ai.sh"
run "qml-smoke-phone" bash "$ROOT/tests/qml-smoke-phone.sh"
run "qml-smoke-voice" bash "$ROOT/tests/qml-smoke-voice.sh"
run "qml-smoke-problems" bash "$ROOT/tests/qml-smoke-problems.sh"
run "qml-smoke-enterprise" bash "$ROOT/tests/qml-smoke-enterprise.sh"
run "qml-smoke-dock-previews" bash "$ROOT/tests/qml-smoke-dock-previews.sh"
run "qml-smoke-expose" bash "$ROOT/tests/qml-smoke-expose.sh"
run "qml-smoke-capture" bash "$ROOT/tests/qml-smoke-capture.sh"
run "qml-smoke-share-picker" bash "$ROOT/tests/qml-smoke-share-picker.sh"
run "qml-smoke-polkit" bash "$ROOT/tests/qml-smoke-polkit.sh"
run "qml-smoke-lock" bash "$ROOT/tests/qml-smoke-lock.sh"
run "qml-smoke-installer" bash "$ROOT/tests/qml-smoke-installer.sh"

run "feature-status --check" python3 "$ROOT/scripts/gen-feature-status.py" --check
run "test-privacy-hwctl.sh" bash "$ROOT/tests/test-privacy-hwctl.sh"
run "test-fail2ban-log-idle.sh" bash "$ROOT/tests/test-fail2ban-log-idle.sh"
run "test-greeter-exit-and-shutdown.sh" bash "$ROOT/tests/test-greeter-exit-and-shutdown.sh"
run "test-site-badges.py" python3 "$ROOT/tests/test-site-badges.py"
run "test-site-downloads.py" python3 "$ROOT/tests/test-site-downloads.py"
run "test-site-designs.py" python3 "$ROOT/tests/test-site-designs.py"
run "test-hardware-page.py" python3 "$ROOT/tests/test-hardware-page.py"
run "test-benchmarks-page.py" python3 "$ROOT/tests/test-benchmarks-page.py"
run "test-offload-large-files.py" python3 "$ROOT/tests/test-offload-large-files.py"
run "test-feature-status-totals.py" python3 "$ROOT/tests/test-feature-status-totals.py"

echo
if (( fail )); then
  echo "$fail of $ran test groups failed: ${FAILED[*]}"; exit 1
fi
echo "all $ran test groups passed"
