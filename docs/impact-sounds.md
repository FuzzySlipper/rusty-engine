# The sound of what touches

`engine.Impacts` makes things sound as they hit, scrape, roll and come down, from
what they are made of, how large they are and how hard they meet. A product needs no
clip for any of it: it says what its materials sound like and which Dynamics worlds are
heard, and the Engine makes the sounds from the contacts of each step and plays them
where they happen.

What else happens to things that break, burn and fall is in
[a world that reacts](reacting-worlds.md). A game that uses more than one of them
names each material once for all, in a `MatterTable`.

```csharp
engine.Impacts.SetSounds(new ImpactSoundsRequest(
    new ImpactMaterial[] { new(Oak, ImpactSound.Wood), new ImpactMaterial(Iron, ImpactSound.Metal) with { Pitch = .8f } },
    new ImpactVoxel[] { new(PlankSlot, Oak), new(PlateSlot, Iron) }));
engine.Impacts.Listen(world, environment: Oak);
engine.Impacts.SetBody(chest, Oak);
```

## What sounds as what

A **material** is one of seven sounds (`ImpactSound`: wood, stone, brick, metal,
glass, bone, earth) under the product's own number. Each sound is two things
together: short hits recorded of that material, chosen and pitched by size and force,
and notes, a body and a weight computed for a thing of that size. These tune it, and 1
is as made:

| Value | Makes it |
| --- | --- |
| `Pitch` | higher |
| `Ring` | ring longer |
| `Brightness` | brighter: lower it for what is wet, covered or rotten |
| `Volume` | louder |
| `Recorded` | rougher, with louder recorded hits |
| `Computed` | clearer and heavier, with louder computed notes and body |
| `Hollow` | boom: 0 is a solid block, 1 a drum, an empty crate or a bottle |

A thing's weight does not say that it is hollow, for a body's shape is often larger
than the thing. So a barrel is a material of its own beside the oak it is made of,
`new ImpactMaterial(Barrel, ImpactSound.Wood) with { Hollow = 1 }`, given to it with
`SetBody`. Its boom is as low as recorded drums, crates and bottles of its size are.

Size needs no setting: a small thing sounds higher than a large one, by the volume of
its shape or its cells. `SetSounds` can be called while things sound, and remakes only
the materials that changed, so a product can put these on the
[tunables panel](playtest-inspection.md#tunables-panel) and tune by ear, as the demo
does.

A product adds **hits of its own** to a material with `Hits`, each a clip of one blow:
dry, near, and one hit long. The Engine measures how high each is and chooses,
pitches, merges and muffles them as it does its own. With `OwnHitsOnly` none of the
Engine's recorded hits are in the material, which makes one there is no sound for:

```csharp
new ImpactMaterial(Crystal, ImpactSound.Glass) with { OwnHitsOnly = true, Computed = .3f }
...
new ImpactSoundsRequest(materials, voxels, clips.Select(clip => new ImpactHit(Crystal, clip)).ToArray())
```

`Sound` then still gives what is computed. The clips stay open while the sounds are set.

What touches is looked up in this order:

1. a body's own material (`SetBody`), where 0 is silent;
2. the voxel that is touched, in the scene or in a [voxel body](voxel-bodies.md),
   by the material slots in `Voxels`;
3. the world's default for its bodies, or for its environment (`Listen`).

A piece that breaks off a voxel body sounds as its cells do, with nothing to set.

## Silence, replace, add

- `Silence(body)` makes no sound of what a body touches. A walker's capsule wants this: its feet
  are blows of their own.
- `Read(world)` has what touched in the steps of this call, silent or not, loudest
  first: the bodies, the place, the speed, the joules and the materials. A product
  plays a clip of its own from it, or lets a guard hear it.
- `LeaveOut(world, impact)` makes no sound of one contact `Read` gave, such as a sword
  on a shield, for the product to play its own. What else the two touch still sounds.
- `Strike` adds a blow no solver sees: a footstep, a sword on a shield, a jar that
  breaks. It joins the sounds of the same call.
- `Ignore(world)` stops listening. `SetSounds` with no materials ends all of it.

## Through walls, and with the world

Each place that sounds is a source of its own at that place. Walls, doorways and the
listener's space act on it as on any other source
([world acoustics](recorded-audio.md#world-acoustics)), and the bus it plays on
(`Bus`, by default `Sfx`) sets its volume and [its clock](recorded-audio.md#buses):
a held world holds a falling wall's sound, and slow motion slows it.

## How many are one

A wall that comes down has hundreds of blows in one step. The loudest `MostHits` of
a step play one by one; the rest are one texture for each place and material, as
loud as they are together, over the low thud of the weight that lands and the
patter of what breaks off. Touches near each other are one place, wider the farther
the listener is, and at most `MostPlaces` sound at once. So a collapse plays as few
sounds as a dropped crate does, however many bricks it has.

A thing at rest is silent, and so is a heap that settles: only a push beyond what
bears its own weight is a blow.

## More of the Engine's hits

They are in [`svc-impact/recordings`](../rust/crates/svc-impact/recordings/README.md),
all CC0, with where each is from and how to cut and add one.

## Limits

- The sounds are for things that fall and break, not for an instrument
  or a door's own creak.
- Soft bodies, ropes and ragdoll bones are heard only as the bodies the solver has for
  them.
- Each material's sounds are made once, on a thread of their own, some tens of
  milliseconds after `SetSounds` (metal, a few tenths of a second); until then it is
  silent. A browser's mixer has no thread for it and makes them a little at a time
  between blocks, about 0.6 s for each material: set the sounds while the product
  loads.

The [demo](demos.md) `impacts`
([csharp-impacts](../fixtures/csharp-impacts/README.md)) is a yard to knock things
over in. [Performance](performance.md) says how to measure a step; what a collapse
costs is in the fixture's README.
