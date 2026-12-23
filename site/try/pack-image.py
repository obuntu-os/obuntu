#!/usr/bin/env python3
"""Pack the browser preview's root folder into a compressed erofs image, start-up files first.

    pack-image.py ROOT LIST OUT.erofs BIN_DIR NAME IMAGE_ID

LIST is first-files.txt. BIN_DIR has unkernel's patched mkfs.erofs, dump.erofs and fsck.erofs: with them the folders and
the listed files come first, in this order. The header in the image's first bytes tells unkernel how far to read ahead:
at once up to the end of the "terminal" part, and to the end of the "desktop" part once something in it is used
(format: unkernel js/core/distro.ts). Run as root, so owners and permissions are kept.
"""
import glob
import os
import re
import struct
import subprocess
import sys
import tarfile

MIB = 1 << 20
LEVEL = 9     # zstd; 15 saves about 3 % and takes several times as long


def listed(root, path):
    parts, part = {"terminal": [], "desktop": []}, None
    for line in open(path, encoding="utf-8"):
        line = line.rstrip("\n")
        if line.startswith("["):
            part = parts[line.strip("[]")]
        elif line and not line.startswith("#"):
            hits = [line] if os.path.isfile(f"{root}/{line}") else sorted(
                p[len(root) + 1:] for p in glob.glob(f"{root}/" + re.sub(r"\d+", "*", glob.escape(line))))
            part += [p for p in hits if os.path.isfile(f"{root}/{p}") and not os.path.islink(f"{root}/{p}")]
    return parts


def write_tar(root, first, out):
    """Every entry of ROOT; the files in `first` come before all others. Names of one file after its first are links."""
    names = []
    for folder, dirs, files in os.walk(root):
        dirs.sort()
        rel = os.path.relpath(folder, root)
        names += [os.path.normpath(f"{rel}/{n}") for n in sorted(dirs) + sorted(files)]
    ahead = set(first)
    with tarfile.open(out, "w", format=tarfile.PAX_FORMAT) as tar:
        for name in first + [n for n in names if n not in ahead]:
            info = tar.gettarinfo(f"{root}/{name}", name)     # hard links: tarfile remembers inodes
            info.uname = info.gname = ""
            if info.isreg():
                with open(f"{root}/{name}", "rb") as f:
                    tar.addfile(info, f)
            else:
                tar.addfile(info)


def data_end(tool, image, files, skip):
    """Where the data of the last of `files` that has any after the folders' zone ends."""
    for name in reversed(files):
        text = subprocess.run([tool, f"--path=/{name}", "-e", image], capture_output=True, text=True).stdout
        ends = [int(m) for m in re.findall(r"^\s*\d+:.*\|.*:\s*\d+\.\.\s*(\d+) \|", text, re.M)]
        if ends and max(ends) > skip:
            return max(ends)
    sys.exit("pack-image: could not find where the start-up files end")


def main():
    root, lst, out, tools, name, image_id = sys.argv[1:]
    parts = listed(root, lst)
    terminal = list(dict.fromkeys(parts["terminal"]))
    desktop = [p for p in dict.fromkeys(parts["desktop"]) if p not in set(terminal)]
    if len(terminal) < 50 or len(desktop) < 200:
        sys.exit(f"pack-image: only {len(terminal)} + {len(desktop)} start-up files found; first-files.txt is out of date")
    seen, first = set(), []
    for p in terminal + desktop:                              # one name per file
        inode = os.stat(f"{root}/{p}").st_ino
        if inode not in seen:
            seen.add(inode)
            first.append(p)
    tar = out + ".tar"
    write_tar(root, first, tar)
    make = [f"{tools}/mkfs.erofs", "--quiet", "--tar=f", "-L", "kwroot", "-C131072", "-Efragments",
            "--sort=tar", f"--nofrag-first={len(first)}", "--MZ"]
    # How many blocks the folders need is only known afterwards: a quick run finds it, the real one gets a little more.
    blocks, level = 1, 1
    for _ in range(4):
        if os.path.exists(out):
            os.remove(out)
        run = subprocess.run([*make, f"-zzstd,level={level}", f"--MZ-front={blocks}", out, tar], capture_output=True, text=True)
        need = re.search(r"the metazone needs (\d+) blocks", run.stderr)
        if need:
            blocks, level = int(need[1]) * 21 // 20 + 4, LEVEL
        elif run.returncode:
            sys.exit(run.stderr)
        else:
            break
    else:
        sys.exit("pack-image: the folders' zone never fitted")
    os.remove(tar)
    zone, size = (blocks + 1) * 4096, os.path.getsize(out)
    kept = set(first)
    ahead = data_end(f"{tools}/dump.erofs", out, [p for p in terminal if p in kept], zone)
    warm = data_end(f"{tools}/dump.erofs", out, [p for p in desktop if p in kept], zone)
    up = lambda n: min(size, -(-n // MIB) * MIB)
    ahead, warm = up(ahead + MIB // 4), up(warm)
    head = struct.pack("<8sIIQQ32s64sQ", b"KWDISTRO", 1, 136, size, ahead, name.encode(), image_id.encode(), warm)
    with open(out, "r+b") as f:
        if f.read(1024).strip(b"\0"):
            sys.exit("pack-image: no room for the header")
        f.seek(0)
        f.write(head)
    subprocess.run([f"{tools}/fsck.erofs", out], check=True, stdout=subprocess.DEVNULL)
    print(f"{out}: {size / MIB:.0f} MiB; terminal {ahead / MIB:.0f} MiB, desktop to {warm / MIB:.0f} MiB, {len(first)} files first")


if __name__ == "__main__":
    main()
