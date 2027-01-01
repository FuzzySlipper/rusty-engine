//! Typed, handle-keyed GPU tables. This is the layout family modules extend.
//!
//! | Table | Key | Row | Filled by |
//! |---|---|---|---|
//! | `textures` | texture id | GPU texture view, sampler and pixel size | `DefineTexture` / `ReleaseTexture` |
//! | `materials` | material id | descriptor and bind group, shared with the parts drawing them; a definition waiting for what it draws with | `DefineMaterial` / `ReleaseMaterial` |
//! | `static_meshes` | static mesh asset id | vertex/index buffers, groups, default slots, local bounds, shared with the parts drawing them | `DefineStaticMesh` / `ReleaseStaticMesh` |
//! | `payload_meshes` | node handle | vertex/index buffers of a primitive's replaced payload or line, shared with its parts; its distance field | `ReplaceMeshPayload`, `Create` (line) |
//! | `nodes` | `RenderHandle` | parent, children, local and world transform, visibility, layer, kind, owned parts | `Create*`, `Update`, `Destroy`, `SetParentJoint`, `UpdateLight`, `SetMaterialInstanceParameters` |
//! | `users` | asset or material name id (`names`) | the nodes whose parts name it, defined or not | derived from nodes |
//! | `parts` | `PartId` (dense) | one drawable (node, mesh group, material), its GPU `PartRow`, and its draw state (class, batch key, bounds, visibility, layer) | derived from nodes |
//! | `atlases` | atlas name id (`names`) | retained descriptor and its texture's name id | `DefineSpriteAtlas` / `ReleaseSpriteAtlas` |
//! | `names` | asset or texture id | dense name id, assigned at apply | any op naming an atlas or sprite texture |
//! | `animated_assets` | animated mesh asset id | decoded GLB (nodes, skins, rest pose), uploaded unskinned primitives, GLB materials and textures | `DefineAnimatedMesh` / `ReleaseAnimatedMesh` |
//! | `animated` | `RenderHandle` | the evaluated pose it draws, skinned vertex buffers | `CreateAnimatedMeshInstance`, `SetEvaluatedPose`, `SetAnimatedMeshInspection` |
//! | `environment` | (single) | background colour or equirectangular sky (with blend) | `SetBackgroundColor` / `SetSkyBackground` |
//! | `fog`, `tone_mapping` | (single) | distance fog; exposure and tone mapping operator | `SetFog` / `SetToneMapping` |
//! | `bloom`, `auto_exposure` | (single) | the finish pass's bloom and auto exposure | `SetBloom` / `SetAutoExposure` |
//! | `color_grading` | (single) | white balance, contrast and saturation before the tone mapping operator | `SetColorGrading` |
//! | `atmosphere` | (single) | height fog, sun haze and the sun in the sky | `SetAtmosphere` |
//! | `sun_shafts` | (single) | the finish pass's sun shafts | `SetSunShafts` |
//! | `moons` | slot | the moons in the sky | `SetMoon` |
//! | `stars` | (single) | the star field in the sky | `SetStars` |
//! | `wind` | (single) | the scene's wind, in the frame uniform | `SetWind` |
//! | `clouds` | (single) | the sky's cloud layer and its shade on the ground | `SetClouds` |
//! | `wetness` | (single) | how wet the scene's surfaces are, in the frame uniform | `SetWetness` |
//! | `snow` | (single) | the snow lying on the scene's surfaces, in the frame uniform | `SetSnow` |
//! | `backdrop` | (single) | the backdrop layer's link to the world's cameras | `SetBackdrop` |
//! | `precipitation` | (single) | rain or snow around the camera, drawn over the finished picture | `SetPrecipitation` |
//! | `image_effect` | (single) | a product image effect over each primary view's picture | `SetImageEffect` |
//! | `sky_light` | (single) | the sky's light: the background as an environment (`sky_light.rs`) | `SetSkyLight` |
//!
//! | `parts_rigs` | parts rig asset id (`names`) | each drawable's page, UVs, triangles and page region; the pages' texture name ids | `DefinePartsRig` / `ReleasePartsRig` |
//!
//! | `sprites` | `RenderHandle` | membership: the nodes of kind `Sprite` and `PartsRig` (`effects.rs`) | `CreateSprite`, `CreatePartsRig`, `Destroy` (subtree) |
//!
//! Animated meshes and sprites are nodes (they take part in the hierarchy,
//! transforms and visibility) whose kind a family module realizes; their
//! descriptors wait in the node row until then.
//!
//! Draw lists (`batch.rs`) read the dense part state only: parts sharing a
//! batch key draw as one instanced run.
//!
//! A transform or visibility change marks its node; `prepare` recomputes that
//! subtree's world rows and uploads only those `PartRow`s. Defining,
//! redefining or releasing an asset or material re-derives the nodes naming
//! it (`users`). Nothing is re-derived for unchanged nodes.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use glam::{Mat4, Vec3};
use render_model::{
    AnimatedMeshInstanceDescriptor, CubeFacesPayload, Geometry, LightDescriptor, Material,
    MaterialInstanceParameters, MeshStream, RenderHandle, RenderLayer, RenderMaterialDescriptor,
    SceneEnvironment, ShadowCasting, SpriteAtlasDescriptor, SpriteInstanceDescriptor,
    StaticMeshAsset,
};

use svc_cube_faces::{CubeMesh, FACE_INDICES, FACE_VERTICES};

use crate::animated::{AnimatedAssetRow, AnimatedInstance};
use crate::arena::BufferRange;
use crate::batch::copies_may_cast;
use crate::ids::{IdMap, IdSet, PartSet};
use crate::shaders::Features;
use crate::volumes::{FaceLamp, GlowingFace, Sees};
use crate::Instant;

pub(crate) struct GpuTexture {
    /// The texture itself: decals view it as an array and copy it into
    /// their pages (`decals.rs`).
    pub texture: wgpu::Texture,
    /// Magnified nearest (`TextureFilter::Nearest`, `NearestMipmapped`).
    pub nearest: bool,
    /// The base level, for sky, sprites, particles and any other sampling
    /// whose coordinates jump (a panorama's seam, atlas frames).
    pub view: wgpu::TextureView,
    pub sampler: wgpu::Sampler,
    /// Pixel size; voxel atlas regions are resolved against it.
    pub size: (u32, u32),
    /// Its samplers repeat (`TextureWrap::Repeat`) rather than clamp.
    pub repeat: bool,
    /// Every mip level with a trilinear sampler, for material sampling; None
    /// for nearest-filtered and single-level textures.
    pub mipped: Option<(wgpu::TextureView, wgpu::Sampler)>,
}

impl GpuTexture {
    /// What a material samples: the mip chain when there is one.
    pub fn material_binding(&self) -> (&wgpu::TextureView, &wgpu::Sampler) {
        match &self.mipped {
            Some((view, sampler)) => (view, sampler),
            None => (&self.view, &self.sampler),
        }
    }
}

/// A material as it was realized. A definition makes a new one, but for one
/// that is new only in what its product shader reads (`Materials::repaint`).
/// The parts drawing it share it with the table, so a part kept while its
/// node's new ones wait draws the definition it drew with.
pub(crate) struct MaterialRow {
    /// The definition that made it: what its product shader reads since is in
    /// `bind_group` alone.
    pub descriptor: RenderMaterialDescriptor,
    bind_group: Mutex<wgpu::BindGroup>,
    /// None for one the renderer makes (a GLB's).
    basis: Option<MaterialBasis>,
    /// The standard shader features its pipelines compile.
    pub features: crate::shaders::Features,
    /// A GLB material's maps, kept for variants (matte inspection).
    pub maps: crate::apply::MaterialMaps,
    /// The texture-space length its triplanar sampling repeats by exactly,
    /// which its parts' texture origins wrap by (`texture_period`).
    pub texture_period: Option<f64>,
    /// A material's albedo and emission factors for the indirect light
    /// (`probes::material_mean`), of the definition this row draws: a
    /// product material's, or for one the renderer makes (a GLB's) white
    /// albedo and its emission map's mean.
    pub mean: Option<crate::probes::MaterialMean>,
}

/// What a material a product defined was realized from besides its descriptor.
#[derive(PartialEq)]
pub(crate) struct MaterialBasis {
    /// The textures it samples that are not its product shader's own.
    pub textures: Vec<Option<wgpu::TextureView>>,
    /// The soft ground of its layers and of snow, and how deep the deepest is.
    pub soft: [u8; render_model::SOFT_LAYERS],
    pub soft_snow: bool,
    pub deepest: f32,
}

impl MaterialRow {
    pub fn new(
        descriptor: RenderMaterialDescriptor,
        basis: Option<MaterialBasis>,
        bind_group: wgpu::BindGroup,
        features: crate::shaders::Features,
        maps: crate::apply::MaterialMaps,
        texture_period: Option<f64>,
        mean: crate::probes::MaterialMean,
    ) -> Self {
        Self {
            descriptor,
            bind_group: Mutex::new(bind_group),
            basis,
            features,
            maps,
            texture_period,
            mean: Some(mean),
        }
    }

    /// What it binds now.
    pub fn bind_group(&self) -> MutexGuard<'_, wgpu::BindGroup> {
        (self.bind_group.lock()).unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `descriptor` is its own but for what its product shader reads.
    fn repaints(&self, descriptor: &RenderMaterialDescriptor) -> bool {
        let (Some(own), Some(shader)) = (&self.descriptor.shader, &descriptor.shader) else {
            return false;
        };
        let shader = render_model::MaterialShaderDescriptor {
            parameters: own.parameters,
            textures: own.textures.clone(),
            ..shader.clone()
        };
        let as_own = RenderMaterialDescriptor {
            shader: Some(shader),
            ..descriptor.clone()
        };
        as_own == self.descriptor
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Topology {
    Triangles,
    Lines,
}

/// A payload mesh's coarse distance field: its box in mesh space, its bytes,
/// and the atlas brick it holds while the renderer traces fields
/// (`AmbientOcclusionPath::DistanceField`). The bytes stay so the setting
/// can turn on later without a republish.
pub(crate) struct MeshField {
    pub field_box: crate::distance_fields::FieldBox,
    pub data: Vec<u8>,
    pub slot: Option<u32>,
}

/// A mesh as it was uploaded. A definition makes a new one; the parts
/// drawing a static or payload mesh share it with its table, so parts kept
/// while their node's new ones wait draw the geometry they drew.
pub(crate) struct GpuMesh {
    pub vertices: BufferRange,
    pub indices: BufferRange,
    /// Where it lies in the device's mesh arena, or among the vertices the
    /// GPU skins (`arena.rs`), to be drawn from there with others: None for
    /// one that draws by itself, as a deformed mesh does, whose parts change
    /// shape in place.
    pub place: Option<crate::arena::Place>,
    pub topology: Topology,
    /// (material slot, first index, index count)
    pub groups: Vec<(u16, u32, u32)>,
    /// The names of the materials a static mesh binds its slots to; empty
    /// for payload meshes.
    pub slots: BTreeMap<u16, u32>,
    /// Local bounds of every vertex, for culling.
    pub bounds: Aabb,
    /// Positions and indices kept for bounds and wireframe edges.
    pub cpu: std::sync::Arc<CpuGeometry>,
    /// Line-list indices for wireframe parts, built on first use: every
    /// triangle's three edges.
    pub edges: std::sync::OnceLock<wgpu::Buffer>,
    /// A second vertex stream, tangent (xyz, handedness w) and `TEXCOORD_1`
    /// per vertex: only GLB primitives whose material reads them.
    pub extra: Option<BufferRange>,
    /// The payload's texture space, for triplanar materials.
    pub texture_space: Option<render_model::MeshTextureSpace>,
    /// Its terrain layer weights (LAYER_WEIGHTS,
    /// `pipelines::LAYER_WEIGHTS_SLOT`): sixteen unorm8 per vertex, for the
    /// layers of `layer_palette`.
    pub layer_weights: Option<BufferRange>,
    /// Scattered copies face the camera (`MeshPayloadDescriptor::billboard`).
    pub billboard: bool,
    /// The terrain layers its weights stand for, one per weight, packed
    /// for its parts' rows (`PartRow::palette`): empty for layers 0 to 15.
    pub layer_palette: [u32; 4],
    /// Its vertex colours' alpha is ambient occlusion rather than opacity
    /// (`MeshPayloadDescriptor::vertex_occlusion`); their rgb is a tint
    /// either way.
    pub vertex_occlusion: bool,
    /// Its geomorph (`render_model::MeshMorph`): the targets' vertex stream
    /// and the range, in the mesh's own units, over which it morphs.
    pub morph: Option<MorphStream>,
    /// Its product data (`render_model::MeshPayloadDescriptor::product_data`,
    /// PRODUCT_DATA, `pipelines::PRODUCT_DATA_SLOT`): a vec4 per vertex for
    /// a product shader.
    pub product_data: Option<wgpu::Buffer>,
    /// A water channel's bed depth and its morph change
    /// (`render_model::MeshPayloadDescriptor::water_bed`, WATER_BED,
    /// `pipelines::WATER_BED_SLOT`).
    pub water_bed: Option<wgpu::Buffer>,
    /// An animated instance's CPU-skinned vertices (SKINNED,
    /// `animated.rs`), or a static mesh instance's deformed payload
    /// (`apply.rs` `deformed_history`): what a pass writing motion reads as
    /// their previous frame's pose or shape.
    pub skinned: Option<SkinnedHistory>,
    /// The shape a deformed payload moves from, until a frame with motion
    /// has drawn its own: let go of while its parts share the mesh.
    pub deformed_from: Mutex<Option<BufferRange>>,
    /// Which pose the GPU has written into `vertices` (`skin.rs`), a number no
    /// other pose of any mesh has: with `cpu`, what a ray scene BLAS built
    /// from them was built from.
    pub revision: u64,
    /// The heightfield page it draws (TERRAIN_PAGE, `terrain_pages.rs`):
    /// then it has no vertex stream, its indices are the patch every tile of
    /// its size draws, and each group draws the triangles of its own
    /// material out of all of them.
    pub terrain: Option<Arc<crate::terrain_pages::TerrainPage>>,
    /// The faces it draws (CUBE_FACES, `cube_pages.rs`): then it has no
    /// vertex stream, and its indices are those every such mesh draws.
    pub cubes: Option<crate::cube_pages::CubePage>,
    /// What the patches of its marked ground are made from
    /// (`ground_marks/meshes.rs`): a payload's whose streams are in memory.
    pub corners: Option<crate::ground_marks::MeshCorners>,
    /// Solid boundaries of this cube mesh are closed (`CubeFacesPayload::closed_solid`).
    pub closed_solid: bool,
    /// Drawn material slots whose voxels were all `non_occluding` when meshed.
    pub non_occluding_slots: Vec<u16>,
}

/// A skinned mesh's vertices as the last frame with motion drew them
/// (`animated.rs`). One the GPU skins keeps its place, and `previous` is its
/// part of the buffer beside it that the kernel copies them into
/// (`skin.rs`), for as long as frames draw motion. For one the CPU skins a
/// new pose is written into another buffer of their size, so the drawn one
/// stays as it was: at most one more per varying mesh, and none while no
/// frame draws motion. A deformed payload's new
/// shape is a new mesh, which keeps the drawn one in
/// `GpuMesh::deformed_from`.
#[derive(Default)]
pub(crate) struct SkinnedHistory {
    /// The vertices the last frame with motion drew. Skinned on the CPU, only
    /// while a newer pose is in `GpuMesh::vertices`: none once that one has
    /// been drawn.
    pub previous: Option<BufferRange>,
    /// `previous`'s positions, for laying them out again when the cuts
    /// change which vertices the mesh holds.
    pub previous_positions: Option<std::sync::Arc<CpuGeometry>>,
    /// The other buffer, kept for the next pose while `previous` is none.
    pub spare: Option<BufferRange>,
}

/// A mesh's morph targets on the GPU (`MORPH`, the second vertex stream:
/// height change, target normal x and z; none for a heightfield page, which
/// holds its own) and its range.
pub(crate) struct MorphStream {
    pub targets: Option<wgpu::Buffer>,
    pub start: f32,
    pub end: f32,
}

impl GpuMesh {
    /// Triangles in no group, which draw by themselves.
    pub fn plain(
        vertices: BufferRange,
        indices: BufferRange,
        cpu: Arc<CpuGeometry>,
        bounds: Aabb,
    ) -> Self {
        Self {
            vertices,
            indices,
            place: None,
            topology: Topology::Triangles,
            groups: Vec::new(),
            slots: BTreeMap::new(),
            bounds,
            cpu,
            edges: Default::default(),
            extra: None,
            texture_space: None,
            layer_weights: None,
            billboard: false,
            layer_palette: IDENTITY_PALETTE,
            vertex_occlusion: false,
            morph: None,
            product_data: None,
            water_bed: None,
            skinned: None,
            deformed_from: Default::default(),
            revision: 0,
            terrain: None,
            cubes: None,
            corners: None,
            closed_solid: false,
            non_occluding_slots: Vec::new(),
        }
    }

    /// The standard shader features the mesh's vertex streams need.
    pub fn features(&self) -> crate::shaders::Features {
        self.terrain
            .as_ref()
            .map_or(crate::shaders::Features::default(), |page| page.features())
            .with(
                crate::shaders::Features::VERTEX_TANGENTS,
                self.extra.is_some(),
            )
            .with(
                crate::shaders::Features::LAYER_WEIGHTS,
                self.layer_weights.is_some(),
            )
            .with(
                crate::shaders::Features::VERTEX_OCCLUSION,
                self.vertex_occlusion,
            )
            .with(crate::shaders::Features::MORPH, self.morph.is_some())
            .with(crate::shaders::Features::CUBE_FACES, self.cubes.is_some())
            .with(
                crate::shaders::Features::PRODUCT_DATA,
                self.product_data.is_some(),
            )
            .with(
                crate::shaders::Features::WATER_BED,
                self.water_bed.is_some(),
            )
            .with(crate::shaders::Features::SKINNED, self.skinned.is_some())
            .with(
                crate::shaders::Features::PLANE_UVS,
                self.texture_space.is_some_and(|space| space.plane_uvs),
            )
    }

    /// The shape a deformed payload moves from.
    pub fn deformed_from(&self) -> MutexGuard<'_, Option<BufferRange>> {
        self.deformed_from
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Its vertices in their buffer, for a vertex buffer binding.
    pub fn vertex_slice(&self) -> wgpu::BufferSlice<'_> {
        self.vertices.slice()
    }

    /// Its layer weights, for a vertex buffer binding at
    /// `pipelines::LAYER_WEIGHTS_SLOT`.
    pub fn layer_weights_stream(&self) -> Option<wgpu::BufferSlice<'_>> {
        self.layer_weights.as_ref().map(BufferRange::slice)
    }

    /// The previous vertices' slot: after the mesh's own streams.
    pub fn previous_slot(&self) -> u32 {
        1 + u32::from(self.second_stream().is_some())
    }

    /// The vertex stream bound after the interleaved one: tangents or a
    /// morph's targets.
    pub fn second_stream(&self) -> Option<wgpu::BufferSlice<'_>> {
        self.extra.as_ref().map(BufferRange::slice).or(self
            .morph
            .as_ref()
            .and_then(|morph| morph.targets.as_ref())
            .map(|targets| targets.slice(..)))
    }

    /// Its place in an arena, to draw it from there. None for one that
    /// binds a stream of its own beside the interleaved one, whose vertices
    /// do not start where these do in their buffer.
    pub fn shared(&self) -> Option<crate::arena::Place> {
        use crate::arena::Streams;
        self.place.filter(|place| {
            let posed = matches!(place.streams, Streams::Posed { .. });
            self.terrain.is_none()
                && self.second_stream().is_some()
                    == (place.streams == Streams::Posed { extra: true })
                && self.layer_weights.is_some() == (place.streams == Streams::Weighted)
                && self.product_data.is_none()
                && self.water_bed.is_none()
                && self.skinned.is_some() == posed
        })
    }

    /// What a part that draws it from its index `first` on has for a palette
    /// (`PartRow::palette`).
    pub fn palette(&self, first: u32) -> [u32; 4] {
        (self.cubes.as_ref()).map_or(self.layer_palette, |cubes| cubes.palette(first))
    }

    /// The triangles its parts' indices are, for a line along each of their
    /// edges.
    pub fn drawn_indices(&self) -> Cow<'_, [u32]> {
        match &self.cubes {
            Some(cubes) => Cow::Owned(crate::cube_pages::quads(cubes.faces).collect()),
            None => self.cpu.indices(),
        }
    }

    /// The bytes on the GPU that are its own.
    pub fn gpu_bytes(&self) -> u64 {
        match (&self.cubes, &self.terrain) {
            (Some(cubes), _) => cubes.bytes(),
            // A page's texels and the patch it shares are the pages' own
            // (`GpuReadout::terrain_pages`).
            (None, Some(_)) => 0,
            (None, None) => self.vertices.size + self.indices.size,
        }
    }

    /// The mesh with triangles of its own to read: itself, or its page
    /// expanded. A mesh of cubes is itself, whose readers read its faces.
    pub fn as_triangles(&self, gpu: &crate::Gpu) -> Option<&Self> {
        match &self.terrain {
            Some(page) => page.triangles(gpu).map(|mesh| &**mesh),
            None => Some(self),
        }
    }

    /// The first index and count `part`, which draws this mesh, has in
    /// `triangles` (`as_triangles`).
    pub fn triangle_range(&self, part: &Part, triangles: &Self) -> (u32, u32) {
        match &self.terrain {
            Some(_) => self.owned_range(part.owner, triangles),
            None => (part.first_index, part.index_count),
        }
    }

    /// `triangle_range` of a page's part drawing its material `owner`.
    pub fn owned_range(&self, owner: u32, triangles: &Self) -> (u32, u32) {
        self.groups
            .get(owner as usize)
            .and_then(|(slot, ..)| triangles.groups.iter().find(|(drawn, ..)| drawn == slot))
            .map_or((0, 0), |(_, first, count)| (*first, *count))
    }

    /// Bind the arena's buffers it shares, to draw it by its place there
    /// ([`Self::shared`]).
    pub fn bind_shared(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        cube_indices: Option<&wgpu::Buffer>,
    ) {
        if self.cubes.is_some() {
            let indices = cube_indices.unwrap_or(&self.indices.buffer);
            pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
            return;
        }
        pass.set_vertex_buffer(0, self.vertices.buffer.slice(..));
        if let Some(extra) = &self.extra {
            pass.set_vertex_buffer(1, extra.buffer.slice(..));
        }
        if let Some(history) = &self.skinned {
            let previous = history.previous.as_ref().unwrap_or(&self.vertices);
            pass.set_vertex_buffer(self.previous_slot(), previous.buffer.slice(..));
        }
        if let Some(weights) = &self.layer_weights {
            pass.set_vertex_buffer(
                crate::pipelines::LAYER_WEIGHTS_SLOT,
                weights.buffer.slice(..),
            );
        }
        pass.set_index_buffer(self.indices.buffer.slice(..), wgpu::IndexFormat::Uint32);
    }

    /// Bind its vertex streams at their slots (`pipelines::mesh_buffers`).
    pub fn bind_streams(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.terrain.is_some() || self.cubes.is_some() {
            return;
        }
        pass.set_vertex_buffer(0, self.vertex_slice());
        if let Some(second) = self.second_stream() {
            pass.set_vertex_buffer(1, second);
        }
        if let Some(skinned) = &self.skinned {
            // The last frame's vertices, or its own while they have not
            // changed since.
            let deformed = self.deformed_from();
            let previous = skinned.previous.as_ref().or(deformed.as_ref());
            pass.set_vertex_buffer(
                self.previous_slot(),
                previous.unwrap_or(&self.vertices).slice(),
            );
        }
        if let Some(weights) = self.layer_weights_stream() {
            pass.set_vertex_buffer(crate::pipelines::LAYER_WEIGHTS_SLOT, weights);
        }
        if let Some(data) = &self.product_data {
            pass.set_vertex_buffer(crate::pipelines::PRODUCT_DATA_SLOT, data.slice(..));
        }
        if let Some(bed) = &self.water_bed {
            pass.set_vertex_buffer(crate::pipelines::WATER_BED_SLOT, bed.slice(..));
        }
    }
}

/// A mesh's triangles on the CPU.
pub(crate) enum CpuGeometry {
    Held(Triangles),
    /// Shared with the payload they came in, and so with the scene they are
    /// of where that keeps them.
    Shared(MeshStream<f32>, MeshStream<u32>),
    /// A heightfield page's, expanded from its samples when they are first
    /// read.
    Page(Arc<StaticMeshAsset>, OnceLock<Triangles>),
    /// A mesh of cubes', expanded from its faces at every reading.
    Cubes(CubeFacesPayload),
}

pub(crate) struct Triangles {
    positions: Vec<Vec3>,
    indices: Vec<u32>,
    /// A page's index range for each of its materials (`Part::owner`).
    owned: Vec<(u32, u32)>,
}

impl CpuGeometry {
    pub fn new(positions: Vec<Vec3>, indices: Vec<u32>) -> Self {
        Self::Held(Triangles {
            positions,
            indices,
            owned: Vec::new(),
        })
    }

    pub fn page(asset: Arc<StaticMeshAsset>) -> Self {
        Self::Page(asset, OnceLock::new())
    }

    /// Its triangles as they lie in memory; none of a mesh of cubes, whose
    /// faces come back instead.
    fn held(&self) -> Result<(&[Vec3], &[u32]), CubeMesh<'_>> {
        match self {
            Self::Held(held) => Ok((&held.positions, &held.indices)),
            Self::Shared(positions, indices) => Ok((bytemuck::cast_slice(positions), indices)),
            Self::Page(asset, held) => {
                let held = Self::expanded(asset, held);
                Ok((&held.positions, &held.indices))
            }
            Self::Cubes(cubes) => Err(CubeMesh {
                faces: &cubes.faces,
                shape: cubes.shape,
            }),
        }
    }

    fn expanded<'a>(asset: &StaticMeshAsset, held: &'a OnceLock<Triangles>) -> &'a Triangles {
        held.get_or_init(|| {
            let (positions, indices, owned) = crate::heightfield_mesh::triangles(&asset.payload);
            Triangles {
                positions,
                indices,
                owned,
            }
        })
    }

    pub fn positions(&self) -> Cow<'_, [Vec3]> {
        match self.held() {
            Ok((positions, _)) => Cow::Borrowed(positions),
            Err(mesh) => {
                let corners = mesh
                    .faces
                    .iter()
                    .flat_map(|face| mesh.shape.positions(*face));
                Cow::Owned(corners.map(Vec3::from_array).collect())
            }
        }
    }

    pub fn indices(&self) -> Cow<'_, [u32]> {
        match self.held() {
            Ok((_, indices)) => Cow::Borrowed(indices),
            Err(mesh) => Cow::Owned(mesh.indices()),
        }
    }

    pub fn vertex_count(&self) -> usize {
        match self.held() {
            Ok((positions, _)) => positions.len(),
            Err(mesh) => mesh.faces.len() * FACE_VERTICES,
        }
    }

    pub fn index_count(&self) -> usize {
        match self.held() {
            Ok((_, indices)) => indices.len(),
            Err(mesh) => mesh.faces.len() * FACE_INDICES,
        }
    }

    /// Bytes it holds now, those it shares with a payload included.
    pub fn bytes(&self) -> u64 {
        let bytes = |held: &Triangles| size_of_val(&held.positions[..]) + held.indices.len() * 4;
        (match self {
            Self::Held(held) => bytes(held),
            Self::Shared(positions, indices) => (positions.len() + indices.len()) * 4,
            Self::Page(_, held) => held.get().map_or(0, bytes),
            Self::Cubes(cubes) => size_of_val(&cubes.faces[..]),
        }) as u64
    }

    /// The indices a part draws: `count` from `first`, or on a page those of
    /// the material `first` places (`Reading::first`).
    pub fn range(&self, first: u32, count: u32) -> std::ops::Range<usize> {
        let (first, count) = match self {
            Self::Page(asset, held) => {
                let owned = &Self::expanded(asset, held).owned;
                owned.get(first as usize).copied().unwrap_or((0, 0))
            }
            _ => (first, count),
        };
        let end = self.index_count();
        (first as usize).min(end)..((first + count) as usize).min(end)
    }

    /// The corners of the triangles of a range of its indices, reading no
    /// more than those. A mesh of cubes' starts and ends with a face.
    pub fn corners(&self, range: std::ops::Range<usize>) -> Corners<'_> {
        match self.held() {
            Ok((positions, indices)) => Corners::Held {
                positions,
                indices: &indices[range],
            },
            Err(mesh) => Corners::Cubes(CubeMesh {
                faces: &mesh.faces[range.start / FACE_INDICES..range.end / FACE_INDICES],
                shape: mesh.shape,
            }),
        }
    }
}

/// The corners of some triangles of a mesh, read as often as is asked.
#[derive(Clone, Copy)]
pub(crate) enum Corners<'a> {
    Held {
        positions: &'a [Vec3],
        indices: &'a [u32],
    },
    Cubes(CubeMesh<'a>),
}

impl<'a> Corners<'a> {
    pub fn len(&self) -> usize {
        match self {
            Self::Held { indices, .. } => indices.len() / 3,
            Self::Cubes(mesh) => mesh.faces.len() * FACE_INDICES / 3,
        }
    }

    pub fn iter(self) -> impl Iterator<Item = [Vec3; 3]> + 'a {
        let (held, cubes) = match self {
            Self::Held { positions, indices } => (Some((positions, indices)), None),
            Self::Cubes(mesh) => (None, Some(mesh)),
        };
        let held = held.into_iter().flat_map(|(positions, indices)| {
            let triangles = indices.as_chunks::<3>().0.iter();
            triangles.map(|corners| corners.map(|index| positions[index as usize]))
        });
        let cubes = cubes.into_iter().flat_map(|CubeMesh { faces, shape }| {
            faces.iter().flat_map(move |face| {
                let corners = shape.positions(*face).map(Vec3::from_array);
                let [a, b, c, d, e, f] = shape
                    .triangles(*face)
                    .map(|corner| corners[corner as usize]);
                [[a, b, c], [d, e, f]]
            })
        });
        held.chain(cubes)
    }
}

/// An axis-aligned box. `EMPTY` (min > max) contains nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub const EMPTY: Self = Self {
        min: Vec3::splat(f32::MAX),
        max: Vec3::splat(f32::MIN),
    };

    pub fn is_empty(&self) -> bool {
        self.min.x > self.max.x
    }

    /// How far its furthest corner is.
    pub fn furthest(&self, from: Vec3) -> f32 {
        let (low, high) = ((self.min - from).abs(), (self.max - from).abs());
        low.max(high).length()
    }

    pub fn include(&mut self, point: Vec3) {
        self.min = self.min.min(point);
        self.max = self.max.max(point);
    }

    /// The box holding both (an empty one adds nothing).
    pub fn union(&self, other: &Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    /// The world box of this local box under `world`.
    pub fn transformed(&self, world: &Mat4) -> Self {
        if self.is_empty() {
            return *self;
        }
        let center = world.transform_point3((self.min + self.max) * 0.5);
        let half = (self.max - self.min) * 0.5;
        let abs = glam::Mat3::from_cols(
            world.x_axis.truncate().abs(),
            world.y_axis.truncate().abs(),
            world.z_axis.truncate().abs(),
        );
        let half = abs * half;
        Self {
            min: center - half,
            max: center + half,
        }
    }

    /// Move this box.
    pub fn shift(&mut self, by: Vec3) {
        self.min += by;
        self.max += by;
    }

    /// This box grown by `margin` on every side (an empty one stays empty).
    pub fn grown(&self, margin: f32) -> Self {
        if self.is_empty() {
            return *self;
        }
        Self {
            min: self.min - Vec3::splat(margin),
            max: self.max + Vec3::splat(margin),
        }
    }
}

/// Which mesh a part draws. Asset names are resolved to their `names` ids
/// when the part is built, so drawing indexes tables and hashes no string.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum MeshRef {
    Static(u32),
    Payload(RenderHandle),
    Builtin(Builtin),
    /// The patch every heightfield page of one shape draws
    /// (`TerrainPage::shape`): a batch's mesh, never a part's own.
    TerrainPatch(u32),
    /// An animated asset's primitive as uploaded: (asset, mesh, primitive).
    AnimatedRigid(u32, u32, u32),
    /// An instance's own skinned or morphed primitive: (instance, GLB node,
    /// primitive).
    AnimatedSkinned(RenderHandle, u32, u32),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Builtin {
    Cube,
    Sphere,
    Quad,
    /// The corners of a card (`impostor.rs`), a left and a right one at each
    /// level: eight of a near card's outline, four of any other's.
    NearCard,
    Card,
    Point,
}

/// Which material bind group a part uses.
#[derive(Clone)]
pub(crate) enum MaterialRef {
    /// A retained material's `names` id and the realization the part draws.
    Retained(u32, Arc<MaterialRow>),
    /// Primitive nodes: flat colour, no lighting (a basic material).
    Unlit,
    /// Payload groups with no `voxel-material/<slot>` descriptor: lit, untextured.
    LitFallback,
    /// A voxel volume's box: every volume's materials at once (`volumes.rs`),
    /// and which of the draws of a volume it is.
    Volume(VolumeDraw),
    /// The same box for the faces of one material, which its product shader
    /// shades: its `names` id and realization (`volume_product.wgsl`).
    Cells(u32, Arc<MaterialRow>),
}

/// What a volume may compile in for the materials of its cells
/// (`VolumeMaterials::features`).
const MATERIAL_FEATURES: [Features; 5] = [
    Features::SCREEN_REFLECTION,
    Features::GLASS_REFRACTION,
    Features::STOCHASTIC_TILING,
    Features::FOLIAGE,
    Features::PRODUCT_CELLS,
];

/// What of a voxel volume a part draws (`volumes.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VolumeDraw {
    /// What of its cells draws opaque.
    Opaque {
        /// Past the holes and the blended faces of others.
        through: bool,
        /// What its materials have it compile in.
        features: Features,
    },
    /// Its blended faces.
    Blended { features: Features },
}

impl VolumeDraw {
    /// The draws of a volume a ray `sees` so.
    pub fn of(sees: Sees) -> impl Iterator<Item = Self> {
        let opaque = Self::Opaque {
            through: sees.through || sees.blended,
            features: sees.features,
        };
        let blended = Self::Blended {
            features: sees.blended_features,
        };
        std::iter::once(opaque).chain(sees.blended.then_some(blended))
    }

    /// The draws of the bodies that may be made of some of its cells.
    pub fn of_pieces(sees: Sees) -> impl Iterator<Item = Self> {
        let subsets_of = |present: Features| {
            (0..1 << MATERIAL_FEATURES.len()).filter_map(move |some: usize| {
                (MATERIAL_FEATURES.iter().enumerate())
                    .filter(|(index, _)| some >> index & 1 != 0)
                    .try_fold(Features::default(), |features, (_, &feature)| {
                        let is = present.contains(feature);
                        is.then_some(features | feature)
                    })
            })
        };
        let through = usize::from(sees.through || sees.blended);
        let opaque = subsets_of(sees.features).flat_map(move |features| {
            ([false, true].into_iter().take(1 + through))
                .map(move |through| Self::Opaque { through, features })
        });
        let blended = sees
            .blended
            .then(|| subsets_of(sees.blended_features).map(|features| Self::Blended { features }));
        opaque.chain(blended.into_iter().flatten())
    }

    pub fn features(self) -> Features {
        match self {
            Self::Opaque { through, features } => {
                (Features::VOLUME | features).with(Features::MASK, through)
            }
            Self::Blended { features } => {
                Features::VOLUME | Features::MASK | Features::BLENDED_CELLS | features
            }
        }
    }

    pub fn order(self) -> usize {
        let (kind, features) = match self {
            Self::Opaque { through, features } => (usize::from(through), features),
            Self::Blended { features } => (2, features),
        };
        (MATERIAL_FEATURES.iter()).fold(kind, |order, &feature| {
            order << 1 | usize::from(features.contains(feature))
        })
    }
}

impl MaterialRef {
    /// One number per material, for ordering draws by material.
    pub fn order(&self) -> u32 {
        self.bound().0
    }

    /// What tells one material bind group from another: its material, then
    /// its realization.
    pub fn bound(&self) -> (u32, usize) {
        match self {
            Self::Retained(id, row) | Self::Cells(id, row) => (*id, Arc::as_ptr(row) as usize),
            Self::Unlit => (u32::MAX, 0),
            Self::LitFallback => (u32::MAX - 1, 0),
            Self::Volume(draw) => (u32::MAX - 2, draw.order()),
        }
    }
}

/// Two parts draw one material when they share its realization.
impl PartialEq for MaterialRef {
    fn eq(&self, other: &Self) -> bool {
        self.bound() == other.bound()
    }
}

impl Eq for MaterialRef {}

impl std::hash::Hash for MaterialRef {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.bound().hash(state);
    }
}

pub(crate) enum NodeKind {
    Group,
    Primitive {
        geometry: Geometry,
        material: Material,
        has_payload: bool,
    },
    /// The mesh and the materials it draws other slots with, by `Names` id.
    StaticMesh {
        asset: u32,
        overrides: BTreeMap<u16, u32>,
        parameters: BTreeMap<u16, MaterialInstanceParameters>,
    },
    Light(LightDescriptor),
    AnimatedMesh(Box<AnimatedMeshInstanceDescriptor>),
    Sprite(Box<SpriteRow>),
    /// A parts rig (`parts_rigs.rs`): drawn by the effects family as sprites
    /// are.
    PartsRig(Box<crate::parts_rigs::PartsRigRow>),
    /// Scattered copies of a static mesh (`render_model::scatter`).
    Scatter(Box<render_model::ScatterPatchDescriptor>),
    /// An instance of the voxel volume it names (`volumes.rs`).
    VoxelVolume(String),
}

/// One node's GPU-side row: a derived twin of `PresentationWorld`'s node,
/// rebuilt from deltas, never an authority. It holds only what encoding a
/// view needs: hierarchy links (parent, joint parent, children),
/// local and propagated world matrices, visibility and layer, the realized
/// kind, and the node's parts. Gameplay-facing facts, entity or product
/// identities and anything read back by another crate do not belong here and
/// are refused at review.
/// Dense ids for atlas and texture names, assigned at apply time so frame
/// paths index and compare integers instead of hashing strings. An id stays
/// bound to its name; the table grows with the distinct names seen.
#[derive(Default)]
pub(crate) struct Names {
    ids: IdMap<String, u32>,
    names: Vec<String>,
}

impl Names {
    pub fn id(&mut self, name: &str) -> u32 {
        if let Some(id) = self.ids.get(name) {
            return *id;
        }
        let id = self.names.len() as u32;
        self.ids.insert(name.to_owned(), id);
        self.names.push(name.to_owned());
        id
    }

    /// The material each slot is bound to.
    pub fn of_slots(&mut self, slots: &[render_model::MeshMaterialSlot]) -> BTreeMap<u16, u32> {
        (slots.iter())
            .map(|slot| (slot.slot, self.id(&slot.material)))
            .collect()
    }

    pub fn get(&self, name: &str) -> Option<u32> {
        self.ids.get(name).copied()
    }

    pub fn name(&self, id: u32) -> &str {
        &self.names[id as usize]
    }
}

/// Rows by `Names` id. A name keeps its slot across redefinition and a
/// release empties it, so frame paths index instead of hashing names.
pub(crate) struct Slots<T> {
    rows: Vec<Option<T>>,
}

impl<T> Default for Slots<T> {
    fn default() -> Self {
        Self { rows: Vec::new() }
    }
}

impl<T> Slots<T> {
    pub fn get(&self, id: u32) -> Option<&T> {
        self.rows.get(id as usize)?.as_ref()
    }

    /// Insert or replace the row, returning the one it replaced.
    pub fn insert(&mut self, id: u32, row: T) -> Option<T> {
        let index = id as usize;
        if self.rows.len() <= index {
            self.rows.resize_with(index + 1, || None);
        }
        self.rows[index].replace(row)
    }

    pub fn remove(&mut self, id: u32) -> Option<T> {
        self.rows.get_mut(id as usize)?.take()
    }

    pub fn values(&self) -> impl Iterator<Item = &T> {
        self.rows.iter().flatten()
    }

    pub fn ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.is_some())
            .map(|(id, _)| id as u32)
    }

    pub fn len(&self) -> usize {
        self.values().count()
    }
}

/// A node's own mesh, and its distance field (`distance_fields.rs`).
pub(crate) struct PayloadRow {
    pub mesh: Arc<GpuMesh>,
    pub distance_field: Option<MeshField>,
}

/// Material rows by `Names` id, with the materials sampling each texture: a
/// texture defined again rebinds those materials alone, rather than walking
/// a row for every name the renderer has ever seen.
#[derive(Default)]
pub(crate) struct Materials {
    rows: Slots<Arc<MaterialRow>>,
    sampling: HashMap<String, BTreeSet<u32>>,
    /// Materials whose last definition waits for a texture it samples to be
    /// prepared, or for the end of its call (`Renderer::define_material`):
    /// what names one draws its row meanwhile, the definition before, and
    /// waits itself without one.
    waiting: BTreeMap<u32, RenderMaterialDescriptor>,
    /// The last definitions of those painted again since their rows were made.
    repainted: BTreeMap<u32, RenderMaterialDescriptor>,
}

/// Reads go to the rows; writes go through `Materials`, which keeps the index.
impl std::ops::Deref for Materials {
    type Target = Slots<Arc<MaterialRow>>;

    fn deref(&self) -> &Self::Target {
        &self.rows
    }
}

impl Materials {
    /// Insert or replace the row: its last definition waits no more.
    pub fn insert(&mut self, id: u32, row: MaterialRow) {
        self.remove(id);
        self.samples(id, &row.descriptor);
        self.rows.insert(id, Arc::new(row));
    }

    fn samples(&mut self, id: u32, descriptor: &RenderMaterialDescriptor) {
        for texture in descriptor.textures() {
            self.sampling.entry(texture.clone()).or_default().insert(id);
        }
    }

    fn samples_no_more(&mut self, id: u32, descriptor: &RenderMaterialDescriptor) {
        for texture in descriptor.textures() {
            if let Some(materials) = self.sampling.get_mut(texture) {
                materials.remove(&id);
                if materials.is_empty() {
                    self.sampling.remove(texture);
                }
            }
        }
    }

    /// Have the row bind `bind_group`, if its last definition is new only in
    /// what the product shader reads: nothing else is taken from that, so the
    /// parts drawing it stay as they are. A game moves a light map over its
    /// whole ground so, several times a second (#13337).
    pub fn repaint(
        &mut self,
        id: u32,
        descriptor: &RenderMaterialDescriptor,
        basis: Option<&MaterialBasis>,
        features: crate::shaders::Features,
        bind_group: &wgpu::BindGroup,
    ) -> bool {
        let same = |row: &&Arc<MaterialRow>| {
            basis.is_some()
                && row.basis.as_ref() == basis
                && row.features == features
                && row.repaints(descriptor)
        };
        let Some(row) = self.rows.get(id).filter(same).cloned() else {
            return false;
        };
        *row.bind_group() = bind_group.clone();
        self.waiting.remove(&id);
        let before = self.repainted.insert(id, descriptor.clone());
        self.samples_no_more(id, before.as_ref().unwrap_or(&row.descriptor));
        self.samples(id, descriptor);
        true
    }

    /// The last definition of a row's.
    pub fn last(&self, id: u32) -> Option<&RenderMaterialDescriptor> {
        let row = self.rows.get(id)?;
        Some(self.repainted.get(&id).unwrap_or(&row.descriptor))
    }

    /// Whether there was one, a row or a definition waiting to be one.
    pub fn remove(&mut self, id: u32) -> bool {
        let waited = self.waiting.remove(&id).is_some();
        let Some(removed) = self.rows.remove(id) else {
            return waited;
        };
        let repainted = self.repainted.remove(&id);
        self.samples_no_more(id, repainted.as_ref().unwrap_or(&removed.descriptor));
        true
    }

    /// `descriptor` waits to be material `id`'s row.
    pub fn wait(&mut self, id: u32, descriptor: RenderMaterialDescriptor) {
        self.waiting.insert(id, descriptor);
    }

    pub fn waiting(&self) -> &BTreeMap<u32, RenderMaterialDescriptor> {
        &self.waiting
    }

    /// The materials drawn as last defined that `matching` accepts, for
    /// defining them again.
    pub fn current(
        &self,
        matching: impl Fn(&MaterialRow) -> bool,
    ) -> Vec<RenderMaterialDescriptor> {
        self.rows
            .ids()
            .filter(|id| !self.waiting.contains_key(id))
            .filter(|id| self.rows.get(*id).is_some_and(|row| matching(row)))
            .filter_map(|id| self.last(id).cloned())
            .collect()
    }

    /// The materials drawn as last defined that sample `texture`, in id
    /// order.
    pub fn sampling(&self, texture: &str) -> Vec<RenderMaterialDescriptor> {
        self.sampling
            .get(texture)
            .into_iter()
            .flatten()
            .filter(|id| !self.waiting.contains_key(id))
            .filter_map(|id| self.last(*id).cloned())
            .collect()
    }
}

/// A row by name, with its id: apply-time lookups. A free function, so
/// callers holding another table mutably keep the borrows disjoint.
pub(crate) fn named<'a, T>(names: &Names, rows: &'a Slots<T>, name: &str) -> Option<(u32, &'a T)> {
    let id = names.get(name)?;
    Some((id, rows.get(id)?))
}

pub(crate) struct AtlasRow {
    pub descriptor: SpriteAtlasDescriptor,
    /// Name id of the atlas texture.
    pub texture: u32,
}

/// A sprite node's descriptor with its names resolved at apply.
pub(crate) struct SpriteRow {
    pub descriptor: SpriteInstanceDescriptor,
    /// Name id of the sprite's atlas.
    pub atlas: u32,
    /// Name id of an authored normal or depth texture, by lighting mode.
    pub detail: Option<u32>,
    /// Name id of the texture whose alpha says where the tint's colour applies.
    pub tint_mask: Option<u32>,
    /// Name id of the texture saying where the sprite emits.
    pub emission_map: Option<u32>,
    /// A sprite batch's instances: the descriptor is what they share.
    pub batch: Option<SpriteBatchRows>,
}

/// A sprite batch's instances, in the node's space, with their reach.
pub(crate) struct SpriteBatchRows {
    pub instances: std::sync::Arc<[render_model::SpriteBatchInstance]>,
    /// The centre of the instances' positions and how far from it any of
    /// their quads reaches, before the node's scale.
    pub center: glam::Vec3,
    pub radius: f32,
}

pub(crate) struct NodeRow {
    pub parent: Option<RenderHandle>,
    pub parent_joint: Option<String>,
    /// `parent_joint` resolved to its node in the parent's animated asset,
    /// when the joint is set or the parent's asset changes; the frame reads
    /// the parent's pose by this index.
    pub parent_joint_node: Option<usize>,
    pub children: Vec<RenderHandle>,
    pub local: Mat4,
    pub world: Mat4,
    pub visible: bool,
    pub world_visible: bool,
    pub layer: RenderLayer,
    /// The root ancestor's layer: children draw in their root's scene.
    pub world_layer: RenderLayer,
    /// It hangs on an animated mesh's joint, or on a node that does.
    pub carried: bool,
    /// Whether the node's own parts cast shadows; not inherited.
    pub shadow_casting: ShadowCasting,
    /// The entity the node was published for (`source_entity`), which
    /// overlay items name.
    pub entity: Option<u64>,
    /// Made by the frame that destroyed a node drawing for the same
    /// entity, or in place of what drew (`InPlaceOf`): it stands in for
    /// that, and waits for the standard shader no more than one that draws
    /// does (`rebuild_parts`).
    pub succeeds_drawn: bool,
    /// The node that shows the same thing (`InPlaceOf::Drawing`), below this
    /// one from when it was destroyed until this one draws.
    pub stand_in: Option<RenderHandle>,
    pub kind: NodeKind,
    pub parts: Vec<PartId>,
    /// The `names` ids of the assets and materials its parts were derived
    /// from, defined or not: its entries in `Tables::users`.
    pub names: Vec<u32>,
    /// The focus its children's morphing meshes morph about, in its own
    /// space (`RenderDiff::SetMorphFocus`).
    pub morph_focus: Option<[f64; 2]>,
    /// The least its own morphing mesh's corners have morphed
    /// (`RenderDiff::SetMorphFloors`), in `svc_heightfield::FLOOR_STEPS`.
    pub morph_floors: [u32; 4],
}

pub(crate) type PartId = u32;

pub(crate) struct Part {
    pub mesh: MeshRef,
    /// The static or payload mesh it draws, whatever its table holds since.
    pub held: Option<Arc<GpuMesh>>,
    /// Triangle index range; a wireframe part draws its edges instead.
    pub first_index: u32,
    pub index_count: u32,
    /// A heightfield page's part draws the triangles of this material among
    /// the page's (its place in `GpuMesh::groups`) out of the whole patch.
    pub owner: u32,
    pub material: MaterialRef,
    /// Draw the range's triangle edges as lines (`Material.wireframe`,
    /// animated mesh inspection).
    pub wireframe: bool,
}

/// What tells a mesh parts draw from another: its name, then which
/// definition of it.
pub(crate) type DrawnMesh = (MeshRef, usize);

impl Part {
    /// The mesh it draws.
    pub fn drawn_mesh(&self) -> DrawnMesh {
        let held = self
            .held
            .as_ref()
            .map_or(0, |mesh| Arc::as_ptr(mesh) as usize);
        (self.mesh.clone(), held)
    }

    /// The mesh a batch of parts draws: every page of a shape draws one
    /// patch, each part's row naming its page.
    pub fn batch_mesh(&self) -> DrawnMesh {
        match self.held.as_ref().and_then(|mesh| mesh.terrain.as_ref()) {
            Some(page) => (MeshRef::TerrainPatch(page.shape), 0),
            None => self.drawn_mesh(),
        }
    }

    fn batch_key(&self) -> BatchKey {
        BatchKey {
            mesh: self.batch_mesh(),
            first_index: self.first_index,
            index_count: self.index_count,
            material: self.material.clone(),
            wireframe: self.wireframe,
        }
    }
}

/// What a part is made of as the indirect light's bake sees it, besides what
/// its row says.
pub(crate) enum Surface {
    /// A mesh, of one material.
    Mesh {
        geometry: std::sync::Arc<CpuGeometry>,
        /// The material's mean colour over its texture.
        mean: Vec3,
        /// Its mean colour over its emission map: the share of its emission
        /// its surface gives on average.
        glow: Vec3,
    },
    /// A voxel volume's cells (`Volumes::surface`).
    Volume(VolumeSurface),
}

impl Surface {
    /// That of a part drawing `mesh`, if it draws triangles.
    pub fn of(mesh: &GpuMesh, material: &MaterialRef) -> Option<Self> {
        let mean = match material {
            MaterialRef::Retained(_, row) => row.mean,
            _ => None,
        };
        let mean = mean.unwrap_or(crate::probes::MaterialMean::WHITE);
        (mesh.topology == Topology::Triangles).then(|| Self::Mesh {
            geometry: mesh.cpu.clone(),
            mean: Vec3::from(mean.albedo),
            glow: Vec3::from(mean.emission),
        })
    }
}

/// What the light of a surface is: its colour, and what it gives off, each
/// the mean over it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Look {
    pub albedo: Vec3,
    pub emission: Vec3,
}

/// A material of a voxel volume's: its light, and what shows through it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct CellLook {
    pub look: Look,
    /// Its faces blend over what is behind them. The bake leaves them out, as
    /// it does a blended part.
    pub blended: bool,
    /// It has holes where its alpha is under a cutoff.
    pub masked: bool,
    /// Its faces show from inside their cells too.
    pub two_sided: bool,
    /// Coloured sunlight transmitted through a blended material's shadow
    /// (linear RGB; zero when it does not cast a tinted sun shadow).
    pub shadow_transmission: Vec3,
}

/// A voxel volume as the indirect light's bake reads it. Its cells are not
/// here: an edit says where they changed (`Parts::carve`).
#[derive(Clone, Debug)]
pub(crate) struct VolumeSurface {
    /// The volume's own number: one defined again has another.
    pub number: u64,
    /// Its materials', in its order. An edit adds to them at the end.
    pub looks: std::sync::Arc<[CellLook]>,
    /// The open faces of its cells that give off light, by material and axis.
    pub faces: std::sync::Arc<[GlowingFace]>,
    pub lamps: std::sync::Arc<[FaceLamp]>,
    /// The luminance of those, times their area in the volume's own space.
    pub glow: f32,
}

/// What the bake traces of a part.
#[derive(Clone)]
pub(crate) enum Shape {
    /// The triangles `CpuGeometry::range` takes of a mesh by `first` and
    /// `count`.
    Mesh {
        geometry: std::sync::Arc<CpuGeometry>,
        first: u32,
        count: u32,
        look: Look,
        blended: bool,
        shadow_transmission: Vec3,
    },
    Volume(VolumeSurface),
}

impl PartialEq for Shape {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Mesh {
                    geometry,
                    first,
                    count,
                    look,
                    blended,
                    shadow_transmission,
                },
                Self::Mesh {
                    geometry: others,
                    first: other_first,
                    count: other_count,
                    look: other_look,
                    blended: other_blended,
                    shadow_transmission: other_transmission,
                },
            ) => {
                std::sync::Arc::ptr_eq(geometry, others)
                    && (first, count, look, blended, shadow_transmission)
                        == (
                            other_first,
                            other_count,
                            other_look,
                            other_blended,
                            other_transmission,
                        )
            }
            // What an edit added to one's looks is in the cells it carved.
            (Self::Volume(own), Self::Volume(other)) => {
                own.number == other.number
                    && own.looks.iter().zip(&*other.looks).all(|(a, b)| a == b)
            }
            _ => false,
        }
    }
}

/// The copies of a scatter run that the indirect light's bake reads: those
/// large enough to shade a place, under the run's node, and the box of the
/// mesh they are read as.
#[derive(Debug, PartialEq)]
pub(crate) struct Stand {
    pub copies: Vec<Mat4>,
    pub mesh: Aabb,
}

/// A copy whose longest side is shorter than this, in metres, shades no place
/// the bake could tell from the next: grass and flowers, which stand by the
/// hundred thousand.
const STANDS: f32 = 1.5;

impl Stand {
    /// Those of `copies` of a mesh in this box that the bake reads, if any.
    pub fn of(copies: &[Mat4], mesh: Aabb) -> Option<Self> {
        let side = (mesh.max - mesh.min).max_element();
        let large = |copy: &&Mat4| copy.x_axis.truncate().length() * side >= STANDS;
        let copies: Vec<Mat4> = copies.iter().filter(large).copied().collect();
        (!copies.is_empty()).then_some(Self { copies, mesh })
    }
}

/// All the indirect light's bake reads of a part: a write that leaves it as
/// it was is no change to the volume (`probes`).
#[derive(Clone)]
pub(crate) struct Reading {
    /// Of a scatter run's part: it is there once for each of these.
    pub stand: Option<Arc<Stand>>,
    pub shape: Shape,
    pub model: Mat4,
    pub two_sided: bool,
    pub bounds: Aabb,
    /// Everywhere it has been since its bricks were last marked for it: a
    /// brick that rebaked for something else may hold it as it was there.
    pub reach: Aabb,
}

impl PartialEq for Reading {
    fn eq(&self, other: &Self) -> bool {
        self.shape == other.shape
            && self.stand == other.stand
            && self.model == other.model
            && self.two_sided == other.two_sided
            && (self.bounds, self.reach) == (other.bounds, other.reach)
    }
}

impl Eq for Reading {}

/// How far a part or a joint may be from where the indirect light's bricks
/// were last marked for it, in metres and as a share of a turn or a scale,
/// before it is a change there: a ragdoll at rest is posed on, never quite
/// the same.
pub(crate) const STILL: f32 = 0.01;

/// The same for one that moves: within this of where it was, it rests. It is
/// so little that a figure that breathes never stands, and neither does
/// one that swings where it turns back.
pub(crate) const RESTS: f32 = STILL / 100.0;

/// How long a part that moved stands before the bake reads it again.
const STOOD: Duration = Duration::from_millis(500);

/// The same for an animated mesh and what hangs on it: a figure often stands
/// for a second or more between two steps or blows.
const FIGURE_STOOD: Duration = Duration::from_secs(5);

/// Somebody can be inside of a part this high, wide and deep, in metres: a
/// ship's hold and a lift's cabin keep the sky out as they move.
const ROOM: f32 = 2.0;

/// A part that changed its place, its pose or its shape a short while ago.
struct Stirred {
    /// Where it was when it last did.
    at: Mat4,
    /// The first frame after that; none until there is one.
    since: Option<Instant>,
    /// It keeps doing so, and the bake leaves it out.
    moves: bool,
}

impl Reading {
    /// Whether the bake would read `now` as it does this.
    fn still(&self, now: &Self) -> bool {
        self.model.abs_diff_eq(now.model, STILL)
            && self.bounds.min.abs_diff_eq(now.bounds.min, STILL)
            && self.bounds.max.abs_diff_eq(now.bounds.max, STILL)
            && self.shape == now.shape
            && self.stand == now.stand
            && self.two_sided == now.two_sided
    }

    /// The scene is `by` from where it was.
    pub fn shift(&mut self, by: Vec3) {
        self.model.w_axis += by.extend(0.0);
        self.bounds.shift(by);
        self.reach.shift(by);
    }

    /// Each of its copies as a part of its own, or none if it is one.
    pub fn standing(&self) -> impl Iterator<Item = Self> + '_ {
        let stand = self.stand.as_deref().into_iter();
        stand.flat_map(|stand| {
            stand.copies.iter().map(|copy| {
                let model = self.model * *copy;
                let bounds = stand.mesh.transformed(&model);
                Self {
                    stand: None,
                    shape: self.shape.clone(),
                    model,
                    two_sided: self.two_sided,
                    bounds,
                    reach: bounds,
                }
            })
        })
    }
}

impl std::hash::Hash for Reading {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        match &self.shape {
            Shape::Mesh {
                geometry, first, ..
            } => (std::sync::Arc::as_ptr(geometry), first).hash(state),
            Shape::Volume(volume) => volume.number.hash(state),
        }
        for lane in self.model.w_axis.to_array() {
            lane.to_bits().hash(state);
        }
    }
}

/// How a part draws, fixed when its node's parts are derived.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PartClass {
    pub blend: bool,
    pub double_sided: bool,
    pub lines: bool,
    /// Whether the material casts: an opaque one, or a blended one that
    /// asks to (`translucent_shadow`).
    pub shadow: bool,
    /// Whether the part casts a coloured translucent sun shadow
    /// (`shadow_transmission` non-zero on a blended mesh or on a cell of a
    /// voxel volume).
    pub tinted_shadow: bool,
    /// Single-sided closed opaque cube caster: safe to cull back faces
    /// (`CastFaces::Toward`) in sun and lamp shadow layers.
    pub closed_caster: bool,
    /// The material's features: opaque draws group by them, so parts sharing
    /// a pipeline draw together.
    pub features: crate::shaders::Features,
}

/// Dense per-part draw state: what the draw list reads without touching the
/// node table. Refreshed by `Parts::write` whenever the part's node is.
#[derive(Clone, Copy)]
pub(crate) struct PartState {
    pub class: PartClass,
    /// Parts with equal keys (mesh, index range, material) batch together.
    pub key: u32,
    /// Its material, as opaque lists order batches within a pipeline
    /// (`MaterialRef::order`): batches of one material draw one after
    /// another.
    pub material: u32,
    /// Where its mesh lies in the mesh arena, when it draws from there
    /// (`GpuMesh::shared`; its edges do not): batches of one buffer draw one
    /// after another. Kept here so a list reads no mesh.
    pub place: Option<crate::arena::Place>,
    pub local_bounds: Aabb,
    pub world_bounds: Aabb,
    /// Its world bounds when the shadow layers were last listed, or those of
    /// the part that had its id: what it shaded there is drawn again.
    pub listed_bounds: Aabb,
    /// How far its material's displace stage may move a vertex, in metres
    /// (`MaterialShaderDescriptor::displacement_bound`): the world bounds
    /// grow this far.
    pub displacement: f32,
    /// Negative world determinant: faces wind the other way.
    pub mirrored: bool,
    /// A transform under the node's world (an animated GLB node's pose).
    pub local: Option<Mat4>,
    /// Effectively visible; a removed part is not, so what walks every part
    /// asks this alone and never reads `Parts::meta`.
    pub shown: bool,
    /// The root's layer.
    pub layer: RenderLayer,
    /// The part casts into shadow layers (`ShadowCasting::Cast` or `Only`).
    pub casts_shadows: bool,
    /// The part casts shadows and bounces indirect light without drawing in
    /// camera views (`ShadowCasting::Only`).
    pub shadow_only: bool,
    /// The part draws in camera views only, staying out of shadows,
    /// indirect-light probes and ray-traced scenes (`ShadowCasting::ViewOnly`).
    pub view_only: bool,
    /// `NodeRow::carried`.
    pub carried: bool,
    /// A scatter run (`NodeKind::Scatter`): one mesh group's copies, rows of
    /// `scatter::ScatterCopies` its draw instances (SCATTER), culled and
    /// listed as this one part by their bounds together.
    pub copies: Option<crate::scatter::CopyRange>,
    /// A scatter node's part, and the level of detail it draws: level 0's
    /// parts hold rows and draw directly; a farther level's draw only what
    /// the per-copy selection gives them (`scatter_select.rs`), and so does
    /// a caster's, `CASTER_LEVELS` and on, into the shadow maps alone.
    pub scatter_level: Option<u8>,
    /// Some of its triangles draw as patches with the marks in them, near
    /// enough the eye (`ground_marks/meshes.rs`): the CPU lists it, and it
    /// draws by itself, for the runs of its other indices.
    pub cut: bool,
    /// The scene has it no more (`Parts::let_go`).
    pub went: bool,
}

/// GPU row per part: model matrix, normal matrix (3 columns), linear colour
/// (rgb, alpha), emission (rgb pre-multiplied by intensity), the distance
/// fade (start, end), or a morphing part's morph (start, end, focus x, z),
/// an animated instance's product shader value, and a layered mesh's
/// palette, or a voxel volume's place in the volumes' textures
/// (`volumes::VolumePart`).
pub(crate) const PART_ROW_FLOATS: usize = 16 + 12 + 4 + 4 + 4 + 4 + 4;

/// The palette of a mesh without one: its sixteen weights are layers 0 to
/// 15.
pub(crate) const IDENTITY_PALETTE: [u32; 4] = [0x0302_0100, 0x0706_0504, 0x0b0a_0908, 0x0f0e_0d0c];

/// A word a part's row carries as a float (`rusty::terrain::row_word`): its
/// low 29 bits, under an exponent that keeps it finite and normal, which a
/// driver passes on as it is.
pub(crate) fn row_word(word: u32) -> f32 {
    f32::from_bits(0x4000_0000 | (word & 0x1fff_ffff))
}

/// `palette` packed four to a word, the first in the low byte; empty is
/// the identity.
pub(crate) fn packed_palette(palette: &[u8]) -> [u32; 4] {
    if palette.is_empty() {
        return IDENTITY_PALETTE;
    }
    let mut packed = [0u32; 4];
    for (slot, layer) in palette.iter().enumerate().take(16) {
        packed[slot / 4] |= u32::from(*layer) << ((slot % 4) * 8);
    }
    packed
}

#[derive(Clone, Copy)]
pub(crate) struct PartRow {
    pub color: [f32; 4],
    pub emission: [f32; 3],
    /// Texture-space origin (xyz) and cells per unit (w): where triplanar
    /// materials project the part's positions from. Set from its mesh.
    pub texture_space: [f32; 4],
    /// The part shrinks into its origin between the first two distances
    /// from the camera and grows out of it between the last two
    /// (`ScatterFade`); an end of 0 keeps it whole. A morphing
    /// mesh's part: its morph's range and its focus in the part's own x and
    /// z (`rusty::view::morph_share`).
    pub fade: [f32; 4],
    /// Its animated instance's product shader value
    /// (`Surface.instance_parameter`), or what a scatter node's copies are
    /// measured by (`scatter::CopyMeasure`), or before a volume's blended
    /// faces its opaque part's id; zero for any other part.
    pub instance: [f32; 4],
    /// Its layered mesh's palette (`GpuMesh::layer_palette`) or where its
    /// cubes' faces are (`CubePage::palette`), set from its mesh, or its
    /// volume's place (`volumes::VolumePart`).
    pub palette: [u32; 4],
}

impl PartRow {
    pub fn new(color: [f32; 4], emission: [f32; 3]) -> Self {
        Self {
            color,
            emission,
            texture_space: OBJECT_TEXTURE_SPACE,
            fade: [0.0; 4],
            instance: [0.0; 4],
            palette: IDENTITY_PALETTE,
        }
    }
}

/// An animated mesh's part's `fade`: none, its x below 0 marking the part
/// for decals that pass animated meshes by (`rusty::decals::decaled`).
pub(crate) const ANIMATED_PART_FADE: [f32; 4] = [-1.0, 0.0, 0.0, 0.0];

/// Object-space positions, for meshes without a texture space.
pub(crate) const OBJECT_TEXTURE_SPACE: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

/// What makes two parts one instanced draw.
#[derive(Clone, PartialEq, Eq, Hash)]
struct BatchKey {
    mesh: (MeshRef, usize),
    first_index: u32,
    index_count: u32,
    material: MaterialRef,
    wireframe: bool,
}

#[derive(Default)]
pub(crate) struct Parts {
    pub meta: Vec<Option<Part>>,
    pub rows: Vec<PartRow>,
    pub state: Vec<PartState>,
    /// CPU copy of the dense GPU rows, uploaded where dirty.
    pub gpu: Vec<f32>,
    /// Ids to give out again, the last first, and whether any came since
    /// they were put in order (`order_free`).
    free: Vec<PartId>,
    freed: bool,
    pub dirty: PartSet,
    /// Rows past the GPU buffer's capacity force a buffer reallocation.
    pub grown: bool,
    /// A part was added or removed, or changed visibility, layer or winding,
    /// since the draw lists were built: batches may regroup.
    pub regrouped: bool,
    /// The parts it was: a shadow layer lists only these again. One may have
    /// gone, or another taken its id.
    pub relisted: PartSet,
    /// Parts whose world transform was rewritten: culling and blend order
    /// may change, the batches do not.
    pub moved: PartSet,
    /// The parts among them given another shape in place (`reshape`): they
    /// are written, but need not have moved.
    /// Each with the boxes in its own space that hold all that changed, if
    /// they are known.
    pub reshaped: IdMap<PartId, Option<Vec<Aabb>>>,
    /// Parts whose morph changed since the last frame: their vertices move
    /// though their model does not (`motion.rs`).
    pub morphed: PartSet,
    /// Those among them whose surface moved, so what it casts did: a tile
    /// nearer or farther than its morph's range stands still as the focus
    /// moves.
    pub resurfaced: PartSet,
    /// The parts drawn from heightfield pages, and a count of the writes to
    /// any: what is made of the shown ground follows it
    /// (`terrain_horizon.rs`).
    pub terrain: BTreeSet<PartId>,
    pub terrain_revision: u64,
    /// The parts of meshes whose ground is soft, and a count of the writes to
    /// any (`ground_marks.rs`).
    pub soft: BTreeSet<PartId>,
    pub soft_revision: u64,
    /// What the indirect light's bake reads besides its row of a part that
    /// holds no mesh itself (`Part::held`).
    pub surfaces: IdMap<PartId, Surface>,
    /// There is an indirect light volume: the eight below are kept for its
    /// dirty bricks (`probes`).
    pub lighting: bool,
    /// The parts that moved a short while ago.
    stirred: IdMap<PartId, Stirred>,
    /// What each part's bricks were last marked for: compared with this, not
    /// with the last write, a slow drift marks when it adds up.
    marked: Vec<Option<Reading>>,
    /// What the last frame had of parts since removed or changed: a part that
    /// left a brick is a change there too. And what a part was that came or
    /// changed and gave way to another level of detail within a frame.
    pub former: Vec<Reading>,
    /// Parts whose reading changed.
    pub relit: PartSet,
    /// Skinned parts that stay in the bake and have another pose, which their
    /// reading does not show.
    pub posed: PartSet,
    /// Parts that come or go as another level of detail of what is there
    /// (`RenderDiff::ChangeDetail`), which is no change to the bricks.
    pub redetailed: PartSet,
    /// Where such a part gave way to finer ones, the last reading before it
    /// came, and how wide its cubes are, in metres.
    pub refined: Vec<(Aabb, u64, f32)>,
    /// How often a bake has read the parts, and how often it had when each
    /// came.
    pub readings: u64,
    since: Vec<u64>,
    /// The voxel volume each part of one draws.
    pub volumes: IdMap<PartId, String>,
    /// The copies the bake reads of each scatter run's parts that have any.
    pub stands: IdMap<PartId, Arc<Stand>>,
    /// Where cells of voxel volumes changed in the world, and the luminance
    /// they gave or give off times its area.
    pub carved: Vec<(Aabb, f32)>,
    /// Parts written since the last batch read them.
    pub written: PartSet,
    /// Parts made since the last frame, whose previous model is their first
    /// (`motion.rs`).
    pub created: Vec<PartId>,
    /// Batch keys in use: key, reference count.
    keys: IdMap<BatchKey, (u32, u32)>,
    free_keys: Vec<u32>,
    next_key: u32,
    /// Scatter runs' rows removed since they were last given back
    /// (`ScatterCopies::remove`).
    pub freed_copies: Vec<crate::scatter::CopyRange>,
    /// The world layer's scatter runs are selected copy by copy
    /// (`scatter_select.rs`), not listed.
    pub selecting: bool,
    /// Debug-layer parts draw: inspection shows the Debug layer.
    debug_shown: bool,
}

/// The share of its morph all of a part in `bounds` has gone by its distance
/// from the focus (`rusty::terrain::morph_share`): 0 or 1, or none where that
/// differs from place to place.
fn whole_morph([start, end, x, z]: [f32; 4], bounds: &Aabb) -> Option<f32> {
    if end <= 0.0 {
        return Some(0.0);
    }
    let reach = |least: f32, most: f32, focus: f32| {
        let [a, b] = [least - focus, focus - most];
        (a.max(b).max(0.0), a.abs().max(b.abs()))
    };
    let (near_x, far_x) = reach(bounds.min.x, bounds.max.x, x);
    let (near_z, far_z) = reach(bounds.min.z, bounds.max.z, z);
    if far_x.max(far_z) <= start {
        Some(0.0)
    } else if near_x.max(near_z) >= end {
        Some(1.0)
    } else {
        None
    }
}

impl Parts {
    pub fn insert(
        &mut self,
        part: Part,
        row: PartRow,
        bounds: Aabb,
        displacement: f32,
        class: PartClass,
        place: Option<crate::arena::Place>,
    ) -> PartId {
        let key = self.acquire_key(&part);
        let state = PartState {
            class,
            key,
            material: part.material.order(),
            place,
            local_bounds: bounds,
            world_bounds: Aabb::EMPTY,
            listed_bounds: Aabb::EMPTY,
            displacement,
            mirrored: false,
            local: None,
            shown: false,
            layer: RenderLayer::Scene,
            casts_shadows: true,
            shadow_only: false,
            view_only: false,
            carried: false,
            copies: None,
            scatter_level: None,
            cut: false,
            went: false,
        };
        let id = if let Some(id) = self.free.pop() {
            self.meta[id as usize] = Some(part);
            self.rows[id as usize] = row;
            self.state[id as usize] = PartState {
                listed_bounds: self.state[id as usize].listed_bounds,
                ..state
            };
            id
        } else {
            self.meta.push(Some(part));
            self.rows.push(row);
            self.state.push(state);
            self.marked.push(None);
            self.since.push(0);
            self.gpu.resize(self.meta.len() * PART_ROW_FLOATS, 0.0);
            self.grown = true;
            (self.meta.len() - 1) as PartId
        };
        self.since[id as usize] = self.readings;
        if class
            .features
            .contains(crate::shaders::Features::TERRAIN_PAGE)
        {
            self.terrain.insert(id);
        } else if class
            .features
            .contains(crate::shaders::Features::SOFT_GROUND)
        {
            self.soft.insert(id);
        }
        self.dirty.insert(id);
        self.created.push(id);
        self.regrouped = true;
        self.relisted.insert(id);
        if self.lighting {
            self.written.insert(id);
            if self.is_skinned(id) {
                // Its first write says where it is, and whether it stays in.
                let first = Stirred {
                    at: Mat4::NAN,
                    since: None,
                    moves: true,
                };
                self.stirred.insert(id, first);
            }
        }
        id
    }

    /// The next to come take the lowest free ids first: made one after
    /// another, they are written and listed so as well.
    pub fn order_free(&mut self) {
        if std::mem::take(&mut self.freed) {
            self.free.sort_unstable_by_key(|id| std::cmp::Reverse(*id));
        }
    }

    /// What casts and lights has it no more, though it is drawn.
    pub fn let_go(&mut self, id: PartId) {
        self.unread(id);
        let state = &mut self.state[id as usize];
        (state.casts_shadows, state.went) = (false, true);
        self.relisted.insert(id);
    }

    fn unread(&mut self, id: PartId) {
        self.surfaces.remove(&id);
        if self.lighting {
            let marked = self.marked[id as usize].take();
            if !self.redetailed.remove(&id) {
                self.pass(id, marked);
            }
            self.stirred.remove(&id);
            self.written.insert(id);
        }
    }

    pub fn remove(&mut self, id: PartId) {
        self.unread(id);
        if let Some(part) = self.meta[id as usize].take() {
            self.release_key(&part);
        }
        if self.terrain.remove(&id) {
            self.terrain_revision += 1;
        }
        if self.soft.remove(&id) {
            self.soft_revision += 1;
        }
        let state = &mut self.state[id as usize];
        state.shown = false;
        self.freed_copies.extend(state.copies.take());
        self.dirty.remove(&id);
        self.reshaped.remove(&id);
        self.volumes.remove(&id);
        self.stands.remove(&id);
        self.free.push(id);
        self.freed = true;
        self.regrouped = true;
        self.relisted.insert(id);
    }

    /// Whether there is an indirect light volume. A new one bakes whole, so
    /// what changed before it is no matter.
    pub fn light(&mut self, lighting: bool) {
        if self.lighting == lighting {
            return;
        }
        self.lighting = lighting;
        self.stirred.clear();
        for id in 0..self.meta.len() as PartId {
            if lighting && self.is_skinned(id) {
                self.stir(id, true);
            }
            self.marked[id as usize] = lighting.then(|| self.reading(id)).flatten();
        }
        self.former.clear();
        self.relit.clear();
        self.posed.clear();
        self.carved.clear();
        self.redetailed.clear();
        self.refined.clear();
        self.written.clear();
        if lighting {
            self.written.extend(0..self.meta.len() as PartId);
        }
    }

    /// The scene is `by` from where it was, and what the bake last read with it.
    pub fn shift_read(&mut self, by: Vec3) {
        for reading in (self.marked.iter_mut().flatten()).chain(&mut self.former) {
            reading.shift(by);
        }
        self.carved.iter_mut().for_each(|(at, _)| at.shift(by));
        self.refined.iter_mut().for_each(|(at, ..)| at.shift(by));
        for stirred in self.stirred.values_mut() {
            stirred.at.w_axis += by.extend(0.0);
        }
    }

    /// The bake reads a part as `now` from here on.
    fn mark(&mut self, id: PartId, now: Option<Reading>) {
        let was = std::mem::replace(&mut self.marked[id as usize], now);
        self.pass(id, was);
        self.relit.insert(id);
    }

    /// The bake no longer reads a part as it `was`. What it was for less than
    /// a frame counts for nothing: a new node's parts are written where its
    /// own transform puts them, and only then under its parent.
    fn pass(&mut self, id: PartId, was: Option<Reading>) {
        if !self.relit.contains(&id) {
            self.former.extend(was);
        }
    }

    /// The part goes with this frame, or it `came` with it, as another level
    /// of detail of what is there: the bricks stay as they are. One that
    /// goes before they were marked for it still marks them.
    pub fn keep_light(&mut self, id: PartId, came: bool) {
        if !self.lighting {
            return;
        }
        if came || !self.relit.contains(&id) {
            self.relit.remove(&id);
            self.redetailed.insert(id);
        } else {
            self.former.extend(self.marked[id as usize].clone());
        }
    }

    /// The part gives way to finer ones with this frame.
    pub fn refine(&mut self, id: PartId) {
        let Some(marked) = &self.marked[id as usize] else {
            return;
        };
        let Shape::Mesh { geometry, .. } = &marked.shape else {
            return;
        };
        let wide = match &**geometry {
            CpuGeometry::Cubes(cubes) => {
                cubes.shape.cell_size as f32 * marked.model.determinant().abs().cbrt()
            }
            _ => f32::INFINITY,
        };
        let since = self.since[id as usize];
        self.refined.push((marked.reach, since, wide));
    }

    /// What a part is made of, for the indirect light's bake, where that is
    /// not the mesh it holds.
    pub fn set_surface(&mut self, id: PartId, surface: Surface) {
        self.surfaces.insert(id, surface);
        self.compare(id);
    }

    /// The volume a part draws has other cells within `boxes`, in its own
    /// space, each with the luminance they gave or give off times its area
    /// there. Nothing else of it is a change to the bake, though the part's
    /// box follows its cells ([`Self::reshape`]).
    pub fn carve(&mut self, id: PartId, boxes: &[(Aabb, f32)]) {
        let Some(marked) = &mut self.marked[id as usize] else {
            return;
        };
        let state = &self.state[id as usize];
        let model = marked.model;
        marked.bounds = state.local_bounds.transformed(&model);
        marked.reach = marked.reach.union(&marked.bounds);
        let area = model.determinant().abs().powf(2.0 / 3.0);
        let boxes = boxes.iter();
        (self.carved).extend(boxes.map(|(at, glow)| (at.transformed(&model), glow * area)));
    }

    /// Whether the bake reads a part another way than its bricks were last
    /// marked for.
    fn compare(&mut self, id: PartId) {
        if !self.lighting {
            return;
        }
        if self.moves(id) {
            let at = self.world(id);
            if !at.abs_diff_eq(self.stirred[&id].at, RESTS) {
                self.stir(id, true);
            }
            if self.moves(id) {
                return;
            }
        }
        self.written.insert(id);
        let now = self.reading(id);
        if self.redetailed.contains(&id) {
            self.marked[id as usize] = now;
            return;
        }
        let elsewhere = |was: &Reading, now: &Reading| !was.model.abs_diff_eq(now.model, STILL);
        match (&mut self.marked[id as usize], now) {
            (Some(marked), Some(now)) if marked.still(&now) => {
                marked.reach = marked.reach.union(&now.bounds);
                marked.shape = now.shape;
            }
            (None, None) => {}
            (was, Some(now)) if was.as_ref().is_none_or(|was| elsewhere(was, &now)) => {
                self.stir(id, false);
                if !self.moves(id) {
                    self.mark(id, Some(now));
                }
            }
            (_, now) => self.mark(id, now),
        }
    }

    /// A part came, or changed its place, its pose or its shape. Once, that
    /// is a change like any other, unless it `moves`. Again in a later frame,
    /// before it has stood for [`STOOD`], it does: the bake leaves it out from
    /// then on, until it has. One that somebody can be inside of never does:
    /// it stays in, as it is whenever the bake reads the scene.
    fn stir(&mut self, id: PartId, moves: bool) {
        let lately = |since: Instant| since.elapsed() < STOOD;
        let again = |stirred: &Stirred| stirred.moves || stirred.since.is_some_and(lately);
        let moves = moves || self.stirred.get(&id).is_some_and(again);
        let moves = moves && !self.is_room(id);
        if moves && !self.moves(id) {
            self.mark(id, None);
            self.written.insert(id);
        }
        let stirred = Stirred {
            at: self.world(id),
            since: None,
            moves,
        };
        self.stirred.insert(id, stirred);
    }

    /// A skinned part has another pose, which its row does not show.
    pub fn pose(&mut self, id: PartId) {
        if self.lighting {
            self.stir(id, true);
            if !self.moves(id) {
                self.posed.insert(id);
            }
        }
    }

    /// Whether the indirect light's bake leaves a part out for it moves.
    pub fn moves(&self, id: PartId) -> bool {
        self.stirred.get(&id).is_some_and(|stirred| stirred.moves)
    }

    /// How many it leaves out only for that.
    pub fn moving(&self) -> usize {
        let moving = self.stirred.iter().filter(|(_, stirred)| stirred.moves);
        moving
            .filter(|(id, _)| self.standing(**id).is_some())
            .count()
    }

    /// The bake reads the parts again that have stood for long enough, or in
    /// a still all of them.
    pub fn settle(&mut self, now: Instant, still: bool) {
        let mut stirred = std::mem::take(&mut self.stirred);
        let mut stood = Vec::new();
        stirred.retain(|id, stirred| {
            let since = *stirred.since.get_or_insert(now);
            let after = match self.is_figure(*id) {
                _ if still => Duration::ZERO,
                true => FIGURE_STOOD,
                false => STOOD,
            };
            let stands = now.duration_since(since) >= after;
            stood.extend((stands && stirred.moves).then_some(*id));
            !stands
        });
        self.stirred = stirred;
        for id in stood {
            self.compare(id);
        }
    }

    fn is_skinned(&self, id: PartId) -> bool {
        let part = self.meta[id as usize].as_ref();
        part.is_some_and(|part| matches!(part.mesh, MeshRef::AnimatedSkinned(..)))
    }

    /// Whether a part is an animated mesh's, or hangs on one.
    fn is_figure(&self, id: PartId) -> bool {
        let part = self.meta[id as usize].as_ref();
        let rigid = part.is_some_and(|part| matches!(part.mesh, MeshRef::AnimatedRigid(..)));
        rigid || self.state[id as usize].carried || self.is_skinned(id)
    }

    /// Whether somebody can be inside of a part ([`ROOM`]).
    fn is_room(&self, id: PartId) -> bool {
        let world = self.world(id);
        let scale = [world.x_axis, world.y_axis, world.z_axis].map(|axis| axis.length());
        let bounds = &self.state[id as usize].local_bounds;
        let size = (bounds.max - bounds.min) * Vec3::from_array(scale);
        size.min_element() >= ROOM
    }

    /// What the indirect light's bake reads of a part as last written:
    /// `None` for one it leaves out, which is any but a shown, opaque part
    /// of the world, and one that moves ([`Self::stir`]).
    pub fn reading(&self, id: PartId) -> Option<Reading> {
        if self.moves(id) {
            return None;
        }
        self.standing(id)
    }

    /// What it reads of a part that stands. Of scattered copies that is the
    /// large ones that cast (`Stand`): the others are clutter, not the scene
    /// light bounces in.
    fn standing(&self, id: PartId) -> Option<Reading> {
        let part = self.meta[id as usize].as_ref()?;
        let state = &self.state[id as usize];
        let stand = self.stands.get(&id).filter(|_| state.casts_shadows);
        if !state.shown
            || (state.scatter_level.is_some() && stand.is_none())
            || state.layer != RenderLayer::Scene
            || state.view_only
            || (state.class.blend && !(state.casts_shadows && state.class.tinted_shadow))
            || state.class.lines
        {
            return None;
        }
        let held = || {
            let mesh = part.held.as_ref()?;
            Surface::of(mesh, &part.material)
        };
        let surface = match self.surfaces.get(&id) {
            Some(surface) => surface,
            None => &held()?,
        };
        let row = &self.gpu[id as usize * PART_ROW_FLOATS..][..PART_ROW_FLOATS];
        let shape = match surface {
            Surface::Volume(volume) => Shape::Volume(volume.clone()),
            Surface::Mesh {
                geometry,
                mean,
                glow,
            } => {
                let color = Vec3::from_slice(&row[28..31]);
                let emission = Vec3::from_slice(&row[32..35]);
                let (albedo, emission) = match part.material {
                    MaterialRef::Unlit => (Vec3::ZERO, color),
                    MaterialRef::LitFallback | MaterialRef::Volume(_) => (color, emission),
                    MaterialRef::Retained(..) | MaterialRef::Cells(..) => {
                        (color * *mean, emission * *glow)
                    }
                };
                let shadow_transmission = if state.casts_shadows && state.class.tinted_shadow {
                    match &part.material {
                        MaterialRef::Retained(_, mat) => {
                            let tint = mat
                                .descriptor
                                .shadow_transmission
                                .map(|v| v.clamp(0.0, 1.0));
                            (Vec3::from_array(tint) * *mean).clamp(Vec3::ZERO, Vec3::ONE)
                        }
                        _ => Vec3::ZERO,
                    }
                } else {
                    Vec3::ZERO
                };
                Shape::Mesh {
                    geometry: geometry.clone(),
                    // A page's part has one of the two.
                    first: part.first_index + part.owner,
                    count: part.index_count,
                    look: Look {
                        albedo: albedo.min(Vec3::ONE),
                        emission,
                    },
                    blended: state.class.blend,
                    shadow_transmission,
                }
            }
        };
        Some(Reading {
            stand: stand.cloned(),
            // A volume's part is double-sided for its box, which it draws; its
            // cells have insides.
            two_sided: state.class.double_sided && matches!(shape, Shape::Mesh { .. }),
            shape,
            model: Mat4::from_cols_slice(&row[..16]),
            bounds: state.world_bounds,
            reach: state.world_bounds,
        })
    }

    /// Replace a part's instance value and mark it for upload.
    pub fn set_instance(&mut self, id: PartId, instance: [f32; 4]) {
        self.rows[id as usize].instance = instance;
        let start = id as usize * PART_ROW_FLOATS + 40;
        self.gpu[start..start + 4].copy_from_slice(&instance);
        self.dirty.insert(id);
    }

    /// Replace a part's palette and mark it for upload.
    pub fn set_palette(&mut self, id: PartId, palette: [u32; 4]) {
        self.rows[id as usize].palette = palette;
        let start = id as usize * PART_ROW_FLOATS + 44;
        self.gpu[start..start + 4].copy_from_slice(&palette.map(f32::from_bits));
        self.dirty.insert(id);
    }

    /// Replace a morphing part's fade and instance (its focus, its floors or
    /// its place moved) and mark it for upload.
    pub fn set_morph(&mut self, id: PartId, fade: [f32; 4], instance: [f32; 4]) {
        let row = &mut self.rows[id as usize];
        let before = (row.fade, row.instance);
        if before == (fade, instance) {
            return;
        }
        (row.fade, row.instance) = (fade, instance);
        let bounds = &self.state[id as usize].local_bounds;
        let share = whole_morph(fade, bounds);
        if before.1 != instance || share.is_none() || share != whole_morph(before.0, bounds) {
            self.resurfaced.insert(id);
        }
        let start = id as usize * PART_ROW_FLOATS + 36;
        self.gpu[start..start + 4].copy_from_slice(&fade);
        self.gpu[start + 4..start + 8].copy_from_slice(&instance);
        self.dirty.insert(id);
        self.morphed.insert(id);
    }

    /// Give a part another shape in place: a volume's, after an edit within
    /// the boxes `carved` (`Self::carve`), or where there are none, of its
    /// look or by another volume of its id. Its next write uploads it.
    pub fn reshape(
        &mut self,
        id: PartId,
        palette: [u32; 4],
        texture_space: [f32; 4],
        bounds: Aabb,
        carved: &[(Aabb, f32)],
    ) {
        let cut = (self.reshaped.entry(id)).or_insert_with(|| Some(Vec::new()));
        match cut {
            Some(boxes) if !carved.is_empty() => boxes.extend(carved.iter().map(|(at, _)| *at)),
            _ => *cut = None,
        }
        let row = &mut self.rows[id as usize];
        (row.palette, row.texture_space) = (palette, texture_space);
        self.state[id as usize].local_bounds = bounds;
    }

    /// Give a part the next shape of the deformed mesh it draws, in place: it
    /// keeps its row, its batch and its place in every list. `mesh` has the
    /// ranges and features of the one before. Its next write takes its bounds.
    pub fn deform(&mut self, id: PartId, mesh: Arc<GpuMesh>) {
        let Some(mut part) = self.meta[id as usize].take() else {
            return;
        };
        self.release_key(&part);
        self.state[id as usize].local_bounds = mesh.bounds;
        if self.lighting {
            self.stir(id, false);
        }
        part.held = Some(mesh);
        let key = self.acquire_key(&part);
        // Another number only where two of its groups shared one: the lists
        // hold batches by number.
        self.regrouped |= std::mem::replace(&mut self.state[id as usize].key, key) != key;
        self.meta[id as usize] = Some(part);
    }

    /// Whether marks take some of a part's triangles out of it
    /// (`PartState::cut`).
    pub fn set_cut(&mut self, id: PartId, cut: bool) {
        self.regrouped |= std::mem::replace(&mut self.state[id as usize].cut, cut) != cut;
    }

    /// Write a part's world state into its GPU row and mark it for upload.
    pub fn write(
        &mut self,
        id: PartId,
        world: &Mat4,
        shown: bool,
        layer: RenderLayer,
        casts_shadows: bool,
        carried: bool,
    ) {
        let shown = shown && (layer != RenderLayer::Debug || self.debug_shown);
        let world = &match self.state[id as usize].local {
            Some(local) => *world * local,
            None => *world,
        };
        let row = self.rows[id as usize];
        let normal = glam::Mat3::from_mat4(*world).inverse().transpose();
        let start = id as usize * PART_ROW_FLOATS;
        let out = &mut self.gpu[start..start + PART_ROW_FLOATS];
        let model = world.to_cols_array();
        if let Some(cut) = self.reshaped.get_mut(&id).filter(|_| out[..16] != model) {
            // It is elsewhere as well.
            *cut = None;
        }
        out[..16].copy_from_slice(&model);
        for (column, values) in [normal.x_axis, normal.y_axis, normal.z_axis]
            .iter()
            .enumerate()
        {
            out[16 + column * 4..16 + column * 4 + 3].copy_from_slice(&values.to_array());
            // The normal columns' spare lanes carry the texture origin.
            out[16 + column * 4 + 3] = row.texture_space[column];
        }
        out[28..32].copy_from_slice(&row.color);
        out[32..35].copy_from_slice(&row.emission);
        out[35] = row.texture_space[3];
        out[36..40].copy_from_slice(&row.fade);
        out[40..44].copy_from_slice(&row.instance);
        for (lane, word) in out[44..48].iter_mut().zip(row.palette) {
            *lane = f32::from_bits(word);
        }
        let state = &mut self.state[id as usize];
        let mirrored = world.determinant() < 0.0;
        if state.mirrored != mirrored
            || state.shown != shown
            || state.layer != layer
            || state.casts_shadows != casts_shadows
        {
            self.regrouped = true;
            self.relisted.insert(id);
        }
        let bounds = state
            .local_bounds
            .transformed(world)
            .grown(state.displacement);
        state.world_bounds = bounds;
        state.mirrored = mirrored;
        state.shown = shown;
        state.layer = layer;
        state.casts_shadows = casts_shadows;
        state.carried = carried;
        if state
            .class
            .features
            .contains(crate::shaders::Features::TERRAIN_PAGE)
        {
            self.terrain_revision += 1;
        }
        self.soft_revision += u64::from(self.soft.contains(&id));
        self.dirty.insert(id);
        self.moved.insert(id);
        self.compare(id);
    }

    /// Whether Debug-layer parts draw; their nodes write them again.
    pub fn set_debug_shown(&mut self, shown: bool) {
        self.debug_shown = shown;
    }

    /// Where a part's row places it.
    pub fn world(&self, id: PartId) -> Mat4 {
        Mat4::from_cols_slice(&self.gpu[id as usize * PART_ROW_FLOATS..][..16])
    }

    /// The heightfield page a part draws.
    pub fn page(&self, id: PartId) -> Option<&Arc<crate::terrain_pages::TerrainPage>> {
        let part = self.meta.get(id as usize)?.as_ref()?;
        part.held.as_ref()?.terrain.as_ref()
    }

    /// A live part's world bounds.
    pub fn world_bounds(&self, id: PartId) -> Option<Aabb> {
        self.meta.get(id as usize)?.as_ref()?;
        let bounds = self.state[id as usize].world_bounds;
        (!bounds.is_empty()).then_some(bounds)
    }

    /// Whether the CPU lists take a part: not a farther level of detail
    /// or a caster (which only the selection draws), and while the world's and the
    /// backdrop's runs are selected, none of their opaque scatter parts.
    pub fn listed(&self, id: PartId) -> bool {
        let state = &self.state[id as usize];
        match state.scatter_level {
            None => true,
            Some(level) if level > 0 => false,
            Some(_) => self.whole(state.class, state.layer),
        }
    }

    /// Whether a scatter part of `class` on `layer` is drawn whole, all its
    /// copies with one draw, and not copy by copy as the selection has it.
    pub fn whole(&self, class: PartClass, layer: RenderLayer) -> bool {
        let layer = crate::frame::ViewLayer::of(layer);
        !self.selecting || class.blend || layer == crate::frame::ViewLayer::Viewmodel
    }

    /// The shadow layers were listed with `parts` as they stand now.
    pub fn note_listed(&mut self, parts: impl Iterator<Item = PartId>) {
        for id in parts {
            let state = &mut self.state[id as usize];
            state.listed_bounds = state.world_bounds;
        }
    }

    /// Where in the world a part given another shape in place changed.
    pub fn cut(&self, id: PartId) -> Option<impl Iterator<Item = Aabb> + '_> {
        let cut = self.reshaped.get(&id)?.as_ref()?;
        let start = id as usize * PART_ROW_FLOATS;
        let model = Mat4::from_cols_slice(&self.gpu[start..start + 16]);
        Some(cut.iter().map(move |at| at.transformed(&model)))
    }

    /// The bounds the CPU lists cull a part by.
    pub fn cull_bounds(&self, id: PartId) -> &Aabb {
        &self.state[id as usize].world_bounds
    }

    fn acquire_key(&mut self, part: &Part) -> u32 {
        let key = part.batch_key();
        if let Some((id, references)) = self.keys.get_mut(&key) {
            *references += 1;
            return *id;
        }
        let id = self.free_keys.pop().unwrap_or_else(|| {
            self.next_key += 1;
            self.next_key - 1
        });
        self.keys.insert(key, (id, 1));
        id
    }

    fn release_key(&mut self, part: &Part) {
        let key = part.batch_key();
        if let Some((id, references)) = self.keys.get_mut(&key) {
            *references -= 1;
            if *references == 0 {
                self.free_keys.push(*id);
                self.keys.remove(&key);
            }
        }
    }
}

pub(crate) struct Tables {
    pub textures: HashMap<String, GpuTexture>,
    /// Each texture's colour reduced to a small grid, for the probe bake's
    /// albedo (`probes.rs`).
    pub texture_thumbs: HashMap<String, crate::probes::Thumb>,
    /// Each material's albedo factor for the probe bake, by material id.
    /// Product shaders by id, with the composer id materials shaded by
    /// them take (`Shaders::product`).
    pub shaders: HashMap<String, (render_model::ShaderDescriptor, u32)>,
    pub materials: Materials,
    pub static_meshes: Slots<Arc<GpuMesh>>,
    pub payload_meshes: IdMap<RenderHandle, PayloadRow>,
    pub nodes: IdMap<RenderHandle, NodeRow>,
    /// The sprite and parts rig nodes, so sprite preparation visits them,
    /// not the scene.
    pub sprites: BTreeSet<RenderHandle>,
    pub parts: Parts,
    /// Indexed by the atlas name's id in `names`.
    pub atlases: Slots<AtlasRow>,
    pub names: Names,
    pub animated_assets: Slots<AnimatedAssetRow>,
    /// Indexed by the parts rig asset name's id in `names`.
    pub parts_rigs: Slots<crate::parts_rigs::PartsRigAssetRow>,
    pub animated: IdMap<RenderHandle, AnimatedInstance>,
    /// The nodes whose parts name each asset or material (`names` id),
    /// whether it is defined or not: defining, redefining or releasing it
    /// re-derives these nodes and no others.
    pub users: IdMap<u32, IdSet<RenderHandle>>,
    /// What the scene is drawn under, but for its decals (`decals.rs`) and
    /// the renderer's settings, which the renderer keeps as it uses them.
    pub environment: SceneEnvironment,
    /// Nodes whose transform, visibility or parent changed since `prepare`.
    pub dirty_nodes: IdSet<RenderHandle>,
    /// Light nodes; the light rows are rebuilt when any of them changes.
    pub lights: IdSet<RenderHandle>,
    pub lights_dirty: bool,
    /// The lights created, changed, moved or destroyed since `prepare`: the
    /// indirect light rebakes where each was and is (`probes`).
    pub changed_lights: IdSet<RenderHandle>,
    pub environment_dirty: bool,
    /// Every scatter node's run (`scatter_select.rs`), and whether any was
    /// made, changed or removed since the selection's last upload.
    pub scatter_runs: IdMap<RenderHandle, ScatterRun>,
    pub scatter_runs_changed: bool,
}

/// The `PartState::scatter_level` of a scatter node's first caster; the next
/// ones follow.
pub(crate) const CASTER_LEVELS: u8 = 4;
const _: () = assert!(CASTER_LEVELS as usize > render_model::MAX_SCATTER_LODS);

/// A scatter node's copies and the parts that draw them, by level of detail:
/// what the per-copy selection (`scatter_select.rs`) reads.
#[derive(Clone, Debug)]
pub(crate) struct ScatterRun {
    /// The copies' rows, held until the run goes (`Tables::drop_run`).
    pub copies: crate::scatter::CopyRange,
    /// A part whose row holds the node's model and fade.
    pub part: PartId,
    /// Each level's parts (its mesh groups), nearest level first.
    pub levels: Vec<Vec<PartId>>,
    /// Where each level starts (level 0 at 0): its distance or, below 0, the
    /// size its copies have fallen to there; and how far before its start it
    /// crossfades with the level before, in metres and as a share of a size.
    pub starts: Vec<f32>,
    pub band: f32,
    pub size_band: f32,
    /// What its copies cast as, each with its parts and the most shadow
    /// texels a copy covers as it; none: as `levels`.
    pub casters: Vec<(f32, Vec<PartId>)>,
    /// Thinning points (distance, share) and the largest scale-up.
    pub thinning: Vec<[f32; 2]>,
    pub max_scale: f32,
    /// Each copy reaches no farther than this from its origin, at scale 1.
    pub radius: f32,
    /// Nor any of them farther than this, by its own scale and thinned.
    pub reach: f32,
    pub casts: bool,
    /// Its last level that is a mesh: copies farther cast shadows at it.
    pub last_mesh_level: u8,
}

impl Tables {
    /// See [`Parts::keep_light`].
    pub fn keep_light(&mut self, handle: RenderHandle, came: bool) {
        let node = self.nodes.get(&handle);
        for part in node.into_iter().flat_map(|node| &node.parts) {
            self.parts.keep_light(*part, came);
        }
    }

    /// The scene has the node no more, which is still drawn for a while
    /// (`pieces.rs`): it casts nothing and the bake reads it no longer.
    pub fn let_go(&mut self, handle: RenderHandle) {
        let Some(node) = self.nodes.get_mut(&handle) else {
            return;
        };
        node.shadow_casting = render_model::ShadowCasting::None;
        for part in &node.parts {
            self.parts.let_go(*part);
        }
    }

    /// See [`Parts::refine`].
    pub fn refine(&mut self, handle: RenderHandle) {
        let node = self.nodes.get(&handle);
        for part in node.into_iter().flat_map(|node| &node.parts) {
            self.parts.refine(*part);
        }
    }

    /// Forget a node's scatter run and give its copies' rows back.
    pub fn drop_run(&mut self, handle: RenderHandle) {
        if let Some(run) = self.scatter_runs.remove(&handle) {
            self.parts.freed_copies.push(run.copies);
            self.scatter_runs_changed = true;
        }
    }

    /// Where a run's copies may shade from: a box wider than those that cast
    /// stand by one copy's reach, which the wind and thinning take none past.
    /// `None` when none casts.
    pub fn casting_box(&self, run: &ScatterRun) -> Option<Aabb> {
        let parts = &self.parts;
        let casts = |id: &&PartId| {
            let state = &parts.state[**id as usize];
            state.shown && copies_may_cast(state.class, state.casts_shadows)
        };
        let casters = run.casters.iter().map(|(_, ids)| ids);
        let stand = (run.levels.iter().chain(casters).flatten())
            .filter(|id| run.casts && casts(id))
            .filter_map(|&id| parts.world_bounds(id))
            .reduce(|all, bounds| all.union(&bounds))?;
        let scale = parts.world(run.part).x_axis.truncate().length();
        Some(stand.grown(run.reach * scale))
    }

    pub fn new() -> Self {
        Self {
            textures: HashMap::new(),
            texture_thumbs: HashMap::new(),
            shaders: HashMap::new(),
            materials: Materials::default(),
            static_meshes: Slots::default(),
            payload_meshes: IdMap::default(),
            nodes: IdMap::default(),
            sprites: BTreeSet::new(),
            parts: Parts::default(),
            atlases: Slots::default(),
            names: Names::default(),
            animated_assets: Slots::default(),
            parts_rigs: Slots::default(),
            animated: IdMap::default(),
            users: IdMap::default(),
            environment: SceneEnvironment::default(),
            dirty_nodes: IdSet::default(),
            lights: IdSet::default(),
            lights_dirty: true,
            changed_lights: IdSet::default(),
            scatter_runs: IdMap::default(),
            scatter_runs_changed: false,
            environment_dirty: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mesh_of_cubes_reads_as_the_triangles_it_stands_for() {
        let face = |at: u8, direction| svc_cube_faces::CubeFace {
            cell: [u16::from(at), 2, 7],
            sides: [1 + u16::from(at), 3],
            direction,
            turns: 0,
            levels: [at % 4, 3, 1, 3],
            cut: None,
        };
        let directions = core_space::Direction6::ALL.into_iter();
        let faces: Vec<_> = (directions.zip(0..))
            .map(|(direction, at)| face(at, direction).pack())
            .collect();
        let cubes = CubeFacesPayload {
            shape: svc_cube_faces::CubeShape {
                base: [-4, 9, 100],
                cell_size: 0.25,
                tile_scale: 1.0,
                corner_light: Some([0.4, 0.6, 0.8, 1.0]),
                brighter_diagonal: true,
            },
            runs: vec![render_model::CubeFaceRun {
                faces: faces.len() as u32,
                tile_origin: [0.0; 3],
            }],
            faces: faces.into(),
        };
        let render_model::MeshPayloadSource::Inline {
            positions, indices, ..
        } = cubes.inline()
        else {
            unreachable!()
        };
        let [cubes, streams] = [
            CpuGeometry::Cubes(cubes),
            CpuGeometry::Shared(positions, indices),
        ];
        assert_eq!(cubes.positions(), streams.positions());
        assert_eq!(cubes.indices(), streams.indices());
        assert_eq!(cubes.vertex_count(), streams.vertex_count());
        // Two faces of the six, as a group is.
        let corners = |geometry: &CpuGeometry| {
            let corners = geometry.corners(geometry.range(12, 12));
            let read: Vec<_> = corners.iter().collect();
            assert_eq!(read.len(), corners.len());
            read
        };
        assert_eq!(corners(&cubes), corners(&streams));
        assert_eq!(corners(&cubes).len(), 4);
    }
}
