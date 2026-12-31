//! The standard shader family (`src/shaders`): WGSL modules composed with
//! naga_oil, the features a material compiles into its variant, and product
//! shaders that take over its last stage.
//!
//! `depth`, `types`, `srgb`, `random`, `view`, `motion`, `material`, `surface`, `lighting`, `decals`, `tonemap`, `finish`,
//! `shade`, `volume` and `volume_material` are importable modules (`#import rusty::lighting::standard_radiance`);
//! `world`, `volume_world`, `sky`, `shadow`, `volume_shadow`, `effects`, `compose`,
//! `ambient_occlusion`, `finish_pass`, `post`, `sky_light`, `light_clusters`,
//! `cull`, `distance_field`, `volumetric_fog`, `fog_region` and `upscale` are the entry shaders built
//! from them.
//! A material's features are shader defs, so a variant only carries the
//! samples and branches its material uses.
//!
//! A product shader is one WGSL module imported as `rusty::product`. It
//! defines `fn shade(surface: Surface) -> vec4<f32>`, which the world pass
//! calls in place of `rusty::shade::standard_shade` with the surface the
//! standard stages computed; may define `fn cast_shadow(caster: Caster)`,
//! which the shadow pass calls (and which may discard); and may define
//! `fn displace(vertex: Vertex) -> vec3<f32>`, which the world and shadow
//! passes' vertex stages call for the vertex's world position, and
//! `fn displace_normal(vertex: Vertex) -> vec3<f32>`, which the world pass's
//! vertex stage calls for its world normal. It may
//! import any module above, and read the standard feature defs
//! (`#ifdef NORMAL_MAP`) and its own keywords, chosen when it is opened.
//! Its shade stage reads the mesh's product data as `Surface.product_data`
//! (PRODUCT_DATA; zero for a mesh without).

use std::collections::HashMap;
use std::ops::BitOr;

use naga_oil::compose::{
    comment_strip_iter::CommentReplaceExt, preprocess::Preprocessor, tokenizer::Tokenizer,
    ComposableModuleDescriptor, Composer, NagaModuleDescriptor, ShaderDefValue, ShaderLanguage,
    ShaderType,
};

const DEPTH: &str = include_str!("shaders/depth.wgsl");

/// `source`, a WGSL module of its own that naga_oil does not compose, with
/// `rusty::depth`'s names in it.
pub fn with_depth(source: &str) -> String {
    let depth = DEPTH
        .strip_prefix("#define_import_path rusty::depth\n")
        .expect("depth.wgsl names its path first");
    format!("{depth}\n{source}")
}

/// The standard shader features a material compiles in, derived from what it
/// contains, and the product shader (if any) that shades it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Features {
    bits: u64,
    /// `Shaders::product` id; 0 for the standard shade stage.
    product: u32,
}

impl Features {
    pub const UNLIT: Self = Self::bit(1);
    pub const MASK: Self = Self::bit(2);
    pub const VOXEL_SURFACE: Self = Self::bit(4);
    pub const NORMAL_MAP: Self = Self::bit(8);
    pub const EMISSIVE_MAP: Self = Self::bit(16);
    pub const OCCLUSION_MAP: Self = Self::bit(32);
    /// The mesh's second stream: tangents and a second uv set (a mesh
    /// feature, not a material one).
    pub const VERTEX_TANGENTS: Self = Self::bit(64);
    pub const TRIPLANAR: Self = Self::bit(128);
    /// The material has terrain layers: up to 32 base textures and normal
    /// maps, its own the first, in its layer arrays (`rusty::material`).
    /// Without LAYER_WEIGHTS it draws as its own maps alone.
    pub const TERRAIN_LAYERS: Self = Self::bit(256);
    /// The mesh has terrain layer weights (a mesh feature, not a material
    /// one): sixteen per vertex, for the layers of its part's palette, of
    /// which each pixel draws the four heaviest. Only with TERRAIN_LAYERS,
    /// and never with WATER, SCATTER or STOCHASTIC_TILING (render-wgpu
    /// `apply.rs` drops it there).
    pub const LAYER_WEIGHTS: Self = Self::bit(512);
    /// Sample the base texture and normal map as blended, randomly offset
    /// and rotated hexagonal tiles (`rusty::surface::hex_tiles`).
    pub const STOCHASTIC_TILING: Self = Self::bit(1024);
    /// The occlusion map is packed occlusion, roughness, metalness (R, G,
    /// B): its green and blue multiply the material's roughness and
    /// metalness. Replaces OCCLUSION_MAP for that material.
    pub const ORM_MAP: Self = Self::bit(2048);
    /// Shade each triangle flat: the normal comes from the world position's
    /// screen derivatives, the mesh's normals and any normal map ignored.
    pub const FLAT_SHADING: Self = Self::bit(4096);
    /// Sway in the scene's wind (`rusty::wind`): the part bends with height
    /// above its origin and its vertices flutter by their colour's alpha,
    /// in the world and shadow passes alike.
    pub const WIND: Self = Self::bit(8192);
    /// A water surface (`world.wgsl` `water_surface`): tinted by the depth
    /// of the scene behind it (the blend pass's copy of the opaque depth,
    /// group 3), foam along the shore, scrolling normal maps or procedural
    /// ripples, and a Fresnel alpha. Only blended materials have it.
    pub const WATER: Self = Self::bit(16384);
    /// The mesh's vertex colour alpha is ambient occlusion from the voxels
    /// around each vertex (a mesh feature, not a material one), scaling the
    /// ambient, hemisphere and sky light.
    pub const VERTEX_OCCLUSION: Self = Self::bit(32768);
    /// The mesh morphs toward a target with distance from a focus (a mesh
    /// feature, not a material one; a heightfield tile's geomorph): its
    /// second stream holds each vertex's height change and target normal,
    /// and the part's `fade` row is the morph's range and focus
    /// (`rusty::view::morph_share`). It has no tangents or occlusion.
    pub const MORPH: Self = Self::bit(65536);
    /// The part draws a scatter run's copies (a mesh-instance feature, not a
    /// material one): each instance is a row of `rusty::view::copies`, placed
    /// under the part's model and tinting the vertex colour, not an id in
    /// `instances`.
    pub const SCATTER: Self = Self::bit(131072);
    /// A SCATTER part drawing the copies the per-copy selection chose
    /// (render-wgpu `scatter_select.rs`): each instance is an entry of two
    /// words in `instances` naming its copy, part, scale-up and share of the
    /// samples (`rusty::view::selected_copy`).
    pub const SCATTER_SELECTED: Self = Self::bit(262144);
    /// A selected copy drawn as an impostor card (render-wgpu
    /// `impostor.rs`): the quad faces the camera, shows the baked view
    /// nearest its direction from the material's atlas (its parameters: the
    /// mesh's bounding sphere and the views a side), and lights by the
    /// baked normals in the normal map's slot.
    pub const IMPOSTOR: Self = Self::bit(524288);
    /// A WATER surface that reads the opaque scene's colour behind it
    /// (render-wgpu `water.rs`): it absorbs and refracts what shows through
    /// it, and draws it over what lies behind in place of blending. Only
    /// with WATER (`SCENE_COLOR`).
    pub const WATER_SCENE: Self = Self::bit(1048576);
    /// The mesh is an animated instance's CPU-skinned vertices (a mesh
    /// feature, not a material one). With MOTION its vertices also read
    /// where they stood in the previous frame's pose from a further vertex
    /// stream (render-wgpu `animated.rs`); without, it changes nothing.
    pub const SKINNED: Self = Self::bit(2097152);
    /// The pass writes motion vectors to location 1 (`rusty::motion`): a
    /// target's feature, not a material's, set on every pipeline drawing
    /// into a world target that has a motion target (render-wgpu
    /// `motion.rs`). Entries other than the world take it too.
    pub const MOTION: Self = Self::bit(4194304);
    /// The opaque world pass also writes the guides a denoiser and the
    /// ray-traced lighting read (render-wgpu `motion.rs`): diffuse albedo,
    /// specular albedo, and the normal with the roughness, to locations 2
    /// to 4 after the motion. A target's feature, as MOTION, with it.
    pub const GUIDES: Self = Self::bit(8388608);
    /// The sun's shadows are traced as rays against the ray scene
    /// (`rusty::ray`, group 4) in place of its cascades: a target's feature,
    /// set on every world pipeline while the renderer traces them
    /// (render-wgpu `ray_shadows.rs`). The pipeline reads the mask pass's
    /// result.
    pub const RAY_SHADOWS: Self = Self::bit(16777216);
    /// The pass traces rays itself: every compute pass that does, and with
    /// RAY_SHADOWS the blended pipelines, which the mask does not hold. The
    /// opaque ones ran three to five times slower with a ray in them.
    pub const RAY_TRACE: Self = Self::bit(33554432);
    /// A pass that traces rays and is made one way: those it sends toward
    /// the sun always ask for glass (TINTED_RAYS).
    pub const GLASS_RAYS: Self = Self::bit(33554432 | 1 << 56);
    /// What blends into a target with RAY_SHADOWS: each fragment sends a ray
    /// of its own toward the sun.
    pub const OWN_SUN: Self = Self::bit(16777216 | 33554432 | 1 << 56);
    /// The opaque world draws direct light alone: rays bring the indirect
    /// light after it (render-wgpu `ray_gi.rs`). A target's feature, as
    /// RAY_SHADOWS, on the opaque pipelines; blended parts keep the probes
    /// and the sky's light.
    pub const RAY_GI: Self = Self::bit(67108864);
    /// A scattered copy of a billboard mesh: its quad stands upright at the
    /// copy's origin and turns about the vertical to face the camera, its
    /// normals in the quad's frame (`rusty::view::billboard`).
    pub const BILLBOARD: Self = Self::bit(134217728);
    /// The mesh's product data, a vec4 per vertex the Engine never reads (a
    /// mesh feature, not a material one), which a product shader's shade
    /// stage reads as `Surface.product_data`: its second stream. Set only
    /// with a product shader; an inline mesh has neither tangents, a morph
    /// nor a skin, so it shares their stream's slot and location.
    pub const PRODUCT_DATA: Self = Self::bit(268435456);
    /// The mesh's uvs are its texture space's x and z (a mesh feature, not a
    /// material one; a heightfield tile's): the vertex stage draws them from
    /// the part's texture-space position, whose origin render-wgpu keeps
    /// small far from the world origin (`texture_period`), not from the uv
    /// stream's absolute values.
    pub const PLANE_UVS: Self = Self::bit(536870912);
    /// A material reflects what the view shows (`rusty::scene_reflection`):
    /// its pass draws after a copy of the opaque scene (render-wgpu
    /// `water.rs`), bound after the view's occlusion in group 2, and
    /// `standard_radiance` marches its reflected ray across that copy
    /// (SCENE_COLOR). render-wgpu compiles it only while the view's
    /// reflections are on.
    pub const SCREEN_REFLECTION: Self = Self::bit(1073741824);
    /// A heightfield's water channel (a mesh feature, not a material one;
    /// render-model `MeshPayloadDescriptor::water_bed`): a further stream
    /// gives each vertex its bed depth under the water and that depth's
    /// change over the morph. The fragment is cut where the depth reaches 0,
    /// the WATER look reads its depth and shoreline from it in place of the
    /// scene's depth. Only with WATER, on plane uvs; it may morph and carry
    /// product data together.
    pub const WATER_BED: Self = Self::bit(2147483648);
    /// The part is a voxel volume: the box around its cells, whose fragments
    /// walk the grid (`rusty::volume`). Its world and caster passes are their
    /// own (`volume_world.wgsl`, `volume_shadow.wgsl`), and its materials are
    /// rows it reads for each fragment, so it has no other material or mesh
    /// feature but MASK, where a ray may go on through some of its cells, and
    /// with that BLENDED_CELLS. With a product shader it is the faces of one
    /// material alone, and has that one's features (`volume_product.wgsl`).
    pub const VOLUME: Self = Self::bit(1 << 32);
    /// A leaf or needle surface: light falling on its far side comes through
    /// (`rusty::lighting` `transmitted`), and a masked one keeps the share
    /// of the pixel its texels cover as they shrink below it
    /// (`rusty::view::foliage_coverage`) instead of losing its thin parts to
    /// the cutoff. An impostor's card has it when a material it was baked
    /// from does.
    pub const FOLIAGE: Self = Self::bit(1 << 33);
    /// An impostor's card writes the depth of the mesh it shows, for one
    /// close enough that where it meets the ground can be seen; the early
    /// depth test is lost to it.
    pub const IMPOSTOR_DEPTH: Self = Self::bit(1 << 34);
    /// The part is a heightfield tile drawn from its page (`rusty::terrain`,
    /// render-wgpu `terrain_pages.rs`): it binds no vertex stream, and the
    /// vertex stages read each vertex's attributes, layer weights, product
    /// data and bed depth from there. Always with MORPH and PLANE_UVS.
    pub const TERRAIN_PAGE: Self = Self::bit(1 << 35);
    /// The fragment's surface and nothing else, unlit, into the offline
    /// reference's float targets, a blended one's by the chance of its alpha
    /// (`world.wgsl` `ReferenceOut`, render-wgpu `ray_reference.rs`): a
    /// target's feature, as RAY_SHADOWS.
    pub const REFERENCE: Self = Self::bit(1 << 36);
    /// The device tests a fragment that writes its depth before it runs,
    /// against the depth it promises not to come in front of
    /// (`rusty::volume` `volume_corner`): render-wgpu compiles a volume so
    /// where the device can.
    pub const EARLY_DEPTH: Self = Self::bit(1 << 37);
    /// A blended draw into the layer of what lies under the sea
    /// (`rusty::submerged`, render-wgpu `ocean/submerged.rs`), beside whose
    /// colour it writes where it stands: a target's feature, as MOTION,
    /// which never joins it.
    pub const SUBMERGED: Self = Self::bit(1 << 38);
    /// The part is the blended faces of a voxel volume, each fragment all
    /// that its ray meets in front of the opaque scene, whose depth it reads
    /// as WATER does. Only with VOLUME and MASK, in a blended pass.
    pub const BLENDED_CELLS: Self = Self::bit(1 << 39);
    /// A pixel of the view has one sample, whose face it kept: nothing that
    /// several need is in the shader. With VOLUME, and for `Entry::Labels`,
    /// whose scene's depth it is.
    pub const ONE_SAMPLE: Self = Self::bit(1 << 40);
    /// The faces of a voxel volume that reflect the scene draw apart, after a
    /// copy of it (SCREEN_REFLECTION): this draw is of the others, or keeps
    /// which are which. Only with VOLUME.
    pub const REFLECTS_APART: Self = Self::bit(1 << 41);
    /// The lights that cast shadows reach the opaque world by rays, traced
    /// before its pass from its depth (`ray_direct.wgsl`): it shades those
    /// found (`rusty::ray::ray_direct_lights`) in place of its light loops'
    /// own, and reads no shadow map for them. A target's feature, as
    /// RAY_SHADOWS, on the opaque pipelines, which it stands in for there.
    pub const RAY_DIRECT: Self = Self::bit(1 << 42);
    /// A voxel volume has cells of materials with product shaders, whose
    /// faces draws of their own shade (`volume_product.wgsl`): this one
    /// leaves them out. Only with VOLUME, and no such draw's own.
    pub const PRODUCT_CELLS: Self = Self::bit(1 << 43);
    /// What reflects the scene (WATER and SCREEN_REFLECTION) sends a ray
    /// against the ray scene where its march of the view found nothing or is
    /// unsure (`rusty::lighting::scene_along`): a target's feature, as
    /// RAY_SHADOWS, on the pipelines of those.
    pub const RAY_REFLECTION: Self = Self::bit(1 << 44);
    /// The material, or one of its terrain layers, is soft ground
    /// (`rusty::ground_marks`): it takes the marks pressed into it, and a
    /// heightfield page's vertices are lifted by its depth in the world and
    /// a view's depth. Never with UNLIT, WATER or SCATTER.
    pub const SOFT_GROUND: Self = Self::bit(1 << 45);
    /// The part's marked cells, or a mesh's marked triangles, near the eye,
    /// drawn as patches of finer triangles (`rusty::ground_patch`): each
    /// instance is an entry in the terrain pages naming its part and its
    /// place in a cell, or its corners. Only with SOFT_GROUND.
    pub const GROUND_PATCH: Self = Self::bit(1 << 46);
    /// The soft ground blends: it lays no decals, and the view's fog is bound
    /// in their place (`rusty::view` `fog_grid`), as its frame has the marks
    /// in the fog's. Only with SOFT_GROUND, in a blended pass.
    pub const BLENDED_GROUND: Self = Self::bit(1 << 47);
    /// The view has distance fog, which its finish lays: what blends leaves it
    /// what it is fogged by, in targets of its own (`rusty::distance_fog`
    /// `Apart`). A target's feature, as MOTION, on what blends.
    pub const FOG_APART: Self = Self::bit(1 << 48);
    /// The part is a mesh of cubes drawn from its faces (`rusty::cubes`,
    /// render-wgpu `cube_pages.rs`): it binds no vertex stream, and the
    /// vertex stages read each vertex from its face.
    pub const CUBE_FACES: Self = Self::bit(1 << 49);
    /// The marks go down in steps (`rusty::ground_marks` `step_marks`): a
    /// patch is as flat as the ground about it, and a fragment writes the
    /// depth of the step it meets, losing the early depth test. Only with
    /// GROUND_PATCH.
    pub const GROUND_STEPS: Self = Self::bit(1 << 50);
    /// What is lit is held: it draws in a viewmodel pass, and takes the
    /// indirect light of the camera's place (`rusty::lighting`
    /// `standard_radiance`). No other pass asks.
    pub const HELD: Self = Self::bit(1 << 51);
    /// The scene has nothing outdoors: no sun that casts, no clouds, no rain
    /// or snow (render-wgpu `open_air.rs`). What shades those is left out, and
    /// a sun that is there all the same gives no light. A target's feature, as
    /// MOTION, on what is lit.
    pub const INDOORS: Self = Self::bit(1 << 52);
    /// Thin glass refraction on a blended material (`rusty::scene_reflection`
    /// `glass_behind`): reads the opaque scene's depth and colour copy to
    /// bend what lies behind the pane. Only in blended passes, never with
    /// WATER, SUBMERGED or REFERENCE.
    pub const GLASS_REFRACTION: Self = Self::bit(1 << 53);
    /// World pipelines sample `@group(0) @binding(27) var sun_tint_maps` in
    /// `cascade_visibility` and `sun_at_hit` when tinted-shadow glass casters
    /// exist on a device that binds >= 17 sampled textures per stage.
    pub const TINTED_SHADOWS: Self = Self::bit(1 << 54);
    /// Caster shaders (`shadow.wgsl`, `volume_shadow.wgsl`) compile
    /// `fs_shadow_tint` to multiply glass transmittance into the cascade
    /// sun-tint atlas.
    pub const SHADOW_TINT: Self = Self::bit(1 << 55);
    /// A ray toward the sun asks what coloured glass it comes through
    /// (`rusty::ray` `ray_sun_transmittance`), not only whether it is
    /// stopped. Only being in the traced direct light it takes an RTX 3080
    /// twice as long, so a pass that render-wgpu makes with and without it
    /// has it where the scene has such glass (`slow_passes.rs`).
    pub const TINTED_RAYS: Self = Self::bit(1 << 56);
    /// Every material and mesh feature's bit: all but MOTION, GUIDES,
    /// RAY_SHADOWS, RAY_TRACE, RAY_GI, RAY_DIRECT, RAY_REFLECTION, REFERENCE,
    /// EARLY_DEPTH, SUBMERGED, ONE_SAMPLE, REFLECTS_APART, PRODUCT_CELLS,
    /// BLENDED_GROUND, FOG_APART, HELD, INDOORS, TINTED_SHADOWS,
    /// SHADOW_TINT and TINTED_RAYS.
    #[cfg(test)]
    const ALL_BITS: u64 = 4194303;

    const DEFS: [(Self, &'static str); 57] = [
        (Self::UNLIT, "UNLIT"),
        (Self::MASK, "MASK"),
        (Self::VOXEL_SURFACE, "VOXEL_SURFACE"),
        (Self::NORMAL_MAP, "NORMAL_MAP"),
        (Self::EMISSIVE_MAP, "EMISSIVE_MAP"),
        (Self::OCCLUSION_MAP, "OCCLUSION_MAP"),
        (Self::VERTEX_TANGENTS, "VERTEX_TANGENTS"),
        (Self::TRIPLANAR, "TRIPLANAR"),
        (Self::TERRAIN_LAYERS, "TERRAIN_LAYERS"),
        (Self::LAYER_WEIGHTS, "LAYER_WEIGHTS"),
        (Self::STOCHASTIC_TILING, "STOCHASTIC_TILING"),
        (Self::ORM_MAP, "ORM_MAP"),
        (Self::FLAT_SHADING, "FLAT_SHADING"),
        (Self::WIND, "WIND"),
        (Self::WATER, "WATER"),
        (Self::VERTEX_OCCLUSION, "VERTEX_OCCLUSION"),
        (Self::MORPH, "MORPH"),
        (Self::SCATTER, "SCATTER"),
        (Self::SCATTER_SELECTED, "SCATTER_SELECTED"),
        (Self::IMPOSTOR, "IMPOSTOR"),
        (Self::WATER_SCENE, "WATER_SCENE"),
        (Self::SKINNED, "SKINNED"),
        (Self::MOTION, "MOTION"),
        (Self::GUIDES, "GUIDES"),
        (Self::RAY_SHADOWS, "RAY_SHADOWS"),
        (Self::RAY_TRACE, "RAY_TRACE"),
        (Self::RAY_GI, "RAY_GI"),
        (Self::BILLBOARD, "BILLBOARD"),
        (Self::PRODUCT_DATA, "PRODUCT_DATA"),
        (Self::PLANE_UVS, "PLANE_UVS"),
        (Self::SCREEN_REFLECTION, "SCREEN_REFLECTION"),
        (Self::WATER_BED, "WATER_BED"),
        (Self::VOLUME, "VOLUME"),
        (Self::FOLIAGE, "FOLIAGE"),
        (Self::IMPOSTOR_DEPTH, "IMPOSTOR_DEPTH"),
        (Self::TERRAIN_PAGE, "TERRAIN_PAGE"),
        (Self::REFERENCE, "REFERENCE"),
        (Self::EARLY_DEPTH, "EARLY_DEPTH"),
        (Self::SUBMERGED, "SUBMERGED"),
        (Self::BLENDED_CELLS, "BLENDED_CELLS"),
        (Self::ONE_SAMPLE, "ONE_SAMPLE"),
        (Self::REFLECTS_APART, "REFLECTS_APART"),
        (Self::RAY_DIRECT, "RAY_DIRECT"),
        (Self::PRODUCT_CELLS, "PRODUCT_CELLS"),
        (Self::RAY_REFLECTION, "RAY_REFLECTION"),
        (Self::SOFT_GROUND, "SOFT_GROUND"),
        (Self::BLENDED_GROUND, "BLENDED_GROUND"),
        (Self::GROUND_PATCH, "GROUND_PATCH"),
        (Self::GROUND_STEPS, "GROUND_STEPS"),
        (Self::FOG_APART, "FOG_APART"),
        (Self::CUBE_FACES, "CUBE_FACES"),
        (Self::HELD, "HELD"),
        (Self::INDOORS, "INDOORS"),
        (Self::GLASS_REFRACTION, "GLASS_REFRACTION"),
        (Self::TINTED_SHADOWS, "TINTED_SHADOWS"),
        (Self::SHADOW_TINT, "SHADOW_TINT"),
        (Self::TINTED_RAYS, "TINTED_RAYS"),
    ];

    const fn bit(bits: u64) -> Self {
        Self { bits, product: 0 }
    }

    pub fn contains(self, other: Self) -> bool {
        self.bits & other.bits == other.bits
    }

    /// `self` without `other`'s bits.
    pub fn without(self, other: Self) -> Self {
        Self {
            bits: self.bits & !other.bits,
            ..self
        }
    }

    /// `self` with `other` added when `on`.
    pub fn with(self, other: Self, on: bool) -> Self {
        if on {
            self | other
        } else {
            self
        }
    }

    /// `self` shaded by product shader `product` (`Shaders::product`), or by
    /// the standard stage for 0.
    pub fn with_product(self, product: u32) -> Self {
        Self { product, ..self }
    }

    pub fn product(self) -> u32 {
        self.product
    }

    /// What finds the edges of the voxel volumes a view sees
    /// (`Entry::VolumeEdges`) is compiled with, whatever draws their faces:
    /// where rays go through some of them, for all that takes.
    pub fn volume_edges(seen_through: bool) -> Self {
        let any = Self::VOLUME | Self::REFLECTS_APART | Self::PRODUCT_CELLS;
        any.with(
            Self::MASK | Self::STOCHASTIC_TILING | Self::FOLIAGE,
            seen_through,
        )
    }

    /// `self` with the standard shade stage in place of a product's.
    pub fn standard_shade(self) -> Self {
        let cells = self.is_material_cells();
        self.with_product(if cells { PRODUCT_STANDARD } else { 0 })
    }

    /// Whether its product shader may discard, in whichever stage.
    pub fn product_discards(self) -> bool {
        self.product & PRODUCT_DISCARDS != 0
    }

    /// Whether a voxel volume draws the faces that a material of these
    /// features has by its product shader (`volume_product.wgsl`). One that
    /// discards cannot: what a ray meets is known before it shades.
    pub fn shades_cells(self) -> bool {
        self.product != 0 && !self.product_discards() && !self.contains(Self::WATER)
    }

    /// What the shadow caster pass compiles: only the alpha mask, the voxel
    /// uv remap, triplanar planes and hex tiles it samples through, whether
    /// the vertex colours' alpha is occlusion rather than alpha, the
    /// wind that moves the vertices, and a product shader that defines a
    /// caster or a displace stage. Where nothing samples the material
    /// (`caster_fragment`), how it is sampled is left out too: walls of any
    /// material then cast with one pipeline and bind none.
    pub fn caster(self) -> Self {
        let caster = Self {
            bits: self.bits
                & (Self::MASK.bits
                    | Self::VOXEL_SURFACE.bits
                    | Self::TRIPLANAR.bits
                    | Self::STOCHASTIC_TILING.bits
                    | Self::VERTEX_OCCLUSION.bits
                    | Self::WIND.bits
                    | Self::MORPH.bits
                    | Self::SCATTER.bits
                    | Self::SCATTER_SELECTED.bits
                    | Self::IMPOSTOR.bits
                    | Self::BILLBOARD.bits
                    | Self::PLANE_UVS.bits
                    | Self::VOLUME.bits
                    | Self::TERRAIN_PAGE.bits
                    | Self::SOFT_GROUND.bits
                    | Self::GROUND_PATCH.bits
                    | Self::CUBE_FACES.bits
                    | Self::SHADOW_TINT.bits
                    // Its pre-pass passes through the leaves its light does.
                    | if self.contains(Self::VOLUME) {
                        Self::FOLIAGE.bits
                    } else {
                        0
                    }),
            product: if self.product & (PRODUCT_CASTS | PRODUCT_DISPLACES) != 0 {
                self.product
            } else {
                0
            },
        };
        if caster.caster_fragment() {
            return caster;
        }
        caster.without(
            Self::VOXEL_SURFACE | Self::TRIPLANAR | Self::STOCHASTIC_TILING | Self::PLANE_UVS,
        )
    }

    /// What a light's map compiles: `caster`, with the ground under its soft
    /// layer, so no mark lies in the shadow of ground it was pressed out of.
    pub fn map_caster(self) -> Self {
        self.caster()
            .without(Self::SOFT_GROUND | Self::GROUND_PATCH)
    }

    /// Whether a caster of these features (`caster`, `map_caster`) reads its
    /// material. One of a mesh or of cubes' faces that nothing discards or
    /// moves does not: such casters draw together whatever they are made of.
    pub fn caster_reads_material(self) -> bool {
        let plain = Self::CUBE_FACES | Self::VERTEX_OCCLUSION;
        self.caster().without(plain) != Self::default()
    }

    /// Whether what soft ground of these features is drawn from can draw
    /// its marks as patches: a page, or a mesh with no more to a vertex than
    /// a patch's corners say (`ground_patch.wgsl`).
    pub fn patches_marks(self) -> bool {
        const MORE: u64 = Features::MORPH.bits
            | Features::VERTEX_TANGENTS.bits
            | Features::PRODUCT_DATA.bits
            | Features::CUBE_FACES.bits
            | Features::VOLUME.bits;
        self.contains(Self::TERRAIN_PAGE) || self.bits & MORE == 0
    }

    /// Whether the caster pass has a fragment stage: the alpha mask, a
    /// product shader's caster stage, a tinted-shadow glass pass, or a
    /// billboard's rows stepped in the wind, or a volume's walk.
    pub fn caster_fragment(self) -> bool {
        self.contains(Self::MASK)
            || self.contains(Self::VOLUME)
            || self.contains(Self::SHADOW_TINT)
            || self.product & PRODUCT_CASTS != 0
            || self.contains(Self::BILLBOARD | Self::WIND)
    }

    /// Whether the part is the faces of a voxel volume that one material
    /// with a product shader has, drawn as `volume_product.wgsl` does: its
    /// other features are the material's, as a mesh of the faces has them.
    pub fn is_material_cells(self) -> bool {
        self.contains(Self::VOLUME) && self.product != 0
    }

    /// Whether a blended part reads the opaque scene's depth, a copy of it
    /// bound in place of the view's occlusion (render-wgpu `water.rs`).
    pub fn reads_scene_depth(self) -> bool {
        self.contains(Self::WATER)
            || self.contains(Self::BLENDED_CELLS)
            || self.contains(Self::GLASS_REFRACTION)
    }

    /// Whether the vertices move with presentation time, so shadow maps
    /// redraw as it moves: the wind, or a product shader's displace stage.
    pub fn moves_with_time(self) -> bool {
        self.contains(Self::WIND) || self.product & PRODUCT_DISPLACES != 0
    }

    /// Whether a material can compile this set (render-wgpu `apply.rs`
    /// `MaterialParams::features` and the mesh features): the exhaustive
    /// tests compose every set that can occur. An unlit material reads no
    /// map and shades neither flat nor layered; a material has an occlusion
    /// map or an ORM map; flat shading drops the normal map; terrain layers
    /// need a voxel surface; water is blended (never masked) and reads its
    /// normal maps itself, and only water reads the scene; a morphing mesh (a heightfield tile) has neither
    /// tangents nor vertex occlusion; skinned vertices are a GLB
    /// primitive's, with its material's features.
    #[cfg(test)]
    fn occurs(self) -> bool {
        let unlit_never = Self::NORMAL_MAP
            | Self::EMISSIVE_MAP
            | Self::OCCLUSION_MAP
            | Self::ORM_MAP
            | Self::FLAT_SHADING
            | Self::TERRAIN_LAYERS;
        // `feature` rules `never` out.
        let excluded =
            |feature: Self, never: Self| self.contains(feature) && self.bits & never.bits != 0;
        let layers_without_surface =
            self.contains(Self::TERRAIN_LAYERS) && !self.contains(Self::VOXEL_SURFACE);
        let exclusions = [
            self.contains(Self::VOLUME)
                && ![
                    Self::VOLUME,
                    Self::VOLUME | Self::MASK,
                    Self::VOLUME | Self::SCREEN_REFLECTION,
                    Self::VOLUME | Self::MASK | Self::SCREEN_REFLECTION,
                    Self::VOLUME | Self::MASK | Self::BLENDED_CELLS,
                    Self::VOLUME | Self::MASK | Self::BLENDED_CELLS | Self::SCREEN_REFLECTION,
                    Self::VOLUME | Self::MASK | Self::BLENDED_CELLS | Self::GLASS_REFRACTION,
                    Self::VOLUME
                        | Self::MASK
                        | Self::BLENDED_CELLS
                        | Self::SCREEN_REFLECTION
                        | Self::GLASS_REFRACTION,
                ]
                .contains(&self.without(Self::STOCHASTIC_TILING | Self::FOLIAGE)),
            excluded(Self::UNLIT, unlit_never),
            excluded(Self::OCCLUSION_MAP, Self::ORM_MAP),
            excluded(Self::FLAT_SHADING, Self::NORMAL_MAP),
            layers_without_surface,
            // Weights draw a layered material's layers, not water's or
            // stochastic tiles.
            self.contains(Self::LAYER_WEIGHTS) && !self.contains(Self::TERRAIN_LAYERS),
            excluded(Self::LAYER_WEIGHTS, Self::WATER | Self::STOCHASTIC_TILING),
            excluded(Self::WATER, Self::MASK | Self::NORMAL_MAP),
            // Leaves are lit, dry-land surfaces.
            excluded(Self::FOLIAGE, Self::UNLIT | Self::WATER),
            // A reflecting material is lit, and water reflects as itself.
            excluded(Self::SCREEN_REFLECTION, Self::UNLIT | Self::WATER),
            // Thin glass refraction is blended-only, never water or ground.
            excluded(
                Self::GLASS_REFRACTION,
                Self::WATER | Self::SOFT_GROUND | Self::IMPOSTOR | Self::SCATTER_SELECTED,
            ),
            self.contains(Self::WATER_SCENE) && !self.contains(Self::WATER),
            excluded(Self::MORPH, Self::VERTEX_TANGENTS | Self::VERTEX_OCCLUSION),
            // Product data is an inline mesh's or a water channel's, for a
            // product shader.
            self.contains(Self::PRODUCT_DATA)
                && (self.product == 0
                    || self.bits & (Self::VERTEX_TANGENTS | Self::SKINNED | Self::IMPOSTOR).bits
                        != 0
                    || (self.contains(Self::MORPH) && !self.contains(Self::WATER_BED))),
            // A water channel is a heightfield tile's water.
            self.contains(Self::WATER_BED) && !self.contains(Self::WATER | Self::PLANE_UVS),
            // A scatter run copies a static mesh: never a heightfield tile,
            // a water surface or layered voxel ground.
            excluded(
                Self::SCATTER,
                Self::MORPH | Self::WATER | Self::LAYER_WEIGHTS | Self::TERRAIN_LAYERS,
            ),
            // Skinned vertices are a GLB primitive's, drawn with its
            // material's features. A material override may bring others,
            // but SKINNED changes only the vertex input and the motion's
            // anchor, which the wind shares; this keeps the sets composed
            // few.
            self.contains(Self::SKINNED)
                && self.bits
                    & !(Self::SKINNED
                        | Self::UNLIT
                        | Self::MASK
                        | Self::NORMAL_MAP
                        | Self::EMISSIVE_MAP
                        | Self::OCCLUSION_MAP
                        | Self::VERTEX_TANGENTS
                        | Self::WIND
                        | Self::SCREEN_REFLECTION)
                        .bits
                    != 0,
            // Selected copies are a scatter run's, opaque.
            self.contains(Self::SCATTER_SELECTED) && !self.contains(Self::SCATTER),
            // Plane uvs are a heightfield tile's: placed itself, with no
            // tangents, skin or product data.
            excluded(
                Self::PLANE_UVS,
                Self::SCATTER
                    | Self::IMPOSTOR
                    | Self::BILLBOARD
                    | Self::SKINNED
                    | Self::VERTEX_TANGENTS,
            ),
            self.contains(Self::PLANE_UVS | Self::PRODUCT_DATA) && !self.contains(Self::WATER_BED),
            // A page is a morphing heightfield tile's.
            self.contains(Self::TERRAIN_PAGE) && !self.contains(Self::MORPH | Self::PLANE_UVS),
            // A mesh of cubes has its faces and no other stream.
            excluded(
                Self::CUBE_FACES,
                Self::TERRAIN_PAGE
                    | Self::MORPH
                    | Self::SKINNED
                    | Self::VERTEX_TANGENTS
                    | Self::LAYER_WEIGHTS
                    | Self::PRODUCT_DATA
                    | Self::WATER_BED
                    | Self::PLANE_UVS
                    | Self::BILLBOARD
                    | Self::IMPOSTOR
                    | Self::VOLUME,
            ),
            // Soft ground is lit, dry land, and its patches a page's or a
            // plain mesh's.
            excluded(
                Self::SOFT_GROUND,
                Self::UNLIT | Self::WATER | Self::SCATTER | Self::SKINNED,
            ),
            self.contains(Self::GROUND_PATCH)
                && (!self.contains(Self::SOFT_GROUND) || !self.patches_marks()),
            self.contains(Self::GROUND_STEPS) && !self.contains(Self::GROUND_PATCH),
            // A billboard is a scattered copy, and an impostor's card its own.
            self.contains(Self::BILLBOARD)
                && (!self.contains(Self::SCATTER) || self.contains(Self::IMPOSTOR)),
            self.contains(Self::IMPOSTOR_DEPTH) && !self.contains(Self::IMPOSTOR),
            // An impostor is a selected copy's card with its baked atlas: a
            // masked, lit, plain material.
            self.contains(Self::IMPOSTOR)
                && (!self.contains(Self::SCATTER_SELECTED)
                    || !self.contains(Self::MASK)
                    || self.bits
                        & (Self::UNLIT
                            | Self::VOXEL_SURFACE
                            | Self::NORMAL_MAP
                            | Self::EMISSIVE_MAP
                            | Self::OCCLUSION_MAP
                            | Self::ORM_MAP
                            | Self::VERTEX_TANGENTS
                            | Self::TRIPLANAR
                            | Self::STOCHASTIC_TILING
                            | Self::FLAT_SHADING
                            | Self::VERTEX_OCCLUSION
                            | Self::SCREEN_REFLECTION)
                            .bits
                        != 0),
        ];
        !exclusions.contains(&true)
    }

    fn defs(self) -> HashMap<String, ShaderDefValue> {
        let mut defs: HashMap<String, ShaderDefValue> = Self::DEFS
            .iter()
            .filter(|(feature, _)| self.contains(*feature))
            .map(|(_, name)| (name.to_string(), ShaderDefValue::Bool(true)))
            .collect();
        if self.product & !PRODUCT_FLAGS != 0 {
            defs.insert("PRODUCT_SHADER".to_string(), ShaderDefValue::Bool(true));
        }
        if self.product & PRODUCT_CASTS != 0 {
            defs.insert("PRODUCT_CASTS".to_string(), ShaderDefValue::Bool(true));
        }
        if self.product & PRODUCT_DISPLACES != 0 {
            defs.insert("PRODUCT_DISPLACES".to_string(), ShaderDefValue::Bool(true));
        }
        if self.product & PRODUCT_DISPLACES_NORMAL != 0 {
            defs.insert(
                "PRODUCT_DISPLACES_NORMAL".to_string(),
                ShaderDefValue::Bool(true),
            );
        }
        // Water binds the opaque scene's colour copy, and so do reflecting
        // and refracting glass materials.
        if self.contains(Self::WATER)
            || self.contains(Self::SCREEN_REFLECTION)
            || self.contains(Self::GLASS_REFRACTION)
        {
            defs.insert("SCENE_COLOR".to_string(), ShaderDefValue::Bool(true));
        }
        // Thin glass refraction without screen reflections binds the scene
        // copies directly in group 2 bindings 0..2 (in place of occlusion,
        // keeping within WebGPU's 16 sampled textures).
        if self.contains(Self::GLASS_REFRACTION) && !self.contains(Self::SCREEN_REFLECTION) {
            defs.insert("GLASS_SCENE".to_string(), ShaderDefValue::Bool(true));
        }
        // A pass that traces the sun's shadow itself (`rusty::ray`
        // `ray_sun_shadow`); one that traces reflections alone reads the
        // mask's.
        if self.contains(Self::RAY_TRACE) {
            defs.insert("OWN_SUN_RAY".to_string(), ShaderDefValue::Bool(true));
        }
        if self.contains(Self::RAY_REFLECTION) {
            defs.insert("RAY_TRACE".to_string(), ShaderDefValue::Bool(true));
        }
        // What a volume's walk meets: cells that can be seen through, read
        // through stochastic tiles, and leaves. A draw of one material's
        // faces has that material's features, and walks past any other's.
        let of_material = self.is_material_cells();
        for (feature, name) in [
            (Self::MASK, "SEEN_THROUGH"),
            (Self::STOCHASTIC_TILING, "CELLS_TILED"),
            (Self::FOLIAGE, "CELLS_LEAVES"),
        ] {
            if of_material
                || self.contains(feature)
                || (feature == Self::MASK && self.contains(Self::VOLUME | Self::SHADOW_TINT))
            {
                defs.insert(name.to_string(), ShaderDefValue::Bool(true));
            }
        }
        if of_material {
            defs.insert("MATERIAL_CELLS".to_string(), ShaderDefValue::Bool(true));
        }
        // Some of a volume's faces draw apart from the rest: those that
        // reflect the scene, and those of materials with product shaders.
        let reflect = self.contains(Self::REFLECTS_APART)
            || (self.contains(Self::VOLUME | Self::SCREEN_REFLECTION)
                && !self.contains(Self::BLENDED_CELLS));
        let products = of_material || self.contains(Self::PRODUCT_CELLS);
        for (apart, name) in [
            (reflect, "FACES_REFLECT"),
            (products, "CELLS_APART"),
            (reflect || products, "FACES_APART"),
        ] {
            if apart {
                defs.insert(name.to_string(), ShaderDefValue::Bool(true));
            }
        }
        // The surface the shade stage was handed outlives it.
        if self.contains(Self::GUIDES) || self.contains(Self::REFERENCE) {
            defs.insert("SURFACE_KEPT".to_string(), ShaderDefValue::Bool(true));
        }
        // An opaque pass covers a pixel's samples by the surface's alpha. A
        // volume's rays have found what its samples see.
        if (self.contains(Self::MASK) || self.contains(Self::IMPOSTOR))
            && !self.contains(Self::REFERENCE)
            && !self.contains(Self::VOLUME)
        {
            defs.insert("CUT_OUT".to_string(), ShaderDefValue::Bool(true));
        }
        // The shadow pass has a fragment stage only to discard.
        if self.caster_fragment() {
            defs.insert("CASTER_FRAGMENT".to_string(), ShaderDefValue::Bool(true));
        }
        defs
    }
}

impl BitOr for Features {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self {
            bits: self.bits | other.bits,
            product: self.product.max(other.product),
        }
    }
}

/// Importable modules, each after the modules it imports.
const MODULES: [(&str, &str); 53] = [
    ("shaders/depth.wgsl", DEPTH),
    (
        "shaders/powder_common.wgsl",
        include_str!("shaders/powder_common.wgsl"),
    ),
    ("shaders/types.wgsl", include_str!("shaders/types.wgsl")),
    ("shaders/srgb.wgsl", include_str!("shaders/srgb.wgsl")),
    ("shaders/random.wgsl", include_str!("shaders/random.wgsl")),
    (
        "shaders/sample_turns.wgsl",
        include_str!("shaders/sample_turns.wgsl"),
    ),
    (
        "shaders/depth_texels.wgsl",
        include_str!("shaders/depth_texels.wgsl"),
    ),
    (
        "shaders/surroundings.wgsl",
        include_str!("shaders/surroundings.wgsl"),
    ),
    (
        "shaders/hiz_common.wgsl",
        include_str!("shaders/hiz_common.wgsl"),
    ),
    (
        "shaders/hiz_test.wgsl",
        include_str!("shaders/hiz_test.wgsl"),
    ),
    ("shaders/terrain.wgsl", include_str!("shaders/terrain.wgsl")),
    ("shaders/cubes.wgsl", include_str!("shaders/cubes.wgsl")),
    ("shaders/view.wgsl", include_str!("shaders/view.wgsl")),
    (
        "shaders/submerged.wgsl",
        include_str!("shaders/submerged.wgsl"),
    ),
    (
        "shaders/eye_water.wgsl",
        include_str!("shaders/eye_water.wgsl"),
    ),
    (
        "shaders/fog_reach.wgsl",
        include_str!("shaders/fog_reach.wgsl"),
    ),
    ("shaders/motion.wgsl", include_str!("shaders/motion.wgsl")),
    (
        "shaders/weather_map.wgsl",
        include_str!("shaders/weather_map.wgsl"),
    ),
    (
        "shaders/land_weather.wgsl",
        include_str!("shaders/land_weather.wgsl"),
    ),
    ("shaders/clouds.wgsl", include_str!("shaders/clouds.wgsl")),
    ("shaders/snow.wgsl", include_str!("shaders/snow.wgsl")),
    (
        "shaders/cloudscape.wgsl",
        include_str!("shaders/cloudscape.wgsl"),
    ),
    (
        "shaders/material.wgsl",
        include_str!("shaders/material.wgsl"),
    ),
    (
        "shaders/ground_marks.wgsl",
        include_str!("shaders/ground_marks.wgsl"),
    ),
    (
        "shaders/ground_patch.wgsl",
        include_str!("shaders/ground_patch.wgsl"),
    ),
    ("shaders/wind.wgsl", include_str!("shaders/wind.wgsl")),
    ("shaders/surface.wgsl", include_str!("shaders/surface.wgsl")),
    (
        "shaders/terrain_ray.wgsl",
        include_str!("shaders/terrain_ray.wgsl"),
    ),
    (
        "shaders/cubes_ray.wgsl",
        include_str!("shaders/cubes_ray.wgsl"),
    ),
    ("shaders/eye.wgsl", include_str!("shaders/eye.wgsl")),
    ("shaders/volume.wgsl", include_str!("shaders/volume.wgsl")),
    (
        "shaders/volume_material.wgsl",
        include_str!("shaders/volume_material.wgsl"),
    ),
    (
        "shaders/volume_view.wgsl",
        include_str!("shaders/volume_view.wgsl"),
    ),
    ("shaders/ocean.wgsl", include_str!("shaders/ocean.wgsl")),
    (
        "shaders/ray_sea_map.wgsl",
        include_str!("shaders/ray_sea_map.wgsl"),
    ),
    ("shaders/ray_sea.wgsl", include_str!("shaders/ray_sea.wgsl")),
    ("shaders/ray.wgsl", include_str!("shaders/ray.wgsl")),
    (
        "shaders/depth_surface.wgsl",
        include_str!("shaders/depth_surface.wgsl"),
    ),
    ("shaders/ray_hit.wgsl", include_str!("shaders/ray_hit.wgsl")),
    (
        "shaders/scene_reflection.wgsl",
        include_str!("shaders/scene_reflection.wgsl"),
    ),
    ("shaders/tonemap.wgsl", include_str!("shaders/tonemap.wgsl")),
    ("shaders/bloom.wgsl", include_str!("shaders/bloom.wgsl")),
    (
        "shaders/distance_fog.wgsl",
        include_str!("shaders/distance_fog.wgsl"),
    ),
    ("shaders/finish.wgsl", include_str!("shaders/finish.wgsl")),
    (
        "shaders/lighting.wgsl",
        include_str!("shaders/lighting.wgsl"),
    ),
    (
        "shaders/ray_lights.wgsl",
        include_str!("shaders/ray_lights.wgsl"),
    ),
    ("shaders/decals.wgsl", include_str!("shaders/decals.wgsl")),
    ("shaders/shade.wgsl", include_str!("shaders/shade.wgsl")),
    ("shaders/image.wgsl", include_str!("shaders/image.wgsl")),
    (
        "shaders/splat_layer.wgsl",
        include_str!("shaders/splat_layer.wgsl"),
    ),
    ("shaders/polar.wgsl", include_str!("shaders/polar.wgsl")),
    (
        "shaders/splat_common.wgsl",
        include_str!("shaders/splat_common.wgsl"),
    ),
    ("shaders/card.wgsl", include_str!("shaders/card.wgsl")),
];

/// The import path a product shader's module takes.
const PRODUCT_MODULE: &str = "rusty::product";

/// Set in a product id whose shader defines `cast_shadow`, so `Features::caster`
/// keeps it.
const PRODUCT_CASTS: u32 = 1 << 31;
/// Set in a product id whose shader defines `displace`, so `Features::caster`
/// keeps it and the shadow maps follow its vertices.
const PRODUCT_DISPLACES: u32 = 1 << 30;
/// Set in a product id whose shader defines `displace_normal`, which the
/// world pass's vertex stage calls (the shadow pass needs no normal).
const PRODUCT_DISPLACES_NORMAL: u32 = 1 << 29;
/// Set in a product id whose shader may `discard`.
const PRODUCT_DISCARDS: u32 = 1 << 28;
/// Of no shader: one material's faces of a voxel volume, shaded by the
/// standard stage (`Features::standard_shade`).
const PRODUCT_STANDARD: u32 = 1 << 27;
/// The product id's flags; the rest is its index + 1.
const PRODUCT_FLAGS: u32 = PRODUCT_CASTS
    | PRODUCT_DISPLACES
    | PRODUCT_DISPLACES_NORMAL
    | PRODUCT_DISCARDS
    | PRODUCT_STANDARD;

/// Shader defs a product keyword may not take.
const RESERVED_DEFS: [&str; 18] = [
    "CELLS_APART",
    "CELLS_LEAVES",
    "CELLS_TILED",
    "CULL_OCCLUDERS",
    "CUT_OUT",
    "OWN_SUN_RAY",
    "DIFFUSE_WRAP",
    "FACES_APART",
    "FACES_REFLECT",
    "MATERIAL_CELLS",
    "SCENE_COLOR",
    "SEEN_THROUGH",
    "SURFACE_KEPT",
    "PRODUCT_SHADER",
    "PRODUCT_CASTS",
    "PRODUCT_DISPLACES",
    "PRODUCT_DISPLACES_NORMAL",
    "CASTER_FRAGMENT",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    World,
    Sky,
    /// The noise and the storms the volumetric clouds are cut from
    /// (`cloud_noise.wgsl`, compute).
    CloudNoise,
    /// Their weather map, the light inside them and their shade on the
    /// ground (`cloud_weather.wgsl`, compute).
    CloudWeather,
    /// The star field in the sky (`stars.wgsl`).
    Stars,
    Shadow,
    Effects,
    Compose,
    /// Screen-space ambient occlusion over a view's depth: compute and
    /// raster paths, and the blur.
    AmbientOcclusion,
    /// The finish pass over a view's HDR world (`finish_pass.wgsl`).
    Finish,
    /// Billboard labels over a view's finished picture (`labels.wgsl`).
    Labels,
    /// Bloom and auto exposure from a view's HDR world (`post.wgsl`).
    Post,
    /// The sky's light: the background prefiltered into a cube and its
    /// irradiance harmonics (`sky_light.wgsl`, compute).
    SkyLight,
    /// Light rows binned into a view's cluster grid.
    LightClusters,
    /// A view's opaque candidates culled into indirect draws.
    Cull,
    /// A view's occluder selection into indirect draws (`cull.wgsl` with
    /// `CULL_OCCLUDERS`, keeping atomics isolated from `Entry::Cull`).
    CullOccluders,
    /// Distance-field ambient occlusion: cone traces through the chunk
    /// field atlas over a view's depth.
    DistanceField,
    /// The opaque pass's depth copied for the blend pass's water surfaces
    /// (`water_depth.wgsl`).
    WaterDepth,
    /// A shadow layer's static depth restored from its cache
    /// (`shadow_restore.wgsl`).
    ShadowRestore,
    /// Rain or snow around the camera (`precipitation.wgsl`).
    Precipitation,
    /// Particles stepped, and a view's listed and their rows written
    /// (`particles.wgsl`, compute).
    Particles,
    /// Debris moved, and its cubes' rows written (`debris.wgsl`, compute).
    Debris,
    /// Powder smoke's cells filled and lit (`powder.wgsl`, compute).
    PowderCells,
    /// Powder smoke marched through a view and drawn over it
    /// (`powder_view.wgsl`).
    PowderView,
    /// A product image effect over a view's finished picture
    /// (`image_effect.wgsl`, with the product's `fn image_effect`).
    ImageEffect,
    /// Volumetric fog: a view's froxel grid lit and integrated
    /// (`volumetric_fog.wgsl`, compute).
    VolumetricFog,
    FogPass,
    /// The light on the water of a place the eye is in (`eye_water_light.wgsl`,
    /// compute).
    EyeWaterLight,
    /// Fog regions' cells moved one step by their flow and stirrers
    /// (`fog_region.wgsl`, compute).
    FogRegion,
    /// Scatter runs' copies selected into indirect draws by distance,
    /// thinning and the frustum (`scatter_select.wgsl`, compute).
    ScatterSelect,
    /// A static mesh's impostor views baked into atlases
    /// (`impostor_bake.wgsl`).
    ImpostorBake,
    /// A view's occluder depth reduced to a farthest-depth pyramid
    /// (`hiz.wgsl`, compute).
    Hiz,
    /// The temporal upscale stage, TAAU (`upscale.wgsl`): the jittered
    /// picture gathered into a history at output resolution, and the
    /// history sharpened into the output.
    Upscale,
    /// Rays traced against the ray scene for their closest hits
    /// (`ray_probe.wgsl`, compute; needs ray queries).
    RayProbe,
    /// The ray scene's scatter copies within the ray reach written as TLAS
    /// instances (`ray_instances.wgsl`, compute).
    RayInstances,
    /// The sun's traced shadow for a world view, one ray per pixel
    /// (`ray_mask.wgsl`, compute; needs ray queries).
    RayMask,
    /// The sun's traced shadow on lit particles (`ray_particles.wgsl`,
    /// compute; needs ray queries).
    RayParticles,
    /// Points of what glows picked for the rays aimed at it
    /// (`ray_glow.wgsl`, compute; needs ray queries).
    RayGlow,
    /// Ray-traced global illumination's world cache and paths
    /// (`ray_gi.wgsl`, compute; needs ray queries).
    RayGi,
    /// Its light added to the opaque world (`ray_gi_composite.wgsl`).
    RayGiComposite,
    /// The direct light traced to the opaque world's surfaces
    /// (`ray_direct.wgsl`, compute; needs ray queries).
    RayDirect,
    /// The offline reference's paths and light tables
    /// (`ray_reference.wgsl`, compute; needs ray queries).
    RayReference,
    /// Gaussian splats: projected, radix-sorted, drawn into a run's layer
    /// and composited (`splats.wgsl`; compute and raster).
    Splats,
    /// Card splats: projected and drawn into a run's layer
    /// (`splat_cards.wgsl`; compute and raster), sorted by `Splats`.
    SplatCards,
    /// A lit splat run's composite: its layer lit by the world's lights
    /// (`splat_light.wgsl`).
    SplatLight,
    /// Splat characters casting into a shadow layer: their Gaussians or an
    /// ellipsoid per joint (`splat_caster.wgsl`).
    SplatCaster,
    /// A hybrid splat figure's base mesh on a pixel grid, drawn into its
    /// run's layer under its Gaussians (`splat_base.wgsl`).
    SplatBase,
    /// Animated instances' skinned primitives posed from their joint
    /// palettes (`skin.wgsl`, compute).
    Skin,
    /// Rays walked through one voxel volume for their first solid cells
    /// (`volume_rays.wgsl`, compute).
    VolumeRays,
    /// What the samples of a view's pixels see of its voxel volumes where they
    /// do not all see the same (`volume_edges.wgsl`, compute).
    VolumeEdges,
    /// The sea's wave bands transformed to its surface
    /// (`ocean_waves.wgsl`, compute).
    OceanWaves,
    /// The breaking the waves leave behind (`ocean_foam.wgsl`, compute).
    OceanFoam,
    /// The sea's maps' mips (`ocean_mips.wgsl`, compute).
    OceanMips,
    /// The sea's map for rays (`ocean_rays.wgsl`, compute).
    OceanRays,
    /// The sea's surface over the opaque scene (render-wgpu `ocean.rs`).
    OceanSurface,
    /// What the sea mirrors that the view does not show (render-wgpu
    /// `ocean/mirror.rs`).
    OceanMirror,
    /// The water between the eye and what it sees (render-wgpu `ocean.rs`).
    OceanUnder,
    /// Foam's lace, a texture made once (render-wgpu `ocean.rs`).
    OceanPattern,
    /// A heightfield tile's page made from its samples
    /// (`terrain_derive.wgsl`, compute).
    TerrainDerive,
    /// The boxes a page is to the ray scene (`terrain_boxes.wgsl`, compute).
    TerrainBoxes,
    /// The corners of a mesh of cubes' faces, which the ray scene is built
    /// of (`cube_corners.wgsl`, compute).
    CubeCorners,
    /// What a bake of the indirect light answers put in its places in the
    /// volume's texture (`probe_texels.wgsl`, compute).
    ProbeTexels,
    /// How high the ground's shadow stands under a low sun
    /// (`terrain_horizon.wgsl`).
    TerrainHorizon,
}

impl Entry {
    fn source(self, features: Features) -> (&'static str, &'static str) {
        match self {
            Self::World if features.is_material_cells() => (
                "shaders/volume_product.wgsl",
                concat!(
                    include_str!("shaders/world.wgsl"),
                    include_str!("shaders/volume_product.wgsl")
                ),
            ),
            Self::World if features.contains(Features::VOLUME) => (
                "shaders/volume_world.wgsl",
                include_str!("shaders/volume_world.wgsl"),
            ),
            Self::Shadow if features.contains(Features::VOLUME) => (
                "shaders/volume_shadow.wgsl",
                include_str!("shaders/volume_shadow.wgsl"),
            ),
            Self::World => ("shaders/world.wgsl", include_str!("shaders/world.wgsl")),
            Self::Sky => ("shaders/sky.wgsl", include_str!("shaders/sky.wgsl")),
            Self::CloudNoise => (
                "shaders/cloud_noise.wgsl",
                include_str!("shaders/cloud_noise.wgsl"),
            ),
            Self::CloudWeather => (
                "shaders/cloud_weather.wgsl",
                include_str!("shaders/cloud_weather.wgsl"),
            ),
            Self::Stars => ("shaders/stars.wgsl", include_str!("shaders/stars.wgsl")),
            Self::Shadow => ("shaders/shadow.wgsl", include_str!("shaders/shadow.wgsl")),
            Self::Effects => ("shaders/effects.wgsl", include_str!("shaders/effects.wgsl")),
            Self::Compose => ("shaders/compose.wgsl", include_str!("shaders/compose.wgsl")),
            Self::AmbientOcclusion => (
                "shaders/ambient_occlusion.wgsl",
                include_str!("shaders/ambient_occlusion.wgsl"),
            ),
            Self::Finish => (
                "shaders/finish_pass.wgsl",
                include_str!("shaders/finish_pass.wgsl"),
            ),
            Self::Labels => ("shaders/labels.wgsl", include_str!("shaders/labels.wgsl")),
            Self::Post => ("shaders/post.wgsl", include_str!("shaders/post.wgsl")),
            Self::SkyLight => (
                "shaders/sky_light.wgsl",
                include_str!("shaders/sky_light.wgsl"),
            ),
            Self::LightClusters => (
                "shaders/light_clusters.wgsl",
                include_str!("shaders/light_clusters.wgsl"),
            ),
            Self::Cull | Self::CullOccluders => {
                ("shaders/cull.wgsl", include_str!("shaders/cull.wgsl"))
            }
            Self::WaterDepth => (
                "shaders/water_depth.wgsl",
                include_str!("shaders/water_depth.wgsl"),
            ),
            Self::ShadowRestore => (
                "shaders/shadow_restore.wgsl",
                include_str!("shaders/shadow_restore.wgsl"),
            ),
            Self::Precipitation => (
                "shaders/precipitation.wgsl",
                include_str!("shaders/precipitation.wgsl"),
            ),
            Self::Particles => (
                "shaders/particles.wgsl",
                include_str!("shaders/particles.wgsl"),
            ),
            Self::Debris => ("shaders/debris.wgsl", include_str!("shaders/debris.wgsl")),
            Self::PowderCells => ("shaders/powder.wgsl", include_str!("shaders/powder.wgsl")),
            Self::PowderView => (
                "shaders/powder_view.wgsl",
                include_str!("shaders/powder_view.wgsl"),
            ),
            Self::ImageEffect => (
                "shaders/image_effect.wgsl",
                include_str!("shaders/image_effect.wgsl"),
            ),
            Self::VolumetricFog => (
                "shaders/volumetric_fog.wgsl",
                include_str!("shaders/volumetric_fog.wgsl"),
            ),
            Self::FogPass => (
                "shaders/fog_pass.wgsl",
                include_str!("shaders/fog_pass.wgsl"),
            ),
            Self::EyeWaterLight => (
                "shaders/eye_water_light.wgsl",
                include_str!("shaders/eye_water_light.wgsl"),
            ),
            Self::FogRegion => (
                "shaders/fog_region.wgsl",
                include_str!("shaders/fog_region.wgsl"),
            ),
            Self::DistanceField => (
                "shaders/distance_field.wgsl",
                include_str!("shaders/distance_field.wgsl"),
            ),
            Self::ScatterSelect => (
                "shaders/scatter_select.wgsl",
                include_str!("shaders/scatter_select.wgsl"),
            ),
            Self::ImpostorBake => (
                "shaders/impostor_bake.wgsl",
                include_str!("shaders/impostor_bake.wgsl"),
            ),
            Self::Hiz => ("shaders/hiz.wgsl", include_str!("shaders/hiz.wgsl")),
            Self::Splats => ("shaders/splats.wgsl", include_str!("shaders/splats.wgsl")),
            Self::SplatCards => (
                "shaders/splat_cards.wgsl",
                include_str!("shaders/splat_cards.wgsl"),
            ),
            Self::SplatLight => (
                "shaders/splat_light.wgsl",
                include_str!("shaders/splat_light.wgsl"),
            ),
            Self::SplatBase => (
                "shaders/splat_base.wgsl",
                include_str!("shaders/splat_base.wgsl"),
            ),
            Self::SplatCaster => (
                "shaders/splat_caster.wgsl",
                include_str!("shaders/splat_caster.wgsl"),
            ),
            Self::Skin => ("shaders/skin.wgsl", include_str!("shaders/skin.wgsl")),
            Self::VolumeRays => (
                "shaders/volume_rays.wgsl",
                include_str!("shaders/volume_rays.wgsl"),
            ),
            Self::VolumeEdges => (
                "shaders/volume_edges.wgsl",
                include_str!("shaders/volume_edges.wgsl"),
            ),
            Self::OceanWaves => (
                "shaders/ocean_waves.wgsl",
                include_str!("shaders/ocean_waves.wgsl"),
            ),
            Self::OceanFoam => (
                "shaders/ocean_foam.wgsl",
                include_str!("shaders/ocean_foam.wgsl"),
            ),
            Self::OceanSurface => (
                "shaders/ocean_surface.wgsl",
                include_str!("shaders/ocean_surface.wgsl"),
            ),
            Self::OceanMirror => (
                "shaders/ocean_mirror.wgsl",
                include_str!("shaders/ocean_mirror.wgsl"),
            ),
            Self::OceanUnder => (
                "shaders/ocean_under.wgsl",
                include_str!("shaders/ocean_under.wgsl"),
            ),
            Self::OceanPattern => (
                "shaders/ocean_pattern.wgsl",
                include_str!("shaders/ocean_pattern.wgsl"),
            ),
            Self::OceanMips => (
                "shaders/ocean_mips.wgsl",
                include_str!("shaders/ocean_mips.wgsl"),
            ),
            Self::OceanRays => (
                "shaders/ocean_rays.wgsl",
                include_str!("shaders/ocean_rays.wgsl"),
            ),
            Self::TerrainHorizon => (
                "shaders/terrain_horizon.wgsl",
                include_str!("shaders/terrain_horizon.wgsl"),
            ),
            Self::TerrainBoxes => (
                "shaders/terrain_boxes.wgsl",
                include_str!("shaders/terrain_boxes.wgsl"),
            ),
            Self::CubeCorners => (
                "shaders/cube_corners.wgsl",
                include_str!("shaders/cube_corners.wgsl"),
            ),
            Self::ProbeTexels => (
                "shaders/probe_texels.wgsl",
                include_str!("shaders/probe_texels.wgsl"),
            ),
            Self::TerrainDerive => (
                "shaders/terrain_derive.wgsl",
                include_str!("shaders/terrain_derive.wgsl"),
            ),
            Self::Upscale => ("shaders/upscale.wgsl", include_str!("shaders/upscale.wgsl")),
            Self::RayProbe => (
                "shaders/ray_probe.wgsl",
                include_str!("shaders/ray_probe.wgsl"),
            ),
            Self::RayInstances => (
                "shaders/ray_instances.wgsl",
                include_str!("shaders/ray_instances.wgsl"),
            ),
            Self::RayMask => (
                "shaders/ray_mask.wgsl",
                include_str!("shaders/ray_mask.wgsl"),
            ),
            Self::RayParticles => (
                "shaders/ray_particles.wgsl",
                include_str!("shaders/ray_particles.wgsl"),
            ),
            Self::RayGlow => (
                "shaders/ray_glow.wgsl",
                include_str!("shaders/ray_glow.wgsl"),
            ),
            Self::RayGi => ("shaders/ray_gi.wgsl", include_str!("shaders/ray_gi.wgsl")),
            Self::RayGiComposite => (
                "shaders/ray_gi_composite.wgsl",
                include_str!("shaders/ray_gi_composite.wgsl"),
            ),
            Self::RayDirect => (
                "shaders/ray_direct.wgsl",
                include_str!("shaders/ray_direct.wgsl"),
            ),
            Self::RayReference => (
                "shaders/ray_reference.wgsl",
                include_str!("shaders/ray_reference.wgsl"),
            ),
        }
    }
}

/// A product shader's WGSL, named by the content path its errors cite, and
/// the keywords (its own shader defs) it is compiled with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProductShader {
    pub path: String,
    pub source: String,
    pub keywords: Vec<String>,
}

impl ProductShader {
    /// Whether it defines a caster stage, `fn cast_shadow`, under its
    /// keywords.
    fn casts(&self) -> bool {
        self.defines("cast_shadow")
    }

    /// Whether it defines a displace stage, `fn displace`, under its
    /// keywords.
    fn displaces(&self) -> bool {
        self.defines("displace")
    }

    /// Whether it defines a displaced normal stage, `fn displace_normal`,
    /// under its keywords.
    fn displaces_normal(&self) -> bool {
        self.defines("displace_normal")
    }

    /// Whether it has a `discard`, in whichever stage.
    fn discards(&self) -> bool {
        self.has(&["discard"])
    }

    /// Whether a voxel volume's cells look with it as a mesh of them does: it
    /// shades what a ray meets, and neither moves it, cuts it out nor casts
    /// its shadow.
    pub fn suits_cells(&self) -> bool {
        !(self.casts() || self.displaces() || self.displaces_normal() || self.discards())
    }

    /// Whether it defines `fn name` under its keywords.
    fn defines(&self, name: &str) -> bool {
        self.has(&["fn", name])
    }

    /// Whether these words follow each other in it under its keywords:
    /// naga_oil's own comment stripping, preprocessor and tokenizer, so any
    /// legal spelling counts. A shader that does not preprocess fails
    /// composition instead.
    fn has(&self, words: &[&str]) -> bool {
        let mut lines = self.source.lines();
        let code: Vec<_> = lines.replace_comments().collect();
        let defs = self
            .keywords
            .iter()
            .map(|keyword| (keyword.clone(), ShaderDefValue::Bool(true)))
            .collect();
        let Ok(output) = PREPROCESSOR.preprocess(&code.join("\n"), &defs) else {
            return false;
        };
        let tokens: Vec<_> = Tokenizer::new(&output.preprocessed_source, false).collect();
        tokens.windows(words.len()).any(|tokens| {
            (tokens.iter().zip(words)).all(|(token, word)| token.identifier() == Some(*word))
        })
    }
}

/// A keyword is an upper-case shader def name the standard family does not
/// use: `[A-Z_][A-Z0-9_]*`.
/// naga_oil's preprocessor, made once: making one compiles its patterns,
/// which cost milliseconds each time a stage was looked for.
static PREPROCESSOR: std::sync::LazyLock<Preprocessor> =
    std::sync::LazyLock::new(Preprocessor::default);

pub fn check_keyword(keyword: &str) -> Result<(), String> {
    let mut characters = keyword.chars();
    let valid = characters
        .next()
        .is_some_and(|first| first.is_ascii_uppercase() || first == '_')
        && characters.all(|rest| rest.is_ascii_uppercase() || rest.is_ascii_digit() || rest == '_');
    if !valid {
        return Err(format!(
            "shader keyword `{keyword}` must be upper case: [A-Z_][A-Z0-9_]*"
        ));
    }
    if Features::DEFS.iter().any(|(_, name)| *name == keyword) || RESERVED_DEFS.contains(&keyword) {
        return Err(format!(
            "shader keyword `{keyword}` is a standard shader feature"
        ));
    }
    Ok(())
}

/// A composed module as bytes, for a build to keep (render-wgpu's
/// `build.rs`): read back in a fraction of a millisecond, where composing
/// takes up to thirty.
pub fn kept(module: &naga::Module) -> Vec<u8> {
    postcard::to_allocvec(module).expect("a composed module is written")
}

/// The module [`kept`] wrote, without the places in the source its parts
/// came from.
pub fn from_kept(bytes: &[u8]) -> naga::Module {
    postcard::from_bytes(bytes).expect("a kept module is of this build")
}

pub struct Shaders {
    /// Made for the first module composed: it reads the whole family, which
    /// a renderer made of kept modules has no use for.
    composer: Option<Composer>,
    /// Product shaders by id - 1; the module last added as `rusty::product`.
    products: Vec<ProductShader>,
    current: Option<u32>,
}

impl Default for Shaders {
    fn default() -> Self {
        Self::new()
    }
}

impl Shaders {
    pub fn new() -> Self {
        Self {
            composer: None,
            products: Vec::new(),
            current: None,
        }
    }

    /// Whether anything was composed so far.
    pub fn composed(&self) -> bool {
        self.composer.is_some()
    }

    fn composer() -> Composer {
        // Ray queries and the binding arrays for the passes that trace the
        // ray scene (`rusty::ray`), and early depth tests for volumes
        // (EARLY_DEPTH); a device without them never makes those pipelines.
        let mut composer = Composer::default().with_capabilities(
            naga::valid::Capabilities::default()
                | naga::valid::Capabilities::EARLY_DEPTH_TEST
                | naga::valid::Capabilities::RAY_QUERY
                | naga::valid::Capabilities::TEXTURE_AND_SAMPLER_BINDING_ARRAY
                | naga::valid::Capabilities::TEXTURE_AND_SAMPLER_BINDING_ARRAY_NON_UNIFORM_INDEXING,
        );
        for (path, source) in MODULES {
            if let Err(error) = composer.add_composable_module(ComposableModuleDescriptor {
                source,
                file_path: path,
                language: ShaderLanguage::Wgsl,
                ..Default::default()
            }) {
                panic!("{}", error.emit_to_string(&composer));
            }
        }
        composer
    }

    /// The product shader `product` (a `Features::product` id) names.
    pub fn product_shader(&self, product: u32) -> Option<&ProductShader> {
        let index = (product & !PRODUCT_FLAGS) as usize;
        index
            .checked_sub(1)
            .and_then(|index| self.products.get(index))
    }

    /// The id `Features::with_product` takes for `shader`: the same id for
    /// the same path, source and keywords, so materials sharing a shader
    /// batch.
    pub fn product(&mut self, shader: ProductShader) -> u32 {
        let flags = if shader.casts() { PRODUCT_CASTS } else { 0 }
            | if shader.displaces() {
                PRODUCT_DISPLACES
            } else {
                0
            }
            | if shader.displaces_normal() {
                PRODUCT_DISPLACES_NORMAL
            } else {
                0
            }
            | if shader.discards() {
                PRODUCT_DISCARDS
            } else {
                0
            };
        let index = match self.products.iter().position(|known| *known == shader) {
            Some(index) => index,
            None => {
                self.products.push(shader);
                self.products.len() - 1
            }
        };
        (index as u32 + 1) | flags
    }

    /// An entry shader compiled with `features`. A product shader that does
    /// not compose under them is an error naming its file and line; the
    /// standard family always composes.
    pub fn compose(&mut self, entry: Entry, features: Features) -> Result<naga::Module, String> {
        let composer = self.composer.get_or_insert_with(Self::composer);
        let index = (features.product & !PRODUCT_FLAGS) as usize;
        if index != 0 && self.current != Some(features.product) {
            let shader = &self.products[index - 1];
            self.current = None;
            let added = composer
                .add_composable_module(ComposableModuleDescriptor {
                    source: &shader.source,
                    file_path: &shader.path,
                    language: ShaderLanguage::Wgsl,
                    as_name: Some(PRODUCT_MODULE.to_string()),
                    ..Default::default()
                })
                .map(|_| ());
            added.map_err(|error| error.emit_to_string(composer))?;
            self.current = Some(features.product);
        }
        let (path, source) = entry.source(features);
        let mut defs = features.defs();
        // A lit splat run's light wraps past the terminator by its run's
        // amount (`splat_light.wgsl`).
        if matches!(entry, Entry::SplatLight) {
            defs.insert("DIFFUSE_WRAP".to_string(), ShaderDefValue::Bool(true));
        }
        // Where the pass binds the pyramid it tests (`hiz_test.wgsl`).
        if matches!(entry, Entry::ScatterSelect) {
            defs.insert("SCATTER_SELECT".to_string(), ShaderDefValue::Bool(true));
        }
        // Only occluder selection writes `DrawArgs.instance_count` and `stats`
        // atomically; `Entry::Cull` keeps `cs_cull`, `cs_cull_occluded`,
        // `cs_sum_stats` and `cs_compact` free of atomics.
        if matches!(entry, Entry::CullOccluders) {
            defs.insert("CULL_OCCLUDERS".to_string(), ShaderDefValue::Bool(true));
        }
        if index != 0 {
            for keyword in &self.products[index - 1].keywords {
                defs.insert(keyword.clone(), ShaderDefValue::Bool(true));
            }
        }
        let module = composer
            .make_naga_module(NagaModuleDescriptor {
                source,
                file_path: path,
                shader_type: ShaderType::Wgsl,
                shader_defs: defs,
                ..Default::default()
            })
            .map_err(|error| error.emit_to_string(composer));
        if index == 0 {
            return Ok(module.unwrap_or_else(|error| panic!("{error}")));
        }
        module
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A product shader's keywords, and that it composes where it will
    /// run: a material shader (`fn shade`) into the world pass (and the
    /// shadow pass, if it defines a caster), an image effect
    /// (`fn image_effect`) into the image effect pass; one that defines
    /// neither as a material shader. The error names its file and line.
    fn check_product_shader(path: &str, source: &str, keywords: &[String]) -> Result<(), String> {
        for keyword in keywords {
            check_keyword(keyword)?;
        }
        let mut shaders = Shaders::new();
        let shader = ProductShader {
            path: path.to_string(),
            source: source.to_string(),
            keywords: keywords.to_vec(),
        };
        let effect = shader.defines("image_effect");
        let shades = shader.defines("shade");
        let product = shaders.product(shader);
        let features = Features::default().with_product(product);
        if effect {
            shaders.compose(Entry::ImageEffect, features)?;
            if !shades {
                return Ok(());
            }
        }
        shaders.compose(Entry::World, features)?;
        if features.caster().product() != 0 {
            shaders.compose(Entry::Shadow, features.caster())?;
        }
        Ok(())
    }
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Clone, Copy)]
    enum FeatureCase {
        Material(Features),
        Caster(Features),
    }

    /// Those of [`exhaustive_feature_cases`] that a product shader's mesh draws
    /// with: a volume's cells of its material have the material's features
    /// (`product_cells_cases`).
    fn mesh_feature_cases(include_casters: bool) -> Vec<FeatureCase> {
        let mut cases = exhaustive_feature_cases(include_casters);
        cases.retain(|case| {
            let (FeatureCase::Material(features) | FeatureCase::Caster(features)) = case;
            !features.contains(Features::VOLUME)
        });
        cases
    }

    /// The full family the renderer can ask the composer to build, plus one
    /// copy of each distinct caster input when the matrix needs shadow tests.
    fn exhaustive_feature_cases(include_casters: bool) -> Vec<FeatureCase> {
        let features = (0..=Features::ALL_BITS)
            .map(Features::bit)
            .filter(|features| features.occurs())
            .collect::<Vec<_>>();
        let mut cases = Vec::with_capacity(features.len() * if include_casters { 2 } else { 1 });
        let mut casters = HashSet::new();
        for features in features {
            cases.push(FeatureCase::Material(features));
            if include_casters {
                let caster = features.caster();
                if casters.insert(caster) {
                    cases.push(FeatureCase::Caster(caster));
                }
            }
        }
        // Billboards past the bits above: scattered copies, as a sprite's
        // material leaves them.
        for extra in [
            Features::default(),
            Features::MASK,
            Features::UNLIT,
            Features::WIND,
            Features::MASK | Features::WIND,
            Features::MASK | Features::UNLIT,
            Features::MASK | Features::EMISSIVE_MAP,
            Features::MASK | Features::NORMAL_MAP,
            Features::MASK | Features::NORMAL_MAP | Features::WIND,
        ] {
            for selected in [Features::default(), Features::SCATTER_SELECTED] {
                let features = extra | selected | Features::SCATTER | Features::BILLBOARD;
                assert!(features.occurs(), "{features:?}");
                cases.push(FeatureCase::Material(features));
                if include_casters && casters.insert(features.caster()) {
                    cases.push(FeatureCase::Caster(features.caster()));
                }
            }
        }
        // Heightfield tiles past the bits above: plane uvs, morphing or not
        // and from a page, under the materials ground draws with.
        for material in [
            Features::default(),
            Features::MASK,
            Features::NORMAL_MAP | Features::ORM_MAP,
            Features::VOXEL_SURFACE,
            Features::VOXEL_SURFACE | Features::MASK,
            Features::VOXEL_SURFACE | Features::TERRAIN_LAYERS | Features::LAYER_WEIGHTS,
            Features::TRIPLANAR | Features::NORMAL_MAP,
            Features::STOCHASTIC_TILING | Features::NORMAL_MAP,
        ] {
            for morph in [
                Features::default(),
                Features::MORPH,
                Features::MORPH | Features::TERRAIN_PAGE,
            ] {
                let features = material | morph | Features::PLANE_UVS;
                assert!(features.occurs(), "{features:?}");
                cases.push(FeatureCase::Material(features));
                if include_casters && casters.insert(features.caster()) {
                    cases.push(FeatureCase::Caster(features.caster()));
                }
            }
        }
        // Meshes of cubes past the bits above, under the materials blocks
        // draw with, shaded at their corners or not.
        for material in [
            Features::default(),
            Features::UNLIT,
            Features::MASK,
            Features::WATER,
            Features::VOXEL_SURFACE,
            Features::VOXEL_SURFACE | Features::MASK,
            Features::VOXEL_SURFACE | Features::MASK | Features::WIND,
            Features::VOXEL_SURFACE | Features::NORMAL_MAP | Features::ORM_MAP,
            Features::VOXEL_SURFACE | Features::TERRAIN_LAYERS,
            Features::VOXEL_SURFACE | Features::SOFT_GROUND,
            Features::VOXEL_SURFACE | Features::SCREEN_REFLECTION,
            Features::TRIPLANAR | Features::NORMAL_MAP,
            Features::STOCHASTIC_TILING | Features::NORMAL_MAP,
        ] {
            let copies = [
                Features::default(),
                Features::SCATTER,
                Features::SCATTER | Features::SCATTER_SELECTED,
            ];
            for (shaded, copies) in [Features::default(), Features::VERTEX_OCCLUSION]
                .into_iter()
                .flat_map(|shaded| copies.map(|copies| (shaded, copies)))
            {
                let features = material | shaded | copies | Features::CUBE_FACES;
                if !features.occurs() {
                    // Water and soft ground are no copies.
                    assert!(copies != Features::default(), "{features:?}");
                    continue;
                }
                cases.push(FeatureCase::Material(features));
                if include_casters && casters.insert(features.caster()) {
                    cases.push(FeatureCase::Caster(features.caster()));
                }
            }
        }
        // Water channels past the bits above: a heightfield tile's water,
        // morphing or not, with the scene behind or without.
        for material in [Features::WATER, Features::WATER | Features::WATER_SCENE] {
            for morph in [
                Features::default(),
                Features::MORPH,
                Features::MORPH | Features::TERRAIN_PAGE,
            ] {
                let features = material | morph | Features::PLANE_UVS | Features::WATER_BED;
                assert!(features.occurs(), "{features:?}");
                cases.push(FeatureCase::Material(features));
            }
        }
        // A voxel volume, whose materials are data, on a device that tests
        // its depth early or does not.
        let looks = [
            Features::default(),
            Features::STOCHASTIC_TILING,
            Features::FOLIAGE,
            Features::STOCHASTIC_TILING | Features::FOLIAGE,
        ];
        for (early, look) in [false, true]
            .into_iter()
            .flat_map(|early| looks.map(|look| (early, look)))
        {
            for volume in [Features::VOLUME, Features::VOLUME | Features::MASK] {
                let features = (volume | look).with(Features::EARLY_DEPTH, early);
                for reflecting in [
                    Features::default(),
                    Features::SCREEN_REFLECTION,
                    Features::REFLECTS_APART,
                ] {
                    for samples in [Features::default(), Features::ONE_SAMPLE] {
                        let features = features | reflecting | samples;
                        cases.push(FeatureCase::Material(features));
                        cases.push(FeatureCase::Material(features | Features::PRODUCT_CELLS));
                    }
                }
                if include_casters {
                    cases.push(FeatureCase::Caster(features));
                }
            }
            let blended = Features::VOLUME | Features::MASK | Features::BLENDED_CELLS | look;
            for reflecting in [Features::default(), Features::SCREEN_REFLECTION] {
                for apart in [Features::default(), Features::PRODUCT_CELLS] {
                    let features =
                        (blended | reflecting | apart).with(Features::EARLY_DEPTH, early);
                    cases.push(FeatureCase::Material(features));
                    cases.push(FeatureCase::Material(features | Features::ONE_SAMPLE));
                }
            }
        }
        // Reflecting materials past the bits above: opaque and masked
        // surfaces of every kind that may gloss.
        for material in [
            Features::default(),
            Features::MASK,
            Features::NORMAL_MAP | Features::ORM_MAP | Features::VERTEX_TANGENTS,
            Features::NORMAL_MAP | Features::EMISSIVE_MAP | Features::OCCLUSION_MAP,
            Features::TRIPLANAR | Features::NORMAL_MAP | Features::STOCHASTIC_TILING,
            Features::VOXEL_SURFACE | Features::VERTEX_OCCLUSION,
            Features::VOXEL_SURFACE | Features::TERRAIN_LAYERS | Features::LAYER_WEIGHTS,
            Features::SCATTER | Features::WIND,
            Features::SKINNED | Features::NORMAL_MAP,
            Features::FLAT_SHADING,
            Features::PLANE_UVS | Features::MORPH,
        ] {
            let features = material | Features::SCREEN_REFLECTION;
            assert!(features.occurs(), "{features:?}");
            cases.push(FeatureCase::Material(features));
            if include_casters && casters.insert(features.caster()) {
                cases.push(FeatureCase::Caster(features.caster()));
            }
        }
        // Cards past the bits above.
        for material in [
            Features::FOLIAGE,
            Features::IMPOSTOR_DEPTH,
            Features::FOLIAGE | Features::WIND | Features::IMPOSTOR_DEPTH,
        ] {
            let features = material
                | Features::MASK
                | Features::SCATTER
                | Features::SCATTER_SELECTED
                | Features::IMPOSTOR;
            assert!(features.occurs(), "{features:?}");
            cases.push(FeatureCase::Material(features));
            if include_casters && casters.insert(features.caster()) {
                cases.push(FeatureCase::Caster(features.caster()));
            }
        }
        // Leaves past the bits above, planted alone or scattered.
        for material in [
            Features::default(),
            Features::MASK,
            Features::MASK | Features::NORMAL_MAP | Features::ORM_MAP | Features::WIND,
            Features::MASK | Features::NORMAL_MAP | Features::VERTEX_TANGENTS,
            Features::MASK | Features::OCCLUSION_MAP | Features::VERTEX_OCCLUSION,
            Features::MASK | Features::FLAT_SHADING | Features::WIND,
        ] {
            for copies in [
                Features::default(),
                Features::SCATTER,
                Features::SCATTER | Features::SCATTER_SELECTED,
            ] {
                let features = material | copies | Features::FOLIAGE;
                assert!(features.occurs(), "{features:?}");
                cases.push(FeatureCase::Material(features));
            }
        }
        cases
    }

    /// Runs the exhaustive shader cases with a bounded worker pool. Claiming
    /// small batches dynamically keeps workers busy when some feature variants
    /// take longer to compose than others.
    fn every_feature_case<T: Send>(
        prepare: impl Fn(&mut Shaders) -> T + Sync,
        cases: &[FeatureCase],
        check: impl Fn(&mut Shaders, &T, FeatureCase) + Sync,
    ) {
        const MAX_WORKERS: usize = 4;
        const CASES_PER_CLAIM: usize = 16;
        let next_case = AtomicUsize::new(0);
        let threads = std::thread::available_parallelism()
            .map_or(1, |cores| cores.get())
            .min(MAX_WORKERS);
        std::thread::scope(|scope| {
            for _ in 0..threads {
                let (prepare, cases, check) = (&prepare, cases, &check);
                let next_case = &next_case;
                scope.spawn(move || {
                    let mut shaders = Shaders::new();
                    let state = prepare(&mut shaders);
                    loop {
                        let start = next_case.fetch_add(CASES_PER_CLAIM, Ordering::Relaxed);
                        if start >= cases.len() {
                            break;
                        }
                        for case in &cases[start..(start + CASES_PER_CLAIM).min(cases.len())] {
                            check(&mut shaders, &state, *case);
                        }
                    }
                });
            }
        });
    }

    fn compose_case(shaders: &mut Shaders, entry: Entry, features: Features) {
        if let Err(error) = shaders.compose(entry, features) {
            panic!("{entry:?} {features:?}: {error}");
        }
    }

    #[test]
    fn a_volume_promises_the_depth_it_was_drawn_at_where_the_device_tests_it_early() {
        let mut shaders = Shaders::new();
        for early in [false, true] {
            for volume in [Features::VOLUME, Features::VOLUME | Features::MASK] {
                let features = volume.with(Features::EARLY_DEPTH, early);
                for entry in [Entry::World, Entry::Shadow] {
                    let module = shaders.compose(entry, features).expect("composes");
                    for stage in &module.entry_points {
                        let promises = early && stage.stage == naga::ShaderStage::Fragment;
                        // Farther is less.
                        let expected = promises.then_some(naga::EarlyDepthTest::Allow {
                            conservative: naga::ConservativeDepth::LessEqual,
                        });
                        assert_eq!(stage.early_depth_test, expected, "{}", stage.name);
                    }
                }
            }
        }
    }

    #[test]
    fn a_caster_that_samples_nothing_leaves_out_how_its_material_is_sampled() {
        let sampled = Features::VOXEL_SURFACE
            | Features::TRIPLANAR
            | Features::STOCHASTIC_TILING
            | Features::PLANE_UVS;
        assert_eq!(sampled.caster(), Features::default());
        let solid = sampled | Features::VERTEX_OCCLUSION;
        let masked = solid | Features::MASK;
        assert_eq!(masked.caster(), masked);
        let cubes = Features::CUBE_FACES;
        assert!(!(solid | cubes).caster_reads_material());
        assert!((masked | cubes).caster_reads_material());
        assert!((Features::WIND | cubes).caster_reads_material());
        // A map has the ground under its soft layer; a view's depth reads
        // how deep that lies.
        assert!(Features::SOFT_GROUND.caster_reads_material());
        assert!(!Features::SOFT_GROUND.map_caster().caster_reads_material());
    }

    /// Cheap composition coverage for each entry and representative world and
    /// caster feature sets. The exhaustive matrix runs in shaders.yml.
    #[test]
    fn every_entry_composes_for_representative_features() {
        const SOFT_PAGE: Features = Features::bit(
            Features::SOFT_GROUND.bits | Features::TERRAIN_PAGE.bits | Features::MORPH.bits,
        );
        const LAYERED: Features = Features::bit(
            Features::VOXEL_SURFACE.bits
                | Features::TERRAIN_LAYERS.bits
                | Features::LAYER_WEIGHTS.bits
                | Features::NORMAL_MAP.bits,
        );
        let mut shaders = Shaders::new();
        for features in [
            Features::default(),
            Features::NORMAL_MAP,
            Features::MASK | Features::WIND,
            Features::MASK | Features::WIND | Features::FOLIAGE,
            Features::MASK
                | Features::WIND
                | Features::FOLIAGE
                | Features::SCATTER
                | Features::SCATTER_SELECTED
                | Features::IMPOSTOR
                | Features::IMPOSTOR_DEPTH,
            Features::WATER,
            Features::SCREEN_REFLECTION | Features::NORMAL_MAP,
            Features::VOLUME,
            Features::VOLUME | Features::EARLY_DEPTH,
            Features::VOLUME | Features::MASK,
            Features::VOLUME | Features::ONE_SAMPLE,
            Features::VOLUME | Features::REFLECTS_APART,
            Features::VOLUME | Features::PRODUCT_CELLS,
            Features::VOLUME | Features::SCREEN_REFLECTION,
            Features::VOLUME | Features::MASK | Features::BLENDED_CELLS,
            Features::VOLUME | Features::MASK | Features::BLENDED_CELLS | Features::ONE_SAMPLE,
            Features::VOLUME | Features::MASK | Features::STOCHASTIC_TILING | Features::FOLIAGE,
            Features::WATER
                | Features::WATER_SCENE
                | Features::WATER_BED
                | Features::PLANE_UVS
                | Features::MORPH,
            Features::SOFT_GROUND,
            Features::SOFT_GROUND | Features::VOXEL_SURFACE | Features::TERRAIN_LAYERS,
            SOFT_PAGE,
            SOFT_PAGE | LAYERED,
            SOFT_PAGE | Features::GROUND_PATCH,
            SOFT_PAGE | LAYERED | Features::GROUND_PATCH,
            SOFT_PAGE | LAYERED | Features::GROUND_PATCH | Features::SCREEN_REFLECTION,
            Features::SOFT_GROUND | Features::GROUND_PATCH,
            SOFT_PAGE | LAYERED | Features::GROUND_PATCH | Features::GROUND_STEPS,
            Features::SOFT_GROUND
                | Features::GROUND_PATCH
                | Features::VOXEL_SURFACE
                | Features::VERTEX_OCCLUSION
                | Features::TRIPLANAR
                | LAYERED,
            Features::CUBE_FACES,
            Features::CUBE_FACES | Features::VOXEL_SURFACE | Features::MASK | Features::WIND,
            Features::CUBE_FACES | Features::VERTEX_OCCLUSION | Features::TRIPLANAR,
            Features::CUBE_FACES | Features::SCATTER | Features::MASK | Features::WIND,
            Features::CUBE_FACES
                | Features::VERTEX_OCCLUSION
                | Features::SCATTER
                | Features::SCATTER_SELECTED
                | Features::WIND,
        ] {
            compose_case(&mut shaders, Entry::World, features);
            compose_case(&mut shaders, Entry::World, features | Features::MOTION);
            compose_case(&mut shaders, Entry::World, features | Features::FOG_APART);
            for held in [
                Features::HELD,
                Features::HELD | Features::MOTION,
                Features::HELD | Features::MOTION | Features::GUIDES,
            ] {
                compose_case(&mut shaders, Entry::World, features | held);
            }
            compose_case(
                &mut shaders,
                Entry::World,
                features | Features::MOTION | Features::GUIDES,
            );
            compose_case(&mut shaders, Entry::World, features | Features::RAY_SHADOWS);
            compose_case(
                &mut shaders,
                Entry::World,
                features | Features::MOTION | Features::RAY_SHADOWS,
            );
            compose_case(&mut shaders, Entry::World, features | Features::OWN_SUN);
            compose_case(
                &mut shaders,
                Entry::World,
                features | Features::MOTION | Features::GUIDES | Features::RAY_GI,
            );
            compose_case(&mut shaders, Entry::World, features | Features::RAY_DIRECT);
            compose_case(
                &mut shaders,
                Entry::World,
                features
                    | Features::MOTION
                    | Features::GUIDES
                    | Features::RAY_GI
                    | Features::RAY_DIRECT,
            );
            for target in [
                Features::default(),
                Features::HELD | Features::MOTION,
                Features::MOTION | Features::GUIDES | Features::RAY_GI | Features::RAY_DIRECT,
            ] {
                compose_case(
                    &mut shaders,
                    Entry::World,
                    features | target | Features::INDOORS,
                );
            }
            compose_case(&mut shaders, Entry::Shadow, features.caster());
            compose_case(&mut shaders, Entry::Shadow, features.map_caster());
        }
        // What reflects by rays, opaque or blended, beside each way its view
        // has its shadows and its light.
        for features in [
            Features::SCREEN_REFLECTION,
            Features::SCREEN_REFLECTION | Features::NORMAL_MAP | Features::MASK,
            Features::VOLUME | Features::SCREEN_REFLECTION,
            Features::VOLUME | Features::MASK | Features::SCREEN_REFLECTION,
            Features::VOLUME
                | Features::MASK
                | Features::BLENDED_CELLS
                | Features::SCREEN_REFLECTION,
            Features::VOLUME
                | Features::MASK
                | Features::BLENDED_CELLS
                | Features::SCREEN_REFLECTION
                | Features::ONE_SAMPLE,
            Features::GLASS_REFRACTION | Features::SCREEN_REFLECTION | Features::NORMAL_MAP,
            Features::VOLUME
                | Features::MASK
                | Features::BLENDED_CELLS
                | Features::SCREEN_REFLECTION
                | Features::GLASS_REFRACTION,
            Features::WATER,
            Features::WATER
                | Features::WATER_SCENE
                | Features::WATER_BED
                | Features::PLANE_UVS
                | Features::MORPH,
        ] {
            for target in [
                Features::default(),
                Features::MOTION,
                Features::MOTION | Features::GUIDES | Features::RAY_DIRECT,
                Features::RAY_SHADOWS,
                Features::OWN_SUN,
            ] {
                compose_case(
                    &mut shaders,
                    Entry::World,
                    features | target | Features::RAY_REFLECTION,
                );
            }
        }
        // Blended thin glass refraction, with or without screen reflections,
        // on meshes and voxel volumes.
        for features in [
            Features::GLASS_REFRACTION,
            Features::GLASS_REFRACTION | Features::NORMAL_MAP,
            Features::GLASS_REFRACTION | Features::UNLIT,
            Features::GLASS_REFRACTION | Features::SCREEN_REFLECTION | Features::NORMAL_MAP,
            Features::VOLUME
                | Features::MASK
                | Features::BLENDED_CELLS
                | Features::GLASS_REFRACTION,
            Features::VOLUME
                | Features::MASK
                | Features::BLENDED_CELLS
                | Features::GLASS_REFRACTION
                | Features::ONE_SAMPLE,
            Features::VOLUME
                | Features::MASK
                | Features::BLENDED_CELLS
                | Features::SCREEN_REFLECTION
                | Features::GLASS_REFRACTION,
        ] {
            for target in [
                Features::default(),
                Features::MOTION,
                Features::FOG_APART,
                Features::TINTED_SHADOWS,
                Features::OWN_SUN,
                Features::MOTION | Features::FOG_APART | Features::INDOORS,
            ] {
                compose_case(&mut shaders, Entry::World, features | target);
            }
        }
        // Tinted-shadow cascade casters and world receivers.
        for features in [
            Features::SHADOW_TINT,
            Features::SHADOW_TINT | Features::VOXEL_SURFACE,
            Features::SHADOW_TINT | Features::TRIPLANAR,
            Features::SHADOW_TINT | Features::STOCHASTIC_TILING,
            Features::SHADOW_TINT | Features::CUBE_FACES | Features::VOXEL_SURFACE,
            Features::SHADOW_TINT | Features::VOLUME | Features::MASK,
            Features::SHADOW_TINT | Features::VOLUME | Features::MASK | Features::STOCHASTIC_TILING,
        ] {
            compose_case(&mut shaders, Entry::Shadow, features);
        }
        for features in [
            Features::TINTED_SHADOWS,
            Features::TINTED_SHADOWS | Features::NORMAL_MAP | Features::SCREEN_REFLECTION,
            Features::TINTED_SHADOWS | Features::SCREEN_REFLECTION | Features::RAY_REFLECTION,
            Features::TINTED_SHADOWS | Features::VOLUME,
            Features::TINTED_SHADOWS | Features::VOLUME | Features::MASK | Features::BLENDED_CELLS,
        ] {
            compose_case(&mut shaders, Entry::World, features);
        }
        for entry in [
            Entry::Sky,
            Entry::CloudNoise,
            Entry::CloudWeather,
            Entry::Stars,
            Entry::Effects,
            Entry::Compose,
            Entry::AmbientOcclusion,
            Entry::Finish,
            Entry::Labels,
            Entry::Post,
            Entry::SkyLight,
            Entry::LightClusters,
            Entry::Cull,
            Entry::CullOccluders,
            Entry::DistanceField,
            Entry::WaterDepth,
            Entry::ShadowRestore,
            Entry::Precipitation,
            Entry::Particles,
            Entry::Debris,
            Entry::PowderCells,
            Entry::PowderView,
            Entry::VolumetricFog,
            Entry::FogPass,
            Entry::EyeWaterLight,
            Entry::FogRegion,
            Entry::ScatterSelect,
            Entry::ImpostorBake,
            Entry::Hiz,
            Entry::Upscale,
            Entry::RayProbe,
            Entry::RayInstances,
            Entry::RayGiComposite,
            Entry::Splats,
            Entry::SplatCards,
            Entry::SplatLight,
            Entry::SplatCaster,
            Entry::SplatBase,
            Entry::Skin,
            Entry::VolumeRays,
            Entry::OceanWaves,
            Entry::OceanFoam,
            Entry::OceanMips,
            Entry::OceanRays,
            Entry::TerrainDerive,
            Entry::TerrainBoxes,
            Entry::CubeCorners,
            Entry::ProbeTexels,
            Entry::TerrainHorizon,
            Entry::OceanUnder,
            Entry::OceanPattern,
        ] {
            compose_case(&mut shaders, entry, Features::default());
        }
        for entry in [
            Entry::RayMask,
            Entry::RayParticles,
            Entry::VolumetricFog,
            Entry::EyeWaterLight,
            Entry::PowderCells,
            Entry::PowderView,
            Entry::RayGlow,
            Entry::RayGi,
            Entry::RayDirect,
            Entry::RayReference,
        ] {
            compose_case(&mut shaders, entry, Features::RAY_TRACE);
            compose_case(&mut shaders, entry, Features::GLASS_RAYS);
        }
        // What blends into a world target sends a ray toward the sun itself.
        for (entry, features) in [
            (Entry::Effects, Features::default()),
            (Entry::Effects, Features::SUBMERGED),
            (Entry::Effects, Features::FOG_APART),
            (Entry::SplatLight, Features::default()),
            (Entry::SplatLight, Features::FOG_APART),
        ] {
            compose_case(&mut shaders, entry, features | Features::OWN_SUN);
        }
        // What is lit in a viewmodel.
        for (entry, features) in [
            (Entry::Effects, Features::default()),
            (Entry::Effects, Features::MOTION),
            (Entry::SplatLight, Features::default()),
        ] {
            compose_case(&mut shaders, entry, features | Features::HELD);
        }
        compose_case(&mut shaders, Entry::VolumeRays, Features::MASK);
        for seen_through in [false, true] {
            let features = Features::volume_edges(seen_through);
            compose_case(&mut shaders, Entry::VolumeEdges, features);
        }
        compose_case(&mut shaders, Entry::Labels, Features::ONE_SAMPLE);
        // The passes that draw into a world target with its motion target.
        for entry in [Entry::Effects, Entry::Precipitation, Entry::PowderView] {
            compose_case(&mut shaders, entry, Features::MOTION);
        }
        // What leaves the finish what it is fogged by, beside those or not.
        for entry in [
            Entry::Effects,
            Entry::PowderView,
            Entry::Splats,
            Entry::SplatLight,
        ] {
            compose_case(&mut shaders, entry, Features::FOG_APART);
            compose_case(&mut shaders, entry, Features::FOG_APART | Features::MOTION);
        }
        // The sea draws as water beside each of a world target's others.
        for features in [
            Features::WATER,
            Features::WATER | Features::MOTION,
            Features::WATER | Features::MOTION | Features::GUIDES,
            Features::WATER | Features::MOTION | Features::OWN_SUN,
            Features::WATER | Features::RAY_REFLECTION,
            Features::WATER | Features::MOTION | Features::RAY_REFLECTION,
            Features::WATER | Features::MOTION | Features::GUIDES | Features::RAY_REFLECTION,
        ] {
            compose_case(&mut shaders, Entry::OceanSurface, features);
        }
        compose_case(&mut shaders, Entry::OceanMirror, Features::RAY_REFLECTION);
        assert_eq!(Features::MOTION.caster(), Features::default());
        assert!(Features::WATER.occurs() && Features::default().occurs());
        assert!(!(Features::WATER | Features::MASK).occurs());
        assert!(!(Features::UNLIT | Features::NORMAL_MAP).occurs());
        assert!((Features::UNLIT | Features::VERTEX_TANGENTS | Features::WIND).occurs());
    }

    /// Full world, motion-world and distinct caster combinations. Composer
    /// validation is enabled by default and is the validation exercised here.
    #[test]
    #[ignore = "exhaustive shader matrix; run through .github/workflows/shaders.yml"]
    fn every_standard_feature_set_composes() {
        let cases = exhaustive_feature_cases(true);
        every_feature_case(
            |_| (),
            &cases,
            |shaders, (), case| match case {
                FeatureCase::Material(features) => {
                    compose_case(shaders, Entry::World, features);
                    compose_case(shaders, Entry::World, features | Features::MOTION);
                    compose_case(
                        shaders,
                        Entry::World,
                        features | Features::MOTION | Features::GUIDES,
                    );
                }
                FeatureCase::Caster(features) => {
                    compose_case(shaders, Entry::Shadow, features);
                }
            },
        );
    }

    const VIGNETTE: &str = r#"
#import rusty::image::{ImagePixel, effect_parameter}

fn image_effect(pixel: ImagePixel) -> vec4<f32> {
    let edge = distance(pixel.uv, vec2<f32>(0.5)) * effect_parameter(0u).x;
    return vec4<f32>(pixel.color.rgb * (1.0 - edge), pixel.color.a);
}
"#;

    #[test]
    fn an_image_effect_is_checked_against_its_own_pass() {
        check_product_shader("shaders/vignette.wgsl", VIGNETTE, &[]).unwrap();
        let broken = VIGNETTE.replace("pixel.color.a", "pixel.colour.a");
        let error = check_product_shader("shaders/vignette.wgsl", &broken, &[]).unwrap_err();
        assert!(error.contains("vignette.wgsl"), "{error}");
    }

    fn rim_shader() -> ProductShader {
        ProductShader {
            path: "shaders/rim.wgsl".to_string(),
            source: RIM.to_string(),
            keywords: Vec::new(),
        }
    }

    const RIM: &str = "#import rusty::types::Surface
#import rusty::shade::standard_shade
#import rusty::view::frame
#import rusty::material::material

fn shade(surface: Surface) -> vec4<f32> {
    let view = normalize(frame.camera.xyz - surface.world_position);
    let rim = pow(1.0 - max(dot(surface.normal, view), 0.0), 3.0);
    let shaded = standard_shade(surface);
#ifdef NORMAL_MAP
    let strength = material.parameters[0].w;
#else
    let strength = 1.0;
#endif
    return vec4<f32>(shaded.rgb + material.parameters[0].rgb * rim * strength, shaded.a);
}
";

    #[test]
    fn a_product_shader_composes_under_the_standard_features_and_its_errors_name_its_line() {
        check_product_shader("shaders/rim.wgsl", RIM, &[]).unwrap();
        let mut shaders = Shaders::new();
        let rim = shaders.product(rim_shader());
        assert_eq!(shaders.product(rim_shader()), rim, "one id for one shader");
        compose_case(
            &mut shaders,
            Entry::World,
            Features::default().with_product(rim),
        );
        compose_case(
            &mut shaders,
            Entry::World,
            Features::NORMAL_MAP.with_product(rim),
        );
        // The standard family still composes after a product module.
        shaders.compose(Entry::World, Features::NORMAL_MAP).unwrap();

        let broken = RIM.replace("pow(1.0 -", "pow(missing -");
        let error = check_product_shader("shaders/broken.wgsl", &broken, &[]).unwrap_err();
        assert!(error.contains("shaders/broken.wgsl"), "{error}");
        assert!(error.contains(":8:"), "{error}");
        let error = check_product_shader("shaders/empty.wgsl", "fn other() {}", &[]).unwrap_err();
        assert!(error.contains("shade"), "{error}");
    }

    #[test]
    #[ignore = "exhaustive shader matrix; run through .github/workflows/shaders.yml"]
    fn product_shader_composes_under_every_feature_set() {
        let cases = mesh_feature_cases(false);
        every_feature_case(
            |shaders| shaders.product(rim_shader()),
            &cases,
            |shaders, rim, case| match case {
                FeatureCase::Material(features) => {
                    compose_case(shaders, Entry::World, features.with_product(*rim));
                }
                FeatureCase::Caster(_) => unreachable!("this matrix has no caster cases"),
            },
        );
    }

    /// Writes the mesh's product data as colour (`Surface.product_data`).
    const DATA: &str = "#import rusty::types::Surface

fn shade(surface: Surface) -> vec4<f32> {
    return vec4<f32>(surface.product_data.rgb, 1.0);
}
";

    fn data_shader() -> ProductShader {
        ProductShader {
            path: "shaders/data.wgsl".to_string(),
            source: DATA.to_string(),
            keywords: Vec::new(),
        }
    }

    /// The material sets an inline mesh with product data meets, without
    /// and with the targets' features. A mesh without the stream composes
    /// the same shader, reading zero.
    fn product_data_cases(bases: &[Features]) -> Vec<Features> {
        let targets = [
            Features::default(),
            Features::MOTION,
            Features::MOTION | Features::GUIDES,
            Features::RAY_SHADOWS,
            Features::OWN_SUN,
            Features::MOTION | Features::GUIDES | Features::RAY_GI,
            Features::MOTION | Features::GUIDES | Features::RAY_GI | Features::RAY_DIRECT,
        ];
        bases
            .iter()
            .flat_map(|base| targets.iter().map(move |target| *base | *target))
            .collect()
    }

    #[test]
    fn a_product_shader_reads_product_data_with_or_without_the_stream() {
        check_product_shader("shaders/data.wgsl", DATA, &[]).unwrap();
        let mut shaders = Shaders::new();
        let data = shaders.product(data_shader());
        for features in product_data_cases(&[Features::default(), Features::MASK | Features::WIND])
        {
            assert!(
                (features | Features::PRODUCT_DATA)
                    .with_product(data)
                    .occurs(),
                "{features:?}"
            );
            compose_case(&mut shaders, Entry::World, features.with_product(data));
            compose_case(
                &mut shaders,
                Entry::World,
                (features | Features::PRODUCT_DATA).with_product(data),
            );
            compose_case(
                &mut shaders,
                Entry::Shadow,
                (features | Features::PRODUCT_DATA)
                    .with_product(data)
                    .caster(),
            );
        }
        // A water channel's data, beside its morph and bed.
        let channel = Features::WATER
            | Features::WATER_SCENE
            | Features::WATER_BED
            | Features::PLANE_UVS
            | Features::MORPH;
        for features in product_data_cases(&[channel]) {
            let features = (features | Features::PRODUCT_DATA).with_product(data);
            assert!(features.occurs(), "{features:?}");
            compose_case(&mut shaders, Entry::World, features);
        }
        assert!(
            !(Features::PRODUCT_DATA | Features::MORPH | Features::PLANE_UVS)
                .with_product(data)
                .occurs(),
            "a ground tile has none"
        );
        assert!(
            !Features::PRODUCT_DATA.occurs(),
            "only with a product shader"
        );
        assert!(!(Features::PRODUCT_DATA | Features::VERTEX_TANGENTS)
            .with_product(data)
            .occurs());
    }

    #[test]
    #[ignore = "exhaustive shader matrix; run through .github/workflows/shaders.yml"]
    fn product_data_composes_under_every_material_set_an_inline_mesh_meets() {
        let cases = product_data_cases(&[
            Features::default(),
            Features::UNLIT,
            Features::MASK,
            Features::UNLIT | Features::MASK,
            Features::NORMAL_MAP,
            Features::NORMAL_MAP | Features::STOCHASTIC_TILING,
            Features::NORMAL_MAP | Features::EMISSIVE_MAP | Features::OCCLUSION_MAP,
            Features::ORM_MAP,
            Features::TRIPLANAR | Features::NORMAL_MAP,
            Features::FLAT_SHADING,
            Features::WIND,
            Features::MASK | Features::WIND,
            Features::LAYER_WEIGHTS | Features::TERRAIN_LAYERS | Features::VOXEL_SURFACE,
            Features::WATER,
            Features::WATER | Features::WATER_SCENE,
            Features::SCATTER,
            Features::SCATTER | Features::SCATTER_SELECTED | Features::MASK,
            Features::SCATTER | Features::BILLBOARD | Features::MASK | Features::WIND,
        ]);
        every_feature_case(
            |shaders| shaders.product(data_shader()),
            &cases
                .iter()
                .map(|features| FeatureCase::Material(*features))
                .collect::<Vec<_>>(),
            |shaders, data, case| {
                let FeatureCase::Material(features) = case else {
                    unreachable!("this matrix has no caster cases")
                };
                let features = (features | Features::PRODUCT_DATA).with_product(*data);
                assert!(features.occurs(), "{features:?}");
                compose_case(shaders, Entry::World, features);
            },
        );
    }

    /// The features a voxel volume's part has that draws one material's
    /// faces by a product's shader: the material's, on each target it
    /// draws into.
    fn product_cells_cases(materials: &[Features]) -> Vec<Features> {
        let cells = Features::VOLUME | Features::VERTEX_OCCLUSION;
        let opaque = [Features::default(), Features::SCREEN_REFLECTION];
        let blended = Features::BLENDED_CELLS;
        let mut cases = Vec::new();
        for material in materials {
            for draw in opaque.into_iter().chain([
                blended,
                blended | Features::SCREEN_REFLECTION,
                blended | Features::GLASS_REFRACTION,
                blended | Features::SCREEN_REFLECTION | Features::GLASS_REFRACTION,
            ]) {
                if draw.contains(Features::SCREEN_REFLECTION) && material.contains(Features::UNLIT)
                {
                    continue;
                }
                let mut targets = vec![
                    Features::default(),
                    Features::MOTION,
                    Features::MOTION | Features::ONE_SAMPLE,
                    Features::RAY_SHADOWS,
                ];
                if draw.contains(blended) {
                    targets.push(Features::OWN_SUN);
                    targets.push(Features::MOTION | Features::OWN_SUN);
                    if !draw.contains(Features::GLASS_REFRACTION) {
                        targets.push(Features::SUBMERGED);
                    }
                    targets.push(Features::FOG_APART);
                    targets.push(Features::FOG_APART | Features::ONE_SAMPLE);
                } else {
                    targets.push(Features::MOTION | Features::GUIDES);
                    targets.push(Features::MOTION | Features::GUIDES | Features::RAY_GI);
                }
                for target in targets {
                    for early in [false, true] {
                        let features = *material | cells | draw | target;
                        cases.push(features.with(Features::EARLY_DEPTH, early));
                    }
                }
            }
        }
        cases
    }

    #[test]
    fn a_product_shader_shades_a_volumes_cells() {
        let mut shaders = Shaders::new();
        let data = shaders.product(data_shader());
        for features in product_cells_cases(&[
            Features::VOXEL_SURFACE | Features::NORMAL_MAP | Features::ORM_MAP,
            Features::TRIPLANAR | Features::NORMAL_MAP | Features::STOCHASTIC_TILING,
        ]) {
            let features = features.with_product(data);
            compose_case(&mut shaders, Entry::World, features);
            // What draws where the shader does not compose.
            compose_case(&mut shaders, Entry::World, features.standard_shade());
        }
    }

    #[test]
    fn a_product_shader_that_discards_shades_no_cells() {
        let mut shaders = Shaders::new();
        let mut id = |body: &str| {
            let source = format!("{DATA}\nfn kept(a: f32) -> f32 {{\n{body}\n    return a;\n}}\n");
            shaders.product(ProductShader {
                source,
                ..data_shader()
            })
        };
        let shades = |id| Features::VOXEL_SURFACE.with_product(id).shades_cells();
        assert!(shades(id("    // It may not discard;")));
        assert!(!shades(id("    if a < 0.5 { discard; }")));
        assert!(!Features::VOXEL_SURFACE.shades_cells());
    }

    #[test]
    #[ignore = "exhaustive shader matrix; run through .github/workflows/shaders.yml"]
    fn a_product_shader_shades_a_volumes_cells_of_every_material() {
        let maps = [
            Features::default(),
            Features::NORMAL_MAP,
            Features::OCCLUSION_MAP | Features::EMISSIVE_MAP,
            Features::NORMAL_MAP | Features::ORM_MAP | Features::EMISSIVE_MAP,
        ];
        let placed = [
            Features::default(),
            Features::VOXEL_SURFACE,
            Features::VOXEL_SURFACE | Features::TERRAIN_LAYERS,
            Features::STOCHASTIC_TILING,
            Features::TRIPLANAR,
            Features::TRIPLANAR | Features::STOCHASTIC_TILING,
        ];
        let looks = [
            Features::default(),
            Features::MASK,
            Features::FOLIAGE,
            Features::MASK | Features::FOLIAGE,
        ];
        let mut materials = vec![Features::UNLIT, Features::UNLIT | Features::VOXEL_SURFACE];
        materials.extend(placed.map(|placed| placed | Features::FLAT_SHADING));
        for maps in maps {
            for placed in placed {
                materials.extend(looks.map(|look| maps | placed | look));
            }
        }
        let cases = product_cells_cases(&materials);
        every_feature_case(
            |shaders| shaders.product(data_shader()),
            &cases
                .iter()
                .map(|features| FeatureCase::Material(*features))
                .collect::<Vec<_>>(),
            |shaders, data, case| {
                let FeatureCase::Material(features) = case else {
                    unreachable!("this matrix has no caster cases")
                };
                compose_case(shaders, Entry::World, features.with_product(*data));
            },
        );
    }

    const DISSOLVE: &str = "#import rusty::types::{Surface, Caster}
#import rusty::material::{material, product_map_a, product_sampler_a}
#import rusty::view::frame
#import rusty::shade::standard_shade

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
#ifdef BROKEN
    return missing;
#else
    return standard_shade(surface);
#endif
}

// A shadow that follows the discard.
fn cast_shadow(caster: Caster) {
#ifdef DISSOLVE
    if dissolved(caster.uv) {
        discard;
    }
#endif
}
";

    #[test]
    fn keywords_select_a_product_variant_and_a_caster_stage_composes_into_the_shadow_pass() {
        let keywords = |names: &[&str]| {
            names
                .iter()
                .map(|name| name.to_string())
                .collect::<Vec<_>>()
        };
        check_product_shader("shaders/dissolve.wgsl", DISSOLVE, &keywords(&["DISSOLVE"])).unwrap();
        check_product_shader("shaders/dissolve.wgsl", DISSOLVE, &[]).unwrap();
        let error = check_product_shader("shaders/dissolve.wgsl", DISSOLVE, &keywords(&["BROKEN"]))
            .unwrap_err();
        assert!(error.contains("shaders/dissolve.wgsl:18:"), "{error}");
        for refused in ["NORMAL_MAP", "PRODUCT_SHADER", "lower", "1ST", ""] {
            assert!(check_keyword(refused).is_err(), "{refused}");
        }

        let mut shaders = Shaders::new();
        let dissolve = shaders.product(ProductShader {
            path: "shaders/dissolve.wgsl".to_string(),
            source: DISSOLVE.to_string(),
            keywords: keywords(&["DISSOLVE"]),
        });
        let plain = shaders.product(ProductShader {
            path: "shaders/dissolve.wgsl".to_string(),
            source: DISSOLVE.to_string(),
            keywords: Vec::new(),
        });
        assert_ne!(dissolve, plain, "keywords make a separate variant");
        let features = Features::MASK.with_product(dissolve);
        assert_eq!(
            features.caster().product(),
            dissolve,
            "a caster stage keeps the product"
        );
        let rim = shaders.product(rim_shader());
        assert_eq!(
            Features::MASK.with_product(rim).caster(),
            Features::MASK,
            "no caster stage"
        );
        for (product, features) in [(dissolve, Features::MASK), (plain, Features::default())] {
            let features = features.with_product(product);
            compose_case(&mut shaders, Entry::World, features);
            compose_case(
                &mut shaders,
                Entry::World,
                features | Features::MOTION | Features::GUIDES | Features::RAY_GI,
            );
            compose_case(&mut shaders, Entry::Shadow, features.caster());
        }
        // Any legal spelling of the declaration is a caster stage; one in a
        // comment, or under a keyword not given, is not.
        let casts = |source: &str, names: &[&str]| {
            let product = Shaders::new().product(ProductShader {
                path: "shaders/dissolve.wgsl".to_string(),
                source: source.to_string(),
                keywords: keywords(names),
            });
            Features::default().with_product(product).caster().product() != 0
        };
        assert!(casts(
            &DISSOLVE.replace("fn cast_shadow(", "fn\n    cast_shadow ("),
            &[]
        ));
        assert!(!casts(
            &format!("{RIM}/*\nfn cast_shadow(caster: Caster) {{}}\n*/\n"),
            &[]
        ));
        let optional =
            DISSOLVE.replace("fn cast_shadow(", "#ifdef CASTS\nfn cast_shadow(") + "#endif\n";
        assert!(casts(&optional, &["CASTS"]));
        assert!(!casts(&optional, &[]));
        check_product_shader("shaders/dissolve.wgsl", &optional, &[]).unwrap();
    }

    #[test]
    #[ignore = "exhaustive shader matrix; run through .github/workflows/shaders.yml"]
    fn keyword_product_variants_compose_under_every_feature_set() {
        let keywords = |names: &[&str]| {
            names
                .iter()
                .map(|name| name.to_string())
                .collect::<Vec<_>>()
        };
        let cases = mesh_feature_cases(true);
        every_feature_case(
            |shaders| {
                let dissolve = shaders.product(ProductShader {
                    path: "shaders/dissolve.wgsl".to_string(),
                    source: DISSOLVE.to_string(),
                    keywords: keywords(&["DISSOLVE"]),
                });
                let plain = shaders.product(ProductShader {
                    path: "shaders/dissolve.wgsl".to_string(),
                    source: DISSOLVE.to_string(),
                    keywords: Vec::new(),
                });
                [dissolve, plain]
            },
            &cases,
            |shaders, products, case| {
                let mut compose = |entry, features| {
                    if let Err(error) = shaders.compose(entry, features) {
                        panic!("{entry:?} {features:?}: {error}");
                    }
                };
                match case {
                    FeatureCase::Material(features) => {
                        for product in products {
                            compose(Entry::World, features.with_product(*product));
                        }
                    }
                    FeatureCase::Caster(features) => {
                        for product in products {
                            compose(Entry::Shadow, features.with_product(*product).caster());
                        }
                    }
                }
            },
        );
    }

    const WAVING: &str = "#import rusty::types::{Surface, Vertex}
#import rusty::view::frame
#import rusty::material::material
#import rusty::shade::standard_shade

fn lift(vertex: Vertex) -> f32 {
    return sin(frame.time.x * material.parameters[0].x + vertex.uv.x) * vertex.color.a;
}

fn displace(vertex: Vertex) -> vec3<f32> {
    return vertex.world_position + vertex.world_normal * lift(vertex);
}

fn displace_normal(vertex: Vertex) -> vec3<f32> {
    return vertex.world_normal + vec3<f32>(cos(vertex.uv.x), 0.0, 0.0) * lift(vertex);
}

fn shade(surface: Surface) -> vec4<f32> {
    return standard_shade(surface);
}
";

    /// A reflecting material binds the view's occlusion and then the
    /// opaque scene's copies in group 2 (bindings 0 to 5).
    #[test]
    fn a_reflecting_material_binds_the_copy_after_the_occlusion() {
        let mut shaders = Shaders::new();
        for features in [
            Features::SCREEN_REFLECTION,
            Features::SCREEN_REFLECTION | Features::MASK | Features::NORMAL_MAP,
        ] {
            let module = shaders.compose(Entry::World, features).unwrap();
            let mut group_two: Vec<u32> = module
                .global_variables
                .iter()
                .filter_map(|(_, global)| {
                    global
                        .binding
                        .as_ref()
                        .filter(|binding| binding.group == 2)
                        .map(|binding| binding.binding)
                })
                .collect();
            group_two.sort_unstable();
            assert_eq!(group_two, (0..6).collect::<Vec<u32>>(), "{features:?}");
        }
    }

    /// A displace stage keeps its product in the caster pass (the shadow
    /// follows the vertices) without a caster fragment stage, and moves with
    /// time. A displaced normal alone leaves the shadow to the standard
    /// caster.
    #[test]
    fn a_displace_stage_places_vertices_in_both_passes() {
        let mut shaders = Shaders::new();
        let waving = shaders.product(ProductShader {
            path: "shaders/waving.wgsl".to_string(),
            source: WAVING.to_string(),
            keywords: Vec::new(),
        });
        let features = Features::MASK.with_product(waving);
        assert_eq!(
            features.caster().product(),
            waving,
            "kept for the shadow pass"
        );
        assert!(features.caster().moves_with_time());
        assert!(features.caster().caster_fragment(), "the mask discards");
        let plain = Features::default().with_product(waving);
        assert!(!plain.caster().caster_fragment(), "nothing to discard");
        assert!(plain.caster().moves_with_time());
        assert!(
            !Features::default().caster().moves_with_time(),
            "a standard material stands"
        );
        assert!(Features::WIND.caster().moves_with_time(), "the wind moves");
        for material in [
            Features::default(),
            Features::MASK,
            Features::MASK | Features::WIND,
        ] {
            let features = material.with_product(waving);
            compose_case(&mut shaders, Entry::World, features);
            compose_case(
                &mut shaders,
                Entry::World,
                features | Features::MOTION | Features::GUIDES | Features::RAY_GI,
            );
            compose_case(&mut shaders, Entry::Shadow, features.caster());
        }
        check_product_shader("shaders/waving.wgsl", WAVING, &[]).unwrap();
        let both = format!("{WAVING}\nfn cast_shadow(caster: Caster) {{}}\n")
            .replace("{Surface, Vertex}", "{Surface, Vertex, Caster}");
        check_product_shader("shaders/both.wgsl", &both, &[]).unwrap();
        let turning = WAVING.replace("fn displace(", "fn placed(");
        check_product_shader("shaders/turning.wgsl", &turning, &[]).unwrap();
        let turning = Shaders::new().product(ProductShader {
            path: "shaders/turning.wgsl".to_string(),
            source: turning,
            keywords: Vec::new(),
        });
        let turning = Features::default().with_product(turning);
        assert!(turning.defs().contains_key("PRODUCT_DISPLACES_NORMAL"));
        assert_eq!(turning.caster().product(), 0, "a normal casts nothing");
        assert!(!turning.moves_with_time());
        for reserved in [
            "PRODUCT_CASTS",
            "PRODUCT_DISPLACES",
            "PRODUCT_DISPLACES_NORMAL",
        ] {
            assert!(check_keyword(reserved).is_err(), "{reserved} is reserved");
        }
    }

    #[test]
    fn cull_entry_has_no_atomics() {
        fn block_matches(block: &naga::Block, pred: &impl Fn(&naga::Statement) -> bool) -> bool {
            for stmt in block.iter() {
                if pred(stmt) {
                    return true;
                }
                match stmt {
                    naga::Statement::Block(inner) if block_matches(inner, pred) => return true,
                    naga::Statement::If { accept, reject, .. }
                        if block_matches(accept, pred) || block_matches(reject, pred) =>
                    {
                        return true;
                    }
                    naga::Statement::Switch { cases, .. }
                        if cases.iter().any(|case| block_matches(&case.body, pred)) =>
                    {
                        return true;
                    }
                    naga::Statement::Loop {
                        body, continuing, ..
                    } if block_matches(body, pred) || block_matches(continuing, pred) => {
                        return true;
                    }
                    _ => {}
                }
            }
            false
        }
        let is_atomic = |stmt: &naga::Statement| matches!(stmt, naga::Statement::Atomic { .. });
        let is_barrier = |stmt: &naga::Statement| {
            matches!(
                stmt,
                naga::Statement::ControlBarrier(_)
                    | naga::Statement::MemoryBarrier(_)
                    | naga::Statement::WorkGroupUniformLoad { .. }
            )
        };

        let mut shaders = Shaders::new();
        let module = shaders
            .compose(Entry::Cull, Features::default())
            .expect("Entry::Cull composes");
        for (_, ty) in module.types.iter() {
            assert!(
                !matches!(ty.inner, naga::TypeInner::Atomic(_)),
                "Entry::Cull must not declare any atomic type"
            );
        }
        for (_, func) in module.functions.iter() {
            assert!(
                !block_matches(&func.body, &is_atomic),
                "Entry::Cull helper {:?} must not emit atomic statements",
                func.name
            );
            assert!(
                !block_matches(&func.body, &is_barrier),
                "Entry::Cull helper {:?} must not emit barrier statements",
                func.name
            );
        }
        let mut checked_cull_eps = 0;
        for ep in &module.entry_points {
            assert!(
                !block_matches(&ep.function.body, &is_atomic),
                "Entry::Cull entry point {} must not emit atomic statements",
                ep.name
            );
            if matches!(ep.name.as_str(), "cs_cull" | "cs_cull_occluded") {
                checked_cull_eps += 1;
                assert!(
                    !block_matches(&ep.function.body, &is_barrier),
                    "Entry::Cull entry point {} must not emit workgroup barriers",
                    ep.name
                );
            }
        }
        assert_eq!(
            checked_cull_eps, 2,
            "expected both cs_cull and cs_cull_occluded entry points"
        );
    }

    #[test]
    #[ignore = "exhaustive shader matrix; run through .github/workflows/shaders.yml"]
    fn displace_product_shader_composes_under_every_feature_set() {
        let cases = mesh_feature_cases(true);
        every_feature_case(
            |shaders| {
                shaders.product(ProductShader {
                    path: "shaders/waving.wgsl".to_string(),
                    source: WAVING.to_string(),
                    keywords: Vec::new(),
                })
            },
            &cases,
            |shaders, waving, case| match case {
                FeatureCase::Material(features) => {
                    compose_case(shaders, Entry::World, features.with_product(*waving));
                }
                FeatureCase::Caster(features) => {
                    compose_case(
                        shaders,
                        Entry::Shadow,
                        features.with_product(*waving).caster(),
                    );
                }
            },
        );
    }
}
