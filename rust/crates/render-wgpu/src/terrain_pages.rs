//! Heightfield tiles drawn from pages of their samples (#12193). A tile
//! uploads the heights, tints, weights and materials the product sampled,
//! and a compute pass (`terrain_derive.wgsl`) makes its page of them: each
//! vertex's normal and where it morphs to, each cell's diagonal and whose
//! its triangles are. Every tile of a size draws one index buffer, whose
//! vertices `rusty::terrain` reads from the page a part's row names, so the
//! tiles of a material are one instanced draw.
//!
//! The pages are runs of texels in one texture, which doubles as it fills.
//! A page is written once: a tile sampled again is another page, and its
//! texels are free when nothing draws the one before.
//!
//! What reads triangles (the indirect light's bake, a wireframe, a ghost
//! plate) has the tile expanded on the CPU when it first asks
//! (`TerrainPage::triangles`, `CpuGeometry::page`). So is the whole tile
//! where no page can hold it: a device without the kernel, a texture as
//! large as the device takes, or `RendererOptions::heightfield_triangles`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

use render_model::{MeshPayloadSource, StaticMeshAsset};
use wgpu::util::DeviceExt;

use crate::arena::BufferRange;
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
    pub texture_bytes: u64,
    /// Pages derived since the renderer was made, and the bytes staged for
    /// them.
    pub derived: u64,
    pub staged_bytes: u64,
    /// Tiles no page had room for.
    pub overflowed: u64,
    /// Pages expanded to triangles since, for what reads them.
    pub expanded: u64,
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
    grown: bool,
    free: Arc<Mutex<Ranges>>,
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
    expanded: Arc<std::sync::atomic::AtomicU64>,
}

/// A run of the texture's texels, free again once dropped.
pub(crate) struct Texels {
    pub first: u32,
    pub count: u32,
    free: Arc<Mutex<Ranges>>,
}

impl Drop for Texels {
    fn drop(&mut self) {
        self.free
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .give(self.first, self.count);
    }
}

/// One tile's ground or water in the texture.
pub(crate) struct TerrainPage {
    /// Its header's texel.
    pub base: u32,
    texels: Texels,
    /// Its cells, and its `TERRAIN_*` flags.
    pub shape: u32,
    stride: u32,
    asset: Arc<StaticMeshAsset>,
    triangles: OnceLock<Option<Arc<GpuMesh>>>,
    expanded: Arc<std::sync::atomic::AtomicU64>,
}

impl TerrainPage {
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
        self.base + self.texels.count - 1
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
            self.base,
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
            grown: false,
            free: Default::default(),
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
            base: texels.first,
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

    /// [`Self::take`], given back once dropped.
    pub fn texels(&mut self, gpu: &Gpu, count: u32) -> Option<Texels> {
        let first = self.take(gpu, count)?;
        let free = self.free.clone();
        Some(Texels { first, count, free })
    }

    /// `texels` one after another, in a larger texture where this one is
    /// full; none past the most the device takes.
    pub fn take(&mut self, gpu: &Gpu, texels: u32) -> Option<u32> {
        let take = |free: &Mutex<Ranges>| {
            free.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take(texels)
        };
        if let Some(base) = take(&self.free) {
            return Some(base);
        }
        let most = MOST_LINES.min(gpu.device.limits().max_texture_dimension_2d);
        let needed = self.lines + texels.div_ceil(TEXELS_ACROSS);
        if needed > most || TEXELS_ACROSS > gpu.device.limits().max_texture_dimension_2d {
            return None;
        }
        let lines = needed.max(self.lines * 2).max(FIRST_LINES).min(most);
        let larger = crate::gpu::allocating(&gpu.device, || texture(gpu, lines)).ok()?;
        if self.lines > 0 {
            let mut encoder = gpu
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("render-wgpu terrain pages grow"),
                });
            encoder.copy_texture_to_texture(
                self.texture.as_image_copy(),
                larger.as_image_copy(),
                crate::target::extent(TEXELS_ACROSS, self.lines),
            );
            gpu.queue.submit([encoder.finish()]);
        }
        self.texture = larger;
        self.view = self.texture.create_view(&Default::default());
        self.grown = true;
        self.free
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .give(
                self.lines * TEXELS_ACROSS,
                (lines - self.lines) * TEXELS_ACROSS,
            );
        self.lines = lines;
        take(&self.free)
    }

    /// Give back a run of texels taken.
    pub fn give(&self, first: u32, texels: u32) {
        self.free
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .give(first, texels);
    }

    /// Write texels of a run, before the next submit.
    pub fn write(&self, gpu: &Gpu, first: u32, texels: &[[u32; 4]]) {
        let mut at = first;
        let mut rest = texels;
        while !rest.is_empty() {
            let (x, y) = (at % TEXELS_ACROSS, at / TEXELS_ACROSS);
            let left = rest.len() as u32;
            // The rest of a line, or as many whole ones as there are.
            let [width, height] = if x == 0 && left >= TEXELS_ACROSS {
                [TEXELS_ACROSS, left / TEXELS_ACROSS]
            } else {
                [left.min(TEXELS_ACROSS - x), 1]
            };
            let (now, later) = rest.split_at((width * height) as usize);
            gpu.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    origin: wgpu::Origin3d { x, y, z: 0 },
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
            at += width * height;
            rest = later;
        }
    }

    /// Whether the texture was made anew since this was last asked: what
    /// binds it is stale.
    pub fn grown(&mut self) -> bool {
        std::mem::take(&mut self.grown)
    }

    /// Write the pages taken since the last frame, before anything draws
    /// them.
    pub fn prepare(&mut self, gpu: &Gpu) {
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
            derived: self.derived,
            staged_bytes: self.staged_bytes,
            overflowed: self.overflowed,
            expanded: self.expanded.load(std::sync::atomic::Ordering::Relaxed),
        }
    }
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
