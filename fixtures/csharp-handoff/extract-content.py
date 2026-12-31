#!/usr/bin/env python3
"""Fills content/ with the people and their half of a handoff each. Nothing it writes is committed.

    python3 extract-content.py --people <Chaos content/people> --takes <folder of standing_*.glb and .exchange.json>

The takes are Asset Studio's standing handoffs: one scene with two people whose joints are called giver_... and
receiver_..., walking in, passing a cup and walking off. A game has two people who know nothing of one another, so
this takes the takes apart: each person's part while both feet stand, on that person's own skeleton, with where they
stood taken out of it, so that the game's own movement places them. Where the two stood and how each hand holds the
cup go to handoff.json, in numbers. Both folders are only read.
"""
import argparse
import json
import math
import shutil
import struct
from pathlib import Path

import numpy as np

RATE = 60
# The part of a take in which nobody lifts a foot, as frames: the two have come to a stand, both hold the cup, the
# receiver has it, and just before the first foot goes.
ENTER, CONTACT, SWITCH, EXIT = 127, 220, 234, 316
STANDS = 200
CUP_RADIUS, CUP_HEIGHT = 0.043, 0.172
# Moments of the walk that are looked at, and the metres over its lowest at which the ball of a foot is on the ground.
STEPS, BALL_LOW = 128, 0.065
MOTIONS = {"man": "tall-man", "woman": "short-woman", "keeper": "short-man", "maid": "tall-woman"}
PAIRS = [("man", "woman"), ("woman", "man"), ("keeper", "maid")]
REFUSES = ("man", "woman", "decline")
CLIPS = {"giver": "Give", "receiver": "Take"}
COMPONENTS = {5120: "i1", 5121: "u1", 5122: "<i2", 5123: "<u2", 5125: "<u4", 5126: "<f4"}
WIDTHS = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4, "MAT4": 16}


def matrices(q):
    x, y, z, w = np.moveaxis(q / np.linalg.norm(q, axis=-1, keepdims=True), -1, 0)
    rows = [1 - 2 * (y * y + z * z), 2 * (x * y - z * w), 2 * (x * z + y * w),
            2 * (x * y + z * w), 1 - 2 * (x * x + z * z), 2 * (y * z - x * w),
            2 * (x * z - y * w), 2 * (y * z + x * w), 1 - 2 * (x * x + y * y)]
    return np.stack(rows, -1).reshape(q.shape[:-1] + (3, 3))


def quaternion(m):
    k = np.array([[m[0, 0] - m[1, 1] - m[2, 2], 0, 0, 0],
                  [m[0, 1] + m[1, 0], m[1, 1] - m[0, 0] - m[2, 2], 0, 0],
                  [m[0, 2] + m[2, 0], m[1, 2] + m[2, 1], m[2, 2] - m[0, 0] - m[1, 1], 0],
                  [m[2, 1] - m[1, 2], m[0, 2] - m[2, 0], m[1, 0] - m[0, 1], m[0, 0] + m[1, 1] + m[2, 2]]])
    q = np.linalg.eigh(k)[1][:, -1]
    return q if q[3] >= 0 else -q


def about_up(angle):
    c, s = math.cos(angle), math.sin(angle)
    return np.array([[c, 0, s], [0, 1, 0], [-s, 0, c]])


class Scene:
    def __init__(self, path):
        data = Path(path).read_bytes()
        size = struct.unpack_from("<I", data, 12)[0]
        self.json = json.loads(data[20:20 + size])
        self.binary = data[28 + size:]
        self.nodes = self.json["nodes"]
        self.index = {node.get("name"): i for i, node in enumerate(self.nodes)}
        self.parent = [-1] * len(self.nodes)
        for i, node in enumerate(self.nodes):
            for child in node.get("children", []):
                self.parent[child] = i
        self.channels = {}
        for clip in self.json.get("animations", []):
            channels = self.channels[clip["name"]] = {}
            for channel in clip["channels"]:
                sampler = clip["samplers"][channel["sampler"]]
                target = channel["target"]
                channels[target["node"], target["path"]] = (self.read(sampler["input"])[:, 0], self.read(sampler["output"]))

    def read(self, index):
        accessor = self.json["accessors"][index]
        view = self.json["bufferViews"][accessor["bufferView"]]
        kind, width = np.dtype(COMPONENTS[accessor["componentType"]]), WIDTHS[accessor["type"]]
        start = view.get("byteOffset", 0) + accessor.get("byteOffset", 0)
        stride = view.get("byteStride", width * kind.itemsize)
        rows = [np.frombuffer(self.binary, kind, width, start + i * stride) for i in range(accessor["count"])]
        return np.array(rows, dtype=np.float64)

    def value(self, clip, node, path, times):
        rest = {"rotation": [0, 0, 0, 1], "translation": [0, 0, 0]}[path]
        keys = self.channels.get(clip, {}).get((node, path))
        if keys is None:
            return np.repeat(np.array([self.nodes[node].get(path, rest)], dtype=float), len(times), 0)
        at, values = keys
        first = np.clip(np.searchsorted(at, times + 1e-6, "right") - 1, 0, len(at) - 2)
        part = np.clip((times - at[first]) / (at[first + 1] - at[first]), 0, 1)[:, None]
        a, b = values[first], values[first + 1]
        if path == "rotation":
            b = np.where((a * b).sum(1, keepdims=True) < 0, -b, b)
        mixed = a + (b - a) * part
        return mixed / np.linalg.norm(mixed, axis=1, keepdims=True) if path == "rotation" else mixed

    def world(self, clip, node, times):
        turn = matrices(self.value(clip, node, "rotation", times))
        at = self.value(clip, node, "translation", times)
        up = self.parent[node]
        while up >= 0:
            over = matrices(self.value(clip, up, "rotation", times))
            at = np.einsum("tij,tj->ti", over, at) + self.value(clip, up, "translation", times)
            turn = over @ turn
            up = self.parent[up]
        return turn, at


class Pack:
    """A skeleton with clips and no mesh, as a clip pack is."""

    def __init__(self, body):
        self.body, self.binary, self.views, self.accessors, self.clips = body, bytearray(), [], [], []
        skin = body.json["skins"][0]
        kept, queue = [], [body.parent.index(-1)]
        while queue:
            node = queue.pop(0)
            if "mesh" in body.nodes[node] or body.nodes[node].get("name") == "body":
                continue
            kept.append(node)
            queue += body.nodes[node].get("children", [])
        self.number = {node: i for i, node in enumerate(kept)}
        self.nodes = []
        for node in kept:
            copy = {key: body.nodes[node][key] for key in ("name", "translation", "rotation", "scale") if key in body.nodes[node]}
            children = [self.number[c] for c in body.nodes[node].get("children", []) if c in self.number]
            self.nodes.append(copy | ({"children": children} if children else {}))
        self.skin = {"joints": [self.number[j] for j in skin["joints"]],
                     "inverseBindMatrices": self.write(body.read(skin["inverseBindMatrices"]), "MAT4")}

    def write(self, values, kind):
        values = np.asarray(values, dtype="<f4").reshape(len(values), -1)
        self.views.append({"buffer": 0, "byteOffset": len(self.binary), "byteLength": values.nbytes})
        self.binary += values.tobytes()
        entry = {"bufferView": len(self.views) - 1, "componentType": 5126, "count": len(values), "type": kind}
        if kind == "SCALAR":
            entry |= {"min": [float(values.min())], "max": [float(values.max())]}
        self.accessors.append(entry)
        return len(self.accessors) - 1

    def add(self, name, times, channels):
        clock = self.write(times[:, None], "SCALAR")
        samplers, targets = [], []
        for (node, path), values in channels.items():
            samplers.append({"input": clock, "output": self.write(values, "VEC4" if path == "rotation" else "VEC3")})
            targets.append({"sampler": len(samplers) - 1, "target": {"node": self.number[node], "path": path}})
        self.clips.append({"name": name, "samplers": samplers, "channels": targets})

    def save(self, path):
        document = {"asset": {"version": "2.0", "generator": "extract-content.py"}, "scene": 0, "scenes": [{"nodes": [0]}],
                    "nodes": self.nodes, "skins": [self.skin], "animations": self.clips, "accessors": self.accessors,
                    "bufferViews": self.views, "buffers": [{"byteLength": len(self.binary)}]}
        text = json.dumps(document, separators=(",", ":")).encode()
        text += b" " * (-len(text) % 4)
        size = 28 + len(text) + len(self.binary)
        path.write_bytes(struct.pack("<4sII", b"glTF", 2, size) + struct.pack("<I4s", len(text), b"JSON") + text
                         + struct.pack("<I4s", len(self.binary), b"BIN\0") + bytes(self.binary))


def stood(take, clip, role):
    """Where somebody stood: the point under the pelvis, and which way the hips look, from +z towards +x."""
    when = np.array([STANDS / RATE])
    left, right = (take.world(clip, take.index[f"{role}_thigh_{side}"], when)[1][0] for side in "lr")
    at = take.world(clip, take.index[f"{role}_pelvis"], when)[1][0]
    across = left - right
    return np.array([at[0], 0, at[2]]), math.atan2(-across[2], across[0])


def part(take, clip, role, body, first, last):
    """One person's channels between two frames, on their own skeleton and standing at the origin."""
    at, faces = stood(take, clip, role)
    times = np.arange(first, last + 1) / RATE
    plain = {node["name"].replace(".", ""): i for i, node in enumerate(body.nodes) if "name" in node}
    channels = {}
    for node, path in take.channels[clip]:
        name = take.nodes[node].get("name", "")
        if not name.startswith(role + "_") or path not in ("rotation", "translation"):
            continue
        own = plain.get(name[len(role) + 1:])
        if own is not None and "mesh" not in body.nodes[own]:
            channels[own, path] = take.value(clip, node, path, times)
    pelvis = body.index["pelvis"]
    turn, place = take.world(clip, take.index[role + "_pelvis"], times)
    back = about_up(-faces)
    over, under = (value[0] for value in body.world("", body.parent[pelvis], np.zeros(1)))
    channels[pelvis, "translation"] = (place - at) @ back.T @ over - under @ over
    channels[pelvis, "rotation"] = np.array([quaternion(over.T @ back @ one) for one in turn])
    turns = channels[pelvis, "rotation"]
    for i in range(1, len(turns)):
        if turns[i] @ turns[i - 1] < 0:
            turns[i] *= -1
    return times - times[0], channels


def gait(motions):
    """What one turn of the walk covers and lasts, and when in it each foot, left first, is lifted and is put down."""
    clip = "Walk"
    seconds = max(at[-1] for at, _ in motions.channels[clip].values())
    times = np.linspace(0, seconds, STEPS, endpoint=False)
    feet = [motions.world(clip, motions.index[f"foot_{side}"], times)[1] for side in "lr"]
    balls = [motions.world(clip, motions.index[f"ball_{side}"], times)[1] for side in "lr"]
    apart = feet[0][:, 2] - feet[1][:, 2]
    lifts, lands = [], []
    for foot, ball in zip(feet, balls):
        # It is lifted where it is farthest back, and is down once it has been farthest ahead and the ball is low again.
        lifts.append(int(np.argmin(ball[:, 2])) / STEPS)
        ahead = int(np.argmax(foot[:, 2]))
        lands.append(next(n % STEPS for n in range(ahead, ahead + STEPS) if ball[n % STEPS, 1] < ball[:, 1].min() + BALL_LOW) / STEPS)
    # Twice how far a foot goes back while the other is in the air.
    return {"stride": float(apart.max() - apart.min()), "walkSeconds": float(seconds), "lifts": lifts, "lands": lands}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--people", type=Path, required=True)
    parser.add_argument("--takes", type=Path, required=True)
    parser.add_argument("--out", type=Path, default=Path(__file__).parent / "content")
    given = parser.parse_args()
    people, clips = given.out / "people", given.out / "clips"
    people.mkdir(parents=True, exist_ok=True)
    clips.mkdir(parents=True, exist_ok=True)
    bodies, facts = {}, {"cup": {"radius": CUP_RADIUS, "height": CUP_HEIGHT}, "bodies": {}, "pairs": []}
    for name, motions in MOTIONS.items():
        shutil.copyfile(given.people / f"{name}.glb", people / f"{name}.glb")
        shutil.copyfile(given.people / f"{motions}-motions.glb", people / f"{motions}-motions.glb")
        bodies[name] = Scene(people / f"{name}.glb")
        facts["bodies"][name] = {"motions": f"people/{motions}-motions.glb"} | gait(Scene(people / f"{motions}-motions.glb"))
    for pair in PAIRS:
        stem = f"standing_{pair[0]}_{pair[1]}_accept"
        take = Scene(given.takes / f"{stem}.glb")
        clip = next(iter(take.channels))
        cup = take.index["DrinkingCup"]
        when = np.array([SWITCH / RATE])
        cup_turn, cup_at = (value[0] for value in take.world(clip, cup, when))
        entry = {"giver": {}, "receiver": {}, "cupHeight": float(cup_at[1]),
                 "seconds": {"contact": (CONTACT - ENTER) / RATE, "switch": (SWITCH - ENTER) / RATE, "exit": (EXIT - ENTER) / RATE}}
        for role, name in zip(("giver", "receiver"), pair):
            at, faces = stood(take, clip, role)
            hand_turn, hand_at = (value[0] for value in take.world(clip, take.index[role + "_hand_r"], when))
            pack = Pack(bodies[name])
            pack.add(CLIPS[role], *part(take, clip, role, bodies[name], ENTER, EXIT))
            file = f"clips/{pair[0]}-{pair[1]}-{role}.glb"
            pack.save(given.out / file)
            entry[role] = {"body": name, "clips": file, "x": float(at[0] - cup_at[0]), "z": float(at[2] - cup_at[2]), "faces": faces,
                           "cupInHand": {"at": (hand_turn.T @ (cup_at - hand_at)).tolist(), "turn": quaternion(hand_turn.T @ cup_turn).tolist()}}
        facts["pairs"].append(entry)
    giver, receiver, how = REFUSES
    take = Scene(given.takes / f"standing_{giver}_{receiver}_{how}.glb")
    clip = next(iter(take.channels))
    pack = Pack(bodies[receiver])
    # Until just before the first foot goes: she declines sooner than she would have taken it.
    pack.add("Refuse", *part(take, clip, "receiver", bodies[receiver], ENTER, 290))
    pack.save(clips / "refuse.glb")
    facts["refuse"] = "clips/refuse.glb"
    (given.out / "handoff.json").write_text(json.dumps(facts, indent=1) + "\n")
    print(f"{given.out}: {len(bodies)} people, {len(facts['pairs'])} pairs")


if __name__ == "__main__":
    main()
