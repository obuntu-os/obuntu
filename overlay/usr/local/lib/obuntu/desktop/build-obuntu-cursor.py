#!/usr/bin/env python3
"""
Generate Obuntu's selectable Xcursor themes (zero binary bloat in git, pure Python stdlib + rsvg-convert):
  1. Obuntu-Cursor-Drop        : Default (dark themes) — exact open-tip hollow mint-teal -> sky -> cobalt
                                 droplet set (18 crisp SVG-rendered cursors at 24/32/48px + animated spinners)
  2. Obuntu-Cursor-Drop-Light  : Default (light themes) — deep teal -> cobalt -> navy open-tip droplet set
  3. Obuntu-Cursor-White       : Bibata crisp white body, dark obsidian outline, cobalt/lime accents
  4. Obuntu-Cursor-Black       : Bibata jet-black body, crisp white outline, cobalt/lime accents
  5. Obuntu-Cursor-Cobalt      : Bibata Obuntu cobalt (#2340e8) body, crisp white outline, lime accents
"""
import argparse
import math
import os
import pathlib
import shutil
import struct
import subprocess
import tempfile
import zlib

XCUR_MAGIC = b"Xcur"
IMAGE_TYPE = 0xFFFD0002

OBUNTU_BLUE = (0x23, 0x40, 0xE8)
OBUNTU_BLUE_DARK = (0x15, 0x26, 0x8F)
OBUNTU_LIME = (0xC8, 0xF5, 0x60)
OBUNTU_WHITE = (0xF8, 0xFA, 0xFC)
OBUNTU_BLACK = (0x0B, 0x0F, 0x17)
OBUNTU_EDGE_DARK = (0x0D, 0x15, 0x2B)

BIBATA_VARIANTS = {
    "white": {
        "name": "Obuntu-Cursor-White",
        "comment": "Crisp white Obuntu Bibata cursor with dark obsidian outline and cobalt/lime accents.",
        "body": OBUNTU_WHITE,
        "edge": OBUNTU_EDGE_DARK,
        "shadow": (0x08, 0x0C, 0x18),
    },
    "black": {
        "name": "Obuntu-Cursor-Black",
        "comment": "Jet-black Obuntu Bibata cursor with crisp white outline and cobalt/lime accents.",
        "body": OBUNTU_BLACK,
        "edge": (0xFF, 0xFF, 0xFF),
        "shadow": (0x08, 0x0C, 0x18),
    },
    "cobalt": {
        "name": "Obuntu-Cursor-Cobalt",
        "comment": "Obuntu cobalt (#2340e8) Bibata cursor with crisp white outline and lime accents.",
        "body": OBUNTU_BLUE,
        "edge": (0xFF, 0xFF, 0xFF),
        "shadow": OBUNTU_BLUE_DARK,
    },
}


# ---------------- Bibata Xcursor recolouring ----------------
def recolor_pixel(a: int, r: int, g: int, b: int, is_spinner: bool, spec: dict) -> tuple[int, int, int, int]:
    if a == 0:
        return 0, 0, 0, 0
    inv = 255.0 / a
    sr, sg, sb = min(255.0, r * inv), min(255.0, g * inv), min(255.0, b * inv)
    mx, mn = max(sr, sg, sb), min(sr, sg, sb)
    sat = (mx - mn) / mx if mx > 1.0 else 0.0
    lum = (0.299 * sr + 0.587 * sg + 0.114 * sb) / 255.0

    if sat > 0.28:
        if sr > sg * 1.45 and sr > sb * 1.45:
            nr, ng, nb = sr, sg, sb
        elif is_spinner and (sg > sr * 0.85 or sb > sr):
            nr, ng, nb = OBUNTU_LIME if lum > 0.45 else OBUNTU_BLUE
        else:
            t = max(0.0, min(1.0, lum))
            nr = OBUNTU_BLUE[0] * (1.0 - t) + OBUNTU_LIME[0] * t
            ng = OBUNTU_BLUE[1] * (1.0 - t) + OBUNTU_LIME[1] * t
            nb = OBUNTU_BLUE[2] * (1.0 - t) + OBUNTU_LIME[2] * t
    else:
        body, edge = spec["body"], spec["edge"]
        if a < 110 and lum < 0.30:
            nr, ng, nb = spec["shadow"]
        else:
            t = max(0.0, min(1.0, (lum - 0.12) / 0.88))
            t_s = t * t * (3.0 - 2.0 * t)
            nr = body[0] * (1.0 - t_s) + edge[0] * t_s
            ng = body[1] * (1.0 - t_s) + edge[1] * t_s
            nb = body[2] * (1.0 - t_s) + edge[2] * t_s

    af = a / 255.0
    return (
        a,
        min(a, max(0, int(round(nr * af)))),
        min(a, max(0, int(round(ng * af)))),
        min(a, max(0, int(round(nb * af)))),
    )


def recolor_xcursor_bytes(data: bytes, name: str, spec: dict) -> bytes:
    if len(data) < 16 or data[:4] != XCUR_MAGIC:
        return data
    out = bytearray(data)
    header_size, _version, ntoc = struct.unpack_from("<III", data, 4)
    is_spinner = any(k in name for k in ("watch", "wait", "progress", "loading"))
    for i in range(ntoc):
        ctype, _subtype, pos = struct.unpack_from("<III", data, header_size + i * 12)
        if ctype != IMAGE_TYPE:
            continue
        ch_size, _ct, _cs, _cv, w, h, _xh, _yh, _delay = struct.unpack_from("<IIIIIIIII", data, pos)
        pix_off = pos + ch_size
        for p in range(w * h):
            off = pix_off + p * 4
            b, g, r, a = out[off], out[off + 1], out[off + 2], out[off + 3]
            na, nr, ng, nb = recolor_pixel(a, r, g, b, is_spinner, spec)
            out[off], out[off + 1], out[off + 2], out[off + 3] = nb, ng, nr, na
    return bytes(out)


def build_bibata_variant(src_dir: pathlib.Path, out_base: pathlib.Path, variant_key: str):
    spec = BIBATA_VARIANTS[variant_key]
    src_cursors = src_dir / "cursors"
    if not src_cursors.is_dir():
        return
    dst_dir = out_base / spec["name"]
    dst_cursors = dst_dir / "cursors"
    if dst_dir.exists() or dst_dir.is_symlink():
        dst_dir.unlink() if dst_dir.is_symlink() else shutil.rmtree(dst_dir)
    dst_cursors.mkdir(parents=True, exist_ok=True)

    nfiles, nlinks = 0, 0
    for entry in sorted(src_cursors.iterdir()):
        target = dst_cursors / entry.name
        if entry.is_symlink():
            os.symlink(os.readlink(entry), target)
            nlinks += 1
        elif entry.is_file():
            target.write_bytes(recolor_xcursor_bytes(entry.read_bytes(), entry.name, spec))
            nfiles += 1

    (dst_dir / "index.theme").write_text(
        f'[Icon Theme]\nName={spec["name"]}\nComment={spec["comment"]}\nInherits="hicolor"\n'
    )
    (dst_dir / "cursor.theme").write_text(f'[Icon Theme]\nInherits="{spec["name"]}"\n')
    print(f"Built {spec['name']} ({nfiles} cursors, {nlinks} links)")


# ---------------- Pure-Python PNG -> Premultiplied BGRA Xcursor ----------------
def decode_rgba_png_to_premul_bgra(png_bytes: bytes) -> tuple[int, int, bytes]:
    """Decode standard 8-bit RGBA PNG (as output by rsvg-convert) to premultiplied BGRA for Xcursor."""
    assert png_bytes[:8] == b"\x89PNG\r\n\x1a\n"
    pos = 8
    w = h = 0
    idat = bytearray()
    while pos < len(png_bytes):
        length = struct.unpack_from(">I", png_bytes, pos)[0]
        ctype = png_bytes[pos + 4 : pos + 8]
        chunk = png_bytes[pos + 8 : pos + 8 + length]
        pos += 12 + length
        if ctype == b"IHDR":
            w, h, bit_depth, color_type = struct.unpack_from(">IIBB", chunk, 0)
            assert bit_depth == 8 and color_type == 6, f"Unsupported PNG format: bd={bit_depth} ct={color_type}"
        elif ctype == b"IDAT":
            idat.extend(chunk)
        elif ctype == b"IEND":
            break

    raw = zlib.decompress(bytes(idat))
    stride = w * 4
    recon = bytearray(h * stride)

    def paeth(a, b, c):
        p = a + b - c
        pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
        return a if (pa <= pb and pa <= pc) else (b if pb <= pc else c)

    src_off = 0
    for y in range(h):
        ftype = raw[src_off]
        src_off += 1
        row_off = y * stride
        prev_off = (y - 1) * stride
        for x in range(stride):
            v = raw[src_off + x]
            a = recon[row_off + x - 4] if x >= 4 else 0
            b = recon[prev_off + x] if y > 0 else 0
            c = recon[prev_off + x - 4] if (y > 0 and x >= 4) else 0
            if ftype == 1:
                v = (v + a) & 0xFF
            elif ftype == 2:
                v = (v + b) & 0xFF
            elif ftype == 3:
                v = (v + ((a + b) >> 1)) & 0xFF
            elif ftype == 4:
                v = (v + paeth(a, b, c)) & 0xFF
            recon[row_off + x] = v
        src_off += stride

    bgra = bytearray(w * h * 4)
    for i in range(0, w * h * 4, 4):
        r, g, b, a = recon[i], recon[i + 1], recon[i + 2], recon[i + 3]
        if a == 255:
            bgra[i], bgra[i + 1], bgra[i + 2], bgra[i + 3] = b, g, r, 255
        elif a > 0:
            af = a / 255.0
            bgra[i] = min(a, int(round(b * af)))
            bgra[i + 1] = min(a, int(round(g * af)))
            bgra[i + 2] = min(a, int(round(r * af)))
            bgra[i + 3] = a
    return w, h, bytes(bgra)


def write_xcursor_file(path: pathlib.Path, frames: list[tuple[int, int, int, int, int, bytes]]):
    ntoc = len(frames)
    header_size = 16
    pos = header_size + ntoc * 12
    tocs, chunks = [], []
    for w, h, xhot, yhot, delay, pixels in frames:
        tocs.append(struct.pack("<III", IMAGE_TYPE, w, pos))
        ch = struct.pack("<IIIIIIIII", 36, IMAGE_TYPE, w, 1, w, h, xhot, yhot, delay) + pixels
        chunks.append(ch)
        pos += len(ch)
    header = XCUR_MAGIC + struct.pack("<III", header_size, 0x00010000, ntoc)
    path.write_bytes(header + b"".join(tocs) + b"".join(chunks))


# Exact open-tip tilted hollow droplet SVG path matching Hyprland screenshot (48x48 viewBox, tip ~13,9)
DROPLET_PATH = (
    "M 16.5 9.2 "
    "C 24.5 13.5, 36.5 16.5, 37.5 27.0 "
    "C 38.5 36.2, 31.5 42.5, 23.0 42.0 "
    "C 14.2 41.5, 9.8 34.5, 11.2 24.5 "
    "C 12.0 18.8, 12.6 15.0, 12.3 11.2"
)


def drop_svg(kind: str, palette: dict, angle: int = 0) -> tuple[str, tuple[float, float]]:
    """Return (svg_string_48x48, (xhot_frac, yhot_frac)) for each desktop cursor role."""
    defs = f"""<defs>
      <linearGradient id="gMain" x1="85%" y1="5%" x2="15%" y2="95%">
        <stop offset="0%" stop-color="{palette['c0']}"/>
        <stop offset="52%" stop-color="{palette['c1']}"/>
        <stop offset="100%" stop-color="{palette['c2']}"/>
      </linearGradient>
      <linearGradient id="gHand" x1="85%" y1="5%" x2="15%" y2="95%">
        <stop offset="0%" stop-color="{palette['h0']}"/>
        <stop offset="55%" stop-color="{palette['h1']}"/>
        <stop offset="100%" stop-color="{palette['c2']}"/>
      </linearGradient>
      <linearGradient id="gRed" x1="0%" y1="0%" x2="100%" y2="100%">
        <stop offset="0%" stop-color="#fb7185"/>
        <stop offset="100%" stop-color="#e11d48"/>
      </linearGradient>
    </defs>"""

    tip_hot = (13.0 / 48.0, 9.0 / 48.0)
    mid_hot = (0.5, 0.5)

    if kind == "left_ptr":
        body = f'<path d="{DROPLET_PATH}" fill="none" stroke="url(#gMain)" stroke-width="3.6" stroke-linecap="round"/>'
        hot = tip_hot
    elif kind == "hand2":
        body = (
            f'<path d="{DROPLET_PATH}" fill="none" stroke="url(#gHand)" stroke-width="3.6" stroke-linecap="round"/>'
            f'<circle cx="24" cy="29" r="3.0" fill="{palette["dot"]}"/>'
        )
        hot = tip_hot
    elif kind == "grab":
        body = '<circle cx="24" cy="24" r="11" fill="none" stroke="url(#gHand)" stroke-width="3.4"/>'
        hot = mid_hot
    elif kind == "grabbing":
        body = (
            '<circle cx="24" cy="24" r="9.5" fill="none" stroke="url(#gHand)" stroke-width="3.8"/>'
            f'<circle cx="24" cy="24" r="3.2" fill="{palette["dot"]}"/>'
        )
        hot = mid_hot
    elif kind == "xterm":
        body = '<path d="M24 9 V39 M17 9 H31 M17 39 H31" fill="none" stroke="url(#gMain)" stroke-width="3.2" stroke-linecap="round"/>'
        hot = mid_hot
    elif kind == "vertical-text":
        body = '<path d="M9 24 H39 M9 17 V31 M39 17 V31" fill="none" stroke="url(#gMain)" stroke-width="3.2" stroke-linecap="round"/>'
        hot = mid_hot
    elif kind == "watch":
        body = (
            f'<circle cx="24" cy="24" r="14" fill="none" stroke="{palette["track"]}" stroke-width="3.4"/>'
            f'<g transform="rotate({angle} 24 24)">'
            '<path d="M24 10 A14 14 0 1 1 11.5 30" fill="none" stroke="url(#gMain)" stroke-width="3.4" stroke-linecap="round"/>'
            "</g>"
        )
        hot = mid_hot
    elif kind == "left_ptr_watch":
        body = (
            f'<g transform="scale(0.76)"><path d="{DROPLET_PATH}" fill="none" stroke="url(#gMain)" stroke-width="3.8" stroke-linecap="round"/></g>'
            f'<g transform="rotate({angle} 35 35)">'
            '<path d="M35 28 A7 7 0 1 1 28 35" fill="none" stroke="url(#gHand)" stroke-width="2.9" stroke-linecap="round"/>'
            "</g>"
        )
        hot = (10.0 / 48.0, 7.0 / 48.0)
    elif kind == "move":
        body = (
            '<path d="M24 9 V39 M9 24 H39 M19 14 L24 9 L29 14 M19 34 L24 39 L29 34 M14 19 L9 24 L14 29 M34 19 L39 24 L34 29" '
            'fill="none" stroke="url(#gMain)" stroke-width="2.9" stroke-linecap="round" stroke-linejoin="round"/>'
        )
        hot = mid_hot
    elif kind == "col-resize":
        body = '<path d="M9 24 H39 M15 18 L9 24 L15 30 M33 18 L39 24 L33 30" fill="none" stroke="url(#gMain)" stroke-width="3.1" stroke-linecap="round" stroke-linejoin="round"/>'
        hot = mid_hot
    elif kind == "row-resize":
        body = '<path d="M24 9 V39 M18 15 L24 9 L30 15 M18 33 L24 39 L30 33" fill="none" stroke="url(#gMain)" stroke-width="3.1" stroke-linecap="round" stroke-linejoin="round"/>'
        hot = mid_hot
    elif kind == "nwse-resize":
        body = '<path d="M12 12 L36 36 M12 21 V12 H21 M36 27 V36 H27" fill="none" stroke="url(#gMain)" stroke-width="3.1" stroke-linecap="round" stroke-linejoin="round"/>'
        hot = mid_hot
    elif kind == "nesw-resize":
        body = '<path d="M36 12 L12 36 M27 12 H36 V21 M12 27 V36 H21" fill="none" stroke="url(#gMain)" stroke-width="3.1" stroke-linecap="round" stroke-linejoin="round"/>'
        hot = mid_hot
    elif kind == "crosshair":
        body = (
            '<circle cx="24" cy="24" r="7" fill="none" stroke="url(#gMain)" stroke-width="2.7"/>'
            '<path d="M24 8 V14 M24 34 V40 M8 24 H14 M34 24 H40" fill="none" stroke="url(#gMain)" stroke-width="2.7" stroke-linecap="round"/>'
        )
        hot = mid_hot
    elif kind == "copy":
        body = (
            f'<g transform="scale(0.78)"><path d="{DROPLET_PATH}" fill="none" stroke="url(#gMain)" stroke-width="3.8" stroke-linecap="round"/></g>'
            f'<path d="M34 28 V40 M28 34 H40" fill="none" stroke="{palette["plus"]}" stroke-width="3.2" stroke-linecap="round"/>'
        )
        hot = (10.0 / 48.0, 7.0 / 48.0)
    elif kind == "not-allowed":
        body = (
            '<circle cx="24" cy="24" r="14" fill="none" stroke="url(#gRed)" stroke-width="3.4"/>'
            '<path d="M14 14 L34 34" fill="none" stroke="url(#gRed)" stroke-width="3.4" stroke-linecap="round"/>'
        )
        hot = mid_hot
    elif kind == "help":
        body = (
            f'<g transform="scale(0.76)"><path d="{DROPLET_PATH}" fill="none" stroke="url(#gMain)" stroke-width="3.8" stroke-linecap="round"/></g>'
            f'<path d="M30 29 C30 26.5 36 26.5 36 29.5 C36 31.5 33 32 33 34" fill="none" stroke="{palette["dot"]}" stroke-width="2.8" stroke-linecap="round"/>'
            f'<circle cx="33" cy="39" r="1.6" fill="{palette["dot"]}"/>'
        )
        hot = (10.0 / 48.0, 7.0 / 48.0)
    elif kind == "zoom-in":
        body = (
            '<circle cx="21" cy="21" r="11" fill="none" stroke="url(#gMain)" stroke-width="3.1"/>'
            '<path d="M29 29 L38 38" fill="none" stroke="url(#gMain)" stroke-width="3.4" stroke-linecap="round"/>'
            f'<path d="M21 16 V26 M16 21 H26" fill="none" stroke="{palette["plus"]}" stroke-width="2.6" stroke-linecap="round"/>'
        )
        hot = (21.0 / 48.0, 21.0 / 48.0)
    elif kind == "zoom-out":
        body = (
            '<circle cx="21" cy="21" r="11" fill="none" stroke="url(#gMain)" stroke-width="3.1"/>'
            '<path d="M29 29 L38 38" fill="none" stroke="url(#gMain)" stroke-width="3.4" stroke-linecap="round"/>'
            f'<path d="M16 21 H26" fill="none" stroke="{palette["plus"]}" stroke-width="2.6" stroke-linecap="round"/>'
        )
        hot = (21.0 / 48.0, 21.0 / 48.0)
    elif kind == "context-menu":
        body = (
            f'<g transform="scale(0.76)"><path d="{DROPLET_PATH}" fill="none" stroke="url(#gMain)" stroke-width="3.8" stroke-linecap="round"/></g>'
            f'<path d="M29 29 H39 M29 34 H39 M29 39 H36" fill="none" stroke="{palette["dot"]}" stroke-width="2.5" stroke-linecap="round"/>'
        )
        hot = (10.0 / 48.0, 7.0 / 48.0)
    else:
        body = f'<path d="{DROPLET_PATH}" fill="none" stroke="url(#gMain)" stroke-width="3.6" stroke-linecap="round"/>'
        hot = tip_hot

    svg = f'<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48" viewBox="0 0 48 48">{defs}{body}</svg>'
    return svg, hot


def render_svg_to_bgra(svg_text: str, size: int, tmp_dir: pathlib.Path) -> tuple[int, int, bytes]:
    svg_p = tmp_dir / "c.svg"
    png_p = tmp_dir / "c.png"
    svg_p.write_text(svg_text)
    subprocess.run(["rsvg-convert", "-w", str(size), "-h", str(size), str(svg_p), "-o", str(png_p)], check=True)
    return decode_rgba_png_to_premul_bgra(png_p.read_bytes())


def build_drop_theme(out_base: pathlib.Path, light_mode: bool = False):
    if not shutil.which("rsvg-convert"):
        print("Skipping Obuntu-Cursor-Drop (rsvg-convert not installed)")
        return

    theme_name = "Obuntu-Cursor-Drop-Light" if light_mode else "Obuntu-Cursor-Drop"
    palette = (
        {"c0": "#008f8c", "c1": "#0066cc", "c2": "#1e3a8a", "h0": "#008f8c", "h1": "#16a34a", "dot": "#008f8c", "plus": "#16a34a", "track": "#cbd5e1"}
        if light_mode else
        {"c0": "#00f0c8", "c1": "#00b4ff", "c2": "#1d4ed8", "h0": "#c8f560", "h1": "#00e5b8", "dot": "#c8f560", "plus": "#c8f560", "track": "#1e293b"}
    )

    dst_dir = out_base / theme_name
    dst_cursors = dst_dir / "cursors"
    if dst_dir.exists() or dst_dir.is_symlink():
        dst_dir.unlink() if dst_dir.is_symlink() else shutil.rmtree(dst_dir)
    dst_cursors.mkdir(parents=True, exist_ok=True)

    sizes = (24, 32, 48)
    static_kinds = [
        "left_ptr", "hand2", "grab", "grabbing", "xterm", "vertical-text",
        "move", "col-resize", "row-resize", "nwse-resize", "nesw-resize",
        "crosshair", "copy", "not-allowed", "help", "zoom-in", "zoom-out", "context-menu",
    ]
    anim_kinds = ["watch", "left_ptr_watch"]

    with tempfile.TemporaryDirectory(prefix="obuntu-drop-") as td:
        tmp = pathlib.Path(td)
        for kind in static_kinds:
            svg_txt, (xhf, yhf) = drop_svg(kind, palette)
            frames = []
            for sz in sizes:
                w, h, bgra = render_svg_to_bgra(svg_txt, sz, tmp)
                frames.append((w, h, max(1, int(round(sz * xhf))), max(1, int(round(sz * yhf))), 50, bgra))
            write_xcursor_file(dst_cursors / kind, frames)

        for kind in anim_kinds:
            frames = []
            for sz in sizes:
                for step in range(8):
                    svg_txt, (xhf, yhf) = drop_svg(kind, palette, angle=step * 45)
                    w, h, bgra = render_svg_to_bgra(svg_txt, sz, tmp)
                    frames.append((w, h, max(1, int(round(sz * xhf))), max(1, int(round(sz * yhf))), 80, bgra))
            write_xcursor_file(dst_cursors / kind, frames)

    # Full X11 / Wayland / CSS / GTK / Qt / XWayland cursor aliases so nothing ever falls back
    aliases = {
        "default": "left_ptr", "arrow": "left_ptr", "top_left_arrow": "left_ptr", "left_arrow": "left_ptr",
        "pointer": "hand2", "pointing_hand": "hand2", "hand1": "hand2", "e29285e634086352946a0e7090d73106": "hand2", "9d800788f1b08800ae810202380a0822": "hand2",
        "openhand": "grab", "closedhand": "grabbing", "dnd-move": "grabbing", "dnd-none": "grabbing",
        "text": "xterm", "ibeam": "xterm",
        "wait": "watch", "0426c94ea35c87780ff01dc239897213": "watch",
        "progress": "left_ptr_watch", "half-busy": "left_ptr_watch", "08e8e1c95fe2fc01f976f1e063a24ccd": "left_ptr_watch", "3ecb610c1bf2410f44200f48c40d3599": "left_ptr_watch",
        "all-scroll": "move", "fleur": "move", "size_all": "move",
        "ew-resize": "col-resize", "sb_h_double_arrow": "col-resize", "w-resize": "col-resize", "e-resize": "col-resize", "size_hor": "col-resize", "h_double_arrow": "col-resize", "split_h": "col-resize",
        "ns-resize": "row-resize", "sb_v_double_arrow": "row-resize", "n-resize": "row-resize", "s-resize": "row-resize", "size_ver": "row-resize", "v_double_arrow": "row-resize", "split_v": "row-resize",
        "nw-resize": "nwse-resize", "se-resize": "nwse-resize", "size_fdiag": "nwse-resize", "top_left_corner": "nwse-resize", "bottom_right_corner": "nwse-resize",
        "ne-resize": "nesw-resize", "sw-resize": "nesw-resize", "size_bdiag": "nesw-resize", "top_right_corner": "nesw-resize", "bottom_left_corner": "nesw-resize",
        "no-drop": "not-allowed", "crossed_circle": "not-allowed", "forbidden": "not-allowed", "circle": "not-allowed", "03b6e0fcb3499374a867c041f52298f0": "not-allowed",
        "plus": "copy", "dnd-copy": "copy", "alias": "copy", "link": "copy", "dnd-link": "copy", "1081e37283d90000800003c07f3ef6bf": "copy",
        "cross": "crosshair", "tcross": "crosshair", "cell": "crosshair",
        "question_arrow": "help", "whats_this": "help", "d9ce0ab605698f320427677b458ad60b": "help",
    }
    for link_name, target in aliases.items():
        os.symlink(target, dst_cursors / link_name)

    (dst_dir / "index.theme").write_text(
        f'[Icon Theme]\nName={theme_name}\nComment=Obuntu open-tip teal-to-cobalt hollow droplet cursor set.\nInherits="hicolor"\n'
    )
    (dst_dir / "cursor.theme").write_text(f'[Icon Theme]\nInherits="{theme_name}"\n')
    print(f"Built {theme_name} ({len(static_kinds) + len(anim_kinds)} cursors, {len(aliases)} aliases)")


def main():
    p = argparse.ArgumentParser(description="Build Obuntu Drop (Dark/Light), White, Black & Cobalt cursor themes")
    p.add_argument("--src", default="/usr/share/icons/Bibata-Modern-Classic")
    p.add_argument("--out-base", default="/usr/share/icons")
    p.add_argument("--variant", choices=["all", "drop", "white", "black", "cobalt"], default="all")
    args = p.parse_args()

    src = pathlib.Path(args.src)
    out_base = pathlib.Path(args.out_base)
    if args.variant in ("all", "drop"):
        build_drop_theme(out_base, light_mode=False)
        build_drop_theme(out_base, light_mode=True)
    if args.variant in ("all", "white", "black", "cobalt"):
        keys = ["white", "black", "cobalt"] if args.variant == "all" else [args.variant]
        for k in keys:
            build_bibata_variant(src, out_base, k)


if __name__ == "__main__":
    main()
