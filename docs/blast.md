# Blasts

`engine.Blast` sets off charges in a [voxel place](voxel-places.md). The front
runs through the rooms, comes back from walls, turns corners and goes through
doors, weaker behind each. It breaks what is weaker than it is and goes on
through the hole. In a shut room the pressure stays until something lets it out.
The Engine throws bodies with it, drives smoke and dust ahead of it, blows small
fires out and shoves water. The product says what goes off, how hard, and what
its materials stand; what a blast does to anyone is the product's.

How it works together with the rest of what runs in a place, with a whole example, is in
[a world that reacts](reacting-worlds.md). A game that uses more than one of them
names each material once for all, in a `MatterTable`.

```csharp
Blast blast = engine.Blast.Create(new BlastCreateRequest(house, dynamicsWorld));
engine.Blast.SetMatters(blast,
    BlastMatters.Glass(GlassSlot), BlastMatters.Boards(BoardSlot), BlastMatters.Brick(BrickSlot));

engine.Blast.Detonate(blast, position, kilograms: 0.2f, smoke: 60);

// Each update: make the world what the blast says it is. This is a VoxelUpkeep.
VoxelUpkeepResult done = kept.Follow();
blasts.Break(done.Broken.Span);                          // a BlastPresentation: dust, and splinters
```

Make it as the place is made: it reads the place then, and a charge need not
wait. Until there is a charge, and once all has come to rest, it takes no time,
whatever else changes in the place. It runs on a worker of its own in the
simulation's admitted time, so it stops and slows with the game, and a call reads
what the worker last finished. The solver is `rust/crates/flow-blast`.

## What goes off

A **charge** is a point, joules, grams of smoke and joules of flame. A kilogram of TNT holds
4,200,000 joules (`BlastConvenience.TntJoules`), a hand grenade a fifth of that,
a keg of black powder ten times. Any number go off at once, in one place or
another, and their fronts add up. One a little inside a floor or a wall goes off in
the air beside it. One in solid or outside the place does nothing and is counted
(`Duds`). One under water goes off with all its strength at the surface over it, and in
a room that water fills to the ceiling it is a dud.

Its **flame** is for the [fires](fire.md) of the place, and there is none unless it is
given one. A tenth of a second on, once the front has let go of it, it burns for a second
in the gas that charge left hot, some 12 m³ for a kilogram of TNT: it goes through a door
with that gas and not behind a wall. Charges whose hot gas touches share it. `BlastConvenience.TntFlame` for each kilogram lights
straw, cloth and oil there. A beam takes longer to catch, as it does in earnest.

```csharp
engine.Blast.Detonate(blast, position, kilograms: 0.3f, smoke: 20, flame: 0.3f * BlastConvenience.TntFlame);
```

## What breaks

A **matter** is what a material slot stands: pascals on a wall one voxel thick, its
density, and the dust it gives. `BlastMatters` has glass, boards, brick and stone to
start from. A slot without one stands whatever comes. Weight counts as well as
strength: a heavy wall stands more for the moment that a front lasts. [The water of a
place](place-water.md#what-gives-way) breaks things by the same pressures.

`ReadBreaks` tells once of everything that gave way, with how fast and which way it
leaves:

- **voxels** of the session, each by its address (`AddEdits` takes them away);
- **solids** set into the place, such as doors and shutters, whole: `Id` is the
  product's own;
- pieces of **[voxel bodies](voxel-bodies.md)** that stand in the place, by the body.

The blast goes through what broke at once, without waiting for the product.
**The product makes its world so**, and a
[`VoxelUpkeep`](voxel-bodies.md#kept-up-with-fire-blasts-and-edits) does it for the
product: it takes the voxels, the door and the pieces of bodies away and lets fall what
hung on them. For a product that does otherwise there are `AddEdits` for the voxels and
`BreakBodies` for the bodies, which takes what a [fire](fire.md#bodies) did to them in the
same call. What it leaves standing stands again for the next charge, a solid once it is set
again.

## What is heard

Each charge that goes off bangs, with nothing to set and no clip. More of it is louder
up to a kilogram, which is as loud as anything is played, and from there only deeper,
longer and heard farther.

- **Late**: it is heard once it has had the time to get there, at 340 m/s.
- **Dull**: a crack and a boom near by, a rumble at 300 m. A kilogram is heard for
  1,200 m, other charges by the cube root of what they are.
- **Muffled**: name the [acoustic space](recorded-audio.md#world-acoustics), and walls,
  doors and the listener's room do to it what they do to any sound, with two changes. A
  bang is louder than it can be played, so solid takes 0.6 of the decibels it takes of
  other sounds. And it carries too far for the length of a way round to quiet it, so the
  corner does: 10 m out of its way it is half as loud and keeps what is below 1 kHz.
  In a cellar it is a thud.

Charges that go off at once within 4 m are one bang. While it sounds, it takes the mixer
0.6% of a core (den-k8).

It follows the clock of its bus, `Sfx` unless `Bus` names another, so slow motion
slows and deepens it. `Volume` sets how loud. To play a sound of the product's own
instead, make the blast without:

```csharp
engine.Blast.Create(new BlastCreateRequest(house, dynamicsWorld) with { Silent = true });
```

`Hear` tells how a charge is heard by others than the player, as playback would have it
at their ears: how loud, after how many seconds, and from where. It may be asked before
or without a charge.

```csharp
ReadOnlySpan<BlastHeard> heard = engine.Blast.Hear(blast, position, kilograms: 1, ears).Span;
if (heard[guard].Loudness > .25f) Alarm(guard, heard[guard].Seconds, heard[guard].ArrivesFrom);
```

## What it moves

- **Bodies** of the Dynamics world: rigid ones, voxel bodies and soft ones. Each is
  pushed where the front meets it, so it turns, and is spared behind a wall. A true
  blast moves a full crate less than films do: `Throws` makes it as many times as
  hard.
- **Smoke** ([`engine.Smoke`](smoke.md)): the charge's own and the dust of what
  broke, driven through doors and windows with the air.
- **Fires** ([`engine.Fire`](fire.md)) that burn in the place: a wind of 5 m/s blows
  out what has just caught, and lays the flames of what burns high. A charge's own
  flame comes after that.
- **Water** ([`engine.PlaceWater`](place-water.md)): a blast over it drives it to the
  far end. The front does not go into it: it comes back from the surface, and through
  a doorway or a cellar that is full of water none comes. A wall with water behind it
  breaks like any other. The water stands in its way as it did when the last charge
  went off in air at rest. Nothing is felt under water: ask
  [`TraceShock`](voxel-places.md#what-a-shock-reaches) how far a point there is through it.

A character is not a body of that world. `BlastExposure` keeps count for one:

```csharp
exposure.Step(engine.Blast, blast, chest);               // once a step
velocity += exposure.Push(volume: 0.07f, area: 0.6f) / mass;
if (exposure.TryTake(out BlastHit hit)) Hurt(hit);       // the front of each charge, once
```

`BlastHit` and `Sample`, for any point, give the highest pressure, all of it added
up (`Impulse`), the way the front ran and the fastest wind. As a scale: 1,000 Pa
rattles windows, 7,000 knocks people down, 35,000 bursts eardrums, and 100,000 for
some milliseconds kills. Go by the impulse too: a small charge's pressure is over
at once. In a shut room the pressure comes round everything, and what a pillar
spares one is the wind: 7 m/s behind it in the demo, 48 before the door. So go by
`Peak` for ears and lungs, and by `Gust`, from some 20 m/s, for who is thrown. The
wind through a doorway grows for longer than a front: `exposure.Here.Front.Gust`
keeps up with it.

A hit is told 0.03 s after its front, when its peak is over and most of its push.
Where that is late to the eye, tell it sooner:

```csharp
var exposure = new BlastExposure(tells: 0.01f);
if (exposure.TryTake(out BlastHit hit)) Hurt(hit.Peak, hit.Before);
```

After 0.01 s most fronts have their peak, and half their push or more. One from afar
can still grow, as an echo or the air behind it catches up. If it does by more than a
quarter it is told a second time, with the peak it was told with first in `Before`:
do then what `Peak` does beyond that. `Before` is 0 for a front that is new.

Give a charge an `Id`, and `BlastHit.Charge` and the fronts of a `BlastSample` say
whose they are, so barrels that set each other off can each do their own damage. Of
every charge that can reach a place one front is told, however soon it comes after
another's: echoes are none, and what is behind a wall that stands never comes. `Peak`
and `Impulse` are then over what the charge before it had left there; an echo of that
one can still add to them. Fronts that come within some 5 ms of each other are one,
of the charge with the most joules. So are those of charges side by side that are set
off in one update. A sample holds the last `Front` and the one `Before`;
`BlastExposure` hands on both, also if the blast's worker was behind.

## How it looks

A `BlastPresentation` draws it, and needs nothing from the game's content: the flash
and its light, the ball of fire, sparks and dust, the push that parts mist, smoke and
what drifts, and the bits and dust of all that breaks.

```csharp
var blasts = new BlastPresentation(engine, new BlastLook
{
    Splinters = slot => slot == Glass ? BlastSplinters.Glass : BlastSplinters.Masonry,
});
blasts.GoesOff(at, kilograms: 1);                     // beside Detonate
blasts.Break(kept.Follow().Broken.Span);              // what broke of voxels, from a VoxelUpkeep or ReadBreaks
blasts.Update(seconds);                               // once an update
```

`BlastSplinters` says what a material breaks into: the bits' colour, size and number,
how far they spread, and whether it is dusty. Bits fly in a burst for each lump of what
broke; the more breaks, the larger the lumps, so a house takes no more bursts than a
wall. `Break` also takes a place, a material and a number of voxels, for what a shot
breaks. Where the edits have [`Debris`](voxel-bodies.md#what-goes-flies-off) the voxels
themselves fly, and `MostSplinters = 0` leaves only the dust to this. `BlastLook` has the
flash's colour, brightness and reach and the amounts, and `Vary` has the last word on all
the particles. Three flashes shine at once. Charges that go off together in one place are
one, with all their kilograms.

A look of the game's own makes it from the same calls. What drifts as fog and particles
is stirred by [a stirrer](weather.md) with `Outward`, as wide as the charge's flash and
left there for a tenth of a second.

## How true it is

The air is solved as a gas in cells of half a metre, or of `CellSize`. It has been
held against known solutions, not against measured blasts. Beside a charge in the
open solved in shells of a centimetre, fronts arrive in time to a millisecond and push
as hard to a third. A shut room keeps the pressure that the charge's energy makes.
What a cell cannot show is a front thinner than itself: in the open the highest
pressure, `Peak`, comes out at 0.3 to 0.6 of the fine solution's. Finer cells show more
of it and cost some seven times as much for half the width. Nor does a front of less
than 300 Pa count as one: `Came` stays false and no hit is told. Wide cells weaken one
from afar, so it ends sooner in them: 0.4 kg came to 500 Pa 10 m off in cells of half
a metre, and to 200 in cells of a metre.

A blast is followed as far as it does harm. On open ground it ends some tens of
metres off; a tunnel leads it on.

Leave a metre or two of air in the place round a house, so that what comes out of
its windows has somewhere to go.

## What it costs

The worker's time with four threads, in voxels of 12.5 cm, on a Ryzen AI Max+ 395 and on
a Ryzen 7 3700X:

| | Cells | Most of them awake | All of it | The busiest 1/60 s | All of it, 3700X | The busiest, 3700X |
| --- | --- | --- | --- | --- | --- | --- |
| At rest | | 0 | 0 | 0 | 0 | 0 |
| 1 kg in a house of 2 rooms | 0.5 m | 2,200 | 0.15 s | 12 ms | 0.20 s | 16 ms |
| The same | 0.25 m | 14,700 | 0.7 s | 65 ms | 1.2 s | 105 ms |
| 0.2 kg there | 0.25 m | 12,800 | 0.3 s | 33 ms | 0.45 s | 48 ms |
| 1 kg there, with eight metres of ground about the house | 0.5 m | 6,400 | 0.2 s | 22 ms | 0.27 s | 33 ms |
| 6 kg there, which breaks 10,600 voxels | 0.5 m | 13,500 | 0.6 s | 119 ms | 0.8 s | 219 ms |
| 1 kg in a house of 12 rooms | 0.5 m | 3,100 | 0.3 s | 12 ms | 0.34 s | 16 ms |
| 10 kg there, which breaks 11,200 voxels | 1 m | 1,500 | 0.1 s | 20 ms | 0.1 s | 36 ms |
| 1 kg on open ground | 0.5 m | 13,400 | 0.1 s | 22 ms | 0.2 s | 38 ms |
| 0.2 kg on open ground | 0.25 m | 26,900 | 0.3 s | 78 ms | 0.5 s | 152 ms |

The worker shares a step with up to three more threads, together at most a quarter of
what the processor runs at once. They are busy while it runs and a millisecond longer,
and on Windows they go before what other programs do at normal priority: beside sixteen
that keep a Ryzen 7 3700X busy, a step of the air takes a quarter longer, and the front
of 0.4 kg is told 10 m away after 0.27 s, not 0.17 s.

A cell that has gone calm rests while others go on, so a blast is heaviest in its
first tenth of a second and light after. In that tenth it can take longer than the
game has for it: the worker falls behind and catches up. What waits is in
`PendingSeconds`. In a game's level of halls and doors, with 7,000 cells of half a
metre, a Ryzen 7 3700X takes 0.09 s for the first 0.033 s of air. By then the front of
0.4 kg is 10 m away and has been felt there for 0.01 s, so `BlastExposure(tells: 0.01f)`
tells it 0.17 s after the bang, and one made without `tells`, which waits for twice as
much air, after 0.23 s. Further charges at the same spot, when the game has less to do
beside them, are told after 0.12 and 0.19 s. 1 kg there breaks walls all the while and
makes the game's updates longer: it is told after 0.23 and 0.33 s. Neither a smaller
`tells` nor batches half as long bring that to 0.1 s. The narrowest gaps of a place set
how short a step of the air is, so the same charge is told sooner in plain rooms than
among crates and beams. If a door opened less than a quarter of a second before a charge,
the worker takes that over first, for up to 0.025 s.

The worker tells of every 1/120 s that it ran, so a machine too slow for a blast shows
it slowly, not in jumps, while the game keeps its speed. Over a second of work it lets
the game's time go by and counts that in `DroppedSeconds`; the blast itself is never cut
short. Take cells of a metre for large charges and wide places, and finer ones only
where one is looked at slowly.

Reading the place, once as the blast is made, takes the worker 0.01 s for the house of
12 rooms and 0.1 s for open ground 50 m wide, or a second in cells of 0.25 m.

The [blast demo](../fixtures/csharp-blast/README.md) is a house to set charges off
in, at any speed of time and with the pressure as colours.
