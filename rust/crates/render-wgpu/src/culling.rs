//! GPU visibility and indirect drawing (`cull.wgsl`), a compute candidate
//! (#5912) on the compute pass foundation.
//!
//! With the host's `RendererSettingsDescriptor::gpu_culling`, a view layer's opaque
//! batches are built once per regroup without a frustum test (the candidate
//! list, in `batch.rs`), and each view pass dispatches one thread per
//! candidate to test the part's world bounds against its frustum, then one
//! per batch to write its visible ids, in the list's order, to its run in
//! the instance buffer and their count to its `DrawIndexedIndirectArgs`. The
//! order is the CPU list's, so surfaces drawn at one depth resolve as they
//! do there, every frame. The pass then draws the arguments with
//! `draw_indexed_indirect` (or `multi_draw_indexed_indirect` over runs of
//! batches sharing a mesh and material). Blended parts still sort back to
//! front on the CPU, so they keep the CPU list. The CPU keeps every part's
//! world bounds in a storage buffer beside its row.
//!
//! With `RendererSettingsDescriptor::occlusion_culling`, the world layer's opaque parts
//! are candidates too: without GPU culling, those of the CPU's frustum list
//! (rebuilt as it is, when the drawn set changes), so a pass encodes only
//! what is in view. Its cull also drops parts wholly behind the view's
//! farthest-depth pyramid (`occlusion.rs`). Before the cull, a first
//! dispatch selects the candidates the last cull found visible (a flag per
//! part slot, `shown`) whose materials keep every sample they cover; the
//! view draws them depth-only at this frame's camera and reduces that depth
//! to the pyramid. A dropped part is therefore hidden behind geometry the
//! frame draws, so nothing goes missing when the camera turns or moves or
//! parts regroup; the parts that come into view are tested against what
//! was in view, and draw. Until a cull has marked any part, every
//! candidate in the frustum is an occluder.
//!
//! A device without compute shaders, indirect execution or indirect first
//! instance keeps the CPU draw list and the readout says why.

use glam::Mat4;

use crate::batch::{Batch, DrawList, Frustum};
use crate::frame::ViewLayer;
use crate::occlusion::Occluders;
use crate::pipelines::is_volume;
use crate::readback::CounterReadback;
use crate::shaders::Features;
use crate::tables::{Aabb, PartId};
use crate::timing::{GpuPassTiming, PassTimer};
use crate::Gpu;

const WORKGROUP: u32 = 64;
/// `Bounds` in cull.wgsl: min and max, each padded to a vec4.
pub(crate) const BOUNDS_ROW_BYTES: u64 = 32;
/// `CullParams`: six planes, the counts, the camera and the occlusion test.
const PARAMS_BYTES: u64 = 6 * 16 + 16 + 64 + 16;
/// The cull's and the occluder selection's params, each at its own dynamic
/// offset: the most any device asks uniform offsets to align to.
const PARAMS_STRIDE: u64 = 256;
/// A candidate's batch with this bit set never occludes (`cull.wgsl`).
const NO_OCCLUDER: u32 = 1 << 31;
/// A candidate's batch with this bit set has a single instance (`cull.wgsl`):
/// `cs_cull` / `cs_cull_occluded` writes its visible slot and `instance_count`
/// directly and `cs_compact` skips it.
const SINGLE_INSTANCE: u32 = 1 << 30;
/// `wgpu::util::DrawIndexedIndirectArgs`.
const ARGS_BYTES: u64 = 20;
const STATS: usize = 4;
/// `shown`: one word per part slot.
const SHOWN_BYTES: u64 = 4;
const PASS: &str = "gpu-cull";
/// The selection of the occluders, before the occlusion's depth pass.
const SELECT_PASS: &str = "occluder-select";
const INITIAL_CANDIDATES: u64 = 1024;
const INITIAL_BATCHES: u64 = 256;

/// The GPU culling of the last view pass, for diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuCullingReadout {
    /// The last view pass drew its opaque batches from GPU-culled runs.
    pub enabled: bool,
    /// Why this device cannot cull on the GPU; `None` while it can.
    pub refused: Option<String>,
    /// Opaque candidates the last pass tested.
    pub candidates: u32,
    /// Opaque batches the last pass drew indirectly.
    pub batches: u32,
    /// Instances the last read-back pass found visible.
    pub visible: u32,
    /// The last pass tested its candidates against an occlusion pyramid.
    pub occlusion: bool,
    /// Instances inside the frustum the last read-back pass found wholly
    /// behind the pyramid, and so did not draw.
    pub occluded: u32,
    /// Instances its occluder depth drew: those the cull before found
    /// visible, inside the frustum, with materials that may occlude.
    pub occluders: u32,
    /// Runs of batches drawn with one multi-draw each; 0 without the feature.
    pub multi_draws: u32,
    /// The device has `multi_draw_indexed_indirect`.
    pub multi_draw: bool,
}

/// One layer's opaque candidates and their indirect arguments, rebuilt when
/// the layer's parts regroup.
pub(crate) struct CandidateList {
    pub list: DrawList,
    /// Per batch: its material keeps every sample it covers, so it may
    /// draw into the occluder depth.
    pub occludes: Vec<bool>,
    /// Runs of batches that draw with one pipeline, material and buffers,
    /// found once when the list is built, so a pass binds and draws per run
    /// rather than looking each batch up.
    pub runs: Vec<std::ops::Range<usize>>,
    /// Batch indices with `instances > 1`, compacted by `cs_compact`.
    /// Single-instance batches are written directly by `cs_cull` /
    /// `cs_cull_occluded`, skipping `cs_compact` altogether when empty.
    pub compact_batches: Vec<u32>,
    /// Batch indices whose features satisfy `is_volume` (`order_volume_batches`).
    pub volume_batches: Vec<usize>,
    /// Batch indices whose features contain `Features::VOLUME` (`reads_faces`).
    pub face_batches: Vec<usize>,
    /// Whether any opaque batch requests `Features::SCREEN_REFLECTION` (and is
    /// not `SCATTER_SELECTED`), cached to avoid scanning all batches per view.
    pub has_reflecting: bool,
    /// Whether every batch in this list occludes (`occludes.iter().all(|&o| o)`).
    pub all_occlude: bool,
    /// Non-opaque / scatter-run / cut parts in the same layer, collected once
    /// per regroup so `cpu_list_from` never scans 100k+ static chunk parts on
    /// camera movement.
    pub cpu_parts: Vec<PartId>,
    /// The arguments with `instance_count` 0, copied over `args` each pass.
    /// Each batch's run of visible ids starts at the visible base plus its
    /// offset within the candidates, so the visible region mirrors them.
    template: Vec<u8>,
}

/// One view layer's upload: its candidate ids, each one's batch, the
/// argument template and the arguments the pass draws from. The world and
/// viewmodel lists are culled in turn every frame, so each keeps its own.
struct LayerBuffers {
    candidates: wgpu::Buffer,
    candidate_batches: wgpu::Buffer,
    compact_batches: wgpu::Buffer,
    args: wgpu::Buffer,
    args_template: wgpu::Buffer,
    bind_group: Option<wgpu::BindGroup>,
    compact_bind_group: Option<wgpu::BindGroup>,
}

impl LayerBuffers {
    fn new(device: &wgpu::Device) -> Self {
        let buffer = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let storage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        let args_usage = wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::INDIRECT
            | wgpu::BufferUsages::COPY_DST
            | if cfg!(test) {
                wgpu::BufferUsages::COPY_SRC
            } else {
                wgpu::BufferUsages::empty()
            };
        Self {
            candidates: buffer(
                "render-wgpu gpu cull candidates",
                INITIAL_CANDIDATES * 4,
                storage,
            ),
            candidate_batches: buffer(
                "render-wgpu gpu cull candidate batches",
                INITIAL_CANDIDATES * 4,
                storage,
            ),
            compact_batches: buffer(
                "render-wgpu gpu cull compact batches",
                INITIAL_BATCHES * 4,
                storage,
            ),
            args: buffer(
                "render-wgpu gpu cull draws",
                INITIAL_BATCHES * ARGS_BYTES,
                args_usage,
            ),
            args_template: buffer(
                "render-wgpu gpu cull draw template",
                INITIAL_BATCHES * ARGS_BYTES,
                wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            ),
            bind_group: None,
            compact_bind_group: None,
        }
    }
}

/// The frustum cull, the occluder selection, the cull with occlusion,
/// workgroup stats reduction, and multi-instance batch compaction (`cull.wgsl`).
struct Pipelines {
    cull: wgpu::ComputePipeline,
    occluders: wgpu::ComputePipeline,
    occluded: wgpu::ComputePipeline,
    sum_stats: wgpu::ComputePipeline,
    compact: wgpu::ComputePipeline,
}

pub(crate) struct GpuCulling {
    pipelines: Option<Pipelines>,
    refused: Option<String>,
    layout: wgpu::BindGroupLayout,
    pyramid_layout: wgpu::BindGroupLayout,
    compact_layout: wgpu::BindGroupLayout,
    /// The cull's group over the occlusion pyramid, made when it was.
    pyramid_group: Option<(wgpu::Buffer, wgpu::BindGroup)>,
    params: wgpu::Buffer,
    /// Every part slot's world bounds.
    pub bounds: wgpu::Buffer,
    /// Every part slot's word: whether the last cull of its layer found it
    /// visible, and whether this frame's occluder depth draws it.
    shown: wgpu::Buffer,
    /// A cull has written `shown` since it was made.
    shown_marked: bool,
    /// Drawn view-proj of the last completed world cull, and whether any world
    /// part moved or regrouped since then (used to tell when `occlusion-depth`
    /// already covers every visible occluder).
    world_view_proj: Option<Mat4>,
    world_stale: bool,
    /// This view's occluders were selected, and their count is in the stats.
    occluders_selected: bool,
    /// The world layer's and the viewmodel layer's uploads (`ViewLayer`).
    layers: [LayerBuffers; 2],
    stats: wgpu::Buffer,
    stats_readback: CounterReadback,
    timer: Option<PassTimer>,
    select_timer: Option<PassTimer>,
    multi_draw: bool,
    /// Every part slot's bounds are in the buffer; false while the host
    /// culls on the CPU, so turning GPU culling on uploads them all.
    bounds_complete: bool,
    enabled: bool,
    last_candidates: u32,
    last_batches: u32,
    last_multi_draws: u32,
    last_occlusion: bool,
    visible: u32,
    occluded: u32,
    occluders: u32,
}

impl CandidateList {
    /// Arguments for `list`'s batches: each one's index range, the base
    /// vertex its mesh starts at in the buffers it draws from, and its
    /// visible run. `drawn` gives a batch's first index, index count and
    /// base vertex, whether it occludes, its features, and its run's key:
    /// batches with equal keys next to each other draw as one run.
    pub fn new<K: PartialEq>(
        list: DrawList,
        visible_base: u32,
        cpu_parts: Vec<PartId>,
        drawn: impl Fn(&Batch) -> ((u32, u32, i32), bool, Features, K),
    ) -> Self {
        let mut template = Vec::with_capacity(list.batches.len() * ARGS_BYTES as usize);
        let mut occludes = Vec::with_capacity(list.batches.len());
        let mut runs: Vec<std::ops::Range<usize>> = Vec::new();
        let mut compact_batches = Vec::new();
        let mut volume_batches = Vec::new();
        let mut face_batches = Vec::new();
        let mut has_reflecting = false;
        let mut all_occlude = true;
        let mut previous: Option<K> = None;
        for (index, batch) in list.batches.iter().enumerate() {
            let ((first_index, index_count, base_vertex), occluder, features, key) = drawn(batch);
            occludes.push(occluder);
            all_occlude &= occluder;
            if batch.instances > 1 {
                compact_batches.push(index as u32);
            }
            if is_volume(features) {
                volume_batches.push(index);
            }
            if features.contains(Features::VOLUME) {
                face_batches.push(index);
            }
            if features.contains(Features::SCREEN_REFLECTION)
                && !features.contains(Features::SCATTER_SELECTED)
            {
                has_reflecting = true;
            }
            match runs.last_mut() {
                Some(run) if previous.as_ref() == Some(&key) => run.end = index + 1,
                _ => runs.push(index..index + 1),
            }
            previous = Some(key);
            template.extend_from_slice(
                wgpu::util::DrawIndexedIndirectArgs {
                    index_count,
                    instance_count: 0,
                    first_index,
                    base_vertex,
                    first_instance: visible_base + (batch.first_instance - list_base(&list)),
                }
                .as_bytes(),
            );
        }
        Self {
            list,
            occludes,
            runs,
            compact_batches,
            volume_batches,
            face_batches,
            has_reflecting,
            all_occlude,
            cpu_parts,
            template,
        }
    }
}

/// The first instance of a list (its base in the instance buffer).
fn list_base(list: &DrawList) -> u32 {
    list.batches.first().map_or(0, |batch| batch.first_instance)
}

/// Bytes needed in `stats` for the 4 summary counters plus two words
/// `(visible, occluded)` per cull workgroup.
fn stats_buffer_bytes(candidates: u64) -> u64 {
    let groups = candidates.max(1).div_ceil(u64::from(WORKGROUP));
    ((STATS as u64 + groups * 2) * 4).next_power_of_two()
}

impl GpuCulling {
    pub fn new(
        gpu: &Gpu,
        cull_shader: wgpu::ShaderModule,
        occluders_shader: wgpu::ShaderModule,
    ) -> Self {
        let device = &gpu.device;
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu gpu cull"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(PARAMS_BYTES),
                    },
                    count: None,
                },
                storage(1, true),
                storage(2, true),
                storage(3, true),
                storage(4, false),
                storage(5, false),
                storage(6, false),
                storage(7, false),
            ],
        });
        let pyramid_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu gpu cull occluders"),
            entries: &[crate::occlusion::pyramid_entry(0)],
        });
        let compact_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu gpu cull compact batches"),
            entries: &[storage(1, true)],
        });
        let mut refused = gpu.compute_refusal([WORKGROUP, 1, 1], 0);
        if refused.is_none()
            && !gpu
                .adapter
                .get_downlevel_capabilities()
                .flags
                .contains(wgpu::DownlevelFlags::INDIRECT_EXECUTION)
        {
            refused = Some("the adapter has no indirect execution".to_owned());
        }
        if refused.is_none()
            && !device
                .features()
                .contains(wgpu::Features::INDIRECT_FIRST_INSTANCE)
        {
            refused = Some("the device has no indirect first instance".to_owned());
        }
        let pipelines = refused.is_none().then(|| {
            let pipeline =
                |module: &wgpu::ShaderModule, layouts: &[Option<&wgpu::BindGroupLayout>], entry| {
                    let pipeline_layout =
                        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                            label: Some("render-wgpu gpu cull"),
                            bind_group_layouts: layouts,
                            immediate_size: 0,
                        });
                    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                        label: Some("render-wgpu gpu cull"),
                        layout: Some(&pipeline_layout),
                        module,
                        entry_point: Some(entry),
                        compilation_options: Default::default(),
                        cache: None,
                    })
                };
            Pipelines {
                cull: pipeline(&cull_shader, &[Some(&layout)], "cs_cull"),
                occluders: pipeline(&occluders_shader, &[Some(&layout)], "cs_occluders"),
                occluded: pipeline(
                    &cull_shader,
                    &[Some(&layout), Some(&pyramid_layout)],
                    "cs_cull_occluded",
                ),
                sum_stats: pipeline(&cull_shader, &[Some(&layout)], "cs_sum_stats"),
                compact: pipeline(
                    &cull_shader,
                    &[Some(&layout), Some(&compact_layout)],
                    "cs_compact",
                ),
            }
        });
        let buffer = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let multi_draw = pipelines.is_some();
        Self {
            pipelines,
            refused,
            layout,
            pyramid_layout,
            compact_layout,
            pyramid_group: None,
            params: buffer(
                "render-wgpu gpu cull params",
                PARAMS_STRIDE * 2,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
            bounds: buffer(
                "render-wgpu part bounds",
                INITIAL_CANDIDATES * BOUNDS_ROW_BYTES,
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            ),
            shown: buffer(
                "render-wgpu part shown",
                INITIAL_CANDIDATES * SHOWN_BYTES,
                wgpu::BufferUsages::STORAGE,
            ),
            shown_marked: false,
            world_view_proj: None,
            world_stale: true,
            occluders_selected: false,
            layers: [LayerBuffers::new(device), LayerBuffers::new(device)],
            stats: buffer(
                "render-wgpu gpu cull stats",
                stats_buffer_bytes(INITIAL_CANDIDATES),
                wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
            ),
            stats_readback: CounterReadback::new(
                device,
                "render-wgpu gpu cull stats readback",
                STATS,
            ),
            timer: PassTimer::new(gpu, PASS),
            select_timer: PassTimer::new(gpu, SELECT_PASS),
            // wgpu 30 draws several indirect arguments in one call wherever
            // it executes indirect draws at all.
            multi_draw,
            bounds_complete: false,
            enabled: false,
            last_candidates: 0,
            last_batches: 0,
            last_multi_draws: 0,
            last_occlusion: false,
            visible: 0,
            occluded: 0,
            occluders: 0,
        }
    }

    pub fn available(&self) -> bool {
        self.pipelines.is_some()
    }

    pub fn multi_draw(&self) -> bool {
        self.multi_draw
    }

    /// The CPU is culling: the bounds rows fall behind until GPU culling
    /// resumes.
    pub fn bounds_stale(&mut self) {
        self.bounds_complete = false;
    }

    /// A world part moved or regrouped: the previous frame's `shown` set no
    /// longer guarantees that `occlusion-depth` covers every visible occluder.
    pub fn world_stale(&mut self) {
        self.world_stale = true;
    }

    /// Whether `occlusion-depth` drawn for `view_proj` is guaranteed to have
    /// already rasterized every visible occluder in the world layer (either on
    /// the first frame when `cs_occluders` selects all in-frustum occluders, or
    /// on a steady camera frame with no world part changes since the last cull).
    pub fn occlusion_depth_complete(&self, view_proj: &Mat4) -> bool {
        !self.shown_marked || (!self.world_stale && self.world_view_proj == Some(*view_proj))
    }

    /// Room for `slots` part bounds rows. Returns whether every row must
    /// upload: the buffer was replaced, or the rows fell behind.
    pub fn reserve_bounds(&mut self, device: &wgpu::Device, slots: u32) -> bool {
        let needed = u64::from(slots.max(1)) * BOUNDS_ROW_BYTES;
        if needed <= self.bounds.size() {
            return !std::mem::replace(&mut self.bounds_complete, true);
        }
        self.bounds_complete = true;
        let size = needed.next_power_of_two();
        self.bounds = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render-wgpu part bounds"),
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // A slot's flag sits beside its bounds row; the new flags start
        // unmarked.
        self.shown = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render-wgpu part shown"),
            size: size / BOUNDS_ROW_BYTES * SHOWN_BYTES,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        self.shown_marked = false;
        self.world_view_proj = None;
        self.world_stale = true;
        self.invalidate();
        true
    }

    /// The arguments `layer`'s last cull wrote, which its pass draws from.
    pub fn args(&self, layer: ViewLayer) -> &wgpu::Buffer {
        &self.layers[layer as usize].args
    }

    /// Write the world bounds of the part slots from `first` on.
    pub fn write_bounds<'a>(
        &self,
        queue: &wgpu::Queue,
        first: u32,
        bounds: impl Iterator<Item = &'a Aabb>,
    ) {
        let rows: Vec<[f32; 8]> = bounds
            .map(|Aabb { min, max }| [min.x, min.y, min.z, 0.0, max.x, max.y, max.z, 0.0])
            .collect();
        queue.write_buffer(
            &self.bounds,
            u64::from(first) * BOUNDS_ROW_BYTES,
            bytemuck::cast_slice(&rows),
        );
    }

    /// Replace the ids of the uploaded candidates from `first` on: what
    /// changed places within a batch.
    pub fn upload_ids(&self, gpu: &Gpu, layer: ViewLayer, first: u64, ids: &[u32]) {
        let buffer = &self.layers[layer as usize].candidates;
        gpu.queue
            .write_buffer(buffer, first * 4, bytemuck::cast_slice(ids));
    }

    /// Upload a layer's candidate list: ids, each one's batch, and the
    /// argument template.
    pub fn upload_candidates(&mut self, gpu: &Gpu, layer: ViewLayer, candidates: &CandidateList) {
        let device = &gpu.device;
        let count = candidates.list.ids.len().max(1) as u64;
        let stats_needed = stats_buffer_bytes(count);
        if stats_needed > self.stats.size() {
            self.stats = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("render-wgpu gpu cull stats"),
                size: stats_needed,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.invalidate();
        }
        let buffers = &mut self.layers[layer as usize];
        let batches = candidates.list.batches.len().max(1) as u64;
        let compact = candidates.compact_batches.len().max(1) as u64;
        let grow = |buffer: &mut wgpu::Buffer, label: &str, needed: u64, usage| {
            if needed > buffer.size() {
                *buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size: needed.next_power_of_two(),
                    usage,
                    mapped_at_creation: false,
                });
                true
            } else {
                false
            }
        };
        let storage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        let mut replaced = grow(
            &mut buffers.candidates,
            "render-wgpu gpu cull candidates",
            count * 4,
            storage,
        );
        replaced |= grow(
            &mut buffers.candidate_batches,
            "render-wgpu gpu cull candidate batches",
            count * 4,
            storage,
        );
        if grow(
            &mut buffers.compact_batches,
            "render-wgpu gpu cull compact batches",
            compact * 4,
            storage,
        ) {
            buffers.compact_bind_group = None;
        }
        let args_usage = wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::INDIRECT
            | wgpu::BufferUsages::COPY_DST
            | if cfg!(test) {
                wgpu::BufferUsages::COPY_SRC
            } else {
                wgpu::BufferUsages::empty()
            };
        replaced |= grow(
            &mut buffers.args,
            "render-wgpu gpu cull draws",
            batches * ARGS_BYTES,
            args_usage,
        );
        replaced |= grow(
            &mut buffers.args_template,
            "render-wgpu gpu cull draw template",
            batches * ARGS_BYTES,
            wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
        );
        if replaced {
            buffers.bind_group = None;
        }
        if !candidates.list.ids.is_empty() {
            gpu.queue.write_buffer(
                &buffers.candidates,
                0,
                bytemuck::cast_slice(&candidates.list.ids),
            );
            let mut batch_of: Vec<u32> = Vec::with_capacity(candidates.list.ids.len());
            for (index, (batch, occludes)) in candidates
                .list
                .batches
                .iter()
                .zip(&candidates.occludes)
                .enumerate()
            {
                let mut entry = index as u32;
                if !*occludes {
                    entry |= NO_OCCLUDER;
                }
                if batch.instances == 1 {
                    entry |= SINGLE_INSTANCE;
                }
                batch_of.extend(std::iter::repeat_n(entry, batch.instances as usize));
            }
            gpu.queue.write_buffer(
                &buffers.candidate_batches,
                0,
                bytemuck::cast_slice(&batch_of),
            );
            if !candidates.compact_batches.is_empty() {
                gpu.queue.write_buffer(
                    &buffers.compact_batches,
                    0,
                    bytemuck::cast_slice(&candidates.compact_batches),
                );
            }
            gpu.queue
                .write_buffer(&buffers.args_template, 0, &candidates.template);
        }
    }

    /// The instance or bounds buffer was replaced: every layer binds again
    /// before its next dispatch.
    pub fn invalidate(&mut self) {
        for layer in &mut self.layers {
            layer.bind_group = None;
        }
    }

    /// Record that a pass drew from the CPU list; a world view's leaves the
    /// cull's passes reporting no time.
    pub fn skipped(&mut self, layer: ViewLayer) {
        self.enabled = false;
        if layer == ViewLayer::World {
            self.world_view_proj = None;
            self.world_stale = true;
            for timer in [&mut self.timer, &mut self.select_timer]
                .into_iter()
                .flatten()
            {
                timer.restart();
            }
        }
    }

    /// The layer's bind group, made after its buffers or the shared ones
    /// were replaced.
    fn bind_group(&mut self, device: &wgpu::Device, instances: &wgpu::Buffer, layer: ViewLayer) {
        let (layout, compact_layout, params, bounds, stats, shown) = (
            &self.layout,
            &self.compact_layout,
            &self.params,
            &self.bounds,
            &self.stats,
            &self.shown,
        );
        let buffers = &mut self.layers[layer as usize];
        buffers.bind_group.get_or_insert_with(|| {
            fn entry(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
                wgpu::BindGroupEntry {
                    binding,
                    resource: buffer.as_entire_binding(),
                }
            }
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu gpu cull"),
                layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: params,
                            offset: 0,
                            size: wgpu::BufferSize::new(PARAMS_BYTES),
                        }),
                    },
                    entry(1, bounds),
                    entry(2, &buffers.candidates),
                    entry(3, &buffers.candidate_batches),
                    entry(4, &buffers.args),
                    entry(5, instances),
                    entry(6, stats),
                    entry(7, shown),
                ],
            })
        });
        buffers.compact_bind_group.get_or_insert_with(|| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu gpu cull compact batches"),
                layout: compact_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 1,
                    resource: buffers.compact_batches.as_entire_binding(),
                }],
            })
        });
    }

    /// The params at `offset`: the frustum of `view_proj`, the counts and,
    /// with `occluders`, the occlusion test.
    fn write_params(
        &self,
        gpu: &Gpu,
        offset: u64,
        candidates: &CandidateList,
        view_proj: &Mat4,
        every_occluder: bool,
        occluders: Option<&Occluders<'_>>,
    ) {
        let mut params = Vec::with_capacity(PARAMS_BYTES as usize);
        for plane in Frustum::new(view_proj).planes() {
            params.extend_from_slice(bytemuck::cast_slice(&plane.to_array()));
        }
        let counts = [
            candidates.list.ids.len() as u32,
            candidates.list.batches.len() as u32,
            u32::from(every_occluder),
            candidates.compact_batches.len() as u32,
        ];
        for value in counts {
            params.extend_from_slice(&value.to_le_bytes());
        }
        params.extend_from_slice(bytemuck::cast_slice(&view_proj.to_cols_array()));
        let occlusion = occluders.map_or([0; 4], |occluders| {
            [
                occluders.region[0],
                occluders.region[1],
                occluders.levels,
                0,
            ]
        });
        for value in occlusion {
            params.extend_from_slice(&value.to_le_bytes());
        }
        gpu.queue.write_buffer(&self.params, offset, &params);
    }

    /// Select `layer`'s occluders for `view_proj` into `args(layer)` before
    /// the view's occluder depth pass draws them (`occlusion.rs`): the
    /// candidates the last cull found visible, inside the frustum, whose
    /// batches occlude. Timed as `occluder-select`.
    pub fn encode_occluders(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        instances: &wgpu::Buffer,
        layer: ViewLayer,
        candidates: &CandidateList,
        view_proj: &Mat4,
    ) {
        if self.pipelines.is_none() {
            return;
        }
        if let Some(timer) = &mut self.select_timer {
            timer.collect(gpu);
        }
        self.bind_group(&gpu.device, instances, layer);
        self.write_params(
            gpu,
            PARAMS_STRIDE,
            candidates,
            view_proj,
            !self.shown_marked,
            None,
        );
        let buffers = &self.layers[layer as usize];
        let template_bytes = candidates.template.len() as u64;
        if template_bytes > 0 {
            encoder.copy_buffer_to_buffer(
                &buffers.args_template,
                0,
                &buffers.args,
                0,
                Some(template_bytes),
            );
        }
        encoder.clear_buffer(&self.stats, 0, Some((STATS * 4) as u64));
        let count = candidates.list.ids.len() as u32;
        let pipelines = self.pipelines.as_ref().expect("checked above");
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some(SELECT_PASS),
            timestamp_writes: self
                .select_timer
                .as_ref()
                .and_then(PassTimer::compute_writes),
        });
        if count > 0 {
            pass.set_pipeline(&pipelines.occluders);
            pass.set_bind_group(
                0,
                buffers.bind_group.as_ref().expect("bound above"),
                &[PARAMS_STRIDE as u32],
            );
            pass.dispatch_workgroups(count.div_ceil(WORKGROUP), 1, 1);
        }
        drop(pass);
        if let Some(timer) = &mut self.select_timer {
            timer.resolve(encoder);
        }
        self.occluders_selected = true;
    }

    /// Cull `layer`'s `candidates` for `view_proj` in `encoder` before the
    /// view's render pass, against `occluders` when given; the pass then
    /// draws from `args(layer)` and `instances`.
    #[allow(clippy::too_many_arguments, reason = "one dispatch's inputs")]
    pub fn encode(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        instances: &wgpu::Buffer,
        layer: ViewLayer,
        candidates: &CandidateList,
        view_proj: &Mat4,
        occluders: Option<Occluders<'_>>,
    ) {
        self.collect(gpu);
        if let Some(timer) = &mut self.timer {
            timer.collect(gpu);
        }
        if self.pipelines.is_none() {
            return;
        }
        let device = &gpu.device;
        self.bind_group(device, instances, layer);
        self.write_params(gpu, 0, candidates, view_proj, false, occluders.as_ref());
        if let Some(occluders) = &occluders {
            if self
                .pyramid_group
                .as_ref()
                .is_none_or(|(pyramid, _)| pyramid != occluders.pyramid)
            {
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("render-wgpu gpu cull occluders"),
                    layout: &self.pyramid_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: occluders.pyramid.as_entire_binding(),
                    }],
                });
                self.pyramid_group = Some((occluders.pyramid.clone(), group));
            }
        }
        let pyramid = occluders
            .as_ref()
            .and(self.pyramid_group.as_ref())
            .map(|(_, group)| group);
        let buffers = &self.layers[layer as usize];
        let count = candidates.list.ids.len() as u32;
        let template_bytes = candidates.template.len() as u64;
        if template_bytes > 0 {
            encoder.copy_buffer_to_buffer(
                &buffers.args_template,
                0,
                &buffers.args,
                0,
                Some(template_bytes),
            );
        }
        // The occluder selection cleared the stats and counted into them.
        if !std::mem::take(&mut self.occluders_selected) {
            encoder.clear_buffer(&self.stats, 0, Some((STATS * 4) as u64));
        }
        if count > 0 {
            let pipelines = self.pipelines.as_ref().expect("checked above");
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some(PASS),
                timestamp_writes: self.timer.as_ref().and_then(PassTimer::compute_writes),
            });
            pass.set_bind_group(0, buffers.bind_group.as_ref().expect("bound above"), &[0]);
            match pyramid {
                Some(pyramid) => {
                    pass.set_pipeline(&pipelines.occluded);
                    pass.set_bind_group(1, pyramid, &[]);
                }
                None => pass.set_pipeline(&pipelines.cull),
            }
            pass.dispatch_workgroups(count.div_ceil(WORKGROUP), 1, 1);
            pass.set_pipeline(&pipelines.sum_stats);
            pass.dispatch_workgroups(1, 1, 1);
            let compact_batches = candidates.compact_batches.len() as u32;
            if compact_batches > 0 {
                pass.set_pipeline(&pipelines.compact);
                pass.set_bind_group(
                    1,
                    buffers.compact_bind_group.as_ref().expect("bound above"),
                    &[],
                );
                const COMPACT_ACROSS: u32 = 65535;
                pass.dispatch_workgroups(
                    compact_batches.min(COMPACT_ACROSS),
                    compact_batches.div_ceil(COMPACT_ACROSS),
                    1,
                );
            }
            drop(pass);
            if let Some(timer) = &mut self.timer {
                timer.resolve(encoder);
            }
        }
        self.stats_readback.copy(encoder, &self.stats, 0);
        if occluders.is_none() {
            // No occluders were selected: that pass reports no time.
            if let Some(timer) = &mut self.select_timer {
                timer.restart();
            }
        }
        self.shown_marked = true;
        if layer == ViewLayer::World {
            self.world_view_proj = Some(*view_proj);
            self.world_stale = false;
        }
        self.enabled = true;
        self.last_candidates = count;
        self.last_batches = candidates.list.batches.len() as u32;
        self.last_occlusion = occluders.is_some();
    }

    /// Every part slot's word of what this frame drew (`cull.wgsl` `shown`).
    pub fn shown(&self) -> &wgpu::Buffer {
        &self.shown
    }

    /// Note how many multi-draws the pass issued.
    pub fn drew(&mut self, multi_draws: u32) {
        self.last_multi_draws = multi_draws;
    }

    /// After the view's encoder was submitted: read the stats and timing.
    pub fn submitted(&mut self) {
        for timer in [&mut self.timer, &mut self.select_timer]
            .into_iter()
            .flatten()
        {
            timer.submitted();
        }
        self.stats_readback.submitted();
    }

    fn collect(&mut self, gpu: &Gpu) {
        if let Some(stats) = self.stats_readback.take(&gpu.device) {
            (self.visible, self.occluded, self.occluders) = (stats[0], stats[1], stats[2]);
        }
    }

    pub fn timing(&self) -> GpuPassTiming {
        self.timer
            .as_ref()
            .map_or_else(|| crate::timing::untimed(PASS), PassTimer::readout)
    }

    pub fn selection_timing(&self) -> GpuPassTiming {
        self.select_timer
            .as_ref()
            .map_or_else(|| crate::timing::untimed(SELECT_PASS), PassTimer::readout)
    }

    pub fn readout(&self) -> GpuCullingReadout {
        GpuCullingReadout {
            enabled: self.enabled,
            refused: self.refused.clone(),
            candidates: self.last_candidates,
            batches: self.last_batches,
            visible: self.visible,
            occlusion: self.last_occlusion,
            occluded: self.occluded,
            occluders: self.occluders,
            multi_draws: self.last_multi_draws,
            multi_draw: self.multi_draw,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::batch::Pass;
    use crate::shaders::{Entry, Shaders};
    use glam::Vec3;

    fn read_u32s(gpu: &Gpu, buffer: &wgpu::Buffer, count: usize) -> Vec<u32> {
        let bytes = (count * 4) as u64;
        let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("culling test readback"),
            size: bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(buffer, 0, &staging, 0, bytes);
        gpu.queue.submit([encoder.finish()]);
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv().unwrap().unwrap();
        let data = slice.get_mapped_range().expect("mapped");
        let out = bytemuck::cast_slice::<u8, u32>(&data).to_vec();
        drop(data);
        staging.unmap();
        out
    }

    fn make_flat_pyramid(gpu: &Gpu, depth: f32) -> wgpu::Buffer {
        // 4x4 level 0 -> 2x2 level 1 -> 1x1 level 2 = 21 texels.
        let mut words: Vec<u32> = Vec::with_capacity(20 + 21);
        words.extend_from_slice(&[4, 4, 3, 0]);
        let mut starts = [0u32; 16];
        starts[0] = 0;
        starts[1] = 16;
        starts[2] = 20;
        words.extend_from_slice(&starts);
        words.extend(std::iter::repeat_n(depth.to_bits(), 21));
        crate::gpu::buffer_init(
            &gpu.device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("culling test pyramid"),
                contents: bytemuck::cast_slice(&words),
                usage: wgpu::BufferUsages::STORAGE,
            },
        )
    }

    fn run_cull(
        gpu: &Gpu,
        batches_spec: &[&[u32]],
        bounds: &[Aabb],
        view_proj: &Mat4,
        occluders: Option<Occluders<'_>>,
        select_occluders: bool,
    ) -> (CandidateList, Vec<[u32; 5]>, Vec<u32>, GpuCullingReadout) {
        let mut shaders = Shaders::new();
        let cull_module = shaders
            .module(&gpu.device, Entry::Cull, Features::default())
            .expect("cull shader composes");
        let occluders_module = shaders
            .module(&gpu.device, Entry::CullOccluders, Features::default())
            .expect("cull occluders shader composes");
        let mut culling = GpuCulling::new(gpu, cull_module, occluders_module);
        assert!(culling.available(), "headless test device has compute");
        culling.reserve_bounds(&gpu.device, bounds.len() as u32);
        culling.write_bounds(&gpu.queue, 0, bounds.iter());

        let mut list = DrawList::default();
        let mut offset = 0u32;
        for ids in batches_spec {
            list.batches.push(Batch {
                pass: Pass::Opaque,
                part: ids[0],
                first_instance: offset,
                instances: ids.len() as u32,
            });
            list.ids.extend_from_slice(ids);
            offset += ids.len() as u32;
        }
        let visible_base = 16u32;
        let candidates = CandidateList::new(list, visible_base, Vec::new(), |batch| {
            ((0, 36, 0), true, Features::default(), batch.part)
        });
        culling.upload_candidates(gpu, ViewLayer::World, &candidates);

        let instances = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("culling test visible"),
            size: u64::from(visible_base + offset.max(1)) * 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        if select_occluders {
            culling.encode_occluders(
                gpu,
                &mut encoder,
                &instances,
                ViewLayer::World,
                &candidates,
                view_proj,
            );
        }
        culling.encode(
            gpu,
            &mut encoder,
            &instances,
            ViewLayer::World,
            &candidates,
            view_proj,
            occluders,
        );
        gpu.queue.submit([encoder.finish()]);
        culling.submitted();
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
        culling.collect(gpu);
        let readout = culling.readout();

        let raw_args = read_u32s(gpu, culling.args(ViewLayer::World), batches_spec.len() * 5);
        let args: Vec<[u32; 5]> = raw_args.as_chunks::<5>().0.to_vec();
        let visible = read_u32s(gpu, &instances, (visible_base + offset) as usize);
        (candidates, args, visible, readout)
    }

    #[test]
    fn single_instance_batches_bypass_compact_and_write_visible_directly() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let view_proj = crate::depth::orthographic(10.0, 10.0, 0.1, 100.0);
        let inside = Aabb {
            min: Vec3::new(-1.0, -1.0, -5.0),
            max: Vec3::new(1.0, 1.0, -3.0),
        };
        let outside = Aabb {
            min: Vec3::new(50.0, 50.0, -5.0),
            max: Vec3::new(52.0, 52.0, -3.0),
        };
        let bounds: Vec<Aabb> = (0..100u32)
            .map(|i| if i % 2 == 0 { inside } else { outside })
            .collect();
        let single_ids: Vec<[u32; 1]> = (0..100u32).map(|i| [i]).collect();
        let spec: Vec<&[u32]> = single_ids.iter().map(|s| s.as_slice()).collect();

        let (candidates, args, visible, readout) =
            run_cull(&gpu, &spec, &bounds, &view_proj, None, false);
        assert!(
            candidates.compact_batches.is_empty(),
            "all-single-instance list must skip cs_compact completely"
        );
        assert_eq!(readout.visible, 50, "stats visible count");
        assert_eq!(readout.occluded, 0, "stats occluded count");
        for (batch, arg) in args.iter().enumerate() {
            let expected_count = u32::from(batch % 2 == 0);
            assert_eq!(arg[1], expected_count, "batch {batch} instance_count");
            if expected_count == 1 {
                let slot = arg[4] as usize;
                assert_eq!(visible[slot], batch as u32, "batch {batch} visible part");
            }
        }
    }

    #[test]
    fn mixed_single_and_multi_instance_batches_preserve_order_and_counts() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let view_proj = crate::depth::orthographic(10.0, 10.0, 0.1, 100.0);
        let inside = Aabb {
            min: Vec3::new(-1.0, -1.0, -5.0),
            max: Vec3::new(1.0, 1.0, -3.0),
        };
        let outside = Aabb {
            min: Vec3::new(50.0, 50.0, -5.0),
            max: Vec3::new(52.0, 52.0, -3.0),
        };
        // Parts 0..200: visible when (id % 3 != 0) except batch 3 (all culled).
        let mut bounds: Vec<Aabb> = (0..200u32)
            .map(|id| if id % 3 != 0 { inside } else { outside })
            .collect();
        for b in &mut bounds[170..180] {
            *b = outside;
        }
        // Batch 0: single visible (part 1)
        // Batch 1: multi (150 instances spanning 3 64-lane chunks: parts 10..160)
        // Batch 2: single culled (part 0)
        // Batch 3: multi all-culled (parts 170..180)
        // Batch 4: single visible (part 2)
        // Batch 5: multi (10 instances: parts 185..195)
        let b1: Vec<u32> = (10..160).collect();
        let b3: Vec<u32> = (170..180).collect();
        let b5: Vec<u32> = (185..195).collect();
        let spec: Vec<&[u32]> = vec![&[1], &b1, &[0], &b3, &[2], &b5];

        let (candidates, args, visible, readout) =
            run_cull(&gpu, &spec, &bounds, &view_proj, None, false);
        assert_eq!(candidates.compact_batches, vec![1, 3, 5]);

        let frustum = Frustum::new(&view_proj);
        let mut total_expected = 0u32;
        for (batch_idx, (ids, arg)) in spec.iter().zip(&args).enumerate() {
            let expected: Vec<u32> = ids
                .iter()
                .copied()
                .filter(|&id| frustum.intersects(&bounds[id as usize]))
                .collect();
            total_expected += expected.len() as u32;
            assert_eq!(
                arg[1] as usize,
                expected.len(),
                "batch {batch_idx} instance_count"
            );
            let first = arg[4] as usize;
            let actual = &visible[first..first + arg[1] as usize];
            assert_eq!(
                actual,
                expected.as_slice(),
                "batch {batch_idx} visible order"
            );
        }
        assert_eq!(readout.visible, total_expected, "stats visible count");
        assert_eq!(readout.occluded, 0, "stats occluded count");
    }

    #[test]
    fn occluded_cull_handles_singleton_and_mixed_batches_with_exact_stats() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let view_proj = crate::depth::orthographic(10.0, 10.0, 0.1, 100.0);
        // Occluder wall across the whole view at z = -10.
        let wall_clip = view_proj * glam::Vec4::new(0.0, 0.0, -10.0, 1.0);
        let wall_depth = wall_clip.z / wall_clip.w;
        let pyramid = make_flat_pyramid(&gpu, wall_depth);
        let occluders = || Occluders {
            pyramid: &pyramid,
            region: [4, 4],
            levels: 3,
        };

        let in_front = Aabb {
            min: Vec3::new(-1.0, -1.0, -5.0),
            max: Vec3::new(1.0, 1.0, -3.0),
        };
        let behind = Aabb {
            min: Vec3::new(-1.0, -1.0, -25.0),
            max: Vec3::new(1.0, 1.0, -23.0),
        };
        let outside = Aabb {
            min: Vec3::new(50.0, 50.0, -5.0),
            max: Vec3::new(52.0, 52.0, -3.0),
        };

        // Case 1: all-singleton batches spanning > 1 workgroup (90 parts:
        // 30 visible, 30 occluded, 30 outside frustum).
        let bounds: Vec<Aabb> = (0..90u32)
            .map(|i| match i % 3 {
                0 => in_front,
                1 => behind,
                _ => outside,
            })
            .collect();
        let single_ids: Vec<[u32; 1]> = (0..90u32).map(|i| [i]).collect();
        let spec: Vec<&[u32]> = single_ids.iter().map(|s| s.as_slice()).collect();

        let (candidates, args, visible, readout) =
            run_cull(&gpu, &spec, &bounds, &view_proj, Some(occluders()), true);
        assert!(candidates.compact_batches.is_empty());
        assert_eq!(readout.visible, 30, "singleton occluded visible stats");
        assert_eq!(readout.occluded, 30, "singleton occluded hidden stats");
        // On the first frame (`shown_marked == false`), all 60 in-frustum parts
        // are selected as occluders, and `cs_sum_stats` preserves `stats[2]`.
        assert_eq!(readout.occluders, 60, "occluder selection stats preserved");
        for (batch, arg) in args.iter().enumerate() {
            let expected = u32::from(batch % 3 == 0);
            assert_eq!(arg[1], expected, "singleton batch {batch} instance_count");
            if expected == 1 {
                assert_eq!(visible[arg[4] as usize], batch as u32);
            }
        }

        // Case 2: mixed singleton + multi-instance batches with visible,
        // occluded, and outside-frustum parts.
        let mixed_bounds: Vec<Aabb> = (0..180u32)
            .map(|i| match i % 3 {
                0 => in_front,
                1 => behind,
                _ => outside,
            })
            .collect();
        let m1: Vec<u32> = (10..150).collect();
        let m3: Vec<u32> = (155..175).collect();
        let mixed_spec: Vec<&[u32]> = vec![&[0], &[1], &[2], &m1, &[3], &m3];

        let (candidates, args, visible, readout) = run_cull(
            &gpu,
            &mixed_spec,
            &mixed_bounds,
            &view_proj,
            Some(occluders()),
            true,
        );
        assert_eq!(candidates.compact_batches, vec![3, 5]);
        let mut expected_vis = 0u32;
        let mut expected_occ = 0u32;
        for (batch_idx, (ids, arg)) in mixed_spec.iter().zip(&args).enumerate() {
            let kept: Vec<u32> = ids.iter().copied().filter(|&id| id % 3 == 0).collect();
            let occ = ids.iter().filter(|&&id| id % 3 == 1).count() as u32;
            expected_vis += kept.len() as u32;
            expected_occ += occ;
            assert_eq!(
                arg[1] as usize,
                kept.len(),
                "mixed batch {batch_idx} instance_count"
            );
            let first = arg[4] as usize;
            assert_eq!(
                &visible[first..first + arg[1] as usize],
                kept.as_slice(),
                "mixed batch {batch_idx} visible order"
            );
        }
        assert_eq!(readout.visible, expected_vis, "mixed occluded visible");
        assert_eq!(readout.occluded, expected_occ, "mixed occluded hidden");
        assert_eq!(
            readout.occluders,
            expected_vis + expected_occ,
            "mixed occluder count preserved"
        );
    }
}
