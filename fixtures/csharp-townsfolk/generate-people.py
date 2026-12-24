"""Deterministic townspeople as Gaussian splats over a skinned mesh (docs/splat-characters.md), and the clips they share.

Each is built from tubes: rings of an ellipse along a limb, every ring with its joints and its cloth. The mesh is the
tubes, a little thin; the Gaussians lie flat on them, as many a square metre everywhere."""
import json
import struct
from pathlib import Path

import numpy as np

CONTENT = Path(__file__).resolve().parent / "content"
GAUSSIANS, SIDES, INSET = 7500, 8, 0.006
CLIP_KEYS = 17

# The rig at rest: a T pose facing +z, every joint's own axes the world's. Name, joint above, place in metres.
RIG = [("Hips", None, (0, 0.98, 0)), ("Spine", "Hips", (0, 1.12, 0)), ("Chest", "Spine", (0, 1.30, 0)), ("Neck", "Chest", (0, 1.50, 0)),
       ("Head", "Neck", (0, 1.58, 0.01))]
for side, x in (("Left", 1), ("Right", -1)):
    RIG += [(side + "Arm", "Chest", (0.18 * x, 1.43, 0)), (side + "ForeArm", side + "Arm", (0.45 * x, 1.43, 0)),
            (side + "Hand", side + "ForeArm", (0.69 * x, 1.43, 0)), (side + "UpLeg", "Hips", (0.10 * x, 0.93, 0)),
            (side + "Leg", side + "UpLeg", (0.10 * x, 0.50, 0.01)), (side + "Foot", side + "Leg", (0.10 * x, 0.08, -0.01))]
NAMES = [name for name, _, _ in RIG]
JOINT = {name: index for index, name in enumerate(NAMES)}
PLACE = np.array([place for _, _, place in RIG], float)

SKIN, PALE, DARK = (0.80, 0.58, 0.45), (0.88, 0.68, 0.56), (0.46, 0.30, 0.21)
PEOPLE = {
    "farmer": dict(skin=SKIN, hair=(0.30, 0.19, 0.10), top=(0.62, 0.56, 0.42), legs=(0.34, 0.27, 0.20), boots=(0.20, 0.14, 0.10), belt=(0.25, 0.16, 0.09), hat=(0.70, 0.58, 0.30)),
    "maid": dict(skin=PALE, hair=(0.55, 0.34, 0.14), top=(0.24, 0.36, 0.50), skirt=(0.24, 0.36, 0.50), apron=(0.86, 0.84, 0.78), boots=(0.22, 0.15, 0.11), belt=(0.86, 0.84, 0.78), long_hair=True),
    "monk": dict(skin=SKIN, hair=(0.28, 0.20, 0.14), top=(0.36, 0.26, 0.17), skirt=(0.36, 0.26, 0.17), boots=(0.24, 0.17, 0.11), belt=(0.72, 0.64, 0.46), hood=(0.32, 0.23, 0.15)),
    "guard": dict(skin=DARK, hair=(0.08, 0.06, 0.05), top=(0.60, 0.14, 0.12), mail=(0.52, 0.54, 0.58), legs=(0.26, 0.26, 0.30), boots=(0.15, 0.12, 0.10), belt=(0.20, 0.13, 0.08), helm=(0.62, 0.64, 0.68)),
    "merchant": dict(skin=PALE, hair=(0.62, 0.60, 0.57), top=(0.30, 0.16, 0.38), skirt=(0.30, 0.16, 0.38), short=0.62, legs=(0.66, 0.60, 0.44), boots=(0.32, 0.20, 0.12), belt=(0.78, 0.62, 0.22), beard=True, stout=1.18, cap=(0.52, 0.12, 0.16)),
    "weaver": dict(skin=DARK, hair=(0.10, 0.07, 0.06), top=(0.78, 0.44, 0.18), skirt=(0.36, 0.42, 0.24), boots=(0.26, 0.18, 0.12), belt=(0.60, 0.20, 0.16), shawl=(0.80, 0.72, 0.52), long_hair=True),
}


def tube(axis, rings, colour, stripes=0.0, caps=True):
    """Rings (along, across, depth, middle, joints) round an axis; `middle` moves a ring's centre, `joints` weighs it."""
    return dict(axis=axis, rings=rings, colour=np.array(colour), stripes=stripes, caps=caps)


def limb(side, colours):
    """An arm along x: sleeve, cuff, hand."""
    x = 1 if side == "Left" else -1
    arm, fore, hand = side + "Arm", side + "ForeArm", side + "Hand"
    y = 1.43
    sleeve = [(0.12, 0.075, 0.075, {"Chest": 0.7, arm: 0.3}), (0.19, 0.070, 0.068, {"Chest": 0.3, arm: 0.7}), (0.30, 0.058, 0.056, {arm: 1}), (0.42, 0.050, 0.050, {arm: 0.8, fore: 0.2}),
              (0.48, 0.049, 0.049, {arm: 0.25, fore: 0.75}), (0.58, 0.047, 0.045, {fore: 1}), (0.67, 0.044, 0.040, {fore: 1})]
    palm = [(0.64, 0.028, 0.028, {fore: 1}), (0.70, 0.034, 0.022, {hand: 1}), (0.76, 0.044, 0.019, {hand: 1}), (0.82, 0.038, 0.016, {hand: 1}), (0.87, 0.018, 0.010, {hand: 1})]
    place = lambda rings: [(at * x, depth, across, (at * x, y, 0), joints) for at, across, depth, joints in rings]
    return [tube("x", place(sleeve), colours["top"], 0.10), tube("x", place(palm), colours["skin"])]


def leg(side, colours):
    x = 0.10 if side == "Left" else -0.10
    up, low, foot = side + "UpLeg", side + "Leg", side + "Foot"
    hose = [(0.98, 0.085, 0.10, {"Hips": 0.7, up: 0.3}), (0.86, 0.088, 0.095, {up: 1}), (0.66, 0.072, 0.076, {up: 1}), (0.53, 0.058, 0.062, {up: 0.6, low: 0.4}), (0.46, 0.056, 0.060, {up: 0.2, low: 0.8}), (0.34, 0.058, 0.060, {low: 1})]
    boot = [(0.36, 0.066, 0.068, {low: 1}), (0.24, 0.056, 0.060, {low: 1}), (0.12, 0.050, 0.058, {low: 0.7, foot: 0.3}), (0.07, 0.050, 0.062, {foot: 1})]
    shoe = [(-0.075, 0.034, 0.030, {foot: 1}), (-0.04, 0.046, 0.046, {foot: 1}), (0.05, 0.050, 0.042, {foot: 1}), (0.13, 0.048, 0.030, {foot: 1}), (0.18, 0.026, 0.018, {foot: 1})]
    parts = [tube("y", [(y, wide, deep, (x, y, 0), joints) for y, wide, deep, joints in hose], colours.get("legs", colours["boots"])),
             tube("y", [(y, wide, deep, (x, y, 0), joints) for y, wide, deep, joints in boot], colours["boots"]),
             tube("z", [(z, wide, high, (x, 0.004 + high, z), joints) for z, wide, high, joints in shoe], colours["boots"])]
    return parts


def body(colours):
    stout = colours.get("stout", 1)
    trunk = [(0.92, 0.150, 0.110, {"Hips": 1}), (1.02, 0.158 * stout, 0.118 * stout, {"Hips": 0.8, "Spine": 0.2}), (1.12, 0.146 * stout, 0.112 * stout, {"Hips": 0.2, "Spine": 0.8}), (1.24, 0.160, 0.118, {"Spine": 0.4, "Chest": 0.6}),
             (1.36, 0.176, 0.120, {"Chest": 1}), (1.44, 0.160, 0.105, {"Chest": 1}), (1.49, 0.095, 0.075, {"Chest": 0.7, "Neck": 0.3}), (1.52, 0.060, 0.058, {"Neck": 1})]
    ring = lambda rings, z=0: [(y, wide, deep, (0, y, z), joints) for y, wide, deep, joints in rings]
    head = [(1.50, 0.050, 0.052, {"Neck": 1}), (1.56, 0.052, 0.058, {"Head": 1}), (1.59, 0.062, 0.078, {"Head": 1}), (1.64, 0.074, 0.092, {"Head": 1}), (1.70, 0.080, 0.098, {"Head": 1}), (1.76, 0.074, 0.090, {"Head": 1}), (1.81, 0.046, 0.058, {"Head": 1}), (1.825, 0.012, 0.016, {"Head": 1})]
    parts = [tube("y", ring(trunk), colours["top"], 0.12), tube("y", ring(head, 0.012), colours["skin"]),
             tube("y", ring([(1.03, 0.166 * stout, 0.126 * stout, {"Hips": 0.7, "Spine": 0.3}), (1.075, 0.160 * stout, 0.122 * stout, {"Hips": 0.5, "Spine": 0.5})]), colours["belt"]),
             # The nose.
             tube("z", [(0.095, 0.016, 0.026, (0, 1.668, 0.095), {"Head": 1}), (0.122, 0.012, 0.017, (0, 1.662, 0.122), {"Head": 1}), (0.132, 0.005, 0.007, (0, 1.660, 0.132), {"Head": 1})], colours["skin"])]
    hair = ring([(1.62, 0.080, 0.070, {"Head": 1}), (1.70, 0.090, 0.092, {"Head": 1}), (1.77, 0.084, 0.092, {"Head": 1}), (1.825, 0.052, 0.062, {"Head": 1}), (1.842, 0.012, 0.016, {"Head": 1})], -0.022)
    parts.append(tube("y", hair, colours["hair"], 0.25))
    if colours.get("long_hair"):
        parts.append(tube("y", ring([(1.34, 0.060, 0.028, {"Chest": 1}), (1.46, 0.082, 0.040, {"Chest": 0.5, "Neck": 0.5}), (1.58, 0.084, 0.050, {"Head": 1}), (1.68, 0.078, 0.050, {"Head": 1})], -0.085), colours["hair"], 0.3))
    if colours.get("beard"):
        parts.append(tube("y", ring([(1.50, 0.020, 0.018, {"Head": 1}), (1.55, 0.046, 0.036, {"Head": 1}), (1.615, 0.058, 0.042, {"Head": 1})], 0.066), colours["hair"], 0.25))
    if "skirt" in colours:
        hem = colours.get("short", 0.16)
        rows = []
        for share in np.linspace(0, 1, 7):
            y = 1.03 + (hem - 1.03) * share
            wide = (0.160 + 0.125 * (1.03 - y) / 0.87) * stout
            rows.append((y, wide, wide * 0.88, share))
        # Each side of a skirt follows its own leg.
        parts.append(tube("y", [(y, wide, deep, (0, y, 0), ("skirt", share)) for y, wide, deep, share in rows], colours["skirt"], 0.22, caps=False))
        if "apron" in colours:
            parts.append(tube("y", [(y, wide * 0.72, 0.03, (0, y, deep * 0.94), ("skirt", share)) for y, wide, deep, share in rows[:6]], colours["apron"], 0.08))
    if "mail" in colours:
        parts.append(tube("y", ring([(0.80, 0.190, 0.150, {"Hips": 1}), (0.92, 0.170, 0.130, {"Hips": 1}), (1.02, 0.164, 0.124, {"Hips": 0.8, "Spine": 0.2})]), colours["mail"], 0.0, caps=False))
        for x, arm in ((1, "LeftArm"), (-1, "RightArm")):
            parts.append(tube("x", [(at * x, r, r, (at * x, 1.435, 0), {"Chest": 0.4, arm: 0.6}) for at, r in ((0.13, 0.090), (0.19, 0.096), (0.27, 0.078))], colours["mail"]))
    if "helm" in colours:
        parts.append(tube("y", ring([(1.60, 0.094, 0.090, {"Head": 1}), (1.72, 0.099, 0.112, {"Head": 1}), (1.79, 0.090, 0.104, {"Head": 1}), (1.85, 0.052, 0.062, {"Head": 1}), (1.90, 0.010, 0.012, {"Head": 1})], -0.012), colours["helm"]))
        parts.append(tube("y", ring([(1.725, 0.128, 0.142, {"Head": 1}), (1.742, 0.104, 0.118, {"Head": 1})], 0), colours["helm"]))
    if "hat" in colours:
        parts.append(tube("y", ring([(1.755, 0.190, 0.200, {"Head": 1}), (1.775, 0.180, 0.190, {"Head": 1})]), colours["hat"], 0.12))
        parts.append(tube("y", ring([(1.76, 0.098, 0.110, {"Head": 1}), (1.85, 0.082, 0.094, {"Head": 1}), (1.88, 0.040, 0.050, {"Head": 1})]), colours["hat"], 0.12))
    if "cap" in colours:
        parts.append(tube("y", ring([(1.74, 0.098, 0.106, {"Head": 1}), (1.79, 0.118, 0.124, {"Head": 1}), (1.84, 0.096, 0.100, {"Head": 1}), (1.86, 0.020, 0.022, {"Head": 1})], -0.008), colours["cap"], 0.1))
    if "hood" in colours:
        parts.append(tube("y", ring([(1.44, 0.150, 0.112, {"Chest": 1}), (1.52, 0.108, 0.100, {"Neck": 1}), (1.60, 0.100, 0.082, {"Head": 1}), (1.72, 0.106, 0.092, {"Head": 1}), (1.82, 0.078, 0.080, {"Head": 1}), (1.875, 0.020, 0.024, {"Head": 1})], -0.036), colours["hood"], 0.18))
    if "shawl" in colours:
        parts.append(tube("y", ring([(1.20, 0.196, 0.142, {"Chest": 0.8, "Spine": 0.2}), (1.34, 0.206, 0.140, {"Chest": 1}), (1.44, 0.186, 0.122, {"Chest": 1}), (1.50, 0.098, 0.084, {"Chest": 0.5, "Neck": 0.5})]), colours["shawl"], 0.2))
    return parts


def weights(joints, point):
    """The joints a point follows; a skirt's by the side and the depth it hangs at."""
    if isinstance(joints, dict): return joints
    share = joints[1] * 0.75
    left = 1 / (1 + np.exp(-point[0] / 0.05))
    low = max(0, share - 0.38)
    return {"Hips": 1 - share, "LeftUpLeg": left * (share - low), "RightUpLeg": (1 - left) * (share - low), "LeftLeg": left * low, "RightLeg": (1 - left) * low}


def ring_points(part, sides):
    """The tube's rings as points: [ring][side]."""
    turn = np.linspace(0, 2 * np.pi, sides, endpoint=False)
    points = []
    for along, wide, deep, middle, _ in part["rings"]:
        c, s = np.cos(turn), np.sin(turn)
        offset = {"y": (wide * s, 0 * s, deep * c), "x": (0 * s, deep * c, wide * s), "z": (wide * s, deep * c, 0 * s)}[part["axis"]]
        points.append(np.array(middle)[None, :] + np.stack(offset, 1))
    return np.array(points)


def triangles(part, sides):
    """Every triangle of a tube: corners, and each corner's joints. The normal points out."""
    points, rings = ring_points(part, sides), part["rings"]
    result = []
    def add(*corners):
        at = [c[0] for c in corners]
        normal = np.cross(at[1] - at[0], at[2] - at[0])
        if np.linalg.norm(normal) < 1e-10: return
        middle = corners[0][2]
        if np.dot(normal, np.mean(at, 0) - middle) < 0: corners = (corners[0], corners[2], corners[1])
        result.append(corners)
    for ring in range(len(rings) - 1):
        middle = (np.array(rings[ring][3]) + np.array(rings[ring + 1][3])) / 2
        for side in range(sides):
            following = (side + 1) % sides
            corner = lambda r, s: (points[r, s], rings[r][4], middle)
            add(corner(ring, side), corner(ring, following), corner(ring + 1, following))
            add(corner(ring, side), corner(ring + 1, following), corner(ring + 1, side))
    if part["caps"]:
        for ring, inner in ((0, 1), (len(rings) - 1, len(rings) - 2)):
            centre, inside = np.array(rings[ring][3], float), np.array(rings[inner][3], float)
            for side in range(sides):
                add((points[ring, side], rings[ring][4], inside), (points[ring, (side + 1) % sides], rings[ring][4], inside), (centre, rings[ring][4], inside))
    return result


def four(joints):
    best = sorted(((w, JOINT[name]) for name, w in joints.items() if w > 0.004), reverse=True)[:4]
    total = sum(w for w, _ in best)
    index = [j for _, j in best] + [0] * (4 - len(best))
    share = [round(255 * w / total) for w, _ in best] + [0] * (4 - len(best))
    share[0] += 255 - sum(share)
    return index, share


def quaternion(x, y, z):
    """The turn whose columns are x, y and z."""
    m = np.stack([x, y, z], 1)
    trace = np.trace(m)
    if trace > 0:
        s = 2 * np.sqrt(trace + 1)
        q = [(m[2, 1] - m[1, 2]) / s, (m[0, 2] - m[2, 0]) / s, (m[1, 0] - m[0, 1]) / s, s / 4]
    else:
        i = int(np.argmax(np.diag(m)))
        j, k = (i + 1) % 3, (i + 2) % 3
        s = 2 * np.sqrt(max(1 + m[i, i] - m[j, j] - m[k, k], 1e-12))
        q = [0.0] * 4
        q[i], q[j], q[k], q[3] = s / 4, (m[j, i] + m[i, j]) / s, (m[k, i] + m[i, k]) / s, (m[k, j] - m[j, k]) / s
    return np.array(q) / np.linalg.norm(q)


def paint(part, person, at, normal, rng):
    """A Gaussian's own colour, and the same with soft light from above baked in."""
    albedo = part["colour"] * (1 + 0.10 * (rng.random() - 0.5))
    if part["stripes"]:
        # Folds that run down the cloth.
        turn = np.arctan2(at[0], at[2]) if part["axis"] == "y" else at[0] * 60
        albedo = albedo * (1 + part["stripes"] * np.sin(turn * 9 + 5 * at[1]))
    if part["colour"] is not None and tuple(part["colour"]) == person["skin"] and at[2] > 0.06 and at[1] > 1.55:
        for eye in (-0.032, 0.032):
            if (at[0] - eye) ** 2 + (1.6 * (at[1] - 1.692)) ** 2 < 0.011 ** 2: albedo = np.array((0.07, 0.05, 0.05))
            if abs(at[0] - eye) < 0.020 and abs(at[1] - 1.718) < 0.005: albedo = np.array(person["hair"]) * 0.8
        if abs(at[0]) < 0.024 and abs(at[1] - 1.615) < 0.006: albedo = np.array((0.58, 0.26, 0.24))
    light = 0.62 + 0.30 * (0.5 + 0.5 * normal[1]) + 0.14 * max(normal[2], 0)
    return np.clip(albedo, 0, 1), np.clip(albedo * light, 0, 1)


class Glb:
    def __init__(self):
        self.blob, self.views, self.accessors = bytearray(), [], []

    def add(self, array, kind, normalized=False, bounds=False, target=None):
        array = np.ascontiguousarray(array)
        while len(self.blob) % 4: self.blob.append(0)
        view = {"buffer": 0, "byteOffset": len(self.blob), "byteLength": array.nbytes}
        if target: view["target"] = target
        self.blob += array.tobytes()
        accessor = {"bufferView": len(self.views), "componentType": {"f": 5126, "b": 5120, "B": 5121, "h": 5122, "H": 5123, "I": 5125}[array.dtype.char], "count": len(array), "type": kind}
        if normalized: accessor["normalized"] = True
        if bounds: accessor |= {"min": np.atleast_1d(array.min(0)).tolist(), "max": np.atleast_1d(array.max(0)).tolist()}
        self.views.append(view)
        self.accessors.append(accessor)
        return len(self.accessors) - 1

    def save(self, name, document):
        while len(self.blob) % 4: self.blob.append(0)
        document = {"asset": {"version": "2.0", "generator": "generate-people.py"}, "scene": 0, **document, "accessors": self.accessors, "bufferViews": self.views, "buffers": [{"byteLength": len(self.blob)}]}
        text = json.dumps(document, separators=(",", ":")).encode()
        text += b" " * (-len(text) % 4)
        (CONTENT / name).write_bytes(struct.pack("<4sII", b"glTF", 2, 28 + len(text) + len(self.blob)) + struct.pack("<I4s", len(text), b"JSON") + text + struct.pack("<I4s", len(self.blob), b"BIN\0") + bytes(self.blob))


def rig(glb):
    nodes = []
    for name, above, place in RIG:
        own = np.array(place) - (PLACE[JOINT[above]] if above else 0)
        node = {"name": name, "translation": [round(float(v), 6) for v in own]}
        below = [JOINT[other] for other, parent, _ in RIG if parent == name]
        nodes.append(node | ({"children": below} if below else {}))
    inverse = np.tile(np.eye(4, dtype=np.float32), (len(RIG), 1, 1))
    inverse[:, 3, :3] = -PLACE  # column major
    return nodes, {"joints": list(range(len(RIG))), "skeleton": 0, "inverseBindMatrices": glb.add(inverse.reshape(-1, 16), "MAT4")}


def person(name, look):
    rng = np.random.default_rng(sum(name.encode()))
    parts = body(look) + leg("Left", look) + leg("Right", look) + limb("Left", look) + limb("Right", look)
    glb = Glb()
    nodes, skin = rig(glb)

    # The mesh, one flat-coloured vertex a corner of each ring, drawn in under the Gaussians.
    corner_at, corner_normal, corner_colour, corner_joints, corner_weights = [], [], [], [], []
    for part in parts:
        for corners in triangles(part, SIDES):
            at = np.array([c[0] for c in corners])
            normal = np.cross(at[1] - at[0], at[2] - at[0])
            normal /= np.linalg.norm(normal)
            for point, joints, _ in corners:
                index, share = four(weights(joints, point))
                corner_at.append(point - INSET * normal)
                corner_normal.append(normal)
                # glTF's vertex colours are linear.
                corner_colour.append([*(np.clip(part["colour"] * 0.93, 0, 1) ** 2.2), 1])
                corner_joints.append(index)
                corner_weights.append(share)
    mesh = {"attributes": {
        "POSITION": glb.add(np.array(corner_at, np.float32), "VEC3", bounds=True), "NORMAL": glb.add(np.array(corner_normal, np.float32), "VEC3"),
        "COLOR_0": glb.add((np.array(corner_colour) * 65535).round().astype(np.uint16), "VEC4", True),
        "JOINTS_0": glb.add(np.array(corner_joints, np.uint8), "VEC4"), "WEIGHTS_0": glb.add(np.array(corner_weights, np.uint8), "VEC4", True)},
        "indices": glb.add(np.arange(len(corner_at), dtype=np.uint32), "SCALAR"), "material": 0, "extras": {"splatBaseMesh": True}}

    # The Gaussians, spread evenly over finer tubes.
    every = [(part, corners) for part in parts for corners in triangles(part, 24)]
    area = np.array([np.linalg.norm(np.cross(c[1][0] - c[0][0], c[2][0] - c[0][0])) / 2 for _, c in every])
    # A face takes more of them.
    share = area * np.array([5.0 if tuple(p["colour"]) == look["skin"] and c[0][0][1] > 1.55 else 1.0 for p, c in every])
    picked = np.searchsorted(np.cumsum(share) / share.sum(), (np.arange(GAUSSIANS) + rng.random(GAUSSIANS)) / GAUSSIANS)
    columns = {key: [] for key in ("at", "turn", "scale", "colour", "albedo", "normal", "joints", "weights")}
    for index in np.minimum(picked, len(every) - 1):
        part, corners = every[index]
        u, v = rng.random(2)
        if u + v > 1: u, v = 1 - u, 1 - v
        mix = (1 - u - v, u, v)
        at = sum(m * c[0] for m, c in zip(mix, corners))
        normal = np.cross(corners[1][0] - corners[0][0], corners[2][0] - corners[0][0])
        normal /= np.linalg.norm(normal)
        joints = {}
        for m, c in zip(mix, corners):
            for joint, w in weights(c[1], c[0]).items(): joints[joint] = joints.get(joint, 0) + m * w
        across = np.cross(normal, np.eye(3)[np.argmin(np.abs(normal))])
        across /= np.linalg.norm(across)
        size = 0.62 * np.sqrt(area.sum() / GAUSSIANS) / np.sqrt(share[index] / area[index]) * (0.8 + 0.4 * rng.random())
        albedo, colour = paint(part, look, at, normal, rng)
        joint, weight = four(joints)
        for key, value in zip(columns, (at, quaternion(across, np.cross(normal, across), normal), (size, 1.25 * size, 0.18 * size), (*colour, 0.96), (*albedo, 1), normal, joint, weight)): columns[key].append(value)
    signed = lambda rows: (np.array(rows) * 127).round().astype(np.int8)
    byte = lambda rows: (np.array(rows) * 255).round().astype(np.uint8)
    # _ALBEDO's alpha: open to the light, rough, no metal but a helm's.
    albedo = byte(columns["albedo"])
    albedo[:, 3] = 0xFE
    normals = np.concatenate([signed(columns["normal"]), np.zeros((GAUSSIANS, 1), np.int8)], 1)
    normal_accessor = glb.add(normals, "VEC3", True)
    glb.views[-1]["byteStride"] = 4
    cloud = {"mode": 0, "attributes": {
        "POSITION": glb.add(np.array(columns["at"], np.float32), "VEC3", bounds=True), "_ROTATION": glb.add((np.array(columns["turn"]) * 32767).round().astype(np.int16), "VEC4", True),
        "_SCALE": glb.add(np.array(columns["scale"], np.float32), "VEC3"), "_COLOR": glb.add(byte(columns["colour"]), "VEC4", True), "_ALBEDO": glb.add(albedo, "VEC4", True),
        "_NORMAL": normal_accessor, "JOINTS_0": glb.add(np.array(columns["joints"], np.uint8), "VEC4"), "WEIGHTS_0": glb.add(np.array(columns["weights"], np.uint8), "VEC4", True)}}
    nodes.append({"name": "figure", "mesh": 0, "skin": 0})
    glb.save(name + ".glb", {"scenes": [{"nodes": [0, len(RIG)]}], "nodes": nodes, "skins": [skin], "meshes": [{"primitives": [cloud, mesh]}],
                             "materials": [{"name": "cloth", "pbrMetallicRoughness": {"metallicFactor": 0, "roughnessFactor": 1}}]})


def turn(x=0.0, y=0.0, z=0.0):
    """Degrees about z, then y, then x, as a quaternion."""
    def about(axis, degrees):
        half = np.radians(degrees) / 2
        q = np.zeros(4)
        q[axis], q[3] = np.sin(half), np.cos(half)
        return q
    def times(a, b):
        return np.array([a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1], a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
                         a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3], a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2]])
    return times(about(0, x), times(about(1, y), about(2, z)))


def walk(p):
    swing = np.sin(2 * np.pi * p)
    pose = {"Spine": turn(3, 5 * swing), "Chest": turn(1, -9 * swing), "Head": turn(-3, 4 * swing), "Hips": turn(0, -4 * swing)}
    for side, sign, phase in (("Left", 1, p), ("Right", -1, p + 0.5)):
        ahead = np.sin(2 * np.pi * phase)
        # The knee bends as the leg comes forward, and gives a little when it lands.
        bend = 8 + 48 * max(0, np.cos(2 * np.pi * phase)) ** 1.5
        pose[side + "UpLeg"] = turn(-25 * ahead - 5)
        pose[side + "Leg"] = turn(bend)
        pose[side + "Foot"] = turn(12.5 * ahead - bend * 0.35)
        pose[side + "Arm"] = turn(24 * ahead, 0, -sign * 78)
        pose[side + "ForeArm"] = turn(0, -sign * (18 + 10 * -ahead))
    return pose, (0, -0.025 + 0.022 * np.cos(4 * np.pi * p + 0.4), 0)


def stand(p):
    breath, sway = np.sin(2 * np.pi * 2 * p), np.sin(2 * np.pi * p)
    pose = {"Spine": turn(1.2 * breath, 0, 1.5 * sway), "Chest": turn(-1.2 * breath), "Head": turn(0, 14 * sway)}
    for side, sign in (("Left", 1), ("Right", -1)):
        pose[side + "Arm"] = turn(-4, 0, -sign * (79 - breath))
        pose[side + "ForeArm"] = turn(0, -sign * 14)
        pose[side + "UpLeg"] = turn(0, 0, 1.5 * sway)
    return pose, (0.018 * -sway, 0, 0)


def talk(p):
    pose, place = stand(p)
    beat = np.sin(2 * np.pi * 3 * p) * np.sin(np.pi * p) ** 2
    pose["LeftArm"], pose["LeftForeArm"] = turn(-22 - 8 * beat, 0, -68), turn(0, -78 - 22 * beat)
    pose["RightForeArm"] = turn(0, 40 + 12 * beat)
    pose["Head"] = turn(5 * beat, 10 * np.sin(2 * np.pi * p))
    return pose, place


def clips(name="clips.glb", kept=(("walk", 1.12, walk), ("stand", 6.0, stand), ("talk", 5.0, talk))):
    glb = Glb()
    nodes, skin = rig(glb)
    animations = []
    for clip, seconds, pose_at in kept:
        keys = CLIP_KEYS if seconds < 2 else 3 * CLIP_KEYS
        times = glb.add(np.linspace(0, seconds, keys, dtype=np.float32), "SCALAR", bounds=True)
        poses = [pose_at(share) for share in np.linspace(0, 1, keys)]
        samplers, channels = [], []
        for joint in NAMES:
            turns = np.array([pose.get(joint, turn()) for pose, _ in poses], np.float32)
            samplers.append({"input": times, "output": glb.add(turns, "VEC4"), "interpolation": "LINEAR"})
            channels.append({"sampler": len(samplers) - 1, "target": {"node": JOINT[joint], "path": "rotation"}})
        samplers.append({"input": times, "output": glb.add(np.array([PLACE[0] + place for _, place in poses], np.float32), "VEC3"), "interpolation": "LINEAR"})
        channels.append({"sampler": len(samplers) - 1, "target": {"node": 0, "path": "translation"}})
        animations.append({"name": clip, "samplers": samplers, "channels": channels})
    glb.save(name, {"scenes": [{"nodes": [0]}], "nodes": nodes, "skins": [skin], "animations": animations})


if __name__ == "__main__":
    for who, look in PEOPLE.items(): person(who, look)
    clips()
