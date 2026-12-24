# Powder smoke

`engine.PowderSmoke` is the smoke of black powder in the open air. A shot's jets
out, slows, billows and hangs; it drifts, leans and spreads in the scene's wind,
grows into the smoke of the other shots and settles over minutes. A line that
goes on firing is soon behind a bank of its own. The Engine draws it lit by the
sun, the sky and the flashes in it, and says how much is seen through it.

```csharp
engine.PowderSmoke.Fire(muzzle, direction, grams: 9, height: 1.4f);
float seen = engine.PowderSmoke.ReadAlong(eyes, target); // 1: all of it
```

What a shot does to who stands before it, when anybody fires and who gives up
for want of a target are the product's.

`grams` is the powder: 0.5 in a priming pan, 5 in a pistol, 9 in a musket, 1,900
in a twelve-pounder. `height` is the muzzle's over the ground, on which the
smoke lies. A `direction` of zero is a charge that goes off in the open. A
volley is one call: `Fire(new PowderShotsRequest(shots))`.

A flintlock is two shots, the pan's upward and the barrel's a few hundredths of
a second later. The fire is not smoke: emit
[`ParticleEffects.MuzzleFlash` and `MuzzleSparks`](csharp-lifecycle.md#particle-bursts)
at the muzzle and light a lamp there for a tenth of a second, whose light the
smoke takes.

Smoke in rooms is [`engine.Smoke`](smoke.md)'s, which knows walls and doors. This
one goes through whatever stands in the open: `Smoke.Puff` the powder of a shot
fired indoors.

## What it hides

`ReadAlong` gives the share of light that gets from one point to another. It is
the simulation's, the same on a server, under a software adapter and whatever is
drawn, and the picture is made of the same smoke: over a stretch of it the two
agree within a few hundredths, though a billow may hide or show one spot. A man
is made out down to about 0.05. Nothing solid is looked at. Ask for many lines
at once with `PowderSmokeLinesRequest`.

One musket hides 20 square metres' worth, so a man in front of it is gone for a
few seconds; a volley of 130 hides a line ninety metres off for three quarters
of a minute in a light wind. Wind takes it away at its own speed, near the ground at less.

`SetPolicy` says how much a gram hides (2.2 square metres), in how many seconds
half of it settles (420) and how many clouds are kept (384). Past those, clouds
that have grown into one another are made one, which keeps all their smoke. In
still air it hangs for many minutes, as it did.

## How it looks

`SetLook` gives its colour, how much light it passes on forward, how broken by
billows it is, and leaves it out of the picture with `Hidden`. Zeros are black
powder's own white. It takes the light of every lamp, the sun through its
shadows, the sky and the [indirect light](lighting.md#indirect-light-the-probe-volume),
shades itself, and shades the ground.

What draws it takes about half a second to make, on a worker, from the first call
on. Call `SetLook` or `SetPolicy` while a level loads, with the defaults if need
be, or the first shot has no smoke until it is made.

[Fog stirrers](weather.md#fog-regions-and-stirrers) go through it: somebody who
runs has a wake that closes behind them. It changes the picture and not what is
hidden.

It draws after the world, its water and its blended surfaces, and before soft
billboards and rain. [Volumetric fog](weather.md#volumetric-fog) stands before it as far
as the smoke is off. So flames and sparks in it show as far as it lets them;
a blended surface or a hard billboard in front of smoke is covered as if it stood
behind. It gives motion vectors and a part of the reactive mask, so the temporal
stages follow it.

## Keeping it

It is committed state: a snapshot, a capture and an observer's view show the same
smoke. `Read` gives its clouds, for a save, and `Restore` puts them back as they
were. A product that moves the world's origin calls `Shift` with the same offset, and
[`Presentation.ShiftParticles`](csharp-lifecycle.md#particle-bursts) for particles.
`Clear()` takes it all away.

## What it costs

The picture costs by the pixels smoke covers and hardly by the shots in it: past
the clouds it keeps, a battle costs little more than a volley. The
`powder-smoke` pass at 1920 by 1080 in the
[skirmish demo](../fixtures/csharp-skirmish/README.md)'s field, in milliseconds:

| | Radeon 8060S | RTX 3080 |
| --- | --- | --- |
| no smoke | 0 | 0 |
| a volley of 240 muskets near the camera | 1.4 | 1.8 |
| the camera inside it | 1.7 | 2.1 |
| a battle of five minutes, from behind, above or its guns | 1.7 to 2.3 | 2.1 to 2.3 |
| the camera inside its smoke | 1.7 | 2.8 |
| the same, a kilometre off | 1.1 | 1.1 |

The RTX 3080 was two fifths busy and mostly below its full clock, so it does
better than this under load. The camera inside a bank is the dearest there is.

It holds 33 MB of the card's memory, 2 until the first shot. The call that steps
the battle's clouds takes about half a millisecond more than one without smoke.

`gpu.powderSmoke` in the renderer's readout has the clouds drawn, the bytes and
why it was refused: on a software adapter none is drawn, and `ReadAlong` answers
as it does elsewhere. There is no quality setting.
