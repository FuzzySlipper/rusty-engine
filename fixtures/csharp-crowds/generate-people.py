"""The people of the crowds demo: the townsfolk demo's figures as skinned meshes alone, for hundreds of them, two that
only this demo has, and the clips they share."""
import importlib.util
from pathlib import Path

import numpy as np

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("people", HERE.parent / "csharp-townsfolk" / "generate-people.py")
people = importlib.util.module_from_spec(spec)
spec.loader.exec_module(people)
people.CONTENT = HERE / "content"
SIDES = 6
turn = people.turn

LOOKS = dict(people.PEOPLE)
LOOKS["soldier"] = dict(skin=people.SKIN, hair=(0.20, 0.13, 0.08), top=(0.16, 0.26, 0.48), mail=(0.50, 0.52, 0.56), legs=(0.72, 0.70, 0.62), boots=(0.10, 0.09, 0.08), belt=(0.80, 0.78, 0.70), helm=(0.66, 0.68, 0.72))
LOOKS["captain"] = LOOKS["soldier"] | dict(top=(0.62, 0.10, 0.10), helm=(0.86, 0.70, 0.26), belt=(0.86, 0.70, 0.26))


def figure(name, look):
    parts = people.body(look) + people.leg("Left", look) + people.leg("Right", look) + people.limb("Left", look) + people.limb("Right", look)
    glb = people.Glb()
    nodes, skin = people.rig(glb)
    at, normals, colours, joints, weights = [], [], [], [], []
    for part in parts:
        for corners in people.triangles(part, SIDES):
            points = np.array([corner[0] for corner in corners])
            normal = np.cross(points[1] - points[0], points[2] - points[0])
            normal /= np.linalg.norm(normal)
            for point, follows, _ in corners:
                index, share = people.four(people.weights(follows, point))
                at.append(point)
                normals.append(normal)
                colours.append([*(np.clip(part["colour"], 0, 1) ** 2.2), 1])
                joints.append(index)
                weights.append(share)
    mesh = {"attributes": {
        "POSITION": glb.add(np.array(at, np.float32), "VEC3", bounds=True), "NORMAL": glb.add(np.array(normals, np.float32), "VEC3"),
        "COLOR_0": glb.add((np.array(colours) * 65535).round().astype(np.uint16), "VEC4", True),
        "JOINTS_0": glb.add(np.array(joints, np.uint8), "VEC4"), "WEIGHTS_0": glb.add(np.array(weights, np.uint8), "VEC4", True)},
        "indices": glb.add(np.arange(len(at), dtype=np.uint16), "SCALAR"), "material": 0}
    nodes.append({"name": "figure", "mesh": 0, "skin": 0})
    glb.save(name + ".glb", {"scenes": [{"nodes": [0, len(people.RIG)]}], "nodes": nodes, "skins": [skin], "meshes": [{"primitives": [mesh]}],
                             "materials": [{"name": "cloth", "pbrMetallicRoughness": {"metallicFactor": 0, "roughnessFactor": 1}}]})
    print(name, len(at) // 3, "triangles")


def run(p):
    """Longer steps, a lean forward, the arms bent and swinging."""
    pose, _ = people.walk(p)
    pose["Spine"] = turn(12, 6 * np.sin(2 * np.pi * p))
    for side, sign, phase in (("Left", 1, p), ("Right", -1, p + 0.5)):
        ahead = np.sin(2 * np.pi * phase)
        bend = 18 + 78 * max(0, np.cos(2 * np.pi * phase)) ** 1.5
        pose[side + "UpLeg"] = turn(-44 * ahead - 14)
        pose[side + "Leg"] = turn(bend)
        pose[side + "Foot"] = turn(16 * ahead - bend * 0.3)
        pose[side + "Arm"] = turn(46 * ahead, 0, -sign * 74)
        pose[side + "ForeArm"] = turn(0, -sign * 84)
    return pose, (0, -0.02 + 0.05 * np.cos(4 * np.pi * p + 0.4), 0)


def march(p):
    """A walk with a straight back, stiff arms and a lifted knee."""
    pose, place = people.walk(p)
    pose |= {"Spine": turn(), "Chest": turn(-2), "Head": turn(), "Hips": turn()}
    for side, sign, phase in (("Left", 1, p), ("Right", -1, p + 0.5)):
        ahead = np.sin(2 * np.pi * phase)
        pose[side + "UpLeg"] = turn(-30 * ahead - 8)
        pose[side + "Arm"] = turn(30 * ahead, 0, -sign * 84)
        pose[side + "ForeArm"] = turn(0, -sign * 6)
    return pose, place


def fall(p):
    """In the air: the arms out and up for balance, the knees drawn in to land on."""
    sway = np.sin(2 * np.pi * p)
    pose, _ = people.stand(p)
    pose |= {"Spine": turn(14), "Chest": turn(4), "Head": turn(12), "Hips": turn()}
    for side, sign in (("Left", 1), ("Right", -1)):
        pose[side + "Arm"] = turn(-10 + 8 * sway * sign, 0, sign * (6 + 12 * sway))
        pose[side + "ForeArm"] = turn(0, -sign * 32)
        pose[side + "UpLeg"] = turn(-38 - 12 * sign)
        pose[side + "Leg"] = turn(52 + 10 * sign)
        pose[side + "Foot"] = turn(10)
    return pose, (0, 0, 0)


def attention(p):
    pose, _ = people.stand(p)
    pose |= {"Head": turn(), "Spine": turn(), "Chest": turn(-2 + 0.6 * np.sin(4 * np.pi * p))}
    for side, sign in (("Left", 1), ("Right", -1)):
        pose[side + "Arm"], pose[side + "ForeArm"], pose[side + "UpLeg"] = turn(0, 0, -sign * 85), turn(0, -sign * 4), turn()
    return pose, (0, 0, 0)


for who, look in LOOKS.items(): figure(who, look)
people.clips("clips.glb", (("walk", 1.12, people.walk), ("run", 0.66, run), ("march", 1.0, march), ("fall", 0.8, fall), ("stand", 6.0, people.stand), ("talk", 5.0, people.talk), ("attention", 4.0, attention)))
