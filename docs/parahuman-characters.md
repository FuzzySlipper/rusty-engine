# Parahuman characters

A parahuman character is a body the Engine builds from a recipe: MPFB2
macro and detail morphs over one base mesh, skinned to the 22 Mixamo body
joints, with a composited skin and face texture. Asset Studio exports the
data (`studio export-parahuman-data`) as a `parahuman-data/1` bundle; a
`parahuman/1` recipe, about 1 KB of JSON, names one character in it. The
`Characters` service reads the bundle from product content, draws seeded
recipes from it, and creates each body as an animated mesh resource, which
the product places and plays as any other.

The bundle's code lives in `rust/crates/parahuman`, kept from
`FuzzySlipper/rusty-parahuman`, which remains the home of its CLI and its
recipe contract. Only `csharp-engine-services` depends on it.

## The bundle

A bundle is character data and is never committed. A product copies the
export into its content and opens its `manifest.json`; every other file is
read by the path the manifest gives, relative to it:

- `bone-map.json`, mapping MPFB2 bones onto the Mixamo joints;
- under the manifest's `packsDir`: `mesh.aspack`, `skeleton.aspack`,
  `targets-macro.aspack`, `targets-detail.aspack`, and `proxy-low.aspack`
  for `Low` bodies;
- the face index and its layer PNGs, and the garment and wardrobe
  catalogs, where the manifest names them.

A missing or unreadable file refuses `OpenBundle` with
`CSHARP_CHARACTERS_BUNDLE`, naming the file. The bundle is read once per
open (about 110–140 ms for a full export on den-agents) and is shared by
every body built from it until `CloseBundle`.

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
names every body joint and rests them in the same frames
([splat characters](splat-characters.md#posing)). MPFB bodies rest in an
A-pose that is not a clip pack's, so `CreateBody` fits the body to the rest
of `RestFrom`, an admitted clip pack naming the 22 Mixamo body joints: each
bone is turned onto the direction the pack's bone points at rest, the skin
follows by its weights, and the joints rest in the pack's frames. The body
keeps its own bone lengths. A pack whose skeleton hangs from a turned or
scaled frame, or that rests a joint scaled, or that lacks a body joint, is
refused with `CSHARP_CHARACTERS_REST`; so is a `RestFrom` that is not a
clip pack. A body is fitted to one pack's rest; packs that share it bind
to it as well.

**Hips.** A pack's hips travel is authored for its own legs. `HipsScale`
is the body's `mixamorig:Hips` rest height over the pack's:
`FitAnimationClipTranslation` with that scale and no offset fits each clip
to the body. `Height` is the body's height from the soles to the top of
the head, in metres.

**Surface.** With `SkinTextureSize` above 0 the body draws a texture of
that side composited from the recipe's skin tone, hair colour and face
layers, sampled nearest when `Nearest` is set (for pixel art). A bundle
keeps the last 64 composited textures by what they are composited from:
seeded recipes often share one (on the full export, 12 seeds need 7
textures and 1,000 seeds 501), and a recipe's `Low` and `Medium` bodies
always do. With 0 it draws in its skin tone alone.

**Wardrobe.** A recipe's wardrobe (boots, pauldrons, bracers, a belt, a
helmet or hair, from the bundle's wardrobe catalog) is fitted to the body
and drawn as part of it: each piece is a primitive of the body's GLB,
skinned to the joint it rides, so the clips that move the body move
its pieces. The fit is Asset Studio's, on the body's own rest. Boots are
scaled to their fit's height, width and length, stood on the ground, and
moved so their ankle and cuff meet rings sampled on the leg; they ride the
foot below the ankle and the shin above it. Bracers are sized to clear
rings sampled on the forearm and ride the forearm. Pauldrons, a belt, a
helmet and hair fill boxes about the upper arm, hips and head, scaled by
the body's height, and ride that joint. Paired pieces are fitted on the
left and mirrored. The body's triangles under boots are cut from it, so
no skin shows through them, and a helmet leaves hair off.

A piece's material in the body's GLB carries its factors alone. The
bundle makes one material per worn piece, with the piece's texture, on
the first body wearing it, and a body's appearance takes those materials
in its pieces' slots when it is created; `UpdateAnimatedMeshMaterials`
binds over them slot by slot. A crowd therefore holds each piece's
texture once. `CloseBundle` disposes the bundle's piece materials and is
refused with `CSHARP_CHARACTERS_BUNDLE_IN_USE` while an appearance still
wears one; a body outliving its bundle draws its pieces in their factors
alone.

Only rigid slots are baked into the body. A piece meant to move as a soft
body (long hair, a cloak, garments) cannot be part of the body's mesh:
`SoftBodies` takes the product's geometry (`Surface(...).WithSkin`,
`SetSoftBodyJointAttachments`). When the bundle carries such a slot,
`CreateBody` is to return it as fitted geometry (positions, uvs,
triangles, and joint offsets for its attachments) for the product to hand
to `SoftBodies`, and never bake it. No bundle carries one yet.

**Ownership.** `Mesh` is the caller's, released as any render resource.
`RecipeKey` is equal for bodies built from equal recipes. A bundle keeps
the last 16 bodies it built, by what they are built from (recipe,
`Lod`, the clip pack's rest, `SkinTextureSize` and `Nearest`): creating
one of them again, such as a respawn or a level of detail swapped back,
takes the kept body instead of building it, even after its mesh was
released. Bodies built alike from one open bundle are one resource: the
Engine wrote the body's GLB, so it names it by the bundle and what the
body is built from, and only decodes it, without hashing or checking it
as product content is.

**Off the update.** A body built in the call costs the call a few
milliseconds, and a texture or a piece seen for the first time more (see
[cost](#cost)), so spawning a crowd at once hitches the update. With
`Deferred` set, `CreateBody` returns at once and builds the body on an
Engine worker:

```csharp
CharacterBody body = engine.Characters.CreateBody(new(bundle, recipe, CharacterLod.Low, pack, 256, false, Deferred: true));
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

## Faces

A `Medium` body carries the bundle's eight facial expressions as morph
targets of its skin: `blink_L`, `blink_R`, `mouth_open`, `mouth_oh`,
`mouth_smile`, `mouth_frown`, `brow_up` and `brow_furrow`, built on the
body's own face and turned with it into the clip pack's rest. A dark
mouth interior, skinned to the head, closes the throat behind the lips. A
`Low` body has neither. `Animation.ReadMorphTargets(body.Mesh)` names the
targets and `Animation.SetMorphWeights` sets them
([skeleton poses](skeleton-poses.md#morph-targets)).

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
twice. `SpeechLevel`, from 0 (silent) to 1, opens and rounds its mouth in
syllables, as from a voice's level or a typewriter; the product sets it
again as the level changes. Setting a portrait again keeps its blink
timing. Its weights replace the instance's own for the eight expressions,
and `ClearPortrait` hands them back. An instance whose mesh has none of
the expressions is refused with `CSHARP_CHARACTERS_PORTRAIT`.

## Cost

Measured on den-agents (CPU, release build, a mean over 12 seeded
Townsfolk from a full export, with the machine at load 7–11), per body:

| Step | `Low` | `Medium` |
| --- | --- | --- |
| Assembly: morphs, skin, face, wardrobe | 0.9–1.0 ms | 1.6–1.7 ms |
| Rest fit: reading the clip pack's rest (about 1 ms), fitting body, wardrobe and face | 1.2–1.4 ms | 1.6–1.7 ms |
| GLB written, with a 256² skin | 0.3–0.5 ms, 1.0 MB | 0.7–1.9 ms, 1.9 MB |
| Admission as an animated mesh | 0.3 ms | 0.4 ms |

A skin texture the bundle has not kept costs 6 ms to composite and encode
at 256², and 9 ms at 512². A worn piece's texture is re-encoded as an RGBA
PNG once per bundle, in 2–16 ms; the first twelve bodies of a fresh bundle
spent 7 ms each on them. Admission is cheap because the GLB is the
Engine's own and only decoded: a product's GLB of the same size imports
in about 8 ms, checked, hashed and measured by decoding its mesh.

Built in the call, twelve bodies with their textures not kept take
200–260 ms of it, about 18 ms a body; with the textures kept, 4–6 ms a
`Medium` body. Deferred, the twelve calls take 0.3–0.6 ms in all. Their
bodies are taken in over the following calls, at most 2.5–3.2 ms in one
call where several land together and the bundle makes their pieces'
materials for the first time, and all are ready within 100–120 ms. The
renderer then decodes a `Medium` body's GLB in about 5 ms on its workers
and takes it in for 0.04–0.08 ms, against 7–8.5 ms on the update when it
is not deferred.

Drawn at 1080p on an RX 9070 XT (RADV), unshadowed, twelve bodies with
their wardrobes cost 0.18–0.23 ms of the world pass at `Low` and
0.23–0.30 ms at `Medium`. Twelve `Medium` bodies walking, with all eight
face weights changing every frame (`splat_crowd --morph`), cost the whole
frame on an RTX 3080 0.29–0.32 ms of GPU time unshadowed and 0.64 ms with
a shadowing sun (world 0.33 ms, shadows 0.17 ms, skinning 0.11 ms); on
the RX 9070 XT, 0.25 ms and 0.73 ms.

A face's eight weights, all changed every frame on every body
(`splat_crowd --morph` with a `Medium` body walking, 1080p, RX 9070 XT),
add 0.003 ms to the skinning pass for one body, 0.004 ms for 12 and 0.01 ms
for 48, and nothing measurable to the world pass. Sending and evaluating
the weights adds 0.1 ms of CPU a frame for 12 bodies and 0.2 ms for 48.

## Not yet

Bodies have no eyes, so a portrait's gaze and eye darts are not played
(Asset Studio #11511). The garment catalog's textures (tunics, trousers,
cuirasses) are not drawn: a bundle carries no garment meshes to draw them
on.
