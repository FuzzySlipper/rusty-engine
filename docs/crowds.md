# Crowds

`engine.Crowd` walks hundreds of bodies over a session's
[navigation grids](csharp-capabilities.md) together. They go round one another and
round the player, pass a narrow door in turn, take another way when there is a
queue, keep ranks, flee and make way. The product says who is after what; the
crowd says where everybody stands.

```csharp
Crowd crowd = engine.Crowd.Create(session);

engine.Crowd.SetBodies(crowd, new[]
{
    new CrowdBody(1, door) with { Speed = 1.2f },
    new CrowdBody(2, stall),
    new CrowdBody(Player, feet) with { Mover = CrowdMover.Product },
});
engine.Crowd.SetGoals(crowd, new[]
{
    CrowdGoal.GoAndFace(1, stall, yaw),
    CrowdGoal.Follow(2, whom: 1, back: 1.2f),
});

// Each update: where everybody is now, and what the player did.
foreach (CrowdWalker walker in engine.Crowd.ReadWalkers(crowd).Span) Draw(walker);
engine.Crowd.Place(crowd, Player, feet, velocity, yaw);
```

Time is the simulation's admitted time. A crowd is stepped on workers between two
updates: an update reads the last one's step, and what it sets counts for the next.
The same calls give the same steps, however fast the machine is or how many threads
it has, so a [replayed session](replay.md) walks the same.

A product that counts its own steps can step the crowd itself:

```csharp
Crowd crowd = engine.Crowd.Create(session, CrowdStepping.Product);
engine.Crowd.SetGoal(crowd, CrowdGoal.Go(1, stall));
engine.Crowd.Step(crowd, 1f / 60f);
Draw(engine.Crowd.ReadWalkers(crowd).Span[0]);
```

`Step` is done when it returns, and can be called again in the same update. Such a crowd
never moves by itself. An update admits one step on a fast machine and four on a slow
one, and the game comes out the same if it makes the same `Step`s with the same goals
between them. It also walks where no time is admitted, as in `EngineTestHost`. The
product's call then pays for [the whole step](#cost). Where this page counts updates,
such as the six after which a changed grid is taken over, that is so many calls of `Step`.
Smoke, water and fires go on with the updates, so what they are at a `Step` is what they
were at the start of the update.

## What the product states

A **body** has the product's own number, a radius, a height, a speed and manners:

- `Length`, for a horse, a wagon or a rowing boat, is how long it is from front to
  back. The others go round all of it, and one the crowd moves turns before it goes.
- `Weight` is how much others make way for it, against 1: a child 0.5, a guard 3,
  an ox cart 20.
- `Room` is how far it likes to keep from others where there is space.
- `Narrows` is the part of its radius it takes when it turns sideways in a press: 0.6 for
  a person. A rat or a wolf has no shoulders to turn: 1 keeps its whole width.
- `Speed` is along the ground, as a character controller walks: on a slope it comes
  forward more slowly, seen from above.
- `Acceleration` is how fast it gains and loses speed: 2 m/s² for somebody strolling, 20
  and more for a creature that starts and stops at once in a fight. It is the same however
  long the steps are.
- `GridId` is the navigation grid it walks on. Who may pass a door others may not
  walks on another grid of the session, and they still go round one another.
- `Leaps` lets it take the drops and jumps of its grid. Who does not goes round by the
  steps, so the product may let people drop off a wall only when they flee.
- `Mover` says who moves it. `Crowd` does by default. `Product` is the player, a
  cart, anything that goes where it likes: the others go round it, and `Place` says
  each update where it is. `Steered` has a character controller of its own: the
  crowd says in `Velocity` how it should go, the product moves it and says with
  `Place` where that came to.

Setting a body again changes it where it stands. A new one is put on the grid
where it is nearest. Positions and goals are where feet stand, in the session's frame;
floors over one another are told apart by height.

A thin wall, or a shut leaf, can run through a cell of the grid in which a body fits on one
side of it alone. On a grid derived from collision the crowd keeps to the side a position is
on: a body put down behind such a wall takes the nearest cell on its own side, up to 3 m
away, and one that goes to a point behind it goes round by the door, however near it was to
begin with. A position that walls part from every cell, as inside a wall or a statue, keeps
the cell it is in. The walls are looked for in the update after a body, a goal or a point was
set.

In a press nobody is pushed into a wall, its end or a shut leaf either, however it stands in its
cells: a body keeps its radius from it, or what `Narrows` leaves of that turned sideways, but no more than
the grid's own body does on its ways. The walls of a cell are looked for when somebody first
comes into it. For a long body this holds for its middle alone.

Whoever a solid is put down on, or a door shut on, comes out of it over some steps, at twice its own
speed or 2 m/s if that is more, and goes on from there as if it had stood. From beside a leaf it goes
to the side it is on; from inside something solid, to the nearest open cell. The same pace
bounds how fast a press parts, or a wall pushes somebody off. Until it is out it stands in the
solid, so a product that must not show that looks for people before it puts something down. Who is
placed with `Crowd.Place` is there at once.

The grid may have [`DiagonalNeighbors`](csharp-lifecycle.md) or not. Without them the crowd
steps over a corner by itself where both ways round it are open. With them it also takes the
steps the grid admits past the corner of a wall or between two, as a route does.

A **goal** stays until another is set:

| `CrowdGoal` | |
| --- | --- |
| `Stand` | Stays, steps aside for who cannot get by, and comes back. |
| `Go`, `GoAndFace` | Goes to a point, or as near as those who were first leave room. It can go there [for another body, or at full speed](#going-for-somebody). |
| `GoToNearest` | Goes to whichever of several points, set with `SetPoints`, has the shortest way by what ways cost now, and changes its mind on the way when that is another: the way out that does not burn. |
| `Follow` | Keeps a place so far behind and beside another, along the way that one went. Rows and files of these are a company. They draw in where the way is narrow. |
| `Flee` | Goes where another body, or a point, has at least so many metres to come, past the danger if it must rather than into a corner. A body it flees comes over drops and jumps only if it has `Leaps` itself, so who has them gets away from who has not. |

What a goal means stays the product's: who is afraid of what and until when, who
follows whom, whether somebody talks at a stall.

### Going for somebody

One who goes to a point beside another body goes round that body too, and brakes for it. One
who walks up to a friend, or attacks the player, is to do neither:

```csharp
engine.Crowd.SetGoal(crowd, CrowdGoal.Go(Friend, beside, whom: Player));
engine.Crowd.SetGoal(crowd, CrowdGoal.Go(Wolf, reach, whom: Player, atFullSpeed: true));
```

- `whom` is the body it goes there for. It doesn't go round that one or brake for it, and still
  never walks into it: where the point is inside that body, it stops where they touch. It goes
  round everybody else, and everybody else goes round that body. One that is not in the crowd
  is nobody. Choose a point on the near side: to one beyond that body it slides past along it, and
  to one exactly behind it doesn't get past at all.
- `atFullSpeed` has it come to the point as fast as it walks. It brakes only as late as its
  `Acceleration` allows and stops at the point: at 3 m/s and 30 m/s² over the last 15 cm.
  Without it one slows down over the last metre or so, as people do.

### Stopping exactly

A body is there once it is within `within` metres, and one that slows down as people do stops
as soon as it is. With the default of 0.3 m it stops 23 to 29 cm short; asked for 2 cm it still
stops up to 7 cm short at a walk. With `atFullSpeed` and a `within` of 2 cm it stops within
0.1 mm at the end of a clear way; sent somewhere else shortly before, it may stand anywhere within
the 2 cm. So where another body, a door handle or a clip depends on where one stands, use both, and
let the reach make up for the rest:

```csharp
engine.Crowd.SetGoal(crowd, CrowdGoal.GoAndFace(Giver, stop, yaw, within: 0.02f, whom: Receiver, atFullSpeed: true));
```

An `Acceleration` of about 1.5 times the speed keeps the braking that of somebody who walks.
The yaw is exact either way. The crowd turns a body faster than feet can follow; to turn it
more slowly on the spot, set the goal each step with a yaw a little further round.

### Meeting and handing over

Two who meet are two goals and a rule of the product about who waits for whom. The Engine has
no meeting, and needs none: the [hand-over fixture](../fixtures/csharp-handoff/README.md) has it
in files that can be copied. What it comes down to:

- Ask a navigation grid for a wider body where both can stand and the walking grid whether
  each gets there, when they set out and when the ground changes, not each step.
- Name each as the other's `whom`, and begin only when both stand, look and have their feet down.
- Where both leave through the same gap, let one go first and give the other `Stand`: it
  steps aside for who cannot get by and comes back. Two `Go`s can block one another there.
- A grid that changes counts for a crowd after six steps. Wait that long before asking it again.

## What comes back

`ReadWalkers` gives every body by number: its feet, velocity, yaw, and

- `State`: `Stands` where it wants to be, or as near as the grid goes where nobody can
  stand at the point itself (`DistanceLeft` says how far that is), `Walks`, `Waits` for the other side of a
  narrow place, `Leaps` through the air, is `Afloat` in water too deep to walk in, or
  has `NoWay` when nothing leads there. It stays put then, and goes on by itself when a
  way opens.
- `DistanceLeft` along its way, and `HeldSeconds` for which others kept it from
  getting on: the product may have it give up, or complain.
- `Sideways`: how far it turns its shoulders in a press, for the figure to do so. It
  then takes as much of its radius as its `Narrows` says. 0 for one that cannot turn.
- `Smoke`, `Glare` and `WaterDepth`: what it is like where it stands, for a crowd that
  has [dangers](#smoke-fire-and-water).

## Smoke, fire and water

```csharp
engine.Crowd.SetDangers(crowd, place, fire);
engine.Crowd.SetPoints(crowd, Exits, new[] { gate, stair, quay });
engine.Crowd.SetGoals(crowd, people.Select(id => CrowdGoal.GoToNearest(id, Exits)).ToArray());
```

The crowd then goes round the smoke and the water of [voxel places](voxel-places.md) and
the glare of [fires](fire.md) by itself. Its workers read what those published, so it costs
the update nothing. `CrowdDangersRequest` says what each is worth in metres of detour:

| | for a metre of way through | as given |
| --- | --- | ---: |
| `SmokeMetres` | 1 g of smoke in a cubic metre, at the head | 100 |
| `GlareMetres` | 1 kW of glare on a square metre, at the chest; four times that at twice the glare | 5 |
| `WaterMetres` | water 1 m deep | 20 |
| `WadesMetres` | the depth from which nobody walks | 1.2 |

Ways are priced anew up to five times a second while something changes, and take over
twelve updates after they were looked at. Those that are followed are then found anew in
turns, one for each 400 bodies in a step, and everybody follows the old one until then. The
costs come in steps, so that a flicker finds no new ways. A look at the 40,000 cells of the [town quarter](../fixtures/csharp-quarter/README.md)
while it burns takes the workers 3 to 6 ms. Who wades goes slower, at most by half.

Each `CrowdWalker` tells what it is like where it stands, so a product need not sample
that. How frightened somebody is by it and what they do then is the product's.

Who stands in water deeper than `WadesMetres` is `Afloat`. The crowd leaves that body
where it is, and others go round it. The product has it swim or sink, and says with
`Place` where it is each update. It keeps its goal: put ashore, it walks on.

## Doors and narrow places

The crowd finds the places of its grid where two cannot pass, and has the two sides
take turns there: some seconds each while both want through, longer for a long
queue. Those who wait stand beside the way out and leave it free. A queue makes a
way dearer, so people take a second door when that is quicker.

A door is the product's. Put a box where its leaf is while it is shut; those with another
way take it and the rest say `NoWay`:

```csharp
engine.Spatial.SetNavigationArea(session, NavigationArea.Solid(Door, low, high, turn), grid);
engine.Spatial.RemoveNavigationAreas(session, new[] { Door }, grid);
```

`NavigationArea.Solid` closes [what a collider of its shape would](csharp-lifecycle.md#doors)
for the body the grid was derived for, however thin it is: nobody steps through the leaf,
and people still stand right beside it. `NavigationArea.Closed` is a cordon: it closes
every column it reaches into, where feet stand between its bottom and its top.
`NavigationArea.Dear` is a box to avoid, as a flower bed or a keg of powder is: a metre in
its cells counts for as many as its cost. A box is in the session's frame and can be turned
about the vertical. It belongs to the grid's id: it stays when the grid is replaced,
deferred or not, and moves along with the world's origin. Only its removal or
`ClearNavigation` ends it.

A body that does not mind a `Dear` or `Closed` area — a fireproof creature over burning
oil, or a mage through his own ward — leaves it out by number with `SetIgnoredAreas`, and
may change which areas it leaves out while it walks:

```csharp
engine.Crowd.SetIgnoredAreas(crowd, Walker, new[] { OilFire });
```

Leaving an area out is as if that area were not there for that body alone; other areas on
the same cells and physical `Solid` areas still count, and bodies with different ignored
areas on the same grid still make way for one another. Leaving nothing out costs nothing
more.

Things of small cubes and other loose bodies of voxels are in the way by themselves, and out
of it once they are stirred: `VoxelUpkeepRules.Obstructs`
([cube objects](cube-objects.md#who-walks-in-the-room)).

Single cells can be ruled with `Spatial.ReplaceNavigationTraversal` too. Those rules
belong to the grid that is there and are gone with it. Where rules meet, closed wins and
then the highest cost.

A changed grid is taken over six updates after it was published, and the first at
once.

Those with a `Narrows` of 1 come through a door as wide as one of them one after the
other: the nearest goes, and the others make way. They take longer than people do. Near
walls they can lock, each a little in the way of the next, so one held there for two
seconds steps back now and then. Where a press leaves no room for a step, one stays where
it stood. In 640 trials of 3 to 24 rats 1.2 m wide, at 1.4 to 6 m/s and doors from one
body wide, none stood more than 3 mm in another, and all came through: packs of up to 12
within 66 seconds, of 24 within 96. Two packs that meet at a door change sides by turns.
In 2 of 480 trials they locked there for good. They need room to go on behind the door.
Those who stand close together
there hold up all who come after.

A cell of a quarter of a metre suits people: a door 1.4 m wide is then a few cells
wide for their middles. The grid has to be derived for the radius of the widest who
walk on it.

## Drops and jumps

A grid [derived](csharp-lifecycle.md) with a `MaximumDrop` over the step height, with
`JumpLedges` or with `JumpGapCells` holds edges that are no steps. A slope the body can
climb is none of them: everybody walks it, however far it leads up or down from one cell
to the next. Bodies with `Leaps`
take them where that is shorter: a drop counts for a metre of way and two more for
each metre down, a jump for the grid's `JumpCost`. They leap one after the other, when
the place where they land is free. Who only stands there is waited for two seconds.

In the air a body flies the arc of the grid's character: its jump speed, its gravity.
`State` is `Leaps` until it lands, `Position` is on the arc, and `Velocity.Y` tells
rising from falling. Nobody pushes it there.

The controller of a `Steered` body leaves the ground when it first reads `Leaps`, with
`Velocity.Y`, which stays that speed until the body lands. After that the controller's
own gravity, the same as the grid's character's, brings it down. `Velocity.X` and `.Z`
say in each update how to go across from where `Place` says it is: nothing while it
rises beside a ledge, then so that it comes down on the landing. `Leaps` ends when
the time of the arc is over and `Place` says the body is down, or a second later.

## Far away

`SetFocus` says where somebody looks. Bodies up to `near` metres from there think
every step, those further every second or fourth. Beyond `far` they think every
eighth and go through one another. What stays exact everywhere: speeds, ways,
places in the ranks, and that nobody leaves the grid or goes through a shut door.

## Cost

The simulation, on one core of a Ryzen AI Max+ 395, in a town where all want to be
somewhere else (milliseconds a step):

| Walkers | all think each step | near 12 m, far 30 m |
| ---: | ---: | ---: |
| 100 | 0.1 | 0.1 |
| 200 | 0.3 | 0.2 |
| 400 | 1.0 | 0.4 |
| 800 | 1.9 | 0.9 |
| 1,600 | 4.5 | 2.1 |
| 3,200 | 11 | 4.6 |

It spreads over up to four workers from 150 walkers on, and an update waits only for
what isn't done by then.

A [browser page](../web/README.md) has one thread, so there each update pays for the
whole step, and `WaitedMicroseconds` counts all of it. A crowd walks as it does on a
desktop. In headless Chromium on a Core i7-12700K that other work kept busy, the median
step in the demo was 0.4 ms for 50 walkers in the market and 1.3 ms for 50 in the jam at
the door, 2.3 ms for 200 in the market and 9 ms for 800.

The demo's market as a whole at 1920x1080 on that machine's Radeon 8060S, in
milliseconds a frame (the step is the mean of 60). The step runs beside the update:

| Walkers | step, on workers | update | GPU, all of it | of it skinning | shadows |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 200 | 0.6 | 1.7 | 1.6 | 0.3 | 0.5 |
| 400 | 0.7 | 2.1 | 2.6 | 0.6 | 1.1 |
| 800 | 1.3 | 3.5 | 4.4 | 1.1 | 2.0 |
| 1,600 | 2.4 | 6.6 | 8.0 | 1.8 | 4.0 |
| 2,400 | 3.4 | 9.4 | 11.4 | 2.6 | 5.9 |

Undrawn, 1,600 take an update of 3 ms. Figures are posed on up to six threads, and they
draw together. What they cost without a crowd is timed part by part by
`cargo run --release -p csharp-product-runtime --example moving_figures -- fixtures/csharp-crowds/content`:
there, a frame of 1,600 takes the processor 3.5 ms to prepare and record.

In a window of 2560x1369 on an RTX 3080 with a Ryzen 7 3700X, without waiting for the
screen, the market keeps 60 frames a second with 2,400 walkers. The update comes from
a run without a window; it runs beside the drawing, and so does the step:

| Walkers | frames a second | step, on workers | update | drawing, on the processor | GPU |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 400 | 65 | 0.9 | 3 | 2 | 5 |
| 800 | 65 | 1.5 | 5 | 4 | 5 |
| 1,600 | 65 | 2.7 | 10 | 7 | 6 |
| 2,400 | 65 | 4.2 | 15 | 12 | 5 |
| 3,200 | 56 | 6.0 | – | 17 | 6 |

The product's updates pace the window, so it draws no more than 65. The card had time
to spare and ran below its full clock, so its times are upper bounds. Past 2,400 the
processor is the limit, with the update and the drawing of each figure.

`Read` gives the last step's time, what of it the update had to wait for, and how
many walk, wait and thought.

Many who go to one place share one way there. Hundreds of goals in hundreds of
places cost a way each, grown over some steps, and someone whose way is not there yet
stands until it is.

## What it does not do

Bodies are upright on a grid. They do not climb, swim only as the product moves them, and
do not push loose things about. The way of a long body is found for its radius, so its ends may turn into a wall
in a tight bend: give it a grid derived for a wider one. For fewer than a dozen
walkers in open rooms, `Spatial.EvaluateNavigationStep` and the product's own steering
do as well.

The [crowds demo](../fixtures/csharp-crowds/README.md) has a market, a jam at a
door, a panic and a company on the march.
