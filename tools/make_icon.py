#!/usr/bin/env python3
"""Build the macOS app icon from a square artwork.

The source is already the finished composition: a black square with the blue
tile inset. It is scaled to 1024 and clipped with a tight continuous corner
(superellipse, exponent 6.5, ~10% of the side). The black frame keeps the
artwork's own inner tile and gets the slight rounding of the reference icon.

Usage: python3 tools/make_icon.py [source.png]
Writes into app/src-tauri/icons and rebuilds icon.icns with iconutil.
"""
from __future__ import annotations

import shutil
import subprocess
import sys
from pathlib import Path

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
ICONS = ROOT / "app" / "src-tauri" / "icons"
DEFAULT_SRC = ICONS / "icon-source.png"

CANVAS = 1024
CORNER_N = 6.5  # superellipse exponent; ~0.10 of the side: the black frame, not the tile


def continuous_corner(size: int, n: float = CORNER_N) -> Image.Image:
    """Antialiased squircle mask: |x|^n + |y|^n <= 1, supersampled 4x."""
    s = size * 4
    u = (np.arange(s, dtype=np.float32) + 0.5) / s * 2.0 - 1.0
    x, y = np.meshgrid(u, u)
    inside = (np.abs(x) ** n + np.abs(y) ** n) <= 1.0
    mask = Image.fromarray((inside * 255).astype(np.uint8), "L")
    return mask.resize((size, size), Image.LANCZOS)


def build(src: Path) -> Image.Image:
    art = Image.open(src).convert("RGB").resize((CANVAS, CANVAS), Image.LANCZOS)
    icon = Image.new("RGBA", (CANVAS, CANVAS), (0, 0, 0, 0))
    icon.paste(art, (0, 0), continuous_corner(CANVAS))
    return icon


def write_png(icon: Image.Image, size: int, path: Path) -> None:
    icon.resize((size, size), Image.LANCZOS).save(path)
    print(f"  {path.relative_to(ROOT)}  {size}x{size}")


def main() -> None:
    src = Path(sys.argv[1]) if len(sys.argv) > 1 else DEFAULT_SRC
    if not src.is_file():
        raise SystemExit(f"source not found: {src}")

    icon = build(src)
    write_png(icon, CANVAS, ICONS / "icon.png")
    write_png(icon, 512, ICONS / "icon-512.png")
    write_png(icon, 256, ICONS / "128x128@2x.png")
    write_png(icon, 128, ICONS / "128x128.png")
    write_png(icon, 32, ICONS / "32x32.png")

    iconset = ICONS / "icon.iconset"
    if iconset.exists():
        shutil.rmtree(iconset)
    iconset.mkdir()
    for size in (16, 32, 128, 256, 512):
        write_png(icon, size, iconset / f"icon_{size}x{size}.png")
        write_png(icon, size * 2, iconset / f"icon_{size}x{size}@2x.png")

    icns = ICONS / "icon.icns"
    subprocess.run(["iconutil", "-c", "icns", str(iconset), "-o", str(icns)], check=True)
    shutil.rmtree(iconset)
    print(f"  {icns.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
