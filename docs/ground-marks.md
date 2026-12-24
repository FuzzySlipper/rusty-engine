# Ground that takes marks

`engine.GroundMarks` keeps what was pressed into soft ground: snow, mud, sand and
ash that feet, hooves, wheels and falling bodies go into. The ground holds the
mark, and fills again as snow falls or sand blows. The product says which surfaces
are soft, what presses and how far it sinks; the Engine keeps the marks, draws them
and answers how deep they are.

```csharp
GroundMarks marks = engine.GroundMarks.Create(new(origin));
engine.GroundMarks.SetGrounds(marks, SoftGrounds.Snow(Snow, depth: .3f), SoftGrounds.Mud(Mud));
engine.GroundMarks.SetSurfaces(marks, new(land, SnowLayer, Snow), new(land, MudLayer, Mud));
engine.GroundMarks.SetStamp(marks, BootId, GroundSole.Boot());
engine.GroundMarks.Show(marks);

// As a foot comes down:
engine.GroundMarks.Press(marks, GroundPresses.Foot(Snow, BootId, foot, forward, new(.11f, .3f), sink: .2f));
// As it snows:
engine.GroundMarks.Fill(marks, Snow, fallenMetres);
```

## Soft ground

A **soft ground** is a layer that lies over the product's ground: how deep, what
share of it nothing presses through (`Firm`), how much of what is pressed out heaps
up beside the mark (`Rim`), how steep the mark's sides stand (`Slope`), how pressed
ground looks, and at what height water stands in it (`Water`, for a wet lane's
ruts). `SoftGrounds` has snow, mud, sand and ash to start from. There are up to
seven.

`SetSurfaces` says what is drawn of them: a material, or one layer of a
[terrain layer material](smooth-voxel-surfaces.md#blending-terrain-layers), which is as deep as it weighs. Where
snow runs out into mud, its depth does too. Ground that blends, or fades, keeps its
marks, but they are then shaded into its own triangles and have no depth of their own.

The snow that the weather lays ([snow cover](weather.md#snow-cover)) can be a soft
ground as well: `SetSurfaces(marks, snow: Snow, ...)`. It then lies on heightfields,
as deep as they are covered, and marks go into it there and on voxels. A heightfield
under a roof is raised too, though no snow is drawn on it.

## Presses

A press is a shape (a sole, a box, an ellipsoid, a cylinder, a capsule) at a place
on the ground, and how far its lowest part goes below the soft ground's surface.
How far something sinks is the product's: a boot 20 cm into fresh snow and 3 cm
into a packed track, which `Sample` tells it.

- `GroundPresses` has a foot, a hoof, a wheel and a body.
- A wheel or a sliding body presses all the way from where it was (`Swept`, `From`).
- Pressing where the ground is already as low does nothing, so something at rest
  may press every update.
- The answer has how much ground was pressed out: what there is to kick up as
  [particles](csharp-lifecycle.md#particle-bursts).

The [demo](demos.md) `soft-ground`
([csharp-soft-ground](../fixtures/csharp-soft-ground/README.md)) has a man, a horse
and a cart that press the ground, and crates that fall into it.

The Engine presses nothing by itself: a [Dynamics](csharp-capabilities.md) body
that lands presses when the product says so.

## Reading marks

`Sample` gives the depth, the rim and the soft ground at points: how low a foot
stands, how slow a wagon goes, whether someone passed. `SampleArea` gives the same
for each cell of a rectangle, to follow a trail or draw a map of it.

## How long they last

A mark stays until it is filled, cleared, or the marks take more than `MostTiles`
(16 MiB of them unless said otherwise), when those pressed longest ago go. `Fill`
lays metres back into the marks of one soft ground; what is level again takes no
memory. Several `GroundMarks` can be kept, one for each region, say. One of them is
shown at a time, and the rest are still read and pressed.

They are not saved by themselves. `Capture` gives the bytes for the product's save,
and `Restore` puts them back into marks of the same cell size.

## How it looks

The ground about a mark is drawn finely enough to have its shape, out to 64 metres
from the camera, so its edge hides what stands in it. Past that, a mark is shaded:
its slope, its pressed colour, the shade it lies in and the water in it.

- On a [heightfield](heightfield-terrain.md) the soft ground is drawn as deep as it
  lies over the product's ground, and marks go down into it. The depth eases away
  between 64 and 128 metres from the camera.
- A [smooth voxel surface](smooth-voxel-surfaces.md) is drawn where it is, and
  marks go down from it: its voxels are as high as its snow. Feet that stand on its
  collision stand on top, so lower them by what `Sample` says to put them in their
  prints. Its soft ground thins out on faces from 60 degrees to 75.
- Voxels drawn as cubes, a voxel volume and a static mesh have their marks shaded at
  every distance.

Vegetation that sinks under snow (`SinksUnderSnow`) is trodden down in a mark,
in any soft ground. Its shadow stands as before.

These still have the ground without its soft layer:

- collision, navigation and picking: characters stand on the product's ground, and
  what is drawn of them goes into the snow;
- shadow maps, so nothing standing on the ground floats above its shadow. What
  stands in a mark in voxel ground, below its surface, is in the ground's shadow;
- rays: traced shadows, reflections, indirect light and the offline reference.

On these the soft ground is shaded and not raised: a page of a heightfield with
several materials, a heightfield tile that is turned, and one of more than 256
cells a side.

### Pixel steps

Ground whose textures are crisp pixels can have its marks in steps of the same size:

```csharp
engine.GroundMarks.SetSurfaces(marks, Snow, texelsPerMetre: 32, new(land, SnowLayer, Snow));
```

Every texel of the world is then a column that a mark presses down by whole texels,
with upright sides, lit a texel at a time. Give what the ground's textures have, and
what `CameraView.SetSnow` was given: one grid over the ground sets them all. A rim
is not drawn. Where a step is smaller than a pixel, marks are shaded as smooth ones.

## What it costs

Nothing while no marks are shown. Then, at 1920×1080 with 4x multisampling, the
ground filling most of the view and the tracks of a man, a horse and a cart in it,
a frame takes this much longer on the GPU:

- A heightfield's marks: 0.9 ms on an RTX 3080, 0.8–0.9 ms on a Radeon 8060S.
- The same in the [weather's snow](weather.md): 0.9–1.0 ms on either.

From behind the figures, and then from low down beside a rut, where marks fill the view:

| | RTX 5080 | Radeon 8060S |
|---|---|---|
| Smooth voxel ground | 0.4, 1.1 ms | 0.5, 1.4 ms |
| The same in pixel steps | 0.2, 0.3 ms | 0.3, 0.4 ms |
| A heightfield | 0.6, 1.2 ms | 0.8, 1.5 ms |
| The same in pixel steps | 0.5, 0.8 ms | 0.7, 1.1 ms |
| Marks that are only shaded, on voxels | 0.1, 0.2 ms | 0.2, 0.3 ms |

Most of it is the finer ground about marks near the camera. So a camp costs more than a
trail: 44 metres square of voxels trodden all over took 2.5 ms on the Radeon. Pixel
steps need no finer ground, and cost less. A view draws at most 8,192 pieces of ground
about marks, some 1,000 square metres of voxels trodden all over, nearest first. It
shades the marks past them.

On the CPU (a Ryzen 7 8845HS), a boot print 18 cm deep takes 0.07 ms and a cart
wheel's way in one update as much. After a `Fill`, eight tiles of 1.6 metres are
worked out an update, in 0.3 ms. A cell is 2.5 cm unless `CellSize` says otherwise;
half of it takes four times the memory and the work.

What draws soft ground is made when marks are first shown. Show them while a level
loads, before its ground: ground that is on screen already makes its shaders in the
same frame.
