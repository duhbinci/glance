#!/usr/bin/env python3
"""Turn a generated page background into an APK-sized PNG.

    python scripts/process_bg.py SRC.png DST.png [--size 1600x720] [--colors 64]

The source is resized to cover WxH (anchored to the bottom, so the artwork band is kept and
the empty sky is what gets cropped), then colour-quantized. Flat illustrations stay sharp at
64-96 colours and shrink from ~1 MB to a few hundred KB.
"""

import argparse
from pathlib import Path

from PIL import Image


def cover(image: Image.Image, width: int, height: int) -> Image.Image:
    scale = max(width / image.width, height / image.height)
    resized = image.resize(
        (round(image.width * scale), round(image.height * scale)), Image.LANCZOS
    )
    left = (resized.width - width) // 2
    top = resized.height - height  # keep the bottom, crop sky
    return resized.crop((left, top, left + width, top + height))


def flatten_sky(image: Image.Image, until: float) -> Image.Image:
    """Replaces the sky (rows above `until` of the height) with a smooth vertical gradient.

    Generated skies carry faint banding and seams. The left strip never holds artwork, so its
    row means, smoothed, give a clean gradient to paint across the full width.
    """
    import numpy as np

    array = np.asarray(image).astype(float)
    height = array.shape[0]
    stop = int(height * until)
    strip = array[:stop, : max(8, array.shape[1] // 12)]
    rows = strip.mean(axis=1)
    window = max(9, height // 14)
    kernel = np.ones(window) / window
    padded = np.pad(rows, ((window // 2, window // 2), (0, 0)), mode="edge")
    smooth = np.stack(
        [np.convolve(padded[:, channel], kernel, mode="valid")[: stop] for channel in range(3)],
        axis=1,
    )
    array[:stop] = smooth[:, None, :]
    return Image.fromarray(array.round().clip(0, 255).astype("uint8"))


# Sky gradient (top, horizon) and tint (multiply, add) for each derived time of day. "day" keeps
# the generated colours untouched.
PHASES = {
    "dawn": ((154, 136, 208), (246, 207, 220), (0.98, 0.84, 0.98), (14, 2, 16)),
    "dusk": ((232, 160, 107), (253, 230, 166), (1.0, 0.80, 0.62), (22, 6, -8)),
    "night": ((19, 31, 56), (29, 44, 78), (0.30, 0.37, 0.58), (6, 10, 26)),
}


def recolor(image: Image.Image, phase: str, sky_until: float) -> Image.Image:
    """Derives a time-of-day variant from the day art: new sky, tinted artwork, night stars."""
    import numpy as np

    top, horizon, mul, add = PHASES[phase]
    array = np.asarray(image).astype(float)
    height, width = array.shape[:2]
    stop = int(height * sky_until)
    # Day sky colour per row, taken from the artwork-free left strip.
    strip = array[:, : max(8, width // 12)].mean(axis=1)
    strip[stop:] = strip[stop - 1]
    # Pixels close to the sky colour of their row are sky, even below `stop` between hills.
    distance = np.abs(array - strip[:, None, :]).sum(axis=2)
    sky = distance < 24
    sky[:stop] = True
    fraction = np.clip(np.arange(height) / max(1, stop), 0, 1)[:, None]
    new_sky = np.array(top)[None, :] * (1 - fraction) + np.array(horizon)[None, :] * fraction
    tinted = np.clip(array * np.array(mul) + np.array(add), 0, 255)
    out = np.where(sky[:, :, None], new_sky[:, None, :], tinted)
    if phase == "night":
        rng = np.random.default_rng(7)
        for _ in range(70):
            x = int(rng.integers(0, width))
            y = int(rng.integers(0, int(stop * 0.85)))
            size = int(rng.choice([1, 1, 2]))
            out[y : y + size, x : x + size] = (232, 238, 250)
    return Image.fromarray(out.round().clip(0, 255).astype("uint8"))


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("src", type=Path)
    parser.add_argument("dst", type=Path)
    parser.add_argument("--size", default="1600x720")
    parser.add_argument("--colors", type=int, default=64)
    parser.add_argument(
        "--flatten-sky",
        type=float,
        default=0.0,
        help="fraction of the height (from the top) to repaint as a clean gradient",
    )
    parser.add_argument(
        "--phase",
        choices=["day", *PHASES],
        default="day",
        help="derive this time of day from the (day) source art",
    )
    args = parser.parse_args()

    width, height = (int(part) for part in args.size.lower().split("x"))
    image = Image.open(args.src).convert("RGB")
    image = cover(image, width, height)
    if args.flatten_sky > 0:
        image = flatten_sky(image, args.flatten_sky)
    if args.phase != "day":
        image = recolor(image, args.phase, args.flatten_sky or 0.68)
    image = image.quantize(colors=args.colors, method=Image.MEDIANCUT, dither=Image.NONE)
    args.dst.parent.mkdir(parents=True, exist_ok=True)
    image.save(args.dst, optimize=True)
    print(f"{args.dst} {args.dst.stat().st_size // 1024} KB")


if __name__ == "__main__":
    main()
