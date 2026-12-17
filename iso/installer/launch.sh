#!/bin/sh
# Runs the Obuntu guided installer from subiquity's early-commands.
#
# subiquity owns tty1, so the installer gets its own virtual console, we
# switch to it, wait until it finishes, then switch back so subiquity's
# progress screen is shown. subiquity re-reads /autoinstall.yaml after the
# early-commands, which is how the answers reach it.
#
# Never fails: if anything here goes wrong, the autoinstall is untouched and
# Ubuntu's classic interactive installer runs instead.

INSTALLER_DIR="$(dirname "$(readlink -f "$0")")"
INSTALLER="${INSTALLER_DIR}/obuntu-installer"
VT=8

if grep -qw 'obuntu.installer=classic' /proc/cmdline 2>/dev/null; then
  echo "obuntu: classic installer requested on the kernel command line"
  exit 0
fi

if ! command -v openvt >/dev/null 2>&1 || [ ! -e /dev/tty${VT} ]; then
  echo "obuntu: no virtual console available; using the classic installer"
  exit 0
fi

# /cdrom is read-only and may be mounted noexec: run from a copy in RAM.
RUN_DIR=/run/obuntu-installer
rm -rf "${RUN_DIR}"
mkdir -p "${RUN_DIR}"
cp -a "${INSTALLER_DIR}/." "${RUN_DIR}/"
chmod -R u+x "${RUN_DIR}" 2>/dev/null || true
INSTALLER="${RUN_DIR}/obuntu-installer"
GUI_LAUNCHER="${RUN_DIR}/obuntu-installer-gui"

if [ -n "${WAYLAND_DISPLAY:-}" ] && [ -x "${GUI_LAUNCHER}" ]; then
  "${GUI_LAUNCHER}" || true
  exit 0
fi

openvt -c "${VT}" -f -s -w -- env TERM=linux LANG=C.UTF-8 /bin/bash "${INSTALLER}" || true
chvt 1 2>/dev/null || true
exit 0
