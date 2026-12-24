//! The particles on the graphics card (`particles.wgsl`): the pool, the
//! queued steps, and what each view draws of it, listed and laid out as the
//! instance rows the billboard and cube pipelines read (`effects.rs`).
//!
//! A list is compacted and sorted by the kernels Gaussian splats are sorted
//! by (`splats.wgsl`), here over buffers of its own.

use glam::{Mat4, Vec3};

use super::{Particles, BLOCK};
use crate::gpu::Gpu;
use crate::splats::{DIGITS, SORT_SHARED_BYTES, TILE};
use crate::timing::PassTimer;

/// Bytes of `Particle`, `Step` and `List` in `particles.wgsl`.
pub(super) const PARTICLE_BYTES: u64 = 80;
const STEP_BYTES: u64 = 32;
const LIST_BYTES: u64 = 64 + 5 * 16;
/// Bytes of one row drawn, and of one bucket's draw.
pub(crate) const ROW_BYTES: u64 = 80;
pub(crate) const DRAW_BYTES: u64 = 20;
/// A uniform's slot, and the slots of a list's sort: the compaction's, then
/// its passes'.
const SLOT: u64 = 256;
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
}

/// A view as its list sees it.
pub(crate) struct ListView {
    pub view_proj: Mat4,
    pub eye: Vec3,
    pub forward: Vec3,
    /// A screen-sized unit's half extents in clip units, and the
    /// projection's scales.
    pub unit: [f32; 4],
    /// The least size drawn on the screen, in units.
    pub least: f32,
    /// Only what may lie under a sea whose waves reach this high.
    pub under: Option<f32>,
    /// Far first within a bucket, not as they are placed.
    pub sorted: bool,
}

pub(crate) struct Card {
    pipelines: Pipelines,
    pool: wgpu::Buffer,
    rows: wgpu::Buffer,
    /// The words of the queued steps, and their uniforms.
    tables: wgpu::Buffer,
    steps: wgpu::Buffer,
    step_group: Option<wgpu::BindGroup>,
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

struct Pipelines {
    step_layout: wgpu::BindGroupLayout,
    list_layout: wgpu::BindGroupLayout,
    draws_layout: wgpu::BindGroupLayout,
    rows_layout: wgpu::BindGroupLayout,
    compact_layout: wgpu::BindGroupLayout,
    sort_layout: wgpu::BindGroupLayout,
    step: wgpu::ComputePipeline,
    list: wgpu::ComputePipeline,
    draws: wgpu::ComputePipeline,
    rows: wgpu::ComputePipeline,
    compact: [wgpu::ComputePipeline; 3],
    sort_count: wgpu::ComputePipeline,
    scan_local: wgpu::ComputePipeline,
    scan_sums: wgpu::ComputePipeline,
    scan_add: wgpu::ComputePipeline,
    sort_scatter: wgpu::ComputePipeline,
}

const STORAGE: wgpu::BufferUsages = wgpu::BufferUsages::STORAGE.union(wgpu::BufferUsages::COPY_DST);

fn buffer(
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

fn entry(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: buffer.as_entire_binding(),
    }
}

fn slot_entry(binding: u32, buffer: &wgpu::Buffer, bytes: u64) -> wgpu::BindGroupEntry<'_> {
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

    /// `shader` the particles', `sorting` the splats', whose sort a list
    /// takes.
    pub fn new(gpu: &Gpu, shader: &wgpu::ShaderModule, sorting: &wgpu::ShaderModule) -> Self {
        let device = &gpu.device;
        let uniform = wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST;
        Self {
            pipelines: Pipelines::new(device, shader, sorting),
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
            step_group: None,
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

    /// The pool's words as the card holds them now, waiting for them; none
    /// on a device that refuses reading back.
    pub fn read_pool(&self, gpu: &Gpu) -> Option<Vec<u32>> {
        if gpu.readback_refusal().is_some() {
            return None;
        }
        let device = &gpu.device;
        let copy = buffer(
            device,
            "render-wgpu particles read",
            self.pool.size(),
            wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        );
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&self.pool, 0, &copy, 0, copy.size());
        gpu.queue.submit([encoder.finish()]);
        copy.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        if !gpu.wait() {
            return None;
        }
        let view = copy.slice(..).get_mapped_range().ok()?;
        Some(bytemuck::pod_collect_to_vec(&view))
    }

    /// The rows and the draws of a view's list, or of its submerged layer's.
    pub fn drawn(&self, submerged: bool) -> (&wgpu::Buffer, &wgpu::Buffer) {
        let list = &self.lists[usize::from(submerged)];
        (&list.instances, &list.draws)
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
            let tables = hold(gpu, &mut card.tables, "render-wgpu particle steps", bytes)?;
            Ok((rows, pool, tables))
        });
        let (rows, pool, tables) = match made {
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
        if rows || pool || tables {
            card.step_group = None;
        }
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
            for (step, slot) in steps
                .iter()
                .zip(uniforms.as_chunks_mut::<{ SLOT as usize }>().0)
            {
                let follows = f32::from(step.follows_frame);
                slot[..8].copy_from_slice(bytemuck::cast_slice(&[step.seconds, follows]));
                slot[16..20].copy_from_slice(&step.first.to_ne_bytes());
            }
            gpu.queue.write_buffer(&card.steps, 0, &uniforms);
            let group = card.step_group.get_or_insert_with(|| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("render-wgpu particle step"),
                    layout: &card.pipelines.step_layout,
                    entries: &[
                        slot_entry(0, &card.steps, STEP_BYTES),
                        entry(1, &card.pool),
                        entry(2, &card.tables),
                        entry(3, &card.rows),
                    ],
                })
            });
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("render-wgpu particle steps"),
                timestamp_writes: card.step_timer.as_ref().and_then(PassTimer::compute_writes),
            });
            pass.set_pipeline(&card.pipelines.step);
            for (index, step) in steps.iter().enumerate() {
                pass.set_bind_group(0, &*group, &[(index as u64 * SLOT) as u32]);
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
        words.extend(buckets.iter().flat_map(|of| [of.first, of.vertices]));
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
        params.extend([view.least, flag(!moved), 0.0, 0.0]);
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
                buckets as u64 * 4,
            ),
            (
                &mut self.draws,
                "render-wgpu particle draws",
                buckets as u64 * DRAW_BYTES,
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
enum Binding {
    Uniform,
    Slots,
    Read,
    Write,
}

fn layout(device: &wgpu::Device, label: &str, entries: &[(u32, Binding)]) -> wgpu::BindGroupLayout {
    let entries: Vec<_> = (entries.iter())
        .map(|&(binding, kind)| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: match kind {
                    Binding::Uniform | Binding::Slots => wgpu::BufferBindingType::Uniform,
                    Binding::Read => wgpu::BufferBindingType::Storage { read_only: true },
                    Binding::Write => wgpu::BufferBindingType::Storage { read_only: false },
                },
                has_dynamic_offset: matches!(kind, Binding::Slots),
                min_binding_size: None,
            },
            count: None,
        })
        .collect();
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &entries,
    })
}

impl Pipelines {
    fn new(
        device: &wgpu::Device,
        shader: &wgpu::ShaderModule,
        sorting: &wgpu::ShaderModule,
    ) -> Self {
        use Binding::{Read, Slots, Uniform, Write};
        let step_layout = layout(
            device,
            "render-wgpu particle step",
            &[(0, Slots), (1, Write), (2, Read), (3, Read)],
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
        Self {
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
