#!/usr/bin/env python3
"""Turns the film-quality trees `fetch-trees.py` fetched into the fixture's own files.

    python3 fixtures/csharp-forest/convert-trees.py SOURCES [--texels 2048] [--rusty COMMAND]

Writes `content/film/`, about 1.3 GB that git ignores. A tree keeps every triangle of its source, but
for those that are there twice, as one of the Engine's binary static meshes
(docs/csharp-product-project.md). Its slots are the trunk, the branches and the leaves; a colour's
alpha is how far a leaf's point is from where the leaf is held, for the wind's flutter. Beside it lie
the lighter meshes the woods draw of it, which `rusty asset lighten` makes: made in the game, a
jacaranda's took it seconds.
Needs numpy, scipy and Pillow, and the `rusty` command.
"""
import argparse
import json
import pathlib
import shlex
import subprocess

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
# How much of its leaf card a tree's leaves cover, where a caster has no texture to cut them out by.
COVERS = {"fir-tall": 0.9, "fir": 0.9, "jacaranda": 0.4, "sapling": 0.8}
# The lighter meshes: each one's shares of the leaves and of the branches' triangles, and what it is made of, which
# is quicker from a lighter one. In a view of 1080 lines a quarter of the leaves will do from 900 pixels high down, a
# twelfth from 480.
LIGHTER = {"close": (0.25, 0.2, ""), "middle": (0.32, 0.25, "-close"), "shadow": (0.08, 0.1, "-close")}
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
# A map whose needles are modelled one by one: how much of its width, from the left, is the twigs' bark, and where the
# needles lie (left, top, right, bottom). The tree uses nothing else of it.
NEEDLES = {"fir-leaves": (0.125, (0.16, 0.815, 0.26, 0.97))}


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

    streams, indices, at = [[], [], [], []], [], 0
    for number, materials in enumerate(parts):
        part = []
        for primitive in gltf["meshes"][mesh]["primitives"]:
            if primitive["material"] not in materials:
                continue
            attributes = primitive["attributes"]
            points = read(attributes["POSITION"])
            triangles = once(points, read(primitive["indices"]).reshape(-1, 3).astype(np.int64))
            colors = np.ones((len(points), 4))
            colors[:, 3] = held(points, triangles) if number == len(parts) - 1 else 0
            uvs = read(attributes["TEXCOORD_0"]) if "TEXCOORD_0" in attributes else np.zeros((len(points), 2))
            for stream, values in zip(streams, [points, read(attributes["NORMAL"]), uvs, colors]):
                stream.append(values.astype("<f4"))
            part.append((triangles + at).astype("<u4").ravel())
            at += len(points)
        indices.append(np.concatenate(part))
    write(name, [np.concatenate(stream) for stream in streams], indices)
    print(name, "vertices", at, "triangles", [len(part) // 3 for part in indices], flush=True)


def write(name, streams, parts):
    """One binary static mesh: positions, normals, uvs and colours, and each slot's indices."""
    ends = np.cumsum([16] + [stream.nbytes for stream in streams]).tolist()
    starts = np.cumsum([0] + [len(part) for part in parts]).tolist()
    size = ends[-1] + 4 * starts[-1]
    names = ["position", "normal", "uv", "color"]
    document = {
        "asset": f"mesh/{name}",
        "payload": {
            "layout": {
                "vertexCount": len(streams[0]), "indexCount": starts[-1], "indexWidth": "u32",
                "attributes": [{"name": each, "components": stream.shape[1], "kind": "f32"} for each, stream in zip(names, streams)],
            },
            "groups": [{"materialSlot": slot, "start": start, "count": len(part)} for slot, (start, part) in enumerate(zip(starts, parts))],
            "bounds": {"min": streams[0].min(0).tolist(), "max": streams[0].max(0).tolist()},
            "source": {
                "kind": "resource", "resource": f"mesh-resource/{name}", "identity": name, "byteLength": size, "encoding": "packedStreamsLeV3",
                **dict(zip(["positionsByteOffset", "normalsByteOffset", "uvsByteOffset", "colorsByteOffset", "indicesByteOffset"], ends)),
            },
            "provenance": "staticAsset",
        },
        "materialSlots": [{"slot": slot, "material": f"material/{name}-{slot}"} for slot in range(len(parts))],
        "collision": {"kind": "visualOnly"},
    }
    text = json.dumps(document).encode()
    with open(OUT / f"{name}.rstatmsh", "wb") as file:
        file.write(b"RSTATMSH" + len(text).to_bytes(4, "little") + text)
        file.write(b"RMSHLE03" + size.to_bytes(4, "little") + (1).to_bytes(4, "little"))
        for block in streams + parts:
            block.tofile(file)


def lighten(rusty, name):
    for way, (leaves, branches, source) in LIGHTER.items():
        subprocess.run([*rusty, "asset", "lighten", OUT / f"{name}{source}.rstatmsh", "--output", OUT / f"{name}-{way}.rstatmsh",
                        "--leaf-slot", "2", "--leaves", str(leaves), "--branches", str(branches),
                        "--cover", str(COVERS[name] if way == "shadow" else 0)], check=True)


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
        if name in NEEDLES:
            # Drawn thinner than a pixel, a needle takes the colour and the alpha of all that lies around it.
            bark, needles = NEEDLES[name]
            strip = colour.crop((0, 0, round(bark * texels), texels))
            box = [round(edge * texels) for edge in needles]
            alone = Image.new("L", size)
            alone.paste(mask.crop(box), box[:2])
            colour, mask = bled(colour, np.asarray(alone)), 255
            colour.paste(strip)
        else:
            colour = bled(colour, np.asarray(mask))
        colour.putalpha(mask)
    colour.save(OUT / f"{name}.png", compress_level=1)
    Image.open(f"{stem}_nor_gl_4k.jpg").convert("RGB").resize(size, Image.LANCZOS).save(OUT / f"{name}-normal.png", compress_level=1)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("sources", type=pathlib.Path)
    parser.add_argument("--texels", type=int, default=2048, help="a texture's size, a power of two")
    parser.add_argument("--rusty", default="rusty", type=shlex.split, help="the command that lightens a tree, by default the installed one")
    given = parser.parse_args()
    OUT.mkdir(parents=True, exist_ok=True)
    for name in TREES:
        tree(given.sources, name)
        lighten(given.rusty, name)
    for name in TEXTURES:
        texture(given.sources, name, given.texels)


main()
