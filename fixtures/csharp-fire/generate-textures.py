"""Deterministic tileable textures for the house and the field, and the sprites of flames and embers.
Run from this directory (numpy and Pillow): python3 generate-textures.py"""
from pathlib import Path

import numpy as np
from PIL import Image, ImageFilter

SIZE = 512
CONTENT = Path(__file__).resolve().parent / "content"
rng = np.random.default_rng(12372)


def noise(across, down, layers=5, size=(SIZE, SIZE)):
    """Smooth tileable noise from 0 to 1."""
    high, wide = size
    total, weight = np.zeros(size), 1.0
    for _ in range(layers):
        across, down = min(across, wide), min(down, high)
        grid = rng.random((down, across))
        y, x = np.arange(high) * down / high, np.arange(wide) * across / wide
        row, column = y.astype(int), x.astype(int)
        v, u = (y - row)[:, None], (x - column)[None, :]
        u, v = u * u * (3 - 2 * u), v * v * (3 - 2 * v)
        below, right = (row + 1) % down, (column + 1) % across
        total += weight * ((grid[row][:, column] * (1 - u) + grid[row][:, right] * u) * (1 - v)
                           + (grid[below][:, column] * (1 - u) + grid[below][:, right] * u) * v)
        across, down, weight = across * 2, down * 2, weight * 0.55
    return (total - total.min()) / (total.max() - total.min())


def ramp(share, *colours):
    at = share.clip(0, 1) * (len(colours) - 1)
    low = np.minimum(at.astype(int), len(colours) - 2)
    table = np.array(colours, float)
    return table[low] + (table[low + 1] - table[low]) * (at - low)[..., None]


def save(name, colour, alpha=None):
    image = Image.fromarray(colour.clip(0, 255).astype(np.uint8), "RGB").convert("RGBA")
    if alpha is not None:
        image.putalpha(Image.fromarray((alpha.clip(0, 1) * 255).astype(np.uint8), "L"))
    image.save(CONTENT / name, optimize=True)


y, x = np.mgrid[0:SIZE, 0:SIZE] / SIZE

# Boards, eight to the tile and running across it, each of its own shade, with a dark gap between them.
rows, across = 8, noise(3, 90, 4)
board = (y * rows).astype(int)
tone = rng.random(rows)[board]
edge = np.minimum(y * rows % 1, 1 - y * rows % 1)
ends = np.abs((x + rng.random(rows)[board]) % 1 - 0.5)
gap = np.minimum(edge / 0.05, ends / 0.006).clip(0, 1)
save("boards.png", ramp(0.45 * across + 0.45 * tone + 0.1 * noise(60, 60), (72, 42, 22), (122, 76, 40), (164, 112, 64)) * (0.25 + 0.75 * gap)[..., None])

# The same burnt: scales of char with pale ash on their edges.
points = rng.random((90, 2))
far = np.full((2, SIZE, SIZE), 9.0)
for px, py in points:
    dx, dy = np.abs(x - px), np.abs(y - py)
    distance = np.hypot(np.minimum(dx, 1 - dx) * 1.6, np.minimum(dy, 1 - dy))
    nearer = distance < far[0]
    far[1] = np.where(nearer, far[0], np.minimum(far[1], distance))
    far[0] = np.where(nearer, distance, far[0])
crack = ((far[1] - far[0]) / 0.022).clip(0, 1)
char = ramp(0.7 * noise(40, 40, 4) * crack + 0.3 * crack, (4, 4, 4), (17, 16, 16), (40, 38, 37))
save("charred.png", char + 46 * ((noise(5, 5) - 0.62) * 4).clip(0, 1)[..., None] * crack[..., None])

# Rough blocks of stone, two rows of them.
row = (y * 4).astype(int)
wide = (x * 2 + 0.5 * (row % 2)) % 1
joint = np.minimum(np.minimum(y * 4 % 1, 1 - y * 4 % 1) / 0.05, np.minimum(wide, 1 - wide) / 0.025).clip(0, 1)
block = rng.random((4, 3))[row, ((x * 2 + 0.5 * (row % 2)) % 2).astype(int)]
save("stone.png", ramp(0.6 * noise(12, 12, 6) + 0.4 * block, (84, 80, 74), (128, 122, 112), (166, 158, 146)) * (0.5 + 0.5 * joint)[..., None])

# The backs of books, 32 to the tile, in rows a quarter of it high.
colours = np.array([(120, 28, 24), (28, 58, 92), (36, 84, 52), (146, 110, 44), (88, 60, 40), (160, 148, 120), (70, 30, 70)], float)
spine = (x * 32).astype(int) + 32 * (y * 4).astype(int)
cover = colours[rng.integers(0, len(colours), 128)[spine]]
round_ = 1 - 0.6 * np.abs(x * 32 % 1 - 0.5) * 2
band = np.where(np.abs(y * 4 % 1 - 0.25) < 0.03, 1.5, 1)
save("books.png", cover * (round_ * band * (0.8 + 0.3 * noise(60, 20, 3)))[..., None])

weave = 0.5 + 0.25 * np.sin(x * np.pi * 128) + 0.25 * np.sin(y * np.pi * 128)
save("cloth.png", ramp(0.5 * weave + 0.5 * (0.5 + 0.5 * np.sin(x * np.pi * 16)), (96, 20, 22), (150, 38, 34), (190, 70, 54)))
save("iron.png", ramp(0.7 * noise(30, 30, 4) + 0.3 * noise(4, 4), (28, 29, 32), (52, 53, 57), (74, 74, 78)))

# Flames in eight frames: tongues that rise through a soft shape.
FRAME, FRAMES = 128, 8
swirl = noise(5, 6, 4, (FRAME * 2, FRAME))
fy, fx = np.mgrid[0:FRAME, 0:FRAME] / FRAME
frames = []
for frame in range(FRAMES):
    up = np.roll(swirl, -frame * FRAME * 2 // FRAMES, axis=0)[:FRAME]
    height = 1 - fy
    middle = 0.5 + (up - 0.5) * 0.55 * height
    half = 0.30 * np.sqrt(height.clip(0, 1) + 0.02) * (1 - height).clip(0, 1) ** 0.75 * 1.9
    body = (1 - np.abs(fx - middle) / np.maximum(half, 1e-3)).clip(0, 1)
    rim = np.minimum(np.minimum(fx, 1 - fx), np.minimum(fy, 1 - fy)) / 0.08
    frames.append((body ** 0.8 * (0.35 + 0.9 * up) * rim.clip(0, 1)).clip(0, 1))
alpha = np.concatenate(frames, axis=1)
save("flame.png", np.full((*alpha.shape, 3), 255.0), alpha)

SPARK = 32
sy, sx = (np.mgrid[0:SPARK, 0:SPARK] + 0.5) / SPARK - 0.5
save("ember.png", np.full((SPARK, SPARK, 3), 255.0), (1 - np.hypot(sx, sy) * 2).clip(0, 1) ** 1.5)

# Smoke: a soft puff with holes in it.
PUFF = 128
py, px = (np.mgrid[0:PUFF, 0:PUFF] + 0.5) / PUFF - 0.5
save("smoke.png", np.full((PUFF, PUFF, 3), 255.0), (1 - np.hypot(px, py) * 2.05).clip(0, 1) ** 0.8 * (0.2 + 0.9 * noise(4, 4, 5, (PUFF, PUFF))))

# Blades of grass, white to be tinted, darker at the root.
BLADES = 256
blade_alpha, blade_shade = np.zeros((BLADES, BLADES)), np.zeros((BLADES, BLADES))
rows_up = np.arange(BLADES)
for _ in range(40):
    base, high, wide, lean = rng.uniform(16, BLADES - 16), rng.uniform(0.5, 0.98) * BLADES, rng.uniform(4, 8), rng.uniform(-0.3, 0.3)
    part = (rows_up / high).clip(0, 1)
    middle = base + lean * rows_up + 30 * lean * part ** 3
    inside = (np.abs(np.arange(BLADES)[None, :] - middle[:, None]) < (wide * (1 - part) * 0.5 + 0.5)[:, None]) & (rows_up < high)[:, None]
    blade_alpha[inside] = 1
    blade_shade = np.where(inside, (0.5 + 0.5 * part)[:, None] * rng.uniform(0.75, 1), blade_shade)
fill = np.where(blade_alpha > 0, blade_shade, 0.7)[::-1]
save("blades.png", np.repeat(fill[..., None], 3, 2) * 255, blade_alpha[::-1])

# The sky at dusk all round, as an equirectangular picture: warm toward the sun, which stands at the back right.
HIGH, WIDE = 512, 1024
v, u = (np.mgrid[0:HIGH, 0:WIDE] + 0.5) / np.array([HIGH, WIDE])[:, None, None]
up, turn = (0.5 - v) * np.pi, (u - 0.5) * 2 * np.pi
way = np.stack([np.cos(up) * np.sin(turn), np.sin(up), -np.cos(up) * np.cos(turn)], -1)
sun = np.array([0.8, 0.32, 0.5]) / np.linalg.norm([0.8, 0.32, 0.5])
toward = (way @ sun).clip(-1, 1)
height = np.sin(up).clip(0, 1)
sky = ramp(height ** 0.55, (214, 150, 112), (150, 132, 142), (74, 88, 128), (36, 50, 92))
sky += (np.array([255, 170, 90]) * (0.55 * ((toward + 1) / 2) ** 9 * (1 - height) ** 1.5)[..., None])
sky += np.array([255, 220, 170]) * (6 * (toward - 0.9994) / 0.0006).clip(0, 1)[..., None]
streaks = noise(5, 26, 5, (HIGH, WIDE))
sky += (np.array([90, 44, 30]) * (((streaks - 0.55) * 3).clip(0, 1) * np.exp(-((height - 0.22) / 0.16) ** 2) * (0.4 + 0.6 * (toward + 1) / 2))[..., None])
save("dusk.png", np.where((up > 0)[..., None], sky, np.array([92, 72, 56])))
