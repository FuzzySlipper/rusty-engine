# C# rockfall

A cliff with a smooth, dual-contoured surface to blow boulders out of. Each comes
off with [the surface it has](../../docs/voxel-bodies.md#pieces-of-a-smooth-scene)
and a face of fresh break that fits the hole. They fall, crack when they are shot,
lie where they are drawn, and become part of the ground again.

```sh
rusty demo rockfall
```

| Key | Does |
| --- | --- |
| WASD, Shift, mouse | fly, faster, look |
| left button | shoot: crack a boulder through, or bite the cliff |
| right button | blast boulders out of the cliff |
| T | make every boulder at rest part of the ground |
| H | the show: two blasts and a slab, cracked as they fall, then settled |
| R | put the cliff back |

Which voxels come loose, and where they break apart, is the product's. A blast hands
the Engine one address list, and cuts what comes off along three sets of planes
(`Rockfall.Joints`) in one edit. That leaves the cliff to be meshed once, however
many boulders fly. A cliff voxel is 0.2 m, weathered rock outside and fresh rock
within, both layers of one material that the boulders share.

What a piece costs in the call that takes it out, in milliseconds on a Ryzen AI Max+
395. The hole costs the same whatever becomes of the voxels.

| Voxels | The hole | The piece: cells, collision, meshes | A hit on it, but for its meshes | Settling at a slant |
| --- | --- | --- | --- | --- |
| 500 | 2.3 | 2.2 | 0.9 | 3.0 |
| 5,000 | 9.3 | 8.5 | 0.8 | 6.4 |
| 50,000 | 17 | 34 | 0.9 | 29 |

Its first solver step takes 4 to 5 ms, 10 for 20,000 voxels. The steps until it is
out of its hole take 2 to 4, or 3 to 8. Here a blast that throws 9 to 24 boulders is
19 to 29 ms in one call, and one of 91 boulders 76. With 41 of them about, a step is
0.7 ms, and 2 in the slowest twentieth.

Drawing 91 boulders adds 0.2 ms to a frame at 1920 x 1080 on that machine's Radeon
and on an RTX 3080, and up to 0.6 while their shadows are drawn again as they move.

A heap comes to rest slowly: 100 boulders in about 10 seconds, 300 crammed into one
hollow in 30 or more. Until then the solver steps all of them.

Live-debug commands: `rockfall.play`, `rockfall.reset`, `rockfall.settle`,
`rockfall.fire`, `rockfall.blast`, `rockfall.view <wide|foot|hole>`,
`rockfall.place <x> <y> <z> <targetX> <targetY> <targetZ>`,
`rockfall.break <x> <y> <z> <radius> <size>` and the read-only `rockfall.inspect`,
which says what each kind of work took.

`generate-textures.py` writes the textures; the sky is the landscape's.
