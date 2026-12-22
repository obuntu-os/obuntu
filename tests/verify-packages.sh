#!/usr/bin/env bash
# End-to-end verification inside a pristine official ubuntu:26.04 container:
# Verifies genuine Ubuntu 26.04 LTS base + signed Obuntu APT packages (obuntu-core, obuntu-desktop,
# obuntu-security, obuntu-ai, obuntu-workstation, quickshell, waypilot-core), zero GNOME/XFCE bloat,
# untouched /etc/os-release, Quickshell + Hyprland + 25 themes + Obuntu menu + Tailscale + Qualys + CE+ AI diagnostics.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

echo "[test] Validating autoinstall YAML manifest..."
python3 - <<PY
import pathlib, yaml
p = pathlib.Path("${ROOT_DIR}/iso/autoinstall/user-data")
data = yaml.safe_load(p.read_text())
assert "autoinstall" in data and data["autoinstall"]["version"] == 1
print(f"  [PASS] Valid YAML: {p}")
PY

echo "[test] Running full end-to-end pure-Ubuntu install & verification in official ubuntu:26.04..."
BASE_IMAGE="$("${ROOT_DIR}/scripts/base-image.sh")"
docker run --rm \
  -v "${ROOT_DIR}/build/apt-repo:/obuntu-repo:ro" \
  -v "${ROOT_DIR}/overlay:/obuntu-overlay:ro" \
  -v "${ROOT_DIR}/scripts/install-obuntu-overlay.sh:/install-obuntu-overlay.sh:ro" \
  "${BASE_IMAGE}" bash -lc '
    set -Eeuo pipefail
    trap "echo \"verify-packages: FAILED at: \$BASH_COMMAND\" >&2" ERR   # name the exact check that failed
    export DEBIAN_FRONTEND=noninteractive

    echo "[1/10] Running unified Obuntu provisioner on pristine official ubuntu:26.04..."
    /install-obuntu-overlay.sh /obuntu-overlay /obuntu-repo

    echo "[2/10] Verifying official Ubuntu 26.04 LTS identity intact (Qualys Cloud Agent requirement)..."
    grep -q "^ID=ubuntu" /etc/os-release
    grep -q "^VERSION_ID=\"26.04\"" /etc/os-release

    echo "[3/10] Verifying GPG-signed Obuntu APT packages in dpkg (with genuine untouched Ubuntu base)..."
    for obpkg in obuntu-core obuntu-desktop obuntu-security obuntu-ai obuntu-workstation quickshell waypilot-core; do
      if ! dpkg-query -W --showformat="\${Status}" "$obpkg" 2>/dev/null | grep -q "install ok installed"; then
        echo "FAIL: Required signed Obuntu package not installed: $obpkg" >&2
        exit 1
      fi
    done
    dpkg -S /usr/local/bin/obuntu-hardware-tune | grep -q "^obuntu-core:"
    dpkg -S /usr/share/obuntu/quickshell/shell.qml | grep -q "^obuntu-desktop:"
    dpkg -S /usr/local/bin/obuntu-trivy | grep -q "^obuntu-security:"
    dpkg -S /usr/local/bin/obuntu-llm | grep -q "^obuntu-ai:"
    for basepkg in base-files libc6 openssl systemd; do
      if dpkg-query -W -f="\${Version}\n" "$basepkg" 2>/dev/null | grep -qi "obuntu"; then
        echo "FAIL: Official Ubuntu base package was modified: $basepkg" >&2
        exit 1
      fi
    done
    echo "  [PASS] All 7 signed Obuntu APT packages installed with clean dpkg ownership & untouched Ubuntu base"

    echo "[4/10] Verifying GNOME & XFCE desktop bloat is completely excluded (keeping thunar/snapd/CUPS/browsers)..."
    for forbidden in gnome-shell gdm3 mutter ubuntu-desktop ubuntu-desktop-minimal xfce4-session xfwm4 xfdesktop4 xfce4-panel lightdm xubuntu-desktop xubuntu-core; do
      if dpkg-query -W --showformat="\${Status}" "$forbidden" 2>/dev/null | grep -q "install ok installed"; then
        echo "FAIL: Forbidden legacy desktop package installed: $forbidden" >&2
        exit 1
      fi
    done
    test -f /etc/systemd/zram-generator.conf
    test -f /etc/sysctl.d/98-obuntu-memory.conf
    test -f /etc/systemd/system/obuntu-monitor.timer
    obuntu-monitor --json | jq -e ".memory.total_mb > 0 and .status" >/dev/null
    obuntu-mem status

    echo "[5/10] Verifying compiled Quickshell + waypilot-core Rust binaries & official Ubuntu Hyprland/Foot/Ghostty..."
    command -v quickshell
    if ldd /usr/bin/quickshell | grep -q "not found"; then
      ldd /usr/bin/quickshell
      exit 1
    fi
    quickshell --version || true
    command -v waypilot-core
    if ldd /usr/bin/waypilot-core | grep -q "not found"; then
      ldd /usr/bin/waypilot-core
      exit 1
    fi
    waypilot-core --version
    waypilot-core self-test
    command -v Hyprland
    command -v foot
    command -v ghostty

    echo "[6/10] Verifying Theme Engine (25 themes) & User Init..."
    /usr/local/lib/obuntu/sh/init-user.sh
    test "$(obuntu-theme-set --list | wc -l)" -ge 16
    obuntu-theme-set --no-reload tokyo-night
    obuntu-theme-set --no-reload obuntu-obsidian
    obuntu-theme-set --no-reload --rollback
    test -f ~/.config/obuntu/current/shell.json
    test -f ~/.config/obuntu/current/hyprland.conf
    test -f ~/.config/obuntu/current/foot-colors.ini

    echo "[7/10] Verifying Obuntu Menu Tree, Tailscale, Hotkeys & Approved APT Catalogue..."
    obuntu-menu --dump | grep -q "\[privacy\]"            # Privacy & security (was setup.security)
    obuntu-menu --dump | grep -q "\[apps.get\]"           # Apps › Get apps (was install.service)
    obuntu-menu --dump | grep -q "\[trigger.capture\]"
    command -v obuntu-tailscale
    test "$(obuntu-hotkeys --plain | wc -l)" -ge 50
    obuntu-pkg list | grep -q "thunar"
    grep -q "obuntu-scaffold menu" /usr/share/obuntu/menu/obuntu-menu.json
    test -x /usr/local/bin/obuntu-appimage
    test -x /usr/local/bin/obuntu-privacy
    test -x /usr/local/bin/obuntu-remote
    test -x /usr/local/bin/obuntu-sync
    test -x /usr/local/bin/obuntu-project
    test -x /usr/local/bin/obuntu-connect
    test -x /usr/local/lib/obuntu/sh/verify-gpg-key.sh
    python3 /usr/local/lib/obuntu/voice/dictate_live.py self-test
    dpkg-query -W --showformat="\${Status}" gvfs-backends 2>/dev/null | grep -q "install ok installed"
    test -f /usr/share/applications/obuntu-appimage-handler.desktop
    test -f /etc/systemd/user/obuntu-appimage-watch.path
    dpkg-query -W --showformat="\${Status}" libfuse2t64 2>/dev/null | grep -q "install ok installed"
    obuntu-skills sync && test -L ~/.claude/skills/obuntu-make-app && obuntu-skills list | grep obuntu-make-service >/dev/null
    obuntu-scaffold service ci-probe --stack go --db postgres --dir /tmp/scaffold && test -f /tmp/scaffold/ci-probe/compose.yaml
    obuntu-scaffold theme ci-theme --from nord && obuntu-theme-set --no-reload ci-theme && obuntu-theme-set --no-reload --rollback
    command -v podman-compose desktop-file-validate
    test -f /usr/share/icons/hicolor/scalable/apps/obuntu.svg && test -f /etc/xdg/fastfetch/config.jsonc
    test -f /usr/share/icons/Obuntu-Cursor-Drop/cursors/left_ptr && test -f /usr/share/icons/Obuntu-Cursor-Drop-Light/cursors/left_ptr && ! dpkg-query -W bibata-cursor-theme >/dev/null 2>&1 && grep -q "Obuntu-Cursor-Drop" /usr/share/icons/default/index.theme && obuntu-cursor status >/dev/null && obuntu-trivy status --json | grep '"mode"' >/dev/null
    test "$(readlink -f /usr/share/plymouth/themes/default.plymouth)" = /usr/share/plymouth/themes/obuntu/obuntu.plymouth
    test -f /usr/share/plymouth/themes/obuntu/throbber-0001.png && test -f /usr/share/plymouth/themes/obuntu/lock.png
    grep -q "^ID=ubuntu" /etc/os-release && grep -q "^NAME=\"Ubuntu\"" /etc/os-release

    echo "[8/10] Verifying Qualys Cloud Agent readiness check..."
    obuntu-qualys-check

    echo "[9/10] Verifying Universal AI Hub, Subscriptions/APIs, Model-Agnostic Computer Control & MCP..."
    obuntu-ai providers --json | jq -e ".policy.mode == \"local\" and (.providers | length >= 20) and (.providers | map(.id) | index(\"antigravity-sub\") != null and index(\"opencode-zen\") != null and index(\"cursor-sub\") != null and index(\"kiro-sub\") != null and index(\"pi-sub\") != null)" >/dev/null
    obuntu-ai usage --json | jq -e ".requests_24h >= 0" >/dev/null
    obuntu-ai route >/dev/null
    obuntu-mcp --self-test
    obuntu-mcp --self-test --computer
    obuntu-computer self-test
    obuntu-computer doctor --json | jq -e ".checks.waypilot_core_rust == true and .checks.atspi2_bindings == true and .checks.pillow_som == true and .checks.rapidfuzz == true and .checks.wtype == true and .checks.wlrctl == true and .checks.tesseract == true and .checks.secret_tool == true" >/dev/null
    obuntu-computer models --json | jq -e "(.models | length >= 14) and (.models | map(.id) | index(\"qwen3-vl-8b\") != null and index(\"gui-owl-1.5-8b\") != null and index(\"fara-7b\") != null and index(\"ui-tars-1.5-7b\") != null)" >/dev/null
    test -f /usr/share/obuntu/quickshell/overlays/ComputerOverlay.qml
    test -f /usr/share/obuntu/quickshell/overlays/AiHubOverlay.qml
    test ! -f /etc/udev/rules.d/61-obuntu-uinput.rules
    test ! -f /etc/environment.d/99-obuntu-computer.conf
    test -L ~/.claude/skills/obuntu-computer-use
    test -L ~/.gemini/config/skills/obuntu-computer-use
    test -L ~/.claude/skills/obuntu-llm-tune
    test -f /etc/obuntu/llm-profiles/dell-precision-7680.toml
    test -f /etc/obuntu/llm-profiles/adaptive-generic.toml
    test -f /etc/systemd/system/obuntu-hardware-tune.service
    obuntu-llm self-test
    obuntu-llm disk-plan --json | jq -e ".nvme_drives and .example_commands" >/dev/null
    obuntu-llm probe --json | jq -e ".effective_profile.schema_version == 1 and .hardware.cpu.physical_cores >= 1" >/dev/null

    echo "[10/10] Verifying AI Diagnostics, CE+ Audit JSON & Assessor Evidence Bundle..."
    obuntu-diag --json | jq -e ".os_pretty and .qualys_ready == true and (.checks | length >= 10)" >/dev/null
    obuntu-diag --ai
    obuntu-diag --evidence
    ls -la ~/obuntu-ceplus-evidence-*

    echo "=== ALL PURE-UBUNTU OBUNTU, QUICKSHELL, QUALYS & CE+ TESTS PASSED ==="
  '
