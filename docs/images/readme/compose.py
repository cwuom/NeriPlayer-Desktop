#!/usr/bin/env python3
"""Compose the README screenshots and the banner.

    python3 docs/images/readme/compose.py <screenshots directory> <Android readme-banner.svg>

The screenshots are real screens of the browser preview (src/dev/browserPreview.ts) with the demo songs
of the Android README, 1280x880 at 2x, named home-zh.png, playlist-dark-zh.png, player-zh.png, and so on.
The mascot and the lettering of the banner come from the Android repository. The script needs Pillow.
"""
import re
import sys
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageFilter

OUT = Path(__file__).resolve().parent
EDGE = (128, 128, 140, 110)  # readable on GitHub's light and dark pages


def rounded(image, radius):
    """Round the corners and draw a hairline edge, four times oversampled."""
    image, scale = image.convert("RGBA"), 4
    size = (image.width * scale, image.height * scale)
    box = (0, 0, size[0] - 1, size[1] - 1)
    mask = Image.new("L", size, 0)
    ImageDraw.Draw(mask).rounded_rectangle(box, radius * scale, fill=255)
    edge = Image.new("RGBA", size, EDGE[:3] + (0,))
    ImageDraw.Draw(edge).rounded_rectangle(box, radius * scale, outline=EDGE, width=2 * scale)
    image.putalpha(ImageChops.multiply(image.getchannel("A"), mask.resize(image.size, Image.LANCZOS)))
    image.alpha_composite(edge.resize(image.size, Image.LANCZOS))
    return image


def shot(source, name, width, crop=(0, 0, 1, 1), radius=20):
    """One screenshot, cropped to (left, top, right, bottom) fractions and scaled to a width."""
    image = Image.open(source / f"{name}.png").convert("RGB")
    left, top, right, bottom = (round(f * side) for f, side in zip(crop, image.size * 2))
    image = image.crop((left, top, right, bottom))
    return rounded(image.resize((width, round(image.height * width / image.width)), Image.LANCZOS), radius)


def save(image, name):
    path = OUT / f"{name}.webp"
    image.save(path, quality=84, alpha_quality=90, method=6)
    print(f"{path.name}: {image.width}x{image.height}, {path.stat().st_size // 1024} KB")


def drop(canvas, image, at):
    """Lay a window on the canvas with a soft shadow, so overlapping windows stay apart."""
    shadow = Image.new("RGBA", canvas.size, (0, 0, 0, 0))
    ImageDraw.Draw(shadow).rounded_rectangle((at[0], at[1] + 14, at[0] + image.width, at[1] + 14 + image.height), 26, fill=(8, 8, 16, 120))
    canvas.alpha_composite(shadow.filter(ImageFilter.GaussianBlur(26)))
    canvas.alpha_composite(image, at)


def hero(source, lang):
    """The home page with the player in front of it."""
    canvas = Image.new("RGBA", (2000, 1240), (0, 0, 0, 0))
    drop(canvas, shot(source, f"home-{lang}", 1500, radius=24), (40, 30))
    drop(canvas, shot(source, f"player-{lang}", 1060, radius=20), (900, 460))
    save(canvas, f"hero-{lang}")


def row(images, gap, name):
    canvas = Image.new("RGBA", (sum(i.width for i in images) + gap * (len(images) - 1), max(i.height for i in images)), (0, 0, 0, 0))
    x = 0
    for image in images:
        canvas.alpha_composite(image, (x, (canvas.height - image.height) // 2))
        x += image.width + gap
    save(canvas, name)


WINDOW = '''<g id="desktop" fill="none" stroke="#222222" stroke-width="7" stroke-linecap="round">
      <rect x="566" y="52" width="1040" height="620" rx="34" fill="#fefefe" />
      <path d="M566 116 H1606" />
    </g>
    <g fill="#222222"><circle cx="606" cy="85" r="9" /><circle cx="636" cy="85" r="9" /><circle cx="666" cy="85" r="9" /></g>
    <g id="playbar" fill="#222222"><path d="M618 624 H1366" stroke="#d9d9d9" stroke-width="8" stroke-linecap="round" /><path d="M618 624 H934" stroke="#222222" stroke-width="8" stroke-linecap="round" /><circle cx="934" cy="624" r="13" />
      <path d="M1440 609 v30 l-22 -15 z" /><rect x="1408" y="609" width="6" height="30" rx="2" /><rect x="1468" y="607" width="9" height="34" rx="3" /><rect x="1485" y="607" width="9" height="34" rx="3" /><path d="M1522 609 v30 l22 -15 z" /><rect x="1548" y="609" width="6" height="30" rx="2" />
    </g>'''


def banner(android):
    """The mascot and lettering of the Android banner, shown inside a desktop window with a play bar."""
    text = Path(android).read_text(encoding="utf-8")
    head, body = text.split('<g id="mascot"', 1)
    drawing, tail = body.rsplit("  </g>\n</svg>", 1)
    drawing = f'<g id="mascot"{drawing}'
    text = f'{head}{WINDOW}\n    <g transform="translate(282 93) scale(0.73)">\n    {drawing}    </g>\n  </g>\n</svg>{tail}'
    text = text.replace("NeriPlayer — Modern Music Player", "NeriPlayer Desktop")
    text = re.sub(r'(<desc id="desc">).*?(</desc>)', r"\1Monochrome banner: the NeriPlayer mascot, cat, and lettering inside a desktop window with a play bar.\2", text)
    path = OUT / "readme-banner.svg"
    path.write_text(text, encoding="utf-8")
    print(f"{path.name}: {path.stat().st_size // 1024} KB")


def main(source, android):
    for lang in ("zh", "en"):
        hero(source, lang)
        save(shot(source, f"player-{lang}", 1600, radius=26), f"player-{lang}")
        save(shot(source, f"home-{lang}", 840, (0.2075, 0.0955, 0.5735, 0.285), 24), f"highlight-roaming-{lang}")
        row([shot(source, f"{page}-{lang}", 780, radius=16) for page in ("artists", "stats")], 40, f"library-{lang}")
        row([shot(source, f"{page}-{lang}", 780, radius=16) for page in ("home", "playlist-dark")], 40, f"themes-{lang}")
        save(shot(source, f"settings-sound-{lang}", 1600, (0.2, 0.03, 1, 0.74), 26), f"sound-{lang}")
    banner(android)


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    main(Path(sys.argv[1]), Path(sys.argv[2]))
