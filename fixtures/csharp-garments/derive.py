#!/usr/bin/env python3
"""Derives content/wearer.glb: the public mage in clothes the Engine solves.

usage: derive.py <mage-static-rigged-ual-in-place.glb>

The body and its skeleton come from ../csharp-cloak-comparison/content
(mage-cape.glb, cloak.json, mage.clips.glb). The argument is the rigged mage
those were derived from, with every Quaternius UAL1 clip (CC0) retargeted to
it; only its sitting clips are taken. The leggings and the skirt are made
here, the skirt around the body's own outline.

The skirt and the cloak state `_HELD` a vertex (1 follows the pose, 0 is
loose), the body and the leggings `_OUTSIDE` (1 where loose cloth may rest), as CharacterBodyRequest's
SolvedSlots writes them for a character the Engine builds.
"""

import json
import math
import pathlib
import struct
import sys

import numpy as np

HERE = pathlib.Path(__file__).resolve().parent
MAGE = HERE.parent / "csharp-cloak-comparison" / "content"

# Between these heights the mage is a dress panel fused to her legs: leggings
# take their place. (Height, radius) down a leg.
BELT, ANKLES = 0.87, 0.13
LEG_RADII = [(0.90, 0.088), (0.72, 0.080), (0.50, 0.058), (0.36, 0.060), (0.13, 0.043)]
LEG_AROUND = 20
LEGS = {side: (f"{side}UpLeg", f"{side}Leg", f"{side}Foot") for side in ("Left", "Right")}
SKIRT_TOP, SKIRT_HEM = 1.005, 0.17
SKIRT_AROUND, SKIRT_DOWN = 64, 36
# The hem is wide enough for a running stride; a narrower one rides up.
SKIRT_CLEAR, SKIRT_FLARE = 0.014, 0.16
CLOAK_CLEAR = 0.03
SKIRT_CENTRE = np.array([0.0, -0.02])
CLOAK_ACROSS, CLOAK_DOWN = 37, 44
# How far each garment's first rows are held.
SKIRT_HELD = [1, 1, 1, 0.5, 0.2]
CLOAK_HELD = [1, 1, 0.5, 0.2]
LEGGINGS_COLOR, SKIRT_COLOR, CLOAK_COLOR = [0.02, 0.02, 0.025, 1], [0.09, 0.13, 0.24, 1], [0.24, 0.035, 0.04, 1]
# The retargeter starts every clip at the standing hip height.
SITTING = {"Sitting_Enter": "sit_down", "Sitting_Idle_Loop": "sit", "Sitting_Exit": "sit_up"}


def load(path):
    data = path.read_bytes()
    size = struct.unpack("<I", data[12:16])[0]
    return json.loads(data[20:20 + size]), data[28 + size:]


TYPES = {5126: "<f4", 5123: "<u2", 5125: "<u4", 5121: "u1"}
WIDTHS = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4, "MAT4": 16}


def read(glb, index):
    document, binary = glb
    accessor = document["accessors"][index]
    view = document["bufferViews"][accessor["bufferView"]]
    width = WIDTHS[accessor["type"]]
    at = view.get("byteOffset", 0) + accessor.get("byteOffset", 0)
    return np.frombuffer(binary, TYPES[accessor["componentType"]], accessor["count"] * width, at).reshape(-1, width)


class Writer:
    def __init__(self):
        self.binary = bytearray()
        self.views, self.accessors = [], []

    def view(self, data):
        self.binary += bytes(-len(self.binary) % 4)
        self.views.append({"buffer": 0, "byteOffset": len(self.binary), "byteLength": len(data)})
        self.binary += data
        return len(self.views) - 1

    def add(self, values, kind, component=5126, bounds=False):
        values = np.ascontiguousarray(values, TYPES[component]).reshape(-1, WIDTHS[kind])
        accessor = {"bufferView": self.view(values.tobytes()), "componentType": component,
                    "count": len(values), "type": kind}
        if bounds:
            accessor["min"], accessor["max"] = values.min(0).tolist(), values.max(0).tolist()
        self.accessors.append(accessor)
        return len(self.accessors) - 1


def smooth(low, high, x):
    t = np.clip((x - low) / (high - low), 0, 1)
    return t * t * (3 - 2 * t)


def normals(positions, triangles, merge=None):
    corners = positions[triangles]
    face = np.cross(corners[:, 1] - corners[:, 0], corners[:, 2] - corners[:, 0])
    total = np.zeros_like(positions)
    for corner in range(3):
        np.add.at(total, triangles[:, corner], face)
    if merge is not None:  # a seam's two sides share their normal
        a, b = merge
        total[a] = total[b] = total[a] + total[b]
    return total / np.linalg.norm(total, axis=1)[:, None]


def grid(columns, rows):
    triangles = []
    for row in range(rows - 1):
        for column in range(columns - 1):
            a = row * columns + column
            b, c, d = a + 1, a + columns, a + columns + 1
            # Alternate diagonals so the cloth has no grain.
            triangles += [(a, c, b), (b, c, d)] if (row + column) % 2 == 0 else [(a, c, d), (a, d, b)]
    return np.array(triangles, np.uint32)


def leggings(joints):
    """Two tubes down the leg bones, from inside the hips to the ankles."""
    positions, triangles, weights = [], [], {name: [] for name in ("Hips", *LEGS["Left"], *LEGS["Right"])}
    rows = np.linspace(0, 1, 28)
    for side, (thigh, shin, foot) in LEGS.items():
        hip, knee, ankle = joints[thigh], joints[shin], joints[foot]
        bend = (hip[1] - knee[1]) / (hip[1] - ankle[1])
        first = len(positions)
        for down in rows:
            centre = hip + (knee - hip) * down / bend if down < bend else knee + (ankle - knee) * (down - bend) / (1 - bend)
            radius = np.interp(centre[1], *np.array(LEG_RADII[::-1]).T)
            in_shin = float(smooth(bend - 0.09, bend + 0.09, down))
            in_hips = float(smooth(0.1, 0.0, down)) / 2
            for turn in np.arange(LEG_AROUND) * 2 * math.pi / LEG_AROUND:
                positions.append(centre + radius * np.array([math.sin(turn), 0, math.cos(turn)]))
                for name in weights:
                    weights[name].append({"Hips": in_hips, thigh: 1 - in_shin - in_hips, shin: in_shin}.get(name, 0))
        for row in range(len(rows) - 1):
            for column in range(LEG_AROUND):
                a, b = (first + (row + k) * LEG_AROUND + column for k in (0, 1))
                c, d = (first + (row + k) * LEG_AROUND + (column + 1) % LEG_AROUND for k in (0, 1))
                triangles += [(a, b, c), (c, b, d)]
    positions, triangles = np.array(positions, np.float32), np.array(triangles, np.uint32)
    return (positions, normals(positions, triangles), np.zeros((len(positions), 2)), triangles,
            {name: np.array(values) for name, values in weights.items()}, np.ones(len(positions)))


def skirt(body):
    """Rings around the hips and both legs, never narrower than above."""
    angles = np.linspace(0, 2 * math.pi, SKIRT_AROUND + 1)
    centre = SKIRT_CENTRE
    flat = body[:, [0, 2]] - centre
    radii = np.zeros((SKIRT_DOWN, SKIRT_AROUND + 1))
    heights = np.linspace(SKIRT_TOP, SKIRT_HEM, SKIRT_DOWN)
    for row, height in enumerate(heights):
        near = flat[(np.abs(body[:, 1] - height) < 0.025) & (np.abs(body[:, 0]) < 0.4)]
        # The outline's support, so a ring spans the gap between the legs.
        out = np.stack([np.sin(angles), np.cos(angles)], 1)
        support = (near @ out.T).max(0)
        tight = np.array([min(s / max(math.cos(a - b), 1e-3) for b, s in zip(angles, support) if math.cos(a - b) > 0.2)
                          for a in angles])
        radii[row] = tight + SKIRT_CLEAR + SKIRT_FLARE * row / (SKIRT_DOWN - 1)
    radii = np.maximum.accumulate(radii, axis=0)
    for _ in range(3):  # even out rows and columns
        radii[1:-1] = (radii[:-2] + 2 * radii[1:-1] + radii[2:]) / 4
        ring = radii[:, :-1]
        ring = np.maximum(ring, (np.roll(ring, 1, 1) + 2 * ring + np.roll(ring, -1, 1)) / 4)
        radii = np.concatenate([ring, ring[:, :1]], 1)
    positions = np.array([[centre[0] + r * math.sin(a), y, centre[1] + r * math.cos(a)]
                          for y, ring in zip(heights, radii) for a, r in zip(angles, ring)], np.float32)
    columns = SKIRT_AROUND + 1
    first = np.arange(SKIRT_DOWN) * columns
    triangles = grid(columns, SKIRT_DOWN)
    uvs = np.array([[4 * c / SKIRT_AROUND, 2 * r / (SKIRT_DOWN - 1)] for r in range(SKIRT_DOWN) for c in range(columns)])
    leg = smooth(0.92, 0.70, positions[:, 1])
    shin = leg * smooth(0.58, 0.38, positions[:, 1])
    left = smooth(-0.10, 0.10, positions[:, 0])
    weights = {"Hips": 1 - leg, "LeftUpLeg": (leg - shin) * left, "RightUpLeg": (leg - shin) * (1 - left),
               "LeftLeg": shin * left, "RightLeg": shin * (1 - left)}
    held = np.repeat([(SKIRT_HELD + [0] * SKIRT_DOWN)[row] for row in range(SKIRT_DOWN)], columns)
    return positions, normals(positions, triangles, (first, first + SKIRT_AROUND)), uvs, triangles, weights, held


def cloak(skirt):
    """The comparison's simulation sheet, finer, and hung clear of the skirt."""
    proxy = json.loads((MAGE / "cloak.json").read_text())["proxy"]
    columns, rows = proxy["columns"], proxy["rows"]
    sheet = np.array(proxy["positions"]).reshape(rows, columns, 3)

    def finer(values, count):  # Catmull-Rom along the first axis
        at = np.linspace(0, len(values) - 1, count)
        i = np.minimum(at.astype(int), len(values) - 2)
        t = (at - i)[:, None, None]
        p = np.concatenate([2 * values[:1] - values[1:2], values, 2 * values[-1:] - values[-2:-1]])
        p0, p1, p2, p3 = p[i], p[i + 1], p[i + 2], p[i + 3]
        return 0.5 * (2 * p1 + (p2 - p0) * t + (2 * p0 - 5 * p1 + 4 * p2 - p3) * t ** 2 + (3 * p1 - p0 - 3 * p2 + p3) * t ** 3)

    fine = finer(finer(sheet, CLOAK_DOWN).transpose(1, 0, 2), CLOAK_ACROSS).transpose(1, 0, 2)
    positions = fine.reshape(-1, 3).astype(np.float32)
    rings = skirt.reshape(SKIRT_DOWN, SKIRT_AROUND + 1, 3)
    radii = np.linalg.norm(rings[:, :, [0, 2]] - SKIRT_CENTRE, axis=2)
    out = positions[:, [0, 2]] - SKIRT_CENTRE
    distance = np.linalg.norm(out, axis=1)
    column = np.round(np.arctan2(out[:, 0], out[:, 1]) % (2 * math.pi) / (2 * math.pi) * SKIRT_AROUND).astype(int)
    row = np.clip(np.round((SKIRT_TOP - positions[:, 1]) / (SKIRT_TOP - SKIRT_HEM) * (SKIRT_DOWN - 1)), 0, SKIRT_DOWN - 1).astype(int)
    clear = radii[row, column] + CLOAK_CLEAR * smooth(SKIRT_TOP + 0.25, SKIRT_TOP, positions[:, 1])
    push = np.where(positions[:, 1] < SKIRT_TOP + 0.25, np.maximum(clear / distance, 1), 1)
    sheet_push = push.reshape(CLOAK_DOWN, CLOAK_ACROSS)
    for _ in range(4):  # ease in from the free cloth around
        ease = np.pad(sheet_push, 1, mode="edge")
        sheet_push = np.maximum(sheet_push, (ease[:-2, 1:-1] + ease[2:, 1:-1] + ease[1:-1, :-2] + ease[1:-1, 2:]) / 4)
    positions[:, [0, 2]] = SKIRT_CENTRE + out * sheet_push.reshape(-1, 1)
    triangles = grid(CLOAK_ACROSS, CLOAK_DOWN)
    facing = normals(positions, triangles)
    if facing[:, 2].mean() > 0:  # it hangs behind the mage, who faces +Z
        triangles = triangles[:, [0, 2, 1]]
        facing = -facing
    uvs = np.array([[2 * c / (CLOAK_ACROSS - 1), 3 * r / (CLOAK_DOWN - 1)] for r in range(CLOAK_DOWN) for c in range(CLOAK_ACROSS)])
    # The collar follows the joints the body's seam does, the rest the chest.
    joints = [one["joint"].removeprefix("mixamorig:") for one in proxy["attachments"]]
    along = np.linspace(0, columns - 1, CLOAK_ACROSS)
    collar = smooth(1.33, 1.15, positions[:, 1])
    weights = {"Spine2": collar.copy()}
    for column, joint in enumerate(joints):
        share = np.tile(np.clip(1 - np.abs(along - column), 0, 1), CLOAK_DOWN)
        weights[joint] = weights.get(joint, 0) + share * (1 - collar)
    held = np.repeat([(CLOAK_HELD + [0] * CLOAK_DOWN)[row] for row in range(CLOAK_DOWN)], CLOAK_ACROSS)
    return positions, facing, uvs, triangles, weights, held


def main():
    source = load(pathlib.Path(sys.argv[1]))
    mage, pack = load(MAGE / "mage-cape.glb"), load(MAGE / "mage.clips.glb")
    document = mage[0]
    names = [node["name"] for node in document["nodes"]]
    writer = Writer()

    # The skeleton, without the comparison's cape bones.
    kept = [i for i, name in enumerate(names) if name.startswith("mixamorig:") or name == "Armature"]
    number = {old: new for new, old in enumerate(kept)}
    nodes = []
    for old in kept:
        node = {k: v for k, v in document["nodes"][old].items() if k in ("name", "translation", "rotation", "scale")}
        children = [number[c] for c in document["nodes"][old].get("children", []) if c in number]
        nodes.append(node | ({"children": children} if children else {}))
    skin = document["skins"][0]
    order = [joint for joint in skin["joints"] if joint in number]
    inverse = read(mage, skin["inverseBindMatrices"])
    row_of = {names[joint].removeprefix("mixamorig:"): row for row, joint in enumerate(order)}
    old_row = np.zeros(len(skin["joints"]), int)
    for row, joint in enumerate(skin["joints"]):
        old_row[row] = order.index(joint) if joint in order else 0

    # The body, compacted to the vertices it still uses.
    body = document["meshes"][next(n["mesh"] for n in document["nodes"] if n["name"] == "Body")]["primitives"][0]
    raw = {name: read(mage, index) for name, index in body["attributes"].items()}
    triangles = read(mage, body["indices"]).reshape(-1, 3).astype(np.uint32)
    heights = raw["POSITION"][triangles][:, :, 1].mean(1)
    triangles = triangles[(heights > BELT) | (heights < ANKLES)]
    used, compact = np.unique(triangles, return_inverse=True)
    triangles = compact.reshape(-1, 3)
    raw = {name: values[used] for name, values in raw.items()}
    weights = raw["WEIGHTS_0"]
    assert document["accessors"][body["attributes"]["WEIGHTS_0"]]["componentType"] == 5126

    def primitive(positions, facing, uvs, joints, weights, triangles, material, extra):
        attributes = {
            "POSITION": writer.add(positions, "VEC3", bounds=True), "NORMAL": writer.add(facing, "VEC3"),
            "TEXCOORD_0": writer.add(uvs, "VEC2"), "JOINTS_0": writer.add(joints, "VEC4", 5121),
            "WEIGHTS_0": writer.add(weights, "VEC4"), extra[0]: writer.add(extra[1], "SCALAR")}
        return {"attributes": attributes, "indices": writer.add(triangles, "SCALAR", 5125), "material": material}

    def garment(made, material, state="_HELD"):
        positions, facing, uvs, triangles, shares, stated = made
        table = np.stack(list(shares.values()), 1)
        rows = np.array([row_of[name] for name in shares])
        top = np.argsort(-table, axis=1)[:, :4]
        weights = np.take_along_axis(table, top, 1)
        joints = np.where(weights > 0, rows[top], 0)
        weights /= weights.sum(1)[:, None]
        if weights.shape[1] < 4:
            pad = 4 - weights.shape[1]
            weights, joints = np.pad(weights, ((0, 0), (0, pad))), np.pad(joints, ((0, 0), (0, pad)))
        print("garment:", len(positions), "vertices,", int((stated < 1).sum()), "loose")
        return primitive(positions, facing, uvs, joints, weights, triangles, material, (state, stated))

    joints = {name: -(inverse[list(skin["joints"]).index(order[row])].reshape(4, 4)[3, :3]) for name, row in row_of.items()}
    legs = leggings(joints)
    outline = np.concatenate([raw["POSITION"], legs[0]])
    worn = skirt(outline)
    # Swinging forearms would catch the cloak and wind it round the body.
    body_joints = old_row[raw["JOINTS_0"]]
    arms = [row for name, row in row_of.items() if "ForeArm" in name or "Hand" in name]
    outside = ((np.isin(body_joints, arms) * weights).sum(1) < 0.5).astype(float)
    primitives = [
        primitive(raw["POSITION"], raw["NORMAL"], raw["TEXCOORD_0"], old_row[raw["JOINTS_0"]], weights, triangles, 0,
                  ("_OUTSIDE", outside)),
        garment(legs, 1, "_OUTSIDE"),
        garment(worn, 2),
        garment(cloak(worn[0]), 3),
    ]

    # The clips: the mage's own idle, the pack's, and sitting.
    animations = []

    def clip(glb, taken, name, drop=0.0):
        animation = next(a for a in glb[0]["animations"] if a["name"] == taken)
        samplers, channels, times = [], [], {}
        for channel in animation["channels"]:
            sampler = animation["samplers"][channel["sampler"]]
            joint, path = glb[0]["nodes"][channel["target"]["node"]]["name"], channel["target"]["path"]
            if joint not in names or names.index(joint) not in number or path == "scale":
                continue
            if path == "translation" and joint != "mixamorig:Hips":
                continue
            values = read(glb, sampler["output"]).copy()
            if path == "translation":
                values[:, 1] -= drop
            if sampler["input"] not in times:
                times[sampler["input"]] = writer.add(read(glb, sampler["input"]), "SCALAR", bounds=True)
            samplers.append({"input": times[sampler["input"]], "interpolation": "LINEAR",
                             "output": writer.add(values, "VEC3" if path == "translation" else "VEC4")})
            channels.append({"sampler": len(samplers) - 1,
                             "target": {"node": number[names.index(joint)], "path": path}})
        animations.append({"name": name, "samplers": samplers, "channels": channels})

    clip(mage, "idle", "idle")
    for name in ("walk", "jog"):
        clip(pack, name, name)
    animation = next(a for a in source[0]["animations"] if a["name"] == "Sitting_Enter")
    hips = next(animation["samplers"][c["sampler"]]["output"] for c in animation["channels"]
                if c["target"]["path"] == "translation")
    heights = read(source, hips)[:, 1]
    drop = float(heights[0] - heights[-1])
    print("sits", round(drop, 4), "m lower")
    for taken, name in SITTING.items():
        clip(source, taken, name, 0.0 if name == "sit_down" else drop)

    image = document["images"][0]
    view = document["bufferViews"][image["bufferView"]]
    start = view.get("byteOffset", 0)
    picture = writer.view(mage[1][start:start + view["byteLength"]])
    cloth = lambda name, color: {"name": name, "doubleSided": True, "pbrMetallicRoughness": {
        "baseColorFactor": color, "metallicFactor": 0, "roughnessFactor": 0.85}}
    armature = next(i for i, node in enumerate(nodes) if node["name"] == "Armature")
    nodes.append({"name": "Wearer", "mesh": 0, "skin": 0})
    nodes[armature].setdefault("children", []).append(len(nodes) - 1)
    out = {
        "asset": {"version": "2.0", "generator": "rusty-engine fixtures/csharp-garments/derive.py"},
        "scene": 0, "scenes": [{"nodes": [armature]}], "nodes": nodes,
        "skins": [{"joints": [number[joint] for joint in order],
                   "inverseBindMatrices": writer.add(np.concatenate([inverse[list(skin["joints"]).index(j)] for j in order]), "MAT4")}],
        "meshes": [{"name": "Wearer", "primitives": primitives}],
        "materials": [{"name": "Mage", "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}, "metallicFactor": 0, "roughnessFactor": 0.85}},
                      cloth("Leggings", LEGGINGS_COLOR), cloth("Skirt", SKIRT_COLOR), cloth("Cloak", CLOAK_COLOR)],
        "textures": [{"source": 0}], "images": [{"bufferView": picture, "mimeType": image["mimeType"]}],
        "animations": animations, "accessors": writer.accessors, "bufferViews": writer.views,
        "buffers": [{"byteLength": len(writer.binary)}],
    }
    text = json.dumps(out, separators=(",", ":")).encode()
    text += b" " * (-len(text) % 4)
    writer.binary += bytes(-len(writer.binary) % 4)
    path = HERE / "content" / "wearer.glb"
    path.write_bytes(struct.pack("<III", 0x46546C67, 2, 28 + len(text) + len(writer.binary))
                     + struct.pack("<I", len(text)) + b"JSON" + text
                     + struct.pack("<I", len(writer.binary)) + b"BIN\0" + writer.binary)
    print(path, path.stat().st_size, "bytes")


main()
