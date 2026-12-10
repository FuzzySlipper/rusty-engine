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
and drawn as part of it: each piece is a further primitive of the body's
mesh, skinned to the joint it rides, so the clips that move the body move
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
`RecipeKey` is equal for bodies built from equal recipes. Each body is its
own resource: bodies are not cached, and creating one is a step of
product setup, not of an update.

## Cost

Measured on den-agents (CPU, one body, a full export), as the body is
built before admission:

| Step | `Low` | `Medium` |
| --- | --- | --- |
| Morph, skin and assemble | 0.6 ms | 1.1 ms |
| Rest fit | 0.04 ms | 0.3 ms |
| 256² texture, composited and encoded | 2–5 ms | 2–5 ms |
| GLB written | 0.1 ms, 152 KB | 0.3 ms, 976 KB |

Fitting a wardrobe adds 5–25 ms to a body. A worn piece's texture is
re-encoded as an RGBA PNG once per bundle, in 1–6 ms for 512² to 1024².

Admission then imports the GLB as any animated mesh. In
`fixtures/csharp-parahuman-crowd`, twelve bodies with their wardrobes,
created, associated and given appearances, take 170–350 ms at `Low` with
256² textures, and 135–265 ms at `Medium` with 512² (the lower figures
with their textures kept). Drawn at 1080p on an RX 9070 XT (RADV),
unshadowed, the twelve cost 0.18–0.23 ms of the world pass at `Low` and
0.23–0.30 ms at `Medium`; bare, they cost 0.08 ms and 0.12 ms.

## Not yet

Bodies carry no facial blendshapes and no eyes; the portrait controller
and gaze are not driven. The garment catalog's textures (tunics, trousers,
cuirasses) are not drawn: a bundle carries no garment meshes to draw them
on. A body is created on the calling lane, not deferred.
