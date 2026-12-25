# C# flood

Waterworks to flood with [water that stacks, falls and goes through
holes](../../docs/place-water.md). An open tank stands over a pump hall. Beside
that is a lower hall behind a sluice gate, and under its floor a tunnel, always
flooded, that comes up in a cave. The front is cut open, behind glass that is
not drawn. In the lower hall a torn cable hangs over an iron rail in the floor,
which leads into the flooded pit but for a loose grate.

```sh
rusty demo flood
```

| Key | Does |
| --- | --- |
| WASD, Shift, mouse | walk or run, or swim where one looks |
| Space, C | jump; up and down in water |
| left button | shoot a hole into concrete, or knock a crate |
| E | the sluice gate |
| F | a burst main under the pump hall's ceiling |
| O | the outlet in the cave's far wall, to lower ground |
| T | the cable in the lower hall, live or dead |
| G | the grate in the iron there, laid or lifted |
| M | mend every hole |
| K, L | keep the works as they are; take them down and build what was kept again |
| 1 to 5, Q | from outside, in the pump hall, the lower hall, the cave, before the cable; back to the person, whose way one sees through their eyes in the show |
| H | the show: the tank shot open, the wall, someone through the tunnel, the gate, the outlet |
| J | the show of the cable: iron, the grate laid and lifted, and the hall flooding about someone |
| R | start over |

The tank's floor, the wall between the halls and the ceilings are concrete, which
breaks. To see the cave, go down the steps at the lower hall's end, dive and come
up on the other side.

The water is the Engine's (`engine.PlaceWater` over an `engine.VoxelPlace`, in
`Works.cs`), and so are the crates' floating (`engine.Dynamics.SetWater`, in
`Crates.cs`) and the steps of whoever walks and swims (`engine.Spatial`, in
`Person.cs`). What the cable reaches is the Engine's answer too
(`engine.VoxelPlace.TraceShock`, in `Wire.cs`): laying the grate brings it to the
pit, the tunnel and the cave, and once water stands on the hall's floor to
whoever stands there. The arcs and what they do to one are the product's. What a
shot breaks, how the gate moves, when one swims and the dimness under water are the
product's too. So is the sound (`Sounds.cs`): the strongest falls are heard where
they strike, through the works' walls (`engine.Audio.SetAcousticSpace`), and with
the eyes under water all of it is dull (`engine.Audio.SetBusLowPass`). The spray is a `WaterPresentation`'s.

The readout gives each room's water, how deep the eye is under and what the
water costs. The walls' pictures are copied from the
[corridor](../csharp-voxel-bodies/README.md) and the water's from the
[river](../csharp-water-field/README.md) as the demo is built. The sound of the
falls, `content/falls.wav`, is computed: many small bubbles ringing at once.

Live-debug commands: `flood.play`, `flood.play-wire`, `flood.reset`,
`flood.view <wide|hall|low|cave|wire|person>`,
`flood.place <x> <y> <z> <targetX> <targetY> <targetZ>`,
`flood.go` with the same, on foot or swimming, to stay there, also under water,
`flood.break <x> <y> <z>`, `flood.gate <bool>`, `flood.outlet <bool>`,
`flood.main <bool>`, `flood.wire <bool>`, `flood.grate <bool>`, `flood.save`,
`flood.load` and the read-only `flood.inspect`, which gives each room's water,
what falls and where it strikes, the crates, what the cable reaches, the account
and what it costs.
