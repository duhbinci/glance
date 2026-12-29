#!/usr/bin/env python3
"""Draw the Home page picture: Phewa Lake under Machhapuchhre, with the Tal Barahi island temple.

    python scripts/home_scene.py home.svg

Render the SVG at 1600x720, then run make_phases.py on the PNG (page "home") and make_blur.py.
The clock covers the left half above y = 300 and the cards cover y = 460 to 660, so everything
worth seeing sits at x > 760 between y = 110 and 450. The left holds only sky and faint hills.
"""

import math
import random
import sys

W, H, SHORE = 1600, 720, 432
rnd = random.Random(11)
out = []


def rgb(c):
    return [int(c[i : i + 2], 16) for i in (1, 3, 5)]


def mix(a, b, t):
    return "#" + "".join(f"{round(x + (y - x) * t):02x}" for x, y in zip(rgb(a), rgb(b)))


def add(s):
    out.append(s)


def pts(p):
    return "M" + " L".join(f"{x:.1f} {y:.1f}" for x, y in p)


def poly(p, fill, o=1.0):
    add(f'<path d="{pts(p)} Z" fill="{fill}" opacity="{o}"/>')


def path(d, fill, o=1.0):
    add(f'<path d="{d}" fill="{fill}" opacity="{o}"/>')


def line(p, c, w, o=1.0):
    add(f'<path d="{pts(p)}" fill="none" stroke="{c}" stroke-width="{w}" stroke-linecap="round" stroke-linejoin="round" opacity="{o}"/>')


def rect(x, y, w, h, c, r=0, o=1.0):
    add(f'<rect x="{x:.1f}" y="{y:.1f}" width="{w:.1f}" height="{h:.1f}" rx="{r}" fill="{c}" opacity="{o}"/>')


def rough(p, amount, depth=4):
    """Breaks straight edges into a natural rocky line."""
    for _ in range(depth):
        q = [p[0]]
        for (x0, y0), (x1, y1) in zip(p, p[1:]):
            d = math.hypot(x1 - x0, y1 - y0)
            k = amount * d * rnd.uniform(-1, 1)
            q += [((x0 + x1) / 2 - (y1 - y0) / (d + 1e-6) * k, (y0 + y1) / 2 + (x1 - x0) / (d + 1e-6) * k), (x1, y1)]
        p = q
    return p


def smooth(points):
    """A soft curve through the points, for hills."""
    d = f"M{points[0][0]} {points[0][1]}"
    for i in range(len(points) - 1):
        p0, p1, p2, p3 = points[max(0, i - 1)], points[i], points[i + 1], points[min(len(points) - 1, i + 2)]
        d += (f" C{p1[0] + (p2[0] - p0[0]) / 6:.1f} {p1[1] + (p2[1] - p0[1]) / 6:.1f} "
              f"{p2[0] - (p3[0] - p1[0]) / 6:.1f} {p2[1] - (p3[1] - p1[1]) / 6:.1f} {p2[0]} {p2[1]}")
    return d


def hill(points, grad):
    add(f'<path d="{smooth(points)} L{points[-1][0]} {SHORE + 6} L{points[0][0]} {SHORE + 6} Z" fill="url(#{grad})"/>')


def peak(top, left, right, base, lit, shade, dark, spurs, seed_rough=0.07):
    """A snow peak: lit left face, shaded right face, and spurs that catch the light."""
    (tx, ty) = top
    l, r = rough([top] + left, seed_rough), rough([top] + right, seed_rough)
    body = l + [(l[-1][0], base), (r[-1][0], base)] + r[::-1]
    poly(body, lit)
    crest = rough([top, (tx + 5, ty + 34), (tx - 5, ty + 74), (tx + 20, ty + 128), (tx + 6, ty + 190), (tx + 30, base)], 0.12)
    poly(crest + [(r[-1][0], base)] + r[::-1], shade)
    for sx, sy, w, h, lean, side in spurs:
        c = dark if side > 0 else shade
        a = rough([(sx, sy), (sx + lean * h * 0.5, sy + h * 0.5), (sx + lean * h, sy + h)], 0.13)
        b = rough([(sx, sy), (sx + lean * h * 0.4 + w * 0.7, sy + h * 0.42), (sx + lean * h + w, sy + h * 0.92)], 0.13)
        poly(a + b[::-1], c, 0.75)
        poly(rough([(sx, sy), (sx - w * 0.10, sy + h * 0.4), (sx + lean * h - w * 0.2, sy + h * 0.8)], 0.1) + a[::-1], "#ffffff", 0.55)


def blob_tree(x, y, h, base, shape="round"):
    """Foliage built from many small leaf clumps, dark below and light above on the left."""
    rect(x - h * 0.022, y - h * 0.5, h * 0.044, h * 0.5, "#5d4a3f")
    line([(x, y - h * 0.38), (x - h * 0.13, y - h * 0.56)], "#5d4a3f", h * 0.022)
    line([(x, y - h * 0.34), (x + h * 0.14, y - h * 0.54)], "#5d4a3f", h * 0.022)
    n = 74
    clumps = []
    for _ in range(n):
        a, d = rnd.uniform(0, 2 * math.pi), math.sqrt(rnd.random())
        if shape == "round":
            cx, cy = x + math.cos(a) * d * h * 0.29, y - h * 0.68 + math.sin(a) * d * h * 0.29
        elif shape == "pine":
            t = rnd.random()
            cx, cy = x + rnd.uniform(-1, 1) * h * 0.21 * (0.12 + t), y - h * (0.98 - 0.76 * t)
        else:  # layered, like the trees on the Sessions page
            k = rnd.choice((0, 1, 2))
            cx = x + (-0.13, 0.15, 0.0)[k] * h + math.cos(a) * d * h * (0.19, 0.18, 0.21)[k]
            cy = y - (0.58, 0.68, 0.86)[k] * h + math.sin(a) * d * h * 0.085
        clumps.append((cx, cy, rnd.uniform(0.045, 0.078) * h))
    clumps.sort(key=lambda c: -c[1])
    for cx, cy, r in clumps:
        add(f'<ellipse cx="{cx:.1f}" cy="{cy + r * 0.45:.1f}" rx="{r * 1.2:.1f}" ry="{r * 0.9:.1f}" fill="{mix(base, "#27423f", 0.38)}"/>')
    for cx, cy, r in clumps:
        light = max(0, min(1, 0.5 - (cx - x) / (h * 0.7) - (cy - (y - h * 0.68)) / (h * 0.8)))
        add(f'<ellipse cx="{cx:.1f}" cy="{cy:.1f}" rx="{r * 1.1:.1f}" ry="{r * 0.72:.1f}" '
            f'fill="{mix(mix(base, "#2f4d48", 0.22), mix(base, "#e2d59a", 0.42), light)}"/>')


def bush(x, y, w, h, base):
    for _ in range(int(w / 2.2)):
        t = rnd.uniform(-1, 1)
        r = rnd.uniform(4, 9)
        cy = y - rnd.random() * h * math.sqrt(max(0, 1 - t * t))
        light = max(0, min(1, (y - cy) / h * 0.7 - t * 0.2))
        add(f'<ellipse cx="{x + t * w / 2:.1f}" cy="{cy:.1f}" rx="{r * 1.25:.1f}" ry="{r * 0.85:.1f}" '
            f'fill="{mix(mix(base, "#2a4643", 0.35), mix(base, "#d9cf96", 0.30), light)}"/>')


def roof(cx, y, eave, top, rise, tone):
    """A sloping temple roof with rows of tiles, a shaded right side and a carved edge."""
    dark, lite = mix(tone, "#4a2424", 0.38), mix(tone, "#ffd9a8", 0.34)
    clip = f"r{len(out)}"
    d = (f"M{cx - eave} {y - 5} Q{cx - eave * 0.60} {y - rise * 0.34} {cx - top} {y - rise} H{cx + top} "
         f"Q{cx + eave * 0.60} {y - rise * 0.34} {cx + eave} {y - 5} L{cx + eave - 6} {y + 3} H{cx - eave + 6} Z")
    add(f'<clipPath id="{clip}"><path d="{d}"/></clipPath><g clip-path="url(#{clip})">')
    path(d, tone)
    poly([(cx + top * 0.4, y - rise), (cx + eave, y - rise), (cx + eave, y + 4), (cx + eave * 0.36, y + 4)], dark, 0.55)
    rows = max(4, int(rise / 6))
    for i in range(1, rows):
        yy = y - rise + rise * i / rows
        line([(cx - eave, yy), (cx + eave, yy)], dark, 1.1, 0.55)
        for k in range(int(eave / 4)):
            xx = cx - eave + k * 8 + (i % 2) * 4
            if rnd.random() < 0.35:
                rect(xx, yy, 7, rise / rows, lite, 0, 0.22)
            rect(xx, yy, 0.9, rise / rows, dark, 0, 0.35)
    add("</g>")
    line([(cx - eave, y - 4), (cx - eave + 7, y + 2), (cx + eave - 7, y + 2), (cx + eave, y - 4)], lite, 3)
    for i in range(int(eave / 5)):  # carved fringe
        xx = cx - eave + 9 + i * 10
        rect(xx, y + 3, 5, 4.5, mix(tone, "#ffce82", 0.5), 1, 0.9)
    line([(cx - top, y - rise), (cx + top, y - rise)], lite, 2.4)


def temple(cx, y):
    brick, wood, tile, gold = "#b9704f", "#5b3529", "#b25f42", "#e2ad45"
    # Stone platform and steps.
    for i, (w, h) in enumerate(((236, 13), (206, 12), (176, 12))):
        yy = y - sum((13, 12, 12)[: i + 1])
        rect(cx - w / 2, yy, w, h + 1, mix("#c9b8a0", "#8f8576", 0.14 * i))
        rect(cx + w * 0.22, yy, w * 0.28, h + 1, "#8c8174", 0, 0.45)
        rect(cx - w / 2, yy, w, 2.4, "#ece0c9")
        for k in range(int(w / 19)):
            rect(cx - w / 2 + k * 19 + (i % 2) * 8, yy + 3, 1, h - 3, "#8c8174", 0, 0.6)
    for i in range(5):
        rect(cx - 21 + i, y - (i + 1) * 7.4, 42 - 2 * i, 7.6, mix("#e5d8c0", "#a99c88", i / 9))
    base = y - 37

    def storey(b, w, h, bays):
        rect(cx - w / 2, b - h, w, h, brick)
        for r in range(int(h / 4.6)):
            line([(cx - w / 2, b - r * 4.6), (cx + w / 2, b - r * 4.6)], "#8f4f3a", 0.7, 0.5)
        rect(cx + w * 0.26, b - h, w * 0.24, h, "#6b3a30", 0, 0.42)
        for i in range(bays):
            bx = cx - w / 2 + w * (i + 0.5) / bays
            mid = i == bays // 2
            ww, hh = (21, h * 0.80) if mid else (15, h * 0.56)
            top = b - hh if mid else b - h * 0.80
            rect(bx - ww / 2 - 4, top - 3, ww + 8, 4, wood)
            rect(bx - ww / 2, top, ww, hh, wood, 1)
            rect(bx - ww / 2 + 3, top + 3, ww - 6, hh - 5, "#2f211f" if mid else "#d99b4e", 1)
            for k in range(1, 3):
                rect(bx - ww / 2 + 3 + k * (ww - 6) / 3 - 0.7, top + 3, 1.4, hh - 5, wood)
        rect(cx - w / 2 - 3, b - 4, w + 6, 5, "#d6b790")

    storey(base, 122, 52, 5)
    for sg in (-1, 1):
        for k in (0.30, 0.62, 1.0):
            line([(cx + sg * 61 * k, base - 38), (cx + sg * (61 * k + 21), base - 53)], wood, 3)
    roof(cx, base - 48, 104, 44, 40, tile)
    b2 = base - 86
    storey(b2, 70, 30, 3)
    for sg in (-1, 1):
        for k in (0.4, 1.0):
            line([(cx + sg * 35 * k, b2 - 20), (cx + sg * (35 * k + 17), b2 - 31)], wood, 2.6)
    roof(cx, b2 - 27, 68, 13, 38, mix(tile, gold, 0.18))
    y = b2 - 64
    path(f"M{cx - 11} {y} C{cx - 13} {y - 8} {cx - 5} {y - 13} {cx} {y - 15} C{cx + 5} {y - 13} {cx + 13} {y - 8} {cx + 11} {y} Z", gold)
    rect(cx - 3, y - 21, 6, 8, gold, 2)
    poly([(cx - 3.4, y - 19), (cx, y - 44), (cx + 3.4, y - 19)], gold)
    line([(cx - 5, y - 3), (cx - 2, y - 12)], "#fff0bd", 1.6)
    return y


def flags(a, b, sag, n):
    f = lambda t: (a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t + sag * 4 * t * (1 - t))
    line([f(i / 20) for i in range(21)], "#6f6a6c", 1)
    for i in range(n):
        (ax, ay), (bx, by) = f((i + 0.15) / n), f((i + 0.85) / n)
        d = rnd.uniform(9, 11)
        poly([(ax, ay), (bx, by), (bx + 1, by + d), (ax + 1, ay + d)], ("#5b86b8", "#f3eee2", "#c9604a", "#6f9d74", "#e3b457")[i % 5], 0.95)


def boat(x, y, w, hull, k=1):
    """A Phewa rowing boat with a painted hull and benches."""
    h = w * 0.13
    add(f'<ellipse cx="{x}" cy="{y + h * 0.75}" rx="{w * 0.52}" ry="{h * 0.42}" fill="#2f5a6b" opacity="0.40"/>')
    path(f"M{x - w * 0.52} {y - h * 0.72} Q{x} {y + h * 0.22} {x + w * 0.52} {y - h * 0.72} Q{x} {y - h * 0.15} {x - w * 0.52} {y - h * 0.72} Z", "#6a4a3b")
    path(f"M{x - w * 0.52} {y - h * 0.72} Q{x} {y + h * 0.28} {x + w * 0.52} {y - h * 0.72} C{x + w * 0.42} {y + h * 0.75} {x + w * 0.2} {y + h * 0.85} {x} {y + h * 0.85} "
         f"C{x - w * 0.2} {y + h * 0.85} {x - w * 0.42} {y + h * 0.75} {x - w * 0.52} {y - h * 0.72} Z", hull)
    path(f"M{x} {y + h * 0.05} Q{x + w * 0.28} {y - h * 0.1} {x + w * 0.52} {y - h * 0.72} C{x + w * 0.42} {y + h * 0.75} {x + w * 0.2} {y + h * 0.85} {x} {y + h * 0.85} Z", mix(hull, "#2b2f45", 0.28))
    add(f'<path d="M{x - w * 0.5} {y - h * 0.66} Q{x} {y + h * 0.34} {x + w * 0.5} {y - h * 0.66}" fill="none" stroke="#f6e7c4" stroke-width="{h * 0.16:.1f}" stroke-linecap="round"/>')
    for t in (-0.2, 0.06, 0.28):
        rect(x + w * t - w * 0.05, y - h * (0.22 + abs(t) * 0.5), w * 0.1, h * 0.17, "#d8b07c", 1)


def scene():
    # High thin cloud.
    for x, y, rx, ry, o in ((1180, 96, 420, 20, 0.30), (1500, 150, 300, 16, 0.32), (760, 208, 380, 18, 0.24), (240, 262, 330, 22, 0.20)):
        add(f'<ellipse cx="{x}" cy="{y}" rx="{rx}" ry="{ry}" fill="#ffffff" opacity="{o}" filter="url(#soft)"/>')
    # Annapurna ridge far behind, then Machhapuchhre in front.
    add('<g opacity="0.72">')
    peak((1492, 188), [(1452, 236), (1418, 258), (1372, 300), (1300, 340)], [(1530, 222), (1566, 214), (1640, 262)], 432, "#e3eaf6", "#b9c8e2", "#a4b6d6",
         ((1462, 232, 30, 90, -0.2, 1), (1540, 226, 34, 96, 0.3, 1), (1420, 262, 30, 80, -0.3, -1)))
    peak((872, 262), [(836, 296), (800, 306), (742, 348), (660, 384)], [(908, 296), (948, 304), (1010, 350)], 432, "#e6edf7", "#c0cde5", "#b0c0dc",
         ((846, 296, 26, 70, -0.3, 1), (916, 302, 28, 70, 0.3, 1)))
    add("</g>")
    peak((1112, 122), [(1086, 166), (1070, 176), (1034, 238), (1004, 262), (948, 326), (880, 366), (800, 408)],
         [(1128, 158), (1146, 150), (1172, 204), (1206, 240), (1250, 296), (1318, 338), (1400, 392)], 432, "#f5f8fd", "#b4c4e1", "#90a6cc",
         ((1072, 182, 34, 112, -0.42, 1), (1036, 244, 40, 104, -0.40, 1), (1092, 236, 30, 120, -0.12, 1), (1150, 172, 30, 118, 0.34, 1),
          (1186, 232, 36, 110, 0.38, 1), (1236, 288, 40, 90, 0.42, 1), (986, 288, 42, 86, -0.5, 1), (1140, 262, 28, 100, 0.10, -1)))
    add(f'<rect x="0" y="230" width="{W}" height="210" fill="url(#mist)"/>')
    # Hills, paler with distance.
    hill([(0, 372), (140, 352), (300, 372), (470, 358), (640, 378), (820, 362), (1000, 380), (1180, 356), (1380, 344), (W, 312)], "h1")
    hill([(0, 398), (180, 386), (380, 402), (600, 392), (800, 404), (980, 398), (1180, 392), (1360, 366), (1500, 344), (W, 330)], "h2")
    add(f'<rect x="0" y="350" width="{W}" height="86" fill="url(#mist2)"/>')
    # Wooded far shore on the right.
    for x in range(1170, 1640, 13):
        t = (x - 1170) / 430
        bush(x, SHORE + 3, 34, 12 + 34 * t + rnd.uniform(-4, 6), mix("#7fa39a", "#6d9580", t))
    for x in range(0, 1190, 17):
        bush(x, SHORE + 3, 26, 5 + rnd.uniform(0, 5), "#93b0b3")


def island():
    y = 452
    path(f"M1168 {y + 5} C1190 {y - 11} 1240 {y - 16} 1330 {y - 17} C1430 {y - 17} 1500 {y - 12} 1540 {y + 5} C1480 {y + 13} 1230 {y + 13} 1168 {y + 5} Z", "#9a8f7e")
    path(f"M1174 {y + 1} C1200 {y - 14} 1240 {y - 20} 1330 {y - 21} C1430 {y - 21} 1492 {y - 15} 1534 {y + 1} C1480 {y + 6} 1230 {y + 6} 1174 {y + 1} Z", "#8fa574")
    for x, h, c, s in ((1216, 124, "#6e9272", "layer"), (1494, 150, "#698d70", "layer"), (1254, 88, "#7a9c74", "round"), (1522, 92, "#7a9a72", "pine"), (1192, 74, "#6b8f74", "pine")):
        blob_tree(x, y - 9, h, c, s)
    top = temple(1366, y - 8)
    flags((1216, y - 98), (1366, top - 26), 9, 14)
    flags((1366, top - 26), (1494, y - 124), 9, 12)
    for x, w, h in ((1206, 60, 16), (1262, 46, 12), (1478, 56, 15), (1520, 40, 12)):
        bush(x, y - 2, w, h, "#76976f")
    for x in range(1186, 1534, 11):
        add(f'<ellipse cx="{x + rnd.uniform(-3, 3):.1f}" cy="{y + rnd.uniform(1, 6):.1f}" rx="{rnd.uniform(5, 9):.1f}" ry="{rnd.uniform(2.4, 4):.1f}" fill="{rnd.choice(("#b7ab98", "#a29684", "#c9bda8"))}"/>')


def main():
    scene()
    back = "".join(out)
    out.clear()
    island()
    front = "".join(out)
    out.clear()
    # Lake with a soft mirror of everything above it.
    add(f'<rect x="0" y="{SHORE}" width="{W}" height="{H - SHORE}" fill="url(#lake)"/>')
    add(f'<g clip-path="url(#water)" opacity="0.34" filter="url(#wave)"><g transform="translate(0 {2 * SHORE + 2}) scale(1 -1)">{back}</g></g>')
    add(f'<g clip-path="url(#water)" opacity="0.42" filter="url(#wave)"><g transform="translate(0 916) scale(1 -1)">{front}</g></g>')
    add(f'<rect x="0" y="{SHORE}" width="{W}" height="{H - SHORE}" fill="url(#lakefade)"/>')
    for _ in range(110):
        yy = SHORE + 6 + (rnd.random() ** 1.5) * 270
        w = rnd.uniform(24, 90) * (0.6 + (yy - SHORE) / 200)
        rect(rnd.uniform(-20, W), yy, w, rnd.uniform(1, 2.1), "#eef6fa", 1, rnd.uniform(0.10, 0.32))
    lake = "".join(out)
    out.clear()
    boat(930, 447, 104, "#4f86b0")
    boat(1066, 443, 86, "#c9654a")
    boat(812, 440, 72, "#e0ae4e")
    boats = "".join(out)
    stops = lambda *s: "".join(f'<stop offset="{o}" stop-color="{c}" stop-opacity="{a}"/>' for o, c, a in s)
    grad = lambda i, *s: f'<linearGradient id="{i}" x1="0" y1="0" x2="0" y2="1">{stops(*s)}</linearGradient>'
    defs = (
        grad("sky", (0, "#a3b9dd", 1), (0.32, "#b9cae6", 1), (0.62, "#dfe7f3", 1), (1, "#edf1f7", 1))
        + grad("mist", (0, "#e6ecf5", 0), (0.65, "#e6ecf5", 0.72), (1, "#e3eaf3", 0.9))
        + grad("mist2", (0, "#dfe8f0", 0), (1, "#dce7ee", 0.62))
        + grad("h1", (0, "#a9c0d6", 1), (1, "#cfdde8", 1)) + grad("h2", (0, "#88aabb", 1), (1, "#b4cdd5", 1))
        + grad("lake", (0, "#b5d0dc", 1), (0.35, "#83abba", 1), (1, "#4f7f93", 1))
        + grad("lakefade", (0, "#8fb4c2", 0), (0.55, "#6a97a8", 0.55), (1, "#4f7f93", 0.95))
        + '<filter id="soft" x="-20%" y="-200%" width="140%" height="500%"><feGaussianBlur stdDeviation="26 9"/></filter>'
        + '<filter id="wave" x="0" y="0" width="100%" height="100%"><feTurbulence type="fractalNoise" baseFrequency="0.006 0.16" numOctaves="2" seed="4"/>'
          '<feDisplacementMap in="SourceGraphic" scale="15" xChannelSelector="R" yChannelSelector="G"/><feGaussianBlur stdDeviation="1.6 0.7"/></filter>'
        + f'<clipPath id="water"><rect x="0" y="{SHORE}" width="{W}" height="{H - SHORE}"/></clipPath>'
    )
    svg = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {H}" width="{W}" height="{H}"><defs>{defs}</defs>'
           f'<rect width="{W}" height="{SHORE + 4}" fill="url(#sky)"/>{back}{lake}{front}{boats}</svg>')
    with open(sys.argv[1], "w", encoding="utf-8") as file:
        file.write(svg)


if __name__ == "__main__":
    main()
