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
(`Rockfall.Joints`) in one edit. That leaves the cliff to be meshed once, however many
boulders fly. A cliff voxel is 0.2 m, weathered rock outside and
fresh rock within, both layers of one material that the boulders share.

Live-debug commands: `rockfall.play`, `rockfall.reset`, `rockfall.settle`,
`rockfall.fire`, `rockfall.blast`, `rockfall.view <wide|foot|hole>`,
`rockfall.place <x> <y> <z> <targetX> <targetY> <targetZ>`,
`rockfall.break <x> <y> <z> <radius> <size>` and the read-only `rockfall.inspect`,
which says what each kind of work took.

`generate-textures.py` writes the textures; the sky is the landscape's.
