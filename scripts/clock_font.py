#!/usr/bin/env python3
"""Cut the clock font out of Outfit: one weight, only what a clock shows.

    python scripts/clock_font.py Outfit[wght].ttf android/ui/fonts/GlanceClock.ttf [--weight 500]

Outfit is open source (SIL OFL, see fonts/Outfit-LICENSE.txt). The cut is renamed because it is a
modified copy, with the figures set closer together.
"""

import argparse

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

NAME = "Glance Clock"


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("src")
    parser.add_argument("dst")
    parser.add_argument("--weight", type=int, default=500)
    args = parser.parse_args()
    font = instancer.instantiateVariableFont(TTFont(args.src), {"wght": args.weight})
    options = subset.Options()
    options.layout_features = []
    options.name_IDs = [0, 1, 2, 3, 4, 5, 6, 13, 14]
    cut = subset.Subsetter(options)
    cut.populate(text="0123456789:.- AMPamp")
    cut.subset(font)
    cmap, glyf, hmtx = font.getBestCmap(), font["glyf"], font["hmtx"]
    # The same narrow gap round every figure, so the time reads as one piece ("11" too).
    gap = round(font["head"].unitsPerEm * 0.026)
    for char in "0123456789:":
        name = cmap[ord(char)]
        glyph = glyf[name]
        glyph.coordinates.translate((gap - glyph.xMin, 0))
        glyph.recalcBounds(glyf)
        hmtx[name] = (glyph.xMax + gap, glyph.xMin)
    for record in font["name"].names:
        if record.nameID in (1, 4):
            record.string = NAME
        elif record.nameID == 2:
            record.string = "Regular"
        elif record.nameID in (3, 6):
            record.string = "GlanceClock-Regular"
    font["OS/2"].usWeightClass = 400
    font.save(args.dst)


if __name__ == "__main__":
    main()
