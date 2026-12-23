"""Deterministic 256x256 tileable textures for the land: grass, a dirt track, rock and scree; and the sky, seen all round."""
import hashlib
from pathlib import Path

import numpy as np
from PIL import Image

SIZE = 256
CONTENT = Path(__file__).resolve().parent / "content"


def noise(rng, cells, layers=4, stretch=1):
    """Smooth tileable noise from 0 to 1, `cells` across and `cells * stretch` down."""
    total, weight = np.zeros((SIZE, SIZE)), 1.0
    for _ in range(layers):
        down, across = min(cells * stretch, SIZE), min(cells, SIZE)
        grid = rng.random((down, across))
        y, x = np.arange(SIZE) * down / SIZE, np.arange(SIZE) * across / SIZE
        row, column = y.astype(int), x.astype(int)
        v, u = (y - row)[:, None], (x - column)[None, :]
        u, v = u * u * (3 - 2 * u), v * v * (3 - 2 * v)
        below, right = (row + 1) % down, (column + 1) % across
        total += weight * ((grid[row][:, column] * (1 - u) + grid[row][:, right] * u) * (1 - v)
                           + (grid[below][:, column] * (1 - u) + grid[below][:, right] * u) * v)
        cells, weight = cells * 2, weight / 2
    return (total - total.min()) / (total.max() - total.min())


def save(name, share, low, high):
    colour = np.array(low) + (np.array(high) - np.array(low)) * share[..., None]
    Image.fromarray(colour.clip(0, 255).astype(np.uint8), "RGB").convert("RGBA").save(CONTENT / name)


def stones(rng, count):
    """Rounded stones: 1 at a stone's middle, 0 between them."""
    at, shade = rng.random((count, 2)) * SIZE, rng.random(count)
    y, x = np.mgrid[0:SIZE, 0:SIZE]
    nearest, second, owner = np.full((SIZE, SIZE), 1e9), np.full((SIZE, SIZE), 1e9), np.zeros((SIZE, SIZE), int)
    for index, (cy, cx) in enumerate(at):
        dy, dx = np.abs(y - cy), np.abs(x - cx)
        away = np.hypot(np.minimum(dy, SIZE - dy), np.minimum(dx, SIZE - dx))
        closer = away < nearest
        second = np.where(closer, nearest, np.minimum(second, away))
        owner, nearest = np.where(closer, index, owner), np.where(closer, away, nearest)
    return ((second - nearest) / 7).clip(0, 1) * (0.55 + 0.45 * shade[owner])


rng = np.random.default_rng(12282)
save("grass.png", 0.55 * noise(rng, 6) + 0.45 * noise(rng, 64, 2), (52, 78, 30), (128, 146, 66))
save("dirt.png", 0.6 * noise(rng, 5) + 0.4 * noise(rng, 48, 3), (92, 70, 48), (166, 136, 98))
save("rock.png", (0.65 * noise(rng, 3, 5, 5) + 0.35 * noise(rng, 32, 3)) ** 1.2, (72, 68, 66), (176, 168, 156))
save("scree.png", 0.75 * stones(rng, 260) + 0.25 * noise(rng, 48, 2), (66, 62, 56), (178, 170, 154))

height, width = 512, 1024
up = 1 - 2 * (np.arange(height) + 0.5) / height
share = np.clip(up, 0, 1)[:, None] ** 0.55
sky = np.array((196, 212, 226)) + (np.array((78, 128, 196)) - np.array((196, 212, 226))) * share
sky[up <= 0] = (196, 212, 226)  # the haze the land ends in
Image.fromarray(np.repeat(sky[:, None, :], width, 1).astype(np.uint8), "RGB").convert("RGBA").save(CONTENT / "day.png")

for name in ("grass", "dirt", "rock", "scree"):
    print(name, hashlib.sha256((CONTENT / f"{name}.png").read_bytes()).hexdigest())  # Soil.cs states these
