//! Per-copy selection of scatter runs (#10017, `scatter_select.wgsl`).
//!
//! With compute and indirect draws, every scatter run a world view may see
//! (and, with a selection of its own, every one a backdrop view may see)
//! (a scatter node's copies and its parts by level of detail, `ScatterRun`)
//! is selected copy by copy each view pass: within its patch's fade and past
//! its near cut, kept by its thinning (and scaled up so its ground stays as
//! covered), at the level its distance or size reaches, crossfading over a level's
//! band, inside the frustum. The parts of every run that share a mesh,
//! material and pipeline draw the copies chosen for them with one indirect
//! draw, so the draws follow the distinct meshes, not the tiles; the world's
//! shadow layers draw a second list that skips the frustum and takes the
//! copies within the sun cascades' reach or inside a fixed layer, each once,
//! as the run's casters say by the shadow texels it covers. The CPU lists then see no scatter run of the
//! world layer, so a run costs the CPU nothing a frame however many copies
//! it holds, and copies past reach, outside the view or thinned away cost
//! the GPU no vertex work. Without compute, runs draw directly at level 0
//! (`Parts::selecting` false) and the readout says why.
//!
//! A draw holds its copies in a fixed order: its level parts in the order
//! they were gathered, each part's copies in their run's order. The pass
//! decides every copy, counts each chunk's copies in each list, sums them
//! over each run and then over each draw's parts, and writes each copy where
//! those sums place it. Two copies that meet a sample at one depth so
//! resolve the same way every frame and every run.

use std::collections::HashMap;

use glam::{Mat4, Vec3};

use crate::batch::Frustum;
use crate::batch::Pass;
use crate::camera::CameraMatrices;
use crate::frame::ViewLayer;
use crate::mesh_pool::MeshPool;
use crate::occlusion::Occluders;
use crate::readback::CounterReadback;
use crate::shaders::Features;
use crate::shadows::CopyReach;
use crate::sun_squares::SQUARES;
use crate::tables::{GpuMesh, MeshRef};
use crate::tables::{PartId, Tables};
use crate::timing::{GpuPassTiming, PassTimer};
use crate::Gpu;

const WORKGROUP: u32 = 64;
const PASS: &str = "scatter-select";
const BACKDROP_PASS: &str = "backdrop-scatter-select";
/// The fixed shadow layers' spheres `Params` holds; more widen the eye's
/// reach to take them in.
const SPHERES: usize = 16;
/// `Params`: six planes, the eye, the counts, the spheres, the view's
/// matrix, the occluders, where the scratch's regions start, the spheres'
/// texels, the cascades' ends and texels, the measure and the camera's
/// direction.
const PARAMS_BYTES: u64 =
    6 * 16 + 16 + 16 + SPHERES as u64 * 16 + 64 + 16 + 16 + SPHERES as u64 * 16 + 5 * 16 + 2 * 16;
/// `Run`: eleven vectors.
const RUN_FLOATS: usize = 44;
/// `wgpu::util::DrawIndexedIndirectArgs`.
pub(crate) const ARGS_BYTES: u64 = 20;
const STATS: usize = 9;
/// Workgroups a dispatch row holds (the limit on a dimension).
const ROW_CHUNKS: u32 = 65_535;
/// The lists a copy may enter: the camera's levels, then the shadows'.
const LISTS: u32 = 8;
/// The storage buffers the busiest kernel binds, the pyramid among them.
const STORAGE_BUFFERS: u32 = 7;
/// The most parts an entry can name (20 bits).
const MAX_PART: u32 = 1 << 20;

/// One draw of the selection: the parts sharing a mesh, material and
/// pipeline (`part` one of them, for those), its arguments in the camera's
/// and the shadows' lists, and where its entries start in the selection's
/// region of the instance buffer (in entries, two words each).
#[derive(Clone)]
pub(crate) struct SelectedDraw {
    pub part: PartId,
    pub camera: u32,
    pub shadow: u32,
    /// Its parts' copies may cast, and may show in the camera's view: a
    /// caster's only cast.
    pub casts: bool,
    pub shows: bool,
    camera_entries: u32,
    shadow_entries: u32,
    /// Its mesh, and its index range there; once pooled
    /// (`MeshPool`), the range in the pool and the mesh's base vertex.
    mesh: MeshRef,
    first_index: u32,
    index_count: u32,
    base_vertex: u32,
    pub pooled: bool,
    /// What draws of one command share: pass, features and material.
    merge: (Pass, Features, (u32, usize)),
    /// Its run: the draws after it in the same run, pooled, draw in one
    /// multi-draw with it.
    pub run: u32,
}

/// The selection of the last world (or backdrop) view pass, for diagnostics.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScatterSelectionReadout {
    /// The last world view selected its scatter runs on the GPU.
    pub enabled: bool,
    /// Why this device cannot; `None` while it can.
    pub refused: Option<String>,
    /// Runs, parts and draws selected, and the copies they hold.
    pub runs: u32,
    pub parts: u32,
    pub draws: u32,
    pub copies: u32,
    /// The commands the camera's draws take (a run sharing pass, features
    /// and material is one multi-draw), and the bytes of the mesh pool they
    /// draw from.
    pub commands: u32,
    pub pool_bytes: u64,
    /// From the last read-back pass: copies tested, drawn for the camera
    /// (a crossfading copy twice), drawn for the shadows, thinned away,
    /// outside the frustum and inside it but hidden behind the view's
    /// opaque depth (`occlusion.rs`), and the camera's draws at levels 1
    /// to 3.
    pub tested: u32,
    pub drawn: u32,
    pub shadow: u32,
    pub thinned: u32,
    pub outside: u32,
    pub occluded: u32,
    pub levels: [u32; 3],
    /// Copies left undrawn because they would pass the device's storage
    /// binding limit: refused their rows, or past the selection's entries.
    pub over_limit: u64,
}

/// What a projection makes of a size (`rusty::types::shown_share`): half its
/// y scale, the share of the view's height a metre fills a metre away, and 1
/// for a perspective or 0 for a parallel one.
pub(crate) fn view_measure(projection: &Mat4) -> [f32; 2] {
    let perspective = f32::from(u8::from(projection.z_axis.w != 0.0));
    [0.5 * projection.y_axis.y.abs(), perspective]
}

/// The selection's kernels, in the order they run (`scatter_select.wgsl`).
const KERNELS: [&str; 4] = ["cs_select", "cs_scan_runs", "cs_place", "cs_write"];

/// A binding of a kernel's layout.
#[derive(Clone, Copy)]
enum Binding {
    Uniform,
    Read,
    Write,
    Pyramid,
}

/// Each kernel's bindings (`scatter_select.wgsl`).
const KERNEL_BINDINGS: [&[(u32, Binding)]; 4] = [
    &[
        (0, Binding::Uniform),
        (1, Binding::Read),
        (2, Binding::Read),
        (3, Binding::Read),
        (4, Binding::Read),
        (8, Binding::Write),
        (9, Binding::Pyramid),
        (10, Binding::Write),
    ],
    &[
        (0, Binding::Uniform),
        (3, Binding::Read),
        (10, Binding::Write),
    ],
    &[
        (0, Binding::Uniform),
        (6, Binding::Write),
        (10, Binding::Write),
        (11, Binding::Read),
    ],
    &[
        (0, Binding::Uniform),
        (3, Binding::Read),
        (4, Binding::Read),
        (5, Binding::Read),
        (6, Binding::Write),
        (7, Binding::Write),
        (10, Binding::Write),
    ],
];

pub(crate) struct ScatterSelect {
    pipelines: Option<[wgpu::ComputePipeline; 4]>,
    refused: Option<String>,
    layouts: [wgpu::BindGroupLayout; 4],
    params: wgpu::Buffer,
    runs: wgpu::Buffer,
    chunks: wgpu::Buffer,
    level_parts: wgpu::Buffer,
    /// For each draw's arguments, its level parts in order
    /// (`scatter_select.wgsl` `draw_parts`).
    draw_parts: wgpu::Buffer,
    /// The pass's working words: decisions, then the chunks', runs' and
    /// level parts' counts and starts.
    scratch: wgpu::Buffer,
    /// Where `scratch`'s regions start: chunks, runs, level parts; and the
    /// bytes it uses (bound, not the whole buffer, so the binding stays
    /// within the selection's budget).
    scratch_regions: [u32; 3],
    scratch_bytes: u64,
    pub args: wgpu::Buffer,
    stats: wgpu::Buffer,
    stats_readback: CounterReadback,
    /// Bound in place of a view's occluder pyramid when it has none.
    no_occluders: wgpu::Buffer,
    timer: Option<PassTimer>,
    /// The draws, in order (by features, mesh and material).
    pub draws: Vec<SelectedDraw>,
    part_count: u32,
    chunk_count: u32,
    run_count: u32,
    copy_count: u32,
    /// Workgroups of `cs_place`: the draws' arguments, the camera's and
    /// the shadows'.
    draw_slots: u32,
    /// Entries the region holds: each part's copies, once a list.
    pub entries: u32,
    /// Copies of runs left out because their entries would pass the
    /// binding limit.
    over_budget: u64,
    enabled: bool,
    values: [u32; STATS],
    casts_windy: bool,
    casts_timed: bool,
    commands: u32,
    pool_bytes: u64,
    last_eye: Option<Vec3>,
    eye_moved: bool,
    /// The view layer whose runs it selects.
    layer: ViewLayer,
}

impl ScatterSelect {
    /// The selection of the runs `layer` (World or Backdrop) draws.
    pub fn new(gpu: &Gpu, shader: wgpu::ShaderModule, layer: ViewLayer) -> Self {
        let device = &gpu.device;
        let layouts = KERNEL_BINDINGS.map(|bindings| {
            let entries: Vec<_> = bindings
                .iter()
                .map(|&(binding, kind)| wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: match kind {
                        Binding::Uniform => wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        Binding::Read | Binding::Write => wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage {
                                read_only: matches!(kind, Binding::Read),
                            },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        Binding::Pyramid => crate::occlusion::pyramid_entry(binding).ty,
                    },
                    count: None,
                })
                .collect();
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("render-wgpu scatter select"),
                entries: &entries,
            })
        });
        // `run_lanes`, the largest of the kernels' workgroup arrays.
        let mut refused = gpu.compute_refusal([WORKGROUP, 1, 1], WORKGROUP * 32);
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
        if refused.is_none()
            && device.limits().max_storage_buffers_per_shader_stage < STORAGE_BUFFERS
        {
            refused = Some(format!(
                "the device binds fewer than {STORAGE_BUFFERS} storage buffers to a compute stage"
            ));
        }
        let pipelines = refused.is_none().then(|| {
            std::array::from_fn(|kernel| {
                let pipeline_layout =
                    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some("render-wgpu scatter select"),
                        bind_group_layouts: &[Some(&layouts[kernel])],
                        immediate_size: 0,
                    });
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(KERNELS[kernel]),
                    layout: Some(&pipeline_layout),
                    module: &shader,
                    entry_point: Some(KERNELS[kernel]),
                    compilation_options: Default::default(),
                    cache: None,
                })
            })
        });
        let storage_buffer = |label, size: u64, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size.max(16),
                usage,
                mapped_at_creation: false,
            })
        };
        let storage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        Self {
            pipelines,
            refused,
            layouts,
            params: storage_buffer(
                "render-wgpu scatter select params",
                PARAMS_BYTES,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
            runs: storage_buffer("render-wgpu scatter select runs", 0, storage),
            chunks: storage_buffer("render-wgpu scatter select chunks", 0, storage),
            level_parts: storage_buffer("render-wgpu scatter select parts", 0, storage),
            draw_parts: storage_buffer("render-wgpu scatter select draw parts", 0, storage),
            scratch: storage_buffer(
                "render-wgpu scatter select scratch",
                0,
                wgpu::BufferUsages::STORAGE,
            ),
            scratch_regions: [0; 3],
            scratch_bytes: 0,
            args: storage_buffer(
                "render-wgpu scatter select draws",
                0,
                storage | wgpu::BufferUsages::INDIRECT,
            ),
            stats: storage_buffer(
                "render-wgpu scatter select stats",
                (STATS * 4) as u64,
                storage | wgpu::BufferUsages::COPY_SRC,
            ),
            stats_readback: CounterReadback::new(
                device,
                "render-wgpu scatter select stats readback",
                STATS,
            ),
            no_occluders: crate::occlusion::no_pyramid(
                device,
                "render-wgpu scatter select no occluders",
            ),
            timer: PassTimer::new(
                gpu,
                if layer == ViewLayer::Backdrop {
                    BACKDROP_PASS
                } else {
                    PASS
                },
            ),
            layer,
            draws: Vec::new(),
            part_count: 0,
            casts_windy: false,
            casts_timed: false,
            commands: 0,
            pool_bytes: 0,
            last_eye: None,
            eye_moved: false,
            chunk_count: 0,
            run_count: 0,
            copy_count: 0,
            draw_slots: 0,
            entries: 0,
            over_budget: 0,
            enabled: false,
            values: [0; STATS],
        }
    }

    pub fn available(&self) -> bool {
        self.pipelines.is_some()
    }

    /// Place the draws' meshes in `pool` (each its part's, by `mesh_of`) and
    /// number their runs: a run of draws sharing pass, features and
    /// material, all pooled, is one command. After [`Self::build`], between
    /// the pool's `begin` and `finish`, which every selection shares.
    pub fn pool_meshes<'a>(
        &mut self,
        gpu: &Gpu,
        pool: &mut MeshPool,
        mesh_of: impl Fn(PartId) -> Option<&'a GpuMesh>,
    ) {
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("render-wgpu scatter mesh pool"),
            });
        for draw in &mut self.draws {
            let placed =
                mesh_of(draw.part).and_then(|mesh| pool.place(gpu, &mut encoder, &draw.mesh, mesh));
            draw.pooled = placed.is_some();
            if let Some((base_vertex, first_index)) = placed {
                draw.base_vertex = base_vertex;
                draw.first_index += first_index;
            }
        }
        gpu.queue.submit([encoder.finish()]);
        let mut run = 0;
        let mut commands = 0;
        let mut previous: Option<(Pass, Features, (u32, usize))> = None;
        for draw in &mut self.draws {
            if !draw.pooled || previous != Some(draw.merge) {
                run += 1;
                commands += u32::from(draw.shows);
            }
            previous = draw.pooled.then_some(draw.merge);
            draw.run = run;
        }
        self.commands = commands;
        self.pool_bytes = pool.bytes();
    }

    /// A draw of the selection casts shadows.
    pub fn casts(&self) -> bool {
        self.draws.iter().any(|draw| draw.casts)
    }

    /// A casting draw's shadow changes with presentation time: a product's
    /// caster or displace stage, or the wind while it blows. Its shadows
    /// redraw as time moves.
    pub fn casts_moving(&self, wind_blows: bool) -> bool {
        self.casts_timed || (self.casts_windy && wind_blows)
    }

    /// The last pass selected from another eye than the one before: the
    /// shadows' list (levels, thinning and fades by distance) may differ.
    pub fn eye_moved(&self) -> bool {
        self.eye_moved
    }

    /// Gather its layer's runs and their parts again: after a regroup,
    /// or a run made, changed or removed. Their entries take at most
    /// `budget`; the runs made last are left out past it.
    pub fn build(&mut self, gpu: &Gpu, tables: &Tables, budget: u64) {
        let parts = &tables.parts;
        let live = |id: PartId| {
            let state = &parts.state[id as usize];
            state.shown && ViewLayer::of(state.layer) == self.layer && !state.class.blend
        };
        let mut handles: Vec<_> = tables.scatter_runs.keys().copied().collect();
        handles.sort_unstable();
        let mut runs: Vec<f32> = Vec::new();
        let mut chunks: Vec<u32> = Vec::new();
        // Each level part's id, draw, run and level, and whether the camera's
        // and the shadows' lists take it; the draws by what they share.
        let mut level_parts: Vec<([u32; 4], [bool; 2])> = Vec::new();
        let mut shared: HashMap<(Features, crate::batch::Pass, u32, bool, bool), u32> =
            HashMap::new();
        let mut draws: Vec<SelectedDraw> = Vec::new();
        let mut copies = 0u32;
        let mut run_count = 0u32;
        let mut part_count = 0u32;
        let mut used = 0u64;
        let mut over_budget = 0u64;
        let mut chunk_count = 0u32;
        for handle in handles {
            let run = &tables.scatter_runs[&handle];
            if !live(run.part) || run.copies.count == 0 {
                continue;
            }
            // Each live level part's copies take at most two entries: the
            // camera's, and the shadows' when it casts for a casting run.
            let casters = (run.casters.iter()).map(|(_, ids)| ids);
            let parts_drawn = (run.levels.iter().take(4))
                .chain(casters.take(4))
                .flatten()
                .filter(|id| live(**id) && **id < MAX_PART)
                .count() as u64;
            // And its words of the scratch, two to an entry: a decision a
            // copy, a count a list for each chunk and the run, two starts a
            // level part.
            let run_chunks = u64::from(run.copies.count.div_ceil(WORKGROUP));
            let scratch_words =
                u64::from(run.copies.count) + u64::from(LISTS) * (run_chunks + 1) + 2 * parts_drawn;
            let cost = 2 * parts_drawn * u64::from(run.copies.count) + scratch_words.div_ceil(2);
            if used + cost > budget {
                over_budget += u64::from(run.copies.count);
                continue;
            }
            used += cost;
            // The levels, then the casters: a run without any casts as its
            // levels.
            let as_levels = run.casts && run.casters.is_empty();
            let mut first = [[0u32; 4]; 2];
            let mut count = [[0u32; 4]; 2];
            let levels = (run.levels.iter().take(4).enumerate())
                .map(|(level, ids)| (0, level, ids, [true, as_levels]));
            let casters = (run.casters.iter().take(4).enumerate())
                .map(|(caster, (_, ids))| (1, caster, ids, [false, run.casts]));
            for (table, level, ids, lists) in levels.chain(casters) {
                first[table][level] = level_parts.len() as u32;
                for &id in ids.iter().filter(|id| live(**id) && **id < MAX_PART) {
                    let state = &parts.state[id as usize];
                    let casts =
                        lists[1] && crate::batch::copies_may_cast(state.class, state.casts_shadows);
                    let draw = *shared
                        .entry((
                            state.class.features,
                            crate::batch::Pass::of(state.class, state.mirrored),
                            state.key,
                            casts,
                            lists[0],
                        ))
                        .or_insert_with(|| {
                            let meta = parts.meta[id as usize].as_ref().expect("a live part");
                            draws.push(SelectedDraw {
                                part: id,
                                camera: 0,
                                shadow: 0,
                                casts,
                                shows: lists[0],
                                camera_entries: 0,
                                shadow_entries: 0,
                                mesh: meta.mesh.clone(),
                                first_index: meta.first_index,
                                index_count: meta.index_count,
                                base_vertex: 0,
                                pooled: false,
                                merge: (
                                    Pass::of(state.class, state.mirrored),
                                    state.class.features,
                                    meta.material.bound(),
                                ),
                                run: 0,
                            });
                            draws.len() as u32 - 1
                        });
                    // A copy enters a part's list at most once: the draw
                    // holds up to its parts' copies (counted here).
                    let selected = &mut draws[draw as usize];
                    selected.camera_entries += run.copies.count * u32::from(lists[0]);
                    selected.shadow_entries += run.copies.count * u32::from(lists[1]);
                    level_parts.push(([id, draw, run_count, level as u32], lists));
                    count[table][level] += 1;
                    part_count += 1;
                }
            }
            let levels = run.levels.len().min(4);
            let mut starts = [0.0f32; 4];
            for (level, start) in run.starts.iter().take(4).enumerate() {
                starts[level] = *start;
            }
            let mut thin_distance = [0.0f32; 4];
            let mut thin_share = [1.0f32; 4];
            for (index, [distance, share]) in run.thinning.iter().take(4).enumerate() {
                thin_distance[index] = *distance;
                thin_share[index] = *share;
            }
            let mut caster_texels = [run.size_band.max(0.0), 0.0, 0.0, 0.0];
            for (caster, (texels, _)) in run.casters.iter().enumerate().take(4).skip(1) {
                caster_texels[caster] = *texels;
            }
            let index = run_count;
            run_count += 1;
            runs.extend_from_slice(&[
                f32::from_bits(run.copies.first),
                f32::from_bits(run.copies.count),
                f32::from_bits(run.part),
                f32::from_bits(levels as u32),
            ]);
            runs.extend_from_slice(&starts);
            runs.extend_from_slice(&[
                run.band,
                run.max_scale.max(1.0),
                run.radius,
                run.thinning.len().min(4) as f32,
            ]);
            runs.extend_from_slice(&thin_distance);
            runs.extend_from_slice(&thin_share);
            runs.extend(first[0].map(f32::from_bits));
            runs.extend(count[0].map(f32::from_bits));
            let cast_as = match run.casters.len().min(4) {
                _ if !run.casts => 0,
                casters => 1 + casters as u32,
            };
            runs.extend_from_slice(&[
                f32::from_bits(cast_as),
                f32::from_bits(u32::from(run.last_mesh_level)),
                f32::from_bits(chunk_count),
                f32::from_bits(copies),
            ]);
            let casts = usize::from(!as_levels);
            runs.extend(first[casts].map(f32::from_bits));
            runs.extend(count[casts].map(f32::from_bits));
            runs.extend_from_slice(&caster_texels);
            for first in (0..run.copies.count).step_by(WORKGROUP as usize) {
                chunks.extend_from_slice(&[index, first]);
                chunk_count += 1;
            }
            copies += run.copies.count;
        }
        debug_assert_eq!(runs.len(), run_count as usize * RUN_FLOATS);
        // Draw order: by features, then mesh and material, so pipelines and
        // bindings change least; the camera's arguments first, then the
        // shadows', and each draw's entries after the last's.
        let mut order: Vec<u32> = (0..draws.len() as u32).collect();
        // By pass, features and material, so a run of draws sharing them
        // draws as one command from the mesh pool.
        order.sort_by_key(|&draw| {
            let selected = &draws[draw as usize];
            let state = &parts.state[selected.part as usize];
            (selected.merge, state.key, selected.first_index)
        });
        let draw_count = draws.len() as u32;
        let mut entries = 0u32;
        let mut slots = vec![0u32; draws.len()];
        let mut ordered = Vec::with_capacity(draws.len());
        for (slot, &draw) in order.iter().enumerate() {
            let mut selected = draws[draw as usize].clone();
            let capacity = [selected.camera_entries, selected.shadow_entries];
            selected.camera = slot as u32;
            selected.shadow = draw_count + slot as u32;
            selected.camera_entries = entries;
            selected.shadow_entries = entries + capacity[0];
            entries += capacity[0] + capacity[1];
            debug_assert!(u64::from(entries) <= used);
            slots[draw as usize] = slot as u32;
            ordered.push(selected);
        }
        // Each draw's level parts in the order they were gathered: its
        // run's total in the list (camera or shadow, at the part's level)
        // and the part's first entry there, in the scratch's regions.
        let mut by_draw: Vec<Vec<[u32; 2]>> = vec![Vec::new(); 2 * draws.len()];
        for (index, &([_, draw, run, level], [shows, casts])) in level_parts.iter().enumerate() {
            let slot = slots[draw as usize];
            let index = index as u32;
            if shows {
                by_draw[slot as usize].push([run * LISTS + level, 2 * index]);
            }
            if casts {
                by_draw[(draw_count + slot) as usize]
                    .push([run * LISTS + 4 + level, 2 * index + 1]);
            }
        }
        let mut draw_parts: Vec<u32> = Vec::with_capacity(by_draw.len() + 1);
        let mut listed = 0u32;
        for list in &by_draw {
            draw_parts.push(listed);
            listed += list.len() as u32;
        }
        draw_parts.push(listed);
        draw_parts.extend(by_draw.iter().flatten().flatten());
        let level_part_count = level_parts.len() as u32;
        let level_parts: Vec<u32> = level_parts
            .iter()
            .flat_map(|&([part, draw, _, _], _)| {
                let slot = slots[draw as usize];
                [part, slot, draw_count + slot, 0]
            })
            .collect();
        let upload = |buffer: &mut wgpu::Buffer, label, bytes: &[u8], usage| {
            if bytes.len() as u64 > buffer.size() {
                *buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size: (bytes.len() as u64).next_power_of_two(),
                    usage,
                    mapped_at_creation: false,
                });
            }
            if !bytes.is_empty() {
                gpu.queue.write_buffer(buffer, 0, bytes);
            }
        };
        let storage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        upload(
            &mut self.runs,
            "render-wgpu scatter select runs",
            bytemuck::cast_slice(&runs),
            storage,
        );
        upload(
            &mut self.chunks,
            "render-wgpu scatter select chunks",
            bytemuck::cast_slice(&chunks),
            storage,
        );
        upload(
            &mut self.level_parts,
            "render-wgpu scatter select parts",
            bytemuck::cast_slice(&level_parts),
            storage,
        );
        upload(
            &mut self.draw_parts,
            "render-wgpu scatter select draw parts",
            bytemuck::cast_slice(&draw_parts),
            storage,
        );
        let chunk_starts = copies;
        let run_totals = chunk_starts + LISTS * chunk_count;
        let part_starts = run_totals + LISTS * run_count;
        let scratch_bytes = u64::from(part_starts + 2 * level_part_count) * 4;
        if scratch_bytes > self.scratch.size() {
            self.scratch = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("render-wgpu scatter select scratch"),
                size: scratch_bytes.next_power_of_two(),
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            });
        }
        self.scratch_regions = [chunk_starts, run_totals, part_starts];
        self.scratch_bytes = scratch_bytes;
        let args_bytes = ordered.len() as u64 * 2 * ARGS_BYTES;
        if args_bytes > self.args.size() {
            self.args = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("render-wgpu scatter select draws"),
                size: args_bytes.next_power_of_two(),
                usage: storage | wgpu::BufferUsages::INDIRECT,
                mapped_at_creation: false,
            });
        }
        let caster = |draw: &SelectedDraw| parts.state[draw.part as usize].class.features.caster();
        self.casts_windy = ordered
            .iter()
            .any(|draw| draw.casts && caster(draw).contains(Features::WIND));
        // As the CPU lists' casters: a product caster or displace stage may
        // read presentation time.
        self.casts_timed = ordered.iter().any(|draw| {
            let caster = caster(draw);
            draw.casts
                && (caster.product() != 0 || caster.without(Features::WIND).moves_with_time())
        });
        self.draws = ordered;
        self.part_count = part_count;
        debug_assert_eq!(chunk_count as usize, chunks.len() / 2);
        self.chunk_count = chunk_count;
        self.run_count = run_count;
        self.draw_slots = 2 * draw_count;
        self.copy_count = copies;
        self.entries = entries;
        self.over_budget = over_budget;
    }

    /// Select the runs for a view pass from `eye` through `view_proj`: its
    /// draws' arguments reset (their entries at `base` in `instances`), the
    /// copies chosen into them (none hidden behind `occluders`, when the
    /// view has them), and the shadows' list of the copies the world's
    /// shadow layers reach (`reaches`, none without shadows).
    #[allow(
        clippy::too_many_arguments,
        reason = "one dispatch over the frame's buffers"
    )]
    pub fn encode(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        buffers: [&wgpu::Buffer; 3],
        base: u32,
        camera: &CameraMatrices,
        reaches: Vec<CopyReach>,
        occluders: Option<Occluders<'_>>,
    ) {
        self.collect(gpu);
        if let Some(timer) = &mut self.timer {
            timer.collect(gpu);
        }
        let Some(pipelines) = &self.pipelines else {
            return;
        };
        let (view_proj, eye) = (&camera.view_proj, camera.eye);
        self.enabled = true;
        self.eye_moved = self.last_eye != Some(eye);
        self.last_eye = Some(eye);
        if self.draws.is_empty() {
            return;
        }
        let [parts, copies, instances] = buffers;
        // The arguments start empty every pass.
        let mut args = vec![0u8; self.draws.len() * 2 * ARGS_BYTES as usize];
        for draw in &self.draws {
            for (slot, entries) in [
                (draw.camera, draw.camera_entries),
                (draw.shadow, draw.shadow_entries),
            ] {
                let at = slot as usize * ARGS_BYTES as usize;
                args[at..at + ARGS_BYTES as usize].copy_from_slice(
                    wgpu::util::DrawIndexedIndirectArgs {
                        index_count: draw.index_count,
                        instance_count: 0,
                        first_index: draw.first_index,
                        base_vertex: draw.base_vertex as i32,
                        first_instance: base + entries,
                    }
                    .as_bytes(),
                );
            }
        }
        gpu.queue.write_buffer(&self.args, 0, &args);
        let mut params = Vec::with_capacity(PARAMS_BYTES as usize);
        for plane in Frustum::view(view_proj).planes() {
            // In metres, as the copies' reach is.
            let plane = *plane / plane.truncate().length();
            params.extend_from_slice(bytemuck::cast_slice(&plane.to_array()));
        }
        // The cascades' reach of the eye, and each fixed layer's sphere
        // once, nearest first; past `SPHERES`, the eye's reach grows to
        // take the rest in.
        let mut reach = 0.0f32;
        let mut spheres: Vec<(Vec3, f32, [f32; 2])> = Vec::new();
        // Of several suns, a cascade's farthest end and finest texels.
        let mut cascades = [[0.0f32; 4]; SQUARES];
        let mut ends_about = false;
        for layer in reaches {
            match layer {
                CopyReach::Camera {
                    distance,
                    cascade,
                    end,
                    about,
                    texels,
                } => {
                    reach = reach.max(distance);
                    ends_about |= about;
                    let held = &mut cascades[cascade as usize];
                    held[0] = held[0].max(end);
                    held[1] = held[1].max(texels);
                }
                CopyReach::Sphere {
                    centre,
                    radius,
                    texels,
                    spreads,
                } => {
                    let held =
                        (spheres.iter_mut()).find(|held| held.0 == centre && held.1 == radius);
                    match held {
                        Some(held) => held.2[0] = held.2[0].max(texels),
                        None => {
                            spheres.push((centre, radius, [texels, f32::from(u8::from(spreads))]));
                        }
                    }
                }
            }
        }
        // What there is no cascade for is as the last one.
        for cascade in 1..SQUARES {
            if cascades[cascade][1] == 0.0 {
                cascades[cascade] = cascades[cascade - 1];
            }
        }
        spheres.sort_by(|a, b| (a.0.distance(eye) - a.1).total_cmp(&(b.0.distance(eye) - b.1)));
        for (centre, radius, _) in spheres.drain(SPHERES.min(spheres.len())..) {
            reach = reach.max(centre.distance(eye) + radius);
        }
        params.extend_from_slice(bytemuck::cast_slice(&[eye.x, eye.y, eye.z, reach]));
        for value in [
            self.chunk_count,
            ROW_CHUNKS,
            spheres.len() as u32,
            self.run_count,
        ] {
            params.extend_from_slice(&value.to_le_bytes());
        }
        for index in 0..SPHERES {
            let (centre, radius, _) =
                (spheres.get(index).copied()).unwrap_or((Vec3::ZERO, -1.0, [0.0; 2]));
            params.extend_from_slice(bytemuck::cast_slice(&[
                centre.x, centre.y, centre.z, radius,
            ]));
        }
        params.extend_from_slice(bytemuck::cast_slice(&view_proj.to_cols_array()));
        let (pyramid, region, levels) = match &occluders {
            Some(occluders) => (occluders.pyramid, occluders.region, occluders.levels),
            None => (&self.no_occluders, [0, 0], 0),
        };
        for value in [region[0], region[1], levels, 0] {
            params.extend_from_slice(&value.to_le_bytes());
        }
        for value in self.scratch_regions.into_iter().chain([self.draw_slots]) {
            params.extend_from_slice(&value.to_le_bytes());
        }
        for index in 0..SPHERES {
            let [texels, spreads] = spheres.get(index).map_or([0.0; 2], |sphere| sphere.2);
            params.extend_from_slice(bytemuck::cast_slice(&[texels, spreads, 0.0, 0.0]));
        }
        params.extend_from_slice(bytemuck::cast_slice(&cascades));
        let [height, perspective] = view_measure(&camera.projection);
        // The corner of a perspective's view looks furthest aside.
        let aside = Vec3::new(
            1.0 / camera.projection.x_axis.x,
            1.0 / camera.projection.y_axis.y,
            1.0,
        );
        let deep = if perspective > 0.0 {
            aside.length().recip()
        } else {
            1.0
        };
        let forward = -camera.view.row(2).truncate() * perspective;
        params.extend_from_slice(bytemuck::cast_slice(&[
            [height, perspective, deep, 0.0],
            [
                forward.x,
                forward.y,
                forward.z,
                f32::from(u8::from(ends_about)),
            ],
        ]));
        debug_assert_eq!(params.len() as u64, PARAMS_BYTES);
        gpu.queue.write_buffer(&self.params, 0, &params);
        let resource = |binding: u32| match binding {
            0 => self.params.as_entire_binding(),
            1 => parts.as_entire_binding(),
            2 => copies.as_entire_binding(),
            3 => self.runs.as_entire_binding(),
            4 => self.chunks.as_entire_binding(),
            5 => self.level_parts.as_entire_binding(),
            6 => self.args.as_entire_binding(),
            7 => instances.as_entire_binding(),
            8 => self.stats.as_entire_binding(),
            9 => pyramid.as_entire_binding(),
            10 => wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &self.scratch,
                offset: 0,
                size: std::num::NonZeroU64::new(self.scratch_bytes),
            }),
            _ => self.draw_parts.as_entire_binding(),
        };
        let bind_groups: Vec<_> = (0..KERNELS.len())
            .map(|kernel| {
                let entries: Vec<_> = KERNEL_BINDINGS[kernel]
                    .iter()
                    .map(|&(binding, _)| wgpu::BindGroupEntry {
                        binding,
                        resource: resource(binding),
                    })
                    .collect();
                gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some(KERNELS[kernel]),
                    layout: &self.layouts[kernel],
                    entries: &entries,
                })
            })
            .collect();
        encoder.clear_buffer(&self.stats, 0, None);
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some(PASS),
            timestamp_writes: self.timer.as_ref().and_then(PassTimer::compute_writes),
        });
        // Decide each chunk's copies, sum them over each run, place each
        // draw's parts, then write the copies where those sums put them.
        let workgroups = [
            self.chunk_count,
            self.run_count,
            self.draw_slots,
            self.chunk_count,
        ];
        for (kernel, count) in workgroups.into_iter().enumerate() {
            pass.set_pipeline(&pipelines[kernel]);
            pass.set_bind_group(0, &bind_groups[kernel], &[]);
            pass.dispatch_workgroups(count.min(ROW_CHUNKS), count.div_ceil(ROW_CHUNKS), 1);
        }
        drop(pass);
        if let Some(timer) = &mut self.timer {
            timer.resolve(encoder);
        }
        self.stats_readback.copy(encoder, &self.stats, 0);
    }

    /// After the view's encoder was submitted: read the stats and timing.
    pub fn submitted(&mut self) {
        if !self.enabled || self.draws.is_empty() {
            return;
        }
        if let Some(timer) = &mut self.timer {
            timer.submitted();
        }
        self.stats_readback.submitted();
    }

    fn collect(&mut self, gpu: &Gpu) {
        if let Some(stats) = self.stats_readback.take(&gpu.device) {
            self.values.copy_from_slice(stats);
        }
    }

    /// The byte offset of a draw's arguments.
    pub fn args_offset(draw: u32) -> u64 {
        u64::from(draw) * ARGS_BYTES
    }

    pub fn timing(&self) -> GpuPassTiming {
        self.timer
            .as_ref()
            .map_or_else(|| crate::timing::untimed(PASS), PassTimer::readout)
    }

    /// The readout, with `refused` copies the copy buffer refused rows.
    pub fn readout(&self, refused: u64) -> ScatterSelectionReadout {
        let [tested, drawn, shadow, thinned, outside, one, two, three, occluded] = self.values;
        ScatterSelectionReadout {
            enabled: self.enabled,
            refused: self.refused.clone(),
            runs: self.run_count,
            parts: self.part_count,
            draws: self.draws.len() as u32,
            commands: self.commands,
            pool_bytes: self.pool_bytes,
            copies: self.copy_count,
            tested,
            drawn,
            shadow,
            thinned,
            outside,
            occluded,
            levels: [one, two, three],
            over_limit: self.over_budget + refused,
        }
    }
}
