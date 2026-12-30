# Parahuman characters

A parahuman character is a body the Engine builds from a recipe: MPFB2
macro and detail morphs over one base mesh, skinned to the Mixamo body
joints, with a composited skin and face texture, eyeballs and garment
shells. Asset Studio exports the data (`studio export-parahuman-data`) as a
`parahuman-data/1` bundle; a `parahuman/1` recipe, about 1 KB of JSON,
names one character in it. The `Characters` service reads the bundle from
product content, draws seeded recipes from it, and creates each body as an
animated mesh resource, which the product places and plays as any other.

The bundle reader, morph evaluator, rest fitter, wardrobe and garment
fitters, eye builder and face compositor live upstream in
`FuzzySlipper/rusty-parahuman` (crate `parahuman-core`, consumed with
`default-features = false` as the single source of truth). Only `csharp-engine-services` depends on it.

## The bundle

A bundle is character data and is never committed. A product copies the
export into its content and opens its `manifest.json`; every other file is
read by the path the manifest gives, relative to it:

- `bone-map.json`, mapping MPFB2 bones onto the Mixamo joints (including
  optional eye joints `mixamorig:LeftEye` and `mixamorig:RightEye`);
- under the manifest's `packsDir`: `mesh.aspack`, `skeleton.aspack`,
  `targets-macro.aspack`, `targets-detail.aspack`, `proxy-low.aspack`
  for `Low` bodies, and optionally `garments.aspack` for garment shells;
- the face index and its layer PNGs (`complexion`, `facial_hair`, `nose`,
  `eyes`, `brows`, `lips`, `irises`), and the garment catalog with its
  textures and the wardrobe catalog, where the manifest names them.

A missing or unreadable required file refuses `OpenBundle` /
`OpenBundleFromContent` with `CSHARP_CHARACTERS_BUNDLE`, naming the file.
Non-fatal mismatches (such as unexpected schema tags or missing optional
layers) surface as warnings via runtime diagnostics rather than refusing. The
bundle is read once per open and is shared by every body built from it until
`CloseBundle`.

A bundle that lives inside a build content bundle or an opened `.rpak`
container (`ProductContentBundle.OpenContainer`) opens without unpacking to
product content via `OpenBundleFromContent` and `ExtendBundleFromContent`:
each `ContentReference` carries its own owning bundle/container context, so
sibling paths in `manifest.json` resolve against that bundle/container and an
overlay may come from a different container than the base bundle:

```csharp
using ProductContentBundle basePak = ProductContentBundle.OpenContainer(engine.Content, basePakPath);
using ProductContentBundle overlayPak = ProductContentBundle.OpenContainer(engine.Content, overlayPakPath);
using ContentReference baseManifest = basePak.OpenReference("parahuman/manifest.json");
using ContentReference overlayManifest = overlayPak.OpenReference("overlay/manifest.json");

CharacterBundleHandle bundle = engine.Characters.OpenBundleFromContent(new(baseManifest));
engine.Characters.ExtendBundleFromContent(new(bundle, overlayManifest));
```

Once `OpenBundleFromContent` or `ExtendBundleFromContent` returns, the
character bundle has read its files and does not depend on the
`ContentReference` or `ProductContentBundle` staying open.

## Overlays

A product adds to a bundle, or replaces parts of it, without touching the
export: a `parahuman-overlay/1` pack in its content is a `manifest.json`
naming whichever of a wardrobe catalog, a garment catalog and a face index
it ships, with their files beside them. `ExtendBundle` layers one onto an
open bundle:

```csharp
CharacterBundleHandle bundle = engine.Characters.OpenBundle(new("parahuman/manifest.json"));
engine.Characters.ExtendBundle(new(bundle, "overlays/merchant/manifest.json"));
```

Its wardrobe pieces, garment textures and face layers join the bundle's,
and one with the same slot and id as the bundle's replaces it. Overlays
layer in call order, so a later overlay wins over an earlier one. They
apply only before the bundle's first body: the bodies, composited
textures and shared materials built from a bundle hold what it read, so
an overlay after that is refused with `CSHARP_CHARACTERS_OVERLAY`. To
draw with a different set of overlays, a product closes the bundle and
opens it again.

Like a bundle, an overlay is trusted content. Its missing textures and
face layers are warnings through runtime diagnostics, and the call goes on. A
manifest that is not in content is refused as `OpenBundle` refuses one; a
missing piece GLB, or a catalog the reader cannot parse, refuses the call
with `CSHARP_CHARACTERS_OVERLAY`, naming the file. Such
an overlay may have replaced some of the bundle's pieces before the file
it could not read, so a product reopens the bundle after fixing its content.

## Bodies

```csharp
CharacterBundleHandle bundle = engine.Characters.OpenBundle(new("parahuman/manifest.json"));
using ContentReference clipSource = engine.Content.OpenReference(new("walk.clips.glb"));
RenderResource pack = engine.Animation.OpenAnimationClipPackFromContent(new(clipSource));

byte[] recipe = engine.Characters.GenerateRecipe(new(bundle, seed, NpcArchetype.Guard, CharacterGender.Seeded)).ToArray();
CharacterBody body = engine.Characters.CreateBody(new(bundle, recipe, CharacterLod.Low, pack, 256, false));
engine.Animation.AssociateAnimationClipPackByJointNames(new(body.Mesh, pack, producer, license));
engine.Animation.FitAnimationClipTranslation(new(body.Mesh, pack, "walk", "mixamorig:Hips",
    new(body.HipsScale, body.HipsScale, body.HipsScale), Vector3.Zero));
Appearance appearance = engine.Animation.CreateAnimatedMeshAppearance(new(body.Mesh));
```

**Recipes.** `GenerateRecipe` draws a recipe from the bundle's catalogs:
the same seed, archetype and gender draw the same recipe from the same
bundle. A product may keep, edit or author its own recipes instead; any
`parahuman/1` recipe is accepted by `CreateBody`, and one that does not
parse is refused with `CSHARP_CHARACTERS_RECIPE`. Presets (archetypes,
palettes, moods) beyond the four seeded archetypes are product data.

**Detail.** `Low` is about 3,100 triangles, for crowds and distant
characters; `Medium` about 26,800, for the foreground.

**Rest fit.** A clip pack binds to a body by joint names only when the pack
rests its joints in the same frames ([splat characters](splat-characters.md#posing)).
MPFB bodies rest in an A-pose that is not a clip pack's, so `CreateBody`
fits the body to the rest of `RestFrom`, an admitted clip pack carrying
`mixamorig:Hips` and the Mixamo body joints: each bone is turned onto the
direction the pack's bone points at rest, the skin follows by its weights,
and the joints rest in the pack's frames. The body keeps its own bone
lengths. Mixamo exports whose skeleton sits under a scaled (`0.01` cm-to-m)
or rotated (`Z-up` Armature) ancestor wrapper are absorbed into model space
automatically, and optional non-root joints in `bone-map.json` that are
absent from a 22-joint clip pack (such as `mixamorig:LeftEye`/`RightEye`)
inherit their parent's rest orientation and parent-relative offset and are
recorded as optional on the body resource so `AssociateAnimationClipPackByJointNames`
leaves them at rest without warning. Decoded
clip-pack rest poses are cached by clip-pack identity so crowds decode a
pack once. A `RestFrom` that is not a clip pack or lacks a usable
`mixamorig:Hips` joint is refused with `CSHARP_CHARACTERS_REST`. A body is
fitted to one pack's rest; packs that share it bind to it as well.

**Hips.** A pack's hips travel is authored for its own legs. `HipsScale`
is the body's `mixamorig:Hips` rest height over the pack's:
`FitAnimationClipTranslation` with that scale and no offset fits each clip
to the body. `Height` is the body's height from the soles to the top of
the head, in metres.

**Surface.** With `SkinTextureSize` above 0 the body draws a texture of
that side composited from the recipe's skin tone, hair colour and 6-slot
face layers (`complexion` -> `facial_hair` -> `nose` -> `eyes` -> `brows`
-> `lips`), sampled nearest when the recipe's face layers say so (an
`amiga-pixel` recipe, the default for generated ones) or `Nearest` is set
(for pixel art). Skin
textures are staged as raw RGBA8 (`TextureEncoding::RawRgba8`) and attached
as a shared Engine material on slot 0 keyed by `(bundle, skin_texture_key,
nearest)`, skipping PNG encode/decode completely and sharing each GPU skin
texture across bodies with matching compositor inputs (on the full export,
12 seeds need 7 textures and 1,000 seeds 501, and a recipe's `Low` and
`Medium` bodies always share one). With 0 it draws in its skin tone alone.

**Wardrobe.** A recipe's wardrobe (`boots`, `pauldrons`, `bracers`, `belt`,
`helmet`, `hair`, `beard`, and any other slot its catalog or an overlay
names, from the bundle's wardrobe catalog) is fitted to
the body and drawn as part of it: each piece is skinned to the joint(s) it
rides, so the clips that move the body move its pieces. The fit matches
Asset Studio on the body's own rest:
- **Boots** are scaled to their fit's height, width and length, stood on
  the ground, aligned to rings sampled on the leg at the ankle and cuff,
  and blended from the foot to the shin; body triangles below the boot
  overlap are culled.
- **Bracers** are oriented along rings sampled on the forearm with radial
  clearance and ride the forearm.
- **Belts** sit at the body's natural waist as slender bands, measured
  around `mixamorig:Hips` (wrapping over draped garment/cuirass waist
  surfaces when present, or the bare skin waist ring otherwise), and cinch
  the cloth under them.
- **Beards** anchor to measured face landmarks (chin/jaw/eye/mouth), ride
  `mixamorig:Head`, apply runtime tinting from `faceLayers.facialHairColor`
  / `style.beardColor` / `style.hairColor` by replacing the piece material's
  base colour RGB (preserving alpha) while sharing one GPU texture per beard
  piece, and carry `mouth_open`, `mouth_oh`, `mouth_smile`, and `mouth_frown`
  morph target deltas on `Medium` bodies so beards move cleanly with the jaw
  during portrait speech.
- **Pauldrons, helmets, and hair** fill boxes about the upper arm or head,
  scaled by height (headgear by the measured skull), and ride that joint.
  Paired pieces are fitted on the left and mirrored. Hair whose catalog fit
  is `tintable` takes `style.hairColor` as beards take theirs.
- **Open slots** (`hat`, `neck`, `pack`, `satchel`, `bandolier`,
  `eyewear`, or a product's own slot name) fill the box their piece's
  `attach` declares about a joint and ride it. A headgear piece's
  `hairPolicy` leaves hair off (`hide`, a helmet's default), keeps it
  (`keep`), or tucks its crown under the brim and keeps the ears and nape
  (`tuck-crown`, a hat's default).

A piece's material in the body's GLB carries its factors alone. The bundle
admits each worn piece's embedded texture according to its declared glTF
`mimeType` (PNG, JPEG, or WebP) once per piece, and makes one shared Engine
material per `(bundle, piece, tint)`. A body's appearance takes the body's
bound skin and piece materials in their slots when created;
`UpdateAnimatedMeshMaterials` binds over them slot by slot.
`CloseBundle` succeeds immediately even while bodies and appearances are
still alive: the bundle's lookup caches drop, live bodies and appearances
(including new appearances created on existing bodies and deferred bodies
finishing after `CloseBundle`) keep rendering with their bound materials,
and each retired material and its internal texture release automatically
once both the bodies and appearances referencing it are disposed.

**Garments.** A recipe's garments (its `garmentTextures` and `outfit.*`
params: tops, bottoms, skirts including the ankle-length `skirt:long`
(`outfit.bottom = "long-skirt"`), cloaks, and plate armour, a cuirass with
shin greaves) are fitted from the bundle's
garment shells over the body, cleared over each other and the skin, and
baked into the body, each skinned to the joints under it. Each draws with
its garments-index texture (its colour alone when it names none, with a
warning when its file is not in the index), sampled nearest when the
texture is `pixelated`: rough two-sided cloth, or metallic plate (metallic
0.65, roughness 0.35) for armour. A texture's `uvLayout` picks the shell's
UV set it is painted on: `v2` the shell's own, `v1` (or none) the older
layout the shell also carries.
The bundle admits each garment texture once and makes one shared Engine
material per `(bundle, texture, colour, nearest, armour)`, retired with the
bundle as piece materials are.

**Soft garments.** `SoftSlots` opts slots into `SoftBodies`: a
comma-separated list of slot, garment or garment ids (`"cloak"`). Empty,
the default, bakes every garment rigidly. A listed garment whose shell is
cloth-capable (a cloak, skirt, robe or tunic the bundle marks soft) is left
out of the body and handed to the product; one that is not stays baked,
with a warning. Crowds keep the default: only the product decides which
bodies simulate. `CharacterBody.SoftGarments` counts what the body handed
over, and `Characters.ReadSoftGarment` reads one, borrowed until the next
call:

```csharp
CharacterBody hero = engine.Characters.CreateBody(
    new CharacterBodyRequest(bundle, recipe, CharacterLod.Medium, pack, 256, false) with { SoftSlots = "cloak" });
// Once its animation instance is posed:
CharacterSoftGarmentResult cloak = engine.Characters.ReadSoftGarment(new(hero.Mesh, 0));
DynamicsSoftBody soft = engine.Dynamics.CreateSoftBody(cloak.Surface(world, placement, mass));
engine.Dynamics.SetSoftBodyJointAttachments(new(soft, instance, cloak.Attachments.ToArray(), false));
Material cloth = engine.Characters.CreateSoftGarmentMaterial(new(hero.Mesh, 0));
Appearance look = engine.Dynamics.CreateSoftBodyAppearance(new(soft, cloth, true));
```

A soft garment is its fitted surface at the body's rest in the body's
model space: `Particles` (position, texture coordinate and how firmly it
pins, 0 free to 1), `Triangles`, and `Attachments`, each pinned particle
held at an offset in a joint's frame, indexing joints as `ReadJoints` lists
them, so the attachments need no captured offsets. `Surface(world,
placement, mass)` places it where the body instance stands
([soft bodies](soft-bodies.md)). `Characters.CreateSoftGarmentMaterial`
makes a material that draws the garment as the body would bake it, on the
bundle's texture for it. The material is the caller's to dispose; the
texture is the bundle's, held by the body and by each such material and
retired with the bundle once they are gone.

**Solved garments.** `SolvedSlots` lists slots the same way, and leaves the
garment in the body: where the player or the product has turned
[garment solving](garments.md) on, the renderer moves it as cloth on the
nearest character, two garments at most, and elsewhere it follows the skeleton
as it would without.
There is nothing to step, attach or dispose. The body states how far each
vertex is held and which of its triangles are outermost, so its mesh is a
little larger. A slot is soft or solved, not both.

**Ownership.** `Mesh` is the caller's, released as any render resource.
`RecipeKey` is equal for bodies built from equal recipes. A bundle keeps
the last 16 bodies it built, by what they are built from (recipe, `Lod`,
the clip pack's rest, `SkinTextureSize`, `Nearest`, `SoftSlots` and `SolvedSlots`):
creating one of them again, such as a respawn or a level of detail swapped back, takes the
kept body instead of building it, even after its mesh was released. Bodies
built alike from one open bundle share one resource identity derived
directly from their inputs (no SHA-256 hashing) and admit directly from
their in-memory rig, bounds, and material slots without re-parsing the GLB.

**Off the update.** A body built in the call costs a few milliseconds (see
[cost](#cost)), so spawning a crowd at once can hitch the update. With
`Deferred` set, `CreateBody` returns at once and queues the build onto a
bounded Engine worker pool (`available_parallelism().clamp(1, 4)` workers):

```csharp
CharacterBody body = engine.Characters.CreateBody(
    new CharacterBodyRequest(bundle, recipe, CharacterLod.Low, pack, 256, false) with { Deferred = true });
// In a later update:
if (engine.Characters.ReadBody(body.Mesh) is { Ready: true } built)
{
    engine.Animation.AssociateAnimationClipPackByJointNames(new(built.Mesh, pack, producer, license));
    // ...fitted and shown as above, with built.HipsScale and built.Height.
}
```

Until the body is built its `Mesh` is the caller's to hold or release, its
`Height` and `HipsScale` are 0, and every other use of the mesh is refused
with `CSHARP_CHARACTERS_BODY_PREPARING`. `Characters.ReadBody` says when
it is `Ready`: a product call after the worker finishes takes the body in,
and the renderer then decodes and uploads it off the update too. The body
joins its creating call's preparation batch, which
`Graphics.ReadResourcePreparation` reports complete once the body draws
([deferred textures and meshes](csharp-product-project.md#deferred-textures-and-meshes));
a body whose build fails counts in `FailedResources`, and `ReadBody` and
every use of its mesh are refused with the failure until it is released. A
body its bundle kept, or one already building, is that body: ready at once,
or the same mesh. Which bodies to build at which `Lod`, and when to swap
them, stays the product's choice.

## Eyes and gaze

A body whose bundle maps the eye joints (`mixamorig:LeftEye` and
`mixamorig:RightEye` in `bone-map.json`) has eyeballs at `Low` and
`Medium`: a sclera and an iris drawn with the recipe's iris layer,
composited from the bundle's `irises` and shared per `(bundle, iris,
nearest)` as skin textures are. An `amiga-pixel` recipe's iris is
quantized to 18x18 with Bayer dithering and sampled nearest, on a warm matte
sclera (sRGB 218, 210, 200 at roughness 0.42); other skin modes draw a
neutral sclera (242, 240, 238 at 0.15). Each eyeball is skinned to its eye joint,
a child of the head that rests turned as the head does. A clip pack without eye
joints (the 22 Mixamo body joints) plays on such a body and leaves the
eyes looking where the head does.

`Characters.SetGaze` turns an instance's eyes through the pose path, by its
eye joints:

```csharp
engine.Characters.SetGaze(new(instance, YawDegrees: 25, PitchDegrees: -5));
```

The gaze is relative to the head: yaw positive to the character's left,
pitch positive up, both in degrees. The Engine clamps it to the bundle's
`eyeLookLimitsDeg`, turns both eyes about the body's up and side axes as
Asset Studio's look does, and adds it over the clips and `SetPose` as each
call settles. It holds until set again; 0 and 0 looks where the head does.
An instance whose mesh is not a body with eye joints is refused with
`CSHARP_CHARACTERS_GAZE`, as is a gaze that is not finite.

## Faces

A `Medium` body carries the bundle's eight facial expressions as morph
targets of its skin (and of any fitted 3D beard): `blink_L`, `blink_R`,
`mouth_open`, `mouth_oh`, `mouth_smile`, `mouth_frown`, `brow_up` and
`brow_furrow`, built on the body's own face and turned with it into the
clip pack's rest. A dark mouth interior, skinned to the head, closes the
throat behind the lips. A `Low` body has neither.
`Animation.ReadMorphTargets(body.Mesh)` names the targets and
`Animation.SetMorphWeights` sets them ([skeleton poses](skeleton-poses.md#morph-targets)).

`Characters.SetPortrait` lets the Engine play them on an animation
instance of the body, as each call settles. It plays on unscaled host
time, as a `Realtime` tween does ([appearance tweens](appearance-tweens.md)),
not on world time: a face keeps blinking and talking while gameplay time
is held or slowed, as in paused dialogue:

```csharp
engine.Characters.SetPortrait(new(instance, CharacterMood.Happy,
    new CharacterExpression(BrowFurrow: .2f), speechLevel, AutoBlink: true));
```

The portrait holds its mood's expression (`Neutral`, `Happy`, `Stern`,
`Surprised`, `Angry`, `Wink`) with `Expression`'s weights added, each up
to 1. With `AutoBlink` it blinks every two to five seconds, sometimes
twice. On a body with eyes its eyes dart now and then, added to the
instance's gaze and clamped with it. `SpeechLevel`, from 0 (silent) to 1,
opens and rounds its mouth in syllables, as from a voice's level or a typewriter; the product sets it
again as the level changes. Setting a portrait again keeps its blink
timing. Its weights replace the instance's own and its clips' for the eight
expressions, and `ClearPortrait` hands them back. An instance whose mesh has none of
the expressions is refused with `CSHARP_CHARACTERS_PORTRAIT`.

## Cost

Measured on den-agents (i7-12700K, release build, six runs with no other
builds or product hosts, load average 4.0–4.4; ranges span the runs).
Twelve seeded characters across all four archetypes come from the full
439-file export with 256² raw RGBA8 skin textures, 128² irises, eyes and
textured garment shells, and `mage.clips.glb`, all through the Engine's
`Characters` service:

```sh
cargo run --release -p csharp-engine-services --example parahuman_bench -- \
  <bundle-dir> fixtures/csharp-cloak-comparison/content/mage.clips.glb [--medium-first]
```

A body's skin texture is shared by its `Low` and `Medium` builds, so the
first build of a recipe composes it (about 80 ms for 12 skins, 6.7 ms a
body) and the other LOD reuses it. The bench builds `Low` first unless
given `--medium-first`; three runs went each way.

| Stage | Time | Split / Notes |
| --- | --- | --- |
| `OpenBundle` (439 manifest files, 159.6 MB) | 156–162 ms | Shared across all bodies until `CloseBundle` |
| `OpenAnimationClipPack` (`mage.clips.glb`) | 4.5–5.2 ms | Decoded rest pose cached per clip pack |
| 12 `Low` cold, composing their skins | 119–128 ms (10.0–10.6 ms/body) | `parahuman-core` 111–112 ms (skin 81, asm 19–20, fit 3.5, glb 7–8; avg 1,412 KB GLB) + Engine admission and materials 7–17 ms |
| 12 `Low` cold, skins already composed | 31–33 ms (2.6–2.7 ms/body) | `parahuman-core` 26–29 ms (asm 17–18, fit 3.5, glb 5–6) + Engine admission and materials 3–7 ms |
| 12 `Low` cached (bundle 16-body cache hit) | 0.18–0.24 ms (0.015–0.020 ms/body) | Same 12 recipes after releasing prior meshes |
| 12 `Low` deferred (4-worker pool, fresh seeds) | 0.30–0.33 ms on update thread; 54–58 ms wall to all 12 ready | Queues off-thread; `ReadBody` takes bodies in as workers finish |
| 12 `Medium` cold, composing their skins (8 morph targets + mouth) | 145–149 ms (12.1–12.4 ms/body) | `parahuman-core` 135–137 ms (skin 80–81, asm 30, fit 8.6–8.8, glb 16–18; avg 2,481 KB GLB) + Engine admission and materials 8–13 ms |
| 12 `Medium` cold, skins already composed | 60–62 ms (5.0–5.2 ms/body) | `parahuman-core` 52–54 ms (asm 28–29, fit 8.7–9.5, glb 14–16) + Engine admission and materials 8–10 ms |
| 12 `Medium` cached (bundle 16-body cache hit) | 0.19–0.22 ms (0.016–0.018 ms/body) | Same 12 recipes after releasing prior meshes |
| 12 `Medium` deferred (4-worker pool, fresh seeds) | 0.14–0.25 ms on update thread; 60–64 ms wall to all 12 ready | Queues off-thread; `ReadBody` takes bodies in as workers finish |

Skin textures stay raw RGBA8 and deduplicate on slot 0 across matching
recipes and across `Low`/`Medium` LODs; clip-pack rest poses cache per
pack; and Engine-written body GLBs admit directly from `BuiltGlb` metadata
without GLB re-parsing or hashing.

The crowd fixture's twelve walking bodies, drawn fullscreen at 1080p in
`rusty dev --output window` on an RX 9070 XT (RADV) with
`RustyEngineProductSceneShadows` enabled so the sun casts, cost these GPU
pass medians (`engine.renderer`, two runs each):

| Pass | `Low` | `Medium` |
| --- | --- | --- |
| Skinning | 0.10–0.15 ms | 0.15 ms |
| World | 0.41–0.43 ms | 0.49–0.50 ms |
| Shadows | 0.28 ms | 0.42 ms |

Every queued primitive of every body is skinned in one compute dispatch:
the bodies' rest data and posed vertices are ranges of shared arena
buffers, and the dispatch reads and writes each job at its offsets. A
dispatch costs about 5 µs here whatever its size, so a dispatch per
primitive, ten or so per body, would cost these twelve bodies 0.56 ms of
skinning at `Low` and 0.64 ms at `Medium`. Eyes (iris and sclera) and the
two garment shells a body usually wears add four primitives to its five
(`Low`) or six (`Medium`), and 14–15% to its vertices. The same twelve
bodies drawn without them, in the same scene, cost 0.37 ms of world pass
at `Low` and 0.43–0.47 ms at `Medium`, and 0.25 ms and 0.36 ms of shadows.
Twelve `Medium` bodies without eyes or garment shells, instanced from one
GLB and walking under a shadowing sun (`splat_crowd --lights`), cost on the
RX 9070 XT 0.20 ms of world pass, 0.13 ms of shadows and 0.02 ms of
skinning; 48 of them 0.30 ms, 0.44 ms and 0.06 ms.

A face's eight weights, all changed every frame on every body
(`splat_crowd --morph` with a `Medium` body walking, 1080p, RX 9070 XT),
add 0.003 ms to the skinning pass for one body, 0.004 ms for 12 and 0.01 ms
for 48, and nothing measurable to the world pass. Sending and evaluating
the weights adds 0.1 ms of CPU a frame for 12 bodies and 0.2 ms for 48.
