# C# voxel landscape

A country of one-metre voxels to ride through for as long as you like: hills
and fir woods, a gorge with leaning walls, a hill with a tunnel through it. It
streams in ahead and is let go behind, and the world's origin moves along every
kilometre. A function of place makes it, the same every time.

It stands in for Rusty Wandering, whose streaming and origin moves only that
game could show. The shape of the work is Wandering's (the code names the
source of each piece); its land, its blocks and its textures are not here.

```bash
rusty demo landscape
```

| Key | Does |
| --- | --- |
| P | ride along the track, or stop |
| W, A, S, D, shift, mouse | walk, run, look |
| 1, 2, 3 | the start, the gorge, the hill with the tunnel |
| L | bounced light round you, or none |

What costs what:

- **The stream** is the Engine's `VoxelStreamer`. It asks the product for each
  chunk on a worker (`LandSampler` in `Land.cs`), nearest first, and each
  update puts up to 24 of 1,000 to 1,300 in the session; the Engine's workers mesh
  them.
- **The origin** (`Product.MoveOrigin`) moves in the update that finds the rider
  1,024 m from it. Every chunk's collider and mesh moves with it, and the
  product says all its trees again.
- **The ground** is one material that blends grass, dirt, rock and scree, each
  drawn from three sides, coarser beyond 48 m.
- **Bounced light** is a volume of 64 by 32 by 64 metres that follows by steps
  of 16, so a ride bakes it again and again. In the tunnel it is what makes the
  dark dark.

Live-debug commands:

- `land.inspect` is read-only: the place, the origin, what is resident, what
  was made, and how long the last origin move and the slowest update of the
  stream took since `land.go`.
- `land.go <x>` stands on the track there, with everything round it at once.
- `land.ride <metres a second>` rides on from there; 0 stops the same way.
- `land.light true|false` turns the bounced light on and off.

`generate-textures.py` writes the textures and the sky.
