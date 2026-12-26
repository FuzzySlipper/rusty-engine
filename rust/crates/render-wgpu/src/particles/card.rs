//! The particles on the graphics card (`particles.wgsl`): the pool, the
//! queued steps, and what each view draws of it, listed and laid out as the
//! instance rows the billboard and cube pipelines read (`effects.rs`).
//!
//! A list is compacted and sorted by the kernels Gaussian splats are sorted
//! by (`splats.wgsl`), here over buffers of its own.

use glam::{Mat4, Vec3};
use render_model::FogStirrerDescriptor;

use super::{Particles, BLOCK};
use crate::gpu::Gpu;
use crate::shaders::{Entry, Shaders};
use crate::splats::{DIGITS, SORT_SHARED_BYTES, TILE};
use crate::tables::Aabb;
use crate::timing::PassTimer;

/// Bytes of `Particle`, `Step` and `List` in `particles.wgsl`.
pub(super) const PARTICLE_BYTES: u64 = 80;
const STEP_BYTES: u64 = 48;
const LIST_BYTES: u64 = 64 + 5 * 16;
const AIR_BYTES: u64 = 2 * 16 + 96 * 16;
/// The most views of the scene particles meet it by, and a view's bytes.
const SURFACES: usize = 6;
const SURFACE_BYTES: u64 = 2 * 64 + 2 * 16;
/// The most flat waters they meet, and a sheet's bytes.
const SHEETS: usize = 16;
const SHEET_BYTES: u64 = 2 * 16;
/// Bytes of one row drawn, and of one bucket's draw.
pub(crate) const ROW_BYTES: u64 = 96;
pub(crate) const DRAW_BYTES: u64 = 20;
/// A uniform's slot, and the slots of a list's sort: the compaction's, then
/// its passes'.
pub(crate) const SLOT: u64 = 256;
const SORT_SLOTS: u64 = 5;
/// The digits of a key: two of how near, then two of its bucket.
const NEARNESS: [u32; 2] = [0, 8];
const BUCKET: [u32; 2] = [16, 24];

const STEP_TIMER: &str = "particle-steps";
const LIST_TIMER: &str = "particle-lists";

/// What a view draws by one call: its first row, and the vertices (a cube's
/// indices) of an instance.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Bucket {
    pub first: u32,
    pub vertices: u32,
    pub part: BucketPart,
}

/// Which of a look's particles a bucket has (`particles.wgsl` `FINE`,
/// `BROAD`).
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum BucketPart {
    Whole = 0,
    /// Those that are not broad on the screen, which the next bucket has.
    Fine = 1,
    Broad = 2,
}

/// A view as its list sees it.
pub(crate) struct ListView {
    pub view_proj: Mat4,
    pub eye: Vec3,
    pub forward: Vec3,
    /// A screen-sized unit's half extents in clip units, and the
    /// projection's scales.
    pub unit: [f32; 4],
    /// The view's size in pixels.
    pub pixels: [f32; 2],
    /// The least size drawn on the screen, in units.
    pub least: f32,
    /// Only what may lie under a sea whose waves reach this high.
    pub under: Option<f32>,
    /// Far first within a bucket, not as they are placed.
    pub sorted: bool,
}

/// The air of the steps a frame takes.
#[derive(Default)]
pub(crate) struct Air {
    /// The wind as [`crate::frame::wind_uniform`] has it.
    pub wind: [f32; 4],
    /// Presentation time at the end of the last step.
    pub seconds: f32,
    pub stirrers: Vec<FogStirrerDescriptor>,
    /// The shadow maps particles meet the scene by where the view does not
    /// see, and the pages they are in.
    pub shadows: Vec<Surface>,
    pub pages: Option<wgpu::TextureView>,
}

/// A depth map of the scene, and the view it was drawn by.
#[derive(Clone, Copy)]
pub(crate) struct Surface {
    pub view_proj: Mat4,
    /// Its first texel, and the page of the shadow maps it is in; none for
    /// the view's own.
    pub first: [u32; 2],
    pub page: Option<u32>,
    pub size: [f32; 2],
}

impl Surface {
    /// The same map in a world whose places have all moved by `offset`.
    pub fn shift(&mut self, offset: Vec3) {
        self.view_proj *= Mat4::from_translation(-offset);
    }

    fn uniform(&self) -> impl Iterator<Item = f32> {
        let ([x, y], [width, height]) = (self.first, self.size);
        let own = f32::from(self.page.is_none());
        (self.view_proj.to_cols_array().into_iter())
            .chain(self.view_proj.inverse().to_cols_array())
            .chain([x as f32, y as f32, own, self.page.unwrap_or(0) as f32])
            .chain([width, height, 0.0, 0.0])
    }
}

/// The water in a view, which its depth does not hold or tell from ground.
#[derive(Clone, Default)]
pub(crate) struct Waters {
    /// The boxes of the flat ones that blend over what is under them.
    pub sheets: Vec<Aabb>,
    /// The heights the sea's surface is between.
    pub sea: Option<[f32; 2]>,
}

/// The view's own depth as the last frame drew it, at half its size.
struct Seen {
    texture: wgpu::TextureView,
    size: [u32; 2],
    region: wgpu::Buffer,
    /// The view it holds, once one was drawn.
    surface: Option<Surface>,
    waters: Waters,
}

impl Seen {
    fn new(device: &wgpu::Device, size: [u32; 2]) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render-wgpu particle surroundings"),
            size: crate::target::extent(size[0], size[1]),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
            view_formats: &[],
        });
        Self {
            texture: texture.create_view(&Default::default()),
            size,
            region: buffer(
                device,
                "render-wgpu particle surroundings",
                16,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
            surface: None,
            waters: Waters::default(),
        }
    }
}

/// The view whose depth particles meet the scene by.
pub(crate) struct SeenView<'a> {
    pub view_proj: Mat4,
    pub depth: &'a wgpu::TextureView,
    pub samples: u32,
    /// Its first texel and size in the target.
    pub first: [u32; 2],
    pub size: [u32; 2],
    pub waters: Waters,
}

impl Air {
    fn uniform(&self) -> Vec<f32> {
        let mut words = self.wind.to_vec();
        let stirrers =
            &self.stirrers[..self.stirrers.len().min(FogStirrerDescriptor::MAX_STIRRERS)];
        words.extend([self.seconds, stirrers.len() as f32, 0.0, 0.0]);
        for stirrer in stirrers {
            let ([x, y, z], [vx, vy, vz]) = (stirrer.position, stirrer.velocity);
            words.extend([x, y, z, stirrer.radius, vx, vy, vz, stirrer.push]);
            words.extend([stirrer.outward, 0.0, 0.0, 0.0]);
        }
        words
    }
}

pub(crate) struct Card {
    pipelines: Pipelines,
    pool: wgpu::Buffer,
    rows: wgpu::Buffer,
    /// The words of the queued steps, and their uniforms.
    tables: wgpu::Buffer,
    steps: wgpu::Buffer,
    air: wgpu::Buffer,
    surfaces: wgpu::Buffer,
    seen: Seen,
    /// Bound where there are no shadow maps.
    no_pages: wgpu::TextureView,
    /// A view's, and its sea's submerged layer's.
    lists: [List; 2],
    step_timer: Option<PassTimer>,
    list_timer: Option<PassTimer>,
}

struct List {
    tables: wgpu::Buffer,
    params: wgpu::Buffer,
    sort_params: wgpu::Buffer,
    keys: [wgpu::Buffer; 2],
    places: [wgpu::Buffer; 2],
    counts: wgpu::Buffer,
    sums: wgpu::Buffer,
    sizes: wgpu::Buffer,
    dispatches: wgpu::Buffer,
    /// The compaction's own draw, which nothing reads.
    unread: wgpu::Buffer,
    tally: wgpu::Buffer,
    row_dispatch: wgpu::Buffer,
    draws: wgpu::Buffer,
    instances: wgpu::Buffer,
    groups: Option<Groups>,
    /// What the next encoding lists: blocks, and its sort passes.
    blocks: u32,
    passes: u32,
}

struct Groups {
    list: wgpu::BindGroup,
    compact: wgpu::BindGroup,
    sort: [wgpu::BindGroup; 2],
    draws: wgpu::BindGroup,
    rows: [wgpu::BindGroup; 2],
}

pub(crate) struct Pipelines {
    step_layout: wgpu::BindGroupLayout,
    list_layout: wgpu::BindGroupLayout,
    draws_layout: wgpu::BindGroupLayout,
    rows_layout: wgpu::BindGroupLayout,
    compact_layout: wgpu::BindGroupLayout,
    sort_layout: wgpu::BindGroupLayout,
    step: wgpu::ComputePipeline,
    /// Of a single-sampled and a multisampled depth.
    seen: [(wgpu::BindGroupLayout, wgpu::ComputePipeline); 2],
    list: wgpu::ComputePipeline,
    draws: wgpu::ComputePipeline,
    rows: wgpu::ComputePipeline,
    compact: [wgpu::ComputePipeline; 3],
    sort_count: wgpu::ComputePipeline,
    scan_local: wgpu::ComputePipeline,
    scan_sums: wgpu::ComputePipeline,
    scan_add: wgpu::ComputePipeline,
    sort_scatter: wgpu::ComputePipeline,
    debris: crate::debris::Kernel,
}

pub(crate) const STORAGE: wgpu::BufferUsages =
    wgpu::BufferUsages::STORAGE.union(wgpu::BufferUsages::COPY_DST);

pub(crate) fn buffer(
    device: &wgpu::Device,
    label: &str,
    bytes: u64,
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: bytes,
        usage,
        mapped_at_creation: false,
    })
}

/// What `buffer` holds now, waiting for it; none on a device that refuses
/// reading back.
pub(crate) fn read_words(gpu: &Gpu, held: &wgpu::Buffer) -> Option<Vec<u32>> {
    if gpu.readback_refusal().is_some() {
        return None;
    }
    let device = &gpu.device;
    let copy = buffer(
        device,
        "render-wgpu particles read",
        held.size(),
        wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
    );
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(held, 0, &copy, 0, copy.size());
    gpu.queue.submit([encoder.finish()]);
    copy.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    if !gpu.wait() {
        return None;
    }
    let view = copy.slice(..).get_mapped_range().ok()?;
    Some(bytemuck::pod_collect_to_vec(&view))
}

/// Makes `held` hold `bytes`, by doubling, if it does not. Whether it made
/// it anew; an error when the device cannot hold it.
fn hold(gpu: &Gpu, held: &mut wgpu::Buffer, label: &str, bytes: u64) -> Result<bool, String> {
    if bytes <= held.size() {
        return Ok(false);
    }
    let usage = held.usage();
    let most = gpu.max_buffer_size().min(gpu.storage_binding_bytes()) & !3;
    let doubled = bytes.next_power_of_two().min(most).max(bytes);
    *held = crate::gpu::allocating(&gpu.device, || buffer(&gpu.device, label, doubled, usage))
        .map_err(|error| error.to_string())?;
    Ok(true)
}

pub(crate) fn entry(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: buffer.as_entire_binding(),
    }
}

pub(crate) fn slot_entry(
    binding: u32,
    buffer: &wgpu::Buffer,
    bytes: u64,
) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer,
            offset: 0,
            size: wgpu::BufferSize::new(bytes),
        }),
    }
}

impl Card {
    /// Why this device cannot simulate particles, if it cannot.
    pub fn refusal(gpu: &Gpu) -> Option<String> {
        gpu.compute_refusal([256, 1, 1], SORT_SHARED_BYTES)
    }

    pub fn new(gpu: &Gpu, pipelines: Pipelines) -> Self {
        let device = &gpu.device;
        let uniform = wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST;
        Self {
            pipelines,
            // Read by copies: as it grows, and into a snapshot.
            pool: buffer(
                device,
                "render-wgpu particles",
                u64::from(8 * BLOCK) * PARTICLE_BYTES,
                STORAGE | wgpu::BufferUsages::COPY_SRC,
            ),
            rows: buffer(
                device,
                "render-wgpu particle descriptions",
                1 << 14,
                STORAGE,
            ),
            tables: buffer(device, "render-wgpu particle steps", 1 << 14, STORAGE),
            steps: buffer(
                device,
                "render-wgpu particle step",
                SLOT * 2 * u64::from(super::MAX_STEPS + 1),
                uniform,
            ),
            air: buffer(device, "render-wgpu particle air", AIR_BYTES, uniform),
            surfaces: buffer(
                device,
                "render-wgpu particle surroundings",
                2 * 16 + SURFACES as u64 * SURFACE_BYTES + SHEETS as u64 * SHEET_BYTES,
                uniform,
            ),
            seen: Seen::new(device, [1, 1]),
            no_pages: device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("render-wgpu no shadow pages"),
                    size: crate::target::extent(1, 1),
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: crate::target::DEPTH_FORMAT,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2Array),
                    ..Default::default()
                }),
            lists: [List::new(device), List::new(device)],
            step_timer: PassTimer::new(gpu, STEP_TIMER),
            list_timer: PassTimer::new(gpu, LIST_TIMER),
        }
    }

    /// Take the times of the last frame timed.
    pub fn begin_frame(&mut self, gpu: &Gpu) {
        for timer in [&mut self.step_timer, &mut self.list_timer]
            .into_iter()
            .flatten()
        {
            timer.collect(gpu);
        }
    }

    /// After the view that lists were encoded for was submitted.
    pub fn submitted(&mut self) {
        if let Some(timer) = &mut self.list_timer {
            timer.submitted();
        }
    }

    pub fn timings(&self) -> [crate::timing::GpuPassTiming; 2] {
        [
            (&self.step_timer, STEP_TIMER),
            (&self.list_timer, LIST_TIMER),
        ]
        .map(|(timer, pass)| match timer {
            Some(timer) => timer.readout(),
            None => crate::timing::untimed(pass),
        })
    }

    /// The pool's words as the card holds them now.
    pub fn read_pool(&self, gpu: &Gpu) -> Option<Vec<u32>> {
        read_words(gpu, &self.pool)
    }

    /// Tell the kernels what the scene drew, where the view and `air`'s shadow
    /// maps have it: before a step that reads [`Self::surroundings`].
    pub fn write_surfaces(&self, gpu: &Gpu, air: &Air) {
        let views: Vec<Surface> = (self.seen.surface.into_iter())
            .chain(air.shadows.iter().copied())
            .take(SURFACES)
            .collect();
        let Waters { sheets, sea } = &self.seen.waters;
        let sheets = &sheets[..sheets.len().min(SHEETS)];
        let [low, high] = sea.unwrap_or_default();
        let counts = [views.len(), sheets.len()].map(|count| f32::from_bits(count as u32));
        let mut words = vec![counts[0], counts[1], 0.0, 0.0, low, high, 0.0, 0.0];
        words.extend(views.iter().flat_map(Surface::uniform));
        words.resize((32 + SURFACES * SURFACE_BYTES as usize) / 4, 0.0);
        words.extend(
            sheets
                .iter()
                .flat_map(|Aabb { min, max }| [min.x, min.z, max.x, max.z, max.y, 0.0, 0.0, 0.0]),
        );
        gpu.queue
            .write_buffer(&self.surfaces, 0, bytemuck::cast_slice(&words));
    }

    /// The bindings of `rusty::surroundings`.
    pub fn surroundings<'a>(&'a self, air: &'a Air) -> [wgpu::BindGroupEntry<'a>; 3] {
        let texture = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        [
            entry(18, &self.surfaces),
            texture(19, &self.seen.texture),
            texture(20, air.pages.as_ref().unwrap_or(&self.no_pages)),
        ]
    }

    /// What debris is moved with.
    pub fn debris(&self) -> &crate::debris::Kernel {
        &self.pipelines.debris
    }

    /// The rows and the draws of a view's list, or of its submerged layer's.
    pub fn drawn(&self, submerged: bool) -> (&wgpu::Buffer, &wgpu::Buffer) {
        let list = &self.lists[usize::from(submerged)];
        (&list.instances, &list.draws)
    }

    /// Encode keeping the view's opaque depth for the next frame's steps.
    pub fn encode_seen(&mut self, gpu: &Gpu, encoder: &mut wgpu::CommandEncoder, view: SeenView) {
        let size = view.size.map(|side| side.div_ceil(2).max(1));
        if self.seen.size != size {
            self.seen = Seen::new(&gpu.device, size);
        }
        let [x, y] = view.first;
        let [width, height] = view.size;
        gpu.queue.write_buffer(
            &self.seen.region,
            0,
            bytemuck::cast_slice(&[x, y, width, height]),
        );
        let ways = &self.pipelines.seen[usize::from(view.samples > 1)];
        let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu particle surroundings"),
            layout: &ways.0,
            entries: &[
                entry(21, &self.seen.region),
                wgpu::BindGroupEntry {
                    binding: 22 + u32::from(view.samples > 1),
                    resource: wgpu::BindingResource::TextureView(view.depth),
                },
                wgpu::BindGroupEntry {
                    binding: 24,
                    resource: wgpu::BindingResource::TextureView(&self.seen.texture),
                },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("render-wgpu particle surroundings"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&ways.1);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(size[0].div_ceil(8), size[1].div_ceil(8), 1);
        self.seen.waters = view.waters;
        self.seen.surface = Some(Surface {
            view_proj: view.view_proj,
            first: [0, 0],
            page: None,
            size: view.size.map(|side| side as f32 * 0.5),
        });
    }

    /// What was kept of the last view, in a world whose places have all
    /// moved by `offset`.
    pub fn shift_seen(&mut self, offset: Vec3) {
        if let Some(surface) = &mut self.seen.surface {
            surface.shift(offset);
        }
        let Waters { sheets, sea } = &mut self.seen.waters;
        for sheet in sheets {
            (sheet.min, sheet.max) = (sheet.min + offset, sheet.max + offset);
        }
        for height in sea.iter_mut().flatten() {
            *height += offset.y;
        }
    }

    /// Encode a view's list prepared by [`Particles::prepare_list`]: before
    /// anything that draws it. `timed` for one view of a frame.
    pub fn encode_list(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        submerged: bool,
        timed: bool,
    ) {
        let list = &self.lists[usize::from(submerged)];
        let Some(groups) = list.groups.as_ref().filter(|_| list.blocks > 0) else {
            return;
        };
        encoder.clear_buffer(&list.tally, 0, None);
        let pipelines = &self.pipelines;
        let timer = self.list_timer.as_ref().filter(|_| timed);
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("render-wgpu particle lists"),
            timestamp_writes: timer.and_then(PassTimer::compute_writes),
        });
        pass.set_pipeline(&pipelines.list);
        pass.set_bind_group(0, &groups.list, &[]);
        pass.dispatch_workgroups(list.blocks, 1, 1);
        let tiles = (list.blocks * BLOCK).div_ceil(TILE);
        pass.set_bind_group(0, &groups.compact, &[0]);
        for (pipeline, count) in pipelines.compact.iter().zip([tiles, 1, tiles]) {
            pass.set_pipeline(pipeline);
            pass.dispatch_workgroups(count, 1, 1);
        }
        pass.set_pipeline(&pipelines.draws);
        pass.set_bind_group(0, &groups.draws, &[]);
        pass.dispatch_workgroups(1, 1, 1);
        for index in 0..list.passes {
            let slot = (u64::from(index) + 1) * SLOT;
            pass.set_bind_group(0, &groups.sort[(index % 2) as usize], &[slot as u32]);
            pass.set_pipeline(&pipelines.sort_count);
            pass.dispatch_workgroups_indirect(&list.dispatches, 0);
            pass.set_pipeline(&pipelines.scan_local);
            pass.dispatch_workgroups_indirect(&list.dispatches, 16);
            pass.set_pipeline(&pipelines.scan_sums);
            pass.dispatch_workgroups(1, 1, 1);
            pass.set_pipeline(&pipelines.scan_add);
            pass.dispatch_workgroups_indirect(&list.dispatches, 16);
            pass.set_pipeline(&pipelines.sort_scatter);
            pass.dispatch_workgroups_indirect(&list.dispatches, 0);
        }
        pass.set_pipeline(&pipelines.rows);
        pass.set_bind_group(0, &groups.rows[(list.passes % 2) as usize], &[]);
        pass.dispatch_workgroups_indirect(&list.row_dispatch, 0);
        drop(pass);
        if timed {
            if let Some(timer) = &mut self.list_timer {
                timer.resolve(encoder);
            }
        }
    }
}

impl Particles {
    /// Take the queued steps on the card, in a submission of their own.
    pub fn flush(&mut self, gpu: &Gpu) {
        self.queue_born();
        let steps = std::mem::take(&mut self.steps);
        let mut words = std::mem::take(&mut self.words);
        let unsent = self.rows.take_unsent();
        let Some(card) = &mut self.card else {
            return;
        };
        let device = &gpu.device;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("render-wgpu particle steps"),
        });
        let vectors = self.rows.vectors();
        let rows_bytes = std::mem::size_of_val(vectors) as u64;
        let old_pool = card.pool.clone();
        let made = hold(
            gpu,
            &mut card.rows,
            "render-wgpu particle descriptions",
            rows_bytes,
        )
        .and_then(|rows| {
            let bytes = u64::from(self.blocks.end() * BLOCK) * PARTICLE_BYTES;
            let pool = hold(gpu, &mut card.pool, "render-wgpu particles", bytes)?;
            let bytes = words.len() as u64 * 4;
            hold(gpu, &mut card.tables, "render-wgpu particle steps", bytes)?;
            Ok((rows, pool))
        });
        let (rows, pool) = match made {
            Ok(made) => made,
            Err(error) => {
                static SAID: std::sync::Once = std::sync::Once::new();
                SAID.call_once(|| {
                    crate::gpu::report(&format!(
                        "render-wgpu: the particles could not be given room, and stand still: {error}"
                    ));
                });
                return;
            }
        };
        if rows || pool {
            for list in &mut card.lists {
                list.groups = None;
            }
        }
        if pool {
            // Before what is written to the new one below.
            let mut copy = device.create_command_encoder(&Default::default());
            copy.copy_buffer_to_buffer(&old_pool, 0, &card.pool, 0, old_pool.size());
            gpu.queue.submit([copy.finish()]);
        }
        for (block, words) in self.adopted.drain(..) {
            let at = u64::from(block * BLOCK) * PARTICLE_BYTES;
            (gpu.queue).write_buffer(&card.pool, at, bytemuck::cast_slice(&words));
        }
        let unsent = if rows {
            Some(0..vectors.len() as u32)
        } else {
            unsent
        };
        if let Some(unsent) = unsent {
            let vectors = &vectors[unsent.start as usize..unsent.end as usize];
            gpu.queue.write_buffer(
                &card.rows,
                u64::from(unsent.start) * 16,
                bytemuck::cast_slice(vectors),
            );
        }
        if !steps.is_empty() {
            gpu.queue
                .write_buffer(&card.tables, 0, bytemuck::cast_slice(&words));
            let mut uniforms = vec![0u8; steps.len() * SLOT as usize];
            let mut left: f32 = steps.iter().map(|step| step.seconds).sum();
            for (step, slot) in steps
                .iter()
                .zip(uniforms.as_chunks_mut::<{ SLOT as usize }>().0)
            {
                let follows = f32::from(step.follows_frame);
                left -= step.seconds;
                let time = [step.seconds, follows, left.max(0.0)];
                slot[..12].copy_from_slice(bytemuck::cast_slice(&time));
                slot[16..20].copy_from_slice(&step.first.to_ne_bytes());
                slot[32..44].copy_from_slice(bytemuck::bytes_of(&step.shift.to_array()));
            }
            gpu.queue.write_buffer(&card.steps, 0, &uniforms);
            let air = self.air.uniform();
            gpu.queue
                .write_buffer(&card.air, 0, bytemuck::cast_slice(&air));
            card.write_surfaces(gpu, &self.air);
            let mut entries = vec![
                slot_entry(0, &card.steps, STEP_BYTES),
                entry(1, &card.pool),
                entry(2, &card.tables),
                entry(3, &card.rows),
                entry(17, &card.air),
            ];
            entries.extend(card.surroundings(&self.air));
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu particle step"),
                layout: &card.pipelines.step_layout,
                entries: &entries,
            });
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("render-wgpu particle steps"),
                timestamp_writes: card.step_timer.as_ref().and_then(PassTimer::compute_writes),
            });
            pass.set_pipeline(&card.pipelines.step);
            for (index, step) in steps.iter().enumerate() {
                pass.set_bind_group(0, &group, &[(index as u64 * SLOT) as u32]);
                pass.dispatch_workgroups(step.blocks, 1, 1);
            }
            drop(pass);
            if let Some(timer) = &mut card.step_timer {
                timer.resolve(&mut encoder);
            }
        }
        if !steps.is_empty() {
            gpu.queue.submit([encoder.finish()]);
            if let Some(timer) = &mut card.step_timer {
                timer.submitted();
            }
        }
        // Kept for their room.
        words.clear();
        self.words = words;
    }

    /// Ready what the view's encoding lists: its `buckets`, and which each
    /// description's particles go into, by the description's number.
    /// `rows` holds as many rows as they may have. False when it cannot
    /// draw them.
    pub fn prepare_list(
        &mut self,
        gpu: &Gpu,
        view: &ListView,
        bucket_of: &[(u32, u32)],
        buckets: &[Bucket],
        rows: u32,
    ) -> bool {
        const NOT_DRAWN: u32 = u32::MAX;
        let mut words: Vec<u32> = self.listed().flat_map(|(a, b)| [a, b]).collect();
        let blocks = words.len() as u32 / 2;
        let slots = words.len() as u32;
        words.resize((slots + self.rows.slots()) as usize, NOT_DRAWN);
        for (slot, bucket) in bucket_of {
            words[(slots + slot) as usize] = *bucket;
        }
        let first_bucket = words.len() as u32;
        words.extend(
            buckets
                .iter()
                .flat_map(|of| [of.first, of.vertices, of.part as u32]),
        );
        let moved = self.moved;
        let Some(card) = &mut self.card else {
            return false;
        };
        let list = &mut card.lists[usize::from(view.under.is_some())];
        list.blocks = 0;
        if blocks == 0 || buckets.is_empty() {
            return false;
        }
        if let Err(error) = list.hold(gpu, words.len(), blocks, buckets.len(), rows) {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                crate::gpu::report(&format!(
                    "render-wgpu: a view's particles could not be listed and are not drawn: {error}"
                ));
            });
            return false;
        }
        gpu.queue
            .write_buffer(&list.tables, 0, bytemuck::cast_slice(&words));
        let flag = |on: bool| f32::from(on);
        let mut params: Vec<f32> = view.view_proj.to_cols_array().to_vec();
        params.extend(view.eye.extend(view.under.unwrap_or(0.0)).to_array());
        params.extend(view.forward.extend(flag(view.under.is_some())).to_array());
        params.extend(view.unit);
        params.extend([view.least, flag(!moved), view.pixels[0], view.pixels[1]]);
        params.extend([blocks, slots, first_bucket, buckets.len() as u32].map(f32::from_bits));
        gpu.queue
            .write_buffer(&list.params, 0, bytemuck::cast_slice(&params));

        // Only the digits that tell keys apart are sorted by; a sort keeps
        // the order of equals, which the list's is theirs by place.
        let nearness = NEARNESS.into_iter().filter(|_| view.sorted);
        let which = (BUCKET.into_iter().enumerate())
            .filter(|(digit, _)| (buckets.len() - 1) >> (8 * digit) > 0)
            .map(|(_, shift)| shift);
        let shifts: Vec<u32> = nearness.chain(which).collect();
        let places = blocks * BLOCK;
        let mut slots = vec![0u8; (SORT_SLOTS * SLOT) as usize];
        for (slot, shift) in slots
            .as_chunks_mut::<{ SLOT as usize }>()
            .0
            .iter_mut()
            .zip(std::iter::once(0).chain(shifts.iter().copied()))
        {
            slot[..16].copy_from_slice(bytemuck::cast_slice(&[
                places,
                places.div_ceil(TILE),
                shift,
                0,
            ]));
        }
        gpu.queue.write_buffer(&list.sort_params, 0, &slots);
        list.passes = shifts.len() as u32;
        list.blocks = blocks;
        if list.groups.is_none() {
            list.groups = Some(
                card.pipelines
                    .groups(&gpu.device, list, (&card.pool, &card.rows)),
            );
        }
        true
    }
}

impl List {
    fn new(device: &wgpu::Device) -> Self {
        let indirect = STORAGE | wgpu::BufferUsages::INDIRECT;
        let uniform = wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST;
        let make = |label: &str, bytes, usage| buffer(device, label, bytes, usage);
        let words = || make("render-wgpu particle keys", 1024, STORAGE);
        Self {
            tables: make("render-wgpu particle list", 1024, STORAGE),
            params: make("render-wgpu particle list", LIST_BYTES, uniform),
            sort_params: make("render-wgpu particle sort", SLOT * SORT_SLOTS, uniform),
            keys: [words(), words()],
            places: [words(), words()],
            counts: make(
                "render-wgpu particle digit counts",
                u64::from(DIGITS) * 4,
                STORAGE,
            ),
            sums: make(
                "render-wgpu particle digit sums",
                u64::from(TILE) * 4,
                STORAGE,
            ),
            sizes: make("render-wgpu particles listed", 16, STORAGE),
            dispatches: make("render-wgpu particle sort", 32, indirect),
            unread: make("render-wgpu particle sort", 16, STORAGE),
            tally: make("render-wgpu particle buckets", 64, STORAGE),
            row_dispatch: make("render-wgpu particle rows", 16, indirect),
            draws: make("render-wgpu particle draws", 256, indirect),
            instances: make(
                "render-wgpu particle rows",
                64 * ROW_BYTES,
                STORAGE | wgpu::BufferUsages::VERTEX,
            ),
            groups: None,
            blocks: 0,
            passes: 0,
        }
    }

    fn hold(
        &mut self,
        gpu: &Gpu,
        words: usize,
        blocks: u32,
        buckets: usize,
        rows: u32,
    ) -> Result<(), String> {
        let places = u64::from(blocks * BLOCK) * 4;
        let tiles = u64::from((blocks * BLOCK).div_ceil(TILE));
        let [keys_0, keys_1] = &mut self.keys;
        let [places_0, places_1] = &mut self.places;
        let mut made = false;
        for (buffer, label, bytes) in [
            (
                &mut self.tables,
                "render-wgpu particle list",
                words as u64 * 4,
            ),
            (keys_0, "render-wgpu particle keys", places),
            (keys_1, "render-wgpu particle keys sorted", places),
            (places_0, "render-wgpu particle places", places),
            (places_1, "render-wgpu particle places sorted", places),
            (
                &mut self.counts,
                "render-wgpu particle digit counts",
                tiles * u64::from(DIGITS) * 4,
            ),
            (
                &mut self.tally,
                "render-wgpu particle buckets",
                // Two more for the areas they take.
                (buckets as u64 + 2) * 4,
            ),
            (
                &mut self.draws,
                "render-wgpu particle draws",
                // One more for the broad ones' picture.
                (buckets as u64 + 1) * DRAW_BYTES,
            ),
            (
                &mut self.instances,
                "render-wgpu particle rows",
                u64::from(rows) * ROW_BYTES,
            ),
        ] {
            made |= hold(gpu, buffer, label, bytes).inspect_err(|_| self.groups = None)?;
        }
        if made {
            self.groups = None;
        }
        Ok(())
    }
}

/// A kernel's bindings: a uniform, one with an offset per dispatch, a buffer
/// it reads and one it writes.
#[derive(Clone, Copy)]
pub(crate) enum Binding {
    Uniform,
    Slots,
    Read,
    Write,
    /// A texture it reads: single floats, or a depth.
    Floats,
    Depths(wgpu::TextureViewDimension, bool),
    /// A texture of single floats it writes.
    WriteFloats,
}

pub(crate) fn layout(
    device: &wgpu::Device,
    label: &str,
    entries: &[(u32, Binding)],
) -> wgpu::BindGroupLayout {
    let entries: Vec<_> = (entries.iter())
        .map(|&(binding, kind)| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: match kind {
                Binding::Uniform | Binding::Slots => wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: matches!(kind, Binding::Slots),
                    min_binding_size: None,
                },
                Binding::Read | Binding::Write => wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage {
                        read_only: matches!(kind, Binding::Read),
                    },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                Binding::Floats => wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                Binding::Depths(view_dimension, multisampled) => wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension,
                    multisampled,
                },
                Binding::WriteFloats => wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format: wgpu::TextureFormat::R32Float,
                    view_dimension: wgpu::TextureViewDimension::D2,
                },
            },
            count: None,
        })
        .collect();
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &entries,
    })
}

/// What a kernel binds of `rusty::surroundings` ([`Card::surroundings`]).
pub(crate) const SURROUNDINGS: [(u32, Binding); 3] = [
    (18, Binding::Uniform),
    (19, Binding::Floats),
    (
        20,
        Binding::Depths(wgpu::TextureViewDimension::D2Array, false),
    ),
];

/// What particles are simulated with, being made on a thread of its own from
/// [`Coming::start`] on, so that a game's first burst doesn't wait for it.
pub(crate) struct Coming(Option<std::thread::JoinHandle<Pipelines>>);

impl Coming {
    /// `None` without a thread to spare: they are made as they are needed.
    pub fn start(gpu: &Gpu) -> Option<Self> {
        let device = gpu.device.clone();
        std::thread::Builder::new()
            .name("rusty-render-particles".to_owned())
            .spawn(move || Pipelines::new(&device, &mut Shaders::new()))
            .ok()
            .map(|thread| Self(Some(thread)))
    }

    /// What was made, waited for if need be.
    pub fn take(mut self) -> Option<Pipelines> {
        self.0.take()?.join().ok()
    }
}

/// It ends with the renderer, not while the process is on its way out.
impl Drop for Coming {
    fn drop(&mut self) {
        if let Some(thread) = self.0.take() {
            let _ = thread.join();
        }
    }
}

impl Pipelines {
    pub fn new(device: &wgpu::Device, shaders: &mut Shaders) -> Self {
        let mut module =
            |entry| crate::pipelines::standard(shaders.module(device, entry, Default::default()));
        // A list is sorted as the splats' are.
        let (shader, sorting) = (&module(Entry::Particles), &module(Entry::Splats));
        let debris = crate::debris::Kernel::new(device, &module(Entry::Debris));
        use wgpu::TextureViewDimension::D2;
        use Binding::{Depths, Read, Slots, Uniform, Write, WriteFloats};
        let own = [(0, Slots), (1, Write), (2, Read), (3, Read), (17, Uniform)];
        let step_layout = layout(
            device,
            "render-wgpu particle step",
            &[&own[..], &SURROUNDINGS].concat(),
        );
        let list_layout = layout(
            device,
            "render-wgpu particle list",
            &[
                (2, Read),
                (3, Read),
                (4, Read),
                (5, Uniform),
                (6, Write),
                (7, Write),
                (8, Write),
            ],
        );
        let draws_layout = layout(
            device,
            "render-wgpu particle draws",
            &[
                (2, Read),
                (5, Uniform),
                (9, Write),
                (10, Write),
                (11, Write),
            ],
        );
        let rows_layout = layout(
            device,
            "render-wgpu particle rows",
            &[
                (2, Read),
                (3, Read),
                (4, Read),
                (5, Uniform),
                (12, Read),
                (13, Read),
                (14, Read),
                (15, Write),
                (16, Read),
            ],
        );
        // As `splats.wgsl` binds them.
        let compact_layout = layout(
            device,
            "render-wgpu particle compaction",
            &[
                (10, Slots),
                (11, Read),
                (12, Read),
                (13, Write),
                (14, Write),
                (15, Write),
                (18, Write),
                (22, Write),
                (23, Write),
            ],
        );
        let sort_layout = layout(
            device,
            "render-wgpu particle sort",
            &[
                (10, Slots),
                (11, Read),
                (12, Read),
                (13, Write),
                (14, Write),
                (15, Write),
                (16, Write),
                (17, Read),
            ],
        );
        let kernel = |module: &wgpu::ShaderModule, layout: &wgpu::BindGroupLayout, name: &str| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(name),
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(name),
                layout: Some(&layout),
                module,
                entry_point: Some(name),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let seen = [(22, false, "cs_seen"), (23, true, "cs_seen_multisampled")].map(
            |(binding, multisampled, name)| {
                let layout = layout(
                    device,
                    "render-wgpu particle surroundings",
                    &[
                        (21, Uniform),
                        (binding, Depths(D2, multisampled)),
                        (24, WriteFloats),
                    ],
                );
                let kernel = kernel(shader, &layout, name);
                (layout, kernel)
            },
        );
        Self {
            seen,
            step: kernel(shader, &step_layout, "cs_step"),
            list: kernel(shader, &list_layout, "cs_list"),
            draws: kernel(shader, &draws_layout, "cs_draws"),
            rows: kernel(shader, &rows_layout, "cs_rows"),
            compact: ["cs_compact_count", "cs_compact_scan", "cs_compact_scatter"]
                .map(|name| kernel(sorting, &compact_layout, name)),
            sort_count: kernel(sorting, &sort_layout, "cs_sort_count"),
            scan_local: kernel(sorting, &sort_layout, "cs_scan_local"),
            scan_sums: kernel(sorting, &sort_layout, "cs_scan_sums"),
            scan_add: kernel(sorting, &sort_layout, "cs_scan_add"),
            sort_scatter: kernel(sorting, &sort_layout, "cs_sort_scatter"),
            debris,
            step_layout,
            list_layout,
            draws_layout,
            rows_layout,
            compact_layout,
            sort_layout,
        }
    }

    fn groups(
        &self,
        device: &wgpu::Device,
        list: &List,
        (pool, rows): (&wgpu::Buffer, &wgpu::Buffer),
    ) -> Groups {
        let group = |label: &str, layout: &wgpu::BindGroupLayout, entries: &[_]| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout,
                entries,
            })
        };
        let sorted = |from: usize| {
            group(
                "render-wgpu particle sort",
                &self.sort_layout,
                &[
                    slot_entry(10, &list.sort_params, 16),
                    entry(11, &list.keys[from]),
                    entry(12, &list.places[from]),
                    entry(13, &list.keys[1 - from]),
                    entry(14, &list.places[1 - from]),
                    entry(15, &list.counts),
                    entry(16, &list.sums),
                    entry(17, &list.sizes),
                ],
            )
        };
        let laid_out = |from: usize| {
            group(
                "render-wgpu particle rows",
                &self.rows_layout,
                &[
                    entry(2, &list.tables),
                    entry(3, rows),
                    entry(4, pool),
                    entry(5, &list.params),
                    entry(12, &list.keys[from]),
                    entry(13, &list.places[from]),
                    entry(14, &list.tally),
                    entry(15, &list.instances),
                    entry(16, &list.sizes),
                ],
            )
        };
        Groups {
            // Listed into the second pair, compacted into the first.
            list: group(
                "render-wgpu particle list",
                &self.list_layout,
                &[
                    entry(2, &list.tables),
                    entry(3, rows),
                    entry(4, pool),
                    entry(5, &list.params),
                    entry(6, &list.keys[1]),
                    entry(7, &list.places[1]),
                    entry(8, &list.tally),
                ],
            ),
            compact: group(
                "render-wgpu particle compaction",
                &self.compact_layout,
                &[
                    slot_entry(10, &list.sort_params, 16),
                    entry(11, &list.keys[1]),
                    entry(12, &list.places[1]),
                    entry(13, &list.keys[0]),
                    entry(14, &list.places[0]),
                    entry(15, &list.counts),
                    entry(18, &list.unread),
                    entry(22, &list.sizes),
                    entry(23, &list.dispatches),
                ],
            ),
            sort: [sorted(0), sorted(1)],
            draws: group(
                "render-wgpu particle draws",
                &self.draws_layout,
                &[
                    entry(2, &list.tables),
                    entry(5, &list.params),
                    entry(9, &list.tally),
                    entry(10, &list.draws),
                    entry(11, &list.row_dispatch),
                ],
            ),
            rows: [laid_out(0), laid_out(1)],
        }
    }
}
