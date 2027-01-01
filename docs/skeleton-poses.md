# Skeleton poses

`Animation.SetPose` lets a product drive the skeleton of an animated mesh:
arms that reach for things, heads that look at them, fingers that curl, and
skeletons that follow simulated bodies. `Animation.ReadJointPose` reads back
the pose that was drawn, so the product can work from the actual pose.

```csharp
ReadOnlySpan<AnimationJointInfo> rig = engine.Animation.ReadJoints(bodyResource).Span;
uint arm = AnimationJoints.IndexOf(rig, "RightArm");
uint forearm = AnimationJoints.IndexOf(rig, "RightForeArm");
uint hand = AnimationJoints.IndexOf(rig, "RightHand");
uint finger = AnimationJoints.IndexOf(rig, "RightHandIndex1");

// Every update, with the clips still playing underneath:
engine.Animation.SetPose(new(instance,
    new TwoBoneIk[] { new(arm, forearm, hand, PoseSpace.World, doorHandle, elbowPole, Weight: 1) },
    new[] { JointOverride.AddLocalRotation(finger, curl, gripWeight) }));

// The next update: the pose drawn for this one.
AnimationJointPoseResult drawn = engine.Animation.ReadJointPose(instance);
Vector3 handAt = drawn.Joints.Span[(int)hand].World.Translation;
```

`fixtures/csharp-skeleton-poses` reaches a circling target with a fixed pole,
curls a finger over the idle clip, and checks the drawn hand against the
target it was given (`pose.inspect`, `pose.curl <0..1>`, `pose.reach <bool>`,
`pose.far <bool>` for a target beyond reach).

## Fitting to a held model

To fit fingers to a held prop, read the drawn joints with `ReadJointPose` and
place probe points along each finger segment. Then ask
`Animation.QueryModelSurface` how far each probe is from the prop's own
triangles, and whether it passed inside, with the prop at the transform it is
drawn with
([model surface queries](csharp-product-project.md#live-content-from-product-owned-sources)).
Curl a joint until its probes come within reach. Both answers are in the
caller's space, so a viewmodel is fitted in camera space without entering
collision.

## Joints

`ReadJoints(resource)` lists the admitted rig's skin joints, sorted by joint
name. A joint's position in that list is the index pose controls and joint
reads use; `Parent` is its parent's index, or `uint.MaxValue` for a root. The
names are the exact authored glTF names, as for
[joint attachments](portable-assets.md#mesh-to-joint-attachments). A GLB
without a skin has no joints, and pose controls on it do nothing, with a
`CSHARP_ANIMATION_POSE` warning.
A mesh's skin has no joint limit of its own: a vertex names its joints in
16 bits, so a skin can hold up to 65,536 joints, and cloth or hair bones
added to a 14-bone rig cost a palette row each. Gaussian splats are the
exception: one primitive indexes at most 256
([splat characters](splat-characters.md)).

## Order

A pose is evaluated in this order:

1. **Clips.** Playback or a controller samples the clips and blends them over
   the rest pose; then the clip layers apply in order. [Morph
   weights](#morph-targets) follow the same steps, and the product's then lie
   over them.
2. **Two-bone IK**, in list order.
3. **Joint overrides.** Parents are applied before children; one joint's
   overrides apply in list order.
4. **Twists**, in list order.
5. **Ragdoll layers.** A [ragdoll](ragdolls.md) places its bones as one
   layer over the result, mixed in by its blend weight.
6. **Override scales.** Children are scaled before parents.
7. **Skinning.** Joint attachments then hang from the result.

## Clip layers

`Animation.SetLayers` lays clips over what an instance plays (its playback
or its controller) at times the product gives. Use it to mirror another
simulation's animation layers, or to drive layered animation without a
graph. Each layer is one clip at a time, with a weight from 0 to 1:

- **Override** moves the joints the clip animates toward its pose.
- **Additive** adds the clip's change from its pose at a reference time:
  translation is added, rotation is applied after the joint's, and scale is
  multiplied. This is a delta clip.

A layer changes only the joints and properties its clip has channels for;
the others keep the pose below. Optional joint weights limit a layer to the
joints listed, each with its own weight. Layers apply in order, so a later
override replaces what an earlier additive layer added. Clips are indexed by
their position in `ReadClips`, which includes associated
[clip packs](portable-assets.md#animation-clips-and-clip-packs).

To hold a streamed base clip and its overlays at given times, sample the base
with `Sample` playback (or lay it as the first override at weight 1). Then set
the overlays every update. The list replaces the previous one, and an empty
list clears it:

```csharp
uint parry = AnimationClips.IndexOf(clips, "layer_parry_A");
uint breathe = AnimationClips.IndexOf(clips, "breathe_delta");
engine.Animation.SetPlayback(new(instance, AnimationPlaybackKind.Sample, mainSequence,
    AnimationLoopMode.Once, 1, 1, false, 0, false, mainCycle));
layers.Clear();
layers.Override(parry, parryCycle, parryWeight, armWeights);
layers.Additive(breathe, breatheCycle, 1);
engine.Animation.SetLayers(layers.ToRequest(instance));
```

Times are fractions of the clip by default, or seconds with `normalized:
false`. Layers are evaluated before IK and joint overrides, by the same code
for the drawn pose and in `SampleJointPose` of the current playback. A sample
of an explicit clip time does not include them. `fixtures/csharp-animation-layers`
lays a waving arm at half weight and an additive nod over a run.

## Two-bone IK

`TwoBoneIk(root, mid, end, space, target, pole, weight)` rotates `root` and
`mid` so `end` reaches `target`. The chain bends in the plane through `root`,
`target` and `pole`, with `mid` on the pole's side, so a moving target never
flips the elbow. `mid` must descend from `root` and `end` from `mid`; twist
joints between them follow. A target beyond reach straightens the chain toward
it. `space` is `Model` (the instance's own space) or `World`. `weight` mixes
both turns in from 0 to 1.

### Feet that stay where they are

The Engine puts no feet down: a walking clip's feet slide wherever the body does not go just as
the clip was made for, in every start, stop and turn. A product can keep them still with what is
here. The [hand-over fixture](../fixtures/csharp-handoff/README.md) does, in `Steps.cs`, which
says where the feet are, and `Villager.cs`, which poses the legs:

1. Keep both footprints in the scene, and move one only while it is that foot's turn in the clip.
   Put it where the body will be in the middle of the time the foot then stands.
2. Play the clip with `AnimationPlaybackKind.Sample` at the phase the steps are at, and sample
   it with `SampleJointPose` for the hips as they will be drawn.
3. One `TwoBoneIk` a leg, thigh to foot, in `World`, with a pole halfway down the leg and ahead of it.
   A pole beside the clip's own knee can come to lie on the leg's line, and the knee then flips.
4. `JointOverride.Orient` for the foot and the ball, so that the heel rises over toes that stay.
5. Where a leg would be too short, lower the instance's placement. An override of the pelvis runs
   after the IK and would take the feet with it.

Take the distance a clip covers out of it first, or the body moves twice.

## Overrides

A `JointOverride` sets a joint's rotation, translation and/or scale, mixed
over the pose below it by `weight` (0 to 1):

- `Local`: the joint's value relative to its parent. With `Additive`, the
  rotation is applied after the evaluated one (a curl over the clip), and the
  translation is added.
- `Model` or `World`: the joint is placed there and its descendants follow.
  It keeps its evaluated scale. With `Additive`, the rotation turns the joint
  about its own origin around that space's axes, on top of its evaluated
  placement, and the translation moves it along them: a fixed turn the
  clips do not carry, such as arms held further out from a wide skirt.

One joint's overrides apply in list order, whatever their space: a `Model`
placement followed by an additive `Local` turn keeps the turn, and the
reverse order keeps the placement.

Each override's weight is its own. A placing (`Model` or `World`) value
moves its joint from where the pose below puts it toward the placement, and
its descendants follow. A zero weight changes nothing, and a full-weight
placement reaches its target whatever its ancestors' weights.

A scale (`OverrideScale`, uniform, 0 or more) is the joint's local scale in
every space, with `Additive` multiplying the evaluated one. It applies last,
after ragdoll layers, about the joint where it is drawn, and its descendants
follow. Scale 0 collapses the joint's subtree into the joint: a first-person
body hides its head and arms by scaling the head and each shoulder to 0, and
the rest of the body keeps its clips. Read back, the joint has scale 0 and the
identity rotation; anything attached under it collapses with it.

`JointOverride.LocalRotation`, `AddLocalRotation`, `Place`, `Orient` and
`LocalScale` build the common cases.

## Twists

A limb's skin turns badly when one joint takes a whole roll. Rigs therefore
carry twist joints that share it, and a `JointTwist(joint, from, to, share,
kind)` turns `joint` to its share of a roll about the line from `from` to
`to`. Twists run after IK and overrides, so they share the roll those drew.
`kind` says whose roll it is:

- **`Follow`** (the default): how far `to` has rolled relative to `from`. A
  rolled hand otherwise puts its whole roll at the wrist; with the forearm's
  twist joints taking part of it (`from` the lower arm, `to` the hand), the
  forearm turns with the hand.
- **`Counter`**: how far `from` has rolled relative to its own parent. A
  twist joint hung from the upper arm is carried round by the arm's whole
  roll, which tears at the shoulder. A negative share turns it back (`from`
  the upper arm, `to` the lower arm, -0.8 near the shoulder and -0.2 near the
  elbow). A single reach swings a limb without rolling it, so what moves these
  is an override that rolls the limb, or one reach over another.

For either kind:

- Only what was added since the clip pose counts, so a clip that animates its
  own twist joints keeps them.
- A turn the joint inherits from a twist joint above it counts toward its
  share, so on a chain each ends at its own share in any order.
- The joint turns about its own origin and its descendants follow, except
  `to` and its own: they stay where IK and overrides put them. A twist joint
  between the lower arm and the hand leaves the hand on its target.
- A roll is read the short way round, within half a turn of the clip. A clip
  may roll a limb as far as it likes, but a product that *adds* more than half
  a turn on top sees a joint with a fractional share jump there.

The `AnimationPoseRequest` constructor without twists sends none.

### The standard full-body rig

`Ue5HumanoidRig` describes the skeleton new characters are made on, Asset
Studio's `ue5-core-82` (UE5's joint names and axes, +Y up, facing +Z): its
joints, spine, limbs, hands, gaze joints, face morph targets and all sixteen
twists. It is data for the product to use on characters it knows are on that
rig; the Engine reads no rig from a file.

```csharp
AnimationJointInfo[] joints = engine.Animation.ReadJoints(model).ToArray();
JointTwist[] twists = RigTwist.Resolve(joints, Ue5HumanoidRig.Twists); // once per model
RigLimb arm = Ue5HumanoidRig.RightArm;
TwoBoneIk reach = new(Joint(arm.Upper), Joint(arm.Lower), Joint(arm.End), PoseSpace.World, target, pole, 1);
engine.Animation.SetPose(new(instance, new[] { reach }, turns, twists));
```

`Joint` here is `AnimationJoints.IndexOf(joints, name)`. First-person arms
have [a rig of their own](first-person-held.md#the-standard-first-person-rig).

## Morph targets

An animated GLB's primitives may carry glTF morph targets
(`targets[i].POSITION`), with a skin or without one. Each node that draws
such a mesh has weights of its own: two nodes that share a mesh, or two
meshes whose targets have the same names, move apart. A target's weight comes
from, in order:

1. **Rest.** The weight it was authored at: the node's `weights`, or else its
   mesh's, or else 0.
2. **Clips.** A clip's `weights` channels play on the same clock as its joints
   do, through playback, scrubbing, loops, cross-fades and controllers, by
   their own interpolation (step, linear or cubic spline). A clip with no
   other channels plays for as long as they last.
3. **Clip layers.** An override moves the weights its clip has channels for
   toward them, and an additive layer adds their change since its reference
   time. A layer limited to joints weighs a node's targets by that node's
   joint weight, so the targets of a node that is no joint, as a skinned mesh's
   own node is, stay as they are.
4. **The product's weights**, by `SetMorphWeights`.

A [clip pack](portable-assets.md#animation-clips-and-clip-packs)'s weight
channel plays on the node of its name, and on the targets that both name
alike; from a pack that has the node without the mesh, it plays on the targets
in their order. Targets the mesh lacks are left out.

`ReadMorphTargets` names the targets in the order `SetMorphWeights` weighs
them: each mesh's `extras.targetNames`, or a target's index in its mesh where
it has none. A name is listed once, and its weight goes to every node's target
of that name.

```csharp
ReadOnlySpan<AnimationMorphTarget> targets = engine.Animation.ReadMorphTargets(bodyResource).Span;
float[] weights = new float[targets.Length];
float[] shares = new float[targets.Length];
for (int i = 0; i < targets.Length; i++)
{
    if (targets[i].Name == "mouth_open") (weights[i], shares[i]) = (.6f, 1);
}
engine.Animation.SetMorphWeights(new(instance, weights, shares));
```

A weight of 0 is the mesh as modelled and 1 the target's whole delta. A share
is how much of the target the product takes: it is drawn at
`clip + (weight - clip) * share`, where `clip` is what steps 1 to 3 give. At 0
the target is left to the clips, and at 1 it takes the product's weight whole.
A target without a share has 1, so weights alone (`new(instance, weights)`)
override the clips for every target they list. A target past the end of the
weights is left to the clips. Any finite number is taken as given, negative or
past 1 as glTF allows; a NaN or infinite weight or share is refused with
`CSHARP_ANIMATION_POSE`, since a snapshot could not carry it.

The weights and shares replace the instance's previous ones
and are retained: like `SetPose`, they pose again only when they change, they
are part of the pose the Engine evaluates, so snapshots and captures draw
them, and a replaced instance starts without any. The targets move each vertex
before it is skinned, on the GPU skinning pass or the CPU fallback, and
the joints' culling bounds grow by each vertex's reach times the largest
weight, so a moved vertex is never culled. A primitive without a skin goes
through the same pass and is drawn in its node's place, so each instance has
vertices of its own for it.

Morph targets move positions only: normals keep their rest direction, which
suits small expressions.

## Writing and reading

`SetPose` replaces the instance's whole set of controls. Write it every update
while it changes, as with any other appearance fact; an unchanged set poses
nothing again. Empty lists clear it, and disposing the instance clears what it
left on its object. An IK joint index outside the rig, and any value that is
not finite (a weight, layer time, IK target or pole, twist share, or override
rotation, translation or scale), are refused with `CSHARP_ANIMATION_POSE`,
and the previous controls stay: a snapshot could not carry it, and a NaN
joint is carried by a ragdoll's drive into its bodies.
Anything else is evaluated as given, with one `CSHARP_ANIMATION_POSE`
warning: a weight outside 0 to 1 is clamped, an override, twist or layer
mask joint outside the rig does nothing, an IK chain that does not descend
turns the joints it names, and IK in `Local` space takes its target in model
space.

The Engine evaluates each animated instance's pose once, as each call
settles, at the time the call reached (`animation-pose`'s `AnimatedScene`,
kept with the services' appearance state). Every realizer draws that pose,
the renderer included, and nothing evaluates it again. `ReadJointPose`
returns it, whether or not a frame is drawn:

- the pose drawn for the previous call, which is the clip time and the
  controls of that call;
- each joint's transform in the instance's space (`Model`) and in the scene
  (`World`), placed again whenever the instance or a parent moves;
- the instance's world placement, and the Engine time it was evaluated at;
- `IkChains`, one per `TwoBoneIk` in the order given, from the solve that ran:
  the target and the end joint as drawn (after overrides and layers), each in
  the instance's space and in the scene; `Shortfall`, the scene distance from
  the end joint to the target; and `Straightened`, true when the target lay
  beyond the chain's reach and the solve straightened the chain toward it.
  A product that labels a pose out of reach reads these instead of comparing
  joints with the targets it sent.

`Reported` stays false until a call that published the instance has
settled. No renderer is needed, so the headless test host (`EngineTestHost`)
reads poses, spawns ragdolls and cuts severed parts as a running product
does.

## Sampling at simulation time

`SampleJointPose` poses an instance now, without waiting a call: either a
given clip time, or what the instance plays at the time the call is drawn
at. It uses the evaluator and the playback state the drawn pose comes from,
so it gives the joints `ReadJointPose` will read for the same controls and
placement. Hit shapes and held items can then follow the bones during the update
that decides them, in the test host as well. See
[contact queries](contact-queries.md#pose-sampling).

A pose is evaluated only when it can change: while a clip plays or fades,
while a controller drives it, after a command, or when the instance moves and
its controls read its placement. An unchanged pose is not sent to realizers
again, and the renderer skins only on frames that show a new pose: on the
GPU, from each skin's joint palette, or on the CPU on an adapter without
compute shaders.

## Who reads an animated mesh

The retained model keeps admitted GLB bytes (`animated-mesh-resource/…`,
`clip-pack-resource/…`). [`asset-import`](../rust/crates/asset-import), run by
the services at open, owns admission and every Engine-visible fact: clip ids,
names and declared durations; the rig signature (joint identity is a skin
joint's unique node name) and clip-pack compatibility; material slots; bounds.
Runtime content is trusted, so at open a GLB is only decoded and measured,
named by the content identity the Engine already holds; its checks run in
`rusty asset check`.

[`render-wgpu`](../rust/crates/render-wgpu) `glb.rs` reads the admitted bytes
only to realize them: streams, skins, keyframes, materials, textures. It adds
no admission rule.

[`animation-pose`](../rust/crates/animation-pose) is the one pose evaluator:
it binds clips and clip-pack channels by the identities `asset-import`
defined, and playback timing and completion come from its decoded keyframes;
nothing else reads the declared durations.

Its `AnimatedScene`, kept with the services' appearance state, holds what
each instance plays (playback, fades, controllers, product pose controls,
ragdoll layers and cuts), which the services tell it directly, and evaluates
each pose once as a call settles, at the time the call reached, with the
instance placed as `PresentationWorld` has it. The changed poses go to every
realizer as retained `SetEvaluatedPose` changes, so a rebuilt renderer, a
snapshot and an offline render draw them too; what an instance
plays stays in the services. `ReadJointPose`, ragdolls, severed parts, `once` completions and
`SampleJointPose` of the current playback read the same evaluation, with no
renderer.
