# Voxel bodies

Ordinary packaged C# product. The corridor of `rust/crates/voxel-bodies-fixture`
to walk through and shoot to pieces: a hall of 12.5 cm cells with pillars, a door,
a barricade and a panel that slides, all [voxel bodies](../../docs/voxel-bodies.md)
in one Dynamics world with an ordinary crate, a drone and the walker. Every way
the Engine has to draw voxel bodies is behind the same gameplay calls and can be
changed while pieces fall.

What a hit takes away flies off as the cubes it was, with
[one option](../../docs/voxel-bodies.md#what-goes-flies-off) on the edit.
What falls, breaks and scrapes is heard by the material of its cells
(`Sounds.cs`, [impact sounds](../../docs/impact-sounds.md)); the shots themselves
are silent.

Start it from the checkout, in a window ([demos](../../docs/demos.md)):

```sh
rusty demo corridor
```

| Key | Does |
| --- | --- |
| WASD, Shift, Space, mouse | walk, run, jump, look |
| left button, held | rounds: 0.3 m holes, stopped by the hull and the floor |
| right button | nine pellets, which reinforcing bar stops |
| E | a blast: everything but hull and floor within 0.8 m |
| F | send the drone, an ordinary mesh, through the doorway, or back |
| V | the next way of drawing: volumes, meshes, automatic, then each mix of the first two, one for what stands and one for debris |
| 1 to 4, 5, Q | fixed views, the walk through the hall, back to the walker's eyes |
| H | the hero sequence: the same shots and charges at the same steps every time |
| R | put the hall back |

Live debug commands:

- `bodies.hero`, `bodies.reset`, `bodies.drone`: as the keys.
- `bodies.camera <view>`: `wide`, `crater`, `fallen-door`, `wall`, `walk` or `walker`.
- `bodies.place <x> <y> <z> <targetX> <targetY> <targetZ>`: put the walker's eye
  somewhere, looking at a point.
- `bodies.fire <round|spread|blast>`: fire from the walker's eyes.
- `bodies.crumble <body> <edge>`: cut a body into blocks of so many cells an edge, for many
  pieces at once.
- `bodies.debris <most> <share> <smallest body>`: how many cubes fly off of a body that is
  hit, 0 for none, how many for each voxel that went, and from how many voxels a loose piece
  falls as a body instead.
- `bodies.drawing <name|next>`: another way of drawing.
- `bodies.inspect`: every body with its cells, place and motion, the ways of
  drawing, and how many bodies are drawn each way just now.
- `bodies.report`: median, 95th percentile and worst milliseconds since the last
  reset of the hits (with their calls), the Engine's edits, the solver's step and
  the drawing work.

`content/` is written from the Rust fixture. Export it again after a change there:

```sh
cargo run --release -p voxel-bodies-fixture --example export_corridor -- fixtures/csharp-voxel-bodies/content
```
