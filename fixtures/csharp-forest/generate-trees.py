#!/usr/bin/env python3
"""Writes the forest fixture's four species (content/*.mesh) and their textures.

    python3 fixtures/csharp-forest/generate-trees.py

A broad oak, a tiered pine, a sparse birch and a low shrub, each one mesh of two
groups: slot 0 its bark, opaque; slot 1 its leaves, masked cards. The same files
are the reference, the source of the cards and the product's trees
(render-wgpu `examples/forest_cards`, `Species.cs`). Needs numpy and Pillow.

A `.mesh` file, little-endian: u32 vertices, u32 bark indices, u32 leaf indices;
then per vertex 3 f32 position, 3 f32 normal, 2 f32 uv and 4 u8 colour (rgb a
linear multiplier over 255, alpha the wind's flutter weight); then the u32
indices, bark first.
"""

import math
import pathlib
import struct

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

HERE = pathlib.Path(__file__).parent / "content"
UP = np.array([0.0, 1.0, 0.0])


def unit(v):
    return v / max(np.linalg.norm(v), 1e-9)


class Tree:
    """A mesh of bark tubes and leaf cards."""

    def __init__(self, seed):
        self.rng = np.random.default_rng(seed)
        self.vertices = []
        self.bark = []
        self.leaves = []

    def vertex(self, position, normal, uv, colour):
        self.vertices.append((*position, *normal, *uv, *colour))
        return len(self.vertices) - 1

    def tube(self, points, radii, sides, repeat=1.0):
        """A tapering tube along `points`, its bark running up it."""
        points = [np.asarray(p, float) for p in points]
        side = unit(np.cross(points[1] - points[0], np.array([0.31, 0.2, 0.93])))
        rings, along = [], 0.0
        for i, (point, radius) in enumerate(zip(points, radii)):
            ahead = unit(points[min(i + 1, len(points) - 1)] - points[max(i - 1, 0)])
            side = unit(side - ahead * side.dot(ahead))
            other = np.cross(ahead, side)
            if i:
                along += np.linalg.norm(point - points[i - 1])
            ring = []
            for s in range(sides + 1):
                angle = s * math.tau / sides
                out = side * math.cos(angle) + other * math.sin(angle)
                shade = 0.72 + 0.28 * min(1.0, point[1] / 1.5)
                ring.append(self.vertex(point + out * radius, out, (s / sides * repeat, along * 0.5),
                                        (shade, shade, shade, 0.0)))
            rings.append(ring)
        for a, b in zip(rings, rings[1:]):
            for s in range(sides):
                self.bark += [a[s], a[s + 1], b[s + 1], a[s], b[s + 1], b[s]]

    def path(self, start, direction, length, steps, wander, rise):
        """A wandering path: `rise` bends it up (or down) as it goes."""
        points, heading = [np.asarray(start, float)], unit(np.asarray(direction, float))
        for _ in range(steps):
            heading = unit(heading + self.rng.normal(0, wander, 3) + UP * rise)
            points.append(points[-1] + heading * length / steps)
        return points

    def card(self, base, along, facing, width, height, crown, spread, shade):
        """A leaf card growing `along` from its stem at `base`, bent along its middle.

        Its normals lean `spread` of the way from its own toward outward from the
        crown's centre, so a crown shades as a volume."""
        along = unit(along)
        across = unit(np.cross(along, facing))
        face = np.cross(across, along)
        # Its front is the side turned out of the crown, so its normals are its front's.
        if (base + along * height / 2 - crown).dot(face) < 0:
            across, face = -across, -face
        tint = self.rng.uniform(0.86, 1.1)
        warm = self.rng.uniform(0.94, 1.08)
        rows = []
        for v, bend in ((0.0, 0.0), (0.5, 0.07), (1.0, 0.0)):
            row = []
            for u in (0.0, 1.0):
                at = base + across * (u - 0.5) * width + along * v * height + face * bend * height
                own = unit(face + across * (u - 0.5) * 0.7 + along * (v - 0.5) * -0.4)
                out = unit(at - crown)
                normal = unit(own * (1 - spread) + out * spread)
                s = min(1.0, shade * tint)
                row.append(self.vertex(at, normal, (u, 1.0 - v),
                                       (min(1.0, s * warm), s, s * 0.95, 0.25 + 0.75 * v)))
            rows.append(row)
        for (a, b), (c, d) in zip(rows, rows[1:]):
            self.leaves += [a, b, d, a, d, c]

    def write(self, name):
        indices = self.bark + self.leaves
        data = bytearray(struct.pack("<3I", len(self.vertices), len(self.bark), len(self.leaves)))
        for v in self.vertices:
            data += struct.pack("<8f", *v[:8])
            data += bytes(int(round(255 * min(max(c, 0.0), 1.0))) for c in v[8:12])
        data += np.asarray(indices, "<u4").tobytes()
        (HERE / f"{name}.mesh").write_bytes(data)
        points = np.array([v[:3] for v in self.vertices])
        print(f"{name}: {len(self.vertices)} vertices, {len(self.bark) // 3} bark and "
              f"{len(self.leaves) // 3} leaf triangles ({len(self.leaves) // 12} cards), "
              f"bounds {points.min(0).round(1)} to {points.max(0).round(1)}, {len(data) / 1e3:.0f} kB")


def around(rng, tilt, turn):
    """A direction `tilt` radians from up, `turn` about it."""
    return np.array([math.sin(tilt) * math.cos(turn), math.cos(tilt), math.sin(tilt) * math.sin(turn)])


def depth_shade(at, crown, reach, floor):
    """Darker toward the crown's middle, where its own leaves shade it."""
    away = np.linalg.norm((at - crown) / reach)
    return floor + (1 - floor) * min(1.0, away) ** 1.5


def oak():
    tree = Tree(11)
    rng = tree.rng
    trunk = tree.path((0, -0.3, 0), UP, 6.2, 7, 0.07, 0.08)
    tree.tube(trunk, [0.62, 0.46, 0.4, 0.36, 0.32, 0.28, 0.22, 0.16], 10, 2)
    crown, reach = np.array([0, 8.0, 0]), np.array([7.0, 5.2, 7.0])

    def leaves(at, heading, count, size):
        for _ in range(count):
            along = unit(heading * 0.6 + rng.normal(0, 0.8, 3))
            width = size * rng.uniform(0.8, 1.2)
            at_ = at + rng.normal(0, 0.16, 3)
            tree.card(at_, along, rng.normal(0, 1, 3) + UP * 0.7, width, width, crown, 0.55,
                      depth_shade(at_, crown, reach, 0.42))

    for limb in range(9):
        turn = limb * 2.4 + rng.uniform(-0.25, 0.25)
        start = trunk[3 + limb % 5]
        length = rng.uniform(5.2, 6.2) * (1.0 if limb < 6 else 0.8)
        tilt = [1.25, 1.05, 0.85, 1.15, 0.7, 0.95, 0.5, 0.35, 0.75][limb]
        limb_path = tree.path(start, around(rng, tilt, turn), length, 6, 0.13, 0.09)
        thick = rng.uniform(0.17, 0.22)
        tree.tube(limb_path, np.linspace(thick, 0.05, 7), 6)
        for step in range(2, 7):
            for fork in range(2):
                heading = unit(limb_path[step] - limb_path[step - 1])
                side = unit(heading + rng.normal(0, 0.75, 3) + UP * 0.2)
                bough = tree.path(limb_path[step], side, rng.uniform(1.8, 2.8), 4, 0.2, 0.05)
                tree.tube(bough, np.linspace(0.06, 0.018, 5), 4)
                for joint in range(1, 5):
                    twig_heading = unit(bough[joint] - bough[joint - 1])
                    if joint >= 2:
                        twig = tree.path(bough[joint], unit(twig_heading + rng.normal(0, 0.8, 3)),
                                         rng.uniform(0.5, 0.9), 2, 0.2, 0.05)
                        tree.tube(twig, [0.018, 0.012, 0.005], 3)
                        leaves(twig[-1], twig_heading, 5, 1.2)
                    leaves(bough[joint], twig_heading, 2, 1.1)
    tree.write("oak")


def pine():
    tree = Tree(23)
    rng = tree.rng
    height = 20.0
    trunk = [np.array([0.12 * math.sin(h * 0.35), h, 0.1 * math.sin(h * 0.28 + 1)])
             for h in np.linspace(-0.3, height, 12)]
    tree.tube(trunk, np.linspace(0.34, 0.03, 12), 8, 2)

    def on_trunk(h):
        return np.array([np.interp(h, [p[1] for p in trunk], [p[axis] for p in trunk]) for axis in range(3)])

    h, tier = 3.2, 0
    while h < height - 0.3:
        share = (height - h) / (height - 3.2)
        reach = 0.35 + 4.1 * share ** 0.85
        count = 7 if share > 0.35 else 5
        for branch in range(count):
            turn = tier * 0.9 + branch * math.tau / count + rng.uniform(-0.18, 0.18)
            length = reach * rng.uniform(0.82, 1.12)
            start = on_trunk(h + rng.uniform(-0.12, 0.12))
            tilt = 1.35 + 0.28 * share
            bough = tree.path(start, around(rng, tilt, turn), length, 4, 0.05, 0.035)
            tree.tube(bough, np.linspace(0.02 + 0.035 * share, 0.008, 5), 4)
            sprays = max(2, int(length * 2.4))
            for spray in range(sprays):
                t = (spray + 0.8) / sprays
                at = bough[0] + (bough[-1] - bough[0]) * t
                seg = min(int(t * 4), 3)
                at = bough[seg] + (bough[seg + 1] - bough[seg]) * min(t * 4 - seg, 1.0)
                heading = unit(bough[seg + 1] - bough[seg])
                size = (0.62 + 0.55 * share) * rng.uniform(0.85, 1.15)
                for side in ((-0.75, 0.75) if t < 0.93 else (0.0,)):
                    flat = np.cross(heading, UP)
                    along = unit(heading + flat * side + UP * rng.uniform(-0.28, 0.02))
                    axis = on_trunk(h)
                    out = np.linalg.norm((at - axis)[[0, 2]]) / max(reach, 0.1)
                    tree.card(at, along, UP + rng.normal(0, 0.22, 3), size * 0.95, size * 1.25,
                              axis - UP * 1.5, 0.35, 0.38 + 0.62 * min(1.0, out) ** 1.2)
        h += 0.42 + 0.5 * share
        tier += 1
    for _ in range(4):
        tree.card(on_trunk(height - 0.6), around(rng, 0.25, rng.uniform(0, math.tau)), rng.normal(0, 1, 3), 0.5, 0.9,
                  on_trunk(height - 2), 0.35, 1.0)
    tree.write("pine")


def birch():
    tree = Tree(37)
    rng = tree.rng
    trunk = tree.path((0, -0.3, 0), (0.08, 1, 0.02), 13.5, 10, 0.045, 0.05)
    tree.tube(trunk, np.linspace(0.17, 0.02, 11), 7, 1)
    crown = np.array([0.6, 9.0, 0.2])
    for branch in range(26):
        t = 0.3 + 0.68 * (branch + rng.uniform(0, 0.8)) / 26
        at = t * 10
        start = trunk[int(at)] + (trunk[min(int(at) + 1, 10)] - trunk[int(at)]) * (at % 1)
        length = 3.3 * (1 - t) ** 0.65 * rng.uniform(0.75, 1.15) + 0.45
        bough = tree.path(start, around(rng, rng.uniform(0.6, 0.95), branch * 2.4 + rng.uniform(-0.3, 0.3)),
                          length, 5, 0.08, -0.04)
        tree.tube(bough, np.linspace(0.035 * (1.15 - t) + 0.008, 0.006, 6), 4)
        for joint in range(2, 6):
            for _ in range(2):
                heading = unit(bough[joint] - bough[joint - 1])
                twig = tree.path(bough[joint], unit(heading + rng.normal(0, 0.6, 3)), rng.uniform(0.45, 0.95), 3,
                                 0.1, -0.22)
                tree.tube(twig, [0.008, 0.006, 0.004, 0.003], 3)
                for knot in (1, 2, 3):
                    along = unit(twig[knot] - twig[knot - 1] + rng.normal(0, 0.4, 3) - UP * 0.5)
                    size = rng.uniform(0.62, 0.9)
                    tree.card(twig[knot], along, rng.normal(0, 1, 3) + UP * 0.3, size, size, crown, 0.35,
                              rng.uniform(0.75, 1.0))
    tree.write("birch")


def shrub():
    tree = Tree(53)
    rng = tree.rng
    crown = np.array([0, 0.3, 0])
    for stem in range(13):
        turn = stem * 2.4 + rng.uniform(-0.3, 0.3)
        tilt = 0.18 + 0.85 * ((stem % 5) / 4) * rng.uniform(0.8, 1.1)
        start = np.array([math.cos(turn), 0, math.sin(turn)]) * 0.1 - UP * 0.05
        path = tree.path(start, around(rng, tilt, turn), rng.uniform(1.2, 1.7), 5, 0.12, 0.02)
        tree.tube(path, np.linspace(0.022, 0.006, 6), 4)
        for joint in range(2, 6):
            for _ in range(5):
                heading = unit(path[joint] - path[joint - 1])
                at = path[joint] + rng.normal(0, 0.06, 3)
                size = rng.uniform(0.34, 0.5)
                tree.card(at, unit(heading * 0.5 + rng.normal(0, 0.7, 3) + UP * 0.2), rng.normal(0, 1, 3) + UP * 0.6,
                          size, size, crown, 0.5, 0.5 + 0.5 * min(1.0, np.linalg.norm(at - crown) / 1.3))
    tree.write("shrub")


# ---------------------------------------------------------------- textures

TEXELS = 512
SUPER = 4


class Spray:
    """Leaves drawn over each other: colour with coverage, and a normal map of their tilts."""

    def __init__(self, seed):
        self.rng = np.random.default_rng(seed)
        side = TEXELS * SUPER
        self.side = side
        self.colour = Image.new("RGBA", (side, side), (0, 0, 0, 0))
        self.normal = Image.new("RGB", (side, side), (128, 128, 255))
        self.draw = ImageDraw.Draw(self.colour)
        self.tilt = ImageDraw.Draw(self.normal)

    def at(self, p):
        """(x across -0.5 to 0.5, y up 0 to 1) in pixels."""
        return ((p[0] + 0.5) * self.side, (1 - p[1]) * self.side)

    def stem(self, a, b, width, colour):
        self.draw.line([self.at(a), self.at(b)], fill=(*colour, 255), width=max(1, int(width * self.side)))
        self.tilt.line([self.at(a), self.at(b)], fill=(128, 128, 255), width=max(1, int(width * self.side)))

    def leaf(self, base, angle, length, outline, colour, fold=0.35):
        """A leaf from `base` along `angle` (0 up), `outline` its half width along it."""
        ahead = np.array([math.sin(angle), math.cos(angle)])
        across = np.array([ahead[1], -ahead[0]])
        rib = [base + ahead * length * t for t, _ in outline]
        jitter = self.rng.uniform(0.78, 1.18)
        lean = self.rng.normal(0, 0.28, 2)
        for side, light in ((-1, 0.9), (1, 1.08)):
            edge = [r + across * side * w * length for r, (_, w) in zip(rib, outline)]
            shape = [self.at(p) for p in rib + edge[::-1]]
            shade = tuple(int(min(255, c * jitter * light)) for c in colour)
            self.draw.polygon(shape, fill=(*shade, 255))
            slope = lean - across * side * fold * -1
            n = unit(np.array([slope[0], slope[1], 1.0]))
            self.tilt.polygon(shape, fill=tuple(int(127.5 + 127.5 * c) for c in n))
        light = tuple(int(min(255, c * jitter * 1.3 + 12)) for c in colour)
        self.draw.line([self.at(rib[0]), self.at(rib[-1])], fill=(*light, 255), width=max(1, int(0.0035 * self.side)))

    def save(self, name, normal=False):
        colour = np.asarray(self.colour, float) / 255
        # Averaged down in linear light over the covered part; what no leaf covers takes the
        # nearest leaves' colour, so a filtered edge keeps the leaf's own.
        a = colour[..., 3:]
        rgb = np.where(colour[..., :3] <= 0.04045, colour[..., :3] / 12.92, ((colour[..., :3] + 0.055) / 1.055) ** 2.4)
        block = lambda x: x.reshape(TEXELS, SUPER, TEXELS, SUPER, -1).mean((1, 3))
        alpha = block(a)
        rgb = block(rgb * a) / np.maximum(alpha, 1e-6)
        rgb = spread(rgb, alpha[..., 0])
        rgb = np.where(rgb <= 0.0031308, rgb * 12.92, 1.055 * np.maximum(rgb, 1e-9) ** (1 / 2.4) - 0.055)
        out = np.concatenate([rgb, alpha], -1)
        Image.fromarray((out.clip(0, 1) * 255 + 0.5).astype(np.uint8), "RGBA").save(HERE / f"{name}.png", optimize=True)
        if normal:
            n = block(np.asarray(self.normal, float) / 255)
            n = spread(n, alpha[..., 0])
            Image.fromarray((n * 255 + 0.5).astype(np.uint8), "RGB").save(HERE / f"{name}-normal.png", optimize=True)


def spread(values, alpha):
    """`values` where nothing is covered, filled from the covered ones nearby."""
    filled = values.copy()
    levels = [(values * alpha[..., None], alpha)]
    while levels[-1][1].shape[0] > 1:
        v, w = levels[-1]
        half = v.shape[0] // 2
        levels.append((v.reshape(half, 2, half, 2, -1).sum((1, 3)), w.reshape(half, 2, half, 2).sum((1, 3))))
    base = levels[-1][0] / max(levels[-1][1].item(), 1e-6)
    for v, w in reversed(levels[:-1]):
        base = np.repeat(np.repeat(base, 2, 0), 2, 1)
        has = np.minimum(w, 1.0)[..., None]
        base = base * (1 - has) + v / np.maximum(w, 1e-6)[..., None] * has
    solid = alpha[..., None] > 0.02
    return np.where(solid, filled, base)


def ovate(widest, width, serrate=0.0):
    out = []
    for i in range(21):
        t = i / 20
        w = width * math.sin(math.pi * t ** widest) ** 0.85 if 0 < t < 1 else 0.0
        out.append((t, w * (1 + serrate * (i % 2))))
    return out


def lobed(width):
    out = []
    for i in range(29):
        t = i / 28
        body = width * math.sin(math.pi * t ** 0.75) ** 0.7 if 0 < t < 1 else 0.0
        out.append((t, body * (0.72 + 0.38 * math.cos(t * math.tau * 3.6 + 0.6))))
    return out


def textures():
    oak = Spray(1)
    for x in (-0.16, 0.0, 0.17):
        oak.stem(np.array([0, 0]), np.array([x * 1.6, 0.6 + abs(x)]), 0.008, (84, 66, 44))
    for i in range(46):
        t = 0.1 + 0.7 * i / 46
        base = np.array([oak.rng.uniform(-1, 1) * 0.42 * t, t])
        oak.leaf(base, base[0] * 4.2 + oak.rng.normal(0, 0.7), oak.rng.uniform(0.17, 0.26), lobed(0.27), (78, 112, 38))
    oak.save("oak-leaves", normal=True)

    pine = Spray(2)
    pine.stem(np.array([0, 0]), np.array([0, 0.93]), 0.012, (92, 68, 48))
    for side in (-1, 1):
        for rung in range(5):
            y = 0.1 + rung * 0.15
            pine.stem(np.array([0, y]), np.array([side * 0.36 * (1 - rung * 0.13), y + 0.17]), 0.007, (88, 68, 46))
    twigs = [(np.array([0, 0.05]), np.array([0, 0.93]))] + [
        (np.array([0, 0.1 + r * 0.15]), np.array([s * 0.36 * (1 - r * 0.13), 0.27 + r * 0.15])) for s in (-1, 1) for r in range(5)]
    for a, b in twigs:
        heading = math.atan2(*(b - a))
        for i in range(56):
            at = a + (b - a) * (i / 56) + pine.rng.normal(0, 0.003, 2)
            for s in (-1, 1):
                pine.leaf(at, heading + s * pine.rng.uniform(0.35, 0.85), pine.rng.uniform(0.085, 0.13),
                          ovate(1.0, 0.045), (62, 84, 40), fold=0.1)
    pine.save("pine-needles")

    birch = Spray(3)
    for x in (-0.24, 0.02, 0.26):
        birch.stem(np.array([0, 0]), np.array([x, 0.85]), 0.005, (96, 72, 56))
        for i in range(8):
            t = 0.16 + 0.82 * i / 8
            base = np.array([x * t, 0.85 * t])
            birch.leaf(base, (1 if i % 2 else -1) * birch.rng.uniform(0.6, 1.3) + x, birch.rng.uniform(0.12, 0.17),
                       ovate(0.7, 0.34, 0.1), (120, 146, 52))
    birch.save("birch-leaves")

    shrub = Spray(4)
    for x in (-0.22, 0.0, 0.22):
        shrub.stem(np.array([0, 0]), np.array([x, 0.8]), 0.008, (100, 62, 44))
        for i in range(13):
            t = 0.1 + 0.9 * i / 13
            base = np.array([x * t, 0.8 * t])
            shrub.leaf(base, (1 if i % 2 else -1) * shrub.rng.uniform(0.4, 1.2) + x, shrub.rng.uniform(0.17, 0.24),
                       ovate(0.9, 0.25), (80, 106, 46))
    shrub.save("shrub-leaves")

    def noise(shape, seed, octaves, stretch):
        rng = np.random.default_rng(seed)
        total, weight = np.zeros(shape), 0
        for octave in range(octaves):
            cells = (max(1, int(4 * 2 ** octave / stretch)), 4 * 2 ** octave)
            grid = rng.uniform(0, 1, cells)
            y = np.arange(shape[0]) / shape[0] * cells[0]
            x = np.arange(shape[1]) / shape[1] * cells[1]
            y0, x0 = y.astype(int), x.astype(int)
            fy, fx = (y - y0)[:, None], (x - x0)[None, :]
            fy, fx = fy * fy * (3 - 2 * fy), fx * fx * (3 - 2 * fx)
            g = lambda j, i: grid[(y0 + j) % cells[0]][:, (x0 + i) % cells[1]]
            total += (g(0, 0) * (1 - fy) * (1 - fx) + g(0, 1) * (1 - fy) * fx + g(1, 0) * fy * (1 - fx) + g(1, 1) * fy * fx) / 2 ** octave
            weight += 1 / 2 ** octave
        return total / weight

    def bark(name, seed, low, high, stretch, bands=False):
        height = noise((256, 256), seed, 6, stretch)
        height = np.clip((height - 0.3) / 0.4, 0, 1)
        colour = np.array(low) + (np.array(high) - np.array(low)) * height[..., None]
        if bands:
            marks = noise((256, 256), seed + 9, 4, 0.12)
            colour = np.where((marks > 0.63)[..., None], np.array([52, 46, 42]), colour)
        Image.fromarray(colour.clip(0, 255).astype(np.uint8), "RGB").save(HERE / f"{name}.png", optimize=True)
        dx = (np.roll(height, -1, 1) - np.roll(height, 1, 1)) * 3
        dy = (np.roll(height, -1, 0) - np.roll(height, 1, 0)) * 3
        n = np.stack([-dx, dy, np.ones_like(dx)], -1)
        n /= np.linalg.norm(n, axis=-1, keepdims=True)
        Image.fromarray((n * 127.5 + 128).clip(0, 255).astype(np.uint8), "RGB").save(HERE / f"{name}-normal.png", optimize=True)

    bark("oak-bark", 5, (58, 46, 36), (132, 114, 94), 3)
    bark("pine-bark", 6, (70, 42, 30), (150, 98, 70), 2)
    bark("birch-bark", 7, (176, 170, 160), (226, 222, 214), 0.5, bands=True)


def ground():
    """The valley's floor: thin grass and litter near white, coloured by the land's vertices."""
    size, rng = 512, np.random.default_rng(12)
    freq = np.hypot(np.fft.fftfreq(size)[:, None], np.fft.fftfreq(size)[None, :]) * size
    soft = np.fft.ifft2(np.fft.fft2(rng.standard_normal((size, size))) / np.maximum(freq, 5) ** 1.1).real
    image = Image.fromarray((148 + (16 * soft / soft.std())).clip(0, 255).astype(np.uint8), "L")
    draw = ImageDraw.Draw(image)
    for _ in range(6_500):
        x, y = rng.uniform(0, size, 2)
        turn, length, shade = rng.uniform(0, 2 * np.pi), rng.uniform(5, 26), int(rng.normal(150, 34))
        bend = turn + rng.normal(0, 0.5)
        blade = [(0, 0), (np.cos(turn) * length / 2, np.sin(turn) * length / 2)]
        blade.append((blade[1][0] + (np.cos(bend) * length / 2), blade[1][1] + (np.sin(bend) * length / 2)))
        # Over the edges too, so it repeats.
        for across in (-size, 0, size):
            for down in (-size, 0, size):
                if -40 < x + across < size + 40 and -40 < y + down < size + 40:
                    draw.line([(x + across + a, y + down + b) for a, b in blade], fill=int(np.clip(shade, 60, 245)), width=2)
    shade = np.asarray(image, float)[..., None] / 255 * 1.15
    warm = np.array([1.0, 0.98, 0.9])
    Image.fromarray((shade * warm * 255).clip(0, 255).astype(np.uint8), "RGB").save(HERE / "ground.png", optimize=True)


def sky():
    """A clear afternoon with thin high cloud; below the horizon, the light a wooded valley sends back."""
    wide, high = 1024, 512
    up = np.sin((0.5 - (np.arange(high) + 0.5) / high) * np.pi)[:, None, None]
    zenith, horizon, floor = np.array([0.15, 0.30, 0.58]), np.array([0.60, 0.70, 0.80]), np.array([0.13, 0.15, 0.08])
    clear = zenith + (horizon - zenith) * np.exp(-np.maximum(up, 0) * 4.5)
    rng = np.random.default_rng(21)
    freq = np.hypot(np.fft.fftfreq(high)[:, None] * high * 1.8, np.fft.fftfreq(wide)[None, :] * wide)
    cloud = np.fft.ifft2(np.fft.fft2(rng.standard_normal((high, wide))) / np.maximum(freq, 4) ** 1.5).real
    cloud = (cloud / cloud.std() * 0.5 - 0.1).clip(0, 1)[..., None] * (up * 3).clip(0, 1) * 0.35
    light = clear + (np.array([0.85, 0.88, 0.92]) - clear) * cloud
    light = np.where(up < 0, floor + (horizon - floor) * np.exp(up * 14), light)
    encoded = np.where(light <= 0.0031308, light * 12.92, 1.055 * light ** (1 / 2.4) - 0.055) * 255
    # A little noise hides the steps of eight bits.
    Image.fromarray((encoded + rng.uniform(0, 1, (high, wide, 1))).clip(0, 255).astype(np.uint8), "RGB").save(HERE / "sky.png", optimize=True)


if __name__ == "__main__":
    HERE.mkdir(exist_ok=True)
    textures()
    ground()
    sky()
    oak()
    pine()
    birch()
    shrub()
