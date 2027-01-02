# World streaming and state contract

These capabilities are part of the ordinary generated C# SDK. The packaged
[`csharp-world-streaming`](../fixtures/csharp-world-streaming/README.md)
fixture exercises them.

## Movement modes

Set `CharacterControllerCommand.Movement` when calling
`Spatial.ProposeCharacterStep`. Walking (the default) is the ordinary
walking/airborne, jump, stance, step, slope, platform and tether behavior.
Swimming, climbing and flying use that same collision sweep and contact solver;
products publish the returned transform and motion through their ordinary state.

- **Swimming:** supply the selected water AABB as `Minimum`/`Maximum`, speed,
  acceleration, drag, gravity scale, buoyancy and vertical intent (-1..1).
  The Engine derives immersion from the capsule's vertical extent when its
  center is inside the water's horizontal bounds. Gravity becomes
  `gravity * (buoyancy * immersion - gravityScale)` and water drag is exponential.
  Outside the volume, ordinary walking/airborne behavior resumes. Water geometry
  is environmental input, not solid voxel occupancy or a fluid simulation.
- **Climbing:** `CharacterMovementRequest.Climb` takes the two ends of a straight
  rail, as positions of the **character's center**, the intent (1 towards the
  second end, -1 back, 0 to hold on), the speed and the reach. The rail may
  stand, lean or lie level, so a ladder and the way over the sill above it are
  two rails, one after the other. Within reach of the rail, its ends included,
  the Engine approaches it through collision sweeps, disables gravity and stops
  at its ends. A blocked rail cannot teleport the character through a wall or
  ceiling. Selecting Walking lets go, as does being moved out of reach. Products
  choose eligible ladders/surfaces and where to step off.

  Give the climb a `body` and the rail is part of that Dynamics body, its ends
  in the body's frame: a ship's ladder, a rope down her side, the edge of a
  raft. The body carries the climber however it moves and leans,
  `BodyTouch.Reaction` is the climber's weight on it, and who lets go keeps its
  speed. The character stays upright, so leave room between it and the rungs
  for as far as the body leans.
- **Flying:** speed, acceleration, drag and three-axis intent produce swept
  motion without gravity or floor snap. This supports collision-aware authoring
  and debug movement; eligibility and bindings remain product policy.

`CharacterStepReceipt.Movement` reports accepted mode, immersion,
`HeadSubmerged`, climb attachment and endpoint facts at the accepted position.
Products own breath timers, drowning consequences, stamina, animations and
selection among overlapping volumes/rails. These facts are not a breathing timer.
The request is read during the call and must be supplied on each step; the
Engine keeps no environment registry and no second simulation clock.
See [movement source](../rust/crates/engine-spatial/src/character_modes.rs) and
[solver tests](../rust/crates/engine-spatial/tests/character_modes.rs).

## Per-cell state

A solid cell stores a material slot and fifteen state bits: two low bits encode
quarter turns about +Y; thirteen upper bits encode a product-defined variant or
stage (0–2047). Use `VoxelCellState.Encode(quarterTurns, variant)` in C#.
Variants 2048–4095 are those of cubes drawn with a
[slope](cube-objects.md#slopes), which `Encode` refuses, and 4096–8191 those of cubes with a
[picture](cube-objects.md#pictures).
A quarter turn maps authored +X to world -Z. State zero preserves ordinary
unrotated cells. Material IDs keep their own 1–65535 range; never pack state
into material IDs. Empty cells have state zero.

`VoxelEdit.State` and `VoxelReadout.State` provide write and read access. `VoxelResidencyTransaction.States` is either empty (all default)
or parallel to the complete material-slot array; operations use the same offsets.
Input arrays are copied before the call returns. State-only changes advance
source/projection revisions and invalidate affected meshes.

GreedyCubes groups only cells with equal material **and state**. It rotates
texture coordinates and maps geometric faces back to authored local faces.
`VoxelSceneFaceMaterialBinding.Variant` selects a variant-specific authored face
material; missing overrides fall back to variant zero, then the base material.
Those are ordinary Appearance materials, including atlas-region materials.
`ReadMaterialMapping` includes variant in its provenance rows. Collision remains
cube occupancy: rotating state does not turn a cell into a door-shaped collider.
Only GreedyCubes draws state; a reconstructed smooth surface has no
cube-face orientation and draws a stated voxel as it draws any other.

The stable packed cell encoding remains 32 bits (material, solid tag, state).
Dense C# state input costs four extra bytes per cell when provided; it is optional
for default-state chunks. Rust in-memory layout and full scene/mesh costs are
reported by the [budget probe](voxel-budgets.md). Varying states can prevent greedy
merging, so state diversity affects geometry cost even for a solid volume.
Rich inventories, articulated doors and behavior belong to product objects;
an ordinary block keeps its orientation and stage without an entity.

## Engine call affinity

All `IEngineContext` services and their native handles are **callback-confined**:
call them synchronously within the Engine-invoked product construction,
lifecycle, update or debug callback that permits the operation. Do not call
any service from `Task.Run`, a timer, a finalizer, an arbitrary thread, or an
async continuation after that callback returns. Read-only queries and handle
`Dispose` are included. Individual operations still have narrower lifecycle
rules (for example input remapping); this contract does not widen them.

This is a serialized callback lane, not a promise of one permanent OS/managed
thread ID or an installed `SynchronizationContext`. Host operations share the
[runtime session guard](../rust/crates/product-host-contracts/src/session.rs), but that
lock does not protect arbitrary product worker calls into native function
pointers. The [spatial bridge](../rust/crates/csharp-engine-services/src/spatial.rs)
contains mutable native state and `Rc<RefCell<...>>`; generated wrappers do not
marshal worker calls. Both CoreCLR and NativeAOT use this contract. Product
code is trusted, so there is no extra locking, thread negotiation or defensive
dispatch.

A Debug build of the product, which is what `rusty dev` builds, checks the
lane: the generated bind export turns the check on, and every Engine call
or handle `Dispose` made outside an Engine callback throws
`InvalidOperationException` on the calling thread before it reaches native
code. The message names the call and both threads, and says how to fix it. It
is also written to the host's stderr, and the lane's next Engine call fails
once with it and the worker's stack, so a worker that swallows the exception
cannot hide it ([fixture](../fixtures/csharp-call-lane/CallLaneChecks.cs)).
Release and NativeAOT builds skip the check.

Work too long for one update goes on the product's worker lane,
`ProductCreateContext.Jobs`. `Jobs.Run(prepare)` starts `prepare` on a .NET
thread-pool worker (below normal priority on Windows, as the heightfield
samplers run, so the update and the window keep their cores) and returns a
`PreparationJob<T>`. The job reads only product data the product will not
change under it and calls no Engine service; the product polls
`TryTake` from a later callback, usually at the start of its update, and makes
the Engine calls with what it returns. `TryTake` hands the result over once and
throws the job's exception there. Disposing the job, Restart and Shutdown
cancel its token and drop its result, finished or not; checking the token is
optional. The heightfield and vegetation samplers run the same way. In a Debug
build an Engine call from inside a job or a sampler is refused like any other
off-lane call, and the message names the job (the member, file and line that
ran it) or the sampler type; `TryTake` or the streamer throws the refusal on
the update, and the lane's next call does not raise it a second time
([fixture](../fixtures/csharp-preparation-jobs/PreparationJobChecks.cs)).

`SimulationScheduler.Advance` executes callbacks synchronously on the caller's
admitted update path. It does not start workers (the worker lane above does),
preempt expensive work or make an Engine call asynchronous. Split work into
bounded pieces before scheduling it. ApplyResidency blocks until it returns; it
rebuilds only the changed chunks, unless the transaction is deferred (below).

A job uses **copied, product-owned values only**, without Engine services,
mutable product authority or `EntityStore` access. A keyed random draw is not
an Engine call: `KeyedRng.Draw` computes in managed code what
`Random.DrawKeyed` returns for the same seed, scope, key and range, so a job
or sampler draws where it decides
([`Random`](csharp-capabilities.md#generated-engine-services)). Tag a result
with the chunk revision or request it answers and discard it when stale. Do not
block a callback waiting on a job. Content/persistence service calls still belong on
the callback lane. Reading `ProductContent`'s admitted snapshot is not an
Engine call, but every read from a `ProductContentBundle` (an opened container
or build bundle) is. A lazy or cached read that a job may be the first to touch
is such a call: read it on the update and hand the job the bytes. A Content
call from a worker races the update's own and corrupts the native heap.

### Residency and edits apply in place

`Voxel.ApplyResidency` admits, replaces and evicts whole chunks, and
`Voxel.ApplyEdits` changes cells. Both write into the live scene and rebuild
only the changed chunks' meshes and colliders, with the neighbours whose
surfaces touch the change. An eviction rebuilds no neighbour: they keep the
border they had with the evicted chunk. Admitting an identical chunk
or evicting a non-resident one is a no-op; a batch that changes nothing returns
a receipt with zero changes, and an edit batch returns `NoChanges`.

A transaction holds its chunks' voxels in arrays that its operations point into,
or, with `Cells`, each chunk's in arrays of its own, one entry an operation. A
loader that already has an array a chunk gives `Cells`: putting 28 chunks of 32³
cells together first takes a Ryzen 7 3700X 2.5 ms. The Engine keeps nothing of
either after the call.

A residency transaction with `Deferred` set writes its voxels before it
returns and rebuilds the changed chunks' meshes and colliders on an Engine
worker thread. Nothing waits for them: they install at the start of the first
Engine call into the product after they are built, usually the next update or
the one after, in the order the changes were made, so one still building holds
back those after it. A change to that session that is not deferred installs
them first and waits for them; an edit receipt's `SettleMicroseconds` reports
that wait. A world-origin `Commit` does not: they install in the new frame. Until they install, `Voxel.Read` shows the new
voxels while collision, picking and the scene presentation show the chunks as
they were, and the receipt's and `Voxel.ReadScene`'s `CollisionRevision` and
`MeshRevision` name the revision they show. A stream that admits chunks ahead
of the player defers them and refreshes its presentation every update, so the
update pays for writing voxels only; a chunk the player needs now is admitted
without `Deferred`. A deferred change whose mesh fails to build is undone when
it installs, as a synchronous one is, unless a later change wrote over it, and
the host log names the error. The receipt's `SettleMicroseconds`,
`WriteMicroseconds` and `RebuildMicroseconds` say where the call's time went
([costs](voxel-budgets.md#how-a-change-is-applied)).

The Engine keeps no undo history. The product owns undo: it applies inverse
edits. Which chunks stay resident follows from the places it names to a
[`VoxelStreamer`](#voxel-ground-round-several-places), or from its own calls
of `ApplyResidency`. The costs are in
[the voxel budgets](voxel-budgets.md); admitting a chunk costs about what
building that one chunk costs.
See [the local change tests](../rust/crates/engine-spatial/tests/voxel_local_changes.rs)
and the packaged streaming fixture for executable usage.

Resident reconstructed chunks far from the camera can be drawn from coarse
meshes with `VoxelScenePresentation.SetLevelOfDetail`; residency and collision
are unchanged. See
[distance level of detail](smooth-voxel-surfaces.md#distance-level-of-detail)
and `fixtures/csharp-voxel-lod`.

## Voxel ground round several places

`VoxelStreamer` (`Rusty.Engine`) keeps a session's voxel ground loaded round
one or more places: the player, somebody who fights far off, a journey's end.
The product says where the places are and what a chunk is made of. It keeps the
stored edits, any cache on disk and what is seen far off.

```csharp
sealed class MyLand : IVoxelChunkSampler   // called on workers
{
    public VoxelColumnExtent Extent(long x, long z) => ...;  // lowest and highest chunk that may hold anything
    public void Fill(VoxelChunkSamples chunk) => ...;        // chunk.Materials[chunk.Index(x, y, z)] = slot
}

ground = new VoxelStreamer(engine.Voxel, session, new MyLand());
// Each update:
ground.SetCentres([new(player.X, player.Y, player.Z, Reach: 200), new(gate.X, gate.Y, gate.Z, Reach: 40)]);
if (ground.Update()) engine.VoxelScenePresentation.RefreshScene(scene);
```

Places are in metres from the world's voxel (0, 0, 0), so they stay the same
when the world's origin moves; chunks under way at that moment install in the
new frame. After a move, refresh the presentation whatever `Update` says.

- **What is loaded.** Everything within a place's `Reach`, and with `Height`
  only so far above and below it. A chunk two places want is made and held
  once. It is let go one chunk farther out than it was asked for, so pacing a
  border loads nothing twice.
- **What is made.** Workers sample whole columns, nearest first. `Extent` only
  bounds a column, stored edits included; a chunk that `Fill` leaves all air is
  not put in the session. Each `Update` puts at most `chunksPerUpdate` finished
  chunks in (24 by default) in one deferred transaction, and lets go of at most
  as many, those that turned to air among them. A result that nobody wants any more, or that an edit overtook, is
  not used (`Dropped`).
- **`GroundIsIn(x, y, z, metres)`** is true once everything near a point is in
  and collides, so somebody can be set down there. Written voxels whose
  colliders still build do not count, nor do ones let go whose colliders still
  stand, nor a chunk that is to be made again. It says nothing of whether anything solid is there: over a pit it is
  true too. `AreaIsIn` asks for whole columns, as a coarser ring does before it
  lets go of its middle, and `AllIsIn` for all of it.
- **At once.** `MakeNow` makes what is missing round a point in the call, for
  the ground under somebody's feet, and `FillNow` all of it, for a level's
  start or a jump behind a loading screen. Both wait for the session's deferred
  changes, so call them before `Update`. They make and put in 64 columns at a time,
  so a large region takes no more memory for it than a part of it does; the
  ground itself stays in the session.
- **Edits.** Store them where the sampler reads them, then call `Edit`. It
  changes the chunks that are in and says how many edits are for chunks that
  are not (`Later`): those have them when they come. A chunk that was being
  made meanwhile is made once more. A product that edits the session itself,
  through `VoxelUpkeep` or a density edit, calls `Edited` with the box instead.
- **A changed recipe.** `AskAgain` has chunks made again. The old ones stand
  until the new ones are in.
- **`Came` and `Went`** name the chunks the last call put in or let go, for
  what a product keeps for each, such as its trees.

The sampler runs for several columns at once and calls no Engine service. It
reads data that the product does not change under it; stored edits want a
snapshot or a concurrent collection. What it throws comes out of the next
`Update`, and the column is asked for again. Chunk arrays are used again, so a
sampler keeps none of them, and steady streaming makes no garbage to speak of.
Use one streamer for a session, and change that session's residency through
nothing else.

`fixtures/csharp-voxel-landscape` rides over such ground, and
[the examples](../csharp/Rusty.Engine.VoxelStreamer.Example) hold what is said
here against slow workers, edits, far places and a moving origin.

## Residency and remesh budgets

See [voxel residency and edit costs](voxel-budgets.md) for limits, CPU and
memory measurements, and geometry diversity.
