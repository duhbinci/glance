#!/usr/bin/env python3
"""Cut the clock font out of Inter: one weight at display size, only what a clock shows.

    python scripts/clock_font.py Inter[opsz,wght].ttf android/ui/fonts/GlanceClock.ttf [--weight 600]

Inter is open source (SIL OFL, see fonts/Inter-LICENSE.txt). The cut is renamed because it is a
modified copy, with the figures set closer together and the colon
raised to the middle of the figures (most fonts leave it on the baseline).
"""

import argparse

from fontTools import subset
from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

NAME = "Glance Clock"


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("src")
    parser.add_argument("dst")
    parser.add_argument("--weight", type=int, default=600)
    args = parser.parse_args()
    font = instancer.instantiateVariableFont(TTFont(args.src), {"wght": args.weight, "opsz": 32})
    options = subset.Options()
    options.layout_features = []
    options.name_IDs = [0, 1, 2, 3, 4, 5, 6, 13, 14]
    cut = subset.Subsetter(options)
    cut.populate(text="0123456789:.- AMPamp")
    cut.subset(font)
    cmap, glyf, hmtx = font.getBestCmap(), font["glyf"], font["hmtx"]
    # The same narrow gap round every figure, so the time reads as one piece ("11" too).
    gap = round(font["head"].unitsPerEm * 0.034)
    # Outlines of their own, so moving one figure never moves a part another one shares.
    glyphs = font.getGlyphSet()
    own = {}
    for char in "0123456789:":
        parts, pen = DecomposingRecordingPen(glyphs), TTGlyphPen(None)
        glyphs[cmap[ord(char)]].draw(parts)
        parts.replay(pen)
        own[cmap[ord(char)]] = pen.glyph()
    for name, glyph in own.items():
        glyf[name] = glyph
        glyph.recalcBounds(glyf)
    height = glyf[cmap[ord("1")]].yMax
    for char in "0123456789:":
        name = cmap[ord(char)]
        glyph = glyf[name]
        lift = round((height - glyph.yMax - glyph.yMin) / 2) if char == ":" else 0
        glyph.coordinates.translate((gap - glyph.xMin, lift))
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
