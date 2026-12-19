#!/usr/bin/env python3
"""Writes horizon_font.h: printable ASCII from the repository's Geist Medium (SIL OFL 1.1), one bit
a pixel, for horizon_screen.c. Needs Pillow; run it only to change the size."""
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

SIZE, HEIGHT = 28, 36
here = Path(__file__).resolve().parent
font = ImageFont.truetype(here / "../../crates/horizon-theme/fonts/Geist-Medium.ttf", SIZE)
widths, rows = [], []
for code in range(32, 127):
    image = Image.new("L", (32, HEIGHT))
    ImageDraw.Draw(image).text((1, 0), chr(code), font=font, fill=255)
    widths.append(min(32, round(font.getlength(chr(code))) + 1))
    pixels = image.load()
    rows.append([sum((pixels[x, y] > 110) << x for x in range(32)) for y in range(HEIGHT)])
out = ["// Made by make_font.py from Geist Medium (SIL OFL 1.1). Bit 0 is the leftmost pixel.",
       "#include <stdint.h>", f"#define FONT_HEIGHT {HEIGHT}",
       "static const uint8_t font_widths[95] = {" + ",".join(map(str, widths)) + "};",
       f"static const uint32_t font_rows[95][{HEIGHT}] = {{"]
out += ["{" + ",".join(f"{r:#x}" if r else "0" for r in glyph) + "}," for glyph in rows]
(here / "horizon_font.h").write_text("\n".join(out + ["};", ""]))
