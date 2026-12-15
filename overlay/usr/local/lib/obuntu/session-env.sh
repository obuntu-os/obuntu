#!/usr/bin/env bash
# Shared GPU/renderer environment for Obuntu Hyprland sessions.
# Sourced by obuntu-session (desktop) and obuntu-greeter (login screen) so both
# pick the same DRM device order on hybrid Intel/AMD + NVIDIA laptops.

# Smart GPU Topology Detection for Aquamarine / Hyprland 0.53+
IGPU_CARDS=()
IGPU_VENDORS=()
DGPU_CARDS=()

for card in /dev/dri/card[0-9]*; do
  [[ -e "$card" ]] || continue
  sysdev="/sys/class/drm/$(basename "$card")/device"
  [[ -f "${sysdev}/vendor" ]] || continue
  vendor="$(cat "${sysdev}/vendor" 2>/dev/null || true)"
  case "$vendor" in
    0x8086|0x1002)
      IGPU_CARDS+=("$card")
      IGPU_VENDORS+=("$vendor")
      ;;
    0x10de)
      DGPU_CARDS+=("$card")
      ;;
  esac
done

if [[ ${#IGPU_CARDS[@]} -gt 0 && ${#DGPU_CARDS[@]} -gt 0 ]]; then
  # HYBRID LAPTOP (e.g., Dell Precision 7680: Intel Raptor Lake iGPU + NVIDIA RTX 2000 Ada, or AMD+NVIDIA)
  # Put iGPU FIRST so Hyprland renders silently at ~2W while NVIDIA sleeps in RTD3 D3cold!
  ordered=("${IGPU_CARDS[@]}" "${DGPU_CARDS[@]}")
  export AQ_DRM_DEVICES="$(IFS=:; echo "${ordered[*]}")"
  if [[ "${IGPU_VENDORS[0]}" == "0x1002" ]]; then
    export LIBVA_DRIVER_NAME="radeonsi"
  else
    export LIBVA_DRIVER_NAME="iHD"
  fi
elif [[ ${#IGPU_CARDS[@]} -gt 0 ]]; then
  if [[ "${IGPU_VENDORS[0]}" == "0x1002" ]]; then
    export LIBVA_DRIVER_NAME="radeonsi"
  else
    export LIBVA_DRIVER_NAME="iHD"
  fi
elif [[ ${#DGPU_CARDS[@]} -gt 0 ]]; then
  # NVIDIA-ONLY DESKTOP (e.g., RTX 4060 desktop)
  export LIBVA_DRIVER_NAME="nvidia"
  export __GLX_VENDOR_LIBRARY_NAME="nvidia"
  export GBM_BACKEND="nvidia-drm"
  export NVD_BACKEND="direct"
  export WLR_NO_HARDWARE_CURSORS="1"
fi

# VM / software rendering fallback (QEMU/KVM/VirtualBox/VMware)
if systemd-detect-virt --quiet 2>/dev/null; then
  export WLR_NO_HARDWARE_CURSORS="1"
  if [[ ! -e /dev/dri/renderD128 ]]; then
    export WLR_RENDERER_ALLOW_SOFTWARE="1"
  fi
fi
