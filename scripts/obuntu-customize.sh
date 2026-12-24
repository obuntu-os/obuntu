#!/usr/bin/env bash
# Obuntu Interactive Customizer for Any Stock Official Ubuntu 26.04 LTS Machine
# (NOT included in the ISO — designed so anyone on official Ubuntu 26.04 LTS can choose
#  what to keep from stock Ubuntu vs what to adopt from Obuntu, uninstalling what is no
#  longer needed and installing Obuntu's GPG-signed APT packages from https://obuntu.dev
#  while keeping genuine Ubuntu identity intact for Qualys & CE+.)
#
# Quick run (interactive checklist, Obuntu defaults pre-selected):
#   curl -fsSL https://raw.githubusercontent.com/obuntu-os/obuntu/master/scripts/obuntu-customize.sh | sudo bash
#
# Unattended run with Obuntu defaults:
#   curl -fsSL https://raw.githubusercontent.com/obuntu-os/obuntu/master/scripts/obuntu-customize.sh | sudo bash -s -- --defaults
set -euo pipefail

UPSTREAM_APT_URI="${OBUNTU_APT_URI:-https://obuntu.dev}"
LOCAL_REPO=""
AUTO_DEFAULTS=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --defaults|--yes|-y) AUTO_DEFAULTS=1; shift ;;
    --local-repo) LOCAL_REPO="${2:-}"; shift 2 ;;
    -h|--help)
      cat <<'EOF'
Obuntu Interactive Customizer for Official Ubuntu 26.04 LTS

Usage:
  sudo ./scripts/obuntu-customize.sh                    Interactive selector (Obuntu defaults pre-selected)
  sudo ./scripts/obuntu-customize.sh --defaults         Apply full default Obuntu stack non-interactively
  sudo ./scripts/obuntu-customize.sh --local-repo DIR   Use a local signed APT repository directory

What it does:
  - Keeps genuine /etc/os-release, Canonical kernel, Secure Boot, snapd, CUPS, ModemManager & browsers
  - Installs Obuntu's GPG-signed APT packages (obuntu-core, obuntu-desktop, obuntu-security, obuntu-ai,
    obuntu-workstation, quickshell, waypilot-core) from https://obuntu.dev for real `apt upgrade` updates
  - Lets you toggle GNOME/XFCE removal, Hyprland + Quickshell desktop (25 themes + 10 bespoke artworks +
    animated Obuntu Plymouth boot splash), zero-telemetry privacy, CE+ hardening, adaptive hardware/NVMe/RTD3
    tuning, Btrfs+Snapper GRUB rollback (only if your root is already Btrfs), local AI + obuntu-llm + waypilot-core computer control, and optional
    extras (Trivy CVE scanner, Tailscale, Ollama, OpenWhisper)
EOF
      exit 0
      ;;
    *) shift ;;
  esac
done

if [[ "$(id -u)" -ne 0 ]]; then
  echo "Please run as root (e.g. curl -fsSL ... | sudo bash)" >&2
  exit 1
fi

if [[ ! -f /etc/os-release ]] || ! grep -q '^ID=ubuntu' /etc/os-release; then
  echo "ERROR: Obuntu customizer requires genuine official Ubuntu (26.04 LTS recommended)." >&2
  exit 1
fi

# Default Obuntu opinionated selections (1 = ON, 0 = OFF)
OPT_DESKTOP=1
OPT_STRIP_GNOME=1
OPT_STRIP_TELEMETRY=1
OPT_CEPLUS=1
OPT_HARDWARE=1
OPT_ROLLBACK=1
OPT_AI_TOOLS=1
OPT_TRIVY=0
OPT_TAILSCALE=0
OPT_OLLAMA=0
OPT_WHISPER=0
OPT_MAC_APPS=0

run_selector() {
  if [[ "$AUTO_DEFAULTS" -eq 1 ]] || [[ ! -r /dev/tty ]]; then
    return 0
  fi

  if command -v whiptail >/dev/null 2>&1; then
    local choices
    choices="$(whiptail --title "Obuntu Customizer (Official Ubuntu 26.04 LTS)" \
      --checklist "Space = toggle, Enter = apply. Full Obuntu stack is selected by default.\nUnchecking STRIP_GNOME keeps GNOME alongside Obuntu; checking it strips GNOME/XFCE." \
      24 82 12 \
      "DESKTOP"         "Obuntu Desktop (Hyprland, Quickshell, 25 themes + 10 artworks, Obuntu splash)" ON \
      "STRIP_GNOME"     "Uninstall GNOME & XFCE desktop bloat & switch login to greetd + Obuntu graphical greeter" ON \
      "STRIP_TELEMETRY" "Zero-telemetry baseline (purge/pin apport, whoopsie, browser/CLI opt-outs)" ON \
      "CEPLUS"          "Cyber Essentials Plus hardening + 4h instant security updates + obuntu-diag" ON \
      "HARDWARE"        "Adaptive hardware, NVMe IRQ, LUKS2 bypass, RTD3 GPU, ZRAM & OOMD tuning" ON \
      "ROLLBACK"        "Bootable Btrfs + Snapper + GRUB2 OS rollback (only works if root is already Btrfs)" ON \
      "AI_TOOLS"        "Local AI Hub (23 providers), obuntu-llm 4-tier splitter, waypilot-core & MCP" ON \
      "TRIVY"           "Optional: Install Trivy + Canonical USN + CISA KEV CVE scanner now" OFF \
      "TAILSCALE"       "Optional: Install Tailscale Mesh VPN now" OFF \
      "OLLAMA"          "Optional: Install Ollama offline LLM engine now" OFF \
      "WHISPER"         "Optional: Install OpenWhisper local dictation now" OFF \
      "MAC_APPS"        "Optional: Mac app compatibility (Experimental, Intel PCs; add later from Install)" OFF \
      3>&1 1>&2 2>&3 </dev/tty)" || { echo "Cancelled by user."; exit 0; }

    OPT_DESKTOP=0; OPT_STRIP_GNOME=0; OPT_STRIP_TELEMETRY=0; OPT_CEPLUS=0
    OPT_HARDWARE=0; OPT_ROLLBACK=0; OPT_AI_TOOLS=0; OPT_TRIVY=0; OPT_TAILSCALE=0; OPT_OLLAMA=0; OPT_WHISPER=0; OPT_MAC_APPS=0
    for tag in $choices; do
      tag="${tag//\"/}"
      case "$tag" in
        DESKTOP)         OPT_DESKTOP=1 ;;
        STRIP_GNOME)     OPT_STRIP_GNOME=1 ;;
        STRIP_TELEMETRY) OPT_STRIP_TELEMETRY=1 ;;
        CEPLUS)          OPT_CEPLUS=1 ;;
        HARDWARE)        OPT_HARDWARE=1 ;;
        ROLLBACK)        OPT_ROLLBACK=1 ;;
        AI_TOOLS)        OPT_AI_TOOLS=1 ;;
        TRIVY)           OPT_TRIVY=1 ;;
        TAILSCALE)       OPT_TAILSCALE=1 ;;
        OLLAMA)          OPT_OLLAMA=1 ;;
        WHISPER)         OPT_WHISPER=1 ;;
        MAC_APPS)        OPT_MAC_APPS=1 ;;
      esac
    done
    return 0
  fi

  # Pure-Bash fallback interactive menu (works even on minimal Ubuntu Server without whiptail)
  mark() { [[ "$1" -eq 1 ]] && echo "x" || echo " "; }
  while true; do
    clear </dev/tty >/dev/tty 2>/dev/null || true
    cat >/dev/tty <<EOF
========================================================================
  Obuntu Customizer — Configure Official Ubuntu 26.04 LTS
  (Signed APT packages from ${UPSTREAM_APT_URI}; snapd, CUPS & OS ID kept)
========================================================================
  1) [$(mark $OPT_DESKTOP)] Obuntu Desktop (Hyprland + Quickshell + 25 themes/10 art + Obuntu splash)
  2) [$(mark $OPT_STRIP_GNOME)] Uninstall GNOME & XFCE desktop bloat & switch to greetd + graphical greeter
  3) [$(mark $OPT_STRIP_TELEMETRY)] Zero-telemetry baseline (apport, whoopsie, browser/CLI opt-outs)
  4) [$(mark $OPT_CEPLUS)] Cyber Essentials Plus hardening + 4h instant security updates
  5) [$(mark $OPT_HARDWARE)] Adaptive hardware, NVMe IRQ, LUKS2 bypass, RTD3 GPU, ZRAM & OOMD
  6) [$(mark $OPT_ROLLBACK)] Bootable Btrfs + Snapper + GRUB2 OS rollback
  7) [$(mark $OPT_AI_TOOLS)] Local AI Hub, obuntu-llm 4-tier splitter, waypilot-core & MCP
  8) [$(mark $OPT_TRIVY)] Optional: Install Trivy + USN + CISA KEV CVE scanner now
  9) [$(mark $OPT_TAILSCALE)] Optional: Install Tailscale Mesh VPN now
 10) [$(mark $OPT_OLLAMA)] Optional: Install Ollama local LLM engine now
 11) [$(mark $OPT_WHISPER)] Optional: Install OpenWhisper local dictation now
 12) [$(mark $OPT_MAC_APPS)] Optional: Mac app compatibility (Experimental, Intel PCs)

Enter number (1-12) to toggle, [a] Apply now, or [q] Quit:
EOF
    read -r -p "> " ans </dev/tty
    case "$ans" in
      1)  OPT_DESKTOP=$((1 - OPT_DESKTOP)) ;;
      2)  OPT_STRIP_GNOME=$((1 - OPT_STRIP_GNOME)) ;;
      3)  OPT_STRIP_TELEMETRY=$((1 - OPT_STRIP_TELEMETRY)) ;;
      4)  OPT_CEPLUS=$((1 - OPT_CEPLUS)) ;;
      5)  OPT_HARDWARE=$((1 - OPT_HARDWARE)) ;;
      6)  OPT_ROLLBACK=$((1 - OPT_ROLLBACK)) ;;
      7)  OPT_AI_TOOLS=$((1 - OPT_AI_TOOLS)) ;;
      8)  OPT_TRIVY=$((1 - OPT_TRIVY)) ;;
      9)  OPT_TAILSCALE=$((1 - OPT_TAILSCALE)) ;;
      10) OPT_OLLAMA=$((1 - OPT_OLLAMA)) ;;
      11) OPT_WHISPER=$((1 - OPT_WHISPER)) ;;
      12) OPT_MAC_APPS=$((1 - OPT_MAC_APPS)) ;;
      a|A|"") break ;;
      q|Q) echo "Cancelled."; exit 0 ;;
    esac
  done
}

run_selector

export DEBIAN_FRONTEND=noninteractive
mkdir -p /etc/apt/keyrings /etc/obuntu /var/lib/obuntu /var/log/obuntu /run/obuntu

# Safety check: do not remove GNOME if user unchecked both Obuntu Desktop and GNOME
if [[ "$OPT_STRIP_GNOME" -eq 1 && "$OPT_DESKTOP" -eq 0 ]]; then
  echo "Notice: Keeping GNOME because Obuntu Desktop was unchecked (avoiding a headless lockout)."
  OPT_STRIP_GNOME=0
fi

# 1. Remove packages no longer needed based on user selections
PURGE_PKGS=()
if [[ "$OPT_STRIP_GNOME" -eq 1 ]]; then
  PURGE_PKGS+=(
    'ubuntu-desktop*' ubuntu-session
    'gnome-shell*' 'gnome-session*' gdm3 'mutter*'
    'gnome-control-center*' 'gnome-settings-daemon*'
    'gnome-terminal*' gnome-text-editor 'nautilus*' 'yelp*'
    'xubuntu-desktop*' xubuntu-core
    xfce4 xfce4-session xfce4-panel xfce4-settings xfce4-terminal
    xfce4-appfinder xfce4-power-manager xfce4-screenshooter xfce4-taskmanager
    xfce4-notifyd xfce4-screensaver xfce4-whiskermenu-plugin xfce4-pulseaudio-plugin
    xfwm4 xfdesktop4 lightdm lightdm-gtk-greeter mousepad parole ristretto
    'rhythmbox*' 'libreoffice*' 'thunderbird*' yaru-theme-gnome-shell
  )
fi
if [[ "$OPT_STRIP_TELEMETRY" -eq 1 ]]; then
  PURGE_PKGS+=(apport 'apport-*' whoopsie ubuntu-report popularity-contest kerneloops multipath-tools)
fi
if [[ ${#PURGE_PKGS[@]} -gt 0 ]]; then
  echo "[obuntu-customize] Removing unselected bloat packages (keeping snapd, CUPS & browsers)..."
  # apt-get aborts the WHOLE purge if any single name or glob matches nothing
  # installed, so resolve the patterns against what is installed first
  # (same approach as install-obuntu-overlay.sh).
  mapfile -t PURGE_INSTALLED < <(dpkg-query -W -f='${db:Status-Abbrev} ${Package}\n' "${PURGE_PKGS[@]}" 2>/dev/null | awk '$1 ~ /^[ih]i/ {print $2}' | sort -u)
  if [[ ${#PURGE_INSTALLED[@]} -gt 0 ]]; then
    echo "  purging: ${PURGE_INSTALLED[*]}"
    apt-get purge -y "${PURGE_INSTALLED[@]}"
  fi
  apt-get autoremove --purge -y 2>/dev/null || true
fi

if [[ "$OPT_STRIP_GNOME" -eq 1 ]]; then
  cat > /etc/apt/preferences.d/99-obuntu-no-gnome <<'EOF'
Package: ubuntu-desktop ubuntu-desktop-minimal ubuntu-session gnome-shell gdm3 mutter xubuntu-desktop xubuntu-desktop-minimal xubuntu-core xfce4 xfce4-session xfce4-panel xfwm4 xfdesktop4 lightdm
Pin: release *
Pin-Priority: -1
EOF
fi

# 2. Configure GPG-signed Obuntu APT repository (https://obuntu.dev or --local-repo)
apt-get update -qq
apt-get install -y --no-install-recommends curl ca-certificates gnupg

if [[ -n "${LOCAL_REPO}" && -d "${LOCAL_REPO}" ]]; then
  mkdir -p /var/lib/obuntu/local-repo
  if [[ "$(readlink -f "${LOCAL_REPO}")" != "$(readlink -f /var/lib/obuntu/local-repo)" ]]; then
    cp -a "${LOCAL_REPO}/." /var/lib/obuntu/local-repo/
  fi
  cp /var/lib/obuntu/local-repo/obuntu-archive-keyring.gpg /etc/apt/keyrings/obuntu-archive-keyring.gpg
  cat > /etc/apt/sources.list.d/obuntu-local.sources <<'EOF'
Types: deb
URIs: file:/var/lib/obuntu/local-repo
Suites: resolute
Components: main
Signed-By: /etc/apt/keyrings/obuntu-archive-keyring.gpg
EOF
else
  curl -fsSL "${UPSTREAM_APT_URI}/obuntu-archive-keyring.gpg" -o /etc/apt/keyrings/obuntu-archive-keyring.gpg
fi
chmod 0644 /etc/apt/keyrings/obuntu-archive-keyring.gpg

cat > /etc/apt/sources.list.d/obuntu-upstream.sources <<EOF
Types: deb
URIs: ${UPSTREAM_APT_URI}
Suites: resolute
Components: main
Signed-By: /etc/apt/keyrings/obuntu-archive-keyring.gpg
EOF

# 3. Install selected official Ubuntu 26.04 packages + GPG-signed Obuntu APT packages
command -v add-apt-repository >/dev/null 2>&1 && add-apt-repository -y universe || true
apt-get update

PKGS=(git gh build-essential python3 python3-yaml python3-venv jq podman podman-compose aardvark-dns obuntu-core)

if [[ "$OPT_DESKTOP" -eq 1 && ( "$OPT_CEPLUS" -eq 1 || "$OPT_STRIP_TELEMETRY" -eq 1 ) && "$OPT_AI_TOOLS" -eq 1 ]]; then
  PKGS+=(obuntu-workstation)
fi

if [[ "$OPT_DESKTOP" -eq 1 ]]; then
  PKGS+=(
    obuntu-desktop
    network-manager wpasupplicant iputils-ping pipewire pipewire-pulse wireplumber alsa-utils alsa-ucm-conf libspa-0.2-bluetooth bluez rfkill ubuntu-pro-client
    hyprland hyprlock hypridle hyprpaper hyprpicker hyprpolkitagent pkexec
    xdg-desktop-portal xdg-desktop-portal-hyprland xdg-desktop-portal-gtk xdg-user-dirs xwayland
    quickshell qt6-wayland qt6-svg-plugins adwaita-icon-theme-legacy waybar mako-notifier fuzzel foot ghostty neovim
    bash-completion less starship tmux zoxide fzf ripgrep fd-find bat eza btop fastfetch direnv
    grim slurp wl-clipboard cliphist wtype wlrctl tesseract-ocr tesseract-ocr-eng python3-pyzbar qrencode
    obuntu-flea expect gvfs-backends gvfs-fuse sshfs poppler-utils imv zathura mpv librsvg2-bin librsvg2-common
    locales wlsunset pulseaudio-utils x11-xserver-utils fontconfig fonts-inter fonts-jetbrains-mono fonts-firacode fonts-noto-core fonts-noto-color-emoji fonts-font-awesome
    power-profiles-daemon brightnessctl playerctl upower pciutils usbutils
    libnotify-bin xdg-utils polkitd dbus-user-session libglib2.0-bin desktop-file-utils
    plymouth plymouth-theme-spinner
    gnome-keyring libpam-gnome-keyring libfuse2t64 squashfs-tools cpio
  )
  if [[ "$OPT_STRIP_GNOME" -eq 1 ]]; then
    PKGS+=(greetd tuigreet)
  fi
fi

if [[ "$OPT_CEPLUS" -eq 1 || "$OPT_STRIP_TELEMETRY" -eq 1 ]]; then
  PKGS+=(obuntu-security)
fi

if [[ "$OPT_CEPLUS" -eq 1 ]]; then
  PKGS+=(ufw apparmor apparmor-utils auditd fail2ban nftables libpam-pwquality unattended-upgrades apt-listchanges update-notifier-common fwupd)
fi

if [[ "$OPT_HARDWARE" -eq 1 ]]; then
  PKGS+=(linux-firmware ubuntu-drivers-common mesa-vulkan-drivers libva-drm2 va-driver-all bolt tpm2-tools systemd-zram-generator systemd-oomd)
  if [[ "$(uname -m)" == "x86_64" ]]; then
    grep -qi GenuineIntel /proc/cpuinfo 2>/dev/null && PKGS+=(thermald intel-microcode intel-media-va-driver)
    grep -qi AuthenticAMD /proc/cpuinfo 2>/dev/null && PKGS+=(amd64-microcode)
  fi
fi

if [[ "$OPT_ROLLBACK" -eq 1 ]]; then
  PKGS+=(btrfs-progs snapper)
fi

if [[ "$OPT_AI_TOOLS" -eq 1 ]]; then
  PKGS+=(obuntu-ai waypilot-core bubblewrap at-spi2-core gir1.2-atspi-2.0 python3-gi python3-pil python3-rapidfuzz wlrctl libsecret-tools python3-tomli-w python3-cryptography)
fi

echo "[obuntu-customize] Installing selected official Ubuntu & GPG-signed Obuntu APT packages..."
apt-get install -y -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold --no-install-recommends "${PKGS[@]}"

# Ensure at least one native Wayland browser is available if DESKTOP=1 and none installed yet (pinned GPG fingerprint)
if [[ "$OPT_DESKTOP" -eq 1 ]] && ! command -v brave-browser >/dev/null 2>&1 && ! command -v firefox >/dev/null 2>&1 && ! command -v google-chrome >/dev/null 2>&1 && ! command -v chromium >/dev/null 2>&1; then
  if /usr/local/lib/obuntu/sh/verify-gpg-key.sh \
       "https://brave-browser-apt-release.s3.brave.com/brave-browser-archive-keyring.gpg" \
       "/usr/share/keyrings/brave-browser-archive-keyring.gpg" \
       "DBF1A116C220B8C7164F98230686B78420038257" 2>/dev/null; then
    echo 'deb [signed-by=/usr/share/keyrings/brave-browser-archive-keyring.gpg] https://brave-browser-apt-release.s3.brave.com/ stable main' \
      > /etc/apt/sources.list.d/brave-browser-release.list
    apt-get update -qq && apt-get install -y -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold --no-install-recommends brave-browser || true
  fi
fi

# Zen Browser is Obuntu's default browser (official release, checksum-verified)
if [[ "$OPT_DESKTOP" -eq 1 && ! -f /opt/zen/.obuntu-version && -x /usr/local/bin/obuntu-zen ]]; then
  /usr/local/bin/obuntu-zen install || echo "[obuntu-customize] Zen install skipped (no internet?); run: obuntu-install-item zen"
fi

# 4. Finalise selected Obuntu modules (all Obuntu files are managed cleanly via dpkg/APT)
find /usr/local/bin /usr/local/lib/obuntu -name '__pycache__' -exec rm -rf {} + 2>/dev/null || true
fc-cache -f /usr/local/share/fonts 2>/dev/null || true
update-mime-database /usr/share/mime 2>/dev/null || true
update-desktop-database /usr/share/applications 2>/dev/null || true
[[ "$OPT_DESKTOP" -eq 1 && -x /usr/local/lib/obuntu/sh/apply-branding.sh ]] && /usr/local/lib/obuntu/sh/apply-branding.sh || true

# Clean up unselected config hooks if user opted out
if [[ "$OPT_ROLLBACK" -eq 0 ]]; then
  rm -f /etc/apt/apt.conf.d/80obuntu-snapper /etc/grub.d/41_obuntu_snapshots
fi
if [[ "$OPT_HARDWARE" -eq 0 ]]; then
  rm -f /etc/sysctl.d/98-obuntu-memory.conf /etc/systemd/zram-generator.conf /etc/modprobe.d/99-obuntu-nvidia-rtd3.conf /etc/udev/rules.d/60-obuntu-nvme.rules
fi
if [[ "$OPT_CEPLUS" -eq 0 ]]; then
  rm -f /etc/sysctl.d/99-obuntu-ceplus.conf /etc/audit/rules.d/99-obuntu-ceplus.rules /etc/apt/apt.conf.d/51obuntu-instant-upgrades
fi
if [[ "$OPT_STRIP_TELEMETRY" -eq 1 ]]; then
  /usr/local/bin/obuntu-privacy harden || true
else
  rm -f /etc/apt/preferences.d/99-obuntu-no-telemetry /etc/NetworkManager/conf.d/99-obuntu-privacy.conf \
        /etc/environment.d/99-obuntu-privacy.conf /etc/profile.d/99-obuntu-privacy.sh
fi

# Configure greetd only when replacing GDM3 (keeping official GDM3 if user kept GNOME)
if [[ "$OPT_DESKTOP" -eq 1 && "$OPT_STRIP_GNOME" -eq 1 ]]; then
  /usr/local/lib/obuntu/sh/setup-greeter.sh || true
fi

# Enable selected services
if [[ "$OPT_HARDWARE" -eq 1 ]]; then
  if [[ ! -f /.dockerenv ]] && ! grep -qa container= /proc/1/environ 2>/dev/null; then
    ubuntu-drivers install || true
  fi
  /usr/local/bin/obuntu-hardware-tune apply || true
fi

if [[ "$OPT_ROLLBACK" -eq 1 ]]; then
  /usr/local/bin/obuntu-recovery setup-btrfs || true
fi

if [[ "$OPT_CEPLUS" -eq 1 ]]; then
  echo "enterprise" > /etc/obuntu/profile
  cat > /etc/apt/apt.conf.d/20auto-upgrades <<'EOF'
APT::Periodic::Update-Package-Lists "1";
APT::Periodic::Download-Upgradeable-Packages "1";
APT::Periodic::AutocleanInterval "7";
APT::Periodic::Unattended-Upgrade "1";
EOF
  ufw default deny incoming >/dev/null 2>&1 || true
  ufw default allow outgoing >/dev/null 2>&1 || true
  ufw --force enable >/dev/null 2>&1 || true
  sysctl --system >/dev/null 2>&1 || true
fi

# One missing unit (thermald only exists on Intel) must not stop the others,
# so enable/disable unit by unit and skip units that don't exist.
unit_exists() {
  local u="$1"
  [[ "$u" == *.* ]] || u="${u}.service"
  [[ -n "$(systemctl list-unit-files --no-legend --no-pager "$u" 2>/dev/null)" ]]
}
enable_units() {
  local u
  for u in "$@"; do
    unit_exists "$u" || continue
    systemctl enable "$u" >/dev/null 2>&1 || echo "  WARNING: could not enable $u" >&2
  done
  return 0
}
disable_units() {
  local u
  for u in "$@"; do
    unit_exists "$u" && { systemctl disable "$u" >/dev/null 2>&1 || true; }
  done
  return 0
}

if command -v systemctl >/dev/null 2>&1 && [[ -d /run/systemd/system ]]; then
  systemctl daemon-reload 2>/dev/null || true
  [[ "$OPT_STRIP_GNOME" -eq 1 ]] && disable_units gdm3 gdm lightdm sddm
  [[ "$OPT_STRIP_TELEMETRY" -eq 1 ]] && disable_units apport whoopsie motd-news.timer
  [[ "$OPT_DESKTOP" -eq 1 && "$OPT_STRIP_GNOME" -eq 1 ]] && enable_units greetd
  if [[ "$OPT_DESKTOP" -eq 1 ]]; then
    if [[ -x /usr/local/lib/obuntu/sh/network-handover.sh ]]; then /usr/local/lib/obuntu/sh/network-handover.sh --apply || true
    else enable_units NetworkManager; fi
  fi
  [[ "$OPT_CEPLUS" -eq 1 ]] && enable_units ufw apparmor auditd fail2ban obuntu-instant-update.timer obuntu-diagnostics.timer
  [[ "$OPT_HARDWARE" -eq 1 ]] && enable_units systemd-oomd thermald bolt fstrim.timer obuntu-hardware-tune.service obuntu-monitor.timer obuntu-cooling.service
  true
fi

# Optional one-click extras
[[ "$OPT_TRIVY" -eq 1 ]] && /usr/local/bin/obuntu-trivy install || true
[[ "$OPT_TAILSCALE" -eq 1 ]] && /usr/local/bin/obuntu-tailscale install || true
[[ "$OPT_OLLAMA" -eq 1 ]] && /usr/local/bin/obuntu-install-item ollama --inline || true
[[ "$OPT_MAC_APPS" -eq 1 ]] && /usr/local/bin/obuntu-install-item mac-apps --inline || true
if [[ "$OPT_WHISPER" -eq 1 && -n "${SUDO_USER:-}" ]]; then
  su - "$SUDO_USER" -c "/usr/local/bin/obuntu-install-item whisper --inline" || true
fi

echo
echo "=== Obuntu customization complete! ==="
echo "Official Ubuntu identity preserved: $(grep '^PRETTY_NAME=' /etc/os-release | cut -d= -f2-)"
echo "Signed Obuntu APT packages active from: ${UPSTREAM_APT_URI} (upgrade anytime via: sudo apt upgrade)"
echo "Reboot to start your configured Obuntu session."
