# C# capability map

This is the inventory of Rusty Engine's downstream C# surface.
It is a discovery aid, not a promise that every public Rust function is
available across the generated boundary.

> The product decides. The Engine guarantees.

The product owns application state, gameplay meaning, policy, orchestration,
and its ordinary entity/component model. Engine services provide reusable
host, rendering, spatial, content, persistence, and platform mechanisms. The
boundary is trusted first-party interop; it handles only real ABI, memory
and lifetime concerns.

`Look.Integrate`, `Look.Reset`, `Look.Rebase`, and `Look.Diagnose` are
ordinary managed helpers. Their radian-based state/configuration and copied
receipts require no native context service. `Motion` is native collision
resolution over a call-local `MotionSpatialEntity` view; it does not construct
a second product entity world.

## Generated Engine services

[`IEngineContext`](../csharp/Rusty.Engine) exposes generated named
service families. The declarations originate in
[`csharp-engine-abi`](../rust/crates/csharp-engine-abi), their implementations
live in [`csharp-engine-services`](../rust/crates/csharp-engine-services), and
the ignored `obj/Generated` output is produced by
[`generate-csharp-native-bindings.sh`](../scripts/generate-csharp-native-bindings.sh).
The script fingerprints the ABI crate, the binding generator, itself (it pins
cbindgen), the clang and dotnet versions, and its previous outputs. It skips
the pipeline when none of them changed; delete `obj/Generated/.generation-stamp`
to force a rerun.

| Family | Product-facing purpose |
| --- | --- |
| `Dynamics` | Own native dynamics worlds, bodies, contacts, stepping, collision binding, ropes, limited joints and ragdolls (simulated cape, tail or hair bones on an animated character, in wind), parts severed off animated characters ([severed parts](#severed-parts)), [soft bodies](soft-bodies.md) (cloth and elastic volumes, drawn by the Engine), impulses at a point of a body, bodies the product moves kinematically to push them aside ([kinematic bodies](rope-physics.md#kinematic-bodies)), and bodies floating in water planes or water fields with buoyancy and drag ([floating bodies](rope-physics.md#floating-bodies)). |
| `Motion` | Resolve reusable motion requests. |
| `Kinematic` | Integrate kinematic movement and run bounded motion operations. |
| `Spatial` | Own collision (static collision batches and placed spatial content artifacts optionally admitted off the update, [deferred collision residency](csharp-lifecycle.md#deferred-collision-residency); a product's height function as a [heightfield collider](heightfield-terrain.md#collision)), navigation, character movement proposals, [surface crawlers](surface-crawlers.md) whose up follows the floor, wall or ceiling under them (`ProposeCrawlerStep`) and [surface grids](surface-crawlers.md#navigation) that route them across floors, walls and ceilings (`ReplaceSurfaceNavigation`, `RequestSurfaceNavigationPath`), voxel picking, spatial queries, contact readouts of every collider, posed entity part and world source a volume overlaps or a turning shape meets in order ([contact queries](contact-queries.md)), a diagnostic copy of the resident collision triangles and voxel cuboids in a box ([`ReadCollisionGeometry`](contact-queries.md#collision-geometry-diagnostic)), and session-owned triggers. It can atomically admit collision plus planar navigation from an immutable Engine `ContentReference`, or derive bounded planar projections from the session's retained voxel/static-mesh collision scene under a `CollisionNavigationConfig`, in the call or [on Engine workers off the update](csharp-lifecycle.md#deriving-a-grid-off-the-update), one grid per `GridId` for [agents of several sizes](csharp-lifecycle.md#several-agent-sizes), each walkable only where its agent's whole capsule fits, wider than a cell or not, and explain why a column or edge is refused; navigation also includes distinct planar and volumetric traversal overlays plus bounded weighted queries. Planar path queries run A* over the published cells for the fewest steps, or the least cost when weighted; between equally good cells they prefer the one nearer the goal, then the canonical neighbour order, so a query's path is deterministic. `MaxVisited` bounds the cells a query expands. `EvaluateNavigationStep` returns bounded one-step navigation facts and its path without changing session state; path requests return their cells directly. Registered triggers support activation/retirement and fact-free restore rebasing through generated APIs. |
| `Perception` | Query reusable visibility facts; the product retains AI and awareness policy. |
| `WorldOrigin` | Prepare, inspect, and commit world-origin rebases. |
| `Voxel` | Read and mutate Engine-owned voxel state: edits, residency (optionally rebuilt off the update, [deferred residency](world-streaming-contract.md#residency-and-edits-apply-in-place)), densities and brush edits, implicit field stamps, collision and surface modes per material ([smooth voxel surfaces](smooth-voxel-surfaces.md)). |
| `VoxelContent` | Admit and inspect reusable voxel content resources, including bounded MagicaVoxel objects and retained object presentations. |
| `VoxelScenePresentation` | Project Engine voxel scenes into retained renderer resources, including GreedyCubes face-directed material selection, distance level of detail for reconstructed chunks, and scatter: Engine-placed instanced grass and clutter on the ground around the camera ([smooth-voxel-surfaces.md](smooth-voxel-surfaces.md#scatter)). |
| `Heightfield` | Draw a product-sampled height field as clipmap rings of tiles about a camera or a point, in the scene or the backdrop: the product samples heights, linear colours or terrain layer weights and material indices when asked (`HeightfieldStreamer` samples on worker threads); the Engine meshes, draws, geomorphs and picks the ground ([heightfield terrain](heightfield-terrain.md)). The same height function collides through `Spatial`. |
| `Vegetation` | Grow grass, plants and placed things in tiles about a camera over product-sampled ground, independent of voxel residency: the product samples heights, ground classes, cover and placement records when asked (`VegetationStreamer` samples on worker threads) and chooses layers' meshes, densities, reach and budgets; the Engine keeps the tiles, places copies within budgets and draws them as retained instanced patches ([vegetation fields](vegetation-fields.md)). |
| `WaterField` | Advance regions of column water over a product-supplied bed on an Engine worker, through admitted simulation time: edges (stage, inflow, open), rain and drains, bed edits for dams and breaches; sample surface, depth and current by position from complete snapshots with their age, read every cell, and draw the wet surface with a water material ([water fields](water-fields.md)). |
| `Content` | Read product content admitted by the host, open content bundles and [portable assets](portable-assets.md), and admit product-owned content snapshots. |
| `ContentSource` | Under `rusty dev`, read the product's source content and save format-preserving JSON pointer edits into it ([content source](csharp-product-project.md#content-source)). |
| `AuthoredContent` | Admit and resolve authored catalogs, scenes, prefabs, and related resources. |
| `Graphics` | Create and update renderer-owned materials, meshes (inline meshes and their partitions created and cut off the update with `Deferred`, readable through `ReadResourcePreparation`, and carrying `ProductData`, four values per vertex a [product shader](lighting-and-sky.md#product-shaders) reads as `Surface.product_data`), atlas sprites, sprite batches, synchronized sprite playback, lights, and retained appearance state. Water materials (`MaterialRequest.Water`) tint by depth, foam at the shore, ripple by `NormalScale` with or without a normal map, and absorb and refract what shows through them (`AbsorptionColor`, `AbsorptionDistance`, `Refraction`; [water](lighting-and-sky.md#water)). |
| `Presentation` | Publish presentation effects and diagnostic facts without creating another renderer, including retained ghost-plate captures. |
| `PartsRigs` | Play rig-c 2D parts rigs read from product content and draw them as upright pieces in the world: views seen from headings (each reading draws the one its camera sees, mirrored where asked) on one clip time, clips on layered tracks with alpha, additive layers, crossfades and speed, skins, driven bone values, events and bone positions, one synthetic lighting dome across the figure, a screen-pixel grid with a palette, a pose rate, and placement in a viewport rectangle for live portraits ([parts rigs](parts-rigs.md)). |
| `Puppets` | A trial feature: show Catchlight `.clm` puppets as sprites the Engine draws, one texture per appearance, with an embedded clip played looped or once and named params set over it ([Catchlight puppets](#catchlight-puppets-trial)). |
| `Tween` | Play eased presentation offsets (timelines of hops, squash and stretch, punches, shakes, splines and tints) over published appearance objects, started part way, sought, and sampled or eased without an object, with completion and marker events ([appearance tweens](appearance-tweens.md)). |
| `RenderOutput` | Capture offline images and export GLB from the retained appearance snapshot ([offline images](csharp-offline-images.md)). |
| `Host` | Whether the product can end itself, and the request that ends it (a menu's Quit), in window output only ([quit](csharp-lifecycle.md#quit)); the platform's folder picker and runs of the product's declared tools, with their output and outcome, for a setup screen ([setup steps](csharp-product-project.md#setup-steps-choosing-a-folder-and-running-a-tool)). |
| `ImplicitSurfaces` | Build scalar fields and generate retained meshes from them ([implicit surfaces](csharp-implicit-surfaces.md)). |
| `Animation` | Own animation resources, graphs, controllers, parameters, playback realization, clip packs (skeleton-only GLBs whose clips join a mesh's), GLBs of Gaussian splats skinned on the GPU, their colour multiplier, screen-pixel grid with a palette and pose rate, per-pixel lighting by the world's lights with received cascaded shadows, and shadows cast as their Gaussians or an ellipsoid per joint (`SetSplatAppearance`), a per-instance tint of a marked group of their Gaussians (`SetSplatGroupTint`), and clip packs on other bone lengths bound by joint names with per-clip translation fits ([splat characters](splat-characters.md)), clip layers laid over playback at product-given times and weights (`SetLayers`), pose controls, joint reads and joint poses sampled at simulation time without a renderer (`SampleJointPose`), and exact nearest-point and ray queries against a GLB model's own triangles at a caller-given placement (`QueryModelSurface`, `CastModelRays`). |
| `Audio` | Own audio clips, voices, control, and presentation feedback; per-bus volume, mute and clock, with `Sfx` on world time and `Music`, `Ambient` and `Ui` on host time until a product sets them ([audio buses](recorded-audio.md#buses)); spatial sound through a session's geometry and `QueryArrival` ([world acoustics](recorded-audio.md#world-acoustics)). |
| `Video` | Own one content-backed full-viewport WebM presentation and terminal realization facts. |
| `CameraView` | Retain cameras, offscreen targets, and ordered primary/offscreen view compositions; select one active camera as a convenience. |
| `RendererSettings` | Read the renderer's settings in effect and select its pipeline features and quality at runtime: shadows and their budget, ambient occlusion mode, strength and radius, the render scale, antialiasing (off, 2× or 4× multisampling, the Engine's temporal anti-aliasing and upscaling, or DLSS in a build with it), vsync, the window mode (windowed, maximized or borderless fullscreen), volumetric fog and clouds, screen reflections, clustered lighting and GPU culling. The product manifest supplies the initial values ([renderer settings](lighting-and-sky.md#renderer-settings)); the player's choices in the Engine's video options panel apply over them and are kept for the install ([video options](lighting-and-sky.md#video-options)). |
| `Random` | Provide Engine-owned deterministic streams, keyed draws, and explicit-state compatibility draws. `KeyedRng.Draw(seed, scope, key, minimum, maximum)` is the SDK's managed copy of the keyed draw: it returns what `DrawKeyed` returns for the same arguments, holds no state and allocates nothing, so it may be called from any thread, a [preparation job](world-streaming-contract.md#engine-call-affinity) or sampler included. Scoped streams and every Engine service stay on the update. Its byte overload (a `"scope"u8` literal, a key packed in a stack buffer) draws what a string draws when it holds that string's UTF-8 bytes; any other key encoding, such as raw little-endian integers, draws different values, so moving an existing decision to it changes what that decision drew. `DrawLcg15` advances a caller-held wrapping 32-bit LCG state, exposes its 15-bit sample, and reduces it with modulo arithmetic; it is intentionally compatibility behavior, so it has modulo bias and is not a general uniform random API. |
| `Persistence` | Read and write Engine persistence blobs and stores; a `Deferred` save returns at once and is written on the Engine's persistence worker, with `ReadSaves` and `ReadSaveFailure` reporting it, and a store opened with `Cache` skips the fsyncs for regenerable data ([queued saves and cache stores](csharp-implicit-surfaces.md#queued-saves-and-cache-stores)). |
| `Http` | Fetch small HTTPS bodies into memory and download large ones into a product library directory, with progress, cancellation and library listing ([HTTP downloads](http-downloads.md)). |
| `Session` | Host or join a small multiplayer session by invitation, with member identities, ordered messages, fresh views for joiners and chat ([multiplayer sessions](multiplayer-sessions.md)). |
| `Ui` | Publish bounded product UI projections through the Engine host. |
| `Input` | Replace the product's physical input mappings at runtime. |
| `GameplayTime` | Hold simulation, run it slower than realtime, or advance it a bounded amount and hold, in a realtime product ([gameplay time](csharp-lifecycle.md#gameplay-time)). |
| `Diagnostics` | Publish product diagnostics and read renderer statistics. |

The generated contracts are authoritative when this table and source
disagree. Add a missing coherent family at the ABI and generator edge; do not
handwrite a parallel C# declaration or generic dispatch protocol.

### Dynamic body configuration

`DynamicsBodyConfig(Transform, HalfExtents, Properties)` accepts the same
`DynamicsBodyProperties` as shape-specific creation. Both `CreateBody` and
`ReplaceBody` apply initial velocities, mass policy, axis locks, damping, gravity,
material, collision filters, enabled/sleeping state, continuous collision
selection, and when the body falls asleep ([body sleep](csharp-lifecycle.md#body-sleep)).
The six-argument constructor retains the standard defaults: zero
velocities/damping/restitution, friction 0.5, all collision groups/masks, enabled,
awake, discrete collision, and the solver's sleep defaults.

Products select `ContinuousCollision` in these properties; Engine owns the CCD
solver. There is no per-step motion limit: a fast discrete body can pass through
thin geometry, and CCD is the remedy. `UpdateBody` keeps the body's handle,
pose and attached ropes.

A created body is simulated. `MoveBodyKinematic` places it each step instead,
pushing what it meets while nothing pushes it, and `ReleaseBodyKinematic`
makes it simulated again ([kinematic bodies](rope-physics.md#kinematic-bodies)).


### Severed parts

`Dynamics.CreateSeveredPart` cuts a joint and everything below it off an
animated character and drops it as its own body: a beheading, a lost arm.
The product chooses the joint, when and the push; the Engine splits the
mesh, owns the body and the piece's drawing, and cleans them up.

```csharp
// The orc was published a call before, so the Engine has posed it.
uint head = AnimationJoints.IndexOf(rig, "Head");
DynamicsSeveredPart part = engine.Dynamics.CreateSeveredPart(new(world, orc,
    DynamicsRagdollBone.CapsuleAlong(head, 0.5f, 0.24f, 6),
    LinearVelocity: new(0.8f, 2, 0.5f), AngularVelocity: new(3, 0, 4),
    CollisionGroups: 2, CollisionMask: uint.MaxValue, Friction: 0.8f,
    Restitution: 0.1f, LinearDamping: 0.2f, AngularDamping: 3));

DynamicsSeveredPartReadout piece = engine.Dynamics.ReadSeveredPart(part);
part.Dispose(); // the character is whole again
```

- **The cut.** The request names the cut joint and the piece's shape and
  mass as a [ragdoll bone](ragdolls.md#describing-a-ragdoll). The piece
  spawns at the pose drawn for the previous call, moving as it moved plus
  the given velocities. An instance published in the same call has no pose
  yet and is refused with `CSHARP_SEVERED_PART_POSE`; a joint that is cut off already, itself or
  under another cut, with `CSHARP_SEVERED_PART`.
- **The split.** A vertex goes with the piece when the larger part of its
  skin weight is on the cut joint and its descendants, and a triangle when
  two of its corners do. The cut follows the mesh's triangles: there is no
  cap or seam on the stump. The nearest cut above a joint takes it, so a
  forearm cut first stays its own piece when the upper arm goes later.
- **The piece** is drawn from the same mesh and materials, frozen in its pose
  at the cut, wherever its body is after each `Step`, `StepAndRead` or
  `StepWithReactions`. Rigid GLB nodes and objects attached to joints in the
  subtree (a helmet, a held sword) go with it.
- **The character** keeps its whole skeleton. It plays on, reports its
  joints and can [fall as a ragdoll](ragdolls.md); leave the cut bones out
  of the ragdoll. `ReadSeveredPart` returns where the cut joint is now and
  whether the body sleeps.
- **Lifetime.** Disposing the part removes its body and draws the character
  whole again. Disposing the character's animation instance, or destroying
  the world, releases the part: its body leaves the world before the next
  step and later reads are refused.
- **Limits.** One rigid body per part: the piece does not bend, and gets no
  impulses or joints of its own. `RenderOutput` GLB export draws the
  character whole. Arbitrary slicing planes, stump caps, decals and blood
  are not provided. `fixtures/csharp-dismemberment` cuts the head and an arm
  off a running character.

### Sprite viewport placement

`Graphics.SetSpriteViewport` optionally places an existing sprite in CSS
viewport units through a lower-left rectangle, alignment, and `Stretch` or
`Contain` fitting. `Contain` uses the selected atlas frame's aspect, so frame
and playback changes refit without product-side geometry work. A placement
owns the sprite's final screen geometry; authored transforms cannot offset it.
The normal viewport clips overscan and offscreen rectangles, without a custom
target-rectangle clipping surface. CSS dimensions determine layout while DPR
only changes the backing buffer. Depth policy, render order, layer, and
playback are unaffected.

`SpriteSizeMode.Pixel` uses CSS-pixel size at the sprite's authored
position/depth. Its authored orientation and scale still apply, and the
renderer recomputes projection for each camera. A sprite exactly on the camera
plane has no finite projected size and contributes no pixels for that pass.
Viewport placement overrides this sizing and authored transform, fitting the
selected atlas frame instead.

### Upright sprites

A sprite's `BillboardMode` says how it faces the camera: `Spherical` turns it
square to the view, `None` keeps its object's axes, and two modes keep it
upright and turn it only about world up. `Cylindrical` turns each sprite
toward the camera's position, so it swivels to follow an eye that walks past.
`CylindricalView` turns every sprite in the view against the camera's
heading, its forward with the vertical part dropped, so the sprites sit
parallel to the screen: walking past one does not turn it, turning the view
does. An orthographic camera turns `Cylindrical` sprites that way too. Looking
straight up or down leaves no heading, and the sprite keeps its object's
facing.

`SpriteMaterialDescriptor.AuthoredFacing` keeps a share of the object's own
yaw for either upright mode: 0 (the default) turns all the way to the view, 1
keeps the object's facing, and between turns that share of the way short of
the full turn. The share is of the angle taken the short way round the quad's
plane, so a sprite always shows its front and stays within `AuthoredFacing`
times 90 degrees of the full turn. Give a forest of flats random yaws and a
share such as 0.3 so they do not all share one facing:

```csharp
SpriteMaterialDescriptor flat = new(SpriteLightingMode.Synthetic, default, default, 1, 0,
    SpriteAlphaMode.Mask, .5f, SpriteShadowPolicy.None) with { AuthoredFacing = .3f };
Appearance tree = engine.Graphics.CreateSpriteFromAtlas(new SpriteFromAtlasRequest(atlas, frame,
    new(.5f, 0), new(2, 4), BillboardMode.CylindricalView, SpriteSizeMode.World, 0,
    SpriteDepthPolicy.Default, white, flat));
```

Single sprites, sprite batches and [vegetation sprites](vegetation-fields.md#sprites)
turn alike in every view, captures and inspection views included, and their
lighting, normal, wind lean and depth (what ambient occlusion reads) follow
the turned quad. The renderer works the turn out per view from what was
published; nothing is sent while the camera moves.

#### Sprite shadows

A world-sized sprite or sprite batch whose material's `Shadow` is `Cast` or
`CastAndReceive` casts into the shadow maps of the lights that cast: its
texels whose alpha reaches a `Mask` material's cutoff (half for a `Blend`
material; all of an `Opaque` quad). In each shadow layer it turns as it
turns to a camera standing at the light, so an upright sprite faces where a
sun comes from, or the lamp, and casts its whole figure when the camera sees
it edge-on to the light; a batch turns each of its quads so. A layer it
casts into keeps its static casters' depth and redraws the sprite over it as
the sprite moves, changes frame or sways in the wind. `None` and `Receive`
cast nothing, and a scene with no casting sprite pays nothing for it.
Pixel-sized sprites and sprites placed in the viewport do not cast, and
neither the backdrop's cascades nor
[ray-traced sun shadows](lighting-and-sky.md#ray-traced-sun-shadows) see
sprites. Every lit sprite receives shadows, whatever its policy.

### Sprite batches

`Graphics.CreateSpriteBatch` makes one appearance that draws many sprites of
one atlas, each `SpriteBatchInstance` with its own position in the object's
space, scale and frame: vegetation, scatter or a distant crowd. Publish it
as one object; the renderer keeps one node and draws the batch in one
instanced call, in the world pass with the other sprites (a soft, blended
batch draws in the `particles` pass). The instances share pivot, frame
size, billboard ([upright](#upright-sprites), spherical or the object's own axes), tint,
render order, depth policy and material, and the object's transform moves,
scales and hides them together. The rows are built when the batch is
drawn first and again only when the object moves; a tint change rewrites
four shared vertices, not the rows. A batch holds its atlas as an atlas sprite does,
and is created and disposed as a unit: change one sprite by making the
batch again. Each instance is 20 bytes, shared between the appearance and
the renderer rather than copied; a batch holds up to 65,536. Blended
batches do not sort their own sprites, so give vegetation a masked alpha
mode. Pixel sizes, viewport placement and frame playback are per sprite.

Disposing any appearance or resource costs what it holds and the catalog
entries it added, not the number of live appearances: through the SDK test
host, disposing 200,000 atlas sprites takes about eight times as long as
25,000, and 80,000 content meshes about five times as long as 10,000. The
end of a call checks and defines only the renderer resources it changed, so
creating or disposing one content mesh per call stays the same cost however
many are live.

### Catchlight puppets (trial)

`Puppets` is a trial feature, kept apart so it can be removed: Catchlight
`.clm` puppets (2D/2.5D rigged characters from
[puppet-studio](https://github.com/FuzzySlipper/puppet-studio)) shown as
sprites. A product creates a puppet from a container's bytes, read from its
content like any bundle entry, and makes appearances of it. Each appearance
is an ordinary sprite appearance: published with `AppearanceFact` on any
layer, placed in the viewport with `SetSpriteViewport`, disposed with
`Appearance.Dispose`. The Engine draws each appearance's puppet into a
texture of its own, at the size the request names, whenever its pose
changes, and the sprite path shows that texture in every reading (the
window, the stream, captures, snapshots and offline renders).

```csharp
PuppetResourceInfo hero = engine.Puppets.CreatePuppetResource(new(clmBytes));
Appearance look = engine.Puppets.CreatePuppetAppearance(new PuppetAppearanceRequest(
    hero.Resource, Vector2.Zero, new Vector2(-1.8f / 1200, 1.8f / 1200), // mirrored
    BillboardMode.Cylindrical, SpriteSizeMode.World, SpriteDepthPolicy.Default,
    new Color(1, 1, 1, 1), 832, 1024));
PuppetPlayback playback = engine.Puppets.CreatePuppetPlayback(new(look, "idle", PuppetPlaybackLoopMode.Loop, 1));
engine.Puppets.ControlPuppetPlayback(new(playback, PuppetPlaybackControl.Play, "attack", PuppetPlaybackLoopMode.Once, 1));
engine.Puppets.SetPuppetParameter(new(look, "windup", 1));
// In Update:
PuppetPlaybackReadout readout = engine.Puppets.AdvancePuppetPlayback(new(playback));
```

- **The resource.** `CreatePuppetResource` reads the container and its
  embedded `catchlight.animations` clips. `Bounds` (`x0, y0, width,
  height`, puppet units, y up) is what the rest pose and every frame of every
  clip draw. `ReadPuppetClips` and `ReadPuppetParameters` name its clips and
  its params in the model's order. Disposing it is refused while an
  appearance shows it.
- **An appearance.** `Pivot` is the puppet-unit point that sits at the
  object's origin, its ground anchor. `Scale` is metres (CSS pixels for a
  `Pixel`-sized one) per puppet unit; a negative x mirrors the puppet. The
  texture frames the bounds widened about their centre to its aspect, so the
  anchor stays put whichever clip plays. The sprite is unlit and blended:
  straight alpha whose transparent texels carry their figure's colour, so a
  filtered edge shows no dark fringe, and a blended sprite writes no depth.
- **Playback.** An appearance has at most one playback, and the product
  advances it as it advances a `SpritePlayback`: `AdvancePuppetPlayback`
  in `Update` steps it through the update's admitted facts (the fixed step
  times the admitted step count) at `Speed` times the clip's rate. Outside
  an update it is refused, and a second advance in one update does nothing.
  `Loop` repeats the clip; `Once` plays to its last frame and holds it (the
  advance and `ReadPuppetPlayback` report `Completed`). `Play` switches clip
  from its first frame; `Pause`, `Resume` and `Stop` (back to the rest pose)
  act on it. Disposing the playback stops it, and an appearance with a
  playback refuses disposal.
- **Params.** `SetPuppetParameter` holds a named param at a value; a playing
  clip that keys the same param plays over it. Params are scalar.
- **Cost.** A pose is drawn only on the steps it changed, by Catchlight's
  own renderer on the drawing device into the appearance's texture, before
  the frame's passes and never in them. Their GPU time is the `puppets`
  pass in `gpu.passes`; `gpu.puppets` gives each puppet texture's id and
  size, their texels together, how many the last frame drew and the CPU time
  that took.
- **Not in the trial.** Addons and equipment swaps, scene lighting and
  shadows on puppets, seeking, and Catchlight's motion responses (spring
  physics): a pose is a pure function of its param values.

See `fixtures/csharp-puppets` for two heroes in the scene, facing and
mirrored, and a portrait in the lower left of the viewport.

### Ghost-plate presentation

The generated `Presentation` service exposes `CreateGhostPlate`,
`UpdateGhostPlate`, `RecaptureGhostPlate`, `ReadGhostPlate`, and disposal for a
retained ghost plate. C# selects the live `Appearance` object by its stable
Engine object ID and owns placement, tuning, and recapture policy. Capture
settings cover resolution, framing, near/far range, field of view, and scene
or isolated lighting. Plate mapping, depth retention, source-shell mode and
epsilon, plus directional sector counts of 1, 4, 8, or 16 and hysteresis, are
explicit configuration.

The Engine owns the copied capture, renderer resources, directional bank, and
cleanup. Direction changes are hard snaps selected by the Engine; there is no
downstream transition renderer. `GhostPlatePresentationReadout` is copied
back to C# and reports source presence, renderer observation/source match,
fallback and limitation facts, selected sector/offset, capture/configuration,
and retained resource counts and timing where available. A plate is a frozen
capture of a currently retained Appearance hierarchy: it is not a live
animated source, a general mesh renderer, or an arbitrary browser surface.

### Direct microvoxel object path

For a small standalone voxel object, use
`VoxelContent.AdmitMagicaVoxelObject`, inspect its copied palette/object facts,
then `ProjectObject` with one ordinary `Appearance` material binding per
admitted palette slot. `VoxelObjectPresentation` retains the Engine-owned
object projection; update its frame/transform/visibility through the generated
service and dispose it when finished. The MagicaVoxel path admits
bounded v150 model data and its default greedy surface emits axis-aligned face
normals. A roughness-1 ordinary material is sufficient for a matte microvoxel
presentation; no voxel-specific shader or downstream renderer is involved.

This is an object path, not a general scene importer. Source format, size,
voxel, frame, mesh, and material limits still apply, and every palette slot
must be bound (a slot bound twice takes its last binding). If a product needs a presentation or resource mechanism that
the generated services cannot express, file the narrow Engine request and
stop at that boundary rather than inventing C#, TypeScript, or browser
rendering to fill it.

Volumetric navigation is keyed by voxel coordinates and the resident voxel
source, not by planar `NavProjection` membership. Its overlay takes
allowed/cost records, a zero cost included; omitted cells remain allowed at
unit cost, while the volumetric query still owns occupancy, agent-volume,
neighbors, budget, and deterministic ordering. Replacement and weighted-query receipts expose both
the overlay hash and volumetric source hash (the voxel scene's maintained
solid-voxel identity) so callers can identify the facts used without treating
a surface projection hash as authoritative.

Animation rig admission keeps structural roots, explicitly designated motion
roots, and authored pose-translation channels as separate typed facts. The
importer selects a motion root only when the source is unambiguous; multi-root
translation remains valid pose data instead of being guessed from joint names
or rejected. Primary meshes and clip packs must agree on the structural rig
and motion policy, while clip-specific pose channels may differ.

## Managed helpers in the default assembly

The runtime dependency is one `Rusty.Engine` assembly. These
namespaces are ordinary safe C# compiled into that assembly, not additional
native services or mandatory framework layers:

| Namespace | Role |
| --- | --- |
| [`Rusty.Engine.Application`](../csharp/Rusty.Engine/Application) | Optional update-pipeline and admitted-step scheduling helpers. |
| [`Rusty.Engine.Entities`](../csharp/Rusty.Engine/Entities) | `EntityStore` class/value component storage, `EntityTypeId` kind metadata, the optional `Actor` facade, `EntityBatch` grouped writes, the seven responsibility adapters, and `EntityStoreDebugModule` live inspection. See [entity stores](csharp-helpers.md#entity-stores-mechanics-stores-and-engine-adapters), [component attachment](csharp-helpers.md#ordinary-component-attachment), [metadata and Actor](csharp-helpers.md#entity-metadata-and-the-optional-actor-facade), and [explicit edits](csharp-helpers.md#explicit-edits-and-persistence) sections. |
| [`Rusty.Engine.Mechanics`](../csharp/Rusty.Engine/Mechanics) | Double-backed `Stat`, referenced-maximum `Track`, `StatsComponent`/`EffectsComponent` mechanics owners, and `InventoryStore` with optional `InventoryEdit` plus live `InventoryComponent`/`EquipmentComponent` facades. See [stats](csharp-helpers.md#ordinary-numeric-stats), [tracks](csharp-helpers.md#resource-tracks), [stats collections](csharp-implicit-surfaces.md#entity-stats-collections), [effects/inventory](csharp-implicit-surfaces.md#effects-and-owner-scoped-inventory-components), and [capture/restore/inspection](csharp-implicit-surfaces.md#explicit-capture-restore-and-live-inspection) sections. |
| [`Rusty.Engine.Persistence`](../csharp/Rusty.Engine/Persistence) | Explicit product codecs (`JsonProductStateCodec`, custom binary) and stores for the current shape (`ProductStateStore` save/load, `StatsComponentCapture` rebuild). See [explicit capture, restore and live inspection](csharp-implicit-surfaces.md#explicit-capture-restore-and-live-inspection). |
| [`Rusty.Engine.StateMachine`](../csharp/Rusty.Engine/StateMachine) | Product-owned managed state-machine definitions and instances. |
| [`Rusty.Engine.Input`](../csharp/Rusty.Engine/Input) | `PhysicalInputState`, analog deadzones and the `FpsInput` baseline ([FPS input](controller-interaction.md#fps-input-baseline)). |
| [`Rusty.Engine.FirstPerson`](../csharp/Rusty.Engine/FirstPerson) | First-person held weapons and arms: the held motion format and its tween timelines, sway loops and head bob, feedback punches, rig-agnostic arms reaching by two-bone IK with hand shapes or led by baked arm clips fitted to action timing, and grip landmarks ([first-person held weapons](first-person-held.md)). |
| [`Rusty.Engine.Implicit`](../csharp/Rusty.Engine/Implicit) | Managed room, wall and architectural recipes over `ImplicitSurfaces`. |
| [`Rusty.Engine.Debugging`](../csharp/Rusty.Engine/Debugging) | Generic live-debug modules registered in the generated catalog: `PlaytestDebugModule`, `InteractionDebugModule`, `EntityStoreDebugModule`, and `TunablesDebugModule`, which serves the Engine [tunables panel](playtest-inspection.md#tunables-panel) from the product's own declarations. |
| [`Rusty.Engine`](../csharp/Rusty.Engine/PreparationJobs.cs) worker lane | `ProductCreateContext.Jobs.Run(token => ...)` runs pure product preparation (a level's geometry, a generated chunk) on Engine workers beside the update, below normal priority on Windows, and `PreparationJob<T>.TryTake` hands its result, or throws its exception, on a later update, where the product makes the Engine calls. Disposing a job, Restart and Shutdown cancel it and drop its result. A job calls no Engine service; a Debug build refuses one, naming the call and the job ([Engine call affinity](world-streaming-contract.md#engine-call-affinity)). |
| [`Rusty.Engine.Heightfields`](../csharp/Rusty.Engine/Heightfields) | `HeightfieldStreamer`: samples a heightfield's requested tiles with a product sampler on the thread pool and commits them from the product's update ([heightfield terrain](heightfield-terrain.md#sampling)). |
| [`Rusty.Engine.VegetationTiles`](../csharp/Rusty.Engine/VegetationTiles) | `VegetationStreamer`: samples a vegetation field's requested tiles with a product sampler on the thread pool and commits them from the product's update, after an optional main-thread `beforeCommit` ([vegetation fields](vegetation-fields.md#sampling)). |

Using one of these namespaces is optional. A product may organize its own
ordinary C# architecture, and a `using` declaration is enough to ignore a
helper that is irrelevant. The separate BindingGenerator and ProductGenerator
projects are build-time tools, not runtime assembly partitions.

Mechanics and state machines are managed helpers, not native services.
Damage, healing, combat meaning, AI policy, rules, state transitions, content
meaning, and gameplay orchestration are downstream application concepts even
when they are implemented using reusable Engine mechanisms.

## Shared world interaction and aim assistance

The packaged managed `Rusty.Engine.Interaction` surface owns `InteractionFocus`
(sticky acquisition/cycling/inspection), `WorldInteraction` (fresh checks and a
shared product action), `InteractionVisibilityQuery` (full Spatial ray composition)
and `AimAssist` (bounded stick tracking/slowdown and shot-direction correction).
`InteractionDebugModule` exposes `interaction.help`, `interaction.inspect` and
explicit assisted `interaction.use <id> <revision>` in the ordinary debug catalog.
See [the implementation and agent green path](controller-interaction.md).
These helpers use the input, look and spatial services; they add no native state
or alternate gameplay authority. Products supply targets, eligibility and actions.

## Native runtime and host mechanisms

These Rust owners hold reusable native or host state rather than gameplay
meaning:

- [`runtime-lifecycle`](../rust/crates/runtime-lifecycle) admits lifecycle and
  update steps without owning a product scheduler or clock.
- [`runtime-input`](../rust/crates/runtime-input) normalizes physical/direct
  input, held state, ordering, and lifecycle fences.
- [`runtime-ui`](../rust/crates/runtime-ui) transports bounded copied UI
  projections and owns no DOM or gameplay state.
- [`product-host`](../rust/crates/product-host) is the runtime's HTTP
  host for both outputs: it serves the product's UI page, input, lifecycle,
  the output stream and, in stream output, the frame stream, with the
  live-debug routes behind `--live-debug`, around a staged CoreCLR or
  NativeAOT product. Its `timeline` module carries completion binding, ticket
  and outcome data to product callbacks; C# owns scheduling and ticket
  meaning.
- [`desktop-shell`](../rust/crates/desktop-shell) owns the native window when
  the runtime presents to it ([desktop shell](desktop-shell.md)).
- [`csharp-product-runtime`](../rust/crates/csharp-product-runtime) loads the
  product library, binds generated tables, and integrates lifecycle with the
  host.

Renderer, spatial, asset, content, voxel, persistence, and diagnostic crates
are named Engine owners behind the generated service families. Their Rust
source APIs are not automatically C# APIs; expose product-useful operations as
coherent generated services rather than mirroring crate internals one method
at a time.

## TypeScript boundary

Downstream TypeScript owns DOM UI and accessibility, never gameplay state or
non-UI rendering. Engine TypeScript is the browser shell: it shows the frames
the runtime renders, carries input, and mounts the product UI. Rendering
(`render-wgpu`), audio (`render-audio`) and video are Rust mechanisms in the
runtime process; presentation intent is Rust-owned, and gameplay decisions
are C#.

## Missing capabilities

When a product cannot express a needed Engine mechanism through the generated
surface, follow the [missing capability workflow](csharp-sdk.md#missing-capability-workflow).
An upstream gap is a valid task result.

## Keeping this map current

After changing the ABI, regenerate bindings and compare the generated
`IEngineContext` family list with this page. Verify only the changed boundary:
focused Rust compilation, managed compilation, CoreCLR staging, and a
representative NativeAOT publish are normally sufficient. Generated files stay
ignored and must never be edited or committed.

The [viewport sprite package-consumer fixture](../fixtures/csharp-viewport-sprite/README.md) demonstrates safe C# atlas playback and viewport placement, with retained runtime evidence.
