# C# fire

Two places to set on fire with [`engine.Fire`](../../docs/fire.md). In the house, a
room full of books burns under a timber floor: smoke fills both rooms, the floor
chars and burns through, and what it no longer holds comes down. In the field, an
evening wind drives a front through dry grass and into the trees, and a cart track
and a brook with green banks stop it, until someone pours oil across the track.

```sh
rusty demo fire
```

| Key | Does |
| --- | --- |
| WASD, Shift, mouse | fly, faster, look |
| left button | hold a torch to what is ahead |
| G | throw water |
| O | pour oil |
| F | the house or the field |
| 1 to 4 | fixed views |
| H | the show |
| R | start over |

`House.cs` and `Field.cs` show what is a product's to do. In the house the SDK's
[`VoxelUpkeep`](../../docs/voxel-bodies.md#kept-up-with-fire-blasts-and-edits) takes
away what burnt and lets fall what comes loose, by the house's own rule of how far wood
carries, charred or sound. The field gives ground when it is asked for, takes away burnt
grass and strips burnt trees. The trees' leaves and trunks are voxels the fire can burn
and nothing draws. The table is a [voxel body](../../docs/voxel-bodies.md) that burns
and falls over when a leg is through. The flames, sparks and firelight are the SDK's
`FirePresentation`.

The house's walls towards the viewer are glass that is in the place and not drawn.
Its smoke hides an eighth of what real smoke does.

Live-debug commands: `fire.play <house|field>`, `fire.reset <house|field>`,
`fire.view <name>`, `fire.look <x y z> <x y z>`, `fire.torch <x> <y> <z> <watts>`,
`fire.splash <x> <y> <z>`, `fire.pour <x> <y> <z>` and the read-only `fire.inspect`,
which also gives what the fire costs.

`generate-textures.py` makes the pictures. The trees come from the
[forest](../csharp-forest/README.md) and the brook's pictures from the
[river](../csharp-water-field/README.md).
