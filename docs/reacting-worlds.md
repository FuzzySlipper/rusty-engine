# A world that reacts

Fire, smoke, heat, water, blasts, wind, rain, electric shocks and the sound of
what falls all work on the same voxels, and through them on each other. Oil
catches, the fire climbs a wall and burns through the roof, smoke fills the room,
a burst pipe floods it and drowns the flames, a charge blows out the window and the
water runs out after the smoke. No line of game code says so: it follows from what
each part does to the room. This page says how the parts fit together, what a game
still has to do itself, and where every number is.

## What it is

- **One reading of the voxels.** A [voxel place](voxel-places.md) is a box of a
  session's voxels: a house, a cave, a street. The Engine finds its rooms, the
  openings between them and what its walls are made of, in coarse cells of about a
  metre that still know a wall one voxel thick, and reads it again where something
  changes.
- **A solver for each thing that flows or spreads**, each a small piece of real
  physics on a worker of its own: [fire](fire.md), [smoke and heat](smoke.md),
  [water](place-water.md) and [blasts](blast.md). They read each other's results and
  the changed voxels, so what one does the next one meets.
- **A table of materials.** A material is a voxel's slot number. A `MatterTable` says what
  each slot is to all of them: how it burns, what pressure it stands, of a blast or of water,
  and what flies of it, how it passes on heat, how it sounds, whether a shock runs through it, what it
  weighs as it falls. `Matters`
  has boards, timber, char, thatch, cloth, oil, brick, stone, earth, glass and iron to
  start from, and `Tell` gives the table to the solvers. A slot that is not in it is
  plain: it does not burn, it stands any blast and any water, it holds heat as stone does, it makes no
  sound. Each solver also takes a table of its own, for a game that uses only one.

There is no table of pairs. Nothing says "water puts out fire" as a rule between two
materials: water wets what it stands against, and what is wet does not burn.

It does what a general reaction system does, each part with physics made for it:

| To | is done by |
| --- | --- |
| change a material: burn, char, turn to rubble | fire and blasts, which tell the game what each voxel became |
| pass something on: heat, smoke, water | smoke and heat, water, fire's own heat |
| discharge through all that conducts | `VoxelPlace.TraceShock`, which the game calls |
| send a front outward, round corners, weaker with distance | blasts |
| hold things in: a room, a shut door | the voxel place |
| resist change | the numbers in each table |

**What there is not: reactions of the game's own.** Acid that eats iron, ice that
melts, gas that poisons and burns: no solver takes a new substance or a rule. A game
does those itself, by asking the solvers what it is like at a point (`Sample`,
`ReadRoom`) and editing voxels, which all of them then see.

## Who acts on whom

**Itself**: nothing to do once each is told of the other, as the example below does.
**Game**: the Engine says what happened, and the game acts on it. **Nothing**: it does
not happen. **`Follow`** is one call each update of the game's
[`VoxelUpkeep`](voxel-bodies.md#kept-up-with-fire-blasts-and-edits), which makes the voxels
what the solvers say they are. A game with its own way reads `Fire.ReadChanges`,
`Blast.ReadBreaks` and `PlaceWater.ReadBreaks` itself.

### Fire and blasts

| What | On what | How |
| --- | --- | --- |
| Fire | smoke, heat, air | Itself: it heats and smokes up the rooms, and burns low and goes out where the air is used up. |
| Fire | voxels | `VoxelUpkeep.Follow`, once an update: what charred is char, what burnt away is gone. |
| Fire | voxel bodies | `Follow` too. What comes out of burning voxels burns on by itself; `Keep` puts in others. |
| Fire | what it held up | `Follow` lets it fall. |
| Fire | doors and crates that are solids of the place | Itself: they stop its flames, catch and burn. `Follow` takes out one that has burnt through and names it. |
| Fire | other bodies | Nothing: only voxels, voxel bodies, solids of places and open ground burn. |
| Fire | glass | Itself: it cracks and falls out piece by piece, which lets air in. `Follow` clears the voxels; `BlastPresentation.Crack` and `MatterTable.Crack` show and sound it. |
| Fire | water on it, thrown, standing or rain | Itself: it dries off as white [steam](smoke.md#steam), which takes heat from what is hot and clears within seconds. |
| Fire | the rest of what stands | Nothing: no pool boils off. |
| Fire | light and flames | `FirePresentation`, once an update. |
| Blast | air, smoke, dust, water | Itself: it drives them. |
| Blast | fire | Itself: the wind of it blows out what has just caught. |
| Blast | what could burn | Itself, if the charge is given a `flame`: it lights what its hot gas reaches. |
| Blast | bodies of the Dynamics world | Itself: it throws them. |
| Blast | voxels, voxel bodies, doors, what they held up | `Follow` too. A door comes back when it is set again. |
| Blast | other charges, powder | Game: ask `Blast.Sample` for the pressure where the powder stands. |
| Blast | flash, sparks, dust | `BlastPresentation`, told of each charge and of what broke. |
| Blast, fire, water | cubes that fly off | Itself, with [`Debris`](voxel-bodies.md#what-goes-flies-off) in the `VoxelUpkeep`'s rules. |
| Blast | the player's ears | Itself: [each charge bangs](blast.md#what-is-heard), late, dull and muffled as it is. |
| Blast | other ears | Game: ask `Blast.Hear` who hears it, how loud and when. |

### Water, smoke and weather

| What | On what | How |
| --- | --- | --- |
| Water in a place | fire | Itself: puts out what it stands on or against, and wets it. |
| Water in a place | smoke and heat | Itself: it pushes them out by the stair and the doors, and shuts the ways it fills. It cools only what is on fire. |
| Water in a place | a blast | Itself: the front comes back from it, and does not go through what is full of it. |
| Water in a place | bodies | Itself, after one `Dynamics.SetWater`: floats and carries whatever is loose, pieces that break off too. |
| Water in a place | windows, boards, doors that are solids of the place | Itself: [its weight breaks them](place-water.md#what-gives-way), by the pressure a blast needs. `Follow` takes them away, and `MatterTable.Crack` sounds what was `Pressed` out. A door is not pushed open. |
| Water in a place | spray where it falls | `WaterPresentation`, once an update. |
| Water in a place | a shock | Itself: `TraceShock` goes through all connected water at least `WaterDepth` deep, 1 cm unless given, and no farther than its `Reach`. |
| Smoke and heat | fire | Itself: hot smoke under a ceiling warms what is there until it catches. |
| Smoke and heat | walls | Itself: they warm through to their other side, by `SmokeMaterial`. |
| Smoke | what lies past the place's box | Only to be seen: `SmokePresentation` lets it drift on. It does not come back in. |
| Wind | smoke, draught in rooms | Itself, from `VoxelPlace.SetWeather`. |
| Wind | flames | Itself: the fire has the weather of its place. In the open without one, `Fire.SetWeather`. |
| Rain | rooms | Itself, from `VoxelPlace.SetWeather`: it comes in where the roof is open and stands in hollows. |
| Rain | fire | Itself, with the wind: it wets what has no roof over it, which then does not catch until it has dried. |
| Rain, wind | what is seen of them | Game: `CameraView.SetPrecipitation`, `SetWind` and `SetWetness` ([weather](weather.md)), or [weather from fronts](weather-fronts.md). |
| Iron and what else conducts: voxels, doors that are solids, voxel bodies at rest | a shock | Itself, for the material slots the game names in `ConductingSlots`; none is named by itself. A row of them bridges the gap between two puddles, or leads a shock where there is no water. |
| Voxel bodies on the move | a shock | Nothing: they are not there for it. |
| A shock, lightning | who and what it reaches | Game: `TraceShock` answers for the points it is asked about. It lights nothing: add a `Flare`. |

### Voxels, doors, bodies and people

| What | On what | How |
| --- | --- | --- |
| Voxel edits | fire, smoke, water, blasts | Itself, whoever makes them: a hole lets smoke out and water through. |
| Voxel edits | the picture, collision | Game: `RefreshScene` and `BindWorldCollision` after them. |
| Doors and shutters | smoke, water, wind, blasts | Itself, once told where they are: `VoxelPlace.SetSolid` each time one moves. |
| Voxel bodies at rest | smoke, water, blasts | Itself: they are walls. While they move they are not there. |
| Bodies, voxels, pieces | sound | Itself: `engine.Impacts` sounds what hits, scrapes and breaks. |
| All of it | people, monsters, the player | Game: ask `Sample` of smoke, fire, water and blast at the head or the chest. |
| All of it | where a [crowd](crowds.md) goes | Game: ask, and give the crowd costs or other goals. |

## From nothing to a room that burns, floods and blows up

This is [`Room.cs`](../fixtures/csharp-reacting-room/Room.cs) of the
[reacting room](../fixtures/csharp-reacting-room/README.md): brick walls, a glass window,
an iron post, and wood for the roof, the panels, the shelves and a table. Everything the
Engine needs for all of the above is in it, but shocks, which the
[flood](../fixtures/csharp-flood/README.md) has.

The whole of it builds and runs as it stands: in a checkout of the Engine, `rusty demo
reacting-room` does both. `Room.cs` is the class `Room` complete, in one file, with no other
class of the demo's in it. [`CsharpReactingRoom.csproj`](../fixtures/csharp-reacting-room/CsharpReactingRoom.csproj)
is its project, and [`Product.cs`](../fixtures/csharp-reacting-room/Product.cs) makes the
materials it is given and calls it. **For a game of your own** begin with a
[new product](csharp-sdk.md), take `Room.cs` into it, set the project's
`RustyEngineProductVolumetricFog` as there, and make a `Room` as `Product.cs` does.

Below are its parts one by one, without what puts the voxels where they are (`Build` and
`Furniture`), what looks for the point under the crosshair, and what only the readout reads.

First everything is made and told what the materials are:

```csharp
internal enum Stuff : uint { Wood = 1, Char, Brick, Glass, Iron, Oil }

private const float Voxel = 0.125f;
private const int Wide = 72, High = 34, Deep = 60, Floor = 4;
private const ulong Door = 1, Main = 1, Lamp = 1;
private static readonly Vector3 Burst = new Vector3(50, 25, 13) * Voxel;

private readonly IEngineContext engine;
private readonly SpatialSession session;
private readonly VoxelScenePresentation scene;
private readonly VoxelBodyPresentation debris;
private readonly DynamicsWorld world;
private readonly VoxelPlace place;
private readonly Fire fire;
private readonly FirePresentation flames;
private readonly Blast blast;
private readonly BlastPresentation bangs;
private readonly WaterPresentation spray;
private readonly SmokePresentation drift;
private readonly VoxelUpkeep kept;
private readonly MatterTable matters;
private Vector3 wind;

public VoxelPlaceSolid Leaf { get; private set; }
public bool DoorOpen { get; private set; }
public bool DoorStands { get; private set; } = true;
public bool DoorCharred { get; private set; }
public int Cracked { get; private set; }
public bool Flows { get; private set; }

public Room(IEngineContext engine, VoxelSceneMaterialBinding[] looks, Material water, Material falls)
{
    this.engine = engine;

    // The voxels, their picture, and a world for what falls and flies.
    session = engine.Spatial.CreateSession(new(Voxel, 16, VoxelSurfaceMode.GreedyCubes));
    engine.Voxel.ApplyEdits(new(session, Build().Select(voxel => new VoxelEdit(0, VoxelEditKind.Set, voxel.Key, (uint)voxel.Value)).ToArray()));
    engine.Voxel.ConfigureMaterialOcclusion(new(session, new VoxelMaterialOcclusion[] { new((uint)Stuff.Glass, false) }));
    scene = engine.VoxelScenePresentation.ProjectScene(new(session, looks));
    debris = engine.VoxelBodies.CreatePresentation(new VoxelBodyPresentationCreateRequest(looks) with { Drawing = VoxelBodyDrawing.Automatic });
    world = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -9.81f, 0)));
    engine.Dynamics.BindWorldCollision(new(world, session));

    // The place: a box round the room with a metre of air about it. All that flows, flows in here.
    place = engine.VoxelPlace.Create(new VoxelPlaceCreateRequest(session, default, Wide, High, Deep));

    // Smoke, and what of it leaves the place.
    engine.Smoke.Show(place, fogRegion: 1, new SmokeLook() with { Hides = 0.4f });
    drift = new(engine, place);

    // Water: only how it looks.
    engine.PlaceWater.Present(place, water, falls, new[] { (uint)Stuff.Glass });
    spray = new(engine, place);

    // Fire, in the rooms of the place.
    fire = engine.Fire.Create(new FireCreateRequest(session));
    engine.Fire.SetPlaces(fire, place);
    flames = new(engine, fire, new FireLook { Session = session, VoxelSize = Voxel });

    // Blasts, and the sound of them and of what falls and flies, which walls and doors muffle.
    blast = engine.Blast.Create(new BlastCreateRequest(place, world) with { Throws = 3 });
    engine.Audio.SetAcousticSpace(session);
    engine.Impacts.Listen(world);

    // What each material is to all of them: how it burns, breaks, flies off, passes warmth on, sounds and weighs.
    matters = Table();
    matters.Tell(engine, place, fire, blast);
    engine.Impacts.SetSounds(matters.Sounds());
    // The voxels themselves fly off, so it adds only their dust.
    bangs = new(engine, new BlastLook { Splinters = matters.Splinters, MostSplinters = 0 });

    // And what keeps the voxels, their picture and what falls of them in step with the fire and the blasts.
    kept = new VoxelUpkeep(engine, session, world)
    {
        Scene = scene, Drawn = debris, Place = place, Fire = fire, Blast = blast,
        Rules = new()
        {
            Ground = new[] { VoxelBodySceneRegion.Below(Floor) }, SmallestBody = 8, Weights = matters.Weights,
            Debris = new(600), DebrisMatters = matters.Debris,
        },
    };

    // A door in the doorway and a table to float, burn and fly.
    SetDoor(open: true);
    kept.Keep(engine.VoxelBodies.Create(new VoxelBodyCreateRequest(new(14, 6, 8), Voxel, new Vector3(28, Floor, 16) * Voxel, Furniture())));
    // Whatever is loose floats, the table and what comes down alike.
    engine.Dynamics.SetWater(new DynamicsWaterRequest(world, place));
}

/// <summary>The Engine's materials, changed where the room wants them otherwise: quicker to burn, and with less dust in the way.</summary>
private static MatterTable Table()
{
    Matter wood = Matters.Boards((uint)Stuff.Char), brick = Matters.Brick, glass = Matters.Glass;
    FireMatter Quick(FireMatter burns) => burns with { Seconds = 60, Grows = 4, Skin = 1_700 };
    return new()
    {
        [(uint)Stuff.Wood] = wood with { Burns = Quick(wood.Burns), Breaks = wood.Breaks with { Dust = 0.5f } },
        [(uint)Stuff.Char] = Matters.Char with { Burns = Quick(Matters.Char.Burns), Breaks = Matters.Char.Breaks with { Dust = 2 } },
        [(uint)Stuff.Brick] = brick with { Breaks = brick.Breaks with { Dust = 1 } },
        [(uint)Stuff.Glass] = glass with { Breaks = glass.Breaks with { Dust = 0 } },
        [(uint)Stuff.Iron] = Matters.Iron,
        [(uint)Stuff.Oil] = Matters.Oil,
    };
}
```

`looks` are ordinary materials for the voxels, `water` and `falls` two
[water materials](materials-and-shaders.md#water). The project file turns on
`RustyEngineProductVolumetricFog`, which draws the smoke, and the game sets a volumetric
fog without mist: `CameraView.SetVolumetricFog(new(0, new(0.6f), 0.2f, 0, 0, FogReach, 1))`.

**Each update**, in this order: make the voxels and bodies what fire and blast say they are,
then step the bodies, then draw what is to be seen.

```csharp
/// <summary>What the fire, the blast and the water did to the room, once an update.</summary>
public void Update(uint steps, float seconds)
{
    // What burnt and broke goes, and what hung on it falls.
    VoxelUpkeepResult done = kept.Follow();
    if (done.Solids.Contains(Door)) DoorStands = false;
    foreach (FireChange change in done.Burnt.Span)
    {
        if (change.Event == FireEvent.Broke) Cracked++;
        if (change.Panel.Id == Door && change.Event == FireEvent.Charred) DoorCharred = true;
    }
    if (steps > 0) engine.Dynamics.Step(new(world, seconds, steps, default));

    // And what is seen of it all.
    bangs.Break(done.Broken.Span);
    bangs.Crack(done.Burnt.Span, Voxel);
    matters.Crack(engine.Impacts, done.Burnt, Voxel);
    matters.Crack(engine.Impacts, done.Pressed);
    bangs.Update(steps * seconds);
    flames.Update(steps * seconds);
    spray.Update(steps * seconds);
    drift.Update(steps * seconds, wind);
}
```

**What the game does to the room** is a call each:

```csharp
/// <summary>Holds a flame to a point, or takes it away.</summary>
public void Light(Vector3? at)
{
    if (at is { } point) engine.Fire.SetTorch(fire, Lamp, point, watts: 25_000);
    else engine.Fire.RemoveTorch(fire, Lamp);
}

/// <summary>Oil on whatever is solid about a point. Bare wood is slow to catch, oil is not.</summary>
public void Spill(Vector3 at) => engine.Fire.Cover(fire, at, new(0.4f), (uint)Stuff.Oil);

/// <summary>It throws and breaks, and its fireball lights what is about it.</summary>
public void Explode(Vector3 at, float kilograms)
{
    engine.Blast.Detonate(blast, at, kilograms, smoke: 60 * kilograms, flame: BlastConvenience.TntFlame * kilograms);
    bangs.GoesOff(at, kilograms);
}

/// <summary>A burst main under the ceiling, cubic metres a second.</summary>
public void Flood(bool on)
{
    Flows = on;
    if (on) engine.PlaceWater.SetSource(place, new(Main, Burst, default, Rate: 0.8f));
    else engine.PlaceWater.RemoveSource(place, Main);
}

/// <summary>The leaf shut in the doorway, or turned out of it.</summary>
public void SetDoor(bool open)
{
    if (!DoorStands) return;
    DoorOpen = open;
    Vector3 shut = new Vector3(52, Floor + 8, 45) * Voxel, half = new Vector3(4, 8, 0.4f) * Voxel, hinge = shut + new Vector3(half.X, 0, 0);
    Quaternion turn = Quaternion.CreateFromAxisAngle(Vector3.UnitY, open ? MathF.PI / 2 : 0);
    Leaf = new(Door, hinge + Vector3.Transform(shut - hinge, turn), turn, half, (uint)Stuff.Wood);
    engine.VoxelPlace.SetSolid(place, Leaf);
}

/// <summary>Wind in metres a second and rain in millimetres an hour. The fire has the same as its place.</summary>
public void Weather(Vector3 blows, float rain)
{
    wind = blows;
    engine.VoxelPlace.SetWeather(place, blows, warmth: 5, rain);
}
```

**What the room does to someone** is asked for, and is the game's to judge:

```csharp
/// <summary>What it is like for someone whose eyes are at a point. What it does to them is the game's.</summary>
public (SmokeSample Air, FireSample Heat, PlaceWaterSample Water, BlastSample Blast) Feel(Vector3 eyes) =>
    (engine.Smoke.Sample(place, eyes), engine.Fire.Sample(fire, eyes), engine.PlaceWater.Sample(place, eyes), engine.Blast.Sample(blast, eyes));
```

As a scale: a gram of smoke in a cubic metre hides all; 2,500 W/m² of glare hurts
within a minute; 7,000 Pa knocks people down and 100,000 kills; water over the eyes is
`Wet` there. For a push from a blast use `BlastExposure` ([blasts](blast.md#what-it-moves)), for
swimming `sample.Swimming` ([water](place-water.md#floating-and-swimming)).

**At the end** dispose the solvers before the place, and the place before the session:

```csharp
public void Dispose()
{
    engine.Impacts.Ignore(world);
    flames.Dispose();
    bangs.Dispose();
    spray.Dispose();
    drift.Dispose();
    kept.Dispose();
    blast.Dispose();
    fire.Dispose();
    engine.PlaceWater.Hide(place);
    place.Dispose();
    debris.Dispose();
    scene.Dispose();
    world.Dispose();
    session.Dispose();
}
```

Three things to know before it surprises you:

- **Bare wood is slow to light**, as logs are. A torch at a plank needs half a minute, and
  a single plank goes out by itself. Oil, cloth, thatch and corners full of wood get a
  fire going.
- **A shut room puts its fire out**: the air is used up. Open a door and it breathes.
- **Leave a metre or two of air in the box round a building.** Smoke, water and fronts
  that come out are followed that far and no farther.

## What to turn

| To have | Turn |
| --- | --- |
| Another material | `MatterTable`: `wood with { Burns = wood.Burns with { Seconds = 60 } }` |
| Fire that spreads faster | `FireMatter.Skin` down (warms sooner), `Grows` down (full flame sooner), `Ignites` down |
| Fire that lasts | `FireMatter.Seconds` up: 60 in the example, 120 as given, 3,600 for a real beam |
| Fire that goes on by itself, or needs company | `FireMatter.Sustains` over 1, or well below |
| A hotter fire, more heat in the room | `FireMatter.Power` |
| Quicker lighting by hand | the watts of `SetTorch`: 3,000 is a torch, the demos use 25,000 |
| Fires that water or rain put out for longer | `FireMatter.Holds`, the millimetres of `Wet` |
| Higher, more, fewer flames; more light | `FireLook.Height`, `FlameAmount`, `SparkAmount`, `Lamps`, `LampIntensity`, `LampReach` |
| A brighter bang, more or other splinters | `BlastLook.FlashIntensity`, `Fireball`, `SparkAmount`, `MostSplinters`, `BlastSplinters.Each` and `Size` |
| More, faster or longer-lived cubes | `VoxelDebris` in the rules' `Debris`, `Matter.Debris` for a material |
| More smoke, truly | `FireMatter.Smoke`, grams a megajoule |
| Thicker or thinner smoke to look at only | `SmokeLook.Hides`: 8.7 is real, the demos take 0.4 to 1.1 so that one sees the fire |
| Smoke that clears sooner | `Smoke.SetPolicy`, the seconds in which half of it settles: 1,200 unless set |
| Walls that let heat through | `SmokeMaterial.Conductivity`, and `HeatCapacity` for how long that takes |
| A bigger bang | the kilograms of `Detonate`: 0.2 a grenade, 1 clears a room, 24 a house |
| Things that fly farther | `BlastCreateRequest.Throws`: 1 is real, 3 is film |
| Walls that go sooner, or stand | `BlastMatter.Pressure`: glass 2,500 Pa, boards 8,000, brick 25,000, stone 120,000 |
| Walls that stand any water, and still no blast | `PlaceWater.SetMatters` after `Tell`, with their slots `Removed` |
| Less dust in the way | `BlastMatter.Dust`: as given one wall fills a room; the demos take 0 to 1 |
| Faster floods | `PlaceWaterSource.Rate`, cubic metres a second: 0.8 fills the example's room to the knee in 15 s |
| Things that fall harder, or float high or low | `Matter.Weighs`, kilograms a cubic metre: boards 300, timber 600, char 200, brick 1,500; over 1,000 sinks |
| More draught, smoke that leans | `SetWeather`'s wind; 8 m/s is a fresh one, and gusts are yours to make |
| Rain that matters indoors | `SetWeather`'s rain: 60 mm an hour is a downpour and still only puddles |
| Shocks that reach farther | `VoxelPlaceShockRequest.Reach`, `Touch`, `WaterDepth` |
| Louder, duller, hollower things | `ImpactMaterial.Volume`, `Brightness`, `Hollow`; `ImpactSoundsRequest.Volume` for all |
| Finer rooms, truer smoke and water | `VoxelPlaceCreateRequest.Cell` down: half as wide costs smoke four to seven times as much, and water nine |
| Finer or cheaper blasts | `BlastCreateRequest.CellSize`: 0.5 m by itself, 1 m for large charges |

## What it costs

What flows runs on workers, not in the update: one for each fire, one for each blast, and
for all places one that reads their voxels, one for smoke and one for water. Each only steps
where something happens and takes no time at rest. A worker that can't keep up lets the
game run on, falls behind and says so (`PendingSeconds`, `DroppedSeconds`), and holds up no
other. What the update pays for is the change of the voxels: finding what hangs loose,
collision and the mesh.

The example's room, 9 by 4 by 7.5 m, on a Ryzen AI Max+ 395 and its Radeon 8060S at 1920
by 1080:

| | On fire | Fire's worker | Smoke's and water's | GPU, whole frame |
| --- | --- | --- | --- | --- |
| nothing happens | 0 | 0 | 0 | 1.5 ms |
| the corner burns through the roof | 560 voxels | 2.0 % | 1.0 % | 3.4 ms |
| and it floods with the door shut | 630 voxels | 2.3 % | 2.4 % | 4.8 ms |
| a second after 300 g of TNT | 110 voxels | 1.5 % | 2.5 % | 6.6 ms |
| in a storm, with the roof open | 260 voxels | 2.2 % | 1.5 % | 2.5 ms |

The loads are of one thread. An update takes about a millisecond longer than at rest.
Most of what the GPU does more is particles, up to 4.3 ms: the smoke that drifts away over
the roof is large puffs, one over another. `DriftLook` has their number.

The [quarter](../fixtures/csharp-quarter/README.md), 48 by 40 m with a hundred people, as
one thing after another begins and nothing stops. The loads are of one thread each:

| | Update, mean and worst: Ryzen 7 3700X | Ryzen AI Max+ 395 | GPU: RTX 3080 | Radeon 8060S | Load of fire, smoke, water, reading: AI Max+ 395 |
| --- | --- | --- | --- | --- | --- |
| the place, loose things, a canal | 0.4, 1 ms | 0.4, 1 ms | 5.5 ms | 2.5 ms | 0, 0, 5, 0 % |
| and 100 people | 0.8, 2 ms | 0.8, 2 ms | 5.5 ms | 2.9 ms | 0, 0, 6, 0 % |
| and a warehouse burns | 2.5, 15 ms | 2.3, 11 ms | 5.8 ms | 4.7 ms | 22, 10, 7, 3 % |
| and 24 kg of powder goes off | 6.3, 38 ms | 6.1, 28 ms | 5.9 ms | 5.5 ms | 22, 28, 12, 4 % |
| and the canal breaks in | 8.0, 29 ms | 6.0, 18 ms | 6.5 ms | 7.0 ms | 25, 18, 10, 5 % |
| and a storm | 10.4, 17 ms | 5.8, 11 ms | 6.6 ms | 6.6 ms | 31, 22, 10, 3 % |

It keeps 60 frames a second on the RTX 3080 in every row, though that card ran below its
full clock. At 100 % a worker runs late. Several smaller places, coarser cells or fewer
people cost less.

## Which demo shows what

| `rusty demo` | Shows | Press |
| --- | --- | --- |
| `reacting-room` | the example of this page: fire, smoke, water, a blast and a storm in one room | **H** for the show; **L** a flood that breaks the window; **O** then the left button for a fire, **F** for the flood, **E** the door, **B** a charge, **K** a storm |
| `quarter` | all of it at the size of a town, with people | **H** for the show; **K** a lamp falls, **F** the powder trail, **U** the sluice, **L** lightning, **P** rain, **G** a grenade |
| `fire` | a house that burns down, a field in the wind | **H**; **F** house or field; the left button a torch, **G** water, **O** oil |
| `blast` | fronts through rooms, what breaks | **N** six kilograms, **P** pressure as colours, **T** slow motion |
| `flood` | water through halls, swimming, a live cable | **H**, **J** the cable; the left button shoots holes |
| `smoke` | smoke and heat in rooms | **H**; the left button shoots holes, **G** a smoke grenade |
| `weather-house` | wind through a house, a chimney, rain through a roof | **H**; **E** and **B** the doors, the left button shoots holes |
| `impacts` | the sound of materials | 1 to 0 and the left button; **E** knocks the wall down |
