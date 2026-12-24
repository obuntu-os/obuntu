#!/usr/bin/env bash
# Obuntu in-place repair for an already-installed machine (no fresh ISO needed).
#
#   Fixes the login screen fighting getty for tty1 (stray ^[[ in the username field),
#   finishes an install that stopped part-way (interrupted dpkg, missing packages,
#   missing Obuntu overlay files, services not enabled) and resets greetd/PAM config.
#
# Run it from a text console (Ctrl+Alt+F2), not from the broken login on tty1:
#   curl -fsSL https://raw.githubusercontent.com/obuntu-os/obuntu/master/scripts/obuntu-repair.sh | sudo bash
# or from a USB stick / copied repo:
#   sudo bash obuntu-repair.sh
#
# Options:
#   --check        Only report what is wrong, change nothing
#   --graphical    Use the graphical Quickshell greeter (if installed) instead of tuigreet
#   --tui          Force the text greeter (tuigreet)
#   --no-restart   Do not restart the login screen at the end
#   --offline      Skip every network step (only local fixes)
# Environment: OBUNTU_REF=<branch|tag> (default master) for overlay files fetched from GitHub.
set -uo pipefail

REPO="obuntu-os/obuntu"
REF="${OBUNTU_REF:-master}"
LOG=/var/log/obuntu/repair.log
CHECK_ONLY=0; GREETER=auto; RESTART=ask; OFFLINE=0
for a in "$@"; do
  case "$a" in
    --check) CHECK_ONLY=1 ;;
    --graphical) GREETER=graphical ;;
    --tui) GREETER=tui ;;
    --no-restart) RESTART=no ;;
    --offline) OFFLINE=1 ;;
    -h|--help) sed -n '2,20p' "$0" 2>/dev/null || true; exit 0 ;;
    *) echo "Unknown option: $a" >&2; exit 2 ;;
  esac
done

if [[ "$(id -u)" -ne 0 ]]; then
  echo "Run as root: sudo bash $0 $*" >&2
  exit 1
fi
mkdir -p /var/log/obuntu
exec > >(tee -a "$LOG") 2>&1
echo "=== obuntu-repair $(date -Is) ref=${REF} ==="

if [[ -t 1 ]]; then B=$'\e[1m'; G=$'\e[32m'; Y=$'\e[33m'; R=$'\e[31m'; N=$'\e[0m'; else B=; G=; Y=; R=; N=; fi
PROBLEMS=()
ok()   { echo "  ${G}✓${N} $*"; }
warn() { echo "  ${Y}!${N} $*"; PROBLEMS+=("$*"); }
bad()  { echo "  ${R}✗${N} $*"; PROBLEMS+=("$*"); }
step() { echo; echo "${B}[$1]${N} $2"; }
do_or_say() { if [[ $CHECK_ONLY -eq 1 ]]; then echo "    would: $*"; else "$@"; fi; }
ask() {  # ask "question" default(y/n) -> 0 for yes. Works under curl|bash via /dev/tty.
  local q="$1" d="${2:-y}" r=""
  if [[ -r /dev/tty ]] && { : < /dev/tty; } 2>/dev/null; then
    read -r -p "$q [$( [[ $d == y ]] && echo Y/n || echo y/N )] " r < /dev/tty || r=""
  fi
  r="${r:-$d}"; [[ "$r" =~ ^[Yy] ]]
}

if ! grep -q '^ID=ubuntu' /etc/os-release 2>/dev/null; then
  echo "This does not look like an Ubuntu-based Obuntu install; stopping." >&2
  exit 1
fi

# ---------------------------------------------------------------------------
step 1 "Login screen: stop getty and greetd fighting over tty1"
DROPIN=/etc/systemd/system/greetd.service.d/10-obuntu-vt1.conf
if [[ -f $DROPIN ]] && grep -q 'Conflicts=getty@tty1.service' "$DROPIN"; then
  ok "greetd already owns tty1"
else
  bad "getty@tty1 and greetd both run on tty1 (causes ^[[ / lost keystrokes)"
  if [[ $CHECK_ONLY -eq 0 ]]; then
    mkdir -p "$(dirname "$DROPIN")"
    cat > "$DROPIN" <<'EOF'
# Obuntu runs greetd on VT 1; Ubuntu's greetd.service only conflicts with getty@tty7.
# Without this, getty also starts on tty1 and both read the keyboard at once.
[Unit]
Conflicts=getty@tty1.service
After=getty@tty1.service
EOF
    systemctl daemon-reload
    ok "installed $DROPIN"
  fi
fi

# Fresh installs run unattended-upgrades on first boot and hold the dpkg lock for minutes.
APT_WAIT=(-o DPkg::Lock::Timeout=1200)
wait_for_dpkg() {
  local waited=0
  while pgrep -f '(/unattended-upgrade|/usr/bin/apt|apt-get|/usr/bin/dpkg)( |$)' >/dev/null 2>&1; do
    [[ $waited -eq 0 ]] && echo "    waiting for automatic updates to finish (this can take a few minutes)..."
    sleep 5; waited=$((waited + 5))
    (( waited % 60 == 0 )) && echo "    still waiting (${waited}s)..."
    if [[ $waited -ge 1200 ]]; then warn "package manager still busy after 20 minutes"; return 1; fi
  done
  return 0
}

# ---------------------------------------------------------------------------
step 2 "Package manager state"
if [[ -n "$(dpkg --audit 2>/dev/null)" ]] || ls /var/lib/dpkg/updates/* >/dev/null 2>&1; then
  bad "an earlier install was interrupted (dpkg left half-configured packages)"
  if [[ $CHECK_ONLY -eq 0 ]]; then
    wait_for_dpkg
    DEBIAN_FRONTEND=noninteractive dpkg --configure -a && ok "dpkg --configure -a finished" || warn "dpkg --configure -a reported errors (see $LOG)"
  fi
else
  ok "dpkg is consistent"
fi

# ---------------------------------------------------------------------------
step 3 "Network"
ONLINE=0
if [[ $OFFLINE -eq 0 ]]; then
  if curl -fsS --max-time 8 -o /dev/null https://raw.githubusercontent.com 2>/dev/null || \
     curl -fsS --max-time 8 -o /dev/null http://archive.ubuntu.com/ubuntu/ 2>/dev/null; then
    ONLINE=1; ok "internet reachable"
  else
    warn "no internet"
    if command -v nmtui >/dev/null 2>&1 && [[ $CHECK_ONLY -eq 0 ]] && ask "Open nmtui to connect to Wi-Fi/Ethernet now?" y; then
      systemctl start NetworkManager 2>/dev/null || true
      nmtui < /dev/tty > /dev/tty 2>&1 || true
      curl -fsS --max-time 8 -o /dev/null http://archive.ubuntu.com/ubuntu/ 2>/dev/null && { ONLINE=1; ok "internet reachable"; }
    fi
    [[ $ONLINE -eq 0 ]] && echo "    Continuing with local-only fixes."
  fi
fi

# ---------------------------------------------------------------------------
step 4 "Desktop packages"
# Ubuntu-archive packages the Obuntu installer pulls in (install-obuntu-overlay.sh step 3)
UBUNTU_PKGS=(
  linux-firmware ubuntu-drivers-common mesa-vulkan-drivers libva-drm2 va-driver-all bolt tpm2-tools
  network-manager wpasupplicant pipewire pipewire-pulse wireplumber libspa-0.2-bluetooth bluez
  hyprland hyprlock hypridle hyprpaper hyprpicker hyprpolkitagent wlsunset pulseaudio-utils x11-xserver-utils
  xdg-desktop-portal xdg-desktop-portal-hyprland xdg-desktop-portal-gtk xdg-user-dirs xwayland
  greetd tuigreet qt6-wayland qt6-svg-plugins adwaita-icon-theme-legacy waybar mako-notifier fuzzel foot ghostty neovim
  bash-completion starship tmux zoxide fzf ripgrep fd-find bat eza btop fastfetch direnv jq
  grim slurp wl-clipboard cliphist wtype wlrctl tesseract-ocr tesseract-ocr-eng python3-pyzbar qrencode
  at-spi2-core gir1.2-atspi-2.0 python3-gi python3-pil python3-rapidfuzz libsecret-tools python3-tomli-w
  expect gvfs-backends gvfs-fuse sshfs poppler-utils imv zathura mpv librsvg2-bin librsvg2-common
  fontconfig fonts-inter fonts-jetbrains-mono fonts-firacode fonts-noto-core fonts-noto-color-emoji fonts-font-awesome
  ufw apparmor apparmor-utils auditd fail2ban nftables libpam-pwquality btrfs-progs snapper
  unattended-upgrades apt-listchanges update-notifier-common fwupd
  power-profiles-daemon brightnessctl playerctl upower pciutils usbutils systemd-zram-generator systemd-oomd
  libnotify-bin xdg-utils polkitd dbus-user-session libglib2.0-bin
  gnome-keyring libpam-gnome-keyring bubblewrap libfuse2t64 squashfs-tools
  git python3 python3-yaml python3-venv curl ca-certificates gnupg cpio desktop-file-utils plymouth plymouth-theme-spinner
)
OBUNTU_PKGS=(obuntu-core obuntu-desktop obuntu-security obuntu-ai obuntu-workstation quickshell waypilot-core obuntu-doctor obuntu-flea)
installed() { dpkg-query -W -f='${Status}' "$1" 2>/dev/null | grep -q 'install ok installed'; }

MISSING=(); for p in "${UBUNTU_PKGS[@]}"; do installed "$p" || MISSING+=("$p"); done
MISSING_OB=(); for p in "${OBUNTU_PKGS[@]}"; do installed "$p" || MISSING_OB+=("$p"); done
[[ ${#MISSING[@]} -eq 0 ]] && ok "all Ubuntu desktop packages installed" || bad "${#MISSING[@]} Ubuntu packages missing: ${MISSING[*]:0:12}$([[ ${#MISSING[@]} -gt 12 ]] && echo ' …')"
[[ ${#MISSING_OB[@]} -eq 0 ]] && ok "all Obuntu packages installed" || warn "Obuntu packages not installed: ${MISSING_OB[*]}"

if [[ $CHECK_ONLY -eq 0 && $ONLINE -eq 1 ]]; then
  export DEBIAN_FRONTEND=noninteractive
  if [[ ! -s /etc/ssl/certs/ca-certificates.crt ]]; then
    bad "no CA certificates: apt cannot verify https://obuntu.dev"
    apt-get update >/dev/null 2>&1 || true
    apt-get "${APT_WAIT[@]}" install -y --no-install-recommends ca-certificates && ok "installed ca-certificates"
  fi
  wait_for_dpkg
  apt-get "${APT_WAIT[@]}" update || warn "apt-get update had errors (an unreachable extra repo is OK; continuing)"
  apt-get "${APT_WAIT[@]}" -f install -y || warn "apt-get -f install failed"
  if [[ ${#MISSING[@]} -gt 0 ]]; then
    # Install whatever the archive offers; one unavailable name must not block the rest
    AVAIL=(); for p in "${MISSING[@]}"; do
      cand="$(apt-cache policy "$p" 2>/dev/null | awk '/Candidate:/ {print $2}')"
      [[ -n "$cand" && "$cand" != "(none)" ]] && AVAIL+=("$p") || warn "not available from your APT sources: $p"
    done
    [[ ${#AVAIL[@]} -gt 0 ]] && { apt-get "${APT_WAIT[@]}" install -y --no-install-recommends "${AVAIL[@]}" && ok "installed ${#AVAIL[@]} packages" || warn "some packages failed to install"; }
  fi
  # Already-installed Obuntu packages: pull the latest fixes from the Obuntu repo
  UPG=(); for p in "${OBUNTU_PKGS[@]}"; do installed "$p" && UPG+=("$p"); done
  [[ ${#UPG[@]} -gt 0 ]] && { apt-get "${APT_WAIT[@]}" install -y --only-upgrade "${UPG[@]}" && ok "Obuntu packages up to date" || warn "could not upgrade Obuntu packages"; }
  if [[ ${#MISSING_OB[@]} -gt 0 ]]; then
    cand="$(apt-cache policy obuntu-workstation 2>/dev/null | awk '/Candidate:/ {print $2}')"
    if [[ -n "$cand" && "$cand" != "(none)" ]]; then
      apt-get "${APT_WAIT[@]}" install -y obuntu-workstation && ok "installed obuntu-workstation" || warn "obuntu-workstation failed to install"
    else
      warn "Obuntu APT repo not reachable; will restore overlay files from GitHub instead"
    fi
  fi
elif [[ $CHECK_ONLY -eq 0 && ( ${#MISSING[@]} -gt 0 || ${#MISSING_OB[@]} -gt 0 ) ]]; then
  warn "offline: connect to the internet and run this again to install missing packages"
fi

# ---------------------------------------------------------------------------
step 5 "Obuntu system files"
NEED_OVERLAY=0
for f in /usr/local/bin/obuntu-session /usr/local/lib/obuntu/sh/init-user.sh /usr/share/obuntu/hypr/hyprland.conf \
         /usr/share/obuntu/greetd/config.toml /usr/share/wayland-sessions/obuntu.desktop; do
  [[ -e $f ]] || { bad "missing $f"; NEED_OVERLAY=1; }
done
if [[ "$GREETER" != tui && ! -x /usr/local/bin/obuntu-greeter ]]; then
  warn "graphical greeter not installed yet; fetching newer overlay files"; NEED_OVERLAY=1
fi
[[ $NEED_OVERLAY -eq 0 ]] && ok "core Obuntu files present"

if [[ $NEED_OVERLAY -eq 1 && $CHECK_ONLY -eq 0 ]]; then
  SRC=""
  HERE="$(cd "$(dirname "${BASH_SOURCE[0]:-$0}")" 2>/dev/null && pwd || true)"
  if [[ -n "$HERE" && -d "$HERE/../overlay/usr/local/bin" ]]; then
    SRC="$HERE/../overlay"; ok "using overlay next to this script: $SRC"
  elif [[ $ONLINE -eq 1 ]]; then
    TMP="$(mktemp -d)"
    if curl -fsSL "https://codeload.github.com/${REPO}/tar.gz/${REF}" | tar -xz -C "$TMP" --strip-components=1 \
         --wildcards '*/overlay/*' 2>/dev/null; then
      SRC="$TMP/overlay"; ok "downloaded overlay (${REF}) from GitHub"
    else
      bad "could not download overlay from GitHub"
    fi
  else
    bad "offline and no overlay/ folder next to this script: copy the repo to a USB stick and run scripts/obuntu-repair.sh from it"
  fi
  if [[ -n "$SRC" ]]; then
    # Only Obuntu-owned paths; never touch os-release or other Ubuntu base files
    cp -a --no-preserve=ownership "$SRC/." / && ok "restored Obuntu overlay files"
    chmod 0755 /usr/local/bin/obuntu-* /usr/local/lib/obuntu/sh/*.sh 2>/dev/null || true
    systemd-tmpfiles --create /usr/lib/tmpfiles.d/obuntu-greeter.conf 2>/dev/null || true
    systemctl daemon-reload
    [[ -x /usr/local/lib/obuntu/sh/apply-branding.sh ]] && /usr/local/lib/obuntu/sh/apply-branding.sh >/dev/null 2>&1 || true
  fi
fi

# ---------------------------------------------------------------------------
step 6 "greetd login configuration"
if ! installed greetd; then
  bad "greetd is not installed; the machine will boot to a text login until it is"
else
  use_graphical=0
  if [[ "$GREETER" == graphical || "$GREETER" == auto ]] && [[ -x /usr/local/bin/obuntu-greeter ]] \
     && command -v quickshell >/dev/null && command -v Hyprland >/dev/null; then
    use_graphical=1
  fi
  [[ "$GREETER" == tui ]] && use_graphical=0
  if [[ $use_graphical -eq 1 ]]; then
    CMD='/usr/local/bin/obuntu-greeter'
  else
    command -v tuigreet >/dev/null || bad "tuigreet missing (needs internet to install)"
    CMD="tuigreet --time --remember --remember-user-session --asterisks --greeting 'Obuntu 26.04 LTS' --cmd /usr/local/bin/obuntu-session"
  fi
  CUR="$(grep -E '^\s*command\s*=' /etc/greetd/config.toml 2>/dev/null | head -1)"
  if [[ "$CUR" == *"$CMD"* ]] && grep -q '^vt = 1' /etc/greetd/config.toml; then
    ok "greetd uses: ${CMD%% *}"
  elif [[ $CHECK_ONLY -eq 1 ]]; then
    warn "greetd config would be reset to: ${CMD%% *}"
  else
    mkdir -p /etc/greetd
    [[ -f /etc/greetd/config.toml && ! -f /etc/greetd/config.toml.ubuntu-orig ]] && cp -a /etc/greetd/config.toml /etc/greetd/config.toml.ubuntu-orig
    [[ -f /etc/greetd/config.toml ]] && cp -a /etc/greetd/config.toml "/etc/greetd/config.toml.bak-$(date +%s)"
    cat > /etc/greetd/config.toml <<EOF
[terminal]
vt = 1

[default_session]
command = "${CMD}"
user = "_greetd"
EOF
    ok "greetd now uses: ${CMD%% *}"
  fi
  if [[ -f /etc/pam.d/greetd ]]; then
    if ! grep -q "pam_systemd.so" /etc/pam.d/greetd && ! grep -q "@include common-session\|@include login" /etc/pam.d/greetd; then
      do_or_say sh -c "printf '\nsession    optional     pam_systemd.so\n' >> /etc/pam.d/greetd"; warn "added pam_systemd to greetd PAM"
    fi
    if ! grep -q "pam_gnome_keyring.so" /etc/pam.d/greetd; then
      do_or_say sh -c "printf '\n-auth      optional     pam_gnome_keyring.so\n-session   optional     pam_gnome_keyring.so auto_start\n' >> /etc/pam.d/greetd"
    fi
  fi
  if id _greetd >/dev/null 2>&1; then
    for grp in video render input; do
      getent group "$grp" >/dev/null && ! id -nG _greetd | grep -qw "$grp" && do_or_say usermod -aG "$grp" _greetd
    done
  fi
fi

# ---------------------------------------------------------------------------
step 7 "Services"
for u in gdm3 gdm lightdm sddm; do
  systemctl is-enabled "$u" >/dev/null 2>&1 && { warn "$u is enabled and competes with greetd"; do_or_say systemctl disable "$u"; }
done
for u in greetd NetworkManager; do
  if systemctl is-enabled "$u" >/dev/null 2>&1; then ok "$u enabled"; else bad "$u not enabled"; do_or_say systemctl enable "$u"; fi
done
# Slow Wi-Fi after boot: two network managers fighting over the same interfaces
if systemctl is-enabled NetworkManager >/dev/null 2>&1; then
  for u in systemd-networkd.service systemd-networkd-wait-online.service iwd.service; do
    if systemctl is-enabled "$u" >/dev/null 2>&1; then
      warn "$u is enabled alongside NetworkManager (slow or missing Wi-Fi)"; do_or_say systemctl disable "$u"
    fi
  done
  if grep -rqs 'renderer: *networkd' /etc/netplan/; then
    warn "a netplan file still hands interfaces to systemd-networkd: $(grep -rls 'renderer: *networkd' /etc/netplan/ | tr '\n' ' ')"
    # Full hand-over to NetworkManager (netplan, cloud-init, networkd, wait-online) via the shipped helper
    HANDOVER=/usr/local/lib/obuntu/sh/network-handover.sh
    if [[ ! -x $HANDOVER && $ONLINE -eq 1 && $CHECK_ONLY -eq 0 ]]; then
      # sh/ is the current layout; older refs kept the helper directly in lib/obuntu
      for r in "$REF" master; do
        for p in sh/network-handover.sh network-handover.sh; do
          if curl -fsSL --max-time 15 "https://raw.githubusercontent.com/${REPO}/${r}/overlay/usr/local/lib/obuntu/${p}" -o /tmp/obuntu-network-handover.sh 2>/dev/null; then
            HANDOVER=/tmp/obuntu-network-handover.sh; chmod +x "$HANDOVER"; break 2
          fi
        done
      done
    fi
    if [[ -x $HANDOVER ]]; then
      do_or_say "$HANDOVER" --apply && ok "network handed over to NetworkManager"
    else
      warn "network-handover helper not available yet; re-run this script after updating"
    fi
  fi
fi
if command -v systemd-analyze >/dev/null 2>&1; then
  echo "    slowest boot steps:"; systemd-analyze blame 2>/dev/null | head -5 | sed 's/^/      /'
fi
FAILED="$(systemctl --failed --no-legend --plain 2>/dev/null | awk '{print $1}' | tr '\n' ' ')"
[[ -n "$FAILED" ]] && warn "failed units: $FAILED(see: systemctl status <unit>)" || ok "no failed units"
for c in Hyprland quickshell tuigreet greetd; do command -v "$c" >/dev/null && ok "$c available" || warn "$c not found"; done

# ---------------------------------------------------------------------------
echo
if [[ ${#PROBLEMS[@]} -eq 0 ]]; then
  echo "${G}${B}Everything looks healthy.${N}"
else
  echo "${B}Found ${#PROBLEMS[@]} issue(s)$([[ $CHECK_ONLY -eq 0 ]] && echo ', fixed what could be fixed here'):${N}"
  printf '  - %s\n' "${PROBLEMS[@]}"
fi
echo "Full log: $LOG"

if [[ $CHECK_ONLY -eq 0 && $RESTART != no ]] && systemctl is-enabled greetd >/dev/null 2>&1; then
  if [[ "$(tty 2>/dev/null)" == /dev/tty1 ]]; then
    echo "Reboot (sudo reboot) to start the fixed login screen."
  elif ask "Restart the login screen on tty1 now?" y; then
    systemctl restart greetd && echo "Done: press Ctrl+Alt+F1 to log in."
  fi
fi
