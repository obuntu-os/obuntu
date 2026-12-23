#!/usr/bin/env python3
"""Draw the website's header picture as vector art: site/img/hero-light.svg and hero-dark.svg.

It redraws the Obuntu Studio Blueprint wallpaper from circles, lines and polygons, so it is sharp on any screen.
There is no background: the page shows through. Units are the wallpaper's pixels (1344 x 756).
"""
import pathlib

OUT = pathlib.Path(__file__).resolve().parent.parent / "site/img"
W, H = 1344, 756
COLOURS = {
    "light": {"g": "#92d560", "r": "#ec7052", "b": "#3b54d6", "l": "#2a3a96"},
    "dark": {"g": "#9be068", "r": "#f58468", "b": "#4a64ec", "l": "#6f80cf"},
}
defs, body = [], []


def circle(c, r):
    x, y = c
    return f"M{x - r:g} {y:g}a{r:g} {r:g} 0 1 0 {2 * r:g} 0a{r:g} {r:g} 0 1 0 {-2 * r:g} 0z"


def poly(*pts):
    return "M" + "L".join(f"{x:g} {y:g}" for x, y in pts) + "z"


def box(x0, y0, x1, y1):
    return f"M{x0:g} {y0:g}H{x1:g}V{y1:g}H{x0:g}z"


def clip(content, inside=(), outside=()):
    """Keep only what lies inside all of `inside` and outside all of `outside` (path strings)."""
    for d, hole in [(d, False) for d in inside] + [(d, True) for d in outside]:
        name = f"c{len(defs)}"
        d = f"M-9-9H{W + 9}V{H + 9}H-9z{d}" if hole else d
        rule = ' clip-rule="evenodd"' if hole else ""
        defs.append(f'<clipPath id="{name}"><path d="{d}"{rule}/></clipPath>')
        content = f'<g clip-path="url(#{name})">{content}</g>'
    return content


def fill(colour, d, inside=(), outside=(), opacity=None):
    o = f' opacity="{opacity}"' if opacity else ""
    body.append(clip(f'<path class="{colour}" d="{d}"{o}/>', inside, outside))


def ring(colour, c, r0, r1, inside=(), outside=(), opacity=None):
    fill(colour, circle(c, r1), inside, (circle(c, r0), *outside), opacity)


lines = []


def arc(c, r, inside=(), outside=(), kind=""):
    lines.append(clip(f'<path class="l{kind}" d="{circle(c, r)}"/>', inside, outside))


def line(*pts, kind=""):
    lines.append(f'<path class="l{kind}" d="M' + "L".join(f"{x:g} {y:g}" for x, y in pts) + '"/>')


# --- top left
A, B, K = (32.5, 28.5), (32.5, 19.5), (125, 120)          # inner rings, outer rings, the circle that cuts them
T = (313.5, -12.5)                                       # rings hanging from the top edge
cut, big = circle(K, 58), circle(B, 212.5)
ring("g", A, 92.5, 130, [box(100, 0, 180, 80)], [cut])
ring("g", A, 92.5, 150, [box(0, 60, 44, 190)])
fill("r", cut, [circle(A, 92.5)])
ring("b", A, 92.5, 112, [cut])
fill("b", poly((150, 0), (262, 0), (240, 73), (150, 121)), [big], [circle(A, 150), circle(T, 92.5) + circle(T, 90)])
fill("b", poly((44, 130), (139, 130), (102, 222), (44, 240)), [big], [circle(A, 150)])
fill("r", poly((240, 0), (331, 0), (285, 45), (236, 72)), [], [big])
ring("r", B, 212.5, 248.5, [box(0, 200, 44, 280)])
fill("r", poly((0, 260), (44, 260), (44, 267), (0, 310)), [], [circle(B, 248.5)])
fill("r", circle((136, 129), 42.5), [poly((150, 121), (182, 106), (190, 180), (124, 173), (139, 130))], [circle(A, 150)], .45)
fill("l0", poly((0, 310), (44, 268), (44, 307), (0, 350)), opacity=.22)
fill("b", poly((0, 350), (90, 262), (90, 300), (0, 388)))
fill("g", poly((0, 388), (45, 345), (90, 345), (0, 435)))
ring("g", T, 63.5, 75.5, [box(313.5, 0, 400, 70)])
for r in (92.5, 112, 150):
    arc(A, r)
arc(A, 130, [], [cut])
arc(K, 58, [circle(A, 150)], [circle(A, 92.5)])
arc(B, 212.5), arc(B, 248.5), arc(T, 113.5), arc(T, 91.25, [], [big])
arc(T, 69.5, [box(281, 0, 313.5, 90)]), arc(T, 69.5, [box(313.5, 0, 400, 90)], kind=" d")
line((44, 121), (44, 268)), line((313.5, 0), (313.5, 125)), line((90, 311), (90, 358)), line((80, 345), (96, 345), kind=" t")
line((90, 235), (90, 262), kind=" t"), line((0, 203), (31, 203)), line((0, 0), (238, 231), kind=" d")

# --- top right
C, D, E = (1298.5, 39.5), (1298.5, 35), (1340.5, 285)
outer = circle(D, 193)
fill("b", box(1007, 0, 1030.5, 64.5))
fill("r", poly((1052.5, 0), (1110, 0), (1107, 53), (1162, 53), (1075, 137), (1052.5, 122)))
fill("g", outer, [box(1090, 0, 1180, 52.5)], [circle(C, 136)])
fill("g", outer, [box(1100, 104.5, 1233, 230)], [circle(C, 136)])
fill("r", circle(C, 136), [box(1150, 104.5, 1233, 170)])
fill("b", circle(C, 80.5), [box(1200, 64.5, 1277, 130)])
fill("r", poly((1344, 105), (1277, 170), (1277, 232), (1344, 232)), [outer], [circle(C, 80.5)])
fill("g", box(1277, 200, 1344, 285), [], [outer])
ring("r", E, 65, 88, [box(1240, 285, 1344, 380)])
for r in (80.5, 99, 117.5, 136):
    arc(C, r)
arc(D, 193), arc(E, 109), arc(E, 36.5, [box(1290, 285, 1344, 330)]), arc(E, 63.5, [box(1270, 215, 1344, 285)])
line((827, 42), (1218, 42)), line((883, 52.5), (1219, 52.5)), line((917, 64.5), (1277, 64.5), (1277, 285))
line((1030.5, 0), (1030.5, 108), (1052.5, 96)), line((1030.5, 108), (1042, 115.5), kind=" t")
line((1052.5, 0), (1052.5, 122), (1075, 136.5), (1075, 64.5)), line((1052.5, 35), (1090, 0))
line((960, 136.5), (1075, 136.5)), line((1008.5, 114), (1008.5, 145)), line((1204, 285), (1344, 285))
line((1289, 92.5), (1310, 92.5)), line((1299.5, 82), (1299.5, 104)), line((1111, 226), (1242, 99), kind=" d"), line((1278, 64), (1344, 0), kind=" d")

# --- bottom left
F, G, I = (20.5, 746.5), (-1.5, 527.5), (322, 757)
fill("r", circle((0, 526), 54), [box(0, 460, 60, 525.5)])
fill("r", box(0, 525.5, 67, 560), [], [circle(F, 205.5)])
ring("g", F, 205.5, 237.5, [poly((67, 525.5), (113, 525.5), (113, 580), (67, 580))])
ring("g", F, 205.5, 237.5, [poly((113, 520), (262, 520), (262, 651), (205, 676), (113, 600))], opacity=.72)
ring("b", F, 153, 205.5, [circle((0, 528), 66), box(0, 535, 70, 600)], [circle(F, 180) + circle(F, 177.5)])
ring("r", F, 114, 153, [box(0, 590, 67, 660)])
ring("g", F, 114, 153, [box(67, 590, 180, 713.5)], [poly((79, 740), (190, 697), (190, 756), (79, 756))])
fill("b", poly((79, 740), (190, 697), (190, 756), (79, 756)), [circle(F, 156)])
fill("g", poly((210, 687), (291, 657), (291, 756), (210, 756)), [], [circle(F, 205.5)])
fill("r", circle((285, 752), 38), [box(240, 713.5, 313.5, 756)])
fill("g", circle(I, 61), [box(313.5, 690, 390, 756)])
for r in (134.5, 153, 176.5, 205.5):
    arc(F, r)
arc(G, 68.5, [box(0, 450, 80, 526)]), arc(G, 92.5, [box(0, 430, 100, 600)]), arc(G, 114.5), arc(I, 103.5)
arc(I, 81.5, [box(313.5, 670, 420, 756)]), arc(I, 61, [box(313.5, 690, 420, 756)])
line((0, 525.5), (137, 525.5)), line((67, 525.5), (67, 643)), line((58, 713.5), (291, 713.5), (291, 756)), line((79, 713.5), (79, 756))
line((170, 705), (217, 686)), line((313.5, 630), (313.5, 756)), line((0, 756), (236, 525), kind=" d")
line((349, 731), (370, 711), kind=" t"), line((349, 717), (362, 729), kind=" t")

# --- bottom right
J, L = (1338.5, 752), (1030.5, 765)
inner = circle(J, 264.5)
fill("b", poly((1344, 396), (1344, 470), (1270, 470)), [], [circle(J, 293.5)])
ring("g", J, 264.5, 293.5, [box(1254.5, 440, 1344, 505)])
fill("r", poly((1335, 373), (1344, 373), (1344, 397), (1255, 485), (1240, 475)))
fill("g", box(1254.5, 490, 1299.5, 548) + box(1299.5, 480, 1322, 508.5), [inner])
fill("g", box(1254.5, 548, 1277, 590), [], [circle(J, 196.5)])
fill("b", poly((1232, 495), (1254.5, 495), (1254.5, 556), (1232, 538)), [inner])
fill("r", circle(J, 228), [poly((1224.5, 530), (1226, 640), (1186, 669), (1137, 646), (1090, 560))], [circle(J, 170.5)])
fill("r", circle((1251, 406), 25), [box(1232, 370, 1290, 440)], [], .3)
ring("b", J, 86, 127.5, [], [circle(J, 107.75) + circle(J, 105.25)])
ring("g", L, 69.5, 111.5, [box(910, 640, 1030.5, 756)])
fill("g", box(1098, 667, 1143.5, 703.5), [], [circle(L, 111.5)])
fill("r", box(1060, 703.5, 1119, 756) + box(1119, 728, 1144, 756), [inner], [circle(J, 196.5)])
fill("g", box(1119, 690, 1143.5, 728) + box(1143.5, 703.5, 1201.5, 728))
for r in (170.5, 196.5, 264.5, 279, 293.5):
    arc(J, r)
arc(L, 111.5), arc(L, 89.5, [box(910, 640, 1030.5, 756)]), arc(L, 69.5, [box(910, 640, 1030.5, 756)])
line((1277, 463), (1277, 641)), line((1232, 365), (1232, 508)), line((1301, 605), (1344, 605)), line((1030.5, 631), (1030.5, 756))
line((1107, 525), (1344, 756), kind=" d"), line((975, 711), (995, 730), kind=" t"), line((983, 729), (994, 717), kind=" t")

for name, c in COLOURS.items():
    style = (f'.g{{fill:{c["g"]}}}.r{{fill:{c["r"]}}}.b{{fill:{c["b"]}}}.l0{{fill:{c["l"]}}}'
             f'.l{{fill:none;stroke:{c["l"]};stroke-width:1.9}}.t{{stroke-width:1.2}}.d{{stroke-width:1.1;stroke-dasharray:6 2.5}}')
    svg = (f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}"><style>{style}</style>'
           f'<defs>{"".join(defs)}</defs>{"".join(body)}{"".join(lines)}</svg>\n')
    (OUT / f"hero-{name}.svg").write_text(svg, encoding="utf-8")
    print(f"hero-{name}.svg {len(svg)} bytes")
