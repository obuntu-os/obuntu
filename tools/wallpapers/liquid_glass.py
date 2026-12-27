#!/usr/bin/env python3
"""Draws the Liquid Glass wallpapers from nothing but maths: soft colour, flowing bands and glass lenses that
bend them. Original work for Obuntu (same licence as the repo); no picture, font or asset is read.

    python3 tools/wallpapers/liquid_glass.py dark  out.jpg
    python3 tools/wallpapers/liquid_glass.py light out.jpg
Needs numpy and Pillow, only to redraw the pictures: the themes ship the finished JPEGs."""
import sys

import numpy as np
from PIL import Image

W, H = 3840, 2400
ASPECT = W / H
LOOKS = {   # base, soft colour blobs (x, y, size, colour), band colours
    "dark": ("#070b1a", [(0.15, 0.2, 0.55, "#123a8c"), (0.85, 0.12, 0.5, "#3a1c7a"), (0.75, 0.85, 0.6, "#0c6b7d"),
                         (0.2, 0.95, 0.5, "#6a1d5c")], ["#2f7dff", "#8a5cff", "#ff6d9a", "#ffae6b", "#27d3d9"], 0.62),
    "light": ("#dfe8f5", [(0.15, 0.2, 0.55, "#b9d4ff"), (0.85, 0.12, 0.5, "#dccbff"), (0.75, 0.85, 0.6, "#bdeef0"),
                          (0.2, 0.95, 0.5, "#ffd3e2")], ["#7db4ff", "#b59bff", "#ff9dbd", "#ffcb9c", "#7fe3e6"], 0.6),
}
# x, y, radius in units of the height
LENSES = [(1.13, 0.40, 0.30), (0.66, 0.70, 0.19), (1.42, 0.80, 0.135), (0.40, 0.27, 0.10)]


def rgb(h):
    return np.array([int(h[i:i + 2], 16) / 255 for i in (1, 3, 5)], np.float32)


def scene(x, y, look):
    """Colour of the background at (x, y); x runs 0..ASPECT, y 0..1."""
    base, blobs, bands, strength = LOOKS[look]
    out = np.broadcast_to(rgb(base), x.shape + (3,)).copy()
    for bx, by, size, col in blobs:
        w = np.exp(-(((x - bx * ASPECT) ** 2 + (y - by) ** 2) / size ** 2) * 2.2)[..., None]
        out += (rgb(col) - out) * w
    for i, col in enumerate(bands):
        u, v = x * 0.86 + y * 0.5, y * 0.86 - x * 0.5
        centre = -0.30 + i * 0.16 + 0.11 * np.sin(u * 2.3 + i * 0.7) + 0.045 * np.sin(u * 5.1 - i * 1.3)
        width = 0.085 + 0.045 * np.sin(u * 1.7 + i * 2.1)
        d = (v - centre) / width
        body = np.exp(-np.maximum(d, 0) ** 2 * 1.1) * (1 / (1 + np.exp(-(d + 1) * 16)))     # crisp upper edge, long soft tail
        glint = np.exp(-((d + 0.93) / 0.07) ** 2)
        out += (rgb(col) - out) * (body * strength)[..., None]
        out += (1 - out) * (glint * 0.28)[..., None]
    return out


def draw(look):
    y, x = np.mgrid[0:H, 0:W].astype(np.float32) / H
    img = scene(x, y, look)
    for lx, ly, r in LENSES:
        pad = int((r * 1.5) * H)
        cx, cy = int(lx * H), int(ly * H)
        box = np.s_[max(0, cy - pad):min(H, cy + pad), max(0, cx - pad):min(W, cx + pad)]
        bx, by = x[box], y[box]
        dx, dy = bx - lx, by - ly
        d = np.sqrt(dx ** 2 + dy ** 2) / r
        shadow = np.exp(-np.maximum(np.sqrt(dx ** 2 + (dy - r * 0.10) ** 2) / r - 0.96, 0) ** 2 * 45) * (0.38 if look == "dark" else 0.16)
        img[box] *= (1 - shadow * (d > 1))[..., None]
        inside = np.clip((1 - d) * r * H, 0, 1)[..., None]
        # A rounded slab: flat in the middle, light bends more and more towards the rim, red a little less than blue
        lens = np.zeros(bx.shape + (3,), np.float32)
        for ch, spread in enumerate((0.92, 1.0, 1.08)):
            bend = 0.80 - 0.62 * spread * np.clip(d, 0, 1) ** 6
            lens[..., ch] = scene(lx + dx * bend, ly + dy * bend, look)[..., ch]
        lens += (1 - lens) * (0.05 if look == "dark" else 0.20)
        ang = np.arctan2(dy, dx)
        light = 0.25 + 0.75 * np.cos(ang + 2.2) ** 2         # brightest top left and bottom right
        rim = np.exp(-((1 - d) / 0.012) ** 2) * light * 0.85 + np.exp(-((1 - d) / 0.09) ** 2) * light * 0.20
        lens += (1 - lens) * np.clip(rim, 0, 1)[..., None]
        img[box] = img[box] * (1 - inside) + lens * inside
    noise = np.random.default_rng(26).normal(0, 0.0035, (H, W, 1)).astype(np.float32)       # stops banding in the soft gradients
    return Image.fromarray((np.clip(img + noise, 0, 1) * 255 + 0.5).astype(np.uint8))


if __name__ == "__main__":
    if len(sys.argv) != 3 or sys.argv[1] not in LOOKS:
        sys.exit(__doc__)
    draw(sys.argv[1]).save(sys.argv[2], quality=86, optimize=True, progressive=True)
