"""Generate the iOS-liquid-glass app icon at 2x and export the Windows ICO sizes."""

from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parent.parent
N = 2048


def stops(t, colors):
    t = np.clip(t, 0.0, 1.0)
    out = np.empty(t.shape + (3,), dtype=np.float32)
    for i in range(len(colors) - 1):
        at, a = colors[i]
        bt, b = colors[i + 1]
        w = np.clip((t - at) / (bt - at), 0.0, 1.0)[..., None]
        part = a * (1.0 - w) + b * w
        out = np.where((t >= at)[..., None], part, out)
    return out


yy, xx = np.mgrid[0:N, 0:N].astype(np.float32)
u = xx / (N - 1)
v = yy / (N - 1)
t = 0.50 * u + 0.50 * v
base = stops(
    t,
    [
        (0.00, np.array([16, 123, 191], np.float32)),
        (0.42, np.array([48, 73, 222], np.float32)),
        (0.76, np.array([105, 61, 217], np.float32)),
        (1.00, np.array([190, 69, 179], np.float32)),
    ],
)


def glow(cx, cy, sx, sy, color, gain):
    d = ((u - cx) / sx) ** 2 + ((v - cy) / sy) ** 2
    return np.exp(-d)[..., None] * np.array(color, np.float32) * gain


base = np.clip(
    base
    + glow(0.12, 0.10, 0.50, 0.40, [60, 235, 255], 0.58)
    + glow(0.93, 0.92, 0.55, 0.55, [255, 110, 208], 0.38)
    + glow(0.55, 0.20, 0.40, 0.24, [104, 131, 255], 0.24),
    0,
    255,
)

# Soft ribbon-like variation so the surface reads as glass, not a flat gradient.
wave = 0.5 + 0.5 * np.sin((u * 1.55 + v * 0.56) * np.pi * 2.1 + 0.7)
base += (wave[..., None] - 0.5) * np.array([8, 12, 30], np.float32)
base = np.clip(base, 0, 255).astype(np.uint8)
bg = Image.fromarray(base, "RGB").convert("RGBA")

# A rounded square close to the continuous curvature of the iOS app icon.
dx = np.abs((xx - (N - 1) / 2) / (N * 0.438))
dy = np.abs((yy - (N - 1) / 2) / (N * 0.438))
outside = (dx**4.6 + dy**4.6) > 1.0
alpha = np.where(outside, 0, 255).astype(np.uint8)
bg.putalpha(Image.fromarray(alpha, "L"))

S = N / 1024.0


def rr(box, radius, **kw):
    return tuple(int(round(v * S)) for v in box), int(round(radius * S)), kw


def layer():
    return Image.new("RGBA", (N, N), (0, 0, 0, 0))


# The main floating glass sheet.
panel = layer()
d = ImageDraw.Draw(panel)
box, rad, kw = rr((145, 208, 879, 842), 115)
d.rounded_rectangle(box, radius=rad, fill=(255, 255, 255, 30), outline=(255, 255, 255, 118), width=int(4 * S))
# A soft white sheen across the upper-left edge.
sheen = layer()
ds = ImageDraw.Draw(sheen)
ds.ellipse(tuple(int(v * S) for v in (80, 94, 770, 428)), fill=(255, 255, 255, 28))
sheen = sheen.filter(ImageFilter.GaussianBlur(28 * S))
sheen.putalpha(Image.composite(sheen.getchannel("A"), Image.new("L", (N, N), 0), panel.getchannel("A")))
panel = Image.alpha_composite(panel, sheen)
bg = Image.alpha_composite(bg, panel)

art = layer()
d = ImageDraw.Draw(art)


def rrect(box, radius, fill, outline=None, width=0):
    b, r, _ = rr(box, radius)
    d.rounded_rectangle(b, radius=r, fill=fill, outline=outline, width=int(width * S))


# Bold heading line + shorter subtitle line.
rrect((235, 288, 565, 344), 28, (255, 255, 255, 247))
rrect((235, 360, 438, 388), 14, (255, 255, 255, 138))

# Three list rows. The first two are done: luminous blue glass checks.
for index, (cy, row_w, done) in enumerate([(486, 470, True), (610, 540, True), (734, 410, False)]):
    x0 = 235
    r = 44
    cy_s = int(cy * S)
    bx = tuple(int(v * S) for v in (x0 - r, cy - r, x0 + r, cy + r))
    if done:
        d.ellipse(bx, fill=(116, 214, 255, 242), outline=(230, 250, 255, 190), width=int(2.5 * S))
        # Check mark: thick rounded strokes via two lines and round caps.
        p1 = (int((x0 - 19) * S), int((cy + 0) * S))
        p2 = (int((x0 - 5) * S), int((cy + 15) * S))
        p3 = (int((x0 + 24) * S), int((cy - 17) * S))
        d.line([p1, p2, p3], fill=(16, 84, 185, 255), width=int(11 * S), joint="curve")
        for p in (p1, p2, p3):
            d.ellipse((p[0] - int(5.5 * S), p[1] - int(5.5 * S), p[0] + int(5.5 * S), p[1] + int(5.5 * S)), fill=(16, 84, 185, 255))
    else:
        d.ellipse(bx, fill=(255, 255, 255, 20), outline=(235, 245, 255, 178), width=int(6 * S))
    rrect((306, cy - 23, 306 + row_w, cy + 23), 23, (255, 255, 255, 228 if done else 160))

# A narrow colored accent along the lower edge gives depth to the glass.
border = layer()
db = ImageDraw.Draw(border)
db.rounded_rectangle(box, radius=rad, outline=(255, 255, 255, 78), width=int(3 * S))
art = Image.alpha_composite(art, border)

# Clip overlays to the icon's squircle shape, then downsample for clean edges.
art.putalpha(Image.composite(art.getchannel("A"), Image.new("L", (N, N), 0), bg.getchannel("A")))
bg = Image.alpha_composite(bg, art)
out = bg.resize((1024, 1024), Image.Resampling.LANCZOS)
out.save(ROOT / "icon.png")
out.save(
    ROOT / "icon.ico",
    sizes=[(256, 256), (128, 128), (64, 64), (48, 48), (32, 32), (24, 24), (16, 16)],
)
print("generated icon.png and icon.ico")
