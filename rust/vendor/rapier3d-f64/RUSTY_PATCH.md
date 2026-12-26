# rapier3d-f64 patch

Source: crates.io `rapier3d-f64` 0.36.1, https://github.com/dimforge/rapier
License: Apache-2.0, as its README and manifest state; the published package
carries no licence file of its own. Its lock file and its test are left out.

Both workspaces patch it in (`Cargo.toml` and `web/Cargo.toml`).

## Four contacts for a fast body (Engine #12298)

In `src/geometry/manifold_reduction.rs` and `narrow_phase/pair_update.rs`. Rapier
solves at most four of the contacts that share a normal. It took the deepest and
then only others that touch already, within 2 mm. A body with soft CCD has its
contacts while it is still falling, so if there were more than four, one was
left. The body stopped at that point and swung round it into the ground: a cube
of 2 by 2 by 2 voxels at 24 m/s by a quarter of a metre, and through ground one
voxel deep. Triangles always make more than four, and so do ragged voxel bodies.
The four are now picked from all that touch before the step ends, the question
Rapier asked of each of them right after. `a_fast_body_stops_at_the_surface_of_ground_one_voxel_deep`
in `engine-spatial` fails without it.

Of those, the ones that are to touch count for more than ones up to 2 mm away, and
ones that held the body in the last step for half as much again, unless it slides
(Engine #12306; `LEAST_WEIGHT` and `HELD`). A ragged piece lies on a dozen corners
that are nearly level. Held by four that did not all touch, it sank on to others,
was held by those, and went round for ever: 31 of 432 lumps on a floor were still
awake after 5 s, and 5 are now. Those 5 go round in loops of a dozen steps
(`ragged_lumps_on_a_floor_go_to_sleep`).

## Pairs shared out four at a time (Engine #12289)

In `src/geometry/narrow_phase/contacts.rs`, threads take the pairs to find
contacts of 4 at a time, not 64. Up to 64 pairs all stayed on one thread. That
is right for boxes and balls, but a pair of large ragged voxel bodies can take
milliseconds: sixteen pieces of 3,000 to 8,000 voxels, in 39 pairs, took 41 to
48 ms for their first step and take 9 to 14 on eight threads. The answers are the
same, as Rapier sorts what the threads found. A browser steps on one thread, where
this does nothing.

## Pairs in an order of their own (Engine #12294)

In `src/geometry/broad_phase_bvh/update.rs`. The order in which pairs began to
touch decides the last digits of the solver's answers, and some hundred steps
later all of them. Rapier added pairs in the order it walks its tree of boxes.
The tree's shape, and the slots handed out to later bodies, depend on what else
came and went: ground 600 m away that a worker finished a few steps sooner. So
one trip went differently each time. Pairs are now added, turned and ended in
the order of `pair_rank`: what has no body first, by where it is, then each
body's colliders by their place in it
(`a_pile_goes_the_same_way_whenever_far_ground_comes` in `svc-collision`).

## The scene in the tree of boxes (Engine #12864)

In `src/geometry/broad_phase_bvh/update.rs`:

- **A scene that enters an empty world** was marked as changed, all of it, so the
  first step asked of 2,452 chunks which touch each other and threw 28,682 pairs away
  again, half of its time. In the first step whatever could meet a fixed collider is
  new and marked itself, so fixed ones are not marked then
  (`what_never_moves_is_met_and_not_asked_about` in `svc-collision`).
- **A collider that goes** had the whole tree gone over, as `Bvh::remove` once left
  marks and unused nodes behind. It mends both on its way up, so the ways up of what
  changed are enough, as for an insertion
  (`a_tree_that_loses_leaves_needs_no_look_at_the_rest`). Beside 22,500 chunks the step
  after a body went took 0.23 ms and takes 0.005.

## Room for a whole scene (Engine #12875)

`ColliderSet::reserve`, with `ModifiedObjects::reserve` under it: a scene enters a
world as thousands of colliders at once, and growing for them moved them all several
times.

## A sweep described when it meets something (Engine #12294)

In `src/dynamics/ccd/sweeps.rs`. A body is swept when it moves more than half the
thickness of its thinnest shape in a step, which a ship made of planks does at a
few metres per second. Rapier worked out each shape's centroid, an integral over
the faces of a convex hull, before it asked whether anything was in the way. It
now does so for the first thing the shape's swept box meets. The answers are the
same. Fifteen ships of 45 hulls under way at sea took 250 microseconds a step and
take 132.

## Bodies asleep, and the step they wake in (Engine #12442)

In `src/geometry/narrow_phase/` (`mod.rs`, `contacts.rs`, `pair_update.rs`) and
`src/dynamics/island_manager/persistent.rs`. A wall of bricks inserted asleep woke in
the first step and then fell freely for six, 5 cm into the floor, which threw it out
again. Three things were wrong:

- A pair that began to touch woke both its bodies, also when both had just been put
  there asleep. They now stay asleep (`placed_asleep`), as does one on fixed ground.
  New ground still wakes a body that slept there before.
- A pair first seen while both sides slept was marked as none of the solver's, and
  while the two moved little against each other nothing looked at the mark again. It
  is now made good as soon as one of them is awake.
- A touch wakes bodies after the step has chosen the solver's contacts, so what it
  woke had none in that step: a settled wall hit by a ball sank by 1.7 mm. Their
  pairs are now chosen in the same step (`requalify_pairs_of`).

`a_wall_created_asleep_stands_until_it_is_touched_and_then_carries_itself` and
`a_wall_carries_itself_in_the_step_a_touch_wakes_it` in `svc-collision` fail without.

## A step that waits does what is queued for its thread (Engine #12658)

In `src/pipeline/physics_pipeline/mod.rs`. A step hands the tidying of its tree of
boxes to another thread of the pool, and takes the tree back before it moves the
boxes. Rapier only waited for it. With as many worlds in a step at once as the pool
has threads, every thread could wait and none was left to tidy: they stood for
ever. Two worlds were enough on a machine of four processors, where the pool has
two threads. The thread now runs what is queued for it, which is the tidying
itself if nobody has begun it
(`as_many_worlds_step_at_once_as_there_are_threads` in `svc-collision`).

## A shape that changes apart from what sleeps on it (Engine #12541)

In `src/geometry/collider.rs` (`set_shape_apart`, `change_apart`), `collider_components.rs` and
`narrow_phase/pair_management.rs`. A changed shape woke all that touched it. A chunk of
a voxel scene is one shape, metres wide, and an edit of one cell kept every piece of
rubble on it awake, as embers that ate a beam cell by cell did the beam and its heap. The
caller now says that it wakes what lies where the shape
changed, and the rest sleeps on. Its contacts are still found anew, so what lost its
hold altogether wakes by itself.

`an_edit_wakes_only_what_lies_at_the_cells_it_changed` and
`a_beam_that_embers_eat_sleeps_on_until_it_loses_a_hold_or_some_weight` in
`svc-collision` fail without.

## A step without a pool stays on the caller's thread (Engine #12668, #12699)

`threads` and `min_len` in `src/utils/mod.rs`, and wherever a step shares its work in
`src/geometry`, `src/pipeline` and `src/dynamics`.
A step that was given no pool used all of Rayon's own threads, one for each processor,
as soon as five pairs were near each other. Waking them took longer than the step. With
8 boxes pushed about it was 0.5 ms and 4 ms of processor time, and 3 ms beside other
busy programs, on Windows 31. On the caller's thread it is 0.02, 0.03 and 0.09 ms. A
step now shares only with the pool it runs in. The answers are the same. A loop of
Rayon's stays on its thread until it is split, so most places only say that one thread
may take everything (`a_small_world_is_stepped_while_every_shared_thread_is_busy` and
`cloth_is_stepped_while_every_shared_thread_is_busy` in `svc-collision`).
`parry3d-f64` is changed in the same way.

## A small thing moves by its own size (Engine #12541)

In `src/geometry/contact_pair.rs` (`ContactRecycleState`) and
`narrow_phase/pair_update.rs`. A pair keeps what was found of it until one collider
may have moved 5 cm as seen from the other, or 2 cm if they do not touch. A turn counted
with the reach of the larger of the two: for a chip that bobs above a canal bed metres
wide, a thousandth of a turn was centimetres, and the pair was looked at in full in most
steps. How far the points of the smaller one moved as seen from the larger bounds it as
well. That is what counts for a pair that does not touch. One that touches is also kept
while the smaller moved less than 1 cm: at 2 cm, pieces of a cracked column settled
further than before. In a flooded street full of rubble, 100 of 340 pieces awake, full
looks fell from 44 to 20 a step, and with those that touch to 9.

## What is fixed is listed anew when something fixed changed (Engine #12541)

In `src/pipeline/physics_pipeline/substep.rs` and `src/dynamics/ccd/ccd_solver.rs`. A
body that goes fast is swept against a list of all that is fixed, unless it is swept
against everything. The list was made in either case, and any change to any body threw it
away, a force on one that floats too: with one fast body in a flooded street it was made
anew in every step, 0.04 ms of 1.6. It is made now if a body needs it, and thrown away
as something changes that is or was fixed
(`ground_that_comes_and_goes_stops_a_fast_body` in `svc-collision`).

## A worker of the solver keeps its processor (Engine #12784)

In `src/dynamics/solver/staged_island_solver/sync.rs`. A worker that waits for the
others to end a stage yielded its processor after each 10,000 spins. On Windows that
gives it to any program that is ready, for its whole turn: beside programs that keep
the machine busy a heap of 400 boxes took 8 ms a step, not 4. It now yields only
after 2 ms.

## A twist limit turns what it measures (Engine #12786)

In `src/dynamics/solver/joint_constraint/joint_constraint_helper.rs` and
`generic_joint_constraint_builder.rs`. A limit about one axis measures the twist between
the two frames, and that changes with the swing as well once their axes part: by the sum
of both axes over one plus their product. The limit pushed about the first frame's axis
alone. A bent arm that hung on the twist limit of a shoulder swung far out was driven on
by it for ever, at up to 1.2 m/s
(`a_bent_arm_comes_to_rest_on_its_limits_whichever_way_it_hangs` in `svc-collision`).

## A heap sleeps and wakes piece by piece (Engine #12818)

In `src/dynamics/island_manager/` (`piecemeal.rs`, `sleep.rs`, `manager.rs`),
`src/geometry/narrow_phase/`, `src/geometry/contact_pair.rs`,
`src/dynamics/solver/staged_island_solver/` and `src/pipeline/physics_pipeline/solve.rs`.
All that touches is one island, which slept when every body in it had been still for a
while, and woke as one. One chip that rattled on a heap of 500 pieces kept all of them
awake, and one that fell on it later woke them again.

- `settle` puts what has been still for long enough to sleep in every eighth step, beside
  others that are awake, unless what moves could move it. A small body needs to be still
  for less long, by the root of its size, unless a force pulls at it.
- Nothing sleeps on what is awake, and all that rests on a body wakes with it. A sleeper is a
  wall, which presses on nothing: the crate under it carried too little, and all of it at once
  as the sleeper woke. That passed for a blow, and broke things that stood whole before.
- `stir` wakes, before a step is solved, what the moving bodies could move: from one to the
  next, by the share of its speed that each gives to the next by their weights, and with all
  of it to what rests on it. What a body has lain still under does not wake it again.
- `weigh` wakes one that lost what carried it, or whose load is another than it fell asleep
  under. A pair remembers the impulse it carried then (`ContactPair::rested`).
- One that was woken and did not move bears twice as much the next time, until it moves. Pieces
  that lean on each other shift their loads as one of them sleeps, and woke each other in turn
  for up to half a minute.
- Joined bodies sleep and wake together. An island with a soft body or a multibody does so as
  a whole, as before.
- To the solver, one that sleeps beside one awake is a wall: it has a slot, at its own
  place, that nothing writes to (`NarrowPhase::frontier`).

`a_heap_sleeps_under_a_chip_that_rattles_on_it`,
`a_heap_falls_where_a_crate_is_taken_out_of_it`, `a_heavy_blow_wakes_all_it_can_move` and
`what_lies_on_something_awake_stays_awake_and_what_stands_beside_it_sleeps` in `svc-collision`
hold it.

## All contacts have a color, and small colors are shared (Engine #12818)

In `src/dynamics/solver/interaction_groups.rs` (`OverflowColors`) and
`staged_island_solver/` (`init.rs`, `mod.rs`). The solver's threads share the contacts of a
color, in which no body is twice. Only a pair's first manifold had a color, and only a color
of 32 or more groups of four was shared: one thread solved all else, which was half of a
heap of 500 pieces and all of one of 200. The other manifolds now get colors when a step is
laid out, and a color is shared from 8 groups on (`MIN_COLOR_CHUNKS`). The layout still
depends on the scene alone and not on the number of threads, so results do not either.

## What changed since the last step (Engine #12819)

`RigidBodySet::changed_since_step` lists the bodies that were inserted or changed, which the
set keeps for the next step anyway. A new body joins the active ones only in that step, so
nothing else says before it that there is one.

## When the copy goes

When a `rapier3d-f64` release does all fifteen: picks from the contacts a step
brings, shares out few pairs that are slow or lets the caller say how many to
take, orders pairs by nothing that comes from elsewhere, describes a sweep only
when it is needed, leaves asleep what was put there asleep and holds what wakes,
never only waits on a thread of the pool, lets a shape change without waking all that
lies on it, without a pool steps on the caller's thread, judges how far a small
thing moved by its own size, lists what is fixed anew only when that changed,
yields no processor in the middle of a step, turns a twist limit about both axes, lets a
heap sleep piece by piece, shares out all contacts of a heap, and tells which bodies are
new. Offering the change upstream is
Patch's call, and has not been done. Keep the version at the one `Cargo.lock`
names.
