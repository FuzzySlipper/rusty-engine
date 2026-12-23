"""Deterministic 64x64 tileable textures for the town: brick, plaster, boards, stone and shingles, pale so that a
material's colour tints them; and the skies of day and night, seen all round."""
import random
from pathlib import Path

from PIL import Image

SIZE = 64


def paint(name, seed, texel, grain=0.1):
    rng = random.Random(seed)
    image = Image.new("RGB", (SIZE, SIZE))
    for y in range(SIZE):
        for x in range(SIZE):
            shade = texel(x, y) * (1 - grain + 2 * grain * rng.random())
            image.putpixel((x, y), (min(255, int(236 * shade)),) * 3)
    image.convert("RGBA").save(Path(__file__).resolve().parent / "content" / name)


def of(*key):
    return random.Random(repr(key)).random()


def brick(x, y):
    row = y // 8
    x = (x + row % 2 * 8) % SIZE
    if y % 8 < 1 or x % 16 < 1:
        return 0.62
    return (0.8 + 0.3 * of("brick", row, x // 16)) * (0.8 if y % 8 == 7 else 1)


def plaster(x, y):
    return 0.93 + 0.1 * of("plaster", x // 8, y // 8)


def boards(x, y):
    board = x // 16
    if x % 16 == 0 or y == (board * 23 + 7) % SIZE:
        return 0.45
    return 0.8 + 0.12 * (board % 3) + 0.1 * of("grain", x)


def stone(x, y):
    row = y // 16
    x = (x + row % 2 * 11) % SIZE
    if y % 16 < 2 or x % 22 < 2:
        return 0.68
    return 0.82 + 0.2 * of("stone", row, x // 22)


def shingles(x, y):
    row = y // 8
    x = (x + row % 2 * 4) % SIZE
    if x % 8 == 0:
        return 0.55
    return (0.72 + 0.36 * of("shingle", row, x // 8)) * (0.6 if y % 8 == 0 else 1)


def sky(name, horizon, zenith, below, stars):
    width, height = 1024, 512
    image = Image.new("RGB", (width, height))
    for y in range(height):
        up = 1 - 2 * (y + 0.5) / height
        share = max(up, 0) ** 0.6
        colour = [round(low + (high - low) * share) for low, high in zip(horizon, zenith)] if up > 0 else list(below)
        for x in range(width):
            image.putpixel((x, y), tuple(colour))
    rng = random.Random(name)
    for _ in range(stars):
        # Even over the sphere, and fainter than not.
        y = int(rng.random() ** 1.6 * height * 0.47)
        x, shine = rng.randrange(width), rng.random() ** 3
        image.putpixel((x, y), tuple(min(255, int(channel + 170 * shine)) for channel in image.getpixel((x, y))))
    image.convert("RGBA").save(Path(__file__).resolve().parent / "content" / name)


sky("day.png", (206, 222, 238), (92, 146, 214), (150, 150, 146), 0)
sky("night.png", (34, 40, 66), (8, 11, 26), (14, 15, 22), 2200)
paint("brick.png", 1, brick)
paint("plaster.png", 2, plaster, 0.04)
paint("boards.png", 3, boards)
paint("stone.png", 4, stone)
paint("shingles.png", 5, shingles)
