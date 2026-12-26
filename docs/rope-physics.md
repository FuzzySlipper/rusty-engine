# Rope physics

Ropes are maximum-distance tethers and bead chains in a retained Dynamics
world. See [SDK use](csharp-lifecycle.md#bounded-dynamics-ropes) for the
generated API.

## Owners

`svc-collision::DynamicsSolver` is the only Rapier consumer. Each Dynamics world
keeps one live Rapier world holding its bodies, its static collision
environment, a maximum-distance `RopeJoint` per tether and the
[limited joints](ragdolls.md) between bodies. These persist between
steps, so contacts, sleeping and solver warm starts carry over. Changes apply
directly to that world. Rapier has no rolling resistance, so after each
substep the solver slows the rolling spin of a sphere, capsule or cylinder
touching anything: its surface speed loses 0.02 × gravity each second (a solid
ball rolling at 2 m/s stops after about 30 m), and a capsule lying on its side
comes to rest and sleeps.
The Dynamics bridge in `csharp-engine-services` maps generated handles onto
solver bodies, owns chains, and binds the Spatial collision scene.

The pinned dependency's `dynamics/joint/rope_joint.rs` implements a coupled
linear limit on a generic joint, with no locked axes. Spherical joints lock
translation and give no slack, so they are rods rather than tethers. Impulse
joints are used; the product never sees a generic joint graph.

## Bodies made of several shapes

A box, a ball or a capsule has a call of its own. Anything else is a
`BodyShape`: boxes, spheres, capsules, flat-ended cylinders and convex hulls,
each placed in the body's space.

```csharp
BodyShape table = new BodyShape()
    .Box(new(0, 0.72f, 0), new(0.6f, 0.02f, 0.4f))
    .Cylinder(new(0.5f, 0, 0.3f), new(0.5f, 0.7f, 0.3f), 0.03f)
    .Convex(corners);                                      // any points: their hull
DynamicsBody body = engine.Dynamics.CreateBody(world, at, table, properties);
```

- **It collides as its parts.** Each meets voxels, meshes and other bodies as
  it would alone, so the body may be hollow. Parts never meet each other. What
  the body touches is one contact, whose impulse is the sum of its parts'.
- **A curve takes several.** A part has no dents: a bowl, a ship's side or a bent
  trunk is cut into convex pieces.
- **Its weight is spread evenly through the parts** when its mass policy
  derives it, and it balances about their common centre, wherever the body's
  origin is. Parts that overlap count twice there and in the water. An explicit
  mass policy says both by itself.
- **Water** lifts each part by what of it is under. **Wind** pushes at the
  body's outline along each of its axes, so what stands behind something else
  is not pushed again.
- Only parts with something near them cost anything beyond a place in the broad
  phase.

A body keeps its shape until it is destroyed: make another to change it.

A ship is a `BodyShape` too: `Planks(form, planking)` adds a
[hull form's](#hulls) floor, sides and ends, open at the top, and `Deck` a deck
between them, with a hatch or without. What is loose in the hold rolls about in
it, and what drifts against the side meets the side.

## Tethers and chains

A tether has a caller-selected ID, two endpoints and a maximum distance. An
endpoint is a world point or a body plus local anchor. A world point becomes a
collider-free fixed Rapier body owned by the tether. A new attachment must be
within reach (0.001 m tolerance). Otherwise the joint would pull the bodies
together in one step, so it is refused as `dynamics-tether-out-of-reach`. A
rope with both endpoints on the same body is held and does nothing, and a
length at or below zero counts as zero; each warns once with its code
(`invalid-dynamics-tether-anchor`, `invalid-dynamics-tether`). A length or
anchor that is not finite and a reel speed that is negative or not finite are
refused. Destroying a body removes its ropes, which then read as invalidated.

A chain is an anchored series of sphere beads joined by tethers. It models beads
on massless links, not a solid rod or continuous cable. Adjacent beads do not
collide; nonadjacent self-collision follows ordinary collision groups; terrain
collides normally. Gaps between beads have no collision geometry. Chain beads are
ordinary bodies in the world.

## Time, lengths and readouts

The bodies on ropes and limited joints, and everything they touch in turn, are
solved in 32 small steps a step: four substeps of eight iterations.
`ConfigureRopes` changes the two; each must be at least one, and their product
counts. The joints of a ragdoll take [their own twelve](ragdolls.md#joints). The rest of the world takes its own four, so a rope costs nothing it
does not touch, and gains nothing from fewer than four. In a world with cloth
each of cloth's substeps solves the same number, so 32 over three of them are
33. The step's `RopeSolverLinkSteps` counts the small steps taken. Collisions
are found once a step for all; a product that wants them oftener takes shorter
steps. The small steps subdivide the caller's update; they are not another
clock. Nothing caps rope, bead or body counts, or reel speed. The product
chooses its own work and rates.

`maximum_length` is the current effective length. Each step it moves toward
`target_length` by at most `reel_speed` × step. Re-authoring a tether with the
same endpoints changes target, speed and contacts but keeps the effective length,
so a direct edit cannot snap a loaded rope. New endpoints make a new attachment.
Reeling performs physical work; energy is not conserved while shortening.

Readouts give endpoint positions, distance, effective/target length, slack,
taut/caught state and a force proxy. Rapier keeps only the last small step's
limit impulse. The proxy divides it by the small step's duration. It matches a
hanging mass's weight but can miss catch peaks, so it is not a breaking
tension. A catch is a slack-to-taut transition that the solver tracks between
steps.

## Kinematic bodies

A product moves a Dynamics body itself with
`Dynamics.MoveBodyKinematic(new DynamicsBodyKinematicRequest(body, transform))`,
so that a walking player or enemy pushes hanging chains, the simulated bones
of a [ragdoll](ragdolls.md) and [cloth](soft-bodies.md) aside:

```csharp
// Each step, from the actor's own state: a capsule where the actor will be.
engine.Dynamics.MoveBodyKinematic(new(actorCapsule, new(actorCentre, Quaternion.Identity, Vector3.One)));
engine.Dynamics.Step(new(world, dt, 1, ReadOnlyMemory<DynamicsAction>.Empty));
```

- Any body created with `Create*Body` takes it (the bodies a chain, ragdoll
  or severed part owns stay with their owner). From the next step it is
  kinematic and goes from where it is to the placement by the end of that
  step, at an even pace through all of its substeps (soft-body
  substeps, and every step of `Step(steps: n)`). Contacts carry its
  velocity in each substep rather than one jump. The transform has unit
  scale, as in `Reset`.
- The step uses the placement up. A step with no new one leaves the body
  where it is, at rest; a second call before the same step replaces the
  first.
- Nothing pushes it: contacts, joints, ropes and water do not move it, and
  step actions and point impulses on it do nothing. Its axis locks do not
  restrict the placement.
- It meets simulated bodies, chain beads, simulated ragdoll bones and free
  soft-body particles by its own `CollisionGroups` and `CollisionMask`, as
  any body does, and its contacts show in `Read` and `ReadWorld`. It does not
  collide with the bound static environment or with other kinematic bodies
  (animated ragdoll bones, other actors' bodies):
  the product moves it from its actor, and a wall must not stop it.
- `Dynamics.ReleaseBodyKinematic(body)` makes it simulated again from the
  next step, with the velocity it moved with in its last substep; gravity,
  damping and locks apply again. Releasing a simulated body does nothing.
- `Read`, `StepAndRead` and `ReadWorld` report it as any body: where it is
  after the step and the velocity it moved with. `RebaseWorldOrigin` moves
  it, and a placement given for the coming step, with everything else.
  `Reset` teleports it (a cut or respawn) and it stays kinematic. `UpdateBody`
  keeps it kinematic with its placement; `Replace*Body` makes a new,
  simulated body. Ropes, joints and chains attached to it follow it.

The actor does not feel what it pushes, and nothing couples the Spatial
character controller to Dynamics: the product moves one body per actor near
things that should part around it. How quickly a pushed chain settles back
is its damping, which the product tunes. The solver mechanism is the one
[animated ragdoll bones](ragdolls.md#animated-bones) use.

## Kinematic character coupling

One optional tether participates in the character step. For a dynamic anchor,
the product calls `Dynamics.ObserveAnchor`. It reads the live body's anchor point,
point velocity, centre of mass and impulse response (inertia and locked axes
included). C# never duplicates those calculations.

The character integrates after controlled/external velocity, gravity and
platform departure, and before `move_and_slide`, relative to the anchor's point
velocity. When displacement exhausts slack it removes the outward radial
component and keeps the tangent. Corrections are collision-swept, never
teleported, within the character controller's query and recovery budgets. Terrain can leave
the constraint unresolved; the step receipt's tether fact reports that
instead of corrupting motion.

The tether fact carries a reaction impulse at the observed anchor point. The
character's effective mass and the anchor response share the correction, capped
on both sides by the controller's maximum dynamic impulse (500 N·s by default);
saturation is reported. The product
applies the reaction through `Dynamics.StepWithReactions` at its chosen update
order. The reaction is an ordinary impulse plus torque about the observed centre
of mass; applying it twice applies it twice. The character step never steps
Dynamics itself.

## Floating bodies

`Dynamics.SetWater` gives a world water, and holds until replaced. Every dynamic
body of the world floats in it by its own shape and mass, those that are made later
or break off a [voxel body](voxel-bodies.md) too, so once is enough. Name bodies in
the request and it acts on them alone. Water is flat planes
(`DynamicsWaterPlane`: a horizontal surface over a rectangle of x and z, a
horizontal current, a density, and linear and angular drag rates),
[water fields](water-fields.md) (`DynamicsWaterFieldEntry`),
[oceans](ocean.md) (`DynamicsOceanEntry`) and
[voxel places](place-water.md) (`DynamicsPlaceWaterEntry`). A body whose centre
is inside a place floats in that place's water or, where it is dry there, in
none. Elsewhere a floating body takes the first
field whose wet cells lie under its centre (the surface and current that
field's latest snapshot reports there, read as each step begins), else the
first plane whose rectangle holds its centre, else the first ocean with water
there. It floats in that one alone, so a river boat that passes the mouth goes
from the river to the sea and is never carried by both.

```csharp
engine.Dynamics.SetWater(new DynamicsWaterRequest(world,
    new[] { DynamicsWaterPlane.Still(min, max, surface).Flowing(new Vector2(1, 0)) }));
```

`new DynamicsWaterRequest(world, water, new[] { raft, barrel })` is for those two
alone, and `request.For(references)` for bodies known by a `DynamicsBodyReference`,
as the pieces of a voxel body are. A body that floats in none costs about half a
microsecond a step: 300 dry pieces 0.12 ms.

Every solver substep, the part of the body's shape under the surface pushes up
at its centroid with the weight of the water it displaces, so an offset load
tips a raft until the shifted centre of buoyancy balances it, and it rights
itself when the load goes. Drag moves the body's velocity toward the current
and slows its spin, at the plane's rates per second scaled by the submerged
fraction. A light body on a stiff waterline bobs quickly; its drag settles it
(`DynamicsWaterPlane.SettlingDrag`, 3 a second, settles a 180 kg raft within a
few seconds). It comes to rest at the draft its mass, its shape and the
density give, whatever the drag, and with no drag it bobs on as it began.

- Submerged volumes and centres of buoyancy are exact for spheres, boxes and
  convex hulls, and for capsules and cylinders upright or lying down; a tilted
  one's cylinder and ends are integrated in slices cut exactly by the surface,
  within 1e-6 of the submerged volume, from the first centimetre of immersion.
- `DynamicsReadout.Water` reports, for the body's latest step, whether it
  floats, its submerged fraction at the last substep, and the buoyancy, drag
  and water torque (the buoyant moment and the angular drag) averaged over the
  step's substeps.
- The coupling is one way: the water does not feel the body, and the body does
  not displace it.
- A floating body that keeps to its place, within 2 mm and a quarter of a degree,
  falls asleep there, and wakes when the water about it rises or falls by about
  2 cm, flows otherwise, or goes. What lies on the ground under water sleeps on
  until the water's load on it changes by a fifth of what presses it down, and
  what a current jams against something counts that pull as well. What
  sleeps in or over water is looked at in every eighth call of the step, so it may
  answer that much later. What floats by a [hull](#hulls) of its own never sleeps.

`fixtures/csharp-floating-bodies` floats a raft, a ball, a lying capsule, a punt
(one convex hull) and a catamaran (a body of several shapes) at their Archimedes
drafts, tips the raft under a load, and holds a raft in a river current on a
tether.

### On waves

An ocean's waves move under a body at every solver substep. A step reads them
as it begins, and through its substeps the surface it found moves on at its own
speed: soft bodies that take four substeps do not have the sea read four times. The water a small
body floats in is a plane fitted to the waves over its footprint, which leaves
out waves shorter than the body. The water pushes square to that plane, as its
pressure does under a wave, and upward with the weight of the water displaced.
A body therefore leans with a long swell, slides down its face and moves with
the water in it.

The waves keep the world's own time. They advance by the steps the product
takes and stay by the presentation time the sea is drawn at, so a world that
steps at 60 a second under updates at 144 still rides an even sea. After a jump
in time the next call's step takes the waves there. A step's `WaterAhead` says
how far past the time the call commits those waves are, for
`OceanSampleRequest.Ahead`. It is about 0 for a world stepped with the
product's updates.

### Hulls

A ship floats by the space inside it, not by its planks.
`Dynamics.SetHull(body, cells, drag)` floats a body by a hull instead of by its
collision shape: boxes in the body's own space that together fill the space
water stays out of. Each takes the water over its own centre, so a ship pitches
over a swell shorter than itself and bridges a chop.

```csharp
HullForm form = new(Center: default, HalfExtents: new(4, 2.2f, 15), Bow: 0.1f, Stern: 0.75f, Floor: 0.6f);
HullDisplacement laden = form.At(draft: 1.8f);           // its weight in water, and where to centre it
DynamicsBody ship = engine.Dynamics.CreateBody(world, at, new BodyShape().Planks(form, planking: 0.2f), properties);
engine.Dynamics.SetHull(ship, form.Cells(along: 12, up: 2, across: 3), DynamicsHullDrag.Ship);
engine.Dynamics.SetWater(new DynamicsWaterRequest(world, ocean, new[] { ship }));
engine.Ocean.SetDryVolumes(shipObjectId, form.Inside(planking: 0.2f));
```

Three things are the product's to say, each on its own:

- **What it weighs.** The body's mass, centre of mass and inertia. A ship floats
  level when its mass is that of the water it displaces at its draft
  (`HullForm.At`) and its centre of mass is straight over or under the centre
  of that water. The lower the mass, the stiffer it is.
- **What it displaces.** The cells, up to the edge water would pour in over. An
  open hold is part of that space, so an open boat does not fill. Cells must
  not overlap. How finely a hull is cut changes neither its draft nor its
  damping, only how short a wave it feels.
- **What is dry inside it.** The [dry volumes](ocean.md#dry-spaces) of its
  drawn object.

`DynamicsHullDrag` is the water's resistance along each of the body's own axes,
for each kilogram of water displaced: `Linear` per second, and `Quadratic` per
metre for a force that grows with speed squared. A keel is a high x and a low
z. Turning meets the same resistance through how fast each cell turns past the
water, so the y value settles a roll and the x value a yaw. The drag a water
entry names is for bodies without a hull.

`DynamicsReadout.Water` reports a hull as it does a shape. A hull holds until
replaced, `SetHull` without cells takes it away, and a replaced body needs its
hull set again. Flooding, bending and wakes are not simulated.

## Tests

- `svc-collision` solver tests cover:
  - hanging weight and a single catch;
  - momentum exchange and determinism;
  - slack catch, swing and release energy;
  - off-centre anchors with unequal masses;
  - reeling rate and edit continuity;
  - reach refusal;
  - locked axes;
  - a settling stack;
  - bodies of several shapes: weight, draft and outline as the whole they make
    up, a ball lying in a tray as one contact, a gate to pass through, rays, and
    a barrel that rolls and one that stands;
  - static-scene rebinding;
  - rope survival across body replacement;
  - translation;
  - kinematic bodies: reaching a placement at an even pace, staying put,
    pushed by nothing, rebase, replacement, reset and release, and waking
    what they meet;
  - a kinematic capsule walking at 1.5 m/s through a pinned banner and a
    figure's limp arm, parting them without passing into them, and both
    settling back.
- The bridge tests cover chains, terrain contact, contact suppression,
  character reactions, light-anchor catch energy and world-origin rebasing,
  and a kinematic capsule walking at 1.5 m/s through a hanging chain: the
  beads part without passing into it, it ends where it was placed, released
  it keeps walking, and the chain settles back.
- `svc-collision` hull tests hold a barge to the textbook: its draft and its
  list under cargo moved aside, however it is cut; its roll's period and
  damping; a long swell it rides, a chop it bridges, and a beam swell that
  leans it no further when it is tender; righting from its side, floating
  upside down, and slipping along its keel and not across it.
- The bridge's ocean tests moor a buoy where an analytic crest passes, and sail
  a vessel through a jump in time, a moved world origin and a lock over the
  sea.
- `svc-collision` floating tests cover box, sphere and lying-capsule drafts
  against Archimedes, capsule ends against closed forms and fine sampling,
  angular drag in the reported torque, tipping under an offset load against hydrostatics and
  righting, a current carrying a raft, and bodies outside the water or not
  named; the water field tests float a box on a field's river.

Rope meshes and climbing are not part of this service. Hinges, cones and
ragdolls are in [limited joints and ragdolls](ragdolls.md); cloth and elastic
volumes are [soft bodies](soft-bodies.md).
