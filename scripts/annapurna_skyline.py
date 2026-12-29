#!/usr/bin/env python3
"""Print the Annapurna skyline seen from Pokhara, as drawn on the Music page.

    python scripts/annapurna_skyline.py DEM_DIR

DEM_DIR holds N28E083.hgt.gz and N28E084.hgt.gz (one arc-second elevation tiles, from
https://s3.amazonaws.com/elevation-tiles-prod/skadi/N28/). For every direction from Annapurna
South to Lamjung Himal it finds the steepest sight line to the high peaks, and to the
foothills. Heights are scaled to 0..1, so the peaks look taller than they do in life.
Paste the output into `Ridge` and `Foothills` in android/ui/music.slint.
"""

import array
import gzip
import math
import sys

LAT, LON = 28.215, 83.965  # Pokhara
WEST, EAST = -34.0, 42.0  # degrees from north
EARTH = 6_371_000 / (1 - 0.13)  # radius in metres, allowing for refraction


def load(folder):
    tiles = {}
    for lon in (83, 84):
        cells = array.array("h", gzip.open(f"{folder}/N28E0{lon}.hgt.gz").read())
        if sys.byteorder == "little":
            cells.byteswap()
        tiles[lon] = (cells, math.isqrt(len(cells)))
    return tiles


def elevation(tiles, lat, lon):
    if int(lon) not in tiles or not 28 <= lat < 29:
        return 0
    cells, size = tiles[int(lon)]
    row = round((29 - lat) * (size - 1))
    return max(cells[row * size + round((lon - int(lon)) * (size - 1))], 0)


def skyline(tiles, steps, near, far):
    """Highest angle in each of `steps` + 1 directions, looking `near` to `far` km away."""
    eye = elevation(tiles, LAT, LON) + 30
    across = 111.2 * math.cos(math.radians(LAT))
    angles = []
    for step in range(steps + 1):
        best = 0.0
        # Several sight lines per step, so that no summit falls between two of them.
        for part in range(-3, 4):
            bearing = math.radians(WEST + (EAST - WEST) * (step + part / 7) / steps)
            for hop in range(int((far - near) / 0.08)):
                km = near + hop * 0.08
                height = elevation(
                    tiles, LAT + km * math.cos(bearing) / 111.2, LON + km * math.sin(bearing) / across
                )
                drop = (km * 1000) ** 2 / (2 * EARTH)
                best = max(best, (height - eye - drop) / (km * 1000))
        angles.append(best)
    return angles


def scaled(angles, floor):
    low, high = min(angles), max(angles)
    return [round(floor + (1 - floor) * (a - low) / (high - low), 3) for a in angles]


if __name__ == "__main__":
    dem = load(sys.argv[1])
    print("crest", scaled(skyline(dem, 120, 15, 60), 0.42))
    print("hills", scaled(skyline(dem, 40, 1, 14), 0.45))
