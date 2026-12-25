# C# impact sounds

A yard to knock things over in, heard through
[`engine.Impacts`](../../docs/impact-sounds.md): the yard itself has no clip. The
ground is a strip each of wood, stone, brick, metal, glass, bone, earth and crystal,
with things of each material on it, a wall of 360 loose bricks, and a stone house with
a doorway, which echoes.

```sh
rusty demo impacts
```

| Key | Does |
| --- | --- |
| WASD, Shift, Space, mouse | walk, run, jump, look |
| wheel | choose a crate, barrel, pebble, boulder, brick, drum, pipe, bottle, bone, clod or crystal |
| left button | throw it |
| right button | push what is near |
| F | hit what is near with a hammer |
| B | throw a row of iron balls at the foot of the brick wall |
| R | the wall whole again |
| Escape | the [options menu](../../docs/player-options.md): every key above, sound, picture, and what `Player.cs` declares |
| F3 | the [tunables panel](../../docs/playtest-inspection.md#tunables-panel): how each material sounds |

What meets something fast enough breaks, a bottle sooner than a boulder, and so does
what the hammer hits; iron does not. A control on the panel is heard as you move it,
and Save writes `content/tuning/sounds.json`.

`Sounds.cs` says what the materials sound like: seven are the Engine's, tuned by that
file, and the crystal is four clips of the product's own (`content/crystal`, made for
this fixture). Crates, barrels, drums and bottles are hollow, and what they break
into is not. `Product.cs` says that its world is heard and reads what touched for
what breaks. `Yard.cs` lays the ground, whose voxels say what they are, and `Things.cs`
gives each body its material; a thing that breaks is a `Strike` and its pieces are
bodies. The walker's capsule is silent; `Walker.Footfall` says when a boot
comes down, which is a `Strike`. The line on the screen is what `Impacts.Read` says
of the loudest contact.

Live-debug commands: `impacts.reset`, `impacts.ram`, `impacts.drop <thing> <strip>
<height>`, `impacts.throw <thing> <speed>`, `impacts.hammer`, `impacts.walk <seconds>`, `impacts.place <x> <y> <z> <targetX> <targetY> <targetZ>`, `impacts.hear
<true|false>`, the panel's `tunables.*` (`tunables.set wood.ring 2`) and the read-only `impacts.inspect`, with the most contacts and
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
