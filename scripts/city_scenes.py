#!/usr/bin/env python3
"""Draw the World page's city skylines as flat vector art.

    python scripts/city_scenes.py android/ui [city ...]

Kathmandu and Paris are drawn here, New York and Tokyo in city_towers.py, the others in
city_landmarks.py.

Writes scene-<city>-{day,dawn,dusk,night}.svgz. Each is a 2333 x 672 strip that sits along the
bottom of the page. The page keeps its text on the left, so landmarks start at x = 850 and the
left holds only low houses, trees and water; the two buttons cover x > 1850 near the ground.
Colours are written once, for daylight, and shifted for the other phases. The sky is painted by
the page itself.
"""

import gzip
import math
import random
import sys
from pathlib import Path

W, H = 2333, 672
BASE = 606  # street level
WATER = 626

HAZE = {"day": "#c3d9ef", "dawn": "#f0cbd9", "dusk": "#f7d29a", "night": "#1a2950"}


def rgb(c):
    return [int(c[i : i + 2], 16) for i in (1, 3, 5)]


def mix(a, b, t):
    return "#" + "".join(f"{round(x + (y - x) * t):02x}" for x, y in zip(rgb(a), rgb(b)))


class Scene:
    def __init__(self, phase):
        self.phase, self.out, self.depth = phase, [], 0.0
        self.over = []  # drawn in front of the water
        self.night = phase == "night"

    def tone(self, c, raw=False):
        if raw:
            return c
        if self.night:
            light = sum(rgb(c)) / 765
            c = mix(mix(c, "#0c1534", 0.62), mix("#16224a", "#8fa4e0", light), 0.55)
        elif self.phase == "dusk":
            c = mix(mix(c, "#5b2f45", 0.22), "#f08a4b", 0.17)
        elif self.phase == "dawn":
            c = mix(mix(c, "#5d4a8c", 0.20), "#f3a6b8", 0.17)
        return mix(c, HAZE[self.phase], self.depth)

    def path(self, d, c, raw=False, extra=""):
        self.out.append(f'<path d="{d}" fill="{self.tone(c, raw)}" {extra}/>')

    def poly(self, pts, c, **k):
        self.path("M" + " L".join(f"{x:.1f} {y:.1f}" for x, y in pts) + " Z", c, **k)

    def rect(self, x, y, w, h, c, r=0, raw=False, o=1):
        self.out.append(
            f'<rect x="{x:.1f}" y="{y:.1f}" width="{w:.1f}" height="{h:.1f}" rx="{r}" '
            f'fill="{self.tone(c, raw)}" opacity="{o}"/>'
        )

    def circle(self, x, y, r, c, raw=False, o=1):
        self.out.append(f'<circle cx="{x:.1f}" cy="{y:.1f}" r="{r:.1f}" fill="{self.tone(c, raw)}" opacity="{o}"/>')

    def line(self, d, c, w, raw=False, o=1):
        self.out.append(
            f'<path d="{d}" fill="none" stroke="{self.tone(c, raw)}" stroke-width="{w}" '
            f'stroke-linecap="round" stroke-linejoin="round" opacity="{o}"/>'
        )

    def window(self, x, y, w, h, lit, r=0, dark="#6b7f9e"):
        """A window that glows at night and dusk when `lit`."""
        if lit and self.phase in ("night", "dusk"):
            self.rect(x, y, w, h, "#ffcf6b", r, raw=True)
        else:
            self.rect(x, y, w, h, dark, r)


# ---------------------------------------------------------------- shared pieces


def cloud(s, x, y, k):
    white = {"day": "#ffffff", "dawn": "#fff0f2", "dusk": "#ffe9c9", "night": "#3d5293"}[s.phase]
    shade = mix(white, HAZE[s.phase], 0.55) if not s.night else "#2b3d78"
    for dx, dy, c in ((14, 7, shade), (0, 0, white)):
        a = f"translate({x + dx * k:.1f} {y + dy * k:.1f}) scale({k})"
        s.path(
            "M0 60 C-22 60 -24 30 2 28 C4 4 40 -6 54 14 C70 -14 116 -6 118 24 C144 18 156 60 130 60 Z",
            c, raw=True, extra=f'transform="{a}"',
        )


def sun(s, x, y):
    c = {"day": "#ffc83d", "dawn": "#ffd9a0", "dusk": "#ff9d4d", "night": "#e9eeff"}[s.phase]
    s.circle(x, y, 78, c, raw=True, o=0.14)
    s.circle(x, y, 58, c, raw=True, o=0.18)
    s.circle(x, y, 38, c, raw=True)
    if s.night:
        for dx, dy, r in ((-12, -10, 8), (10, 6, 10), (-6, 16, 5)):
            s.circle(x + dx, y + dy, r, "#c5d0f2", raw=True)


def tree(s, x, y, r, c="#5f8f62"):
    s.rect(x - r * 0.09, y - r * 1.2, r * 0.18, r * 1.2, "#6d5140")
    s.circle(x, y - r * 1.55, r * 0.72, c)
    s.circle(x - r * 0.48, y - r * 1.2, r * 0.55, mix(c, "#2d4a3a", 0.18))
    s.circle(x + r * 0.48, y - r * 1.25, r * 0.55, c)
    s.circle(x + r * 0.12, y - r * 1.8, r * 0.36, mix(c, "#ffffff", 0.16))


def poplar(s, x, y, h, c="#557f5c"):
    s.path(f"M{x} {y - h} C{x + h * 0.2} {y - h * 0.6} {x + h * 0.17} {y - 4} {x} {y - 4} "
           f"C{x - h * 0.17} {y - 4} {x - h * 0.2} {y - h * 0.6} {x} {y - h} Z", c)


def finish(s, city):
    """Wraps the drawing with its reflection in the water."""
    art = "".join(s.out)
    water = {"day": ("#8fbce4", "#5d93c8"), "dawn": ("#e0b3cf", "#a98cc4"),
             "dusk": ("#eeb079", "#a9637a"), "night": ("#263a78", "#142250")}[s.phase]
    shine = {"day": "#ffffff", "dawn": "#fff1f4", "dusk": "#ffe2a8", "night": "#8fa4e8"}[s.phase]
    rnd = random.Random(7)
    ripples = "".join(
        f'<rect x="{rnd.uniform(0, W):.0f}" y="{rnd.uniform(WATER + 6, H - 6):.0f}" '
        f'width="{rnd.uniform(30, 130):.0f}" height="2" rx="1" fill="{shine}" opacity="{rnd.uniform(0.12, 0.4):.2f}"/>'
        for _ in range(70)
    )
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" '
        f'viewBox="0 0 {W} {H}" width="{W}" height="{H}"><defs>'
        f'<linearGradient id="w" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="{water[0]}"/>'
        f'<stop offset="1" stop-color="{water[1]}"/></linearGradient>'
        f'<clipPath id="c"><rect x="0" y="{WATER}" width="{W}" height="{H - WATER}"/></clipPath></defs>'
        f"{art}"
        f'<rect x="0" y="{WATER}" width="{W}" height="{H - WATER}" fill="url(#w)"/>'
        f'<g clip-path="url(#c)" opacity="0.30"><g transform="translate(0 {2 * WATER}) scale(1 -1)">{art}</g></g>'
        f"{ripples}{''.join(s.over)}</svg>"
    )


# ---------------------------------------------------------------- Paris


def haussmann(s, x, w, floors, rnd, wall="#efe4d0", roof="#6f7f97"):
    """A Paris apartment house: stone front, balconies and a zinc mansard roof."""
    fh = 25
    top = BASE - 24 - floors * fh
    s.rect(x, top, w, BASE - top, wall)
    s.rect(x + w - w * 0.09, top, w * 0.09, BASE - top, mix(wall, "#8d7f78", 0.28))
    s.path(f"M{x - 2} {top} C{x + 1} {top - 20} {x + 5} {top - 30} {x + 11} {top - 32} L{x + w - 11} {top - 32} "
           f"C{x + w - 5} {top - 30} {x + w - 1} {top - 20} {x + w + 2} {top} Z", roof)
    s.rect(x + 9, top - 34, w - 18, 3, mix(roof, "#ffffff", 0.25))
    s.rect(x - 3, top - 2, w + 6, 5, mix(wall, "#ffffff", 0.45))
    for cx in (x + w * 0.2, x + w * 0.74):
        s.rect(cx, top - 47, 13, 15, "#c98f6d")
        for k in range(3):
            s.rect(cx + 1 + k * 4, top - 52, 2.6, 6, "#a9694c")
    n = max(2, int(w // 23))
    gap = w / n
    for i in range(n):
        cx = x + gap * (i + 0.5)
        s.rect(cx - 6, top - 23, 12, 19, mix(wall, "#ffffff", 0.3), 5)
        s.window(cx - 4, top - 20, 8, 15, rnd.random() < 0.45, 3)
        for f in range(floors):
            s.window(cx - 4.5, top + 9 + f * fh, 9, 15, rnd.random() < 0.42, 1)
    for f in range(floors):
        if f in (0, floors - 2):
            s.rect(x + 3, top + 22 + f * fh, w - 6, 2.4, "#4d596c")
    # Shops with awnings.
    s.rect(x, BASE - 22, w, 22, "#5b6780")
    for i in range(n):
        s.window(x + gap * i + 4, BASE - 15, gap - 8, 15, rnd.random() < 0.8, 0, "#9fb4cc")
        s.rect(x + gap * i + 2, BASE - 20, gap - 4, 6, ["#b8463f", "#2f6a63", "#c98a3a"][int(x + i) % 3])


def eiffel(s, cx):
    iron, light, dark = "#a0714c", "#cf9f70", "#77503a"
    y0, y1, y2, y3 = BASE, 512, 418, 206

    def half(y):  # half width of the tower at height y
        t = (BASE - y) / (BASE - y3)
        return 4.5 + 91 * math.exp(-3.05 * t) * (1 - t * 0.35)

    ys = [BASE - (BASE - y3) * i / 60 for i in range(61)]
    left = [(cx - half(y), y) for y in ys]
    right = [(cx + half(y), y) for y in reversed(ys)]
    # Openings: between the feet, between the first two floors, and the slit above.
    leg = lambda y: half(y) * (0.50 if y > y1 else 0.48)
    foot = leg(y0)
    arch = (f"M{cx - foot} {y0} C{cx - foot} {y1 + 18} {cx - foot * 0.55} {y1 + 14} {cx} {y1 + 14} "
            f"C{cx + foot * 0.55} {y1 + 14} {cx + foot} {y1 + 18} {cx + foot} {y0} Z")
    mid = f"M{cx - leg(y1) * 0.96} {y1 - 8} L{cx - leg(y2) * 0.8} {y2 + 9} L{cx + leg(y2) * 0.8} {y2 + 9} L{cx + leg(y1) * 0.96} {y1 - 8} Z"
    slit = f"M{cx - leg(y2) * 0.72} {y2 - 7} L{cx - 1} {y2 - 105} L{cx + 1} {y2 - 105} L{cx + leg(y2) * 0.72} {y2 - 7} Z"
    outline = "M" + " L".join(f"{x:.1f} {y:.1f}" for x, y in left + right) + " Z"
    s.path(f"{outline} {arch} {mid} {slit}", iron, extra='fill-rule="evenodd"')
    # Lit left edge and lattice.
    s.line("M" + " L".join(f"{x + 1.5:.1f} {y:.1f}" for x, y in left), light, 3)
    y = y0 - 4
    while y > y3 + 24:
        step = max(9, half(y) * 0.42)
        a, b = half(y) - 2, half(y - step) - 2
        if y > y2:
            ia, ib = leg(y), leg(y - step)
            if not (y1 - 6 < y - step < y1 + 14):
                for sg in (-1, 1):
                    s.line(f"M{cx + sg * a:.1f} {y:.1f} L{cx + sg * ib:.1f} {y - step:.1f} M{cx + sg * ia:.1f} {y:.1f} "
                           f"L{cx + sg * b:.1f} {y - step:.1f}", dark, 1.7, o=0.75)
        else:
            s.line(f"M{cx - a:.1f} {y:.1f} L{cx + b:.1f} {y - step:.1f} M{cx + a:.1f} {y:.1f} L{cx - b:.1f} {y - step:.1f}",
                   dark, 1.4, o=0.7)
        y -= step
    s.line(arch.replace(" Z", "").replace("M", "M", 1), light, 3.5)
    for yy, extra, h in ((y1, 11, 13), (y2, 8, 10), (y3 + 12, 5, 7)):
        w = half(yy) + extra
        s.rect(cx - w, yy - h / 2, 2 * w, h, dark, 1)
        s.rect(cx - w, yy - h / 2, 2 * w, 3.4, light, 1)
    s.path(f"M{cx - 6} {y3 + 8} C{cx - 6} {y3 - 8} {cx + 6} {y3 - 8} {cx + 6} {y3 + 8} Z", iron)
    s.rect(cx - 1.3, y3 - 36, 2.6, 34, dark)
    for sg in (-1, 1):
        s.rect(cx + sg * (foot + half(y0)) / 2 - 25, BASE - 9, 50, 11, "#d8c7ac", 1)
    if s.night or s.phase == "dusk":
        rnd = random.Random(3)
        for _ in range(70):
            yy = rnd.uniform(y3, y0 - 6)
            sg = rnd.choice((-1, 1))
            xx = cx + sg * rnd.uniform(leg(yy) if yy > y2 else 0, half(yy))
            s.circle(xx, yy, rnd.uniform(1.0, 2.1), "#ffe9a8", raw=True)
        s.circle(cx, y3 - 37, 4, "#fff3c4", raw=True)


def arc(s, cx):
    stone, shade, lite = "#eadbbf", "#b9a68b", "#f8efdc"
    w, h = 158, 146
    x, y = cx - w / 2, BASE - h
    ax = 27
    s.path(f"M{x} {y} H{x + w} V{BASE} H{x} Z M{cx - ax} {BASE} V{y + 74} A{ax} {ax} 0 0 1 {cx + ax} {y + 74} V{BASE} Z",
           stone, extra='fill-rule="evenodd"')
    s.path(f"M{cx + ax} {BASE} V{y + 74} A{ax} {ax} 0 0 0 {cx - 2} {y + 47} L{cx + 9} {y + 58} A{ax * 0.7} {ax * 0.7} 0 0 1 {cx + ax - 9} {y + 80} V{BASE} Z", shade)
    s.line(f"M{cx - ax} {BASE} V{y + 74} A{ax} {ax} 0 0 1 {cx + ax} {y + 74} V{BASE}", lite, 4)
    s.rect(x - 6, y - 5, w + 12, 8, lite)
    s.rect(x - 4, y + 30, w + 8, 6, lite)
    s.rect(x - 2, y + 36, w + 4, 3, shade)
    for i in range(9):
        s.circle(x + 13 + i * (w - 26) / 8, y + 17, 4.6, shade)
    for sg in (-1, 1):
        px = cx + sg * 53
        s.rect(px - 15, y + 48, 30, 20, shade, 1)
        s.rect(px - 12, y + 51, 24, 14, lite, 1)
        s.path(f"M{px - 13} {BASE - 12} V{y + 92} Q{px} {y + 74} {px + 13} {y + 92} V{BASE - 12} Z", shade)
        s.path(f"M{px - 8} {BASE - 12} V{y + 98} Q{px} {y + 84} {px + 8} {y + 98} V{BASE - 12} Z", lite)
        s.rect(px - 23, BASE - 9, 46, 9, lite)


def notre_dame(s, cx):
    stone, shade, lite, lead = "#e3d6bd", "#ab9b86", "#f6eedd", "#73839b"
    # Nave with buttresses and the spire, behind the towers.
    s.poly([(cx + 40, BASE - 96), (cx + 54, BASE - 128), (cx + 168, BASE - 128), (cx + 186, BASE - 96)], lead)
    s.rect(cx + 40, BASE - 96, 146, 96, stone)
    for i in range(5):
        bx = cx + 74 + i * 26
        s.path(f"M{bx - 5} {BASE - 26} V{BASE - 72} Q{bx} {BASE - 84} {bx + 5} {BASE - 72} V{BASE - 26} Z", "#6b7f9e")
        s.line(f"M{bx + 13} {BASE} V{BASE - 78}", shade, 4)
        s.poly([(bx + 10, BASE - 78), (bx + 13, BASE - 92), (bx + 16, BASE - 78)], shade)
    s.poly([(cx + 106, BASE - 126), (cx + 112, BASE - 222), (cx + 118, BASE - 126)], lead)
    s.rect(cx + 103, BASE - 140, 18, 14, lead)
    # West front.
    s.rect(cx - 60, BASE - 118, 120, 118, stone)
    for sg in (-1, 1):
        tx = cx + sg * 38
        s.rect(tx - 22, BASE - 176, 44, 176, stone)
        s.rect(tx + 14, BASE - 176, 8, 176, shade)
        s.rect(tx - 25, BASE - 181, 50, 7, lite)
        for k in (-1, 1):
            wx = tx + k * 9 - 1
            s.path(f"M{wx - 5} {BASE - 128} V{BASE - 160} Q{wx} {BASE - 172} {wx + 5} {BASE - 160} V{BASE - 128} Z", "#566784")
    s.rect(cx - 63, BASE - 121, 126, 6, lite)
    for i in range(13):
        s.rect(cx - 57 + i * 9, BASE - 113, 4, 11, shade, 2)
    s.rect(cx - 63, BASE - 58, 126, 5, lite)
    s.circle(cx, BASE - 79, 17, lite)
    s.circle(cx, BASE - 79, 14, "#5e78a8" if not s.night else "#ffcf6b", raw=s.night)
    for i in range(8):
        a = math.pi * i / 4
        s.line(f"M{cx} {BASE - 79} L{cx + 14 * math.cos(a):.1f} {BASE - 79 + 14 * math.sin(a):.1f}", lite, 1.6)
    s.circle(cx, BASE - 79, 4, lite)
    for dx, w in ((-38, 13), (0, 15), (38, 13)):
        s.path(f"M{cx + dx - w} {BASE} V{BASE - 26} Q{cx + dx} {BASE - 56} {cx + dx + w} {BASE - 26} V{BASE} Z", shade)
        s.path(f"M{cx + dx - w + 5} {BASE} V{BASE - 24} Q{cx + dx} {BASE - 44} {cx + dx + w - 5} {BASE - 24} V{BASE} Z", "#7b5b45")


def sacre_coeur(s, cx, y):
    white, shade, line = "#fbf8f1", "#cfd5df", "#aab4c4"

    def dome(x, base, r, h):
        s.path(f"M{x - r} {base} C{x - r * 1.05} {base - h * 0.62} {x - r * 0.35} {base - h * 0.92} {x} {base - h} "
               f"C{x + r * 0.35} {base - h * 0.92} {x + r * 1.05} {base - h * 0.62} {x + r} {base} Z", white)
        s.path(f"M{x + r * 0.25} {base} C{x + r * 0.5} {base - h * 0.5} {x + r * 0.2} {base - h * 0.85} {x} {base - h} "
               f"C{x + r * 0.35} {base - h * 0.92} {x + r * 1.05} {base - h * 0.62} {x + r} {base} Z", shade)
        s.rect(x - r * 0.16, base - h - r * 0.42, r * 0.32, r * 0.5, white)
        s.path(f"M{x - r * 0.2} {base - h - r * 0.4} L{x} {base - h - r * 0.85} L{x + r * 0.2} {base - h - r * 0.4} Z", shade)

    s.rect(cx + 44, y - 124, 17, 124, white)
    dome(cx + 52.5, y - 124, 9, 20)
    s.rect(cx - 52, y - 46, 104, 46, white)
    s.rect(cx + 34, y - 46, 18, 46, shade)
    s.rect(cx - 21, y - 78, 42, 34, white)
    for i in range(5):
        s.rect(cx - 17 + i * 8, y - 74, 4, 18, line, 2)
    dome(cx, y - 78, 23, 56)
    for sg in (-1, 1):
        s.rect(cx + sg * 37 - 10, y - 60, 20, 18, white)
        dome(cx + sg * 37, y - 60, 11, 25)
    s.poly([(cx - 19, y - 32), (cx, y - 50), (cx + 19, y - 32)], white)
    for dx in (-12, 0, 12):
        s.path(f"M{cx + dx - 4} {y} V{y - 18} Q{cx + dx} {y - 26} {cx + dx + 4} {y - 18} V{y} Z", line)


def pyramid(s, cx):
    w, h = 74, 78
    s.poly([(cx - w, BASE), (cx, BASE - h), (cx + w, BASE)], "#a9d3ec")
    s.poly([(cx + 14, BASE), (cx, BASE - h), (cx + w, BASE)], "#7fb0d4")
    if s.night or s.phase == "dusk":
        s.poly([(cx - w * 0.72, BASE), (cx, BASE - h * 0.72), (cx + w * 0.72, BASE)], "#ffd98a", raw=True, extra='opacity="0.75"')
    for i in range(1, 6):
        t = i / 6
        s.line(f"M{cx - w * (1 - t):.1f} {BASE - h * t:.1f} H{cx + w * (1 - t):.1f}", "#eef8ff", 1.3, o=0.85)
        s.line(f"M{cx - w + 2 * w * t:.1f} {BASE} L{cx - w + w * t:.1f} {BASE - h * t:.1f}", "#eef8ff", 1.3, o=0.85)
        s.line(f"M{cx - w + 2 * w * t:.1f} {BASE} L{cx + w * t:.1f} {BASE - h * (1 - t):.1f}", "#eef8ff", 1.3, o=0.85)
    s.line(f"M{cx - w} {BASE} L{cx} {BASE - h} L{cx + w} {BASE}", "#ffffff", 2.4)


def paris(s):
    rnd = random.Random(12)
    cloud(s, 1330, 118, 1.35)
    cloud(s, 1905, 292, 0.95)
    sun(s, 1985, 150)
    # Far roofs and Montmartre.
    s.depth = 0.62
    x = -20
    while x < W:
        w = rnd.uniform(46, 96)
        h = rnd.uniform(34, 58) if x < 820 else rnd.uniform(66, 118)
        s.path(f"M{x:.0f} {BASE} V{BASE - h:.0f} L{x + 9:.0f} {BASE - h - 15:.0f} H{x + w - 9:.0f} L{x + w:.0f} {BASE - h:.0f} V{BASE} Z", "#7288ab")
        x += w - 1
    s.depth = 0.42
    s.path(f"M1490 {BASE} C1580 540 1640 474 1720 470 H1800 C1880 476 1960 540 2060 {BASE} Z", "#7ea37d")
    s.depth = 0.16
    sacre_coeur(s, 1760, 472)
    s.depth = 0.34
    for tx, ty, r in ((1612, 528, 22), (1652, 506, 20), (1690, 492, 18), (1838, 494, 18), (1872, 514, 21), (1916, 540, 24), (1572, 556, 22)):
        tree(s, tx, ty + 14, r)
    # Middle row of houses.
    s.depth = 0.26
    x = 846
    while x < W + 40:
        w = rnd.uniform(70, 112)
        if not 1050 < x + w / 2 < 1330:
            haussmann(s, x, w, rnd.choice((2, 3, 3)), rnd, rnd.choice(("#efe4d0", "#e8d8c0", "#f3ead9")))
        x += w + 2
    s.depth = 0.0
    eiffel(s, 1190)
    # Front row.
    for x, w, f in ((1520, 96, 2), (1856, 104, 2), (1962, 88, 1), (2052, 110, 2), (2164, 92, 1), (2258, 100, 2)):
        haussmann(s, x, w, f, rnd, rnd.choice(("#f1e6d3", "#ead9bf")))
    notre_dame(s, 912)
    arc(s, 1432)
    pyramid(s, 1708)
    for tx, r in ((1092, 17), (1284, 18), (1324, 20), (1346, 15), (1532, 18), (1626, 19), (1800, 20), (1842, 17)):
        tree(s, tx, BASE, r)
    # Left bank: only low trees, so the text above stays clear.
    s.depth = 0.12
    for i in range(27):
        tree(s, 12 + i * 31 + rnd.uniform(-5, 5), BASE + 2, rnd.uniform(13, 18), rnd.choice(("#5f8f62", "#6c9b66", "#558460")))
    s.depth = 0.0
    s.rect(0, BASE, W, WATER - BASE, "#cdbfa8")
    s.rect(0, BASE, W, 4, "#e9dfca")
    for i in range(0, W, 46):
        s.rect(i, BASE + 9, 24, 1.6, "#b3a48c")
        s.rect(i + 22, BASE + 15, 24, 1.6, "#b3a48c")
    for i in range(60, W, 175):  # street lamps
        s.rect(i, BASE - 34, 2.6, 34, "#46536a")
        s.circle(i + 1.3, BASE - 37, 4.2, "#ffd98a" if s.phase in ("night", "dusk") else "#f7f0dc", raw=s.phase in ("night", "dusk"))


# ---------------------------------------------------------------- Kathmandu


def himalaya(s):
    """Snow peaks north of the valley, from Ganesh Himal to Langtang and Dorje Lakpa."""
    pts = [(560, 566), (640, 540), (700, 520), (760, 474), (806, 440), (838, 452), (880, 404), (916, 424), (960, 458),
           (1010, 440), (1052, 398), (1086, 368), (1118, 392), (1160, 430), (1206, 446), (1262, 410), (1310, 366),
           (1352, 322), (1392, 352), (1432, 396), (1480, 420), (1530, 392), (1572, 372), (1620, 408), (1674, 436),
           (1730, 404), (1776, 356), (1812, 338), (1852, 368), (1900, 412), (1960, 436), (2016, 404), (2066, 384),
           (2110, 410), (2170, 442), (2240, 424), (2333, 456)]
    s.depth = 0.38
    s.poly(pts + [(W, BASE), (560, BASE)], "#7d93bd")
    s.depth = 0.10
    for i in range(1, len(pts) - 1):
        (xl, yl), (x, y), (xr, yr) = pts[i - 1], pts[i], pts[i + 1]
        if y < yl and y < yr:  # a summit: snow, with the right face in shade
            d = min(64, (max(yl, yr) - y) * 1.15)
            lx, rx = x - (x - xl) * min(1, d / (yl - y + 1)), x + (xr - x) * min(1, d / (yr - y + 1))
            ly, ry = y + (yl - y) * min(1, d / (yl - y + 1)), y + (yr - y) * min(1, d / (yr - y + 1))
            s.poly([(x, y), (lx, ly), (lx + (x - lx) * 0.35, ly - d * 0.10), (x - 8, y + d * 0.92), (x + 3, y + d * 0.55)], "#ffffff")
            s.poly([(x, y), (x + 3, y + d * 0.55), (x + 11, y + d * 0.86), (rx - (rx - x) * 0.4, ry - d * 0.06), (rx, ry)], "#c4d2ec")


def hills(s):
    s.depth = 0.40
    s.path(f"M0 {BASE} V560 C140 536 300 548 470 540 C640 520 760 500 900 512 C1060 520 1180 470 1340 482 "
           f"C1500 494 1620 462 1790 474 C1960 486 2120 452 {W} 478 V{BASE} Z", "#6f9a86")
    s.depth = 0.24
    s.path(f"M0 {BASE} V582 C240 566 520 580 760 560 C860 548 940 540 1090 556 C1300 572 1560 540 1800 548 "
           f"C2000 554 2180 532 {W} 544 V{BASE} Z", "#5f8f6e")


def eyes(s, cx, y, k):
    """The Buddha eyes of a stupa's harmika, with the curled nose."""
    for sg in (-1, 1):
        x = cx + sg * 9 * k
        s.path(f"M{x - 6.5 * k} {y} Q{x} {y - 6 * k} {x + 6.5 * k} {y} Q{x} {y + 3.4 * k} {x - 6.5 * k} {y} Z", "#ffffff")
        s.circle(x, y - 0.8 * k, 2.3 * k, "#22407e")
        s.line(f"M{x - 7 * k} {y - 6 * k} Q{x} {y - 11 * k} {x + 7 * k} {y - 6 * k}", "#22407e", 1.5 * k)
    s.line(f"M{cx} {y + 2 * k} q{3 * k} {3 * k} 0 {5 * k} q{-2.6 * k} {1 * k} {-2 * k} {-1.6 * k}", "#c2452f", 1.4 * k)
    s.circle(cx, y - 8 * k, 1.3 * k, "#c2452f")


def stupa(s, cx, base, k, plinth=True):
    gold, gold2, white, shade = "#e8b02e", "#c08a1c", "#fdfaf2", "#cfd6e4"
    if plinth:
        for i, (w, h) in enumerate(((172, 17), (142, 16), (112, 14))):
            y = base - sum((17, 16, 14)[: i + 1]) * k
            s.rect(cx - w * k, y, 2 * w * k, h * k + 1, white)
            s.rect(cx + (w - 26) * k, y, 26 * k, h * k + 1, shade)
            s.rect(cx - (w + 3) * k, y, 2 * (w + 3) * k, 4 * k, "#f3dfae")
        for i in range(-7, 8):
            s.path(f"M{cx + i * 21 * k - 4 * k} {base} v{-7 * k} q{4 * k} {-6 * k} {8 * k} 0 v{7 * k} Z", "#a9542f")
        base -= 47 * k
    r = 92 * k
    s.path(f"M{cx - r} {base} C{cx - r * 1.04} {base - r * 0.98} {cx - r * 0.5} {base - r * 1.02} {cx} {base - r * 1.02} "
           f"C{cx + r * 0.5} {base - r * 1.02} {cx + r * 1.04} {base - r * 0.98} {cx + r} {base} Z", white)
    s.path(f"M{cx + r * 0.42} {base} C{cx + r * 0.66} {base - r * 0.7} {cx + r * 0.3} {base - r} {cx} {base - r * 1.02} "
           f"C{cx + r * 0.5} {base - r * 1.02} {cx + r * 1.04} {base - r * 0.98} {cx + r} {base} Z", shade)
    s.path(f"M{cx - r * 0.98} {base - r * 0.40} Q{cx - r * 0.72} {base - r * 0.16} {cx - r * 0.49} {base - r * 0.40} Q{cx - r * 0.24} {base - r * 0.16} {cx} {base - r * 0.40} "
           f"Q{cx + r * 0.24} {base - r * 0.16} {cx + r * 0.49} {base - r * 0.40} Q{cx + r * 0.72} {base - r * 0.16} {cx + r * 0.98} {base - r * 0.40} "
           f"L{cx + r * 0.96} {base - r * 0.47} H{cx - r * 0.96} Z", gold, extra='opacity="0.55"')
    y = base - r * 1.0
    s.rect(cx - 25 * k, y - 34 * k, 50 * k, 36 * k, gold)
    s.rect(cx + 16 * k, y - 34 * k, 9 * k, 36 * k, gold2)
    s.rect(cx - 29 * k, y - 39 * k, 58 * k, 6 * k, "#b8472f")
    eyes(s, cx, y - 15 * k, k)
    # Thirteen rings to enlightenment.
    top = y - 39 * k
    for i in range(13):
        w = 23 * (1 - i / 15.5) * k
        s.rect(cx - w, top - (i + 1) * 5.6 * k, 2 * w, 4.6 * k, gold if i % 2 else mix(gold, "#ffffff", 0.18), 1)
        s.rect(cx + w * 0.55, top - (i + 1) * 5.6 * k, w * 0.45, 4.6 * k, gold2)
    top -= 13 * 5.6 * k
    s.path(f"M{cx - 19 * k} {top} Q{cx} {top - 13 * k} {cx + 19 * k} {top} Z", gold)
    s.rect(cx - 19 * k, top - 1, 38 * k, 5 * k, "#b8472f")
    s.poly([(cx - 5 * k, top - 7 * k), (cx, top - 30 * k), (cx + 5 * k, top - 7 * k)], gold)
    s.circle(cx, top - 31 * k, 2.6 * k, gold)
    return top - 8 * k


def flags(s, x0, y0, x1, y1, sag, n):
    """A string of prayer flags in the order blue, white, red, green, yellow."""
    at = lambda t: (x0 + (x1 - x0) * t, y0 + (y1 - y0) * t + sag * 4 * t * (1 - t))
    s.line("M" + " L".join("%.1f %.1f" % at(i / 24) for i in range(25)), "#8a7f78", 1.2)
    for i in range(n):
        (ax, ay), (bx, by) = at((i + 0.18) / n), at((i + 0.86) / n)
        c = ("#3f74c9", "#ffffff", "#d64a3a", "#3f9a5b", "#f2bd35")[i % 5]
        d = 9.5
        s.poly([(ax, ay), (bx, by), (bx - 1, by + d), (ax - 1, ay + d)], c)


def pagoda(s, cx, base, tiers, w, th, steps=0, gold_top=1):
    """A Newar temple: brick core, carved windows and tiers of sloping roofs."""
    brick, wood, tile, lip, gold = "#b5583c", "#6b3f2c", "#8f4a38", "#d98a5b", "#e8b02e"
    for i in range(steps):
        sw = w * (1.32 - i * 0.1)
        s.rect(cx - sw / 2, base - (i + 1) * 9, sw, 10, "#c98a68" if i % 2 else "#b97555")
        s.rect(cx - sw / 2, base - (i + 1) * 9, sw, 2, "#e6b892")
        if i == steps - 1:
            s.rect(cx - 9, base - steps * 9, 18, steps * 9, "#dcab88")
    y = base - steps * 9
    for t in range(tiers):
        k = 1 - t / (tiers + 0.9)
        body, eave, h = w * 0.62 * k, w * (0.60 * k + 0.12), th * (0.80 + 0.2 * k)
        wall = h * 0.52
        s.rect(cx - body / 2, y - wall - 4, body, wall + 5, brick)
        s.rect(cx + body * 0.34, y - wall - 4, body * 0.16, wall + 5, mix(brick, "#3c1d18", 0.3))
        n = max(1, int(body // 20))
        for i in range(n):
            wx = cx - body / 2 + body * (i + 0.5) / n
            s.rect(wx - 6, y - wall * 0.86, 12, wall * 0.72, wood, 1)
            s.window(wx - 3.5, y - wall * 0.78, 7, wall * 0.55, True, 1, "#3d2a28")
        ry = y - wall
        for sg in (-1, 1):  # struts under the eaves
            s.line(f"M{cx + sg * body / 2} {ry + 9} L{cx + sg * eave * 0.72} {ry - 1}", wood, 2.6)
        rise = h * 0.52
        top_w = w * 0.62 * (1 - (t + 1) / (tiers + 0.9)) * 0.55 + 5
        roof = gold if t >= tiers - gold_top else tile
        edge = "#fbd873" if roof == gold else lip
        s.path(f"M{cx - eave} {ry - 4} Q{cx - eave * 0.55} {ry - rise * 0.42} {cx - top_w} {ry - rise} H{cx + top_w} "
               f"Q{cx + eave * 0.55} {ry - rise * 0.42} {cx + eave} {ry - 4} L{cx + eave * 0.96} {ry + 2} H{cx - eave * 0.96} Z", roof)
        s.path(f"M{cx + top_w * 0.3} {ry - rise} H{cx + top_w} Q{cx + eave * 0.55} {ry - rise * 0.42} {cx + eave} {ry - 4} L{cx + eave * 0.96} {ry + 2} H{cx + eave * 0.42} Z",
               mix(roof, "#3c1d18", 0.24))
        s.line(f"M{cx - eave} {ry - 4} L{cx - eave * 0.95} {ry + 1} H{cx + eave * 0.95} L{cx + eave} {ry - 4}", edge, 2.6)
        y = ry - rise + 3
    s.path(f"M{cx - 7} {y} Q{cx - 8} {y - 10} {cx} {y - 14} Q{cx + 8} {y - 10} {cx + 7} {y} Z", gold)
    s.poly([(cx - 2.6, y - 12), (cx, y - 34), (cx + 2.6, y - 12)], gold)


def dharahara(s, cx):
    white, shade, band = "#fbf7ee", "#cbd3e2", "#d9c79c"
    top = 268
    half = lambda y: 13 + 11 * ((y - top) / (BASE - top)) ** 1.15
    s.path(f"M{cx - half(BASE)} {BASE} L{cx - 13} {top} H{cx + 13} L{cx + half(BASE)} {BASE} Z", white)
    s.path(f"M{cx + half(BASE) * 0.35} {BASE} L{cx + 4.5} {top} H{cx + 13} L{cx + half(BASE)} {BASE} Z", shade)
    for i in range(8):
        y = top + 26 + i * 36
        s.rect(cx - half(y) - 1.5, y, 2 * half(y) + 3, 3.6, band)
        s.window(cx - 3.6, y + 13, 7.2, 14, True, 3.5)
    s.rect(cx - 22, top - 4, 44, 7, white, 1)
    s.rect(cx - 22, top + 2, 44, 3, band)
    for i in range(-3, 4):
        s.rect(cx + i * 6.4 - 0.9, top - 13, 1.8, 10, shade)
    s.rect(cx - 21, top - 15, 42, 3, white)
    s.rect(cx - 10, top - 30, 20, 26, white)
    s.window(cx - 4, top - 25, 8, 17, True, 4)
    s.path(f"M{cx - 13} {top - 30} C{cx - 13} {top - 50} {cx - 4} {top - 54} {cx} {top - 60} C{cx + 4} {top - 54} {cx + 13} {top - 50} {cx + 13} {top - 30} Z", white)
    s.path(f"M{cx + 3} {top - 30} C{cx + 6} {top - 46} {cx + 2} {top - 54} {cx} {top - 60} C{cx + 4} {top - 54} {cx + 13} {top - 50} {cx + 13} {top - 30} Z", shade)
    s.poly([(cx - 2.6, top - 57), (cx, top - 92), (cx + 2.6, top - 57)], "#e8b02e")
    s.rect(cx - 34, BASE - 26, 68, 26, white)
    s.rect(cx + 18, BASE - 26, 16, 26, shade)
    s.rect(cx - 37, BASE - 29, 74, 5, band)
    s.path(f"M{cx - 7} {BASE} V{BASE - 13} Q{cx} {BASE - 22} {cx + 7} {BASE - 13} V{BASE} Z", "#7b4a33")


def shikhara(s, cx):
    """Krishna Mandir of Patan: a stone temple with pavilions round a curved tower."""
    st, sh, li = "#c9b79f", "#94826f", "#e6d8c2"
    for i, w in enumerate((112, 98)):
        s.rect(cx - w / 2, BASE - 9 * (i + 1), w, 10, li if i else st)
    for t, (w, h) in enumerate(((82, 34), (62, 28), (42, 24))):
        y = BASE - 18 - (0, 34, 62)[t]
        s.rect(cx - w / 2, y - h, w, h, st)
        n = (5, 4, 3)[t]
        for i in range(n):
            x = cx - w / 2 + w * (i + 0.5) / n
            s.path(f"M{x - 4.4} {y} V{y - h * 0.5} Q{x} {y - h * 0.86} {x + 4.4} {y - h * 0.5} V{y} Z", sh)
        s.rect(cx - w / 2 - 4, y - h - 2, w + 8, 4.5, li)
        for sg in (-1, 1):
            px = cx + sg * (w / 2 - 6)
            s.path(f"M{px - 6} {y - h - 2} Q{px - 5} {y - h - 14} {px} {y - h - 20} Q{px + 5} {y - h - 14} {px + 6} {y - h - 2} Z", st)
    y = BASE - 104
    s.path(f"M{cx - 16} {y} C{cx - 17} {y - 36} {cx - 8} {y - 62} {cx - 3} {y - 74} H{cx + 3} C{cx + 8} {y - 62} {cx + 17} {y - 36} {cx + 16} {y} Z", st)
    s.path(f"M{cx + 5} {y} C{cx + 6} {y - 36} {cx + 2} {y - 62} {cx} {y - 74} H{cx + 3} C{cx + 8} {y - 62} {cx + 17} {y - 36} {cx + 16} {y} Z", sh)
    for dx in (-8, 0):
        s.line(f"M{cx + dx} {y - 2} Q{cx + dx} {y - 40} {cx + dx * 0.2} {y - 70}", li, 1.5)
    s.poly([(cx - 3, y - 73), (cx, y - 94), (cx + 3, y - 73)], "#e8b02e")


def newari(s, x, w, floors, rnd):
    """A brick town house with carved windows under a deep tiled roof."""
    fh = 25
    wall = rnd.choice(("#c0694a", "#b45d42", "#cb7a58", "#d99a70"))
    top = BASE - floors * fh
    s.rect(x, top, w, BASE - top, wall)
    s.rect(x + w * 0.9, top, w * 0.1, BASE - top, mix(wall, "#3c1d18", 0.26))
    n = max(2, int(w // 25))
    for f in range(floors):
        for i in range(n):
            cx = x + w * (i + 0.5) / n
            if f == floors - 1:
                s.rect(cx - 7, BASE - 19, 14, 19, "#5f3a2a")
                s.window(cx - 5, BASE - 16, 10, 16, rnd.random() < 0.6, 0, "#40291f")
            else:
                yy = top + 6 + f * fh
                s.rect(cx - 8, yy - 1.5, 16, 2.5, "#5f3a2a")
                s.rect(cx - 6, yy, 12, 15, "#5f3a2a", 1)
                s.window(cx - 3.8, yy + 2, 7.6, 11, rnd.random() < 0.5, 1, "#40291f")
        if f:
            s.rect(x, top + f * fh - 1, w, 2, mix(wall, "#ffffff", 0.3))
    s.poly([(x - 8, top + 3), (x + 7, top - 19), (x + w - 7, top - 19), (x + w + 8, top + 3)], "#8a4a39")
    s.rect(x - 8, top + 1, w + 16, 3.4, "#d28c62")
    s.rect(x + 7, top - 21, w - 14, 3, "#a9634a")
    if rnd.random() < 0.4:  # marigolds on the roof edge
        for i in range(5):
            s.circle(x + 6 + i * 7, top - 1, 2.6, "#f2a32c")


def kathmandu(s):
    rnd = random.Random(5)
    cloud(s, 1450, 96, 1.3)
    cloud(s, 1830, 218, 0.9)
    sun(s, 1985, 150)
    himalaya(s)
    hills(s)
    # Swayambhunath on its wooded hill.
    s.depth = 0.20
    s.path(f"M880 {BASE} C930 556 980 496 1040 488 H1110 C1170 498 1220 556 1270 {BASE} Z", "#4f8a5f")
    s.depth = 0.24
    for tx, ty, r in ((952, 566, 17), (984, 540, 17), (1012, 520, 15), (1142, 520, 15), (1168, 542, 17), (1196, 566, 18), (1062, 560, 18), (1096, 574, 18), (1028, 574, 17)):
        tree(s, tx, ty + 14, r, "#4c8259")
    s.line("M1075 606 L1075 492", "#e9dcc4", 9)
    s.depth = 0.08
    top = stupa(s, 1075, 492, 0.62, plinth=False)
    flags(s, 1075, top, 968, 556, 12, 13)
    flags(s, 1075, top, 1184, 556, 12, 13)
    # Town behind the monuments.
    s.depth = 0.34
    x = 850
    while x < W + 30:
        w = rnd.uniform(58, 92)
        newari(s, x, w, rnd.choice((2, 3, 3)), rnd)
        x += w + rnd.uniform(6, 12)
    s.depth = 0.0
    pagoda(s, 916, BASE, 3, 128, 52, steps=2, gold_top=1)
    for x, w, f in ((1120, 78, 2), (1336, 66, 2), (2050, 84, 2), (2146, 76, 2), (2234, 90, 2)):
        newari(s, x, w, f, rnd)
    dharahara(s, 1272)
    pagoda(s, 1450, BASE, 5, 146, 46, steps=5, gold_top=1)
    shikhara(s, 1592)
    top = stupa(s, 1838, BASE, 1.0)
    flags(s, 1838, top, 1650, 566, 26, 22)
    flags(s, 1838, top, 2030, 566, 26, 22)
    for tx, r in ((1004, 18), (1040, 15), (1214, 16), (1326, 14), (1534, 15), (2036, 18), (2322, 18)):
        tree(s, tx, BASE, r, "#5c9460")
    # Near the text: only low fields, trees and a few small houses.
    s.depth = 0.22
    for x in (120, 214, 520, 600, 742):
        newari(s, x, 52, 1, rnd)
    s.depth = 0.10
    for i in range(24):
        tree(s, 8 + i * 35 + rnd.uniform(-8, 8), BASE + 2, rnd.uniform(11, 17), rnd.choice(("#5c9460", "#4f8759", "#6da068")))
    s.depth = 0.0
    # Brick ghats down to the Bagmati.
    for i, c in enumerate(("#d99a74", "#c78260", "#b46f50")):
        s.rect(0, BASE + i * 7, W, 7.5, c)
        s.rect(0, BASE + i * 7, W, 1.6, "#efc3a0")


def main():
    from city_landmarks import CITIES
    from city_towers import CITIES as TOWERS

    cities = {"kathmandu": kathmandu, "paris": paris, **CITIES, **TOWERS}
    out = Path(sys.argv[1])
    for name in sys.argv[2:] or cities:
        for phase in ("day", "dawn", "dusk", "night"):
            scene = Scene(phase)
            cities[name](scene)
            data = finish(scene, name).encode()
            with open(out / f"scene-{name}-{phase}.svgz", "wb") as file:
                with gzip.GzipFile(fileobj=file, mode="wb", mtime=0, filename="") as packed:
                    packed.write(data)


if __name__ == "__main__":
    main()
