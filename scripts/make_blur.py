"""Make the small blurred copies of page backgrounds used by the frosted glass cards.

For every android/ui/bg-*.png (except World scenes, which have no cards) this writes
bg-*-blur.png: a 400x180 Gaussian-blurred copy that GlassCard stretches behind each card.
Run it again whenever page art changes, after scripts/process_bg.py.

    python scripts/make_blur.py [android/ui]
"""
import glob
import os
import sys

from PIL import Image, ImageFilter


def main() -> None:
    ui = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(__file__), "..", "android", "ui")
    for path in sorted(glob.glob(os.path.join(ui, "bg-*.png"))):
        name = os.path.basename(path)
        if name.endswith("-blur.png") or name.startswith("bg-world"):
            continue
        out = path[:-4] + "-blur.png"
        image = Image.open(path).convert("RGB")
        small = image.resize((400, 180), Image.LANCZOS).filter(ImageFilter.GaussianBlur(9))
        small.save(out, optimize=True)
        print(os.path.basename(out), os.path.getsize(out))


if __name__ == "__main__":
    main()
