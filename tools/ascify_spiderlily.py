"""Render spiderlily.jpg as ASCII art (headless port of Ascify-Art).

Faithful to Akascape/Ascify-Art `operation()` with default settings, minus the
GUI: https://github.com/Akascape/Ascify-Art

Defaults mirrored from ``ascify art/Ascify-Art.py``:
  charset textbox = "$@B%8&WM#*oahkbdpqwmZO0QLCJUYXzcvunxrjft/\\|()1{}[]?-_+~<>i!lI;:,\"^`'. "
  (reversed in code), scale=0.09, cell 10x18, font=load_default(),
  background=black, automatic colors on, saturation=1, brightness=1.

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

CHARSET = "$@B%8&WM#*oahkbdpqwmZO0QLCJUYXzcvunxrjft/\\|()1{}[]?-_+~<>i!lI;:,\"^`'. "[::-1]
INTERVAL = len(CHARSET) / 256

# Tight crop around the bloom + stem: the photo's top ~140px is empty black
# sky. Ascify-Art has no auto-crop, so this is the equivalent of cropping the
# source before importing. SCALE raised from the 0.09 default for denser detail.
CROP = (0, 140, 736, 736)
SCALE = 0.13


def get_char(h: int) -> str:
    return CHARSET[math.floor(h * INTERVAL)]


def main() -> None:
    from PIL import Image, ImageDraw, ImageFont

    im = Image.open(SRC).convert("RGB")
    im = im.crop(CROP)
    width, height = im.size
    im = im.resize(
        (int(SCALE * width), int(SCALE * height * (10 / 18))),
        Image.Resampling.NEAREST,
    )
    width, height = im.size
    print(f"grid: {width}x{height}, charset len: {len(CHARSET)}")

    fnt = ImageFont.load_default()
    out = Image.new("RGB", (10 * width, 18 * height), color="black")
    d = ImageDraw.Draw(out)

    lines = []
    for i in range(height):
        row = []
        for j in range(width):
            r, g, b = im.getpixel((j, i))
            h = int(r / 3 + g / 3 + b / 3)
            ch = get_char(h)
            d.text((j * 10, i * 18), ch, font=fnt, fill=(r, g, b))
            row.append(ch)
        lines.append("".join(row).rstrip())
    OUT_TXT.write_text("\n".join(lines) + "\n")
    out.save(OUT_PNG)
    print(f"wrote {OUT_TXT} ({OUT_TXT.stat().st_size} bytes)")
    print(f"wrote {OUT_PNG} ({OUT_PNG.stat().st_size} bytes)")


if __name__ == "__main__":
    main()
