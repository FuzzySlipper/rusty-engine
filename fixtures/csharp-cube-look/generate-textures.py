"""The cube scenes' pictures: deterministic, tileable, quiet over long stretches.

Most have one texel for a cube, so a picture's marks and the cubes that stand out of it are one size; the
shader adds a faint grain inside each. The few that show something finer have FINE texels for a cube.
"""
from pathlib import Path

import numpy as np
from PIL import Image

FINE = 4
OUT = Path(__file__).resolve().parent / "content" / "textures"


def smooth(rng, high, wide, down, across, layers=4, fade=0.5):
    """Tileable noise from 0 to 1, `down` by `across` swells a picture."""
    total, weight = np.zeros((high, wide)), 1.0
    for _ in range(layers):
        down, across = min(down, high), min(across, wide)
        grid = rng.random((down, across))
        y, x = np.arange(high) * down / high, np.arange(wide) * across / wide
        row, column = y.astype(int), x.astype(int)
        v, u = (y - row)[:, None], (x - column)[None, :]
        u, v = u * u * (3 - 2 * u), v * v * (3 - 2 * v)
        below, right = (row + 1) % down, (column + 1) % across
        total += weight * ((grid[row][:, column] * (1 - u) + grid[row][:, right] * u) * (1 - v)
                           + (grid[below][:, column] * (1 - u) + grid[below][:, right] * u) * v)
        down, across, weight = down * 2, across * 2, weight * fade
    return (total - total.min()) / (total.max() - total.min())


def fine(picture):
    """Each cube of a picture drawn FINE texels wide."""
    return np.repeat(np.repeat(picture, FINE, 0), FINE, 1)


def blend(low, high, share):
    return np.array(low, float) + (np.array(high, float) - np.array(low, float)) * share[..., None]


def save(name, picture):
    OUT.mkdir(parents=True, exist_ok=True)
    Image.fromarray(picture.clip(0, 255).astype(np.uint8), "RGB").save(OUT / f"{name}.png", optimize=True)


def streaks(rng, size, count, longest, straight=1.0):
    """Runs of water or grease, a cube wide, that fade as they go down."""
    lines = np.zeros((size, size))
    for _ in range(count):
        x, y, long = rng.integers(size), rng.integers(size), rng.integers(4, longest)
        strength = rng.uniform(0.3, 1)
        for step in range(long):
            lines[(y + step) % size, x % size] = max(lines[(y + step) % size, x % size], strength * (1 - step / long))
            if rng.random() > straight:
                x += rng.choice((-1, 1))
    return lines


def chips(rng, size, count, largest):
    """Where paint has come off, in small ragged clumps."""
    bare = np.zeros((size, size), bool)
    for _ in range(count):
        x, y = rng.integers(size), rng.integers(size)
        for _ in range(rng.integers(1, largest)):
            bare[y % size, x % size] = True
            x, y = x + rng.integers(-1, 2), y + rng.integers(-1, 2)
    return bare


def painted(name, seed, paint, primer, metal, wear):
    """Painted plate: blotched, streaked, chipped to primer and here and there to metal."""
    rng, size = np.random.default_rng(seed), 128
    blotch = smooth(rng, size, size, 5, 7)
    picture = blend(np.array(paint) * 0.84, np.array(paint) * 1.1, blotch)
    picture *= 1 - 0.30 * streaks(rng, size, int(150 * wear), 34, 0.96)[..., None]
    worn = smooth(rng, size, size, 6, 6) > 0.52
    primed = chips(rng, size, int(260 * wear), 7) & worn
    bare = chips(rng, size, int(90 * wear), 4) & worn
    picture[primed] = np.array(primer) * (0.85 + 0.3 * rng.random((primed.sum(), 1)))
    picture[bare] = np.array(metal) * (0.8 + 0.4 * rng.random((bare.sum(), 1)))
    save(name, picture)


def metal(name, seed, low, high, rusty, share):
    """Bare plate: faint rolled lines, and rust that spreads in patches."""
    rng, size = np.random.default_rng(seed), 128
    rolled = 0.65 * smooth(rng, size, size, 4, 5) + 0.35 * smooth(rng, size, size, 96, 3, 2)
    picture = blend(low, high, rolled)
    spread = smooth(rng, size, size, 7, 7, 5) + 0.5 * streaks(rng, size, 60, 24, 0.95)
    eaten = np.clip((spread - (1 - share)) * 5, 0, 1)
    speckled = eaten * (0.55 + 0.45 * rng.random((size, size)))
    picture = blend(picture, np.array(rusty) * (0.75 + 0.5 * rng.random((size, size, 1))), speckled)
    save(name, picture)


def tread(seed):
    """Chequer plate: lugs that lean one way and the other, worn bright along the ways people take."""
    rng, size = np.random.default_rng(seed), 64
    base = blend((86, 88, 92), (124, 124, 122), smooth(rng, size, size, 4, 4))
    plate = fine(base)
    lug = np.zeros((16, 16))
    for step in range(5):
        lug[2 + step, 1 + step] = lug[2 + step, 2 + step] = 1
        lug[13 - step, 9 + step] = lug[13 - step, 10 + step] = 1
        lug[10 + step, 1 + step] = lug[10 + step, 2 + step] = 1
        lug[5 - step, 9 + step] = lug[5 - step, 10 + step] = 1
    lugs = np.tile(lug, (size * FINE // 16, size * FINE // 16))
    under = np.roll(lugs, 1, 0) * (1 - lugs)
    oil = fine(np.clip((smooth(rng, size, size, 3, 3) - 0.6) * 3, 0, 1))
    save("tread", plate * ((1 + 0.42 * lugs - 0.38 * under) * (1 - 0.45 * oil))[..., None])


def hazard(seed):
    """Warning stripes, scuffed to the metal."""
    rng, size = np.random.default_rng(seed), 48
    y, x = np.mgrid[0:size, 0:size]
    yellow = (x + y) % 8 < 4
    picture = np.where(yellow[..., None], (206, 142, 26), (30, 28, 27)).astype(float)
    picture *= (0.8 + 0.3 * smooth(rng, size, size, 4, 4))[..., None]
    scuffed = chips(rng, size, 60, 7)
    picture[scuffed] = np.array((104, 100, 96)) * (0.7 + 0.5 * rng.random((scuffed.sum(), 1)))
    save("hazard", picture)


def lamp(seed):
    """A lamp's diffuser: ribs a cube apart, bright along the tube behind them."""
    rng, size = np.random.default_rng(seed), 16 * FINE
    y, _ = np.mgrid[0:size, 0:size]
    rib = 1 - 0.16 * (y % FINE == 0)
    picture = np.array((255, 238, 205), float) * rib[..., None]
    save("lamp", picture * (0.94 + 0.06 * rng.random(picture.shape[:2]))[..., None])


def screen(seed):
    """A terminal: lines of what might be words, and a bar chart."""
    rng, size = np.random.default_rng(seed), 128
    picture = np.full((size, size, 3), (3, 16, 7), float)
    for y in range(3, size, 4):
        if rng.random() < 0.2:
            continue
        x = 3 + int(rng.integers(0, 3)) * 4
        while x < size * rng.uniform(0.35, 0.95):
            long = int(rng.integers(2, 9))
            picture[y:y + 2, x:min(x + long, size - 2)] = (70, 255, 110)
            x += long + 2
    for bar in range(8):
        tall = int(rng.integers(4, 26))
        picture[size - 4 - tall:size - 4, size - 44 + bar * 5:size - 41 + bar * 5] = (255, 176, 40)
    save("screen", picture)


def slime(seed):
    """Something that glows, in slow whorls."""
    rng, size = np.random.default_rng(seed), 64
    whorl = smooth(rng, size, size, 5, 5, 4)
    line = 1 - np.clip(np.abs(whorl - 0.5) * 9, 0, 1)
    picture = blend((14, 92, 16), (120, 255, 70), 0.35 * whorl + 0.65 * line)
    save("slime", picture)


def ground(name, seed, low, high, spot, share, swells=6):
    """Earth, sand, turf or snow: swells of tone, and scattered odd cubes."""
    rng, size = np.random.default_rng(seed), 128
    picture = blend(low, high, 0.6 * smooth(rng, size, size, swells, swells, 5, 0.65) + 0.4 * rng.random((size, size)))
    odd = rng.random((size, size)) < share
    picture[odd] = np.array(spot) * (0.8 + 0.4 * rng.random((odd.sum(), 1)))
    save(name, picture)


def stone(name, seed, low, high, crack, moss=None):
    """Weathered stone: beds, pits, and hair cracks a cube wide."""
    rng, size = np.random.default_rng(seed), 128
    beds = 0.5 * smooth(rng, size, size, 11, 4) + 0.3 * smooth(rng, size, size, 24, 24, 3) + 0.2 * rng.random((size, size))
    picture = blend(low, high, beds)
    if crack is not None:
        line = np.abs(smooth(rng, size, size, 5, 6, 4) - 0.5) < 0.008
        picture[line | (rng.random((size, size)) < 0.02)] = np.array(crack)
    if moss is not None:
        grown = np.clip((smooth(rng, size, size, 7, 7, 5) - 0.62) * 6, 0, 1) * (rng.random((size, size)) > 0.3)
        picture = blend(picture, np.array(moss) * (0.8 + 0.4 * rng.random((size, size, 1))), grown)
    save(name, picture)


def wood(name, seed, low, high, dark, board):
    """Timber along the picture's height: grain that wanders, a dark seam every `board` cubes."""
    rng, size = np.random.default_rng(seed), 128
    grain = 0.55 * smooth(rng, size, size, 3, 42, 3) + 0.25 * smooth(rng, size, size, 8, 64, 2) + 0.2 * rng.random((size, size))
    picture = blend(low, high, grain)
    if board:
        shade = rng.uniform(0.82, 1.12, size // board)
        picture *= np.repeat(shade, board)[None, :, None]
        picture[:, ::board] = picture[:, ::board] * 0.35 + np.array(dark) * 0.65
    knots = chips(rng, size, 24, 3)
    picture[knots] = np.array(dark)
    save(name, picture)


def plaster(seed):
    """Limewash: brushed, damp near nothing in particular, hair cracks."""
    rng, size = np.random.default_rng(seed), 128
    brushed = 0.45 * smooth(rng, size, size, 6, 6, 5) + 0.35 * smooth(rng, size, size, 9, 40, 2) + 0.2 * rng.random((size, size))
    picture = blend((176, 156, 122), (226, 208, 172), brushed)
    crack = np.abs(smooth(rng, size, size, 4, 4, 5) - 0.5) < 0.006
    picture[crack] = (120, 100, 76)
    save("plaster", picture)


def sky(name, seed, over, middle, low, below):
    """A clear sky from overhead to the haze at its edge, and the ground's haze under it."""
    rng, high, wide = np.random.default_rng(seed), 512, 1024
    up = np.sin(np.linspace(np.pi / 2, -np.pi / 2, high))
    picture = np.stack([np.interp(up, (-1, -0.02, 0.0, 0.10, 0.42, 1), [stop[part] for stop in (below, below, low, low, middle, over)])
                        for part in range(3)], -1)
    picture = np.repeat(picture[:, None], wide, 1) + rng.random((high, wide, 1)) - 0.5
    path = OUT.parent / "skies" / f"{name}.png"
    path.parent.mkdir(parents=True, exist_ok=True)
    Image.fromarray(picture.clip(0, 255).round().astype(np.uint8), "RGB").save(path, optimize=True)


painted("panel", 1, (128, 146, 98), (106, 84, 62), (100, 104, 104), 1.0)
painted("olive", 2, (70, 82, 46), (92, 62, 42), (78, 82, 84), 1.1)
painted("steel", 3, (94, 102, 118), (72, 62, 58), (138, 142, 148), 0.8)
painted("dark", 4, (46, 50, 60), (70, 52, 42), (92, 96, 102), 0.7)
painted("ochre", 5, (140, 114, 70), (94, 68, 50), (108, 106, 102), 1.3)
metal("pipe", 6, (96, 92, 88), (142, 136, 126), (128, 70, 34), 0.42)
metal("rust", 7, (80, 56, 44), (116, 78, 54), (134, 84, 46), 0.5)
metal("floor", 8, (80, 84, 92), (118, 120, 126), (116, 98, 68), 0.42)
tread(9)
hazard(10)
lamp(11)
screen(12)
slime(13)
stone("rock", 20, (112, 106, 102), (176, 168, 158), (84, 78, 75))
stone("ashlar", 28, (138, 132, 120), (184, 176, 160), None)
stone("mossy", 21, (104, 100, 94), (160, 154, 142), (62, 58, 54), (104, 112, 48))
ground("sand", 22, (178, 116, 54), (230, 168, 92), (244, 198, 124), 0.012)
ground("earth", 23, (74, 44, 32), (116, 70, 48), (146, 98, 70), 0.05)
ground("moss", 24, (52, 78, 46), (92, 122, 68), (128, 146, 74), 0.05)
ground("snow", 25, (206, 220, 238), (246, 250, 255), (184, 206, 236), 0.05)
ground("ice", 26, (104, 176, 220), (168, 220, 244), (206, 236, 250), 0.02)
ground("strata", 27, (116, 72, 54), (172, 116, 82), (196, 142, 98), 0.02)
ground("leaf", 30, (150, 160, 140), (232, 240, 214), (255, 255, 236), 0.06, 12)
ground("turf", 31, (62, 88, 42), (108, 132, 62), (138, 150, 78), 0.05)
ground("cobble", 32, (92, 88, 84), (142, 136, 128), (164, 156, 144), 0.05, 20)
wood("timber", 33, (74, 46, 28), (128, 84, 52), (44, 28, 18), 0)
wood("planks", 34, (112, 76, 46), (164, 118, 74), (58, 36, 22), 4)
wood("bark", 35, (66, 44, 32), (126, 90, 66), (40, 26, 20), 0)
ground("shingle", 36, (88, 62, 52), (134, 98, 80), (104, 104, 74), 0.03, 9)
plaster(37)
sky("morning", 50, (74, 122, 196), (118, 164, 222), (196, 214, 234), (172, 186, 204))
sky("summer", 51, (72, 120, 194), (122, 168, 222), (204, 218, 232), (150, 168, 176))
