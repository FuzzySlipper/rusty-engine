# Cube objects

A cube object is a thing of small cubes from a file: a table, a vase, a barrel, a
lamp. Its cubes are of its own size and it stands at its own turn, so a vase of
3 cm cubes stands beside a wall of 6.25 cm voxels. It is shot, burnt, blown up,
soaked, pushed over and saved like everything else of voxels.

**It is a [voxel body](voxel-bodies.md) from the moment it is placed**, asleep. All of
a kind share their cells, their mesh, their relief and their collision shape until
something changes one of them, so there is no other mesh to swap for a body when a
bullet comes, and a hundred chairs cost little more than one.

```csharp
kept = new VoxelUpkeep(engine, session, world) { Drawn = presentation, Fire = fire, Rules = rules };
furniture = new CubeObjects(engine, session, world, kept);

CubeObjectKind chair = furniture.Open("objects/chair.cubeobject", surface => slots[surface]);
CubeObject seat = furniture.Place(chair, new(2, 0, 3), Quaternion.CreateFromAxisAngle(Vector3.UnitY, 0.6f));

// Each update, before the world's step:
VoxelUpkeepResult done = kept.Follow();
furniture.Follow();
```

[`VoxelUpkeep`](voxel-bodies.md#kept-up-with-fire-blasts-and-edits) breaks, burns and
follows the bodies. `CubeObjects` keeps what makes them objects: doors on hinges,
lamps, what holds them to a wall, and the save. `Find` says which object a body is of,
or came off, for a shot or a hand.

The demo is [`rusty demo objects`](../fixtures/csharp-cube-objects/README.md): a house of
sixty-seven things of eighteen kinds.

## The file

The Voxel Lab of asset-studio draws them, as `voxel_model` files of JSON. A layer is
rows of marks, and the legend says what a mark is. The game's file is packed from it:

```bash
rusty asset cube-objects models/furniture.json --output content/objects
```

One `<id>.cubeobject` comes out for each model. The command checks everything that can
be wrong with a model, such as a door that hangs on nothing, a joint without cubes, cubes
that touch no others, or a stool that would tip over by itself, and says where. **The
running game takes the packed file as it is.** Without `--output` it only checks.

Beside its cubes a model has, all of it optional:

| In the model | Says |
| --- | --- |
| `cube` | metres across a cube, 0.0625 by default |
| `stands` | `floor`, `wall` or `ceiling`: what its origin lies on. A wall is to the north of it |
| a mark's `held` | these cubes hold it to the wall, ceiling or floor. Without any it stands free |
| a mark's `turn`, `variant` | the cube's quarter turns about the vertical and its variant, so that cubes of one material differ, as a voxel's cell state does. At most 2047; a model without pictures may use 4096 to 8191 too |
| a mark's `slope` | how its cubes are [cut](#slopes). Without it they are whole |
| a mark's `part` | which part it is of |
| a part's `joint` | how it hangs on its `parent`: `"glued"`, `{ "glue": 0.4 }`, `{ "hinge": "up", "from": 0, "to": 110, "drag": 0.05 }` about its `pivot`, or `"loose"` |
| `lamps` | a light at a place, its `color`, `candela` and `reach`, an `aim` and `angle` for a cone, the `marks` that shine, and what they turn to when it is out (`spent`) |
| `pictures` | places for a [picture](#pictures): the `side`, the `marks` it covers, what it `shows` |

- **Materials stay names.** The file says `oak` and `glass`. The game says which slot
  each is, and so its look, relief, resistance, weight, fuel and sound. One slot of 0
  leaves a surface out.
- **Glued** parts are one body that comes apart at the joint. `glue` is how much of a
  blow the joint stands, next to what the material does: 1 as much, 0.4 breaks at two
  fifths of it. A plain `"glued"` is as strong as the wood.
- **Loose and hinged** parts are bodies of their own. The books of a shelf and the fruit
  in a bowl come in one file and lie asleep where they were drawn. A door hangs on the
  piece that has cubes at its hinge, and falls when that goes.

A side has at most 256 cubes.

## Slopes

A cube may be drawn cut at 45 degrees: a slope takes an edge off it, an outer corner leaves
one corner of it, and an inner corner takes one off. That is for roofs, lids, cushions and
brackets, and for what is round. Only the cubes of a mark that says so are cut:

```json
"legend": {
  "r": { "surface": "terracotta", "slope": "top west" },
  "c": { "surface": "cloth_red", "slope": "top" },
  "l": { "surface": "oak_dark", "part": "lid", "slope": ["top north", "top south"] }
}
```

| `slope` | Its cubes |
| --- | --- |
| two sides that meet: `"top south"`, `"under east"`, `"north west"` | are all a slope that looks that way |
| three: `"top south east"` | are all an outer corner |
| `inner` and three: `"inner top south east"` | are all an inner corner |
| one alone: `"top"`, `"under"`, `"east"` | are cut on that side, each as its neighbours ask for: a slope at an edge, a corner at a corner, and whole elsewhere |
| `"sides"` | the same along the upright edges |
| a list of these | take the first that looks only to where nothing is |

**Only the drawing sees a slope.** Shots, fire, blasts, water, feet and saves go on with
whole cubes, so a ball stops a little before a slope, and someone stands a little over it.
A cube keeps its slope through cuts, falls, char, saves and [settling into a
scene](voxel-bodies.md#out-of-a-scene-and-back), where it turns with its piece.

- **The slope is in the cube's variant.** Variants from 2048 to 4095 are those of cubes with
  one: 2048, and 64 for each shape, and the cube's own variant, which is at most 63. Number
  no plain cubes there, in an object or in a scene: `VoxelCellState.Encode` refuses those
  numbers, and a state made by hand has to keep off them. `VoxelCellState.Variant` gives the
  cube's own, which materials and rules go by, and `HasSlope` says whether it has one.
- **Char** of a variant up to 63 keeps the slope. One with a higher `ToVariant` makes the
  cube whole.
- **No picture** lies on a cube with a slope, and the command says where one would. Its
  material's texture is laid on from above or below, or on an upright slope from the side,
  and is 1.4 times as long there.
- **No relief** is on a cube with a slope. The cubes beside it have theirs.
- **Glass**, and all else in `SeeThroughSlots`, is drawn whole.
- **A body with a slope is always [meshes](voxel-bodies.md#automatic)**, moving or not.
- **Whole again** are cubes that fly off as debris, and what of a scene is drawn from
  [wider cubes](smooth-voxel-surfaces.md#scenes-of-cubes) far away. Nothing grows on slopes.
- **Meshing** a thing full of slopes takes two to four times as long as one of plain
  cubes. It has about as many faces, of the same eight bytes.

## Placing

`Place` puts the origin of an object at a place and turn. It lies asleep, collides and
is in the way, and costs a step nothing until something touches it. With `loose` it
falls from there, and nothing holds it to a wall.

What wakes one: a body or a [walker](#who-walks-in-the-room) that pushes it, a hit, a
fire that reaches it, water that lifts it, or the going of what it stood on. A picture
falls when the wall behind it is shot away.

Without `CubeObjects`, `VoxelBodies.OpenModel`, `SetModelSlots`, `ReadModel`, `Place`
and `Restore` are the calls under it, for a product that keeps its bodies itself.

## Pictures

A painting, a poster, a label, a dial or a screen is one picture of any fineness, laid
over a side of some cubes. The model has the place for it:

```json
"pictures": { "label": { "side": "south", "marks": ["p"], "shows": "wine", "image": "../content/pictures/wine.png" } }
```

- `side` is `north`, `east`, `south`, `west`, `top` or `under`.
- It covers the box round the cubes of its `marks`, as whoever looks at that side sees
  them, and is stretched to it. On each line of sight the first of these cubes shows its
  part. Give it a mark of its own: one that is used elsewhere too makes the box larger.
- It is upright on the four upright sides. On the top and under it, its upper edge is to
  the north, and `turn` turns it by that many quarters by the clock, for whoever looks at
  that side. Where the same cubes have a picture on their top and one on their underside, as
  a tray one cube thick has, their two turns add up to an even number. None on either will do.
- It covers its side whole. Where the image is transparent, the colour that its file holds
  there shows, which is often black.
- `shows` is the picture's name to the game; without it, the name of the place. `image`
  is for the Voxel Lab only.

The game says what a name looks like:

```csharp
VoxelBodyPresentationCreateRequest look = new(materials);
kept.Drawn = engine.VoxelBodies.CreatePresentation(look);
furniture.SetPictures(look, name => new MaterialRequest(white, textures[name], 0.75f, white, default, 0, false));

furniture.Place(bottle, shelf, Quaternion.Identity, pictures: new Dictionary<string, string> { ["label"] = "cider" });
furniture.SetPicture(screen, "screen", "news");
```

Open the textures with `TextureWrap.Clamp` and `TextureFilter.Linear`. The Engine sets the
material's `TextureScale` and `TextureOffset`; the rest of it is the game's, such as
an emission texture for a screen that glows.

- **Each cube keeps its part of the picture.** A shot leaves a hole in it, and the cubes
  that fly off have their bits of it. A corner that breaks off takes its corner along, and
  a picture over two doors parts as they open. The other sides of those cubes, and what is
  behind, look as their material does.
- **It burns and goes dark with its cubes**, as it is bound to their material: char and
  the `spent` of a lamp show none.
- **Its cubes have variants of their own**, from 4096 up. The game's variants of a
  material are those up to 2047. A `VoxelBodyScorch` that turns the material to one of them
  takes the picture off the scorched cubes. It has to be the material's rule for
  variant 0, which covers all variants without a rule.
- **Relief** is that of the cubes' own material. The picture lies over it.
- **A save** has the names that were chosen in place of the model's.

The same works on a wall of a [voxel scene](voxel-bodies.md#on-the-screen) and on any voxel body,
by hand. Give the cells a variant of their own and bind a material to one side of it:

```csharp
// A poster 12 voxels wide and 16 high on the south side of a wall, its lower left corner at voxel (left, low).
Material poster = engine.Graphics.CreateMaterial(paper with { TextureScale = new(1 / 12f, 1 / 16f), TextureOffset = new(-left / 12f, (low + 16) / 16f) });
VoxelSceneFaceMaterialBinding[] faces = [new(Poster, plaster, SpatialFace.PosZ, poster)];
```

`TextureOffset` counts from the scene's voxel 0, or a body's `TextureOrigin`. For whoever
looks at the side, X is minus the place of the picture's left edge where it looks south or
west, and plus it where it looks north or east. Y is plus the height of its upper edge.

## Breaking

`VoxelUpkeepRules.Knocks` says what a blow does to each material, and turns it on:

```csharp
kept.Rules = kept.Rules with { Weights = matters.Weights, Knocks = matters.Knocks };
```

| `KnockMatter` | |
| --- | --- |
| `Stands` | how fast a blow it stands, in metres per second. What falls from a table lands at about 4 |
| `Toughness` | joules that break a litre of it, or crack one |
| `Shard` | how wide its shards are, if it is brittle; 0 for what is only bitten into |

`KnockMatters` has glass, pottery, boards, timber, brick and stone to start from, and a
`MatterTable` brings them with the rest of a material.

- **Brittle** matter comes apart in shards and loses no cube by it. A vase that falls
  onto boards lies there in a dozen pieces, each a body.
- **Tough** matter loses a bite where it was hit, up to what the blow has joules for.
- **Glue** gives way when the blow, as it reaches the joint, is faster than the glue
  stands. A chair dropped from a roof loses its legs whole.
- **What is no blow:** a load, however heavy, someone who leans or walks against it,
  being placed, loaded from a save, or settling. `Spare` names bodies that no knock may
  break, such as a chest that a quest needs.

`VoxelUpkeep.Strike` deals a blow of the product's own on what a ray met: a shot, a kick,
an axe. It takes newton seconds and joules apart, since a ball has many joules and
little push and goes through a chair, and a boot the other way round takes it to pieces.

```csharp
DynamicsRayHit met = engine.Dynamics.CastRay(new(world, muzzle, aim, 40));
if (met.VoxelBody != default) kept.Strike(met, aim * 6, 900);
```

What a bite takes and crumbs too small for a body [fly off](voxel-bodies.md#what-goes-flies-off)
as the cubes they were, with `Debris` in the rules. `VoxelUpkeepResult.Knocked` has every blow
that was hard enough, with its place, material and joules, for dust and sound.

The calls under it are `VoxelBodies.ListenForBlows` and `ReadBlows`, and in an
[edit](voxel-bodies.md#an-edit) `Shatters`, `Jolts` and `Burst`.

## Who walks in the room

- **A walker pushes them.** Give the [character](csharp-lifecycle.md) the world with
  `CharacterDynamics.In(world)` and hand the `Reaction` of its `BodyTouches` to
  `Dynamics.StepWithReactions`. What weighs `SolidMass` and more stops it, and gives way as
  its weight lets it. It goes through what is lighter, and the touches say so.
- **A crowd walks round them.** `VoxelUpkeepRules.Obstructs` names the grids of the
  [walking map](csharp-lifecycle.md#doors) on which bodies that lie still are solid. A
  chair is in the way where it came to rest, and no longer once it is stirred. What is
  no higher than `StepsOver` is in nobody's way. `VoxelBodies.ReadRests` tells the same to a
  product that keeps a map of its own.

## Saving

```csharp
CubeObjectSave[] saved = furniture.Save();   // plain data, for the product's own format
furniture.Load(saved);                       // with its kinds open
```

One that lies asleep where it was put, by all that held it, is a name and a place. One
that was only moved, or that lost its wall, has the place of each of its parts. One that is
broken has the cubes left of each piece, as runs. It comes back lying as it lay, with its
glue, its doors and the lamps that still burned. What was on the move goes on at the speed
and spin it had, and what hung by a part of its hooks hangs by those.

Save after `VoxelUpkeep.Follow`, which breaks what the last step knocked.

## What it costs

A thing that sleeps costs a step nothing that can be measured: a thousand tables add
2.5 microseconds to it. Placing a thousand takes a millisecond, as they share their
cells and shape. A thousand drawn are five draws. What is awake costs as other
[voxel bodies](voxel-bodies.md#in-a-dynamics-world) do, and one that was changed has
cells and a mesh of its own from then on.

The demo's house with sixty-six things in it, which are 265 bodies, and twelve lamps that
are lit, at 1080p, in milliseconds:

| | Radeon 8060S, Ryzen AI Max+ 395 | GeForce RTX 3080, Ryzen 7 3700X |
| --- | --- | --- |
| a frame on the card: the house alone | 2.2 | 3.4 |
| with all things in it, asleep or awake | 3.0 to 3.6 | 4.4 to 4.8 |
| while the loft falls | 5.5 | 5.1 |
| a step of physics: the house alone | 0.01 | 0.05 |
| with all things in it, asleep | 0.03 | 0.08 |
| with 255 to 275 bodies awake | 1.5 | 2.7 |
| as the loft lands, with 400 to 550 pieces awake | up to 3 | up to 9 |
| over the 24 seconds until its heap lies still | 1.1 | 1.9 |

The RTX 3080 held 60 frames a second at half of its clock, so it can do the frame faster.
What costs is the fall: for the first seconds all pieces of a heap move and touch new ones,
and the time goes into finding where, on all threads. After that
[each piece sleeps by itself](csharp-lifecycle.md#body-sleep), and a step costs by the few that
still stir. So let few things of many parts, such as full bookcases, fall at once where the
processor is slow.

Fifty paintings with one picture are one draw, and each different picture adds four. The
card's time does not show it: 2.2 ms on the Radeon 8060S with fifty pictures, with one, and
with none. What they take is memory. A picture of 576 × 384 pixels takes 4.3 MB of the card,
1.7 for its texture and 2.7 in the maps that all voxel volumes share, where each side is
rounded up to a power of two: one 512 wide takes half of that there. Giving a thing another
picture takes 0.2 to 0.4 ms. A look lasts as long as something has it.

Relief is made once for a kind and is shown on those near the viewer, as in a
[scene](smooth-voxel-surfaces.md#relief-of-half-cubes).
