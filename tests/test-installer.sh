#!/usr/bin/env bash
# Exercises the guided installer (iso/installer/obuntu-installer) without
# touching any real drive: dry-run mode, fake disk list, plain prompts fed
# from a file. Checks the autoinstall it writes is what subiquity needs.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INSTALLER="${ROOT_DIR}/iso/installer/obuntu-installer"
WORK="$(mktemp -d)"
trap 'rm -rf "${WORK}"' EXIT

pass() { echo "  [PASS] $*"; }
fail() { echo "  [FAIL] $*" >&2; exit 1; }

export OBUNTU_INSTALLER_DRY_RUN=1
export OBUNTU_GUM=none
export OBUNTU_INSTALLER_LOG="${WORK}/installer.log"
export OBUNTU_INSTALLER_FAKE_DISKS="/dev/fakedisk0|512 GB  Fake NVMe (nvme)  /dev/fakedisk0  [ext4, vfat]"
export TERM=dumb
# Don't let the test machine's own Wi-Fi card / cable change the questions.
export OBUNTU_INSTALLER_FAKE_WIFI=none
export OBUNTU_INSTALLER_FAKE_WIRED=1

run_installer() {
  # $1 = answers file
  OBUNTU_AUTOINSTALL="${WORK}/autoinstall.yaml" OBUNTU_INSTALLER_INPUT="$1" \
    timeout 60 bash "${INSTALLER}" >"${WORK}/out.txt" 2>&1 || {
      cat "${WORK}/out.txt" >&2
      fail "installer exited non-zero"
    }
}

echo "--- Guided install (encrypted, whole disk) ---"
cp "${ROOT_DIR}/iso/autoinstall/user-data" "${WORK}/autoinstall.yaml"
# welcome, keyboard (search + pick), time zone (search + pick), name, username,
# hostname, password x2, disk, encryption, apps (set, files, dock, browser, add-ons, antivirus), review, ERASE
cat >"${WORK}/answers" <<'EOF'
1

1
London
1
Test User

my-box
secret123
secret123
1
1
1
2
1
1
3
1,3
2
1
ERASE
EOF
run_installer "${WORK}/answers"

grep -q 'Standard, files: Flea, browser: Firefox, add-ons: AI tools, developer tools, antivirus (Light)' "${WORK}/out.txt" \
  && pass "review shows the app choices" || fail "app choices missing from review"
grep -q '\[dry-run\] wipefs -af /dev/fakedisk0' "${WORK}/out.txt" \
  && pass "wipes the whole chosen disk" || { cat "${WORK}/out.txt"; fail "no whole-disk wipe"; }

python3 - "${WORK}/autoinstall.yaml" <<'PY' || fail "autoinstall check failed"
import sys, yaml
doc = yaml.safe_load(open(sys.argv[1]))
cfg = doc["autoinstall"]
assert "interactive-sections" not in cfg, "interactive-sections still present"
assert cfg["keyboard"]["layout"] == "gb", cfg["keyboard"]
assert cfg["timezone"] == "Europe/London", cfg.get("timezone")
ident = cfg["identity"]
assert ident["username"] == "test", ident
assert ident["hostname"] == "my-box", ident
assert ident["realname"] == "Test User", ident
assert ident["password"].startswith("$6$"), "password not SHA-512 crypt"
assert "secret123" not in ident["password"]
lay = cfg["storage"]["layout"]
# subiquity 26.04.1 has no "btrfs" guided layout (it would silently fall back
# to an unencrypted "direct" install); lvm + password = LVM_LUKS.
assert lay == {"name": "lvm", "mode": "reformat_disk",
               "match": {"path": "/dev/fakedisk0"}, "sizing-policy": "all",
               "password": "secret123"}, lay
assert cfg["network"]["ethernets"]["wired"]["dhcp4"] is True
assert "wifis" not in cfg["network"]
# Everything else (apt fallback, late-commands, early-commands) is kept.
assert cfg["apt"]["fallback"] == "continue-anyway"
assert any("install-obuntu-overlay.sh" in c for c in cfg["late-commands"])
# App choices reach the installed system before the provisioner runs.
first = cfg["late-commands"][0]
assert "/target/etc/obuntu/setup-choices" in first, first
assert "SET=standard" in first and "FILES=flea" in first and "BROWSER=firefox" in first and "ADDONS=ai,dev,malware-light" in first, first
assert sum("setup-choices" in c for c in cfg["late-commands"]) == 1
assert any("launch.sh" in c for c in cfg["early-commands"])
print("  [PASS] autoinstall rewritten for an unattended LVM + LUKS install")
PY
head -n1 "${WORK}/autoinstall.yaml" | grep -qx '#cloud-config' && pass "keeps #cloud-config header" || fail "lost #cloud-config header"
[[ "$(stat -c %a "${WORK}/autoinstall.yaml")" == "600" ]] && pass "autoinstall is mode 600" || fail "autoinstall not private"

echo "--- Btrfs with snapshots (write-config) ---"
for enc in 1 0; do
  cp "${ROOT_DIR}/iso/autoinstall/user-data" "${WORK}/autoinstall.yaml"
  OBUNTU_AUTOINSTALL="${WORK}/autoinstall.yaml" OBI_USERNAME=bt OBI_HOSTNAME=bt-box OBI_PASSWORD_HASH='$6$x$y' \
    OBI_DISK=/dev/fakedisk0 OBI_ENCRYPT="${enc}" OBI_LUKS_PASSWORD=secret123 OBI_FS=btrfs OBI_APP_SET=bare \
    bash "${INSTALLER}" write-config || fail "write-config btrfs (encrypt=${enc})"
  python3 - "${WORK}/autoinstall.yaml" "${enc}" <<'PY' || fail "btrfs storage config wrong (encrypt=${enc})"
import sys, yaml
cfg = yaml.safe_load(open(sys.argv[1]))["autoinstall"]
enc = sys.argv[2] == "1"
acts = cfg["storage"]["config"]
assert "layout" not in cfg["storage"]
by = {a["id"]: a for a in acts}
assert by["disk0"]["path"] == "/dev/fakedisk0" and by["disk0"]["ptable"] == "gpt"
assert by["esp-fs"]["fstype"] == "fat32" and by["boot-fs"]["fstype"] == "ext4"
assert by["rootpart"]["size"] == -1, "Btrfs root must use the rest of the drive"
assert by["root-fs"]["fstype"] == "btrfs"
if enc:
    assert by["rootcrypt"]["key"] == "secret123" and by["root-fs"]["volume"] == "rootcrypt"
else:
    assert "rootcrypt" not in by and by["root-fs"]["volume"] == "rootpart"
mounts = {a["path"]: a["device"] for a in acts if a["type"] == "mount"}
assert mounts == {"/": "root-fs", "/boot": "boot-fs", "/boot/efi": "esp-fs"}, mounts
late = cfg["late-commands"]
assert "btrfs-layout.sh /target" in late[0], late[0]          # subvolumes before anything writes /target
assert "/target/etc/obuntu/setup-choices" in late[1], late[1]
assert late[-2:] == ["curtin in-target --target=/target -- update-grub",
                     "curtin in-target --target=/target -- update-initramfs -u -k all"], late[-2:]
assert sum("btrfs-layout.sh" in str(c) for c in late) == 1
PY
done
pass "Btrfs: ESP + ext4 /boot + whole-drive Btrfs (LUKS2 when encrypted), subvolumes first, boot files rebuilt last"
cp "${ROOT_DIR}/iso/autoinstall/user-data" "${WORK}/autoinstall.yaml"
OBUNTU_AUTOINSTALL="${WORK}/autoinstall.yaml" OBI_USERNAME=bt OBI_HOSTNAME=b OBI_PASSWORD_HASH=x OBI_DISK=/dev/x OBI_FS=zfs \
  bash "${INSTALLER}" write-config 2>/dev/null && fail "accepted an unknown filesystem" || pass "rejects unknown filesystems"
sh -n "${ROOT_DIR}/iso/installer/btrfs-layout.sh" && pass "btrfs-layout.sh parses" || fail "btrfs-layout.sh syntax"

echo "--- Unencrypted, with a typo'd password and reserved username first ---"
cp "${ROOT_DIR}/iso/autoinstall/user-data" "${WORK}/autoinstall.yaml"
cat >"${WORK}/answers" <<'EOF'
1
english (us)
1

1
Sam
root
sam

pw-one-1
pw-two-2
password1
password1
1
2
1
1
1
1
1

1
1
ERASE
EOF
run_installer "${WORK}/answers"
python3 - "${WORK}/autoinstall.yaml" <<'PY' || fail "unencrypted check failed"
import sys, yaml
cfg = yaml.safe_load(open(sys.argv[1]))["autoinstall"]
assert cfg["keyboard"]["layout"] == "us", cfg["keyboard"]
assert cfg["timezone"] == "geoip", cfg.get("timezone")
assert cfg["identity"]["username"] == "sam"
assert cfg["identity"]["hostname"] == "obuntu"
assert "password" not in cfg["storage"]["layout"], "unexpected LUKS password"
assert "SET=bare" in cfg["late-commands"][0] and "FILES=flea" in cfg["late-commands"][0] and "BROWSER=zen" in cfg["late-commands"][0], cfg["late-commands"][0]
assert "ADDONS=\\n" in cfg["late-commands"][0], cfg["late-commands"][0]
print("  [PASS] unencrypted install, validation re-prompts work")
PY

echo "--- Wi-Fi card, no cable: joins Wi-Fi ---"
cp "${ROOT_DIR}/iso/autoinstall/user-data" "${WORK}/autoinstall.yaml"
# welcome, keyboard, time zone, Wi-Fi: connect, SSID, Wi-Fi password, name,
# username, hostname, password x2, disk, encryption, review, ERASE
cat >"${WORK}/answers" <<'EOF'
1

1
London
1
1
HomeNet
wifi-pass-1
Wifi User


secret123
secret123
1
2
1
1
2
1
2

1
1
ERASE
EOF
OBUNTU_INSTALLER_FAKE_WIFI=wlan9 OBUNTU_INSTALLER_FAKE_WIRED=0 run_installer "${WORK}/answers"
grep -q 'Wi-Fi: HomeNet' "${WORK}/out.txt" && pass "review shows the Wi-Fi network" || fail "Wi-Fi not in review"
grep -q 'Bare, files: Thunar, browser: Ladybird, add-ons: none' "${WORK}/out.txt" && pass "Ladybird & Thunar swap can be chosen during install" || fail "Ladybird/Thunar not offered/shown"
grep -q 'install offline' "${WORK}/out.txt" && fail "still offers an offline install" || pass "no offline-install promise"
python3 - "${WORK}/autoinstall.yaml" <<'PY' || fail "Wi-Fi check failed"
import sys, yaml
cfg = yaml.safe_load(open(sys.argv[1]))["autoinstall"]
wifi = cfg["network"]["wifis"]["wlan9"]
assert wifi["access-points"] == {"HomeNet": {"password": "wifi-pass-1"}}, wifi
assert wifi["dhcp4"] is True
assert cfg["identity"]["username"] == "wifi"
assert "FILES=thunar" in cfg["late-commands"][0] and "BROWSER=ladybird" in cfg["late-commands"][0], cfg["late-commands"][0]
print("  [PASS] Wi-Fi network written to the autoinstall")
PY

echo "--- A wrong Wi-Fi password is found before anything is erased ---"
cp "${ROOT_DIR}/iso/autoinstall/user-data" "${WORK}/autoinstall.yaml"
# ..., Wi-Fi: connect, SSID, wrong password, "Try again", right password, then the rest
printf '%s\n' 1 "" 1 London 1 1 HomeNet wrong-pass 1 right-pass "Wifi User" "" "" secret123 secret123 1 2 1 1 2 1 2 "" 1 1 ERASE >"${WORK}/answers"
OBUNTU_INSTALLER_FAKE_WIFI=wlan9 OBUNTU_INSTALLER_FAKE_WIRED=0 OBUNTU_INSTALLER_FAKE_WIFI_PASSWORD=right-pass run_installer "${WORK}/answers"
[[ "$(grep -n "didn't accept that password" "${WORK}/out.txt" | cut -d: -f1)" -lt "$(grep -n 'wipefs' "${WORK}/out.txt" | head -1 | cut -d: -f1)" ]] \
  && grep -q '"\?password"\?: "\?right-pass' "${WORK}/autoinstall.yaml" && ! grep -q 'wrong-pass' "${WORK}/autoinstall.yaml" \
  && pass "asks again, then installs with the password that worked" || { cat "${WORK}/out.txt"; fail "wrong Wi-Fi password not caught"; }
cp "${ROOT_DIR}/iso/autoinstall/user-data" "${WORK}/autoinstall.yaml"
printf '%s\n' 1 "" 1 "" 1 1 HomeNet right-pass 3 3 >"${WORK}/answers"   # joined, no internet: "Go back", power off
OBUNTU_INSTALLER_FAKE_WIFI=wlan9 OBUNTU_INSTALLER_FAKE_WIRED=0 OBUNTU_INSTALLER_FAKE_ONLINE=0 run_installer "${WORK}/answers"
grep -q "can't reach the internet" "${WORK}/out.txt" && ! grep -q wipefs "${WORK}/out.txt" \
  && cmp -s "${ROOT_DIR}/iso/autoinstall/user-data" "${WORK}/autoinstall.yaml" \
  && pass "Wi-Fi without internet stops with nothing changed" || { cat "${WORK}/out.txt"; fail "went on without the internet"; }

echo "--- An ISO that downloads never erases a drive without the internet ---"
# Answers: welcome, keyboard, time zone, then the network question; "Go back" (2) returns to the welcome
# screen, where 3 is "Power off".
printf '%s\n' 1 "" 1 "" 1 2 3 >"${WORK}/answers-cable"
for case in "none 0 1 answers-cable" "none 1 0 answers-cable"; do   # no cable at all; a cable with no internet
  read -r wifi wired online answers <<<"${case}"
  cp "${ROOT_DIR}/iso/autoinstall/user-data" "${WORK}/autoinstall.yaml"
  OBUNTU_INSTALLER_FAKE_WIFI="${wifi}" OBUNTU_INSTALLER_FAKE_WIRED="${wired}" OBUNTU_INSTALLER_FAKE_ONLINE="${online}" run_installer "${WORK}/${answers}"
  grep -qE "needs an internet connection|can't install without it" "${WORK}/out.txt" || fail "no internet warning (${case})"
  cmp -s "${ROOT_DIR}/iso/autoinstall/user-data" "${WORK}/autoinstall.yaml" || fail "wrote an install plan without the internet (${case})"
  ! grep -qi 'wiping' "${WORK}/out.txt" || fail "erased a drive without the internet (${case})"
done
pass "says an internet connection is required, and goes back with nothing changed"

echo "--- Classic installer leaves the autoinstall untouched ---"
cp "${ROOT_DIR}/iso/autoinstall/user-data" "${WORK}/autoinstall.yaml"
printf '2\n' >"${WORK}/answers"
run_installer "${WORK}/answers"
cmp -s "${ROOT_DIR}/iso/autoinstall/user-data" "${WORK}/autoinstall.yaml" \
  && pass "classic choice changes nothing" || fail "classic choice modified the autoinstall"
grep -q 'wipefs' "${WORK}/out.txt" && fail "classic choice wiped a disk" || pass "classic choice wipes nothing"

echo "--- Typing anything but ERASE does not wipe ---"
cp "${ROOT_DIR}/iso/autoinstall/user-data" "${WORK}/autoinstall.yaml"
cat >"${WORK}/answers" <<'EOF'
1

1

1
Pat


hunter22
hunter22
1
1
1
1
1
1
1

1
1
erase
x
EOF
# After the refused confirmation it goes back to editing; feed runs out -> exits.
OBUNTU_AUTOINSTALL="${WORK}/autoinstall.yaml" OBUNTU_INSTALLER_INPUT="${WORK}/answers" \
  timeout 60 bash "${INSTALLER}" >"${WORK}/out.txt" 2>&1 || true
grep -q 'wipefs' "${WORK}/out.txt" && fail "wiped without ERASE" || pass "no wipe without typing ERASE"
cmp -s "${ROOT_DIR}/iso/autoinstall/user-data" "${WORK}/autoinstall.yaml" \
  && pass "autoinstall untouched without ERASE" || fail "autoinstall changed without ERASE"

echo "--- The boot menu is rebuilt last, with an initrd for every kernel ---"
B="${WORK}/boot"; mkdir -p "${B}/grub" "${WORK}/bin"
: >"${B}/vmlinuz-7.0.0-30-generic"; echo x >"${B}/initrd.img-7.0.0-30-generic"; : >"${B}/vmlinuz-7.0.0-56-generic"
printf '\tlinux /vmlinuz-7.0.0-56-generic root=x\n' >"${B}/grub/grub.cfg"   # as a GRUB update before the initrd leaves it
printf '#!/bin/sh\necho x >"%s/initrd.img-$3"\n' "${B}" >"${WORK}/bin/update-initramfs"
cat >"${WORK}/bin/update-grub" <<EOF
#!/bin/sh
cd "${B}"; for k in vmlinuz-*; do v=\${k#vmlinuz-}; echo "	linux /\$k root=x"; [ -s "initrd.img-\$v" ] && echo "	initrd /initrd.img-\$v"; done >grub/grub.cfg
EOF
chmod +x "${WORK}/bin/update-initramfs" "${WORK}/bin/update-grub"
boot_fn="$(sed -n '/^refresh_boot_menu() {/,/^}/p' "${ROOT_DIR}/scripts/install-obuntu-overlay.sh")"
run_boot() { : >"${WORK}/warn"; PATH="${WORK}/bin:${PATH}" OBUNTU_BOOT_DIR="${B}" INSTALL_WARNINGS="${WORK}/warn" bash -euo pipefail -c "${boot_fn}; refresh_boot_menu" 2>/dev/null; }
run_boot || fail "refresh_boot_menu failed"
[[ "$(grep -c initrd "${B}/grub/grub.cfg")" == 2 && ! -s "${WORK}/warn" ]] && pass "every kernel gets its initrd in the menu" || fail "boot menu: $(cat "${B}/grub/grub.cfg" "${WORK}/warn")"
printf '#!/bin/sh\ntrue\n' >"${WORK}/bin/update-grub"; printf '\tlinux /vmlinuz-7.0.0-56-generic\n' >"${B}/grub/grub.cfg"
run_boot || fail "refresh_boot_menu failed"
grep -q 'no initrd for 7.0.0-56-generic' "${WORK}/warn" && pass "a menu entry without an initrd is reported" || fail "broken boot menu not reported"
awk '/full-upgrade; then/{u=NR} /^refresh_boot_menu$/{r=NR} END{exit !(r>u)}' "${ROOT_DIR}/scripts/install-obuntu-overlay.sh" && pass "it runs after the upgrade" || fail "boot menu rebuilt too early"

echo "--- App sets: install lists and obuntu-apps-setup (dry-run) ---"
APPS="${ROOT_DIR}/overlay/usr/local/bin/obuntu-apps-setup"
PROV="${ROOT_DIR}/scripts/install-obuntu-overlay.sh"
diff <(bash "${PROV}" --print-packages amd64 intel extras | sort) <(bash "${APPS}" packages standard dev malware-full thunar | sort) >/dev/null \
  && pass "offline-pool extras == Standard + Developer + antivirus + optional Thunar groups" || fail "install-obuntu-overlay.sh extras out of sync with obuntu-apps-setup"
core="$(bash "${PROV}" --print-packages amd64 intel core)"
for p in ghostty foot obuntu-flea expect gvfs-backends gvfs-fuse; do grep -qx "$p" <<<"${core}" || fail "Bare is missing ${p}"; done
for p in thunar mpv imv zathura xarchiver libreoffice-writer gimp neovim brave-browser; do
  grep -qx "$p" <<<"${core}" && fail "Bare installs ${p}"
done
pass "Bare = desktop + Flea + Ghostty, no Thunar or extra apps"
export OBUNTU_SETUP_CHOICES="${WORK}/setup-choices" OBUNTU_PENDING_FILE="${WORK}/pending" OBUNTU_APPS_INCOMPLETE="${WORK}/incomplete"
printf 'SET=standard\nBROWSER=firefox\nADDONS=office,bogus,dev\nASKED=installer\nX=$(touch %s/pwned)\n' "${WORK}" > "${OBUNTU_SETUP_CHOICES}"
out="$(bash "${APPS}" show)"
grep -qx 'addons=office,dev' <<<"${out}" && grep -qx 'browser=firefox' <<<"${out}" \
  && pass "choices file parsed, unknown add-ons dropped" || fail "choices parse: ${out}"
[[ ! -e "${WORK}/pwned" ]] && pass "choices file is never executed" || fail "choices file was executed"
out="$(bash "${APPS}" install-system --dry-run 2>&1)"
grep -q 'packages.mozilla.org' <<<"${out}" && pass "Firefox comes from Mozilla's APT repo" || fail "no Mozilla repo: ${out}"
grep -q 'everyday viewers' <<<"${out}" && grep -q 'add-on: office' <<<"${out}" \
  && pass "install-system plans Standard + add-ons" || fail "install-system plan: ${out}"
[[ ! -e "${WORK}/incomplete" ]] && pass "dry-run changes nothing" || fail "dry-run wrote state"
bash "${APPS}" system --set mega --browser zen --dry-run >/dev/null 2>&1 && fail "accepted an unknown set" || pass "rejects unknown sets"
bash "${APPS}" system --set bare --files nautilus --browser zen --dry-run >/dev/null 2>&1 && fail "accepted an unknown file manager" || pass "rejects unknown file managers"
bash "${APPS}" system --set bare --browser netscape --dry-run >/dev/null 2>&1 && fail "accepted an unknown browser" || pass "rejects unknown browsers"
# File manager swap: Flea (default) vs Thunar
out_flea="$(OBUNTU_SYS_MIMEAPPS="${WORK}/mimeapps.list" bash "${APPS}" system --set bare --files flea --browser none --dry-run 2>&1)"
grep -q 'Installing file manager: Flea' <<<"${out_flea}" && grep -q '^inode/directory=com.thisisgm.flea.desktop$' <<<"${out_flea}" \
  && pass "FILES=flea installs Flea and sets system inode/directory" || fail "FILES=flea plan: ${out_flea}"
out_thunar="$(OBUNTU_SYS_MIMEAPPS="${WORK}/mimeapps.list" bash "${APPS}" system --set bare --files thunar --browser none --dry-run 2>&1)"
grep -q 'Installing file manager: Thunar' <<<"${out_thunar}" && grep -q '^inode/directory=thunar.desktop$' <<<"${out_thunar}" \
  && pass "FILES=thunar installs Thunar and sets system inode/directory" || fail "FILES=thunar plan: ${out_thunar}"
# Ladybird: the Ladybird project's own APT repo with a pinned key, and the chosen browser
# becomes the system-wide default (each user's default is set at login by user-steps)
grep -q '4F3D5DFE64EBD9BB35D58FBDCF9EF7324C4B27AE' "${APPS}" && grep -q 'https://apt.ladybird.org/' "${APPS}" \
  && pass "Ladybird comes from apt.ladybird.org with a pinned key" || fail "no pinned Ladybird repo"
printf 'SET=bare\nBROWSER=ladybird\nADDONS=\nASKED=installer\n' > "${OBUNTU_SETUP_CHOICES}"
out="$(OBUNTU_SYS_MIMEAPPS="${WORK}/mimeapps.list" bash "${APPS}" install-system --dry-run 2>&1)"
grep -q "write ${WORK}/mimeapps.list" <<<"${out}" && grep -q '^x-scheme-handler/https=org.ladybird.Ladybird.desktop$' <<<"${out}" \
  && grep -q '^text/html=org.ladybird.Ladybird.desktop$' <<<"${out}" \
  && pass "chosen browser becomes the system default" || fail "system default browser: ${out}"
[[ ! -e "${WORK}/mimeapps.list" ]] && pass "dry-run leaves mimeapps.list alone" || fail "dry-run wrote mimeapps.list"
mkdir -p "${WORK}/data/applications" "${WORK}/state" "${WORK}/config"
printf '[Desktop Entry]\nName=Ladybird\nExec=ladybird %%U\nCategories=Network;WebBrowser;\n' > "${WORK}/data/applications/org.ladybird.Ladybird.desktop"
out="$(XDG_DATA_HOME="${WORK}/data" XDG_STATE_HOME="${WORK}/state" XDG_CONFIG_HOME="${WORK}/config" \
  bash "${APPS}" user-steps --dry-run 2>&1 || true)"
grep -q 'obuntu-default-apps set browser org.ladybird.Ladybird.desktop' <<<"${out}" \
  && pass "the new user's default browser (xdg-settings, mimeapps, defaults.json) is Ladybird" || fail "user-steps: ${out}"

echo "--- Optional antivirus add-on ---"
for av in malware-light malware-full "dev,malware-full"; do
  cp "${ROOT_DIR}/iso/autoinstall/user-data" "${WORK}/autoinstall.yaml"
  OBUNTU_AUTOINSTALL="${WORK}/autoinstall.yaml" OBI_USERNAME=av OBI_HOSTNAME=av-box OBI_PASSWORD_HASH='$6$x$y' \
    OBI_DISK=/dev/fakedisk0 OBI_FS=ext4 OBI_APP_SET=bare OBI_ADDONS="${av}" bash "${INSTALLER}" write-config \
    && grep -q "ADDONS=${av}" "${WORK}/autoinstall.yaml" && pass "installer passes the add-on ${av} to the installed system" || fail "write-config rejected add-on ${av}"
done
cp "${ROOT_DIR}/iso/autoinstall/user-data" "${WORK}/autoinstall.yaml"
OBUNTU_AUTOINSTALL="${WORK}/autoinstall.yaml" OBI_USERNAME=av OBI_HOSTNAME=av-box OBI_PASSWORD_HASH='$6$x$y' \
  OBI_DISK=/dev/fakedisk0 OBI_FS=ext4 OBI_APP_SET=bare OBI_ADDONS="malware-max" bash "${INSTALLER}" write-config >/dev/null 2>&1 \
  && fail "accepted an unknown antivirus level" || pass "rejects unknown antivirus levels"
grep -q 'Antivirus & malware protection (optional)' "${INSTALLER}" && grep -q 'Off: nothing installed (default)' "${INSTALLER}" \
  && pass "the guided installer asks about antivirus, Off first" || fail "no antivirus question in the installer"
printf 'SET=bare\nBROWSER=none\nADDONS=\nASKED=installer\n' > "${OBUNTU_SETUP_CHOICES}"
out="$(OBUNTU_MALWARE_MODE_FILE="${WORK}/none" bash "${APPS}" install-system --dry-run 2>&1)"
grep -qi 'clamav\|obuntu-malware' <<<"${out}" && fail "antivirus planned without being chosen: ${out}" || pass "antivirus is off unless chosen"
printf 'SET=bare\nBROWSER=none\nADDONS=malware-light\nASKED=installer\n' > "${OBUNTU_SETUP_CHOICES}"
out="$(OBUNTU_MALWARE_MODE_FILE="${WORK}/none" bash "${APPS}" install-system --dry-run 2>&1)"
grep -q 'install -y --no-install-recommends clamav clamav-freshclam rkhunter' <<<"${out}" && ! grep -q clamav-daemon <<<"${out}" \
  && grep -q 'obuntu-malware root-mode light' <<<"${out}" && pass "Light installs ClamAV + rkhunter without the daemon, then switches Light on" || fail "Light plan: ${out}"
printf 'SET=bare\nBROWSER=none\nADDONS=malware-light,malware-full\nASKED=installer\n' > "${OBUNTU_SETUP_CHOICES}"
out="$(OBUNTU_MALWARE_MODE_FILE="${WORK}/none" bash "${APPS}" install-system --dry-run 2>&1)"
grep -q 'clamav-daemon' <<<"${out}" && grep -q 'obuntu-malware root-mode full' <<<"${out}" && ! grep -q 'root-mode light' <<<"${out}" \
  && pass "Full wins when both are set" || fail "Full plan: ${out}"
echo malware-light-on > "${WORK}/mode-now"; echo light > "${WORK}/mode-now"
printf 'SET=bare\nBROWSER=none\nADDONS=malware-light\nASKED=installer\n' > "${OBUNTU_SETUP_CHOICES}"
out="$(OBUNTU_MALWARE_MODE_FILE="${WORK}/mode-now" bash "${APPS}" install-system --dry-run 2>&1)"
grep -q 'root-mode' <<<"${out}" && fail "re-ran the mode switch although Light is already on" || pass "already-on antivirus is not reinstalled"

echo "--- Offline finish-install queue & customizer self-copy guard ---"
FINISH_SCRIPT="${WORK}/obuntu-finish-install"
awk '/^  cat > \/usr\/local\/sbin\/obuntu-finish-install <<'\''EOF'\''$/{flag=1; next} flag && /^EOF$/{exit} flag{print}' "${PROV}" > "${FINISH_SCRIPT}"
[[ -s "${FINISH_SCRIPT}" ]] && pass "extracted obuntu-finish-install from install-obuntu-overlay.sh" || fail "could not extract obuntu-finish-install"
bash -n "${FINISH_SCRIPT}" && pass "obuntu-finish-install syntax valid" || fail "obuntu-finish-install syntax error"
grep -q '^apt_update()' "${FINISH_SCRIPT}" && pass "obuntu-finish-install defines its own apt_update()" || fail "obuntu-finish-install calls undefined apt_update"

MOCKBIN="${WORK}/mockbin"
mkdir -p "${MOCKBIN}"
MOCKLOG="${WORK}/finish.log"
: > "${MOCKLOG}"
cat > "${MOCKBIN}/apt-get" <<EOF
#!/usr/bin/env bash
echo "apt-get \$*" >> "${MOCKLOG}"
exit 0
EOF
cat > "${MOCKBIN}/systemctl" <<EOF
#!/usr/bin/env bash
echo "systemctl \$*" >> "${MOCKLOG}"
exit 0
EOF
cat > "${MOCKBIN}/ubuntu-drivers" <<EOF
#!/usr/bin/env bash
echo "ubuntu-drivers \$*" >> "${MOCKLOG}"
exit 0
EOF
cat > "${MOCKBIN}/obuntu-apps-setup" <<EOF
#!/usr/bin/env bash
echo "obuntu-apps-setup \$*" >> "${MOCKLOG}"
exit 0
EOF
chmod +x "${MOCKBIN}/apt-get" "${MOCKBIN}/systemctl" "${MOCKBIN}/ubuntu-drivers" "${MOCKBIN}/obuntu-apps-setup"
printf 'pkg-alpha\n\npkg-beta\npkg-alpha\n' > "${WORK}/pending-finish"
touch "${WORK}/needs-full-upgrade"
PATH="${MOCKBIN}:/usr/bin:/bin" \
  OBUNTU_PENDING_FILE="${WORK}/pending-finish" \
  OBUNTU_NEEDS_FULL_UPGRADE="${WORK}/needs-full-upgrade" \
  OBUNTU_APPS_SETUP="${MOCKBIN}/obuntu-apps-setup" \
  bash "${FINISH_SCRIPT}"
grep -q 'apt-get -o Acquire::Retries=3 update' "${MOCKLOG}" && pass "obuntu-finish-install runs apt-get update" || fail "no apt-get update: $(cat "${MOCKLOG}")"
grep -q 'apt-get install -y --no-install-recommends pkg-alpha pkg-beta' "${MOCKLOG}" && pass "obuntu-finish-install deduplicates and installs queued packages" || fail "bad queued install: $(cat "${MOCKLOG}")"
[[ ! -s "${WORK}/pending-finish" ]] && pass "obuntu-finish-install clears pending-packages queue" || fail "pending queue not cleared"
[[ ! -e "${WORK}/needs-full-upgrade" ]] && pass "obuntu-finish-install clears needs-full-upgrade marker after full-upgrade" || fail "needs-full-upgrade still present"
grep -q 'systemctl disable obuntu-finish-install.service' "${MOCKLOG}" && pass "obuntu-finish-install disables itself once complete" || fail "did not disable service: $(cat "${MOCKLOG}")"

bash -n "${ROOT_DIR}/scripts/obuntu-customize.sh" && pass "obuntu-customize.sh syntax valid" || fail "obuntu-customize.sh syntax error"
grep -q 'readlink -f "${LOCAL_REPO}"' "${ROOT_DIR}/scripts/obuntu-customize.sh" \
  && pass "obuntu-customize.sh guards against copying --local-repo onto itself" || fail "missing same-dir local-repo guard"
grep -q -- '--force-confold' "${ROOT_DIR}/scripts/obuntu-customize.sh" \
  && pass "obuntu-customize.sh sets noninteractive dpkg conffile policy (--force-confold)" || fail "missing --force-confold in obuntu-customize.sh"

FOOT_MIG="${ROOT_DIR}/overlay/usr/share/obuntu/migrations/20261217140000-foot-clipboard-keys.sh"
bash -n "${FOOT_MIG}" && pass "foot clipboard migration syntax valid" || fail "foot clipboard migration syntax error"
mkdir -p "${WORK}/footcfg/foot" "${WORK}/footcfg/obuntu/current"
: > "${WORK}/footcfg/obuntu/current/foot-colors.ini"
printf 'background = #111111\n' > "${WORK}/footcfg/obuntu/current/ghostty.conf"
printf 'include=%s/footcfg/obuntu/current/foot-colors.ini\n\n[main]\nfont=JetBrains Mono:size=11\n' "${WORK}" > "${WORK}/footcfg/foot/foot.ini"
XDG_CONFIG_HOME="${WORK}/footcfg" bash "${FOOT_MIG}"
grep -q '^clipboard-copy=Control+Shift+c XF86Copy Control+Insert$' "${WORK}/footcfg/foot/foot.ini" \
  && grep -q '^clipboard-paste=Control+Shift+v XF86Paste Shift+Insert$' "${WORK}/footcfg/foot/foot.ini" \
  && grep -q '^primary-paste=none$' "${WORK}/footcfg/foot/foot.ini" \
  && pass "foot migration adds Super+C/Super+V clipboard bindings to existing foot.ini" || fail "foot migration did not append bindings"
grep -q '^keybind = shift+insert=paste_from_clipboard$' "${WORK}/footcfg/obuntu/current/ghostty.conf" \
  && grep -q '^keybind = ctrl+insert=copy_to_clipboard$' "${WORK}/footcfg/obuntu/current/ghostty.conf" \
  && grep -q 'obuntu/current/ghostty.conf' "${WORK}/footcfg/ghostty/config" \
  && pass "terminal migration adds Super+C/Super+V clipboard bindings to Ghostty config" || fail "ghostty migration did not update config"
before_lines="$(wc -l < "${WORK}/footcfg/foot/foot.ini")"
before_glines="$(wc -l < "${WORK}/footcfg/obuntu/current/ghostty.conf")"
XDG_CONFIG_HOME="${WORK}/footcfg" bash "${FOOT_MIG}"
after_lines="$(wc -l < "${WORK}/footcfg/foot/foot.ini")"
after_glines="$(wc -l < "${WORK}/footcfg/obuntu/current/ghostty.conf")"
[[ "${before_lines}" == "${after_lines}" && "${before_glines}" == "${after_glines}" ]] \
  && pass "terminal clipboard migration is idempotent" || fail "terminal migration duplicated lines"
if command -v foot >/dev/null 2>&1; then
  foot --check-config -c "${WORK}/footcfg/foot/foot.ini" && pass "migrated foot.ini passes foot --check-config" || fail "migrated foot.ini rejected by foot"
fi
if command -v ghostty >/dev/null 2>&1; then
  ghostty +validate-config --config-file="${WORK}/footcfg/obuntu/current/ghostty.conf" \
    && pass "migrated ghostty.conf passes ghostty +validate-config" || fail "migrated ghostty.conf rejected by ghostty"
fi

echo "--- Declarative --apply-json & optional phone/android/window_layout ---"
cp "${ROOT_DIR}/iso/autoinstall/user-data" "${WORK}/autoinstall.yaml"
cat >"${WORK}/choices-custom.json" <<'EOF'
{
  "schema_version": 1,
  "mode": "install",
  "profile": "custom",
  "app_set": "standard",
  "window_layout": "tiling",
  "theme": "tokyo-night",
  "dock_style": "spacedock",
  "bar_style": "minimal",
  "file_manager": "flea",
  "browser": "brave",
  "modules": {
    "phone_companion": true,
    "android_apps": true,
    "windows_apps": false,
    "local_ai": false,
    "developer": true,
    "office": false,
    "media": false,
    "antivirus": "off",
    "enterprise": false
  },
  "install": {
    "disk": "/dev/fakedisk0",
    "encrypt": true,
    "filesystem": "ext4",
    "realname": "Json User",
    "username": "jsonuser",
    "hostname": "json-box",
    "password": "json-password-1",
    "keyboard": "gb",
    "timezone": "Europe/London"
  }
}
EOF
OBUNTU_AUTOINSTALL="${WORK}/autoinstall.yaml" bash "${INSTALLER}" --apply-json "${WORK}/choices-custom.json" --dry-run >"${WORK}/json-out.txt" 2>&1 \
  && pass "--apply-json --dry-run succeeds" || { cat "${WORK}/json-out.txt" >&2; fail "--apply-json failed"; }
grep -q 'SET=standard' "${WORK}/autoinstall.yaml" \
  && grep -q 'BROWSER=brave' "${WORK}/autoinstall.yaml" \
  && grep -q 'WINDOW_LAYOUT=tiling' "${WORK}/autoinstall.yaml" \
  && grep -q 'THEME=tokyo-night' "${WORK}/autoinstall.yaml" \
  && grep -q 'phone' "${WORK}/autoinstall.yaml" \
  && grep -q 'android' "${WORK}/autoinstall.yaml" \
  && grep -q 'setup-choices.json' "${WORK}/autoinstall.yaml" \
  && pass "--apply-json writes declarative layout, theme, phone & android modules to autoinstall" \
  || fail "--apply-json missing expected fields in autoinstall"
cat > "${MOCKBIN}/dpkg-query" <<'EOF'
#!/usr/bin/env bash
exit 1
EOF
chmod +x "${MOCKBIN}/dpkg-query"
out_phone="$(PATH="${MOCKBIN}:/usr/bin:/bin" bash "${APPS}" system --set bare --files flea --browser none --addons phone --dry-run 2>&1)"
grep -q 'Installing add-on: phone' <<<"${out_phone}" && grep -q 'obuntu-phone' <<<"${out_phone}" \
  && pass "obuntu-apps-setup installs optional obuntu-phone only when opted in" || fail "phone add-on plan: ${out_phone}"

echo "--- TUI SpaceDock selection & obuntu-apps-setup SpaceDock dry-run ---"
cp "${ROOT_DIR}/iso/autoinstall/user-data" "${WORK}/autoinstall.yaml"
cat >"${WORK}/answers-spacedock" <<'EOF'
1

1
London
1
Space User

space-box
secret123
secret123
1
2
1
1
1
2
1

1
1
ERASE
EOF
run_installer "${WORK}/answers-spacedock"
grep -q 'Dock:.*SpaceDock (floating workspace dock + live window previews)' "${WORK}/out.txt" \
  && pass "TUI review displays SpaceDock choice" || fail "SpaceDock missing from TUI review"
python3 - "${WORK}/autoinstall.yaml" <<'PY' || fail "TUI SpaceDock autoinstall check failed"
import base64, json, re, sys, yaml
cfg = yaml.safe_load(open(sys.argv[1]))["autoinstall"]
first = cfg["late-commands"][0]
assert "DOCK_STYLE=spacedock" in first, first
m = re.search(r"printf '%s' '([A-Za-z0-9+/=]+)' \| base64 -d > /target/etc/obuntu/setup-choices\.json", first)
assert m is not None, first
decl = json.loads(base64.b64decode(m.group(1)).decode("utf-8"))
assert decl["dock_style"] == "spacedock", decl
print("  [PASS] TUI SpaceDock choice wired to DOCK_STYLE=spacedock and setup-choices.json")
PY

out_sd_sys="$(bash "${APPS}" system --set bare --files flea --browser none --dock-style spacedock --dry-run 2>&1)"
grep -q '\[dry-run\] obuntu-spacedock install --system' <<<"${out_sd_sys}" \
  && pass "obuntu-apps-setup install-system pre-installs SpaceDock system-wide when selected" || fail "SpaceDock system plan: ${out_sd_sys}"

printf 'SET=bare\nFILES=flea\nBROWSER=none\nADDONS=\nASKED=installer\nDOCK_STYLE=spacedock\n' > "${OBUNTU_SETUP_CHOICES}"
out_sd_usr="$(XDG_DATA_HOME="${WORK}/data" XDG_STATE_HOME="${WORK}/state-sd" XDG_CONFIG_HOME="${WORK}/config-sd" \
  bash "${APPS}" user-steps --dry-run 2>&1)"
grep -q '\[dry-run\] obuntu-dock set style spacedock' <<<"${out_sd_usr}" \
  && grep -q '\[dry-run\] obuntu-dock set previews on' <<<"${out_sd_usr}" \
  && pass "obuntu-apps-setup user-steps enables SpaceDock + live window previews" || fail "SpaceDock user-steps plan: ${out_sd_usr}"

echo "--- Live ISO graphical boot (cage offline-only, GRUB, launch.sh, pre-seed) ---"
sh -n "${ROOT_DIR}/iso/installer/launch.sh" && pass "iso/installer/launch.sh parses" || fail "launch.sh syntax"
# The live system mounts /run noexec: programs staged there never start, which silently gave everyone
# the bare text prompts instead of the graphical wizard.
for f in launch.sh obuntu-installer-gui; do
  grep -q '^RUN_DIR="${OBUNTU_RUN_DIR:-/var/lib/obuntu-installer}"' "${ROOT_DIR}/iso/installer/${f}" \
    && pass "${f} stages programs outside /run" || fail "${f}: RUN_DIR must not be on a noexec mount such as /run"
done
bash -n "${ROOT_DIR}/iso/installer/obuntu-installer-gui" && pass "iso/installer/obuntu-installer-gui parses" || fail "obuntu-installer-gui syntax"
grep -qx 'cage' <<<"$(bash "${PROV}" --print-packages amd64 all live-gui)" \
  && grep -qx 'cage' <<<"$(bash "${PROV}" --print-packages amd64 all all)" \
  && ! grep -qx 'cage' <<<"$(bash "${PROV}" --print-packages amd64 all core)" \
  && pass "cage is bundled ONLY in ISO offline pool (live-gui), never in target core" \
  || fail "cage tier mismatch in --print-packages"
for p in quickshell qt6-wayland python3; do
  grep -qx "$p" <<<"$(bash "${PROV}" --print-packages amd64 all core)" \
    || fail "ISO offline pool missing ${p}"
done
pass "quickshell, qt6-wayland & python3 present for offline live ISO GUI"
grep -q 'Install Obuntu (Graphical Setup — Ubuntu 26.04.1 LTS + Hyprland + LUKS2 + CE+)' "${ROOT_DIR}/iso/grub/grub.cfg" \
  && grep -q 'obuntu.installer=tui' "${ROOT_DIR}/iso/grub/grub.cfg" \
  && grep -q 'obuntu.installer=classic' "${ROOT_DIR}/iso/grub/grub.cfg" \
  && pass "iso/grub/grub.cfg has Graphical default, TUI, and Classic entries" \
  || fail "iso/grub/grub.cfg missing expected entries"
mkdir -p "${WORK}/preseed-home" "${WORK}/preseed-skel"
printf 'SET=bare\nFILES=flea\nBROWSER=none\nADDONS=\nASKED=installer\nWINDOW_LAYOUT=stacked\nTHEME=obuntu-spacedock-dark\nDOCK_STYLE=spacedock\nBAR_STYLE=minimal\n' > "${OBUNTU_SETUP_CHOICES}"
out_preseed="$(OBUNTU_PRESEED_HOMES="${WORK}/preseed-home" OBUNTU_SKEL_DIR="${WORK}/preseed-skel" \
  bash "${APPS}" install-system --dry-run 2>&1)"
grep -q 'pre-seed .*: window-layout=stacked' <<<"${out_preseed}" \
  && grep -q 'pre-seed .*: dock-style=spacedock (previews=on)' <<<"${out_preseed}" \
  && grep -q 'pre-seed .*: bar-style=minimal' <<<"${out_preseed}" \
  && grep -q 'pre-seed .*: theme=obuntu-spacedock-dark' <<<"${out_preseed}" \
  && grep -q 'pre-seed .*: apps-setup-asked' <<<"${out_preseed}" \
  && pass "install-system plans user & skel pre-seeding for first boot" || fail "pre-seed plan: ${out_preseed}"

echo "--- No-desktop edition ---"
export OBUNTU_EDITION=server
for want in 1 2; do   # remote sign-in: yes, then no
  cp "${ROOT_DIR}/iso/autoinstall/user-data" "${WORK}/autoinstall.yaml"
  # welcome, keyboard, time zone, name, username, hostname, password x2, disk, encryption, filesystem, remote sign-in, review, ERASE
  printf '%s\n' 1 "" 1 London 1 "Test User" "" my-box secret123 secret123 1 1 1 "${want}" 1 ERASE >"${WORK}/answers"
  run_installer "${WORK}/answers"
  python3 - "${WORK}/autoinstall.yaml" "${want}" <<'PY' || fail "no-desktop install plan"
import sys, yaml
cfg = yaml.safe_load(open(sys.argv[1]))["autoinstall"]
on = sys.argv[2] == "1"
assert cfg["ssh"] == {"install-server": on, "allow-pw": on}, cfg["ssh"]
assert cfg["source"]["search_drivers"] is False
assert not any("setup-choices" in str(c) for c in cfg["late-commands"]), "asked about desktop apps"
assert any("/cdrom/obuntu-edition" in str(c) for c in cfg["late-commands"])
assert cfg["identity"]["username"] and cfg["storage"]["layout"]["password"]
PY
  ! grep -qiE 'web browser|file manager|dock' "${WORK}/out.txt" || fail "no-desktop installer asked a desktop question"
done
unset OBUNTU_EDITION
pass "asks about remote sign-in instead of apps, and only turns SSH on when told to"

server="$(bash "${PROV}" --print-packages amd64 all server)"
for p in hyprland quickshell greetd pipewire ghostty obuntu-desktop obuntu-workstation network-manager mesa-vulkan-drivers; do
  ! grep -qx "${p}" <<<"${server}" || fail "no-desktop edition would install ${p}"
done
for p in obuntu-core obuntu-security obuntu-ai ufw apparmor fail2ban unattended-upgrades wpasupplicant cpio netplan.io netplan-generator; do
  grep -qx "${p}" <<<"${server}" || fail "no-desktop edition is missing ${p}"
done
pass "installs the security and command-line set, and nothing from the desktop"
python3 - "${PROV}" <<'PY' || fail "no-desktop clean-up order"
import sys
s = open(sys.argv[1]).read()
keep, install = s.index("apt-mark manual netplan.io"), s.index('"${PKGS[@]}"; then')
clean = s.index("apt-get autoremove --purge -y", install)
assert keep < install < clean < s.index("command -v netplan"), "netplan must survive, and clean-up must follow the install"
PY
grep -q '== server ]] && PURGE_PATTERNS+=(snapd)' "${PROV}" || fail "the no-desktop edition keeps Ubuntu's snaps"
pass "keeps netplan, and cleans up only after its packages are installed"

NET="${ROOT_DIR}/overlay/usr/local/lib/obuntu/sh/server-network.sh"
net() { mkdir -p "${WORK}/$1/netplan" "${WORK}/$1/cloud"; PATH="${WORK}/nosystemctl:${PATH}" NETPLAN_DIR="${WORK}/$1/netplan" CLOUD_DIR="${WORK}/$1/cloud" bash "${NET}" >/dev/null || fail "server-network.sh ($1)"; }
mkdir -p "${WORK}/nosystemctl" "${WORK}/n1/cloud" "${WORK}/n2/netplan"
printf '#!/bin/sh\nexit 0\n' >"${WORK}/nosystemctl/systemctl"; chmod +x "${WORK}/nosystemctl/systemctl"
printf 'network:\n  version: 2\n  wifis:\n    wlan0:\n      dhcp4: true\n      access-points: {Home: {password: hunter22}}\n' >"${WORK}/n1/cloud/90-installer-network.cfg"
printf 'network:\n  version: 2\n  ethernets: {eno1: {addresses: [10.0.0.5/24]}}\n' >"${WORK}/n2/netplan/00-installer-config.yaml"
net n1; net n2; net n3
python3 - "${WORK}" <<'PY' || fail "network settings after cloud-init goes"
import os, sys, yaml
w = sys.argv[1]
load = lambda p: yaml.safe_load(open(p))["network"]
wifi = f"{w}/n1/netplan/50-obuntu.yaml"
assert load(wifi)["wifis"]["wlan0"]["access-points"]["Home"]["password"] == "hunter22"
assert load(wifi)["renderer"] == "networkd"
assert os.stat(wifi).st_mode & 0o077 == 0, "Wi-Fi password readable by others"
assert os.listdir(f"{w}/n2/netplan") == ["00-installer-config.yaml"], "a fixed address must be kept as it is"
assert load(f"{w}/n3/netplan/50-obuntu.yaml")["ethernets"]["wired"]["dhcp4"] is True
PY
pass "keeps Wi-Fi and fixed addresses from the installer, and falls back to DHCP"
for f in grub.cfg grub-server.cfg grub-netinstall.cfg; do grep -q 'subiquity-storage-version=2' "${ROOT_DIR}/iso/grub/${f}" || fail "${f}"; done
! grep -qiE 'hyprland|graphical' "${ROOT_DIR}/iso/grub/grub-server.cfg" || fail "grub-server.cfg mentions the desktop"
mkdir -p "${WORK}/isoroot"; echo server >"${WORK}/isoroot/obuntu-edition"
grep -q 'obuntu-edition' "${ROOT_DIR}/iso/installer/launch.sh" && pass "boot menu and launcher use the text installer" || fail "launch.sh ignores the edition"
echo "--- fail2ban can really block ---"
# Its bans run `nft`; the package that has it is only a recommendation, which Obuntu never installs.
grep -qx nftables <<<"$(bash "${ROOT_DIR}/scripts/install-obuntu-overlay.sh" --print-packages amd64 all core)" || fail "installs fail2ban without nftables"
grep -qE '^ +"depends": "bash, .*nftables' "${ROOT_DIR}/scripts/build-obuntu-debs.sh" || fail "obuntu-core must bring nftables to machines already installed"
for f in obuntu-customize.sh obuntu-repair.sh; do grep -q 'fail2ban nftables' "${ROOT_DIR}/scripts/${f}" || fail "${f}: no nftables"; done
pass "nftables comes with fail2ban everywhere"

echo "--- Small netinstall ISO ---"
python3 - "${ROOT_DIR}" <<'PY' || fail "netinstall ISO"
import re, sys, yaml
root = sys.argv[1]
read = lambda p: open(f"{root}/{p}").read()
for line in re.findall(r"^\s*linux .*", read("iso/grub/grub-netinstall.cfg"), re.M):
    before, _, after = line.partition("---")
    assert "modprobe.blacklist=amdgpu,radeon,nouveau,i915,xe" in before and "blacklist" not in after, f"graphics drivers: only the installer goes without: {line}"
late = [str(c) for c in yaml.safe_load(read("iso/autoinstall/user-data"))["autoinstall"]["late-commands"]]
copy = next(i for i, c in enumerate(late) if "/cdrom/obuntu-netinstall" in c)
assert "/target/var/lib/obuntu/reinstall-packages" in late[copy]
assert copy < next(i for i, c in enumerate(late) if "install-obuntu-overlay.sh /tmp" in c), "the list must be there first"
prov = read("scripts/install-obuntu-overlay.sh")
refuse, purge = prov.index("this small Obuntu image downloads"), prov.index("[obuntu 1/7]")
restore, install = prov.index("--reinstall"), prov.index('"${PKGS[@]}"; then')
assert refuse < purge < restore < install, "check the internet first, restore firmware before anything builds on it"
drop = re.search(r"DROP=\((.*?)\)", read("scripts/slim-iso-base.sh"), re.S)[1].split()
for word in ("wireless", "realtek", "mediatek", "broadcom", "qlogic"):
    assert not any(word in p for p in drop), f"{word} firmware is needed to get online"
assert "linux-firmware-misc" not in drop
PY
grep -q 'obuntu-netinstall' "${ROOT_DIR}/iso/installer/launch.sh" || fail "launch.sh would start the graphical wizard"
pass "keeps network firmware, restores the rest, and needs the internet before it changes anything"
mkdir -p "${WORK}/fakedpkg"
cat >"${WORK}/fakedpkg/dpkg" <<'EOF'
#!/bin/bash
# "whole" is complete; any other package is missing thousands of files, as in the small ISO
[[ "$2" == whole ]] && exit 0
for i in {1..20000}; do echo "missing     /usr/lib/firmware/$2/file-$i.bin.zst"; done
exit 1
EOF
chmod +x "${WORK}/fakedpkg/dpkg"; printf '%s\n' gpu whole sound >"${WORK}/reinstall"
found="$(sed -n '/^incomplete_packages() {/,/^}/p' "${PROV}" | PATH="${WORK}/fakedpkg:${PATH}" REINSTALL_LIST="${WORK}/reinstall" bash -c 'set -euo pipefail; source /dev/stdin; incomplete_packages' | tr '\n' ' ')"
[[ "${found}" == "gpu sound " ]] && pass "finds every package with files left out" || fail "incomplete packages: ${found}"


echo "=== GUIDED INSTALLER TESTS PASSED ==="
