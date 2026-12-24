# Solved garments

The renderer can move a character's skirt, robe or cloak as cloth: it swings,
folds, drapes and rests on the body. It is a look, off unless the product or
the player turns [`garmentSolving`](renderer-settings.md#video-options) on
("Cloth simulation" in the video options). The product steps nothing and reads
nothing back; for cloth that takes part in the world, use a
[soft body](soft-bodies.md).

```csharp
// The skirt and the cloak of this body may be solved.
CharacterBody hero = engine.Characters.CreateBody(
    new CharacterBodyRequest(bundle, recipe, CharacterLod.Medium, pack, 256, false) with { SolvedSlots = "skirt,cloak" });
```

`rusty demo garments` walks a character in both through turns, a run, a hard
stop, a seat and stairs.

## Whose garments

One character's at a time: the one nearest the first primary camera, within
12 m. One behind the camera counts as twice as far, and another takes over when
it is a fifth nearer. Its tables are made on a thread, so choosing it costs the
frame nothing. Everyone else's garments follow the skeleton, as they all do
with the setting off, on a device without 16-bit floats in shaders, on a
software adapter and in a browser. `gpu.garments` in `engine.renderer` says for
each character shown which it is, and why.

Two of its garments are solved: the first two its GLB lists, which are the
inmost. Any more follow the skeleton, and `overLimit` in the readout names them
by material. A character with parts severed stays on its pose.

## What a garment states

A character from [Parahuman](parahuman-characters.md#bodies) has it all from
`SolvedSlots`. Any other skinned GLB states it with two numbers a vertex:

| Attribute | Is on | Says |
| --- | --- | --- |
| `_HELD` | the garment's primitive | 1 follows the pose, 0 is loose, between is drawn to it |
| `_OUTSIDE` | what cloth rests on: skin, clothes, boots | 1 on the outermost surface, 0 on what other clothes cover |

- Hold the waist or collar for a few rows, and let go over one or two more.
- Weight the loose cloth to the skeleton too. That pose is what is drawn when
  it is not solved, where it starts, and what it is lightly drawn back to.
- One sheet is enough: a second sheet is solved as cloth as well. Vertices
  2 to 4 cm apart fold well; 1,000 to 2,500 make a garment.
- Cut a long skirt wide enough for a running stride (about 2 m around the hem).
  A narrower one rides up, as it would.
- List garments from the inside out. Each rests on the body and on those before
  it: a cloak on a skirt.
- Hold the inner garment wherever the one over it is held. Held cloth does not
  give way, so a loose skirt under a coat's held waist comes out through it.
- Skin a skirt's loose part to the legs as well as the hips, and to nothing it is
  not worn round: that is how the solver tells a leg, which holds the cloth,
  from an arm it catches on.
- Leave a part cloth would catch on out of `_OUTSIDE`: a cloak winds round
  swinging forearms, and a hem hooks on the lining of a boot.

`fixtures/csharp-garments/derive.py` makes such a GLB.

## What it does not do

- Cloth rests on its own character and on flat ground at the character's feet,
  and on nothing else: it goes into a chair, a wall or a stair.
- It goes through itself, and through other characters.
- There is no wind, and every garment is the same cloth: a medium wool.

Cloth answers to how its character moves, so let speed build up and die away
over a few tenths of a second, as legs do it. A character that goes from
standing to a run in one frame has its cloak thrown over its head. In a run at
30 frames a second a thigh shows through a skirt here and there for a moment; at
60 it hardly does.

Cloth starts again from the pose when its character is placed elsewhere or the
world's origin moves (more than 1 m in a frame, faster than 60 m/s), when the
camera cuts, after a pause of more than half a second, and when it has been
torn far from the pose.

## How it works

`render-wgpu` `garments.rs`. After the skeleton has posed the garment, one
compute pass moves its loose vertices by implicit Euler steps of about 1/240 s,
at most four a frame, and writes them over the posed ones, so shadows, motion
vectors and rays see the cloth. A learned optimizer, NeDO, finds each step in
five iterations; its weights (227 KB) and the notice are in
`render-wgpu/src/garments`, under the Apache License 2.0.

Cloth is kept off the triangle of the body nearest it, looked up 120 times a
second: a running leg goes five centimetres in a sixtieth. A garment is worn
round the limbs its loose vertices are skinned to, by a tenth or more, and its
held ones are not: a skirt round the legs, a cloak round nothing. It never goes
through those. On the wrong side of anything else, such as a skirt that a
swinging arm has taken up, it goes back through.

The demo's skirt and cloak, 3,968 vertices, take 4.7 ms on a Radeon 8060S and
about twice that on an RTX 3080. A finely meshed body costs more to look up
contacts on: with 37,000 triangles to rest on, 6.5 ms.
