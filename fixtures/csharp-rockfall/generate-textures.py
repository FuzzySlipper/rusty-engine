"""Deterministic 512x512 tileable textures for the cliff: weathered rock, the fresh rock inside it, and turf."""
import hashlib
from pathlib import Path

import numpy as np
from PIL import Image

SIZE = 512
CONTENT = Path(__file__).resolve().parent / "content"


def noise(rng, across, down, layers=5):
    """Smooth tileable noise from 0 to 1."""
    total, weight = np.zeros((SIZE, SIZE)), 1.0
    for _ in range(layers):
        across, down = min(across, SIZE), min(down, SIZE)
        grid = rng.random((down, across))
        y, x = np.arange(SIZE) * down / SIZE, np.arange(SIZE) * across / SIZE
        row, column = y.astype(int), x.astype(int)
        v, u = (y - row)[:, None], (x - column)[None, :]
        u, v = u * u * (3 - 2 * u), v * v * (3 - 2 * v)
        below, right = (row + 1) % down, (column + 1) % across
        total += weight * ((grid[row][:, column] * (1 - u) + grid[row][:, right] * u) * (1 - v)
                           + (grid[below][:, column] * (1 - u) + grid[below][:, right] * u) * v)
        across, down, weight = across * 2, down * 2, weight * 0.55
    return (total - total.min()) / (total.max() - total.min())


def save(name, share, *colours):
    at = share.clip(0, 1) * (len(colours) - 1)
    low = np.minimum(at.astype(int), len(colours) - 2)
    table = np.array(colours, float)
    colour = table[low] + (table[low + 1] - table[low]) * (at - low)[..., None]
    Image.fromarray(colour.clip(0, 255).astype(np.uint8), "RGB").convert("RGBA").save(CONTENT / name, optimize=True)
    print(name, hashlib.sha256((CONTENT / name).read_bytes()).hexdigest())  # Rock.cs states these


rng = np.random.default_rng(12278)
beds = 0.5 * noise(rng, 3, 14) + 0.5 * noise(rng, 10, 12)
cracks = (np.abs(noise(rng, 6, 5) - 0.5) * 9).clip(0, 1) ** 0.5
save("weathered.png", (0.25 + 0.75 * beds) * (0.45 + 0.55 * cracks), (38, 36, 34), (92, 86, 78), (138, 130, 116), (172, 164, 146))
grain = 0.45 * noise(rng, 8, 8) + 0.55 * noise(rng, 90, 90, 3)
save("fresh.png", grain, (128, 104, 82), (176, 148, 118), (214, 190, 160))
save("turf.png", 0.25 * noise(rng, 9, 9, 6) + 0.75 * noise(rng, 90, 90, 3), (52, 56, 30), (86, 92, 48), (128, 124, 78))
