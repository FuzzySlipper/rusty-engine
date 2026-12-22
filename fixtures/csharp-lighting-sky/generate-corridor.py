"""Deterministic 64x64 tileable textures for the corridor (`lighting.corridor`): brick walls, floorboards, a panelled
ceiling and a crate. Each covers one cube face."""
import random
from pathlib import Path

from PIL import Image

SIZE = 64


def paint(name, seed, texel):
    rng = random.Random(seed)
    image = Image.new("RGBA", (SIZE, SIZE))
    for y in range(SIZE):
        for x in range(SIZE):
            colour, shade = texel(x, y)
            shade *= 0.94 + 0.12 * rng.random()
            image.putpixel((x, y), tuple(min(255, int(channel * shade)) for channel in colour) + (255,))
    image.save(Path(__file__).resolve().parent / "content" / name)


def brick(x, y):
    row = y // 16
    x = (x + row % 2 * 16) % SIZE
    if y % 16 < 2 or x % 32 < 2:
        return (96, 90, 84), 1
    # Each brick keeps its own shade; its top edge catches light and its foot is dark.
    shade = 0.82 + random.Random(row * 8 + x // 32).random() * 0.36
    return (158, 84, 62), shade * (1.15 if y % 16 < 4 else 0.8 if y % 16 > 13 else 1)


def boards(x, y):
    board = x // 16
    end = (board * 23 + 7) % SIZE
    if x % 16 == 0 or y == end:
        return (58, 40, 26), 1
    grain = 0.9 + 0.2 * (random.Random(board * 64 + x).random())
    return (134, 94, 58), grain * (0.85 + 0.1 * (board % 3))


def panel(x, y):
    edge = min(x, y, SIZE - 1 - x, SIZE - 1 - y)
    return (150, 148, 138), 0.55 if edge < 2 else 1.1 if edge < 5 else 0.95


def crate(x, y):
    edge = min(x, y, SIZE - 1 - x, SIZE - 1 - y)
    if edge < 9:
        return (150, 116, 62), 0.5 if edge in (0, 8) else 1.05
    diagonal = abs(x - y)
    if diagonal < 7:
        return (150, 116, 62), 0.55 if diagonal == 6 else 1
    return (112, 82, 44), 0.7 if x % 12 == 0 else 0.95


paint("brick.png", 1, brick)
paint("boards.png", 2, boards)
paint("panel.png", 3, panel)
paint("crate.png", 4, crate)
