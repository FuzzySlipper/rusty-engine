# Limited joints and ragdolls

`Dynamics.SetJoint` links two bodies of a Dynamics world with a hinge or a
cone, each with limits and damping. `Dynamics.CreateRagdoll` builds a ragdoll
from them: one body per chosen bone of an animated character. The ragdoll
spawns at the pose the character was drawn in and moving as it moved. While
it lives, the skeleton follows the bodies as a layer over its
[pose](skeleton-poses.md), mixed in by a blend weight. A
[driven](#driven-ragdolls) ragdoll's links pull its bones toward the
animated pose with motors, so it can take a hit and recover.

```csharp
// The fall, and the hit that causes it, of a resident published before.
DynamicsRagdoll ragdoll = engine.Dynamics.CreateRagdoll(new(world, resident, bones, links,
    CollisionGroups: 1, CollisionMask: uint.MaxValue, Friction: 0.8f, Restitution: 0,
    LinearDamping: 0.05f, AngularDamping: 0.3f, Blend: 1));
engine.Dynamics.ApplyRagdollImpulse(new(ragdoll, Bone: 1, hitPoint, hitImpulse));

// Every update: step the world as usual; the skeleton follows its bodies.
engine.Dynamics.Step(new(world, dt, steps, ReadOnlyMemory<DynamicsAction>.Empty));
DynamicsRagdollResult fallen = engine.Dynamics.ReadRagdoll(ragdoll);

// Getting up: play a clip and blend the ragdoll out, then dispose it.
engine.Dynamics.SetRagdollBlend(new(ragdoll, weight));
ragdoll.Dispose();
```

`fixtures/csharp-ragdoll` drops the joint-attachment fixture's character from
its idle pose with a hit to the chest (`ragdoll.fall`), and blends it back to
idle (`ragdoll.getup`). It also stands the character in its idle as a driven
ragdoll (`ragdoll.stand`), hits its chest so it sways and comes back
(`ragdoll.hit`), and weakens its motors so it falls (`ragdoll.weaken`).
`ragdoll.inspect` reports:

- when the ragdoll came to rest;
- how close its shapes came to the floor;
- the hinges' least flexion;
- its pose 480 steps after the hit, so that falls can be compared;
- for a driven ragdoll, how far its bones turned from the idle pose, and
  from the pose they held when hit.

## Joints

A `DynamicsJointRequest` names a caller-selected joint ID, two bodies of one
world, and a frame on each body: a body-local anchor and rotation. The X axis
of a frame is the hinge or twist axis, and angles count from where the two
frames coincide.

- `DynamicsJointLimits.Hinge(min, max)` turns about X only, between `min`
  and `max` radians.
- `DynamicsJointLimits.Cone(swing, twistMin, twistMax)` keeps the second
  frame's X axis within `swing` of the first's (a round cone) and twists about
  it between `twistMin` and `twistMax`.
- `Damping` (N·m·s per radian) resists turning about the hinge or twist axis,
  so limbs settle instead of swinging. A cone's swing has no damping of its
  own: use the bodies' angular damping.

The joint's two bodies collide with each other only with `ContactsEnabled`.
Setting an existing ID replaces that joint, and `RemoveJoint` releases it.
`UpdateBody` keeps a body's joints. Destroying the body, or replacing it with a
new handle, removes them. Joints are Rapier
impulse joints in the world's live solver. The bodies they hold are solved as
finely as those on ropes ([rope physics](rope-physics.md#time-lengths-and-readouts)).
The joints a ragdoll spawns with take twelve small steps instead of 32: its
bones weigh much the same, and a heap of figures is one group to the solver.
A rope or a joint of your own on a bone gives that bone, and what it touches,
the full number.

## Describing a ragdoll

A ragdoll description belongs to the product, per rig. It is a list of bones
and a list of links. Joint indices are those of `Animation.ReadJoints`.

**Bones.** Each `DynamicsRagdollBone` is a body hanging from a rig joint:

- It spans from that joint to where `EndJoint` is at rest. A bone with no end
  joint (`NoEndJoint`; a head or a hand) spans `Length` metres along the
  joint's +Y.
- `Capsule` takes `Radius`.
- `Box` takes `Radius` as its half width along the joint's X and `HalfDepth`
  along its Z.
- `Mass` is in kilograms; inertia follows from the shape.
- The builders are `DynamicsRagdollBone.Capsule`, `CapsuleAlong` and `Box`.
- `Animated` (`FollowingPose()`) bones are not simulated: see
  [animated bones](#animated-bones).

**Links.** Each `DynamicsRagdollLink` joins a `Parent` bone to a `Child` bone
at the child's joint:

- `Axis` is the hinge or twist axis in the child joint's own frame at rest.
- Limits count from the rest pose, so they mean the same turn whatever pose
  the ragdoll spawns in.
- A cone's axis is usually the bone (+Y in most rigs). An elbow or knee
  hinge turns about whichever joint axis is perpendicular to its bend. Rigs
  differ even between the left and right side, so read the axes off the rest
  pose before writing them down.

**Choosing bones.** Simulate the skeleton's root, the joint every simulated
bone descends from (`Hips`, or `Hip` in Tripo rigs). Unsimulated joints keep
their clip pose relative to their parent, so:

- an unsimulated root stays standing where the clip put it;
- a spine or skirt hanging from it then stretches from there to the fallen
  body.

Joints between simulated bones (twist bones, an unsimulated chest between the
spine and the neck, fingers) follow their parent.

**Collision.**

- Linked bones never collide with each other.
- Other bones of the ragdoll, and other ragdolls, collide by `CollisionGroups`
  and `CollisionMask`, as ordinary bodies do. Give ragdolls a group their mask
  leaves out to keep them from touching each other.
- Shapes that overlap at rest without a link push apart on the first step.
  Choose radii that keep unlinked bones apart.
- Ragdoll bodies collide with the world's bound static environment
  (`BindWorldCollision`).
- A character meets them by their own shapes when its step names the world
  ([character steps](csharp-lifecycle.md#character-steps)): it stands on or is
  stopped by a bone of `SolidMass` or more and goes through lighter ones.
  Without that it sees only the obstacles the product passes it.

## Lifecycle

**Creating.** `CreateRagdoll` refuses with `CSHARP_RAGDOLL_POSE` until the
Engine has posed the instance: in any call after the one that published it.
It needs no renderer, so it works in the headless test host too.

- It spawns the bodies at the joints drawn for the previous call.
- A bone may spawn in a wall, as a hand does that leans on one. The wall lets
  go of what is still more than 2 cm in after a sixth of a second, and that is
  drawn towards the figure's middle at 1 m/s until it is out. After three
  seconds it is left where it is.
- After two evaluations of the pose, it gives them the velocities that pose
  was moving with.
- It links them, and places the bones at `Blend`.
- A refused ragdoll leaves no bodies or joints behind.

The ragdoll's joint IDs count down from `ulong.MaxValue`, so product joints
should use smaller IDs.

**Every step.** After each `Step`, `StepAndRead` or `StepWithReactions` of its
world, a ragdoll places each bone at its body. The bones form one layer over
the instance's pose, after the clips, IK and the product's own overrides. The
blend mixes each placed bone's transform relative to its parent between that
pose and the bodies, so the skeleton blends as one pose:
- blend 0 leaves the product's pose unchanged;
- bones keep their length at any blend;
- a ragdoll lying exactly in the product's pose changes nothing.

**Reading and hitting.**

- `ReadRagdoll` returns each bone's joint placement in the world, the blend,
  and `Resting`: true once every body sleeps. Sleeping bodies do not move, so
  a resting ragdoll does not jitter.
- `ApplyRagdollImpulse` applies an impulse at a world point of one bone's
  body, as a hit does.

**Getting up.**

- `SetRagdollBlend` mixes the bodies over the clips from 0 to 1 (a value
  outside clamps, and NaN is 0). To get up, play the get-up clip and lower
  the blend over a few updates.
- The bodies keep simulating while the blend changes.
- Move the character's appearance to where the ragdoll lies before it stands:
  the clips draw it at its own placement.

**Severing.** `Dynamics.CreateSeveredPart` cuts one bone's subtree off the
character as its own body ([severed parts](csharp-capabilities.md#severed-parts)).
A ragdoll created after the cut should leave those bones out.

**Disposing.** Disposing the ragdoll removes its bodies and joints and releases
the bones to the clips. Destroying its world ends it too. Destroying its
instance leaves the bodies simulating until the ragdoll is disposed.

**Determinism.** A world steps deterministically: the same world history and
inputs give the same fall. A world that has held other bodies carries their
history in Rapier's arena and pair order, so the fixture starts each fall in
a fresh world.

## Animated bones

An animated bone's body follows the instance's pose kinematically: before
each step it moves to where the pose will be by the end of the step (the
latest evaluated pose carried forward by its latest motion), and the
ragdoll never places it. Simulated bones linked to it hang from it, and
other bones and soft bodies collide with it. So a ragdoll can be:

- a cape, tail or hair on a character playing its clips: animated body
  bones, simulated bones linked below them;
- shapes that keep cloth off a character: animated bones alone
  (`fixtures/csharp-cloak-comparison` gives its soft cloak torso boxes and
  limb capsules this way).

A sudden change in the pose's motion lags a step. Animated bones never
sleep.

A body the product moves itself, such as an actor's capsule walking through
a hanging figure, is a [kinematic body](rope-physics.md#kinematic-bodies):
it pushes simulated bones aside the same way.

`SetRagdollWind(new(ragdoll, wind, drag))` blows air past the simulated
bones from the next step on, in every substep, until set again: each feels
`drag × area × v|v|`, `v` the air's speed through it. A box bone is a plate
pushed along its depth (the joint's Z), a capsule a cylinder pushed across
its length. `drag` is a soft body's (`FlagDrag`, 0.6, for cloth), and with
no wind it still drags a bone that moves. A drag of 0 stops it.

## Driven ragdolls

`SetRagdollDrive` gives each link a motor that turns its child bone toward
the turn it has from its parent in the instance's pose, as the clips, IK and
the product's pose overrides make it (not the ragdoll's own layer). A product
aims the ragdoll at a pose of its own by setting those overrides.

```csharp
// Stand under motors, the hips held to the animation.
DynamicsRagdollLinkDrive[] strong = [.. links.Select(_ => new DynamicsRagdollLinkDrive(
    Stiffness: 600, Damping: 40, MaxTorque: 1500))];
engine.Dynamics.SetRagdollDrive(new(ragdoll, strong, DynamicsRagdollRoot.Kinematic));

// A hit sways it and the motors bring it back; to fall, weaken them and
// let the hips go.
engine.Dynamics.ApplyRagdollImpulse(new(ragdoll, Bone: 1, hitPoint, hitImpulse));
DynamicsRagdollLinkDrive[] weak = [.. links.Select(_ => new DynamicsRagdollLinkDrive(20, 2, 20))];
engine.Dynamics.SetRagdollDrive(new(ragdoll, weak, DynamicsRagdollRoot.Simulated));
```

- **Strength.** One `DynamicsRagdollLinkDrive` per link, in the links'
  order: a spring of `Stiffness` (N·m per radian) with `Damping`
  (N·m·s per radian), never with more than `MaxTorque` (N·m) about each
  axis. All zero leaves a link limp. Set the drive again at any time to
  change strengths; an empty list stops driving. Links past a shorter list
  go limp and a negative strength counts as zero, each with one
  `CSHARP_RAGDOLL` warning; a strength that is not finite is refused.
- **Root.** `Kinematic` moves the root bones (those no link has as its
  child) to their place in the pose by the end of each step, at an even pace
  through its substeps, as animated bones move, so the character stays
  where its animation puts it; the ragdoll does not place them.
  `Simulated` lets them fall with the rest; switching keeps the velocity
  they moved with, so a running character carries its momentum into a
  knockdown.
- **Each step.** Before every `Step`, `StepAndRead` or `StepWithReactions`
  of its world, a driven ragdoll aims at the pose the last call evaluated. A
  ragdoll whose instance is gone keeps its last aim.
- **Hinges.** A hinge reaches only the turn about its axis, so a bone whose
  pose bends off that axis holds the nearest turn it can (the fixture's
  elbows and knees sit about 0.2 radians from the idle pose).
- Motors are a second Rapier joint per link beside the limited one, since
  Rapier's coupled cone axes take no motor. The limits still hold.
- `ApplyRagdollImpulse`, `ReadRagdoll` and the blend work as for any ragdoll.
  A kinematic root never sleeps, so a ragdoll held by one never reads
  `Resting`.
