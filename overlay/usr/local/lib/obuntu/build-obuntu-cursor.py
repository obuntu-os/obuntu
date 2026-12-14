#!/usr/bin/env python3
"""
Generate Obuntu's 4 selectable Xcursor themes (zero binary bloat in git, pure stdlib):
  1. Obuntu-Cursor-White   : Bibata white body, deep obsidian outline, cobalt/lime accents
  2. Obuntu-Cursor-Black   : Bibata jet-black body, crisp white outline, cobalt/lime accents
  3. Obuntu-Cursor-Cobalt  : Bibata Obuntu cobalt (#2340e8) body, crisp white outline, lime accents
  4. Obuntu-Cursor-Ring    : Full custom geometric hollow teardrop/ring cursor set (inspired by
                             Hyprland's minimal reticle aesthetic, with crisp dark halo + cobalt/cyan
                             ring + lime accent + animated spinner + all standard X11 cursor roles)
"""
import argparse
import math
import os
import pathlib
import shutil
import struct

XCUR_MAGIC = b"Xcur"
IMAGE_TYPE = 0xFFFD0002

OBUNTU_BLUE = (0x23, 0x40, 0xE8)
OBUNTU_BLUE_DARK = (0x15, 0x26, 0x8F)
OBUNTU_CYAN = (0x38, 0xBD, 0xF8)
OBUNTU_LIME = (0xC8, 0xF5, 0x60)
OBUNTU_WHITE = (0xF8, 0xFA, 0xFC)
OBUNTU_BLACK = (0x0B, 0x0F, 0x17)
OBUNTU_EDGE_DARK = (0x0D, 0x15, 0x2B)

VARIANTS = {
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
    spec = VARIANTS[variant_key]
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


# =====================================================================
# Custom Procedural Geometric Hollow-Ring Cursor Set (Obuntu-Cursor-Ring)
# Inspired by the sleek hollow teardrop/ring reticle seen in Hyprland
# =====================================================================
def write_xcursor_file(path: pathlib.Path, frames: list[tuple[int, int, int, int, int, bytes]]):
    """Write an Xcursor file from frames: [(w, h, xhot, yhot, delay_ms, bgra_premul_bytes), ...]."""
    ntoc = len(frames)
    header_size = 16
    toc_size = ntoc * 12
    pos = header_size + toc_size
    tocs = []
    chunks = []
    for w, h, xhot, yhot, delay, pixels in frames:
        tocs.append(struct.pack("<III", IMAGE_TYPE, w, pos))
        ch = struct.pack("<IIIIIIIII", 36, IMAGE_TYPE, w, 1, w, h, xhot, yhot, delay) + pixels
        chunks.append(ch)
        pos += len(ch)
    header = XCUR_MAGIC + struct.pack("<III", header_size, 0x00010000, ntoc)
    path.write_bytes(header + b"".join(tocs) + b"".join(chunks))


def sdf_segment(px, py, ax, ay, bx, by):
    vx, vy = bx - ax, by - ay
    wx, wy = px - ax, py - ay
    c1 = wx * vx + wy * vy
    if c1 <= 0.0:
        return math.hypot(px - ax, py - ay)
    c2 = vx * vx + vy * vy
    if c2 <= c1:
        return math.hypot(px - bx, py - by)
    t = c1 / c2
    return math.hypot(px - (ax + t * vx), py - (ay + t * vy))


def sdf_triangle(px, py, ax, ay, bx, by, cx, cy):
    """Exact signed distance to a triangle (negative inside, positive outside)."""
    e0x, e0y = bx - ax, by - ay
    e1x, e1y = cx - bx, cy - by
    e2x, e2y = ax - cx, ay - cy
    d0 = sdf_segment(px, py, ax, ay, bx, by)
    d1 = sdf_segment(px, py, bx, by, cx, cy)
    d2 = sdf_segment(px, py, cx, cy, ax, ay)
    d = min(d0, d1, d2)
    s0 = e0x * (py - ay) - e0y * (px - ax)
    s1 = e1x * (py - by) - e1y * (px - bx)
    s2 = e2x * (py - cy) - e2y * (px - cx)
    inside = (s0 >= 0 and s1 >= 0 and s2 >= 0) or (s0 <= 0 and s1 <= 0 and s2 <= 0)
    return -d if inside else d


def sdf_teardrop(nx, ny):
    """Seamless hollow teardrop pointing sharply to top-left (0.14, 0.14) with round body."""
    cx, cy, r = 0.50, 0.50, 0.26
    tx, ty = 0.14, 0.14
    dc = math.hypot(nx - cx, ny - cy) - r
    # Exact tangent points from (tx, ty) to circle (cx, cy, r)
    dx, dy = tx - cx, ty - cy
    L = math.hypot(dx, dy)
    ux, uy = dx / L, dy / L
    px, py = -uy, ux
    cos_a = r / L
    sin_a = math.sqrt(max(0.0, 1.0 - cos_a * cos_a))
    t1x, t1y = cx + r * (cos_a * ux + sin_a * px), cy + r * (cos_a * uy + sin_a * py)
    t2x, t2y = cx + r * (cos_a * ux - sin_a * px), cy + r * (cos_a * uy - sin_a * py)
    dt = sdf_triangle(nx, ny, tx, ty, t1x, t1y, t2x, t2y)
    return min(dc, dt)


def render_ring_cursor(kind: str, size: int, phase: float = 0.0) -> tuple[int, int, int, int, bytes]:
    buf = bytearray(size * size * 4)
    # Default hotspots
    xhot, yhot = size // 2, size // 2
    if kind in ("left_ptr", "copy", "hand2"):
        xhot = max(1, int(round(size * 0.14)))
        yhot = max(1, int(round(size * 0.14)))

    stroke = max(1.6, size * 0.085)
    halo = stroke + max(1.1, size * 0.055)

    for y in range(size):
        ny = (y + 0.5) / size
        for x in range(size):
            nx = (x + 0.5) / size
            d_ring = 999.0
            accent_hit = 0.0
            primary_col = OBUNTU_CYAN

            if kind == "left_ptr":
                d_ring = abs(sdf_teardrop(nx, ny)) * size
                # Subtle lime pinpoint near top-left tip inside ring
                d_dot = math.hypot((nx - 0.50) * size, (ny - 0.50) * size) - max(1.2, size * 0.045)
                if d_dot < 1.0:
                    accent_hit = max(0.0, min(1.0, 0.5 - d_dot))
            elif kind == "hand2":
                d_ring = abs(sdf_teardrop(nx, ny)) * size
                primary_col = OBUNTU_LIME
                d_dot = math.hypot((nx - 0.50) * size, (ny - 0.50) * size) - max(1.8, size * 0.075)
                if d_dot < 1.0:
                    accent_hit = max(0.0, min(1.0, 0.5 - d_dot))
            elif kind == "xterm":
                d_v = sdf_segment(nx, ny, 0.5, 0.18, 0.5, 0.82) * size
                d_t = sdf_segment(nx, ny, 0.36, 0.18, 0.64, 0.18) * size
                d_b = sdf_segment(nx, ny, 0.36, 0.82, 0.64, 0.82) * size
                d_ring = min(d_v, d_t, d_b)
                primary_col = OBUNTU_WHITE
            elif kind == "crosshair":
                d_h = sdf_segment(nx, ny, 0.18, 0.5, 0.82, 0.5) * size
                d_v = sdf_segment(nx, ny, 0.5, 0.18, 0.5, 0.82) * size
                d_c = abs(math.hypot(nx - 0.5, ny - 0.5) - 0.16) * size
                d_ring = min(d_h, d_v, d_c)
            elif kind in ("col-resize", "row-resize", "nwse-resize", "nesw-resize"):
                if kind == "col-resize":
                    a, b = (0.18, 0.5), (0.82, 0.5)
                elif kind == "row-resize":
                    a, b = (0.5, 0.18), (0.5, 0.82)
                elif kind == "nwse-resize":
                    a, b = (0.22, 0.22), (0.78, 0.78)
                else:
                    a, b = (0.78, 0.22), (0.22, 0.78)
                d_ring = sdf_segment(nx, ny, a[0], a[1], b[0], b[1]) * size
                d_ends = min(math.hypot(nx - a[0], ny - a[1]), math.hypot(nx - b[0], ny - b[1])) * size - max(1.8, size * 0.07)
                if d_ends < 1.0:
                    accent_hit = max(0.0, min(1.0, 0.5 - d_ends))
            elif kind == "move":
                d_h = sdf_segment(nx, ny, 0.2, 0.5, 0.8, 0.5) * size
                d_v = sdf_segment(nx, ny, 0.5, 0.2, 0.5, 0.8) * size
                d_ring = min(d_h, d_v)
                d_dot = math.hypot((nx - 0.5) * size, (ny - 0.5) * size) - max(2.0, size * 0.08)
                if d_dot < 1.0:
                    accent_hit = max(0.0, min(1.0, 0.5 - d_dot))
            elif kind == "not-allowed":
                d_c = abs(math.hypot(nx - 0.5, ny - 0.5) - 0.28) * size
                d_s = sdf_segment(nx, ny, 0.30, 0.30, 0.70, 0.70) * size
                d_ring = min(d_c, d_s)
                primary_col = (0xF4, 0x3F, 0x5E)
            elif kind == "watch":
                ang = math.atan2(ny - 0.5, nx - 0.5)
                diff = (ang - phase) % (2.0 * math.pi)
                d_c = abs(math.hypot(nx - 0.5, ny - 0.5) - 0.28) * size
                d_ring = d_c
                primary_col = OBUNTU_LIME if diff < math.pi * 0.85 else OBUNTU_BLUE
            elif kind == "copy":
                d_ring = abs(sdf_teardrop(nx, ny)) * size
                d_p = min(
                    sdf_segment(nx, ny, 0.64, 0.72, 0.84, 0.72) * size,
                    sdf_segment(nx, ny, 0.74, 0.62, 0.74, 0.82) * size,
                )
                if d_p < stroke:
                    accent_hit = max(0.0, min(1.0, (stroke - d_p) + 0.5))

            # Composite dark readability halo + bright geometric stroke + optional lime core
            a_halo = max(0.0, min(1.0, (halo - d_ring) * 1.1))
            a_main = max(0.0, min(1.0, (stroke - d_ring) * 1.1))

            # Blend layers (straight -> premultiplied)
            out_a = max(a_halo * 0.85, a_main, accent_hit)
            if out_a <= 0.002:
                continue

            # Start with dark obsidian halo for light-background contrast
            rr, gg, bb = OBUNTU_EDGE_DARK
            if a_main > 0.0:
                rr = rr * (1.0 - a_main) + primary_col[0] * a_main
                gg = gg * (1.0 - a_main) + primary_col[1] * a_main
                bb = bb * (1.0 - a_main) + primary_col[2] * a_main
            if accent_hit > 0.0:
                ac = OBUNTU_LIME if kind != "hand2" else OBUNTU_CYAN
                rr = rr * (1.0 - accent_hit) + ac[0] * accent_hit
                gg = gg * (1.0 - accent_hit) + ac[1] * accent_hit
                bb = bb * (1.0 - accent_hit) + ac[2] * accent_hit

            ai = min(255, max(0, int(round(out_a * 255))))
            af = ai / 255.0
            o = (y * size + x) * 4
            buf[o] = min(ai, int(round(bb * af)))
            buf[o + 1] = min(ai, int(round(gg * af)))
            buf[o + 2] = min(ai, int(round(rr * af)))
            buf[o + 3] = ai

    return size, size, xhot, yhot, bytes(buf)


def build_ring_theme(out_base: pathlib.Path):
    dst_dir = out_base / "Obuntu-Cursor-Ring"
    dst_cursors = dst_dir / "cursors"
    if dst_dir.exists() or dst_dir.is_symlink():
        dst_dir.unlink() if dst_dir.is_symlink() else shutil.rmtree(dst_dir)
    dst_cursors.mkdir(parents=True, exist_ok=True)

    sizes = (24, 32, 48)
    static_kinds = [
        "left_ptr", "hand2", "xterm", "crosshair", "move",
        "col-resize", "row-resize", "nwse-resize", "nesw-resize",
        "not-allowed", "copy",
    ]
    for kind in static_kinds:
        frames = []
        for sz in sizes:
            w, h, xh, yh, pix = render_ring_cursor(kind, sz)
            frames.append((w, h, xh, yh, 50, pix))
        write_xcursor_file(dst_cursors / kind, frames)

    # Animated 8-frame watch / wait spinner
    watch_frames = []
    for sz in sizes:
        for step in range(8):
            w, h, xh, yh, pix = render_ring_cursor("watch", sz, phase=step * (2.0 * math.pi / 8.0))
            watch_frames.append((w, h, xh, yh, 85, pix))
    write_xcursor_file(dst_cursors / "watch", watch_frames)

    # Standard X11 / Wayland / CSS cursor aliases
    aliases = {
        "default": "left_ptr", "arrow": "left_ptr", "top_left_arrow": "left_ptr",
        "pointer": "hand2", "pointing_hand": "hand2", "hand1": "hand2", "grab": "hand2", "grabbing": "hand2",
        "text": "xterm", "ibeam": "xterm",
        "wait": "watch", "progress": "watch", "left_ptr_watch": "watch",
        "all-scroll": "move", "fleur": "move", "size_all": "move",
        "ew-resize": "col-resize", "sb_h_double_arrow": "col-resize", "w-resize": "col-resize", "e-resize": "col-resize", "size_hor": "col-resize",
        "ns-resize": "row-resize", "sb_v_double_arrow": "row-resize", "n-resize": "row-resize", "s-resize": "row-resize", "size_ver": "row-resize",
        "nw-resize": "nwse-resize", "se-resize": "nwse-resize", "size_fdiag": "nwse-resize",
        "ne-resize": "nesw-resize", "sw-resize": "nesw-resize", "size_bdiag": "nesw-resize",
        "no-drop": "not-allowed", "crossed_circle": "not-allowed", "forbidden": "not-allowed",
        "plus": "copy", "dnd-copy": "copy", "alias": "copy", "link": "copy",
        "cross": "crosshair", "tcross": "crosshair", "cell": "crosshair",
    }
    for link_name, target in aliases.items():
        os.symlink(target, dst_cursors / link_name)

    (dst_dir / "index.theme").write_text(
        '[Icon Theme]\nName=Obuntu-Cursor-Ring\nComment=Custom Obuntu hollow geometric ring cursor set.\nInherits="hicolor"\n'
    )
    (dst_dir / "cursor.theme").write_text('[Icon Theme]\nInherits="Obuntu-Cursor-Ring"\n')
    print(f"Built Obuntu-Cursor-Ring ({len(static_kinds) + 1} custom cursors, {len(aliases)} aliases)")


def main():
    p = argparse.ArgumentParser(description="Build Obuntu White, Black, Cobalt & Ring cursor themes")
    p.add_argument("--src", default="/usr/share/icons/Bibata-Modern-Classic")
    p.add_argument("--out-base", default="/usr/share/icons")
    p.add_argument("--variant", choices=["all", "white", "black", "cobalt", "ring"], default="all")
    args = p.parse_args()

    src = pathlib.Path(args.src)
    out_base = pathlib.Path(args.out_base)
    if args.variant in ("all", "white", "black", "cobalt"):
        keys = ["white", "black", "cobalt"] if args.variant == "all" else [args.variant]
        for k in keys:
            build_bibata_variant(src, out_base, k)
    if args.variant in ("all", "ring"):
        build_ring_theme(out_base)


if __name__ == "__main__":
    main()
