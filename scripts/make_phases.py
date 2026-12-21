#!/usr/bin/env python3
"""Make the day/dawn/dusk/night page backgrounds from one generated day illustration.

    python scripts/make_phases.py SRC.png PAGE [--out android/ui] [--colors 128] [--only night]

Writes bg-PAGE-day.png, bg-PAGE-dawn.png, bg-PAGE-dusk.png and bg-PAGE-night.png at 1600x720.

Other phases are a colour grade of the whole frame plus a vertical sky-colour wash, so no
shape is repainted (generated art has pale mountains too close to the sky colour for a clean
cut). The sky region, grown down from the top edge into neighbours of nearly the same colour,
is used only to keep night stars off the artwork. Run make_blur.py afterwards.
"""

import argparse
from pathlib import Path

import numpy as np
from PIL import Image, ImageFilter

from process_bg import cover

# Sky gradient (top, horizon) and tint (multiply, add) for each time of day.
PHASES = {
    "dawn": ((150, 134, 206), (246, 207, 220), (0.98, 0.86, 0.98), (14, 2, 16)),
    "dusk": ((226, 150, 104), (253, 226, 168), (1.0, 0.82, 0.66), (20, 4, -6)),
    "night": ((14, 22, 44), (32, 48, 88), (0.34, 0.40, 0.62), (4, 8, 24)),
}


def sky_mask(image: Image.Image, tolerance: float = 9.0) -> np.ndarray:
    """Boolean mask (full size) of the sky region connected to the top edge."""
    small = image.resize((400, 180), Image.BILINEAR).filter(ImageFilter.GaussianBlur(0.6))
    a = np.asarray(small).astype(float)
    h, w = a.shape[:2]
    mask = np.zeros((h, w), bool)
    mask[0] = True
    # Colour step to each neighbour; a pixel joins when the step from a sky neighbour is small.
    down = np.abs(a[1:] - a[:-1]).sum(axis=2) < tolerance
    right = np.abs(a[:, 1:] - a[:, :-1]).sum(axis=2) < tolerance
    for _ in range(h * 3):
        grown = mask.copy()
        grown[1:] |= mask[:-1] & down
        grown[:-1] |= mask[1:] & down
        grown[:, 1:] |= mask[:, :-1] & right
        grown[:, :-1] |= mask[:, 1:] & right
        if (grown == mask).all():
            break
        mask = grown
    big = Image.fromarray((mask * 255).astype("uint8")).resize(image.size, Image.BILINEAR)
    return np.asarray(big) > 127


def recolor(image: Image.Image, phase: str, sky: np.ndarray) -> Image.Image:
    """Grades the whole frame; the sky mask is used only to place stars.

    No pixel is replaced, so no shape can be lost or outlined: a colour tint for the time of
    day, then a vertical wash toward the phase's sky colours that is strongest at the top and
    gone by 60% of the height.
    """
    top, horizon, mul, add = PHASES[phase]
    a = np.asarray(image).astype(float)
    h, w = a.shape[:2]
    bottom = int(h * 0.6)
    t = np.clip(np.arange(h) / bottom, 0, 1)[:, None]
    gradient = np.array(top)[None] * (1 - t) + np.array(horizon)[None] * t
    tinted = np.clip(a * np.array(mul) + np.array(add), 0, 255)
    strength = 0.75 if phase == "night" else 0.6
    weight = (strength * (1 - t) ** 1.4)[:, :, None]
    out = tinted * (1 - weight) + gradient[:, None, :] * weight
    if phase == "night":
        rng = np.random.default_rng(7)
        for _ in range(90):
            x, y = int(rng.integers(0, w)), int(rng.integers(0, max(1, int(bottom * 0.8))))
            if sky[y, x]:
                size = int(rng.choice([1, 1, 2]))
                out[y : y + size, x : x + size] = (226, 234, 250)
    return Image.fromarray(out.round().clip(0, 255).astype("uint8"))


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("src", type=Path)
    parser.add_argument("page")
    parser.add_argument("--out", type=Path, default=Path("android/ui"))
    parser.add_argument("--colors", type=int, default=128)
    parser.add_argument("--only", choices=["day", *PHASES])
    parser.add_argument("--tolerance", type=float, default=9.0)
    args = parser.parse_args()

    image = cover(Image.open(args.src).convert("RGB"), 1600, 720)
    sky = sky_mask(image, args.tolerance)
    sky &= np.arange(720)[:, None] < 720 * 0.4  # stars only high in open sky
    args.out.mkdir(parents=True, exist_ok=True)
    for phase in [args.only] if args.only else ["day", *PHASES]:
        frame = image if phase == "day" else recolor(image, phase, sky)
        frame = frame.quantize(colors=args.colors, method=Image.MEDIANCUT, dither=Image.NONE)
        dst = args.out / f"bg-{args.page}-{phase}.png"
        frame.save(dst, optimize=True)
        print(f"{dst} {dst.stat().st_size // 1024} KB")


if __name__ == "__main__":
    main()
