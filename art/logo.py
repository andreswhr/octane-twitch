"""Octane logo: writes art/octane.svg and the PNG icons from the same shapes.
Run: python art/logo.py   (needs Pillow). Change BG for another service (Kick, YouTube...)."""
import sys
from PIL import Image, ImageDraw

BG = sys.argv[1] if len(sys.argv) > 1 else "#7A34E6"   # Octane for Twitch: a darker purple than Twitch's #9146FF
# 1024 grid
BACK = [(352,155),(505,268),(614,268),(767,155),(767,678),(678,767),(257,767),(257,383),(300,340)]
FACE = [(383,230),(490,308),(630,308),(726,238),(726,637),(383,637)]
EARS = [[(408,283),(408,350),(455,317)], [(705,283),(705,350),(658,317)]]
PLAY = [(500,392),(500,555),(635,473)]
DY = 51  # centre the mark vertically (its box is y 155..767)
BACK, FACE, PLAY = ([(x, y + DY) for x, y in p] for p in (BACK, FACE, PLAY))
EARS = [[(x, y + DY) for x, y in e] for e in EARS]
LAYERS = [(BACK,"#000000"),(FACE,"#FFFFFF")] + [(e,"#000000") for e in EARS] + [(PLAY,"#000000")]

def svg(bg):
    pts = lambda p: " ".join(f"{x},{y}" for x, y in p)
    body = "\n".join(f'  <polygon points="{pts(p)}" fill="{c}"/>' for p, c in LAYERS)
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024">\n  <rect width="1024" height="1024" fill="{bg}"/>\n{body}\n</svg>\n'

def png(size, bg, radius=0.0):
    ss = 8
    n = size * ss
    im = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    d = ImageDraw.Draw(im)
    d.rounded_rectangle([0, 0, n - 1, n - 1], radius=int(radius * n), fill=bg)
    k = n / 1024
    for p, c in LAYERS:
        d.polygon([(x * k, y * k) for x, y in p], fill=c)
    return im.resize((size, size), Image.LANCZOS)

if __name__ == "__main__":
    import os
    here = os.path.dirname(os.path.abspath(__file__))
    pkg = os.path.join(here, "..", "crates", "ot-webos", "pkg")
    open(os.path.join(here, "octane.svg"), "w").write(svg(BG))
    png(1024, BG).save(os.path.join(here, "octane-1024.png"))
    png(80, BG).save(os.path.join(pkg, "icon.png"))
    png(130, BG).save(os.path.join(pkg, "largeIcon.png"))
    png(96, BG, radius=0.22).save(os.path.join(here, "..", "crates", "ot-ui", "src", "ui", "logo-menu.png"))  # the menu's brand mark
