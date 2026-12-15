#!/usr/bin/env bash
# Obuntu Unified Provisioner for Official Ubuntu 26.04.1 LTS (Slim Zero-GNOME Workstation)
# - 100% genuine official Ubuntu 26.04.1 LTS /etc/os-release, Canonical kernel & official Ubuntu APT packages
#   so Qualys Cloud Agent, VMDR, Nessus, and Cyber Essentials Plus scanners see official Ubuntu.
# - ZERO GNOME anywhere (purges any GNOME packages & pins them out permanently via APT).
# - Installs full Desktop hardware/driver stack (linux-firmware, ubuntu-drivers auto-detect for NVIDIA/AMD/Intel,
#   Vulkan/VA-API, NetworkManager Wi-Fi/VPN, PipeWire audio, Bluetooth) + Hyprland + Quickshell.
set -euo pipefail

OVERLAY_SRC="${1:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/overlay}"
LOCAL_REPO="${2:-}"
UPSTREAM_APT_URI="${OBUNTU_APT_URI:-https://obuntu.dev}"

if [[ "$(id -u)" -ne 0 ]]; then
  echo "Please run as root (sudo $0 ...)" >&2
  exit 1
fi

if [[ ! -f /etc/os-release ]] || ! grep -q '^ID=ubuntu' /etc/os-release; then
  echo "ERROR: Obuntu requires genuine official Ubuntu 26.04 LTS." >&2
  exit 1
fi

export DEBIAN_FRONTEND=noninteractive

echo "[obuntu 1/7] Stripping GNOME & XFCE desktop bloat + telemetry (keeping thunar, snapd, CUPS & browsers intact)..."
# apt-get aborts the WHOLE purge if any single name or glob matches nothing
# (e.g. xubuntu-core on a server-minimal base), and `|| true` hid that, so
# nothing was removed (apport stayed, privacy check said "ALLOWED"). Resolve the
# list against what is actually installed first, then purge only those.
PURGE_PATTERNS=(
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
  apport 'apport-*' whoopsie ubuntu-report popularity-contest kerneloops multipath-tools
  # Server-only leftovers from the ubuntu-server-minimal install source
  cloud-init cloud-init-base lxd-installer
)
mapfile -t PURGE_PKGS < <(dpkg-query -W -f='${db:Status-Abbrev} ${Package}\n' "${PURGE_PATTERNS[@]}" 2>/dev/null | awk '$1 ~ /^[ih]i/ {print $2}' | sort -u)
if [[ ${#PURGE_PKGS[@]} -gt 0 ]]; then
  echo "  purging: ${PURGE_PKGS[*]}"
  apt-get purge -y "${PURGE_PKGS[@]}"
fi
# cloud-init must never run again on this machine even if something pulls it back
mkdir -p /etc/cloud && touch /etc/cloud/cloud-init.disabled
apt-get autoremove --purge -y 2>/dev/null || true

cat > /etc/apt/preferences.d/99-obuntu-no-gnome <<'EOF'
Package: ubuntu-desktop ubuntu-desktop-minimal ubuntu-session gnome-shell gdm3 mutter xubuntu-desktop xubuntu-desktop-minimal xubuntu-core xfce4 xfce4-session xfce4-panel xfwm4 xfdesktop4 lightdm
Pin: release *
Pin-Priority: -1
EOF

echo "[obuntu 2/7] Configuring GPG-signed Obuntu APT repo (obuntu-*, quickshell, waypilot-core) + official Ubuntu universe..."
mkdir -p /etc/apt/keyrings /etc/obuntu /var/lib/obuntu /var/log/obuntu /run/obuntu

if [[ -n "${LOCAL_REPO}" && -d "${LOCAL_REPO}" ]]; then
  mkdir -p /var/lib/obuntu/local-repo
  cp -a "${LOCAL_REPO}/." /var/lib/obuntu/local-repo/
  cp /var/lib/obuntu/local-repo/obuntu-archive-keyring.gpg /etc/apt/keyrings/obuntu-archive-keyring.gpg
  cat > /etc/apt/sources.list.d/obuntu-local.sources <<'EOF'
Types: deb
URIs: file:/var/lib/obuntu/local-repo
Suites: resolute
Components: main
Signed-By: /etc/apt/keyrings/obuntu-archive-keyring.gpg
EOF
elif [[ ! -f /etc/apt/keyrings/obuntu-archive-keyring.gpg ]]; then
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

command -v add-apt-repository >/dev/null 2>&1 && add-apt-repository -y universe || true
apt-get update

echo "[obuntu 3/7] Installing official Ubuntu 26.04 LTS desktop drivers, Hyprland, desktop tools & CE+ security + Obuntu APT packages..."
CPU_PKGS=()
case "$(uname -m)" in
  x86_64)
    if grep -qi GenuineIntel /proc/cpuinfo 2>/dev/null; then
      CPU_PKGS+=(thermald intel-microcode intel-media-va-driver)
    elif grep -qi AuthenticAMD /proc/cpuinfo 2>/dev/null; then
      CPU_PKGS+=(amd64-microcode)
    else
      CPU_PKGS+=(thermald intel-microcode amd64-microcode)
    fi
    ;;
esac

apt-get install -y --no-install-recommends \
  linux-firmware ubuntu-drivers-common mesa-vulkan-drivers libva-drm2 va-driver-all \
  bolt tpm2-tools "${CPU_PKGS[@]}" \
  network-manager wpasupplicant pipewire pipewire-pulse wireplumber alsa-utils alsa-ucm-conf libspa-0.2-bluetooth bluez \
  hyprland hyprlock hypridle hyprpaper hyprpicker hyprpolkitagent \
  xdg-desktop-portal xdg-desktop-portal-hyprland xdg-desktop-portal-gtk xdg-user-dirs xwayland \
  greetd tuigreet \
  quickshell waypilot-core obuntu-workstation waybar mako-notifier fuzzel \
  foot ghostty neovim \
  bash-completion starship tmux zoxide fzf ripgrep fd-find bat eza btop fastfetch direnv jq \
  grim slurp wf-recorder wl-clipboard cliphist wtype wlrctl tesseract-ocr tesseract-ocr-eng zbar-tools qrencode zenity ffmpeg \
  at-spi2-core gir1.2-atspi-2.0 python3-gi python3-pil python3-rapidfuzz libsecret-tools python3-tomli-w \
  thunar thunar-archive-plugin xarchiver tumbler gvfs-backends gvfs-fuse sshfs imv zathura mpv librsvg2-bin librsvg2-common \
  locales fontconfig fonts-inter fonts-jetbrains-mono fonts-firacode fonts-noto-core fonts-noto-color-emoji fonts-font-awesome \
  ufw apparmor apparmor-utils auditd fail2ban libpam-pwquality \
  btrfs-progs snapper \
  unattended-upgrades apt-listchanges update-notifier-common fwupd \
  power-profiles-daemon brightnessctl playerctl upower pciutils usbutils \
  systemd-zram-generator systemd-oomd \
  libnotify-bin xdg-utils polkitd dbus-user-session libglib2.0-bin \
  gnome-keyring libpam-gnome-keyring bubblewrap libfuse2t64 squashfs-tools \
  git gh build-essential python3 python3-yaml python3-venv curl ca-certificates gnupg podman \
  podman-compose desktop-file-utils plymouth plymouth-theme-spinner

# Install Brave Browser (official pinned-GPG signed APT repo — amd64+arm64 .deb, native Wayland + WebApps)
if ! command -v brave-browser >/dev/null 2>&1; then
  if /usr/local/lib/obuntu/verify-gpg-key.sh \
       "https://brave-browser-apt-release.s3.brave.com/brave-browser-archive-keyring.gpg" \
       "/usr/share/keyrings/brave-browser-archive-keyring.gpg" \
       "DBF1A116C220B8C7164F98230686B78420038257" 2>/dev/null; then
    echo 'deb [signed-by=/usr/share/keyrings/brave-browser-archive-keyring.gpg] https://brave-browser-apt-release.s3.brave.com/ stable main' \
      > /etc/apt/sources.list.d/brave-browser-release.list
    apt-get update -qq && apt-get install -y --no-install-recommends brave-browser || true
  fi
fi

# The server-minimal base ships without the `locales` package, so the
# installer's locale never gets generated and /etc/default/locale is missing:
# every session ran with LANG=C (pam_env errors, non-UTF-8 apps). Generate it.
OBUNTU_LOCALE="${OBUNTU_LOCALE:-}"
if [[ -z "$OBUNTU_LOCALE" && -f /etc/default/locale ]]; then
  OBUNTU_LOCALE="$(sed -n 's/^LANG=["]\{0,1\}\([^"]*\)["]\{0,1\}$/\1/p' /etc/default/locale | head -n1)"
fi
[[ -z "$OBUNTU_LOCALE" || "$OBUNTU_LOCALE" == C* || "$OBUNTU_LOCALE" == POSIX ]] && OBUNTU_LOCALE="en_GB.UTF-8"
if command -v locale-gen >/dev/null 2>&1; then
  locale-gen "$OBUNTU_LOCALE" || true
  update-locale LANG="$OBUNTU_LOCALE" || true
fi

echo "[obuntu 4/7] Auto-detecting & installing official Ubuntu GPU/hardware drivers (NVIDIA/AMD/Intel)..."
# Run ubuntu-drivers install on bare metal / VMs (skip inside Docker containers)
if [[ ! -f /.dockerenv ]] && ! grep -qa container= /proc/1/environ 2>/dev/null; then
  ubuntu-drivers install || true
fi

# Hand every interface to NetworkManager so Wi-Fi/VPN/Tailscale work out of the box,
# and Wi-Fi isn't slowed down by systemd-networkd / the installer's netplan file.
/usr/local/lib/obuntu/network-handover.sh || true

echo "[obuntu 5/7] Finalising Obuntu package integration & applying adaptive hardware tuning..."
find /usr/local/bin /usr/local/lib/obuntu -name '__pycache__' -exec rm -rf {} + 2>/dev/null || true
fc-cache -f /usr/local/share/fonts 2>/dev/null || true
update-mime-database /usr/share/mime 2>/dev/null || true
update-desktop-database /usr/share/applications 2>/dev/null || true

# Ensure greetd PAM opens a systemd-logind seat (required by libseat/Aquamarine for baremetal /dev/input/event* & DRM)
# and unlocks the headless secret-service keyring on login.
if [[ -f /etc/pam.d/greetd ]]; then
  if ! grep -q "pam_systemd.so" /etc/pam.d/greetd && ! grep -q "@include common-session" /etc/pam.d/greetd; then
    printf '\nsession    optional     pam_systemd.so\n' >> /etc/pam.d/greetd
  fi
  if ! grep -q "pam_gnome_keyring.so" /etc/pam.d/greetd; then
    printf '\n-auth      optional     pam_gnome_keyring.so\n-session   optional     pam_gnome_keyring.so auto_start\n' >> /etc/pam.d/greetd
  fi
fi

# Obuntu branding: our own boot splash + icon instead of the Ubuntu logo.
# /etc/os-release, lsb-release and the EFI/GRUB distributor stay genuine Ubuntu (Qualys/CE+ and Secure Boot).
/usr/local/lib/obuntu/apply-branding.sh || true

/usr/local/bin/obuntu-hardware-tune apply || true
/usr/local/bin/obuntu-recovery setup-btrfs || true
/usr/local/bin/obuntu-privacy harden || true

mkdir -p /etc/greetd
if [[ -f /etc/greetd/config.toml && ! -f /etc/greetd/config.toml.ubuntu-orig ]]; then
  cp -a /etc/greetd/config.toml /etc/greetd/config.toml.ubuntu-orig
fi
cp /usr/share/obuntu/greetd/config.toml /etc/greetd/config.toml

echo "[obuntu 6/7] Enforcing Cyber Essentials Plus v3.3.1 baseline & instant upstream security updates..."
echo "ubuntu-ceplus" > /etc/obuntu/profile

cat > /etc/apt/apt.conf.d/20auto-upgrades <<'EOF'
APT::Periodic::Update-Package-Lists "1";
APT::Periodic::Download-Upgradeable-Packages "1";
APT::Periodic::AutocleanInterval "7";
APT::Periodic::Unattended-Upgrade "1";
EOF

rm -f /etc/sudoers.d/90-cloud-init-users /etc/sudoers.d/*nopasswd*

ufw default deny incoming >/dev/null 2>&1 || true
ufw default allow outgoing >/dev/null 2>&1 || true
ufw --force enable >/dev/null 2>&1 || true
sysctl --system >/dev/null 2>&1 || true

echo "[obuntu 7/7] Enabling workstation, low-memory ZRAM/OOMD & security services..."
if command -v systemctl >/dev/null 2>&1 && [[ -d /run/systemd/system ]]; then
  systemctl daemon-reload 2>/dev/null || true
  systemctl disable gdm3 gdm lightdm sddm systemd-networkd-wait-online \
    multipathd apport whoopsie motd-news.timer cloud-init cloud-config cloud-final 2>/dev/null || true
  systemctl enable NetworkManager greetd ufw apparmor auditd fail2ban systemd-oomd \
    thermald bolt fstrim.timer obuntu-hardware-tune.service \
    obuntu-instant-update.timer obuntu-diagnostics.timer obuntu-monitor.timer 2>/dev/null || true
fi

grep -q '^ID=ubuntu' /etc/os-release
echo "[obuntu] Complete! Official Ubuntu 26.04.1 LTS preserved — zero GNOME/XFCE, managed cleanly via signed obuntu-* APT packages."
