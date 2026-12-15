#!/usr/bin/env python3
"""Draw the demo's two pictures of text, for search inside files and OCR.

    python3 make_assets.py            # writes receipt.png and scan-page.png here

Not part of seeding: `generate.py` reads the PNGs this wrote (committed next
to it), so the seed needs the standard library only. Run it again only to
change them. Needs Pillow and the Liberation fonts (SIL Open Font License;
only pictures of their letters end up in the files, not the fonts). The
output is deterministic for a given Pillow and font version.

- receipt.png: a till receipt from a made-up bakery on shaded grey paper
  (about 35 KB: over Rave's OCR_MIN_IMAGE_BYTES of 30 KB, below which
  pictures are not read). Word to search for: "cardamom".
- scan-page.png: one A4 page of a made-up letter, grey and a little
  skewed, as from a flatbed scanner (generate.py puts it into a PDF with no
  text layer). Word to search for: "mezzanine".
"""

import os
import random

from PIL import Image, ImageDraw, ImageFilter, ImageFont

HERE = os.path.dirname(os.path.abspath(__file__))
FONT_DIRS = ["/usr/share/fonts/liberation", "/usr/share/fonts/truetype/liberation", "/usr/share/fonts/liberation-fonts"]


def font(name, size):
    for d in FONT_DIRS:
        p = os.path.join(d, name)
        if os.path.exists(p):
            return ImageFont.truetype(p, size)
    raise SystemExit(f"make_assets: {name} not found (install the Liberation fonts)")


def paper(w, h, base, seed, spread=2, shade=10):
    """Grey paper: light from one corner (shade) and a little grain (spread)."""
    r = random.Random(seed)
    img = Image.new("L", (w, h), base)
    px = img.load()
    for y in range(h):
        for x in range(w):
            v = base - shade * (x / w + y / h) / 2 + (r.randint(-spread, spread) if spread else 0)
            px[x, y] = max(0, min(255, int(v)))
    return img


def receipt():
    w, h = 560, 640
    img = paper(w, h, 238, 7, spread=0, shade=14)
    d = ImageDraw.Draw(img)
    mono, bold = font("LiberationMono-Regular.ttf", 22), font("LiberationMono-Bold.ttf", 30)
    y = 40

    def line(text, f=mono, gap=34, center=False):
        nonlocal y
        x = (w - d.textlength(text, font=f)) / 2 if center else 40
        d.text((x, y), text, fill=30, font=f)
        y += gap

    line("BRAMBLE BAKERY", bold, 44, True)
    line("12 Harbour Street", center=True)
    line("bramble.example.com", gap=50, center=True)
    line("Receipt 20417      Table 6")
    line("-" * 38, gap=30)
    for item, price in [("Cardamom bun x2", "78.00"), ("Sourdough loaf", "64.00"), ("Oat latte", "49.00"),
                        ("Cinnamon roll", "39.00"), ("Rhubarb tart", "55.00")]:
        line(f"{item:<28}{price:>8}")
    line("-" * 38, gap=30)
    line(f"{'TOTAL SEK':<28}{'285.00':>8}", font("LiberationMono-Bold.ttf", 22))
    line(f"{'of which VAT 12%':<28}{'30.54':>8}", gap=50)
    line("Card payment      approved")
    line("Thank you, see you soon!", gap=40, center=True)
    img = img.filter(ImageFilter.GaussianBlur(0.6))
    img.save(os.path.join(HERE, "receipt.png"), optimize=True)


def scan_page():
    # A4 at 100 dpi: small, and still read well by Tesseract.
    w, h = 827, 1169
    img = paper(w, h, 246, 11, spread=0, shade=8)
    d = ImageDraw.Draw(img)
    serif, head = font("LiberationSerif-Regular.ttf", 21), font("LiberationSerif-Bold.ttf", 28)
    y = 110
    d.text((90, y), "Harbour Street Storage", fill=25, font=head)
    y += 46
    for t in ["14 Harbour Street, Example Town", "storage@harbourstorage.example"]:
        d.text((90, y), t, fill=40, font=serif)
        y += 30
    y += 40
    paragraphs = [
        "Dear Alex Morgan,",
        "Thank you for renting a unit with us. This letter confirms your booking of unit 27 on the "
        "mezzanine floor, from the first of next month, for the studio's archive boxes and print samples.",
        "The mezzanine is open every weekday from 7 to 19. Your access card works at the side door; "
        "the lift takes up to 400 kg. Please keep the aisles clear and label every shelf.",
        "The monthly rent is 950 kronor, paid in advance. Either of us may end the agreement with one "
        "month's notice in writing.",
        "Kind regards,",
        "Sam Rivera, Harbour Street Storage",
    ]
    for p in paragraphs:
        words, cur = p.split(), ""
        for word in words:
            cand = (cur + " " + word).strip()
            if d.textlength(cand, font=serif) > w - 180:
                d.text((90, y), cur, fill=35, font=serif)
                y += 31
                cur = word
            else:
                cur = cand
        d.text((90, y), cur, fill=35, font=serif)
        y += 50
    img = img.rotate(-0.6, resample=Image.BICUBIC, fillcolor=244).filter(ImageFilter.GaussianBlur(0.5))
    img.save(os.path.join(HERE, "scan-page.png"), optimize=True)


if __name__ == "__main__":
    receipt()
    scan_page()
    for n in ("receipt.png", "scan-page.png"):
        print(n, os.path.getsize(os.path.join(HERE, n)), "bytes")
