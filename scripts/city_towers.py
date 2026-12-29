"""New York and Tokyo for city_scenes.py, with the same layout rules as city_landmarks.py."""

import random

from city_landmarks import arch, far_city, floating, hills, hull, left_trees, quay, sky, tower
from city_scenes import BASE, W, WATER, mix, tree


def chrysler(s, x, rnd):
    wall, steel = "#b9bcc6", "#dfe6ee"
    tower(s, x - 42, 84, 214, wall, rnd, 13, 10, 0.4)
    tower(s, x - 31, 62, 286, mix(wall, "#ffffff", 0.15), rnd, 13, 9, 0.4)
    y = BASE - 286
    # The crown: stacked arches of steel with triangular windows.
    for i in range(6):
        w, h = 31 - i * 4.6, 34 - i * 1.5
        top = y - i * 13
        s.path(f"M{x - w} {top} C{x - w} {top - h} {x - w * 0.4} {top - h * 1.25} {x} {top - h * 1.45} "
               f"C{x + w * 0.4} {top - h * 1.25} {x + w} {top - h} {x + w} {top} Z", steel if i % 2 == 0 else "#aeb9c8")
        for k in (-0.55, 0.0, 0.55):
            if w > 10:
                s.poly([(x + w * k - 2.6, top - h * 0.42), (x + w * k, top - h * 0.78), (x + w * k + 2.6, top - h * 0.42)], "#6b7f9e")
    s.poly([(x - 5, y - 96), (x, y - 176), (x + 5, y - 96)], steel)
    s.poly([(x + 1, y - 96), (x, y - 176), (x + 5, y - 96)], "#94a2b6")


def empire_state(s, x, rnd):
    wall = "#d3c8b8"
    for w, h in ((150, 74), (118, 128), (92, 296), (70, 330), (48, 348)):
        tower(s, x - w / 2, w, h, wall, rnd, 13, 9, 0.42, "#8fa3bd")
    for k in (-1, 0, 1):  # the pale piers that run the full height
        s.rect(x + k * 20 - 2, BASE - 326, 4, 252, "#efe7da")
    y = BASE - 348
    s.rect(x - 15, y - 16, 30, 17, "#c0c6d0")
    s.rect(x - 10, y - 46, 20, 32, "#d9dfe8")
    s.rect(x + 3, y - 46, 7, 32, "#9aa7ba")
    s.path(f"M{x - 10} {y - 45} Q{x} {y - 66} {x + 10} {y - 45} Z", "#c0c6d0")
    s.line(f"M{x} {y - 58} V{y - 122}", "#aab5c5", 3)


def one_world_trade(s, x):
    y = BASE - 356
    s.rect(x - 38, BASE - 34, 76, 34, "#9fb6cf")
    s.poly([(x - 38, BASE - 34), (x + 38, BASE - 34), (x + 24, y), (x - 24, y)], "#8fb2d4")
    s.poly([(x - 38, BASE - 34), (x + 6, BASE - 34), (x - 24, y)], "#b9d3ea")
    s.poly([(x + 38, BASE - 34), (x + 6, BASE - 34), (x + 24, y)], "#6f93ba")
    s.rect(x - 24, y - 5, 48, 6, "#dbe6f0")
    s.line(f"M{x} {y - 4} V{y - 104}", "#c3cedb", 3.4)


def liberty(s, x, y):
    """The statue on its star fort, standing in the harbour."""
    green, dark = "#7fb8a4", "#5b9484"
    s.path(f"M{x - 92} {y + 6} Q{x} {y - 14} {x + 92} {y + 6} Z", "#7d9a68")
    s.poly([(x - 56, y), (x - 44, y - 17), (x + 44, y - 17), (x + 56, y)], "#c9bca6")
    s.poly([(x - 26, y - 17), (x - 18, y - 78), (x + 18, y - 78), (x + 26, y - 17)], "#dccfb8")
    s.poly([(x + 6, y - 17), (x + 5, y - 78), (x + 18, y - 78), (x + 26, y - 17)], "#b5a78f")
    s.rect(x - 21, y - 83, 42, 6, "#efe4d0")
    b = y - 83
    s.path(f"M{x - 16} {b} C{x - 15} {b - 30} {x - 13} {b - 52} {x - 9} {b - 66} H{x + 9} C{x + 13} {b - 46} {x + 15} {b - 24} {x + 16} {b} Z", green)
    for k in (-8, -1, 6):
        s.line(f"M{x + k} {b - 4} Q{x + k * 0.6} {b - 34} {x + k * 0.5} {b - 58}", dark, 1.8)
    s.line(f"M{x - 7} {b - 62} L{x - 17} {b - 98}", green, 6.5)  # raised arm
    s.poly([(x - 22, b - 100), (x - 12, b - 100), (x - 15, b - 107), (x - 19, b - 107)], "#e8b838")
    s.path(f"M{x - 21} {b - 107} Q{x - 23} {b - 115} {x - 16} {b - 122} Q{x - 12} {b - 113} {x - 14} {b - 107} Z", "#ffc83d", raw=True)
    s.line(f"M{x + 8} {b - 60} L{x + 14} {b - 44}", green, 6)
    s.poly([(x + 9, b - 54), (x + 18, b - 57), (x + 20, b - 36), (x + 11, b - 34)], dark)  # tablet
    s.circle(x, b - 73, 6.4, green)
    for k in range(-3, 4):
        s.line(f"M{x + k * 1.6} {b - 78} L{x + k * 4.4} {b - 90 + abs(k) * 1.8}", green, 1.7)


def suspension_bridge(s, x0, x1, tower_x, deck, top, stone):
    a, b = tower_x
    s.rect(x0, deck, x1 - x0, 6, mix(stone, "#26344f", 0.25))
    for x in tower_x:
        s.rect(x - 19, top, 38, WATER - top + 8, stone)
        s.rect(x + 8, top, 11, WATER - top + 8, mix(stone, "#26344f", 0.22))
        s.rect(x - 23, top - 5, 46, 7, mix(stone, "#ffffff", 0.3))
        for k in (-8, 8):
            arch(s, x + k, deck, 11, deck - top - 14, "#7d93b3")
    wire = "#e6ebf2"
    low = deck - 8
    s.line(f"M{a} {top} Q{(a + b) / 2} {2 * low - top} {b} {top}", wire, 2.6)
    s.line(f"M{a} {top} Q{a - 60} {deck - 30} {x0} {deck}", wire, 2.6)
    s.line(f"M{b} {top} Q{b + 60} {deck - 30} {x1} {deck}", wire, 2.6)
    n = 26
    for i in range(1, n):
        t = i / n
        y = (1 - t) ** 2 * top + 2 * t * (1 - t) * (2 * low - top) + t * t * top
        s.line(f"M{a + (b - a) * t:.1f} {y:.1f} V{deck}", wire, 0.9, o=0.8)


def new_york(s):
    rnd = random.Random(77)
    sky(s, (1130, 66), (1836, 262))
    far_city(s, rnd, "#8fa3c4", 0.62, 36, 70, -10, 850)
    far_city(s, rnd, "#8fa3c4", 0.56, 110, 226)
    s.depth = 0.26
    x = 856
    while x < 1800:
        w = rnd.uniform(44, 72)
        tower(s, x, w, rnd.uniform(86, 190), rnd.choice(("#b98a72", "#a9b4c6", "#c7b59c", "#94a5bd", "#b07a64")), rnd)
        x += w + rnd.uniform(1, 7)
    s.depth = 0.0
    one_world_trade(s, 946)
    for x, w, h, c in ((1010, 60, 168, "#a5674f"), (1078, 54, 216, "#93a7c1"), (1140, 66, 142, "#c5ab8b"), (1400, 58, 176, "#a5674f"),
                       (1464, 48, 236, "#8ea6c4"), (1660, 56, 166, "#c5ab8b"), (1722, 62, 128, "#a5674f")):
        tower(s, x, w, h, c, rnd)
        if c == "#a5674f":  # rooftop water tank
            t = BASE - h
            s.rect(x + 12, t - 10, 2, 10, "#5d4a3f")
            s.rect(x + 26, t - 10, 2, 10, "#5d4a3f")
            s.rect(x + 9, t - 25, 22, 16, "#8a6a50")
            s.poly([(x + 7, t - 25), (x + 20, t - 35), (x + 33, t - 25)], "#6b5140")
    empire_state(s, 1300, rnd)
    chrysler(s, 1580, rnd)
    s.depth = 0.10
    suspension_bridge(s, 1770, W + 20, (1906, 2210), 578, 476, "#b99676")
    s.depth = 0.0
    for x in range(860, 1790, 34):
        tree(s, x + rnd.uniform(-6, 6), BASE + 2, rnd.uniform(12, 17), rnd.choice(("#5f8f62", "#6d9f69", "#548458")))
    left_trees(s, 12, ("#5f8f62", "#6d9f69", "#548458"))
    quay(s, "#a7a9ae", "#d6d9de", "#85888f")
    floating(s, lambda: liberty(s, 1106, 650))
    # The orange Staten Island ferry.
    def ferry():
        x, y = 1452, 650
        hull(s, x, y, 128, 14, "#e2792f", "#f5a35f")
        s.rect(x - 52, y - 30, 104, 17, "#ef8a3c")
        s.rect(x - 38, y - 42, 76, 13, "#ef8a3c")
        for k in range(9):
            s.window(x - 47 + k * 11, y - 26, 7, 7, True)
        s.rect(x - 5, y - 54, 10, 13, "#3f4a60")
    floating(s, ferry)


def fuji(s):
    s.depth = 0.30
    s.path(f"M700 {BASE} C900 548 1010 470 1092 372 Q1106 358 1118 364 Q1134 372 1150 364 Q1164 358 1178 374 C1262 470 1390 548 1600 {BASE} Z", "#7089b8")
    s.path("M1092 372 Q1106 358 1118 364 Q1134 372 1150 364 Q1164 358 1178 374 C1200 402 1222 426 1246 450 "
           "L1224 440 L1210 466 L1188 436 L1168 474 L1146 440 L1124 478 L1102 438 L1078 468 L1062 440 L1026 452 C1052 424 1072 400 1092 372 Z", "#ffffff")
    s.path("M1150 364 Q1164 358 1178 374 C1200 402 1222 426 1246 450 L1224 440 L1210 466 L1188 436 L1174 458 Q1168 404 1150 364 Z", "#d3deef")
    s.depth = 0.0


def tokyo_tower(s, x):
    red, white = "#e2503a", "#ffffff"
    top = BASE - 372

    def half(y):  # half width at height y above ground
        t = y / 372
        return 58 * (1 - t) ** 2.1 + 4

    bands = ((0, 96, red), (96, 128, white), (128, 196, red), (196, 226, white), (226, 270, red), (270, 296, white), (296, 336, red), (336, 372, white))
    for lo, hi, c in bands:
        a, b = half(lo), half(hi)
        for sg in (-1, 1):
            t = 5.5 if lo < 200 else 3
            s.line(f"M{x + sg * a:.1f} {BASE - lo} L{x + sg * b:.1f} {BASE - hi}", c, t)
        if hi <= 296:
            n = max(1, round((hi - lo) / 30))
            for i in range(n):
                l, h = lo + (hi - lo) * i / n, lo + (hi - lo) * (i + 1) / n
                p, q = half(l), half(h)
                s.line(f"M{x - p:.1f} {BASE - l:.1f} L{x + q:.1f} {BASE - h:.1f} M{x + p:.1f} {BASE - l:.1f} L{x - q:.1f} {BASE - h:.1f}", c, 1.9)
                s.line(f"M{x - q:.1f} {BASE - h:.1f} H{x + q:.1f}", c, 2.4)
        else:
            s.rect(x - b, BASE - hi, 2 * b, hi - lo, c)
    s.path(f"M{x - 50} {BASE} Q{x} {BASE - 74} {x + 50} {BASE}", mix(red, "#7a2a22", 0.25), extra='fill-opacity="0.0"')
    s.line(f"M{x - 52} {BASE - 4} Q{x} {BASE - 84} {x + 52} {BASE - 4}", red, 4)
    for y, w, h in ((138, 31, 17), (246, 14, 10)):  # decks
        s.rect(x - w, BASE - y - h, 2 * w, h, "#f3f6fa")
        for k in range(int(w / 5)):
            s.window(x - w + 4 + k * 10, BASE - y - h + 4, 7, h - 8, True)
    s.line(f"M{x} {top} V{top - 34}", red, 2.6)


def skytree(s, x):
    s.poly([(x - 30, BASE), (x - 13, BASE - 300), (x + 13, BASE - 300), (x + 30, BASE)], "#d9e4f0")
    s.poly([(x + 6, BASE), (x + 4, BASE - 300), (x + 13, BASE - 300), (x + 30, BASE)], "#aebfd6")
    for i in range(12):
        l, h = i * 25, (i + 1) * 25
        a, b = 30 - 17 * l / 300, 30 - 17 * h / 300
        s.line(f"M{x - a:.1f} {BASE - l} L{x + b:.1f} {BASE - h} M{x + a:.1f} {BASE - l} L{x - b:.1f} {BASE - h}", "#ffffff", 1.5)
    for y, w, h in ((268, 25, 26), (330, 17, 18)):
        s.poly([(x - w * 0.72, BASE - y), (x + w * 0.72, BASE - y), (x + w, BASE - y - h), (x - w, BASE - y - h)], "#eef3f9")
        s.rect(x - w, BASE - y - h, 2 * w, 5, "#8fa6c4")
        for k in range(int(w / 5)):
            s.window(x - w * 0.7 + k * 7.4, BASE - y - h + 8, 4.6, 5, True)
    s.rect(x - 8, BASE - 332, 16, 34, "#d9e4f0")
    s.rect(x - 5, BASE - 396, 10, 50, "#c4d2e4")
    s.line(f"M{x} {BASE - 394} V{BASE - 446}", "#c4d2e4", 4)


def sensoji(s, x):
    """The five-storey pagoda and the Kaminarimon gate with its red lantern."""
    red, tile, gold = "#c8402f", "#4f6072", "#e8b838"
    y = BASE
    s.rect(x - 56, y - 14, 112, 14, "#d9d3c6")
    y -= 14
    for i in range(5):
        w = 40 - i * 4.4
        s.rect(x - w, y - 27, 2 * w, 27, red)
        s.rect(x - w, y - 27, 2 * w, 4, "#f1e3cd")
        for k in (-0.62, 0, 0.62):
            s.window(x + w * k - 5, y - 20, 10, 16, k == 0, 1, "#f1e3cd")
        r = w + 25
        t = y - 27
        s.path(f"M{x - r} {t - 3} Q{x - w * 0.9} {t - 4} {x - w * 0.55} {t - 19} H{x + w * 0.55} Q{x + w * 0.9} {t - 4} {x + r} {t - 3} L{x + r - 5} {t + 3} H{x - r + 5} Z", tile)
        s.line(f"M{x - r + 5} {t + 3} H{x + r - 5}", gold, 1.6)
        y = t - 18
    s.line(f"M{x} {y} V{y - 62}", gold, 3)
    for k in range(6):
        s.line(f"M{x - 7 + k * 0.6} {y - 10 - k * 7} H{x + 7 - k * 0.6}", gold, 2)


def kaminarimon(s, x):
    red, tile = "#cf4632", "#4f6072"
    for k in (-62, -26, 26, 62):
        s.rect(x + k - 5, BASE - 74, 10, 74, red)
        s.rect(x + k - 6, BASE - 6, 12, 6, "#8c8f98")
    s.rect(x - 72, BASE - 80, 144, 12, red)
    for k in (-44, 44):
        s.rect(x + k - 13, BASE - 66, 26, 58, "#8f3a30")
    s.path(f"M{x - 98} {BASE - 82} Q{x - 66} {BASE - 86} {x - 48} {BASE - 122} H{x + 48} Q{x + 66} {BASE - 86} {x + 98} {BASE - 82} L{x + 90} {BASE - 76} H{x - 90} Z", tile)
    s.line(f"M{x - 50} {BASE - 122} H{x + 50}", "#8595a8", 5)
    s.rect(x - 17, BASE - 66, 34, 42, "#e2402c", 12)
    s.rect(x - 17, BASE - 56, 34, 2.4, "#2f2a33")
    s.rect(x - 17, BASE - 36, 34, 2.4, "#2f2a33")
    s.rect(x - 2, BASE - 52, 4, 14, "#2f2a33")


def cherry(s, x, r, rnd):
    s.line(f"M{x} {BASE + 2} Q{x - r * 0.1} {BASE - r * 0.6} {x + r * 0.08} {BASE - r * 1.2}", "#6b4c46", r * 0.16)
    for _ in range(22):
        c = rnd.choice(("#f6b9cb", "#fbd3de", "#ee9fb8", "#fde4ea"))
        s.circle(x + rnd.uniform(-0.85, 0.85) * r, BASE - r * 1.45 + rnd.uniform(-0.5, 0.5) * r, rnd.uniform(0.18, 0.34) * r, c)


def tokyo(s):
    rnd = random.Random(35)
    sky(s, (1420, 92), (1838, 270))
    fuji(s)
    hills(s, [(0, 566), (300, 548), (640, 562), (980, 552), (1400, 566), (W, 552)], "#86a0b8", 0.42)
    far_city(s, rnd, "#93a7c6", 0.56, 34, 92, 1190)
    far_city(s, rnd, "#93a7c6", 0.60, 22, 48, -10, 1190)
    s.depth = 0.18
    x = 1366
    while x < W + 20:
        w = rnd.uniform(44, 74)
        if not 1800 < x < 1846:
            tower(s, x, w, rnd.uniform(66, 168), rnd.choice(("#c4ccd8", "#a7b6cb", "#d6cfc4", "#8fa4c0", "#bcaea4")), rnd)
        x += w + rnd.uniform(2, 8)
    s.depth = 0.0
    sensoji(s, 928)
    kaminarimon(s, 1112)
    tokyo_tower(s, 1420)
    skytree(s, 1760)
    for x, w, h, c in ((1530, 62, 150, "#b9c5d6"), (1604, 54, 204, "#8fa8c6"), (1840, 66, 128, "#d3c8bc")):
        tower(s, x, w, h, c, rnd)
    # Neon signs.
    for x, y, h, c in ((1523, 132, 52, "#e2503a"), (1597, 168, 60, "#2f9fb8"), (1908, 108, 48, "#e8a838")):
        s.rect(x, BASE - y, 11, h, c, 2, raw=s.night)
        for k in range(int(h / 11)):
            s.rect(x + 3, BASE - y + 5 + k * 11, 5, 5, "#ffffff", 1, raw=s.night)
    for x, r in ((852, 25), (1012, 28), (1036, 21), (1214, 27), (1252, 22), (1306, 26), (1350, 21), (1492, 24), (1680, 25), (1716, 20)):
        cherry(s, x, r, rnd)
    for i in range(24):
        cherry(s, 14 + i * 35 + rnd.uniform(-7, 7), rnd.uniform(14, 20), rnd)
    quay(s, "#a9b0b8", "#dce2e8", "#868d97")
    def yakatabune():  # lantern-lit river boat
        x, y = 1210, 650
        hull(s, x, y, 132, 12, "#7a4a38", "#c98a5a")
        s.rect(x - 50, y - 28, 100, 16, "#f1e3cd")
        for k in range(8):
            s.window(x - 46 + k * 12, y - 25, 9, 10, True)
        s.path(f"M{x - 60} {y - 27} Q{x} {y - 42} {x + 60} {y - 27} Z", "#4f6072")
        for k in range(9):
            s.circle(x - 48 + k * 12, y - 10, 2.6, "#ff6b4a", raw=True)
    floating(s, yakatabune)


CITIES = {"newyork": new_york, "tokyo": tokyo}
