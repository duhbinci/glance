"""Copenhagen, Hong Kong, Sydney, Bangkok, Madrid, Coral Gables and Fairfax for city_scenes.py.

Same rules as there: landmarks between x = 850 and 1840, only low things to the left, street
level at BASE. `s.over` holds what floats in front of the water.
"""

import math
import random

from city_scenes import BASE, W, WATER, cloud, mix, poplar, sun, tree


# ---------------------------------------------------------------- pieces


def sky(s, big=(1400, 110), small=(1850, 282)):
    cloud(s, *big, 1.3)
    cloud(s, *small, 0.9)
    sun(s, 1985, 150)


def quay(s, stone, lite, dark):
    s.depth = 0.0
    s.rect(0, BASE, W, WATER - BASE, stone)
    s.rect(0, BASE, W, 4, lite)
    for i in range(0, W, 46):
        s.rect(i, BASE + 10, 26, 1.6, dark)


def left_trees(s, seed, colors, k=27, size=(12, 18)):
    rnd = random.Random(seed)
    s.depth = 0.12
    for i in range(k):
        tree(s, 12 + i * 31 + rnd.uniform(-6, 6), BASE + 2, rnd.uniform(*size), rnd.choice(colors))
    s.depth = 0.0


def hills(s, points, color, depth):
    s.depth = depth
    d = f"M0 {BASE} L{points[0][0]} {points[0][1]}"
    for (x0, y0), (x1, y1) in zip(points, points[1:]):
        m = (x0 + x1) / 2
        d += f" C{m} {y0} {m} {y1} {x1} {y1}"
    s.path(d + f" V{BASE} Z", color)
    s.depth = 0.0


def tower(s, x, w, h, wall, rnd, step=15, col=11, lit=0.34, glass="#a9c3dc", side=True):
    """An office or flat tower with a grid of windows."""
    y = BASE - h
    s.rect(x, y, w, h, wall)
    if side:
        s.rect(x + w * 0.74, y, w * 0.26, h, mix(wall, "#26344f", 0.2))
    n = max(2, int((w - 6) / col))
    g = (w - 6) / n
    for r in range(int((h - 10) / step)):
        for i in range(n):
            s.window(x + 3 + i * g + g * 0.18, y + 8 + r * step, g * 0.64, step * 0.5, rnd.random() < lit, 0, glass)


def far_city(s, rnd, color, depth, lo, hi, x0=846, x1=W + 20):
    s.depth = depth
    x = x0
    while x < x1:
        w = rnd.uniform(34, 70)
        tower(s, x, w, rnd.uniform(lo, hi), color, rnd, 17, 13, 0.3, mix(color, "#ffffff", 0.35), side=False)
        x += w + rnd.uniform(0, 10)
    s.depth = 0.0


def dome(s, x, y, r, h, c, ribs=0, rib="#ffffff"):
    s.path(f"M{x - r} {y} C{x - r} {y - h * 0.62} {x - r * 0.55} {y - h * 0.94} {x} {y - h} "
           f"C{x + r * 0.55} {y - h * 0.94} {x + r} {y - h * 0.62} {x + r} {y} Z", c)
    s.path(f"M{x + r * 0.30} {y} C{x + r * 0.42} {y - h * 0.55} {x + r * 0.28} {y - h * 0.88} {x} {y - h} "
           f"C{x + r * 0.55} {y - h * 0.94} {x + r} {y - h * 0.62} {x + r} {y} Z", mix(c, "#26344f", 0.22))
    for i in range(ribs):
        t = -0.8 + 1.6 * i / max(1, ribs - 1)
        s.line(f"M{x + r * t:.1f} {y} Q{x + r * t:.1f} {y - h * 0.72:.1f} {x} {y - h}", rib, 1.5, o=0.7)


def arch(s, x, y, w, h, c):
    s.path(f"M{x - w / 2} {y} V{y - h + w / 2} A{w / 2} {w / 2} 0 0 1 {x + w / 2} {y - h + w / 2} V{y} Z", c)


def columns(s, x, y, w, h, n, c, shade):
    for i in range(n):
        cx = x + w * (i + 0.5) / n
        s.rect(cx - 3, y - h, 6, h, c)
        s.rect(cx + 1, y - h, 2, h, shade)
        s.rect(cx - 4.5, y - h, 9, 3, c)
        s.rect(cx - 4.5, y - 3, 9, 3, c)


def palm(s, x, y, h, lean=0.06, c="#4f8f5c"):
    tx, ty = x + h * lean, y - h
    s.line(f"M{x} {y} Q{x + h * lean * 0.2} {y - h * 0.55} {tx} {ty}", "#a98e6d", max(3, h * 0.045))
    for a in (-168, -140, -112, -68, -40, -12, 18, 162):
        r = h * 0.40
        dx, dy = math.cos(math.radians(a)) * r, math.sin(math.radians(a)) * r * 0.62
        ex, ey = tx + dx, ty + dy + r * 0.34
        k = c if a % 3 else mix(c, "#d9e59a", 0.28)
        s.path(f"M{tx:.1f} {ty:.1f} Q{tx + dx * 0.55:.1f} {ty + dy * 1.25 - 5:.1f} {ex:.1f} {ey:.1f} "
               f"Q{tx + dx * 0.5:.1f} {ty + dy * 0.75 + 5:.1f} {tx:.1f} {ty:.1f} Z", k)


def floating(s, draw):
    """Draws in front of the water."""
    keep, s.out = s.out, []
    draw()
    s.over += s.out
    s.out = keep


def hull(s, x, y, w, h, c, trim="#ffffff"):
    s.path(f"M{x - w / 2} {y - h} H{x + w / 2} L{x + w * 0.40} {y} H{x - w * 0.42} Z", c)
    s.rect(x - w / 2, y - h, w, 2.6, trim)
    s.rect(x - w * 0.46, y + 1, w * 0.9, 3, "#1f3d63", 1, o=0.28)


# ---------------------------------------------------------------- Copenhagen


def copenhagen(s):
    rnd = random.Random(4)
    sky(s)
    far_city(s, rnd, "#93a5c2", 0.62, 40, 74, -10)
    for x, h in ((300, 132), (420, 120), (540, 136)):  # wind turbines in the Oresund
        s.depth = 0.35
        s.line(f"M{x} {BASE} V{BASE - h}", "#ffffff", 3)
        for a in (-90, 30, 150):
            r = math.radians(a + x / 12)
            s.line(f"M{x} {BASE - h} l{44 * math.cos(r):.1f} {44 * math.sin(r):.1f}", "#ffffff", 2.6)
    s.depth = 0.0
    # Church of Our Saviour: the spire with an outside stair winding round it.
    cx, brick, lead, gold = 958, "#a9573f", "#4c5f5e", "#e8b838"
    s.rect(cx - 74, BASE - 104, 148, 104, brick)
    s.poly([(cx - 80, BASE - 102), (cx - 52, BASE - 146), (cx + 52, BASE - 146), (cx + 80, BASE - 102)], "#8d4a3c")
    for i in range(5):
        if i != 2:
            s.path(f"M{cx - 62 + i * 27} {BASE - 24} v-46 q8 -12 16 0 v46 Z", "#dbe6f0")
    s.rect(cx - 27, BASE - 222, 54, 222, mix(brick, "#ffffff", 0.06))
    s.rect(cx + 12, BASE - 222, 15, 222, mix(brick, "#33222f", 0.26))
    for y in (222, 160, 104):
        s.rect(cx - 31, BASE - y, 62, 6, "#e9dcc4")
    for y in (150, 92):
        arch(s, cx, BASE - y + 34, 17, 44, "#e9dcc4")
        s.window(cx - 5, BASE - y - 2, 10, 30, True, 4)
    s.circle(cx, BASE - 190, 13, "#24364f")
    s.circle(cx, BASE - 190, 10, gold)
    s.rect(cx - 21, BASE - 258, 42, 38, lead)
    arch(s, cx, BASE - 222, 15, 28, "#dbe6f0")
    s.poly([(cx - 25, BASE - 256), (cx, BASE - 382), (cx + 25, BASE - 256)], lead)
    s.poly([(cx + 7, BASE - 256), (cx, BASE - 382), (cx + 25, BASE - 256)], mix(lead, "#1b2c30", 0.35))
    for i in range(6):
        t = i / 6
        w = 31 * (1 - t) + 3
        y = BASE - 258 - 116 * t
        s.line(f"M{cx - w:.1f} {y:.1f} Q{cx} {y + 9 - 6 * t:.1f} {cx + w:.1f} {y - 12 + 4 * t:.1f}", gold, 4 - 2 * t)
    s.circle(cx, BASE - 388, 6.5, gold)
    s.line(f"M{cx} {BASE - 394} v-14", gold, 2.4)
    # Marble Church.
    cx = 1172
    s.rect(cx - 82, BASE - 92, 164, 92, "#e6decd")
    s.rect(cx + 48, BASE - 92, 34, 92, "#b9b3a8")
    s.rect(cx - 88, BASE - 98, 176, 8, "#f6f0e2")
    s.poly([(cx - 40, BASE - 98), (cx, BASE - 122), (cx + 40, BASE - 98)], "#f6f0e2")
    columns(s, cx - 38, BASE, 76, 88, 6, "#fbf7ec", "#c3bcad")
    for sg in (-1, 1):
        arch(s, cx + sg * 62, BASE - 16, 17, 48, "#8c9bb0")
    s.rect(cx - 58, BASE - 158, 116, 62, "#ded5c2")
    for i in range(8):
        arch(s, cx - 49 + i * 14, BASE - 104, 8, 42, "#8c9bb0")
    s.rect(cx - 63, BASE - 163, 126, 7, "#f6f0e2")
    dome(s, cx, BASE - 162, 60, 94, "#5fa08f", 7, gold)
    s.rect(cx - 9, BASE - 280, 18, 26, "#e9e0cd")
    dome(s, cx, BASE - 280, 10, 15, "#5fa08f")
    s.line(f"M{cx} {BASE - 294} v-17", gold, 2.6)
    # Nyhavn: a row of painted gable houses.
    colors = ("#d9503f", "#eeb53c", "#3f79a8", "#f0e2c4", "#e07a3d", "#6d9f80", "#c8475a", "#f3c75c", "#5b93b9", "#d97b5a", "#efd9ae", "#b9473d", "#e9a93a", "#4c86a6")
    x, i = 1282, 0
    while x < W:
        w, f = rnd.uniform(56, 76), rnd.choice((4, 4, 5))
        c, top = colors[i % len(colors)], BASE - f * 26 - 8
        if i % 3 == 1:
            s.path(f"M{x} {top} V{top - 14} H{x + w * 0.14} V{top - 28} H{x + w * 0.28} V{top - 42} H{x + w * 0.72} V{top - 28} H{x + w * 0.86} V{top - 14} H{x + w} V{top} Z", c)
        else:
            s.poly([(x - 2, top), (x + w * 0.24, top - 36), (x + w * 0.76, top - 36), (x + w + 2, top)], "#a34b39" if i % 2 else "#5c6476")
            s.rect(x + w / 2 - 10, top - 25, 20, 25, c)
            s.poly([(x + w / 2 - 13, top - 24), (x + w / 2, top - 35), (x + w / 2 + 13, top - 24)], c)
        s.rect(x + w * 0.66, top - 54, 9, 18, "#8c4a3c")
        s.window(x + w / 2 - 5, top - 20, 10, 14, rnd.random() < 0.7, 0, "#33475f")
        s.rect(x, top, w, BASE - top, c)
        s.rect(x + w * 0.9, top, w * 0.1, BASE - top, mix(c, "#33222f", 0.18))
        n = 3 if w < 66 else 4
        for r in range(f - 1):
            for k in range(n):
                wx = x + w * (k + 0.5) / n
                s.rect(wx - 6, top + 7 + r * 26, 12, 17, "#ffffff")
                s.window(wx - 4.4, top + 8.6 + r * 26, 8.8, 14, rnd.random() < 0.5, 0, "#40566f")
        s.rect(x, BASE - 26, w, 26, mix(c, "#33222f", 0.34))
        s.window(x + 6, BASE - 20, w * 0.46, 15, True, 0, "#cfdbe4")
        s.rect(x + w * 0.70, BASE - 21, 11, 21, "#2f3b4d")
        s.poly([(x + 2, BASE - 24), (x + w * 0.6, BASE - 24), (x + w * 0.64, BASE - 15), (x - 1, BASE - 15)], "#f6efe0" if i % 2 else "#c8475a")
        x += w + 1
        i += 1
    left_trees(s, 3, ("#5f8f62", "#6c9b66", "#4f8660"))
    for x in (1070, 1262):
        tree(s, x, BASE, 17)
    quay(s, "#b8b0a4", "#e6dfd2", "#918a80")

    def boats():
        for x, c, h in ((1392, "#7a4a34", 150), (1560, "#24506e", 172), (1744, "#8d3f36", 140)):
            for dx in (-22, 20):
                s.line(f"M{x + dx} {BASE + 22} v{-h + abs(dx - 20) * 0.5}", "#6b4c38", 3.4)
                s.line(f"M{x + dx - 17} {BASE + 22 - h * 0.62} h34", "#6b4c38", 2.2)
                s.line(f"M{x + dx - 15} {BASE + 20 - h * 0.60} h30", "#f5ecd8", 5)
            s.line(f"M{x - 66} {BASE + 16} L{x - 22} {BASE + 34 - h} L{x + 20} {BASE + 24 - h} L{x + 60} {BASE + 18}", "#6b5a4c", 1.2)
            hull(s, x, BASE + 42, 122, 21, c, "#f3dfa8")
        # The Little Mermaid on her rock.
        x, y = 800, BASE + 38
        s.path(f"M{x - 40} {y + 4} Q{x - 34} {y - 20} {x - 12} {y - 25} Q{x + 14} {y - 30} {x + 30} {y - 13} Q{x + 42} {y - 4} {x + 44} {y + 4} Z", "#8d8b87")
        s.path(f"M{x - 4} {y - 27} Q{x + 18} {y - 30} {x + 31} {y - 12} Q{x + 42} {y - 4} {x + 44} {y + 4} H{x + 14} Z", "#6d6d70")
        b, d = "#4f7d70", "#355c55"
        s.path(f"M{x - 13} {y - 26} C{x - 16} {y - 42} {x - 9} {y - 50} {x - 5} {y - 56} C{x + 2} {y - 53} {x + 5} {y - 42} {x + 5} {y - 33} C{x + 17} {y - 37} {x + 27} {y - 30} {x + 24} {y - 20} C{x + 31} {y - 14} {x + 36} {y - 10} {x + 42} {y - 12} L{x + 34} {y - 4} C{x + 22} {y - 6} {x + 15} {y - 14} {x + 11} {y - 24} Z", b)
        s.circle(x - 3, y - 61, 6.4, b)
        s.path(f"M{x - 9} {y - 62} Q{x - 10} {y - 70} {x - 2} {y - 69} Q{x + 4} {y - 68} {x + 3} {y - 62} Q{x - 4} {y - 66} {x - 9} {y - 54} Z", d)
        s.line(f"M{x - 6} {y - 52} Q{x + 5} {y - 44} {x + 13} {y - 33}", d, 3)

    floating(s, boats)


# ---------------------------------------------------------------- Hong Kong


def hong_kong(s):
    rnd = random.Random(8)
    sky(s, (1290, 92), (1870, 276))
    hills(s, [(0, 560), (300, 540), (560, 520), (860, 440), (1120, 352), (1380, 300), (1600, 352), (1840, 306), (2060, 366), (W, 420)], "#6f9f8b", 0.36)
    s.depth = 0.10  # Peak Tower
    s.rect(1366, 292, 28, 22, "#cfd8e2")
    s.path("M1342 288 Q1380 318 1418 288 L1410 280 Q1380 300 1350 280 Z", "#e9eef4")
    s.depth = 0.0
    hills(s, [(0, 584), (400, 572), (800, 540), (1100, 470), (1500, 430), (1900, 452), (W, 490)], "#5f9079", 0.24)
    far_city(s, rnd, "#a9b7cd", 0.40, 90, 214, 872)
    # Two International Finance Centre.
    x = 1108
    s.path(f"M{x} {BASE} V{BASE - 330} Q{x + 3} {BASE - 372} {x + 16} {BASE - 386} H{x + 62} Q{x + 75} {BASE - 372} {x + 78} {BASE - 330} V{BASE} Z", "#bccbdc")
    s.path(f"M{x + 56} {BASE} V{BASE - 386} H{x + 62} Q{x + 75} {BASE - 372} {x + 78} {BASE - 330} V{BASE} Z", "#8ba1bd")
    for i in range(7):
        s.rect(x + 14 + i * 8, BASE - 398 + abs(i - 3) * 2, 3, 20, "#dbe5ef")
    for r in range(25):
        s.rect(x + 2, BASE - 340 + r * 13.4, 74, 1.6, "#8ba1bd")
        for k in range(6):
            s.window(x + 6 + k * 12, BASE - 337 + r * 13.4, 8, 7, rnd.random() < 0.36, 0, "#a4b8cf")
    # HSBC.
    x = 1222
    tower(s, x, 78, 206, "#c7cfd9", rnd, 14, 10, 0.4)
    for y in (206, 154, 102, 50):
        s.line(f"M{x} {BASE - y + 26} L{x + 39} {BASE - y + 4} L{x + 78} {BASE - y + 26}", "#5d6d82", 3.4)
    for dx in (0, 25, 50, 74):
        s.rect(x + dx, BASE - 218, 4, 218, "#5d6d82")
    # Bank of China: glass prisms with bright cross braces.
    x, a, b, li = 1330, "#7fa9cc", "#5f88b0", "#f2f7fc"
    s.poly([(x, BASE), (x, BASE - 178), (x + 46, BASE - 224), (x + 46, BASE)], a)
    s.poly([(x + 46, BASE), (x + 46, BASE - 330), (x + 92, BASE - 284), (x + 92, BASE)], b)
    s.poly([(x + 23, BASE), (x + 23, BASE - 262), (x + 46, BASE - 330), (x + 46, BASE)], mix(a, "#ffffff", 0.22))
    for y in (0, 92, 184):
        s.line(f"M{x} {BASE - y} L{x + 92} {BASE - y - 92} M{x + 92} {BASE - y} L{x} {BASE - y - 92}" if y < 100
               else f"M{x + 23} {BASE - y} L{x + 92} {BASE - y - 80} M{x + 92} {BASE - y} L{x + 30} {BASE - y - 88}", li, 3)
        s.line(f"M{x} {BASE - y} H{x + 92}" if y < 180 else f"M{x + 23} {BASE - y} H{x + 92}", li, 2.4)
    s.line(f"M{x} {BASE} V{BASE - 178} L{x + 46} {BASE - 224} M{x + 46} {BASE} V{BASE - 330} L{x + 92} {BASE - 284} V{BASE}", li, 3)
    for dx in (40, 52):
        s.line(f"M{x + dx} {BASE - 326} V{BASE - 392}", li, 2.6)
    tower(s, 1436, 58, 188, "#d8c9b4", rnd)
    tower(s, 1500, 50, 232, "#a9bfd6", rnd)
    # Central Plaza with its stepped crown.
    x = 1564
    tower(s, x, 74, 272, "#c9b68d", rnd, 14, 10, 0.4, "#a8b5c4")
    s.poly([(x, BASE - 272), (x + 37, BASE - 336), (x + 74, BASE - 272)], "#e4cf95")
    s.poly([(x + 44, BASE - 272), (x + 37, BASE - 336), (x + 74, BASE - 272)], "#b89a5c")
    s.line(f"M{x + 37} {BASE - 334} v-62", "#e9eef4", 3)
    tower(s, 1650, 56, 170, "#b4c2d4", rnd)
    tower(s, 1712, 48, 206, "#d3b9a4", rnd)
    for x, w, h, c in ((1846, 56, 196, "#bccbdc"), (1910, 50, 236, "#a9bfd6"), (1968, 62, 168, "#d8c9b4"), (2040, 48, 222, "#bccbdc"), (2098, 58, 182, "#d3b9a4"), (2166, 52, 240, "#a9bfd6"), (2226, 60, 176, "#c7cfd9"), (2292, 50, 214, "#bccbdc"), (884, 52, 172, "#d3b9a4"), (944, 48, 214, "#b4c2d4"), (1000, 54, 160, "#d8c9b4"), (1058, 46, 196, "#c7cfd9")):
        tower(s, x, w, h, c, rnd)
    # Convention centre: the bird-wing roof on the water.
    s.rect(1660, BASE - 40, 200, 40, "#8fb2ce")
    for i in range(17):
        s.rect(1664 + i * 12, BASE - 38, 2, 38, "#dbe8f2")
    s.path(f"M1634 {BASE - 36} Q1700 {BASE - 98} 1772 {BASE - 88} Q1846 {BASE - 80} 1892 {BASE - 34} Q1820 {BASE - 62} 1760 {BASE - 56} Q1690 {BASE - 56} 1634 {BASE - 36} Z", "#f1f5f9")
    s.path(f"M1680 {BASE - 62} Q1740 {BASE - 112} 1826 {BASE - 82} Q1760 {BASE - 90} 1680 {BASE - 62} Z", "#cbd7e3")
    # Observation wheel.
    cx, cy, r = 1262, BASE - 46, 42
    s.line(f"M{cx - 20} {BASE} L{cx} {cy} L{cx + 20} {BASE}", "#ffffff", 3)
    for i in range(12):
        t = math.pi * i / 6
        s.line(f"M{cx} {cy} L{cx + r * math.cos(t):.1f} {cy + r * math.sin(t):.1f}", "#ffffff", 1.1)
        s.circle(cx + r * math.cos(t), cy + r * math.sin(t), 3.6, "#e8554a" if i % 2 else "#f4c451")
    pts = " ".join(f"{'M' if i == 0 else 'L'}{cx + r * math.cos(math.pi * i / 18):.1f} {cy + r * math.sin(math.pi * i / 18):.1f}" for i in range(37))
    s.line(pts, "#ffffff", 2.8)
    left_trees(s, 6, ("#4f8a62", "#5c9a68", "#468058"))
    quay(s, "#aab3bd", "#dde3e9", "#87919d")

    def boats():
        x, y = 960, BASE + 46  # junk with red battened sails
        hull(s, x, y, 150, 20, "#6b3f2e", "#e2b25c")
        s.poly([(x + 52, y - 18), (x + 80, y - 34), (x + 74, y - 18)], "#6b3f2e")
        s.poly([(x - 75, y - 18), (x - 84, y - 38), (x - 48, y - 34), (x - 46, y - 18)], "#7f4c36")
        for mx, h, w in ((x - 48, 78, 38), (x - 4, 132, 66), (x + 46, 92, 44)):
            s.line(f"M{mx} {y - 18} v{-h - 6}", "#54382c", 3.2)
            s.path(f"M{mx - w * 0.30} {y - 24} L{mx - w * 0.16} {y - 18 - h * 0.92} Q{mx + w * 0.3} {y - 24 - h} {mx + w * 0.52} {y - 18 - h * 0.66} Q{mx + w * 0.82} {y - 18 - h * 0.3} {mx + w * 0.62} {y - 27} Z", "#c8402f")
            for k in range(1, 6):
                t = k / 6
                s.line(f"M{mx - w * (0.30 - 0.14 * t):.1f} {y - 24 - h * 0.88 * t:.1f} L{mx + w * (0.70 - 0.2 * t * t):.1f} {y - 27 - h * 0.66 * t:.1f}", "#8f2a24", 1.8)
        x = 1470  # Star Ferry
        hull(s, x, y, 128, 15, "#2e6b52")
        s.rect(x - 52, y - 28, 104, 13, "#ffffff")
        s.rect(x - 46, y - 40, 92, 11, "#ffffff")
        for i in range(10):
            s.window(x - 47 + i * 9.6, y - 25, 6, 7, True, 0, "#4b6a86")
        s.rect(x - 50, y - 43, 100, 4, "#2e6b52")
        s.rect(x - 6, y - 56, 13, 14, "#2e6b52")

    floating(s, boats)


# ---------------------------------------------------------------- Sydney


def sydney(s):
    rnd = random.Random(15)
    sky(s, (1330, 96), (1870, 262))
    hills(s, [(0, 578), (300, 566), (620, 576), (900, 566), (1400, 572), (1900, 556), (W, 566)], "#6f9a78", 0.34)
    far_city(s, rnd, "#a7b6cd", 0.42, 70, 186, 1240)
    s.depth = 0.12
    for x, w, h, c in ((1650, 54, 214, "#b7c6d8"), (1712, 60, 262, "#9fb6cf"), (1846, 58, 236, "#c8cfd8"), (1912, 50, 190, "#d6c7b3"), (1970, 62, 270, "#a9bfd6"), (2040, 54, 206, "#b7c6d8"), (2102, 60, 246, "#c8cfd8"), (2170, 54, 184, "#a9bfd6"), (2232, 60, 224, "#d6c7b3"), (2298, 50, 260, "#b7c6d8")):
        tower(s, x, w, h, c, rnd)
    x, gold = 1802, "#e2b04a"  # Sydney Tower
    s.poly([(x - 5, BASE), (x - 3, BASE - 296), (x + 3, BASE - 296), (x + 5, BASE)], "#cbb489")
    for sg in (-1, 1):
        s.line(f"M{x + sg * 18} {BASE - 120} Q{x + sg * 5} {BASE - 200} {x + sg * 15} {BASE - 292}", "#e8dcc0", 1.4)
    s.path(f"M{x - 17} {BASE - 296} L{x - 25} {BASE - 318} H{x + 25} L{x + 17} {BASE - 296} Z", gold)
    s.rect(x - 25, BASE - 330, 50, 13, mix(gold, "#ffffff", 0.25), 2)
    s.rect(x - 24, BASE - 326, 48, 4, "#5b4a34")
    s.rect(x - 15, BASE - 341, 30, 11, gold, 2)
    s.line(f"M{x} {BASE - 340} v-52", "#e8dcc0", 3)
    s.depth = 0.0
    # Harbour Bridge.
    x0, x1, deck, steel, dark = 1196, 1640, BASE - 74, "#66758a", "#48566b"
    mid, half = (x0 + x1) / 2, (x1 - x0) / 2
    top = lambda x: BASE - 96 - 152 * (1 - ((x - mid) / half) ** 2)
    low = lambda x: BASE - 22 - 184 * (1 - ((x - mid) / half) ** 2)
    n = 22
    xs = [x0 + (x1 - x0) * i / n for i in range(n + 1)]
    for i, x in enumerate(xs):
        if low(x) < deck:
            s.line(f"M{x:.1f} {low(x):.1f} V{deck}", dark, 1.7)
        s.line(f"M{x:.1f} {top(x):.1f} V{low(x):.1f}", steel, 2.6)
        if i < n:
            a, b = (x, xs[i + 1]) if i < n / 2 else (xs[i + 1], x)
            s.line(f"M{a:.1f} {top(a):.1f} L{b:.1f} {low(b):.1f}", steel, 2)
    for f, w in ((top, 6), (low, 7)):
        s.line("M" + " L".join(f"{x:.1f} {f(x):.1f}" for x in xs), steel, w)
    s.rect(x0 - 120, deck, x1 - x0 + 330, 9, dark)
    s.rect(x0 - 120, deck, x1 - x0 + 330, 2.4, "#94a3b7")
    for i in range(7):
        s.rect(x0 - 112 + i * 17, deck + 8, 5, 66, "#a39a8b")
        s.rect(x1 + 40 + i * 24, deck + 8, 5, 66, "#a39a8b")
    for px in (x0 - 26, x1 - 6):  # granite pylons
        s.poly([(px - 2, BASE), (px + 2, BASE - 150), (px + 30, BASE - 150), (px + 34, BASE)], "#d3c2a4")
        s.poly([(px + 20, BASE), (px + 20, BASE - 150), (px + 30, BASE - 150), (px + 34, BASE)], "#a8967a")
        s.rect(px - 1, BASE - 156, 34, 8, "#e6d8bc")
        arch(s, px + 13, BASE - 88, 10, 36, "#7f7260")
    s.line(f"M{mid} {top(mid)} v-30", "#e8edf3", 2)
    s.poly([(mid, top(mid) - 30), (mid + 22, top(mid) - 25), (mid, top(mid) - 17)], "#2f56a5")
    # Opera House.
    g = 896
    s.path(f"M{g - 60} {BASE} L{g - 44} {BASE - 24} H{g + 250} L{g + 268} {BASE} Z", "#c9ab8b")
    s.rect(g - 44, BASE - 24, 294, 4, "#ead2b4")
    for i in range(20):
        s.rect(g - 34 + i * 14, BASE - 15, 7, 5, "#8f735d")

    def shell(x, w, h, flip=1):
        y = BASE - 22
        tip = x + flip * w * 0.92
        s.path(f"M{x} {y} C{x + flip * w * 0.02} {y - h * 0.62} {x + flip * w * 0.42} {y - h * 0.94} {tip} {y - h} "
               f"C{x + flip * w * 0.80} {y - h * 0.62} {x + flip * w * 0.76} {y - h * 0.26} {x + flip * w * 0.80} {y} Z", "#fbf8f0")
        s.path(f"M{x + flip * w * 0.44} {y} C{x + flip * w * 0.46} {y - h * 0.5} {x + flip * w * 0.62} {y - h * 0.84} {tip} {y - h} "
               f"C{x + flip * w * 0.80} {y - h * 0.62} {x + flip * w * 0.76} {y - h * 0.26} {x + flip * w * 0.80} {y} Z", "#d5dbe4")
        s.path(f"M{x + flip * w * 0.80} {y} C{x + flip * w * 0.77} {y - h * 0.26} {x + flip * w * 0.81} {y - h * 0.58} {tip} {y - h} "
               f"C{x + flip * w * 0.94} {y - h * 0.5} {x + flip * w * 0.98} {y - h * 0.2} {x + flip * w * 1.02} {y} Z",
               "#ffcf6b" if s.phase in ("night", "dusk") else "#7f93ab", raw=s.phase in ("night", "dusk"))
        for k in (0.2, 0.42, 0.62):
            s.line(f"M{x + flip * w * k * 0.9:.1f} {y - 2} Q{x + flip * w * (k * 0.8 + 0.05):.1f} {y - h * 0.6:.1f} {x + flip * w * (0.52 + k * 0.5):.1f} {y - h * (0.82 + k * 0.2):.1f}", "#dfd9cb", 1.1)

    shell(g + 250, 58, 58, -1)
    shell(g + 128, 92, 112)
    shell(g + 78, 98, 142)
    shell(g + 16, 106, 164)
    shell(g - 26, 84, 98)
    left_trees(s, 9, ("#4f8a62", "#64996a", "#5b8c74"))
    quay(s, "#bfae97", "#e8dcc6", "#988a76")

    def boats():
        x, y = 1420, BASE + 46  # green and yellow harbour ferry
        hull(s, x, y, 142, 17, "#2f6a4d", "#f1c54b")
        s.rect(x - 58, y - 32, 116, 15, "#f4ead0")
        s.rect(x - 42, y - 45, 84, 13, "#f4ead0")
        for i in range(11):
            s.window(x - 54 + i * 10, y - 29, 6.5, 8, True, 0, "#48637c")
        s.rect(x - 45, y - 48, 90, 4, "#2f6a4d")
        s.rect(x - 5, y - 64, 12, 17, "#f1c54b")
        for x, h, c in ((770, 84, "#ffffff"), (1690, 74, "#f4e3c4")):
            s.line(f"M{x} {y - 8} v{-h}", "#6c5a4c", 2.4)
            s.poly([(x + 3, y - h - 6), (x + 3, y - 14), (x + h * 0.48, y - 14)], c)
            s.poly([(x - 3, y - h + 6), (x - 3, y - 14), (x - h * 0.32, y - 14)], mix(c, "#7b93b5", 0.3))
            hull(s, x, y, h * 0.86, 9, "#35557c")

    floating(s, boats)


# ---------------------------------------------------------------- Bangkok


def thai_roof(s, x, y, w, h, main="#d9632f", edge="#3f7d57", gold="#eec04a"):
    """One tier of a temple roof, seen from the side of the gable."""
    s.path(f"M{x - w / 2} {y} Q{x - w * 0.20} {y - h * 0.36} {x} {y - h} Q{x + w * 0.20} {y - h * 0.36} {x + w / 2} {y} Z", edge)
    s.path(f"M{x - w * 0.42} {y} Q{x - w * 0.16} {y - h * 0.34} {x} {y - h * 0.86} Q{x + w * 0.16} {y - h * 0.34} {x + w * 0.42} {y} Z", main)
    s.path(f"M{x - w * 0.27} {y} Q{x - w * 0.09} {y - h * 0.28} {x} {y - h * 0.62} Q{x + w * 0.09} {y - h * 0.28} {x + w * 0.27} {y} Z", gold)
    s.line(f"M{x - w / 2 - 5} {y - 6} Q{x - w / 2} {y + 1} {x - w * 0.44} {y - 4} Q{x - w * 0.20} {y - h * 0.36} {x} {y - h} Q{x + w * 0.20} {y - h * 0.36} {x + w * 0.44} {y - 4} Q{x + w / 2} {y + 1} {x + w / 2 + 5} {y - 6}", gold, 3)
    s.path(f"M{x - 3} {y - h + 2} Q{x - 6} {y - h - 12} {x + 1} {y - h - 22} Q{x + 1} {y - h - 10} {x + 4} {y - h + 2} Z", gold)


def prang(s, x, y, h, w):
    """A Khmer-style tower, as at Wat Arun, covered in porcelain."""
    a, b, c = "#efe6d4", "#c2b8a8", "#c9a35a"
    for i in range(5):
        t = i / 5
        ww, hh = w * (1 - 0.13 * i), h * 0.075
        yy = y - i * hh
        s.rect(x - ww / 2, yy - hh, ww, hh + 1, a if i % 2 else mix(a, b, 0.35))
        s.rect(x + ww * 0.24, yy - hh, ww * 0.26, hh + 1, b)
        s.rect(x - ww / 2 - 2, yy - hh, ww + 4, max(1.6, h * 0.008), c)
        for k in range(int(ww / 9)):
            s.rect(x - ww / 2 + 3 + k * 9, yy - hh * 0.62, 4, hh * 0.42, ("#5f9a8a", "#c8625a", "#d9a441")[(k + i) % 3], 1)
        del t
    b0 = y - 5 * h * 0.075
    s.rect(x - w * 0.045, b0 - 1, w * 0.09, y - b0, "#dccfb8")
    r = w * 0.20
    s.rect(x - r, b0 - h * 0.13, 2 * r, h * 0.135, a)
    s.rect(x + r * 0.4, b0 - h * 0.13, r * 0.6, h * 0.135, b)
    arch(s, x, b0, r * 0.7, h * 0.11, "#6c5a50")
    yy = b0 - h * 0.13
    s.path(f"M{x - r * 1.06} {yy} C{x - r * 1.02} {yy - h * 0.22} {x - r * 0.62} {yy - h * 0.34} {x} {yy - h * 0.37} C{x + r * 0.62} {yy - h * 0.34} {x + r * 1.02} {yy - h * 0.22} {x + r * 1.06} {yy} Z", a)
    s.path(f"M{x + r * 0.36} {yy} C{x + r * 0.42} {yy - h * 0.2} {x + r * 0.3} {yy - h * 0.32} {x} {yy - h * 0.37} C{x + r * 0.62} {yy - h * 0.34} {x + r * 1.02} {yy - h * 0.22} {x + r * 1.06} {yy} Z", b)
    for k in range(7):
        t = k / 7
        rr = r * 1.05 * math.sqrt(max(0.02, 1 - t * t * 0.96))
        s.line(f"M{x - rr:.1f} {yy - h * 0.35 * t:.1f} H{x + rr:.1f}", c, max(1, h * 0.006))
    s.line(f"M{x} {yy - h * 0.36} V{yy - h * 0.50}", c, max(1.6, h * 0.011))
    s.line(f"M{x - h * 0.02} {yy - h * 0.44} L{x} {yy - h * 0.40} L{x + h * 0.02} {yy - h * 0.44}", c, max(1.4, h * 0.008))


def bangkok(s):
    rnd = random.Random(21)
    sky(s, (1410, 92), (1872, 282))
    far_city(s, rnd, "#a9b4cc", 0.56, 60, 180, -10)
    s.depth = 0.16  # King Power Mahanakhon with its pixel cut
    x, w, h = 1698, 74, 352
    tower(s, x, w, h, "#9fb7cf", rnd, 13, 10, 0.36)
    for i in range(15):
        for k in range(3):
            if (i + k * 2) % 4 < 2:
                s.rect(x + w - 13 * (k + 1) + rnd.uniform(-2, 2), BASE - h + 34 + i * 14, 14, 13, "#dfeaf3" if (i + k) % 2 else "#6f8bab")
    for x, w, h, c in ((1788, 50, 214, "#c7cfd9"), (1846, 58, 262, "#b4c6d8"), (1912, 52, 188, "#d6c9b6"), (1972, 60, 236, "#a9bfd6"), (2040, 54, 172, "#c7cfd9"), (2102, 58, 252, "#b4c6d8"), (2168, 56, 196, "#d6c9b6"), (2232, 58, 226, "#a9bfd6"), (2298, 50, 180, "#c7cfd9")):
        tower(s, x, w, h, c, rnd)
    s.depth = 0.0
    # Wat Arun.
    for x, h, w in ((892, 170, 74), (1196, 170, 74), (958, 196, 84), (1130, 196, 84)):
        prang(s, x, BASE, h, w)
    prang(s, 1044, BASE, 384, 202)
    # Giant Swing.
    x, red = 1290, "#c23b2c"
    for sg in (-1, 1):
        s.line(f"M{x + sg * 32} {BASE} L{x + sg * 20} {BASE - 196}", red, 7)
        s.line(f"M{x + sg * 46} {BASE} L{x + sg * 26} {BASE - 116}", red, 4)
    s.rect(x - 33, BASE - 186, 66, 7, red)
    s.path(f"M{x - 42} {BASE - 204} Q{x - 30} {BASE - 196} {x - 20} {BASE - 202} Q{x} {BASE - 232} {x + 20} {BASE - 202} Q{x + 30} {BASE - 196} {x + 42} {BASE - 204} L{x + 34} {BASE - 190} H{x - 34} Z", red)
    s.rect(x - 52, BASE - 10, 104, 10, "#e9e0cf")
    # Grand Palace: golden chedi and the Emerald Buddha temple.
    x, g, gd = 1398, "#eabb3d", "#bd8b22"
    for i, w in enumerate((92, 78, 66)):
        s.rect(x - w / 2, BASE - 12 * (i + 1), w, 13, mix(g, "#ffffff", 0.15 * (i % 2)))
        s.rect(x + w * 0.2, BASE - 12 * (i + 1), w * 0.3, 13, gd)
    s.path(f"M{x - 34} {BASE - 36} C{x - 34} {BASE - 82} {x - 17} {BASE - 100} {x - 10} {BASE - 112} H{x + 10} C{x + 17} {BASE - 100} {x + 34} {BASE - 82} {x + 34} {BASE - 36} Z", g)
    s.path(f"M{x + 9} {BASE - 36} C{x + 14} {BASE - 82} {x + 8} {BASE - 100} {x + 3} {BASE - 112} H{x + 10} C{x + 17} {BASE - 100} {x + 34} {BASE - 82} {x + 34} {BASE - 36} Z", gd)
    s.rect(x - 13, BASE - 122, 26, 11, g)
    for i in range(9):
        w = 21 - i * 2
        s.rect(x - w / 2, BASE - 130 - i * 8, w, 6.4, g if i % 2 else mix(g, "#ffffff", 0.3), 2)
    s.poly([(x - 3, BASE - 198), (x, BASE - 262), (x + 3, BASE - 198)], g)
    x = 1558
    s.rect(x - 104, BASE - 16, 208, 16, "#efe8d9")
    s.rect(x - 90, BASE - 84, 180, 70, "#f3e7cc")
    columns(s, x - 90, BASE - 16, 180, 66, 9, "#e2b04a", "#b07f2a")
    for i in range(3):
        s.path(f"M{x - 44 + i * 36} {BASE - 16} v-38 q8 -14 16 0 v38 Z", "#7a3f33")
    thai_roof(s, x, BASE - 78, 232, 74)
    thai_roof(s, x, BASE - 110, 172, 74)
    thai_roof(s, x, BASE - 142, 116, 72)
    for x, h in ((1246, 96), (1340, 84), (1462, 74), (1672, 100), (1836, 92)):
        palm(s, x, BASE, h, 0.05 if x % 4 else -0.05)
    left_trees(s, 13, ("#4c8a57", "#5f9c5f", "#3f7d57"))
    for x in (150, 372, 610, 770):
        palm(s, x, BASE, 66, 0.07)
    quay(s, "#c9b99c", "#ecdfc4", "#a19272")

    def boats():
        for x, c in ((760, "#b5472f"), (1500, "#2f7a6a")):  # long-tail boats
            y = BASE + 46
            s.path(f"M{x - 96} {y - 34} Q{x - 74} {y - 12} {x - 30} {y - 11} H{x + 74} Q{x + 86} {y - 12} {x + 94} {y - 18} Q{x + 84} {y + 2} {x + 60} {y + 2} H{x - 40} Q{x - 82} {y} {x - 96} {y - 34} Z", "#7a4a30")
            s.line(f"M{x - 92} {y - 27} Q{x - 72} {y - 9} {x - 30} {y - 8} H{x + 84}", "#eec04a", 2.4)
            for dx in (-22, 10, 42):
                s.line(f"M{x + dx} {y - 10} v-22", "#6b4a36", 2)
            s.path(f"M{x - 34} {y - 31} Q{x + 10} {y - 42} {x + 56} {y - 31} V{y - 27} H{x - 34} Z", c)
            for k, col in enumerate(("#e8554a", "#f4c451", "#5a8ed0")):
                s.line(f"M{x - 92 + k * 2} {y - 28 + k * 3} l{-5 + k * 2} 15", col, 2.6)
            s.line(f"M{x + 80} {y - 16} L{x + 122} {y - 1}", "#4c4c55", 2.2)

    floating(s, boats)


# ---------------------------------------------------------------- Madrid


def madrid_house(s, x, w, floors, wall, rnd):
    top = BASE - floors * 27 - 6
    s.rect(x, top, w, BASE - top, wall)
    s.rect(x + w * 0.9, top, w * 0.1, BASE - top, mix(wall, "#4a3040", 0.2))
    s.poly([(x - 4, top), (x + 8, top - 16), (x + w - 8, top - 16), (x + w + 4, top)], "#b5654a")
    s.rect(x - 4, top - 1, w + 8, 4, "#f7efdf")
    n = max(2, int(w / 24))
    for r in range(floors):
        for k in range(n):
            wx = x + w * (k + 0.5) / n
            yy = top + 8 + r * 27
            s.rect(wx - 6.5, yy - 1, 13, 20, "#fbf5e8")
            s.window(wx - 4.6, yy + 1, 9.2, 17, rnd.random() < 0.45, 0, "#53677f")
            s.rect(wx - 8.5, yy + 13, 17, 1.6, "#3b4354")
            for q in range(5):
                s.rect(wx - 8 + q * 4, yy + 13, 1, 7, "#3b4354")


def madrid(s):
    rnd = random.Random(31)
    sky(s, (1360, 110), (1872, 280))
    hills(s, [(0, 540), (260, 506), (520, 520), (780, 470), (1040, 500), (1320, 452), (1620, 492), (1920, 446), (W, 484)], "#8a9dc0", 0.44)
    s.depth = 0.34  # Cuatro Torres
    for x, w, h, c, k in ((1586, 40, 282, "#93abc8", 0), (1642, 42, 300, "#a9bdd4", 1), (1702, 38, 286, "#8aa5c4", 2), (1756, 42, 292, "#b4c4d8", 3)):
        tower(s, x, w, h, c, rnd, 13, 10, 0.3)
        if k == 0:
            s.path(f"M{x} {BASE - h} Q{x + w / 2} {BASE - h - 20} {x + w} {BASE - h} Z", c)
        if k == 1:
            s.poly([(x, BASE - h), (x + w, BASE - h - 26), (x + w, BASE - h)], c)
    s.depth = 0.26
    x = 850
    while x < W + 30:
        w = rnd.uniform(70, 104)
        madrid_house(s, x, w, rnd.choice((3, 4, 4)), rnd.choice(("#e9c99a", "#e3b58c", "#efdcb8", "#dfa27f")), rnd)
        x += w + 2
    s.depth = 0.0
    # Edificio Metropolis on its corner.
    x, st, sh, li = 938, "#eee5d3", "#b9ae9d", "#fffaf0"
    s.rect(x - 60, BASE - 168, 120, 168, st)
    s.rect(x + 26, BASE - 168, 34, 168, sh)
    for r in range(5):
        for k in range(5):
            s.window(x - 52 + k * 22.4, BASE - 156 + r * 31, 12, 20, rnd.random() < 0.5, 5 if r == 0 else 0, "#5d7189")
        s.rect(x - 62, BASE - 164 + r * 31 + 28, 124, 2.4, li)
    s.rect(x - 65, BASE - 175, 130, 9, li)
    columns(s, x - 34, BASE - 175, 68, 44, 6, li, sh)
    s.rect(x - 38, BASE - 226, 76, 8, li)
    dome(s, x, BASE - 225, 37, 56, "#465a75", 5, "#e8b838")
    s.rect(x - 7, BASE - 292, 14, 13, li)
    s.circle(x, BASE - 297, 6, "#e8b838")
    s.path(f"M{x - 4} {BASE - 300} Q{x - 7} {BASE - 318} {x} {BASE - 326} Q{x + 6} {BASE - 316} {x + 4} {BASE - 300} Z", "#59606e")
    for sg in (-1, 1):
        s.path(f"M{x + sg * 2} {BASE - 316} q{sg * 15} -20 {sg * 25} -15 q{-sg * 5} 15 {-sg * 23} 24 Z", "#59606e")
    # Puerta de Alcala.
    x, st, sh, li = 1158, "#e2d6c2", "#a99d8c", "#f8f1e2"
    w, h = 224, 98
    s.rect(x - w / 2, BASE - h, w, h, st)
    for k, (dx, aw, ah) in enumerate(((-88, 24, 50), (-45, 31, 74), (0, 34, 78), (45, 31, 74), (88, 24, 50))):
        if k in (0, 4):
            s.rect(x + dx - aw / 2, BASE - ah, aw, ah, "#7f93ad")
        else:
            arch(s, x + dx, BASE, aw, ah, "#8da5c2")
            s.line(f"M{x + dx - aw / 2} {BASE} V{BASE - ah + aw / 2} A{aw / 2} {aw / 2} 0 0 1 {x + dx + aw / 2} {BASE - ah + aw / 2} V{BASE}", li, 2.6)
    for dx in (-108, -68, -23, 23, 68, 108):
        s.rect(x + dx - 3.5, BASE - h + 6, 7, h - 6, li)
        s.rect(x + dx + 1, BASE - h + 6, 2.5, h - 6, sh)
    s.rect(x - w / 2 - 5, BASE - h - 7, w + 10, 9, li)
    s.rect(x - 42, BASE - h - 36, 84, 30, st)
    s.rect(x - 30, BASE - h - 30, 60, 17, sh)
    s.path(f"M{x - 46} {BASE - h - 35} Q{x} {BASE - h - 66} {x + 46} {BASE - h - 35} Z", li)
    for dx in (-92, -66, 66, 92):
        s.path(f"M{x + dx - 5} {BASE - h - 7} q5 -23 10 0 Z", li)
    # Cibeles Palace.
    x, wt, ws, wd = 1470, "#f7f3ea", "#c3c5cc", "#8a93a4"
    s.rect(x - 152, BASE - 112, 304, 112, wt)
    for r in range(3):
        for k in range(17):
            wx = x - 142 + k * 17.8
            if abs(wx - x) > 44:
                s.window(wx - 4.5, BASE - 102 + r * 33, 9, 20, rnd.random() < 0.5, 4, "#6c8099")
    for i in range(30):
        s.poly([(x - 150 + i * 10.4, BASE - 112), (x - 145 + i * 10.4, BASE - 124), (x - 140 + i * 10.4, BASE - 112)], wt)
    for sg in (-1, 1):
        tx = x + sg * 118
        s.rect(tx - 19, BASE - 164, 38, 164, wt)
        s.rect(tx + 6, BASE - 164, 13, 164, ws)
        for y in (150, 118, 82, 46):
            s.window(tx - 9, BASE - y, 7, 18, True, 3, "#6c8099")
        s.poly([(tx - 22, BASE - 162), (tx, BASE - 212), (tx + 22, BASE - 162)], wd)
        for k in (-1, 1):
            s.poly([(tx + k * 17 - 3, BASE - 160), (tx + k * 17, BASE - 188), (tx + k * 17 + 3, BASE - 160)], wt)
    s.rect(x - 46, BASE - 206, 92, 206, wt)
    s.rect(x + 18, BASE - 206, 28, 206, ws)
    for k in (-1, 0, 1):
        arch(s, x + k * 25, BASE, 18, 52, "#5d7189")
        s.window(x + k * 25 - 7, BASE - 186, 14, 88, True, 7, "#6c8099")
    s.rect(x - 50, BASE - 212, 100, 7, wt)
    s.rect(x - 27, BASE - 262, 54, 52, wt)
    s.rect(x + 9, BASE - 262, 18, 52, ws)
    s.circle(x, BASE - 238, 12, wd)
    s.circle(x, BASE - 238, 9.4, "#fffaf0")
    s.line(f"M{x} {BASE - 238} v-6 M{x} {BASE - 238} h5", "#3b4354", 1.6)
    for k in (-1, 1):
        for dx, b in ((44, 206), (25, 260)):
            s.poly([(x + k * dx - 4, BASE - b), (x + k * dx, BASE - b - 36), (x + k * dx + 4, BASE - b)], wt)
    s.poly([(x - 24, BASE - 262), (x, BASE - 312), (x + 24, BASE - 262)], wd)
    s.line(f"M{x} {BASE - 310} v-46", wd, 2.6)
    s.path(f"M{x} {BASE - 354} h32 v18 h-32 Z", "#c8362e")
    s.rect(x, BASE - 349.5, 32, 9, "#f2c23c")
    # The bear and the strawberry tree.
    x = 1310
    s.rect(x - 25, BASE - 19, 56, 19, "#b9ae9d")
    s.path(f"M{x - 15} {BASE - 19} C{x - 20} {BASE - 40} {x - 10} {BASE - 54} {x} {BASE - 60} C{x + 3} {BASE - 68} {x + 12} {BASE - 67} {x + 13} {BASE - 59} L{x + 7} {BASE - 53} C{x + 8} {BASE - 40} {x + 2} {BASE - 32} {x + 1} {BASE - 19} Z", "#50463f")
    s.line(f"M{x + 2} {BASE - 48} L{x + 15} {BASE - 50}", "#50463f", 4)
    tree(s, x + 19, BASE - 17, 32, "#5b8a5a")
    for dx, dy in ((10, 62), (24, 74), (30, 58), (17, 50)):
        s.circle(x + dx, BASE - dy, 2.6, "#d4483b")
    for x in (1024, 1036, 1290, 1650, 1672, 1694):
        poplar(s, x, BASE + 2, 62 + x % 17, "#4f7f58")
    for x, r in ((1720, 19), (1772, 20), (1826, 18), (1890, 20), (1950, 18)):
        tree(s, x, BASE, r)
    left_trees(s, 17, ("#6f9560", "#5f8a58", "#86a468"))
    quay(s, "#d3c2a6", "#f2e6cf", "#a99a80")

    def boats():
        for x, c in ((720, "#3f79a8"), (1240, "#c8475a"), (1650, "#e0a63c")):  # Retiro rowing boats
            y = BASE + 42
            s.line(f"M{x - 34} {y + 2} L{x + 8} {y - 14} M{x + 40} {y + 2} L{x - 2} {y - 14}", "#8a6a4c", 2)
            hull(s, x, y, 64, 11, c)

    floating(s, boats)


# ---------------------------------------------------------------- Coral Gables


def villa(s, x, w, h, wall, rnd):
    """A Mediterranean Revival house: barrel tiles, arches, awnings."""
    top = BASE - h
    s.rect(x, top, w, h, wall)
    s.rect(x + w * 0.88, top, w * 0.12, h, mix(wall, "#6a4452", 0.2))
    s.poly([(x - 9, top + 3), (x + 9, top - 20), (x + w - 9, top - 20), (x + w + 9, top + 3)], "#c4663f")
    s.rect(x - 9, top + 1, w + 18, 4, "#e4946a")
    for i in range(int(w / 9)):
        s.rect(x + 4 + i * 9, top - 17, 1.4, 18, "#a04f30")
    n = max(2, int(w / 30))
    for k in range(n):
        wx = x + w * (k + 0.5) / n
        arch(s, wx, BASE, 17, 32, "#8a5f4c")
        s.window(wx - 6, BASE - 26, 12, 26, rnd.random() < 0.6, 5, "#5c6f80")
        if h > 60:
            s.rect(wx - 8, top + 11, 16, 20, "#fff8ea")
            s.window(wx - 5.5, top + 13, 11, 16, rnd.random() < 0.5, 0, "#5c7c8c")
            s.rect(wx - 11, top + 31, 22, 2, "#4b4048")


def coral_gables(s):
    rnd = random.Random(44)
    sky(s, (1470, 96), (1872, 284))
    s.depth = 0.5
    for i in range(60):
        tree(s, i * 40, BASE - 6, rnd.uniform(22, 34), "#6a9f78")
    s.depth = 0.22
    for x, w, h in ((850, 92, 84), (1760, 96, 78), (1890, 110, 92), (2030, 96, 74), (2150, 112, 88), (2284, 90, 76)):
        villa(s, x, w, h, rnd.choice(("#f3d9b4", "#f0c6a4", "#f7e6c8")), rnd)
    s.depth = 0.0
    # Biltmore Hotel, with a tower after the Giralda of Seville.
    x, w1, sh, tile, tl = 1238, "#f0cfa0", "#c99a72", "#c0623d", "#e4946a"
    for dx, w, h in ((-206, 150, 112), (56, 150, 112), (-128, 104, 156), (24, 104, 156)):
        s.rect(x + dx, BASE - h, w, h, w1)
        s.rect(x + dx + w * 0.9, BASE - h, w * 0.1, h, sh)
        s.poly([(x + dx - 7, BASE - h + 3), (x + dx + 9, BASE - h - 22), (x + dx + w - 9, BASE - h - 22), (x + dx + w + 7, BASE - h + 3)], tile)
        s.rect(x + dx - 7, BASE - h + 1, w + 14, 4, tl)
        for r in range(int((h - 40) / 23)):
            for k in range(int(w / 17)):
                s.window(x + dx + 7 + k * 17, BASE - h + 13 + r * 23, 8, 13, rnd.random() < 0.45, 0, "#7f98a8")
        for k in range(int(w / 25)):
            arch(s, x + dx + 14 + k * 25, BASE, 16, 34, "#a5694c")
    s.rect(x - 34, BASE - 268, 68, 268, mix(w1, "#ffffff", 0.18))
    s.rect(x + 14, BASE - 268, 20, 268, sh)
    for r in range(8):
        for k in range(3):
            s.window(x - 25 + k * 19, BASE - 252 + r * 26, 9, 15, rnd.random() < 0.55, 0, "#7f98a8")
    s.rect(x - 39, BASE - 275, 78, 8, "#fff3dc")
    s.rect(x - 28, BASE - 318, 56, 44, mix(w1, "#ffffff", 0.25))
    s.rect(x + 12, BASE - 318, 16, 44, sh)
    for k in (-1, 0, 1):
        arch(s, x + k * 17, BASE - 278, 11, 32, "#8a5f4c")
    s.rect(x - 32, BASE - 324, 64, 7, "#fff3dc")
    s.rect(x - 18, BASE - 350, 36, 27, mix(w1, "#ffffff", 0.25))
    for k in (-1, 1):
        arch(s, x + k * 8, BASE - 325, 9, 20, "#8a5f4c")
    s.rect(x - 22, BASE - 355, 44, 6, "#fff3dc")
    dome(s, x, BASE - 354, 15, 24, tile)
    s.line(f"M{x} {BASE - 376} v-26", "#8a5f4c", 2.8)
    s.circle(x, BASE - 384, 3.4, "#e8b838")
    # Venetian Pool: loggia, lookout and striped mooring poles.
    x = 950
    s.rect(x - 60, BASE - 70, 128, 70, "#f3c9a0")
    for k in range(4):
        arch(s, x - 43 + k * 30, BASE, 21, 46, "#9c6a52")
    s.poly([(x - 68, BASE - 68), (x - 52, BASE - 90), (x + 60, BASE - 90), (x + 76, BASE - 68)], tile)
    s.rect(x - 68, BASE - 70, 144, 4, tl)
    s.rect(x - 76, BASE - 124, 38, 124, "#f7dcb8")
    s.rect(x - 48, BASE - 124, 10, 124, sh)
    arch(s, x - 57, BASE - 78, 16, 34, "#9c6a52")
    s.poly([(x - 83, BASE - 122), (x - 57, BASE - 150), (x - 31, BASE - 122)], tile)
    # City Hall: the curved colonnade and clock tower.
    x, lm, ls = 1612, "#efe2c6", "#b9a888"
    s.rect(x - 104, BASE - 92, 208, 92, lm)
    s.rect(x + 74, BASE - 92, 30, 92, ls)
    for k in (-86, -66, 66, 86):
        for y in (78, 40):
            s.window(x + k - 5, BASE - y, 10, 21, rnd.random() < 0.6, 0, "#6f8798")
    s.rect(x - 110, BASE - 99, 220, 8, "#fff6e2")
    s.path(f"M{x - 52} {BASE} V{BASE - 90} Q{x} {BASE - 104} {x + 52} {BASE - 90} V{BASE} Z", mix(lm, "#7c6d5a", 0.3))
    columns(s, x - 52, BASE, 104, 90, 8, "#fff6e2", "#cdbd9f")
    s.path(f"M{x - 58} {BASE - 90} Q{x} {BASE - 106} {x + 58} {BASE - 90} V{BASE - 101} Q{x} {BASE - 117} {x + 58 - 116} {BASE - 101} Z", "#fff6e2")
    s.poly([(x - 104, BASE - 98), (x - 88, BASE - 118), (x + 88, BASE - 118), (x + 104, BASE - 98)], tile)
    for i, (w, h) in enumerate(((44, 42), (34, 32), (24, 24))):
        y = BASE - 116 - (0, 42, 74)[i]
        s.rect(x - w / 2, y - h, w, h, lm)
        s.rect(x + w * 0.2, y - h, w * 0.3, h, ls)
        s.rect(x - w / 2 - 3, y - h - 3, w + 6, 4, "#fff6e2")
    s.circle(x, BASE - 139, 11, "#fffdf6")
    s.line(f"M{x} {BASE - 139} v-7 M{x} {BASE - 139} h5", "#4b4048", 1.6)
    arch(s, x, BASE - 160, 12, 25, "#6f8798")
    dome(s, x, BASE - 217, 11, 17, "#d8a43c")
    for x, h in ((856, 120), (1046, 138), (1076, 108), (1408, 142), (1440, 116), (1492, 98), (1728, 150), (1752, 112), (1826, 128), (1990, 120), (2140, 134), (2270, 116)):
        palm(s, x, BASE + 2, h, 0.06 if x % 4 else -0.05)
    for x, r in ((1018, 15), (1104, 14), (1376, 15), (1470, 17), (1522, 13), (1700, 14)):
        tree(s, x, BASE + 2, r, "#5b9a62")
        for k in range(4):
            s.circle(x + (k - 1.5) * r * 0.5, BASE - r * (1.0 + (k % 2) * 0.5), 2.6, "#dd4f86")  # bougainvillea
    left_trees(s, 23, ("#5b9a62", "#4c8f5a", "#74a968"))
    for x in (96, 250, 402, 560, 716):
        palm(s, x, BASE + 2, 72 + x % 13, 0.06)
    quay(s, "#e3cfae", "#fbeed3", "#bda784")

    def boats():
        for x, c in ((876, "#d1493f"), (1006, "#3f79a8")):
            for i in range(7):
                s.rect(x, BASE - 34 + i * 11, 6, 11, c if i % 2 else "#ffffff")
            s.circle(x + 3, BASE - 38, 5, "#e8b838")
        x, y = 1330, BASE + 45
        hull(s, x, y, 104, 13, "#ffffff", "#3f79a8")
        s.path(f"M{x - 30} {y - 13} L{x - 18} {y - 28} H{x + 24} L{x + 32} {y - 13} Z", "#eaf0f5")
        s.rect(x - 14, y - 25, 34, 7, "#4b6a86")

    floating(s, boats)


# ---------------------------------------------------------------- Fairfax


def brick_wall(s, x, y, w, h, c):
    s.rect(x, y, w, h, c)
    for r in range(int(h / 6)):
        s.rect(x, y + r * 6, w, 0.8, mix(c, "#f0d9c8", 0.25))
    s.rect(x + w * 0.88, y, w * 0.12, h, mix(c, "#33222f", 0.26))


def sash(s, x, y, lit, shutter=None):
    if shutter:
        s.rect(x - 11, y, 5, 20, shutter)
        s.rect(x + 6, y, 5, 20, shutter)
    s.rect(x - 6, y - 1, 12, 22, "#ffffff")
    s.window(x - 4.4, y + 0.6, 8.8, 18.6, lit, 0, "#56697f")
    s.rect(x - 4.4, y + 9, 8.8, 1.3, "#ffffff")


def colonial(s, x, w, c, rnd, floors=2):
    h = floors * 32 + 10
    brick_wall(s, x, BASE - h, w, h, c)
    s.poly([(x - 6, BASE - h), (x + 10, BASE - h - 30), (x + w - 10, BASE - h - 30), (x + w + 6, BASE - h)], "#59657a")
    s.rect(x - 6, BASE - h - 1, w + 12, 4, "#ffffff")
    s.rect(x + 8, BASE - h - 46, 12, 30, "#9c5140")
    s.rect(x + w - 20, BASE - h - 46, 12, 30, "#9c5140")
    n = max(3, int(w / 27)) | 1
    shutter = rnd.choice(("#2f4d45", "#2d3f5c", "#5a2f35"))
    for r in range(floors):
        for k in range(n):
            wx = x + w * (k + 0.5) / n
            y = BASE - h + 9 + r * 32
            if r == floors - 1 and k == n // 2:
                s.rect(wx - 9, BASE - 32, 18, 32, "#ffffff")
                s.rect(wx - 6, BASE - 27, 12, 27, shutter)
                s.poly([(wx - 12, BASE - 32), (wx, BASE - 41), (wx + 12, BASE - 32)], "#ffffff")
            else:
                sash(s, wx, y, rnd.random() < 0.55, shutter)


def fairfax(s):
    rnd = random.Random(52)
    fall = ("#d9772f", "#e3a13a", "#c4502f", "#cf8a34", "#a8523a", "#8f9c52")
    sky(s, (1390, 110), (1872, 286))
    hills(s, [(0, 520), (240, 492), (500, 512), (760, 462), (1020, 486), (1300, 436), (1580, 470), (1860, 428), (W, 456)], "#7f97c4", 0.46)
    hills(s, [(0, 556), (320, 540), (700, 548), (1100, 520), (1500, 532), (1900, 508), (W, 524)], "#8a9a78", 0.34)
    s.depth = 0.30
    for i in range(74):
        x = i * 32 + rnd.uniform(-8, 8)
        tree(s, x, BASE - 2, rnd.uniform(24, 36) if x > 840 else rnd.uniform(14, 20), rnd.choice(fall))
    s.depth = 0.10
    for x, w, c in ((1806, 104, "#b5614a"), (1930, 116, "#a8553f"), (2066, 100, "#bd6b52"), (2186, 120, "#b0593f")):
        colonial(s, x, w, c, rnd)
    s.depth = 0.0
    # Fairfax County Courthouse of 1800: arcade, gable and cupola.
    x, br = 1010, "#b0573f"
    brick_wall(s, x - 92, BASE - 122, 184, 122, br)
    s.poly([(x - 102, BASE - 120), (x, BASE - 178), (x + 102, BASE - 120)], "#ffffff")
    s.poly([(x - 84, BASE - 124), (x, BASE - 171), (x + 84, BASE - 124)], br)
    s.circle(x, BASE - 142, 11, "#ffffff")
    s.circle(x, BASE - 142, 8, "#56697f")
    for k in range(5):
        wx = x - 72 + k * 36
        arch(s, wx, BASE, 26, 50, "#ffffff")
        arch(s, wx, BASE, 20, 46, "#6b3a30")
        sash(s, wx, BASE - 98, rnd.random() < 0.7)
    s.rect(x - 94, BASE - 62, 188, 4, "#ffffff")
    s.rect(x - 22, BASE - 206, 44, 34, "#ffffff")
    s.rect(x + 8, BASE - 206, 14, 34, "#cbd3de")
    s.rect(x - 26, BASE - 211, 52, 6, "#ffffff")
    s.rect(x - 16, BASE - 244, 32, 34, "#ffffff")
    s.rect(x + 6, BASE - 244, 10, 34, "#cbd3de")
    for k in (-1, 1):
        arch(s, x + k * 7.6, BASE - 214, 9, 25, "#56697f")
    s.rect(x - 20, BASE - 249, 40, 6, "#ffffff")
    dome(s, x, BASE - 248, 17, 25, "#5c7488")
    s.line(f"M{x} {BASE - 272} v-30", "#e8b838", 2.6)
    s.path(f"M{x - 13} {BASE - 294} h22 l6 -4 v9 l-6 -4 h-22 Z", "#e8b838")
    # Flag.
    x = 1140
    s.line(f"M{x} {BASE} V{BASE - 196}", "#e6eaf0", 3)
    for i in range(7):
        s.rect(x + 2, BASE - 194 + i * 4.4, 52, 4.5, "#c23b3b" if i % 2 == 0 else "#ffffff")
    s.rect(x + 2, BASE - 194, 23, 17.6, "#2f4a86")
    # White church steeple.
    x = 1240
    s.rect(x - 46, BASE - 84, 92, 84, "#f7f5ef")
    s.poly([(x - 54, BASE - 82), (x, BASE - 126), (x + 54, BASE - 82)], "#59657a")
    s.rect(x - 19, BASE - 176, 38, 176, "#ffffff")
    s.rect(x + 7, BASE - 176, 12, 176, "#cfd6e0")
    s.rect(x - 23, BASE - 181, 46, 6, "#ffffff")
    s.rect(x - 13, BASE - 214, 26, 34, "#ffffff")
    s.rect(x + 5, BASE - 214, 8, 34, "#cfd6e0")
    arch(s, x, BASE - 184, 11, 24, "#56697f")
    s.poly([(x - 15, BASE - 213), (x, BASE - 336), (x + 15, BASE - 213)], "#6b7a8e")
    s.poly([(x + 4, BASE - 213), (x, BASE - 336), (x + 15, BASE - 213)], "#4e5c70")
    s.line(f"M{x} {BASE - 334} v-20 M{x - 6} {BASE - 347} h12", "#e8b838", 2.4)
    s.circle(x, BASE - 148, 10, "#56697f")
    arch(s, x, BASE, 20, 42, "#8a3f35")
    for k in (-34, 34):
        s.window(x + k - 6, BASE - 62, 12, 38, True, 6, "#7f93ad")
    # Old Town Hall: white portico with four columns.
    x = 1440
    s.rect(x - 88, BASE - 108, 176, 108, "#f4f1e8")
    s.rect(x + 66, BASE - 108, 22, 108, "#cbd0d8")
    for k in (-74, -58, 58, 74):
        for y in (92, 46):
            sash(s, x + k, BASE - y, rnd.random() < 0.6)
    s.rect(x - 50, BASE - 104, 100, 104, "#dfe3e8")
    s.rect(x - 10, BASE - 44, 20, 44, "#8a3f35")
    for k in (-32, 32):
        sash(s, x + k, BASE - 46, True)
        sash(s, x + k, BASE - 88, True)
    sash(s, x, BASE - 88, True)
    columns(s, x - 56, BASE, 112, 106, 4, "#ffffff", "#c3cad4")
    s.rect(x - 94, BASE - 114, 188, 8, "#ffffff")
    s.poly([(x - 66, BASE - 113), (x, BASE - 154), (x + 66, BASE - 113)], "#ffffff")
    s.poly([(x - 48, BASE - 117), (x, BASE - 147), (x + 48, BASE - 117)], "#dfe3e8")
    arch(s, x, BASE - 118, 17, 21, "#56697f")
    s.poly([(x - 94, BASE - 113), (x - 78, BASE - 132), (x - 38, BASE - 132), (x - 66, BASE - 113)], "#59657a")
    s.poly([(x + 94, BASE - 113), (x + 78, BASE - 132), (x + 38, BASE - 132), (x + 66, BASE - 113)], "#59657a")
    colonial(s, 1562, 104, "#a8553f", rnd)
    colonial(s, 1688, 108, "#bd6b52", rnd)
    for x, r in ((884, 34), (1118, 25), (1180, 21), (1316, 33), (1344, 24), (1546, 26), (1676, 24), (1806, 30), (1918, 26), (2058, 28), (2180, 25), (2316, 28)):
        tree(s, x, BASE + 2, r, rnd.choice(fall[:5]))
    left_trees(s, 29, fall)
    for _ in range(90):  # fallen leaves
        s.circle(rnd.uniform(0, W), rnd.uniform(BASE + 1, BASE + 18), rnd.uniform(1.4, 2.6), rnd.choice(fall))
    keep = s.out[-90:]
    del s.out[-90:]
    quay(s, "#a9694f", "#d39a7b", "#874f3c")
    s.out += keep


CITIES = {
    "copenhagen": copenhagen,
    "hongkong": hong_kong,
    "sydney": sydney,
    "bangkok": bangkok,
    "madrid": madrid,
    "coralgables": coral_gables,
    "fairfax": fairfax,
}
