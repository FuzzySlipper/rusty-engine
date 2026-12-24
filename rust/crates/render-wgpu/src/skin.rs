//! Skinning on the GPU (`skin.wgsl`): each animated instance's skinned
//! primitive is posed from its joint palette by a compute pass, into the
//! instance's own vertex buffer, which the draw, shadow and ray paths read
//! as they read any mesh.
//!
//! **When.** `animated.rs` queues each skinned primitive whose instance has
//! a new pose to show; [`Skinning::flush`] writes the frame's palettes and
//! job table and poses them all in one pass, submitted before anything else
//! the frame encodes (BLAS builds, culling, views, captures). A held pose
//! costs nothing.
//!
//! **Where.** Skinned meshes' vertices, extra streams and motion history
//! are ranges of shared arena buffers, which the pass writes in place and
//! draws, BLAS builds and the ray pool read at the range's offset. A mesh
//! keeps its range for as long as it lives, and an asset's instances share
//! its indices, so posed meshes draw together as others do (`arena.rs`). The
//! pass keeps the positions a frame with motion drew before it writes over
//! them ([`Write`]), in the buffer beside, at the same index. Their
//! rest data (vertices, skin words, extra stream) are ranges of arena
//! buffers too, which the pass reads at a job's offsets. So every queued
//! primitive whose ranges lie in the same buffers is one dispatch, whatever
//! asset it is of: a dispatch per mesh ran one after another, about 3 µs
//! each on RADV and 7 µs on an RTX 3080 however small, and copying a staging
//! buffer into each mesh's own cost about 2 µs a mesh on the 3080.
//!
//! **Morph targets.** A primitive's nonzero morph deltas follow its skin
//! words in the skin buffer, by vertex; a pose's weights follow its
//! palettes, and move each vertex before it is skinned. Weights all zero
//! skip them.
//!
//! **What stays on the CPU.** Per pose: each joint's palette matrix, the
//! posed bounds from each joint's box at rest (`SkinSource::joints`), and
//! a job in the table. Posed positions on the CPU are made only when a reading
//! asks for them (`Renderer::posed_geometry`): a probe bake, a ghost plate's
//! bounds, a product's bounds request. A device without compute shaders,
//! or `RendererOptions::cpu_skinning`, skins on the CPU as before.

use std::sync::Arc;

use glam::{Mat4, Vec3};

use crate::arena::{Arena, Beside, BufferRange, Place, Streams};
use crate::glb::GlbPrimitive;
use crate::pipelines::{EXTRA_VERTEX_FLOATS, VERTEX_FLOATS};
use crate::tables::{Aabb, CpuGeometry, GpuMesh};
use crate::timing::PassTimer;
use crate::Gpu;

/// Threads per workgroup (`skin.wgsl` `cs_skin`).
const WORKGROUP: u32 = 64;
/// Workgroups per row of a dispatch; a larger primitive takes more rows.
const ROW_GROUPS: u32 = 65_535;
/// Words per vertex in the skin stream for each set of four influences: two of
/// packed joints, four weights.
const SKIN_WORDS: usize = 6;
/// Words per job in the frame's table (`skin.wgsl` `JOB_WORDS`).
const JOB_WORDS: usize = 14;
const VERTEX_BYTES: u64 = (VERTEX_FLOATS * 4) as u64;
const EXTRA_BYTES: u64 = (EXTRA_VERTEX_FLOATS * 4) as u64;
/// `skin.wgsl` `SkinParams`.
const PARAMS_BYTES: u64 = 32;

/// A skinned primitive at rest, uploaded once per asset into the rest
/// arenas and read by every instance's dispatch.
pub(crate) struct SkinSource {
    /// The primitive in the renderer's vertex layout, its `COLOR_0` colours.
    pub vertices: BufferRange,
    /// The same with a splat core's lit colours (`GlbCore::albedo`).
    pub lit: Option<BufferRange>,
    /// Joints and weights (`SKIN_WORDS` per vertex and set), then its morph ranges
    /// and deltas.
    pub skin: BufferRange,
    /// The extra stream at rest (tangent, uv1), when the primitive draws one.
    pub extra: Option<BufferRange>,
    /// Whether the extra stream's tangents are skinned (the primitive has
    /// tangents) rather than the constant +X.
    pub tangents: bool,
    /// It has two sets of influences a vertex.
    pub eight: bool,
    /// Each skin joint's box over the vertices it weights at rest, and the
    /// largest summed morph delta of those vertices on each axis. A morphed
    /// vertex moves at most that reach times the largest weight, so it lies
    /// in the joint's box grown by it; a skinned vertex is a weighted mean
    /// of its joints' placements of it, so it lies within the union of the
    /// grown boxes as the palette places them.
    pub joints: Vec<(Aabb, Vec3)>,
    /// Where its vertices' morph ranges start in `skin`'s buffer, and how
    /// many morph targets its deltas name; none without morph targets.
    pub morphs: Option<(u32, u32)>,
    /// The primitive's triangles at rest, which its uncut instances share.
    pub cpu: Arc<CpuGeometry>,
    /// Its indices in the mesh arena, which they share too; none where the
    /// device has no such arena.
    pub indices: Option<SharedIndices>,
}

/// Indices in the mesh arena: their range, and the place it has there.
#[derive(Clone)]
pub(crate) struct SharedIndices {
    range: BufferRange,
    chunk: u32,
    first: u32,
}

impl SkinSource {
    /// `primitive`'s posed bounds under `palette`, its morph targets
    /// weighed by at most `weight` (the largest finite weight's magnitude).
    pub fn bounds(&self, palette: &[Mat4], weight: f32) -> Aabb {
        let mut bounds = Aabb::EMPTY;
        for ((joint, reach), matrix) in self.joints.iter().zip(palette) {
            let grown = Aabb {
                min: joint.min - *reach * weight,
                max: joint.max + *reach * weight,
            };
            bounds = bounds.union(&grown.transformed(matrix));
        }
        bounds
    }
}

/// What a skinned primitive's instance keeps for its dispatches.
#[derive(Default)]
pub(crate) struct SkinTarget {
    /// Per copy after the primitive's own vertices: its source vertex and
    /// palette set; none without cuts.
    pub copies: Option<Arc<[u32]>>,
    /// Its arena buffer (`Place::chunk`).
    pub chunk: u32,
    /// The job queued for it last: the flush it was for, and its place.
    queued: Option<(u64, usize)>,
}

/// The palette sets of a skin in one pose, among the frame's palettes: the
/// instance's, then each severed piece's, `joints` matrices each.
#[derive(Clone, Copy)]
pub(crate) struct PaletteSets {
    first: u32,
    joints: u32,
}

/// What a job does to a mesh's vertices and to those a frame with motion
/// drew last, beside them (`Beside::Previous`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Write {
    /// Poses the vertices.
    Pose,
    /// Keeps their positions as the previous ones, then poses them.
    Keep,
    /// Poses them, and the previous positions alike: they have not moved.
    Fresh,
    /// Poses the previous positions alone.
    Previous,
    /// Keeps their positions as the previous ones, and poses nothing.
    Settle,
}

impl Write {
    /// `skin.wgsl` KEEP, FRESH and ONLY.
    fn flags(self) -> u32 {
        const KEEP: u32 = 16;
        const FRESH: u32 = 32;
        const ONLY: u32 = 64;
        match self {
            Self::Pose => 0,
            Self::Keep => KEEP,
            Self::Fresh => FRESH,
            Self::Previous => FRESH | ONLY,
            Self::Settle => KEEP | ONLY,
        }
    }

    /// What one job does in place of this one, queued before `next` for the
    /// same vertices: the pose is `next`'s, and the vertices the first would
    /// have kept are still there to keep.
    fn then(self, next: Self) -> Self {
        match (self, next) {
            (first, Self::Pose) if first != Self::Settle => first,
            (Self::Settle, Self::Pose) => Self::Keep,
            _ => next,
        }
    }
}

struct Kernel {
    pipeline: wgpu::ComputePipeline,
    frame_layout: wgpu::BindGroupLayout,
    source_layout: wgpu::BindGroupLayout,
    /// Bound where a primitive has no extra stream.
    empty: wgpu::Buffer,
    /// Bound where a dispatch writes no extra stream, and where its meshes
    /// have no previous positions.
    empty_outputs: [wgpu::Buffer; 2],
    /// Bytes between params entries (the uniform offset alignment).
    stride: u64,
}

/// The arena buffers a dispatch binds: rest vertices, skin words and rest
/// extra stream, then the vertices, extra stream and previous positions it
/// writes.
type DispatchBuffers = [Option<wgpu::Buffer>; 6];

/// A queued primitive: what it is posed from and with, and where it goes.
struct Job {
    /// Its buffers, in `Skinning::groups`.
    group: u32,
    /// Its words in the frame's table (`skin.wgsl`), but for the first copy
    /// and first workgroup, which its place among the jobs gives.
    words: [u32; JOB_WORDS],
    write: Write,
    copies: Option<Arc<[u32]>>,
    /// The ranges it reads and writes, held until it has.
    _held: (Arc<SkinSource>, BufferRange),
}

/// The frame's buffers the pass reads, grown as needed.
struct FrameBuffers {
    palettes: wgpu::Buffer,
    table: wgpu::Buffer,
    params: wgpu::Buffer,
    group: Option<wgpu::BindGroup>,
}

pub(crate) struct Skinning {
    /// None on a device without compute shaders, which skins on the CPU.
    kernel: Option<Kernel>,
    jobs: Vec<Job>,
    /// The jobs' buffers, each once.
    groups: Vec<DispatchBuffers>,
    /// Counts the flushes, for `SkinTarget::queued`, and the poses, for
    /// `GpuMesh::revision`.
    flushes: u64,
    poses: u64,
    /// The queued primitives' palettes, three rows per joint, and their
    /// morph weights, four to a row.
    palettes: Vec<[f32; 4]>,
    frame: FrameBuffers,
    vertices: Arena,
    /// Rest vertices (plain and lit), skin words and rest extra streams.
    rest: Arena,
    skin: Arena,
    rest_extra: Arena,
    timer: Option<PassTimer>,
}

impl Skinning {
    pub fn new(gpu: &Gpu, module: impl FnOnce() -> wgpu::ShaderModule) -> Self {
        let device = &gpu.device;
        let refusal = gpu.compute_refusal([WORKGROUP, 1, 1], 0).or_else(|| {
            (device.limits().max_storage_buffers_per_shader_stage < 8)
                .then(|| "the device binds fewer than 8 storage buffers to a kernel".to_owned())
        });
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
        let kernel = refusal.is_none().then(|| {
            let frame_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("render-wgpu skin frame"),
                entries: &[
                    storage(0, true),
                    storage(1, true),
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: true,
                            min_binding_size: wgpu::BufferSize::new(PARAMS_BYTES),
                        },
                        count: None,
                    },
                ],
            });
            let source_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("render-wgpu skin source"),
                entries: &[
                    storage(0, true),
                    storage(1, true),
                    storage(2, true),
                    storage(3, false),
                    storage(4, false),
                    storage(5, false),
                ],
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("render-wgpu skin"),
                bind_group_layouts: &[Some(&frame_layout), Some(&source_layout)],
                immediate_size: 0,
            });
            let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("render-wgpu skin"),
                layout: Some(&layout),
                module: &module(),
                entry_point: Some("cs_skin"),
                compilation_options: Default::default(),
                cache: None,
            });
            let empty = |label: &str| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size: 16,
                    usage: wgpu::BufferUsages::STORAGE,
                    mapped_at_creation: false,
                })
            };
            Kernel {
                pipeline,
                frame_layout,
                source_layout,
                empty: empty("render-wgpu skin empty"),
                empty_outputs: ["extra", "previous"]
                    .map(|name| empty(&format!("render-wgpu skin empty {name}"))),
                stride: u64::from(device.limits().min_uniform_buffer_offset_alignment)
                    .max(PARAMS_BYTES),
            }
        });
        // Rest data is written once and read by the kernel; what it writes
        // is drawn, copied for the frame before and built from by rays.
        let rest = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        let posed = wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::VERTEX
            | crate::arena::mesh_usage(device);
        Self {
            frame: FrameBuffers {
                palettes: storage_buffer(device, "render-wgpu skin palettes", 4096),
                table: storage_buffer(device, "render-wgpu skin table", 4096),
                params: uniform_buffer(device, 4096),
                group: None,
            },
            timer: kernel
                .as_ref()
                .and_then(|_| PassTimer::new(gpu, "skinning")),
            kernel,
            jobs: Vec::new(),
            groups: Vec::new(),
            flushes: 0,
            poses: 0,
            palettes: Vec::new(),
            vertices: Arena::new("render-wgpu skinned vertices", VERTEX_BYTES, posed),
            rest: Arena::new("render-wgpu skin rest", VERTEX_BYTES, rest),
            skin: Arena::new("render-wgpu skin words", 4, rest),
            rest_extra: Arena::new("render-wgpu skin rest extra", EXTRA_BYTES, rest),
        }
    }

    /// Whether this device skins on the GPU.
    pub fn available(&self) -> bool {
        self.kernel.is_some()
    }

    pub fn timing(&self) -> crate::timing::GpuPassTiming {
        self.timer
            .as_ref()
            .map_or_else(|| crate::timing::untimed("skinning"), PassTimer::readout)
    }

    /// A mesh for the GPU to pose `source` into, with room for the vertices
    /// of `cpu`, its triangles at rest, and `extra` streams when it has them.
    /// Its indices are the source's, or `own` when it draws others. None when
    /// the device has no room for it.
    pub fn mesh(
        &self,
        gpu: &Gpu,
        source: &SkinSource,
        cpu: Arc<CpuGeometry>,
        own: Option<&[u32]>,
        bounds: Aabb,
    ) -> Option<(GpuMesh, SkinTarget)> {
        let (device, queue) = (&gpu.device, &gpu.queue);
        let units = cpu.vertex_count() as u64;
        let (vertices, chunk) = self.vertices.take(device, queue, units)?;
        let extra = match &source.extra {
            Some(_) => Some(
                self.vertices
                    .range_beside(gpu, &vertices, chunk, Beside::Extra)?,
            ),
            None => None,
        };
        let shared = match own {
            Some(own) => shared_indices(gpu, own),
            None => source.indices.clone(),
        };
        let place = shared.as_ref().map(|indices| Place {
            chunk,
            index_chunk: indices.chunk,
            streams: Streams::Posed {
                extra: extra.is_some(),
            },
            base_vertex: (vertices.offset / VERTEX_BYTES) as u32,
            first_index: indices.first,
        });
        let indices = match shared {
            Some(indices) => indices.range,
            None => {
                let contents = own.map_or_else(|| cpu.indices(), Into::into);
                let descriptor = wgpu::util::BufferInitDescriptor {
                    label: Some("render-wgpu skinned indices"),
                    contents: bytemuck::cast_slice(&contents),
                    usage: wgpu::BufferUsages::INDEX | crate::arena::mesh_usage(device),
                };
                let made =
                    crate::gpu::allocating(device, || crate::gpu::buffer_init(device, &descriptor));
                BufferRange::own(made.ok()?)
            }
        };
        let count = (indices.size / 4) as u32;
        let mesh = GpuMesh {
            place,
            extra,
            skinned: Some(Default::default()),
            groups: vec![(0, 0, count)],
            ..GpuMesh::plain(vertices, indices, cpu, bounds)
        };
        let target = SkinTarget {
            chunk,
            ..Default::default()
        };
        Some((mesh, target))
    }

    /// Give `mesh` its part of the buffer of previous positions beside its
    /// vertices, unless it has it. Without room for one, it draws without
    /// motion.
    pub fn make_previous(&self, gpu: &Gpu, mesh: &mut GpuMesh, target: &SkinTarget) {
        let history = mesh.skinned.get_or_insert_default();
        if history.previous.is_none() {
            history.previous =
                (self.vertices).range_beside(gpu, &mesh.vertices, target.chunk, Beside::Previous);
        }
    }

    /// No frame draws motion: let go of the previous positions.
    pub fn forget_previous(&self) {
        self.vertices.drop_beside(Beside::Previous);
    }

    /// The number of a new pose (`GpuMesh::revision`).
    pub fn next_pose(&mut self) -> u64 {
        self.poses += 1;
        self.poses
    }

    /// Upload `primitive` at rest for skinning on the GPU, with the colours
    /// a lit splat core draws when it has them. Refused when the device has
    /// no room; the primitive is then skinned on the CPU.
    pub fn source(
        &self,
        gpu: &Gpu,
        primitive: &GlbPrimitive,
        rest: &[f32],
        lit: Option<&[f32]>,
        extra: Option<&[f32]>,
    ) -> Option<SkinSource> {
        self.kernel.as_ref()?;
        let (joints, weights) = (primitive.joints.as_ref()?, primitive.weights.as_ref()?);
        let second = primitive.second.as_ref();
        let sets = 1 + usize::from(second.is_some());
        let mut skin = Vec::with_capacity(joints.len() * sets * SKIN_WORDS);
        for (vertex, first) in joints.iter().zip(weights).enumerate() {
            let second = second.map(|second| (&second.joints[vertex], &second.weights[vertex]));
            for (joints, weights) in std::iter::once(first).chain(second) {
                skin.push(u32::from(joints[0]) | u32::from(joints[1]) << 16);
                skin.push(u32::from(joints[2]) | u32::from(joints[3]) << 16);
                skin.extend(weights.map(f32::to_bits));
            }
        }
        let morphs = primitive.morphs.as_ref().map(|morphs| {
            let ranges = skin.len();
            let deltas = (ranges + morphs.starts.len()) as u32;
            skin.extend(morphs.starts.iter().map(|start| deltas + start * 4));
            let mut targets = 0;
            for (target, delta) in &morphs.deltas {
                targets = targets.max(target + 1);
                skin.push(*target);
                skin.extend(delta.map(f32::to_bits));
            }
            (ranges, deltas as usize, targets)
        });
        let (device, queue) = (&gpu.device, &gpu.queue);
        let skin_range = self.skin.allocate(device, queue, skin.len() as u64)?;
        // The morph ranges and where their deltas start, as words of the
        // arena buffer.
        let first = (skin_range.offset / 4) as u32;
        let morphs = morphs.map(|(ranges, deltas, targets)| {
            for start in &mut skin[ranges..deltas] {
                *start += first;
            }
            (first + ranges as u32, targets)
        });
        let upload = |arena: &Arena, data: &[f32]| {
            let range = arena.allocate(device, queue, (data.len() * 4) as u64 / arena.unit)?;
            gpu.queue
                .write_buffer(&range.buffer, range.offset, bytemuck::cast_slice(data));
            Some(range)
        };
        gpu.queue.write_buffer(
            &skin_range.buffer,
            skin_range.offset,
            bytemuck::cast_slice(&skin),
        );
        let positions = (primitive.positions.iter().copied()).map(crate::convert::vec3);
        let cpu = CpuGeometry::new(positions.collect(), primitive.indices.clone());
        Some(SkinSource {
            indices: shared_indices(gpu, &primitive.indices),
            cpu: Arc::new(cpu),
            vertices: upload(&self.rest, rest)?,
            lit: match lit {
                Some(lit) => Some(upload(&self.rest, lit)?),
                None => None,
            },
            skin: skin_range,
            extra: match extra {
                Some(extra) => Some(upload(&self.rest_extra, extra)?),
                None => None,
            },
            tangents: primitive.tangents.is_some(),
            eight: second.is_some(),
            joints: joint_boxes(primitive),
            morphs,
        })
    }

    /// Add a skin's palette sets in one pose to the frame's, `joints`
    /// matrices each: the instance's, then each severed piece's.
    pub fn palettes<'a>(
        &mut self,
        joints: usize,
        sets: impl IntoIterator<Item = &'a [Mat4]>,
    ) -> PaletteSets {
        let first = self.palettes.len() as u32;
        for matrix in sets.into_iter().flatten() {
            self.palettes
                .extend([matrix.row(0), matrix.row(1), matrix.row(2)].map(|row| row.to_array()));
        }
        PaletteSets {
            first,
            joints: joints as u32,
        }
    }

    /// Queue `mesh` to be posed from `source`, with its lit colours when
    /// `lit`: its own `own` vertices by the first of `sets`, each copy by the
    /// set `target` names, all moved by the morph targets first as `weights`
    /// say; and its previous positions as `write` says, which it then has.
    #[allow(clippy::too_many_arguments)]
    pub fn queue(
        &mut self,
        source: &Arc<SkinSource>,
        lit: bool,
        sets: PaletteSets,
        weights: &[f32],
        own: usize,
        mesh: &GpuMesh,
        target: &mut SkinTarget,
        write: Write,
    ) {
        if self.kernel.is_none() {
            return;
        }
        let previous = (mesh.skinned.as_ref()).and_then(|history| history.previous.as_ref());
        // The device had no room for previous positions.
        let write = match (previous, write) {
            (None, Write::Previous | Write::Settle) => return,
            (None, _) => Write::Pose,
            (Some(_), write) => write,
        };
        // Weights for every target the deltas name, the missing ones zero.
        let moves = weights.iter().any(|weight| *weight != 0.0);
        let morphs = source.morphs.filter(|_| moves).map(|(ranges, targets)| {
            let first = self.palettes.len() as u32;
            let weight = |target: u32| weights.get(target as usize).copied().unwrap_or(0.0);
            for row in 0..targets.div_ceil(4) {
                self.palettes
                    .push([0, 1, 2, 3].map(|lane| weight(row * 4 + lane)));
            }
            (ranges, first)
        });
        let rest = match &source.lit {
            Some(colored) if lit => colored,
            _ => &source.vertices,
        };
        let extra = mesh.extra.as_ref().zip(source.extra.as_ref());
        let group = self.group([
            Some(&rest.buffer),
            Some(&source.skin.buffer),
            extra.map(|(_, rest)| &rest.buffer),
            Some(&mesh.vertices.buffer),
            extra.map(|(posed, _)| &posed.buffer),
            previous.map(|previous| &previous.buffer),
        ]);
        let first = |range: &BufferRange, unit: u64| (range.offset / unit) as u32;
        let (morph_ranges, morph_weights) = morphs.unwrap_or_default();
        let flags = u32::from(extra.is_some())
            | u32::from(source.tangents) << 1
            | u32::from(morphs.is_some()) << 2
            | u32::from(source.eight) << 3;
        let mut job = Job {
            group,
            words: [
                (mesh.vertices.size / VERTEX_BYTES) as u32,
                own as u32,
                sets.first,
                sets.joints,
                first(&mesh.vertices, VERTEX_BYTES),
                extra.map_or(0, |(posed, _)| first(posed, EXTRA_BYTES)),
                0,
                flags,
                0,
                morph_ranges,
                morph_weights,
                first(rest, VERTEX_BYTES),
                first(&source.skin, 4),
                extra.map_or(0, |(_, rest)| first(rest, EXTRA_BYTES)),
            ],
            write,
            copies: target.copies.clone(),
            _held: (source.clone(), mesh.vertices.clone()),
        };
        // The previous positions are written beside the vertices, not in
        // their place.
        if write == Write::Previous {
            self.jobs.push(job);
            return;
        }
        // A newer pose for the same vertices replaces one queued before it.
        match target.queued {
            Some((flush, at)) if flush == self.flushes => {
                job.write = self.jobs[at].write.then(write);
                self.jobs[at] = job;
            }
            _ => {
                target.queued = Some((self.flushes, self.jobs.len()));
                self.jobs.push(job);
            }
        }
    }

    /// Queue `mesh`'s vertices to be its previous ones too: it has not moved
    /// since a frame drew it.
    pub fn settle(&mut self, source: &Arc<SkinSource>, mesh: &GpuMesh, target: &mut SkinTarget) {
        let none = PaletteSets {
            first: 0,
            joints: 0,
        };
        self.queue(source, false, none, &[], 0, mesh, target, Write::Settle);
    }

    /// The place of `buffers` among the queued jobs'.
    fn group(&mut self, buffers: [Option<&wgpu::Buffer>; 6]) -> u32 {
        let same = |held: &DispatchBuffers| held.iter().map(Option::as_ref).eq(buffers);
        let held = self.groups.iter().rposition(same).unwrap_or_else(|| {
            self.groups.push(buffers.map(|buffer| buffer.cloned()));
            self.groups.len() - 1
        });
        held as u32
    }

    /// Pose every queued primitive in place: one dispatch per arena buffers
    /// they share, all in one pass, submitted at once.
    pub fn flush(&mut self, gpu: &Gpu) {
        let Some(kernel) = &self.kernel else {
            return;
        };
        if self.jobs.is_empty() {
            return;
        }
        let device = &gpu.device;
        if let Some(timer) = &mut self.timer {
            timer.collect(gpu);
        }
        self.jobs.sort_by_key(|job| job.group);
        let mut table: Vec<u32> = Vec::with_capacity(self.jobs.len() * JOB_WORDS);
        let mut workgroup_jobs = Vec::new();
        let mut copies: Vec<u32> = Vec::new();
        // Each dispatch: its buffers, first workgroup and workgroups.
        let mut dispatches: Vec<(u32, u32, u32)> = Vec::new();
        for (index, job) in self.jobs.iter().enumerate() {
            let first_workgroup = workgroup_jobs.len() as u32;
            let workgroups = job.words[0].div_ceil(WORKGROUP);
            workgroup_jobs.extend(std::iter::repeat_n(index as u32, workgroups as usize));
            match dispatches.last_mut() {
                Some((group, _, count)) if *group == job.group => *count += workgroups,
                _ => dispatches.push((job.group, first_workgroup, workgroups)),
            }
            let mut words = job.words;
            words[6] = copies.len() as u32;
            words[7] |= job.write.flags();
            words[8] = first_workgroup;
            table.extend(words);
            copies.extend(job.copies.iter().flat_map(|copies| copies.iter()));
        }
        // Each job's first copy, after the jobs and the workgroups' jobs.
        let groups_at = table.len() as u32;
        let copies_start = groups_at + workgroup_jobs.len() as u32;
        for words in table.as_chunks_mut::<JOB_WORDS>().0 {
            words[6] += copies_start;
        }
        table.extend_from_slice(&workgroup_jobs);
        table.extend_from_slice(&copies);

        let frame = &mut self.frame;
        let grow = |buffer: &mut wgpu::Buffer, bytes: u64, make: &dyn Fn(u64) -> wgpu::Buffer| {
            if bytes > buffer.size() {
                *buffer = make(bytes.next_power_of_two());
                true
            } else {
                false
            }
        };
        let mut grown = grow(
            &mut frame.palettes,
            self.palettes.len() as u64 * 16,
            &|size| storage_buffer(device, "render-wgpu skin palettes", size),
        );
        grown |= grow(&mut frame.table, table.len() as u64 * 4, &|size| {
            storage_buffer(device, "render-wgpu skin table", size)
        });
        grown |= grow(
            &mut frame.params,
            dispatches.len() as u64 * kernel.stride,
            &|size| uniform_buffer(device, size),
        );
        if grown {
            frame.group = None;
        }
        let frame_group = frame.group.get_or_insert_with(|| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu skin frame"),
                layout: &kernel.frame_layout,
                entries: &[
                    entry(0, &frame.palettes),
                    entry(1, &frame.table),
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &frame.params,
                            offset: 0,
                            size: wgpu::BufferSize::new(PARAMS_BYTES),
                        }),
                    },
                ],
            })
        });
        let mut params = vec![0u8; dispatches.len() * kernel.stride as usize];
        for (index, (_, first_workgroup, workgroups)) in dispatches.iter().enumerate() {
            let words: [u32; 8] = [
                *first_workgroup,
                (*workgroups).min(ROW_GROUPS) * WORKGROUP,
                0,
                groups_at,
                *workgroups,
                0,
                0,
                0,
            ];
            let at = index * kernel.stride as usize;
            params[at..at + PARAMS_BYTES as usize].copy_from_slice(bytemuck::cast_slice(&words));
        }
        gpu.queue
            .write_buffer(&frame.palettes, 0, bytemuck::cast_slice(&self.palettes));
        gpu.queue
            .write_buffer(&frame.table, 0, bytemuck::cast_slice(&table));
        gpu.queue.write_buffer(&frame.params, 0, &params);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("render-wgpu skin"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("render-wgpu skin"),
                timestamp_writes: self.timer.as_ref().and_then(PassTimer::compute_writes),
            });
            pass.set_pipeline(&kernel.pipeline);
            for (index, (group, _, workgroups)) in dispatches.iter().enumerate() {
                let [extra, previous] = &kernel.empty_outputs;
                let empty = [
                    &kernel.empty,
                    &kernel.empty,
                    &kernel.empty,
                    extra,
                    extra,
                    previous,
                ];
                let buffers = &self.groups[*group as usize];
                let entries: Vec<_> = (0..)
                    .zip(buffers.iter().zip(empty))
                    .map(|(binding, (buffer, empty))| {
                        entry(binding, buffer.as_ref().unwrap_or(empty))
                    })
                    .collect();
                let source = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("render-wgpu skin source"),
                    layout: &kernel.source_layout,
                    entries: &entries,
                });
                pass.set_bind_group(0, &*frame_group, &[(index as u64 * kernel.stride) as u32]);
                pass.set_bind_group(1, &source, &[]);
                pass.dispatch_workgroups(
                    (*workgroups).min(ROW_GROUPS),
                    workgroups.div_ceil(ROW_GROUPS),
                    1,
                );
            }
        }
        if let Some(timer) = &mut self.timer {
            timer.resolve(&mut encoder);
        }
        gpu.queue.submit([encoder.finish()]);
        if let Some(timer) = &mut self.timer {
            timer.submitted();
        }
        self.jobs.clear();
        self.groups.clear();
        self.palettes.clear();
        self.flushes += 1;
    }
}

/// `indices` in the device's mesh arena; none where it has none, or no room.
fn shared_indices(gpu: &Gpu, indices: &[u32]) -> Option<SharedIndices> {
    let arena = gpu.meshes.as_ref()?;
    let ranges = arena.mesh(&gpu.device, &gpu.queue, &[], bytemuck::cast_slice(indices))?;
    let place = ranges.place?;
    Some(SharedIndices {
        range: ranges.indices,
        chunk: place.index_chunk,
        first: place.first_index,
    })
}

/// Each joint's box over the rest positions of the vertices it weights,
/// and their largest morph reach, by skin joint index
/// (`SkinSource::joints`).
fn joint_boxes(primitive: &GlbPrimitive) -> Vec<(Aabb, Vec3)> {
    let (Some(joints), Some(_)) = (&primitive.joints, &primitive.weights) else {
        return Vec::new();
    };
    let second = primitive.second.iter().flat_map(|second| &second.joints);
    let count = (joints.iter().chain(second))
        .flatten()
        .map(|joint| usize::from(*joint) + 1)
        .max()
        .unwrap_or(0);
    let mut boxes = vec![(Aabb::EMPTY, Vec3::ZERO); count];
    for (vertex, position) in primitive.positions.iter().enumerate() {
        let position = crate::convert::vec3(*position);
        let reach = primitive
            .morphs
            .as_ref()
            .map_or(glam::Vec3::ZERO, |morphs| {
                glam::Vec3::from(morphs.reach(vertex))
            });
        for (joint, weight) in primitive.influences(vertex) {
            if weight > 0.0 {
                let (joint, joint_reach) = &mut boxes[usize::from(joint)];
                joint.include(position);
                *joint_reach = joint_reach.max(reach);
            }
        }
    }
    boxes
}

fn entry(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: buffer.as_entire_binding(),
    }
}

fn storage_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn uniform_buffer(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("render-wgpu skin params"),
        size,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

#[cfg(test)]
mod tests {
    use glam::Quat;

    use super::*;

    /// A vertex skinned by any blend of its joints lies within the union of
    /// its joints' boxes as the palette places them: the bounds a pose
    /// culls and fits shadows by hold every vertex the CPU skins.
    #[test]
    fn posed_joint_boxes_hold_every_skinned_vertex() {
        let mut seed = 0x2545_f491_u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as f32 / u32::MAX as f32
        };
        let joints = 6u16;
        let count = 400;
        let mut primitive = GlbPrimitive {
            positions: Vec::new(),
            normals: Vec::new(),
            uvs: None,
            uvs1: None,
            tangents: None,
            colors: None,
            joints: Some(Vec::new()),
            weights: Some(Vec::new()),
            second: Some(crate::glb::SecondInfluences {
                joints: Vec::new(),
                weights: Vec::new(),
            }),
            indices: Vec::new(),
            material: None,
            core: None,
            base: false,
            morphs: None,
            held: None,
            outside: None,
        };
        for _ in 0..count {
            primitive
                .positions
                .push([next() * 2.0 - 1.0, next() * 3.0, next() - 0.5]);
            primitive.normals.push([0.0, 1.0, 0.0]);
            let picked = [0, 1, 2, 3].map(|_| (next() * f32::from(joints)) as u16 % joints);
            let raw = [next(), next(), next() * 0.2, 0.0];
            let more = [next() * 0.4, 0.0, next() * 0.1, 0.0];
            let sum: f32 = raw.iter().chain(&more).sum();
            let second = primitive.second.as_mut().unwrap();
            second
                .joints
                .push([0, 1, 2, 3].map(|_| (next() * f32::from(joints)) as u16 % joints));
            second.weights.push(more.map(|weight| weight / sum));
            primitive.joints.as_mut().unwrap().push(picked);
            primitive
                .weights
                .as_mut()
                .unwrap()
                .push(raw.map(|weight| weight / sum));
        }
        let boxes = joint_boxes(&primitive);
        for _ in 0..20 {
            let palette: Vec<Mat4> = (0..joints)
                .map(|_| {
                    Mat4::from_scale_rotation_translation(
                        Vec3::splat(0.5 + next()),
                        Quat::from_euler(
                            glam::EulerRot::YXZ,
                            next() * 6.0,
                            next() * 6.0,
                            next() * 6.0,
                        ),
                        Vec3::new(next() * 4.0 - 2.0, next() * 4.0, next() * 4.0 - 2.0),
                    )
                })
                .collect();
            let mut bounds = Aabb::EMPTY;
            for ((joint, _), matrix) in boxes.iter().zip(&palette) {
                bounds = bounds.union(&joint.transformed(matrix));
            }
            let slack = Vec3::splat(1e-4);
            for vertex in 0..count {
                let mut matrix = Mat4::ZERO;
                for (joint, weight) in primitive.influences(vertex) {
                    if weight > 0.0 {
                        matrix += palette[usize::from(joint)] * weight;
                    }
                }
                let placed = matrix.transform_point3(Vec3::from(primitive.positions[vertex]));
                assert!(
                    placed.cmpge(bounds.min - slack).all()
                        && placed.cmple(bounds.max + slack).all(),
                    "{placed} outside {bounds:?}"
                );
            }
        }
    }
}
