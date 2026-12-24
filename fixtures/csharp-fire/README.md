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

`House.cs` and `Field.cs` show what is a product's to do: take the changes and edit
the voxels, find what hangs on nothing and let it fall
([`VoxelBodies.Detach`](../../docs/voxel-bodies.md#out-of-a-scene-and-back)), give
ground when it is asked for, take away burnt grass and strip burnt trees. The
trees' leaves and trunks are voxels the fire can burn and nothing draws. `Flames.cs`
makes flames, sparks and firelight of everything that burns: indoors by bursts that go
round ceilings, and in the open by one emitter each over a list of all the places on
fire.

The house's walls towards the viewer are glass that is in the place and not drawn.
Its smoke hides an eighth of what real smoke does.

Live-debug commands: `fire.play <house|field>`, `fire.reset <house|field>`,
`fire.view <name>`, `fire.look <x y z> <x y z>`, `fire.torch <x> <y> <z> <watts>`,
`fire.splash <x> <y> <z>`, `fire.pour <x> <y> <z>` and the read-only `fire.inspect`,
which also gives what the fire costs.

`generate-textures.py` makes the pictures. The trees come from the
[forest](../csharp-forest/README.md) and the brook's pictures from the
[river](../csharp-water-field/README.md).
