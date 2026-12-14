#!/usr/bin/env python3
"""
Generate the Obuntu-Cursor Xcursor theme by recolouring official Ubuntu's
Bibata-Modern-Classic cursors into Obuntu's palette (#2340e8 cobalt body,
#ffffff crisp edge for dark/light readability, #c8f560 lime accents on
busy/watch/spinner frames).

Zero third-party Python dependencies (pure stdlib). Preserves every cursor size,
hotspot, animation delay, alpha channel, antialiasing, and symlink cleanly.
"""
import argparse
import os
import pathlib
import shutil
import struct
import sys

XCUR_MAGIC = b"Xcur"
IMAGE_TYPE = 0xFFFD0002

# Obuntu brand palette
OBUNTU_BLUE = (0x23, 0x40, 0xE8)       # #2340e8 — primary Obuntu cobalt
OBUNTU_BLUE_DARK = (0x15, 0x26, 0x8F)  # #15268f — subtle shadow/depth
OBUNTU_LIME = (0xC8, 0xF5, 0x60)       # #c8f560 — Obuntu tile accent
OBUNTU_WHITE = (0xFF, 0xFF, 0xFF)      # #ffffff — high-contrast outline


def recolor_pixel(a: int, r: int, g: int, b: int, is_spinner: bool) -> tuple[int, int, int, int]:
    """Recolour a premultiplied ARGB32 Bibata pixel into Obuntu colours."""
    if a == 0:
        return 0, 0, 0, 0

    # Un-premultiply to straight RGB [0..255]
    inv = 255.0 / a
    sr = min(255.0, r * inv)
    sg = min(255.0, g * inv)
    sb = min(255.0, b * inv)

    mx = max(sr, sg, sb)
    mn = min(sr, sg, sb)
    sat = (mx - mn) / mx if mx > 1.0 else 0.0
    lum = (0.299 * sr + 0.587 * sg + 0.114 * sb) / 255.0

    # Bibata-Modern-Classic uses:
    # - saturated blues/yellows/greens on watch/left_ptr_watch/copy/dnd/no-drop
    # - dark grey/black body (low lum, low sat)
    # - crisp white outline (high lum, low sat)
    if sat > 0.28:
        # Preserve red danger indicators (no-drop/not-allowed); map blue/teal/yellow accents to Obuntu brand
        if sr > sg * 1.45 and sr > sb * 1.45:
            nr, ng, nb = sr, sg, sb
        elif is_spinner and (sg > sr * 0.85 or sb > sr):
            # Spinner ring/dots: vibrant Obuntu lime + cobalt
            if lum > 0.45:
                nr, ng, nb = OBUNTU_LIME
            else:
                nr, ng, nb = OBUNTU_BLUE
        else:
            # Other colourful badges (copy/link/grab): Obuntu lime tint
            t = max(0.0, min(1.0, lum))
            nr = OBUNTU_BLUE[0] * (1.0 - t) + OBUNTU_LIME[0] * t
            ng = OBUNTU_BLUE[1] * (1.0 - t) + OBUNTU_LIME[1] * t
            nb = OBUNTU_BLUE[2] * (1.0 - t) + OBUNTU_LIME[2] * t
    else:
        # Neutral ramp: map black body (0.0) -> Obuntu blue (#2340e8),
        # keep white outline (1.0) -> crisp white (#ffffff) with smooth AA blend!
        # Subtle shadow pixels (very low alpha) stay dark blue shadow so drop shadow looks clean.
        if a < 110 and lum < 0.25:
            nr, ng, nb = OBUNTU_BLUE_DARK
        else:
            # Smooth curve: keep body rich Obuntu cobalt up to lum=0.25, blend cleanly to white edge
            t = max(0.0, min(1.0, (lum - 0.12) / 0.88))
            t_smooth = t * t * (3.0 - 2.0 * t)
            nr = OBUNTU_BLUE[0] * (1.0 - t_smooth) + OBUNTU_WHITE[0] * t_smooth
            ng = OBUNTU_BLUE[1] * (1.0 - t_smooth) + OBUNTU_WHITE[1] * t_smooth
            nb = OBUNTU_BLUE[2] * (1.0 - t_smooth) + OBUNTU_WHITE[2] * t_smooth

    # Re-premultiply cleanly
    af = a / 255.0
    pr = min(a, max(0, int(round(nr * af))))
    pg = min(a, max(0, int(round(ng * af))))
    pb = min(a, max(0, int(round(nb * af))))
    return a, pr, pg, pb


def recolor_xcursor_bytes(data: bytes, name: str) -> bytes:
    if len(data) < 16 or data[:4] != XCUR_MAGIC:
        return data

    out = bytearray(data)
    header_size, _version, ntoc = struct.unpack_from("<III", data, 4)
    is_spinner = any(k in name for k in ("watch", "wait", "progress", "loading"))

    for i in range(ntoc):
        toc_off = header_size + i * 12
        ctype, _subtype, pos = struct.unpack_from("<III", data, toc_off)
        if ctype != IMAGE_TYPE:
            continue
        # Image chunk header: size(36), type, subtype, version, width, height, xhot, yhot, delay
        ch_size, _ct, _cs, _cv, w, h, _xh, _yh, _delay = struct.unpack_from("<IIIIIIIII", data, pos)
        pix_off = pos + ch_size
        npix = w * h
        for p in range(npix):
            off = pix_off + p * 4
            b, g, r, a = out[off], out[off + 1], out[off + 2], out[off + 3]
            na, nr, ng, nb = recolor_pixel(a, r, g, b, is_spinner)
            out[off] = nb
            out[off + 1] = ng
            out[off + 2] = nr
            out[off + 3] = na
    return bytes(out)


def build_theme(src_dir: pathlib.Path, dst_dir: pathlib.Path):
    src_cursors = src_dir / "cursors"
    if not src_cursors.is_dir():
        raise SystemExit(f"Source Bibata cursor directory not found: {src_cursors}")

    dst_cursors = dst_dir / "cursors"
    if dst_dir.exists():
        shutil.rmtree(dst_dir)
    dst_cursors.mkdir(parents=True, exist_ok=True)

    count_files = 0
    count_links = 0
    for entry in sorted(src_cursors.iterdir()):
        target = dst_cursors / entry.name
        if entry.is_symlink():
            os.symlink(os.readlink(entry), target)
            count_links += 1
        elif entry.is_file():
            raw = entry.read_bytes()
            target.write_bytes(recolor_xcursor_bytes(raw, entry.name))
            count_files += 1

    (dst_dir / "index.theme").write_text(
        "[Icon Theme]\n"
        "Name=Obuntu-Cursor\n"
        "Comment=Bibata Modern cursor theme recoloured in Obuntu cobalt & lime.\n"
        'Inherits="hicolor"\n'
    )
    (dst_dir / "cursor.theme").write_text(
        "[Icon Theme]\n"
        'Inherits="Obuntu-Cursor"\n'
    )
    print(f"Built Obuntu-Cursor at {dst_dir} ({count_files} cursors recoloured, {count_links} symlinks preserved)")


def main():
    p = argparse.ArgumentParser(description="Build Obuntu-Cursor from official Bibata-Modern-Classic")
    p.add_argument("--src", default="/usr/share/icons/Bibata-Modern-Classic")
    p.add_argument("--dst", default="/usr/share/icons/Obuntu-Cursor")
    args = p.parse_args()
    build_theme(pathlib.Path(args.src), pathlib.Path(args.dst))


if __name__ == "__main__":
    main()
