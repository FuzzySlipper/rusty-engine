# Materials and shaders

The Engine's standard shader, a product's own WGSL, and the features that
draw through them: water, screen reflections and projected decals.
Every colour here is linear; decode an sRGB colour with `Color.FromSrgb`
([colours](csharp-lifecycle.md#colours)).

## The standard shader

Retained meshes, voxel surfaces and GLB parts all draw with the Engine's
standard shader: metallic-roughness lighting (Lambert diffuse plus GGX
specular) from the scene's lights and requested shadows, in linear light,
then finished by the product's [exposure, tone mapping and
fog](renderer-settings.md#exposure-tone-mapping-and-fog).
`MaterialRequest.Metalness` (and a GLB's metallic factor) runs from 0, a
dielectric, to 1, a metal. A metal has no diffuse; its specular takes the base
colour, and it reflects ambient light (and a hemisphere light along the
reflection) as a uniform environment, so its look depends on those lights.
Dielectrics take ambient light as diffuse only, but for one that [reflects
the scene](#screen-reflections), which mirrors the ambient light and the
probes where it finds nothing of the scene. With [the sky's
light](skies.md#the-skys-light) on, every surface reflects the sky instead. A
material compiles only the features its contents use:

| Feature | A material has it when |
| --- | --- |
| Unlit | it is a GLB `KHR_materials_unlit` material, an Engine primitive, or `MaterialRequest.Unlit` is set (signage, UI in the world: the base colour as it is, no lights or emission) |
| Alpha mask | its alpha mode is `MaterialAlphaMode.Mask`, or its voxel surface is masked |
| Voxel surface | it carries a voxel surface mapping |
| Normal map | it is a GLB material with a normal texture, or `MaterialRequest.NormalMap` names one |
| Emissive map | it is a GLB material with an emissive texture, or `MaterialRequest.EmissionMap` names one (sRGB; it multiplies `EmissionColor` × `EmissionIntensity`) |
| Occlusion map | it is a GLB material with an occlusion texture, or `MaterialRequest.OcclusionMap` names one (opened with `TextureColorSpace.Linear`; its red channel scales the ambient, hemisphere and sky light the surface takes, by `OcclusionStrength`: 1, or 0, applies it fully) |
| ORM map | `MaterialRequest.OrmMap` names a packed occlusion, roughness, metalness texture (glTF's R, G, B; opened with `TextureColorSpace.Linear`; a material takes it or `OcclusionMap`, not both). Red is occlusion as above; green multiplies `Roughness` and blue `Metalness` per texel, so one texture mixes matte and glossy or metal and dielectric regions. It reads as the base texture does: the mesh uv or the triplanar planes, with the same repeats, offset and stochastic tiling |
| Triplanar | its `TriplanarSharpness` is nonzero ([three planes](smooth-voxel-surfaces.md#textures-on-reconstructed-surfaces)) |
| Flat shading | `MaterialRequest.FlatShading` is set (or a static mesh asset's material says `flatShading`): each triangle shades from its own plane, taken from the world position's screen derivatives and turned to face the mesh's normal, so a low-poly prop with welded smooth normals reads as faceted; its normal map is ignored. A GLB's authored materials are never flat by themselves: replace a slot's material with a flat one through `Animation.UpdateAnimatedMeshMaterials` or bind it on a static mesh |
| Stochastic tiling | its `StochasticTiling` is nonzero (three blended hex tiles per sample) |
| Water | `MaterialRequest.Water` (or an authored material's `Water`) has a depth scale, on a blended material: the surface is tinted by the depth of the scene behind it, foams along the shore, ripples and reflects at grazing angles ([water](#water)) |
| Screen reflection | `MaterialRequest.ScreenReflection` is nonzero on a lit material that is not water: it reflects the scene up to that roughness, as glass does when it blends ([screen reflections](#screen-reflections)) |
| Glass refraction | `MaterialRequest.Refraction` (or `AuthoredMaterialAppearanceRequest.Refraction`) is nonzero (`0` to `1`) on a blended material that is not water: thin-pane refraction reads the opaque scene copy and bends what lies behind it along the shading normal, on meshes and voxel volumes alike ([glass](#glass-refraction-and-tinted-sun-shadows)) |
| Tinted sun shadows | `MaterialRequest.ShadowTransmission` has any nonzero channel (linear RGB `0` to `1`) on a blended material that is not water: directional sunlight passing through the surface is tinted across shadow-map cascades, ray-traced lighting and baked light probes ([glass](#glass-refraction-and-tinted-sun-shadows)) |
| Leaves | `MaterialRequest.Foliage` has `Leaves` set (lit, not water): `Transmission` is the share of the light on the far side that comes through, a channel each, times the base colour, so a crown glows with the sun behind it; a masked leaf keeps the share of the pixel it covers as it shrinks with distance (dithered over the samples) where another masked surface loses its thin parts to the cutoff |
| Wind | `MaterialRequest.WindBend` or `WindFlutter` is nonzero (or a static mesh asset's material has `wind`): the part sways in [the scene's wind](weather.md#wind) in the world and shadow passes alike. `WindBend` is how far each metre of a vertex's height above the part's origin leans with the wind at unit strength, in metres, so a stalk leans straight from its root; `WindBow`, in metres of the mesh's own height, holds the part stiff below about that height and bends it toward its top, as a trunk bows (the lean grows with `height² / (height + WindBow)`; the tree's height suits it, and its top then leans half as far, so double the bend to match; the mesh needs rings of vertices up its trunk to show the curve). Its shadow and its [distant cards](vegetation-fields.md) take the same curve, and traced rays lean it straight to the same top; `WindFlutter` is how far a vertex circles at unit strength, in metres, times its colour's alpha, so leaves and grass tips flutter while their roots (alpha 0) hold; a mesh without vertex colours flutters whole, and a masked material's coverage leaves that alpha out. Masked leaves resolve anti-aliased under multisampling: a masked material covers its pixel's samples by its alpha sharpened about the cutoff, and masked sprites do the same |

A picture on a voxel face reads the right way round to someone facing it, on
all six faces and however the voxels are drawn: chunks, reconstructed
surfaces, triplanar planes, voxel bodies. The sides hold it upright. On a top
face its right is −Z and its top −X; on an underside its right is −Z and its
top +X. A material's tile scale and origin are in cells along the picture's
right and down it.

Materials with the same features share pipelines and batch together. A new
feature set, a material's with the mesh's own streams (terrain layer
weights, vertex occlusion), compiles once for each pass it draws in, on the
renderer's workers, when the first object drawing it is created; the object
draws nothing until then, and its call's [preparation
batch](csharp-product-project.md#deferred-textures-and-meshes) says when. A
feature set is made only on the targets its objects' layer draws into: the
scene's are not made for the sky light's capture of the backdrop. A target nobody could name before it
drew (a capture's, one a setting just changed), and the first shadow or
ambient occlusion pass, make every feature set already in use as they first
draw. The shader is composed from importable WGSL modules in
`render-shaders/src/shaders/` (`types`, `view`, `material`, `surface`,
`lighting`, `tonemap`, `finish`, `shade`).

Instances of one mesh need not each have a material to look different:
`Graphics.UpdateStaticMeshMaterialFactors(new(appearance, factors))` sets,
per material slot of one static mesh appearance, a base colour, a texture
tint and an emission over the slot's material (`MeshMaterialFactors.Tint`
for the common case), as `Animation.UpdateAnimatedMeshMaterialFactors` does
for a GLB's slots; an empty set restores the materials' own. Appearances of
one mesh each carry their own factors, and the instances still batch.

### Glossy highlights (specular antialiasing)

A low roughness puts a light's whole GGX highlight on a few pixels: at
roughness 0.05 its peak is tens of thousands of times its edge. Where the
shading normal turns quickly across the screen (ripples, beads, texel facets,
curved formations), the peak lands on single pixels and jumps between them as
the normal or the view moves, and no antialiasing settles it: multisampling
shades once a pixel, and the temporal stage cannot hold a peak that moves
every frame. With the renderer setting `SpecularAntialiasing` (on by
default; `RustyEngineProductSpecularAntialiasing`, the player's video option
*Glossy highlight smoothing*), the standard shade stage widens the surface's
roughness by how fast its normal turns across the pixel before it lights
anything (`rusty::lighting::filtered_roughness`; Kaplanyan et al. 2016, as
Filament has it): alpha² gains 2 × 0.25 × (|dpdx n|² + |dpdy n|²), at most
0.18. The widened roughness feeds every light's GGX, the sky's prefiltered
reflection, the environment term and the [screen reflection](#screen-reflections)
march, so wet ground, puddles, ice, water and any material set glossy get it
alike. A flat glossy surface keeps its roughness (its normal does not turn),
and a smooth curve barely changes; a rippled one shows a soft sheen in place
of sparkle and still reads glossy.

How it meets a [product shader](#product-shaders): `Surface.roughness`
arrives as the material gives it, not widened, since `shade` may still change
the normal. A `shade` that ends in `standard_shade` is widened from the
normal it hands over, its own ripples included, so it needs no widening of
its own; one that already widens should drop that, or it is widened twice (a
kernel about twice as wide, nothing worse). A `shade` that wants its
roughness as it is calls `standard_radiance` and `finish` itself, which are
never widened. The widening takes screen derivatives, so `standard_shade`
belongs where every fragment of the pixel quad calls it; inside a branch
that splits a quad its widening there is undefined.

It costs a few instructions a fragment: about 0.01 ms of the world pass for
a rippled glossy sheet filling half a 1920×1080 view with 4× multisampling
on an RX 9070 XT (measured beside another game's GPU load); off, the shade
stage skips the derivatives. On rippled sheets at roughness 0.05 under a
near lamp, the pixels that jump from dark to bright between frames fell by
83 to 100% multisampled and 69 to 86% under the temporal stage; a flat sheet and a
rough (0.6) one drew the same or within a few levels.

### Surfaces close together

The world pass projects each vertex from its offset from the camera, so depth
resolves as finely kilometres from the world origin as beside it, and it is
finest far off (1 at the near plane, 0 at the far plane), so the near plane
may be as close as a product likes. A surface drawn just in front of another
(a kit wall over a voxel wall, a panel on a wall) shows whole while it stands
clear by more than about a millionth of its distance: 0.1 mm at 100 m, 2 mm at
2 km. Closer than that, or behind, the other surface shows through in crisp
patches that change as the view turns.
A reconstructed voxel surface can stand millimetres off its cell boundary, so
a piece meant to cover a voxel wall keeps a centimetre or more in front of
that boundary. Marks laid on a surface are [projected decals](#projected-decals).

## Product shaders

Grow the standard shader through an Engine request when a look is common. For
a look of the product's own (toon or rim lighting, dissolves, stylised
colour), write a shader. It is one WGSL file in the product's content, opened
like a texture:

```csharp
RenderResource toon = engine.Graphics.OpenResource(new RenderResourceRequest("shaders/toon.wgsl")).Handle;
Material material = engine.Graphics.CreateMaterial(request with
{
    Shader = new MaterialShader(toon, new Vector4(0.2f, 0.8f, 1f, 3f)),
});
```

The file defines `shade`, which the world pass calls in place of the standard
shade stage, after the standard stages have sampled the material's textures,
normal map, triplanar planes and alpha mask:

```wgsl
#import rusty::types::Surface
#import rusty::material::material
#import rusty::view::frame
#import rusty::shade::standard_shade

fn shade(surface: Surface) -> vec4<f32> {
    let lit = standard_shade(surface);
    let view = normalize(frame.camera.xyz - surface.world_position);
    let rim = pow(1.0 - max(dot(surface.normal, view), 0.0), material.parameters[0].w);
    return vec4<f32>(lit.rgb + material.parameters[0].rgb * rim, lit.a);
}
```

- **Per material, and one vector per instance.** `MaterialShader`'s eight
  parameter vectors (`Parameter0` to `Parameter7`) and two textures belong
  to the material, like the standard shader's colour and maps
  (`UpdateMaterial` changes them at runtime, at next to no cost where nothing
  else of the material changes; any other change makes all that draws with it
  anew), and the per-instance factors
  above (base colour, texture tint, emission) still apply over a
  product-shaded material. An animated instance also has one vector of its
  own, `Surface.instance_parameter`, which every part of its mesh reads
  whatever material it draws with: `Animation.SetInstanceParameter(new(instance,
  value))`, zero until set. It is meant to change every update (a face's
  expression, a fade): characters sharing one material each read their own,
  a changed value rewrites only that instance's GPU part rows, and an
  unchanged one sends nothing. `fixtures/csharp-skinned-product-shader`
  draws two skinned chains sharing one material, each with its own value.
- **What it gets.** `Surface` holds the base colour and alpha, the tint
  (material, node and vertex colour without the texture), the shading normal,
  world position, uv, roughness, metalness, occlusion and emission, and of a
  [scene of cubes](smooth-voxel-surfaces.md#scenes-of-cubes) `cube_width`, how
  many cells its cube is wide.
  `material.parameters` holds the eight `MaterialShader` vectors, and
  `product_map_a` and `product_map_b` (with `product_sampler_a`/`_b`, in
  `rusty::material`) its `TextureA` and `TextureB`: white when unset, sampled
  as they were opened (a ramp or noise read as data is opened with
  `TextureColorSpace.Linear`). `frame.time.x` (`rusty::view`) is the Engine's
  [presentation time](csharp-lifecycle.md#presentation-time) in seconds: it
  advances with the simulation, every presented frame, holds while it is
  paused, and needs no material update, so scrolling, pulsing and dissolving
  cost nothing per frame on the C# side. `material.parameters` change only
  when an update sets them, so motion integrated in C# steps at the update
  rate; so does `Surface.instance_parameter`. Any standard module may
  be imported: `rusty::shade::standard_shade` lights and finishes a surface
  (its roughness [widened](#glossy-highlights-specular-antialiasing) first),
  `rusty::lighting` has `standard_radiance` and the light rows (laid out
  in `rusty::types::Light`; a shadowed directional light's row carries its
  cascades' split depths and view axis, or how far its squares reach, rather
  than a position and range),
  `rusty::finish::finish` returns its colour unchanged (the finish pass
  finishes everything the world draws), and `rusty::material` has the
  material's textures and samplers.
- **Product data.** An inline mesh may carry four values per vertex that
  the Engine never reads (`MeshResourceCreateRequest.ProductData`, a
  `Vector4` per vertex, any values), and `shade` reads them interpolated as
  `Surface.product_data`: where a fragment lies on a piece, codes that shape
  it, anything that is not a colour. A mesh without them reads zero.
  Partitions carry them as they carry colours. Slots whose material has no
  product shader ignore them. A mesh with them costs 16 bytes a vertex on
  the GPU and draws by itself, in no multi-draw (as a
  tangent-mapped static mesh does); one without costs nothing. The displace and
  caster stages do not see them. `fixtures/csharp-mesh-composition`
  (`mesh.productdata true`) draws them as colour, whole, cut into parts and
  absent.
- **What it returns.** The fragment's colour in linear light, and its
  alpha. The [finish pass](renderer-settings.md#exposure-tone-mapping-and-fog) applies bloom,
  exposure, tone mapping and fog after it. It may `discard`.
- **Variants.** It compiles once per standard feature set its materials use
  and may test them (`#ifdef NORMAL_MAP`, `UNLIT`, `VOXEL_SURFACE`,
  `TRIPLANAR`…). Its own keywords, like Unity's shader features, are chosen
  when it is opened: `new RenderResourceRequest("shaders/fx.wgsl") with {
  ShaderKeywords = "DISSOLVE GLOW" }` opens that variant as its own resource
  (in any order), compiled with `#ifdef DISSOLVE` and `#ifdef GLOW` true.
  Keywords are upper case (`[A-Z_][A-Z0-9_]*`) and may not be a standard
  feature's name. Materials sharing a shader variant and feature set batch
  together; each variant adds its own pipelines.
- **Shadows.** A shader may also define `fn cast_shadow(caster: Caster)`,
  which the shadow pass calls for its materials after the alpha mask and
  which may `discard`, so a dissolve's shadow follows its image. `Caster`
  holds the uv, world position and alpha (part, vertex and base texture).
  It may read `frame.time`: while such a caster draws, the shadow maps
  redraw as presentation time moves. Defined under a keyword's `#ifdef`, only
  that variant has it. Without it, materials cast through the standard
  caster.
- **Vertices.** A shader may define `fn displace(vertex: Vertex) ->
  vec3<f32>`, which the world and shadow passes' vertex stages call for the
  vertex's world position, so a banner waves, a flag ripples or a creature
  breathes in its image and its shadow alike. `Vertex` holds the world
  position and normal as the part's transform (and the wind feature, when
  the material has it) placed them, the mesh's own position and normal, the
  uv, the vertex colour, the part's origin in the world and its part index.
  It may read `frame.time` and the scene's wind (`frame.wind`: xy its unit
  direction over the ground, z its strength, w its gust share), and
  `rusty::wind::wind_displace` is the wind feature's own sway. While a
  displacing material draws, the shadow maps redraw as presentation time
  moves, as they do for a caster stage. The view and the shadows cull a part
  by its mesh's bounds, so a vertex moved beyond them can vanish at the
  view's edge. Declare how far the stage can move a vertex, in metres, as
  `MaterialShader.DisplacementBound` (finite, non-negative; 0 by default):
  the material's parts cull by their bounds grown that far, so storm waves
  or a creature's leap stay drawn and shadowed. Growing it costs only the
  extra parts drawn near the view's edge. `UpdateMaterial` with a new bound
  regrows them.
- **Displaced normals.** Displacement that tilts the surface leaves the
  mesh's normal behind. A shader may also define
  `fn displace_normal(vertex: Vertex) -> vec3<f32>`, which the world pass's
  vertex stage calls with the same `Vertex` for the world normal (any
  length; the Engine normalizes it). It is interpolated across triangles
  like a mesh normal, so the normal map, triplanar planes, the water look's
  ripples and the lighting all start from it, and `Surface.normal` carries
  it. Give it the closed-form slope of the same sum `displace` moves by: for
  a wave `y = a sin(k·xz)` it is `(-a k.x cos(k·xz), 1, -a k.y cos(k·xz))`.
  A normal rebuilt in `shade` from `dpdx`/`dpdy` of the world position is
  one per triangle, so it shows the mesh's facets. The shadow pass needs no
  normal and does not call it; without it, the mesh's normal shades.
- **Compiled off the update.** `OpenResource` only reads a shader: it
  refuses one that is not UTF-8 or has a malformed keyword with
  `CSHARP_SHADER`, and costs what opening any small file costs. Once a call
  has made something draw with a material of it, the renderer's workers compose
  the shader with the standard modules and make the pipelines that takes; a
  keyword variant is made the same way. An object drawing with a new material
  draws nothing until they are taken in, usually a few frames on (seconds with
  a cold driver shader cache). That takes no
  further call, so it shows in a held world too, and the window, the stream
  and a capture all show it from then on. An object whose material is updated in
  place stays as it was until then, and so does a static mesh object given
  another appearance or whose material bindings are updated
  (`UpdateStaticMeshMaterials`): it draws its old appearance until the new one
  is in. The call that makes something draw with the material
  joins a [preparation
  batch](csharp-product-project.md#deferred-textures-and-meshes), so
  `ReadResourcePreparation` says when it draws.
- **Compiled ahead.** A material that nothing draws yet has what a mesh in the
  world would draw it with compiled too, behind everything that something
  draws, so a mesh shown with it later need not wait. No batch waits for that,
  and `PendingResources` counts it. So a game that makes the materials of
  things to come behind its menu or its loading screen has them compiled by
  the time they come. A skinned mesh draws a
  material with variants of its own; a material that skinned meshes draw
  sets `MaterialShader.Skinned`, and its call makes those (with and without
  vertex tangents) in its own batch, so once the batch is done a character
  shown with it draws in its first frame. Without it, a skinned part waits
  for them at its first draw. What is held (`RenderLayer.Viewmodel`) draws
  with variants of its own as well: a `Skinned` material's call makes those
  too, and anything else waits for them when it is first held.
- **A shader that does not compile.** One that does not
  compose is found out by the first pipelines made with it, an object's or
  those made ahead: they count as failed there, its materials draw with the
  standard shade stage, and the renderer's skipped ops name its file, line and
  column. A
  product shader draws in blended passes too, and on
  [the cells of a voxel body](voxel-bodies.md#cells-with-a-products-shader)
  however it is drawn.
- **Lifetime.** A shader resource is held while a material uses it. Under
  `rusty dev`, an edited loose `.wgsl` restarts the runtime and is checked
  again; the stream and the window draw it alike.

```wgsl
#import rusty::types::{Surface, Caster}
#import rusty::material::{material, product_map_a, product_sampler_a}
#import rusty::view::frame
#import rusty::shade::standard_shade

// Noise below a rising threshold is cut away, in the image and the shadow.
fn dissolved(uv: vec2<f32>) -> bool {
    let noise = textureSampleLevel(product_map_a, product_sampler_a, uv, 0.0).r;
    return noise < fract(frame.time.x * material.parameters[0].x);
}

fn shade(surface: Surface) -> vec4<f32> {
#ifdef DISSOLVE
    if dissolved(surface.uv) {
        discard;
    }
#endif
    return standard_shade(surface);
}

fn cast_shadow(caster: Caster) {
#ifdef DISSOLVE
    if dissolved(caster.uv) {
        discard;
    }
#endif
}
```

## Water

A blended material with `MaterialRequest.Water` set (`MaterialWater`; an
authored voxel material takes the same on
`AuthoredMaterialAppearanceRequest.Water`) draws as a water surface. The
blend pass copies the opaque pass's depth before the surface draws, so each
pixel knows what lies behind it along its view ray:

- **Depth tint.** The view through the water turns from `ShallowColor` to
  `DeepColor` (linear RGB, multiplied by the material's colour and texture)
  by `e` every `DepthScale` metres of water along the ray, and turns opaque
  with it, so a bed shows through the shallows and a lake reads deep.
- **Foam.** Where the scene lies within `ShorelineWidth` metres below the
  surface (a bank, a post, a swimmer) the surface foams white where
  `FoamTexture` (any texture, read as a mask and scrolled by `FoamScroll`
  repeats per second) exceeds `FoamThreshold` (0 to 1); without a texture,
  bands roll in toward the shore. A steep side, as of a fall, and a surface
  seen from below do not foam. From afar, where the strip is narrower than a
  pixel, it is a faint line.
- **Ripples.** The material's normal map, scrolled by `NormalScrollA`, and
  `RippleTexture` as a second normal map (opened with
  `TextureColorSpace.Linear`) scrolled by `NormalScrollB`, both read over the
  ground every `WaveScale` metres, or along the face of a steep side with the
  second axis up, as a fall's, ripple the surface; without either it
  ripples procedurally, and those ripples fade where a pixel holds several of
  them, into a rougher surface. The material's `NormalScale` scales the ripples
  either way, with or without a normal map: 0 draws a flat surface, 0.5
  half the tilt.
  The two water textures take a product shader's two texture slots. The sun's specular and, with [the sky's light](skies.md#the-skys-light),
  the sky's reflection follow the ripples.
- **Fresnel.** The alpha rises toward the reflectance at grazing angles, so
  a lake seen along its length mirrors the sky while the shallows under the
  eye stay clear. Water is a dielectric (metalness 0) that still reflects
  the ambient and hemisphere light along the reflection, weighted by the
  same Fresnel term metals use, so it mirrors its surroundings without the
  sky's light; with the sky's light on, the prefiltered sky takes over as
  for every surface.

Seen from inside the water of a voxel place or a
[water field](water-fields.md#drawn-surface), its material gives the water's
haze and tint and the surface from beneath as well
([a place's water](place-water.md#seeing-it)).

With `AbsorptionDistance` or `Refraction` above 0, the water reads a copy of
the opaque scene's colour, taken with the depth copy, and draws what shows
through it itself:

- **Absorption.** Every `AbsorptionDistance` metres of water along the view
  ray keeps `AbsorptionColor` (linear RGB, 0 to 1) of the light from the
  scene behind, channel by channel, so a bed fades toward blue-green with
  depth while the shallows keep their colour. 0 (the default) absorbs
  nothing. It acts on what shows through; the depth tint above still
  colours the water's own surface and its opacity.
- **Refraction.** The scene behind shifts along the ripples' tilt by
  `Refraction` (0 to 1) metres per metre of water there (up to 2 m deep),
  at most a twentieth of the view, so a bed wavers under the ripples. A
  flat surface does not shift it. Where the shift would land on something
  in front of the water, or on the background, the water shows the scene
  straight behind it.
- **Limits.** The copy holds the opaque scene only: blended parts and
  particles behind such water do not show through it. Where nothing opaque
  lies behind (the background), the water blends as water without these.

On a [heightfield water channel](heightfield-terrain.md#water-channel) the
depth tint, foam and absorption read the channel's own bed depth instead of
the depth copy, and the surface is cut where the bed meets the ground.

The water needs no vertex motion; a product that wants waves gives the
material a [displace stage](#product-shaders) or a wind bend. A water view
costs one depth copy per view that draws water, and the blended parts and
particles draw in a second pass after it; views without water draw no copy.
The copy is timed as the `water-copy` pass. Blended materials cast no shadow unless
`TranslucentShadow` is set, so a lake does not shadow its own bed.

The water pass with the colour copy binds 14 sampled textures per shader
stage, within the 16 WebGPU guarantees, so every device reads the scene for
absorption and refraction. [Reflections](#screen-reflections) need more.

```csharp
Material lake = engine.Graphics.CreateMaterial(new MaterialRequest(new Color(1, 1, 1, 0.35f), default, 0.08f, white, Vector3.Zero, 0, true, MaterialAlphaMode.Blend, 0) with
{
    NormalMap = ripples, NormalScale = 0.6f,
    Water = new MaterialWater(new Color(0.18f, 0.55f, 0.5f, 1), new Color(0.01f, 0.08f, 0.2f, 1), DepthScale: 1.8f, ShorelineWidth: 0.35f, FoamThreshold: 0.55f,
        FoamScroll: new Vector2(0.03f, 0.02f), NormalScrollA: new Vector2(0.04f, 0.03f), NormalScrollB: new Vector2(-0.02f, 0.035f), WaveScale: 3f,
        FoamTexture: foam, RippleTexture: ripples) with
        {
            AbsorptionColor = new Color(0.25f, 0.7f, 0.65f, 1), AbsorptionDistance = 2f, Refraction = 0.3f,
        },
});
```

## Screen reflections

With the renderer's `ScreenReflections` setting `Low` (the default) or `High`
(`RustyEngineProductScreenReflections`, `RendererSettings`, the player's
[video options](renderer-settings.md#video-options)), water and glossy opaque materials reflect
what the view shows: each pixel follows its reflected ray across a copy of
the view's opaque scene, and where the ray passes behind it, the colour
there takes the place of the standard reflection, by the same Fresnel
weight. It suits many small pools and glossy formations at different heights
as well as one lake: there is no view per plane. `Off` reflects the sky's
light and the probes alone. What the view does not show, a ray finds with
[ray-traced reflections](lighting.md#ray-traced-reflections) on.

Every [water](#water) material reflects this way, through the same copy as
absorption. Any other lit material asks for it with
`MaterialRequest.ScreenReflection`, the roughness up to which it reflects:

```csharp
// Ice glaze on cave formations: mirrors the passage around it.
Material glaze = engine.Graphics.CreateMaterial(new MaterialRequest(iceColor, default, 0.05f, white, Vector3.Zero, 0, false) with
{
    ScreenReflection = 0.3f,
});
// Wet rock: an ORM map's roughness keeps the reflection to the wet film.
Material wetRock = engine.Graphics.CreateMaterial(new MaterialRequest(rockColor, rockTexture, 1f, white, Vector3.Zero, 0, false) with
{
    OrmMap = wetness, ScreenReflection = 0.25f,
});
// A window pane: a tenth of its own colour, and all of its reflection.
Material pane = engine.Graphics.CreateMaterial(new MaterialRequest(new Color(0.1f, 0.12f, 0.12f, 0.1f), default, 0.05f, white, Vector3.Zero, 0, false) with
{
    AlphaMode = MaterialAlphaMode.Blend, ScreenReflection = 0.3f,
});
```

- The reflection is whole below half the limit and fades out toward it, so
  a roughness map limits it to the texels glossy enough, and rougher texels
  skip the march. 0 (the default) reflects as before. An unlit material
  ignores it.
- A blended material with it is glass: its alpha thins its own colour and
  not its highlights or what it reflects, which hide what is behind them by
  their Fresnel weight. An instance that fades through its colour's alpha
  takes its reflection with it. This applies to meshes and voxel volumes alike
  (including [ray-traced reflections](lighting.md#ray-traced-reflections) and the
  offline reference).
- It reflects with the normal and roughness the surface shades with: a
  [product shader](#product-shaders) whose `shade` ends in
  `standard_shade` (or calls `standard_radiance`) reflects with whatever it
  set, such as a glaze's smoothed normal or a wet film's roughness
  (through `standard_shade`, [widened](#glossy-highlights-specular-antialiasing)). A
  `shade` that never calls them draws no reflection.
- A view with reflecting materials copies its opaque pass's depth and colour
  before they draw, and draws them in a second opaque pass after the copy,
  so a reflecting surface never finds itself. The copy is the water's
  (timed as `water-copy`; a view with both water and reflecting materials
  copies twice, and `water-copy` reports them together). With GPU culling, a
  reflecting material anywhere in the layer makes the copy, seen or not.
- `Low` marches 16 steps out to 24 m, `High` 40 steps out to 48 m, spread
  evenly over the ray's length on screen and offset per pixel, then refined
  by halving where the ray first passes behind the scene.
- Where the ray leaves the view, passes behind something thicker than its
  step, or reaches its end, the probes and the sky's light reflect as
  without the setting, faded in over about a twelfth of the view at its edges
  and the last quarter of the reach, so the reflection has no seam.

What it misses:

- The march finds only what the view shows: anything off-screen, behind the
  camera (a ray turning toward the camera is cut at its plane), the far
  side of a pillar, or a lamp above the top of the view does not. The sky
  is not in the copy: the sky's light and probes reflect it as before.
- Blended parts, particles and sprites do not reflect, nor do reflecting
  materials one another: they draw after the copy, so a reflecting surface
  marches past another one to what lies behind it. Water reflects them, as
  its copy is taken after them.
- A selected scatter copy (a scatter run's crossfading levels) draws
  without it.
- The reflection is sharp whatever the roughness below the limit, which
  weights it as it weights the standard reflection: no blur.
- Under [ray-traced global illumination](lighting.md#indirect-light-ray-traced-global-illumination)
  the rays bring the reflection: opaque materials draw without the march,
  and no copy is taken for them.

A software adapter draws without it (`SoftwareAdapter` in the readout), and
so does a device that binds fewer than 19 sampled textures per shader stage
(`TooFewTextureBindings`): a reflecting material's pass binds the copy
beside the view's occlusion, the decals and the sun-tint atlas. Water still
absorbs and refracts through the copy there. Views
without water or reflecting materials pay nothing; the cost is part of the
`world` pass:

the `world` pass's median at 1920×1080 with 4× multisampling on an RX 9070
XT rises by

| View | `Low` | `High` |
| --- | --- | --- |
| Five glazed pillars in a lit cave | 0.16 ms | 0.20 ms |
| The same with a reflecting floor filling the lower half | 0.28 ms | 0.42 ms |
| Still water filling the lower view before a wall | 0.18 ms | 0.30 ms |
| No water or reflecting materials | none | none |

of which the copy of the scene's colour is about 0.07 ms.

## Glass: refraction and tinted sun shadows

A blended material that is not water can refract what lies behind it and cast
coloured directional sun shadows, on both meshes and
[voxel volumes](voxel-bodies.md#windows-and-grates):

```csharp
Material stainedGlass = engine.Graphics.CreateMaterial(
    new MaterialRequest(new Color(0.92f, 0.12f, 0.12f, 0.25f), windowTexture, 0.08f, white, Vector3.Zero, 0, false) with
    {
        AlphaMode = MaterialAlphaMode.Blend,
        NormalMap = leadedNormals,
        ScreenReflection = 0.3f,
        Refraction = 0.45f,
        ShadowTransmission = new Vector3(0.92f, 0.08f, 0.08f),
    });
```

- **Thin refraction (`MaterialRequest.Refraction` / `AuthoredMaterialAppearanceRequest.Refraction`, `0` to `1`, default `0`).**
  A blended pane reads the same opaque-scene colour and depth copy as water
  (`water-copy`) and shifts its behind-the-glass sample along the view-space
  shading normal (flat glass head-on shifts almost nothing; wavy or curved
  normals bend what lies behind, capped at 4% of the viewport). Where the
  shifted sample would land on something in front of the glass or on the
  background, the shader falls back to the unshifted sample straight behind,
  so foreground posts never bleed into the pane. It coexists with
  `ScreenReflection` (both share the copy) and costs nothing in views without
  refracting glass or water. Like water, the copy holds only the opaque scene
  behind the glass.
- **Tinted sun shadows (`MaterialRequest.ShadowTransmission`, linear RGB
  `0` to `1` per channel, default `Vector3.Zero`).** Sunlight passing through a
  stained-glass face transmits `mix(1, ShadowTransmission * tex.rgb, tex.a)`
  (where `tex` is the base texture, or white when untextured; `Color` is not
  multiplied in so the pane's own body opacity and shadow tint tune
  independently). Stacked panes multiply their transmittances; a single-sided
  closed shape or voxel slab tints once, while `DoubleSided` counts both faces
  (suited to zero-thickness quads). Any nonzero channel takes the place of
  `TranslucentShadow`'s dark shadow; leaving `ShadowTransmission` at zero keeps
  `TranslucentShadow` casting an opaque dark shadow as before. It applies to
  directional sun light across all five sun-lighting paths: shadow-map cascades
  (including steady sun shadows), ray-traced sun shadows, ray-traced direct
  light, ray-traced global illumination / offline reference, and baked indirect
  light probes. Point and spot lamps do not cast tinted shadows.
- **Limits and cost.** Scenes with no refracting or tinted-shadow glass pay
  nothing: no copy pass runs, no sun-tint cascade atlas is allocated, and
  ray/probe tint passes are skipped. On cascades, tinted shadows require at
  least 17 sampled textures per shader stage and degrade cleanly to ordinary
  untinted cascades on 16-texture devices. At 1920×1080 on an RX 9070 XT
  (four stained-glass bays), thin refraction adds ~0.055 ms for `water-copy`
  and ~0.10 ms to `world`; tinted shadows add ~0.014 ms to `world` and
  ~0.041 ms to dirty-cascade `shadows` (or ~0.067 ms to `ray-mask` under
  ray-traced sun shadows, ~0.19 ms to `ray-direct` under ray-traced direct
  light; on an RTX 3080 that last is about 1.9 ms in a street). Rays pay from
  when something with such a material is in the scene.

## Projected decals

Marks that follow the ground and meshes (footprints and tracks, a scorch,
blood, an ash ring, a wet patch, a worn path) are decals: each is a box the
world pass projects an atlas region through, down the box's own -y, onto the
opaque surfaces inside it.

```csharp
engine.CameraView.SetDecalAtlas(new(marks, Normals: default, Emission: default)); // opened NearestMipmapped
engine.CameraView.SetDecal(new(Id: 7, Center: foot, Rotation: facing, Size: new(.3f, .6f, .3f),
    Region: new(0, 0, .5f, .5f), Color: new Color(1, 1, 1, .9f), Roughness: 0, NormalStrength: 0,
    Emission: Vector3.Zero, AngleFalloff: true, OnVegetation: false, OnAnimatedMeshes: false, LifeSeconds: 60, FadeSeconds: 10,
    Atlas: default)); // the camera's atlas
engine.CameraView.SetDecal(scorch with { Id = 8, Atlas = new(scorchImage, Normals: default, Emission: default) }); // its own
engine.CameraView.RemoveDecal(new(7));
DecalReadout decals = engine.CameraView.ReadDecals();
```

- `SetDecal` places or replaces decal `Id`. Every opaque, lit surface inside
  the box takes it: voxel and heightfield terrain, static meshes, a slope, a
  step's edge or a curved stone, so a mark never floats or clips as a flat
  quad would. `Rotation` zero is unturned; `Size` is metres along the box's
  own axes; `Region` is the atlas region its x and z span (zero: the whole
  atlas), v growing toward the box's +z.
- `Atlas` names the decal's own atlas (colour, normals, emission, as
  `SetDecalAtlas` takes them); `default` draws the camera's. Decals in one
  view may each name a different image: a product whose decal images are
  separate content images (one per module, say) names each on its decals
  and packs nothing itself. See [decal images](#decal-images) for what that
  costs.
- The atlas texel times `Color` blends over the surface's colour by the
  texel's alpha times `Color`'s alpha, before the surface is lit, so a decal
  takes the scene's light and shadow. Without an atlas a decal is its colour.
  `Roughness` above 0 lays that roughness where it covers (a wet patch);
  `NormalStrength` bends the surface by the normal atlas (`SetDecalAtlas`'s
  `Normals`: red along the box's +x, green up the region).
- `Emission` (linear RGB, may exceed 1) is light the decal gives off where
  it covers: times the emission atlas's texel (`SetDecalAtlas`'s
  `Emission`, laid out like the colour atlas), or the colour atlas's texel
  without one, by the same cover as its colour. It is added after the
  surface is lit, as a material's `EmissionColor` is, so shadows and night
  leave it glowing and above bloom's threshold it blooms; the colour blend
  is unchanged. It lights nothing else: a fire's light on its surroundings
  stays the product's point lights. Placing the decal again by `Id` with a
  new `Emission` (no remove) lets coals cool; `ReadDecals` counts the
  decals that emit.
- `AngleFalloff` fades the decal on faces turning away from the box's +y,
  whole up to about 60 degrees and gone from about 80, so a step's riser or
  a wall does not show the projection smeared along it. Without it every
  face in the box takes the decal.
- Vegetation copies (scatter, their impostors) and animated meshes are
  passed by unless `OnVegetation` or `OnAnimatedMeshes`: a footprint's box
  does not paint the grass or the walker's feet. Water, unlit and blended
  materials, sprites and particles are left as they are.
- Decals lay after the [wetness](weather.md#wet-surfaces) and the
  [snow](weather.md#snow-cover), so tracks show in the snow, and before the shade
  stage, so a product `shade(Surface)` receives the marked surface.
- `LifeSeconds` above 0 shows the decal that long in Engine presentation
  time from the call that places it, then fades it out over `FadeSeconds`
  in the shader, with no further calls, and the Engine removes it. 0 keeps it
  until it is removed or replaced; a product may also fade one by replacing
  it with a lower opacity.
- Each image is sampled with its own texture's filter, with mip levels
  chosen from the projection's screen gradients: open it `NearestMipmapped`
  for crisp texels up close (CraftSurvive's crunch rule), `Linear` for
  smooth ones. An image bound as itself also keeps its wrap, so a
  `Repeat` atlas repeats across a `Region` wider than it; its normal and
  emission images, laid out as it is, wrap as it does.
  `SetDecalAtlas(default)` removes the camera's atlas. An image released
  while a decal samples it is warned of (`CSHARP_RENDER_RESOURCE_IN_USE`),
  and the decal goes on without it; a decal whose own colour image goes
  draws its colour, never the camera's atlas.
- A scene holds at most 4,096 decals (`ReadDecals` gives the count and the
  budget); one more is refused as `CSHARP_DECAL_BUDGET`. They are retained
  scene state like the fog volumes, in a world-space grid of 2 m cells the
  renderer rebuilds when they change; a still set costs no upload. A
  fragment tests only the decals whose box reaches its cell. `engine.renderer`
  reports `gpu.decals`: the count, grid entries, the busiest cell's count,
  the buffer's bytes, the last upload and its CPU time, and how many emit
  and whether an emission atlas gives their light. Their shading is part of
  the `world` pass and grows with the decals per cell; a world view with
  none placed pays one read, and a decal that emits nothing skips the
  emission. A decal placed again rebuilds the grid like any change, so a
  product cooling its coals every update pays that rebuild each update.
- The world pass with them binds 16 sampled textures per shader stage,
  all that WebGPU guarantees, so every device lays them.

### Decal images

The world pass binds one texture array per channel (colour, normals,
emission), whatever the number of images:

- Where every decal samples one image for a channel (the camera's atlas
  alone, as before, or one image of their own), that image is bound as
  itself with its own sampler, filter and wrap: nothing is copied and it
  draws and costs what one atlas did.
- Where decals sample several, the renderer copies each with its mip chain
  into decal pages: a square power-of-two slot per image (the power of two
  holding its larger side), packed largest first into layers the size of
  the largest slot. A copy is exact, not resampled, and is made once: the
  pages are packed again only when a decal names an image they lack or an
  image is defined again. A repack keeps the images already packed while
  they fit in pages no larger than the ones it replaces, and drops images
  no decal names any more once keeping them would need larger pages.
  Removing decals never repacks, so transient decals cycling over a few
  images stop repacking once those images share the pages.
- Each decal's row carries its region, layer and filter per channel, and
  a table after the rows each packed image's place in its pages. A packed
  image's samples stay inside the image at every mip level the filter
  reads, as its own sampler's clamp keeps them alone, so the images beside
  it in a page never bleed in, at a distance, at a grazing angle or at a
  crop of its edge: the footprint is held to the largest power of two
  within the image, and each axis keeps half a texel of the level read,
  and the anisotropic taps' spread along it, inside the image. A crisp
  (`NearestMipmapped`) image is minified without anisotropy there, as its
  own sampler does. That costs a few instructions per decal over a
  fragment, which an image bound as itself skips, and it means a packed
  image clamps at its own edge: the part of a `Region` past the image
  draws the image's edge in pages, never the image beside it.
- Pages are colour and emission sRGB, normals linear. An image declared in
  the other colour space is copied as stored, so it looks wrong (a warning
  says so): open normal images `Linear`. An image the pages cannot copy
  (not 8 bits a channel), larger than the device's texture side or past its
  layers is left out with a warning, and so are all of a channel's images
  when its pages cannot be allocated; their decals draw without them.
- Packed images take GPU memory again in the pages: the layers times the
  page side squared, 4 bytes a texel and a third more for mips, per channel
  used. At most 256 layers a channel; the page side doubles past that, up
  to the device's texture side. An image whose sides are not powers of two
  has the last texels of each mip level copied again to cover it, and may
  shift by up to a texel at distance, where its levels round down.
- `gpu.decals` reports the images, the pages' layers, side and bytes, how
  many times they were packed and the images left out. Software adapters
  and the browser's WebGPU take the same path: texture arrays and texture
  copies are core WebGPU.
