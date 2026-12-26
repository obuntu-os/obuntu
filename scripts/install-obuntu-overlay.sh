#!/usr/bin/env bash
# Obuntu Unified Provisioner for Official Ubuntu 26.04.1 LTS (Slim Zero-GNOME Workstation)
# - 100% genuine official Ubuntu 26.04.1 LTS /etc/os-release, Canonical kernel & official Ubuntu APT packages
#   so Qualys Cloud Agent, VMDR, Nessus, and Cyber Essentials Plus scanners see official Ubuntu.
# - No GNOME session: purges GNOME desktop sessions and pins them out via APT (gnome-keyring stays for secrets).
# - Installs full Desktop hardware/driver stack (linux-firmware, ubuntu-drivers auto-detect for NVIDIA/AMD/Intel,
#   Vulkan/VA-API, NetworkManager Wi-Fi/VPN, PipeWire audio, Bluetooth) + Hyprland + Quickshell.
set -euo pipefail

# apt-get update that survives an Ubuntu mirror mid-sync ("File has unexpected size",
# "Hash Sum mismatch"): retry a few times with a pause instead of failing the install.
apt_update() {
  local i
  for i in 1 2 3 4 5; do
    if apt-get -o Acquire::Retries=3 update "$@"; then return 0; fi
    echo "[obuntu] Package index download failed (mirror syncing?), retry ${i}/5 in 30 s..." >&2
    sleep 30
  done
  return 1
}

# Packages the provisioner installs, in four tiers:
#  - core:     the "Bare" set: everything needed to boot into a working Obuntu desktop (drivers,
#              network, audio, Hyprland, greeter, Quickshell, obuntu-*, Thunar, Ghostty, security
#              baseline) plus what Obuntu's own tools call (tesseract, foot...).
#              This is all that's installed unless more is chosen.
#  - extras:   NOT installed by default. The "Standard" set, the Developer add-on and the optional
#              antivirus add-on, bundled on the ISO so they install offline when chosen. Must equal
#              "obuntu-apps-setup packages standard dev malware-full thunar" (tests/test-installer.sh checks it).
#  - ondemand: NOT installed by any set. Bundled in the offline pool only, because an Obuntu
#              tool installs it on first use (wf-recorder: obuntu-capture record*). Keeps the
#              whole FFmpeg stack out of Bare.
#  - live-gui: NOT installed into the target /target OS. Bundled ONLY in /cdrom/obuntu-offline so
#              the live ISO can launch the Wayland graphical setup wizard (cage + quickshell +
#              qt6-wayland) offline with zero bloat on the installed target OS.
# What else gets installed (Standard, add-ons, the browser) comes from /etc/obuntu/setup-choices,
# written by the guided installer, and is installed by obuntu-apps-setup install-system.
# scripts/build-offline-pool.sh bundles core + extras + ondemand + live-gui on the ISO (via
# --print-packages), so the install works with no internet. Anything that still can't be installed
# is queued and installed automatically on the first boot that has internet; the install itself never halts.
obuntu_package_list() {
  local arch="${1:-$(dpkg --print-architecture 2>/dev/null || uname -m)}" cpu_vendor="${2:-}" tier="${3:-all}"
  local -a cli=() server=() core=() extras=() ondemand=(wf-recorder) live_gui=(cage)
  case "${arch}" in
    amd64|x86_64)
      case "${cpu_vendor}" in
        intel) core+=(thermald intel-microcode intel-media-va-driver) ;;
        amd) core+=(amd64-microcode) ;;
        all) core+=(thermald intel-microcode intel-media-va-driver amd64-microcode) ;;
        *) core+=(thermald intel-microcode amd64-microcode) ;;
      esac
      ;;
  esac
  # Needed with or without a desktop.
  cli+=(
    linux-firmware tpm2-tools wpasupplicant iputils-ping ubuntu-pro-client
    bash-completion less starship tmux zoxide fzf ripgrep fd-find bat eza btop fastfetch direnv jq
    python3-tomli-w python3-cryptography
    locales
    ufw apparmor apparmor-utils auditd fail2ban nftables libpam-pwquality
    btrfs-progs snapper
    unattended-upgrades apt-listchanges update-notifier-common
    pciutils usbutils
    systemd-zram-generator systemd-oomd
    polkitd dbus-user-session bubblewrap
    git python3 python3-yaml python3-venv curl ca-certificates gnupg cpio
    fwupd
  )
  # The no-desktop edition: the tools above, our own packages and an SSH server (asked for in the installer).
  server+=(netplan.io netplan-generator systemd-resolved obuntu-core obuntu-security obuntu-ai obuntu-doctor openssh-server)
  core+=(
    "${cli[@]}"
    ubuntu-drivers-common mesa-vulkan-drivers libva-drm2 va-driver-all
    bolt
    network-manager pipewire pipewire-pulse wireplumber alsa-utils alsa-ucm-conf libspa-0.2-bluetooth bluez rfkill
    hyprland hyprlock hypridle hyprpaper hyprpicker hyprpolkitagent pkexec
    xdg-desktop-portal xdg-desktop-portal-hyprland xdg-desktop-portal-gtk xdg-user-dirs xwayland
    greetd tuigreet wlsunset pulseaudio-utils x11-xserver-utils hyprland-plugin-hyprbars
    quickshell qt6-wayland qt6-svg-plugins adwaita-icon-theme-legacy waypilot-core obuntu-doctor obuntu-flea obuntu-workstation waybar mako-notifier fuzzel
    # Ghostty is the terminal people use; foot stays as a hidden helper (drop-down terminal,
    # sign-in windows, obuntu-task fallback). Its menu entries are hidden by
    # /usr/local/share/applications/foot*.desktop.
    ghostty foot
    grim slurp wl-clipboard cliphist wtype wlrctl python3-pyzbar qrencode zenity
    at-spi2-core gir1.2-atspi-2.0 python3-gi python3-pil python3-rapidfuzz libsecret-tools
    expect gvfs-backends gvfs-fuse sshfs librsvg2-bin librsvg2-common poppler-utils
    fontconfig fonts-inter fonts-jetbrains-mono fonts-firacode fonts-noto-core fonts-noto-color-emoji fonts-font-awesome
    power-profiles-daemon brightnessctl playerctl upower
    libnotify-bin xdg-utils libglib2.0-bin
    gnome-keyring libpam-gnome-keyring libfuse2t64 squashfs-tools
    desktop-file-utils plymouth plymouth-theme-spinner
    # Used by Obuntu's own tools (OCR / AI screen reading).
    # wf-recorder (screen recording) is "ondemand": obuntu-capture installs it on first use.
    tesseract-ocr tesseract-ocr-eng
  )
  extras+=(
    # Standard set
    mpv imv zathura zathura-pdf-poppler xarchiver
    # Optional Thunar alternative (bundled in ISO offline pool so users can pick Thunar during install)
    thunar tumbler thunar-archive-plugin
    # Developer tools add-on (ffmpeg CLI too; obuntu-transcode / obuntu-gpu install it on first use)
    neovim gh build-essential podman podman-compose aardvark-dns ffmpeg
    # Optional antivirus add-on (Light / Full): ClamAV + rkhunter from Ubuntu. The signatures
    # (~300 MB) are not bundled: freshclam fetches them when there is internet.
    clamav clamav-freshclam clamav-daemon clamdscan rkhunter
  )
  case "${tier}" in
    core) printf '%s\n' "${core[@]}" ;;
    server)
      case "${cpu_vendor}" in
        intel) server+=(thermald intel-microcode) ;;
        amd) server+=(amd64-microcode) ;;
        *) case "${arch}" in amd64|x86_64) server+=(thermald intel-microcode amd64-microcode) ;; esac ;;
      esac
      printf '%s\n' "${cli[@]}" "${server[@]}" ;;
    extras) printf '%s\n' "${extras[@]}" ;;
    ondemand) printf '%s\n' "${ondemand[@]}" ;;
    live-gui) printf '%s\n' "${live_gui[@]}" ;;
    *) printf '%s\n' "${core[@]}" "${extras[@]}" "${ondemand[@]}" "${live_gui[@]}" ;;
  esac
}

if [[ "${1:-}" == "--print-packages" ]]; then
  # Usage: install-obuntu-overlay.sh --print-packages <arch> [intel|amd|all] [core|extras|ondemand|live-gui|server|all]
  obuntu_package_list "${2:-}" "${3:-all}" "${4:-all}"
  exit 0
fi

OVERLAY_SRC="${1:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/overlay}"
LOCAL_REPO="${2:-}"
# Optional: signed APT pool of the official Ubuntu debs above, shipped on the ISO (/obuntu-offline)
OFFLINE_POOL="${3:-}"
UPSTREAM_APT_URI="${OBUNTU_APT_URI:-https://obuntu.dev}"

# Which Obuntu: "desktop" (default) or "server" (the same system without a desktop). The ISO's installer
# writes /etc/obuntu/edition; other Obuntu tools read it later.
EDITION="${OBUNTU_EDITION:-$(cat /etc/obuntu/edition 2>/dev/null || echo desktop)}"
case "${EDITION}" in
  desktop|server) ;;
  *) echo "ERROR: unknown Obuntu edition '${EDITION}' (desktop or server)." >&2; exit 1 ;;
esac

if [[ "$(id -u)" -ne 0 ]]; then
  echo "Please run as root (sudo $0 ...)" >&2
  exit 1
fi

if [[ ! -f /etc/os-release ]] || ! grep -q '^ID=ubuntu' /etc/os-release; then
  echo "ERROR: Obuntu requires genuine official Ubuntu 26.04 LTS." >&2
  exit 1
fi

# Quick reachability probe (no curl needed). OBUNTU_OFFLINE=1 forces offline, =0 forces online.
obuntu_online() {
  case "${OBUNTU_OFFLINE:-}" in
    1|true|yes) return 1 ;;
    0|false|no) return 0 ;;
  esac
  local host
  for host in archive.ubuntu.com ports.ubuntu.com security.ubuntu.com; do
    if timeout 6 bash -c "exec 3<>/dev/tcp/${host}/80" 2>/dev/null; then
      return 0
    fi
  done
  return 1
}

ONLINE=1
if ! obuntu_online; then
  ONLINE=0
  echo "[obuntu] No internet connection detected: installing from the packages bundled on the install media."
  echo "[obuntu] Anything that needs the internet (the browser, extra apps, GPU drivers) is queued and finishes automatically once you're online."
fi

# The small netinstall ISO leaves files out of the packages in this list; they are downloaded in step 3.
REINSTALL_LIST=/var/lib/obuntu/reinstall-packages
if [[ -s "${REINSTALL_LIST}" && "${ONLINE}" -eq 0 ]]; then
  echo "ERROR: this small Obuntu image downloads the desktop, and there is no internet connection. Connect and install again, or use the full ISO, which works offline." >&2
  exit 1
fi

export DEBIAN_FRONTEND=noninteractive

# Optional steps must not abort the install, but their failures must not vanish
# either: record "<step>: <exit code>" for obuntu-diag to show after first boot.
INSTALL_WARNINGS=/var/log/obuntu/install-warnings
mkdir -p /var/log/obuntu
rm -f "$INSTALL_WARNINGS"
try_step() {
  local name="$1" rc=0
  shift
  "$@" || rc=$?
  if [[ $rc -ne 0 ]]; then
    echo "${name}: ${rc}" >> "$INSTALL_WARNINGS"
    echo "  WARNING: ${name} failed (exit ${rc}); see ${INSTALL_WARNINGS}" >&2
  fi
  return 0
}

# One missing unit (thermald only exists on Intel) must not stop the others
# being enabled, so enable/disable unit by unit and skip units that don't exist.
unit_exists() {
  local u="$1"
  [[ "$u" == *.* ]] || u="${u}.service"
  [[ -n "$(systemctl list-unit-files --no-legend --no-pager "$u" 2>/dev/null)" ]]
}
enable_units() {
  local u
  for u in "$@"; do
    unit_exists "$u" || continue
    try_step "systemctl enable $u" systemctl enable "$u"
  done
}
disable_units() {
  local u
  for u in "$@"; do
    unit_exists "$u" && { systemctl disable "$u" >/dev/null 2>&1 || true; }
  done
  return 0
}

mkdir -p /etc/obuntu
echo "${EDITION}" > /etc/obuntu/edition

# Before cloud-init goes: without NetworkManager its network settings are the only ones there are.
if [[ "${EDITION}" == server ]]; then
  try_step "server-network" "${OVERLAY_SRC}/usr/local/lib/obuntu/sh/server-network.sh"
fi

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
# Nothing in the no-desktop edition uses snaps ("apt install snapd" brings them back). Ubuntu's image comes with
# three: snapd, core24 and hwctl, a tool that collects hardware details and sends them to Canonical.
[[ "${EDITION}" == server ]] && PURGE_PATTERNS+=(snapd)
mapfile -t PURGE_PKGS < <(dpkg-query -W -f='${db:Status-Abbrev} ${Package}\n' "${PURGE_PATTERNS[@]}" 2>/dev/null | awk '$1 ~ /^[ih]i/ {print $2}' | sort -u)
if [[ ${#PURGE_PKGS[@]} -gt 0 ]]; then
  echo "  purging: ${PURGE_PKGS[*]}"
  apt-get purge -y "${PURGE_PKGS[@]}"
fi
# cloud-init must never run again on this machine even if something pulls it back
mkdir -p /etc/cloud && touch /etc/cloud/cloud-init.disabled
if [[ "${EDITION}" == server ]]; then
  # cloud-init pulled these in, and without a desktop nothing else asks for them: no netplan, no network.
  # The clean-up itself waits until our packages are in (step 3): offline, anything it removed now could
  # not come back, because the bundled pool leaves out what Ubuntu's base already has.
  apt-mark manual netplan.io netplan-generator systemd-resolved fdisk >/dev/null || true
else
  apt-get autoremove --purge -y 2>/dev/null || true
fi

cat > /etc/apt/preferences.d/99-obuntu-no-gnome <<'EOF'
Package: ubuntu-desktop ubuntu-desktop-minimal ubuntu-session gnome-shell gdm3 mutter xubuntu-desktop xubuntu-desktop-minimal xubuntu-core xfce4 xfce4-session xfce4-panel xfwm4 xfdesktop4 lightdm
Pin: release *
Pin-Priority: -1
EOF

echo "[obuntu 2/7] Configuring GPG-signed Obuntu APT repo (obuntu-*, quickshell, waypilot-core) + official Ubuntu universe..."
# The Obuntu repo is HTTPS-only: without a CA bundle apt fails with "certificate verify failed"
# (minimal/container installs ship without ca-certificates).
if [[ ! -s /etc/ssl/certs/ca-certificates.crt ]]; then
  apt_update || true
  apt-get install -y --no-install-recommends ca-certificates curl || true
fi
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
  if ! curl -fsSL "${UPSTREAM_APT_URI}/obuntu-archive-keyring.gpg" -o /etc/apt/keyrings/obuntu-archive-keyring.gpg; then
    echo "ERROR: No local Obuntu repo given and ${UPSTREAM_APT_URI} is unreachable; cannot fetch the signing key." >&2
    exit 1
  fi
fi
chmod 0644 /etc/apt/keyrings/obuntu-archive-keyring.gpg

# Bundled official-Ubuntu package pool from the ISO: used only for this install, removed at the end.
OFFLINE_SOURCES=/etc/apt/sources.list.d/obuntu-offline-install.sources
if [[ -n "${OFFLINE_POOL}" && -f "${OFFLINE_POOL}/dists/resolute/InRelease" ]]; then
  cat > "${OFFLINE_SOURCES}" <<EOF
Types: deb
URIs: file:${OFFLINE_POOL}
Suites: resolute
Components: main
Signed-By: /etc/apt/keyrings/obuntu-archive-keyring.gpg
EOF
  trap 'rm -f "${OFFLINE_SOURCES}"' EXIT
elif [[ "${ONLINE}" -eq 0 ]]; then
  echo "WARNING: offline and no bundled package pool found; only already-present packages can be installed." >&2
fi

cat > /etc/apt/sources.list.d/obuntu-upstream.sources <<EOF
Types: deb
URIs: ${UPSTREAM_APT_URI}
Suites: resolute
Components: main
Signed-By: /etc/apt/keyrings/obuntu-archive-keyring.gpg
EOF

command -v add-apt-repository >/dev/null 2>&1 && add-apt-repository -y -n universe || true
# Offline, the internet sources fail to refresh; that's expected, the local pools still index fine.
apt_update || echo "[obuntu] Some APT sources could not be refreshed (offline?); continuing with local sources."

# Firmware the netinstall ISO left out. An update may already have brought a package back whole.
incomplete_packages() {
  local pkg report
  while read -r pkg; do
    # Not "dpkg | grep -q": with pipefail, grep stopping at the first match makes dpkg, and so the test, fail.
    report="$(dpkg -V "${pkg}" 2>/dev/null)" || true
    if [[ "${report}" =~ missing[^$'\n']*/lib/firmware/ ]]; then echo "${pkg}"; fi
  done < "${REINSTALL_LIST}"
}
if [[ -s "${REINSTALL_LIST}" ]]; then
  for i in 1 2 3; do
    mapfile -t incomplete < <(incomplete_packages)
    [[ ${#incomplete[@]} -gt 0 ]] || break
    echo "[obuntu] Downloading the firmware this image left out: ${incomplete[*]}"
    # Upgrade first: Ubuntu may no longer offer the exact version on the ISO.
    apt-get install -y --no-install-recommends "${incomplete[@]}" || true
    apt-get install -y --reinstall --no-install-recommends "${incomplete[@]}" || { sleep 15; apt_update || true; }
  done
  mapfile -t incomplete < <(incomplete_packages)
  if [[ ${#incomplete[@]} -gt 0 ]]; then
    echo "ERROR: could not download firmware: ${incomplete[*]}. Check the internet connection and install again." >&2
    exit 1
  fi
  rm -f /var/lib/obuntu/reinstall-packages
fi

if [[ "${EDITION}" == server ]]; then
  echo "[obuntu 3/7] Installing command-line tools, security and Obuntu packages (no desktop)..."
else
  echo "[obuntu 3/7] Installing official Ubuntu 26.04 LTS desktop drivers, Hyprland, desktop tools & CE+ security + Obuntu APT packages..."
fi
CPU_VENDOR=""
if grep -qi GenuineIntel /proc/cpuinfo 2>/dev/null; then
  CPU_VENDOR=intel
elif grep -qi AuthenticAMD /proc/cpuinfo 2>/dev/null; then
  CPU_VENDOR=amd
fi
TIER=core
[[ "${EDITION}" == server ]] && TIER=server
mapfile -t PKGS < <(obuntu_package_list "$(dpkg --print-architecture)" "${CPU_VENDOR}" "${TIER}")
# Only when it was asked for: an SSH server nobody wanted is an open door.
if [[ "${EDITION}" == server ]] && ! dpkg-query -W -f='${Status}' openssh-server 2>/dev/null | grep -q "install ok installed"; then
  mapfile -t PKGS < <(printf '%s\n' "${PKGS[@]}" | grep -vx openssh-server)
fi

PENDING_FILE=/var/lib/obuntu/pending-packages
: > "${PENDING_FILE}"
if ! apt-get install -y --no-install-recommends "${PKGS[@]}"; then
  # Don't halt the whole OS install over a few packages: install what we can, queue the rest.
  echo "[obuntu] Bulk install failed; installing packages one by one and queuing any that are unavailable..."
  dpkg --configure -a || true
  apt-get install -y -f --no-install-recommends || true
  for pkg in "${PKGS[@]}"; do
    if ! apt-get install -y --no-install-recommends "${pkg}"; then
      echo "${pkg}" >> "${PENDING_FILE}"
    fi
  done
  if [[ -s "${PENDING_FILE}" ]]; then
    echo "[obuntu] Queued for when the internet is available: $(tr '\n' ' ' < "${PENDING_FILE}")"
  fi
fi

if [[ "${EDITION}" == server ]]; then
  apt-get autoremove --purge -y 2>/dev/null || true
  command -v netplan >/dev/null 2>&1 || { echo "ERROR: netplan is missing; this machine would start with no network." >&2; exit 1; }
fi

# The apps chosen in the guided installer (Bare/Standard, add-ons, default browser). Without
# choices (classic installer, manual installs) it's Bare + Zen, and the first login shows the
# "Set up your Obuntu" form to pick the rest. Offline, anything it can't fetch is queued for
# obuntu-finish-install. obuntu-webapp uses a Chromium-based browser when one is installed and
# otherwise opens web apps in the default browser.
APPS_INCOMPLETE=/var/lib/obuntu/apps-setup-incomplete
if [[ "${EDITION}" == server ]]; then
  rm -f "${APPS_INCOMPLETE}"
else
if [[ ! -f /etc/obuntu/setup-choices ]]; then
  printf 'SET=bare\nFILES=flea\nBROWSER=zen\nADDONS=\nASKED=default\n' > /etc/obuntu/setup-choices
fi
chmod 0644 /etc/obuntu/setup-choices
if [[ -x /usr/local/bin/obuntu-apps-setup ]]; then
  try_step "apps (obuntu-apps-setup)" /usr/local/bin/obuntu-apps-setup install-system
else
  # obuntu-core didn't install: keep the old default browser so the desktop is usable
  [[ "${ONLINE}" -eq 1 ]] && try_step "zen-browser install" /usr/local/bin/obuntu-zen install
  touch "${APPS_INCOMPLETE}"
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
  try_step "locale-gen $OBUNTU_LOCALE" locale-gen "$OBUNTU_LOCALE"
  try_step "update-locale $OBUNTU_LOCALE" update-locale LANG="$OBUNTU_LOCALE"
fi

echo "[obuntu 4/7] Auto-detecting & installing official Ubuntu GPU/hardware drivers (NVIDIA/AMD/Intel)..."
# Run ubuntu-drivers install on bare metal / VMs (skip inside Docker containers, and without a desktop:
# there a graphics driver is only wanted for computing, which is the owner's choice)
if [[ "${EDITION}" == desktop && "${ONLINE}" -eq 1 && ! -f /.dockerenv ]] && ! grep -qa container= /proc/1/environ 2>/dev/null; then
  try_step "ubuntu-drivers install" ubuntu-drivers install
fi

# Hand every interface to NetworkManager so Wi-Fi/VPN/Tailscale work out of the box,
# and Wi-Fi isn't slowed down by systemd-networkd / the installer's netplan file.
# Only once NetworkManager is actually installed: otherwise a degraded offline install would
# boot with networkd disabled and no network at all, and could never fetch its queued packages
# (obuntu-finish-install does the handover once it has installed NetworkManager).
if dpkg-query -W -f='${Status}' network-manager 2>/dev/null | grep -q "install ok installed"; then
  try_step "network-handover" /usr/local/lib/obuntu/sh/network-handover.sh
fi

echo "[obuntu 5/7] Finalising Obuntu package integration & applying adaptive hardware tuning..."
find /usr/local/bin /usr/local/lib/obuntu -name '__pycache__' -exec rm -rf {} + 2>/dev/null || true
if [[ "${EDITION}" == desktop ]]; then
fc-cache -f /usr/local/share/fonts 2>/dev/null || true
update-mime-database /usr/share/mime 2>/dev/null || true
update-desktop-database /usr/share/applications 2>/dev/null || true

# greetd: graphical Obuntu greeter (tuigreet fallback), logind seat + keyring PAM, tmpfiles
try_step "setup-greeter" /usr/local/lib/obuntu/sh/setup-greeter.sh

# Obuntu branding: our own boot splash + icon instead of the Ubuntu logo.
# /etc/os-release, lsb-release and the EFI/GRUB distributor stay genuine Ubuntu (Qualys/CE+ and Secure Boot).
try_step "apply-branding" /usr/local/lib/obuntu/sh/apply-branding.sh
fi

try_step "obuntu-hardware-tune apply" /usr/local/bin/obuntu-hardware-tune apply
try_step "obuntu-recovery setup-btrfs" /usr/local/bin/obuntu-recovery setup-btrfs
try_step "obuntu-privacy harden" /usr/local/bin/obuntu-privacy harden


echo "[obuntu 6/7] Enforcing Cyber Essentials Plus v3.3.1 baseline & instant upstream security updates..."
echo "enterprise" > /etc/obuntu/profile

cat > /etc/apt/apt.conf.d/20auto-upgrades <<'EOF'
APT::Periodic::Update-Package-Lists "1";
APT::Periodic::Download-Upgradeable-Packages "1";
APT::Periodic::AutocleanInterval "7";
APT::Periodic::Unattended-Upgrade "1";
EOF

rm -f /etc/sudoers.d/90-cloud-init-users /etc/sudoers.d/*nopasswd*

ufw default deny incoming >/dev/null 2>&1 || true
ufw default allow outgoing >/dev/null 2>&1 || true
# Remote sign-in was asked for in the installer: let it in. sshd and fail2ban stop password guessing; ufw's own
# "limit" would also stop deploy scripts and editors, which open more than 6 connections in 30 seconds.
if [[ "${EDITION}" == server && -x /usr/sbin/sshd ]]; then
  try_step "ufw allow ssh" ufw allow 22/tcp comment "SSH (remote sign-in)"
fi
try_step "ufw enable" ufw --force enable
sysctl --system >/dev/null 2>&1 || true

echo "[obuntu 7/7] Enabling workstation, low-memory ZRAM/OOMD & security services..."
# `systemctl enable` only writes symlinks, so it also works in the installer's
# chroot (curtin in-target), where systemd isn't running.
if command -v systemctl >/dev/null 2>&1; then
  mkdir -p /var/obuntu-tmp && chmod 1777 /var/obuntu-tmp        # /tmp lives here (tmp.mount.d/obuntu.conf)
  [[ -d /run/systemd/system ]] && { systemctl daemon-reload 2>/dev/null || true; }
  disable_units gdm3 gdm lightdm sddm systemd-networkd-wait-online \
    multipathd apport whoopsie motd-news.timer cloud-init cloud-config cloud-final
  # Obuntu has no networkd hooks to run.
  [[ "${EDITION}" == server ]] && disable_units networkd-dispatcher
  enable_units NetworkManager greetd ufw apparmor auditd fail2ban systemd-oomd \
    thermald bolt fstrim.timer obuntu-hardware-tune.service obuntu-cooling.service \
    obuntu-instant-update.timer obuntu-diagnostics.timer obuntu-monitor.timer obuntu-fail2ban-ssh.path
fi

# Never finish an install on stale packages: when online, bring every installed
# package (Ubuntu, Obuntu and third-party repos) to its latest version now, not
# at the first update timer. Offline installs do this in obuntu-finish-install.
mkdir -p /var/lib/obuntu
if [[ "${ONLINE}" -eq 1 ]]; then
  echo "[obuntu] Bringing everything up to date (latest versions of all installed packages)..."
  if apt_update && apt-get -y -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold \
       --no-install-recommends full-upgrade; then
    apt-get -y autoremove --purge || true
  else
    echo "full-upgrade: $?" >> "$INSTALL_WARNINGS"
    echo "  WARNING: full upgrade failed; obuntu-finish-install retries it at first boot." >&2
    touch /var/lib/obuntu/needs-full-upgrade
  fi
  command -v flatpak >/dev/null 2>&1 && { flatpak update -y --noninteractive || true; }
else
  touch /var/lib/obuntu/needs-full-upgrade
fi

# Offline installs: finish the internet-only bits (queued packages, chosen browser/apps, GPU drivers) on the
# first boot that has a network connection, then switch this off.
if [[ "${ONLINE}" -eq 0 || -s "${PENDING_FILE}" || -f "${APPS_INCOMPLETE}" || -f /var/lib/obuntu/needs-full-upgrade ]]; then
  cat > /usr/local/sbin/obuntu-finish-install <<'EOF'
#!/usr/bin/env bash
# Completes an Obuntu install that was done without internet. Retries every boot until it succeeds.
set -uo pipefail
export DEBIAN_FRONTEND=noninteractive
PENDING_FILE="${OBUNTU_PENDING_FILE:-/var/lib/obuntu/pending-packages}"
NEEDS_UPGRADE="${OBUNTU_NEEDS_FULL_UPGRADE:-/var/lib/obuntu/needs-full-upgrade}"
APPS_SETUP="${OBUNTU_APPS_SETUP:-/usr/local/bin/obuntu-apps-setup}"
apt_update() {
  local i
  for i in 1 2 3; do
    if apt-get -o Acquire::Retries=3 update "$@"; then return 0; fi
    sleep 10
  done
  return 1
}
ok=1
apt_update || ok=0
if [[ -s "${PENDING_FILE}" ]]; then
  mapfile -t pkgs < <(awk 'NF && !seen[$0]++' "${PENDING_FILE}")
  if [[ ${#pkgs[@]} -gt 0 ]]; then
    apt-get install -y --no-install-recommends "${pkgs[@]}" && : > "${PENDING_FILE}" || ok=0
  fi
fi
# The chosen browser and add-ons (idempotent: only what's missing is installed)
if [[ -x "${APPS_SETUP}" ]] && ! grep -qx server /etc/obuntu/edition 2>/dev/null; then
  "${APPS_SETUP}" install-system || ok=0
fi
if command -v ubuntu-drivers >/dev/null 2>&1 && ! grep -qx server /etc/obuntu/edition 2>/dev/null; then
  ubuntu-drivers install || ok=0
fi
# Offline install: everything on the media may be months old, so upgrade it all
if [[ "${ok}" -eq 1 && -f "${NEEDS_UPGRADE}" ]]; then
  if apt-get -y -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold \
       --no-install-recommends full-upgrade; then
    rm -f "${NEEDS_UPGRADE}"
    command -v flatpak >/dev/null 2>&1 && { flatpak update -y --noninteractive || true; }
  else
    ok=0
  fi
fi
# npm CLIs, Claude Code, GitHub-release apps (OpenWhispr), snaps
systemctl start --no-block obuntu-instant-update.service 2>/dev/null || true
# NetworkManager may have only just arrived: hand interfaces over (takes effect next boot).
if [[ ! -f /etc/netplan/01-network-manager-all.yaml ]] && \
   dpkg-query -W -f='${Status}' network-manager 2>/dev/null | grep -q "install ok installed"; then
  /usr/local/lib/obuntu/sh/network-handover.sh || true
fi
if [[ "${ok}" -eq 1 ]]; then
  systemctl disable obuntu-finish-install.service 2>/dev/null || true
  rm -f /etc/systemd/system/multi-user.target.wants/obuntu-finish-install.service
fi
exit 0
EOF
  chmod 0755 /usr/local/sbin/obuntu-finish-install
  cat > /etc/systemd/system/obuntu-finish-install.service <<'EOF'
[Unit]
Description=Finish Obuntu install once online (queued packages, chosen browser and apps, GPU drivers)
Wants=network-online.target
After=network-online.target
ConditionPathExists=/usr/local/sbin/obuntu-finish-install

[Service]
Type=oneshot
ExecStartPre=/bin/sh -c 'for i in $(seq 1 30); do getent hosts archive.ubuntu.com >/dev/null 2>&1 && exit 0; sleep 10; done; exit 1'
ExecStart=/usr/local/sbin/obuntu-finish-install
TimeoutStartSec=45min

[Install]
WantedBy=multi-user.target
EOF
  mkdir -p /etc/systemd/system/multi-user.target.wants
  ln -sf /etc/systemd/system/obuntu-finish-install.service \
    /etc/systemd/system/multi-user.target.wants/obuntu-finish-install.service
fi

# Drop the install-time bundled pool so APT doesn't look for it after the media is gone.
if [[ -f "${OFFLINE_SOURCES}" ]]; then
  rm -f "${OFFLINE_SOURCES}"
  rm -f /var/lib/apt/lists/*obuntu-install_offline* 2>/dev/null || true
fi

# Rebuild the boot menu last. Ubuntu's kernel hook does this after an update, but it skips itself in a container, and
# the installer's chroot has its own process list, which systemd-detect-virt takes for one. A kernel update together
# with a GRUB update then leaves a menu whose first entry has no initrd, and the computer can't start.
refresh_boot_menu() {
  local boot="${OBUNTU_BOOT_DIR:-/boot}" img ver
  [[ -f "${boot}/grub/grub.cfg" ]] && command -v update-grub >/dev/null 2>&1 || return 0
  for img in "${boot}"/vmlinuz-*; do
    ver="${img##*/vmlinuz-}"
    [[ -e "${img}" && ! -s "${boot}/initrd.img-${ver}" ]] && { update-initramfs -c -k "${ver}" || true; }
  done
  update-grub || true
  for img in "${boot}"/vmlinuz-*; do
    ver="${img##*/vmlinuz-}"
    [[ -e "${img}" ]] || continue
    grep -qE "^[[:space:]]*initrd[[:space:]].*/initrd\.img-${ver//./\\.}([[:space:]]|$)" "${boot}/grub/grub.cfg" && continue
    echo "boot menu: no initrd for ${ver}" >> "$INSTALL_WARNINGS"
    echo "  WARNING: the boot menu has no initrd for kernel ${ver}." >&2
  done
}
refresh_boot_menu

grep -q '^ID=ubuntu' /etc/os-release
[[ "${EDITION}" == server ]] && echo "[obuntu] No-desktop edition: sign in at the console$([[ -x /usr/sbin/sshd ]] && echo " or over SSH"), then run obuntu-diag."
echo "[obuntu] Complete! Official Ubuntu 26.04.1 LTS preserved — zero GNOME/XFCE, managed cleanly via signed obuntu-* APT packages."
