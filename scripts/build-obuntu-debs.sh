#!/usr/bin/env bash
# Builds the 6 GPG-signable Obuntu Debian packages (Architecture: all) directly from overlay/:
#   - obuntu-core        : base CLI, hardware tuning, memory/ZRAM, recovery, sync, project
#   - obuntu-desktop     : Hyprland/Quickshell QML, 29 themes, appimage, connect, cursors, Plymouth splash, menu, hotkeys, greetd, setup GUI
#   - obuntu-security    : obuntu-privacy, obuntu-trivy, obuntu-diag, qualys-check, telemetry pins, CE+ hardening
#   - obuntu-ai          : obuntu-ai, obuntu-llm, obuntu-mcp, obuntu-computer*, obuntu-state/-do, obuntu-dictate, skills, llm-native
#   - obuntu-phone       : OPTIONAL opt-in phone companion & polkit approval agent (NOT installed by default)
#   - obuntu-workstation : meta-package pulling in core, desktop, security & AI (Suggests: obuntu-phone only)
#
# Preserves 100% genuine Ubuntu 26.04 LTS /etc/os-release and never overwrites official Ubuntu base files.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OVERLAY_DIR="${ROOT_DIR}/overlay"
OUT_DIR="${1:-${ROOT_DIR}/build/debs}"

# Monotonically increasing version tied to git commit count (or CI run number on shallow clones)
# so `apt upgrade` always detects and installs newer Obuntu releases automatically.
REV_COUNT="$(git -C "${ROOT_DIR}" rev-list --count HEAD 2>/dev/null || echo 1)"
if [[ "${REV_COUNT}" -le 1 && -n "${GITHUB_RUN_NUMBER:-}" ]]; then
  REV_COUNT="${GITHUB_RUN_NUMBER}"
fi
PKG_VERSION="${OBUNTU_PKG_VERSION:-26.04.1+r${REV_COUNT}~26.04}"

# Package exactly what git tracks, so a build from a working tree never ships
# untracked files (another tool's scratch, an uncommitted new script). Uncommitted
# edits to tracked files are warned about locally and refused in CI. Outside a git
# checkout (a source tarball) every overlay file is packaged.
TRACKED_LIST=""
if git -C "${ROOT_DIR}" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  TRACKED_LIST="$(mktemp)"
  trap 'rm -f "${TRACKED_LIST}"' EXIT
  git -C "${ROOT_DIR}" ls-files -z -- overlay > "${TRACKED_LIST}"
  dirty="$(git -C "${ROOT_DIR}" status --porcelain --untracked-files=all -- overlay .release-please-manifest.json)"
  if [[ -n "${dirty}" ]]; then
    if [[ -n "${CI:-}" || -n "${GITHUB_ACTIONS:-}" ]]; then
      echo "ERROR: the working tree has uncommitted overlay changes; CI builds only from a clean checkout:" >&2
      printf '%s\n' "${dirty}" | head -20 >&2
      exit 1
    fi
    echo "WARNING: uncommitted overlay changes. Untracked files are left out; modified tracked files are packaged as they are now:" >&2
    printf '%s\n' "${dirty}" | head -20 | sed 's/^/  /' >&2
  fi
fi

# /etc/obuntu/release carries the release version from .release-please-manifest.json
# (release-please also bumps the file; stamping it here means it can't drift)
RELEASE_VERSION="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["."])' "${ROOT_DIR}/.release-please-manifest.json" 2>/dev/null || true)"

mkdir -p "${OUT_DIR}"
# Remove only stale copies of the 6 packages built by this script so separately
# built or fetched companion packages in OUT_DIR (obuntu-ai-studio, obuntu-s1, obuntu-doctor,
# obuntu-gliff, obuntu-console, obuntu-os/obuntu-ai model packages, etc.) stay intact.
for pkg in obuntu-core obuntu-desktop obuntu-security obuntu-ai obuntu-phone obuntu-workstation; do
  rm -f "${OUT_DIR}/${pkg}_"*.deb
done

python3 - "${OVERLAY_DIR}" "${OUT_DIR}" "${PKG_VERSION}" "${TRACKED_LIST}" "${RELEASE_VERSION}" <<'PY'
import os
import shutil
import stat
import subprocess
import sys
import tempfile
from pathlib import Path

# Never let the builder's umask (e.g. 002) leak group-write into the debs.
os.umask(0o022)

overlay_dir = Path(sys.argv[1]).resolve()
out_dir = Path(sys.argv[2]).resolve()
version = sys.argv[3]
tracked = None          # None: not a git checkout, package everything
if len(sys.argv) > 4 and sys.argv[4]:
    raw = Path(sys.argv[4]).read_bytes().split(b"\0")
    tracked = {r.decode().removeprefix("overlay/") for r in raw if r}
release_version = sys.argv[5] if len(sys.argv) > 5 else ""
skipped_untracked = 0

# Files owned by official Ubuntu base packages (handled safely in obuntu-security.postinst instead)
POSTINST_MANAGED = {
    "etc/default/motd-news",
    "etc/default/apport",
}

def classify(rel: str) -> str | None:
    if rel in POSTINST_MANAGED:
        return None

    # --- obuntu-phone (standalone OPTIONAL opt-in package; never pulled in by default) ---
    phone_exact = {
        "usr/local/bin/obuntu-phone",
        "usr/local/bin/obuntu-polkit-agent",
        "etc/systemd/user/obuntu-phone.service",
        "etc/systemd/user/obuntu-polkit-agent.service",
    }
    phone_prefixes = (
        "usr/local/lib/obuntu/companion/",
        "usr/share/obuntu/phone/",
    )
    if rel in phone_exact or rel.startswith(phone_prefixes):
        return "obuntu-phone"

    # --- obuntu-core explicit overrides (PQC crypto & Kernel 7.0 hardening shipped in core) ---
    core_exact = {
        "etc/ssl/obuntu-pqc.cnf",
        "etc/ssh/ssh_config.d/99-obuntu-pqc.conf",
        "etc/ssh/sshd_config.d/99-obuntu-pqc.conf",
        "etc/modprobe.d/99-obuntu-hardening.conf",
        "etc/default/grub.d/99-obuntu-hardening.cfg",
        "usr/local/bin/obuntu-crypto",
        "usr/local/lib/obuntu/security/pqc_crypto.py",
        "usr/local/lib/obuntu/security/pqc_crypto_tests.py",
        "usr/local/lib/obuntu/security/pqc_vpn_luks_tests.py",
    }
    if rel in core_exact:
        return "obuntu-core"

    # --- obuntu-ai ---
    ai_exact = {
        "etc/obuntu/ai-policy.toml",
        "etc/obuntu/dictation.toml",
        "usr/local/bin/obuntu-ai",
        "usr/local/bin/obuntu-ai-setup",
        "usr/local/bin/obuntu-ai-signin",
        "usr/local/bin/obuntu-ai-workspace",
        "usr/local/bin/obuntu-ai-usage",
        "usr/local/bin/obuntu-model-fetch",
        "usr/local/bin/obuntu-gh-deb",
        "usr/local/bin/obuntu-ai-sandbox",
        "usr/local/bin/obuntu-computer",
        "usr/local/bin/obuntu-computer-esc",
        "usr/local/bin/obuntu-state",
        "usr/local/bin/obuntu-do",
        "usr/local/bin/obuntu-dictate",
        "usr/local/bin/obuntu-llm",
        "usr/local/bin/obuntu-mcp",
        "usr/local/bin/obuntu-skills",
        "usr/local/bin/obuntu-ai-accounts",
        "usr/local/bin/obuntu-voice-models",
        "usr/local/bin/obuntu-voice",
        "usr/local/bin/obuntu-voice-profiles",
        "etc/systemd/user/obuntu-voice-listen.service",
        "etc/systemd/user/obuntu-dictate.service",
        "etc/systemd/user/obuntu-pilot-actor.service",
        "etc/systemd/user/obuntu-doctor.service",
    }
    ai_prefixes = (
        "etc/obuntu/llm-profiles/",
        "usr/local/lib/obuntu/ai/",
        "usr/local/lib/obuntu/computer/",
        "usr/local/lib/obuntu/voice/",
        "usr/share/obuntu/llm-native/",
        "usr/share/obuntu/skills/",
        "usr/share/obuntu/ai/",
    )
    if rel in ai_exact or rel.startswith(ai_prefixes):
        return "obuntu-ai"

    # --- obuntu-security ---
    sec_exact = {
        "usr/share/pam-configs/obuntu-u2f",
        "etc/apparmor.d/obuntu.mpv",
        "etc/apparmor.d/obuntu.ffmpeg",
        "etc/apparmor.d/obuntu.tesseract",
        "etc/apparmor.d/obuntu.tumblerd",
        "etc/apparmor.d/obuntu.imv",
        "etc/apparmor.d/obuntu.polkit-agent",
        "etc/apparmor.d/abstractions/obuntu-decoder-secrets",
        "etc/apt/preferences.d/60-obuntu-security-backports",
        "etc/apt/sources.list.d/obuntu-security-backports.sources",
        "usr/local/lib/obuntu/sh/obuntu-confine",
        "usr/local/bin/obuntu-enterprise",
        "usr/local/bin/obuntu-enterprise-center",
        "usr/local/bin/obuntu-policy",
        "usr/local/bin/obuntu-laps",
        "usr/local/bin/obuntu-directory",
        "usr/share/polkit-1/actions/org.obuntu.directory.policy",
        "etc/systemd/system/obuntu-directory-sweep.service",
        "etc/systemd/system/obuntu-directory-sweep.timer",
        "etc/systemd/system/obuntu-directory-maintenance.service",
        "etc/systemd/system/obuntu-directory-maintenance.timer",
        "usr/local/bin/obuntu-tunnel",
        "etc/systemd/system/obuntu-policy.service",
        "etc/systemd/system/obuntu-policy.timer",
        "etc/systemd/system/obuntu-laps.service",
        "etc/systemd/system/obuntu-laps.timer",
        "etc/systemd/system/obuntu-cloud.service",
        "etc/systemd/system/obuntu-cloud.timer",
        "etc/apt/apt.conf.d/51obuntu-instant-upgrades",
        "etc/apt/apt.conf.d/52obuntu-auto-upgrades",
        "etc/apt/apt.conf.d/85obuntu-trivy-watch",
        "etc/apt/apt.conf.d/86obuntu-fail2ban-sshd",
        "etc/systemd/system/fail2ban.service.d/10-obuntu-sshd-jail.conf",
        "usr/local/lib/obuntu/sh/fail2ban-sshd-jail.sh",
        "etc/systemd/system/logrotate.service.d/obuntu-fail2ban.conf",
        "usr/local/lib/obuntu/sh/fail2ban-log-idle.sh",
        "etc/apt/preferences.d/99-obuntu-no-telemetry",
        "etc/audit/rules.d/99-obuntu-ceplus.rules",
        "etc/environment.d/99-obuntu-privacy.conf",
        "etc/firefox/policies/policies.json",
        "etc/NetworkManager/conf.d/99-obuntu-privacy.conf",
        "etc/obuntu/policies/usb-policy.conf",
        "etc/obuntu/privacy.conf",
        "etc/profile.d/99-obuntu-privacy.sh",
        "etc/sysctl.d/99-obuntu-ceplus.conf",
        "etc/systemd/system/obuntu-diagnostics.service",
        "etc/systemd/system/obuntu-diagnostics.timer",
        "etc/systemd/system/obuntu-instant-update.service",
        "etc/systemd/system/obuntu-instant-update.timer",
        "etc/systemd/system/obuntu-trivy-always.service",
        "etc/systemd/system/obuntu-trivy-always.timer",
        "etc/systemd/system/obuntu-trivy-boot.service",
        "etc/systemd/system/obuntu-trivy-daily.service",
        "etc/systemd/system/obuntu-trivy-daily.timer",
        "etc/systemd/system/obuntu-trivy-watch.service",
        "etc/systemd/system/obuntu-trivy-watch.timer",
        "usr/local/bin/obuntu-clipboard",
        "usr/local/bin/obuntu-clipboard-daemon",
        "usr/local/bin/obuntu-diag",
        # Optional antivirus (Off by default; nothing here is enabled until a mode is chosen)
        "usr/local/bin/obuntu-malware",
        "usr/local/bin/obuntu-malware-scan",
        "etc/needrestart/conf.d/60-obuntu.conf",      # updates leave a running scan alone
        "usr/share/polkit-1/actions/org.obuntu.malware.policy",
        "usr/share/polkit-1/actions/org.obuntu.security.policy",   # Security Center fixes: a named password card
        "etc/systemd/system/clamav-daemon.service.d/obuntu.conf",
        "etc/systemd/system/obuntu-malware-onaccess.service",
        "etc/systemd/system/obuntu-malware-rootkit.service",
        "etc/systemd/system/obuntu-malware-rootkit.timer",
        "etc/systemd/system/obuntu-hwctl-removal.service",
        "etc/systemd/system/obuntu-malware-scan.service",
        "etc/systemd/system/obuntu-malware-scan.timer",
        "etc/systemd/system/obuntu-malware-update.service",
        "etc/systemd/system/obuntu-malware-update.timer",
        "usr/local/bin/obuntu-privacy",
        "usr/local/bin/obuntu-qualys-check",
        "usr/local/bin/obuntu-security",
        "usr/local/bin/obuntu-trivy",
    }
    sec_prefixes = (
        "usr/local/lib/obuntu/enterprise/",
        "usr/local/lib/obuntu/directory/",
        "usr/local/lib/obuntu/security/",
        "usr/share/obuntu/enterprise/",
        "etc/brave/policies/",
        "etc/chromium/policies/",
        "etc/opt/chrome/policies/",
        "etc/opt/edge/policies/",
        "etc/vivaldi/policies/",
    )
    if rel in sec_exact or rel.startswith(sec_prefixes):
        return "obuntu-security"

    # --- obuntu-desktop ---
    desk_exact = {
        "usr/local/bin/obuntu-network",
        "etc/default/grub.d/50-obuntu-splash.cfg",
        "etc/fonts/conf.d/65-obuntu-fonts.conf",
        "etc/fonts/conf.d/65-obuntu-nerdfonts.conf",
        "etc/systemd/system/greetd.service.d/10-obuntu-vt1.conf",
        "etc/systemd/user/obuntu-appimage-watch.path",
        "etc/systemd/user/obuntu-appimage-watch.service",
        "usr/local/bin/obuntu-appimage",
        "usr/local/bin/obuntu-awake",
        "usr/local/bin/obuntu-capture",
        "usr/local/bin/obuntu-connect",
        "usr/local/bin/obuntu-cursor",
        "usr/local/bin/obuntu-first-boot",
        "usr/local/bin/obuntu-greeter",
        "usr/local/bin/obuntu-capslock",          # "Caps Lock is on" on the login and lock screens
        "usr/local/bin/obuntu-hotkeys",
        "usr/local/bin/obuntu-launch",
        "usr/local/bin/obuntu-menu",
        "usr/local/bin/obuntu-osd",
        "usr/local/bin/obuntu-quick-actions",
        "usr/local/bin/obuntu-reminder",
        "usr/local/bin/obuntu-session",
        "usr/local/bin/obuntu-setup",
        "usr/local/bin/obuntu-setup-gui",
        "usr/share/applications/obuntu-setup-gui.desktop",
        "usr/local/lib/obuntu/sh/pro-attach",
        "usr/local/lib/obuntu/sh/update-user-tools.sh",
        "usr/local/bin/obuntu-share",
        "usr/local/bin/obuntu-shell-launcher",
        "usr/local/bin/obuntu-theme-set",
        "usr/local/bin/obuntu-input",
        "usr/local/bin/obuntu-default-apps",
        "usr/local/bin/obuntu-tui",
        "usr/local/bin/obuntu-ssh-github",
        "usr/local/bin/obuntu-bar",
        "usr/local/bin/obuntu-notify-ctl",
        "usr/local/bin/obuntu-screensaver",
        "usr/local/bin/obuntu-lockwatch",
        "usr/local/bin/obuntu-idle-lock",
        "usr/local/bin/obuntu-wallpaper",
        "usr/local/bin/obuntu-font",
        "usr/local/bin/obuntu-icons",
        "usr/local/bin/obuntu-input-method",
        "usr/local/bin/obuntu-formats",
        "usr/local/bin/obuntu-restart",
        "usr/local/bin/obuntu-remove-apps",
        "usr/local/bin/obuntu-migrate",
        "usr/local/bin/obuntu-toggle",
        "usr/local/bin/obuntu-transcode",
        "usr/local/bin/obuntu-webapp",
        "usr/local/bin/obuntu-android",
        "usr/share/applications/obuntu-apk-install.desktop",
        "usr/local/bin/obuntu-winapp",
        "usr/share/applications/obuntu-winapp-install.desktop",
        "usr/share/applications/obuntu-winapp-open.desktop",
        "etc/systemd/system/obuntu-winvm.service",
        "etc/systemd/system/obuntu-winvm-idle.service",
        "etc/polkit-1/rules.d/50-obuntu-winvm.rules",
        "usr/share/polkit-1/actions/org.obuntu.winapp.policy",
        "usr/local/lib/obuntu/sh/apply-branding.sh",
        "usr/local/lib/obuntu/sh/init-user.sh",
        "usr/local/lib/obuntu/sh/session-env.sh",
        "usr/local/lib/obuntu/sh/setup-greeter.sh",
        "usr/lib/tmpfiles.d/obuntu-greeter.conf",
        "usr/local/lib/obuntu/sh/network-handover.sh",
        "usr/share/applications/obuntu-appimage-handler.desktop",
        "usr/share/applications/obuntu-deb-install.desktop",
        "usr/share/applications/dev.obuntu.ai.desktop",
        "usr/share/applications/zen.desktop",
        "usr/local/bin/obuntu-zen",
        "usr/local/bin/obuntu-display",
        "usr/local/bin/obuntu-form",
        "usr/local/bin/obuntu-task",
        "usr/local/bin/obuntu-dock",
        "usr/local/bin/obuntu-spacedock",
        "usr/local/bin/obuntu-window",
        "etc/systemd/user/obuntu-window-gestures.service",
        "usr/local/bin/obuntu-expose",
        "etc/systemd/user/obuntu-tailscale-places.service",
        "etc/systemd/user/obuntu-tailscale-places.timer",
        "usr/local/bin/obuntu-deb-install",
        "usr/local/bin/xdg-terminal-exec",
        "usr/local/bin/obuntu-flea-setup",
        "usr/share/mime/packages/obuntu-appimage.xml",
        "usr/share/wayland-sessions/obuntu.desktop",
    }
    desk_prefixes = (
        "usr/local/lib/obuntu/desktop/",
        "usr/local/lib/obuntu/installer/",
        "usr/local/lib/obuntu/spacedock/",
        "usr/local/lib/obuntu/android/",
        "usr/share/obuntu/android/",
        "usr/local/lib/obuntu/winapp/",
        "usr/share/obuntu/winapp/",
        "usr/share/obuntu/migrations/",
        "usr/local/share/fonts/",
        "usr/share/icons/",
        "usr/share/plymouth/",
        "usr/share/obuntu/branding/",
        "usr/share/obuntu/foot/",
        "usr/share/obuntu/fuzzel/",
        "usr/share/obuntu/greetd/",
        "usr/share/obuntu/greeter/",
        "usr/share/obuntu/hypr/",
        "usr/share/obuntu/mako/",
        "usr/share/obuntu/menu/",
        "usr/share/obuntu/quickshell/",
        "usr/share/obuntu/themes/",
        "usr/share/obuntu/flea/",
        "usr/share/obuntu/thunar/",
        "usr/share/obuntu/waybar/",
    )
    if rel in desk_exact or rel.startswith(desk_prefixes):
        return "obuntu-desktop"

    # --- obuntu-core (default catch-all for remaining base CLI, hardware, memory, shell configs;
    #     includes usr/local/lib/obuntu/system/ and sh/common.sh, sh/askpass, sh/verify-gpg-key.sh) ---
    return "obuntu-core"

def enable_units_sh(*units: str) -> str:
    """postinst snippet: enable (and start) our timers/services the way
    dh_installsystemd does, so apt-upgraded machines get them too. Runs on
    every configure but respects a unit the admin disabled on purpose
    (deb-systemd-helper remembers what it enabled). Works in a chroot."""
    return f"""  for unit in {' '.join(units)}; do
    [ -f "/etc/systemd/system/$unit" ] || continue
    if command -v deb-systemd-helper >/dev/null 2>&1; then
      deb-systemd-helper unmask "$unit" >/dev/null || true
      if deb-systemd-helper --quiet was-enabled "$unit"; then
        deb-systemd-helper enable "$unit" >/dev/null || true
      else
        deb-systemd-helper update-state "$unit" >/dev/null || true
      fi
    elif command -v systemctl >/dev/null 2>&1; then
      systemctl enable "$unit" >/dev/null 2>&1 || true
    fi
  done
  if command -v systemctl >/dev/null 2>&1 && [ -d /run/systemd/system ]; then
    systemctl daemon-reload 2>/dev/null || true
    for unit in {' '.join(u for u in units if u.endswith('.timer'))}; do
      systemctl is-enabled --quiet "$unit" 2>/dev/null && systemctl start "$unit" 2>/dev/null || true
    done
  fi
"""

PACKAGES = {
    "obuntu-core": {
        # obuntu-doctor: the native (Rust) Doctor, built by scripts/build-ai-studio-deb.sh and served from the same APT
        # repo, so every fresh install and `apt upgrade` gets /usr/bin/obuntu-doctor.
        # cpio: Ubuntu 26.04 satisfies dracut-core with 3cpio, leaving /usr/bin/cpio absent even though
        # /usr/lib/dracut/dracut-initramfs-restore invokes `cpio -id` on shutdown (breaking LUKS2 pivot-root).
        # nftables: fail2ban only recommends it, and without `nft` it counts wrong passwords but its bans do nothing.
        "depends": "bash, python3, jq, curl, cpio, nftables, obuntu-doctor",
        "description": "Obuntu core CLI, adaptive hardware tuning, ZRAM/OOMD memory & recovery tools\n"
                       " Genuine Ubuntu 26.04 LTS userland utilities maintained via Obuntu signed APT.",
        "postinst": """#!/bin/sh
set -e
if [ "$1" = "configure" ]; then
  # Clean up old multi-user.target symlink that caused an ordering cycle with power-profiles-daemon
  rm -f /etc/systemd/system/multi-user.target.wants/obuntu-cooling.service
  # Automatically migrate existing obuntu.dev APT sources -> osmund.uk once reachable
  if [ -x /usr/local/lib/obuntu/sh/migrate-apt-domain.sh ]; then
    /usr/local/lib/obuntu/sh/migrate-apt-domain.sh || true
  fi
""" + enable_units_sh("obuntu-hardware-tune.service", "obuntu-monitor.timer", "obuntu-cooling.service", "obuntu-fail2ban-ssh.path") + """  if command -v systemctl >/dev/null 2>&1 && [ -d /run/systemd/system ]; then
    # Power mode and fan mode are separate (power-profiles-daemon.service.d/10-obuntu-separate-fans.conf): once, when that is new
    if systemctl is-active --quiet power-profiles-daemon.service && [ "$(tr '\\0' ' ' < "/proc/$(systemctl show -p MainPID --value power-profiles-daemon.service)/cmdline" 2>/dev/null)" = "/usr/libexec/power-profiles-daemon " ]; then
      systemctl daemon-reload 2>/dev/null || true
      systemctl restart power-profiles-daemon.service 2>/dev/null || true
    fi
    systemctl is-enabled --quiet obuntu-cooling.service 2>/dev/null && systemctl restart obuntu-cooling.service 2>/dev/null || true
    command -v sysctl >/dev/null 2>&1 && sysctl --system >/dev/null 2>&1 || true
    command -v systemd-tmpfiles >/dev/null 2>&1 && systemd-tmpfiles --create /etc/tmpfiles.d/obuntu-zswap.conf >/dev/null 2>&1 || true
    command -v udevadm >/dev/null 2>&1 && udevadm control --reload-rules >/dev/null 2>&1 || true
    [ -x /usr/local/bin/obuntu-boot-optimize ] && /usr/local/bin/obuntu-boot-optimize apply --quiet >/dev/null 2>&1 || true
  fi
fi
exit 0
""",
    },
    "obuntu-desktop": {
        "depends": (
            f"obuntu-core (= {version}), quickshell, qt6-wayland, qt6-svg-plugins, adwaita-icon-theme-legacy, mako-notifier, zenity, qrencode, wl-clipboard, brightnessctl, libnotify-bin, "
            # Runtime tools the shell/scripts call; listed here so `apt upgrade` machines get them too.
            "alsa-utils, alsa-ucm-conf, locales, less, rfkill, wlsunset, pulseaudio-utils, x11-xserver-utils, xdg-desktop-portal-hyprland, hyprpolkitagent, pkexec, "
            "wtype, grim, slurp, jq, python3-dbus"
        ),
        # Window title bars (obuntu-titlebars); optional, the desktop works without it
        # Kept lean ("Bare"): title bars, QR decode, pactl (mic+desktop audio, OpenWhispr) and Ghostty.
        "recommends": "obuntu-flea, hyprland-plugin-hyprbars, python3-pil, pulseaudio-utils, ghostty, network-manager-openvpn, libsecret-tools, vainfo, aardvark-dns",
        # Used when present: webcam overlay (mpv), monitor brightness (ddcutil), rootless Podman (uidmap)
        "suggests": "mpv, ddcutil, uidmap",
        "description": "Obuntu Hyprland + Quickshell desktop shell, 29 themes, cursors & Plymouth splash\n"
                       " Zero-GNOME, zero-XFCE Wayland desktop layer for genuine Ubuntu 26.04 LTS.",
        "postinst": """#!/bin/sh
set -e
if [ "$1" = "configure" ]; then
  fc-cache -f /usr/local/share/fonts 2>/dev/null || true
  update-mime-database /usr/share/mime 2>/dev/null || true
  update-desktop-database /usr/share/applications 2>/dev/null || true
  if [ -x /usr/local/lib/obuntu/sh/apply-branding.sh ]; then
    /usr/local/lib/obuntu/sh/apply-branding.sh || true
  fi
  if [ -x /usr/local/lib/obuntu/sh/setup-greeter.sh ]; then
    /usr/local/lib/obuntu/sh/setup-greeter.sh --upgrade || true
  fi
  # Zen installed by an older obuntu-zen: bring its policies (GPU video) up to date
  if [ -x /usr/local/bin/obuntu-zen ] && [ -x /opt/zen/zen ]; then
    /usr/local/bin/obuntu-zen policies >/dev/null 2>&1 || true
  fi
  # Built-in panels that ignore the PWM backlight: use eDP AUX brightness (next boot)
  if [ -x /usr/local/sbin/obuntu-backlight-quirk ]; then
    /usr/local/sbin/obuntu-backlight-quirk apply >/dev/null 2>&1 || true
  fi
fi
exit 0
""",
    },
    "obuntu-security": {
        "depends": f"obuntu-core (= {version}), python3, jq",
        "recommends": "python3-cryptography, mokutil, openssl",
        # Installed on demand by obuntu-enterprise, so Bare installs stay lean
        "suggests": "realmd, sssd, sssd-ad, sssd-ipa, sssd-ldap, sssd-tools, libnss-sss, libpam-sss, adcli, "
                    "samba-common-bin, krb5-user, freeipa-client, usbguard, minisign, smbclient, "
                    # Obuntu Directory server (optional; the setup wizard installs these on the server only)
                    "samba-ad-dc, samba-ad-provision, samba-dsdb-modules, ldb-tools, chrony, qrencode, "
                    # optional antivirus (obuntu-malware installs them only when Light/Full is chosen)
                    "clamav, clamav-freshclam, clamav-daemon, clamdscan, rkhunter",
        "description": "Obuntu zero-telemetry privacy controls, Trivy/USN/KEV scanner & CE+ diagnostics\n"
                       " Turns off known Canonical, browser and CLI telemetry and Cyber Essentials Plus checks.",
        "postinst": """#!/bin/sh
set -e
if [ "$1" = "configure" ]; then
  if [ -f /etc/default/motd-news ]; then
    sed -i 's/^ENABLED=.*/ENABLED=0/' /etc/default/motd-news || true
  fi
  if [ -d /etc/default ] && [ ! -f /etc/default/apport ]; then
    printf 'enabled=0\\n' > /etc/default/apport
  fi
  if command -v sysctl >/dev/null 2>&1; then
    sysctl --system >/dev/null 2>&1 || true
  fi
  if [ -x /usr/local/lib/obuntu/sh/obuntu-confine ]; then
    /usr/local/lib/obuntu/sh/obuntu-confine apply || true
  fi
  # Machines installed before this: take out Ubuntu's hardware-reporting snap (unless privacy is switched off)
  if [ -x /usr/local/bin/obuntu-privacy ] && [ -f /etc/apt/preferences.d/99-obuntu-no-telemetry ]; then
    /usr/local/bin/obuntu-privacy disable-telemetry hwctl >/dev/null 2>&1 || true
  fi
  mkdir -p /etc/obuntu/managed
  [ -e /etc/obuntu/managed/hypridle.conf ] || printf '# No managed screen-lock policy.\\n' > /etc/obuntu/managed/hypridle.conf
""" + enable_units_sh("obuntu-instant-update.timer", "obuntu-diagnostics.timer", "obuntu-policy.timer", "obuntu-cloud.timer", "obuntu-hwctl-removal.service") + """fi
exit 0
""",
    },
    "obuntu-ai": {
        "depends": f"obuntu-core (= {version}), waypilot-core, python3, python3-cryptography",
        # agentd's event loop (GLib), the accessibility reader (AT-SPI) and the optional
        # agent input device rule (setfacl) — the agent layer itself stays off by default;
        # python3-onnxruntime (+ numpy) runs the on-device screen element detector (without it that
        # Pilot source is silently off), libonnxruntime1.23 the S1 command model
        "recommends": "python3-gi, gir1.2-atspi-2.0, acl, python3-onnxruntime, python3-numpy, systemd-coredump",
        "description": "Obuntu local AI hub, obuntu-llm 4-tier GGUF splitter, MCP server & Wayland computer control\n"
                       " Includes hardware-tuned LLM profiles, native C/C++ microbench, OpenWhisper & skills.",
        "postinst": """#!/bin/sh
set -e
if [ "$1" = "configure" ]; then
  find /usr/local/lib/obuntu -name '__pycache__' -exec rm -rf {} + 2>/dev/null || true
fi
exit 0
""",
    },
    "obuntu-phone": {
        "depends": f"obuntu-core (= {version}), python3, python3-cryptography",
        "recommends": "qrencode, python3-gi, wf-recorder, wtype",
        "breaks": f"obuntu-ai (<< {version})",
        "replaces": f"obuntu-ai (<< {version})",
        "description": "Obuntu optional phone companion & remote approval agent (opt-in)\n"
                       " Pair a phone over encrypted LAN/Tailscale for status, quick actions & polkit approvals.\n"
                       " Optional package: not installed by default on Bare or Workstation installs.",
        "postinst": """#!/bin/sh
set -e
if [ "$1" = "configure" ]; then
  find /usr/local/lib/obuntu/companion -name '__pycache__' -exec rm -rf {} + 2>/dev/null || true
fi
exit 0
""",
    },
    "obuntu-workstation": {
        "depends": (
            f"obuntu-core (= {version}), "
            f"obuntu-desktop (= {version}), "
            f"obuntu-security (= {version}), "
            f"obuntu-ai (= {version})"
        ),
        "suggests": "obuntu-phone",
        "description": "Obuntu complete workstation metapackage (core, desktop, security, AI)\n"
                       " Installs the full Obuntu workstation suite on genuine Ubuntu 26.04 LTS.",
        "postinst": None,
    },
}

buckets: dict[str, list[Path]] = {name: [] for name in PACKAGES}
total_files = 0
skipped_postinst = 0

for root, dirs, files in os.walk(overlay_dir):
    # Skip __pycache__ directories cleanly
    dirs[:] = [d for d in dirs if d != "__pycache__"]
    for fname in sorted(files):
        if fname.endswith(".pyc"):
            continue
        p = Path(root) / fname
        rel = p.relative_to(overlay_dir).as_posix()
        if tracked is not None and rel not in tracked:
            skipped_untracked += 1
            continue
        pkg = classify(rel)
        if pkg is None:
            skipped_postinst += 1
            continue
        buckets[pkg].append(p)
        total_files += 1

# Also pick up any symlinks to directories if present
for root, dirs, _ in os.walk(overlay_dir):
    for dname in list(dirs):
        p = Path(root) / dname
        if p.is_symlink():
            dirs.remove(dname)
            rel = p.relative_to(overlay_dir).as_posix()
            if tracked is not None and rel not in tracked:
                skipped_untracked += 1
                continue
            pkg = classify(rel)
            if pkg is not None:
                buckets[pkg].append(p)
                total_files += 1

assert total_files > 100, f"Unexpectedly few overlay files ({total_files})"

with tempfile.TemporaryDirectory(prefix="obuntu-debs-") as td:
    td_path = Path(td)
    for pkg_name, meta in PACKAGES.items():
        pkg_root = td_path / pkg_name
        debian_dir = pkg_root / "DEBIAN"
        debian_dir.mkdir(parents=True)

        conffiles: list[str] = []
        installed_bytes = 0

        for src in buckets[pkg_name]:
            rel = src.relative_to(overlay_dir)
            dst = pkg_root / rel
            dst.parent.mkdir(parents=True, exist_ok=True)
            if src.is_symlink():
                os.symlink(os.readlink(src), dst)
            else:
                shutil.copy2(src, dst)
                rel_s = rel.as_posix()
                if rel_s == "etc/obuntu/release" and release_version:
                    import re
                    txt = dst.read_text(encoding="utf-8")
                    txt = re.sub(r'^OBUNTU_VERSION="[^"]*"', f'OBUNTU_VERSION="{release_version}"', txt, count=1, flags=re.M)
                    dst.write_text(txt, encoding="utf-8")
                # Normalize permissions cleanly
                if (
                    rel_s.startswith("usr/local/bin/obuntu")
                    or rel_s == "etc/grub.d/41_obuntu_snapshots"
                    or rel_s.startswith("usr/lib/systemd/system-sleep/")
                    # lib/obuntu scripts and modules (not computer/, not package __init__.py)
                    or (rel_s.startswith("usr/local/lib/obuntu/") and not rel_s.startswith("usr/local/lib/obuntu/computer/")
                        and not rel_s.endswith("/__init__.py") and (rel_s.endswith(".sh") or rel_s.endswith(".py")))
                ):
                    os.chmod(dst, 0o755)
                elif rel_s.startswith("usr/local/lib/obuntu/computer/") and rel_s.endswith(".py"):
                    os.chmod(dst, 0o644)
                else:
                    mode = stat.S_IMODE(src.stat().st_mode)
                    os.chmod(dst, 0o755 if (mode & 0o111) else 0o644)
                installed_bytes += src.stat().st_size
                if rel_s.startswith("etc/"):
                    conffiles.append("/" + rel_s)

        installed_kb = max(1, (installed_bytes + 1023) // 1024)
        control = (
            f"Package: {pkg_name}\n"
            f"Version: {version}\n"
            f"Section: admin\n"
            f"Priority: optional\n"
            f"Architecture: all\n"
            f"Installed-Size: {installed_kb}\n"
            f"Maintainer: Obuntu Maintainers <security@obuntu.local>\n"
            f"Homepage: https://github.com/obuntu-os/obuntu\n"
            f"Depends: {meta['depends']}\n"
            + (f"Recommends: {meta['recommends']}\n" if meta.get("recommends") else "")
            + (f"Suggests: {meta['suggests']}\n" if meta.get("suggests") else "")
            + (f"Breaks: {meta['breaks']}\n" if meta.get("breaks") else "")
            + (f"Replaces: {meta['replaces']}\n" if meta.get("replaces") else "")
            + f"Description: {meta['description']}\n"
        )
        (debian_dir / "control").write_text(control, encoding="utf-8")

        if conffiles:
            (debian_dir / "conffiles").write_text("\n".join(sorted(conffiles)) + "\n", encoding="utf-8")

        if meta["postinst"]:
            pi = debian_dir / "postinst"
            pi.write_text(meta["postinst"], encoding="utf-8")
            os.chmod(pi, 0o755)

        out_deb = out_dir / f"{pkg_name}_{version}_all.deb"
        # Never ship group/world-writable paths: a umask-002 checkout made every
        # directory 775 (dpkg then set /etc, /usr/local/bin... to 775) and files 664.
        for walk_root, dirnames, filenames in os.walk(pkg_root):
            for d in dirnames:
                dp = os.path.join(walk_root, d)
                if not os.path.islink(dp):
                    os.chmod(dp, 0o755)
            for f in filenames:
                fp = os.path.join(walk_root, f)
                if not os.path.islink(fp):
                    os.chmod(fp, os.stat(fp).st_mode & ~0o022)
        os.chmod(pkg_root, 0o755)
        subprocess.run(
            ["dpkg-deb", "--root-owner-group", "--build", str(pkg_root), str(out_deb)],
            check=True,
            stdout=subprocess.DEVNULL,
        )
        print(f"  [deb] {out_deb.name:48s} ({len(buckets[pkg_name]):3d} files, {out_deb.stat().st_size // 1024:4d} KiB)")

if skipped_untracked:
    print(f"[obuntu-debs] Left out {skipped_untracked} untracked overlay file(s).", file=sys.stderr)
print(f"[obuntu-debs] Built {len(PACKAGES)} signed-ready packages from {total_files} overlay files ({skipped_postinst} managed via postinst).")
PY
