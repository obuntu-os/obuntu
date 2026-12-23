#!/usr/bin/env bash
# Makes the small base system for the netinstall ISO. Runs inside the build container (build-iso.sh).
# Usage: slim-iso-base.sh UBUNTU_ISO OUT_DIR
#
# Ubuntu's base carries firmware for every device there is, about half of the whole ISO. The text
# installer only needs what gets it online, so the rest is left out here. The packages stay registered:
# OUT_DIR/obuntu-netinstall lists them, and install-obuntu-overlay.sh downloads them again from Ubuntu
# on the new system. Everything else in the base is untouched.
set -euo pipefail
ISO="$1"; OUT="$2"
LAYER=ubuntu-server-minimal.squashfs
# Kept: Wi-Fi and Ethernet (intel-wireless, realtek, mediatek, broadcom, marvell-wireless, qualcomm-wireless,
# qlogic, misc). Left out: graphics, sound, phone chips, data-centre switches.
DROP=(
  linux-firmware-amd-graphics linux-firmware-intel-graphics linux-firmware-nvidia-graphics
  linux-firmware-qualcomm-graphics linux-firmware-qualcomm-misc linux-firmware-intel-misc
  linux-firmware-marvell-prestera linux-firmware-mellanox-spectrum linux-firmware-netronome
  firmware-sof-signed
)
mkdir -p "${OUT}"
work="$(mktemp -d)"   # inside the throwaway build container
xorriso -osirrox on -indev "${ISO}" -extract "/casper/${LAYER}" "${work}/in.squashfs" >/dev/null 2>&1

# Device files need real root to unpack; hand them to mksquashfs as definitions instead.
unsquashfs -lln "${work}/in.squashfs" | python3 -c '
import re, sys
special = open(sys.argv[1], "w"); names = open(sys.argv[2], "w")
for line in sys.stdin:
    m = re.match(r"([cb])([rwxsStT-]{9})\s+(\d+)/(\d+)\s+(\d+),\s*(\d+)\s+\S+\s+\S+\s+squashfs-root/(.+)$", line.rstrip("\n"))
    if not m: continue
    kind, perm, uid, gid, major, minor, path = m.groups()
    if re.search(r"[sStT]", perm): sys.exit(f"unexpected mode on {path}")
    mode = "".join(str(sum(b for c, b in zip(perm[i:i+3], (4, 2, 1)) if c != "-")) for i in (0, 3, 6))
    special.write(f"{path} {kind} {mode} {uid} {gid} {major} {minor}\n"); names.write(path + "\n")
' "${work}/special" "${work}/special-names"
mapfile -t special < "${work}/special-names"
unsquashfs -q -n -d "${work}/root" -excludes "${work}/in.squashfs" "${special[@]}"

python3 - "${work}/root" "${OUT}/obuntu-netinstall" "${DROP[@]}" <<'PY'
import os, sys
root, out, *packages = sys.argv[1:]
left_out = []
for pkg in packages:
    listing = f"{root}/var/lib/dpkg/info/{pkg}.list"
    if not os.path.exists(listing):
        print(f"[netinstall] {pkg} is not in this base; nothing to leave out")
        continue
    for path in open(listing).read().split("\n"):
        if path.startswith("/lib/firmware/"):
            path = "/usr" + path
        full = root + path
        if path.startswith("/usr/lib/firmware/") and (os.path.islink(full) or os.path.isfile(full)):
            os.remove(full)
    left_out.append(pkg)
if not left_out:
    sys.exit("ERROR: found none of the firmware packages to leave out")
open(out, "w").write("\n".join(left_out) + "\n")
PY

mksquashfs "${work}/root" "${OUT}/${LAYER}" -comp xz -b 131072 -noappend -no-progress -quiet \
  -processors "${SQUASH_JOBS:-$(nproc)}" -pf "${work}/special"
echo "[netinstall] base: $(stat -c%s "${work}/in.squashfs") -> $(stat -c%s "${OUT}/${LAYER}") bytes; $(wc -l < "${OUT}/obuntu-netinstall") packages download during the install"
