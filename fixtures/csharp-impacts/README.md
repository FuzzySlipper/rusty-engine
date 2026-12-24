# C# impact sounds

A yard to knock things over in, heard through
[`engine.Impacts`](../../docs/impact-sounds.md): the yard itself has no clip. The
ground is a strip each of wood, stone, brick, metal, glass, bone and earth, with
things of each material on it, a wall of 360 loose bricks, and a stone house with a
doorway to hear it all from.

```sh
rusty demo impacts
```

| Key | Does |
| --- | --- |
| WASD, Shift, Space, mouse | walk, run, jump, look |
| 1 to 0 | choose a crate, barrel, pebble, boulder, brick, drum, pipe, bottle, bone or clod |
| left button | throw it |
| right button | push what is near |
| E | throw a row of iron balls at the foot of the brick wall |
| M | hear nothing, or everything again |
| R | the wall whole again |

`Product.cs` says what the seven materials sound like and that its world is heard.
`Yard.cs` lays the ground, whose voxels say what they are, and `Things.cs` gives each
body its material. The walker's capsule is silent; `Walker.Footfall` says when a boot
comes down, which is a `Strike`. The line on the screen is what `Impacts.Read` says
of the loudest contact.

Live-debug commands: `impacts.reset`, `impacts.ram`, `impacts.drop <thing> <strip>
<height>`, `impacts.place <x> <y> <z> <targetX> <targetY> <targetZ>`, `impacts.hear
<true|false>`, `impacts.tune <material> <pitch> <ring> <brightness> <volume>
<recorded>` (1 is as made) and the read-only `impacts.inspect`, with the most contacts and
touches one step had and what the step took.

What it costs to hear 360 bricks come down, in release builds on one core of an EPYC
server and beside an update that does not listen, of which the solver takes 1.2 ms:

| | Usual step | Worst step |
| --- | --- | --- |
| Update: finding the touches, making places of them (701 touches at the worst) | 0.11 ms | 0.35 ms |
| Mixer, for each 16.7 ms of brick (601 touches at the worst) | 0.04 ms | 0.35 ms |
| Mixer, for each 16.7 ms of metal, the dearest | 0.05 ms | 0.64 ms |

The sounds made once take 2.0 MB and 30 ms for brick, 12.3 MB and 160 ms, the most, for
metal.
