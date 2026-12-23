#!/bin/sh
# Runs the Obuntu guided installer from subiquity's early-commands.
#
# subiquity owns tty1, so the installer gets its own virtual console (VT8).
# On default ISO boot with a DRM/KMS GPU (/dev/dri/card*), launches Obuntu's
# native Wayland graphical setup wizard (`obuntu-setup-gui --install`) inside
# `cage` directly on VT8. If graphics cannot start, or `obuntu.installer=tui`
# is passed, transparently falls back to the TUI installer (`obuntu-installer`)
# on VT8. `obuntu.installer=classic` skips straight to Ubuntu's classic installer.
#
# Never fails: if anything here goes wrong, the autoinstall is untouched and
# Ubuntu's classic interactive installer runs instead.

INSTALLER_DIR="$(dirname "$(readlink -f "$0")")"
VT="${OBUNTU_INSTALLER_VT:-8}"
CMDLINE_FILE="${OBUNTU_CMDLINE_FILE:-/proc/cmdline}"
DRI_DIR="${OBUNTU_DRI_DIR:-/dev/dri}"
TTY_DEV="${OBUNTU_TTY_DEV:-/dev/tty${VT}}"
# Not under /run: the live system mounts it noexec, so nothing copied there could start (the wizard and
# gum were skipped, and people got the bare text prompts). The live root is a RAM overlay and allows it.
RUN_DIR="${OBUNTU_RUN_DIR:-/var/lib/obuntu-installer}"
ISO_ROOT="${OBUNTU_ISO_ROOT:-}"

if [ -z "${ISO_ROOT}" ]; then
  if [ -d /cdrom/obuntu-overlay ] || [ -d /cdrom/obuntu-offline ]; then
    ISO_ROOT=/cdrom
  elif [ -d /run/live/medium/obuntu-overlay ] || [ -d /run/live/medium/obuntu-offline ]; then
    ISO_ROOT=/run/live/medium
  else
    ISO_ROOT=/cdrom
  fi
fi

if grep -qw 'obuntu.installer=classic' "${CMDLINE_FILE}" 2>/dev/null; then
  echo "obuntu: classic installer requested on the kernel command line"
  exit 0
fi

FORCE_TUI=0
if grep -qw 'obuntu.installer=tui' "${CMDLINE_FILE}" 2>/dev/null || [ "${OBUNTU_INSTALLER_FORCE_TUI:-0}" = "1" ]; then
  FORCE_TUI=1
fi

# The no-desktop ISO has no graphical wizard on it.
if [ "$(cat "${ISO_ROOT}/obuntu-edition" 2>/dev/null)" = server ]; then
  FORCE_TUI=1
fi

# The small netinstall ISO leaves graphics firmware out, so it always uses the text installer.
if [ -f "${ISO_ROOT}/obuntu-netinstall" ]; then
  FORCE_TUI=1
fi

has_drm_device() {
  for _card in "${DRI_DIR}"/card*; do
    [ -e "${_card}" ] && return 0
  done
  return 1
}

stage_overlay_gui() {
  _src="${ISO_ROOT}/obuntu-overlay"
  _dst="${RUN_DIR}/stage"
  [ -d "${_src}" ] || return 0
  mkdir -p "${_dst}/usr/local/bin" "${_dst}/usr/local/lib/obuntu" "${_dst}/usr/share/obuntu"
  if [ -f "${_src}/usr/local/bin/obuntu-setup-gui" ]; then
    cp -a "${_src}/usr/local/bin/obuntu-setup-gui" "${_dst}/usr/local/bin/obuntu-setup-gui"
    chmod u+x "${_dst}/usr/local/bin/obuntu-setup-gui" 2>/dev/null || true
  fi
  if [ -d "${_src}/usr/local/lib/obuntu/installer" ]; then
    rm -rf "${_dst}/usr/local/lib/obuntu/installer"
    cp -a "${_src}/usr/local/lib/obuntu/installer" "${_dst}/usr/local/lib/obuntu/installer"
  fi
  if [ -d "${_src}/usr/share/obuntu/quickshell" ]; then
    rm -rf "${_dst}/usr/share/obuntu/quickshell"
    cp -a "${_src}/usr/share/obuntu/quickshell" "${_dst}/usr/share/obuntu/quickshell"
  fi
  if [ -d "${_src}/usr/share/obuntu/themes" ]; then
    rm -rf "${_dst}/usr/share/obuntu/themes"
    cp -a "${_src}/usr/share/obuntu/themes" "${_dst}/usr/share/obuntu/themes"
  fi
}

# /cdrom is read-only and may be mounted noexec: run from a copy in RAM.
rm -rf "${RUN_DIR}"
mkdir -p "${RUN_DIR}"
cp -a "${INSTALLER_DIR}/." "${RUN_DIR}/"
chmod -R u+x "${RUN_DIR}" 2>/dev/null || true
stage_overlay_gui
[ -x "${RUN_DIR}/launch.sh" ] || echo "obuntu: programs in ${RUN_DIR} cannot run; expect plain text prompts" >&2

INSTALLER="${RUN_DIR}/obuntu-installer"
GUI_LAUNCHER="${RUN_DIR}/obuntu-installer-gui"
DONE_MARKER="${RUN_DIR}/gui-done"
CLASSIC_MARKER="${RUN_DIR}/gui-classic"

if [ -n "${WAYLAND_DISPLAY:-}" ] && [ "${FORCE_TUI}" = "0" ] && [ -x "${GUI_LAUNCHER}" ]; then
  OBUNTU_ISO_ROOT="${ISO_ROOT}" \
  OBUNTU_RUN_DIR="${RUN_DIR}" \
  OBUNTU_DRI_DIR="${DRI_DIR}" \
  OBUNTU_CMDLINE_FILE="${CMDLINE_FILE}" \
  OBUNTU_TUI_INSTALLER="${INSTALLER}" \
  OBUNTU_INSTALLER_BIN="${INSTALLER}" \
  OBUNTU_INSTALLER_DONE_MARKER="${DONE_MARKER}" \
  OBUNTU_INSTALLER_CLASSIC_MARKER="${CLASSIC_MARKER}" \
    "${GUI_LAUNCHER}" || true
  exit 0
fi

if ! command -v openvt >/dev/null 2>&1 || [ ! -e "${TTY_DEV}" ]; then
  echo "obuntu: no virtual console available; using the classic installer"
  exit 0
fi

if [ "${FORCE_TUI}" = "0" ] && has_drm_device && [ -x "${GUI_LAUNCHER}" ]; then
  gui_rc=0
  openvt -c "${VT}" -f -s -w -- env \
    TERM=linux LANG=C.UTF-8 \
    OBUNTU_ISO_ROOT="${ISO_ROOT}" \
    OBUNTU_RUN_DIR="${RUN_DIR}" \
    OBUNTU_DRI_DIR="${DRI_DIR}" \
    OBUNTU_CMDLINE_FILE="${CMDLINE_FILE}" \
    OBUNTU_TUI_INSTALLER="${INSTALLER}" \
    OBUNTU_INSTALLER_BIN="${INSTALLER}" \
    OBUNTU_INSTALLER_DONE_MARKER="${DONE_MARKER}" \
    OBUNTU_INSTALLER_CLASSIC_MARKER="${CLASSIC_MARKER}" \
    OBUNTU_LAUNCH_DELEGATE_FALLBACK=1 \
    /bin/bash "${GUI_LAUNCHER}" || gui_rc=$?

  if [ "${gui_rc}" -eq 0 ] && { [ -f "${DONE_MARKER}" ] || [ -f "${CLASSIC_MARKER}" ]; }; then
    chvt 1 2>/dev/null || true
    exit 0
  fi
  echo "obuntu: graphical installer did not complete (rc=${gui_rc}); falling back to TUI installer"
fi

openvt -c "${VT}" -f -s -w -- env TERM=linux LANG=C.UTF-8 /bin/bash "${INSTALLER}" || true
chvt 1 2>/dev/null || true
exit 0
