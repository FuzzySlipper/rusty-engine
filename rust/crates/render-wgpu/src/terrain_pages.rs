//! Heightfield tiles drawn from pages of their samples (#12193). A tile
//! uploads the heights, tints, weights and materials the product sampled,
//! and a compute pass (`terrain_derive.wgsl`) makes its page of them: each
//! vertex's normal and where it morphs to, each cell's diagonal and whose
//! its triangles are. Every tile of a size draws one index buffer, whose
//! vertices `rusty::terrain` reads from the page a part's row names, so the
//! tiles of a material are one instanced draw.
//!
//! The pages are runs of texels in one texture. A page is written once: a tile
//! sampled again is another page, and its texels are free when nothing draws
//! the one before. The texture grows as it fills, by a quarter once it is
//! large, and is made smaller once it has been half as large again as it need
//! be for a while: a few runs a frame go from past its new end into gaps
//! before it (`TerrainPages::resize`), and what keeps a run's place by value
//! is told (`TerrainPages::moved`).
//!
//! What reads triangles (the indirect light's bake, a wireframe, a ghost
//! plate) has the tile expanded on the CPU when it first asks
//! (`TerrainPage::triangles`, `CpuGeometry::page`). So is the whole tile
//! where no page can hold it: a device without the kernel, a texture as
//! large as the device takes, or `RendererOptions::heightfield_triangles`.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::Duration;

use render_model::{MeshPayloadSource, StaticMeshAsset};
use wgpu::util::DeviceExt;

use crate::arena::BufferRange;
use crate::ids::IdSet;
use crate::shaders::Features;
use crate::tables::{Aabb, CpuGeometry, GpuMesh, MorphStream, Topology};
use crate::volumes::Ranges;
use crate::Gpu;

/// `rusty::terrain` `TERRAIN_ACROSS`, and its header's flags.
const TEXELS_ACROSS: u32 = 4096;
const DETAIL: u32 = 0x10000;
const WEIGHTS: u32 = 0x20000;
const DATA: u32 = 0x40000;
/// The texture's lines with the first page in it, and at most: 512 MiB.
const FIRST_LINES: u32 = 64;
const MOST_LINES: u32 = 8192;
/// It doubles up to so many lines, 32 MiB, and grows by no fewer from there.
const LARGE_LINES: u32 = 512;
/// How long it is larger than it need be before it is made smaller: a place
/// that is left goes seconds before the one that is entered is all there.
const ROOMY: Duration = Duration::from_secs(5);
/// How long after the device had no memory for a larger one before a thread
/// asks again.
const REFUSED: Duration = Duration::from_secs(2);
/// What of it moves in one frame, at most: so many runs, and 4 MiB.
const STEP_RUNS: usize = 64;
const STEP_TEXELS: u32 = 1 << 18;
pub(crate) const TEXEL_BYTES: u64 = 16;
/// The materials a page tells apart (`rusty::terrain`: 12 bits).
const MOST_MATERIALS: usize = 4096;
/// Bytes of jobs staged in one buffer.
const JOB_BUFFER_BYTES: usize = 32 << 20;
/// The words of a job before its samples (`terrain_derive.wgsl` `Job`).
const JOB_WORDS: usize = 20;
const WORKGROUP: u32 = 8;

/// The pages, for diagnostics.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TerrainPageReadout {
    /// Why tiles draw as triangles expanded on the CPU, when they do.
    pub refusal: Option<String>,
    /// Tiles held as pages (a ground and its water are two), and their bytes
    /// of the texture's.
    pub pages: usize,
    pub page_bytes: u64,
    /// The texture's bytes, and those taken of them, by faces of cubes and
    /// ground marks too.
    pub texture_bytes: u64,
    pub taken_bytes: u64,
    /// Pages derived since the renderer was made, and the bytes staged for
    /// them.
    pub derived: u64,
    pub staged_bytes: u64,
    /// Tiles no page had room for.
    pub overflowed: u64,
    /// How often the texture was made larger and smaller, and the bytes of the
    /// runs that moved to other places in it.
    pub grown: u64,
    pub shrunk: u64,
    pub moved_bytes: u64,
    /// Pages expanded to triangles since, for what reads them.
    pub expanded: u64,
}

/// A texture that a thread makes, since a driver may take milliseconds for a
/// large one; without a thread to spare it is made when it is needed.
struct Coming {
    lines: u32,
    thread: Option<std::thread::JoinHandle<Option<wgpu::Texture>>>,
}

impl Coming {
    fn new(gpu: &Gpu, lines: u32) -> Self {
        let gpu = gpu.clone();
        let thread = std::thread::Builder::new()
            .name("rusty-render-pages".to_owned())
            .spawn(move || {
                let texture = allocated(&gpu, lines)?;
                touch(&gpu, &texture);
                Some(texture)
            })
            .ok();
        Self { lines, thread }
    }

    fn is_made(&self) -> bool {
        (self.thread.as_ref()).is_none_or(|thread| thread.is_finished())
    }

    /// None where the device has no memory for it.
    fn texture(self, gpu: &Gpu) -> Option<wgpu::Texture> {
        match self.thread {
            Some(thread) => thread.join().ok()?,
            None => allocated(gpu, self.lines),
        }
    }
}

struct Kernel {
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
}

pub(crate) struct TerrainPages {
    refusal: Option<String>,
    kernel: Option<Kernel>,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    lines: u32,
    /// The texture was made anew: what binds it is stale.
    renewed: bool,
    room: Arc<Mutex<Room>>,
    /// The texture that takes this one's place.
    coming: Option<Coming>,
    /// Since when it is larger than it need be.
    roomy: Option<crate::Instant>,
    /// When the device last had no memory for a larger one.
    refused: Option<crate::Instant>,
    /// Pages taken since `prepare`, whose texels it writes.
    pending: Vec<Weak<TerrainPage>>,
    held: Vec<Weak<TerrainPage>>,
    /// The patch each tile size draws.
    patches: HashMap<u32, wgpu::Buffer>,
    /// What a mesh without a vertex stream has for one.
    nothing: wgpu::Buffer,
    timer: Option<crate::timing::PassTimer>,
    derived: u64,
    staged_bytes: u64,
    overflowed: u64,
    grown: u64,
    shrunk: u64,
    moved_texels: u64,
    expanded: Arc<std::sync::atomic::AtomicU64>,
}

/// The runs taken, by their first texels: how long each is, and where the one
/// who has it reads that place.
type Runs = BTreeMap<u32, (u32, Arc<AtomicU32>)>;

/// What of the texture is taken, and what is not.
#[derive(Default)]
struct Room {
    free: Ranges,
    runs: Runs,
    taken: u32,
    /// The places runs moved from.
    left: IdSet<u32>,
}

/// Runs side by side that go to another place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Move {
    from: u32,
    to: u32,
    count: u32,
}

impl Room {
    /// The lines from `was` on to `lines` are there too. No run has texel 0,
    /// as marks name runs with 0 for none.
    fn reaches(&mut self, was: u32, lines: u32) {
        let first = (was * TEXELS_ACROSS).max(1);
        self.free.give(first, lines * TEXELS_ACROSS - first);
    }

    /// Move some of the runs that end past `end` to where there is room
    /// before them, as many as one frame takes.
    fn moves(&mut self, end: u32) -> Vec<Move> {
        let before = self.runs.range(..end).next_back();
        let from = before.map_or(end, |(&first, _)| first);
        let past: Vec<(u32, u32)> = (self.runs.range(from..))
            .map(|(&first, &(count, _))| (first, count))
            .filter(|(first, count)| first + count > end)
            .collect();
        let mut moves: Vec<Move> = Vec::new();
        let (mut runs, mut texels) = (0, 0);
        for (from, count) in past {
            if runs == STEP_RUNS || (runs > 0 && texels + count > STEP_TEXELS) {
                break;
            }
            let Some(to) = self.free.take(count) else {
                continue;
            };
            if to > from {
                self.free.give(to, count);
                continue;
            }
            let run = self.runs.remove(&from).expect("listed above");
            run.1.store(to, Ordering::Relaxed);
            self.left.insert(from);
            self.runs.insert(to, run);
            (runs, texels) = (runs + 1, texels + count);
            match moves.last_mut() {
                Some(last) if last.from + last.count == from && last.to + last.count == to => {
                    last.count += count;
                }
                _ => moves.push(Move { from, to, count }),
            }
        }
        for run in &moves {
            self.free.give(run.from, run.count);
        }
        moves
    }

    /// Where its last run ends.
    fn end(&self) -> u32 {
        (self.runs.last_key_value()).map_or(0, |(first, (count, _))| first + count)
    }
}

fn lock(room: &Mutex<Room>) -> MutexGuard<'_, Room> {
    room.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A run of the texture's texels, free again once dropped.
pub(crate) struct Texels {
    place: Arc<AtomicU32>,
    pub count: u32,
    room: Arc<Mutex<Room>>,
}

impl Texels {
    /// Where it is now: `TerrainPages::prepare` may move it.
    pub fn first(&self) -> u32 {
        self.place.load(Ordering::Relaxed)
    }
}

impl Drop for Texels {
    fn drop(&mut self) {
        let mut room = lock(&self.room);
        let first = self.first();
        room.runs.remove(&first);
        room.taken -= self.count;
        room.free.give(first, self.count);
    }
}

/// One tile's ground or water in the texture.
pub(crate) struct TerrainPage {
    texels: Texels,
    /// Its cells, and its `TERRAIN_*` flags.
    pub shape: u32,
    stride: u32,
    asset: Arc<StaticMeshAsset>,
    triangles: OnceLock<Option<Arc<GpuMesh>>>,
    expanded: Arc<std::sync::atomic::AtomicU64>,
}

impl TerrainPage {
    /// Its header's texel.
    pub fn base(&self) -> u32 {
        self.texels.first()
    }

    /// The tile as the triangles the mesh path draws, expanded and uploaded
    /// for what reads it so; none where the device has no room for them.
    pub fn triangles(&self, gpu: &Gpu) -> Option<&Arc<GpuMesh>> {
        self.triangles
            .get_or_init(|| {
                self.expanded
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let asset = StaticMeshAsset {
                    payload: crate::heightfield_mesh::expanded(&self.asset.payload).into_owned(),
                    ..(*self.asset).clone()
                };
                let data =
                    crate::resources::mesh_data(&asset.payload, &crate::resources::NoResources)
                        .ok()?;
                crate::apply::upload_static_mesh(gpu, &asset, data)
                    .ok()
                    .map(Arc::new)
            })
            .as_ref()
    }

    /// Its last texel, past its vertices': where its cells that patches draw
    /// are named (`ground_marks.rs`).
    pub fn end(&self) -> u32 {
        self.base() + self.texels.count - 1
    }

    /// Its cells a side, and one's width in its own units.
    pub fn cells(&self) -> (u32, f32) {
        match &self.asset.payload.source {
            MeshPayloadSource::Heightfield(source) => (source.cells, source.cell_size),
            _ => (0, 0.0),
        }
    }

    pub fn is_one_material(&self) -> bool {
        self.asset.payload.groups.len() == 1
    }

    /// The lowest and highest corner of a cell of its ground; none of a hole.
    pub fn cell_heights(&self, [x, z]: [u32; 2]) -> Option<(f32, f32)> {
        let MeshPayloadSource::Heightfield(source) = &self.asset.payload.source else {
            return None;
        };
        let row = source.cells as usize + 3;
        let at = (z as usize + 1) * row + x as usize + 1;
        let corners = [at, at + 1, at + row, at + row + 1].map(|at| source.heights[at]);
        if corners
            .iter()
            .any(|height| svc_heightfield::is_hole(*height))
        {
            return None;
        }
        Some((
            corners.into_iter().fold(f32::MAX, f32::min),
            corners.into_iter().fold(f32::MIN, f32::max),
        ))
    }

    /// Whether it draws a tile's water, not its ground.
    pub fn is_water(&self) -> bool {
        matches!(&self.asset.payload.source, MeshPayloadSource::Heightfield(page) if page.water)
    }

    /// What the parts drawing it need of the standard shader.
    pub fn features(&self) -> Features {
        Features::TERRAIN_PAGE
            .with(Features::LAYER_WEIGHTS, self.shape & WEIGHTS != 0)
            .with(Features::PRODUCT_DATA, self.shape & DATA != 0)
            .with(Features::WATER_BED, self.is_water())
    }

    /// The job that derives it: the kernel's words, then the samples.
    fn job(&self) -> Vec<u32> {
        let payload = &self.asset.payload;
        let MeshPayloadSource::Heightfield(source) = &payload.source else {
            unreachable!("a page is made of a heightfield payload");
        };
        let mut words = vec![0u32; JOB_WORDS];
        let mut place = |samples: &[u32]| {
            let at = (words.len() - JOB_WORDS) as u32;
            words.extend_from_slice(samples);
            at
        };
        // An offset of 0 is a stream the tile has none of: the heights, which
        // every tile has, come first.
        let heights = place(bytemuck::cast_slice(&source.heights));
        let mut floats =
            |stream: Option<&[f32]>| stream.map_or(0, |values| place(bytemuck::cast_slice(values)));
        let coarser = source.coarser.as_ref();
        let coarser_heights = floats(coarser.map(|coarser| &coarser.heights[..]));
        let water = floats(source.water_heights.as_deref().filter(|_| source.water));
        let coarser_water = floats(
            coarser
                .and_then(|coarser| coarser.water_heights.as_deref())
                .filter(|_| source.water),
        );
        let detail = self.shape & DETAIL != 0;
        let colors = floats(source.colors.as_deref().filter(|_| detail));
        let data = floats(
            payload
                .product_data
                .as_deref()
                .filter(|_| self.shape & DATA != 0),
        );
        let weights = match &payload.layer_weights {
            Some(weights) if self.shape & WEIGHTS != 0 => {
                let packed: Vec<u32> = weights
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|bytes| u32::from_le_bytes(*bytes))
                    .collect();
                place(&packed)
            }
            _ => 0,
        };
        let slots: Vec<u32> = payload
            .groups
            .iter()
            .map(|group| u32::from(group.material_slot))
            .collect();
        let (materials, owners) = match &source.materials {
            Some(materials) if detail && slots.len() > 1 => (place(materials), place(&slots)),
            _ => (0, 0),
        };
        let [ratio, coarser_cells, x, z] = coarser.map_or([0; 4], |coarser| {
            [
                coarser.ratio,
                coarser.cells,
                coarser.offset[0],
                coarser.offset[1],
            ]
        });
        words[..JOB_WORDS].copy_from_slice(&[
            self.base(),
            self.shape,
            source.cell_size.to_bits(),
            source.skirt.to_bits(),
            self.stride,
            u32::from(source.water),
            ratio,
            coarser_cells,
            x,
            z,
            heights,
            coarser_heights,
            water,
            coarser_water,
            colors,
            weights,
            materials,
            data,
            owners,
            slots.len() as u32,
        ]);
        words
    }
}

impl TerrainPages {
    pub fn new(gpu: &Gpu, module: impl FnOnce() -> wgpu::ShaderModule) -> Self {
        let device = &gpu.device;
        let refusal = gpu.compute_refusal([WORKGROUP, WORKGROUP, 1], 0);
        let kernel = refusal.is_none().then(|| {
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("render-wgpu terrain derive"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::StorageTexture {
                            access: wgpu::StorageTextureAccess::WriteOnly,
                            format: wgpu::TextureFormat::Rgba32Uint,
                            view_dimension: wgpu::TextureViewDimension::D2,
                        },
                        count: None,
                    },
                ],
            });
            let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("render-wgpu terrain derive"),
                layout: Some(
                    &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some("render-wgpu terrain derive"),
                        bind_group_layouts: &[Some(&layout)],
                        immediate_size: 0,
                    }),
                ),
                module: &module(),
                entry_point: Some("cs_derive"),
                compilation_options: Default::default(),
                cache: None,
            });
            Kernel { pipeline, layout }
        });
        let texture = texture(gpu, 1);
        Self {
            timer: refusal
                .is_none()
                .then(|| crate::timing::PassTimer::new(gpu, "terrain-pages"))
                .flatten(),
            refusal,
            kernel,
            view: texture.create_view(&Default::default()),
            texture,
            lines: 0,
            renewed: false,
            room: Default::default(),
            roomy: None,
            refused: None,
            coming: None,
            pending: Vec::new(),
            held: Vec::new(),
            patches: HashMap::new(),
            nothing: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("render-wgpu no vertices"),
                size: 4,
                usage: wgpu::BufferUsages::VERTEX,
                mapped_at_creation: false,
            }),
            derived: 0,
            staged_bytes: 0,
            overflowed: 0,
            grown: 0,
            shrunk: 0,
            moved_texels: 0,
            expanded: Default::default(),
        }
    }

    /// The pages' texture (`rusty::terrain` `terrain_pages`).
    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// The mesh that draws `asset` from a page, which the next `prepare`
    /// writes: none for a payload that is not a heightfield tile's, or where
    /// no page can hold it.
    pub fn mesh(&mut self, gpu: &Gpu, asset: &StaticMeshAsset) -> Option<GpuMesh> {
        let payload = &asset.payload;
        let MeshPayloadSource::Heightfield(source) = &payload.source else {
            return None;
        };
        self.kernel.as_ref()?;
        if payload.groups.len() > MOST_MATERIALS {
            self.overflowed += 1;
            return None;
        }
        let flag = |has: bool, flag: u32| if has { flag } else { 0 };
        let flags = if source.water {
            flag(payload.product_data.is_some(), DATA)
        } else {
            flag(source.colors.is_some() || payload.groups.len() > 1, DETAIL)
                | flag(payload.layer_weights.is_some(), WEIGHTS)
        };
        let stride = 1 + u32::from(source.water) + flags.count_ones();
        let side = source.cells + 1;
        let Some(texels) = self.texels(gpu, 1 + side * side * stride + 1) else {
            self.overflowed += 1;
            return None;
        };
        let asset = Arc::new(asset.clone());
        let page = Arc::new(TerrainPage {
            texels,
            shape: source.cells | flags,
            stride,
            asset: asset.clone(),
            triangles: OnceLock::new(),
            expanded: self.expanded.clone(),
        });
        self.pending.push(Arc::downgrade(&page));
        self.held.push(Arc::downgrade(&page));
        let patch = self
            .patches
            .entry(source.cells)
            .or_insert_with(|| patch(gpu, source.cells))
            .clone();
        let (start, end) = source
            .coarser
            .as_ref()
            .map_or((0.0, 0.0), |coarser| (coarser.start, coarser.end));
        Some(GpuMesh {
            vertices: self.no_vertices(),
            indices: BufferRange::own(patch),
            place: None,
            topology: Topology::Triangles,
            groups: payload
                .groups
                .iter()
                .map(|group| (group.material_slot, group.start, group.count))
                .collect(),
            slots: asset
                .material_slots
                .iter()
                .map(|slot| (slot.slot, slot.material.clone()))
                .collect(),
            bounds: Aabb {
                min: payload.bounds.min.into(),
                max: payload.bounds.max.into(),
            },
            cpu: Arc::new(CpuGeometry::page(asset.clone())),
            edges: Default::default(),
            extra: None,
            texture_space: payload.texture_space,
            layer_weights: None,
            billboard: false,
            layer_palette: if flags & WEIGHTS != 0 {
                crate::tables::packed_palette(&payload.layer_palette)
            } else {
                crate::tables::IDENTITY_PALETTE
            },
            vertex_occlusion: false,
            morph: Some(MorphStream {
                targets: None,
                start,
                end,
            }),
            product_data: None,
            water_bed: None,
            skinned: None,
            deformed_from: Default::default(),
            revision: 0,
            terrain: Some(page),
            cubes: None,
            corners: None,
        })
    }

    /// What a mesh without a vertex stream has for one.
    pub fn no_vertices(&self) -> BufferRange {
        BufferRange::own(self.nothing.clone())
    }

    /// `count` texels one after another, in a larger texture where this one is
    /// full; none past the most the device takes.
    pub fn texels(&mut self, gpu: &Gpu, count: u32) -> Option<Texels> {
        let taken = lock(&self.room).free.take(count);
        let first = match taken {
            Some(first) => first,
            None => {
                self.grow(gpu, count)?;
                lock(&self.room).free.take(count)?
            }
        };
        let place = Arc::new(AtomicU32::new(first));
        let mut room = lock(&self.room);
        room.runs.insert(first, (count, place.clone()));
        room.taken += count;
        drop(room);
        let room = self.room.clone();
        Some(Texels { place, count, room })
    }

    /// Make the texture larger, with room for `count` texels at its end.
    fn grow(&mut self, gpu: &Gpu, count: u32) -> Option<()> {
        // The first line lacks a texel (`Room::reaches`).
        let needed = self.lines + (count + 1).div_ceil(TEXELS_ACROSS);
        if needed > self.most(gpu) {
            return None;
        }
        let coming = (self.coming.take()).filter(|coming| coming.lines >= needed);
        let coming = coming.unwrap_or_else(|| Coming {
            lines: self.larger(gpu).max(needed),
            thread: None,
        });
        self.renew(gpu, coming)
    }

    /// The most lines the device takes, none if it takes none as long.
    fn most(&self, gpu: &Gpu) -> u32 {
        let widest = gpu.device.limits().max_texture_dimension_2d;
        if widest < TEXELS_ACROSS {
            return 0;
        }
        MOST_LINES.min(widest)
    }

    /// The lines it has once it grows: a second time in a frame, as when a
    /// place opens, it doubles.
    fn larger(&self, gpu: &Gpu) -> u32 {
        let more = if self.lines < LARGE_LINES || self.renewed {
            self.lines.max(FIRST_LINES)
        } else {
            (self.lines / 4).max(LARGE_LINES)
        };
        (self.lines + more).min(self.most(gpu))
    }

    /// Put `coming` in this one's place, with the same in those lines that
    /// both have.
    fn renew(&mut self, gpu: &Gpu, coming: Coming) -> Option<()> {
        let (was, lines) = (self.lines, coming.lines);
        let texture = coming.texture(gpu)?;
        if was > 0 {
            let mut encoder = encoder(gpu);
            encoder.copy_texture_to_texture(
                self.texture.as_image_copy(),
                texture.as_image_copy(),
                crate::target::extent(TEXELS_ACROSS, was.min(lines)),
            );
            gpu.queue.submit([encoder.finish()]);
        }
        self.view = texture.create_view(&Default::default());
        self.texture = texture;
        self.lines = lines;
        self.renewed = true;
        self.roomy = None;
        let mut room = lock(&self.room);
        if lines > was {
            room.reaches(was, lines);
            self.grown += 1;
        } else {
            room.free.end_at(lines * TEXELS_ACROSS);
            self.shrunk += 1;
        }
        Some(())
    }

    /// Have a larger texture made before this one is full, and a smaller one
    /// where it has been larger than it need be for a while: first some of
    /// the runs past the new end move each frame, until none is there.
    fn resize(&mut self, gpu: &Gpu) {
        let now = crate::Instant::now();
        let held = self.room.clone();
        let mut room = lock(&held);
        if let Some(coming) = self.coming.take_if(|coming| coming.is_made()) {
            // Something may have been taken past its end meanwhile.
            if room.end() <= coming.lines * TEXELS_ACROSS {
                drop(room);
                let refused = self.renew(gpu, coming).is_none();
                self.refused = refused.then_some(now);
            }
            return;
        }
        if self.coming.is_some() {
            return;
        }
        let nearly = self.lines * (TEXELS_ACROSS / 8 * 7);
        if self.lines >= LARGE_LINES && room.taken > nearly {
            let larger = self.larger(gpu);
            let refused = (self.refused).is_some_and(|at| now.duration_since(at) < REFUSED);
            if larger > self.lines && !refused {
                self.coming = Some(Coming::new(gpu, larger));
            }
            return;
        }
        let lines = enough(room.taken);
        if lines + lines / 2 > self.lines {
            self.roomy = None;
            return;
        }
        if now.duration_since(*self.roomy.get_or_insert(now)) < ROOMY {
            return;
        }
        let moves = room.moves(lines * TEXELS_ACROSS);
        if !moves.is_empty() {
            self.carry(gpu, &moves);
            return;
        }
        // One that no gap before it holds stays, and is where it ends.
        let lines = room.end().div_ceil(TEXELS_ACROSS).max(lines);
        self.roomy = Some(now);
        if lines + lines / 4 <= self.lines {
            self.coming = Some(Coming::new(gpu, lines));
        }
    }

    /// Copy runs to other places: all of them out first, as one may go where
    /// another was.
    fn carry(&mut self, gpu: &Gpu, moves: &[Move]) {
        let count: u32 = moves.iter().map(|run| run.count).sum();
        self.moved_texels += u64::from(count);
        let between = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render-wgpu terrain pages between"),
            size: u64::from(count) * TEXEL_BYTES,
            usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = encoder(gpu);
        for out in [true, false] {
            let mut offset = 0;
            for run in moves {
                for (first, [width, height]) in
                    pieces(if out { run.from } else { run.to }, run.count)
                {
                    let there = wgpu::TexelCopyTextureInfo {
                        origin: wgpu::Origin3d {
                            x: first % TEXELS_ACROSS,
                            y: first / TEXELS_ACROSS,
                            z: 0,
                        },
                        ..self.texture.as_image_copy()
                    };
                    let here = wgpu::TexelCopyBufferInfo {
                        buffer: &between,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset,
                            bytes_per_row: (height > 1).then_some(width * TEXEL_BYTES as u32),
                            rows_per_image: None,
                        },
                    };
                    let extent = crate::target::extent(width, height);
                    if out {
                        encoder.copy_texture_to_buffer(there, here, extent);
                    } else {
                        encoder.copy_buffer_to_texture(here, there, extent);
                    }
                    offset += u64::from(width * height) * TEXEL_BYTES;
                }
            }
        }
        gpu.queue.submit([encoder.finish()]);
    }

    /// Write texels of a run, before the next submit.
    pub fn write(&self, gpu: &Gpu, first: u32, texels: &[[u32; 4]]) {
        let mut rest = texels;
        for (first, [width, height]) in pieces(first, texels.len() as u32) {
            let (now, later) = rest.split_at((width * height) as usize);
            gpu.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    origin: wgpu::Origin3d {
                        x: first % TEXELS_ACROSS,
                        y: first / TEXELS_ACROSS,
                        z: 0,
                    },
                    ..self.texture.as_image_copy()
                },
                bytemuck::cast_slice(now),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * TEXEL_BYTES as u32),
                    rows_per_image: None,
                },
                crate::target::extent(width, height),
            );
            rest = later;
        }
    }

    /// Whether the texture was made anew since this was last asked: what
    /// binds it is stale.
    pub fn renewed(&mut self) -> bool {
        std::mem::take(&mut self.renewed)
    }

    /// The places runs moved from since this was last asked: one of them kept
    /// by value is stale.
    pub fn moved(&mut self) -> IdSet<u32> {
        std::mem::take(&mut lock(&self.room).left)
    }

    /// Write the pages taken since the last frame, before anything draws
    /// them.
    pub fn prepare(&mut self, gpu: &Gpu) {
        self.resize(gpu);
        if let Some(timer) = &mut self.timer {
            timer.collect(gpu);
        }
        let pending: Vec<Arc<TerrainPage>> = self
            .pending
            .drain(..)
            .filter_map(|page| page.upgrade())
            .collect();
        if !pending.is_empty() {
            self.held.retain(|page| page.strong_count() > 0);
            self.derive(gpu, &pending);
        }
    }

    fn derive(&mut self, gpu: &Gpu, pages: &[Arc<TerrainPage>]) {
        let Some(kernel) = &self.kernel else {
            return;
        };
        let device = &gpu.device;
        let step = device.limits().min_storage_buffer_offset_alignment as usize / 4;
        let mut groups = Vec::with_capacity(pages.len());
        let mut words: Vec<u32> = Vec::new();
        // Where each job in `words` is, in words, and its cells.
        let mut jobs: Vec<(std::ops::Range<usize>, u32)> = Vec::new();
        let mut stage = |words: &mut Vec<u32>, jobs: &mut Vec<(std::ops::Range<usize>, u32)>| {
            if jobs.is_empty() {
                return;
            }
            let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("render-wgpu terrain jobs"),
                contents: bytemuck::cast_slice(words),
                usage: wgpu::BufferUsages::STORAGE,
            });
            for (range, cells) in jobs.drain(..) {
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("render-wgpu terrain derive"),
                    layout: &kernel.layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: &buffer,
                                offset: range.start as u64 * 4,
                                size: wgpu::BufferSize::new(range.len() as u64 * 4),
                            }),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&self.view),
                        },
                    ],
                });
                groups.push((group, (cells + 1).div_ceil(WORKGROUP)));
            }
            words.clear();
        };
        for page in pages {
            let job = page.job();
            self.staged_bytes += job.len() as u64 * 4;
            let start = words.len().next_multiple_of(step);
            words.resize(start, 0);
            words.extend_from_slice(&job);
            jobs.push((start..words.len(), page.shape & 0xffff));
            if words.len() * 4 >= JOB_BUFFER_BYTES {
                stage(&mut words, &mut jobs);
            }
        }
        stage(&mut words, &mut jobs);
        self.derived += pages.len() as u64;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("render-wgpu terrain derive"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("render-wgpu terrain derive"),
                timestamp_writes: self
                    .timer
                    .as_ref()
                    .and_then(crate::timing::PassTimer::compute_writes),
            });
            pass.set_pipeline(&kernel.pipeline);
            for (group, across) in &groups {
                pass.set_bind_group(0, group, &[]);
                pass.dispatch_workgroups(*across, *across, 1);
            }
        }
        if let Some(timer) = &mut self.timer {
            timer.resolve(&mut encoder);
        }
        gpu.queue.submit([encoder.finish()]);
        if let Some(timer) = &mut self.timer {
            timer.submitted();
        }
    }

    pub fn timing(&self) -> crate::GpuPassTiming {
        self.timer.as_ref().map_or_else(
            || crate::timing::untimed("terrain-pages"),
            crate::timing::PassTimer::readout,
        )
    }

    pub fn readout(&self) -> TerrainPageReadout {
        let pages = self.held.iter().filter_map(Weak::upgrade);
        let (pages, texels) = pages.fold((0, 0), |(pages, texels), page| {
            (pages + 1, texels + u64::from(page.texels.count))
        });
        TerrainPageReadout {
            refusal: self.refusal.clone(),
            pages,
            page_bytes: texels * TEXEL_BYTES,
            texture_bytes: u64::from(self.lines * TEXELS_ACROSS) * TEXEL_BYTES,
            taken_bytes: u64::from(lock(&self.room).taken) * TEXEL_BYTES,
            derived: self.derived,
            staged_bytes: self.staged_bytes,
            overflowed: self.overflowed,
            grown: self.grown,
            shrunk: self.shrunk,
            moved_bytes: self.moved_texels * TEXEL_BYTES,
            expanded: self.expanded.load(std::sync::atomic::Ordering::Relaxed),
        }
    }
}

/// The lines that hold `texels` with a quarter as much to spare.
fn enough(texels: u32) -> u32 {
    let lines = (u64::from(texels) * 5 / 4).div_ceil(u64::from(TEXELS_ACROSS));
    (lines as u32)
        .next_multiple_of(FIRST_LINES)
        .max(FIRST_LINES)
}

/// The parts of a run that are a box of the texture each: the rest of a line,
/// whole lines, and the start of one.
fn pieces(first: u32, count: u32) -> impl Iterator<Item = (u32, [u32; 2])> {
    let head = (first.next_multiple_of(TEXELS_ACROSS) - first).min(count);
    let lines = (count - head) / TEXELS_ACROSS;
    let whole = lines * TEXELS_ACROSS;
    [
        (first, [head, 1]),
        (first + head, [TEXELS_ACROSS, lines]),
        (first + head + whole, [count - head - whole, 1]),
    ]
    .into_iter()
    .filter(|(_, [width, height])| width * height > 0)
}

fn encoder(gpu: &Gpu) -> wgpu::CommandEncoder {
    let label = Some("render-wgpu terrain pages");
    (gpu.device).create_command_encoder(&wgpu::CommandEncoderDescriptor { label })
}

/// Copy one texel into a new texture. wgpu clears all of it before the first
/// copy that leaves some of it out: here, and not in the frame that copies the
/// pages into it.
fn touch(gpu: &Gpu, texture: &wgpu::Texture) {
    let zero = gpu
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("render-wgpu terrain pages clear"),
            contents: &[0; TEXEL_BYTES as usize],
            usage: wgpu::BufferUsages::COPY_SRC,
        });
    let mut encoder = encoder(gpu);
    encoder.copy_buffer_to_texture(
        wgpu::TexelCopyBufferInfo {
            buffer: &zero,
            layout: Default::default(),
        },
        texture.as_image_copy(),
        crate::target::extent(1, 1),
    );
    gpu.queue.submit([encoder.finish()]);
}

fn allocated(gpu: &Gpu, lines: u32) -> Option<wgpu::Texture> {
    crate::gpu::allocating(&gpu.device, || texture(gpu, lines)).ok()
}

fn texture(gpu: &Gpu, lines: u32) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("render-wgpu terrain pages"),
        size: crate::target::extent(
            TEXELS_ACROSS.min(gpu.device.limits().max_texture_dimension_2d),
            lines,
        ),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Uint,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

/// The patch tiles of `cells` cells draw: its ground's quads, then its
/// skirts'. An index is four of its quad, and the corner
/// (`rusty::terrain::terrain_vertex`).
fn patch(gpu: &Gpu, cells: u32) -> wgpu::Buffer {
    let (_, count) = render_model::HeightfieldPayload::counts(cells, false);
    let indices: Vec<u32> = (0..count / 6)
        .flat_map(|quad| [0, 1, 2, 0, 2, 3].map(|corner| quad * 4 + corner))
        .collect();
    crate::gpu::buffer_init(
        &gpu.device,
        &wgpu::util::BufferInitDescriptor {
            label: Some("render-wgpu terrain patch"),
            contents: bytemuck::cast_slice(&indices),
            usage: wgpu::BufferUsages::INDEX,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs of `counts` texels in `lines` lines, before each of which `gap`
    /// says how many are free.
    fn room(counts: &[u32], gap: impl Fn(usize) -> u32, lines: u32) -> Room {
        let mut room = Room::default();
        room.reaches(0, lines);
        let mut skipped = Vec::new();
        for (run, &count) in counts.iter().enumerate() {
            let gap = gap(run);
            if gap > 0 {
                skipped.push((room.free.take(gap).unwrap(), gap));
            }
            let first = room.free.take(count).unwrap();
            room.runs
                .insert(first, (count, Arc::new(AtomicU32::new(first))));
            room.taken += count;
        }
        for (first, gap) in skipped {
            room.free.give(first, gap);
        }
        room
    }

    /// Move what ends past `end`, a step at a time, with a value in each texel
    /// that says whose it is: how many steps, and where the last run ends.
    fn moved(mut room: Room, lines: u32, end: u32) -> (usize, u32) {
        let mut texels = vec![0; (lines * TEXELS_ACROSS) as usize];
        let held: Vec<(u32, Arc<AtomicU32>)> = room.runs.values().cloned().collect();
        for (&first, &(count, _)) in &room.runs {
            texels[first as usize..][..count as usize].fill(first + 1);
        }
        let whose: Vec<u32> = (held.iter())
            .map(|(_, place)| place.load(Ordering::Relaxed) + 1)
            .collect();
        for step in 0.. {
            let moves = room.moves(end);
            if moves.is_empty() {
                return (step, room.end());
            }
            let count: u32 = moves.iter().map(|run| run.count).sum();
            assert!(count <= STEP_TEXELS);
            let range = |first: u32, count: u32| first as usize..(first + count) as usize;
            let out: Vec<Vec<u32>> = (moves.iter())
                .map(|run| texels[range(run.from, run.count)].to_vec())
                .collect();
            for (run, out) in moves.iter().zip(out) {
                texels[range(run.to, run.count)].copy_from_slice(&out);
            }
            let mut taken = 0;
            for ((count, place), whose) in held.iter().zip(&whose) {
                let first = place.load(Ordering::Relaxed);
                assert!(texels[range(first, *count)].iter().all(|of| of == whose));
                assert_eq!(room.runs[&first].0, *count);
                taken += count;
            }
            let mut free = 0;
            for part in (0..24).rev().map(|bit| 1 << bit) {
                while room.free.take(part).is_some() {
                    free += part;
                }
            }
            assert_eq!(
                taken + free,
                lines * TEXELS_ACROSS - 1,
                "all but the first is one or the other"
            );
            // Put back what was counted.
            let mut at = 1;
            for (&first, &(count, _)) in &room.runs {
                room.free.give(at, first - at);
                at = first + count;
            }
            room.free.give(at, lines * TEXELS_ACROSS - at);
        }
        unreachable!()
    }

    #[test]
    fn runs_past_the_end_go_into_the_gaps_before_it() {
        // A place that was entered while the one before it was there.
        let first = |run| if run == 0 { 100 * TEXELS_ACROSS } else { 0 };
        let mut entered = room(&[3000; 100], first, 200);
        let end = 92 * TEXELS_ACROSS;
        assert_eq!(entered.moves(end).len(), 1, "side by side they go as one");
        let (steps, last) = moved(entered, 200, end);
        assert_eq!((steps, last), (1, 300_001));
        // Many sizes, with twice as much gone between them as is left.
        let sizes: Vec<u32> = (0..500).map(|run| 200 + run * 7919 % 9000).collect();
        let sparse = room(&sizes, |run| 2 * sizes[(run * 7 + 3) % 500], 2000);
        let end = enough(sparse.taken) * TEXELS_ACROSS;
        let (steps, last) = moved(sparse, 2000, end);
        assert!(last <= end && steps >= 3, "{steps} steps: {last} of {end}");
        // One that no gap holds stays where it is.
        let large = room(&[1000, 1000, 5000], |_| 4000, 6);
        assert_eq!(moved(large, 6, 12_000), (0, 19_001));
    }

    #[test]
    fn a_run_is_three_boxes_at_most() {
        let of = |first, count| pieces(first, count).collect::<Vec<_>>();
        let line = TEXELS_ACROSS;
        assert_eq!(of(0, 10 * line), [(0, [line, 10])]);
        assert_eq!(of(100, 50), [(100, [50, 1])]);
        assert_eq!(
            of(100, 2 * line),
            [
                (100, [line - 100, 1]),
                (line, [line, 1]),
                (2 * line, [100, 1])
            ]
        );
    }
}
