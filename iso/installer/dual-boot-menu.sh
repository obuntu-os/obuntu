#!/bin/sh
# Adds Windows to Obuntu's boot menu after an "install alongside" (late-command, run on the live ISO).
#   dual-boot-menu.sh /target
#
# The alongside install reuses the drive's existing EFI partition, so Windows' boot manager is on
# the same one. A fixed chainload entry works offline and does not need os-prober, which Ubuntu
# turns off by default. Without Windows this changes nothing.
set -eu

TARGET="${1:-/target}"
ESP="${TARGET}/boot/efi"

[ -f "${ESP}/EFI/Microsoft/Boot/bootmgfw.efi" ] || { echo "obuntu: no Windows boot manager on the EFI partition"; exit 0; }

ESP_UUID="${OBUNTU_ESP_UUID:-$(findmnt -no UUID "${ESP}" 2>/dev/null || true)}"
case "${ESP_UUID}" in
  ''|*[!0-9A-Fa-f-]*) echo "obuntu: cannot read the EFI partition's UUID; Windows not added" >&2; exit 1 ;;
esac

mkdir -p "${TARGET}/etc/grub.d" "${TARGET}/etc/default/grub.d"
cat > "${TARGET}/etc/grub.d/42_obuntu_windows" <<GRUB
#!/bin/sh
# Written by the Obuntu installer (install alongside Windows). Delete this file and run
# "sudo update-grub" once Windows is gone.
cat <<'ENTRY'
menuentry "Windows" --class windows --class os {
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
CFG

[ "${OBUNTU_DUAL_BOOT_NO_UPDATE:-0}" = "1" ] || curtin in-target --target="${TARGET}" -- update-grub
