"""Deterministic pictures of the three grounds, a grain and the sky.
Run from this directory (numpy and Pillow): python3 generate-textures.py. It prints the identities Land.cs names."""
from hashlib import sha256
from pathlib import Path

import numpy as np
from PIL import Image

SIZE = 512
CONTENT = Path(__file__).resolve().parent / "content"
rng = np.random.default_rng(12376)


def noise(cells):
    """Smooth tileable noise, -0.5 to 0.5."""
    grid = rng.random((cells, cells))
    at = np.arange(SIZE) * cells / SIZE
    low = at.astype(int)
    t = at - low
    t = t * t * (3 - 2 * t)
    high = (low + 1) % cells
    u, v = t[None, :], t[:, None]
    top = grid[low][:, low] * (1 - u) + grid[low][:, high] * u
    under = grid[high][:, low] * (1 - u) + grid[high][:, high] * u
    return top * (1 - v) + under * v - 0.5


def encoded(linear):
    linear = linear.clip(0, 1)
    return (np.where(linear <= 0.0031308, linear * 12.92, 1.055 * linear ** (1 / 2.4) - 0.055) * 255).round().astype(np.uint8)


def save(name, linear, alpha=None):
    image = Image.fromarray(encoded(linear), "RGB")
    if alpha is not None:
        image.putalpha(Image.fromarray((alpha.clip(0, 1) * 255).astype(np.uint8), "L"))
    image.save(CONTENT / name, optimize=True)
    print(name, sha256((CONTENT / name).read_bytes()).hexdigest())


def ground(name, colour, grain, lumps, ripples=0.0):
    v = np.arange(SIZE)[:, None] / SIZE
    wave = np.sin(v * 22 * np.pi * 2 + noise(6) * 5) * ripples
    shade = 1 + (rng.random((SIZE, SIZE)) - 0.5) * grain + (noise(8) + noise(24) * 0.7 + noise(80) * 0.5) * lumps + wave
    save(name, np.array(colour)[None, None] * shade[..., None])


ground("snow.png", (0.80, 0.83, 0.88), 0.05, 0.07)
ground("mud.png", (0.125, 0.085, 0.052), 0.35, 0.75)
ground("sand.png", (0.52, 0.41, 0.27), 0.22, 0.12, 0.05)

y, x = np.mgrid[0:32, 0:32] / 15.5 - 1
save("grain.png", np.ones((32, 32, 3)), (1.3 - np.hypot(x, y) * 1.6).clip(0, 1))


def eased(low, high, value):
    t = ((value - low) / (high - low)).clip(0, 1)
    return t * t * (3 - 2 * t)


# A clear winter afternoon, the sun low where Product.cs has it.
WIDE, HIGH = 1024, 512
up = (0.5 - (np.arange(HIGH)[:, None] + 0.5) / HIGH) * np.pi
turn = (np.arange(WIDE)[None, :] + 0.5) / WIDE * 2 * np.pi
toward = np.array([0.8, 0.36, -0.42]) / np.linalg.norm([0.8, 0.36, -0.42])
way = np.stack([np.sin(turn) * np.cos(up), np.broadcast_to(np.sin(up), (HIGH, WIDE)), -np.cos(turn) * np.cos(up)], -1)
glow = (0.4 * (way @ toward).clip(0, 1) ** 6)[..., None] * np.array([1, 0.8, 0.55])
rise = eased(-0.02, 0.55, way[..., 1])[..., None]
above = eased(-0.03, 0.0, way[..., 1])[..., None]
sky = np.array([0.72, 0.78, 0.86]) * (1 - rise) + np.array([0.12, 0.28, 0.66]) * rise + glow
save("sky.png", np.array([0.5, 0.51, 0.53]) * (1 - above) + sky * above)
