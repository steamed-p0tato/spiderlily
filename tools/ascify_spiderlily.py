"""Render spiderlily.jpg as ASCII art (headless port of Ascify-Art).

Faithful to Akascape/Ascify-Art `operation()`:
https://github.com/Akascape/Ascify-Art — brightness is averaged per pixel
(h = r/3 + g/3 + b/3) and mapped through the Characters-box ramp.

Settings used (all available in the app's UI):
  Characters box: a short 10-level ramp ` .:-=+*#%@` instead of the noisy
                  70-char default — the photo is nearly duotone (red on
                  black), so fewer levels give solid shapes, not speckle.
  Crop:           top ~140px of empty black sky removed (same as cropping
                  the source before importing).
  Scale slider:   0.13  ->  95x43 grid.
  Brightness:     near-black (h < 18) forced to background to kill JPEG
                  noise, reds (h 18..140) stretched to the full ramp —
                  equivalent of the app's Brightness slider + a clean source.
  Font tab:       DejaVu Sans Mono 15pt (any font can be loaded in-app).

Usage:  python3 tools/ascify_spiderlily.py
Writes: assets/spiderlily-ascii.txt  (plain text, for the README block)
        assets/spiderlily-ascii.png  (colored render, like Ascify-Art preview)
"""
import math
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
SRC = REPO / "spiderlily.jpg"
OUT_TXT = REPO / "assets" / "spiderlily-ascii.txt"
OUT_PNG = REPO / "assets" / "spiderlily-ascii.png"

RAMP = " .:-=+*#%@"
CROP = (0, 140, 736, 736)
SCALE = 0.13
CELL = (10, 18)


def level(h: int) -> int:
    """Map pixel brightness to a ramp index (background cleanup + stretch)."""
    if h < 18:
        return 0
    return max(0, min(255, int((h - 18) * 255 / (140 - 18))))


def get_char(h: int) -> str:
    n = len(RAMP)
    return RAMP[min(n - 1, level(h) * n // 256)]


def load_font():
    from PIL import ImageFont

    for candidate in (
        "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    ):
        try:
            return ImageFont.truetype(candidate, 15)
        except OSError:
            continue
    return ImageFont.load_default()


def main() -> None:
    from PIL import Image, ImageDraw

    im = Image.open(SRC).convert("RGB").crop(CROP)
    width, height = im.size
    im = im.resize(
        (int(SCALE * width), int(SCALE * height * (CELL[0] / CELL[1]))),
        Image.Resampling.NEAREST,
    )
    width, height = im.size
    print(f"grid: {width}x{height}, ramp len: {len(RAMP)}")

    fnt = load_font()
    out = Image.new("RGB", (CELL[0] * width, CELL[1] * height), color="black")
    d = ImageDraw.Draw(out)

    lines = []
    for i in range(height):
        row = []
        for j in range(width):
            r, g, b = im.getpixel((j, i))
            ch = get_char(int(r / 3 + g / 3 + b / 3))
            d.text((j * CELL[0], i * CELL[1]), ch, font=fnt, fill=(r, g, b))
            row.append(ch)
        lines.append("".join(row).rstrip())
    OUT_TXT.write_text("\n".join(lines) + "\n")
    out.save(OUT_PNG)
    print(f"wrote {OUT_TXT} ({OUT_TXT.stat().st_size} bytes)")
    print(f"wrote {OUT_PNG} ({OUT_PNG.stat().st_size} bytes)")


if __name__ == "__main__":
    main()
