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
//! draw, so the draws follow the distinct meshes, not the tiles. The CPU lists
//! then see no scatter run of the world layer, so a run costs the CPU nothing
//! a frame however many copies it holds, and copies past reach, outside the
//! view or thinned away cost the GPU no vertex work. Without compute, runs draw
//! directly at level 0 (`Parts::selecting` false) and the readout says why.
//!
//! Each shadow map about to draw copies has lists of its own (`ScatterSelect::
//! cast_into`): of the casting runs whose box stands in its view, the copies
//! inside it that its light reaches, or that shade what a map of the sun's
//! serves from further off, each once, as the run's casters say by the texels
//! of that map it covers. Their entries are in a buffer of their own, so
//! they take no room from what the camera sees; past a binding's limit the runs
//! of the last maps are left out and counted. A light's map that sees no
//! casting run draws no copy (`ShadowMaps::meet_copies`).
//!
//! What is selected is rows (`Rows`): a run as the camera's view or one shadow
//! map takes it. The camera's rows stand until the runs change, gathered
//! nearest first as they do; the maps' are gathered for each pass that draws
//! some. A draw holds its copies in a fixed order: its parts in the order they
//! were gathered, each part's copies in their run's order. The pass decides
//! every row's copies, counts each chunk's copies in each list, sums them over
//! each row and then over each draw's parts, and writes each copy where those
//! sums place it. Two copies that meet
//! a sample at one depth so resolve the same way every frame and every run.

use std::collections::HashMap;

use glam::{Mat4, Vec3, Vec4};
use render_model::RenderHandle;

use crate::arena::{Buffers, Place};
use crate::batch::{copies_may_cast, Frustum, Pass};
use crate::camera::CameraMatrices;
use crate::frame::ViewLayer;
use crate::ids::{IdMap, PartSet};
use crate::occlusion::Occluders;
use crate::readback::CounterReadback;
use crate::shaders::Features;
use crate::shadows::CopyView;
use crate::tables::{Aabb, GpuMesh, PartId, ScatterRun, Tables};
use crate::timing::{GpuPassTiming, PassTimer};
use crate::Gpu;

const WORKGROUP: u32 = 64;
const PASS: &str = "scatter-select";
const BACKDROP_PASS: &str = "backdrop-scatter-select";
/// `Params`: six planes, the eye, the counts, the view's matrix, the occluders,
/// where the scratch's regions start and the measure.
const PARAMS_BYTES: u64 = 6 * 16 + 16 + 16 + 64 + 16 + 16 + 16;
/// `Run`: eleven vectors.
const RUN_FLOATS: usize = 44;
/// `ShadowMap`: six planes, the reach, how copies' shadows fall and onto
/// what, and the texels.
const MAP_FLOATS: usize = 44;
/// `wgpu::util::DrawIndexedIndirectArgs`.
pub(crate) const ARGS_BYTES: u64 = 20;
/// The counters, before the shadow maps'.
const STATS: usize = 8;
/// The shadow maps that count their copies; those past them share the last
/// count.
const COUNTED_MAPS: usize = 64;
/// Workgroups a dispatch row holds (the limit on a dimension).
const ROW_CHUNKS: u32 = 65_535;
/// The lists of a row: what it draws at each level, or as each caster.
const LISTS: u32 = 4;
/// The storage buffers the busiest kernel binds, the pyramid among them.
const STORAGE_BUFFERS: u32 = 8;
/// The most parts an entry can name (20 bits).
const MAX_PART: u32 = 1 << 20;

/// One draw of the selection: the parts sharing a mesh, material and
/// pipeline (`part` one of them, for those), and which of the camera's
/// arguments are its, and which of each shadow map's.
#[derive(Clone)]
pub(crate) struct SelectedDraw {
    pub part: PartId,
    pub camera: u32,
    pub shadow: u32,
    /// Its parts' copies may cast, and may show in the camera's view: a
    /// caster's only cast.
    pub casts: bool,
    pub shows: bool,
    /// Where its mesh lies in the mesh arena (`arena.rs`), if it does, and
    /// its index range and base vertex: in the arena's buffer, or in the
    /// mesh's own.
    pub place: Option<Place>,
    first_index: u32,
    index_count: u32,
    base_vertex: u32,
    /// What draws of one command share: pass, features, material, closed-caster
    /// culling eligibility and the arena's buffers.
    merge: (Pass, Features, (u32, usize), bool, Option<Buffers>),
    /// Its run: the draws after it in the same run, all in one buffer of the
    /// arena, draw in one multi-draw with it.
    pub run: u32,
}

impl SelectedDraw {
    /// The draw of a live `part` and all that share its key, before it has
    /// its place among the others.
    fn of(
        tables: &Tables,
        part: PartId,
        mesh: Option<&GpuMesh>,
        [casts, shows]: [bool; 2],
    ) -> Self {
        let state = &tables.parts.state[part as usize];
        let meta = (tables.parts.meta[part as usize].as_ref()).expect("a live part");
        let place = mesh.and_then(GpuMesh::shared);
        Self {
            part,
            camera: 0,
            shadow: 0,
            casts,
            shows,
            place,
            first_index: meta.first_index + place.map_or(0, |place| place.first_index),
            index_count: meta.index_count,
            base_vertex: place.map_or(0, |place| place.base_vertex),
            merge: (
                Pass::of(state.class, state.mirrored),
                state.class.features,
                meta.material.bound(),
                state.class.closed_caster,
                place.map(Place::buffers),
            ),
            run: 0,
        }
    }
}

/// The selection of the last world (or backdrop) view pass, for diagnostics.
#[derive(Debug, Clone, Default, PartialEq)]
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
    /// The commands the camera's draws take: a run sharing pass, features,
    /// material and a buffer of the mesh arena is one multi-draw.
    pub commands: u32,
    /// From the last read-back pass: copies tested, drawn for the camera
    /// (a crossfading copy twice), thinned away, outside the frustum and
    /// inside it but hidden behind the view's opaque depth (`occlusion.rs`),
    /// and the camera's draws at levels 1 to 3.
    pub tested: u32,
    pub drawn: u32,
    pub thinned: u32,
    pub outside: u32,
    pub occluded: u32,
    pub levels: [u32; 3],
    /// The shadow maps that the last pass to draw copies into any drew, a
    /// light's together and each cascade by itself, and the copies they hold.
    pub shadow: u32,
    pub shadow_maps: Vec<ShadowMapCopies>,
    /// Copies left undrawn because they would pass the device's storage
    /// binding limit: refused their rows, or past the selection's entries.
    pub over_limit: u64,
}

/// The scatter copies a light drew into its shadow maps.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ShadowMapCopies {
    /// Which of a directional light's cascades or squares it is.
    pub cascade: Option<u32>,
    /// Where the light stands, or for a cascade the camera.
    pub at: [f32; 3],
    pub maps: u32,
    pub copies: u32,
}

/// What a projection makes of a size (`rusty::types::shown_share`): half its
/// y scale, the share of the view's height a metre fills a metre away, and 1
/// for a perspective or 0 for a parallel one.
pub(crate) fn view_measure(projection: &Mat4) -> [f32; 2] {
    let perspective = f32::from(u8::from(projection.z_axis.w != 0.0));
    [0.5 * projection.y_axis.y.abs(), perspective]
}

/// The selection's kernels, in the order they run (`scatter_select.wgsl`).
const KERNELS: [&str; 4] = ["cs_select", "cs_scan_rows", "cs_place", "cs_write"];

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
        (13, Binding::Read),
    ],
    &[
        (0, Binding::Uniform),
        (10, Binding::Write),
        (12, Binding::Read),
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

/// A part a row draws: its id, which of the row's arguments its draw's are,
/// and its list (a level, or a caster).
#[derive(Clone, Copy, Debug, PartialEq)]
struct RowPart {
    part: PartId,
    draw: u32,
    list: u32,
}

/// The words of the scratch a run's `copies` take in a row: a decision a
/// copy, a count a list for each chunk and the row, and a start for each of
/// its `parts`.
fn scratch_words(copies: u32, parts: usize) -> u64 {
    let chunks = u64::from(copies.div_ceil(WORKGROUP));
    chunks * u64::from(WORKGROUP + LISTS) + u64::from(LISTS) + parts as u64
}

/// What one dispatch of the kernels works through: runs, each as the camera's
/// view or a shadow map takes it.
#[derive(Default)]
struct Rows {
    /// Each row's first chunk and how many it has.
    rows: Vec<[u32; 2]>,
    /// For each 64 copies: their run, view, first copy and the row's first
    /// part (`scatter_select.wgsl` `chunks`).
    chunks: Vec<[u32; 4]>,
    /// Each part's id and arguments, and where its row's total is.
    parts: Vec<[u32; 2]>,
    totals: Vec<u32>,
    /// The entries each arguments may take.
    capacity: Vec<u32>,
}

impl Rows {
    fn new(draws: usize) -> Self {
        Self {
            capacity: vec![0; draws],
            ..Self::default()
        }
    }

    /// `run`'s `copies` as `view` takes them (0: the camera's, else one more
    /// than the map's), each into its list's `parts`.
    fn push(&mut self, run: u32, view: u32, copies: u32, parts: impl Iterator<Item = RowPart>) {
        let (row, first_part) = (self.rows.len() as u32, self.parts.len() as u32);
        let chunks = copies.div_ceil(WORKGROUP);
        self.rows.push([self.chunks.len() as u32, chunks]);
        (self.chunks).extend((0..chunks).map(|at| [run, view, at * WORKGROUP, first_part]));
        for RowPart { part, draw, list } in parts {
            self.parts.push([part, draw]);
            self.totals.push(row * LISTS + list);
            self.capacity[draw as usize] += copies;
        }
    }

    /// `scatter_select.wgsl` `draw_parts`: for each arguments, their parts in
    /// order.
    fn draw_parts(&self) -> Vec<u32> {
        let draws = self.capacity.len();
        let mut starts = vec![0u32; draws + 1];
        for &[_, draw] in &self.parts {
            starts[draw as usize + 1] += 1;
        }
        for draw in 0..draws {
            starts[draw + 1] += starts[draw];
        }
        let mut next = starts.clone();
        let mut words = starts;
        let listed = words.len();
        words.resize(listed + 2 * self.parts.len(), 0);
        for (index, (&[_, draw], &total)) in self.parts.iter().zip(&self.totals).enumerate() {
            let at = listed + 2 * next[draw as usize] as usize;
            words[at..at + 2].copy_from_slice(&[total, index as u32]);
            next[draw as usize] += 1;
        }
        words
    }
}

/// Buffers of [`Rows`], and what the kernels write as they work through them.
struct RowBuffers {
    params: wgpu::Buffer,
    rows: wgpu::Buffer,
    chunks: wgpu::Buffer,
    parts: wgpu::Buffer,
    draw_parts: wgpu::Buffer,
    /// The pass's working words: decisions, then the chunks', rows' and
    /// parts' counts and starts.
    scratch: wgpu::Buffer,
    /// Where `scratch`'s regions start: chunks, rows, parts; and the bytes it
    /// uses (bound, not the whole buffer, so the binding stays within the
    /// limit).
    regions: [u32; 3],
    scratch_bytes: u64,
    args: wgpu::Buffer,
    /// The entries each arguments may take.
    capacity: Vec<u32>,
    chunk_count: u32,
    row_count: u32,
}

const STORAGE: wgpu::BufferUsages = wgpu::BufferUsages::STORAGE.union(wgpu::BufferUsages::COPY_DST);
const INDIRECT: wgpu::BufferUsages = STORAGE.union(wgpu::BufferUsages::INDIRECT);

fn buffer(
    device: &wgpu::Device,
    label: &str,
    size: u64,
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage,
        mapped_at_creation: false,
    })
}

/// Room for `bytes` in `held`, made anew (its contents lost) when it has less.
fn reserve(gpu: &Gpu, held: &mut wgpu::Buffer, label: &str, bytes: u64) -> bool {
    let short = bytes > held.size();
    if short {
        *held = buffer(&gpu.device, label, bytes.next_power_of_two(), held.usage());
    }
    short
}

fn upload(gpu: &Gpu, held: &mut wgpu::Buffer, label: &str, bytes: &[u8]) {
    reserve(gpu, held, label, bytes.len() as u64);
    if !bytes.is_empty() {
        gpu.queue.write_buffer(held, 0, bytes);
    }
}

impl RowBuffers {
    fn new(device: &wgpu::Device) -> Self {
        Self {
            params: buffer(
                device,
                "render-wgpu scatter select params",
                PARAMS_BYTES,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
            rows: buffer(device, ROWS, 16, STORAGE),
            chunks: buffer(device, CHUNKS, 16, STORAGE),
            parts: buffer(device, PARTS, 16, STORAGE),
            draw_parts: buffer(device, DRAW_PARTS, 16, STORAGE),
            scratch: buffer(device, SCRATCH, 16, wgpu::BufferUsages::STORAGE),
            regions: [0; 3],
            scratch_bytes: 0,
            args: buffer(device, ARGS, 32, INDIRECT),
            capacity: Vec::new(),
            chunk_count: 0,
            row_count: 0,
        }
    }

    fn upload(&mut self, gpu: &Gpu, rows: Rows) {
        upload(gpu, &mut self.rows, ROWS, bytemuck::cast_slice(&rows.rows));
        upload(
            gpu,
            &mut self.chunks,
            CHUNKS,
            bytemuck::cast_slice(&rows.chunks),
        );
        upload(
            gpu,
            &mut self.parts,
            PARTS,
            bytemuck::cast_slice(&rows.parts),
        );
        let draw_parts = rows.draw_parts();
        upload(
            gpu,
            &mut self.draw_parts,
            DRAW_PARTS,
            bytemuck::cast_slice(&draw_parts),
        );
        (self.chunk_count, self.row_count) = (rows.chunks.len() as u32, rows.rows.len() as u32);
        let chunks = self.chunk_count * WORKGROUP;
        let totals = chunks + self.chunk_count * LISTS;
        let bases = totals + self.row_count * LISTS;
        self.regions = [chunks, totals, bases];
        self.scratch_bytes = u64::from(bases + rows.parts.len() as u32) * 4;
        reserve(gpu, &mut self.scratch, SCRATCH, self.scratch_bytes);
        let args = rows.capacity.len() as u64 * ARGS_BYTES;
        reserve(gpu, &mut self.args, ARGS, args);
        self.capacity = rows.capacity;
    }

    /// The entries its arguments may take.
    fn entries(&self) -> u32 {
        self.capacity.iter().sum()
    }

    /// Its arguments empty, those of `draws` in order and over again, their
    /// entries after `base`.
    fn write_args<'a>(
        &self,
        gpu: &Gpu,
        draws: impl Iterator<Item = &'a SelectedDraw> + Clone,
        base: u32,
    ) {
        let mut args = Vec::with_capacity(self.capacity.len() * ARGS_BYTES as usize);
        let mut first_instance = base;
        if self.capacity.is_empty() {
            return;
        }
        for (draw, capacity) in draws.cycle().zip(&self.capacity) {
            args.extend_from_slice(
                wgpu::util::DrawIndexedIndirectArgs {
                    index_count: draw.index_count,
                    instance_count: 0,
                    first_index: draw.first_index,
                    base_vertex: draw.base_vertex as i32,
                    first_instance,
                }
                .as_bytes(),
            );
            first_instance += capacity;
        }
        gpu.queue.write_buffer(&self.args, 0, &args);
    }

    /// `Params`: what every dispatch reads of the `view`, and what is its own.
    fn write_params(&self, gpu: &Gpu, view: &ViewParams) {
        let mut params = Vec::with_capacity(PARAMS_BYTES as usize);
        params.extend_from_slice(bytemuck::cast_slice(&view.planes));
        params.extend_from_slice(bytemuck::cast_slice(&view.eye));
        params.extend_from_slice(bytemuck::cast_slice(&[
            self.chunk_count,
            ROW_CHUNKS,
            self.capacity.len() as u32,
            self.row_count,
        ]));
        params.extend_from_slice(bytemuck::cast_slice(&view.view_proj));
        params.extend_from_slice(bytemuck::cast_slice(&view.occlusion));
        let [chunks, rows, parts] = self.regions;
        params.extend_from_slice(bytemuck::cast_slice(&[chunks, rows, parts, 0]));
        params.extend_from_slice(bytemuck::cast_slice(&view.measure));
        debug_assert_eq!(params.len() as u64, PARAMS_BYTES);
        gpu.queue.write_buffer(&self.params, 0, &params);
    }

    /// Workgroups of each kernel.
    fn workgroups(&self) -> [u32; 4] {
        let draws = self.capacity.len() as u32;
        [self.chunk_count, self.row_count, draws, self.chunk_count]
    }
}

const ROWS: &str = "render-wgpu scatter select rows";
const CHUNKS: &str = "render-wgpu scatter select chunks";
const PARTS: &str = "render-wgpu scatter select parts";
const DRAW_PARTS: &str = "render-wgpu scatter select draw parts";
const SCRATCH: &str = "render-wgpu scatter select scratch";
const ARGS: &str = "render-wgpu scatter select draws";
const RUNS: &str = "render-wgpu scatter select runs";
const MAPS: &str = "render-wgpu scatter select shadow maps";
const CASTS: &str = "render-wgpu scatter select shadow entries";

/// What a selection's dispatches all read of the camera's view.
struct ViewParams {
    planes: [[f32; 4]; 6],
    eye: [f32; 4],
    view_proj: [f32; 16],
    occlusion: [u32; 4],
    measure: [f32; 4],
}

/// What tells a selected draw from another: features, pass, batch key, closed
/// caster, and whether its copies may cast and show.
type DrawKey = (Features, Pass, u32, bool, bool, bool);

/// What a run adds to the lists, as its parts were last written.
#[derive(Debug, PartialEq)]
struct Gathered {
    /// Its layer draws copies of it.
    live: bool,
    /// The world bounds of its part.
    bounds: Option<Aabb>,
    copies: u32,
    /// The entries it takes of the budget.
    cost: u64,
    words: [f32; RUN_FLOATS],
    /// The parts the camera's row draws and the shadow maps' do, `draw` being
    /// the number of their [`DrawKey`].
    shown: Vec<RowPart>,
    cast: Vec<RowPart>,
    /// [`CastRun::bounds`] and [`CastRun::reach`].
    cast_bounds: Option<Aabb>,
    reach: f32,
}

/// A run that casts, for the shadow maps' rows.
struct CastRun {
    handle: RenderHandle,
    run: u32,
    copies: u32,
    /// Its parts in `ScatterSelect::cast_parts`.
    parts: std::ops::Range<usize>,
    /// Where its copies may shade from (`Tables::casting_box`).
    bounds: Option<Aabb>,
    /// How far its largest copy reaches from its origin.
    reach: f32,
}

pub(crate) struct ScatterSelect {
    pipelines: Option<[wgpu::ComputePipeline; 4]>,
    refused: Option<String>,
    layouts: [wgpu::BindGroupLayout; 4],
    runs: wgpu::Buffer,
    /// The camera's rows, and those of the shadow maps that draw copies in
    /// this pass.
    camera: RowBuffers,
    shadows: RowBuffers,
    /// The maps of `shadows` (`scatter_select.wgsl` `maps`), their layers in
    /// order, and the entries they take.
    maps: wgpu::Buffer,
    map_layers: Vec<usize>,
    pub cast_entries: wgpu::Buffer,
    stats: wgpu::Buffer,
    stats_readback: CounterReadback,
    /// What the maps of this pass count for, and those of the last read.
    counting: Vec<ShadowMapCopies>,
    counted: Vec<ShadowMapCopies>,
    read_maps: Vec<ShadowMapCopies>,
    /// Bound in place of a view's occluder pyramid when it has none.
    no_occluders: wgpu::Buffer,
    timer: Option<PassTimer>,
    /// The draws, in order (by features, mesh and material), and how many of
    /// them cast.
    pub draws: Vec<SelectedDraw>,
    /// Where the last view was seen from.
    eye: Vec3,
    /// Every run as last gathered, the parts written since, and the numbers
    /// of the draws they name.
    gathered: IdMap<RenderHandle, Gathered>,
    written: PartSet,
    keys: HashMap<DrawKey, u32>,
    cast_draws: u32,
    cast_runs: Vec<CastRun>,
    cast_parts: Vec<RowPart>,
    part_count: u32,
    run_count: u32,
    copy_count: u32,
    /// Entries the camera's region holds: each part's copies.
    pub entries: u32,
    /// Copies of runs left out because their entries would pass the
    /// binding limit: the camera's, and the last shadow maps'.
    over_budget: u64,
    over_cast: u64,
    enabled: bool,
    values: [u32; STATS],
    casts_windy: bool,
    casts_timed: bool,
    commands: u32,
    last_eye: Option<Vec3>,
    /// The view layer whose runs it selects.
    layer: ViewLayer,
}

impl ScatterSelect {
    /// The selection of the runs `layer` (World or Backdrop) draws.
    pub fn new(gpu: &Gpu, shader: &wgpu::ShaderModule, layer: ViewLayer) -> Self {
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
        // `lane_counts` and `row_lanes`, the kernels' largest workgroup arrays.
        let mut refused = gpu.compute_refusal([WORKGROUP, 1, 1], WORKGROUP * 16);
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
                    module: shader,
                    entry_point: Some(KERNELS[kernel]),
                    compilation_options: Default::default(),
                    cache: None,
                })
            })
        });
        Self {
            pipelines,
            refused,
            layouts,
            runs: buffer(device, RUNS, 4 * RUN_FLOATS as u64, STORAGE),
            camera: RowBuffers::new(device),
            shadows: RowBuffers::new(device),
            maps: buffer(device, MAPS, 4 * MAP_FLOATS as u64, STORAGE),
            map_layers: Vec::new(),
            cast_entries: buffer(device, CASTS, 16, STORAGE),
            stats: buffer(
                device,
                "render-wgpu scatter select stats",
                ((STATS + COUNTED_MAPS) * 4) as u64,
                STORAGE | wgpu::BufferUsages::COPY_SRC,
            ),
            stats_readback: CounterReadback::new(
                device,
                "render-wgpu scatter select stats readback",
                STATS + COUNTED_MAPS,
            ),
            counting: Vec::new(),
            counted: Vec::new(),
            read_maps: Vec::new(),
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
            eye: Vec3::ZERO,
            gathered: IdMap::default(),
            written: PartSet::default(),
            keys: HashMap::new(),
            draws: Vec::new(),
            cast_draws: 0,
            cast_runs: Vec::new(),
            cast_parts: Vec::new(),
            part_count: 0,
            casts_windy: false,
            casts_timed: false,
            commands: 0,
            last_eye: None,
            run_count: 0,
            copy_count: 0,
            entries: 0,
            over_budget: 0,
            over_cast: 0,
            enabled: false,
            values: [0; STATS],
        }
    }

    pub fn available(&self) -> bool {
        self.pipelines.is_some()
    }

    /// A draw of the selection casts shadows.
    pub fn casts(&self) -> bool {
        self.cast_draws > 0
    }

    /// A casting draw's shadow changes with presentation time: a product's
    /// caster or displace stage, or the wind while it blows. Its shadows
    /// redraw as time moves.
    pub fn casts_moving(&self, wind_blows: bool) -> bool {
        self.casts_timed || (self.casts_windy && wind_blows)
    }

    /// The next pass selects from `eye`. Returns whether the last did from
    /// another: what casts (levels, thinning and fades by distance) may
    /// differ.
    pub fn see_from(&mut self, eye: Vec3) -> bool {
        self.last_eye.replace(eye) != Some(eye)
    }

    /// Where its casting runs stand now.
    pub fn cast_boxes(&self) -> impl Iterator<Item = &Aabb> {
        self.cast_runs.iter().filter_map(|run| run.bounds.as_ref())
    }

    /// Its casting runs have moved.
    pub fn place_casts(&mut self, tables: &Tables) {
        for run in &mut self.cast_runs {
            let held = tables.scatter_runs.get(&run.handle);
            run.bounds = held.and_then(|held| tables.casting_box(held));
        }
    }

    /// The parts of a frame that moved or are listed another way: what was
    /// gathered of their runs no longer holds.
    pub fn note_written(&mut self, parts: &PartSet) {
        self.written.extend(parts.iter());
    }

    /// What `run` adds to the lists now.
    fn gather(&mut self, tables: &Tables, run: &ScatterRun) -> Gathered {
        let parts = &tables.parts;
        let live = |id: PartId| {
            let state = &parts.state[id as usize];
            state.shown && ViewLayer::of(state.layer) == self.layer && !state.class.blend
        };
        let copies = run.copies.count;
        let mut gathered = Gathered {
            live: live(run.part) && copies > 0,
            bounds: parts.world_bounds(run.part),
            copies,
            cost: 0,
            words: [0.0; RUN_FLOATS],
            shown: Vec::new(),
            cast: Vec::new(),
            cast_bounds: None,
            reach: 0.0,
        };
        if !gathered.live {
            return gathered;
        }
        // Each live level part's copies take an entry in the camera's
        // lists, and its row's words of the scratch two to an entry.
        let drawn = (run.levels.iter().take(4).flatten())
            .filter(|id| live(**id) && **id < MAX_PART)
            .count();
        gathered.cost = drawn as u64 * u64::from(copies) + scratch_words(copies, drawn).div_ceil(2);
        // A run without any casters casts as its levels.
        let as_levels = run.casts && run.casters.is_empty();
        // Where each list's parts start in its row's, and how many.
        let mut first = [[0u32; 4]; 2];
        let mut count = [[0u32; 4]; 2];
        let levels = (run.levels.iter().take(4).enumerate())
            .map(|(level, ids)| (level, ids, [true, as_levels]));
        let casters = (run.casters.iter().take(4).enumerate())
            .map(|(caster, (_, ids))| (caster, ids, [false, run.casts]));
        for (list, ids, [shows, casts]) in levels.chain(casters) {
            if shows {
                first[0][list] = gathered.shown.len() as u32;
            }
            if casts {
                first[1][list] = gathered.cast.len() as u32;
            }
            for &id in ids.iter().filter(|id| live(**id) && **id < MAX_PART) {
                let state = &parts.state[id as usize];
                let casts = casts && copies_may_cast(state.class, state.casts_shadows);
                if !shows && !casts {
                    continue;
                }
                let next = self.keys.len() as u32;
                let draw = *(self.keys)
                    .entry((
                        state.class.features,
                        Pass::of(state.class, state.mirrored),
                        state.key,
                        state.class.closed_caster,
                        casts,
                        shows,
                    ))
                    .or_insert(next);
                let part = RowPart {
                    part: id,
                    draw,
                    list: list as u32,
                };
                if shows {
                    gathered.shown.push(part);
                    count[0][list] += 1;
                }
                if casts {
                    gathered.cast.push(part);
                    count[1][list] += 1;
                }
            }
        }
        if !gathered.cast.is_empty() {
            gathered.cast_bounds = tables.casting_box(run);
            gathered.reach = run.reach * parts.world(run.part).x_axis.truncate().length();
        }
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
        let words = [
            [
                run.copies.first,
                copies,
                run.part,
                run.levels.len().min(4) as u32,
            ]
            .map(f32::from_bits),
            starts,
            [
                run.band,
                run.max_scale.max(1.0),
                run.radius,
                run.thinning.len().min(4) as f32,
            ],
            thin_distance,
            thin_share,
            first[0].map(f32::from_bits),
            count[0].map(f32::from_bits),
            [
                1 + run.casters.len().min(4) as u32,
                u32::from(run.last_mesh_level),
                0,
                0,
            ]
            .map(f32::from_bits),
            first[1].map(f32::from_bits),
            count[1].map(f32::from_bits),
            caster_texels,
        ];
        gathered.words.copy_from_slice(words.as_flattened());
        gathered
    }

    /// Gather again the runs whose parts were written since, and those that
    /// are new, and forget the ones that went.
    fn gather_changed(&mut self, tables: &Tables) {
        let written = std::mem::take(&mut self.written);
        for (&handle, run) in &tables.scatter_runs {
            // A node's parts are written together.
            let holds = self.gathered.contains_key(&handle) && !written.contains(&run.part);
            if !holds {
                let now = self.gather(tables, run);
                self.gathered.insert(handle, now);
            }
        }
        if self.gathered.len() > tables.scatter_runs.len() {
            (self.gathered).retain(|handle, _| tables.scatter_runs.contains_key(handle));
        }
    }

    /// List its layer's runs and their parts again: after a regroup,
    /// or a run made, changed or removed. Their entries take at most
    /// `budget`; the farthest are left out past it. `mesh_of` is a
    /// part's mesh.
    pub fn build<'a>(
        &mut self,
        gpu: &Gpu,
        tables: &Tables,
        mesh_of: impl Fn(PartId) -> Option<&'a GpuMesh>,
        budget: u64,
    ) {
        let parts = &tables.parts;
        self.gather_changed(tables);
        // The nearest first, seen from where the last view was: its copies
        // hide those behind them, which the GPU then need not shade.
        let mut nearest: Vec<(u32, RenderHandle, &Gathered)> = (self.gathered.iter())
            .filter(|(_, run)| run.live)
            .map(|(&handle, run)| {
                let away = run.bounds.map_or(0.0, |bounds| {
                    (self.eye.clamp(bounds.min, bounds.max)).distance(self.eye)
                });
                (away as u32, handle, run)
            })
            .collect();
        nearest.sort_unstable_by_key(|&(away, handle, _)| (away, handle));
        let mut runs: Vec<f32> = Vec::with_capacity(nearest.len() * RUN_FLOATS);
        // The parts the camera's rows draw, and the shadow maps'; the draws by
        // what they share.
        let mut shown_parts: Vec<RowPart> = Vec::new();
        let mut cast_parts: Vec<RowPart> = Vec::new();
        let mut shown_runs: Vec<(u32, std::ops::Range<usize>)> = Vec::new();
        let mut cast_runs: Vec<CastRun> = Vec::new();
        // By the number of its key, whether a draw casts and shows, and which
        // of `draws` it is.
        let mut drawn = vec![([false; 2], None); self.keys.len()];
        for (&(.., casts, shows), &number) in &self.keys {
            drawn[number as usize].0 = [casts, shows];
        }
        let mut draws: Vec<SelectedDraw> = Vec::new();
        let mut copies = 0u32;
        let mut used = 0u64;
        let mut over_budget = 0u64;
        for (_, handle, run) in nearest {
            if used + run.cost > budget {
                over_budget += u64::from(run.copies);
                continue;
            }
            used += run.cost;
            let index = shown_runs.len() as u32;
            let (first_shown, first_cast) = (shown_parts.len(), cast_parts.len());
            for (kept, listed) in [(&run.shown, &mut shown_parts), (&run.cast, &mut cast_parts)] {
                listed.extend(kept.iter().map(|part| {
                    let (marks, draw) = &mut drawn[part.draw as usize];
                    let draw = *draw.get_or_insert_with(|| {
                        let mesh = mesh_of(part.part);
                        draws.push(SelectedDraw::of(tables, part.part, mesh, *marks));
                        draws.len() as u32 - 1
                    });
                    RowPart { draw, ..*part }
                }));
            }
            runs.extend_from_slice(&run.words);
            shown_runs.push((run.copies, first_shown..shown_parts.len()));
            if cast_parts.len() > first_cast {
                cast_runs.push(CastRun {
                    handle,
                    run: index,
                    copies: run.copies,
                    parts: first_cast..cast_parts.len(),
                    bounds: run.cast_bounds,
                    reach: run.reach,
                });
            }
            copies += run.copies;
        }
        debug_assert_eq!(runs.len(), shown_runs.len() * RUN_FLOATS);
        // Draw order: by features, then mesh and material, so pipelines and
        // bindings change least, and a run of draws sharing pass, features,
        // material and the mesh arena's buffer is one command.
        let mut order: Vec<u32> = (0..draws.len() as u32).collect();
        order.sort_by_key(|&draw| {
            let selected = &draws[draw as usize];
            let state = &parts.state[selected.part as usize];
            (selected.merge, state.key, selected.first_index)
        });
        let mut slots = vec![[0u32; 2]; draws.len()];
        let mut casting = 0;
        let mut ordered: Vec<SelectedDraw> = (order.iter().enumerate())
            .map(|(slot, &draw)| {
                let mut selected = draws[draw as usize].clone();
                (selected.camera, selected.shadow) = (slot as u32, casting);
                slots[draw as usize] = [slot as u32, casting];
                casting += u32::from(selected.casts);
                selected
            })
            .collect();
        let mut commands = 0;
        for index in 0..ordered.len() {
            let joins = index > 0
                && ordered[index].place.is_some()
                && ordered[index].merge == ordered[index - 1].merge;
            let before = index.checked_sub(1).map_or(0, |before| ordered[before].run);
            ordered[index].run = before + u32::from(!joins);
            commands += u32::from(!joins && ordered[index].shows);
        }
        self.commands = commands;
        for part in &mut shown_parts {
            part.draw = slots[part.draw as usize][0];
        }
        for part in &mut cast_parts {
            part.draw = slots[part.draw as usize][1];
        }
        let mut rows = Rows::new(ordered.len());
        for (run, (copies, parts)) in shown_runs.iter().enumerate() {
            let parts = shown_parts[parts.clone()].iter().copied();
            rows.push(run as u32, 0, *copies, parts);
        }
        upload(gpu, &mut self.runs, RUNS, bytemuck::cast_slice(&runs));
        self.camera.upload(gpu, rows);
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
        self.cast_draws = casting;
        self.part_count = (shown_parts.len() + cast_parts.len()) as u32;
        self.run_count = shown_runs.len() as u32;
        self.cast_runs = cast_runs;
        self.cast_parts = cast_parts;
        self.copy_count = copies;
        self.entries = self.camera.entries();
        debug_assert!(u64::from(self.entries) <= used);
        self.over_budget = over_budget;
        // Most keys are of parts long gone: number them anew.
        if self.keys.len() > 64 + 4 * self.draws.len() {
            self.keys.clear();
            self.gathered.clear();
        }
    }

    /// Give the shadow maps about to draw copies, each its layer and its
    /// view, their rows for the next pass, within a binding's `limit`. Returns
    /// whether `cast_entries` is another buffer now.
    pub fn cast_into(&mut self, gpu: &Gpu, maps: &[(usize, CopyView)], limit: u64) -> bool {
        let casts = self.cast_draws as usize;
        let mut rows = Rows::new(maps.len() * casts);
        let mut words: Vec<f32> = Vec::with_capacity(maps.len() * MAP_FLOATS);
        let (mut entries, mut scratch) = (0u64, 0u64);
        // Those drawn last stand, and so do their counts.
        if !maps.is_empty() {
            self.over_cast = 0;
            self.counting.clear();
        }
        for (map, (_, view)) in maps.iter().enumerate() {
            let frustum = Frustum::new(&view.view_proj);
            let sees = |run: &CastRun| {
                run.bounds.as_ref().is_some_and(|bounds| {
                    (crate::batch::meets(bounds, (view.from, view.reach))
                        || (view.falls).is_some_and(|falls| falls.may_shade(bounds, run.reach)))
                        && frustum.intersects(bounds)
                })
            };
            for run in &self.cast_runs {
                if !sees(run) {
                    continue;
                }
                let takes = run.parts.len() as u64 * u64::from(run.copies);
                let works = scratch_words(run.copies, run.parts.len());
                if (entries + takes) * 8 > limit || (scratch + works) * 4 > limit {
                    self.over_cast += u64::from(run.copies);
                    continue;
                }
                (entries, scratch) = (entries + takes, scratch + works);
                let parts = self.cast_parts[run.parts.clone()]
                    .iter()
                    .map(|part| RowPart {
                        draw: (map * casts) as u32 + part.draw,
                        ..*part
                    });
                rows.push(run.run, 1 + map as u32, run.copies, parts);
            }
            // A light's maps count together, its faces following one another.
            let of = ShadowMapCopies {
                cascade: view.cascade,
                at: view.from.to_array(),
                ..ShadowMapCopies::default()
            };
            if (self.counting.last())
                .is_none_or(|last| (last.cascade, last.at) != (of.cascade, of.at))
                && self.counting.len() < COUNTED_MAPS
            {
                self.counting.push(of);
            }
            let count = self.counting.len() - 1;
            self.counting[count].maps += 1;
            for plane in frustum.planes() {
                // In metres, as the copies' reach is.
                words.extend_from_slice(&(*plane / plane.truncate().length()).to_array());
            }
            words.extend_from_slice(&view.from.extend(view.reach).to_array());
            let none = [Vec4::ZERO, Vec4::W * f32::MIN, Vec4::ZERO];
            let falls = view.falls.map_or(none, |falls| {
                let (onto, radius) = falls.onto;
                let direction = falls.direction.extend(falls.length);
                [direction, onto.extend(radius), falls.until]
            });
            for row in falls {
                words.extend_from_slice(&row.to_array());
            }
            let spreads = f32::from(u8::from(view.spreads));
            words.extend_from_slice(&[view.texels, spreads, count as f32, view.end]);
        }
        self.map_layers.clear();
        self.map_layers.extend(maps.iter().map(|(layer, _)| *layer));
        upload(gpu, &mut self.maps, MAPS, bytemuck::cast_slice(&words));
        self.shadows.upload(gpu, rows);
        reserve(gpu, &mut self.cast_entries, CASTS, entries * 8)
    }

    /// Which of the shadow maps given rows for this pass layer `layer` is.
    pub fn cast_map(&self, layer: usize) -> Option<u32> {
        let map = self.map_layers.iter().position(|held| *held == layer)?;
        Some(map as u32)
    }

    /// The first of a draw's arguments in the lists of shadow map `map`
    /// (`cast_map`), if it may have copies there.
    pub fn cast_slot(&self, map: u32, draw: &SelectedDraw) -> Option<u32> {
        let slot = map * self.cast_draws + draw.shadow;
        (draw.casts && self.shadows.capacity[slot as usize] > 0).then_some(slot)
    }

    /// The arguments of the camera's draws, or of the shadow maps'.
    pub fn args(&self, shadow: bool) -> &wgpu::Buffer {
        if shadow {
            &self.shadows.args
        } else {
            &self.camera.args
        }
    }

    /// Select the runs for a view pass from `camera`: its draws' arguments
    /// reset (their entries at `base` in `instances`) and the copies chosen
    /// into them (none hidden behind `occluders`, when the view has them); and
    /// the same for the shadow maps last given rows (`cast_into`).
    pub fn encode(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        [parts, copies, instances]: [&wgpu::Buffer; 3],
        base: u32,
        camera: &CameraMatrices,
        occluders: Option<Occluders<'_>>,
    ) {
        self.collect(gpu);
        if let Some(timer) = &mut self.timer {
            timer.collect(gpu);
        }
        let Some(pipelines) = &self.pipelines else {
            return;
        };
        self.enabled = true;
        self.eye = camera.eye;
        if self.draws.is_empty() {
            return;
        }
        let (pyramid, region, levels) = match &occluders {
            Some(occluders) => (occluders.pyramid, occluders.region, occluders.levels),
            None => (&self.no_occluders, [0, 0], 0),
        };
        let [height, perspective] = view_measure(&camera.projection);
        let view = ViewParams {
            // In metres, as the copies' reach is.
            planes: (Frustum::new(&camera.view_proj).planes())
                .map(|plane| (plane / plane.truncate().length()).to_array()),
            eye: camera.eye.extend(0.0).to_array(),
            view_proj: camera.view_proj.to_cols_array(),
            occlusion: [region[0], region[1], levels, 0],
            measure: [height, perspective, 0.0, 0.0],
        };
        let casts = self.draws.iter().filter(|draw| draw.casts);
        self.camera.write_args(gpu, self.draws.iter(), base);
        self.shadows.write_args(gpu, casts, 0);
        let bind = |rows: &RowBuffers, entries: &wgpu::Buffer| {
            let resource = |binding: u32| match binding {
                0 => rows.params.as_entire_binding(),
                1 => parts.as_entire_binding(),
                2 => copies.as_entire_binding(),
                3 => self.runs.as_entire_binding(),
                4 => rows.chunks.as_entire_binding(),
                5 => rows.parts.as_entire_binding(),
                6 => rows.args.as_entire_binding(),
                7 => entries.as_entire_binding(),
                8 => self.stats.as_entire_binding(),
                9 => pyramid.as_entire_binding(),
                10 => wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &rows.scratch,
                    offset: 0,
                    size: std::num::NonZeroU64::new(rows.scratch_bytes),
                }),
                11 => rows.draw_parts.as_entire_binding(),
                12 => rows.rows.as_entire_binding(),
                _ => self.maps.as_entire_binding(),
            };
            std::array::from_fn::<_, { KERNELS.len() }, _>(|kernel| {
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
        };
        let mut dispatched = vec![(&self.camera, bind(&self.camera, instances))];
        if self.shadows.row_count > 0 {
            dispatched.push((&self.shadows, bind(&self.shadows, &self.cast_entries)));
        }
        for (rows, _) in &dispatched {
            rows.write_params(gpu, &view);
        }
        let counts = (self.map_layers.is_empty()).then_some(STATS as u64 * 4);
        encoder.clear_buffer(&self.stats, 0, counts);
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some(PASS),
            timestamp_writes: self.timer.as_ref().and_then(PassTimer::compute_writes),
        });
        // Decide each chunk's copies, sum them over each row, place each
        // draw's parts, then write the copies where those sums put them.
        for (kernel, pipeline) in pipelines.iter().enumerate() {
            pass.set_pipeline(pipeline);
            for (rows, groups) in &dispatched {
                let count = rows.workgroups()[kernel];
                pass.set_bind_group(0, &groups[kernel], &[]);
                pass.dispatch_workgroups(count.min(ROW_CHUNKS), count.div_ceil(ROW_CHUNKS), 1);
            }
        }
        drop(pass);
        if let Some(timer) = &mut self.timer {
            timer.resolve(encoder);
        }
        if !self.stats_readback.in_flight() {
            self.counted.clone_from(&self.counting);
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
            let (values, maps) = stats.split_at(STATS);
            self.values.copy_from_slice(values);
            if !self.counted.is_empty() {
                self.read_maps.clone_from(&self.counted);
                for (map, copies) in self.read_maps.iter_mut().zip(maps) {
                    map.copies = *copies;
                }
            }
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
        let [tested, drawn, thinned, outside, one, two, three, occluded] = self.values;
        ScatterSelectionReadout {
            enabled: self.enabled,
            refused: self.refused.clone(),
            runs: self.run_count,
            parts: self.part_count,
            draws: self.draws.len() as u32,
            commands: self.commands,
            copies: self.copy_count,
            tested,
            drawn,
            shadow: self.read_maps.iter().map(|map| map.copies).sum(),
            thinned,
            outside,
            occluded,
            levels: [one, two, three],
            shadow_maps: self.read_maps.clone(),
            over_limit: self.over_budget + self.over_cast + refused,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::variants::tests::{card, instance, static_mesh};
    use crate::{NoResources, Renderer, RendererOptions};
    use render_model::*;

    /// Patches, and objects between them, that come, go, move, hide, and come
    /// again under their handles, some at random each frame, and a mesh and a
    /// material defined again.
    /// `each` looks at the renderer after every frame.
    pub(crate) fn patches_change(renderer: &mut Renderer, mut each: impl FnMut(&mut Renderer)) {
        let mut state = 11u32;
        let mut random = move |below: u32| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 16) % below
        };
        let material = |name: &str, double_sided: bool| {
            let mut material = RenderMaterialDescriptor::plain(name);
            material.double_sided = double_sided;
            RenderDiff::DefineMaterial { material }
        };
        let level = |asset: &str, start| ScatterLod {
            asset: asset.to_owned(),
            material_overrides: Vec::new(),
            start,
            size: 0.0,
            impostor: None,
        };
        let patch = |kind: u32, copies: u32| ScatterPatchDescriptor {
            asset: if kind == 3 { "board" } else { "near" }.to_owned(),
            material_overrides: Vec::new(),
            instances: (0..copies)
                .map(|at| ScatterInstance {
                    translation: [at as f32 * 0.5, 0.0, 0.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: 1.0,
                    tint: [1.0; 3],
                    rank: 0.5,
                })
                .collect(),
            fade: ScatterFade::default(),
            shadow_casting: match kind {
                0 => ShadowCasting::None,
                _ => ShadowCasting::Cast,
            },
            lods: match kind {
                1 => vec![level("far", 10.0), level("near", 30.0)],
                _ => Vec::new(),
            },
            lod_band: 1.0,
            lod_size_band: 0.0,
            casters: match kind {
                2 => vec![ScatterCaster {
                    asset: "far".to_owned(),
                    material_overrides: Vec::new(),
                    texels: 4.0,
                    impostor: None,
                }],
                _ => Vec::new(),
            },
            thinning: ScatterThinning::default(),
        };
        let apply = |renderer: &mut Renderer, ops| {
            assert!(renderer
                .apply(&RenderFrameDiff { ops }, &NoResources)
                .is_empty());
        };
        // Its copies turn to the camera, so rays do not meet them; an object
        // of it they do.
        let mut board = card(false);
        board.billboard = true;
        let mut cut = RenderMaterialDescriptor::plain("cut");
        cut.alpha_mode = MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 };
        apply(
            renderer,
            vec![
                material("leaf", false),
                material("bark", false),
                RenderDiff::DefineMaterial { material: cut },
                static_mesh("board", board, "cut", false),
                static_mesh("near", card(false), "leaf", false),
                static_mesh("far", card(false), "bark", false),
            ],
        );
        let mut there = std::collections::BTreeSet::new();
        for frame in 0..60 {
            let mut ops = Vec::new();
            for _ in 0..1 + random(6) {
                let handle = RenderHandle::new(u64::from(1 + random(12)));
                let create = |kind, copies| match kind {
                    4 => instance(handle.raw(), "near"),
                    5 => instance(handle.raw(), "board"),
                    6 => instance(handle.raw(), "far"),
                    _ => RenderDiff::CreateScatterPatch {
                        handle,
                        parent: None,
                        patch: patch(kind, copies),
                    },
                };
                let (kind, copies) = (random(7), 1 + random(200));
                if there.insert(handle) {
                    ops.push(create(kind, copies));
                    continue;
                }
                let scale = [1.0, 2.0, -1.0][random(3) as usize];
                let transform = Transform {
                    translation: [random(50) as f32, 0.0, random(50) as f32],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: [scale, 1.0, 1.0],
                };
                let (transform, visible) = match random(5) {
                    0 => {
                        there.remove(&handle);
                        ops.push(RenderDiff::Destroy { handle });
                        continue;
                    }
                    // Another under its handle, which may take the same ids.
                    1 => {
                        ops.extend([RenderDiff::Destroy { handle }, create(kind, copies)]);
                        continue;
                    }
                    2 => (None, Some(random(2) == 0)),
                    _ => (Some(transform), None),
                };
                ops.push(RenderDiff::Update {
                    handle,
                    transform,
                    material: None,
                    visible,
                    metadata: None,
                });
            }
            match frame % 20 {
                7 => ops.push(material("leaf", frame % 40 == 7)),
                13 => ops.push(static_mesh("far", card(false), "leaf", false)),
                _ => {}
            }
            apply(renderer, ops);
            each(renderer);
        }
        assert!(there.len() > 4);
    }

    /// What is kept of the runs is what gathering all of them again gives.
    #[test]
    fn runs_are_gathered_again_as_they_change() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut renderer = Renderer::new(&gpu, RendererOptions::default());
        if !renderer.scatter_select.available() {
            return;
        }
        let (mut kept, mut cast) = (0, 0);
        patches_change(&mut renderer, |renderer| {
            renderer.prepare();
            let (select, tables) = (&mut renderer.scatter_select, &renderer.tables);
            let before: Vec<_> = select.gathered.keys().copied().collect();
            let written = select.written.clone();
            select.gather_changed(tables);
            let held = (before
                .iter()
                .filter_map(|handle| tables.scatter_runs.get(handle)))
            .filter(|run| !written.contains(&run.part));
            kept += held.count();
            let now = std::mem::take(&mut select.gathered);
            select.gather_changed(tables);
            assert_eq!(now, select.gathered);
            cast += now.values().filter(|run| !run.cast.is_empty()).count();
        });
        assert!(kept > 100 && cast > 100, "{kept} {cast}");
    }
}
