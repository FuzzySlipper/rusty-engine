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
| `Dynamics` | Own native dynamics worlds, bodies of one shape or of [several](rope-physics.md#bodies-made-of-several-shapes), contacts, stepping, collision binding, ropes, limited joints and ragdolls (simulated cape, tail or hair bones on an animated character, in wind), parts severed off animated characters ([severed parts](#severed-parts)), [soft bodies](soft-bodies.md) (cloth and elastic volumes, drawn by the Engine), impulses at a point of a body, rays against the bodies as they are now, bodies the product moves kinematically to push them aside ([kinematic bodies](rope-physics.md#kinematic-bodies)), and bodies floating in water planes, water fields and oceans with buoyancy and drag ([floating bodies](rope-physics.md#floating-bodies)), ships by a hull of displacement cells with its own drag ([hulls](rope-physics.md#hulls)). |
| `Motion` | Resolve reusable motion requests. |
| `Kinematic` | Integrate kinematic movement and run bounded motion operations. |
| `Spatial` | Own collision (static collision batches and placed spatial content artifacts optionally admitted off the update, [deferred collision residency](csharp-lifecycle.md#deferred-collision-residency); a product's height function as a [heightfield collider](heightfield-terrain.md#collision)), navigation, character movement proposals, [surface crawlers](surface-crawlers.md) whose up follows the floor, wall or ceiling under them (`ProposeCrawlerStep`) and [surface grids](surface-crawlers.md#navigation) that route them across floors, walls and ceilings (`ReplaceSurfaceNavigation`, `RequestSurfaceNavigationPath`), voxel picking, spatial queries, contact readouts of every collider, posed entity part and world source a volume overlaps or a turning shape meets in order ([contact queries](contact-queries.md)), a diagnostic copy of the resident collision triangles and voxel cuboids in a box ([`ReadCollisionGeometry`](contact-queries.md#collision-geometry-diagnostic)), and session-owned triggers. It can atomically admit collision plus planar navigation from an immutable Engine `ContentReference`, or derive bounded planar projections from the session's retained voxel/static-mesh collision scene under a `CollisionNavigationConfig`, in the call or [on Engine workers off the update](csharp-lifecycle.md#deriving-a-grid-off-the-update), one grid per `GridId` for [agents of several sizes](csharp-lifecycle.md#several-agent-sizes), each walkable only where its agent's whole capsule fits, wider than a cell or not, and explain why a column or edge is refused; navigation also includes distinct planar and volumetric traversal overlays, boxes that are closed, dear to walk in or as [solid as a shut door](csharp-lifecycle.md#doors) and outlive a grid laid anew (`SetNavigationAreas`), plus bounded weighted queries. Planar path queries run A* over the published cells for the fewest steps, or the least cost when weighted; between equally good cells they prefer the one nearer the goal, then the canonical neighbour order, so a query's path is deterministic. `MaxVisited` bounds the cells a query expands. `EvaluateNavigationStep` returns bounded one-step navigation facts and its path without changing session state; path requests return their cells directly. Registered triggers support activation/retirement and fact-free restore rebasing through generated APIs. |
| `Perception` | Query reusable visibility facts; the product retains AI and awareness policy. |
| `WorldOrigin` | Prepare, inspect, and commit world-origin rebases. |
| `Voxel` | Read and mutate Engine-owned voxel state: edits, residency (optionally rebuilt off the update, [deferred residency](world-streaming-contract.md#residency-and-edits-apply-in-place)), densities and brush edits, implicit field stamps, [what a cut leaves without support](voxel-bodies.md#what-a-cut-leaves-loose), collision and surface modes per material ([smooth voxel surfaces](smooth-voxel-surfaces.md)). |
| `VoxelBodies` | Create destructible objects made of voxels, land batches of sphere and box hits on them with the product's resistances, scorch looks, support and protected cells, and take the pieces that come loose as bodies of their own or as rubble. In a Dynamics world they collide as their cells, fall, take impulses and are aimed at with `Dynamics.CastRay`. A presentation shows any number of them with a voxel scene's materials and follows their cuts and moves by itself, drawn as volumes, as meshes, or each as what it is doing makes cheaper. A section of a cube-drawn voxel scene detaches as such a body and settles back as voxels where it comes to rest ([voxel bodies](voxel-bodies.md#out-of-a-scene-and-back)). `VoxelUpkeep` keeps a session, its bodies, collision and drawing in step with a fire, blasts and the product's edits, and lets fall what hangs on nothing ([kept up](voxel-bodies.md#kept-up-with-fire-blasts-and-edits)). |
| `VoxelContent` | Admit and inspect voxel assets, and publish one into a fresh `Spatial` session. |
| `VoxelScenePresentation` | Project Engine voxel scenes into retained renderer resources, including GreedyCubes face-directed material selection, distance level of detail for reconstructed chunks, and scatter: Engine-placed instanced grass and clutter on the ground around the camera ([smooth-voxel-surfaces.md](smooth-voxel-surfaces.md#scatter)). |
| `Heightfield` | Draw a product-sampled height field as clipmap rings of tiles about a camera or a point, in the scene or the backdrop: the product samples heights, linear colours or terrain layer weights and material indices when asked (`HeightfieldStreamer` samples on worker threads); the Engine meshes, draws, geomorphs and picks the ground ([heightfield terrain](heightfield-terrain.md)). The same height function collides through `Spatial`. |
| `GroundMarks` | Keep what was pressed into soft ground: the product says which materials and terrain layers are snow, mud, sand or ash and how deep, presses soles, wheels and bodies in, and lays snow or sand back; read how deep a mark is at points or over a rectangle, how much a press threw out, and every mark as bytes for a save. The shown marks are drawn with their shape on heightfields and smooth voxel surfaces, smooth or in pixel steps ([ground that takes marks](ground-marks.md)). |
| `Vegetation` | Grow grass, plants and placed things in tiles about a camera over product-sampled ground, independent of voxel residency: the product samples heights, ground classes, cover and placement records when asked (`VegetationStreamer` samples on worker threads) and chooses layers' meshes, densities, reach and budgets; the Engine keeps the tiles, places copies within budgets and draws them as retained instanced patches ([vegetation fields](vegetation-fields.md)). |
| `VoxelPlace` | Name a box of a session's voxels (a building, a cave, a level) whose rooms and openings the Engine keeps on a worker, reading again only what an edit or a door changed; set doors, crates and built walls that are not in the voxels; give it the wind, cold and rain outside; ask what a shock reaches through water and iron ([voxel places](voxel-places.md)). |
| `Smoke` | Run smoke and heat through a voxel place in admitted time on its worker: fires, leaks, chimneys, ducts, fans and puffs go in, and materials say what they do with heat; wind and cold outside blow through its doors and chimneys; sample smoke, warmth and draught at points, read a room, a line of sight, every cell or where smoke leaves, and read exact totals and cost ([smoke and heat](smoke.md)). |
| `Fire` | Burn a session's voxels, and open ground beside them, in admitted time on a worker: the product says what its materials do in a fire, holds torches, throws water, pours oil and gives the wind; read what caught, charred and burnt away as voxel edits, everything on fire with its watts, and the warmth and glare at points. In a voxel place its heat and smoke go to `Smoke` and it uses up the air ([fire that spreads](fire.md)). |
| `Crowd` | Walk hundreds of bodies over a session's navigation grids together, stepped on workers between two updates: the product gives each a radius, a speed, manners and a goal (go, go to the nearest of several points, follow in ranks, flee, stand), says where the player and carts are, and reads where everybody stands and who waits or has no way; they go round one another, take turns at narrow doors, queue, drop off ledges and jump gaps if they may, keep away from the smoke, fire and water of voxel places it was told of, and think less often far from where somebody looks ([crowds](crowds.md)). |
| `Blast` | Set off charges in a voxel place in admitted time on a worker: the front runs through rooms, round corners and through doors, stays pent up in a shut room, and breaks what the product says is weaker; read what broke as voxel edits, whole solids and pieces of voxel bodies, each with how it leaves, and sample when, how hard and from which way it came at points. It throws a Dynamics world's bodies and drives the place's `Smoke`, `Fire` and `PlaceWater` ([blasts](blast.md)). |
| `PlaceWater` | Run water through a voxel place in admitted time on its worker: filled tanks, springs, drains, pours and rain, holes from floor to floor, flooded tunnels, and the edge joined to still water, a water field or an ocean; sample it at points, read a room, what falls and exact totals, save and restore it, float bodies on it, and draw its surface ([water in places](place-water.md)). |
| `WaterField` | Advance regions of column water over a product-supplied bed on an Engine worker, through admitted simulation time: edges (stage, inflow, open), rain and drains, bed edits for dams and breaches; sample surface, depth and current by position from complete snapshots with their age, read every cell, and draw the wet surface with a water material ([water fields](water-fields.md)). |
| `Ocean` | Raise an open sea from wind, swell, level and chop, changed over a stated time, over a product's bed, shelter and river-mouth map; sample its surface, normal, velocity and depth at scene points, now or ahead, and cast rays onto it. The waves are a function of seed, conditions and world time, evaluated on an Engine worker ahead of the calls that read them. Show it with its water's look: waves, foam, shores and the view from under water. Keep it out of a ship's inside with dry volumes that move with the drawn hull ([oceans](ocean.md)). |
| `Weather` | Hand over fronts laid down ahead, the land's coarse heights and the clock, and ask what the weather is at any place and hour as the hills shape it: rain and snow, cloud, fog, wind, temperature and wet ground. Shown, the scene's clouds, wet ground and the fog on its land are drawn from the same weather, which a worker works out about the camera ([weather from fronts](weather-fronts.md)). |
| `Content` | Read product content admitted by the host, open content bundles and [portable assets](portable-assets.md), and admit product-owned content snapshots. |
| `ContentSource` | Under `rusty dev`, read the product's source content and save format-preserving JSON pointer edits into it ([content source](csharp-product-project.md#content-source)). |
| `AuthoredContent` | Admit asset catalogs, as documents or typed rows, and resolve their entries, materials and voxel surfaces. |
| `Graphics` | Create and update renderer-owned materials, meshes (inline meshes and their partitions created and cut off the update with `Deferred`, readable through `ReadResourcePreparation`, one mesh of a box of cubes for trees that stand many times ([trees of cubes](vegetation-fields.md#trees-of-cubes)), and carrying `ProductData`, four values per vertex a [product shader](materials-and-shaders.md#product-shaders) reads as `Surface.product_data`), atlas sprites, sprite batches, synchronized sprite playback, lights, and retained appearance state. Water materials (`MaterialRequest.Water`) tint by depth, foam at the shore, ripple by `NormalScale` with or without a normal map, and absorb and refract what shows through them (`AbsorptionColor`, `AbsorptionDistance`, `Refraction`; [water](materials-and-shaders.md#water)). |
| `Presentation` | Publish presentation effects and diagnostic facts without creating another renderer, including retained ghost-plate captures. |
| `PartsRigs` | Play rig-c 2D parts rigs read from product content and draw them as upright pieces in the world: views seen from headings (each reading draws the one its camera sees, mirrored where asked) on one clip time, clips on layered tracks with alpha, additive layers, crossfades and speed, skins, driven bone values, events and bone positions, one synthetic lighting dome across the figure, a screen-pixel grid with a palette, a pose rate, and placement in a viewport rectangle for live portraits ([parts rigs](parts-rigs.md)). |
| `Tween` | Play eased presentation offsets (timelines of hops, squash and stretch, punches, shakes, splines and tints) over published appearance objects, started part way, sought, and sampled or eased without an object, with completion and marker events ([appearance tweens](appearance-tweens.md)). |
| `RenderOutput` | Capture offline images and export GLB from the retained appearance snapshot ([offline images](csharp-offline-images.md)). |
| `Host` | Whether the product can end itself, and the request that ends it (a menu's Quit), in window output only ([quit](csharp-lifecycle.md#quit)); the platform's folder picker and runs of the product's declared tools, with their output and outcome, for a setup screen ([setup steps](csharp-product-project.md#setup-steps-choosing-a-folder-and-running-a-tool)). |
| `ImplicitSurfaces` | Build scalar fields and generate retained meshes from them ([implicit surfaces](csharp-implicit-surfaces.md)). |
| `Animation` | Own animation resources (an animated mesh opened with `Deferred` decoded and uploaded off the update, readable through `ReadResourcePreparation`), graphs, controllers, parameters, playback realization, clip packs (skeleton-only GLBs whose clips join a mesh's), GLBs of Gaussian splats skinned on the GPU, their colour multiplier, screen-pixel grid with a palette and pose rate, per-pixel lighting by the world's lights with received cascaded shadows, and shadows cast as their Gaussians or an ellipsoid per joint (`SetSplatAppearance`), a per-instance tint of a marked group of their Gaussians (`SetSplatGroupTint`), a per-instance choice among the colour sets one asset's Gaussians carry (`SetSplatColorSet`), a per-instance vector a [product shader](materials-and-shaders.md#product-shaders) reads as `Surface.instance_parameter`, set every update without a material per character (`SetInstanceParameter`), and clip packs on other bone lengths bound by joint names with per-clip translation fits ([splat characters](splat-characters.md)), clip layers laid over playback at product-given times and weights (`SetLayers`), glTF morph target weights on skinned meshes (`ReadMorphTargets`, `SetMorphWeights`, [skeleton poses](skeleton-poses.md#morph-targets)), pose controls, joint reads and joint poses sampled at simulation time without a renderer (`SampleJointPose`), and exact nearest-point and ray queries against a GLB model's own triangles at a caller-given placement (`QueryModelSurface`, `CastModelRays`). |
| `Characters` | Open Asset Studio `parahuman-data/1` bundles from product content (`OpenBundle`) or from a `ContentReference` on a build bundle / `.rpak` container (`OpenBundleFromContent`), layer `parahuman-overlay/1` packs onto them before their first body (`ExtendBundle`, `ExtendBundleFromContent`), draw seeded `parahuman/1` recipes from them, and create each recipe's body as an animated mesh fitted to the rest of a clip pack, with a composited skin and face texture, eyeballs and garment shells on bundle-shared materials, in the call or on an Engine worker (`Deferred`, `ReadBody`); turn a body's eyes within the bundle's limits (`SetGaze`); leave opted-in garments (`SoftSlots`) out of the body and hand their fitted surface and joint attachments to `SoftBodies` (`ReadSoftGarment`) with a material on the bundle's garment texture (`CreateSoftGarmentMaterial`), or let the renderer move them as cloth on the nearest character ([`SolvedSlots`](garments.md)); play a `Medium` body's facial expressions as a portrait that blinks, talks and darts its eyes ([parahuman characters](parahuman-characters.md)). |
| `Audio` | Own audio clips, voices, control, and presentation feedback; per-bus volume, mute and clock, with `Sfx` on world time and `Music`, `Ambient` and `Ui` on host time until a product sets them ([audio buses](recorded-audio.md#buses)); spatial sound through a session's geometry and `QueryArrival` ([world acoustics](recorded-audio.md#world-acoustics)). |
| `Impacts` | Make what a Dynamics world's contacts sound like from the materials, sizes and force of what touches: single blows, scrapes, rolls and whole collapses, through walls and on a bus like any source. The product names its materials' sounds, silences or replaces a body's, adds blows of its own and reads what touched ([impact sounds](impact-sounds.md)). |
| `Video` | Own one content-backed full-viewport WebM presentation and terminal realization facts. |
| `CameraView` | Retain cameras, offscreen targets, and ordered primary/offscreen view compositions; select one active camera as a convenience. |
| `PlayerOptions` | A game's own options (ranges, toggles, choices) and actions with keys the player can change, the Engine's sound, look and camera options beside them, and the player's choices, kept for the install and changed from the menu or by name. Use it through `Rusty.Engine.Options.PlayerOptions` ([player options](player-options.md)). |
| `RendererSettings` | Read the renderer's settings in effect and select its pipeline features and quality at runtime: shadows and their budget, ambient occlusion mode, strength and radius, the render scale, antialiasing (off, 2× or 4× multisampling, the Engine's temporal anti-aliasing and upscaling, or DLSS in a build with it), vsync, the window mode (windowed, maximized or borderless fullscreen), volumetric fog and clouds, screen reflections, clustered lighting and GPU culling. The product manifest supplies the initial values ([renderer settings](renderer-settings.md#renderer-settings)); the player's choices in the Engine's video options panel apply over them and are kept for the install ([video options](renderer-settings.md#video-options)). |
| `Random` | Provide Engine-owned deterministic streams, keyed draws, and explicit-state compatibility draws. `NewSeed()` is a seed nobody can foretell, for a new game; a [replayed session](replay.md) gets the recorded one. `KeyedRng.Draw(seed, scope, key, minimum, maximum)` is the SDK's managed copy of the keyed draw: it returns what `DrawKeyed` returns for the same arguments, holds no state and allocates nothing, so it may be called from any thread, a [preparation job](world-streaming-contract.md#engine-call-affinity) or sampler included. Scoped streams and every Engine service stay on the update. Its byte overload (a `"scope"u8` literal, a key packed in a stack buffer) draws what a string draws when it holds that string's UTF-8 bytes; any other key encoding, such as raw little-endian integers, draws different values, so moving an existing decision to it changes what that decision drew. `DrawLcg15` advances a caller-held wrapping 32-bit LCG state, exposes its 15-bit sample, and reduces it with modulo arithmetic; it is intentionally compatibility behavior, so it has modulo bias and is not a general uniform random API. |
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

A `BodyShape` gathers boxes, spheres, capsules, cylinders and convex hulls into
one body ([several shapes](rope-physics.md#bodies-made-of-several-shapes)).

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
[ray-traced sun shadows](lighting.md#ray-traced-sun-shadows) see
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
the renderer rather than copied. A batch of more than 65,536 is drawn and
warned of (`CSHARP_SPRITE_BATCH`); one of more than 5,592,405, whose rows
would pass the smallest vertex buffer a GPU must allow, is refused. Blended
batches do not sort their own sprites, so give vegetation a masked alpha
mode. Pixel sizes, viewport placement and frame playback are per sprite.

Disposing any appearance or resource costs what it holds and the catalog
entries it added, not the number of live appearances: through the SDK test
host, disposing 200,000 atlas sprites takes about eight times as long as
25,000, and 80,000 content meshes about five times as long as 10,000. The
end of a call checks and defines only the renderer resources it changed, so
creating or disposing one content mesh per call stays the same cost however
many are live.

### Decal images

`CameraView.SetDecal` draws a region of an atlas: the camera's
(`SetDecalAtlas`), or the decal's own (`DecalRequest.Atlas`, the same
colour, normals and emission record). Decals in one view may each name a
different content image, so a product whose decal images are separate
resources names them on its decals and packs nothing. One image a channel
is bound as itself, as one atlas always was; several are copied by the
Engine, exactly and with their mip chains, into texture-array pages that
the world pass binds in place of the atlas, so it still binds 15 sampled
textures on every adapter, the browser's WebGPU and software ones included.
Each image keeps its own filter, an image bound as itself its wrap, and
normals and emission are per decal; a decal whose own image is released
draws its colour, not the camera's atlas.
Cost and limits:

- **Binding count.** Unchanged: three texture arrays (colour, normals,
  emission) and three samplers in the decal group.
- **Per draw.** A decal's row is 160 bytes (4,096 decals: 655 KB), and a
  packed image's place 8 bytes, uploaded when the decals change. Each
  decal over a fragment samples what one atlas did; a packed image adds a
  few instructions that keep its taps inside the image at every mip level
  it reads, so the images beside it in a page never bleed in.
  On an RTX 3080 at 1920×1080 (Vulkan), the world pass with 500 or 2,000
  decals on one atlas costs within about 0.015 ms of what it did before
  (0.45 and 0.51 ms), and the same 2,000 decals spread over two packed
  images within 0.02 ms of that.
- **Packing.** The pages are packed when a decal names an image they lack
  or an image is defined again. A repack keeps the images already packed
  while they fit in pages no larger than before, so decals cycling through
  a few images stop repacking, and drops the ones no decal names once they
  would need larger pages; removing decals never repacks. Packed images
  take GPU memory again (the layers × side² × 4 bytes, a third more for
  mips, per channel).
- **Limits.** Images must be 8 bits a channel (every content texture is);
  colour and emission pages are sRGB and normal pages linear, so open normal
  images `Linear`, or they look wrong when packed. At most 256 layers a
  channel, the side up to the device's. A packed image clamps at its own
  edge, so only an image bound as itself repeats. An image the
  pages cannot take is warned of, and its decals draw without it.

[Projected decals](materials-and-shaders.md#projected-decals) covers decals as a
whole, and [decal images](materials-and-shaders.md#decal-images) the packing.

### Ghost-plate presentation

The generated `Presentation` service exposes `CreateGhostPlate`,
`UpdateGhostPlate`, `RecaptureGhostPlate`, `ReadGhostPlate`, and disposal for a
retained ghost plate. C# selects the live `Appearance` object by its stable
Engine object ID and owns placement, tuning, and recapture policy. Capture
settings cover resolution, framing, near/far range, field of view, and scene
or isolated lighting. Plate mapping, depth retention, source-shell mode and
epsilon, plus directional sector counts of 1, 4, 8, or 16 and hysteresis, are
explicit configuration. Each sector is a capture of resolution² texels, so
a resolution of 0 or over 4096 and another sector count are refused, as are
a value that is not finite, a near plane at or below 0, a far plane at or
below the near one, a field of view of 0 and a capture light with a zero
direction. Finite values outside the other ranges (a resolution under 8, a
field of view outside 10 to 120) are drawn as given with one
`CSHARP_GHOST_PLATE` warning.

The Engine owns the copied capture, renderer resources, directional bank, and
cleanup. Direction changes are hard snaps selected by the Engine; there is no
downstream transition renderer. `GhostPlatePresentationReadout` is copied
back to C# and reports source presence, renderer observation/source match,
fallback and limitation facts, selected sector/offset, capture/configuration,
and retained resource counts and timing where available. A plate is a frozen
capture of a currently retained Appearance hierarchy: it is not a live
animated source, a general mesh renderer, or an arbitrary browser surface.

Volumetric navigation is keyed by voxel coordinates and the resident voxel
source, not by planar `NavProjection` membership. Its overlay takes
allowed/cost records, a zero cost included; omitted cells remain allowed at
unit cost, while the volumetric query still owns occupancy, agent-volume,
neighbors, budget, and deterministic ordering. Replacement and weighted-query receipts expose the
volumetric source hash (the voxel scene's maintained solid-voxel identity) so
callers can identify the facts used without treating a surface projection hash
as authoritative.

An animated GLB's rig is the named joints of its skins and their rest pose. A
clip pack bound by rig warns when its joints or rest differ from the mesh's;
what its clips move does not matter.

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
| [`Rusty.Engine.Input`](../csharp/Rusty.Engine/Input) | `InputAction` and `PlayerControls`, keys the player can change ([keys](player-options.md#keys-the-player-can-change)); `PhysicalInputState`, analog deadzones and the `FpsInput` baseline ([FPS input](controller-interaction.md#fps-input-baseline)). |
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
  NativeAOT product.
- [`desktop-shell`](../rust/crates/desktop-shell) owns the native window when
  the runtime presents to it ([desktop shell](desktop-shell.md)).
- [`csharp-product-core`](../rust/crates/csharp-product-core) binds the
  generated tables and owns the product's calls: admission, input, settlement,
  gameplay time and publication.
- [`csharp-product-runtime`](../rust/crates/csharp-product-runtime) loads the
  product library and gives the core the desktop's outputs (renderer, sound,
  window, captures, inspection).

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
