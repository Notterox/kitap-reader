"""Renders assets/icon/kitap.svg into the app's icon files.

    python scripts/make_icon.py

Writes assets/icon/kitap.ico (every Windows icon size, each rendered from the
SVG rather than scaled down from a big bitmap) and assets/icon/kitap-256.png
(the window icon). Needs `resvg` on PATH and Pillow.
"""
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from PIL import Image

ICON_DIR = Path(__file__).resolve().parent.parent / "assets" / "icon"
SVG = ICON_DIR / "kitap.svg"
SIZES = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]


def main() -> None:
    if not shutil.which("resvg"):
        sys.exit("resvg not found on PATH (https://github.com/linebender/resvg)")
    with tempfile.TemporaryDirectory() as tmp:
        images = []
        for size in SIZES:
            png = Path(tmp) / f"{size}.png"
            subprocess.run(["resvg", "-w", str(size), "-h", str(size), str(SVG), str(png)], check=True)
            images.append(Image.open(png).convert("RGBA"))
        largest = images[-1]
        largest.save(ICON_DIR / "kitap-256.png", optimize=True)
        # Pillow picks the appended image of matching size for each entry.
        largest.save(ICON_DIR / "kitap.ico", format="ICO", sizes=[(s, s) for s in SIZES], append_images=images[:-1])
    print("wrote", ICON_DIR / "kitap.ico", "and", ICON_DIR / "kitap-256.png")


if __name__ == "__main__":
    main()
