#!/usr/bin/env python3
"""Derive the per-phase scene art from a traced night SVG (see trace_scene.py).

Colours come from the Kathmandu scene brief in docs/design/world-clock/contract.md. Every traced
fill is placed on a dark-to-light ramp by its luminance, then looked up in the phase's ramp.
Clouds, the moon (turned into a sun by day) and the water get their own ramps.

The art is laid out for a page whose left side holds text: the picture sits on the right and the
canvas is extended to the left with plain ground and water, so only sky and land lie behind the
text. The left edge of the picture fades into that land so there is no hard cut. The sky is not
in the files: the page paints it as a gradient. Stars are a separate night-only file that covers
the whole page.

Usage: python scripts/phase_scene.py night.svg out_dir [--stem scene-kathmandu] [--art-share 0.64]
Writes <stem>-{night,dawn,day,dusk}.svgz and <stem>-stars.svgz (gzip-compressed SVG).
"""

import argparse
import gzip
import os
import re
import sys

PATH_RE = re.compile(r'<path d="([^"]*)" fill="(#[0-9a-fA-F]{6})"(?: transform="translate\(([-\d.]+),([-\d.]+)\)")?\s*/>')
CIRCLE_RE = re.compile(r"<circle [^>]*/>")
TOKEN_RE = re.compile(r"[MmCcLlHhVvZzSsQqTt]|-?(?:\d+\.?\d*|\.\d+)(?:e-?\d+)?")

# Moon position in the 1493x672 reference.
MOON = (1120.0, 172.0, 95.0)
# Ground and water bands, as fractions of the picture height, used to extend the land leftwards.
GROUND_TOP = 0.78
WATER_TOP = 0.935
# Width of the left-edge fade, as a fraction of the picture width.
FADE = 0.07

PHASES = {
    "day": {
        "sky": ("#6FA5DF", "#CFE3F5"),
        "ramp": [(0.0, "#3A506F"), (0.22, "#5B6F94"), (0.5, "#A3B5CF"), (0.75, "#E3EAF2"), (1.0, "#F7F4EC")],
        "water": [(0.0, "#4F7FB0"), (0.5, "#6E9FCC"), (1.0, "#A9CFEC")],
        "cloud": ("#FFFFFF", "#D7E8F8"),
        "gold": "#E6B422",
        "sun": ("#FFC93C", "#F2B124", "#FFFFFF", 0.28),
    },
    "dawn": {
        "sky": ("#9A88D0", "#F6CFDC"),
        "ramp": [(0.0, "#3E4A6E"), (0.22, "#6D6A9A"), (0.5, "#B7A9C6"), (0.75, "#EBDDE6"), (1.0, "#FAF0EE")],
        "water": [(0.0, "#6A5FA8"), (0.5, "#9C8CC8"), (1.0, "#E9BCD1")],
        "cloud": ("#FCE7F1", "#E8C9E6"),
        "gold": "#E6B422",
        "sun": ("#FFD9A8", "#F4BE8A", "#FFFFFF", 0.30),
    },
    "dusk": {
        "sky": ("#E8A06B", "#FDE6A6"),
        "ramp": [(0.0, "#4A3B3A"), (0.22, "#8A5A56"), (0.5, "#CE9C86"), (0.75, "#EEC9A9"), (1.0, "#FBEBD0")],
        "water": [(0.0, "#A9694E"), (0.5, "#D79868"), (1.0, "#F6CD8E")],
        "cloud": ("#FFF2D7", "#F4C28E"),
        "gold": "#E6B422",
        "sun": ("#FFB04A", "#F29A33", "#FFF2D7", 0.32),
    },
}


def rgb(hexv: str) -> tuple[int, int, int]:
    return tuple(int(hexv[i : i + 2], 16) for i in (1, 3, 5))


def hexv(c) -> str:
    return "#%02X%02X%02X" % tuple(max(0, min(255, round(v))) for v in c)


def luminance(c) -> float:
    r, g, b = c
    return (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255.0


def hue_sat(c):
    import colorsys

    h, s, _ = colorsys.rgb_to_hsv(*(v / 255.0 for v in c))
    return h * 360.0, s


def is_gold(c) -> bool:
    hue, sat = hue_sat(c)
    return 20 <= hue <= 55 and sat > 0.35


def ramp(t: float, stops) -> str:
    t = max(0.0, min(1.0, t))
    for (p0, c0), (p1, c1) in zip(stops, stops[1:]):
        if t <= p1:
            f = 0.0 if p1 == p0 else (t - p0) / (p1 - p0)
            a, b = rgb(c0), rgb(c1)
            return hexv([a[i] + (b[i] - a[i]) * f for i in range(3)])
    return stops[-1][1]


def path_bbox(d: str, tx: float = 0.0, ty: float = 0.0):
    """Bounding box (x0, y0, x1, y1) of an SVG path made of M, L, H, V, C, S, Q, T and Z.

    vtracer writes an absolute `M` followed by relative `c` curves, so the current point is
    tracked. Control points are included, which over-estimates curves slightly (fine here).
    """
    tokens = TOKEN_RE.findall(d)
    x = y = 0.0
    sx = sy = 0.0
    points = []
    i = 0
    cmd = "M"
    arity = {"M": 2, "L": 2, "H": 1, "V": 1, "C": 6, "S": 4, "Q": 4, "T": 2}

    def number():
        nonlocal i
        value = float(tokens[i])
        i += 1
        return value

    while i < len(tokens):
        if tokens[i].isalpha():
            cmd = tokens[i]
            i += 1
            if cmd in "Zz":
                x, y = sx, sy
                continue
        upper, relative = cmd.upper(), cmd.islower()
        if upper not in arity:
            i += 1
            continue
        args = [number() for _ in range(arity[upper])]
        if upper == "H":
            x = x + args[0] if relative else args[0]
            points.append((x, y))
        elif upper == "V":
            y = y + args[0] if relative else args[0]
            points.append((x, y))
        else:
            pairs = [(args[k], args[k + 1]) for k in range(0, len(args), 2)]
            for px, py in pairs:
                points.append((x + px, y + py) if relative else (px, py))
            x, y = points[-1]
            if upper == "M":
                sx, sy = x, y
                cmd = "l" if relative else "L"
    xs = [p[0] for p in points]
    ys = [p[1] for p in points]
    if not xs:
        return 0.0, 0.0, 0.0, 0.0
    return min(xs) + tx, min(ys) + ty, max(xs) + tx, max(ys) + ty


def read_night(svg: str):
    dims = re.search(r'viewBox="0 0 (\d+) (\d+)"', svg)
    width, height = int(dims.group(1)), int(dims.group(2))
    scale = re.search(r'<g transform="scale\(([\d.]+)\)">', svg)
    factor = float(scale.group(1)) if scale else 1.0  # traced coordinates are 1/factor times larger
    sky = re.search(r'<rect width="\d+" height="\d+" fill="(#[0-9a-fA-F]{6})"/>', svg).group(1)
    return width, height, factor, sky


def classify(svg: str, width: int, height: int, factor: float):
    """Yields (subpath data, fill, tx, ty, bbox in picture pixels) for every traced piece."""
    for match in PATH_RE.finditer(svg):
        whole, fill, tx, ty = match.group(1), match.group(2), match.group(3), match.group(4)
        tx, ty = float(tx or 0), float(ty or 0)
        # vtracer packs every separate piece of one colour into a single element, so look at
        # each piece (each `M` subpath) on its own.
        for sub in re.split(r"(?=M)", whole):
            if not sub.strip():
                continue
            x0, y0, x1, y1 = (v * factor for v in path_bbox(sub, tx, ty))
            yield sub, fill, tx, ty, (x0, y0, x1, y1)


def luminance_range(svg: str) -> tuple[float, float]:
    lums = [luminance(rgb(m.group(2))) for m in PATH_RE.finditer(svg) if not is_gold(rgb(m.group(2)))]
    return min(lums), max(lums)


def phase_colour(cfg, fill, bbox, t, width, height):
    """Colour and extra attributes for one piece in a phase."""
    c = rgb(fill)
    lum = luminance(c)
    x0, y0, x1, y1 = bbox
    cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
    sun_disc, sun_spot, glow, glow_alpha = cfg["sun"]
    if ((cx - MOON[0]) ** 2 + (cy - MOON[1]) ** 2) ** 0.5 < MOON[2] and (x1 - x0) < 2 * MOON[2]:
        # The moon glow ring, disc and craters become a sun.
        if lum < 0.3:
            return glow, f' fill-opacity="{glow_alpha}"'
        return (sun_disc if lum > 0.7 else sun_spot), ""
    if is_gold(c):
        return cfg["gold"], ""
    if y1 < height * 0.60:
        # Wholly in the sky: a cloud, light side or shaded side.
        return (cfg["cloud"][0] if t > 0.62 else cfg["cloud"][1]), ""
    if y0 >= height * 0.92:
        return ramp(t, cfg["water"]), ""
    return ramp(t, cfg["ramp"]), ""


def land_colours(svg: str, factor: float, height: int, lo: float, hi: float, cfg):
    """Ground and water colours used to extend the land to the left, in night colours."""
    dark = {}
    water = {}
    for sub, fill, tx, ty, bbox in classify(svg, 0, height, factor):
        x0, y0, x1, y1 = bbox
        area = max(1.0, (x1 - x0) * (y1 - y0))
        lum = luminance(rgb(fill))
        if y0 >= height * WATER_TOP and not is_gold(rgb(fill)):
            water[fill] = water.get(fill, 0) + area
        elif y0 >= height * GROUND_TOP and lum < 0.25:
            dark[fill] = dark.get(fill, 0) + area
    return max(dark, key=dark.get), max(water, key=water.get)


def build_phase(svg, phase, width, height, factor, lo, hi, share, ground_fill, water_fill):
    cfg = PHASES.get(phase)
    extend = round(width * (1.0 / share - 1.0))
    fade = round(width * FADE)
    gy, wy = round(height * GROUND_TOP), round(height * WATER_TOP)

    def tone(fill, bbox, t=None):
        if cfg is None:  # night keeps the traced colours
            return fill, ""
        t = (luminance(rgb(fill)) - lo) / (hi - lo) if t is None else t
        return phase_colour(cfg, fill, bbox, t, width, height)

    runs: list[list] = []
    for sub, fill, tx, ty, bbox in classify(svg, width, height, factor):
        colour, extra = tone(fill, bbox)
        key = (colour, extra, f' transform="translate({tx:g},{ty:g})"' if (tx or ty) else "")
        if runs and runs[-1][0] == key:
            runs[-1][1].append(sub)
        else:
            runs.append([key, [sub]])

    def strip_colour(fill):
        if cfg is None:
            return fill
        return ramp((luminance(rgb(fill)) - lo) / (hi - lo), cfg["water" if fill == water_fill else "ramp"])

    ground, water = strip_colour(ground_fill), strip_colour(water_fill)
    total = width + extend
    out = [
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{-extend} 0 {total} {height}" width="{total}" height="{height}">',
        "<defs>"
        f'<linearGradient id="f" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="{fade}" y2="0">'
        '<stop offset="0" stop-color="#000"/><stop offset="1" stop-color="#fff"/></linearGradient>'
        f'<mask id="m" maskUnits="userSpaceOnUse" x="{-extend}" y="0" width="{total}" height="{height}">'
        f'<rect x="{-extend}" y="0" width="{total}" height="{height}" fill="url(#f)"/></mask></defs>',
        # Land under the fade and out to the left edge, so the text side has ground and water.
        f'<rect x="{-extend}" y="{gy}" width="{extend + fade + 40}" height="{wy - gy}" fill="{ground}"/>',
        f'<rect x="{-extend}" y="{wy}" width="{extend + fade + 40}" height="{height - wy}" fill="{water}"/>',
        '<g mask="url(#m)">',
    ]
    if factor != 1.0:
        out.append(f'<g transform="scale({factor:g})">')
    for (colour, extra, transform), subs in runs:
        out.append(f'<path d="{"".join(subs)}" fill="{colour}"{extra}{transform}/>')
    if factor != 1.0:
        out.append("</g>")
    out.extend(["</g>", "</svg>"])
    return "\n".join(out)


def write_gz(path: str, text: str) -> None:
    with open(path, "wb") as handle:
        handle.write(gzip.compress(text.encode("utf8"), compresslevel=9, mtime=0))


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("night_svg")
    parser.add_argument("out_dir")
    parser.add_argument("--stem", default="scene-kathmandu")
    parser.add_argument("--art-share", type=float, default=0.64, help="width of the picture as a share of the page")
    args = parser.parse_args()
    svg = open(args.night_svg, encoding="utf8").read()
    width, height, factor, _sky = read_night(svg)
    lo, hi = luminance_range(svg)
    ground_fill, water_fill = land_colours(svg, factor, height, lo, hi, None)
    os.makedirs(args.out_dir, exist_ok=True)
    for phase in ("night", "dawn", "day", "dusk"):
        text = build_phase(svg, phase, width, height, factor, lo, hi, args.art_share, ground_fill, water_fill)
        path = os.path.join(args.out_dir, f"{args.stem}-{phase}.svgz")
        write_gz(path, text)
        print(f"wrote {path}  {len(text) // 1024} KB raw, {os.path.getsize(path) // 1024} KB gz")
    stars = "\n".join(CIRCLE_RE.findall(svg))
    stars_svg = f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" width="{width}" height="{height}">\n{stars}\n</svg>'
    path = os.path.join(args.out_dir, f"{args.stem}-stars.svgz")
    write_gz(path, stars_svg)
    print(f"wrote {path}  ({stars.count('<circle')} stars)")
    print(f"land colours (night): ground {ground_fill}, water {water_fill}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
