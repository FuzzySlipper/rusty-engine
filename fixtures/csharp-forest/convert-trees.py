#!/usr/bin/env python3
"""Turns the film-quality trees `fetch-trees.py` fetched into the fixture's own files.

    python3 fixtures/csharp-forest/convert-trees.py SOURCES [--texels 2048]

Writes `content/film/`, about 650 MB that git ignores. Nothing is made lighter: every triangle of
the source is kept, but for those that are there twice. The meshes are `.film` files,
little-endian: u32 vertices, u32 parts, u32 indices of each part; then the vertices of a `.mesh`
file (`generate-trees.py`), then the u32 indices part by part. The parts are the trunk, the branches and the leaves; a colour's alpha is
how far a leaf's point is from where the leaf is held, for the wind's flutter.
Needs numpy, scipy and Pillow.
"""
import argparse
import json
import pathlib

import numpy as np
from PIL import Image
from scipy.sparse import coo_matrix
from scipy.sparse.csgraph import connected_components

Image.MAX_IMAGE_PIXELS = None
OUT = pathlib.Path(__file__).parent / "content" / "film"
TYPES = {5123: "<u2", 5125: "<u4", 5126: "<f4"}
WIDTHS = {"SCALAR": 1, "VEC2": 2, "VEC3": 3}
# A tree: its asset, its mesh, and the glTF materials of its trunk, branches and leaves.
TREES = {
    "fir-tall": ("fir_tree_01", 0, [[1], [0, 3], [2]]),
    "fir": ("fir_tree_01", 1, [[4], [0, 3], [2]]),
    "jacaranda": ("jacaranda_tree", 0, [[1], [0], [2]]),
    "sapling": ("tree_small_02", 0, [[2], [0], [1]]),
}
# A texture: its asset, its colour and normal map's name there, and the map that cuts it out.
TEXTURES = {
    "fir-tall-trunk": ("fir_tree_01", "trunk_a", None),
    "fir-trunk": ("fir_tree_01", "trunk_b", None),
    "fir-bark": ("fir_tree_01", "bark", None),
    "fir-leaves": ("fir_tree_01", "twig", "twig_alpha"),
    "jacaranda-trunk": ("jacaranda_tree", "trunk", None),
    "jacaranda-bark": ("jacaranda_tree", "branches", None),
    "jacaranda-leaves": ("jacaranda_tree", "leaves", "leaves_alpha"),
    "sapling-trunk": ("tree_small_02", "", None),
    "sapling-bark": ("tree_small_02", "branch", None),
    "sapling-leaves": ("tree_small_02", "leaves", "leaves_alpha"),
}


def once(points, triangles):
    """Without the triangles that lie on another and face as it does: the jacaranda's trunk is there twice."""
    _, corner = np.unique(points[triangles.ravel()].view("V12"), return_inverse=True)
    corner = corner.reshape(-1, 3)
    # From the least corner on, so that turned starts are alike and turned-over ones are not.
    turn = (corner.argmin(1)[:, None] + np.arange(3)) % 3
    _, first = np.unique(np.take_along_axis(corner, turn, 1), axis=0, return_index=True)
    return triangles[np.sort(first)]


def held(points, triangles):
    """How far along its leaf each point is, 0 where the leaf is held to 1 at its tip."""
    ones = np.ones(len(triangles) * 2, bool)
    links = (np.r_[triangles[:, 0], triangles[:, 1]], np.r_[triangles[:, 1], triangles[:, 2]])
    count, leaf = connected_components(coo_matrix((ones, links), (len(points),) * 2), directed=False)
    # Held at its point nearest the trunk.
    order = np.lexsort((np.hypot(points[:, 0], points[:, 2]), leaf))
    first = order[np.searchsorted(leaf[order], np.arange(count))]
    away = np.linalg.norm(points - points[first[leaf]], axis=1)
    longest = np.zeros(count)
    np.maximum.at(longest, leaf, away)
    return away / np.maximum(longest[leaf], 1e-6)


def tree(sources, name):
    asset, mesh, parts = TREES[name]
    gltf = json.loads((sources / asset / f"{asset}.gltf").read_text())
    data = np.memmap(sources / asset / f"{asset}.bin", np.uint8, "r")

    def read(index):
        accessor = gltf["accessors"][index]
        view = gltf["bufferViews"][accessor["bufferView"]]
        width = WIDTHS[accessor["type"]]
        start = view.get("byteOffset", 0) + accessor.get("byteOffset", 0)
        return np.frombuffer(data, TYPES[accessor["componentType"]], accessor["count"] * width, start).reshape(-1, width)

    rows, indices, at = [], [], 0
    for number, materials in enumerate(parts):
        part = []
        for primitive in gltf["meshes"][mesh]["primitives"]:
            if primitive["material"] not in materials:
                continue
            attributes = primitive["attributes"]
            points = read(attributes["POSITION"])
            triangles = once(points, read(primitive["indices"]).reshape(-1, 3).astype(np.int64))
            row = np.zeros((len(points), 36), np.uint8)
            floats = np.concatenate([points, read(attributes["NORMAL"]), read(attributes["TEXCOORD_0"])
                                     if "TEXCOORD_0" in attributes else np.zeros((len(points), 2), "<f4")], 1)
            row[:, :32] = floats.astype("<f4").view(np.uint8)
            row[:, 32:35] = 255
            if number == len(parts) - 1:
                row[:, 35] = np.round(held(points, triangles) * 255)
            rows.append(row)
            part.append((triangles + at).astype("<u4").ravel())
            at += len(points)
        indices.append(np.concatenate(part))
    with open(OUT / f"{name}.film", "wb") as file:
        np.array([at, len(indices), *map(len, indices)], "<u4").tofile(file)
        for block in rows + indices:
            block.tofile(file)
    print(name, "vertices", at, "triangles", [len(part) // 3 for part in indices], flush=True)


def bled(colour, mask):
    """The colour with the leaves' own carried on past their edge: what is behind them would show along a leaf's edge."""
    texels = np.asarray(colour, np.float32) / 255
    solid = (mask > 127).astype(np.float32)[..., None]
    levels = [(texels**2.2 * solid, solid)]
    while levels[-1][1].shape[0] > 1:
        levels.append(tuple((a[::2, ::2] + a[1::2, ::2] + a[::2, 1::2] + a[1::2, 1::2]) / 4 for a in levels[-1]))
    filled = None
    for light, share in reversed(levels):
        own = light / np.maximum(share, 1e-6)
        filled = own if filled is None else np.where(share > 0, own, filled.repeat(2, 0).repeat(2, 1))
    return Image.fromarray(np.round(np.where(solid > 0, texels, filled ** (1 / 2.2)) * 255).astype(np.uint8))


def texture(sources, name, texels):
    asset, part, cut = TEXTURES[name]
    stem = sources / asset / "textures" / "_".join(filter(None, [asset, part]))
    size = (texels, texels)
    colour = Image.open(f"{stem}_diff_4k.jpg").convert("RGB").resize(size, Image.LANCZOS)
    if cut:
        mask = np.asarray(Image.open(sources / asset / "textures" / f"{asset}_{cut}.png"))
        mask = mask if mask.ndim == 2 else mask[..., 0]
        mask = (mask >> 8 if mask.dtype == np.uint16 else mask).astype(np.uint8)
        mask = Image.fromarray(mask).resize(size, Image.BOX)
        colour = bled(colour, np.asarray(mask))
        colour.putalpha(mask)
    colour.save(OUT / f"{name}.png", compress_level=1)
    Image.open(f"{stem}_nor_gl_4k.jpg").convert("RGB").resize(size, Image.LANCZOS).save(OUT / f"{name}-normal.png", compress_level=1)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("sources", type=pathlib.Path)
    parser.add_argument("--texels", type=int, default=2048, help="a texture's size, a power of two")
    given = parser.parse_args()
    OUT.mkdir(parents=True, exist_ok=True)
    for name in TREES:
        tree(given.sources, name)
    for name in TEXTURES:
        texture(given.sources, name, given.texels)


main()
