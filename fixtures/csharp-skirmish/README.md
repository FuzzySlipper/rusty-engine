# C# skirmish

Two lines of a hundred and twenty files, a battery of six guns and a camp behind
them: [powder smoke](../../docs/powder-smoke.md) as it hangs over a field, and
each of the common [particle effects](../../docs/csharp-lifecycle.md#particle-bursts)
with what causes it.

```sh
rusty demo skirmish
```

| Key | Does |
| --- | --- |
| WASD, Shift, mouse | walk, run, look; the smoke parts round who goes through it |
| left button | fire a musket |
| F | the red line fires, one rank and then the other |
| G | the guns fire, one after another |
| B, C | both lines and the guns go on firing; they cease |
| R | somebody runs along the front of the line, through its smoke |
| X | no more smoke |
| up, down | more and less wind |
| 1 to 9 | behind the line, in the ranks, from its end, the battery, from a kilometre off, the smithy, the shot wall, the oak, the rider |

The readout says how much of the other line shows through the smoke, from the eye
and from the middle of the red line. A game would aim by that.

In the camp: a forge with embers, motes of dust in the light and sparks off the
anvil that skitter over the ground; a wall that is shot at, with dust and chips of
mortar; a trough that stones splash into; an oak that drops its leaves on the wind;
and somebody on a horse with the dust behind it.

The smoke is the Engine's (`engine.PowderSmoke`, in `Powder.cs`), and the effects
are its `ParticleEffects`. When a man or a gun fires, what the flash lights and
where everybody stands are the product's.

Live-debug commands: `skirmish.view NAME`, where the names are `behind`, `ranks`,
`flank`, `front`, `within`, `battery`, `gun`, `far`, `above`, `run`, `smithy`,
`wall`, `trough`, `oak` and `rider`; `skirmish.place X Y Z X Y Z`;
`skirmish.volley`; `skirmish.guns`; `skirmish.battle BOOL`;
`skirmish.runner BOOL`; `skirmish.shoot`; `skirmish.wind SPEED TOWARD`;
`skirmish.sun HEIGHT AZIMUTH`; `skirmish.look BILLOWS DRAWN`; `skirmish.clear`;
`skirmish.keep` and `skirmish.put`, which take the smoke as a save would and put it
back; `skirmish.storm PUFFS METRES`, dust that fills the view, for what that costs;
and the read-only `skirmish.inspect`.
