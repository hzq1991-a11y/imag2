"""Rebuild the checked-in Windows icon with PyMuPDF and Pillow."""

from pathlib import Path

import pymupdf
from PIL import Image


ROOT = Path(__file__).resolve().parents[1]
ICON = ROOT / "apps/desktop/imag2.ico"
SIZES = [(n, n) for n in (16, 20, 24, 32, 40, 48, 64, 96, 128, 256)]

with pymupdf.open(ROOT / "flux-operator.svg") as doc:
    page = doc[0]
    scale = 1024 / page.rect.width
    pixels = page.get_pixmap(matrix=pymupdf.Matrix(scale, scale), alpha=True)
    # MuPDF returns premultiplied alpha. Convert before resampling the edges.
    source = Image.frombytes("RGBa", (pixels.width, pixels.height), pixels.samples)
    source.convert("RGBA").save(ICON, sizes=SIZES)

with Image.open(ICON) as icon:
    assert icon.ico.sizes() == set(SIZES)
    for size in SIZES:
        assert icon.ico.getimage(size).getchannel("A").getextrema() == (0, 255)
print(f"Generated {ICON.name} with {len(SIZES)} sizes ({ICON.stat().st_size} bytes)")
