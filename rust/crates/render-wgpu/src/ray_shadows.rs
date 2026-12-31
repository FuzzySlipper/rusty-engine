//! The sun's shadows traced as rays (`RendererSettingsDescriptor::ray_traced_shadows`,
//! `rusty::ray`): the mask a world view traces, and what the rays bind as
//! group 4 beside the ray scene's TLAS (`ray_scene.rs`). Ambient occlusion's
//! `RayTraced` path (`ambient_occlusion.rs`) binds the same group for its
//! pass (`ray_mask.wgsl` `cs_occlusion`).
//!
//! - **Mask:** a world view draws its opaque depth once more at full size
//!   (the occlusion pre-pass's pipelines) and traces one ray per pixel from
//!   it (`ray_mask.wgsl`); the world pass reads the result. Rays traced in
//!   the world pass's fragments cost 97 to 225 ms at 1440p on an RX 9070 XT
//!   against 9 to 17 ms for the cascades. With the mask and a ray left in
//!   every pipeline for fragments it did not hold, the pass still took 36
//!   to 64 ms, and 7 to 14 ms with none in the opaque pipelines. So only
//!   the blended pipelines hold one (`RAY_TRACE`), for what the mask does
//!   not hold.
//! - **Masked geometry:** a ray that meets a masked material tests the base
//!   texture's alpha where it hit, through the sampler its material binds
//!   and a voxel surface's tiling, times the part's and the vertices'
//!   colour alpha, against the cutoff, as the shadow pass's `fs_shadow`
//!   does. The hit triangle's uvs come from a pool holding each masked
//!   mesh's vertices and each masked range's indices, copied on the GPU
//!   once per mesh geometry; the pool is laid out again when it would
//!   overflow or holds more stale vertices than live. It takes several
//!   buffers where a scene's meshes pass what the device binds in one
//!   (`Store`). What passes them all is bare: rays meet its triangles, and
//!   read its material's mean of it (`PART_BARE`); the ray scene's readout
//!   counts it (`RaySceneReadout::bare_parts`) and a warning says so.
//! - **Parts:** a row per part id with its range's first index and its
//!   mesh's first vertex in the pool, its base texture's slot, its uv
//!   transform, cutoff and colour alpha. A row is written when it changes;
//!   only masked parts' rows are read, and a part that stops being masked
//!   has its row cleared.
//! - **Textures:** the masked materials' base textures, at most
//!   [`RAY_TEXTURES`]; a material past them tests its colour alpha alone.
//!   Triplanar and stochastic sampling are not followed: a ray reads the
//!   base texture at the mesh's uv.
//! - **Shape:** under a temporal stage each ray leans within the sun's disc
//!   by a blue noise (`BLUE_NOISE`) turned each frame, so the stage gathers a soft
//!   penumbra; otherwise it aims at the sun's centre (hard shadows: MSAA
//!   has nothing to gather noise with).
//!
//! The sun's cascades are not drawn while rays trace its shadows
//! (`frame.rs` `choose_shadows`): its light row's shadow lane reads
//! [`RAY_SUN`].

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use svc_cube_faces::FACE_INDICES;

use crate::gpu::Writes;
use crate::ocean::rays::{SeaMap, LIVE, REFERENCE};
use crate::ray_glow::{EmissivePart, Lamp, RayGlow};
use crate::shaders::Features;
use crate::slow_passes::{SlowPass, SlowPipelines, SlowWork};
use crate::tables::{
    CpuGeometry, DrawnMesh, GpuMesh, MaterialRef, MeshRef, PartId, Surface, VolumeSurface,
};
use crate::texel_runs::{group_entries, layout_entries};
use crate::Renderer;

/// Where group 4 binds the voxel volumes' store (`volume.wgsl`,
/// `volume_material.wgsl`).
const VOLUMES_BINDING: u32 = 11;
/// The heightfield tiles' single page texture (`rusty::terrain_ray`), as
/// `terrain_pages.rs` binds it for the frame.
pub(crate) const PAGES_BINDINGS: [u32; 1] = [10];
/// Where it binds the traced direct light, after the store's eight
/// (`ray_direct.rs`, `ray.wgsl` `ray_direct`).
const DIRECT_BINDING: u32 = VOLUMES_BINDING + 8;
/// Where it binds the per-slot tinted sun transmittance for `RAY_DIRECT`
/// (`ray_direct.rs`, `ray.wgsl` `ray_direct_tint`), after `PAGES_BINDINGS`.
const DIRECT_TINT_BINDING: u32 = 34;
/// Where it binds the sea's outer coast (`ray_sea.wgsl` `ray_sea_outer_coast`).
const SEA_OUTER_COAST_BINDING: u32 = 35;
/// Dedicated cube-face storage buffer (`cube_pages.rs`, `rusty::cubes_ray`).
pub(crate) const CUBE_PAGES_BINDING: u32 = 36;
/// Where it binds the sea's rows, its map and its coast (`ray_sea.wgsl`).
const SEA_BINDING: u32 = DIRECT_BINDING + 2;
/// Where it binds the pool's buffers past the first of each: the vertices',
/// then the indices' (`ray.wgsl` `ray_vertices_1`).
const POOL_BINDING: u32 = SEA_BINDING + 3;
const POOL_LATER: u32 = (VERTEX_PAGES + INDEX_PAGES - 2) as u32;
/// The first of each.
const FIRST_VERTICES: u32 = 2;
const FIRST_INDICES: u32 = 3;
/// Base textures a ray reads masks from, at most (`ray.wgsl`
/// `ray_textures`).
pub(crate) const RAY_TEXTURES: u32 = 256;
/// A light row's shadow lane for the sun whose shadows are traced as rays
/// (`rusty::types::RAY_SUN`).
pub(crate) const RAY_SUN: f32 = 1_048_576.0;
/// `RayPart` in `ray.wgsl`: nine vectors.
const PART_WORDS: usize = 36;
/// Where a row says how light sampling aims at the part (`Aimed`), 0 where it
/// does not.
const AIMED: std::ops::Range<usize> = 28..30;
/// Where a row says how the part bows in the wind (`Renderer::sway`).
const SWAY: std::ops::Range<usize> = 32..35;
/// How much farther than at its mesh's own size a part that bows is looked
/// for: a tree is planted, and thinned out, at more.
const SWAY_SIZE: f32 = 2.0;
/// `ray_blue_noise` in `ray.wgsl`: a 64×64 tile, two bytes a texel, made by
/// void and cluster.
pub(crate) const BLUE_NOISE: &[u8; 8192] = include_bytes!("blue_noise.bin");
const PART_BYTES: u64 = (PART_WORDS * 4) as u64;
/// A part's texture slot when it has none (`ray.wgsl` `NO_TEXTURE`).
const NO_TEXTURE: u32 = u32::MAX;
/// The word of a pooled part's row that holds its slot.
const SLOT: usize = 2;
/// `RayPart.slots.w` (`ray.wgsl`).
const PART_MASKED: u32 = 1;
const PART_VOXEL: u32 = 2;
const PART_PAGE: u32 = 4;
const PART_WHOLE: u32 = 8;
const PART_CUBES: u32 = 16;
const PART_BARE: u32 = 32;
const PART_DOUBLE_SIDED: u32 = 64;
const PART_TINTED_SHADOW: u32 = 128;
/// The ray's start off the surface along its normal at the camera, and how
/// much it grows a metre away, metres: past self-intersection with the
/// surface's own triangles at the depths the world pass draws. Farther off, a
/// shadow would leave the foot of what casts it.
const NORMAL_OFFSET: f32 = 0.003;
const NORMAL_OFFSET_PER_METRE: f32 = 0.0002;
/// The sun's angular radius when no atmosphere sets one: the real sun's.
const SUN_RADIUS_DEGREES: f32 = 0.27;
/// The pool's first size, vertices and indices.
const POOL_VERTICES: u64 = 1 << 14;
const POOL_INDICES: u64 = 1 << 16;
const VERTEX_BYTES: u64 = (crate::pipelines::VERTEX_FLOATS * 4) as u64;
const INDEX_BYTES: u64 = 4;
/// The buffers the pool's vertices and its indices take at most.
const VERTEX_PAGES: usize = 3;
const INDEX_PAGES: usize = 2;
/// The most bytes of one of them, where the device holds more: a float's
/// place in them all fits 32 bits.
const PAGE_BYTES: u64 = 1 << 31;
/// The room past what is needed that the pool is made with, at most.
const SPARE_BYTES: u64 = 256 << 20;

/// A shown part whose geometry and row rays read, as the ray scene lists it:
/// a masked one, or one its `Pools` ask for.
#[derive(Clone, PartialEq)]
pub(crate) struct Masked {
    pub part: PartId,
    /// `Part::drawn_mesh`: two definitions of one mesh are two meshes here.
    pub mesh: DrawnMesh,
    pub geometry: Pooled,
    /// Light is sampled from it.
    pub glows: bool,
}

/// What rays read of a part besides its row.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Pooled {
    /// Its triangles in the pool.
    Range { first_index: u32, index_count: u32 },
    /// A heightfield page's part, which rays meet in the page.
    Page,
    /// Cubes, which rays read in their faces (`cube_pages.rs`).
    Cubes { first_index: u32, index_count: u32 },
    /// Nothing, and of the row only how it sways.
    Sway,
}

impl Masked {
    /// The range of its mesh that rays meet as triangles.
    fn range(&self) -> Option<(DrawnMesh, u32, u32)> {
        match self.geometry {
            Pooled::Range {
                first_index,
                index_count,
            }
            | Pooled::Cubes {
                first_index,
                index_count,
            } => Some((self.mesh.clone(), first_index, index_count)),
            Pooled::Page | Pooled::Sway => None,
        }
    }

    /// Where its row says its geometry is, when that is not in the pool: of
    /// cubes, their first face.
    fn unpooled(&self) -> Option<(u32, u32)> {
        match self.geometry {
            Pooled::Range { .. } => None,
            Pooled::Page | Pooled::Sway => Some((0, 0)),
            Pooled::Cubes { first_index, .. } => Some((first_index / FACE_INDICES as u32, 0)),
        }
    }
}

/// Where a part's indices and its mesh's vertices are in the pool; none for a
/// bare one.
type Place = Option<(u32, u32)>;

/// A mesh's vertices in the pool.
struct Placed {
    /// The geometry they are, and the pose the GPU skinned it in
    /// (`GpuMesh::revision`).
    source: Weak<CpuGeometry>,
    revision: u64,
    first: u32,
    count: u64,
}

impl Placed {
    fn is(&self, mesh: &GpuMesh) -> bool {
        std::ptr::eq(self.source.as_ptr(), Arc::as_ptr(&mesh.cpu)) && self.revision == mesh.revision
    }
}

/// One flat run of bytes over up to `PAGES` buffers, each but the last as
/// large as a buffer gets; the shader steps from one to the next by their
/// sizes (`ray.wgsl` `ray_floats`).
struct Store<const PAGES: usize> {
    pages: [wgpu::Buffer; PAGES],
    /// The bytes of each but the last.
    page: u64,
    bytes: u64,
}

impl<const PAGES: usize> Store<PAGES> {
    /// Room for `bytes`, or for as many as buffers of at most `page` hold.
    /// What is read together, `unit` bytes, lies in one of them.
    fn new(device: &wgpu::Device, label: &str, bytes: u64, unit: u64, page: u64) -> Self {
        let page = page / unit * unit;
        let bytes = bytes.clamp(unit, page * PAGES as u64);
        Self {
            pages: std::array::from_fn(|at| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size: bytes.saturating_sub(page * at as u64).clamp(16, page),
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            }),
            page,
            bytes,
        }
    }

    /// Whether no store holds more.
    fn is_largest(&self) -> bool {
        self.bytes == self.page * PAGES as u64
    }

    /// Copy `from` to the `bytes` at `at`, which it holds.
    fn copy(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        (from, offset): (&wgpu::Buffer, u64),
        at: u64,
        bytes: u64,
    ) {
        let mut done = 0;
        while done < bytes {
            let (page, within) = ((at + done) / self.page, (at + done) % self.page);
            let count = (bytes - done).min(self.page - within);
            let to = &self.pages[page as usize];
            encoder.copy_buffer_to_buffer(from, offset + done, to, within, count);
            done += count;
        }
    }
}

/// The pooled vertices and indices of the masked ranges.
struct Pool {
    vertices: Store<VERTEX_PAGES>,
    indices: Store<INDEX_PAGES>,
    /// Vertices and indices placed, live or stale.
    vertex_end: u64,
    index_end: u64,
    /// The live vertices when all was last laid out.
    live: u64,
    /// Each mesh's geometry it holds.
    meshes: HashMap<DrawnMesh, Placed>,
    /// Each masked range's first index, by mesh, first index and count.
    ranges: HashMap<(DrawnMesh, u32, u32), u32>,
}

impl Pool {
    fn new(device: &wgpu::Device, vertices: u64, indices: u64, page: u64) -> Self {
        let vertices = vertices * VERTEX_BYTES;
        let indices = indices * INDEX_BYTES;
        Self {
            vertices: Store::new(
                device,
                "render-wgpu ray vertices",
                vertices,
                VERTEX_BYTES,
                page,
            ),
            indices: Store::new(
                device,
                "render-wgpu ray indices",
                indices,
                3 * INDEX_BYTES,
                page,
            ),
            vertex_end: 0,
            index_end: 0,
            live: 0,
            meshes: HashMap::new(),
            ranges: HashMap::new(),
        }
    }

    /// Room for what is needed, and to spare.
    fn roomy(device: &wgpu::Device, vertices: u64, indices: u64, page: u64) -> Self {
        Self::new(
            device,
            (vertices + vertices.min(SPARE_BYTES / VERTEX_BYTES)).max(POOL_VERTICES),
            (indices + indices.min(SPARE_BYTES / INDEX_BYTES)).max(POOL_INDICES),
            page,
        )
    }

    /// The first vertex of `masked`'s mesh, if its geometry is held.
    fn vertices(&self, masked: &Masked, mesh: &GpuMesh) -> Option<u32> {
        // A skinned mesh keeps the pose it was placed in: a hit reads its uvs
        // and colours, which every pose shares. Where it glows, light is
        // sampled from where its triangles are.
        let any_pose = matches!(masked.mesh.0, MeshRef::AnimatedSkinned(..)) && !masked.glows;
        (self.meshes.get(&masked.mesh))
            .filter(|placed| any_pose || placed.is(mesh))
            .map(|placed| placed.first)
    }

    /// Where `masked`'s indices and its mesh's vertices are, if both are held.
    fn held(&self, masked: &Masked, mesh: &GpuMesh) -> Option<(u32, u32)> {
        let first_vertex = self.vertices(masked, mesh)?;
        Some((*self.ranges.get(&masked.range()?)?, first_vertex))
    }

    /// `held`, copying what is not held yet. Without room, whether no pool of
    /// this device has more.
    fn place(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        masked: &Masked,
        mesh: &GpuMesh,
    ) -> Result<(u32, u32), bool> {
        let held = self.vertices(masked, mesh);
        let first_vertex = match held {
            Some(first) => first,
            None => {
                let count = mesh.vertices.size / VERTEX_BYTES;
                // Another pose lies where the last did.
                let posed = matches!(masked.mesh.0, MeshRef::AnimatedSkinned(..))
                    .then(|| self.meshes.get(&masked.mesh))
                    .flatten()
                    .filter(|placed| placed.count == count)
                    .map(|placed| placed.first);
                let first = posed.map_or(self.vertex_end, u64::from);
                if (first + count) * VERTEX_BYTES > self.vertices.bytes {
                    return Err(self.vertices.is_largest());
                }
                self.vertices.copy(
                    encoder,
                    (&mesh.vertices.buffer, mesh.vertices.offset),
                    first * VERTEX_BYTES,
                    count * VERTEX_BYTES,
                );
                let placed = Placed {
                    source: Arc::downgrade(&mesh.cpu),
                    revision: mesh.revision,
                    first: first as u32,
                    count,
                };
                let first = placed.first;
                let former = self.meshes.insert(masked.mesh.clone(), placed);
                if posed.is_none() {
                    self.vertex_end += count;
                }
                // The mesh's ranges index its former geometry.
                if former.is_some() && posed.is_none() {
                    self.ranges.retain(|(held, ..), _| *held != masked.mesh);
                }
                first
            }
        };
        let range = masked.range().expect("only a range has a place");
        let (_, first_index, index_count) = range;
        if let Some(first) = self.ranges.get(&range) {
            return Ok((*first, first_vertex));
        }
        let count = u64::from(index_count);
        if (self.index_end + count) * INDEX_BYTES > self.indices.bytes {
            return Err(self.indices.is_largest());
        }
        let from = mesh.indices.offset + u64::from(first_index) * INDEX_BYTES;
        self.indices.copy(
            encoder,
            (&mesh.indices.buffer, from),
            self.index_end * INDEX_BYTES,
            count * INDEX_BYTES,
        );
        let first = self.index_end as u32;
        self.index_end += count;
        self.ranges.insert(range, first);
        Ok((first, first_vertex))
    }
}

/// A world view size's mask: the opaque depth the pre-pass draws, the
/// per-pixel result the mask pass writes from it (`ray_mask.wgsl`), and
/// the world pipelines' group that reads it.
struct Mask {
    size: (u32, u32),
    depth: wgpu::TextureView,
    params: wgpu::Buffer,
    pass_group: wgpu::BindGroup,
    view: wgpu::TextureView,
    /// The world pipelines' group, and what it was made from (`Bound`).
    world: Option<(Bound, wgpu::BindGroup)>,
}

/// What a group binds: the changes to the pool, rows and textures, the
/// TLAS (`RayScene::traced`), and the voxel volumes' store
/// (`Volumes::bound`).
pub(crate) type Bound = (u64, u64, u64);

pub(crate) struct RayShadows {
    pool: Pool,
    /// The most bytes of one of its buffers.
    page: u64,
    parts: wgpu::Buffer,
    /// Each pooled part's row as last written.
    rows: HashMap<PartId, [u32; PART_WORDS]>,
    /// Those of them that `parts` does not have yet.
    writes: Writes,
    /// The most `sway_gap` of them, or of any since all was last laid out.
    sway_gap: f32,
    /// Whether the frame's wind blows.
    windy: bool,
    /// The parts among them that give off light.
    pub glow: RayGlow,
    /// Each slot's texture id, in slot order.
    textures: Vec<String>,
    params: wgpu::Buffer,
    blue_noise: wgpu::Buffer,
    /// The scene generation the rows are of; none before they are laid out.
    prepared: Option<u64>,
    /// The pooled parts whose texture has no slot, with what each asked for.
    unslotted: HashMap<PartId, Unslotted>,
    /// The parts whose geometry the pool has no room for (`PART_BARE`).
    bare: HashSet<PartId>,
    /// Whether a warning has said so.
    warned: bool,
    /// How often all pooled parts were laid out at once.
    pub layouts: u64,
    /// Counts the changes to what the groups bind but the TLAS.
    changes: u64,
    /// What the groups bind now; none before a TLAS is built.
    bound: Option<Bound>,
    /// The mask pass's group 4: a cleared mask in place of a view's, which
    /// the pass writes.
    trace_group: Option<(Bound, wgpu::BindGroup)>,
    unbound_mask: wgpu::TextureView,
    unbound_direct: [wgpu::TextureView; 3],
    /// Which map of the sea the groups bind (`Ocean::ray_map`), and what they
    /// do without one.
    sea: Option<u64>,
    unbound_sea: SeaMap,
    pass_layout: wgpu::BindGroupLayout,
    /// Ambient occlusion's pass: its group 0's layout, its pipeline, what
    /// a view's pass reads, and the view's group.
    occlusion_layout: wgpu::BindGroupLayout,
    occlusion_params: wgpu::Buffer,
    occlusion_group: Option<wgpu::BindGroup>,
    masks: Vec<Mask>,
    timer: Option<crate::timing::PassTimer>,
    frames: u32,
}

/// The first three rows of a part row's model matrix, from a space whose unit
/// is `scale` of the model's.
fn by_rows(model: &[f32], scale: f32) -> [[f32; 4]; 3] {
    let scales = [scale, scale, scale, 1.0];
    std::array::from_fn(|axis| {
        std::array::from_fn(|column| model[column * 4 + axis] * scales[column])
    })
}

impl RayShadows {
    /// Whether a part may bow in a wind (`ray.wgsl` `ray_drawn_at`).
    pub fn may_bow(&self) -> bool {
        self.sway_gap > 0.0
    }

    /// Whether one may in this frame's.
    pub fn bowed(&self) -> bool {
        self.windy && self.may_bow()
    }

    /// A buffer with room for `part`'s row in place of the one there is. It
    /// starts cleared: every row is to be written into it.
    fn renew_rows(&mut self, gpu: &crate::Gpu, part: PartId) {
        let rows = (u64::from(part) + 1).next_power_of_two();
        self.parts = parts_buffer(&gpu.device, rows);
        self.writes.clear();
        self.changes += 1;
    }

    /// `page`: the most bytes of one of the pool's buffers.
    pub fn new(gpu: &crate::Gpu, page: u64) -> Self {
        let device = &gpu.device;
        let page = page.min(gpu.storage_binding_bytes()).min(PAGE_BYTES);
        let unbound_mask_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render-wgpu ray mask unbound"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: MASK_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let white_mask = [1.0f32, 1.0, 1.0, 65000.0].map(|v| half::f16::from_f32(v).to_bits());
        gpu.queue.write_texture(
            unbound_mask_tex.as_image_copy(),
            bytemuck::cast_slice(&white_mask),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(8),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let unbound_mask = unbound_mask_tex.create_view(&Default::default());
        Self {
            pool: Pool::new(device, POOL_VERTICES, POOL_INDICES, page),
            page,
            parts: parts_buffer(device, 1),
            rows: HashMap::new(),
            writes: Writes::default(),
            sway_gap: 0.0,
            windy: false,
            glow: RayGlow::new(device),
            textures: Vec::new(),
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("render-wgpu ray shadows params"),
                size: 48,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            blue_noise: crate::gpu::buffer_init(
                device,
                &wgpu::util::BufferInitDescriptor {
                    label: Some("render-wgpu ray blue noise"),
                    contents: bytemuck::cast_slice(&blue_noise_words()),
                    usage: wgpu::BufferUsages::STORAGE,
                },
            ),
            prepared: None,
            unslotted: HashMap::new(),
            bare: HashSet::new(),
            warned: false,
            layouts: 0,
            changes: 0,
            bound: None,
            trace_group: None,
            unbound_mask,
            unbound_direct: crate::ray_direct::unbound_stores(device),
            sea: None,
            unbound_sea: SeaMap::none(device),
            pass_layout: pass_layout(device),
            occlusion_layout: occlusion_layout(device),
            occlusion_params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("render-wgpu ray occlusion params"),
                size: MASK_PARAMS_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            occlusion_group: None,
            masks: Vec::new(),
            timer: crate::timing::PassTimer::new(gpu, "ray-mask"),
            frames: 0,
        }
    }

    /// The parts' rows or the terrain pages lie elsewhere now.
    pub fn rebind(&mut self) {
        self.changes += 1;
    }

    /// The parts whose geometry the pool has no room for, and the bytes of
    /// the pool.
    pub fn pooled(&self) -> (u32, u64) {
        let bytes = self.pool.vertices.bytes + self.pool.indices.bytes;
        (self.bare.len() as u32, bytes)
    }

    /// What there is to say of parts left bare, once.
    fn warning(&mut self) -> Option<String> {
        if self.bare.is_empty() || self.warned {
            return None;
        }
        self.warned = true;
        let (parts, bytes) = self.pooled();
        Some(format!(
            "the ray-traced lighting holds {} MiB of the scene's meshes on this device and has no room for those of {parts} parts: rays meet them in their materials' mean colours, uncut, and take no light from them",
            bytes >> 20
        ))
    }

    /// Whether a TLAS is built for this frame's rays.
    pub fn traceable(&self) -> bool {
        self.bound.is_some()
    }

    /// What the groups made now bind; none before a TLAS is built.
    pub fn bound(&self) -> Option<Bound> {
        self.bound
    }

    /// The group of the world pipelines that trace the sun's shadows in a
    /// view of `size`, once `prepare_ray_mask` has made it.
    pub fn world_group(&self, size: (u32, u32)) -> Option<&wgpu::BindGroup> {
        let mask = self.masks.iter().find(|mask| mask.size == size)?;
        mask.world
            .as_ref()
            .filter(|(bound, _)| Some(*bound) == self.bound)
            .map(|(_, group)| group)
    }

    /// What rays bind beside a pass's own groups, once a TLAS is built.
    pub fn trace_group(&self) -> Option<&wgpu::BindGroup> {
        self.trace_group.as_ref().map(|(_, group)| group)
    }

    /// The depth a view of `size` draws its pre-pass into.
    pub fn mask_depth(&self, size: (u32, u32)) -> Option<&wgpu::TextureView> {
        let mask = self.masks.iter().find(|mask| mask.size == size)?;
        Some(&mask.depth)
    }

    pub fn timing(&self) -> crate::GpuPassTiming {
        self.timer.as_ref().map_or_else(
            || crate::timing::untimed("ray-mask"),
            crate::timing::PassTimer::readout,
        )
    }

    pub fn timer(&self) -> Option<&crate::timing::PassTimer> {
        self.timer.as_ref()
    }

    /// Trace a view's occlusion over `region`, as `prepare_ray_occlusion`
    /// readied it. Returns its workgroups.
    pub fn encode_occlusion(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::ComputePipeline,
        region: crate::frame::PixelRect,
        timestamp_writes: Option<wgpu::ComputePassTimestampWrites<'_>>,
    ) -> u32 {
        let (Some(group), Some((_, trace))) = (&self.occlusion_group, &self.trace_group) else {
            return 0;
        };
        let workgroups = (
            region.width.div_ceil(MASK_WORKGROUP),
            region.height.div_ceil(MASK_WORKGROUP),
        );
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("render-wgpu ray occlusion"),
            timestamp_writes,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.set_bind_group(4, trace, &[]);
        pass.dispatch_workgroups(workgroups.0, workgroups.1, 1);
        workgroups.0 * workgroups.1
    }

    /// After the view's encoder is submitted.
    pub fn submitted(&mut self) {
        if let Some(timer) = &mut self.timer {
            timer.submitted();
        }
    }
}

/// The mask: coloured sun transmittance in rgb, and the distance to the
/// pixel's surface in a (`ray_mask.wgsl`, `ray.wgsl`).
const MASK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// `MaskParams` in `ray_mask.wgsl`.
const MASK_PARAMS_BYTES: u64 = 64 + 16 + 16 + 16;
const MASK_WORKGROUP: u32 = 8;

/// [`BLUE_NOISE`] as `ray_blue_noise` reads it: a word a texel.
fn blue_noise_words() -> Vec<u32> {
    BLUE_NOISE
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[x, y]| u32::from(*x) | u32::from(*y) << 8)
        .collect()
}

/// Group 0 of the mask pass (`ray_mask.wgsl`).
/// How the sun's mask is made, and ambient occlusion by rays.
pub(crate) fn mask_work(rays: wgpu::BindGroupLayout, features: Features) -> SlowWork {
    traced_work(
        "render-wgpu ray mask",
        "cs_mask",
        pass_layout,
        rays,
        features,
    )
}

pub(crate) fn occlusion_work(rays: wgpu::BindGroupLayout) -> SlowWork {
    let label = "render-wgpu ray occlusion";
    let features = Features::RAY_TRACE;
    traced_work(label, "cs_occlusion", occlusion_layout, rays, features)
}

fn traced_work(
    label: &'static str,
    entry_point: &'static str,
    layout: fn(&wgpu::Device) -> wgpu::BindGroupLayout,
    rays: wgpu::BindGroupLayout,
    features: Features,
) -> SlowWork {
    Box::new(move |device, shaders| {
        let module = shaders
            .module(device, crate::shaders::Entry::RayMask, features)
            .expect("the ray mask composes");
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: &[Some(&layout(device)), None, None, None, Some(&rays)],
            immediate_size: 0,
        });
        SlowPipelines::Compute(
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                module: &module,
                entry_point: Some(entry_point),
                compilation_options: Default::default(),
                cache: None,
            }),
        )
    })
}

fn pass_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let compute = wgpu::ShaderStages::COMPUTE;
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("render-wgpu ray mask"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: compute,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: compute,
                ty: wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format: MASK_FORMAT,
                    view_dimension: wgpu::TextureViewDimension::D2,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: compute,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    })
}

fn parts_buffer(device: &wgpu::Device, parts: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("render-wgpu ray parts"),
        size: parts.max(1) * PART_BYTES,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Group 0 of ambient occlusion's pass (`ray_mask.wgsl` `cs_occlusion`).
fn occlusion_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let compute = wgpu::ShaderStages::COMPUTE;
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("render-wgpu ray occlusion"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: compute,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: compute,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: compute,
                ty: wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format: crate::ambient_occlusion::OCCLUSION_FORMAT,
                    view_dimension: wgpu::TextureViewDimension::D2,
                },
                count: None,
            },
        ],
    })
}

/// What turns the clip space of `view_proj` into places from `eye`, in f64 so
/// the eye's own large coordinates cancel: a kilometre from the origin they
/// cost a decimetre a few hundred metres off, and a ray started under the
/// ground it left.
pub(crate) fn places_from_clip(view_proj: &glam::Mat4, eye: glam::Vec3) -> glam::Mat4 {
    (view_proj.as_dmat4() * glam::DMat4::from_translation(eye.as_dvec3()))
        .inverse()
        .as_mat4()
}

/// `MaskParams` in `ray_mask.wgsl`.
fn mask_params(
    view_proj: &glam::Mat4,
    eye: glam::Vec3,
    toward: glam::Vec3,
    radius: f32,
    viewport: crate::frame::PixelRect,
) -> [u32; (MASK_PARAMS_BYTES / 4) as usize] {
    let mut params = [0u32; (MASK_PARAMS_BYTES / 4) as usize];
    params[..16].copy_from_slice(
        &places_from_clip(view_proj, eye)
            .to_cols_array()
            .map(f32::to_bits),
    );
    params[16..19].copy_from_slice(&eye.to_array().map(f32::to_bits));
    params[20..23].copy_from_slice(&toward.to_array().map(f32::to_bits));
    params[23] = radius.to_bits();
    params[24..28].copy_from_slice(&[viewport.x, viewport.y, viewport.width, viewport.height]);
    params
}

/// Group 4 of the world pipelines that trace the sun's shadows
/// (`ray.wgsl`).
pub(crate) fn layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    // The world pass's fragments and the mask pass trace.
    let fragment = wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE;
    let storage = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: fragment,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("render-wgpu ray shadows"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: fragment,
                ty: wgpu::BindingType::AccelerationStructure {
                    vertex_return: false,
                },
                count: None,
            },
            storage(1),
            storage(FIRST_VERTICES),
            storage(FIRST_INDICES),
            wgpu::BindGroupLayoutEntry {
                binding: 4,
                visibility: fragment,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: std::num::NonZeroU32::new(RAY_TEXTURES),
            },
            wgpu::BindGroupLayoutEntry {
                binding: 5,
                visibility: fragment,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: std::num::NonZeroU32::new(RAY_TEXTURES),
            },
            // Storage, not uniform: a group with a binding array may hold
            // no uniform buffer.
            storage(6),
            wgpu::BindGroupLayoutEntry {
                binding: 7,
                visibility: fragment,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            storage(8),
            storage(9),
        ]
        .into_iter()
        .chain(layout_entries(&PAGES_BINDINGS, fragment))
        // The voxel volumes' store, which a ray walks where it meets one.
        .chain(crate::volumes::store_entries(VOLUMES_BINDING, fragment))
        .chain(
            [DIRECT_BINDING, DIRECT_BINDING + 1, DIRECT_TINT_BINDING].map(|binding| {
                wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility: fragment,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                }
            }),
        )
        .chain([
            storage(SEA_BINDING),
            wgpu::BindGroupLayoutEntry {
                binding: SEA_BINDING + 1,
                visibility: fragment,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: SEA_BINDING + 2,
                visibility: fragment,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: SEA_OUTER_COAST_BINDING,
                visibility: fragment,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
        ])
        .chain((POOL_BINDING..POOL_BINDING + POOL_LATER).map(storage))
        .chain(std::iter::once(storage(CUBE_PAGES_BINDING)))
        .collect::<Vec<_>>(),
    })
}

/// A texture without a slot, and whether its part is masked: masked parts
/// are given slots first.
type Unslotted = (String, bool);

/// What rays read of a pooled part.
struct PooledRow {
    words: [u32; PART_WORDS],
    /// Its texture, where no slot was left for it.
    unslotted: Option<Unslotted>,
    emissive: Option<EmissivePart>,
}

fn pool_encoder(gpu: &crate::Gpu) -> wgpu::CommandEncoder {
    let label = Some("render-wgpu ray shadows pool");
    let descriptor = wgpu::CommandEncoderDescriptor { label };
    gpu.device.create_command_encoder(&descriptor)
}

/// How far a part that sways by `bend`, `bow` and `top` (`Renderer::sway`)
/// stands at most from where a straight lean has it, at unit strength.
fn sway_gap([bend, bow, top]: [f32; 3]) -> f32 {
    bend * bow * (1.0 - (bow / (top + bow).max(1e-6)).sqrt()).powi(2)
}

fn row_gap(row: &[u32; PART_WORDS]) -> f32 {
    let [bend, bow, top] = [0, 1, 2].map(|at| f32::from_bits(row[SWAY][at]));
    sway_gap([bend, bow, top])
}

impl Renderer {
    /// Bring the pooled parts' geometry, rows and textures up to date with
    /// the parts the ray scene listed again, after `prepare_ray_scene`.
    pub(crate) fn prepare_ray_shadows(&mut self) {
        let Some(mut shadows) = self.ray_shadows.take() else {
            return;
        };
        if let Some(scene) = &self.ray_scene {
            let mut encoder = None;
            // A texture may have gone with the scene's last change.
            let textures = &self.tables.textures;
            let current = match shadows.prepared {
                None => false,
                Some(at) if at == self.scene_generation => true,
                Some(_) => (shadows.textures.iter()).all(|held| textures.contains_key(held)),
            };
            let slots = shadows.textures.len();
            let laid_out = current
                && scene.listed().is_some_and(|parts| {
                    self.lay_out_parts(&mut shadows, scene, parts, &mut encoder)
                });
            shadows.changes += u64::from(shadows.textures.len() != slots);
            if let Some(encoder) = encoder {
                self.gpu.queue.submit([encoder.finish()]);
            }
            if !laid_out {
                self.lay_out_all(&mut shadows, scene);
            }
            self.late_issues
                .extend(shadows.warning().map(|detail| crate::ApplyIssue {
                    op: "ray-traced lighting",
                    detail,
                }));
            shadows.prepared = Some(self.scene_generation);
        }
        self.ray_shadows = Some(shadows);
    }

    /// Lay out what `parts` have now, in the pool, the rows and the slots as
    /// they are. Whether there was room: without, all is laid out again.
    fn lay_out_parts(
        &self,
        shadows: &mut RayShadows,
        scene: &crate::ray_scene::RayScene,
        parts: &[PartId],
        encoder: &mut Option<wgpu::CommandEncoder>,
    ) -> bool {
        let mut glowing = false;
        for &part in parts {
            let Some((mut row, emissive)) = self.lay_out_part(shadows, scene, part, encoder) else {
                return false;
            };
            // How it is aimed at stands until all that glows is listed.
            if let (Some(row), true, Some(was)) =
                (&mut row, emissive.is_some(), shadows.rows.get(&part))
            {
                row[AIMED].copy_from_slice(&was[AIMED]);
            }
            let at = u64::from(part) * PART_BYTES;
            if row.is_some() && at + PART_BYTES > shadows.parts.size() {
                shadows.renew_rows(&self.gpu, part);
                for (&part, row) in &shadows.rows {
                    let at = u64::from(part) * PART_BYTES;
                    shadows.writes.put(at, bytemuck::cast_slice(row));
                }
            }
            shadows.sway_gap = shadows.sway_gap.max(row.map_or(0.0, |row| row_gap(&row)));
            let was = match row {
                Some(row) => shadows.rows.insert(part, row),
                None => shadows.rows.remove(&part),
            };
            if was != row {
                let words = row.unwrap_or([0; PART_WORDS]);
                shadows.writes.put(at, bytemuck::cast_slice(&words));
            }
            if emissive.is_some() || was.is_some_and(|was| was[AIMED] != [0; 2]) {
                shadows.glow.parts.retain(|held| held.part != part);
                shadows.glow.parts.extend(emissive);
                glowing = true;
            }
            // The slot it gave up may be another's.
            let slot = |row: [u32; PART_WORDS]| row[SLOT];
            if let (false, Some(gone)) = (shadows.unslotted.is_empty(), was.map(slot)) {
                let given_up = gone != NO_TEXTURE && row.map(slot) != Some(gone);
                let holds = |(&part, row): (&PartId, &[u32; PART_WORDS])| {
                    row[SLOT] == gone && !scene.is_volume(part)
                };
                if given_up && !shadows.rows.iter().any(holds) {
                    return false;
                }
            }
        }
        if glowing {
            for (part, aimed) in shadows.glow.list(&self.gpu) {
                let row = shadows.rows.get_mut(&part).expect("what glows has a row");
                if row[AIMED] != aimed.words() {
                    row[AIMED].copy_from_slice(&aimed.words());
                    let at = u64::from(part) * PART_BYTES;
                    shadows.writes.put(at, bytemuck::cast_slice(&row[..]));
                }
            }
        }
        shadows.writes.flush(&self.gpu, &shadows.parts);
        shadows.pool.vertex_end <= POOL_VERTICES.max(2 * shadows.pool.live)
            && (parts.is_empty() || shadows.bare.is_empty() || !self.bare_fit(shadows, scene))
    }

    /// Whether laying all out again would find room for an eighth of the
    /// pool or more of what is bare: scenes that pass it are laid out, all of
    /// it, no more often than they change by as much.
    fn bare_fit(&self, shadows: &RayShadows, scene: &crate::ray_scene::RayScene) -> bool {
        let pool = &shadows.pool;
        let (mut meshes, mut ranges) = (HashSet::new(), HashSet::new());
        let (mut vertices, mut indices) = (0, 0);
        for masked in scene.all_pooled() {
            let (Some(range), Some(mesh)) = (masked.range(), self.masked_mesh(masked)) else {
                continue;
            };
            if pool.vertices(masked, mesh).is_some() && meshes.insert(range.0.clone()) {
                vertices += mesh.vertices.size;
            }
            if pool.ranges.contains_key(&range) {
                let count = u64::from(range.2);
                indices += u64::from(ranges.insert(range)) * count * INDEX_BYTES;
            }
        }
        let stale = |end: u64, live: u64, bytes: u64| end.saturating_sub(live) > bytes / 8;
        stale(
            pool.vertex_end * VERTEX_BYTES,
            vertices,
            pool.vertices.bytes,
        ) || stale(pool.index_end * INDEX_BYTES, indices, pool.indices.bytes)
    }

    /// A part's row, if rays read one of it, its geometry placed and its
    /// texture in a slot, and what it gives of light; none without room. A
    /// part that asks for the texture it already went without has none still.
    #[allow(clippy::type_complexity)]
    fn lay_out_part(
        &self,
        shadows: &mut RayShadows,
        scene: &crate::ray_scene::RayScene,
        part: PartId,
        encoder: &mut Option<wgpu::CommandEncoder>,
    ) -> Option<(Option<[u32; PART_WORDS]>, Option<EmissivePart>)> {
        let without = shadows.unslotted.remove(&part);
        shadows.bare.remove(&part);
        if scene.is_volume(part) {
            let (row, emissive) = self.volume_row(part);
            return Some((Some(row), emissive));
        }
        let Some(masked) = scene.pooled(part) else {
            return Some((None, None));
        };
        let place = match masked.unpooled() {
            Some(place) => Some(place),
            None => {
                let Some(mesh) = self.masked_mesh(masked) else {
                    return Some((None, None));
                };
                match shadows.pool.held(masked, mesh) {
                    Some(place) => Some(place),
                    None => {
                        let encoder = encoder.get_or_insert_with(|| pool_encoder(&self.gpu));
                        match shadows.pool.place(encoder, masked, mesh) {
                            Ok(place) => Some(place),
                            Err(true) => None,
                            Err(false) => return None,
                        }
                    }
                }
            }
        };
        if place.is_none() {
            shadows.bare.insert(part);
        }
        let Some(row) = self.pooled_row(&mut shadows.textures, &mut shadows.glow, masked, place)
        else {
            return Some((None, None));
        };
        if let Some(wanted) = row.unslotted {
            if without.as_ref() != Some(&wanted) {
                return None;
            }
            shadows.unslotted.insert(part, wanted);
        }
        Some((Some(row.words), row.emissive))
    }

    /// Whether a part's material is masked.
    fn masks(&self, part: PartId) -> bool {
        let class = &self.tables.parts.state[part as usize].class;
        class.features.contains(Features::MASK)
    }

    /// Whether a part casts a tinted sun shadow.
    fn tints_shadow(&self, part: PartId) -> bool {
        self.tables.parts.state[part as usize].class.tinted_shadow
    }

    /// Lay every pooled part out, without what no part has any more.
    fn lay_out_all(&self, shadows: &mut RayShadows, scene: &crate::ray_scene::RayScene) {
        shadows.layouts += 1;
        let mut masked: Vec<&Masked> = scene.all_pooled().collect();
        // Masked and tinted-shadow parts take their texture slots first:
        // without one they lose their cut-out or stained-glass pattern, and
        // the others a colour they keep as a mean.
        masked.sort_by_key(|masked| !(self.masks(masked.part) || self.tints_shadow(masked.part)));
        let device = &self.gpu.device;
        // Meshes and ranges no pooled part draws any more are stale; lay
        // the pool out again once they outnumber the live.
        let drawn: HashSet<(DrawnMesh, u32, u32)> = (masked.iter())
            .filter(|masked| masked.unpooled().is_none())
            .filter_map(|masked| masked.range())
            .collect();
        let meshes: HashMap<&DrawnMesh, &Masked> = masked
            .iter()
            .filter(|masked| masked.unpooled().is_none())
            .map(|masked| (&masked.mesh, *masked))
            .collect();
        let pool = &mut shadows.pool;
        pool.ranges.retain(|range, _| drawn.contains(range));
        pool.meshes.retain(|mesh, _| meshes.contains_key(mesh));
        let live: u64 = pool.meshes.values().map(|placed| placed.count).sum();
        if pool.vertex_end > POOL_VERTICES.max(2 * live) {
            *pool = Pool::new(
                device,
                pool.vertices.bytes / VERTEX_BYTES,
                pool.indices.bytes / INDEX_BYTES,
                shadows.page,
            );
            shadows.changes += 1;
        }
        let mut encoder = pool_encoder(&self.gpu);
        let mut placed = self.place_masked(&mut shadows.pool, &mut encoder, &masked, false);
        if placed.is_none() {
            // Out of room: lay it all out again in more than it needs, and
            // what no pool holds goes without.
            let vertices: u64 = meshes
                .values()
                .filter_map(|masked| self.masked_mesh(masked))
                .map(|mesh| mesh.vertices.size / VERTEX_BYTES)
                .sum();
            let indices: u64 = drawn.iter().map(|(_, _, count)| u64::from(*count)).sum();
            shadows.pool = Pool::roomy(device, vertices, indices, shadows.page);
            shadows.changes += 1;
            encoder = pool_encoder(&self.gpu);
            placed = self.place_masked(&mut shadows.pool, &mut encoder, &masked, true);
        }
        shadows.pool.live = (shadows.pool.meshes.values())
            .map(|placed| placed.count)
            .sum();
        let placed = placed.unwrap_or_default();
        let mut rows = HashMap::with_capacity(placed.len());
        let mut textures = Vec::new();
        shadows.unslotted.clear();
        shadows.glow.parts.clear();
        shadows.bare = (placed.iter())
            .filter(|(_, place)| place.is_none())
            .map(|(masked, _)| masked.part)
            .collect();
        for (masked, place) in placed {
            let Some(row) = self.pooled_row(&mut textures, &mut shadows.glow, masked, place) else {
                continue;
            };
            (shadows.unslotted).extend(row.unslotted.map(|wanted| (masked.part, wanted)));
            shadows.glow.parts.extend(row.emissive);
            rows.insert(masked.part, row.words);
        }
        if textures != shadows.textures {
            shadows.textures = textures;
            shadows.changes += 1;
        }
        for part in (0..self.tables.parts.meta.len() as PartId).filter(|&id| scene.is_volume(id)) {
            let (row, emissive) = self.volume_row(part);
            shadows.glow.parts.extend(emissive);
            rows.insert(part, row);
        }
        for (part, aimed) in shadows.glow.list(&self.gpu) {
            let row = rows.get_mut(&part).expect("what glows has a row");
            row[AIMED].copy_from_slice(&aimed.words());
        }
        self.write_ray_rows(shadows, rows);
        self.gpu.queue.submit([encoder.finish()]);
    }

    /// The mesh a masked part draws.
    fn masked_mesh(&self, masked: &Masked) -> Option<&GpuMesh> {
        let part = self.tables.parts.meta[masked.part as usize].as_ref()?;
        self.part_mesh(part)?.as_triangles(&self.gpu)
    }

    /// Each masked part's place in `pool`; none when the pool has no room
    /// for them all, but where `bare` lets those it has none for go without.
    fn place_masked<'a>(
        &self,
        pool: &mut Pool,
        encoder: &mut wgpu::CommandEncoder,
        masked: &[&'a Masked],
        bare: bool,
    ) -> Option<Vec<(&'a Masked, Place)>> {
        let mut placed = Vec::with_capacity(masked.len());
        for &entry in masked {
            if let Some(place) = entry.unpooled() {
                placed.push((entry, Some(place)));
                continue;
            }
            let Some(mesh) = self.masked_mesh(entry) else {
                continue;
            };
            let place = pool.place(encoder, entry, mesh).ok();
            if place.is_none() && !bare {
                return None;
            }
            placed.push((entry, place));
        }
        Some(placed)
    }

    /// A pooled part's row, its geometry placed at a first index and vertex,
    /// or bare without a place. Its texture takes a slot of `textures`, if it
    /// has none there yet.
    fn pooled_row(
        &self,
        textures: &mut Vec<String>,
        glow: &mut RayGlow,
        entry: &Masked,
        place: Place,
    ) -> Option<PooledRow> {
        let bare = place.is_none();
        let (first_index, first_vertex) = place.unwrap_or_default();
        let parts = &self.tables.parts;
        let part = parts.meta[entry.part as usize].as_ref()?;
        let sway = self.sway(entry.part).unwrap_or_default().map(f32::to_bits);
        if entry.geometry == Pooled::Sway {
            let mut words = [0u32; PART_WORDS];
            words[SLOT] = NO_TEXTURE;
            words[SWAY].copy_from_slice(&sway);
            return Some(PooledRow {
                words,
                unslotted: None,
                emissive: None,
            });
        }
        let mut unslotted = None;
        let mut emissive = None;
        // As the raster passes read it: the wind's flutter, or occlusion.
        let class = parts.state[entry.part as usize].class;
        let features = class.features;
        let alpha_is_no_coverage = [Features::WIND, Features::VERTEX_OCCLUSION]
            .iter()
            .any(|feature| features.contains(*feature));
        let at = entry.part as usize * crate::tables::PART_ROW_FLOATS;
        let colour = &parts.gpu[at + 28..at + 32];
        let emission = &parts.gpu[at + 32..at + 35];
        let (mut row, mean, tint_override) = match &part.material {
            MaterialRef::Retained(_, row) => {
                let size = row
                    .descriptor
                    .texture
                    .as_ref()
                    .and_then(|texture| self.tables.textures.get(texture))
                    .map(|texture| texture.size);
                let params = crate::apply::MaterialParams::of(&row.descriptor, size);
                let slot = match &row.descriptor.texture {
                    Some(texture) if !bare && self.tables.textures.contains_key(texture) => {
                        match textures.iter().position(|held| held == texture) {
                            Some(slot) => slot as u32,
                            None if textures.len() < RAY_TEXTURES as usize => {
                                textures.push(texture.clone());
                                textures.len() as u32 - 1
                            }
                            None => {
                                unslotted = Some((
                                    texture.clone(),
                                    self.masks(entry.part) || class.tinted_shadow,
                                ));
                                NO_TEXTURE
                            }
                        }
                    }
                    _ => NO_TEXTURE,
                };
                let [a, b, c, d, e, f] = row
                    .maps
                    .base
                    .unwrap_or(crate::glb::UvTransform::IDENTITY)
                    .0
                    .map(f32::to_bits);
                let (tile, rect) = params
                    .voxel_surface
                    .map_or(([0.0; 4], [0.0; 4]), |surface| {
                        (
                            [
                                surface.tile_scale[0],
                                surface.tile_scale[1],
                                surface.tile_origin[0],
                                surface.tile_origin[1],
                            ],
                            [
                                surface.uv_min[0],
                                surface.uv_min[1],
                                surface.uv_max[0],
                                surface.uv_max[1],
                            ],
                        )
                    });
                let kind = u32::from(params.alpha_cutoff.is_some()) * PART_MASKED
                    + u32::from(params.voxel_surface.is_some()) * PART_VOXEL
                    + u32::from(alpha_is_no_coverage) * PART_WHOLE
                    + u32::from(class.double_sided) * PART_DOUBLE_SIDED
                    + u32::from(class.tinted_shadow) * PART_TINTED_SHADOW;
                let mut row_words = [0u32; PART_WORDS];
                row_words[..4].copy_from_slice(&[first_index, first_vertex, slot, kind]);
                row_words[4..8].copy_from_slice(&[
                    a,
                    b,
                    c,
                    params.alpha_cutoff.unwrap_or(0.0).to_bits(),
                ]);
                row_words[8..11].copy_from_slice(&[d, e, f]);
                row_words[12..16].copy_from_slice(&tile.map(f32::to_bits));
                row_words[16..20].copy_from_slice(&rect.map(f32::to_bits));
                row_words[23] = params.roughness.to_bits();
                row_words[27] = params.metalness.to_bits();
                let mean = (slot == NO_TEXTURE)
                    .then_some(row.mean)
                    .flatten()
                    .map(|mean| mean.albedo)
                    .unwrap_or([1.0; 3]);
                let tint_override = class.tinted_shadow.then_some(params.shadow_transmission);
                (row_words, mean, tint_override)
            }
            // Lit but untextured, or flat: no texture, full roughness. A
            // volume has no geometry to pool (`volume_row`).
            MaterialRef::LitFallback
            | MaterialRef::Unlit
            | MaterialRef::Volume(_)
            | MaterialRef::Cells(..) => {
                let mut row_words = [0u32; PART_WORDS];
                row_words[..4].copy_from_slice(&[first_index, first_vertex, NO_TEXTURE, 0]);
                row_words[23] = 1.0f32.to_bits();
                (row_words, [1.0; 3], None)
            }
        };
        row[3] |= match entry.geometry {
            Pooled::Range { .. } | Pooled::Sway => 0,
            Pooled::Page => PART_PAGE,
            Pooled::Cubes { .. } => PART_CUBES,
        };
        if bare {
            row[3] = PART_BARE | (row[3] & (PART_TINTED_SHADOW | PART_DOUBLE_SIDED));
        }
        row[SWAY].copy_from_slice(&sway);
        row[11] = colour[3].to_bits();
        let base_rgb = tint_override.unwrap_or([colour[0], colour[1], colour[2]]);
        for channel in 0..3 {
            row[20 + channel] = (base_rgb[channel] * mean[channel]).to_bits();
            row[24 + channel] = emission[channel].to_bits();
        }
        // A part scattered in copies is found by rays alone: its row has
        // no one transform to sample a light from. A page is too: it has
        // no pooled triangles, and neither has a bare part.
        if let Some(range) = entry.range().filter(|_| {
            !bare
                && emission.iter().any(|channel| *channel > 0.0)
                && parts.state[entry.part as usize].scatter_level.is_none()
        }) {
            let luminance = crate::probes::luminance_of(glam::Vec3::from_slice(emission));
            let rows = by_rows(&parts.gpu[at..at + 16], 1.0);
            emissive = self.masked_mesh(entry).map(|mesh| EmissivePart {
                part: entry.part,
                rows,
                bounds: parts.state[entry.part as usize].world_bounds,
                cut_out: row[3] & PART_MASKED != 0,
                lamp: Lamp::Triangles(glow.shares(range, &rows, &mesh.cpu), luminance),
            });
        }
        if parts.state[entry.part as usize].scatter_level.is_some() {
            row[30] = 1.0f32.to_bits();
        }
        Some(PooledRow {
            words: row,
            unslotted,
            emissive,
        })
    }

    /// A voxel volume's row: where its cells are in the store, and what a
    /// path reads of its materials' places. One with glowing cells is an
    /// emissive part.
    fn volume_row(&self, part: PartId) -> ([u32; PART_WORDS], Option<EmissivePart>) {
        let mut emissive = None;
        let drawn = &self.tables.parts.rows[part as usize];
        let [x, y, z, across] = drawn.texture_space;
        let mut row = [0u32; PART_WORDS];
        row[..4].copy_from_slice(&drawn.palette);
        row[12..16].copy_from_slice(&[x, y, z, 1.0 / across].map(f32::to_bits));
        let surface = self.tables.parts.surfaces.get(&part);
        if let Some(Surface::Volume(VolumeSurface { faces, lamps, .. })) = surface {
            if !faces.is_empty() {
                let at = part as usize * crate::tables::PART_ROW_FLOATS;
                emissive = Some(EmissivePart {
                    part,
                    rows: by_rows(&self.tables.parts.gpu[at..at + 16], 1.0 / across),
                    bounds: self.tables.parts.state[part as usize].world_bounds,
                    cut_out: false,
                    lamp: Lamp::Faces(faces.clone(), lamps.clone()),
                });
            }
        }
        (row, emissive)
    }

    /// Write the rows that changed, and clear those of parts no longer
    /// masked.
    fn write_ray_rows(&self, shadows: &mut RayShadows, rows: HashMap<PartId, [u32; PART_WORDS]>) {
        let last = rows.keys().max().copied().unwrap_or(0);
        if (u64::from(last) + 1) * PART_BYTES > shadows.parts.size() {
            shadows.renew_rows(&self.gpu, last);
            shadows.rows.clear();
        }
        let changed = rows
            .iter()
            .filter(|(part, row)| shadows.rows.get(part) != Some(row));
        let mut changed: Vec<_> = changed.map(|(part, row)| (*part, *row)).collect();
        let gone = shadows.rows.keys().filter(|part| !rows.contains_key(part));
        changed.extend(gone.map(|part| (*part, [0; PART_WORDS])));
        changed.sort_unstable_by_key(|(part, _)| *part);
        for (part, row) in changed {
            let at = u64::from(part) * PART_BYTES;
            shadows.writes.put(at, bytemuck::cast_slice(&row));
        }
        shadows.writes.flush(&self.gpu, &shadows.parts);
        shadows.sway_gap = rows.values().map(row_gap).fold(0.0, f32::max);
        shadows.rows = rows;
    }

    /// The tangent of the angle the sun's disc reaches from its centre, as
    /// its shadows are softened.
    pub(crate) fn sun_spread(&self) -> f32 {
        let radius = self
            .tables
            .environment
            .atmosphere
            .as_ref()
            .map_or(SUN_RADIUS_DEGREES, |atmosphere| {
                atmosphere.sun_radius_degrees
            });
        radius.max(SUN_RADIUS_DEGREES).to_radians().tan()
    }

    /// This frame's rays' shape (`soft` under a temporal stage), after the
    /// frame's TLAS is built (`ray_scene.rs`), and what the groups bind.
    pub(crate) fn bind_ray_shadows(&mut self, soft: bool) {
        let spread = if soft { self.sun_spread() } else { 0.0 };
        let (Some(shadows), Some(scene)) = (&mut self.ray_shadows, &self.ray_scene) else {
            return;
        };
        let sea = self.ocean.as_mut().and_then(|ocean| {
            // Shadows and occlusion alone look for no surface.
            let looks = if self.ray_reference_wanted {
                Some(REFERENCE)
            } else {
                (self.traces_reflections || self.ray_gi.is_some()).then_some(LIVE)
            };
            ocean.ready_rays(&self.gpu, &mut self.layouts.shaders, looks);
            ocean.ray_map().map(|(made, ..)| made)
        });
        if shadows.sea != sea {
            shadows.sea = sea;
            shadows.rebind();
        }
        shadows.bound = scene
            .traced()
            .map(|(_, generation)| (shadows.changes, generation, self.volumes.bound()));
        shadows.frames = (shadows.frames + 1) % (1 << 20);
        // Without a temporal stage to gather it, noise that changes each
        // frame would flicker.
        let wind = crate::frame::wind_uniform(self.tables.environment.wind);
        let mut params = [0.0f32; 12];
        params[..4].copy_from_slice(&[
            spread,
            if soft { shadows.frames as f32 } else { 0.0 },
            NORMAL_OFFSET,
            NORMAL_OFFSET_PER_METRE,
        ]);
        params[4..8].copy_from_slice(&wind);
        params[8] = self.presentation_time as f32;
        params[9] = wind[2] * shadows.sway_gap * SWAY_SIZE;
        params[10] = if scene.has_tinted_shadows() { 1.0 } else { 0.0 };
        shadows.windy = wind[2] > 0.0;
        self.gpu
            .queue
            .write_buffer(&shadows.params, 0, bytemuck::cast_slice(&params));
        if let Some(timer) = &mut shadows.timer {
            timer.collect(&self.gpu);
        }
    }

    /// Group 4 of the world pipelines that read the direct light traced
    /// into `light`, the glowing parts' into `glow`, and per-slot tinted sun
    /// transmittances into `sun_tint`, where any was.
    pub(crate) fn ray_direct_group(
        &self,
        shadows: &RayShadows,
        light: &wgpu::TextureView,
        glow: Option<&wgpu::TextureView>,
        sun_tint: Option<&wgpu::TextureView>,
    ) -> Option<wgpu::BindGroup> {
        let glow = glow.unwrap_or(&shadows.unbound_direct[1]);
        let tint = sun_tint.unwrap_or(&shadows.unbound_direct[2]);
        self.ray_group(shadows, &shadows.unbound_mask, [light, glow, tint])
    }

    /// Group 4 of the world pipelines or a tracing pass, over `mask` and the
    /// `direct` light's three stores (`ray_direct`, `ray_glow`, `ray_direct_tint`).
    fn ray_group(
        &self,
        shadows: &RayShadows,
        mask: &wgpu::TextureView,
        direct: [&wgpu::TextureView; 3],
    ) -> Option<wgpu::BindGroup> {
        let layout = self.layouts.ray.as_ref()?;
        let (tlas, _) = self.ray_scene.as_ref()?.traced()?;
        // Every slot holds a view and its sampler, as its material binds
        // them; those past the textures repeat white.
        let (mut views, mut samplers): (Vec<&wgpu::TextureView>, Vec<&wgpu::Sampler>) = shadows
            .textures
            .iter()
            .map(|texture| {
                self.tables
                    .textures
                    .get(texture)
                    .unwrap_or(&self.white)
                    .material_binding()
            })
            .unzip();
        let (white_view, white_sampler) = self.white.material_binding();
        views.resize(RAY_TEXTURES as usize, white_view);
        samplers.resize(RAY_TEXTURES as usize, white_sampler);
        let (sea, coast, outer_coast) = (self.ocean.as_ref())
            .and_then(crate::ocean::Ocean::ray_map)
            .map_or(
                (&shadows.unbound_sea, white_view, white_view),
                |(_, map, coast, outer_coast)| (map, coast, outer_coast),
            );
        fn entry(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry {
                binding,
                resource: buffer.as_entire_binding(),
            }
        }
        Some(
            self.gpu
                .device
                .create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("render-wgpu ray shadows"),
                    layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: tlas.as_binding(),
                        },
                        entry(1, &shadows.parts),
                        entry(FIRST_VERTICES, &shadows.pool.vertices.pages[0]),
                        entry(FIRST_INDICES, &shadows.pool.indices.pages[0]),
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: wgpu::BindingResource::TextureViewArray(&views),
                        },
                        wgpu::BindGroupEntry {
                            binding: 5,
                            resource: wgpu::BindingResource::SamplerArray(&samplers),
                        },
                        entry(6, &shadows.params),
                        wgpu::BindGroupEntry {
                            binding: 7,
                            resource: wgpu::BindingResource::TextureView(mask),
                        },
                        entry(8, &shadows.blue_noise),
                        entry(9, &self.parts_buffer),
                    ]
                    .into_iter()
                    .chain(group_entries(
                        &PAGES_BINDINGS,
                        self.terrain_pages.runs.views(),
                    ))
                    .chain(self.volumes.bindings(VOLUMES_BINDING))
                    .chain(
                        [DIRECT_BINDING, DIRECT_BINDING + 1, DIRECT_TINT_BINDING]
                            .into_iter()
                            .zip(direct)
                            .map(|(binding, store)| wgpu::BindGroupEntry {
                                binding,
                                resource: wgpu::BindingResource::TextureView(store),
                            }),
                    )
                    .chain([
                        entry(SEA_BINDING, &sea.rows),
                        wgpu::BindGroupEntry {
                            binding: SEA_BINDING + 1,
                            resource: wgpu::BindingResource::TextureView(&sea.view),
                        },
                        wgpu::BindGroupEntry {
                            binding: SEA_BINDING + 2,
                            resource: wgpu::BindingResource::TextureView(coast),
                        },
                        wgpu::BindGroupEntry {
                            binding: SEA_OUTER_COAST_BINDING,
                            resource: wgpu::BindingResource::TextureView(outer_coast),
                        },
                    ])
                    .chain(
                        (POOL_BINDING..)
                            .zip(
                                (shadows.pool.vertices.pages[1..].iter())
                                    .chain(&shadows.pool.indices.pages[1..]),
                            )
                            .map(|(binding, page)| entry(binding, page)),
                    )
                    .chain(std::iter::once(entry(
                        CUBE_PAGES_BINDING,
                        self.cube_pages.buffer(),
                    )))
                    .collect::<Vec<_>>(),
                }),
        )
    }

    /// Ready the group 4 of a compute pass that traces. Whether it can.
    pub(crate) fn refresh_ray_trace_group(&mut self) -> bool {
        let Some(mut shadows) = self.ray_shadows.take() else {
            return false;
        };
        self.refresh_trace_group(&mut shadows);
        let ready = shadows.bound.is_some() && shadows.trace_group.is_some();
        self.ray_shadows = Some(shadows);
        ready
    }

    /// The mask pass's and ambient occlusion's group 4, made again when
    /// what it binds changed.
    fn refresh_trace_group(&self, shadows: &mut RayShadows) {
        let Some(bound) = shadows.bound else {
            return;
        };
        if shadows
            .trace_group
            .as_ref()
            .is_none_or(|(at, _)| *at != bound)
        {
            shadows.trace_group = self
                .ray_group(
                    shadows,
                    &shadows.unbound_mask,
                    shadows.unbound_direct.each_ref(),
                )
                .map(|group| (bound, group));
        }
    }

    /// Ready a view's ray-traced occlusion: its group over the pre-pass's
    /// `depth` and the `occlusion` the pass writes, and what the pass reads
    /// for `region` of them.
    pub(crate) fn prepare_ray_occlusion(
        &mut self,
        view_proj: &glam::Mat4,
        eye: glam::Vec3,
        radius: f32,
        region: crate::frame::PixelRect,
        depth: &wgpu::TextureView,
        occlusion: &wgpu::TextureView,
    ) {
        let Some(mut shadows) = self.ray_shadows.take() else {
            return;
        };
        self.refresh_trace_group(&mut shadows);
        let device = &self.gpu.device;
        let params = mask_params(view_proj, eye, glam::Vec3::ZERO, radius, region);
        self.gpu
            .queue
            .write_buffer(&shadows.occlusion_params, 0, bytemuck::cast_slice(&params));
        shadows.occlusion_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu ray occlusion"),
            layout: &shadows.occlusion_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: shadows.occlusion_params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(occlusion),
                },
            ],
        }));
        self.ray_shadows = Some(shadows);
    }

    /// Make a world view of `size` its mask and its groups, and write what
    /// its mask pass reads: the pre-pass's camera, the sun (`toward`) and
    /// the viewport. Returns whether the view traces.
    pub(crate) fn prepare_ray_mask(
        &mut self,
        size: (u32, u32),
        view_proj: &glam::Mat4,
        eye: glam::Vec3,
        toward: glam::Vec3,
        viewport: crate::frame::PixelRect,
    ) -> bool {
        let Some(mut shadows) = self.ray_shadows.take() else {
            return false;
        };
        let device = &self.gpu.device;
        if !shadows.masks.iter().any(|mask| mask.size == size) {
            let texture = |label, format, usage| {
                device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some(label),
                        size: wgpu::Extent3d {
                            width: size.0,
                            height: size.1,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format,
                        usage,
                        view_formats: &[],
                    })
                    .create_view(&Default::default())
            };
            let depth = texture(
                "render-wgpu ray mask depth",
                crate::target::DEPTH_FORMAT,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            );
            let view = texture(
                "render-wgpu ray mask",
                MASK_FORMAT,
                wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            );
            let params = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("render-wgpu ray mask params"),
                size: MASK_PARAMS_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let pass_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu ray mask"),
                layout: &shadows.pass_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&depth),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: params.as_entire_binding(),
                    },
                ],
            });
            shadows.masks.push(Mask {
                size,
                depth,
                params,
                pass_group,
                view,
                world: None,
            });
        }
        let ready = match shadows.bound {
            None => false,
            Some(bound) => {
                self.refresh_trace_group(&mut shadows);
                let at = shadows
                    .masks
                    .iter()
                    .position(|mask| mask.size == size)
                    .expect("made above");
                if shadows.masks[at]
                    .world
                    .as_ref()
                    .is_none_or(|(was, _)| *was != bound)
                {
                    let group = self.ray_group(
                        &shadows,
                        &shadows.masks[at].view,
                        shadows.unbound_direct.each_ref(),
                    );
                    shadows.masks[at].world = group.map(|group| (bound, group));
                }
                let params = mask_params(view_proj, eye, toward, 0.0, viewport);
                self.gpu.queue.write_buffer(
                    &shadows.masks[at].params,
                    0,
                    bytemuck::cast_slice(&params),
                );
                shadows.trace_group.is_some() && shadows.masks[at].world.is_some()
            }
        };
        self.ray_shadows = Some(shadows);
        ready && self.sun_pass_ready(SlowPass::SunMask)
    }

    /// Trace a world view's mask from the depth its pre-pass drew, then
    /// read the pass's time.
    pub(crate) fn encode_ray_mask(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        size: (u32, u32),
        viewport: crate::frame::PixelRect,
    ) {
        let glass = self.glass_in_sun();
        let Some(shadows) = self.ray_shadows.as_mut() else {
            return;
        };
        let (Some(mask), Some(pipeline), Some((_, trace))) = (
            shadows.masks.iter().find(|mask| mask.size == size),
            self.slow_passes.by_sun(glass, SlowPass::SunMask),
            &shadows.trace_group,
        ) else {
            return;
        };
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("render-wgpu ray mask"),
                timestamp_writes: shadows
                    .timer
                    .as_ref()
                    .and_then(|timer| timer.compute_writes_between(false, true)),
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &mask.pass_group, &[]);
            pass.set_bind_group(4, trace, &[]);
            pass.dispatch_workgroups(
                viewport.width.div_ceil(MASK_WORKGROUP),
                viewport.height.div_ceil(MASK_WORKGROUP),
                1,
            );
        }
        if let Some(timer) = &mut shadows.timer {
            timer.resolve(encoder);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A surface read from the depth buffer lies within the lift of the rays
    /// that leave it, whichever way a camera a kilometre from the
    /// world's origin looks.
    #[test]
    fn a_depth_turns_back_into_its_place() {
        let eye = glam::Vec3::new(1209.2, 95.7, -887.6);
        for heading in 0..36 {
            let forward = glam::Quat::from_rotation_y((10.0 * heading as f32).to_radians())
                * glam::Vec3::new(0.0, -0.2, -1.0);
            let view_proj = crate::depth::perspective(1.0, 16.0 / 9.0, 0.5, 6000.0)
                * glam::camera::rh::view::look_to_mat4(eye, forward, glam::Vec3::Y);
            let places = places_from_clip(&view_proj, eye);
            for away in [100.0, 200.0, 300.0, 450.0f32] {
                let place = forward.normalize() * away;
                let clip = view_proj.as_dmat4() * (eye.as_dvec3() + place.as_dvec3()).extend(1.0);
                let back = places.project_point3((clip.truncate() / clip.w).as_vec3());
                let off = back.distance(place);
                let lift = NORMAL_OFFSET + NORMAL_OFFSET_PER_METRE * away;
                assert!(off < lift, "{heading}: {off} m off, {away} m away");
            }
        }
    }

    /// Neighbours of blue noise differ by more than white noise's third of
    /// the range (0.39 here), on both channels, and each channel holds every value
    /// evenly: what a temporal stage gathers without clumps.
    #[test]
    fn the_noise_is_blue_and_even() {
        const SIZE: usize = 64;
        let texels = BLUE_NOISE.as_chunks::<2>().0;
        for channel in 0..2 {
            let value = |x: usize, y: usize| {
                f32::from(texels[(y % SIZE) * SIZE + x % SIZE][channel]) / 255.0
            };
            let mut difference = 0.0;
            for y in 0..SIZE {
                for x in 0..SIZE {
                    difference += (value(x, y) - value(x + 1, y)).abs();
                    difference += (value(x, y) - value(x, y + 1)).abs();
                }
            }
            let mean = difference / (2 * SIZE * SIZE) as f32;
            assert!(
                mean > 0.37,
                "channel {channel}: neighbours differ by {mean}"
            );
            let mut counts = [0u32; 256];
            texels
                .iter()
                .for_each(|texel| counts[usize::from(texel[channel])] += 1);
            assert!(counts.iter().all(|count| *count == 16), "channel {channel}");
        }
    }
}
