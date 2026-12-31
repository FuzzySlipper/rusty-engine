//! Bind group layouts and the render pipelines: per target colour format
//! (offscreen RGBA8 sRGB, and whatever a surface uses), the sky and a world
//! pipeline per material feature set and pass; depth-only shadow casters per
//! caster feature set and culling, and the ambient occlusion pre-pass's
//! depth-only pipelines per caster feature set and world pass (the caster
//! shaders with the world pass's culling). Pipelines are made when a material
//! is defined and when a part brings a new feature set and pass
//! (`Variants`); a target set, the casters and the pre-pass make every known
//! one when they first draw. Never while drawing.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::batch::Pass;
use crate::depth;
use crate::frame::ViewLayer;
use crate::ids::IdMap;
use crate::motion::MotionWrite;
use crate::shaders::{Entry, Features, Shaders};
use crate::target::{ColorTarget, DEPTH_FORMAT};
use crate::texel_runs::layout_entries;
use crate::volume_edges::{EdgesLayouts, EdgesPipelines};
use crate::volume_faces::{FacesLayouts, KeepingLayouts};

/// Interleaved position (3), normal (3), uv (2), linear RGBA colour (4;
/// white unless a static mesh supplies vertex colours).
pub const VERTEX_FLOATS: usize = 12;

/// The optional second stream (`GpuMesh::extra`): tangent (4), uv1 (2).
pub const EXTRA_VERTEX_FLOATS: usize = 6;

/// A morphing mesh's second stream instead (`GpuMesh::morph`): height
/// change, target normal x and z.
pub const MORPH_VERTEX_FLOATS: usize = 3;

pub(crate) const MESH_ATTRIBUTES: [wgpu::VertexAttribute; 4] =
    wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2, 3 => Float32x4];
const EXTRA_ATTRIBUTES: [wgpu::VertexAttribute; 2] =
    wgpu::vertex_attr_array![4 => Float32x4, 5 => Float32x2];
const MORPH_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![6 => Float32x3];
/// An inline mesh's or a water channel's product data
/// (`GpuMesh::product_data`), at `PRODUCT_DATA_SLOT`.
const PRODUCT_DATA_ATTRIBUTES: [wgpu::VertexAttribute; 1] =
    wgpu::vertex_attr_array![8 => Float32x4];
/// A water channel's bed depth and its morph change (`GpuMesh::water_bed`),
/// at `WATER_BED_SLOT`.
const WATER_BED_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![13 => Float32x2];
/// A layered mesh's terrain layer weights (`GpuMesh::layer_weights`):
/// sixteen unorm8 per vertex.
const LAYER_WEIGHT_ATTRIBUTES: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
    9 => Unorm8x4, 10 => Unorm8x4, 11 => Unorm8x4, 12 => Unorm8x4
];
/// The vertex buffer slot of the layer weights: after the interleaved
/// stream, the second and the previous vertices, which a layered mesh never
/// has (`GpuMesh::previous_slot`), so slots the pipeline does not read are
/// left empty rather than numbered by what the mesh binds.
pub(crate) const LAYER_WEIGHTS_SLOT: u32 = 3;
/// The vertex buffer slots of the product data and a water channel's bed,
/// after the layer weights: a water channel morphs and may carry product
/// data, so neither shares the second stream's slot.
pub(crate) const PRODUCT_DATA_SLOT: u32 = 4;
pub(crate) const WATER_BED_SLOT: u32 = 5;
/// The previous frame's skinned vertices (`GpuMesh::bind_streams`):
/// interleaved as the first stream, of which only the position is read.
const PREVIOUS_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![7 => Float32x3];

/// The vertex streams a mesh with `features` binds: the interleaved one,
/// then its tangents (VERTEX_TANGENTS) or its morph targets (MORPH), then,
/// writing motion (MOTION), a skinned mesh's previous vertices (SKINNED), a
/// layered mesh's weights (LAYER_WEIGHTS) at `LAYER_WEIGHTS_SLOT`, its
/// product data (PRODUCT_DATA) at `PRODUCT_DATA_SLOT` and a water channel's
/// bed (WATER_BED) at `WATER_BED_SLOT` (`GpuMesh::bind_streams`). The
/// shadow and pre-pass pipelines take tangents never, nor product data,
/// weights or a bed, which casters drop. A heightfield page's parts
/// (TERRAIN_PAGE), a mesh of cubes' (CUBE_FACES) and the patches of marked
/// ground (GROUND_PATCH) bind none.
pub(crate) fn mesh_buffers(
    features: Features,
    tangents: bool,
) -> Vec<Option<wgpu::VertexBufferLayout<'static>>> {
    if features.contains(Features::TERRAIN_PAGE)
        || features.contains(Features::CUBE_FACES)
        || features.contains(Features::GROUND_PATCH)
    {
        return Vec::new();
    }
    let mut buffers = vec![Some(wgpu::VertexBufferLayout {
        array_stride: (VERTEX_FLOATS * 4) as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &MESH_ATTRIBUTES,
    })];
    if tangents && features.contains(Features::VERTEX_TANGENTS) {
        buffers.push(Some(wgpu::VertexBufferLayout {
            array_stride: (EXTRA_VERTEX_FLOATS * 4) as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &EXTRA_ATTRIBUTES,
        }));
    } else if features.contains(Features::MORPH) {
        buffers.push(Some(wgpu::VertexBufferLayout {
            array_stride: (MORPH_VERTEX_FLOATS * 4) as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &MORPH_ATTRIBUTES,
        }));
    }
    if features.contains(Features::SKINNED | Features::MOTION) {
        buffers.push(Some(wgpu::VertexBufferLayout {
            array_stride: (VERTEX_FLOATS * 4) as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &PREVIOUS_ATTRIBUTES,
        }));
    }
    if features.contains(Features::LAYER_WEIGHTS) {
        buffers.resize(LAYER_WEIGHTS_SLOT as usize, None);
        buffers.push(Some(wgpu::VertexBufferLayout {
            array_stride: render_model::LAYER_WEIGHTS_PER_VERTEX as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &LAYER_WEIGHT_ATTRIBUTES,
        }));
    }
    if features.contains(Features::PRODUCT_DATA) {
        buffers.resize(PRODUCT_DATA_SLOT as usize, None);
        buffers.push(Some(wgpu::VertexBufferLayout {
            array_stride: 16,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &PRODUCT_DATA_ATTRIBUTES,
        }));
    }
    if features.contains(Features::WATER_BED) {
        buffers.resize(WATER_BED_SLOT as usize, None);
        buffers.push(Some(wgpu::VertexBufferLayout {
            array_stride: 8,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &WATER_BED_ATTRIBUTES,
        }));
    }
    buffers
}

/// `targets` with its guide targets written, when `write` (the opaque world
/// pass, or the world viewport's clear, beside guide targets,
/// `ColorTarget::guides`): they are its last three.
pub(crate) fn guided(
    mut targets: Vec<Option<wgpu::ColorTargetState>>,
    write: bool,
) -> Vec<Option<wgpu::ColorTargetState>> {
    if write {
        let first = targets.len() - crate::motion::GUIDE_FORMATS.len();
        for target in targets[first..].iter_mut().flatten() {
            target.write_mask = wgpu::ColorWrites::ALL;
        }
    }
    targets
}

/// A standard-family module, which always composes.
pub(crate) fn standard(module: Result<wgpu::ShaderModule, String>) -> wgpu::ShaderModule {
    module.unwrap_or_else(|error| panic!("{error}"))
}

pub(crate) struct Layouts {
    pub frame: wgpu::BindGroupLayout,
    /// The frame's for what reads the marks in the ground where it shades
    /// (`reads_marks`): the terrain pages in place of the fog's grid, which
    /// opaque ground does not read, so that a world pass stays within the
    /// textures WebGPU guarantees (`decals::WORLD_SAMPLED_TEXTURES`).
    pub frame_marks: wgpu::BindGroupLayout,
    /// Group 3 of what reads those marks and blends: the fog's grid, in place
    /// of the decals.
    pub ground_fog: wgpu::BindGroupLayout,
    pub material: wgpu::BindGroupLayout,
    pub sky: wgpu::BindGroupLayout,
    /// A moon's texture (`sky.wgsl` `moon_texture`).
    pub moon: wgpu::BindGroupLayout,
    /// Shadow caster pass: parts, instances, shadow views.
    pub casters: wgpu::BindGroupLayout,
    /// Shadow caster pass: the layer index (dynamic offset).
    pub shadow_layer: wgpu::BindGroupLayout,
    /// What world, caster and pre-pass pipelines are made with, here and
    /// on the workers making a product shader's (`variants.rs`).
    pub variant_layouts: VariantLayouts,
    /// Group 1 of a voxel volume's pipelines, in place of a material
    /// (`volumes.rs`).
    pub volumes: wgpu::BindGroupLayout,
    /// Group 4 of the world pipelines that trace the sun's shadows
    /// (`RAY_SHADOWS`, `ray_scene.rs`); none on a device without ray
    /// queries.
    pub ray: Option<wgpu::BindGroupLayout>,
    /// Group 2 of a reflecting opaque material's pipelines
    /// (`SCREEN_REFLECTION`, `water.rs`): the view's occlusion and the
    /// opaque scene's copies; none on a device that cannot bind them.
    pub reflect: Option<wgpu::BindGroupLayout>,
    /// Group 2 of the pipelines of voxel volumes, whose faces the view keeps
    /// (`volume_faces.rs`).
    pub volume_faces: FacesLayouts,
    /// The groups of what keeps those faces.
    pub volume_keeping: KeepingLayouts,
    /// What finds the edges of those a multisampled view sees, by whether rays
    /// go through some of them (`volume_edges.rs`), as they are needed.
    pub(crate) volume_edges: HashMap<bool, EdgesPipelines>,
    /// The same of the draws of a volume's faces that a product shader
    /// shades (`Features::is_material_cells`): theirs has what finds a cell
    /// of the volume too. None on a device that cannot bind it all.
    pub material_cells: Option<FacesLayouts>,
    sky_pipeline: wgpu::PipelineLayout,
    /// The volumetric clouds (`cloudscape.wgsl` group 2).
    pub cloud_scape: wgpu::BindGroupLayout,
    /// Group 3 of their march, resolve and composite.
    pub cloud_views: crate::clouds::ViewLayouts,
    cloud_composite_pipeline: wgpu::PipelineLayout,
    cloud_relit_pipeline: wgpu::PipelineLayout,
    /// The sun pass over the background: the frame only.
    sun_pipeline: wgpu::PipelineLayout,
    moon_pipeline: wgpu::PipelineLayout,
    /// The star field (`stars.rs`): its parameters and band in group 1.
    pub stars: wgpu::BindGroupLayout,
    stars_pipeline: wgpu::PipelineLayout,
    stars_shader: wgpu::ShaderModule,
    /// The sun's disc and halo at their radiance into a bloom chain's glow
    /// (`fs_sun_glow`, `post.rs` `Chain::glow`): under no clouds, the flat
    /// layer, and the raymarched clouds, by `SkyClouds::index`.
    pub sun_glow: [wgpu::RenderPipeline; 3],
    pub shaders: Shaders,
    sky_shader: wgpu::ShaderModule,
    /// The world entry compiled per feature set in use.
    pub(crate) world_shaders: HashMap<Features, wgpu::ShaderModule>,
    /// The caster entry per caster feature set (`Features::caster`).
    pub(crate) shadow_shaders: HashMap<Features, wgpu::ShaderModule>,
    /// Whether `frame` and `frame_marks` bind `sun_tint_maps` at
    /// `SUN_TINT_BINDING` (devices with >= 17 sampled textures per stage).
    pub tinted_shadows: bool,
    pub shadow: ShadowPipelines,
    /// Tinted-shadow cascade caster pipelines (`SHADOW_TINT`, multiplicative
    /// blend into `SUN_TINT_FORMAT` with read-only depth testing).
    pub shadow_tint: ShadowTintPipelines,
    /// Clears one shadow tile's depth to the far plane within its viewport.
    pub shadow_clear: wgpu::RenderPipeline,
    /// Clears one cascade sun-tint tile or stale rect back to white.
    pub tint_clear: wgpu::RenderPipeline,
    /// Restores a shadow tile's static casters' depth from the static cache
    /// (`shadow_restore.wgsl`), and its cache binding.
    pub shadow_restore: wgpu::RenderPipeline,
    pub shadow_restore_layout: wgpu::BindGroupLayout,
    pub prepass: PrepassPipelines,
    /// Group 2 of the world pipelines: a view's ambient occlusion.
    pub ambient_occlusion: wgpu::BindGroupLayout,
    /// Group 3 of the world pipelines: the decals (`decals.rs`).
    pub decals: wgpu::BindGroupLayout,
    /// Of product shaders that did not compose where a frame drew with them
    /// (`Renderer::take_late_issues`).
    pub shader_errors: Vec<String>,
    pub variants: Variants,
}

/// The (features, pass) pairs parts draw with, noted as parts are derived,
/// the view layers their parts are on (`ViewLayer::bit`), and whether a
/// part that may cast a shadow draws the pair (`Variants::CASTS`). A world
/// pipeline set holds every known pair of the layers drawn into it, the
/// casters every pair a part may cast with, and the pre-pass every pair a
/// part of the world draws, once they draw, so a frame never searches its
/// lists for pipelines.
#[derive(Default)]
pub(crate) struct Variants {
    pub(crate) known: BTreeMap<(Features, Pass), u8>,
    /// Shadow casters have drawn.
    pub casters: bool,
    /// Samples per pixel a pre-pass of every opaque part has drawn at
    /// (`Layouts::start_prepass`): the ambient occlusion's and the traced sun
    /// shadows' at one, the traced direct light's as its view does.
    pub prepass_samples: BTreeSet<u32>,
    /// Samples per pixel the views' occluder depth draws at: the named
    /// targets' (`Renderer::name_targets`), and what a reading's has drawn at
    /// (`Layouts::prepare_occluder`).
    pub occluder_samples: BTreeSet<u32>,
}

impl Variants {
    /// Beside a pair's layer bits: a part that may cast a shadow draws it
    /// (its node casts, its material does, and its layer has a shadow
    /// pass), so the pair has a caster pipeline once casters draw.
    pub(crate) const CASTS: u8 = 1 << 7;

    /// What a part on `layer` that may cast or not (`casts`) notes with a
    /// pair (`Layouts::note_variant`).
    fn noting(layer: ViewLayer, casts: bool) -> u8 {
        layer.bit() | if casts { Self::CASTS } else { 0 }
    }

    /// Whether such a part has drawn `features` in `pass`.
    pub(crate) fn noted(
        &self,
        features: Features,
        pass: Pass,
        layer: ViewLayer,
        casts: bool,
    ) -> bool {
        let noting = Self::noting(layer, casts);
        (self.known.get(&(features, pass))).is_some_and(|noted| noted & noting == noting)
    }

    /// Samples per pixel the depth of an opaque world part of `features` is
    /// drawn at: every such part's in the pre-passes, but for a volume's
    /// draws of its product shaders' cells, whose depth its own part has;
    /// what occludes in the occluder depth too.
    pub(crate) fn depth_samples(&self, features: Features) -> BTreeSet<u32> {
        let mut samples = self.prepass_samples.clone();
        if crate::frame::occludes(features) {
            samples.extend(&self.occluder_samples);
        }
        samples
    }
}

/// What a view's background draws, in this order, each with a pipeline of its
/// own (`Layouts::background`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Background {
    Sky,
    /// The star field's band and stars added over the panorama
    /// (`stars.wgsl`).
    StarBand,
    Stars,
    /// The sun and the moons added over them.
    Sun,
    Moon,
    /// The cloud layer blended over all that, and the raymarched clouds'
    /// reduced target likewise (`fs_clouds_composite`).
    Clouds,
    MarchedClouds,
}

/// One target format's pipelines: the background's, and a world pipeline per
/// feature set and pass, created as materials need them.
pub(crate) struct Pipelines {
    pub target: ColorTarget,
    /// By [`Background`], each made as a view first draws it: a driver that
    /// has compiled none of them takes a quarter of a second over all, and
    /// the world's own targets have no background (#12660).
    background: [Option<wgpu::RenderPipeline>; 7],
    /// On a world target with a motion target: the sky's motion where the
    /// world leaves it open (`sky.wgsl` `fs_sky_motion`), through no
    /// clouds, the flat layer or the raymarched clouds (`SkyClouds::index`),
    /// and through those two in a frame whose lights within the clouds are
    /// not the last one's, each made as a view first draws the clouds
    /// (`Layouts::prepare_sky_motion`).
    sky_motion: [Option<wgpu::RenderPipeline>; 5],
    pub(crate) world: IdMap<(Features, Pass), wgpu::RenderPipeline>,
    /// The depth of the variants in `world` that draw it first
    /// (`depth_first`).
    pub(crate) cut_out: IdMap<(Features, Pass), wgpu::RenderPipeline>,
    /// What keeps the faces of the voxel volumes in `world` that read them
    /// (`reads_faces`).
    pub(crate) faces: IdMap<(Features, Pass), wgpu::RenderPipeline>,
    /// What draws the faces of those in `world` that reflect the scene.
    reflections: IdMap<(Features, Pass), wgpu::RenderPipeline>,
    /// What draws the edges of those in `world` and in `reflections`
    /// (`edges_apart`).
    edges: IdMap<(Features, Pass), wgpu::RenderPipeline>,
    reflected_edges: IdMap<(Features, Pass), wgpu::RenderPipeline>,
    /// Those of all these that a worker made without the ray of their
    /// reflection for now (`Layouts::mirror_work`), and whether one is asked
    /// for those with it.
    pub(crate) unmirrored: BTreeMap<(Features, Pass), bool>,
    /// The view layers whose passes draw into this target
    /// (`ViewLayer::bit`): it holds every known variant of their parts,
    /// and of no other layer's.
    pub layers: u8,
}

/// Whether the selected copies `features` draws in `pass` are cut out by
/// their alpha: leaves and cards, many of them one behind another. They draw
/// on a colour target twice, their depth and then, where that is the
/// nearest, their light (`Pipelines::cut_out`), so a leaf behind others is
/// not lit. What writes a depth of its own is lit before the depth is known,
/// a billboard finds what it covers and a product's shader may settle its
/// alpha as it lights, and the offline reference keeps surfaces: these draw
/// once.
pub(crate) fn depth_first(target: ColorTarget, features: Features, pass: Pass) -> bool {
    features.contains(Features::SCATTER_SELECTED)
        && (features.contains(Features::MASK) || features.contains(Features::IMPOSTOR))
        && !features.contains(Features::IMPOSTOR_DEPTH)
        && !features.contains(Features::BILLBOARD)
        && features.product() == 0
        && !pass.blends()
        && !target.reference
}

/// Whether `features` draws what of a voxel volume draws for no one material:
/// every face but those that draws of their own shade
/// (`Features::is_material_cells`).
pub(crate) fn is_volume(features: Features) -> bool {
    features.contains(Features::VOLUME) && !features.is_material_cells()
}

/// Whether a view into `target` keeps the faces it sees of a voxel volume
/// before it draws `features` of it (`volume_faces.rs`): every one but the
/// offline reference, whose samples are rays of their own.
pub(crate) fn reads_faces(target: ColorTarget, features: Features) -> bool {
    features.contains(Features::VOLUME) && !target.reference
}

/// Whether what `features` draws keeps them.
pub(crate) fn keeps_faces(target: ColorTarget, features: Features) -> bool {
    is_volume(features) && reads_faces(target, features)
}

/// Whether what `features` draws in `pass` on `target` reflects the opaque
/// scene, and so draws after the rest of it, over a copy (`water.rs`): a
/// material that asks for it, while the target's reflections are on. An opaque
/// one does not under ray-traced indirect light, whose rays bring the
/// reflection.
pub(crate) fn reflects(target: ColorTarget, features: Features, pass: Pass) -> bool {
    features.contains(Features::SCREEN_REFLECTION)
        && target.screen_reflections
        && (pass.blends() || (!target.ray_gi && !features.contains(Features::SCATTER_SELECTED)))
}

/// Whether what the samples of a pixel see besides the surface its own ray met
/// draws apart, of what `features` draws in `pass` on `target`: the opaque
/// faces of a voxel volume in a view of several (`volume_edges.rs`).
pub(crate) fn edges_apart(target: ColorTarget, features: Features, pass: Pass) -> bool {
    reads_faces(target, features) && target.samples > 1 && !pass.blends()
}

/// What of a surface a world pipeline draws.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Drawn {
    /// Its light; of a `depth_first` one, where its depth stands already.
    Light,
    /// The depth of a `depth_first` one, and nothing on any other target.
    Depth,
    /// The faces of an opaque one that `reads_faces`, on their own target.
    Faces,
    /// Those of a voxel volume's that reflect the scene (`reflects`), after
    /// the rest of it, which is its light.
    Reflection,
    /// What samples see besides, of its light and of its reflection
    /// (`edges_apart`).
    Edges,
    ReflectedEdges,
}

impl Drawn {
    /// What `features` draws in `pass` on `target`, a pipeline each.
    pub fn all(target: ColorTarget, features: Features, pass: Pass) -> impl Iterator<Item = Self> {
        let reflected = is_volume(features) && !pass.blends() && reflects(target, features, pass);
        let edges = edges_apart(target, features, pass);
        [
            Some(Self::Light),
            depth_first(target, features, pass).then_some(Self::Depth),
            (keeps_faces(target, features) && !pass.blends()).then_some(Self::Faces),
            reflected.then_some(Self::Reflection),
            edges.then_some(Self::Edges),
            (edges && reflected).then_some(Self::ReflectedEdges),
        ]
        .into_iter()
        .flatten()
    }
}

impl Pipelines {
    /// A target's set, before any pipeline is made.
    pub fn new(target: ColorTarget) -> Self {
        Self {
            target,
            background: Default::default(),
            sky_motion: Default::default(),
            world: IdMap::default(),
            cut_out: IdMap::default(),
            faces: IdMap::default(),
            reflections: IdMap::default(),
            edges: IdMap::default(),
            reflected_edges: IdMap::default(),
            unmirrored: BTreeMap::new(),
            layers: 0,
        }
    }

    /// Whether a view's background has drawn into this target.
    pub fn has_background(&self) -> bool {
        self.background.iter().any(Option::is_some)
    }

    pub fn background_made(&self, part: Background) -> bool {
        self.background[part as usize].is_some()
    }

    pub fn keep_background(&mut self, part: Background, pipeline: wgpu::RenderPipeline) {
        self.background[part as usize].get_or_insert(pipeline);
    }

    /// Whether parts draw `features` in `pass` into this target: the
    /// submerged layer takes blended parts alone, and no water, and the target
    /// of what distance fog takes apart blended parts alone. The offline
    /// reference lights the surface a product shader is handed, which a
    /// voxel volume's own draw gives of all its faces.
    pub fn takes(&self, features: Features, pass: Pass) -> bool {
        (!self.target.submerged || (pass.blends() && !features.contains(Features::WATER)))
            && (!self.target.fog_apart || pass.blends())
            && !(self.target.reference && features.is_material_cells())
    }

    /// A pipeline `Layouts::prepare` made before the pass was encoded.
    pub fn get(&self, pass: Pass, features: Features) -> &wgpu::RenderPipeline {
        &self.world[&(features, pass)]
    }

    /// The same, where it may not be made.
    pub fn found(&self, pass: Pass, features: Features) -> Option<&wgpu::RenderPipeline> {
        self.world.get(&(features, pass))
    }

    /// The pipeline that draws what of `features` reflects the scene: all of
    /// it, or some of a voxel volume's faces.
    pub fn reflection(&self, pass: Pass, features: Features) -> &wgpu::RenderPipeline {
        match is_volume(features) {
            true => &self.reflections[&(features, pass)],
            false => self.get(pass, features),
        }
    }

    /// The pipeline that draws the edges of what [`Self::get`]'s or, as a
    /// `reflection`, [`Self::reflection`]'s does.
    pub fn edges(&self, pass: Pass, features: Features, reflection: bool) -> &wgpu::RenderPipeline {
        match reflection && is_volume(features) {
            true => &self.reflected_edges[&(features, pass)],
            false => &self.edges[&(features, pass)],
        }
    }

    /// Where the pipelines that draw `drawn` are held.
    pub fn held(&mut self, drawn: Drawn) -> &mut IdMap<(Features, Pass), wgpu::RenderPipeline> {
        match drawn {
            Drawn::Light => &mut self.world,
            Drawn::Depth => &mut self.cut_out,
            Drawn::Faces => &mut self.faces,
            Drawn::Reflection => &mut self.reflections,
            Drawn::Edges => &mut self.edges,
            Drawn::ReflectedEdges => &mut self.reflected_edges,
        }
    }

    /// The sky's motion through `clouds` (`SkyClouds::index`), once
    /// `Layouts::prepare_sky_motion` made it; `relit` where the lights within
    /// them are not the last frame's.
    pub fn sky_motion(&self, clouds: usize, relit: bool) -> Option<&wgpu::RenderPipeline> {
        self.sky_motion[if relit { clouds + 2 } else { clouds }].as_ref()
    }
}

/// The caster pass's slope-scaled depth bias, in depth per unit of the
/// face's depth slope: as far as a 3×3 filter's outer texels lie from the
/// point it looks up.
pub(crate) const CASTER_SLOPE_BIAS: f32 = 1.5;
/// The bias of a part that casts from its back faces alone, which lie behind
/// the surfaces they could shade.
const BACK_FACE_SLOPE_BIAS: f32 = 1.0;

/// Which faces a part casts from into a shadow layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CastFaces {
    /// Both, into a sun's or a lamp's layer: from its back faces alone,
    /// light comes in under a slab just off the floor and along the foot of a
    /// wall, where the back face lies behind what it should shade.
    Both,
    /// Those away from the light if it is single-sided, into a sky's layer,
    /// whose filter reaches several texels to the side, where a slope's or a
    /// wall's own front faces would shade it
    /// (`rusty::lighting::sky_visibility`).
    Back,
    /// Those toward the light, through a lamp's near view (`shadows.rs`): a
    /// lamp sees the shell of the lantern it is in from the back.
    Toward,
}

/// Face culling and slope-bias mode of a depth-only caster pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct CasterCull {
    pub cull: Option<wgpu::Face>,
    /// True only for `CastFaces::Back` (sky shadows, rendering faces away from
    /// the light), which uses the gentler `BACK_FACE_SLOPE_BIAS`. Both
    /// double-sided (`CastFaces::Both`) and front-face (`CastFaces::Toward`)
    /// casters use full `CASTER_SLOPE_BIAS`.
    pub back_faces_only: bool,
}

/// Depth-only caster pipelines by caster features and face culling.
#[derive(Default)]
pub(crate) struct ShadowPipelines {
    pub(crate) pipelines: IdMap<(Features, CasterCull), wgpu::RenderPipeline>,
}

impl ShadowPipelines {
    /// The faces a part of `pass` with `features` that casts from `faces`
    /// leaves out. Caster lists only hold the opaque passes. A voxel volume
    /// leaves none out: they are its box's, and its shader finds the cells'.
    pub(crate) fn cull(pass: Pass, features: Features, faces: CastFaces) -> CasterCull {
        let mirrored = matches!(pass, Pass::OpaqueMirrored | Pass::BlendMirrored);
        let double_sided = matches!(pass, Pass::OpaqueDoubleSided | Pass::BlendDoubleSided);
        let none = CasterCull {
            cull: None,
            back_faces_only: false,
        };
        match faces {
            _ if features.contains(Features::VOLUME) => none,
            CastFaces::Both => none,
            CastFaces::Back if double_sided => none,
            CastFaces::Back if mirrored => CasterCull {
                cull: Some(wgpu::Face::Back),
                back_faces_only: true,
            },
            CastFaces::Back => CasterCull {
                cull: Some(wgpu::Face::Front),
                back_faces_only: true,
            },
            CastFaces::Toward if mirrored => CasterCull {
                cull: Some(wgpu::Face::Front),
                back_faces_only: false,
            },
            CastFaces::Toward => CasterCull {
                cull: Some(wgpu::Face::Back),
                back_faces_only: false,
            },
        }
    }

    /// What `cull` answers for the parts of `pass` with `features`, whichever
    /// faces they cast from. Through a near view, one casts from its front
    /// faces or, mirrored, its back ones, a double-sided part too; closed
    /// single-sided opaque cube casters also cast from `CastFaces::Toward`
    /// into sun and lamp layers.
    pub(crate) fn culls(pass: Pass, features: Features) -> impl Iterator<Item = CasterCull> {
        let both = Self::cull(pass, features, CastFaces::Both);
        let away = Self::cull(pass, features, CastFaces::Back);
        let toward = Self::cull(pass, features, CastFaces::Toward);
        let near = crate::batch::casts_near(features) && !features.contains(Features::VOLUME);
        let closed_opaque = !matches!(pass, Pass::OpaqueDoubleSided | Pass::BlendDoubleSided)
            && !features.contains(Features::MASK)
            && !features.contains(Features::WIND)
            && !features.contains(Features::VOLUME)
            && features.product() == 0;
        let want_away = away != both;
        let want_toward = (near || closed_opaque) && toward != both && toward != away;
        [
            Some(both),
            want_away.then_some(away),
            want_toward.then_some(toward),
        ]
        .into_iter()
        .flatten()
    }

    /// A pipeline `Layouts::prepare_caster` made before the pass was encoded.
    pub fn get(&self, pass: Pass, features: Features, faces: CastFaces) -> &wgpu::RenderPipeline {
        &self.pipelines[&(features.map_caster(), Self::cull(pass, features, faces))]
    }
}

/// Tinted-shadow cascade caster pipelines by caster features and face culling.
#[derive(Default)]
pub(crate) struct ShadowTintPipelines {
    pub(crate) pipelines: IdMap<(Features, Option<wgpu::Face>), wgpu::RenderPipeline>,
}

impl ShadowTintPipelines {
    /// Face culling for tinted glass casters: single-sided meshes keep their
    /// sun-facing front faces (`Back`, or `Front` when mirrored) so closed
    /// glass boxes tint once, while double-sided quads and voxel volumes keep
    /// `None`.
    pub(crate) fn cull(pass: Pass, features: Features) -> Option<wgpu::Face> {
        if features.contains(Features::VOLUME) {
            return None;
        }
        match pass {
            Pass::OpaqueMirrored | Pass::BlendMirrored => Some(wgpu::Face::Front),
            Pass::OpaqueDoubleSided | Pass::BlendDoubleSided | Pass::Lines => None,
            Pass::Opaque | Pass::Blend => Some(wgpu::Face::Back),
        }
    }

    pub fn get(&self, pass: Pass, features: Features) -> &wgpu::RenderPipeline {
        let features = (features | Features::SHADOW_TINT).map_caster();
        &self.pipelines[&(features, Self::cull(pass, features))]
    }
}

/// The depth pre-passes: the caster shaders drawing a view's
/// opaque batches depth-only with the world pass's culling and winding.
#[derive(Default)]
pub(crate) struct PrepassPipelines {
    /// By caster features, pass and samples per pixel.
    pub(crate) pipelines: IdMap<(Features, Pass, u32), wgpu::RenderPipeline>,
}

impl PrepassPipelines {
    /// A pipeline at `samples` per pixel, made before the pass was encoded
    /// (`Layouts::start_prepass`, `Layouts::prepare_occluder`).
    pub fn sampled(&self, pass: Pass, features: Features, samples: u32) -> &wgpu::RenderPipeline {
        &self.pipelines[&(features.caster(), pass, samples)]
    }

    /// The same, where it may not be made.
    pub fn found(
        &self,
        pass: Pass,
        features: Features,
        samples: u32,
    ) -> Option<&wgpu::RenderPipeline> {
        self.pipelines.get(&(features.caster(), pass, samples))
    }
}

fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

/// The heightfield tiles' single page texture (`terrain_pages.rs`), and the
/// marks in the ground (`ground_marks.rs`).
fn texel_runs() -> impl Iterator<Item = wgpu::BindGroupLayoutEntry> {
    let pages = crate::terrain_pages::BINDINGS.as_slice();
    let vertex = wgpu::ShaderStages::VERTEX;
    layout_entries(pages, vertex).chain(layout_entries(&crate::ground_marks::BINDINGS, vertex))
}

fn storage_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn depth_array_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2Array,
            multisampled: false,
        },
        count: None,
    }
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn texture_array_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2Array,
            multisampled: false,
        },
        count: None,
    }
}

/// Whether a world pipeline reads the marks in the ground (`ground_marks.rs`)
/// where it shades, and so what it binds for the frame and in group 3.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ReadsMarks {
    /// `Layouts::frame` and the decals.
    #[default]
    None,
    /// `Layouts::frame_marks` and the decals.
    Opaque,
    /// `Layouts::frame_marks`, and `Layouts::ground_fog` in place of the
    /// decals, which lie on opaque surfaces alone.
    Blended,
}

pub(crate) fn reads_marks(pass: Pass, features: Features) -> ReadsMarks {
    match features.contains(Features::SOFT_GROUND) {
        false => ReadsMarks::None,
        true if pass.blends() => ReadsMarks::Blended,
        true => ReadsMarks::Opaque,
    }
}

/// Dedicated storage buffer holding cube mesh headers and faces (`cube_pages.rs`,
/// `rusty::cubes` binding 28).
pub(crate) const CUBE_PAGES_BINDING: u32 = 28;

fn cube_pages_entry() -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding: CUBE_PAGES_BINDING,
        visibility: wgpu::ShaderStages::VERTEX,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

/// `rusty::view` `fog_grid`.
pub(crate) const FOG_GRID_BINDING: u32 = 18;
/// `rusty::view` `sun_tint_maps`.
pub(crate) const SUN_TINT_BINDING: u32 = 27;
/// Colour format of the cascade sun-tint atlas (`shadows.rs`).
pub(crate) const SUN_TINT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

fn probe_texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D3,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

impl Layouts {
    /// `reflect`: the device can bind the opaque scene's copy beside a
    /// world pass's own textures (`Gpu::reflect_refusal`); `cells`: a voxel
    /// volume's too (`Gpu::material_cells_refusal`); `tinted_shadows`: the
    /// device can bind the cascade sun-tint atlas (`Gpu::tinted_shadows_supported`).
    pub fn new(
        device: &wgpu::Device,
        reflect: bool,
        cells: bool,
        ray: bool,
        tinted_shadows: bool,
    ) -> Self {
        // The frame is visible to compute passes too, which light from it
        // (`volumetric_fog.rs`).
        let frame_entries = [
            uniform_entry(0),
            storage_entry(1),
            storage_entry(2),
            storage_entry(3),
            depth_array_entry(4),
            wgpu::BindGroupLayoutEntry {
                binding: 5,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                count: None,
            },
            storage_entry(6),
            storage_entry(7),
            // The sky's light (`sky_light.rs`): its cube, sampler and
            // irradiance harmonics.
            wgpu::BindGroupLayoutEntry {
                binding: 8,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::Cube,
                    multisampled: false,
                },
                count: None,
            },
            sampler_entry(9),
            storage_entry(10),
            // The indirect light volume (`probes`): one RGBA16F 3D texture of
            // its bricks and where each is, and its sampler.
            probe_texture_entry(11),
            sampler_entry(12),
            // The cloud regions (`clouds.wgsl`).
            storage_entry(13),
            // Scatter runs' copies (`scatter.rs`), which only vertex stages
            // read.
            storage_entry(14),
            // The motion uniform and the previous models (`motion.rs`),
            // which only vertex stages read, but for the sky's motion
            // (`sky.wgsl` `fs_sky_motion`), which reads the uniform.
            uniform_entry(15),
            storage_entry(16),
            // The view's volumetric fog (`volumetric_fog.rs`), which what
            // blends over the world reads.
            probe_texture_entry(FOG_GRID_BINDING),
        ]
        .map(|mut entry| {
            entry.visibility |= wgpu::ShaderStages::COMPUTE;
            if entry.binding >= 14 {
                entry.visibility = wgpu::ShaderStages::VERTEX;
            }
            if entry.binding == FOG_GRID_BINDING {
                entry.visibility = wgpu::ShaderStages::FRAGMENT;
            }
            // Paths place what they reflect where it stood (`ray_gi.wgsl`).
            if entry.binding == 15 {
                entry.visibility |= wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE;
            }
            // Sky irradiance and cloud regions are read only by fragment and
            // compute stages, keeping vertex storage buffers at 8/8 WebGPU slots
            // (`cube_pages` uses one; `lights` and `clusters` stay visible to
            // vertex stages for `copy_open_sky`).
            if matches!(entry.binding, 10 | 13) {
                entry.visibility = wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE;
            }
            // The shadow atlas and its sampler: a scatter copy that sinks
            // under snow looks up the sky's layer over its origin in the
            // vertex stage (`rusty::lighting::copy_open_sky`).
            if entry.binding == 4 || entry.binding == 5 {
                entry.visibility |= wgpu::ShaderStages::VERTEX;
            }
            entry
        });
        // Which only vertex stages read, but for the marks (`frame_marks`).
        let mut frame_entries: Vec<_> = frame_entries
            .into_iter()
            .chain(texel_runs())
            .chain(std::iter::once(cube_pages_entry()))
            .collect();
        if tinted_shadows {
            frame_entries.push(wgpu::BindGroupLayoutEntry {
                binding: SUN_TINT_BINDING,
                visibility: wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            });
        }
        let frame = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu frame"),
            entries: &frame_entries,
        });
        let marks_entries: Vec<_> = (frame_entries.into_iter())
            .filter(|entry| entry.binding != FOG_GRID_BINDING)
            .map(|mut entry| {
                if crate::ground_marks::BINDINGS.contains(&entry.binding) {
                    entry.visibility |= wgpu::ShaderStages::FRAGMENT;
                }
                entry
            })
            .collect();
        let frame_marks = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu frame with marks"),
            entries: &marks_entries,
        });
        let ground_fog = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu blended ground's fog"),
            entries: &[probe_texture_entry(FOG_GRID_BINDING)],
        });
        // The frame (a product caster's time), parts, instances, shadow views,
        // scatter copies and runs of texels at their `rusty::view` numbers.
        let mut caster_entries = vec![
            uniform_entry(0),
            storage_entry(1),
            storage_entry(3),
            storage_entry(6),
            storage_entry(14),
        ];
        caster_entries.extend(texel_runs());
        caster_entries.push(cube_pages_entry());
        let casters = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu casters"),
            entries: &caster_entries,
        });
        let shadow_layer = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu shadow layer"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                // A card writes its depth in the layer it is drawn into.
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(16),
                },
                count: None,
            }],
        });
        let material = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu material"),
            // Uniform, albedo; then emissive, normal and occlusion maps; then
            // a product shader's two maps; then the terrain layer arrays,
            // base textures and normal maps, and their uniform
            // (`layers.rs`).
            entries: &[
                uniform_entry(0),
                texture_entry(1),
                sampler_entry(2),
                // A card's outlines, which its corners read (`rusty::card`).
                wgpu::BindGroupLayoutEntry {
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ..texture_entry(3)
                },
                sampler_entry(4),
                texture_entry(5),
                sampler_entry(6),
                texture_entry(7),
                sampler_entry(8),
                texture_entry(9),
                sampler_entry(10),
                texture_entry(11),
                sampler_entry(12),
                texture_array_entry(13),
                texture_array_entry(14),
                uniform_entry(15),
            ],
        });
        let sky = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu sky"),
            entries: &[
                uniform_entry(0),
                texture_entry(1),
                texture_entry(2),
                sampler_entry(3),
                sampler_entry(4),
            ],
        });
        let volumes = crate::volumes::layout(device);
        let ambient_occlusion = crate::ambient_occlusion::apply_layout(device);
        let decals = crate::decals::layout(device);
        let water_depth = device.create_bind_group_layout(&crate::water::layout_descriptor());
        let water = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu water"),
            bind_group_layouts: &[Some(&frame), Some(&material), Some(&water_depth)],
            immediate_size: 0,
        });
        let ray = ray.then(|| crate::ray_shadows::layout(device));
        let with_ray = |label, groups: [Option<&wgpu::BindGroupLayout>; 4]| {
            ray.as_ref().map(|ray| {
                device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some(label),
                    bind_group_layouts: &[groups[0], groups[1], groups[2], groups[3], Some(ray)],
                    immediate_size: 0,
                })
            })
        };
        let pair = |label, traced, groups: [Option<&wgpu::BindGroupLayout>; 4]| RayPair {
            plain: Some(
                device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some(label),
                    bind_group_layouts: &groups,
                    immediate_size: 0,
                }),
            ),
            traced: with_ray(traced, groups),
        };
        // By `ReadsMarks`.
        let grounds = [
            (&frame, &decals),
            (&frame_marks, &decals),
            (&frame_marks, &ground_fog),
        ];
        let world = grounds.map(|(frame, last)| {
            let groups = [
                Some(frame),
                Some(&material),
                Some(&ambient_occlusion),
                Some(last),
            ];
            pair("render-wgpu world", "render-wgpu world ray", groups)
        });
        let volume = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu volume"),
            bind_group_layouts: &[
                Some(&frame),
                Some(&volumes),
                Some(&ambient_occlusion),
                Some(&decals),
            ],
            immediate_size: 0,
        });
        let water_ray = with_ray(
            "render-wgpu water ray",
            [Some(&frame), Some(&material), Some(&water_depth), None],
        );
        let reflect = reflect
            .then(|| device.create_bind_group_layout(&crate::water::reflect_layout_descriptor()));
        let reflecting = reflect.as_ref().map(|reflect| {
            grounds.map(|(frame, last)| {
                let groups = [Some(frame), Some(&material), Some(reflect), Some(last)];
                pair(
                    "render-wgpu reflecting",
                    "render-wgpu reflecting ray",
                    groups,
                )
            })
        });
        let volume_faces = FacesLayouts::new(device, reflect.is_some(), false);
        let volume_keeping = KeepingLayouts::new(device);
        let material_cells = cells.then(|| FacesLayouts::new(device, reflect.is_some(), true));
        // The world pipelines' layouts with one of those in group 2, by
        // what draws with it.
        let faces_pipelines = |layouts: &FacesLayouts, beside: &wgpu::BindGroupLayout| {
            let pair = |label, scene: Option<&wgpu::BindGroupLayout>| {
                let groups = |scene| [Some(&frame), Some(beside), Some(scene), Some(&decals)];
                RayPair {
                    plain: scene.map(|scene| {
                        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                            label: Some(label),
                            bind_group_layouts: &groups(scene),
                            immediate_size: 0,
                        })
                    }),
                    traced: scene.and_then(|scene| with_ray(label, groups(scene))),
                }
            };
            let blended_groups = |scene| [Some(&frame), Some(beside), Some(scene), None];
            let blended = RayPair {
                plain: Some(
                    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some("render-wgpu blended cells"),
                        bind_group_layouts: &blended_groups(&layouts.blended),
                        immediate_size: 0,
                    }),
                ),
                // Its rays bind what finds a cell.
                traced: with_ray(
                    "render-wgpu blended cells ray",
                    blended_groups(&volume_faces.blended),
                ),
            };
            FacesPipelines {
                opaque: pair("render-wgpu volume faces", Some(&layouts.opaque)),
                reflecting: pair("render-wgpu volume reflecting", layouts.reflecting.as_ref()),
                blended,
            }
        };
        let faces = faces_pipelines(&volume_faces, &volumes);
        let cells = (material_cells.as_ref()).map(|layouts| faces_pipelines(layouts, &material));
        let sky_pipeline = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu sky"),
            bind_group_layouts: &[Some(&frame), Some(&sky)],
            immediate_size: 0,
        });
        let sun_pipeline = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu sun"),
            bind_group_layouts: &[Some(&frame)],
            immediate_size: 0,
        });
        let moon = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu moon"),
            entries: &[texture_entry(10), sampler_entry(11)],
        });
        let moon_pipeline = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu moon"),
            bind_group_layouts: &[Some(&frame), Some(&moon)],
            immediate_size: 0,
        });
        let stars = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu stars"),
            entries: &[uniform_entry(0), texture_entry(1), sampler_entry(2)],
        });
        let stars_pipeline = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu stars"),
            bind_group_layouts: &[Some(&frame), Some(&stars)],
            immediate_size: 0,
        });
        let cloud_scape = crate::clouds::scape_layout(device);
        let cloud_views = crate::clouds::ViewLayouts::new(device);
        let [cloud_composite_pipeline, cloud_relit_pipeline] =
            [&cloud_views.composite, &cloud_views.relit].map(|own| {
                device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("render-wgpu cloud composite"),
                    bind_group_layouts: &[Some(&frame), Some(&sky), None, Some(own)],
                    immediate_size: 0,
                })
            });
        let shadow_pipeline = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu shadow"),
            bind_group_layouts: &[Some(&casters), Some(&material), Some(&shadow_layer)],
            immediate_size: 0,
        });
        let volume_shadow = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu volume shadow"),
            bind_group_layouts: &[Some(&casters), Some(&volumes), Some(&shadow_layer)],
            immediate_size: 0,
        });
        let volume_kept = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu volumes kept"),
            // The frame's own group leaves a vertex no storage buffer more.
            bind_group_layouts: &[Some(&casters), Some(&volumes), Some(&volume_keeping.kept)],
            immediate_size: 0,
        });
        let volume_depth = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu volume depth"),
            bind_group_layouts: &[
                Some(&casters),
                Some(&volumes),
                Some(&shadow_layer),
                Some(&volume_keeping.depth),
            ],
            immediate_size: 0,
        });
        let mut shaders = Shaders::new();
        let sky_shader = standard(shaders.module(device, Entry::Sky, Features::default()));
        let stars_shader = standard(shaders.module(device, Entry::Stars, Features::default()));
        let restore = standard(shaders.module(device, Entry::ShadowRestore, Features::default()));
        let shadow_clear = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("render-wgpu shadow tile clear"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("render-wgpu shadow tile clear"),
                    bind_group_layouts: &[],
                    immediate_size: 0,
                }),
            ),
            vertex: wgpu::VertexState {
                module: &restore,
                entry_point: Some("vs_clear_tile"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: None,
            multiview_mask: None,
            cache: None,
        });
        let tint_clear = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("render-wgpu shadow tint clear"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("render-wgpu shadow tint clear"),
                    bind_group_layouts: &[],
                    immediate_size: 0,
                }),
            ),
            vertex: wgpu::VertexState {
                module: &restore,
                entry_point: Some("vs_clear_tile"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &restore,
                entry_point: Some("fs_clear_tint"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: SUN_TINT_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let shadow_restore_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("render-wgpu shadow restore"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                }],
            });
        let shadow_restore = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("render-wgpu shadow restore"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("render-wgpu shadow restore"),
                    bind_group_layouts: &[Some(&shadow_restore_layout)],
                    immediate_size: 0,
                }),
            ),
            vertex: wgpu::VertexState {
                module: &restore,
                entry_point: Some("vs_restore"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &restore,
                entry_point: Some("fs_restore"),
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview_mask: None,
            cache: None,
        });
        // The glow replaces the chain's (cleared) glow target.
        let sun_glow = [
            (&sun_pipeline, "fs_sun_glow"),
            (&sky_pipeline, "fs_sun_glow_flat"),
            (&cloud_composite_pipeline, "fs_sun_glow_marched"),
        ]
        .map(|(layout, fragment)| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("render-wgpu sun glow"),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &sky_shader,
                    entry_point: Some("vs_sky"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &sky_shader,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(crate::post::BLOOM_FORMAT.into())],
                }),
                multiview_mask: None,
                cache: None,
            })
        });
        Self {
            frame,
            frame_marks,
            ground_fog,
            material,
            sky,
            casters,
            shadow_layer,
            variant_layouts: VariantLayouts {
                world,
                water,
                water_ray,
                reflecting,
                shadow: shadow_pipeline,
                volume,
                faces,
                cells,
                volume_kept,
                volume_edges: EdgesLayouts::new(device, &volumes),
                volume_shadow,
                volume_depth,
            },
            volumes,
            ray,
            reflect,
            volume_faces,
            volume_keeping,
            volume_edges: HashMap::new(),
            material_cells,
            sky_pipeline,
            cloud_scape,
            cloud_views,
            cloud_composite_pipeline,
            cloud_relit_pipeline,
            sun_pipeline,
            moon_pipeline,
            moon,
            stars,
            stars_pipeline,
            stars_shader,
            sun_glow,
            shaders,
            sky_shader,
            world_shaders: HashMap::new(),
            shadow_shaders: HashMap::new(),
            tinted_shadows,
            shadow: ShadowPipelines::default(),
            shadow_tint: ShadowTintPipelines::default(),
            shadow_clear,
            tint_clear,
            shadow_restore,
            shadow_restore_layout,
            prepass: PrepassPipelines::default(),
            ambient_occlusion,
            decals,
            shader_errors: Vec::new(),
            variants: Variants::default(),
        }
    }

    /// Feature sets compiled for the world and caster passes.
    pub fn shader_variants(&self) -> usize {
        self.world_shaders.len() + self.shadow_shaders.len()
    }

    /// The pipeline that draws `part` of a background into the target of
    /// `pipelines`, made now if new.
    pub fn background<'a>(
        &self,
        device: &wgpu::Device,
        pipelines: &'a mut Pipelines,
        part: Background,
    ) -> &'a wgpu::RenderPipeline {
        let target = pipelines.target;
        pipelines.background[part as usize]
            .get_or_insert_with(|| self.background_work(target, part)(device))
    }

    /// How the pipeline that draws `part` into `target` is made, by a frame or
    /// a worker.
    pub fn background_work(
        &self,
        target: ColorTarget,
        part: Background,
    ) -> impl FnOnce(&wgpu::Device) -> wgpu::RenderPipeline + Send + 'static {
        let blend = |src_factor, dst_factor| wgpu::BlendComponent {
            src_factor,
            dst_factor,
            operation: wgpu::BlendOperation::Add,
        };
        let added = wgpu::BlendState {
            color: blend(wgpu::BlendFactor::One, wgpu::BlendFactor::One),
            alpha: blend(wgpu::BlendFactor::One, wgpu::BlendFactor::One),
        };
        // Premultiplied over the background, which keeps its alpha.
        let over = wgpu::BlendState {
            color: blend(wgpu::BlendFactor::One, wgpu::BlendFactor::OneMinusSrcAlpha),
            alpha: blend(wgpu::BlendFactor::Zero, wgpu::BlendFactor::One),
        };
        let (sky, stars) = (&self.sky_shader, &self.stars_shader);
        let (label, layout, module, (vertex, fragment), blend) = match part {
            Background::Sky => (
                "render-wgpu sky",
                &self.sky_pipeline,
                sky,
                ("vs_sky", "fs_sky"),
                None,
            ),
            Background::StarBand => (
                "render-wgpu star band",
                &self.stars_pipeline,
                stars,
                ("vs_star_band", "fs_star_band"),
                Some(added),
            ),
            Background::Stars => (
                "render-wgpu stars",
                &self.stars_pipeline,
                stars,
                ("vs_star", "fs_star"),
                Some(added),
            ),
            Background::Sun => (
                "render-wgpu sun",
                &self.sun_pipeline,
                sky,
                ("vs_sky", "fs_sun"),
                Some(added),
            ),
            Background::Moon => (
                "render-wgpu moon",
                &self.moon_pipeline,
                sky,
                ("vs_moon", "fs_moon"),
                Some(added),
            ),
            Background::Clouds => (
                "render-wgpu clouds",
                &self.sky_pipeline,
                sky,
                ("vs_sky", "fs_clouds"),
                Some(over),
            ),
            Background::MarchedClouds => (
                "render-wgpu volumetric clouds",
                &self.cloud_composite_pipeline,
                sky,
                ("vs_sky", "fs_clouds_composite"),
                Some(over),
            ),
        };
        let (layout, module) = (layout.clone(), module.clone());
        move |device| {
            let star = [Some(wgpu::VertexBufferLayout {
                array_stride: crate::stars::STAR_BYTES,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x3,
                    1 => Float32,
                    2 => Float32x3,
                ],
            })];
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers: match part {
                        Background::Stars => &star,
                        _ => &[],
                    },
                },
                primitive: Default::default(),
                // The background pass draws without depth.
                depth_stencil: None,
                multisample: target.multisample(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target.format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        }
    }

    /// Make the sky's motion pipeline on a world target with a motion
    /// target (`Pipelines::sky_motion`): a far-plane triangle that passes
    /// the depth test only where the world drew nothing, writing the motion
    /// alone, through `clouds` (`SkyClouds::index`), and that of a frame whose
    /// lights within them changed, so no flash waits for it. Returns how many
    /// were made now.
    pub fn prepare_sky_motion(
        &self,
        device: &wgpu::Device,
        pipelines: &mut Pipelines,
        clouds: usize,
    ) -> u32 {
        if pipelines.sky_motion[clouds].is_some() {
            return 0;
        }
        let relit = [None, Some(3), Some(4)][clouds];
        let kinds = [Some(clouds), relit];
        for kind in kinds.into_iter().flatten() {
            pipelines.sky_motion[kind] = Some(self.sky_motion(device, pipelines.target, kind));
        }
        kinds.iter().flatten().count() as u32
    }

    /// The pipeline of `Pipelines::sky_motion` at `kind`.
    fn sky_motion(
        &self,
        device: &wgpu::Device,
        target: ColorTarget,
        kind: usize,
    ) -> wgpu::RenderPipeline {
        let (layout, fragment) = [
            (&self.sun_pipeline, "fs_sky_motion"),
            (&self.sky_pipeline, "fs_sky_motion_flat"),
            (&self.cloud_composite_pipeline, "fs_sky_motion_marched"),
            (&self.sky_pipeline, "fs_sky_motion_flat_lamps"),
            (&self.cloud_relit_pipeline, "fs_sky_motion_marched_lamps"),
        ][kind];
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("render-wgpu sky motion"),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: &self.sky_shader,
                entry_point: Some("vs_sky"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(depth::NO_FARTHER),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: target.multisample(),
            fragment: Some(wgpu::FragmentState {
                module: &self.sky_shader,
                entry_point: Some(fragment),
                compilation_options: Default::default(),
                targets: &target.targets(
                    wgpu::ColorTargetState {
                        format: target.format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::empty(),
                    },
                    MotionWrite::Cover,
                ),
            }),
            multiview_mask: None,
            cache: None,
        })
    }

    /// A part on `layer` draws `features` in `pass`, and may cast a shadow
    /// with it or not (`casts`): whatever the workers have not made of its
    /// pipelines (`variants.rs`) is made here, on each set the layer draws
    /// into, and its caster (a part that may cast) and pre-pass (a part of
    /// the world, the one layer with a depth pre-pass) pipelines once those
    /// draw. Returns how many were made.
    pub fn note_variant(
        &mut self,
        device: &wgpu::Device,
        sets: &mut [Pipelines],
        features: Features,
        pass: Pass,
        layer: ViewLayer,
        casts: bool,
    ) -> u32 {
        let noting = Variants::noting(layer, casts);
        let noted = self.variants.known.entry((features, pass)).or_default();
        let before = *noted;
        if before & noting == noting {
            return 0;
        }
        *noted |= noting;
        let mut made = 0;
        if before & layer.bit() == 0 {
            for set in sets
                .iter_mut()
                .filter(|set| set.layers & layer.bit() != 0 && set.takes(features, pass))
            {
                made += u32::from(self.prepare(device, set, features, pass));
            }
        }
        if casts && before & Variants::CASTS == 0 && self.variants.casters {
            made += self.prepare_caster(device, features, pass);
        }
        let world = ViewLayer::World.bit();
        if noting & !before & world != 0 && pass < Pass::Lines {
            for samples in self.variants.depth_samples(features) {
                made += u32::from(self.prepare_depth_only(device, features, pass, samples));
            }
        }
        made
    }

    /// `layer`'s passes draw into `set`, now and from now on: make every
    /// known variant of the layer's parts it lacks. Returns how many
    /// pipelines were made. A target named before it draws
    /// (`Renderer::name_world_targets`) lacks none, the workers having made
    /// them before its parts drew; one that was not (a reading's) makes
    /// them here.
    pub fn draw_world_on(
        &mut self,
        device: &wgpu::Device,
        set: &mut Pipelines,
        layer: ViewLayer,
    ) -> u32 {
        set.layers |= layer.bit();
        if !self.lacks(set, layer) {
            return 0;
        }
        let known: Vec<(Features, Pass)> = self
            .variants
            .known
            .iter()
            .filter(|((features, pass), layers)| {
                **layers & layer.bit() != 0 && set.takes(*features, *pass)
            })
            .map(|(variant, _)| *variant)
            .collect();
        known
            .into_iter()
            .map(|(features, pass)| u32::from(self.prepare(device, set, features, pass)))
            .sum()
    }

    /// Whether `set` lacks a known variant of `layer`'s parts.
    pub fn lacks(&self, set: &Pipelines, layer: ViewLayer) -> bool {
        self.variants.known.iter().any(|(variant, noted)| {
            noted & layer.bit() != 0
                && set.takes(variant.0, variant.1)
                && !set.world.contains_key(variant)
        })
    }

    /// Shadow casters draw from now on: make the caster pipeline of every
    /// known variant a part may cast with. Returns how many were made.
    pub fn start_casters(&mut self, device: &wgpu::Device) -> u32 {
        if std::mem::replace(&mut self.variants.casters, true) {
            return 0;
        }
        let known: Vec<(Features, Pass)> = self
            .variants
            .known
            .iter()
            .filter(|(_, noted)| **noted & Variants::CASTS != 0)
            .map(|(variant, _)| *variant)
            .collect();
        known
            .into_iter()
            .map(|(features, pass)| self.prepare_caster(device, features, pass))
            .sum()
    }

    /// A pre-pass at `samples` per pixel draws from now on: make its pipeline
    /// of every known opaque variant a part of the world draws, the layer
    /// the pre-passes draw. Returns how many were made.
    pub fn start_prepass(&mut self, device: &wgpu::Device, samples: u32) -> u32 {
        if !self.variants.prepass_samples.insert(samples) {
            return 0;
        }
        let known: Vec<(Features, Pass)> = self
            .variants
            .known
            .iter()
            .filter(|((_, pass), noted)| {
                *pass < Pass::Lines && **noted & ViewLayer::World.bit() != 0
            })
            .map(|(variant, _)| *variant)
            .collect();
        known
            .into_iter()
            .map(|(features, pass)| {
                u32::from(self.prepare_depth_only(device, features, pass, samples))
            })
            .sum()
    }

    /// Make the world pipeline drawing `features` in `pass` on `pipelines`'
    /// target, compiling the feature set's shader if it is new. Returns
    /// whether it was made now.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        pipelines: &mut Pipelines,
        features: Features,
        pass: Pass,
    ) -> bool {
        if pipelines.world.contains_key(&(features, pass)) {
            return false;
        }
        let target = pipelines.target;
        for drawn in Drawn::all(target, features, pass) {
            let compiled = compiled(target, features, pass, drawn);
            let shader = self.world_shaders.entry(compiled).or_insert_with(|| {
                let errors = &mut self.shader_errors;
                (self.shaders).module_or_standard(device, Entry::World, compiled, errors)
            });
            let pipeline = (self.variant_layouts)
                .world_pipeline(device, target, shader, features, pass, drawn);
            pipelines.held(drawn).insert((features, pass), pipeline);
        }
        if edges_apart(target, features, pass) {
            let seen_through = features.contains(Features::MASK);
            let layouts = &self.variant_layouts.volume_edges;
            (self.volume_edges.entry(seen_through)).or_insert_with(|| {
                EdgesPipelines::new(device, &mut self.shaders, layouts, seen_through)
            });
        }
        true
    }

    /// Make the caster pipelines drawing `features` in `pass` (opaque passes
    /// only select the culling), from each choice of faces it may cast from.
    /// Casters without an alpha mask write depth with no fragment stage.
    /// Returns how many were made now.
    pub fn prepare_caster(&mut self, device: &wgpu::Device, features: Features, pass: Pass) -> u32 {
        let features = features.map_caster();
        let mut made = 0;
        for cull_mode in ShadowPipelines::culls(pass, features) {
            if self.shadow.pipelines.contains_key(&(features, cull_mode)) {
                continue;
            }
            let shader = self.shadow_shaders.entry(features).or_insert_with(|| {
                let errors = &mut self.shader_errors;
                (self.shaders).module_or_standard(device, Entry::Shadow, features, errors)
            });
            let pipeline = self
                .variant_layouts
                .caster_pipeline(device, shader, features, cull_mode);
            self.shadow
                .pipelines
                .insert((features, cull_mode), pipeline);
            made += 1;
        }
        made
    }

    /// Make the tinted-shadow cascade caster pipeline for `features` in `pass`
    /// (`SHADOW_TINT`), returning whether it was created now.
    pub fn prepare_tint_caster(
        &mut self,
        device: &wgpu::Device,
        features: Features,
        pass: Pass,
    ) -> u32 {
        let features = (features | Features::SHADOW_TINT).map_caster();
        let cull_mode = ShadowTintPipelines::cull(pass, features);
        if self
            .shadow_tint
            .pipelines
            .contains_key(&(features, cull_mode))
        {
            return 0;
        }
        let shader = self.shadow_shaders.entry(features).or_insert_with(|| {
            let errors = &mut self.shader_errors;
            (self.shaders).module_or_standard(device, Entry::Shadow, features, errors)
        });
        let pipeline = self
            .variant_layouts
            .tint_caster_pipeline(device, shader, features, cull_mode);
        self.shadow_tint
            .pipelines
            .insert((features, cull_mode), pipeline);
        1
    }

    /// The pre-pass pipeline at `samples` per pixel, for a view's occluder
    /// depth (`occlusion.rs`), which samples as its world pass does.
    pub fn prepare_occluder(
        &mut self,
        device: &wgpu::Device,
        features: Features,
        pass: Pass,
        samples: u32,
    ) -> bool {
        self.variants.occluder_samples.insert(samples);
        self.prepare_depth_only(device, features, pass, samples)
    }

    /// Make the pre-pass pipeline drawing `features` in `pass` (an opaque
    /// world pass) at `samples` per pixel: the caster shader with the world
    /// pass's culling. Returns whether it was made now. A volume's own part
    /// has the depth of the faces its other draws shade, so those have none.
    fn prepare_depth_only(
        &mut self,
        device: &wgpu::Device,
        features: Features,
        pass: Pass,
        samples: u32,
    ) -> bool {
        if features.is_material_cells() {
            return false;
        }
        let features = features.caster();
        if self
            .prepass
            .pipelines
            .contains_key(&(features, pass, samples))
        {
            return false;
        }
        let shader = self.shadow_shaders.entry(features).or_insert_with(|| {
            let errors = &mut self.shader_errors;
            (self.shaders).module_or_standard(device, Entry::Shadow, features, errors)
        });
        let pipeline = self
            .variant_layouts
            .depth_only_pipeline(device, shader, features, pass, samples);
        self.prepass
            .pipelines
            .insert((features, pass, samples), pipeline);
        true
    }
}

/// What `features` compiles as in `pass` on `target`: beside a motion target
/// the variant writes motion too, and an opaque one the guides beside guide
/// targets; without one, skinned vertices compile as any others.
pub(crate) fn compiled(
    target: ColorTarget,
    features: Features,
    pass: Pass,
    drawn: Drawn,
) -> Features {
    let reads_faces = reads_faces(target, features);
    let reflects = reflects(target, features, pass);
    let reflection = matches!(drawn, Drawn::Reflection | Drawn::ReflectedEdges);
    let apart = reflects && is_volume(features) && !pass.blends() && !reflection;
    let features = if reflects && !apart {
        features
    } else {
        features.without(Features::SCREEN_REFLECTION)
    };
    let blended_ground = reads_marks(pass, features) == ReadsMarks::Blended;
    let features = features.with(Features::BLENDED_GROUND, blended_ground);
    let opaque_guides = target.guides && !pass.blends();
    // What keeps faces draws no colour.
    if target.motion && drawn != Drawn::Faces {
        (features | Features::MOTION).with(Features::GUIDES, opaque_guides)
    } else {
        features.without(Features::SKINNED)
    }
    // The sun is among the lights a traced opaque pass shades.
    .with(
        Features::RAY_SHADOWS,
        target.ray_shadows && !(target.ray_direct && !pass.blends()),
    )
    .with(Features::RAY_DIRECT, target.ray_direct && !pass.blends())
    .with(Features::RAY_GI, target.ray_gi && !pass.blends())
    .with(Features::GLASS_RAYS, target.ray_shadows && pass.blends())
    .with(
        Features::RAY_REFLECTION,
        target.ray_reflections
            && (features.contains(Features::SCREEN_REFLECTION)
                || features.contains(Features::WATER)),
    )
    .with(
        Features::GLASS_REFRACTION,
        features.contains(Features::GLASS_REFRACTION)
            && pass.blends()
            && !target.submerged
            && !target.reference,
    )
    .with(Features::REFERENCE, target.reference)
    .with(Features::SUBMERGED, target.submerged)
    .with(
        Features::FOG_APART,
        target.fog_apart && drawn != Drawn::Faces,
    )
    .with(Features::ONE_SAMPLE, reads_faces && target.samples == 1)
    .with(Features::REFLECTS_APART, apart)
    // What is unlit, or no colour, has none of it to leave out.
    .with(
        Features::INDOORS,
        target.indoors && drawn != Drawn::Faces && !features.contains(Features::UNLIT),
    )
    .with(
        Features::TINTED_SHADOWS,
        target.tinted_shadows
            && !target.indoors
            && !target.reference
            && drawn != Drawn::Faces
            && !features.contains(Features::UNLIT)
            && !(target.ray_direct && !pass.blends())
            && !(target.ray_shadows && !(target.ray_direct && !pass.blends())),
    )
}

/// The pipeline layouts world, caster and pre-pass pipelines are made with,
/// and how each is made: by `Layouts` as parts need them, and by the
/// workers making a product shader's variants (`variants.rs`).
#[derive(Clone)]
pub(crate) struct VariantLayouts {
    /// The world's, and the same for what reads the marks in the ground
    /// (`ReadsMarks`).
    world: [RayPair; 3],
    /// The world layout for a water material: its group 2 is the opaque
    /// scene's copy (`water.rs`) rather than the view's occlusion.
    water: wgpu::PipelineLayout,
    /// The water layout with the ray scene in group 4; none on a device
    /// without ray queries.
    water_ray: Option<wgpu::PipelineLayout>,
    /// The world layouts for a reflecting opaque material
    /// (`SCREEN_REFLECTION`): group 2 its occlusion and the scene's copies.
    /// None on a device that cannot bind them.
    reflecting: Option<[RayPair; 3]>,
    /// Shadow casters and the pre-pass: parts, instances, shadow views.
    shadow: wgpu::PipelineLayout,
    /// The world's with a voxel volume's group in place of the material
    /// (VOLUME), for the offline reference.
    volume: wgpu::PipelineLayout,
    /// The same for a view, which reads the faces it kept (`reads_faces`),
    /// and for those of a material with a product shader, where the device
    /// can bind what they need.
    faces: FacesPipelines,
    cells: Option<FacesPipelines>,
    /// Of what keeps them.
    volume_kept: wgpu::PipelineLayout,
    /// Of what finds the edges among them.
    pub(crate) volume_edges: EdgesLayouts,
    /// The casters' with a volume's group.
    volume_shadow: wgpu::PipelineLayout,
    /// The casters' with the faces the view kept in group 3, for its depth
    /// pre-passes.
    volume_depth: wgpu::PipelineLayout,
}

/// A pipeline layout, and the same with the ray scene in group 4; none on a
/// device that cannot bind it.
#[derive(Clone)]
struct RayPair {
    plain: Option<wgpu::PipelineLayout>,
    traced: Option<wgpu::PipelineLayout>,
}

/// The pipeline layouts of what reads the faces a view kept, by its
/// `FacesLayouts`.
#[derive(Clone)]
struct FacesPipelines {
    opaque: RayPair,
    reflecting: RayPair,
    blended: RayPair,
}

impl VariantLayouts {
    /// The caster layout for caster features `features`.
    fn casting(&self, features: Features) -> &wgpu::PipelineLayout {
        if features.contains(Features::VOLUME) {
            &self.volume_shadow
        } else {
            &self.shadow
        }
    }

    /// The world pipeline drawing `features` in `pass` on `target`, with
    /// `shader`: the world entry compiled as `compiled` says.
    pub fn world_pipeline(
        &self,
        device: &wgpu::Device,
        target: ColorTarget,
        shader: &wgpu::ShaderModule,
        features: Features,
        pass: Pass,
        drawn: Drawn,
    ) -> wgpu::RenderPipeline {
        self.world_pipeline_with(target, shader, features, pass, drawn, |descriptor| {
            device.create_render_pipeline(descriptor)
        })
    }

    /// [`Self::world_pipeline`]'s descriptor, handed to `make`: a browser
    /// asks for the pipeline another way (`VariantWork::make_later`).
    pub fn world_pipeline_with<R>(
        &self,
        target: ColorTarget,
        shader: &wgpu::ShaderModule,
        features: Features,
        pass: Pass,
        drawn: Drawn,
        make: impl FnOnce(&wgpu::RenderPipelineDescriptor<'_>) -> R,
    ) -> R {
        // Beside a motion target the variant writes motion too, and an
        // opaque one the guides beside guide targets; without one, skinned
        // vertices compile as any others.
        let opaque_guides = target.guides && !pass.blends();
        let compiled = compiled(target, features, pass, drawn);
        let (topology, cull_mode, front_face, blend) = match pass {
            Pass::Opaque => (TRIANGLES, BACK, CCW, false),
            Pass::OpaqueMirrored => (TRIANGLES, BACK, CW, false),
            Pass::OpaqueDoubleSided => (TRIANGLES, None, CCW, false),
            Pass::Lines => (wgpu::PrimitiveTopology::LineList, None, CCW, false),
            Pass::Blend => (TRIANGLES, BACK, CCW, true),
            Pass::BlendMirrored => (TRIANGLES, BACK, CW, true),
            Pass::BlendDoubleSided => (TRIANGLES, None, CCW, true),
        };
        // Its depth was drawn before it.
        let stands = drawn == Drawn::Light && depth_first(target, features, pass);
        let mut targets = if target.reference {
            crate::ray_reference::SURFACE_FORMATS
                .map(|format| Some(format.into()))
                .to_vec()
        } else {
            let targets = guided(
                target.targets(
                    wgpu::ColorTargetState {
                        format: target.format,
                        blend: blend.then_some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    },
                    // Water writes its own motion and the reactive mask
                    // wherever it draws (`motion.rs`).
                    if blend {
                        MotionWrite::Blend
                    } else {
                        MotionWrite::Cover
                    },
                ),
                opaque_guides,
            );
            crate::target::leaving_fog(target, targets)
        };
        if drawn == Drawn::Depth {
            for target in targets.iter_mut().flatten() {
                target.write_mask = wgpu::ColorWrites::empty();
            }
        }
        let edges = matches!(drawn, Drawn::Edges | Drawn::ReflectedEdges);
        let mut multisample = target.multisample();
        if drawn == Drawn::Faces {
            targets = vec![Some(crate::volume_faces::FACES_FORMAT.into())];
            multisample.count = 1;
        }
        let (topology, cull_mode, buffers) = match edges {
            true => (
                wgpu::PrimitiveTopology::TriangleStrip,
                None,
                vec![Some(wgpu::VertexBufferLayout {
                    array_stride: crate::volume_edges::SURFACE_BYTES,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![0 => Uint32x4],
                })],
            ),
            false => (topology, cull_mode, mesh_buffers(compiled, true)),
        };
        make(&wgpu::RenderPipelineDescriptor {
            label: Some("render-wgpu world"),
            layout: Some(
                match (
                    features.contains(Features::WATER)
                        || (compiled.contains(Features::GLASS_REFRACTION)
                            && !compiled.contains(Features::SCREEN_REFLECTION)),
                    compiled.contains(Features::SCREEN_REFLECTION),
                    target.binds_rays(),
                ) {
                    _ if drawn == Drawn::Faces => &self.volume_kept,
                    (_, reflects, ray) if reads_faces(target, compiled) => {
                        let layouts = match compiled.is_material_cells() {
                            true => self.cells.as_ref().expect("a device that shades cells"),
                            false => &self.faces,
                        };
                        let (pair, ray) = if compiled.contains(Features::BLENDED_CELLS) {
                            // Its light comes from maps where only opaque
                            // surfaces trace theirs, and it finds its cells
                            // as an untraced one does unless it traces rays
                            // itself (for sun shadows or reflections).
                            let traced = compiled.contains(Features::RAY_TRACE)
                                || compiled.contains(Features::RAY_REFLECTION);
                            if reflects {
                                (&layouts.reflecting, traced)
                            } else {
                                (&layouts.blended, traced)
                            }
                        } else if reflects {
                            (&layouts.reflecting, ray)
                        } else {
                            (&layouts.opaque, ray)
                        };
                        (if ray { &pair.traced } else { &pair.plain })
                            .as_ref()
                            .expect("the device's layout")
                    }
                    _ if features.contains(Features::VOLUME) => &self.volume,
                    (true, _, false) => &self.water,
                    (true, _, true) => self.water_ray.as_ref().expect("a ray device's layout"),
                    (false, reflects, ray) => {
                        let layouts = if reflects {
                            self.reflecting.as_ref().expect("a reflecting device's")
                        } else {
                            &self.world
                        };
                        let pair = &layouts[reads_marks(pass, features) as usize];
                        (if ray { &pair.traced } else { &pair.plain })
                            .as_ref()
                            .expect("the device's layout")
                    }
                },
            ),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some(match drawn {
                    Drawn::Faces => "vs_faces",
                    _ if edges => "vs_edges",
                    _ => "vs_world",
                }),
                compilation_options: Default::default(),
                buffers: &buffers,
            },
            primitive: wgpu::PrimitiveState {
                topology,
                cull_mode,
                front_face,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                // Of the reference's blended surfaces the nearest chosen
                // shows.
                depth_write_enabled: Some(!stands && (!blend || target.reference)),
                depth_compare: Some(if stands {
                    wgpu::CompareFunction::Equal
                } else {
                    depth::NO_FARTHER
                }),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample,
            fragment: Some(wgpu::FragmentState {
                module: shader,
                // Opaque passes cover their pixel (`finish.rs`).
                entry_point: Some(match (target.reference, blend) {
                    _ if drawn == Drawn::Depth => "fs_world_cut_out",
                    _ if drawn == Drawn::Faces => "fs_faces",
                    _ if edges => "fs_edges",
                    (false, true) => "fs_world",
                    (false, false) => "fs_world_opaque",
                    (true, true) => "fs_reference_blended",
                    (true, false) => "fs_reference",
                }),
                compilation_options: Default::default(),
                targets: &targets,
            }),
            multiview_mask: None,
            cache: None,
        })
    }

    /// The caster pipeline drawing caster features `features` with
    /// `cull_mode`, with `shader` (the caster entry). Casters without an
    /// alpha mask write depth with no fragment stage.
    pub fn caster_pipeline(
        &self,
        device: &wgpu::Device,
        shader: &wgpu::ShaderModule,
        features: Features,
        cull_mode: CasterCull,
    ) -> wgpu::RenderPipeline {
        self.caster_pipeline_with(shader, features, cull_mode, |descriptor| {
            device.create_render_pipeline(descriptor)
        })
    }

    /// [`Self::caster_pipeline`]'s descriptor, handed to `make`.
    pub fn caster_pipeline_with<R>(
        &self,
        shader: &wgpu::ShaderModule,
        features: Features,
        cull_mode: CasterCull,
        make: impl FnOnce(&wgpu::RenderPipelineDescriptor<'_>) -> R,
    ) -> R {
        let buffers = mesh_buffers(features, false);
        make(&wgpu::RenderPipelineDescriptor {
            label: Some("render-wgpu shadow"),
            layout: Some(self.casting(features)),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_shadow"),
                compilation_options: Default::default(),
                buffers: &buffers,
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: cull_mode.cull,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(depth::NO_FARTHER),
                stencil: Default::default(),
                // Steeper faces, whose depth changes most across a texel,
                // cast further back. Receivers also look up from along their
                // normal and from nearer the light
                // (`rusty::lighting::shadow_lookup`).
                bias: depth::farther_bias(if cull_mode.back_faces_only {
                    BACK_FACE_SLOPE_BIAS
                } else {
                    CASTER_SLOPE_BIAS
                }),
            }),
            multisample: Default::default(),
            // Only to discard: the alpha mask or a product's caster stage.
            fragment: features.caster_fragment().then(|| wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs_shadow"),
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview_mask: None,
            cache: None,
        })
    }

    /// The tinted-shadow caster pipeline drawing `features` (`SHADOW_TINT`)
    /// with `cull_mode` into the cascade sun-tint atlas (`SUN_TINT_FORMAT`),
    /// multiplicatively blending transmittance against the cascade's read-only
    /// opaque depth.
    pub fn tint_caster_pipeline(
        &self,
        device: &wgpu::Device,
        shader: &wgpu::ShaderModule,
        features: Features,
        cull_mode: Option<wgpu::Face>,
    ) -> wgpu::RenderPipeline {
        let buffers = mesh_buffers(features, false);
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("render-wgpu shadow tint"),
            layout: Some(self.casting(features)),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_shadow"),
                compilation_options: Default::default(),
                buffers: &buffers,
            },
            primitive: wgpu::PrimitiveState {
                cull_mode,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(depth::NO_FARTHER),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs_shadow_tint"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: SUN_TINT_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::Zero,
                            dst_factor: wgpu::BlendFactor::Src,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::Zero,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    }

    /// The pre-pass pipeline drawing caster features `features` in `pass`
    /// at `samples` per pixel, with `shader` (the caster entry).
    pub fn depth_only_pipeline(
        &self,
        device: &wgpu::Device,
        shader: &wgpu::ShaderModule,
        features: Features,
        pass: Pass,
        samples: u32,
    ) -> wgpu::RenderPipeline {
        self.depth_only_pipeline_with(shader, features, pass, samples, |descriptor| {
            device.create_render_pipeline(descriptor)
        })
    }

    /// [`Self::depth_only_pipeline`]'s descriptor, handed to `make`.
    pub fn depth_only_pipeline_with<R>(
        &self,
        shader: &wgpu::ShaderModule,
        features: Features,
        pass: Pass,
        samples: u32,
        make: impl FnOnce(&wgpu::RenderPipelineDescriptor<'_>) -> R,
    ) -> R {
        let (cull_mode, front_face) = match pass {
            Pass::OpaqueMirrored | Pass::BlendMirrored => (BACK, CW),
            Pass::OpaqueDoubleSided | Pass::BlendDoubleSided | Pass::Lines => (None, CCW),
            Pass::Opaque | Pass::Blend => (BACK, CCW),
        };
        let buffers = mesh_buffers(features, false);
        make(&wgpu::RenderPipelineDescriptor {
            label: Some("render-wgpu ambient occlusion pre-pass"),
            layout: Some(if features.contains(Features::VOLUME) {
                &self.volume_depth
            } else {
                self.casting(features)
            }),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_shadow"),
                compilation_options: Default::default(),
                buffers: &buffers,
            },
            primitive: wgpu::PrimitiveState {
                cull_mode,
                front_face,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(depth::NO_FARTHER),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            fragment: features.caster_fragment().then(|| wgpu::FragmentState {
                module: shader,
                // A volume writes its own depth, here without a caster's bias,
                // and finds which of a pixel's samples have it.
                entry_point: Some(match (features.contains(Features::VOLUME), samples) {
                    (false, _) => "fs_shadow",
                    (true, 1) => "fs_depth",
                    (true, 2) => "fs_depth_2",
                    (true, _) => "fs_depth_4",
                }),
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview_mask: None,
            cache: None,
        })
    }
}

const TRIANGLES: wgpu::PrimitiveTopology = wgpu::PrimitiveTopology::TriangleList;
const BACK: Option<wgpu::Face> = Some(wgpu::Face::Back);
const CCW: wgpu::FrontFace = wgpu::FrontFace::Ccw;
const CW: wgpu::FrontFace = wgpu::FrontFace::Cw;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_opaque_cube_casters_cull_back_faces_with_full_slope_bias() {
        let toward = ShadowPipelines::cull(Pass::Opaque, Features::CUBE_FACES, CastFaces::Toward);
        assert_eq!(
            toward,
            CasterCull {
                cull: Some(wgpu::Face::Back),
                back_faces_only: false,
            }
        );
        let mirrored = ShadowPipelines::cull(
            Pass::OpaqueMirrored,
            Features::CUBE_FACES,
            CastFaces::Toward,
        );
        assert_eq!(
            mirrored,
            CasterCull {
                cull: Some(wgpu::Face::Front),
                back_faces_only: false,
            }
        );
        let sky = ShadowPipelines::cull(Pass::Opaque, Features::CUBE_FACES, CastFaces::Back);
        assert_eq!(
            sky,
            CasterCull {
                cull: Some(wgpu::Face::Front),
                back_faces_only: true,
            }
        );
        let prepared: Vec<_> = ShadowPipelines::culls(Pass::Opaque, Features::CUBE_FACES).collect();
        assert!(prepared.contains(&toward));
        assert!(prepared.contains(&sky));
        assert!(prepared.contains(&CasterCull {
            cull: None,
            back_faces_only: false,
        }));
    }

    #[test]
    fn terrain_pages_and_ray_layouts_bind_single_page_texture() {
        assert_eq!(crate::terrain_pages::BINDINGS.len(), 1);
        assert_eq!(crate::ray_shadows::PAGES_BINDINGS.len(), 1);
        let run_entries: Vec<_> = texel_runs().collect();
        // 1 terrain page texture + 1 ground marks texture (7 fewer than before
        // cube faces moved to their dedicated storage buffer).
        assert_eq!(run_entries.len(), 2);
        assert!(run_entries
            .iter()
            .all(|entry| matches!(entry.ty, wgpu::BindingType::Texture { .. })));
    }
}
