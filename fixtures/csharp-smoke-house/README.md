# C# smoke house

Two rooms and a bend to fill with [smoke and heat](../../docs/smoke.md). A fire
burns in the room; a wooden door, a shutter high in the outer wall and whatever is
shot through the partition let its smoke out, and the open end of the bend is
outside. The roof and the walls towards the viewer are glass that is not drawn, so
one sees where the smoke goes.

```sh
rusty demo smoke
```

| Key | Does |
| --- | --- |
| WASD, Shift, mouse | fly, faster, look; the smoke parts around the eye |
| left button | shoot a hole through the partition |
| F | the fire |
| E | the door |
| V | the shutter |
| G | a smoke grenade ahead |
| M | mend every hole |
| 1 to 4 | from outside, in the room, in the passage, from the end |
| H | the show: the fire, the door, three shots, then airing |
| R | start over |

The partition is sheet metal along one half and insulated board along the other.
Paint on its far side turns from blue to red with the wall's own warmth, so the
half that lets heat through shows.

What the smoke does is the Engine's (`engine.Smoke` over an `engine.VoxelPlace`,
in `House.cs`). The house, the door's swing, what a shot cuts and what the paint
means are the product's.

The readout says how thick the smoke is where one stands, how warm and how
draughty, and how much of the far lamp's light would reach the eye.

Live-debug commands: `smokehouse.play`, `smokehouse.reset`,
`smokehouse.view <wide|room|passage|exit>`, `smokehouse.fire <bool>`,
`smokehouse.door <bool>`, `smokehouse.vent <bool>`, `smokehouse.shoot <y> <z>`,
`smokehouse.grenade` and the read-only `smokehouse.inspect`, which gives each
room's smoke and warmth, both halves of the wall, the account and what it costs.
