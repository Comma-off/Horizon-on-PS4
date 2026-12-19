#!/usr/bin/env python3
"""Draws Horizon-on-PS4's logo as SVG: python3 ps4/branding/make_logo.py

Everything is rectangles, the lettering included, so no font is needed. PNGs come from
rsvg-convert: rsvg-convert -w 512 ps4/branding/logo.svg -o ps4/branding/logo.png
The console icon, opaque 24-bit RGB as the PS4 wants:
    rsvg-convert -w 512 ps4/branding/icon0.svg | magick - -alpha off -strip PNG24:ps4/sce_sys/icon0.png
"""
from pathlib import Path

OUT = Path(__file__).resolve().parent
TILE = ("#0b5c5a", "#07302f")
LEGS = "#f3fff6"
LINE = "#ff6b4a"
# The legs' reflection under the line: (top, height, sideways shift, colour).
RIPPLES = [(296, 32, 0, "#9fe8cf"), (340, 24, 10, "#62c7ac"),
           (376, 18, -8, "#3a9d88"), (406, 12, 6, "#237468")]
FONT = {
    "H": "10001 10001 10001 11111 10001 10001 10001",
    "O": "01110 10001 10001 10001 10001 10001 01110",
    "R": "11110 10001 10001 11110 10100 10010 10001",
    "I": "111 010 010 010 010 010 111",
    "Z": "11111 00001 00010 00100 01000 10000 11111",
    "N": "10001 11001 10101 10101 10011 10001 10001",
    "P": "11110 10001 10001 11110 10000 10000 10000",
    "S": "01111 10000 10000 01110 00001 00001 11110",
    "4": "00010 00110 01010 10010 11111 00010 00010",
    " ": "000 000 000 000 000 000 000",
}


def rect(x, y, w, h, fill, rx=0):
    r = f' rx="{rx}"' if rx else ""
    return f'<rect x="{x:g}" y="{y:g}" width="{w:g}" height="{h:g}"{r} fill="{fill}"/>'


def mark(radius=104):
    """The 512 x 512 tile: an H whose crossbar is the horizon, its legs rippling in water below."""
    parts = [
        '<defs><linearGradient id="tile" x1="0" y1="0" x2="0" y2="1">'
        f'<stop offset="0" stop-color="{TILE[0]}"/><stop offset="1" stop-color="{TILE[1]}"/>'
        "</linearGradient></defs>",
        f'<rect width="512" height="512" rx="{radius}" fill="url(#tile)"/>',
    ]
    for x in (136, 304):
        parts.append(rect(x, 92, 72, 148, LEGS))
        parts += [rect(x + dx, y, 72, h, colour) for y, h, dx, colour in RIPPLES]
    parts.append(rect(56, 240, 400, 40, LINE))
    return "".join(parts)


def text(string, x, y, cell, fill):
    parts = []
    for char in string:
        rows = FONT[char].split()
        for r, row in enumerate(rows):
            c = 0
            while c < len(row):
                run = len(row[c:]) - len(row[c:].lstrip("1"))
                if run:
                    parts.append(rect(x + c * cell, y + r * cell, run * cell, cell, fill))
                c += run or 1
        x += (len(rows[0]) + 1) * cell
    return "".join(parts), x - cell


def svg(width, height, body, label):
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width:g} {height:g}" '
            f'width="{width:g}" height="{height:g}" shape-rendering="geometricPrecision" '
            f'role="img" aria-label="{label}"><title>{label}</title>{body}</svg>\n')


def main():
    (OUT / "logo.svg").write_text(svg(512, 512, mark(), "Horizon on PS4"))
    # The console's home screen icon has no transparency, so its tile fills the square.
    (OUT / "icon0.svg").write_text(svg(512, 512, mark(radius=0), "Horizon on PS4"))
    for theme, ink, accent in (("dark", "#f3fff6", "#ff8466"), ("light", "#07302f", "#c8432a")):
        name, right = text("HORIZON", 272, 48, 14, ink)
        sub, _ = text("ON PS4", 272, 168, 6, accent)
        tile = f'<g transform="scale(.46875)">{mark()}</g>'
        (OUT / f"wordmark-{theme}.svg").write_text(
            svg(right + 8, 240, tile + name + sub, "Horizon on PS4"))


if __name__ == "__main__":
    main()
