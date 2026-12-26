# Small cubes on textured surfaces

Ordinary packaged C# product. Three places whose details are real cubes, 6.25 cm wide,
on surfaces that keep their pictures: a foundry hall, a cave of pillars that opens on a
valley, and a cottage in the woods. Everything is worked out in code when a scene is
opened, everything can be walked in and shot at, and what no longer reaches the ground
falls as a [voxel body](../../docs/voxel-bodies.md).

Start it from the checkout, in a window ([demos](../../docs/demos.md)):

```sh
rusty demo cubes
```

| Key | Does |
| --- | --- |
| 1, 2, 3 | the hall, the cave, the cottage |
| T | the hall with its detail plain (flat walls), light or rich |
| C | the hall's plates, girders and floors cut in half cubes near the viewer, or in whole ones |
| V | the scene's next view, then the walker's eyes again |
| WASD, Shift, Space, mouse | walk, run, jump, look |
| left button, right button | a round, a blast |
| F | fly, or walk again |
| G | be walked round the scene, shooting on the way: the same every time |
| R | build the scene again |

"Video options" (Escape lets go of the mouse) opens the Engine's
[video options](../../docs/renderer-settings.md#video-options): "Distant cubes" says how small
a cube may get on the screen before a wider one stands in for it, and "Surface relief" is
what C switches.

Live debug commands:

- `cubes.scene <hall|cave|cottage>`, `cubes.relief <plain|light|rich>`, `cubes.view <name>`,
  `cubes.round`, `cubes.fly <true|false>`, `cubes.fire <round|blast>`: as the keys.
  `cubes.view` with any other word lists the scene's views.
- `cubes.cuts <true|false>`: as C.
- `cubes.place <x> <y> <z> <yaw> <pitch>`: put the walker's eye somewhere.
- `cubes.debris <most> <share> <smallest body>`: how many cubes fly off of a hit, 0 for none,
  how many for each that went (0.5 for every other one, 4 for four small ones each), and from
  how many cubes a loose piece falls as a body instead.
- `cubes.hidden <true|false>`: draw what other cubes hide too, to see what leaving it out saves.
- `cubes.planted <true|false>`: the cottage with its woods planted from 24 kinds of tree, as
  it opens, or with every tree made of the ground's cubes, to compare.
- `cubes.wind <bend> <flutter> <bow> <strength> <gust>`: plant the woods anew so that they sway.
- `cubes.report`: what building and loading the scene took, what the last hit did and cost,
  and where the walker's eye is.
- `cubes.faces`: the open sides of cubes in each part of the scene.

## How it is made

- `Cubes.cs` is a field of cubes with a material each; `Side.cs` is one side of a wall to
  work on in its own coordinates, so a panel or a rivet is written once for all four.
- `Masonry.cs`, `Hall.cs`, `House.cs`, `Cave.cs`, `Growth.cs` and `Land.cs` build with them.
  `Palette.cs` names what cubes are made of and `content/shaders/cubes.wgsl` shades it: a
  picture runs on over many cubes, and each cube keeps a tint of its own.
- `Cuts.cs` is the [relief](../../docs/smooth-voxel-surfaces.md#relief-of-half-cubes) of the hall's
  materials, drawn as text: rivets, seams and grooves of 3 cm on cubes of 6.25 cm.
- `CubeWorld.cs` shows a field as chunks, takes cubes away, and has the SDK's
  [`VoxelUpkeep`](../../docs/voxel-bodies.md#kept-up-with-fire-blasts-and-edits) let fall what hung on them and
  what went [fly off](../../docs/voxel-bodies.md#what-goes-flies-off) as the cubes it was.
- What is far is made of larger cubes: the woods' ground lies in four rings of 1/8, 1/4, 1/2
  and 1 m, the valley in two.
- `Grove.cs` plants the woods from 24 kinds of tree, each a
  [mesh of its cubes](../../docs/vegetation-fields.md#trees-of-cubes) that stands about a hundred
  times. One that is shot at becomes a body of the same cubes, and the ground under it, which is
  only drawn out there, gets a body nobody sees for the tree to fall on. Of what lies beyond
  the middle, only trees can be shot at.
- `Round.cs` walks the legs each scene lists in `Stage.cs`.

What it costs to draw stands in the [voxel budgets](../../docs/voxel-budgets.md#small-cubes).

`content/textures` and `content/skies` are written by a script. Run it again after a change:

```sh
python3 generate-textures.py
```
