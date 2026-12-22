#!/bin/sh
# Adds Windows to Obuntu's boot menu after an "install alongside" (late-command, run on the live ISO).
#   dual-boot-menu.sh /target
#
# The alongside install reuses the drive's existing EFI partition, so Windows' boot manager is on
# the same one. A fixed chainload entry works offline and does not depend on os-prober, which would
# list Windows a second time. Without Windows this changes nothing.
#
# /etc/obuntu/dual-boot in the new system says what happened (menu=ok|failed, bitlocker=yes|no), so
# the first login can explain how to start Windows.
set -eu

TARGET="${1:-/target}"
ESP="${TARGET}/boot/efi"
STATE="${TARGET}/etc/obuntu/dual-boot"

[ -f "${ESP}/EFI/Microsoft/Boot/bootmgfw.efi" ] || { echo "obuntu: no Windows boot manager on the EFI partition"; exit 0; }

# Is a partition on the same drive locked with BitLocker?
has_bitlocker() {
  if [ -n "${OBUNTU_FAKE_BITLOCKER:-}" ]; then [ "${OBUNTU_FAKE_BITLOCKER}" = "1" ]; return; fi
  part="$(findmnt -no SOURCE "${ESP}" 2>/dev/null)" || return 1
  disk="$(lsblk -dno PKNAME "${part}" 2>/dev/null)" || return 1
  [ -n "${disk}" ] || return 1
  for p in $(lsblk -lnpo NAME,TYPE "/dev/${disk}" 2>/dev/null | awk '$2 == "part" {print $1}'); do
    [ "$(blkid -p -o value -s TYPE "${p}" 2>/dev/null || true)" = "BitLocker" ] && return 0
  done
  return 1
}
BITLOCKER=no
TITLE="Windows"
if has_bitlocker; then
  BITLOCKER=yes
  # Going through Obuntu's boot menu changes what the security chip measures, so BitLocker may lock.
  TITLE="Windows (may ask for the BitLocker recovery key)"
fi

mkdir -p "${TARGET}/etc/obuntu" "${TARGET}/etc/grub.d" "${TARGET}/etc/default/grub.d"
printf 'menu=failed\nbitlocker=%s\n' "${BITLOCKER}" > "${STATE}"

# Windows keeps the computer's clock in local time and Linux in UTC. Without this the time is wrong
# after every switch.
printf '0.0 0 0.0\n0\nLOCAL\n' > "${TARGET}/etc/adjtime"

ESP_UUID="${OBUNTU_ESP_UUID:-$(findmnt -no UUID "${ESP}" 2>/dev/null || true)}"
case "${ESP_UUID}" in
  ''|*[!0-9A-Fa-f-]*) echo "obuntu: cannot read the EFI partition's UUID; Windows not added" >&2; exit 1 ;;
esac

cat > "${TARGET}/etc/grub.d/42_obuntu_windows" <<GRUB
#!/bin/sh
# Written by the Obuntu installer (install alongside Windows). Delete this file and run
# "sudo update-grub" once Windows is gone.
cat <<'ENTRY'
menuentry "${TITLE}" --class windows --class os {
    insmod part_gpt
    insmod fat
    insmod chain
    search --no-floppy --fs-uuid --set=root ${ESP_UUID}
    chainloader /EFI/Microsoft/Boot/bootmgfw.efi
}
ENTRY
GRUB
chmod 0755 "${TARGET}/etc/grub.d/42_obuntu_windows"

# Ubuntu hides the menu when it only knows about itself; show it so Windows can be picked.
cat > "${TARGET}/etc/default/grub.d/95-obuntu-dual-boot.cfg" <<'CFG'
# Written by the Obuntu installer (install alongside Windows).
GRUB_TIMEOUT_STYLE=menu
GRUB_TIMEOUT=8
# Windows has its own entry (/etc/grub.d/42_obuntu_windows); os-prober would list it twice.
# To list another Linux on this computer, delete that file and set this to false.
GRUB_DISABLE_OS_PROBER=true
CFG

[ "${OBUNTU_DUAL_BOOT_NO_UPDATE:-0}" = "1" ] || curtin in-target --target="${TARGET}" -- update-grub
printf 'menu=ok\nbitlocker=%s\n' "${BITLOCKER}" > "${STATE}"
