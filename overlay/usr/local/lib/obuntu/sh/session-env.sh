#!/usr/bin/env bash
# Shared GPU/renderer environment for Obuntu Hyprland sessions.
# Sourced by obuntu-session (desktop) and obuntu-greeter (login screen) so both
# pick the same DRM device order on hybrid Intel/AMD + NVIDIA laptops.

# Smart GPU Topology Detection for Aquamarine / Hyprland 0.53+
# (system/gpu_detect.py / `obuntu-gpu status` report the same picture; keep the two in step.)
IGPU_CARDS=()
IGPU_VENDORS=()
DGPU_CARDS=()
DGPU_DRIVERS=()
_va_dir=/usr/lib/$(uname -m)-linux-gnu/dri
_va_have() { [[ -e "${_va_dir}/$1_drv_video.so" ]]; }
# libva driver for an Intel/AMD GPU: iHD (intel-media-va-driver) for Broadwell and newer,
# i965 only when iHD isn't installed; radeonsi (Mesa) for AMD.
_va_for() {
  if [[ "$1" == 0x1002 ]]; then _va_have radeonsi && echo radeonsi
  elif _va_have iHD; then echo iHD
  elif _va_have i965; then echo i965
  fi
  return 0
}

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
      DGPU_DRIVERS+=("$(basename "$(readlink -f "${sysdev}/driver" 2>/dev/null)" 2>/dev/null)")
      ;;
  esac
done

if [[ ${#IGPU_CARDS[@]} -gt 0 && ${#DGPU_CARDS[@]} -gt 0 ]]; then
  # HYBRID LAPTOP (e.g., Dell Precision 7680: Intel Raptor Lake iGPU + NVIDIA RTX 2000 Ada, or AMD+NVIDIA)
  # Put iGPU FIRST so Hyprland renders silently at ~2W while NVIDIA sleeps in RTD3 D3cold!
  # Video decode/encode also stays on the iGPU (LIBVA_DRIVER_NAME below); NVIDIA-only
  # variables (__GLX_VENDOR_LIBRARY_NAME, GBM_BACKEND) must NOT be set here or every
  # app would wake the dGPU. Use obuntu-gpu-run to put one app on the NVIDIA GPU.
  ordered=("${IGPU_CARDS[@]}" "${DGPU_CARDS[@]}")
  export AQ_DRM_DEVICES="$(IFS=:; echo "${ordered[*]}")"
  _va="$(_va_for "${IGPU_VENDORS[0]}")"
  if [[ -n "$_va" ]]; then export LIBVA_DRIVER_NAME="$_va"; fi
elif [[ ${#IGPU_CARDS[@]} -gt 0 ]]; then
  _va="$(_va_for "${IGPU_VENDORS[0]}")"
  if [[ -n "$_va" ]]; then export LIBVA_DRIVER_NAME="$_va"; fi
elif [[ ${#DGPU_CARDS[@]} -gt 0 && "${DGPU_DRIVERS[0]:-}" == nvidia ]]; then
  # NVIDIA-ONLY DESKTOP (e.g., RTX 4060 desktop) on the proprietary/open NVIDIA driver
  # (nouveau needs none of this). VA-API goes through nvidia-vaapi-driver when installed.
  if _va_have nvidia; then
    export LIBVA_DRIVER_NAME="nvidia"
    export MOZ_DISABLE_RDD_SANDBOX="1"   # nvidia-vaapi-driver in Zen/Firefox's decoder process
  fi
  export __GLX_VENDOR_LIBRARY_NAME="nvidia"
  export GBM_BACKEND="nvidia-drm"
  export NVD_BACKEND="direct"
  export WLR_NO_HARDWARE_CURSORS="1"
fi
unset -f _va_have _va_for; unset _va _va_dir 2>/dev/null || true

# VM / software rendering fallback (QEMU/KVM/VirtualBox/VMware)
if systemd-detect-virt --quiet 2>/dev/null; then
  export WLR_NO_HARDWARE_CURSORS="1"
  if [[ ! -e /dev/dri/renderD128 ]]; then
    export WLR_RENDERER_ALLOW_SOFTWARE="1"
  fi
fi
