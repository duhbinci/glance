#!/usr/bin/env python3
"""Draw the System and Shortcuts page pictures in the style of home_scene.py.

    python scripts/himal_scenes.py system system.svg
    python scripts/himal_scenes.py shortcuts shortcuts.svg

system: Everest, Nuptse, Lhotse and Ama Dablam behind Tengboche, with a suspension bridge.
shortcuts: a yak caravan on a ridge in Mustang, with red cliffs, chortens and Dhaulagiri.
Render at 1600x720, then run make_phases.py on the PNG and make_blur.py.
"""

import math
import sys

import home_scene as h
from home_scene import W, H, add, blob_tree, bush, flags, line, mix, path, peak, poly, rect, rnd, rough, smooth


def stops(*s):
    return "".join(f'<stop offset="{o}" stop-color="{c}" stop-opacity="{a}"/>' for o, c, a in s)


def grad(name, *s):
    return f'<linearGradient id="{name}" x1="0" y1="0" x2="0" y2="1">{stops(*s)}</linearGradient>'


def cloud_band(x, y, rx, ry, o):
    add(f'<ellipse cx="{x}" cy="{y}" rx="{rx}" ry="{ry}" fill="#ffffff" opacity="{o}" filter="url(#soft)"/>')


def slope(points, fill, bottom=H):
    add(f'<path d="{smooth(points)} L{points[-1][0]} {bottom} L{points[0][0]} {bottom} Z" fill="{fill}"/>')


def height(points, x):
    for (x0, y0), (x1, y1) in zip(points, points[1:]):
        if x0 <= x <= x1:
            t = (x - x0) / (x1 - x0)
            return y0 + (y1 - y0) * t * t * (3 - 2 * t)
    return points[-1][1]


def chorten(x, y, k=1.0, body="#f4efe4", band="#b5573f"):
    """A small whitewashed stupa with a gilded spire."""
    dark, gold = mix(body, "#7c7484", 0.35), "#dca640"
    for i, (w, t) in enumerate(((58, 9), (48, 8), (40, 8))):
        yy = y - sum((9, 8, 8)[: i + 1]) * k
        rect(x - w * k / 2, yy, w * k, t * k + 1, body if i != 1 else band)
        rect(x + w * k * 0.18, yy, w * k * 0.32, t * k + 1, dark, 0, 0.55)
    yy = y - 25 * k
    path(f"M{x - 17 * k} {yy} C{x - 23 * k} {yy - 22 * k} {x - 12 * k} {yy - 29 * k} {x} {yy - 29 * k} C{x + 12 * k} {yy - 29 * k} {x + 23 * k} {yy - 22 * k} {x + 17 * k} {yy} Z", body)
    path(f"M{x + 4 * k} {yy} C{x + 12 * k} {yy - 14 * k} {x + 8 * k} {yy - 26 * k} {x} {yy - 29 * k} C{x + 12 * k} {yy - 29 * k} {x + 23 * k} {yy - 22 * k} {x + 17 * k} {yy} Z", dark, 0.55)
    rect(x - 8 * k, yy - 38 * k, 16 * k, 10 * k, body)
    rect(x + 1 * k, yy - 38 * k, 7 * k, 10 * k, dark, 0, 0.5)
    poly([(x - 6 * k, yy - 38 * k), (x, yy - 66 * k), (x + 6 * k, yy - 38 * k)], gold)
    line([(x - 7 * k, yy - 66 * k), (x + 7 * k, yy - 66 * k)], gold, 2.4 * k)
    add(f'<circle cx="{x}" cy="{yy - 71 * k}" r="{2.8 * k}" fill="{gold}"/>')
    return yy - 70 * k


def monastery(x, y):
    """Tengboche: stacked white and red halls with golden roof ornaments."""
    wall, red, dark, gold = "#f3ecdf", "#a84a38", "#5a332c", "#dca640"

    def hall(cx, base, w, t, cols, band=red):
        rect(cx - w / 2, base - t, w, t, wall)
        rect(cx + w * 0.24, base - t, w * 0.26, t, "#9b93a0", 0, 0.42)
        rect(cx - w / 2 - 3, base - t - 9, w + 6, 10, band)
        rect(cx - w / 2 - 6, base - t - 12, w + 12, 4, gold)
        for i in range(cols):
            wx = cx - w / 2 + w * (i + 0.5) / cols
            poly([(wx - 6.5, base - t * 0.28), (wx - 5, base - t * 0.76), (wx + 5, base - t * 0.76), (wx + 6.5, base - t * 0.28)], dark)
            rect(wx - 3.4, base - t * 0.70, 6.8, t * 0.38, "#d99b4e")
            rect(wx - 7, base - t * 0.80, 14, 2.6, red)
    for i in range(3):
        rect(x - 118 + i * 5, y - 8 * (i + 1), 236 - i * 10, 9, mix("#c4b9a6", "#8d8577", i * 0.16))
    b = y - 24
    hall(x - 78, b, 66, 34, 3)
    hall(x + 78, b, 66, 34, 3)
    hall(x, b, 112, 52, 5)
    rect(x - 11, b - 30, 22, 30, dark)
    rect(x - 8, b - 27, 16, 27, "#8c3b30")
    hall(x, b - 64, 72, 34, 3, "#8f3c30")
    t = b - 64 - 46
    path(f"M{x - 47} {t + 2} Q{x - 24} {t - 4} {x - 19} {t - 22} H{x + 19} Q{x + 24} {t - 4} {x + 47} {t + 2} Z", gold)
    path(f"M{x + 6} {t + 2} L{x + 6} {t - 22} H{x + 19} Q{x + 24} {t - 4} {x + 47} {t + 2} Z", "#b27a2c", 0.6)
    poly([(x - 4, t - 22), (x, t - 42), (x + 4, t - 22)], gold)
    for sg in (-1, 1):
        rect(x + sg * 47 - 3, b - 78, 6, 14, gold, 2)
    return t - 42


def sky_clouds():
    for c in ((1120, 88, 420, 18, 0.30), (1500, 170, 300, 16, 0.30), (640, 190, 360, 18, 0.22), (220, 250, 320, 20, 0.18)):
        cloud_band(*c)


def system():
    sky_clouds()
    # Nuptse wall with Everest's dark summit behind it, Lhotse on the right.
    add('<g opacity="0.86">')
    peak((1046, 138), [(1016, 176), (986, 190), (948, 244), (880, 300), (800, 350)], [(1078, 172), (1108, 184), (1150, 232), (1220, 280)], 440, "#cfd8e8", "#93a5c6", "#7a8fb6",
         ((1016, 184, 30, 90, -0.3, 1), (1064, 172, 34, 100, 0.3, 1), (984, 214, 32, 90, -0.4, 1)))
    peak((1236, 178), [(1206, 212), (1176, 226), (1130, 268)], [(1262, 206), (1296, 226), (1350, 282)], 440, "#dde5f1", "#a5b6d4", "#8fa3c6",
         ((1210, 218, 28, 84, -0.3, 1), (1256, 212, 30, 90, 0.3, 1)))
    add("</g>")
    # Snow blowing off the summit.
    path("M1046 138 C1100 122 1150 128 1220 112 C1170 142 1110 146 1058 152 Z", "#ffffff", 0.55)
    peak((1000, 232), [(960, 246), (916, 250), (870, 288), (800, 306), (730, 356), (640, 398)], [(1040, 240), (1086, 236), (1136, 262), (1190, 268), (1260, 330), (1330, 372)], 440, "#f1f5fb", "#b7c6e0", "#98adcf",
         ((900, 262, 34, 96, -0.35, 1), (956, 250, 32, 104, -0.18, 1), (1040, 246, 34, 104, 0.2, 1), (1096, 246, 34, 100, 0.28, 1), (1160, 270, 34, 90, 0.35, 1), (836, 300, 32, 74, -0.4, 1)), 0.05)
    # Ama Dablam stands closer, on the right.
    peak((1470, 128), [(1450, 160), (1440, 196), (1406, 226), (1392, 262), (1340, 322), (1270, 376)], [(1490, 158), (1502, 196), (1536, 214), (1572, 236), (1640, 300)], 440, "#f7f9fd", "#aebfdd", "#8aa1c9",
         ((1444, 190, 30, 104, -0.35, 1), (1398, 256, 36, 90, -0.45, 1), (1494, 178, 28, 112, 0.25, 1), (1540, 222, 36, 100, 0.35, 1), (1466, 236, 26, 100, -0.05, 1)))
    add(f'<rect x="0" y="240" width="{W}" height="210" fill="url(#mist)"/>')
    slope([(0, 376), (180, 350), (380, 382), (600, 360), (820, 388), (1040, 366), (1260, 384), (1440, 352), (W, 330)], "url(#h1)")
    slope([(0, 408), (220, 390), (460, 414), (700, 396), (940, 416), (1180, 398), (1400, 384), (W, 362)], "url(#h2)")
    add(f'<rect x="0" y="350" width="{W}" height="110" fill="url(#mist2)"/>')
    # The gorge: a hazy far side and the Dudh Koshi running down to the page's edge.
    slope([(560, 462), (760, 476), (960, 480), (1160, 462)], "url(#gorge)")
    path("M872 476 C858 500 894 520 868 546 C846 572 880 600 850 640 H930 C940 600 906 574 916 548 C930 520 888 500 884 476 Z", "#dcecf1", 0.85)
    # The spur on the right with the monastery, and the near bank on the left.
    spur = [(930, 700), (985, 585), (1024, 500), (1070, 462), (1140, 436), (1240, 428), (1380, 426), (1500, 420), (W + 20, 410)]
    slope(spur, "url(#near)")
    for x in range(1056, 1620, 15):
        bush(x, height(spur, x) + 9, 28, 9 + rnd.uniform(0, 7), rnd.choice(("#7d9a6c", "#8fa371", "#a88f62")))
    for x, t, s in ((1130, 78, "pine"), (1162, 96, "pine"), (1196, 70, "pine"), (1500, 104, "pine"), (1534, 84, "pine"), (1566, 112, "pine")):
        blob_tree(x, height(spur, x) + 6, t, rnd.choice(("#5f8469", "#6a8f6c")), s)
    top = monastery(1352, 434)
    flags((1162, 356), (1352, top + 6), 10, 16)
    flags((1352, top + 6), (1566, 322), 10, 17)
    chorten(1226, 434, 0.62)
    bank = [(-20, 446), (200, 440), (420, 446), (600, 452), (690, 470), (740, 508), (782, 590), (850, 700)]
    slope(bank, "url(#near)")
    for x in range(0, 700, 15):
        bush(x, height(bank, x) + 8, 28, 7 + rnd.uniform(0, 6), rnd.choice(("#7d9a6c", "#8fa371", "#a88f62")))
    for x, t in ((560, 62), (590, 76), (622, 54)):
        blob_tree(x, height(bank, x) + 5, t, "#64896b", "pine")
    # Suspension bridge over the gorge.
    a, b = (664, 458), (1078, 456)
    deck = lambda t: (a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t + 4 * 26 * t * (1 - t))
    rail = lambda t: (deck(t)[0], deck(t)[1] - 19)
    line([deck(i / 40) for i in range(41)], "#6e4f3c", 5)
    line([deck(i / 40) for i in range(41)], "#b98b62", 2)
    line([rail(i / 40) for i in range(41)], "#5f6a78", 1.8)
    for i in range(41):
        line([deck(i / 40), rail(i / 40)], "#5f6a78", 0.8, 0.8)
    flags(rail(0.03), rail(0.97), 3, 40)
    for x, y in (a, b):
        rect(x - 5, y - 34, 5, 40, "#6e4f3c")
        rect(x + 2, y - 34, 5, 40, "#6e4f3c")
    for t, c in ((0.40, "#c9543f"), (0.45, "#4f7fa8")):  # two walkers
        x, y = deck(t)
        rect(x - 2.6, y - 13, 5.2, 8, c, 1.6)
        rect(x - 5.4, y - 13, 3.4, 7, "#e0ae4e", 1)
        line([(x - 1, y - 5), (x - 2, y - 1)], "#3f4455", 1.7)
        line([(x + 1, y - 5), (x + 2.4, y - 1)], "#3f4455", 1.7)
        add(f'<circle cx="{x}" cy="{y - 16}" r="2.7" fill="#5a3b30"/>')
    front = [(-20, 560), (260, 540), (560, 566), (860, 600), (1120, 566), (1380, 540), (W + 20, 552)]
    slope(front, "url(#front)")
    return ("#a9bfe2", "#c4d3ea", "#e6ecf5")


def yak(x, y, k, coat, load, flip=1):
    """A loaded yak walking right."""
    dark = mix(coat, "#1f1a22", 0.35)
    lite = mix(coat, "#c9a98a", 0.25)
    add(f'<g transform="translate({x} {y}) scale({k * flip} {k})">')
    for lx, lean in ((-25, -3), (-15, 4), (17, -4), (26, 3)):
        line([(lx, -22), (lx + lean * 0.4, -10), (lx + lean, 0)], dark, 6.5)
    line([(-38, -44), (-46, -34), (-46, -18)], dark, 4)
    path("M-52 -20 Q-46 -30 -42 -20 Q-44 -6 -49 -4 Q-55 -10 -52 -20 Z", dark)
    path("M-40 -36 C-42 -52 -26 -56 -10 -55 C4 -55 12 -64 24 -61 C36 -58 42 -48 42 -36 C42 -24 36 -18 28 -15 L-30 -15 C-38 -18 -40 -26 -40 -36 Z", coat)
    path("M-36 -52 C-20 -58 0 -54 10 -58 C20 -64 34 -58 38 -50 C20 -50 -10 -46 -38 -40 Z", lite, 0.6)
    fringe = [(-36, -24)]  # long skirt of hair
    for i in range(16):
        fringe += [(-36 + i * 4.6, -6 - (i % 3) * 2.2), (-33.6 + i * 4.6, -14)]
    poly(fringe + [(38, -26)], dark)
    path("M36 -52 C46 -54 54 -46 58 -36 C60 -29 56 -24 50 -25 C42 -26 36 -32 34 -42 Z", dark)
    path("M52 -31 C58 -33 61 -29 58 -26 C55 -23 50 -25 50 -28 Z", "#b9a292")
    add('<circle cx="50.5" cy="-39" r="1.5" fill="#f3e6d3"/>')
    for d in ("M43 -50 C40 -62 46 -68 52 -72", "M50 -47 C56 -56 62 -60 62 -70"):
        add(f'<path d="{d}" fill="none" stroke="#e9dfcf" stroke-width="3" stroke-linecap="round"/>')
    path("M-22 -57 C-14 -61 4 -61 12 -59 L15 -36 C4 -32 -14 -32 -24 -36 Z", load)
    for i, c in enumerate(("#f0d9a8", "#3f6f8f", "#f0d9a8")):
        line([(-22.5 + i * 0.4, -50 + i * 5), (13 + i * 0.6, -50 + i * 5)], c, 1.7)
    path("M-22 -57 C-24 -68 -8 -70 -6 -60 C-4 -70 12 -69 12 -59 Z", mix(load, "#f3e3c3", 0.55))
    line([(37, -36), (43, -22), (47, -25)], "#c9543f", 2.6)
    add('<circle cx="43" cy="-20" r="3" fill="#dca640"/></g>')


def herder(x, y, k, robe):
    add(f'<g transform="translate({x} {y}) scale({k})">')
    line([(-3, -20), (-7, 0)], "#3a3444", 5)
    line([(3, -20), (7, 0)], "#3a3444", 5)
    path("M-9 -14 L-8 -44 C-6 -50 6 -50 8 -44 L10 -14 Z", robe)
    rect(-8.5, -30, 17.5, 4, "#dca640")
    line([(6, -42), (15, -30)], robe, 5)
    line([(15, -52), (17, 0)], "#6e4f3c", 2.2)
    add('<circle cx="1" cy="-54" r="6" fill="#a8704f"/>')
    path("M-8 -56 Q1 -68 10 -56 Z", "#5a3b30")
    rect(-10, -57, 22, 3, "#5a3b30", 1.5)
    add("</g>")


def shortcuts():
    sky_clouds()
    # Dhaulagiri to the right, Nilgiri further left, both pale with distance. Two rows of tiles
    # cover y = 180 to 510, so the peaks reach above them and the caravan walks below.
    add('<g transform="translate(0 -40) scale(1 1.32)">')
    add('<g opacity="0.8">')
    peak((820, 236), [(786, 268), (750, 280), (700, 322), (620, 362)], [(856, 266), (894, 276), (950, 322), (1020, 360)], 440, "#e6edf7", "#bccae3", "#aabbd9",
         ((788, 272, 28, 74, -0.3, 1), (866, 274, 30, 74, 0.3, 1)))
    add("</g>")
    peak((1210, 126), [(1176, 164), (1146, 180), (1106, 226), (1060, 250), (1000, 306), (920, 356)], [(1240, 154), (1276, 172), (1312, 214), (1366, 240), (1430, 300), (1520, 350)], 440, "#f5f8fd", "#b3c3e0", "#92a8cd",
         ((1172, 176, 36, 112, -0.35, 1), (1112, 232, 40, 96, -0.42, 1), (1206, 214, 30, 110, -0.05, 1), (1252, 174, 34, 116, 0.3, 1), (1310, 220, 38, 100, 0.38, 1), (1374, 256, 38, 80, 0.4, 1)))
    add(f'<rect x="0" y="230" width="{W}" height="220" fill="url(#mist)"/>')
    add('</g><g transform="translate(0 172)">')
    # Dry hills, then the fluted red cliffs of Upper Mustang.
    slope([(0, 370), (200, 352), (420, 376), (640, 360), (860, 380), (1100, 364), (1340, 372), (W, 350)], "#d3bfae")
    for x0, x1, top, c in ((-20, 560, 398, "#cf9d80"), (980, 1640, 352, "#c98a6c")):
        crest, x = [(x0, top + 26)], x0
        while x < x1:
            step = rnd.uniform(16, 34)
            y = top + rnd.uniform(-9, 9) + (18 if x0 < 0 else 0) * (x / 560) - (x - x0) * (0.02 if x0 > 0 else 0)
            crest += [(x + step * 0.25, y), (x + step * 0.75, y + rnd.uniform(-3, 3)), (x + step, y + rnd.uniform(9, 17))]
            x += step
        poly(crest + [(x, 480), (x0, 480)], c)
        for i in range(1, len(crest) - 3, 3):  # shaded flutes and pale strata
            (ax, ay), (bx, by), (cx, cy) = crest[i : i + 3]
            poly([(bx, by), (cx, cy), (cx + 2, 470), (bx - 5, 470)], mix(c, "#7a4038", 0.42), 0.55)
            line([(ax, ay + 1), (bx, by + 1)], "#f0d2b6", 2, 0.8)
        for yy, o in ((26, 0.30), (47, 0.22)):
            line([(px, py + yy) for px, py in crest[1:-1:3]], "#f0d2b6", 2.4, o)
        for _ in range(16):  # cave dwellings
            px = rnd.uniform(x0 + 30, x1 - 30)
            rect(px, top + rnd.uniform(30, 58), 5, 7, "#6b3a34", 2, 0.75)
    add(f'<rect x="0" y="360" width="{W}" height="90" fill="url(#mist2)"/>')
    # The trail ridge.
    trail = [(-20, 452), (240, 444), (480, 452), (720, 446), (960, 440), (1200, 446), (1420, 438), (W + 20, 430)]
    slope(trail, "url(#dry)")
    line([(x, height(trail, x) + 5) for x in range(-20, 1621, 20)], "#ecd6b8", 5, 0.8)
    for _ in range(80):
        x = rnd.uniform(0, W)
        bush(x, height(trail, x) + rnd.uniform(14, 24), 14, 6, rnd.choice(("#a89a68", "#94905f", "#b8a374")))
    for x in range(96, 330, 13):  # mani wall
        y = height(trail, x) + 3
        rect(x, y - rnd.uniform(13, 18), 14, 20, rnd.choice(("#b9a48e", "#a8917c", "#cbb8a1", "#95806f")), 2)
    chorten(382, height(trail, 382) + 4, 0.8)
    top = chorten(1470, height(trail, 1470) + 4, 1.35)
    chorten(1398, height(trail, 1398) + 4, 0.8, band="#d8a23e")
    flags((1470, top + 4), (1398, 372), 6, 8)
    flags((1470, top + 4), (1604, 402), 10, 12)
    coats = ("#4a3a3c", "#6b4a3c", "#3f3a46", "#8a6a52")
    loads = ("#c9543f", "#4f7fa8", "#d8a23e", "#5f8f6f")
    for i, (x, k) in enumerate(((742, 0.94), (862, 1.0), (986, 1.04), (1114, 1.08))):
        y = height(trail, x) + 8
        add(f'<ellipse cx="{x}" cy="{y}" rx="{50 * k}" ry="4" fill="#6e4a3a" opacity="0.35"/>')
        yak(x, y, k, coats[i], loads[i])
    herder(1212, height(trail, 1212) + 8, 1.0, "#a83f3a")
    herder(664, height(trail, 664) + 8, 0.92, "#3f6f8f")
    slope([(-20, 520), (300, 506), (640, 524), (980, 510), (1300, 526), (W + 20, 508)], "url(#front2)")
    add("</g>")
    return ("#9fbbe0", "#c0d2ea", "#efe8e4")


def main():
    scene, out = {"system": system, "shortcuts": shortcuts}[sys.argv[1]], sys.argv[2]
    top, middle, low = scene()
    defs = (
        grad("sky", (0, top, 1), (0.34, middle, 1), (0.62, low, 1), (1, low, 1))
        + grad("mist", (0, low, 0), (0.7, low, 0.62), (1, low, 0.85)) + grad("mist2", (0, low, 0), (1, low, 0.5))
        + grad("h1", (0, "#a3bbd2", 1), (0.3, "#c6d6e3", 1), (1, "#c6d6e3", 1))
        + grad("h2", (0, "#83a6b0", 1), (0.3, "#a9c4c8", 1), (1, "#a9c4c8", 1))
        + grad("near", (0, "#93a873", 1), (0.4, "#6d8a70", 1), (1, "#4c6c6c", 1))
        + grad("front", (0, "#5f8071", 1), (1, "#3f5f66", 1))
        + grad("gorge", (0, "#a9c4c8", 0), (0.12, "#93b4b8", 1), (1, "#5d8488", 1))
        + grad("dry", (0, "#d9b48e", 1), (0.35, "#b98a6c", 1), (1, "#8c6259", 1))
        + grad("front2", (0, "#a87862", 1), (1, "#6e4c50", 1))
        + '<filter id="soft" x="-20%" y="-200%" width="140%" height="500%"><feGaussianBlur stdDeviation="26 9"/></filter>'
    )
    with open(out, "w", encoding="utf-8") as file:
        file.write(f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {H}" width="{W}" height="{H}"><defs>{defs}</defs>'
                   f'<rect width="{W}" height="{H}" fill="url(#sky)"/>{"".join(h.out)}</svg>')


if __name__ == "__main__":
    main()
