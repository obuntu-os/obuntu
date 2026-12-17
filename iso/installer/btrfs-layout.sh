#!/bin/sh
# Obuntu guided installer, Btrfs option: turn the freshly formatted Btrfs root into the
# snapshot layout, then put the target back so the rest of the install runs inside it.
#
#   top level (subvolid 5)
#     @            /            (default subvolume; GRUB boots it with rootflags=subvol=@)
#     @home        /home
#     @snapshots   /.snapshots  (obuntu-rollback keeps its snapshots here)
#
# Run by subiquity as the first late-command, while /target is the top-level volume
# (with /boot and /boot/efi mounted below it). Nothing is unmounted: @ is mounted on top. /boot stays a separate ext4 partition,
# so GRUB never has to read an encrypted or Btrfs volume.
#
#   btrfs-layout.sh [TARGET]      TARGET defaults to /target
set -eu
T="${1:-/target}"
# Every step to the console too: subiquity sends late-command output to its journal only
[ -w /dev/console ] && exec 2>/dev/console && set -x

fstype="$(findmnt -no FSTYPE "$T" 2>/dev/null || true)"
[ "$fstype" = btrfs ] || { echo "btrfs-layout: $T is ${fstype:-not mounted}, not btrfs; nothing to do"; exit 0; }
if btrfs subvolume show "$T/@" >/dev/null 2>&1; then
  echo "btrfs-layout: $T/@ already exists; nothing to do"; exit 0
fi
dev="$(findmnt -no SOURCE "$T" | sed 's/\[.*\]$//')"
uuid="$(blkid -s UUID -o value "$dev")"
[ -n "$uuid" ] || { echo "btrfs-layout: no UUID for $dev" >&2; exit 1; }

# What is mounted below the target (normally /boot and /boot/efi), to mount again later
mounts="$(findmnt -rn -o TARGET,SOURCE,FSTYPE,OPTIONS -R "$T" | awk -v t="$T" '$1 != t')"

# 1. Subvolumes. A snapshot of the top level holds the whole installed system (not the
#    other filesystems mounted below it), so nothing is copied.
btrfs subvolume snapshot "$T" "$T/@"
btrfs subvolume create "$T/@home"
btrfs subvolume create "$T/@snapshots"
if [ -d "$T/@/home" ]; then
  cp -a --reflink=auto "$T/@/home/." "$T/@home/"
  find "$T/@/home" -mindepth 1 -maxdepth 1 -exec rm -rf {} +
fi
mkdir -p "$T/@/home" "$T/@/.snapshots"

# 2. fstab: / comes from the kernel command line (rootflags=subvol=@) and the default
#    subvolume, so its line keeps no subvol= (a snapshot booted from the menu would
#    otherwise be remounted as @). /home and /.snapshots are named subvolumes.
# A swap file can't live in a subvolume that has snapshots (Btrfs refuses to activate it),
# and snapper snapshots @: Obuntu's ZRAM swap is used instead.
fs="$T/@/etc/fstab"
if [ -f "$fs" ]; then
  awk '$3 != "swap" || $1 !~ /^\/(swap\.img|swapfile)$/' "$fs" > "$fs.new" && mv "$fs.new" "$fs"
  rm -f "$T/@/swap.img" "$T/@/swapfile"
  awk '$2 == "/" && $3 == "btrfs" && $4 !~ /compress/ { $4 = $4 ",compress=zstd:1" } { print }' "$fs" > "$fs.new" && mv "$fs.new" "$fs"
  grep -q '[[:space:]]/home[[:space:]]' "$fs" || \
    echo "UUID=$uuid /home btrfs defaults,compress=zstd:1,subvol=/@home 0 0" >> "$fs"
  grep -q '[[:space:]]/\.snapshots[[:space:]]' "$fs" || \
    echo "UUID=$uuid /.snapshots btrfs defaults,compress=zstd:1,subvol=/@snapshots 0 0" >> "$fs"
fi

# 3. Empty the top level except the subvolumes (never through a mountpoint: /boot, /boot/efi
#    and anything the installer mounted below /target stay as they are), make @ the default.
for e in "$T"/* "$T"/.[!.]*; do
  [ -e "$e" ] || continue
  case "${e##*/}" in @|@home|@snapshots) continue ;; esac
  if mountpoint -q "$e"; then continue; fi
  rm -rf --one-file-system "$e" 2>/dev/null || true
done
id="$(btrfs subvolume show "$T/@" | awk '/Subvolume ID:/ {print $3}')"
btrfs subvolume set-default "$id" "$T"

# 4. Point the target at @ without unmounting anything (the installer keeps mounts below
#    /target busy): mount @ on top of /target, then what belongs below it, again on top.
# (mount refuses the same device on the same path twice, hence the staging mount + bind)
STAGE=/run/obuntu-btrfs-root
mkdir -p "$STAGE"
mount -o subvol=@,compress=zstd:1 "$dev" "$STAGE"
mount --bind "$STAGE" "$T"
mount -o subvol=@home,compress=zstd:1 "$dev" "$T/home"
mount -o subvol=@snapshots "$dev" "$T/.snapshots"
printf '%s\n' "$mounts" | while read -r mp src fst opts; do
  [ -n "$mp" ] || continue
  case "$fst" in btrfs) continue ;; esac
  case "$mp" in "$T"/boot|"$T"/boot/*) ;; *) continue ;; esac
  mkdir -p "$mp"
  mount -t "$fst" -o "$opts" "$src" "$mp"
done
findmnt -R "$T" > /dev/console 2>&1 || true
echo "btrfs-layout: @, @home and @snapshots on $dev (UUID $uuid); @ is the default subvolume"
