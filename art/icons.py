"""Octane UI icon atlas: writes crates/ot-app/src/ui/icons.png (512x192, 8x3 grid of 64x64 cells).
Run: python art/icons.py   (needs Pillow).
Cells (row-major):
  0 Gear (Options), 1 Chat (Show Chat), 2 Back (Chevron <), 3 Refresh, 4 ChatOff (Hide Chat),
  5 Home (house), 6 History (clock + counter-clockwise arrow), 7 Browse (2x2 grid),
  8 Search (magnifying glass), 9 Heart (hollow), 10 HeartFilled (solid), 11 Star (hollow),
  12 StarFilled (solid), 13 Play (triangle), 14 FullVideo (frame + play), 15 Pencil (Say),
  16 Pip (picture-in-picture), 17 Expand (four outward corners), 18 Close (X).
"""
import math
import os
from PIL import Image, ImageDraw

CELL = 64
COLS = 8
ROWS = 3
SS = 8
S = CELL * SS  # 512x512 per cell before LANCZOS downscale
W = (255, 255, 255, 255)
CLEAR = (0, 0, 0, 0)


def new_cell():
    return Image.new("RGBA", (S, S), CLEAR)


def draw_cap_line(d, pts, width, fill=W):
    d.line(pts, fill=fill, width=width, joint="curve")
    r = width / 2.0
    for px, py in (pts[0], pts[-1]):
        d.ellipse([px - r, py - r, px + r, py + r], fill=fill)


def draw_gear():
    im = new_cell()
    d = ImageDraw.Draw(im)
    cx, cy = S / 2.0, S / 2.0
    teeth = 8
    r_outer = S * 0.41
    r_root = S * 0.31
    r_inner = S * 0.145
    tooth_half = math.radians(10.5)
    root_half = math.radians(14.5)

    pts = []
    for i in range(teeth):
        a = i * (2.0 * math.pi / teeth)
        for ang, r in (
            (a - root_half, r_root),
            (a - tooth_half, r_outer),
            (a + tooth_half, r_outer),
            (a + root_half, r_root),
        ):
            pts.append((cx + r * math.cos(ang), cy + r * math.sin(ang)))
    d.polygon(pts, fill=W)
    d.ellipse([cx - r_inner, cy - r_inner, cx + r_inner, cy + r_inner], fill=CLEAR)
    return im


def draw_chat_base(im):
    """Rounded oval speech bubble with bottom-right tail and three dots inside (outline only)."""
    d = ImageDraw.Draw(im)
    stroke = int(S * 0.068)
    l, t, r, b = S * 0.10, S * 0.14, S * 0.90, S * 0.78
    d.ellipse([l, t, r, b], fill=W)
    tail_outer = [
        (S * 0.64, S * 0.72),
        (S * 0.85, S * 0.87),
        (S * 0.80, S * 0.64),
    ]
    d.polygon(tail_outer, fill=W)
    tx, ty, tr = S * 0.84, S * 0.855, stroke * 0.38
    d.ellipse([tx - tr, ty - tr, tx + tr, ty + tr], fill=W)

    d.ellipse([l + stroke, t + stroke, r - stroke, b - stroke], fill=CLEAR)
    tail_inner = [
        (S * 0.66, S * 0.68),
        (S * 0.79, S * 0.79),
        (S * 0.76, S * 0.62),
    ]
    d.polygon(tail_inner, fill=CLEAR)

    cy = (t + b) / 2.0
    cx = (l + r) / 2.0
    dot_r = S * 0.044
    gap = S * 0.145
    for dx in (-gap, 0.0, gap):
        d.ellipse([cx + dx - dot_r, cy - dot_r, cx + dx + dot_r, cy + dot_r], fill=W)


def draw_chat():
    im = new_cell()
    draw_chat_base(im)
    return im


def draw_chat_off():
    im = new_cell()
    draw_chat_base(im)
    d = ImageDraw.Draw(im)
    p0 = (S * 0.15, S * 0.15)
    p1 = (S * 0.85, S * 0.85)
    gap_w = int(S * 0.13)
    d.line([p0, p1], fill=CLEAR, width=gap_w)
    slash_w = int(S * 0.072)
    draw_cap_line(d, [p0, p1], slash_w)
    return im


def draw_back():
    im = new_cell()
    d = ImageDraw.Draw(im)
    stroke = int(S * 0.095)
    p_top = (S * 0.63, S * 0.18)
    p_mid = (S * 0.31, S * 0.50)
    p_bot = (S * 0.63, S * 0.82)
    d.line([p_top, p_mid, p_bot], fill=W, width=stroke, joint="curve")
    r = stroke / 2.0
    for px, py in (p_top, p_mid, p_bot):
        d.ellipse([px - r, py - r, px + r, py + r], fill=W)
    return im


def draw_refresh():
    im = new_cell()
    d = ImageDraw.Draw(im)
    cx, cy = S / 2.0, S / 2.0
    r = S * 0.33
    stroke = int(S * 0.082)
    start_deg = 25.0
    end_deg = 315.0
    steps = 120
    pts = []
    for i in range(steps + 1):
        deg = start_deg + (end_deg - start_deg) * (i / steps)
        rad = math.radians(deg)
        pts.append((cx + r * math.cos(rad), cy + r * math.sin(rad)))
    draw_cap_line(d, pts, stroke)

    end_rad = math.radians(end_deg)
    ax = cx + r * math.cos(end_rad)
    ay = cy + r * math.sin(end_rad)
    tx, ty = -math.sin(end_rad), math.cos(end_rad)
    rx, ry = math.cos(end_rad), math.sin(end_rad)
    head_len = S * 0.165
    head_w = S * 0.13
    tip = (ax + tx * head_len * 0.55, ay + ty * head_len * 0.55)
    wing_out = (ax - tx * head_len * 0.55 + rx * head_w, ay - ty * head_len * 0.55 + ry * head_w)
    wing_in = (ax - tx * head_len * 0.55 - rx * head_w * 0.9, ay - ty * head_len * 0.55 - ry * head_w * 0.9)
    d.polygon([tip, wing_out, wing_in], fill=W)
    return im


def draw_home():
    im = new_cell()
    d = ImageDraw.Draw(im)
    stroke = int(S * 0.078)
    # Roof chevron
    roof = [(S * 0.13, S * 0.49), (S * 0.50, S * 0.16), (S * 0.87, S * 0.49)]
    d.line(roof, fill=W, width=stroke, joint="curve")
    r = stroke / 2.0
    for px, py in roof:
        d.ellipse([px - r, py - r, px + r, py + r], fill=W)
    # Walls and base
    walls = [
        (S * 0.23, S * 0.45),
        (S * 0.23, S * 0.84),
        (S * 0.77, S * 0.84),
        (S * 0.77, S * 0.45),
    ]
    d.line(walls, fill=W, width=stroke, joint="curve")
    for px, py in walls[1:3]:
        d.ellipse([px - r, py - r, px + r, py + r], fill=W)
    # Doorway cutout
    d.rounded_rectangle([S * 0.42, S * 0.57, S * 0.58, S * 0.85], radius=int(S * 0.03), fill=W)
    d.rounded_rectangle([S * 0.455, S * 0.61, S * 0.545, S * 0.88], radius=int(S * 0.02), fill=CLEAR)
    return im


def draw_history():
    im = new_cell()
    d = ImageDraw.Draw(im)
    cx, cy = S * 0.52, S * 0.50
    r = S * 0.34
    stroke = int(S * 0.076)
    # Counter-clockwise arc from 195 deg to 480 deg (120 deg) leaving top-left gap for arrowhead
    start_deg = -155.0
    end_deg = 135.0
    steps = 120
    pts = []
    for i in range(steps + 1):
        deg = start_deg + (end_deg - start_deg) * (i / steps)
        rad = math.radians(deg)
        pts.append((cx + r * math.cos(rad), cy + r * math.sin(rad)))
    draw_cap_line(d, pts, stroke)
    # Arrowhead at start_deg pointing counter-clockwise (down-left)
    a_rad = math.radians(start_deg)
    ax, ay = cx + r * math.cos(a_rad), cy + r * math.sin(a_rad)
    # Counter-clockwise tangent: (sin, -cos)
    tx, ty = math.sin(a_rad), -math.cos(a_rad)
    rx, ry = math.cos(a_rad), math.sin(a_rad)
    head_len = S * 0.16
    head_w = S * 0.125
    tip = (ax + tx * head_len * 0.6, ay + ty * head_len * 0.6)
    w1 = (ax - tx * head_len * 0.5 + rx * head_w, ay - ty * head_len * 0.5 + ry * head_w)
    w2 = (ax - tx * head_len * 0.5 - rx * head_w * 0.85, ay - ty * head_len * 0.5 - ry * head_w * 0.85)
    d.polygon([tip, w1, w2], fill=W)
    # Clock hands
    hand_w = int(S * 0.068)
    draw_cap_line(d, [(cx, cy - S * 0.18), (cx, cy), (cx + S * 0.13, cy + S * 0.09)], hand_w)
    return im


def draw_browse():
    im = new_cell()
    d = ImageDraw.Draw(im)
    rad = int(S * 0.065)
    stroke = int(S * 0.065)
    boxes = [
        (S * 0.15, S * 0.15, S * 0.45, S * 0.45),
        (S * 0.55, S * 0.15, S * 0.85, S * 0.45),
        (S * 0.15, S * 0.55, S * 0.45, S * 0.85),
        (S * 0.55, S * 0.55, S * 0.85, S * 0.85),
    ]
    for b in boxes:
        d.rounded_rectangle(b, radius=rad, outline=W, width=stroke)
    return im


def draw_search():
    im = new_cell()
    d = ImageDraw.Draw(im)
    stroke = int(S * 0.082)
    cx, cy, r = S * 0.43, S * 0.43, S * 0.25
    d.ellipse([cx - r, cy - r, cx + r, cy + r], outline=W, width=stroke)
    p0 = (cx + r * 0.72, cy + r * 0.72)
    p1 = (S * 0.84, S * 0.84)
    draw_cap_line(d, [p0, p1], stroke)
    return im


def heart_points(scale, cy_off=0.0):
    pts = []
    cx, cy = S * 0.50, S * 0.52 + cy_off
    for i in range(180):
        t = (i / 180.0) * 2.0 * math.pi
        x = 16.0 * (math.sin(t) ** 3)
        y = -(13.0 * math.cos(t) - 5.0 * math.cos(2 * t) - 2.0 * math.cos(3 * t) - math.cos(4 * t))
        pts.append((cx + x * scale, cy + y * scale))
    return pts


def draw_heart(filled):
    im = new_cell()
    d = ImageDraw.Draw(im)
    outer = heart_points(S * 0.0245)
    d.polygon(outer, fill=W)
    if not filled:
        inner = heart_points(S * 0.0172, cy_off=S * 0.004)
        d.polygon(inner, fill=CLEAR)
    return im


def star_points(r_outer, r_inner):
    pts = []
    cx, cy = S * 0.50, S * 0.52
    for i in range(10):
        ang = math.radians(-90.0 + i * 36.0)
        r = r_outer if i % 2 == 0 else r_inner
        pts.append((cx + r * math.cos(ang), cy + r * math.sin(ang)))
    return pts


def draw_star(filled):
    im = new_cell()
    d = ImageDraw.Draw(im)
    outer = star_points(S * 0.40, S * 0.175)
    d.polygon(outer, fill=W)
    if not filled:
        inner = star_points(S * 0.265, S * 0.115)
        d.polygon(inner, fill=CLEAR)
    return im


def draw_play():
    im = new_cell()
    d = ImageDraw.Draw(im)
    pts = [(S * 0.28, S * 0.18), (S * 0.80, S * 0.50), (S * 0.28, S * 0.82)]
    d.polygon(pts, fill=W)
    r = S * 0.04
    for px, py in pts:
        d.ellipse([px - r, py - r, px + r, py + r], fill=W)
    d.line(pts + [pts[0]], fill=W, width=int(r * 2.0), joint="curve")
    return im


def draw_full_video():
    im = new_cell()
    d = ImageDraw.Draw(im)
    stroke = int(S * 0.070)
    d.rounded_rectangle([S * 0.10, S * 0.20, S * 0.90, S * 0.80], radius=int(S * 0.09), outline=W, width=stroke)
    pts = [(S * 0.41, S * 0.36), (S * 0.65, S * 0.50), (S * 0.41, S * 0.64)]
    d.polygon(pts, fill=W)
    return im


def draw_pencil():
    im = new_cell()
    d = ImageDraw.Draw(im)
    # Angled pencil from bottom-left tip to top-right eraser
    # Body polygon
    body = [
        (S * 0.25, S * 0.63),
        (S * 0.68, S * 0.20),
        (S * 0.80, S * 0.32),
        (S * 0.37, S * 0.75),
    ]
    d.polygon(body, fill=W)
    # Tip triangle
    tip = [
        (S * 0.17, S * 0.83),
        (S * 0.23, S * 0.65),
        (S * 0.35, S * 0.77),
    ]
    d.polygon(tip, fill=W)
    # Small gap line separating eraser cap
    d.line([(S * 0.61, S * 0.27), (S * 0.73, S * 0.39)], fill=CLEAR, width=int(S * 0.04))
    return im


def draw_pip():
    im = new_cell()
    d = ImageDraw.Draw(im)
    stroke = int(S * 0.070)
    # Outer screen frame
    d.rounded_rectangle([S * 0.10, S * 0.18, S * 0.90, S * 0.82], radius=int(S * 0.09), outline=W, width=stroke)
    # Inner bottom-right filled mini-player rectangle
    d.rounded_rectangle([S * 0.47, S * 0.47, S * 0.80, S * 0.72], radius=int(S * 0.045), fill=W)
    return im


def draw_expand():
    im = new_cell()
    d = ImageDraw.Draw(im)
    stroke = int(S * 0.088)
    a, b, c, e = S * 0.16, S * 0.40, S * 0.60, S * 0.84
    corners = [
        [(a, b), (a, a), (b, a)],
        [(c, a), (e, a), (e, b)],
        [(a, c), (a, e), (b, e)],
        [(c, e), (e, e), (e, c)],
    ]
    r = stroke / 2.0
    for pts in corners:
        d.line(pts, fill=W, width=stroke, joint="curve")
        for px, py in pts:
            d.ellipse([px - r, py - r, px + r, py + r], fill=W)
    return im


def draw_close():
    im = new_cell()
    d = ImageDraw.Draw(im)
    stroke = int(S * 0.095)
    a, b = S * 0.22, S * 0.78
    draw_cap_line(d, [(a, a), (b, b)], stroke)
    draw_cap_line(d, [(b, a), (a, b)], stroke)
    return im


def build():
    cells = [
        draw_gear(),
        draw_chat(),
        draw_back(),
        draw_refresh(),
        draw_chat_off(),
        draw_home(),
        draw_history(),
        draw_browse(),
        draw_search(),
        draw_heart(False),
        draw_heart(True),
        draw_star(False),
        draw_star(True),
        draw_play(),
        draw_full_video(),
        draw_pencil(),
        draw_pip(),
        draw_expand(),
        draw_close(),
    ]
    atlas = Image.new("RGBA", (CELL * COLS, CELL * ROWS), CLEAR)
    for i, cell in enumerate(cells):
        col = i % COLS
        row = i // COLS
        atlas.paste(cell.resize((CELL, CELL), Image.LANCZOS), (col * CELL, row * CELL))
    return atlas


if __name__ == "__main__":
    here = os.path.dirname(os.path.abspath(__file__))
    out = os.path.join(here, "..", "crates", "ot-app", "src", "ui", "icons.png")
    build().save(out)
