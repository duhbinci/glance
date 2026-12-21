#!/usr/bin/env python3
"""Lift a 1600x720 page background's horizon so its subject clears the card row.

    python scripts/lift_horizon.py SRC.png DST.png --horizon 633 [--to 0.58] [--colors 128]

Page cards cover the bottom ~36% of a landscape page. Art drawn with its horizon near the
bottom edge (flat water or ground below it) loses its subject behind them. This extends the
bottom with the plain water/ground colour and crops the same height of empty sky off the top,
so the horizon row moves to `--to` of the height. Only use it on art whose bottom band is flat. Run make_blur.py
afterwards.
"""

import argparse
from pathlib import Path

from PIL import Image


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("src", type=Path)
    parser.add_argument("dst", type=Path)
    parser.add_argument("--horizon", type=int, required=True, help="horizon row in SRC")
    parser.add_argument("--to", type=float, default=0.58)
    parser.add_argument("--colors", type=int, default=128)
    args = parser.parse_args()

    image = Image.open(args.src).convert("RGB")
    width, height = image.size
    shift = args.horizon - round(args.to * height)
    if shift <= 0:
        raise SystemExit(f"horizon {args.horizon} is already above {args.to:.0%}")
    out = Image.new("RGB", (width, height))
    out.paste(image.crop((0, shift, width, height)), (0, 0))
    # Plain water/ground colour: the median of the bottom row, so a reflection that reaches
    # the bottom edge is not stretched into a vertical stripe.
    strip = image.crop((0, height - 1, width, height))
    bottom = sorted(strip.getpixel((x, 0)) for x in range(width))
    fill = bottom[len(bottom) // 2]
    out.paste(fill, (0, height - shift, width, height))
    out = out.quantize(colors=args.colors, method=Image.MEDIANCUT, dither=Image.NONE)
    args.dst.parent.mkdir(parents=True, exist_ok=True)
    out.save(args.dst, optimize=True)
    print(f"{args.dst} shift {shift}px, {args.dst.stat().st_size // 1024} KB")


if __name__ == "__main__":
    main()
