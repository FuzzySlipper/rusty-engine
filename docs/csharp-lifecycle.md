# C# product lifecycle and services

The product lifecycle and the Engine services a product calls during it, plus value and native-lifetime rules. Entry page: [C# SDK guide](csharp-sdk.md).

## Lifecycle

The generated `IEngineProduct` contract has lifecycle callbacks for `Start`,
`Update`, `Pause`, `Resume`, `Restart`, `Shutdown`, and `Dispose`. Its optional
`HandlePausedIntents` callback receives the product UI's claims while the
runtime is paused ([actions while paused](#actions-while-paused)).

- The constructor receives `ProductCreateContext`, including `IEngineContext`,
  admitted product content, and input configuration.
- `Update(ProductUpdate)` receives Engine-owned update facts and copied input
  events, then returns `ProductUpdateResult` when it needs a supported host
  action. Under `rusty dev`, `ContentChanges` lists the [live loose
  content](csharp-product-project.md#live-loose-content) files re-admitted
  since the last update (`ContentChange`: path and length); `ProductContent`
  already reads their new bytes.
- `ProductCreateContext.Debugging.Snapshot` holds the latest lifecycle state
  and runtime binding, including host-only fault and control transitions, and
  the facts of the last delivered update.
- A shut-down product shows nothing: before calling `Shutdown` the Engine
  retires the published appearance set, and the sky,
  star field and decal atlas. `Shutdown` and `Dispose` may then release
  appearances and renderer resources in any order, however the run ended
  (window closed, `rusty dev stop`, product exit). Ownership order between
  the product's own handles still applies, such as an animation instance
  before its appearance.
- The runtime, not the product, drives lifecycle transitions and owns host
  integration. Do not create another central game loop or advance Engine time
  yourself.

### Actions while paused

A paused runtime admits no simulation step, so `Update` does not run. A claim
the product UI makes with `context.intents.claim` while paused (an inventory
item use, a slot move, a menu choice) reaches
`HandlePausedIntents(ReadOnlySpan<ProductInputEvent> intents)` instead, once,
in claim order, as the same direct events `Update` would have received. Do the
product's own rule there and publish the result, such as a UI projection;
Engine services work as in any callback, except that physical mapping
replacement is `Unavailable`. Simulation step and time do not move.

The Engine still owns admission and order. Physical input, held keys and the
intents mapped from them are discarded while paused, and a claim delivered
here is not replayed on resume. A claim named for an earlier binding (before
the pause, a restart or a control change) is dropped as stale, and a disposed
runtime admits none. An exception faults the runtime as from any callback.
The default implementation ignores the claims. Products that act the same
running or paused can route both callbacks to one method, as
`fixtures/csharp-controller-interaction` does for its container Take buttons.

A product callback is not a transaction: each Engine operation takes effect
when it returns, and an exception rewinds nothing. See
[architecture](architecture.md) for fault handling.

`IEngineProduct` has no attach or reconnect callback. The Engine rebuilds its
renderer from committed state without calling the product, so publish current
presentation during ordinary lifecycle calls and updates. See
[reconstructible presentation](architecture.md#reconstructible-presentation)
for what a rebuild keeps and what it does not replay.

`IEngineContext` has one property per named service family in the ABI's
`NativeEngineApi`: `Input`, `GameplayTime`, `ImplicitSurfaces`, `Diagnostics`, `Dynamics`,
`Motion`, `Kinematic`, `Spatial`, `Perception`, `WorldOrigin`, `Voxel`,
`VoxelContent`, `VoxelScenePresentation`, `Heightfield`, `Vegetation`,
`VoxelPlace`, `Smoke`, `PlaceWater`, `WaterField`, `Ocean`, `VoxelBodies`, `Content`,
`ContentSource`, `AuthoredContent`, `Graphics`,
`Presentation`, `Tween`, `Animation`, `Audio`, `Video`, `RenderOutput`,
`CameraView`, `RendererSettings`, `Random`, `Persistence`, `Http`, `Session`,
`Ui`, and `Host`. The exact method set is the
generated `Rusty.Engine` output. Mechanics, resolution, and state machines are
ordinary managed helpers, not native context services. See the
[capability map](csharp-capabilities.md) and do not assume a Rust API is
callable from C# simply because its crate is public.

### Quit

A title or pause menu's Quit ends the product through `Host`. In window output
(`--output window`) `engine.Host.Read().ExitAvailable` is true, and
`engine.Host.RequestExit()` closes the window and stops the host once the
current callback returns. The product is disposed as when the player closes
the window, and `rusty dev` stops instead of restarting it. Streamed output
has no window to close: `ExitAvailable` is false, `RequestExit` throws
`EngineCallException` with `ENGINE_HOST_EXIT_UNAVAILABLE`, and the product
hides its Quit. The UI asks through the product, which owns the decision:

```csharp
// Create: tell the UI whether to show Quit.
exitAvailable = engine.Host.Read().ExitAvailable;

// Update (or HandlePausedIntents, for a menu shown while paused):
if (IsIntent(intent, "game.quit") && exitAvailable) engine.Host.RequestExit();
```

`fixtures/csharp-gameplay-time` shows Quit beside its Pause and Clear buttons.

### Gameplay time

Every product runs on the Engine's fixed-step clock. A product can stop its
world, slow it, or run it a bounded amount, for realtime-with-pause,
turn-based and movement-driven time: a turn-based game holds the world and
advances it by what an action costs, so animation, particles, audio and
layout-driven updates keep running between turns. The Engine keeps the fixed
step and admits whole steps; `GameplayTime` only changes how fast host time
becomes steps. The product decides when and by how much
(`GameplayTimeConvenience`):

- `SetRate(rate)`: from `0` (held) through slow motion to `1` (realtime).
  Faster than realtime is refused (`CSHARP_GAMEPLAY_TIME_RATE`).
- `Hold()` and `RunRealtime()` are `SetRate(0)` and `SetRate(1)`.
- `Advance(seconds, rate = 1)`: run `seconds` of world time (positive, at
  most `uint.MaxValue` steps), rounded up to whole fixed steps, at `rate`
  (above 0), then hold. The returned
  `AdvanceRemainingSteps` is the number of steps it will admit; an update's
  `GameplayAdvanceRemainingSteps` counts them down.
- `Read()`: the selection in force from the next observation.

A request settles when its callback returns and applies from the next host
observation; steps the current update already admitted are still delivered,
and the last request in one callback wins. A rate change keeps the fraction of
a step already owed, so slowing, holding and resuming neither loses nor
bursts time, and a held world owes nothing for the wall time it sat still.
An advance admits exactly its steps: time past its end belongs to the hold.
The product's own rules decide what costs time
(movement, an attack's duration, a cooldown); the Engine does not classify
input.

Once a product makes any gameplay-time request, every host observation
delivers one `Update`. One that admits no step has
`AdmittedStepCount` zero and `SimulationStep` the next step to be admitted:
read input, aim, present and choose there, and advance the world only per
admitted step (`SimulationScheduler.Advance` already does). A product that
never asks keeps step-only updates.

The Engine's world presentation follows the same steps: each update adds
`FixedDeltaSeconds * AdmittedStepCount` to world time, exactly once however
the steps arrive (one at a time, in catch-up batches, or as a bounded
advance), and drawing never adds any. Particles (bursts and emitters, flipbook
frames), GLB clip and controller animation, sprite playback, the shader time
value and shadows, video pictures and audio cursors all read that world time,
so a held world keeps its moment while the player looks around, and slow time
slows them all together. Audio on a `World` bus (`Sfx` by default) plays at
the gameplay rate and holds while the world holds; `Music`, `Ambient` and `Ui`
follow host time by default and play on, and a product can move any bus to
either clock ([audio buses](recorded-audio.md#buses)).
Appearances show their last published transforms (nothing is extrapolated
between steps) under any [tweens](appearance-tweens.md) the Engine plays on
them, which follow world time (including the time owed between steps, so
they move at every observation) unless they select host time, and camera
samples are presentation (see below). [Water fields](water-fields.md#time)
advance by the same admitted steps. Anything a
product drives from `HostElapsedSeconds` is its own presentation and keeps
moving while held. `ProductUpdateFacts.GameplayTimeSelected`,
`GameplayRate` and `GameplayAdvanceRemainingSteps` report the selection in
force after the update's admission, so an update that ends an advance already
reads held.

Composition with the other owners of time:

- Lifecycle pause is the menu pause. It stops every update and discards
  gameplay input; UI claims reach `HandlePausedIntents`, which may itself
  select gameplay time. Resume continues the product's selection, as does
  resuming after a fault. Neither pause nor fault can be bypassed by a
  gameplay request.
- [Playtest inspection](playtest-inspection.md) holds everything, gameplay
  time included, and its manual advance admits steps regardless of the rate.
  Leaving it continues the product's selection.
- Restart returns the new generation to realtime, step-only updates; a
  `Restart` callback may select again. A request in the constructor or `Start`
  applies from the first observation.

#### Looking and controls while held

A gameplay hold is not a pause: the lifecycle keeps running, so ordinary input
(pointer lock, keys, buttons, sticks, focus and UI capture) is admitted as
usual and reaches the next update, step or no step, in order and however
many input batches arrived since the last one. Each update consumes input
exactly once: pointer and wheel deltas and press/release edges arrive in
the one update after they happen, and held mappings (a held key, a stick)
are reported again in every update, so a held stick keeps turning without new
axis events. A focus loss or control change clears held state as it does
while running. Lifecycle pause, by contrast, still discards gameplay input and
runs no update ([actions while paused](#actions-while-paused)).

The product classifies controls. Integrate look and other presentation that
must not slow with the world by `ProductUpdateFacts.HostElapsedSeconds`
(unscaled host seconds since the previous update, 0 after a new baseline);
integrate the body, AI, projectiles and cooldowns per admitted step at
`FixedDeltaSeconds`. Publish the player camera every update. Movement that
costs time chooses a rate (`SetRate`) from the movement it reads; an action
such as an attack takes its press once, applies it, and buys its duration
with `Advance`. Buffering an action until the next step is the product's own
state. A time control such as resume is an ordinary binding the product reads
in the zero-step update.

With `UpdateCameraSample`, sample at world time
(`(SimulationStep + AdmittedStepCount) * FixedDeltaSeconds`): while the world
holds, each new look sample shares that time, replaces the history and
presents at once, and interpolation resumes when world time does.

#### Adopting gameplay time

A movement-driven-time product, such as a first-person game where the world
moves only as the player does, needs one update method. This is the shape of
`fixtures/csharp-gameplay-time`:

```csharp
public Product(ProductCreateContext context)
{
    engine = context.Engine;
    engine.GameplayTime.Hold(); // opt in: every observation now updates
}

public ProductUpdateResult Update(ProductUpdate update)
{
    ProductUpdateFacts facts = update.Facts;
    // Controls and look every update, in host time.
    FpsInputFrame frame = input.Consume(update.Input, (float)facts.HostElapsedSeconds);
    look = input.IntegrateLook(look, frame).After;
    // The world only per admitted step (zero while held).
    for (uint i = 0; i < facts.AdmittedStepCount; i++)
        world.Step(facts.FixedDeltaSeconds, frame.Movement);
    scheduler.Advance(update);
    // Product policy picks the next rate: an attack buys its duration once,
    // movement buys time in proportion, standing still holds.
    if (frame.AttackPressed && world.AttackReady)
        engine.GameplayTime.Advance(world.Attack());
    else if (facts.GameplayAdvanceRemainingSteps == 0)
        engine.GameplayTime.SetRate(Math.Min(frame.Movement.Length(), 1));
    PublishWorldAndCamera(); // every update, so look shows while held
    return ProductUpdateResult.None;
}
```

The product owns which controls cost time, the rate curve and its idle floor
(exactly zero, or a crawl), action durations and eligibility, cooldowns in
world steps, camera limits, and any buffering of an action. The Engine owns
admission, the clock, input delivery, world presentation time and their
lifecycle: pause, inspection and restart compose with the product's choice as
listed above, and nothing is left to clean up beyond the product's own state.

### Presentation time

The Engine's presentation time is the committed world's elapsed time. Each
admitted step adds one fixed step, so it holds while the world is held and
slows with the gameplay rate. Animated poses, particles, video and the facts
they report follow it exactly.

A running world's frames draw a little past it: the committed time, plus the
host time realtime admission has owed the world since the last update, at the
gameplay rate, up to two and a half steps ahead. So what the renderer moves by time moves
every presented frame, by the time between the frames, whatever the display's
or the frames' rate: clouds, wind sway, precipitation, volumetric fog and a
product shader's `frame.time`. Paused, held or inspected, frames draw the
committed time exactly, and a held frame draws the same every time. Rules
never read it.

Material values, such as `MaterialShader` parameters and `UpdateMaterial`,
change only when an update sets them. Motion a product integrates on its own
clock and hands to a material steps at the update rate. Motion the shader
computes from `frame.time` moves every frame. `engine.renderer` reports each
presented window frame's presentation time
([renderer statistics](performance.md#renderer-statistics)).

### Particle bursts

What an edit takes out of voxels flies off by itself with one option on the edit
([debris](voxel-bodies.md#what-goes-flies-off)); a burst is for the rest.

`Presentation.EmitParticles` does not need signal registration, an appearance,
or a retained emitter. `SignalId` is a non-empty product label and may repeat;
each call is its own burst. `LogicalId` is for retained emitters and is ignored
by the one-shot call. A minimal valid cube burst inside a product callback is:

```csharp
engine.Presentation.EmitParticles(new PresentationParticleDescriptor
{
    SignalId = "blast", // product label; repeated labels are distinct bursts
    Anchor = new() { Kind = PresentationAnchorKind.World, Position = centre },
    Visual = PresentationParticleVisual.Cube,
    Visible = true,
    BurstCount = 8,
    MaxParticles = 8,
    LifetimeMinSeconds = 0.5f,
    LifetimeMaxSeconds = 1,
    SizeCurve = new PresentationParticleScalarKey[] { new(0, 0.2f), new(1, 0.1f) },
    ColorCurve = new PresentationParticleColorKey[]
    {
        new(0, new Color(1, 1, 1, 1)), new(1, new Color(1, 1, 1, 0)),
    },
});
```

`ParticleEffects` has the common ones ready, as descriptors to emit as they are
or to vary with `with`:

```csharp
engine.Presentation.EmitParticles(ParticleEffects.Impact(hit, normal, ++seed));
engine.Presentation.EmitParticles(ParticleEffects.Chips(hit, normal, ++seed));
trail = engine.Presentation.CreateEmitter(
    ParticleEffects.Trail(onTheWheel, seed: 7) with { LogicalId = TrailId });
```

| Once | Goes on |
| --- | --- |
| `Footfall`, `Impact` (dust), `Chips` | `Trail`, dust behind a wheel or a gallop |
| `Sparks`, `MuzzleFlash`, `MuzzleSparks` | `Embers` |
| `Splash` | `Leaves`, `Motes` |

What the Engine's own solvers make has a class each that draws it from their readout:
[`FirePresentation`](fire.md#how-it-looks), [`BlastPresentation`](blast.md#how-it-looks),
[`WaterPresentation`](place-water.md) for spray, and
[`SmokePresentation`](smoke.md#past-the-edge) for smoke that has left a place.

They are lit where the scene lights such things, ride the wind, and bounce, lie or
burst on what is there. The smoke of black powder is
[a service of its own](powder-smoke.md). The
[skirmish demo](../fixtures/csharp-skirmish/README.md) shows each with what causes it.

A product that moves its world's origin calls `Presentation.ShiftParticles` with
the offset everything it draws moves by, in the same update: what is in the air goes
along, still lands on what the view shows, and leaves no streak in the temporal
stages. Particles in the backdrop stay where they are, as the backdrop does. An
emitter with a world anchor stays where it was put, so give it its new
one with `UpdateEmitter`; one attached to an entity follows it.

The zero-initialized descriptor anchors in the world at the origin and draws
billboards, but it is incomplete: lifetime and capacity are zero, and curves
are empty. Every value must be finite: a NaN or infinity anywhere in the
descriptor is refused. Each curve wants at least two keys with ages strictly
increasing from 0 to 1, sizes nonnegative, colour channels not negative and
alpha in 0–1. Colour keys are linear and blend in linear light
([colours](#colours)). Lifetimes want to be positive and ordered, velocity
bounds ordered, and a burst `0 < BurstCount <= MaxParticles`; any 64-bit
`Seed` is accepted. A finite descriptor outside these is drawn as given (a
burst over its maximum is cut to it and reported `Clamped`, a lifetime of 0
dies at once, a curve's keys blend no further than their ends) with one
`CSHARP_PRESENTATION_PARTICLE` warning.

`SizeCurve` values are edge lengths. A cube particle's is in metres. A
billboard's follows `SizeMode`: `Screen` (the zero default) keeps a fixed size
on screen at any distance, 24 CSS pixels per unit, and `World` takes metres and
shrinks with distance like a sprite, which suits world effects such as embers or
dust.

A billboard's `Blend` is how its colour reaches the frame: `Alpha` (the zero
default) draws it over what is behind it by its alpha, for smoke and dust;
`Additive` adds it, premultiplied by its alpha, so flames, sparks and glows
brighten what they overlap and a faded particle adds nothing. Cubes always
blend by alpha. `SoftnessMetres` fades a billboard out as it nears the opaque
world behind it, over that many metres, so a flame sheet meets the floor and a
smoke puff meets a wall without a hard intersection line; 0 (the default) keeps
the hard depth edge. Soft billboards draw after the world in a pass of their
own that reads the view's depth, so they cost one more pass per view that has
any; hard ones draw in the world pass. Powder smoke before a soft billboard hides
its share of it.

Soft billboards at least 128 pixels across draw into a picture half the view's
size, which goes over the view, and the smaller ones, with the edges of the world
kept. When the soft ones together cover the view more than 64 times over in that
picture, or 24 times over at full size, fewer are drawn and each hides or adds as
much more, so dust or smoke that fills the view has a most it costs. The
simulation, and what a product is told, are not changed by it. At 1920 by
1080 a thousand lit puffs of 2 m around the camera take 1.1 ms on a Radeon 8060S
and 1.6 ms on an RTX 3080 below its full clock, and three thousand 2 and 2.3 ms;
200,000 specks of 3 cm take 1.5 and 1 ms, and 0.7 and 0.6 ms more to move and
sort. The dearest found is many billboards just too small to be drawn at half
size: 30,000 puffs of half a metre, 3.5 ms on the RTX 3080.
The
[lighting fixture](../fixtures/csharp-lighting-sky/Product.cs)'s
`lighting.torch.flame true` lights a torch of a soft additive flame flipbook,
soft additive embers and soft alpha smoke against a wall.

`Lit = true` has the scene light the particles, for smoke, dust and debris:
their colours are then what they reflect. A billboard takes the mean of the
light from all round it, a quarter of what each lamp and the sun give a
surface that faces them, through their shadows, and the
[indirect light volume](lighting.md#indirect-light-the-probe-volume)'s light,
or the ambient and sky light where no volume reaches. A cube takes the light
on its faces. Every billboard over a pixel is lit there on its own, so many
large ones overlapping under many lamps cost several milliseconds. `false`
(the default) draws the colours as they are, for flames and sparks, and costs
nothing more.

`Visual` may be one of the Engine's own pictures, with no `Sprite` to open:
`Puff` (dust, smoke), `Glow` (a soft round light, a drop, a mote), `Flash`
(burning gas) and `Leaf`. Each particle takes one of four of its kind. `Flame`
licks upward in eight frames, which play at `FlipbookFramesPerSecond` (14 looks
right).

For a picture of the product's, use an admitted `Graphics.OpenResource` image handle as
`Sprite`; a `SpriteFrameCount` of 0 or 1 draws one frame. More frames play at
a positive `FlipbookFramesPerSecond`; cubes ignore it. `HasCollision` enables the
explicit collision material and spawn-relative plane/AABB volumes; set
`Collision.LimitBehavior` and each volume's `Kind`. Collision is cosmetic and
does not mutate Spatial or Dynamics.

`Motion` says where about the anchor particles are born, how the air has them
and how they turn; all zero is a point, no air and no turning:

- `SpawnHalfExtents` is a box about the anchor, or with `SpawnBall` the ball in
  it. `ConeDirection`, `ConeDegrees` (from its middle to its side, 180 for
  every way) and `ConeSpeedMin`/`Max` throw them out in a cone, over their
  velocity range. `AnchorVelocity` is the share of the anchor's own velocity
  they set out with.
- `Drag`, per second, is how fast the air takes them along: a spark has about
  0.5, a leaf 3, smoke 5. One falls no faster than its acceleration over its
  drag. At 0 nothing below moves it.
- `Wind` is the share they take of the [scene's wind](weather.md#wind), which
  at a strength of 1 blows 3 metres per second in the gusts the trees lean in.
  `Turbulence` (metres per second) and `TurbulenceMetres` are eddies in the
  air about them. The [stirrers](weather.md) of the fog, bodies that move
  through it, push them aside and drag them along, and sweep up what lies.
- `Facing` turns a billboard to the eye, spun about the line of sight; along
  the way it flies, drawn as a streak of `StretchSeconds` of its flight; or as
  a thing in the world, which tumbles as it spins and lies flat where it comes
  to rest. `SpinMin`/`MaxDegreesPerSecond` turn it, and cubes too; `Turned`
  has each born turned any way. `SizeSpread` and `ShadeSpread` (0 to 1) make
  each smaller or darker than its curves by a draw of its own.

`MeetsWorld = true` has particles meet what the scene draws, by the radius,
restitution, friction and limits of `Collision`, with nothing listed: in view
by the depth the last frame drew, and out of view by the shadow maps of an
ambient light's sky and of the sun, where the scene has them. What neither
sees they fall through. They rest on ground, not on walls. Glass and other
blended surfaces are not met.

On water the view shows, the sea or a material's level sheet of it, what falls
slowly floats (its `Acceleration` over its `Drag` is under 4 m/s: a leaf, dust):
it rides the waves and drifts a little with the wind. What falls faster goes
under and is gone. A river that slopes more than 0.6 m from end to end is met
only in shorter pieces.

A thing that gives off particles in many places, a grass fire, a wet roof, a
marching column, wants one emitter over a list of places, not a burst for each:
every living burst costs the renderer's thread time at each step, and a list
costs it nothing between changes.

```csharp
PresentationParticlePlace[] places = [.. burning.Select(of => new PresentationParticlePlace
{
    Position = of.At, HalfWidth = 0.3f, Weight = 1, Scale = of.Height,
})];
engine.Presentation.SetParticlePlaces(new(FireList, places)); // when it changes, and not each update
flames = engine.Presentation.CreateEmitter(flame with
{
    Places = FireList, ScaledByPlaces = true, RatePerSecond = 2.5f * places.Length,
});
```

- The list has a number of the product's own, not 0, and serves any emitters and
  bursts with that `Places`. Their rates and counts are of the whole list, and
  each particle is born at one place, as often as its `Weight` is of all the
  weights: `Anchor.Offset` and the `Motion`'s box from it, and up to `HalfWidth`
  to either side.
- With `ScaledByPlaces` a place's `Scale` makes the same thing larger: lengths by
  the scale, speeds and lifetimes by its root, as flames twice as high burn.
- `Wind` is the air's own at that place, in metres per second, beside the
  scene's; both by the emitter's share.
- A new list under the number replaces the old one. What lives goes on as it was
  born, so nothing jumps. An empty list takes it away, and nothing is born by it.
- `ShiftParticles` does not move a list: give it anew with the world's new origin.

A refused descriptor (a value that is not finite, a sprite that is not open)
raises a named
`EngineCallException`. Catching it lets
the callback continue and publish its other output. Letting an exception
escape faults the lifecycle (see
[Diagnosing native service refusals](csharp-product-project.md#diagnosing-native-service-refusals)).
All emitters and bursts share a retained budget of 262,144 particles; a valid
burst returns `Admitted`, `Clamped` or `Dropped` against it.

Particles are simulated on the graphics card, in steps of the Engine's update
time of at most a thirtieth of a second: each costs the processor nothing, and
nothing about them can be read back. What a burst does depends on its
descriptor and `Seed` alone. A stream is born evenly through each step and
along the way its anchor moved in it, so a fast emitter leaves a trail and not
clumps; hide an emitter (`Visible = false`) or stop it (rate 0) for one update
to move it without one. Alpha-blended billboards of one sprite draw far before
near; emitters of different sprites draw one after the other. A software
adapter holds 65,536 at most. `gpu.passes` times the simulation as
`particle-steps`, and what a view culls, sorts and lays out as
`particle-lists`.

The first time a game runs on a machine, and the first after a new graphics
driver, the driver still has to compile what draws particles. The renderer has
that done beside the game, after what the level itself draws with: it is ready
half a second after the whole level is there on a Radeon 8060S, two seconds
after on an RTX 3080. A burst from then on is as quick as any later one; one
before it can hold a frame, for over a second on the RTX 3080. So let a loading
screen stand that long over the drawn level the first time, or let the first
shots wait. Later starts find it all in the driver's cache.

Living particles are the renderer's, not part of the committed scene, and
cross with it as the [fog regions' cells](weather.md) do:
`engine.renderer.snapshot` writes them (`particles.json`, `particles.bin`) for
`rusty-scene-render` to go on from, and a renderer that replaces another
starts with the old one's.

A retained emitter (`CreateEmitter`, `UpdateEmitter`) spawns `RatePerSecond`
particles each second; a negative rate spawns nothing and warns. Rate 0
pauses
it: it keeps its handle and its `MaxParticles` reservation, spawns nothing, and
its live particles finish their lifetimes. `Visible = false` also stops it
spawning. Destroy it to give back its reservation. Creating an emitter or a
billboard with the `LogicalId` of a live one replaces it; a replaced emitter's
particles and reservation go with it.
The [packaged fixture](../fixtures/csharp-particle-emission/ParticleEmissionChecks.cs)
exercises caught refusals and descriptors drawn as given, followed by cube,
billboard and colliding debris admission in the same callback.

### Body sleep

An awake Dynamics body falls asleep once it has moved slower than a speed for
a time, and a sleeping body costs nothing until a contact, an impulse or a
moving body wakes it. `DynamicsBodyProperties.Sleep` sets both per body:

- `LinearSpeed`, in metres per second: the body may sleep below this speed,
  measured at its farthest point from its centre, so spinning counts too.
- `Seconds`: how long it must stay below that speed before it sleeps; a smaller body less long.

A value that is not positive keeps the solver's default, 0.1 m/s for 0.5 s;
`DynamicsSleepThresholds.Default` keeps both. Creation, `UpdateBody` and the
`Replace*Body` requests take them, and they last through `MoveBodyKinematic`
and `ReleaseBodyKinematic`. `UpdateBody` applies new values where the body is
and starts its stillness time again. Raised values settle a dropped item
sooner; they do not stop anything waking it. There is no angular value:
for a body with a collider the solver counts rotation only through the speed
of its farthest point.

A body created with `Sleeping: true` stays exactly where it was put, standing on
the ground or on others created asleep, until something wakes it. So a wall or a
heap that is there from the start is best created asleep: it costs nothing and
does not settle until it is hit, and carries its weight from the step it wakes in.
That also holds for one placed a little into the ground or into another, which is
pushed out when it wakes. Ground that comes or goes under it wakes it: where a scene of
cubes is edited, what lies within half a voxel of a changed cell, and of a smooth scene what
touches the part made anew. A voxel body that loses a few cells wakes when something touched
it at one of them, and wakes that too, or when it has come to weigh 2 % less since an edit
last woke it.
`Reset` is another matter: a body it moves asleep wakes
when it touches something new there.

Each body of a heap sleeps by itself (#12818), also beside others that are awake, but not on
one that is: what lies on an awake body stays awake with it. One smaller than a metre from
its middle to its farthest corner sleeps sooner than `Seconds` says, by the root of that size,
a chip of 10 cm after a third of the time, unless a force such as water's pulls at it. To
what is awake, a sleeping body is a wall until something wakes it:

- a push that could move it faster than `LinearSpeed`: a crate that hits it, but not a chip,
  and not again a push that it has just lain still under;
- the going of what carried it, or a load that changed by half its own weight and more;
- what it lies on, as that wakes, or a body it is joined to.

As a scale, pieces of 4 × 4 × 4 voxels falling into a heap, a step's middle and longest
time on a Ryzen 7 3700X (`voxel_body_costs`): 0.9 and 1.8 ms for 400, 1.7 and 4.9 for
1,000, 3.3 and 9.9 for 2,000. All of those 2,000 at rest take 0.04 ms.

Bodies that are joined, by joints or as a chain, sleep and wake together, and so does all
that touches a soft body.
Ragdoll bones and soft bodies keep the defaults; chain beads take their
chain's body properties.

### Bounded dynamics ropes

`Dynamics.SetFixedTether` and `SetBodyTether` attach a caller-selected ID to
world/body-local endpoints in one `DynamicsWorld`. Initial attachments outside
the maximum distance reject. Updating the same attachment changes its target;
its effective length approaches that target at the supplied rate. `ReadTether`
reports effective/target length, distance/slack, caught/taut state and a
sampled force proxy in N. `RemoveTether` returns a release receipt and
preserves body velocity. A removed body invalidates its attached tethers.

`CreateFixedChain` and `CreateBodyChain` own one anchored end and a series of
sphere beads; the final bead is free. Supply ordinary body properties and an
initial end position. Engine spaces the initial beads along that segment, or
lays the chain out straight toward an end beyond its total length, and creates
all bodies and links; a refused chain leaves none behind.
`ReadChainPoint` returns the anchor at index zero followed by bead centers in
order. `SetChainLength` distributes total length and reel rate evenly across
links. `RemoveChain` removes all its bodies and links; destroying a body anchor
invalidates and removes the chain. Adjacent bead contacts are suppressed.
Ordinary collision groups select nonadjacent self-collision; terrain collision
uses the same dynamics scene as other bodies. The segments between beads have
no collision geometry.

Defaults are four subdivisions and eight solver iterations per supplied tick,
for the bodies on ropes and joints and what they touch alone;
`ConfigureRopes` selects others (each at least one). `Dynamics.Step` reports
rope link/subdivision/iteration work over the requested ticks.
Higher counts cost more work; they do not create a new update clock. Preserve
ordinary body CCD/sleep policies. Fixed endpoints follow `WorldOrigin` rebasing.
Force readouts sample terminal solver-substep impulses, so they are not peak
catch loads or a breakage policy. See the [physics contract](rope-physics.md).

### Composing graphics

Use `context.Graphics` for resources and retained facts; `Appearance` names a
selected visual resource. `AppearanceFact` carries `ObjectId`,
`HasParentObject`, `ParentObjectId`, local `Transform`, `Appearance`, `Visible`,
and `Layer`. The Engine retains each object's last fact.

- `Graphics.PublishChanges(new(upserts, removals, attachments))` creates or
  updates the listed objects and removes the listed identities. Its cost follows
  the batch, not the world: objects not named are not examined. Each upsert is
  that object's complete fact. An unchanged upsert does nothing, and removing
  an absent object does nothing.
- `Graphics.PublishSnapshot(facts)` makes the facts the complete object set and
  removes every omitted object. It compares each fact with the retained one, so
  it still costs time per object. Use it when a product already rebuilds all
  its facts; publish moving objects with `PublishChanges`.

Either call may list parents and children in any order; the Engine checks the
hierarchy against the state after the whole batch and creates parents first.
A removed object's children must be removed or moved in the same batch. A
refused call changes nothing.

A name the Engine does not hold when a change is projected is not refused.
The renderer draws a fallback, and the call's names go to the diagnostics as
one `CSHARP_APPEARANCE_MISSING_REFERENCE` warning:
- a texture a material, sprite atlas or parts-rig page names samples white;
- a material a mesh slot or override names draws the lit fallback;
- a sprite naming an undefined atlas draws a white quad;
- a mesh or rig that is not defined draws nothing until it is;
- a fact naming an appearance the catalog does not hold leaves a new object
  out and a retained one as it was.

Names are looked up in the state after the whole change, so the order of
definitions within a call does not matter. An appearance's missing names are
noted once, and again only when what it misses changes, however often its
values change. A Deferred texture or mesh counts
as held from the call that opens it.

Releasing something another Engine object still uses goes ahead, with one
warning under the matching `*_IN_USE` code that names it and how many users
remain:
- a render resource (texture, shader, mesh, font and the like) that a
  material, appearance, atlas, rig, graph, billboard or emitter holds stays
  alive for them, and goes with the call that releases its last holder;
- a sprite atlas draws its sprites as white quads; their frame and read
  calls then refuse with `CSHARP_SPRITE_ATLAS_HANDLE`, and their playbacks
  stop advancing;
- a generated mesh's appearances draw nothing for it;
- a material's appearances, meshes, heightfields and water fields draw the
  lit fallback for it;
- a parts rig's appearances hold their last pose, and their play and drive
  calls refuse with `CSHARP_PARTS_RIG_RELEASED`;
- an animation graph's controllers keep running; reading a controller back
  refuses with `CSHARP_ANIMATION_GRAPH`;
- an appearance's animation instances, sprite playbacks and scatters keep
  their handles; their pose, playback control and frame selection calls
  refuse, a sprite playback stops advancing, and a scatter draws nothing
  for it;
- an audio clip's retained voices keep playing, and updates still move them
  and set their levels; playing the clip anew refuses;
- a sky panorama, moon, star or decal atlas texture goes from the sky in the
  call that releases it, even while something else still holds it;
- an appearance the published scene shows goes; its objects keep exactly
  what they showed until a fact names another appearance or the snapshot
  leaves them out. What it draws (its mesh or sprite, an animated mesh's
  joints, its materials and textures) stays held until the call in which no
  published object shows it. Meanwhile an animation instance on one of those
  objects plays on, and a `once` clip still completes; once no object shows
  it, the instance ends with its object, as for any object that leaves the
  scene.

What an animation instance holds is for the appearance it was made on: its
playback, pose controls, clip layers, ragdoll, severed parts, morph weights,
gaze and portrait, group tints, colour set and shader value. An object given
another appearance, another of the same mesh included, draws without them.
They apply again when the instance's appearance returns. A paused clip is then
held where it was paused, and a playing one starts again: at its last `Play`'s
start point or, resumed since, where it was resumed. To carry them onto
another appearance, make an instance on that one (`ReplaceInstance`) and set
them there.

A fact naming a released appearance is not refused. A new object is left
out, with the objects and lights it parents in that change, a retained one
keeps what it showed, and one `CSHARP_APPEARANCE_MISSING_REFERENCE` warning
names the object and appearance. A product that republishes the same fact every update is told
once, until the object names a live appearance or leaves the scene.

Releasing an animation instance a controller drives is still refused with
`CSHARP_ANIMATION_INSTANCE_IN_USE`.

Changing an appearance in place, such as its
materials or sprite frame, updates the objects showing it without republishing
them. `EntityGraphicsProjection` also accepts an optional parent `EntityId`.

A light created with `Graphics.CreateLight` and a parent object shows while
that object is in the published scene. Create it before or after the publish
that first shows its parent, in the same callback. A publish that removes the
parent takes the light out with it, and a later publish that brings the
parent back shows the light again. Dispose the light when the product is done
with it.

- Attached equipment: publish the actor and equipment as ordinary facts, with
  the equipment parent naming the actor. Product code selects equipment and
  local placement; Engine owns hierarchy and resource realization.
- Target indicators: compose child sprites/meshes with anchored billboards;
  choose depth-tested, occluded, or always-on-top layers through `Presentation`.
- Procedural effects: combine admitted meshes/materials with lights and
  retained emitters or explicit bursts. `Graphics.CreateMeshResource` also
  admits runtime-generated triangle streams as a disposable Engine resource.

`PrimitiveGeometry.Line` creates an ordinary retained line from local
`(0, 0, 0)` to `(0, 1, 0)`. Set its appearance translation to the first
endpoint, rotate local +Y toward the second, and scale Y by their distance.
Publish it as an ordinary appearance fact; Engine owns line realization and
cleanup.

### Colours

Every colour the Engine draws in the world is **linear**, drawn as given:
material `Color`, `TextureTint` and `EmissionColor`, primitive and static mesh
colours and `MeshMaterialFactors`, mesh and heightfield vertex colours, sprite
and sprite batch tints, light and hemisphere colours, the
background colour, fog, haze, clouds, volumetric fog and fog volumes,
precipitation, water, scatter tints, particle colour keys, tween tints and
offline capture backgrounds. A gradient between linear colours (a particle's
colour curve, a tween) blends in linear light.

Billboards, labels and meters are the exception: their colours are **sRGB**, as
in CSS, because they draw into an sRGB canvas. Textures carry their own space:
a colour texture opened as sRGB (the default) is decoded when drawn, and a data
texture (a normal map) is opened with `TextureColorSpace.Linear`.

A colour from a palette, a colour picker or a hex code is sRGB. Decode it with
`Color.FromSrgb(r, g, b, a)` or `Color.FromSrgbHex(0xRRGGBB)`; `ToSrgb()`
encodes a linear colour for a label, and `Color.SrgbToLinear` and
`LinearToSrgb` convert one channel. They use the transfer function the renderer
decodes textures with. Alpha is coverage in every space and is never encoded.
Each colour field's generated documentation names its space.

A material's surface is `Color × TextureTint × texture`, so one colour passed
as both `Color` and `TextureTint` is squared: give the colour once and leave
the tint white.

### Look and controller input

Look math is `Look.Integrate(request)` (and `Reset`, `Rebase`, `Diagnose`) in
the managed toolkit. Use `Look.IntegrateClamped` for interactive pointer/stick
input: it saturates large finite angular deltas at the configured limit so a
quick mouse turn does not throw out of the product update. It does not recheck
the configuration each call: check one with `Diagnose` where it is chosen
(`FpsInput` checks its tuning when constructed). `Integrate` rejects a delta
beyond that bound.

Controller sticks arrive as `ControllerAxis` physical input with the normalized
value in `ProductInputEvent.X`, in `[-1, 1]`. Analog buttons (including
standard-gamepad triggers) arrive independently as `ControllerButtonValue`,
with `X` in `[0, 1]`. A value past its range, and a direct `axis` claim
outside `[-1, 1]`, is saturated to it. `ControllerButton` carries digital
press/release edges. Products can map `controller-button-value:button-7` to
an `axis` intent for proportional right trigger input, just as
`controller-axis:axis-0` maps the left stick's X axis. The runtime retains
these scalar values between samples and clears them with the input lane.
Products own dead zones, movement meaning, and stick look speed;
integrate a held stick's angular rate over time (admitted simulation time, or
`HostElapsedSeconds` for look that ignores [gameplay time](#gameplay-time)),
rather than treating each input sample as a mouse displacement.

### Runtime-generated geometry

Ordinary `MaterialRequest` exposes opaque, mask/cutoff, and blend alpha modes,
and `Metalness` from 0 (the default, dielectric) to 1 (metal; more shades
as 1; see [the standard shader](materials-and-shaders.md#the-standard-shader)).
`NormalMap` names a tangent-space normal map (x right, y up the image, as
glTF stores them), and `NormalScale` scales its tilt. The texture must be
opened as data, with `TextureColorSpace.Linear`. A colour texture is refused
with `CSHARP_MATERIAL_NORMAL_MAP`. The map reads the base texture's uv. On a
voxel surface it repeats or follows the atlas region with the base texture,
and its tangent frame stays continuous across tile seams.
`TriplanarSharpness` (0, the default, for none) samples the base texture and
normal map from three axis planes blended by the surface normal instead of
the uv; see [textures on reconstructed
surfaces](smooth-voxel-surfaces.md#textures-on-reconstructed-surfaces).
`TextureScale` sets how often the base texture and its normal, emission and
occlusion maps repeat: per uv unit, or per mesh unit on the triplanar planes,
so materials sharing one retained mesh can repeat at different lengths. A zero component (the default)
repeats once. `TextureOffset` shifts the repeat, in repeats.
`StochasticTiling` (0, the default, for none) hides a repeating texture's
grid: the base texture and normal map are read as randomly offset and rotated
hexagonal tiles, about three per repeat, blended by weights raised to this
power (1 or more; 1 blends widely and softens the texture, around 4 to 8
keeps it crisp). It suits textures without a direction, such as rock, grass
or sand, and works on uv and triplanar materials. It costs three texture
samples per sample it replaces (nine per map under triplanar) and compiles a
[separate variant](materials-and-shaders.md#the-standard-shader).
`Shader` names a product shader opened from a `.wgsl` file (its keywords
chosen at open with `RenderResourceRequest.ShaderKeywords`), with four
parameter vectors and two textures of its own; see [product
shaders](materials-and-shaders.md#product-shaders).
`AuthoredMaterialAppearanceRequest.Shader` does the same for authored and
voxel materials.
Sprite requests accept a `SpriteMaterialDescriptor` for lighting, normal/depth
maps, alpha, shadow policy, and, for a blended sprite, `Blend`
(`SpriteBlendMode.Alpha`, the default, or `Additive`: the colour premultiplied
by its alpha and added to the frame, for glows) and `SoftnessMetres` (0, the
default, keeps the hard depth edge; above it the sprite fades out over that
many metres as it nears the opaque world behind it). A soft sprite draws after
the world's blended parts, in the particle pass, rather than sorted among
them, and needs its depth test on. `TintMask` (a texture resource; the zero
handle, the default, tints the whole sprite) limits where the tint's colour
applies: the colour is `texture.rgb * mix(1, tint.rgb, mask.a)`, with the mask
sampled at the colour texture's uv, so a mask has the layout and size of the
sprite's texture or atlas. The tint's alpha still multiplies everywhere, and a
tint channel above 1 brightens unclamped. Open the mask like any PNG texture;
its alpha reads the same in either colour space. The mask applies to sprites
from a texture or an atlas and to sprite batches. Sprites and atlases keep the
sampler selected when their texture was opened; the short constructors select
opaque mesh and unlit/blended sprite defaults, and the eight- and ten-argument
`SpriteMaterialDescriptor` constructors leave out the later fields. A lit
sprite placed with `SetSpriteViewport` faces the camera and takes the light at
its place in the view, a little in front of the eye, from the lights of its
layer: a `RenderLayer.Viewmodel` sprite takes the viewmodel lights, not the
world's, so a hand that should dim with the day needs a retained light in that
layer that the product dims.

`Graphics.CreateMeshResource(new MeshResourceCreateRequest(positions, normals,
uvs, colors, indices, groups, bindings))` copies ordinary managed arrays into
an immutable retained mesh. Positions/normals are `Vector3`; optional UVs are
`Vector2`; optional vertex colors are linear `Color` RGBA; indices are `uint`.
`MeshGroup` ranges tile the triangle index list, and `MeshMaterialBinding`
selects an existing Engine material for every used slot. Bounds are computed by
Rust. The mesh needs at least three vertices, matching normal and optional
UV/color/layer weight streams, complete triangles, and nonempty groups and
bindings.

The eighth stream, `LayerWeights` (a `Vector4` per vertex, each weight 0 to
1), gives each vertex the weights of a terrain layer material's first four
layers, or of the up to four its `LayerPalette` names of the material's 32
(`uint`s in the order of the weights), so slots bound to a
[`CreateTerrainLayerMaterial`](smooth-voxel-surfaces.md#blending-terrain-layers)
material blend their layers across the mesh as a voxel chunk does, by the
material's `Contrast`. Colours, if the mesh has them too, tint. The uvs
are the layers' tile coordinates (the layer materials are voxel surface
materials); a triplanar layer material projects the mesh's own positions, so
tiles of one ground placed at different origins line up only where the origin
is a whole number of texture repeats. A slot bound to an ordinary material
ignores the weights (its colours still tint), and a
[scattered](smooth-voxel-surfaces.md#scatter) copy draws its layer material's
base, layer 0, alone. Vertex
and index counts are stored as `u32`; there is no other size cap.
`GraphicsMeshLimits` describes only the managed span representation. Packed
mesh resources use `u32` byte lengths and offsets.

Create one or more appearances with `Graphics.CreateMeshAppearance(mesh)` and
publish ordinary `AppearanceFact` values. An appearance that no published fact
names defines its mesh but draws nothing, and nothing reports it: whichever
code creates an appearance, the code that publishes the facts must include it.
Existing static-mesh material
updates can override instance slots. Geometry is visual-only; C# still selects
any separate spatial mechanism its gameplay needs. To change geometry, admit a
new immutable resource and publish the replacement appearance. Product arrays
may be reused immediately after admission.

`Graphics.PartitionMesh(new MeshPartitionRequest(mesh, origin, cellSize))`
prepares spatial render sections from an existing inline mesh. Origin and
positive cell sizes are in mesh-local units. Whole triangles are assigned by
centroid to deterministic grid bins; attributes, winding and material slots
are preserved exactly, with shared vertices duplicated between sections.
Bounds enclose actual vertices, including triangles crossing a grid boundary.
This changes neither voxel extraction nor collision, and individual sections
are not closed solids.

The returned `MeshPartition` is disposable. `ReadMeshPartition(partition).PartCount`
is the stable slot count. `TakeMeshPartitionPart(new MeshPartitionPartRequest(partition,
index))` transfers each slot once into an ordinary owned `MeshResource`; create
and publish its appearance through the usual APIs. Disposing the partition frees
untaken sections; taken meshes remain independently owned. The source mesh may
be released after preparation or retained as the unchanged collision source.
Partitioning does not perform occlusion culling or promise fewer draw calls.

`Graphics.CreateFoliageMesh(FoliageMeshRequest.Middle(tree, leaves: 1))` makes
a lighter mesh of a plant's, for a middle level of detail, and
`FoliageMeshRequest.Shadow(tree, leaves: 1, cover: 0.4f)` an opaque one that
casts its shadow
([vegetation fields](vegetation-fields.md#lighter-meshes)). The result is an
ordinary owned `MeshResource` on the source's materials. With
`Deferred = true` it is made on workers and joins the call's preparation
batch; a plant the product ships has its lighter meshes made with its content
by `rusty asset lighten`.

`Graphics.CreateCubeMesh(new CubeMeshRequest(size, cellSize, foot, cells, materials))`
makes an ordinary owned `MeshResource` of a box of cubes, for a tree or a rock that
stands in many places, and with `Step` 2, 4 or 8 the lighter ones for farther
off ([trees of cubes](vegetation-fields.md#trees-of-cubes)). `Deferred` makes it
on a worker.

A generated level too big for one update builds its streams on the
[worker lane](world-streaming-contract.md#engine-call-affinity), then creates
and cuts its mesh off the update. `MeshResourceCreateRequest` with
`Deferred = true` still copies the streams in the call, but uploads the mesh on
the renderer's workers, joining the call's preparation batch as a deferred
content mesh does ([deferred textures and meshes](csharp-product-project.md#deferred-textures-and-meshes)).
`MeshPartitionRequest` with `Deferred: true` returns the partition at once and
cuts it on a worker (below normal priority on Windows and Linux) that keeps its own
reference to the source, so the source may be disposed in the same call; a
source made and disposed in one call is never uploaded. The cut joins the
call's preparation batch, and `ReadMeshPartition` says `Ready`, with its
`PartCount`, from the start of a later call that took the cut in. Until then
`TakeMeshPartitionPart` is refused. Parts taken from a deferred partition are
uploaded off the update too, in the batch of the call that takes them:

```csharp
// The update that takes the job's streams:
using (MeshResource whole = engine.Graphics.CreateMeshResource(streams.Request(material) with { Deferred = true }))
    partition = engine.Graphics.PartitionMesh(new MeshPartitionRequest(whole, origin, cellSize, Deferred: true));
// A later update, once ReadMeshPartition(partition).Ready: take the parts and
// create their appearances, then note the batch.
ulong batch = engine.Graphics.ReadResourcePreparation().LastBatch;
// Show the level once ReadResourcePreparation().CompletedBatch >= batch.
```

A deferred create still copies its streams in the call, about 70 ms for a
million faceted triangles. A level that big keeps every update short by
building its geometry in pieces, such as bands of rows, and creating and
cutting whole pieces until a few milliseconds of the update are spent, then
taking every part once all the cuts are ready.

A cut that fails (a zero cell size) counts in `FailedResources`, and
`ReadMeshPartition` then refuses with the reason. Disposing a partition still
being cut drops its parts when the cut ends. See the
[level build fixture](../fixtures/csharp-level-build/README.md).

Remove appearances from the published set before disposing them, then
dispose their mesh resource; one disposed while shown keeps its objects as
they were, with a `CSHARP_APPEARANCE_IN_USE` warning. Dispose bound materials after their resources and
appearances; one disposed earlier draws the lit fallback until they go. The Engine releases unused mesh definitions and GPU geometry.
See the [procedural mesh fixture](../fixtures/csharp-mesh-composition) for a
C# shockwave composed from these primitives.

### Retained camera composition

`CameraView` retains cameras, offscreen targets, and a complete typed
`CameraCompositionRequest`. A composition view selects a live camera, its
normalized viewport, ordering, and either the primary surface or one Engine
target. Presentations copy an offscreen target into a normalized primary
destination, so split-screen and an inset/rear view remain Engine-rendered.
Targets' GPU lifetime belongs to the renderer; C# must not use a target as an
arbitrary mesh texture. `SetActiveCamera` is the single-primary-view
convenience over this same retained composition. A perspective camera's
`ViewmodelFovYDegrees` (0, the default, for the camera's own field of view)
draws the viewmodel layer with a field of view of its own, so hands and a
weapon keep the narrower one first-person games give them while the world
keeps the player's. `SetBackdrop` links the `Backdrop` render layer to one camera's views or every
world view: each draws it behind its world from the view's own rotation and
field of view at a scaled place, as a "3D skybox" (see
[the backdrop](skies.md#the-backdrop)). Use `CameraViewports` for
ordinary full, split, and inset normalized rectangles. A composition with any
primary view owns the primary surface: the renderer draws no separate
default-camera pass, and area outside every primary view is left cleared.

### Views that follow the product UI

`CameraView.SetViewportAnchor(new(camera, "hero"))` makes the camera's
primary views follow the UI element the product UI anchors under the same
name with `context.viewport.anchor("hero", element)`. The shell reports the
element's rect on every layout change and the renderer draws the views there
at once, in stream and window output alike, with no product call: a resize
runs no product code. The camera keeps its own viewport while no page reports
the anchor, and again after `SetViewportAnchor(new(camera, ""))`. The
committed composition is unchanged, and the anchor survives later
compositions and camera updates. An element partly outside the presentation is
clipped to it.

`CameraView.ReadSurface()` reads the presentation surface viewports are
normalized to, as the page last reported it: its size in CSS and device pixels,
the device pixel ratio, the UI scale, and a `Revision` that changes with every
change, so Update notices a resize by comparing it. `Reported` is false until a
page reports. The UI sets the UI scale with `context.ui.setScale(scale)` (0.25
to 4) and reads it with `context.ui.scale()`; the document root's font size and
its `--rusty-ui-scale` property follow it, so rem-sized UI scales while layout
units keep their meaning. Streamed frames are output at device pixels (the
primary views draw at the render scale's fraction of that and are upscaled),
made smaller at the same aspect only when the GPU cannot draw or read back
that size.
`Watching` on the same readout says whether anyone watches the product now. It
is false only in stream output while no page pulls frames. It turns false
within 1.25 seconds of the last page leaving (a watching page starts a frame
request at least once a second, even while no frames change) and true as soon as a page asks
for a frame. In window output, and with no render output, it is always true.
The Engine keeps stepping either way; a product that should not play to an
empty room, such as one whose hunger or world clock runs on step time, holds
its own clock and rules while `Watching` is false. Live-debug commands and a
harness's input claim are not watchers. A lane that drives such a product
without a page runs `rusty dev --headless`, whose page watches, or gives the
product its own setting to ignore `Watching`.

`CameraView.ReadViewportAnchor(new("hero"))` reads the rect of the element
anchored under `"hero"` from the same report. The rect is normalized to the
surface with a bottom-left origin, like a camera viewport, and clipped to it.
Its `Revision` is the surface's, so it changes on a layout change that leaves
the surface size alone. `Width * CssWidth / (Height * CssHeight)` is the
anchored view's aspect. `Reported` is false, and the rect zero, while the page
reports no element under that name.
`RustyEngineProductPresentationAspectMinimum` and `...Maximum` (manifest
`renderer.presentationAspect`) keep the presentation within a width-to-height
range, letterboxed beyond it. See `fixtures/csharp-viewport-anchor`.

`SetBackgroundColor(new(new Color(r, g, b, 1)))` selects an opaque retained
viewport clear color and replaces any selected sky. `SetSkyBackground` replaces
that color with a retained panorama; `ClearSkyBackground` returns to the Engine
default. Products choose the color or resource while the Engine owns renderer
state and realization. `SetSkyBackgroundBlend` blends two retained panoramas
from a product-supplied value without rebuilding resources; see
[skies](skies.md#blend-authored-time-of-day-skies) for clock composition and voxel
direct-light sampling.

`UpdateCamera` applies immediately. Opt into render-time sampling with
`UpdateCameraSample(new CameraSampleRequest(camera, descriptor, sampleTimeSeconds,
delaySeconds, CameraInterpolation.Position, cut))`. Use the admitted simulation
facts for a monotonic sample timeline; a useful end-of-batch timestamp is
`(facts.SimulationStep + facts.AdmittedStepCount) * facts.FixedDeltaSeconds`.
`Position` interpolates translation while using the latest published orientation;
`Pose` also interpolates orientation, including explicit-basis roll. `Latest`
returns to immediate presentation. A one-step delay is a starting point, not an
Engine-wide policy. In position mode, look is still limited by its publication
cadence: this API does not predict input.

Pass `cut: 1` on teleports, origin rebases, and discontinuities; ordinary samples
use `cut: 0`. A cut, a sample time that does not advance, and an
interpolation-mode or delay change discard history. Republishing the same
sample adds nothing.
Missing samples hold the latest pose without extrapolation. If arrival time
advances more than the source timeline by twice the configured delay, the
sample resets the clock mapping, so a paused source clock cannot permanently
disable interpolation. The renderer keeps at most 64 recent samples per camera;
a delay requiring older history holds the oldest available pose. The renderer
maps the product timeline to its local clock; these times are not
cross-process latency measurements.

This is presentation only. Gameplay rays and selection continue to use the
product's authoritative camera. A delayed image may therefore differ from a
current gameplay hit, especially while moving close to objects. Products choose
whether this tradeoff is appropriate. The runtime's renderer readout reports
the cameras actually drawn separately from the authored `sourceCameras`.

### Sprite emission

`SpriteMaterialDescriptor.EmissionColor` (linear RGB) times `EmissionIntensity`
is light the sprite gives off, added after its lighting in every lighting
mode, so it stays bright in the dark. Intensity may exceed 1, which reaches
bloom and the tone operator as a material's emission does. It lights nothing
else: pair a retained point light for that. `EmissionMap` (a texture resource;
the zero handle, the default, emits over the whole sprite) says where and in
what colour: the emission multiplies `map.rgb * map.a`, so black and clear both
emit nothing. It is sampled at the colour texture's uv, so a map has the layout
and size of the sprite's texture or atlas and follows the frame under
`SpritePlayback`. Open it with the filter the art has, in the sRGB default. The
sprite's alpha still masks the emission, including the tint's alpha, while the
tint's colour leaves it alone. Emission applies to sprites from a texture or an
atlas and to sprite batches; the eight-, ten- and eleven-argument constructors
emit nothing.

`Graphics.SetSpriteEmission(new(appearance, intensity))` changes the intensity
of a retained sprite or sprite batch at the next publish without replacing it,
so a lamp goes out at dawn while its playback runs.

### Atlas sprite playback

`Graphics.CreateSpritePlayback` retains one admitted sequence for an
atlas-backed sprite. `SelectSpritePlaybackFrame` selects the start of an exact
sequence entry and atomically updates both the playback readout and rendered
sprite frame. It preserves stopped, playing, or paused state; a completed
one-shot becomes paused so it can resume from the selected entry. Selection
does not wrap an out-of-range index, change the current loop cycle, or report
marker crossings because it does not traverse time. A later
`AdvanceSpritePlayback` continues from the selected cursor through the ordinary
Engine-admitted update facts.

### Texture sampling

`Graphics.OpenResource(new RenderResourceRequest(path))` selects nearest
filtering and clamp wrapping for PNG textures. Ordinary tiled meshes can select
sampling explicitly:

```csharp
var texture = engine.Graphics.OpenResource(new RenderResourceRequest(
    "textures/stone.png", TextureFilter.Nearest, TextureWrap.Repeat));
```

`TextureFilter.Linear` and `TextureFilter.NearestMipmapped` are also
available. A fourth argument,
`TextureColorSpace.Linear`, opens a PNG as data rather than sRGB colour; normal
maps need it. The same PNG opened both ways is two retained textures. A linear texture gets a mip chain
at upload, built in linear light, and materials sample it trilinearly with
16× anisotropic filtering, so tiled surfaces do not speckle at distance. The
mip chain takes a third more memory and adds to the upload.
Voxel-surface tiling picks its level from the unwrapped tile coordinate,
clamped so an atlas region keeps at least 4×4 texels. Nearest textures stay
single-level, for pixel art seen up close. A `NearestMipmapped` texture gets
the same mip chain and magnifies nearest: crisp texels up close, blended
trilinearly at a distance. Anisotropic filtering needs linear magnification,
so it goes without, and surfaces seen at a grazing angle blur sooner than a
linear texture's. `AuthoredTextureFilter` offers the same three modes. Sky
panoramas, sprites and particles always sample the base level. GLB textures
magnify by their sampler's `magFilter` and read mipmaps when its `minFilter`
is a mipmap filter.
Sampling applies only to PNG resources. The same PNG can be selected with different samplers: pixel content
is shared, while each sampler has its own retained texture identity. Keep
sprite/atlas resources clamped unless their authored usage calls for something
else. A resource is identified by its content's SHA-256, so reopening the same
content hashes and reads nothing again; any path the content holds opens,
whatever characters it uses.

### Voxel scene presentation

`VoxelScenePresentation` projects the canonical `Spatial` session voxel scene
through the Engine renderer. Bind every currently used scene material slot to
a live `Appearance` material, retain the disposable projection, and call
`RefreshScene` after voxel edits, residency changes, or origin changes. A
refresh visits only the chunks whose meshes changed since the last
projection, however many edits and residency changes came between, so a
product may apply edits that need no same-frame visuals (regrowth, a fire's
write-back) and refresh once, later. It checks every chunk after a replaced
scene, a material change, an origin rebase, or more changes than the scene
has chunks. The readout says what the last projection did:
`ProjectedEveryChunk`, `ProjectedChunkCount`, `PublishedMeshCount`,
`CoarsePlannedCount`, `ProjectionMicroseconds` and the part of it spent
placing the presentation's scatters, `ScatterMicroseconds`. A refresh builds
no mesh: its cost follows the chunks that changed. While the viewer stands
still, level of detail and scatter are chosen again only for the changed
chunks. `ProjectSceneDirectional` and
`UpdateSceneDirectional` additionally accept sparse `SpatialFace` overrides;
omitted faces use the required base slot binding. On a reconstructed surface
the face is the polygon's box-projection face. `ReadMaterialMapping` returns
copied effective source-slot/face selections, material provenance values, and
renderer slots. A source slot the scene's chunks use without a binding has no
selection and no row: it draws with the renderer slot of the same number, or
the renderer's fallback colour, and the presentation publishes one
`CSHARP_VOXEL_SCENE_PRESENTATION_UNBOUND_SLOT` warning for it. The Engine keeps incremental renderer identity and owns all
generated mesh/frame work; C# receives only copied facts. `Clear` or disposal
removes the matching renderer objects. `SetLevelOfDetail` draws reconstructed
chunks beyond a distance from the primary camera from coarse meshes; the Engine
switches them as the camera moves, with no refresh call. Each update it
checks nothing while the camera and meshes stay put, and otherwise reads
chunks until one changes level. A product may change the distance whenever
its view changes
([distance level of detail](smooth-voxel-surfaces.md#distance-level-of-detail)).
Materials drawn as cubes have wider cubes far away without being asked, by how
small a cube may get on the screen
([scenes of cubes](smooth-voxel-surfaces.md#scenes-of-cubes)).
`SpatialSessionConfig.VoxelSurfaceMode` selects how the session's voxels are
drawn; `Voxel.ConfigureMaterialSurfaces` changes it, and each material's own
mode and character, later. See
[smooth voxel surfaces and densities](smooth-voxel-surfaces.md).

### Voxel material collision

Immediately after creating a Spatial session, call
`Voxel.ConfigureMaterialCollision(new(session, declarations))` with
`VoxelMaterialCollision(slot, collidable)` values from the product's material
definitions. Unlisted slots collide, which is the default occupied-cell
behavior, and a slot listed twice takes its last declaration. Configuring again
later replaces the declarations and updates collision for the whole scene.

A false declaration keeps the canonical voxel, material, and visual mesh while
excluding that slot from collision and navigation. Rays, sweeps, and character
steps therefore pass through water and reach solid ground below it. The session
retains the declarations through edits, residency and origin rebases.

Collision has no dependency on Graphics resources or a browser. Authored
`Solid`, `Collidable`, and `Occludes` metadata on a rendered material alone
does not configure a Spatial session: pass the same product-owned
`Collidable` and `Occludes` values to Voxel. See
`fixtures/csharp-voxel-collision` for a packaged water-over-floor and
multi-cell update-loop exercise.

### Voxel material occlusion

`Voxel.ConfigureMaterialOcclusion(new(session, declarations))` takes
`VoxelMaterialOcclusion(slot, occludes)` values. Unlisted slots occlude. A
cube face next to a non-occluding slot, such as water, glass or leaves, is
drawn, so a riverbed shows through the water above it. Two voxels of the
same non-occluding slot still hide their shared face, so a water volume
draws only its outer surface. A voxel scene presentation draws the faces of
a non-occluding slot whose material is `Water` from both sides, so that
surface is seen from inside the water as well as from above. Any other
material draws them as its `DoubleSided` says: leave it off for glass, whose
panes have a face on each side already. Configuring again
replaces the declarations and remeshes every chunk; the session keeps them
through edits, residency, surface-mode changes and origin rebases.

A reconstructed (marching-cubes or dual-contoured) material meets a
different non-occluding material as it meets empty space, and a
non-occluding reconstructed material draws only its surface against empty
space and other non-occluding materials. Collision follows the drawn
surface under passable water too. A cube-mode non-occluding material (grid
water on dual-contoured ground) draws no face against a reconstructed
neighbour whose cells around that face are all solid or the same material,
such as a lake bed: the bed's surface stands in for it rather than fighting
it in depth. Where any of those cells is air or another see-through
material, as along a shore, the face stays, since a Smooth or Sharp bank
rounds away from it there. A dual-contoured Blocky bank without roughness is
its block exactly, so it stands in for the face everywhere; a marching-cubes
bank interpolates its surface whatever its placement, so it keeps the shore
face.

A multi-cell edit may legitimately fill the space occupied by a character.
The edit and character step are separate operations. If bounded penetration
recovery cannot find a valid contact result, `Spatial.ProposeCharacterStep`
throws an `EngineCallException` carrying the native reason (for example
`unresolved-character-controller-penetration`, including remaining depth).
The product decides whether to prevent such edits, relocate the actor, or
otherwise handle the rejected motion. Edit batches have no cell-count limit;
the fixture exercises 64-cell batches and subsequent updates.

### Voxel scene material palettes and atlases

A `GreedyCubes` scene can bind materials from multiple authored voxel atlases,
including distinct atlases over the same texture. Atlas identity, region,
texture and alpha mode belong to each material; there is no scene-wide atlas.
Create each material with `Graphics.CreateAuthoredMaterial` and its selected
texture resource, then bind its source slot through `VoxelScenePresentation`.
`AuthoredMaterialAppearanceRequest.NormalMap` adds a normal map opened with
`TextureColorSpace.Linear`. It repeats with the material's tiling, or
shares an atlas material's region layout, so an atlas normal map matches its
colour atlas texel for texel. `TriplanarSharpness` blends the material's
texture from three planes on smooth surfaces
([textures on reconstructed surfaces](smooth-voxel-surfaces.md#textures-on-reconstructed-surfaces)).
`Graphics.CreateTerrainLayerMaterial` blends up to 32 such materials, the
four heaviest at each pixel, each in its own colour and roughness, by
`Voxel.ConfigureTerrainLayers` weights, which can map several slots to one
layer
([blending terrain layers](smooth-voxel-surfaces.md#blending-terrain-layers)).
An atlas reference must keep the catalog's pinned version/hash. Structural
class does not select a scene atlas or replace canonical voxel state.

Base bindings should cover every source slot the scene's chunks use; a slot
bound twice takes its last binding, as does a repeated face override. A slot
without a binding draws with the renderer slot of the same number, or the
renderer's fallback colour when that has no material. The retained palette
may also contain slots not currently meshed, so adding/removing voxels or
streaming chunks does not require trimming the palette. Face overrides require
a corresponding base binding, even when that slot is currently absent. `RefreshScene` uses the
retained palette; use `UpdateSceneDirectional` when adding a
new material binding. `MaterialCount` counts the retained base palette,
including currently unused slots.

Source slots are unsigned 16-bit identities (0–65,535); base and face bindings
share 65,536 renderer slots across retained voxel presentations. Out-of-range
source bindings name the slot, material handle and limit; renderer-slot
exhaustion names the binding and total capacity in the typed operation
diagnostic. The [sixteen-material fixture](../fixtures/csharp-voxel-capacity)
loads one atlas, renders sixteen base materials in one scene, rejects source
slot 65,536 and successfully refreshes afterward.

Projection, refresh and material-update failures throw `EngineCallException`.
Inspect `Service`, `Operation` and `Diagnostics.Span` for the Engine code and
message (for example, the missing source slots), rather than just the numeric
status. A caught binding rejection leaves the existing projection usable.
The packaged [two-atlas fixture](../fixtures/csharp-voxel-atlases) exercises
solid/decorative and opaque/blend materials, unused palette entries, and caught
rejections followed by successful refreshes.

### Spatial navigation

`Spatial.EvaluateNavigationStep` evaluates one bounded planar-navigation step
against the retained session projection and returns the typed outcome, next
waypoint and path cell, and the whole path it follows in `Path`. It does not
change revisions, projections or other session state. The path requests
(`RequestNavigationPath`, `RequestWeightedNavigationPath` and their volumetric
forms) also return their cells in `Path`; the session keeps no path of its own,
so a product that needs a path later keeps the one it was given.
`Spatial.EvaluateNavigationWaypoint` takes the same request and answers the same
step without `Path` and `Edges`, only how many cells the path has (`PathCells`).
It allocates nothing whatever the route's length, so prefer it for movers that
ask every step and only follow `NextWaypoint`.

Volumetric navigation is keyed by voxel coordinates and the resident voxel
source, not by planar `NavProjection` membership. Its overlay takes
allowed/cost records, a zero cost included; omitted cells remain allowed at
unit cost, while the volumetric query still owns occupancy, agent-volume,
neighbors, budget, and deterministic ordering. Replacement and weighted-query
receipts expose the volumetric source hash (the voxel scene's maintained
solid-voxel identity) so callers can identify the facts used without treating
a surface projection hash as authoritative.

`Spatial.ReplaceCollisionNavigation` derives and retains a planar projection
from the session's current Engine collision scene. The request supplies a
finite volume between the corners `WorldMin` and `WorldMax`, in either order,
and a `CollisionNavigationConfig`; it never supplies geometry. The Engine samples voxel and retained static-mesh collision
for support and headroom, preserves supported elevations, and checks a
standing capsule at each cell's support. A support stands at its cell's centre
unless a crossing of the cell along X or Z, above the step height, is blocked
there and clear beside it, as at a door jamb: then it stands across from the
centre (up to three eighths of a cell) in the middle of the clear crossings, so
the supports before, in and after an opening narrower than two cells line up
through it. A 1 m doorway on 1 m cells routes a 0.3 m body wherever it sits.
`NextWaypoint`, `Nearest` and `Start` stand on the support, off the centre where it
is. Directed connections between supported cells use the character collision
capsule casts and step solver: a traversable floor lip can connect without admitting a thin separating wall or insufficient
headroom. Path, weighted-path and navigation-step queries apply these edge
checks alongside product traversal overlays. This is a bounded route
suggestion only: normal character collision and controls remain the authority
for physical movement. Doors that shut ([below](#doors)), hazards, and cells some agents
may not enter belong in the planar traversal overlay: as boxes that stay under the
grid's id whatever is laid there later (`SetNavigationAreas`,
[an example](crowds.md#doors-and-narrow-places)), or as cells of the grid that is there
(`ReplaceNavigationTraversal`). Every query keeps out of what the overlay closes.
A step (`NavigationStepRequest`) or planar path request (`NavigationPathRequest`,
`NavigationWeightedPathRequest`) can name `Dear` and `Closed` navigation areas in
`IgnoredAreas` that do not count for that search; other areas on the same cells and
`Solid` areas still apply, and leaving `IgnoredAreas` empty costs nothing more.
`RequestNavigationPath` takes the fewest steps whatever open cells cost;
read-only evaluation honors their costs too:
while an allowed cell has a `TraversalCost` above one, a step follows the
cheapest route `RequestWeightedNavigationPath` finds, `JumpCost` included, and
otherwise the shortest. The cheapest route can take a search over many more
cells, so allow for that in `MaxVisited` on a grid with costly cells.

An agent may be wider than a cell: every check is its capsule's own, so a cell
is walkable only where the whole body fits, and a 2 m body routes on 1 m cells
through a 2.5 m gap and not a 1.4 m one. A support moves at most three eighths
of a cell to line up with an opening, so a gap with little to spare and centred
on the boundary between two columns can be refused. That errs towards no route,
never a route the body does not fit; a finer `CellSize` finds it.

#### Several agent sizes

A session holds one collision-derived grid per `GridId`, for agents of different
sizes. `ReplaceCollisionNavigation` replaces only its own grid, and each grid
keeps its own columns, so publishing several over a box that moved derives only
each one's new columns. Every query names its grid: step and path requests,
overlays, `ReadNavigationProjection` and the explanations take a trailing
`GridId`. A request naming none reads the grid published last, so a product with
one grid never names it, and a product with several must, or a later publication
changes what it reads. `ClearNavigation` with a `GridId` clears that grid, and
when it was the one published last the highest left takes its place; without
one it clears them all. `ReadNavigationGrids` lists what the session holds: each
grid's kind, cells, agent, and the columns it covers. A crawler's
[surface grid](surface-crawlers.md#navigation) stands beside them on its own
id, listed as `CollisionSurface`, and so does each grid of
[a product's own cells](#a-products-own-cells). `ReplaceVoxelNavigation` alone
holds a session by itself: it replaces every grid, and any other grid then
replaces it. A
[composition of placed artifacts](#placed-artifacts-side-by-side) stands
beside collision-derived grids on other ids: placing or removing artifacts
leaves them and their deferred derivations, and publishing one leaves the
composition. A walker uses the composition's grid where it covers its start
and a collision-derived grid elsewhere, such as one derived over a
heightfield collider in a box that moves with the player.

#### A product's own cells

`Spatial.ReplaceNavigation` lays a grid of cells the product names itself, for
ground that has no collision to derive it from: coarse land for travel on a map,
or a board. It replaces only the grid under its own `GridId`, so walkers, wagons
and boats each keep theirs in one session. `PlanarNavConfig.Steps` says where a
step leads:

| `NavigationSteps` | A step leads |
|---|---|
| `Straight` (default) | to the four cells beside one, up to `MaxStepCells` levels up or down |
| `Diagonal` | also across its corners, where both cells beside the corner are open and within a step: never over the corner of a cell that is missing or closed |
| `Edges` | only along the request's `Edges` |

An edge leads one way, from a cell to one beside it, across its corner, above or
below it, or any distance away, and may have an `ExtraCost`. Edges say what cells alone cannot: a
drop that is not climbed back, a river between two cells side by side, the
bridge over it, and the way under that bridge, whose cell has another `Y`.

```csharp
var land = new PlanarNavConfig(WagonGrid, CellSize, chunkSize: 16, maxStepCells: 0, NavigationSteps.Edges);
engine.Spatial.ReplaceNavigation(new(session, land, cells, edges));
```

Give each cell its cost with `ReplaceNavigationTraversal` afterwards, and route with
`RequestWeightedNavigationPath`. A diagonal step there costs 1.41 times what the
cell it enters does, rounded down, so give open ground a cost of ten or more: at
one, a diagonal costs the same as a straight step. `RequestNavigationPath` counts
steps, and a diagonal is one.

What ground costs belongs on its cells, and `ExtraCost` on the few edges that
differ, such as a ford or a climb. 256 by 256 cells with every edge given took
12 ms to lay, 112 ms with an extra cost on each of them, and a route across
0.04 and 24 ms (Ryzen 7 8845HS).

Laying the grid labels which cells are joined, so a goal nothing leads to is
answered at once, as [below](#why-navigation-hangs-up). A crowd walks such a
grid too, but only its edges to neighbours.

#### Collision navigation options

Start from `Spatial.DefaultCollisionNavigationConfig()` and change one option
at a time with `with`:

| Option | Meaning | Default |
|---|---|---|
| `GridId`, `CellSize`, `ChunkSize`, `MaximumCells` | The world-aligned grid and the most X/Z columns one publication may cover. | 1, 1 m, 16, 65,536 |
| `Character` | The body navigation stands and moves with. Pass the `CharacterControllerConfig` the product's character uses: `Shape` radius, standing height and contact skin; `Surface` maximum slope, maximum step height (metres up), minimum step width and floor snap; `Recovery` tolerances. | `DefaultCharacterControllerConfig()` |
| `MaximumDrop` | Farthest a one-way downward edge falls, in metres. | The default step height |
| `LevelHeight` | How high one level of cells is (`Y`), in metres. Two floors over one another that are less than a level apart can fall in one cell, and the lower is then left out: cells wider than a bridge is high need lower levels. | 0 (`CellSize`) |
| `VerticalSearchCells` | How many cell levels up or down a neighbouring support is searched for. The step height and drop decide which of those are edges; raise this with them, since a support beyond it is never a neighbour. | 1 |
| `SupportsPerColumn` | Surfaces sampled per X/Z column, top down. A deeper layer is unknown, not walkable. | 8 |
| `DiagonalNeighbors` | Also connect diagonal neighbours. A diagonal is one path step, as an orthogonal one is. | off |
| `SnapAbove`, `SnapBelow` | How far a query point may lie above or below a support and still stand on it. | 0.101 m |
| `SnapAcross` | How far beyond the footprint of the cell containing a query point a support may be taken from. | 0 (that cell only) |

Each X/Z column is sampled down through solid as well as air,
so floors inside an enclosed volume (rooms stacked in rock) are found. On a
slope the capsule's feet rest above the surface, by `(radius + skin) × (1/cos
θ − 1)`, so any slope up to the maximum is a support. A riser up to the step
height is climbed when the headroom above it fits the body, as the character
controller climbs it. On cells narrower than the body, one beside a riser
stands on the riser's edge, higher than its floor. A slope up to the maximum is walked up and down whatever
the step height and drop: an edge steeper than a step or longer than a drop is
admitted when the ground between rises or falls no more than such a slope over
any short stretch, so a riser or a cliff of the same grade is still refused. A
level edge whose straight move catches a bump on a rough floor is walked the
same way.

#### Why navigation hangs up

To see why, ask it:

- `ExplainCollisionNavigationColumn(session, x, z)` samples one column again
  against current collision with the published configuration. Each sample is
  a surface the downward casts hit, with its height, normal, the height the feet
  would stand at (`StandingY`), its cell, and an outcome: `Support`, `TooSteep`,
  `CapsuleOverlap` (with the collision chunk or static-mesh instance and the
  contact point), or `SameCell` (a higher support holds that cell). No samples
  means nothing was hit; `BudgetExhausted` means a surface remains below the
  last one sampled. For a `Support`, `Stand` is the place in the cell where a body's
  feet stand, off the cell's middle and aside of a solid area where they have to
  be. A product that keeps a route goes by the `Stand` of each cell of its `Path`.
  Columns and cells are numbered as in a publication now: after a world-origin
  commit that moved local coordinates by a whole number of cells, add those to a
  route's cells.
- `ExplainCollisionNavigationEdge(session, from, to)` evaluates one directed
  edge: `Traversable`, `FromNotSupport`, `ToNotSupport`, `NotNeighbor`,
  `RiseOverStep`, `DropOverMaximum`, `StartOverlap`, `EndOverlap`,
  `HorizontalSweepBlocked`, `DescentBlocked` or `StepManeuverFailed` (or,
  with jumps on, `JumpTraversable`, `RiseOverJump`, `JumpHeadroomBlocked`,
  `JumpArcBlocked` or `GapTooWide`), with both support heights, whether
  the installed navigation holds the edge (`Admitted`) and whether areas and listed
  cells leave it open (`Allowed`).
- A `NoPath` step result carries `Visited`, the cells the search expanded,
  and the cell it reached nearest the goal (`NearestCell`, standing at
  `Nearest`). A publication labels its cells by connected component: cells
  joined by admitted edges in either direction share a label, so a goal with
  another label than the start has no path either way, and `EvaluateNavigationStep`,
  `RequestNavigationPath` and `RequestWeightedNavigationPath` answer `NoPath`
  without a search, `Visited` zero, with the start's component's cell nearest
  the goal. Where the component holds one-way edges, that cell can lie past a
  drop the start cannot climb back up. While traversal cells or an area close
  any cell or step of the grid, `EvaluateNavigationStep`,
  `EvaluateNavigationWaypoint` and `RequestNavigationPath` do search then, so the nearest cell is one the
  start can walk to, on its own side of a shut door. A goal with the same label
  leaves the search to decide: a one-way drop joins the cells above and below,
  and closed cells take no part in the labels, so a query that fails only
  because of a one-way edge or a closed cell still searches.

Use the live foot position for `EvaluateNavigationStep` so it can reconcile to
the nearest retained support (see below).

**Jumps.** Navigation walks by default. Two configuration switches add jump
edges, using the body's own jump from a standstill at the start's column
centre: it leaves the ground at `Character.Vertical.JumpSpeed`, capped at
`TerminalRiseSpeed`, under `Gravity`, peaking `speed² / 2 Gravity` above the
start, and falls back no faster than `TerminalFallSpeed`. It lands as it
falls to the target, or to `Surface.FloorSnapDistance` above it when falling
no faster than `FloorSnapSpeedLimit`. It holds toward the target as late as
still lands it there, gaining speed as the controller does in the air,
`Air.Acceleration × LateralControl × wish` each second, where the wish is
`Ground.ForwardSpeed` capped by `Air.WishSpeedCap`, up to `Air.MaximumSpeed`
(`Air.Drag` is not modelled). Where that would bring it back down on the
start or another floor first, as on a long drop, it holds toward the target
as late as avoids that, landing past the target's centre but on it; with
neither, the jump is `JumpArcBlocked`. A mover that stops at the start's
centre, jumps and holds toward the target from that moment until it lands
makes the jump.

- Drops below the step height and `JumpLedges` reach past the columns beside a ledge in
  which the body has no room to stand, up to its radius and a cell, over columns that
  hold no support near the start's level.
- `JumpLedges` connects a neighbour too high to step onto when the capsule can
  rise straight up to the peak (`JumpHeadroomBlocked` otherwise) and sweep
  clear over to it (`JumpArcBlocked`). The rise must stay below the peak less
  the contact skin and recovery nudge (`RiseOverJump`).
- `JumpGapCells` connects a support straight along X or Z, and with
  `DiagonalNeighbors` also diagonally, across up to that many columns. Those
  columns must hold no support within `VerticalSearchCells` of the start, and
  the jump must carry the distance (`GapTooWide`), sweep clear
  (`JumpArcBlocked`), and land no farther down than `MaximumDrop`.
- Path, weighted path and step results list each path cell's `Edges` (`Walk`,
  `Drop` for a fall below the step height, or `Jump`). A step result's
  `NextEdgeKind` tells a mover to jump now, and `NextJumpDeparture` is how
  many seconds after jumping it starts holding toward the next path cell.
- A weighted path pays `JumpCost` (default 4) on top of a jump's destination
  cost, so it prefers a walk unless the detour is longer.

Republishing is incremental. The session keeps the previous collision-derived
publication's columns and connections, and a new one derives only the X/Z
columns that are new to the box or lie within one cell of collision that
changed since: voxel edits, voxel chunk residency and static meshes that come,
move or go record where they changed, however many they are, and a world-origin
rebase by a whole number of cells moves the kept columns with the grid. A static
mesh that stands where it stood under another instance id is no change. Any other
collision
change (such as collidable materials), a different policy, or a different
`WorldMin.Y`/`WorldMax.Y` derives the whole box. So keep the vertical range
fixed, or snap it to a coarse step, when the box follows a moving point. The
receipt's `DerivedColumnCount` and `ReusedColumnCount` show which path ran;
the result is the same as a full derivation. A republish updates the installed
navigation in place, so its cost follows the derived columns and their
neighbours, not the box: a door that shuts costs as much in a box of 74,000
columns as in one of 400, about 0.15 ms, and a publication that derives nothing
costs microseconds, or, just after the world's origin moved, about 0.1 µs a cell.
One change does cost by the box, about 0.03 µs a cell: closing the only way
between two large parts, or one with a long way round.

`ReadCollisionNavigation(session, gridId).ChangedColumnCount` says whether a
grid is out of date: how many columns of its box publishing it again would
derive. Digging, building, voxel chunks that come or go and static meshes count
where they are in the box or within about a cell of it, and nothing that
happens elsewhere does; nor does a move of the world's origin by whole cells. A
deferred voxel or collision change counts once it has installed. A change that
lies nowhere in particular, such as other collidable materials, counts every
column. While a deferred derivation is pending the count is of what changed
since that one was asked for. Reading it costs microseconds however large the
grid is, so a game may ask every update.

A game that keeps what `ExplainCollisionNavigationColumn` told it asks after each
publication which columns to forget:

```csharp
CollisionNavigationChangesResult changes = engine.Spatial.ReadCollisionNavigationChanges(
    new(session, known, config.GridId));      // known: the NavigationRevision it last kept columns of
if (changes.Everything) columns.Clear();
else foreach (NavigationColumn column in changes.Columns.Span) columns.Remove((column.X, column.Z));
known = changes.NavigationRevision;
```

It names each column that collision changed near, and those that came into the
box or left it, whether the publication was deferred or not, and none where
nothing changed. What was told of any other column in the box still holds, also
if it was asked for between a change and the publication. A column outside the
box is answered from the scene as it is and never named when it changes, so
forget those at each publication. `Everything` answers a revision that is not of
the publication just before, a move of the world's origin, and whatever derives
the whole box. Areas and traversal cells are not collision: the game set those
itself. The answer is kept with the grid, so asking costs by the columns named.

The receipt also reports the cost: `EdgeTestCount` is the support-to-support
edges tested with capsule casts (edges between kept columns are kept), and `DerivationMicroseconds` the time the
publication took. Columns and edges are derived across the machine's cores.
`ComponentCount` is how many connected components the cells form (see the
`NoPath` step result above); a high count on rough terrain means a fragmented
box, where many goals are unreachable.
A first derivation of a street of walls and houses took 4 to 6 µs of one core
for each column. Ground that rises and falls costs more, as every edge that goes
up runs through the step solver: about three times that over smooth hills, and
up to eight times over rough reconstructed surfaces.

#### Doors

A shut leaf is a solid area: `NavigationArea.Solid(id, min, max, turn)`, a box turned
about the vertical through its middle.

```csharp
engine.Spatial.SetNavigationArea(session, NavigationArea.Solid(Door, low, high, turn), gridId);  // shut
engine.Spatial.RemoveNavigationAreas(session, new[] { Door }, gridId);                           // open
```

It closes what the leaf would close as collision, for the body the grid was derived
for: cells in which that body cannot stand clear of it, and the steps and jumps that
would go through it between two cells which stay open. In a cell that stays open the
body may have to stand aside of the leaf, and `NextWaypoint` and `Start` do. A box no higher than
the body's step is stepped over. An area opens nothing: a floor on top of it is no new
cell. The whole cells a `Closed` box takes would close ground beside a thin leaf where a
body fits.

No collision is made and no grid derived. Only the cells and steps within about a cell of
the box are looked at, in the call that sets it. Shutting a doorway of 1.5 m took 0.07 ms on
cells of 0.5 m and 0.17 ms on cells of 0.25 m, 0.15 and 0.25 ms with a leaf that stands at
an angle to the grid, and opening it 0.01 ms, on a 16-core machine. It is the same however
large the grid. A box set again where it is costs nothing. The areas of a grid that is
replaced are looked at once more, by the worker if the replacement is `Deferred`.

A route from or to a cell that a solid area closes gets the answer it gets for a `Closed`
one: `StartBlocked` or `GoalBlocked`. In a crowd, who stands there walks out to the
nearest open cell, and who is sent there stops at it.

Areas belong to a grid's id, so a door only some agents may pass is one on the grid of the
others. They stop no body and no ray: that is for the door's own collider. Without one,
the same box keeps out [light that is sampled](lighting.md#many-points-at-once-past-shut-doors)
and [sound](recorded-audio.md#doors).

The leaf can be static collision of the session instead, with the grid published again:

```csharp
// Shut: one box, as a static mesh the size of the leaf.
engine.Spatial.ApplyCollisionResidency(new(session, leafAsset, leafVertices, leafTriangles, leafInstance, default, default));
engine.Spatial.ReplaceCollisionNavigation(new(session, worldMin, worldMax, config));
// Open: the same with nothing added and the instance's id removed.
```

The grid is then the same, and bodies and rays meet the leaf as they do a wall. Each
publication derives only the columns within about a cell of the leaf: a 1.4 m door on a
30 m square box took 1 to 3 ms on a 16-core machine, and 3 to 7 ms among 2,000 other
colliders. So change every door that moves in an update first, then publish each grid
once, not `Deferred`, over the box it already covers. If a deferred derivation of that
grid is running, wait until it installs, since publishing drops it. Take the leaf out as
the door starts to open, and make it a little thinner than the door if a ray must meet
the door's own collider first.

#### Deriving a grid off the update

A large grid can take an update hundreds of milliseconds. With `Deferred` set,
`ReplaceCollisionNavigation` checks the request (region, budget, configuration)
and returns at once; an Engine worker derives the grid from the session's
collision as it is at the call, then labels and hashes it. It does not wait
for deferred collision batches or include them: to derive over a batch, wait
until `ReadCollisionResidency` reports it complete, then make the call.

```csharp
engine.Spatial.ReplaceCollisionNavigation(new(session, worldMin, worldMax, config) with { Deferred = true });
// Later, in any call:
CollisionNavigationReadout grid = engine.Spatial.ReadCollisionNavigation(new(session, config.GridId));
if (!grid.Pending) { /* grid.Installed is the publication's receipt */ }
```

- **Readiness.** The receipt says `Pending`, with every count 0. The grid
  installs at the start of the first Engine call into the product after the
  worker is done, under a new navigation revision and as the grid published
  last, as a synchronous publication would. Until then the grid's previous
  publication, or none, answers every query and explanation.
  `ReadCollisionNavigation` names the grid by its `GridId` and reports
  `Pending` while a derivation runs or waits to install, and `Installed`, the
  receipt of the collision-derived publication the grid holds now (all 0 when
  it holds none). A deferred one's `DerivationMicroseconds` is the worker's
  time.
- **Refusals.** A derivation that fails on the worker changes nothing; the
  readout's `Refused` says so until the grid is published again, and the host
  log names why.
- **Dropped.** Disposing the session, publishing or clearing the grid again,
  laying another grid under its id (`ReplaceNavigation`, content navigation),
  replacing every grid (`ReplaceVoxelNavigation`, `ClearNavigation` without a
  grid) or a world-origin rebase drops
  a derivation still running: the worker stops within a few columns and the
  readout reports the grid as the drop left it.
- **Collision edits** while it derives are recorded, so the next publication
  re-derives the columns near them. The worker reads the scene as it was, so
  the first edit made while it does copies the session's collision once:
  static-mesh shapes are shared, but voxel cells are copied, a few
  milliseconds per hundred thousand solid voxels.
- **Cost.** A deferred derivation derives every column, not only those a
  previous publication could lend, so republishing a small change is cheaper
  synchronous. Its worker uses one thread for every four cores the machine
  has (at least one), so the update, the renderer and the window keep their
  cores and the derivation takes longer.

### Collision navigation coordinates

`ReplaceCollisionNavigation` uses a **world-aligned grid with origin (0, 0, 0)**
in the session's coordinate frame at publication. `WorldMin` and `WorldMax`
select where collision is sampled; they do not translate the grid. `ChunkSize`
groups cells and `GridId` identifies the grid; neither changes its origin.
`RequestNavigationPath`, `RequestWeightedNavigationPath`, traversal cells and
returned path cells use these same signed coordinates. Every navigation source
(`ReplaceNavigation`, `ReplaceVoxelNavigation`, `ReplaceCollisionNavigation` and
a content artifact's navigation) keeps its grid this way, and a
`WorldOrigin.Commit` moves the installed grid with the world as it moves
collision, whether or not the move is a whole number of cells. Its cells, supports, traversal
overlays and connections are unchanged; positions, both those a query accepts
and the waypoints and nearest positions it returns, are in the current local
frame. So after commits whose receipts moved local coordinates by a total `d`
(origin before minus origin after, summed), the cell holding local position
`p` is the one that held `p - d` at publication. A later publication, or a
content artifact replaced after the commit, starts again at (0, 0, 0) in the
current frame.

For cell size `s` and level height `h` (`LevelHeight`, or `s` where that is 0),
a retained support at world position `(x, supportY, z)` in the publication's
frame has:

```text
cell.X = floor(x / s)
cell.Y = floor(supportY / h)
cell.Z = floor(z / s)
```

Use mathematical floor, including for negative values. The level is the
**collision surface's support height** (on a slope, the height the feet stand
at), not the occupied floor voxel's index,
agent center, height above `WorldMin`, or a layer ordinal. For example, with
`s = h = 0.5`, support `(-10.25, -2.0, 17.75)` maps to `(-21, -4, 35)` regardless
of the publication box minimum. A solid voxel at `(-21, -5, 35)` supplies that
top surface. `WalkableCellCount` counts retained supported cells over all sampled
levels. Being inside the box alone does not establish walkability: support,
headroom, slope and capsule clearance still have to pass.

When a caller already knows the sampled support height, it can derive a cell
(here with cubic ones):

```csharp
static PlanarNavCell CellAtSupport(Vector3 support, double cellSize) => new(
    (long)Math.Floor((double)support.X / cellSize),
    (long)Math.Floor((double)support.Y / cellSize),
    (long)Math.Floor((double)support.Z / cellSize));
```

For creature movement from live foot positions, prefer
`Spatial.EvaluateNavigationStep(new NavigationStepRequest(session, fromFeet,
targetFeet, maximumStepDistance, maximumVisitedCells))`. It resolves each
position to the nearest retained support within the configuration's snap:
`SnapAbove`/`SnapBelow` vertically and, beyond the containing cell's
footprint, `SnapAcross`. The nearest across wins, then the nearest vertically.
The defaults (0.101 m, and the containing cell only) handle the controller's
small standing clearance. A position with no support within the snap returns
`StartNotWalkable` or `GoalNotWalkable`. Supply both endpoints in the session's
current local frame.

A wall or a solid area can run through a cell in which a body still fits on one
side. On a grid derived from collision, a position on the other side of it
takes the nearest open support that nothing separates from it, up to a cell
away whatever `SnapAcross` says, so the route begins and ends on the side its
positions are on. Where there is none, the position keeps the containing cell. So
a body that got into a wall has a route out of it. A route from or to a gap
between two walls in which no cell is open begins or ends beyond one of them;
smaller cells avoid that.

A mover that needs only the next waypoint asks `Spatial.EvaluateNavigationWaypoint`
with the same request, which copies no route.

The result's `NextPathCell` is a grid identity; `NextWaypoint` is a
world-space movement proposal bounded by `maximumStepDistance`. Use that
proposal with ordinary character collision. The Engine has checked the way from
where one path cell is stood in to where the next is, not the way from where the
mover happens to be: beside the end of a wall that can lead into the wall. `Start`
is where the mover's own cell is stood in, on its side of a thin wall. Where the
straight way to `NextWaypoint` is not clear, go to `Start` first, and from there
along the line between the two: a mover a few millimetres off that line goes on, though
a cast of its full width can call it blocked. The last stretch, to a target anywhere in
its cell, is not checked either: where it is not clear, go by where the target's cell is
stood in, which is the `Start` of a route from the target to itself. `Start` is given for
`NoPath` too, and zero where the mover is in no open cell. For an intermediate path cell, its
X/Z center is `((X + 0.5) * s, (Z + 0.5) * s)`, but its level only identifies a
height interval: the retained support can be sloped or fractional. The Engine
uses that support height when constructing its proposal.

The [packaged mapping fixture](../fixtures/csharp-navigation-mapping/NavigationMappingChecks.cs)
checks positive and negative coordinates, non-unit cells, unaligned publication
bounds, every reported walkable cell, a multi-cell route, and world-position
steering. It also reproduces `StartNotWalkable` from subtracting the box minimum,
and explains a wall the default step refuses before a one-unit step and drop
cross it.
Run it with `scripts/test-csharp-sdk-package.sh --coreclr-smoke`.

### Spatial triggers

Spatial trigger definitions stay registered for the session while their
active state can change. Registering a trigger again replaces its scope, tag
and geometry source; it keeps its active flag and current overlaps, and the
next reconcile senses under the new geometry source. Scope and tag are product
text taken as given. `ReconcileTriggers` and `RestoreTriggers` read the
product's collider rows for that call only: a row whose entity is a registered
trigger is that trigger's world-space AABB, and every other row with enabled
collision is a subject. `SetTriggerActive` deactivation removes current
overlaps and returns their exit facts, while reactivation returns no synthetic
enter—the next ordinary `ReconcileTriggers` observes real geometry and produces
any new edge. `ReconcileTriggers` and `SetTriggerActive` return their
enter/exit edges in `Facts`. `RestoreTriggers` accepts the complete active
trigger ID set plus current projected colliders and replaces the active and
overlap state without producing gameplay facts. `ReadTrigger` returns the
current active flag and every overlap subject. `QueryTriggersAtPoints` returns
which active triggers contain each of several world points, by trigger id:
a trigger's geometry is its row from the last `ReconcileTriggers` or
`RestoreTriggers`, sensed under the same rule, and a point on a face is
outside, as a touching subject is. The points need not be registered subjects
and the answer does not wait for a reconcile, so an actor can ask whether its
current position is in water without being a trigger subject. Setting the
active state a trigger already has returns a receipt without facts, and a
repeated restore ID counts once. Unknown IDs reject without changing the
session. Disposing the Spatial session destroys the definitions, active set
and overlaps together.

`EntityTriggerProjection` (`Rusty.Engine.Entities`) builds those collider rows
from an `EntityStore`'s Transform and `SpatialCollider` components:
`Project(entity, transform, collider)` is the per-entity projection (the local
box's corners scaled, rotated and translated, then bounded), `ProjectEntities`
projects every active row, and `ReconcileTriggers` and `RestoreTriggers` take
caller-projected subjects as well, such as a character collider the movement
system owns, so a product never keeps its own copy of the bounds arithmetic.

### Generated level artifact admission

Use `Spatial.ReplaceContentArtifact` when an offline generator or importer has
emitted the Engine collision/navigation format through Content. The
[complete example artifact](../fixtures/csharp-spatial-artifact/valid.json) contains
world-space triangle geometry, bounds, and signed multilevel navigation cells.

```csharp
using ContentReference artifact = engine.Content.OpenReference(
    new ContentOpenRequest("spatial-artifact/valid.json"));
try
{
    SpatialContentArtifactReplaceReceipt admitted = engine.Spatial.ReplaceContentArtifact(
        new SpatialContentArtifactReplaceRequest(session, artifact,
            7, 8, 1));
}
catch (EngineCallException error)
{
    // Diagnostics carries the named refusal. The previous world remains usable.
}
```

The Engine resolves the immutable reference and parses the artifact once per
admitted file: later admissions and placements through any reference to it
reuse it, and a file `rusty dev` reloads is admitted anew and parsed anew.
Nothing hashes the artifact. Its collider asset takes an id the Engine gives,
which is also the base artifact's instance id and is not stable across
sessions. The artifact is trusted generator output. Admission refuses a
schema it cannot read, a level quantum it cannot divide by, a navigation cell
size the grid cannot use, and
collision geometry the collision owner refuses (such as a triangle naming a
vertex the mesh lacks); bounds, ids and the derivation settings describe the
artifact and are not checked against its geometry. It prepares collision and
navigation before changing either. Success replaces all retained
static-mesh assets/instances and planar navigation and clears the traversal
cells, not the boxes; voxel content and residency are untouched. The returned digest,
revisions, counts and projection hashes—and `ReadContentArtifact`—identify the
admitted source. Disposing the Content reference afterward does not remove the
copied spatial state.

A navigation query maps a position onto an artifact's cells as collision-derived
navigation does with its snap: to the nearest support across, then vertically,
whose cell is the position's own or a neighbour (within one cell of its
footprint) and whose height is within a step of the position's, the request's
`NavigationMaxStepCells` levels (at least one) of the artifact's level quantum.
A position with no such support, such as one standing under a column that holds
only an upper floor, with no floor beside it, answers `StartNotWalkable` or
`GoalNotWalkable`, never a support on another level.

The same facts can also be written as a compact binary file, recognised by
its first eight bytes, `RSPATIAL`. It is admitted through the same call with
the same refusals, so a binary file and the JSON file of the
same facts install the same collision and navigation: the receipt's counts and
navigation projection hash match. Its collision projection hash differs,
because each admitted file's collider asset has its own id. Use it for large
navigation sets: it is smaller than the JSON and parses faster. Write
little-endian, with no padding:

| Field | Encoding |
|---|---|
| Magic | `RSPATIAL` (8 bytes) |
| `schemaVersion`, `navigation.config.schemaVersion` | u32, u32 (both 1) |
| `bounds.min`, `bounds.max` | 6 × f64 |
| `cellSize`, `levelQuantum`, `maximumSlopeDegrees`, `requiredHeadroom`, `supportProbeDrop` | 5 × f64 |
| `staticMeshArtifactId`, `navigation.id` | each a u32 byte length, then UTF-8 |
| position, triangle and cell counts | 3 × u64 |
| `collision.positions` | count × 3 f64 |
| `collision.triangles` | count × 3 u32 |
| cell `column`s, then cell `row`s | count × i32 each |
| cell `supportHeight`s | count × f64 |
| cell `walkable` flags | ⌈count / 8⌉ bytes; cell `i` is bit `i % 8` of byte `i / 8` |

A cell's `level` is not stored: it is `round(supportHeight / levelQuantum)`,
which the JSON form states. Cells written in
(column, row, level) order admit fastest. [`valid.rspatial`](../fixtures/csharp-spatial-artifact/valid.rspatial)
is `valid.json` in this encoding.

Refusal leaves collision, navigation, artifact identity and residency unchanged.
The file is read as written: a schema version other than 1 is read as version
1, with a `CSHARP_SPATIAL_CONTENT_SCHEMA` warning, and bytes after the last cell
are ignored. A binary file too short for the counts it
states, or JSON that does not decode, is refused with
`CSHARP_SPATIAL_CONTENT_SCHEMA`.
`EngineCallException` reports service `Spatial`, operation
`ReplaceContentArtifact`, and a named diagnostic such as
`CSHARP_SPATIAL_CONTENT_COLLISION`, `CSHARP_SPATIAL_CONTENT_NAVIGATION` or
`CSHARP_SPATIAL_CONTENT_SCHEMA`.
An unknown or disposed reference reports `CSHARP_SPATIAL_CONTENT_REFERENCE`.

### Placed artifacts side by side

To stream several precompiled closures (sites, cells, dungeon blocks) into one
session, place them with `Spatial.ApplyContentArtifactResidency`. Each
`SpatialContentArtifactInstance` names an artifact by `ContentReference` under
a stable product `Id`. It turns the artifact `QuarterTurns` times 90° about +Y
around its own origin (a quarter turn takes +X to −Z), then moves it by whole
cells of the navigation grid: `ColumnOffset` (x), `LevelOffset` (y, in the
artifact's level quantum) and `RowOffset` (z). It then applies the finite
world-unit `Translation` after that integer placement and rotation. Collision,
authored navigation support heights, and navigation waypoints use the same
translation. Other angles would take an artifact's authored cells off the
integer topology, so placements turn by quarter turns only.

```csharp
SpatialContentArtifactResidencyReceipt resident = engine.Spatial.ApplyContentArtifactResidency(
    new(session,
        new SpatialContentArtifactInstance[] { new(siteId, siteArtifact, 64, 0, 32, QuarterTurns: 1, Translation: new Vector3(0.25f, 0.375f, -0.1f)) },
        new ulong[] { leavingSiteId },
        7, 8, 1));
```

- **Composition.** Removals apply first. An `Id` placed again, whether
  already resident or repeated in one request, is replaced; the last one
  wins. Each placed artifact's collision joins the session's static collision
  as the static-mesh instance under its `Id`, replacing any instance of that
  `Id`. Planar navigation becomes one projection over the base artifact's cells
  (`ReplaceContentArtifact`) and every placed artifact's. Paths cross between
  neighbouring closures as within one. A cell two artifacts both declare is
  walkable, at the higher support. A call recomposes only the placements it
  adds, removes or replaces, not the rest of the resident world.
- **Grid.** All of them must share one cell size and level quantum
  (`CSHARP_SPATIAL_CONTENT_NAVIGATION_GRID`). The integer topology is the base
  artifact's, or, with no base, the local frame when the first artifact was
  placed. A continuous translation may move authored cell centers between
  integer boundaries while retaining that topology; queries and waypoints use
  those translated centers. A world-origin commit moves every placed artifact
  with it, and later placements land on the same grid.
- **What else stays.** Removing one placement leaves the others, the base
  artifact and collision added through `ApplyCollisionResidency`.
- **Ending the composition.** `ReplaceContentArtifact`,
  `ReplaceCollision`, `ReplaceVoxelNavigation`,
  `ClearNavigation` with no `GridId` or with the composition's, and
  `ReplaceNavigation` or `ReplaceCollisionNavigation` on the composition's
  `GridId` end it. Artifact
  collision then stays as ordinary static collision. A grid of either kind
  on another `GridId` stands beside the composition instead (see
  [several agent sizes](#several-agent-sizes)); a placement on a collision
  grid's `GridId` replaces that grid.
- **Collision residency.** `ApplyCollisionResidency` that removes or
  replaces a placed artifact's instance, or the base artifact's, takes that
  artifact out of the composition in the same call: navigation is recomposed
  on the same grid without its cells under a new navigation revision, and its
  collider asset is released if no other collision instance uses it. Without a
  base, `ReadContentArtifact` reports nothing present and the placements
  remain.
- **Refusals.** A malformed artifact or a non-finite translation is refused
  and changes nothing.
- **Off the update.** With `Deferred` set, the call returns before the
  artifacts are parsed, baked or composed; see
  [deferred collision residency](#deferred-collision-residency).
- **Lifetime.** Placed artifacts with the same content share one collider
  asset, released with the last of them unless an instance added through
  `ApplyCollisionResidency` still uses it. The content references are read
  during the call and can be disposed afterwards.

Products own generation recipes and artifact semantics: required connected
regions, portal/socket pairing, keys, gates and provenance policy. The Procgen
floor document is a product/generator format and must be converted to this
Engine format before admission. Spatial accepts precomputed navigation facts;
it does not rederive support or enforce that every region connects. For
navigation derived from live collision, use `ReplaceCollisionNavigation`.
`Content.ResolveReference` can select an expected path/digest before spatial
admission; the receipt does not repeat it. Spatial does not interpret a
Procgen payload hash. These semantic checks belong in the generator/importer or
product before this call.

The [packaged C# fixture](../fixtures/csharp-spatial-artifact/SpatialArtifactChecks.cs) verifies
collision ray hits, navigation, named geometry rejection, unchanged residency and
successful admission after a refusal via `scripts/test-csharp-sdk-package.sh
--coreclr-smoke`.

### Deferred collision residency

`ApplyCollisionResidency` with `Deferred` set copies the batch's geometry
before it returns and does the rest off the update: an Engine worker validates
and hashes the assets, plans the delta and bakes each instance's collider.
`ApplyContentArtifactResidency` with `Deferred` set reads its content
references before it returns; the worker parses the artifacts, plans and
bakes their collision, and composes the session's navigation with them.
Both kinds are batches of one session order: they are prepared one at a
time, in the order they were made, each against the session as the batches
before it left it, and each installs at the start of the first Engine call
into the product after it is prepared. The same rules as a synchronous call
apply, batch by batch: additive collision, replacement and removal, and for
placements removals first, an `Id` placed again replaced and the grid rules
above.

```csharp
ulong batch = engine.Spatial.ApplyContentArtifactResidency(
    new(session, arriving, leavingIds, 7, 8, 1, Deferred: true)).DeferredBatch;
// Later, in any call:
bool live = engine.Spatial.ReadCollisionResidency(new(session)).CompletedBatch >= batch;
```

- **Readiness.** The receipt's `DeferredBatch` names the batch, and its counts,
  revisions and hashes are those live now. `ReadCollisionResidency` reports
  `CompletedBatch` (every batch numbered up to it is done), `PendingBatches`,
  the batch being prepared's `BakedInstances` of `PlannedInstances` (0 of 0
  while it validates or parses), a content batch's `ComposedCells` of
  `PlannedCells` (the navigation cells it takes out and puts in; the
  navigation is built after the last), and the live `StaticCollisionRevision`.
  Collision, rays, character steps and navigation use a batch's results once
  `CompletedBatch` reaches it; until then they use what was live before it. A
  content batch installs under a new navigation revision.
- **Refusals.** A batch refused when it is validated, planned or installed (a
  missing asset, malformed geometry or artifact, a placement off the
  composition's grid) changes nothing; `RefusedBatches` counts it,
  `LastRefusedBatch` names the latest, and the host log names why.
- **Other changes wait.** A change to the session that is not deferred —
  synchronous residency or placement, `ReplaceCollision`, content, navigation
  and its traversal overlays, voxel edits or a world-origin commit — installs
  the pending batches first and waits for them.
- **Limits.** A deferred collision batch cannot remove or replace a composed
  spatial content artifact's instance, resident or placed by a content batch
  not yet done (`CSHARP_COLLISION_DEFERRED_CONTENT`): that recomposes
  navigation in the same call. A content batch builds the composition's
  navigation whole, so its worker time grows with every placed cell, not only
  its own. Reading the references is the part the call itself pays;
  installing swaps the results in.

### Character steps

`CharacterStepRequest.Obstacles` is a borrowed, call-local list of active
product-authored colliders. Give each obstacle its stable entity identity,
current transform, local bounds, collision participation, and motion facts;
the Engine uses them for the one controller proposal and returns ordinary
`CharacterMotion`, `CharacterSupport`, and platform facts. Resubmit the
current support transform and obstacle list on later steps so Engine-owned
support/carry continuation can apply; the session never retains product
entities or collider records. Every identity below `ulong.MaxValue`, which
the proposal keeps for its own character, is the product's; the receipt's and
the controller readout's `Entity` is 0. Collision uses the obstacle's bounds
offset by its translation, so give bounds that already carry any scale; the
transform's scale is not used, and its rotation participates in platform carry
but does not rotate the collider volume.

For a moving retained static-mesh instance, use the call-local
`CharacterStepRequest.MeshInstances` collection. Each
`CharacterMeshInstance` names the admitted `StaticMeshInstance` by its stable
instance ID, supplies the product entity ID that should receive support facts,
and carries the current linear and angular velocity. The Engine uses the
retained triangle mesh for collision and support, then applies translation and
rotation carry from the retained instance transform. The mesh instance is
the one collision and support authority for its entity: a `CharacterObstacle`
with the same entity ID is ignored for collision and support pose. Update its retained pose through `ApplyCollisionResidency`
before the step and resubmit its `CharacterMeshInstance` each step. The
separate `CharacterSupport` value may be absent for mesh support; the Engine
reads its pose from residency. A `CharacterSupport` poses the entity it names
only when no obstacle or mesh instance does; when nothing poses the motion's
support entity, the character departs that support. Product persistence keeps
the instance/entity IDs and pose as ordinary values; no native handle is part
of the saved state.

Set `CharacterStepRequest.Dynamics` with `CharacterDynamics.In(world)` and the
character also meets the bodies of that Dynamics world, voxel bodies and
ragdolls included, by their own shapes and where they stand at the call, moving
or at rest. A body of at least `SolidMass` (20 kg) stops it, holds it up and
carries it; it goes through a lighter one. `CollisionMask` and `Ignore` leave
bodies out, such as the character's own or one it holds.
`CharacterStepReceipt.BodyTouch` is the body it touched hardest and
`BodyTouchCount` how many it touched; `ReadCharacterController(...).BodyTouches`
has them all. Each touch says which body, where, how fast the body moved there
(`Anchor.PointVelocity`), how fast they came together, and what happened:

- `Met`: the body stopped the character, turned it aside or holds it up.
- `Pushed`: the body came into the character, which was moved out of its way,
  though never through the scene.
- `Crushed`: there was nowhere to move it to. The body goes through it for this
  step and the character stays where it was. Damage or death is the product's.
- `Passed`: they went through each other: the body is light, or crossed the
  character within the step.

The step moves no body. `BodyTouch.Reaction` is what the character would give
it (enough to stop them coming together, by its `AuthoredMass` and at most
`MaximumDynamicImpulse`, and its weight where it stands); pass it to
`Dynamics.StepWithReactions`, or as the `Reactions` of the next
`Dynamics.StepAndRead`, for the body to feel that, or another impulse in
its place, or leave it out. A body may break or be destroyed between the
character's step and that one: what was to push it then counts for nothing, a
`DynamicsAction` as much as a reaction. A body that never was, or another world's,
is still an error. Step the world first and the character after it, so
it meets the bodies where they are drawn. A body reference is not part of a saved
state: `CaptureCharacterContinuation` leaves the support body out, and the first
step after a load finds it again. Crawler steps do not meet bodies.

What holds a character up moves it, whether an obstacle, a mesh instance or a
body, and `CharacterMotion.ControlledVelocity` is its speed over that.
`SupportPointVelocity` is how fast the place that holds it moves, and
`ExternalVelocity` what knocks gave it: in the world it moves by the sum of the
three. A jump or a step over the edge takes the support's speed along
(`Platform.InheritDepartureVelocity`), and it stays in `SupportPointVelocity`
until the character lands: on the same deck there is nothing left of it, on still
ground the ground's friction stops the character, and in water the water does. A
knock given with `ExternalImpulse` goes on by `ExternalDecayPerSecond`, landing or
not. To stop a character in the air, set all three to zero. Walking against a wall
of the body it stands on gives that body nothing.

A character that comes to rest between faces too steep to stand on, with no
ground within `FloorSnapDistance`, as in a groove or on the rims of a hole, is
`CharacterMotion.Wedged` and not `Grounded`. It has stopped falling, may jump and
steps up onto what is within its step height. `Contact` is one of the faces it
rests on; `Ground` is absent. It has not landed: `PeakY` still tells its whole fall
when it comes to the ground. A game that shows a standing pose or allows
something only on the ground reads `Grounded || Wedged` where it wants both.
However often it jumps from one hold to the next, it gets no higher than by one
jump from `FallOriginY`, the ground it left or the lowest of those holds.

### Character tethers

Set `CharacterStepRequest.Tether` with `CharacterTetherRequest.AtFixedAnchor`
or `AtDynamicAnchor`; the default request is untethered. Use a stable
nonzero attachment ID and a character-local point. Maximum length admits the
initial attachment; target length changes at the authored reel speed. Resubmit
the request each step, or omit it to release while keeping accepted momentum.
`CharacterMotion` carries attachment and effective-length continuation alongside
the controlled/external velocity, with no separate swing state.

For a dynamic anchor, call `Dynamics.ObserveAnchor` with its body and local
point before each character step; a disabled body returns an invalid
observation and the character receipt reports invalidation. Engine resolves
point velocity, center of mass, and impulse response including inertia and
locked axes. Product code need not calculate these. The character uses
effective mass and this response to share the velocity correction, capped by
`MaximumDynamicImpulse` on both sides.

`CharacterStepReceipt.Tether` reports endpoints (in character-to-anchor order),
effective maximum length, separation, taut/caught/released/invalidated state,
radial and tangential velocity, swept correction, saturation and unresolved
separation. A dynamic receipt also contains `Reaction`. Apply the chosen
reactions explicitly through `Dynamics.StepWithReactions` together with ordinary
actions; this performs one normal Dynamics step, applying each reaction as an
impulse at its observed point. Applying a reaction twice applies it twice.
Observe anchors, propose character steps, then apply the reactions. There is
no hidden Dynamics step inside the character controller.

Terrain can prevent a length correction, and the impulse cap can leave the rope
extended; inspect `Unresolved` rather than assuming an exact rigid constraint.
Reeling is caller-authorized work, not a promise of energy conservation. Use the
receipt endpoints for ordinary debug-line presentation. The public-facade
exercise is in `fixtures/csharp-nativeaot-trial/Product.cs`.

### Character continuation

To save a character continuation, call `CaptureCharacterContinuation` with the
latest `CharacterStepReceipt.Generation` and persist the copied
`CharacterContinuationCheckpoint` beside the product-owned pose and look. A
session's latest step can be another character's, so capture refuses any
generation but the latest step's; capture right after the step whose motion
you want. On load, supply the checkpoint's `Motion` and `Config` to the next
`ProposeCharacterStep`, in any Spatial session, with current product-authored
support and obstacle facts as usual. That step probes the collision it finds,
as it does after any content change: ground, contacts and headroom come from
the current session. The source session identity and generation are copied diagnostic
provenance, not a native handle that remains resolvable after save/load.

## Values, handles, and native lifetime

The public C# layer turns direct service calls into typed requests, results,
values, and disposable handles:

- Returned values and exception diagnostics are managed copies; keep them as
  long as needed. The native results they were copied from are valid only
  until the next call on the same service, and a refusal's diagnostics only
  until the next call on any service from that thread; the generated wrapper
  copies them before returning.
- `ProductUpdate.Input` is a span valid for that `Update` call only.
- Do not retain request spans, native pointers, or callback data beyond
  their call.
- Dispose values that represent an Engine session, resource, or handle when
  their scope ends. `using` is the usual product-side shape.
- Do not add unsafe code, handwritten P/Invoke, ABI structs, or
  `UnmanagedCallersOnly` exports to normal product code. The generator owns
  those details.

The product boundary is trusted, but these memory and lifetime rules are real
correctness requirements rather than policy ceremony.
