#!/usr/bin/env python3
"""Writes the coastline fixture's ground textures (content/*.png): sand, turf and rock, each with its normals.

    python3 fixtures/csharp-coastline/generate-ground.py

Each picture repeats. The litter under the trees is the forest fixture's. Needs numpy and Pillow.
"""

import pathlib

import numpy as np
from PIL import Image

HERE = pathlib.Path(__file__).parent / "content"
SIZE = 512


def noise(rng, low, high, slope, stretch=(1.0, 1.0)):
    """Repeating noise of the wavelengths from `high` to `low` cycles a tile, 0 to 1."""
    f = np.fft.fftfreq(SIZE) * SIZE
    fx, fy = np.meshgrid(f * stretch[0], f * stretch[1])
    r = np.hypot(fx, fy)
    band = np.where((r >= low) & (r <= high), np.maximum(r, 1) ** -slope, 0)
    field = np.fft.ifft2(np.fft.fft2(rng.normal(size=(SIZE, SIZE))) * band).real
    field -= field.min()
    return field / field.max()


def strokes(rng, count, length, lift):
    """Blades laid over one another: their heights, repeating at the edges."""
    height = np.zeros((SIZE, SIZE))
    for _ in range(count):
        x, y = rng.uniform(0, SIZE, 2)
        turn, reach, top = rng.uniform(0, 2 * np.pi), rng.uniform(0.6, 1.3) * length, rng.uniform(0.3, 1.0)
        steps = np.linspace(0, 1, int(reach * 1.5))
        curl = rng.uniform(-0.8, 0.8)
        xs = x + np.cos(turn + curl * steps) * steps * reach
        ys = y + np.sin(turn + curl * steps) * steps * reach
        at = (ys.astype(int) % SIZE, xs.astype(int) % SIZE)
        height[at] = np.maximum(height[at], top * (0.35 + 0.65 * steps) * lift)
    return height


def rock(rng, beds=13):
    """Beds lying across the picture, each standing out by its own amount and cracked down through at its own places."""
    y, x = np.mgrid[0:SIZE, 0:SIZE] / SIZE
    across = (y + 0.13 * (noise(rng, 1, 5, 1.4) - 0.5) + 0.06 * (noise(rng, 5, 60, 1.1) - 0.5)) % 1
    along = x + 0.16 * (noise(rng, 2, 40, 1.2) - 0.5)
    cracked = np.clip(3 * noise(rng, 2, 14, 1.0) - 1.1, 0, 1)
    edges = np.concatenate([[0], np.cumsum(rng.uniform(0.3, 2.2, beds))])
    edges /= edges[-1]
    height = np.zeros((SIZE, SIZE))
    for bed in range(beds):
        low, high = edges[bed], edges[bed + 1]
        inside = (across >= low) & (across < high)
        rim = np.minimum(across - low, high - across)
        joints = np.sort(rng.uniform(0, 1, rng.integers(3, 8)))
        gap = np.min([np.abs((along - joint + 0.5) % 1 - 0.5) for joint in joints], axis=0)
        block = np.searchsorted(joints, along % 1) % len(joints)
        stands = rng.uniform(0.5, 0.74) + 0.07 * rng.uniform(-1, 1, len(joints))[block]
        worn = (0.45 + 0.55 * np.clip(rim / 0.016, 0, 1) ** 0.6) * (1 - 0.4 * cracked * (1 - np.clip(gap / 0.007, 0, 1)))
        height = np.where(inside, stands * worn, height)
    grain = 0.62 * noise(rng, 3, 150, 1.0) + 0.22 * noise(rng, 1, 60, 1.0, (0.4, 2.5)) + 0.05 * noise(rng, 80, 256, 0.1)
    return height + grain


def write(name, height, low, high, strength):
    """The colour from `low` to `high` over the height, and the normals of the height."""
    height = (height - height.min()) / (height.max() - height.min())
    low, high = np.array(low), np.array(high)
    colour = low + (high - low) * height[..., None]
    Image.fromarray(np.clip(colour, 0, 255).astype(np.uint8)).save(HERE / f"{name}.png", optimize=True)
    dx = (np.roll(height, -1, 1) - np.roll(height, 1, 1)) * strength
    dy = (np.roll(height, -1, 0) - np.roll(height, 1, 0)) * strength
    normal = np.dstack([-dx, dy, np.ones_like(dx)])
    normal /= np.linalg.norm(normal, axis=2, keepdims=True)
    Image.fromarray(np.round(normal * 127.5 + 127.5).astype(np.uint8)).save(HERE / f"{name}-normal.png", optimize=True)


def main():
    rng = np.random.default_rng(12253)
    y = np.arange(SIZE)[:, None] / SIZE
    warp = noise(rng, 1, 6, 1.6)
    ripples = 0.5 + 0.5 * np.sin(2 * np.pi * (11 * y + 1.5 * warp))
    write("sand", 0.45 * ripples ** 1.4 + 0.35 * noise(rng, 40, 256, 0.2) + 0.5 * noise(rng, 2, 20, 1.1), (178, 160, 128), (232, 216, 184), 2.2)
    turf = 0.4 * noise(rng, 2, 24, 1.0) + 0.8 * strokes(rng, 9000, 26, 1)
    write("turf", turf, (96, 100, 66), (214, 214, 150), 2.6)
    write("rock", rock(rng), (70, 65, 62), (222, 212, 198), 7.0)


if __name__ == "__main__":
    main()
