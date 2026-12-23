#!/usr/bin/env bash
# "Install alongside" (keep Windows, use the drive's free space). Uses real GPT tables written by
# sfdisk into sparse image files; no real drive is touched. The point of every check: this path
# never wipes, and anything doubtful stops the install instead of falling back to erasing.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INSTALLER="${ROOT_DIR}/iso/installer/obuntu-installer"
WORK="$(mktemp -d)"
trap 'rm -rf "${WORK}"' EXIT
pass() { echo "  [PASS] $*"; }
fail() { echo "  [FAIL] $*" >&2; exit 1; }
command -v sfdisk >/dev/null 2>&1 || PATH="${PATH}:/usr/sbin:/sbin"
command -v sfdisk >/dev/null 2>&1 || {
  [[ -z "${CI:-}" ]] || fail "sfdisk is missing, so none of these checks would run (install fdisk)"
  echo "  [SKIP] sfdisk not installed"; exit 0
}

export OBUNTU_INSTALLER_DRY_RUN=1 OBUNTU_GUM=none TERM=dumb
export OBUNTU_INSTALLER_LOG="${WORK}/installer.log" OBUNTU_AUTOINSTALL="${WORK}/autoinstall.yaml"
export OBUNTU_INSTALLER_FAKE_WIFI=none OBUNTU_INSTALLER_FAKE_WIRED=1 OBUNTU_INSTALLER_FAKE_UEFI=1

ESP=C12A7328-F81F-11D2-BA4B-00A0C93EC93B
MSR=E3C9E316-0B5C-4DB8-817D-F92DF00215AE
RECOVERY=DE94BBA4-06D1-4D40-A16A-BFD50179D6AC
NTFS=EBD0A0A2-B9E5-4433-87C0-68B6B72699C7

# A 512 GB Windows drive: EFI, MSR, C: of $2, recovery at the very end, free space in between.
windows_disk() {
  truncate -s 512000000000 "$1"
  sfdisk -q "$1" <<TABLE
label: gpt
start=1MiB, size=200MiB, type=${ESP}
size=16MiB, type=${MSR}
size=$2, type=${NTFS}
start=487000MiB, size=895MiB, type=${RECOVERY}
TABLE
}
info() { bash "${INSTALLER}" alongside-info "$1"; }
want() { python3 -c 'import json,sys
d = json.loads(sys.argv[1]); assert eval(sys.argv[2], {"d": d}), d' "$1" "$2"; }
reset_plan() { cp "${ROOT_DIR}/iso/autoinstall/user-data" "${OBUNTU_AUTOINSTALL}"; }
untouched() { cmp -s "${ROOT_DIR}/iso/autoinstall/user-data" "${OBUNTU_AUTOINSTALL}"; }
WIPES='wipefs|sgdisk|dd if=|blockdev|vgchange|swapoff'

echo "--- Which drives can be shared ---"
windows_disk "${WORK}/shrunk.img" 280GiB
windows_disk "${WORK}/full.img" 475GiB
want "$(info "${WORK}/shrunk.img")" 'd["available"] and d["windows"] and 185e9 < d["free_bytes"] < 215e9' \
  && pass "Windows drive with a shrunk C: can be shared" || fail "shrunk drive refused"
want "$(info "${WORK}/full.img")" 'not d["available"] and d["windows"] and "shrink C:" in d["reason"]' \
  && pass "full Windows drive is refused and says to shrink C:" || fail "full drive"
want "$(OBUNTU_INSTALLER_FAKE_UEFI=0 info "${WORK}/shrunk.img")" 'not d["available"] and "UEFI" in d["reason"]' \
  && pass "legacy BIOS start is refused" || fail "BIOS accepted"
truncate -s 512000000000 "${WORK}/blank.img" "${WORK}/noesp.img" "${WORK}/mbr.img"
printf 'label: gpt\nsize=100GiB, type=%s\n' "${NTFS}" | sfdisk -q "${WORK}/noesp.img"
printf 'label: dos\nsize=100GiB, type=7\n' | sfdisk -q "${WORK}/mbr.img"
want "$(info "${WORK}/blank.img")" 'not d["available"] and not d["windows"]' && pass "blank drive: nothing to share" || fail "blank"
want "$(info "${WORK}/noesp.img")" 'not d["available"] and "EFI" in d["reason"]' && pass "no EFI partition: refused" || fail "noesp"
want "$(info "${WORK}/mbr.img")" 'not d["available"] and "MBR" in d["reason"]' && pass "MBR drive: refused" || fail "mbr"
want "$(info "${WORK}/blank.img")" 'not d["unreadable"] and "no partitions" in d["reason"]' && pass "blank drive is called empty" || fail "blank reason"
truncate -s 64M "${WORK}/wholefs.img" && mkfs.ext4 -q -F "${WORK}/wholefs.img"
want "$(info "${WORK}/wholefs.img")" 'not d["available"] and "has files on it" in d["reason"]' \
  && pass "a drive formatted without partitions is not called empty" || fail "whole-drive filesystem"
mkdir -p "${WORK}/nosf"; printf '#!/bin/sh\nexit 127\n' >"${WORK}/nosf/sfdisk"; chmod +x "${WORK}/nosf/sfdisk"
want "$(PATH="${WORK}/nosf:${PATH}" info "${WORK}/full.img")" 'd["unreadable"] and not d["available"] and "could not be read" in d["reason"]' \
  && pass "sfdisk failing is never reported as an empty drive" || fail "failing sfdisk"
want "$(info /dev/does-not-exist)" 'not d["available"] and d["unreadable"] and "could not be read" in d["reason"]' && pass "unreadable drive: refused" || fail "missing drive"

[[ "$(grep -c 'linux .*autoinstall' "${ROOT_DIR}/iso/grub/grub.cfg")" == "$(grep -c 'linux .*autoinstall.* subiquity-storage-version=2 ' "${ROOT_DIR}/iso/grub/grub.cfg")" ]] \
  && pass "every guided boot entry lets the installer use free space" || fail "a boot entry lacks subiquity-storage-version=2"

echo "--- Guided install, alongside ---"
answers() { # disk mode, then the rest
  printf '%s\n' 1 '' 1 London 1 Dual '' dual-box secret123 secret123 1 "$@" >"${WORK}/answers"
}
guided() {
  OBUNTU_INSTALLER_FAKE_DISKS="$1|512 GB  Fake NVMe  $1" OBUNTU_INSTALLER_INPUT="${WORK}/answers" \
    timeout 60 bash "${INSTALLER}" >"${WORK}/out.txt" 2>&1
}
before="$(sha256sum < <(head -c 4194304 "${WORK}/shrunk.img"))"
reset_plan
# alongside, encrypt (no filesystem question), bare, flea, dock, no browser, no add-ons, no antivirus, install
answers 1 1 1 1 1 7 '' 1 1
guided "${WORK}/shrunk.img" || { cat "${WORK}/out.txt" >&2; fail "alongside install failed"; }
grep -qE "\[dry-run\] .*(${WIPES})" "${WORK}/out.txt" && fail "alongside ran a wipe command" || pass "no wipe command is run"
grep -q 'PERMANENTLY ERASED' "${WORK}/out.txt" && fail "alongside shows the erase warning" || pass "no erase warning"
grep -q 'free space only' "${WORK}/out.txt" && pass "review says free space only" || fail "review text"
python3 - "${OBUNTU_AUTOINSTALL}" "${WORK}/shrunk.img" <<'PY' || fail "alongside plan is wrong"
import sys, yaml
cfg = yaml.safe_load(open(sys.argv[1]))["autoinstall"]
layout = cfg["storage"]["layout"]
assert "config" not in cfg["storage"], cfg["storage"]
assert layout["mode"] == "use_gap", layout
assert layout["match"] == {"path": sys.argv[2]}, layout
assert layout["name"] == "lvm" and layout["password"] == "secret123", layout
assert "interactive-sections" not in cfg
assert "dual-boot-menu.sh /target" in cfg["late-commands"][-1], cfg["late-commands"]
print("  [PASS] plan: use_gap on the chosen drive, encrypted, Windows menu entry last")
PY
[[ "$(sha256sum < <(head -c 4194304 "${WORK}/shrunk.img"))" == "${before}" ]] && pass "partition table unchanged" || fail "drive changed"

echo "--- Erase still needs ERASE and stays whole-drive ---"
reset_plan
answers 2 1 1 1 1 1 7 '' 1 1 ERASE
guided "${WORK}/shrunk.img" || { cat "${WORK}/out.txt" >&2; fail "erase install failed"; }
grep -q '\[dry-run\] wipefs' "${WORK}/out.txt" && grep -q 'mode: reformat_disk' "${OBUNTU_AUTOINSTALL}" \
  && ! grep -q 'dual-boot-menu' "${OBUNTU_AUTOINSTALL}" && pass "erase choice wipes the whole drive" || fail "erase plan"

echo "--- Windows without free space: warned, and backing out changes nothing ---"
reset_plan
answers 1
guided "${WORK}/full.img" || true
grep -q 'Windows is on this drive' "${WORK}/out.txt" && ! grep -qE "\[dry-run\] .*(${WIPES})" "${WORK}/out.txt" && untouched \
  && pass "warned, nothing changed" || fail "full Windows drive flow"

reset_plan
answers 1 1 1 1 1 7 '' 1 2
guided /dev/does-not-exist || true
grep -q "can't tell whether Windows" "${WORK}/out.txt" && pass "unreadable drive: the erase review says so" || { cat "${WORK}/out.txt" >&2; fail "no unreadable warning"; }

echo "--- Declarative JSON ---"
choices() { # disk mode filesystem
  python3 - "$@" >"${WORK}/c.json" <<'PY'
import json, sys
print(json.dumps({"profile": "bare", "install": {"disk": sys.argv[1], "install_mode": sys.argv[2], "filesystem": sys.argv[3],
    "encrypt": True, "username": "dual", "hostname": "dual", "password": "secret123"}}))
PY
}
apply() { bash "${INSTALLER}" --apply-json "${WORK}/c.json" --dry-run >"${WORK}/out.txt" 2>&1; }
reset_plan; choices "${WORK}/shrunk.img" alongside ext4
apply && grep -q 'mode: use_gap' "${OBUNTU_AUTOINSTALL}" && ! grep -qE "${WIPES}" "${WORK}/out.txt" \
  && pass "alongside JSON writes a use_gap plan without wiping" || { cat "${WORK}/out.txt" >&2; fail "alongside JSON"; }
refused() { # label disk mode fs
  reset_plan; choices "$2" "$3" "$4"
  if apply; then fail "$1 was accepted"; fi
  untouched && ! grep -qE "\[dry-run\] .*(${WIPES})" "${WORK}/out.txt" && pass "$1: refused, nothing wiped" || fail "$1: changed something"
}
refused "alongside on a full drive" "${WORK}/full.img" alongside ext4
refused "alongside on an unreadable drive" /dev/does-not-exist alongside ext4
refused "alongside with Btrfs" "${WORK}/shrunk.img" alongside btrfs
refused "unknown install mode" "${WORK}/shrunk.img" alongsid ext4

echo "--- Windows boot menu entry ---"
MENU="${ROOT_DIR}/iso/installer/dual-boot-menu.sh"
export OBUNTU_DUAL_BOOT_NO_UPDATE=1
mkdir -p "${WORK}/t1/boot/efi" "${WORK}/t2/boot/efi/EFI/Microsoft/Boot"
sh "${MENU}" "${WORK}/t1" >/dev/null && [[ ! -e "${WORK}/t1/etc" ]] && pass "no Windows: changes nothing" || fail "wrote without Windows"
touch "${WORK}/t2/boot/efi/EFI/Microsoft/Boot/bootmgfw.efi"
OBUNTU_ESP_UUID=1A2B-3C4D sh "${MENU}" "${WORK}/t2"
[[ -x "${WORK}/t2/etc/grub.d/42_obuntu_windows" ]] && sh "${WORK}/t2/etc/grub.d/42_obuntu_windows" >"${WORK}/entry.cfg"
grep -q 'fs-uuid --set=root 1A2B-3C4D' "${WORK}/entry.cfg" && grep -q 'chainloader /EFI/Microsoft/Boot/bootmgfw.efi' "${WORK}/entry.cfg" \
  && pass "Windows entry chainloads its boot manager" || fail "Windows entry"
if command -v grub-script-check >/dev/null 2>&1; then
  grub-script-check "${WORK}/entry.cfg" && pass "entry passes grub-script-check" || fail "entry rejected by GRUB"
fi
grep -qx 'menuentry "Windows" --class windows --class os {' "${WORK}/entry.cfg" && grep -qx 'menu=ok' "${WORK}/t2/etc/obuntu/dual-boot" \
  && grep -qx 'bitlocker=no' "${WORK}/t2/etc/obuntu/dual-boot" && pass "success recorded for the first login" || fail "state file"
grep -qx 'GRUB_DISABLE_OS_PROBER=true' "${WORK}/t2/etc/default/grub.d/95-obuntu-dual-boot.cfg" && pass "os-prober can't list Windows twice" || fail "os-prober"
[[ "$(sed -n 3p "${WORK}/t2/etc/adjtime")" == "LOCAL" ]] && pass "clock kept in local time, like Windows" || fail "adjtime"
mkdir -p "${WORK}/t3/boot/efi/EFI/Microsoft/Boot"; touch "${WORK}/t3/boot/efi/EFI/Microsoft/Boot/bootmgfw.efi"
OBUNTU_FAKE_BITLOCKER=1 OBUNTU_ESP_UUID=1A2B-3C4D sh "${MENU}" "${WORK}/t3"
grep -q 'may ask for the BitLocker recovery key' "${WORK}/t3/etc/grub.d/42_obuntu_windows" && grep -qx 'bitlocker=yes' "${WORK}/t3/etc/obuntu/dual-boot" \
  && pass "BitLocker: the entry warns about the recovery key" || fail "BitLocker entry"
OBUNTU_ESP_UUID='$(reboot)' sh "${MENU}" "${WORK}/t2" 2>/dev/null && fail "accepted a bad UUID" || pass "bad UUID refused"
grep -qx 'menu=failed' "${WORK}/t2/etc/obuntu/dual-boot" && pass "failure recorded for the first login" || fail "failure not recorded"
# The first-login text for each outcome (the function alone; the rest of the script needs a desktop)
note="$(sed -n '/^windows_note() {/,/^}/p' "${ROOT_DIR}/overlay/usr/local/bin/obuntu-first-boot")"
say() { bash -c "${note}"$'\nwindows_note' ; }
[[ "$(OBUNTU_DUAL_BOOT_FILE="${WORK}/t2/etc/obuntu/dual-boot" say)" == *"could not be added"* ]] && pass "first login: explains a failed menu entry" || fail "failed note"
[[ "$(OBUNTU_DUAL_BOOT_FILE="${WORK}/t3/etc/obuntu/dual-boot" say)" == *"Pick it in the menu"*"recovery key"* ]] && pass "first login: how to start Windows" || fail "ok note"
[[ -z "$(OBUNTU_DUAL_BOOT_FILE="${WORK}/none" say)" ]] && pass "first login: silent without Windows" || fail "note without Windows"

echo "--- Restart into Windows ---"
RW="${ROOT_DIR}/overlay/usr/local/bin/obuntu-restart-windows"
mkdir -p "${WORK}/fw"
firmware() { printf '#!/bin/sh\n[ $# -eq 0 ] || { echo "$*" >>"%s"; exit 0; }\ncat <<X\n%s\nX\n' "${WORK}/fw.log" "$1" >"${WORK}/fw/efibootmgr"; chmod +x "${WORK}/fw/efibootmgr"; }
printf '#!/bin/sh\nshift; echo "pkexec $*" >>"%s"\n' "${WORK}/fw.log" >"${WORK}/fw/pkexec"
printf '#!/bin/sh\necho "systemctl $*" >>"%s"\n' "${WORK}/fw.log" >"${WORK}/fw/systemctl"
chmod +x "${WORK}/fw/pkexec" "${WORK}/fw/systemctl"
rw() { PATH="${WORK}/fw:${PATH}" bash "${RW}" "$@"; }
firmware $'BootCurrent: 0001\nBoot0001* Ubuntu\tHD(1)\nBoot0002* My Windows Boot Manager copy\tHD(2)'
rw ready && fail "found Windows without an entry" || pass "no Windows entry: hidden from the menu"
rw 2>/dev/null && fail "restarted without Windows" || [[ ! -e "${WORK}/fw.log" ]] && pass "no Windows entry: does not restart" || fail "did something"
firmware $'BootCurrent: 0001\nBoot0001* Ubuntu\tHD(1)\nBoot000A* Windows Boot Manager\tHD(1,GPT,F3C9FDDF-2a8d-4f0e-85c7-ab19de9e14bf,0x800,0x32000)/\\EFI\\Microsoft\\Boot\\bootmgfw.efi'
export OBUNTU_PARTUUID_DIR="${WORK}/partuuid"; mkdir -p "${OBUNTU_PARTUUID_DIR}"
rw ready && fail "offered Windows after its partition was erased" || pass "entry left behind by an erased Windows: not offered"
touch "${OBUNTU_PARTUUID_DIR}/f3c9fddf-2a8d-4f0e-85c7-ab19de9e14bf"
rw ready && pass "Windows entry found" || fail "entry not found"
rw && [[ "$(tail -n 1 "${WORK}/fw.log")" == "systemctl reboot" ]] && grep -qE 'set-next|bootnext 000A' "${WORK}/fw.log" && pass "chooses Windows once, then restarts" || fail "restart"

echo "=== INSTALL ALONGSIDE TESTS PASSED ==="
