#!/usr/bin/env python3
"""Trace a flat-illustration city skyline PNG into a compact SVG for a Glance scene.

The reference art is a flat night illustration: one plain sky colour, small star specks, then
clouds, a moon, mountains, buildings and water. This script

  1. finds the sky colour and makes sky pixels and isolated star specks transparent,
  2. traces everything else with vtracer (transparent pixels are skipped),
  3. writes one SVG: sky rectangle, stars as circles, then the traced shapes.

Setup (not needed for the app build): python -m venv v && v/bin/pip install vtracer pillow numpy scipy resvg_py

Usage: python scripts/trace_scene.py ref.png out.svg [--compare]
"""

import argparse
import io
import re
import sys

import numpy as np
import vtracer
from PIL import Image
from scipy import ndimage


def find_sky(rgb: np.ndarray) -> tuple[int, int, int]:
    """Median colour of the top rows: the plain sky."""
    top = rgb[: max(8, rgb.shape[0] // 8)].reshape(-1, 3)
    return tuple(int(v) for v in np.median(top, axis=0))


def split_stars(rgb: np.ndarray, sky, tol: int, max_area: int, horizon: int):
    """Returns (non-sky mask, star list). Stars are tiny isolated blobs above the horizon."""
    diff = np.abs(rgb.astype(int) - np.array(sky)).sum(axis=2)
    solid = diff > tol
    labels, count = ndimage.label(solid, structure=np.ones((3, 3)))
    stars = []
    keep = solid.copy()
    for index, sl in enumerate(ndimage.find_objects(labels), start=1):
        if sl is None:
            continue
        ys, xs = sl
        area = int((labels[sl] == index).sum())
        if area > max_area or ys.stop > horizon:
            continue
        mask = labels == index
        cy, cx = ndimage.center_of_mass(mask)
        colour = rgb[mask].mean(axis=0)
        stars.append((cx + 0.5, cy + 0.5, float(np.sqrt(area / np.pi)), tuple(int(c) for c in colour)))
        keep[mask] = False
    return keep, stars


def quantize(rgb: np.ndarray, colors: int, passes: int) -> np.ndarray:
    """Snaps the picture to a small flat palette and removes one-pixel blended edge colours.

    Anti-aliased edges blend two neighbouring colours; traced as they are, those blends become
    thin muddy shapes. A palette plus a majority filter hands every edge pixel to one neighbour.
    """
    from sklearn.cluster import MiniBatchKMeans

    h, w = rgb.shape[:2]
    flat = rgb.reshape(-1, 3).astype(np.float32)
    # Small saturated details (gold roofs, lit windows, flags) cover few pixels; weight them up
    # so the palette keeps them instead of merging them into the dominant blues.
    spread = flat.max(axis=1) - flat.min(axis=1)
    weight = 1.0 + 9.0 * (spread / 255.0) ** 2
    # Fit on a sample (large upscaled pictures have millions of pixels), then label everything.
    rng = np.random.default_rng(0)
    pick = rng.choice(len(flat), size=min(len(flat), 400_000), replace=False)
    model = MiniBatchKMeans(n_clusters=colors, n_init=3, random_state=0, batch_size=8192).fit(
        flat[pick], sample_weight=weight[pick]
    )
    labels = model.predict(flat).reshape(h, w)
    for _ in range(passes):
        votes = np.stack(
            [ndimage.uniform_filter((labels == k).astype(np.float32), size=3) for k in range(colors)]
        )
        labels = votes.argmax(axis=0)
    palette = np.clip(model.cluster_centers_.round(), 0, 255).astype(np.uint8)
    return palette[labels]


def trace(rgb: np.ndarray, keep: np.ndarray, args) -> list[str]:
    alpha = np.where(keep, 255, 0).astype(np.uint8)
    rgba = np.dstack([rgb.astype(np.uint8), alpha])
    h, w = keep.shape
    config = vtracer.Config(
        clustering="color-cluster",
        hierarchical="stacked",
        mode="spline",
        color_precision=8,
        max_colors=args.colors,
        layer_difference=args.layer_difference,
        filter_speckle=args.speckle,
        corner_threshold=60,
        length_threshold=4.0,
        max_iterations=10,
        splice_threshold=45,
        path_precision=args.precision,
    )
    svg = config.convert_pixels(rgba.tobytes(), w, h)
    return re.findall(r"<path .*?/>", svg, flags=re.S)


def build_svg(w: int, h: int, sky, stars, paths: list[str], upscale: int = 1) -> str:
    out = [f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}">']
    out.append(f'<rect width="{w}" height="{h}" fill="#{sky[0]:02x}{sky[1]:02x}{sky[2]:02x}"/>')
    for cx, cy, r, (red, green, blue) in stars:
        out.append(
            f'<circle cx="{cx:.1f}" cy="{cy:.1f}" r="{max(r, 0.7):.1f}" fill="#{red:02x}{green:02x}{blue:02x}"/>'
        )
    if upscale > 1:
        # The picture was traced at `upscale` times its size for smoother curves and finer detail.
        out.append(f'<g transform="scale({1 / upscale:g})">')
    out.extend(paths)
    if upscale > 1:
        out.append("</g>")
    out.append("</svg>")
    return "\n".join(out)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("src")
    parser.add_argument("dst")
    parser.add_argument("--upscale", type=int, default=1, help="trace at this many times the size (sharper detail, larger SVG)")
    parser.add_argument("--palette", type=int, default=0, help="snap to this many colours before tracing (0 = off)")
    parser.add_argument("--passes", type=int, default=1, help="majority-filter passes after snapping")
    parser.add_argument("--colors", type=int, default=32)
    parser.add_argument("--layer-difference", type=int, default=10)
    parser.add_argument("--speckle", type=int, default=6)
    parser.add_argument("--precision", type=int, default=1)
    parser.add_argument("--sky-tol", type=int, default=18)
    parser.add_argument("--star-area", type=int, default=60)
    parser.add_argument("--horizon", type=float, default=0.62, help="stars only above this fraction of the height")
    parser.add_argument("--compare", action="store_true", help="render the SVG and print the mean error")
    args = parser.parse_args()

    rgb = np.asarray(Image.open(args.src).convert("RGB"))
    h, w = rgb.shape[:2]
    sky = find_sky(rgb)
    keep, stars = split_stars(rgb, sky, args.sky_tol, args.star_area, int(h * args.horizon))
    big, big_keep = rgb, keep
    if args.upscale > 1:
        u = args.upscale
        big = np.asarray(Image.fromarray(rgb).resize((w * u, h * u), Image.LANCZOS))
        big_keep = np.kron(keep, np.ones((u, u), dtype=bool))
    flat = quantize(big, args.palette, args.passes) if args.palette else big
    paths = trace(flat, big_keep, args)
    svg = build_svg(w, h, sky, stars, paths, args.upscale)
    with open(args.dst, "w", encoding="utf8") as handle:
        handle.write(svg)
    print(f"sky #{sky[0]:02x}{sky[1]:02x}{sky[2]:02x}  stars {len(stars)}  paths {len(paths)}  {len(svg) // 1024} KB")

    if args.compare:
        import resvg_py

        png = bytes(resvg_py.svg_to_bytes(svg_string=svg))
        rendered = Image.open(io.BytesIO(png)).convert("RGB").resize((w, h))
        error = np.abs(np.asarray(rendered, dtype=int) - rgb.astype(int)).mean()
        rendered.save(args.dst.rsplit(".", 1)[0] + ".render.png")
        print(f"mean abs error vs source: {error:.2f} / 255")
    return 0


if __name__ == "__main__":
    sys.exit(main())
