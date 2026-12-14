"""Build the macOS app icon (icon.icns) and menu bar template from the logo.

macOS icons are a rounded "squircle" tile on a 1024 canvas with a margin and
a soft shadow (Apple's Big Sur grid); the Windows icon is the bare glyph.
Run from the repo root: python3 brand/gen-macos-icon.py
"""
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageFilter

root = Path(__file__).resolve().parents[1]
out = root / "desktop-tauri/src-tauri/icons"
S = 1024
SS = 4  # supersampling


def lerp(a, b, t):
    return tuple(round(x + (y - x) * t) for x, y in zip(a, b))


def gradient(size, stops, direction=(1, 1)):
    """Linear gradient image along `direction` through colour stops."""
    w, h = size
    dx, dy = direction
    norm = abs(dx) * (w - 1) + abs(dy) * (h - 1)
    small = Image.new("RGB", (w // 8, h // 8))
    px = small.load()
    for y in range(small.height):
        for x in range(small.width):
            t = (dx * x * 8 + dy * y * 8) / norm
            for (t0, c0), (t1, c1) in zip(stops, stops[1:]):
                if t0 <= t <= t1:
                    px[x, y] = lerp(c0, c1, (t - t0) / (t1 - t0))
                    break
    return small.resize(size, Image.Resampling.BICUBIC)


def squircle_mask(size, inset, n=5.0):
    big = size * SS
    m = Image.new("L", (big, big), 0)
    px = m.load()
    r = (big - 2 * inset * SS) / 2
    c = big / 2
    for y in range(big):
        ny = abs((y + 0.5 - c) / r)
        if ny >= 1:
            continue
        half = r * (1 - ny**n) ** (1 / n)
        x0, x1 = int(c - half), int(c + half)
        for x in range(max(x0, 0), min(x1 + 1, big)):
            px[x, y] = 255
    return m.resize((size, size), Image.Resampling.LANCZOS)


def build_icon():
    inset = 100  # 824 px tile, Apple's grid
    mask = squircle_mask(S, inset)

    # Tile: the app's iridescent button gradient, with a soft violet bloom.
    tile = gradient((S, S), [(0, (12, 74, 110)), (0.42, (49, 46, 129)), (0.78, (88, 28, 135)), (1, (30, 58, 95))])
    bloom = Image.new("L", (S, S), 0)
    ImageDraw.Draw(bloom).ellipse((180, 120, 840, 700), fill=120)
    bloom = bloom.filter(ImageFilter.GaussianBlur(120))
    tile = Image.composite(Image.new("RGB", (S, S), (167, 139, 250)), tile, bloom)
    # Darken the bottom a little for depth.
    shade = gradient((S, S), [(0, (255, 255, 255)), (1, (170, 170, 190))], direction=(0, 1))
    tile = ImageChops.multiply(tile, shade)

    # Glyph: the logo's silhouette, white with a faint cool-to-lilac tint.
    logo = Image.open(root / "brand/logo-source.png").convert("RGBA")
    alpha = logo.getchannel("A").crop(logo.getchannel("A").getbbox())
    target_w = 560
    scale = target_w / alpha.width
    alpha = alpha.resize((target_w, round(alpha.height * scale)), Image.Resampling.LANCZOS)
    glyph_a = Image.new("L", (S, S), 0)
    gx, gy = (S - alpha.width) // 2 + 8, (S - alpha.height) // 2 + 6
    glyph_a.paste(alpha, (gx, gy))
    glyph_col = gradient((S, S), [(0, (236, 254, 255)), (0.5, (255, 255, 255)), (1, (237, 233, 254))])
    glow = glyph_a.filter(ImageFilter.GaussianBlur(28)).point(lambda v: v * 0.55)
    tile = Image.composite(Image.new("RGB", (S, S), (196, 181, 253)), tile, glow)
    tile = Image.composite(glyph_col, tile, glyph_a)

    # Hairline highlight along the top edge of the tile.
    edge = ImageChops.subtract(mask, ImageChops.offset(mask, 0, 3))
    edge = ImageChops.multiply(edge, gradient((S, S), [(0, (90,) * 3), (0.5, (0,) * 3), (1, (0,) * 3)], (0, 1)).convert("L"))
    tile = Image.composite(Image.new("RGB", (S, S), (255, 255, 255)), tile, edge)

    icon = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    shadow = ImageChops.offset(mask, 0, 12).filter(ImageFilter.GaussianBlur(18)).point(lambda v: v * 0.45)
    icon.paste((0, 0, 0, 255), (0, 0), shadow)
    tile_rgba = tile.convert("RGBA")
    tile_rgba.putalpha(mask)
    icon.alpha_composite(tile_rgba)
    return icon


icon = build_icon()
icon.save(out / "macos/icon-1024.png")
icon.save(out / "icon.icns", sizes=[(16, 16), (32, 32), (64, 64), (128, 128), (256, 256), (512, 512), (1024, 1024)])

# Menu bar: a template image (only alpha counts), 18 pt tall at @2x.
tray = Image.open(root / "brand/logo-source.png").convert("RGBA")
a = tray.getchannel("A")
a = a.crop(a.getbbox())
h = 36
a = a.resize((round(a.width * h / a.height), h), Image.Resampling.LANCZOS)
canvas = Image.new("RGBA", (max(a.width, 36) + 4, 44), (0, 0, 0, 0))
canvas.paste((0, 0, 0, 255), ((canvas.width - a.width) // 2, (canvas.height - h) // 2), a)
canvas.save(out / "macos/tray-template@2x.png")
print("icon.icns, macos/icon-1024.png, macos/tray-template@2x.png")

# DMG window background (660 x 400 pt): app on the left, Applications on the
# right, a soft arrow between them. Positions match tauri.macos.conf.json.
W, H = 660, 400
# Light, so Finder's icon labels stay readable.
bg = gradient((W * 2, H * 2), [(0, (250, 250, 255)), (0.6, (243, 240, 255)), (1, (236, 231, 254))])
glow = Image.new("L", (W * 2, H * 2), 0)
ImageDraw.Draw(glow).ellipse((W - 420, -200, W + 420, 500), fill=70)
bg = Image.composite(Image.new("RGB", bg.size, (224, 242, 254)), bg, glow.filter(ImageFilter.GaussianBlur(160)))
arrow = Image.new("L", bg.size, 0)
d = ImageDraw.Draw(arrow)
y = 190 * 2
d.rounded_rectangle((280 * 2, y - 5, 372 * 2, y + 5), radius=5, fill=200)
d.polygon([(372 * 2 - 6, y - 30), (392 * 2, y), (372 * 2 - 6, y + 30)], fill=200)
arrow = arrow.filter(ImageFilter.GaussianBlur(1.2))
bg = Image.composite(Image.new("RGB", bg.size, (139, 92, 246)), bg, arrow)
bg.resize((W, H), Image.Resampling.LANCZOS).save(out / "macos/dmg-background.png")
print("macos/dmg-background.png")
