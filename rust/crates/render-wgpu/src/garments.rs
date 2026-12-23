//! Garments solved on the GPU: the loose vertices of a character's skinned
//! garments, moved as cloth by NeDO's learned optimizer (#12207, an
//! experiment behind [`Renderer::simulate_garments`]; nothing calls it
//! otherwise).
//!
//! **Where.** A garment stays a skinned primitive of its character.
//! [`Skinning`](crate::skin::Skinning) poses it with the rest; then one pass
//! takes its posed vertices as where it is held and where it is drawn to,
//! solves the loose ones, and writes them back over the posed ones. So the
//! draws, shadows, motion vectors and rays read it as they read any skinned
//! mesh, no position passes through the CPU, and a garment not solved this
//! frame is drawn skinned.
//!
//! **When.** Once for each interval [`Renderer::advance_garments`] admits,
//! however many views are drawn.
//!
//! **Cost.** A substep is one dispatch and four for each iteration, whatever
//! the number of garments: the next iteration's gradient applies the last
//! one's direction, and each kernel sums its own workgroup's part.

mod mesh;
mod network;

use std::collections::BTreeSet;

use glam::Vec3;
use render_model::RenderHandle;

pub use mesh::{Fabric, GarmentMesh};

use crate::pipelines::VERTEX_FLOATS;
use crate::tables::VertexStream;
use crate::timing::PassTimer;
use crate::{Gpu, Renderer};

const WORKGROUP: u32 = 64;
/// `garments.wgsl` `Step`, in words, padded to a uniform's alignment.
const STEP_WORDS: usize = 32;
/// Rows of `state` for each vertex: the kernels' sections.
const SECTIONS: u32 = 17;
/// Rows of a garment in `frame`.
const FRAME_ROWS: usize = 7;
/// Hashed cells for each character, and their slots, for the bodies' grid
/// and the cloth's.
const CELLS: u32 = 16_384;
const SLOTS: u32 = 32;

/// One garment of one character to solve.
#[derive(Clone)]
pub struct GarmentRequest {
    pub character: RenderHandle,
    /// Its primitive, by GLB node and the primitive in the node's mesh.
    pub primitive: (u32, u32),
    /// How far each of the primitive's vertices is held to the pose: 1 held,
    /// 0 loose.
    pub held: Vec<f32>,
    pub fabric: Fabric,
    /// Cones it rests on, each between two points of joints' frames.
    pub cones: Vec<GarmentCone>,
    /// The character's primitives it rests on as they are posed, and which of
    /// their triangles: those nothing else worn covers. None leaves it the
    /// cones.
    pub body: Vec<((u32, u32), Vec<u32>)>,
}

/// A round-ended cone carried by a joint, or standing in the world: two
/// points in its frame and the radius about each.
#[derive(Clone, Debug)]
pub struct GarmentCone {
    pub joint: Option<String>,
    pub ends: [Vec3; 2],
    pub radii: [f32; 2],
}

/// How the solver steps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GarmentSettings {
    pub substeps: u32,
    pub iterations: u32,
    pub gravity: f32,
    /// Speed lost to the air, per second.
    pub damping: f32,
    /// How far off the body cloth is held, and how hard.
    pub contact_radius: f32,
    pub contact_stiffness: f32,
    pub friction: f32,
    /// Height of a level floor; none without.
    pub floor: Option<f32>,
    /// Whether the cloth holds itself off itself and other garments, and by
    /// how much.
    pub self_contact: Option<f32>,
    /// Substeps between searches for what the cloth touches of itself.
    pub search_every: u32,
    /// Below this many vertices eight lanes share each one's update; beyond,
    /// a lane to a vertex keeps a GPU busy.
    pub share_below: u32,
}

impl Default for GarmentSettings {
    fn default() -> Self {
        Self {
            substeps: 4,
            iterations: 5,
            gravity: 9.81,
            damping: 0.85,
            contact_radius: 0.005,
            contact_stiffness: 1200.0,
            friction: 0.55,
            floor: Some(0.0),
            self_contact: None,
            search_every: 2,
            share_below: 6_000,
        }
    }
}

struct Garment {
    request: GarmentRequest,
    mesh: GarmentMesh,
    /// Each cone's joint, by GLB node.
    joints: Vec<Option<usize>>,
    first: u32,
    cones_before: Vec<[f32; 4]>,
    started: bool,
    /// Its positions this frame from elsewhere, drawn in place of a solve.
    supplied: Option<Vec<Vec3>>,
}

/// A character's primitives garments rest on.
struct Body {
    garment: usize,
    key: (u32, u32),
    first: u32,
    count: u32,
}

struct Kernels {
    pull: wgpu::ComputePipeline,
    push: wgpu::ComputePipeline,
    settle: wgpu::ComputePipeline,
    predict: wgpu::ComputePipeline,
    gradient: wgpu::ComputePipeline,
    encode: wgpu::ComputePipeline,
    update: wgpu::ComputePipeline,
    scale: wgpu::ComputePipeline,
    clear: wgpu::ComputePipeline,
    body: wgpu::ComputePipeline,
    body_cells: wgpu::ComputePipeline,
    body_near: wgpu::ComputePipeline,
    cloth_cells: wgpu::ComputePipeline,
    cloth_near: wgpu::ComputePipeline,
    cloth_push: wgpu::ComputePipeline,
}

/// The garments being solved and what the kernels read.
pub(crate) struct Garments {
    settings: GarmentSettings,
    garments: Vec<Garment>,
    bodies: Vec<Body>,
    kernels: Kernels,
    drawn_layout: wgpu::BindGroupLayout,
    group: wgpu::BindGroup,
    steps: wgpu::Buffer,
    stride: u64,
    frame: wgpu::Buffer,
    state: wgpu::Buffer,
    vertices: u32,
    body_triangles: u32,
    cells: u32,
    /// Vertices to a workgroup of `update`.
    pooled: u32,
    /// Word offsets of `rest`'s tables and row offsets of `state`'s.
    tables: Tables,
    /// Seconds admitted and not yet solved.
    owed: f32,
    /// Iterations made, for which gradient section is the last one's.
    iterations: u32,
    /// Frames solved, for which body section is the last frame's.
    frames: u32,
    timer: Option<PassTimer>,
    /// Encoding and submitting the last frame's pass, in milliseconds, and
    /// its dispatches.
    pub cpu_ms: f64,
    pub dispatches: u32,
}

#[derive(Clone, Copy, Default)]
struct Tables {
    vertices: u32,
    corners: u32,
    hinges: u32,
    neighbors: u32,
    groups: u32,
    garments: u32,
    bodies: u32,
    partials: u32,
    scales: u32,
    body: [u32; 2],
}

/// What a kernel's dispatch is told beyond the frame's.
#[derive(Clone, Copy, Default)]
struct Told {
    substep: u32,
    apply: bool,
    candidate: u32,
    gradient: u32,
    garment: u32,
}

impl Renderer {
    /// Solve `requests` from the next frame on, with NeDO's `weights` (a
    /// `.nedw` file of half floats). None requested ends it: each garment is
    /// drawn skinned again from its next pose.
    pub fn simulate_garments(
        &mut self,
        weights: &[u8],
        settings: GarmentSettings,
        requests: Vec<GarmentRequest>,
    ) -> Result<(), String> {
        self.garments = None;
        if requests.is_empty() {
            return Ok(());
        }
        self.garments = Some(Box::new(Garments::new(self, weights, settings, requests)?));
        Ok(())
    }

    /// Admit `seconds` for the garments to be solved over by the next frame.
    pub fn advance_garments(&mut self, seconds: f32) {
        let Some(garments) = &mut self.garments else {
            return;
        };
        garments.owed += seconds;
        // Their characters are skinned again even when a pose is held: the
        // posed vertices are where the cloth is held.
        let characters: BTreeSet<RenderHandle> = garments
            .garments
            .iter()
            .map(|garment| garment.request.character)
            .collect();
        for character in characters {
            if let Some(instance) = self.tables.animated.get_mut(&character) {
                instance.mark_pose_pending();
            }
        }
    }

    /// Draw garment `index` at `positions` (its mesh's vertices, in the
    /// world) next frame, solved elsewhere.
    pub fn supply_garment(&mut self, index: usize, positions: Vec<Vec3>) {
        if let Some(garments) = &mut self.garments {
            garments.garments[index].supplied = Some(positions);
        }
    }

    /// Garment `index`'s welded mesh.
    pub fn garment_mesh(&self, index: usize) -> Option<&GarmentMesh> {
        Some(&self.garments.as_ref()?.garments.get(index)?.mesh)
    }

    /// Where garment `index`'s vertices are in the world, read back; waits
    /// for the GPU.
    pub fn read_garment(&self, index: usize) -> Option<Vec<Vec3>> {
        let garments = self.garments.as_ref()?;
        let garment = garments.garments.get(index)?;
        let rows = garments.read(
            &self.gpu,
            garment.first,
            garment.mesh.positions.len() as u32,
        );
        Some(
            rows.iter()
                .map(|row| Vec3::new(row[0], row[1], row[2]))
                .collect(),
        )
    }

    /// Where the pose puts the vertices of `character`'s skinned primitive
    /// `key`, in the world.
    pub fn posed_primitive(&self, character: RenderHandle, key: (u32, u32)) -> Option<Vec<Vec3>> {
        let world = self.tables.nodes.get(&character)?.world;
        let pose = self.skinned_pose(&crate::tables::MeshRef::AnimatedSkinned(
            character, key.0, key.1,
        ))?;
        Some(
            pose.positions()
                .iter()
                .map(|position| world.transform_point3(*position))
                .collect(),
        )
    }

    /// All the rows the kernels keep, and how many vertices a section has;
    /// waits for the GPU.
    pub fn read_garment_state(&self) -> Option<(u32, Vec<[f32; 4]>)> {
        let garments = self.garments.as_ref()?;
        let rows = (garments.state.size() / 16) as u32;
        Some((garments.vertices, garments.read(&self.gpu, 0, rows)))
    }

    /// The cones of garment `index` as its character stands: each end and
    /// its radius.
    pub fn garment_cones(&self, index: usize) -> Option<Vec<[f32; 4]>> {
        let garment = self.garments.as_ref()?.garments.get(index)?;
        self.placed_cones(garment)
    }

    /// Dispatches and milliseconds of CPU the last frame's garments took.
    pub fn garment_cost(&self) -> (u32, f64) {
        self.garments
            .as_ref()
            .map_or((0, 0.0), |garments| (garments.dispatches, garments.cpu_ms))
    }

    /// Milliseconds a dispatch of each kernel takes with what the last frame
    /// left, the next waiting for it as in a solve; waits for the GPU. The
    /// garments are not where they were after it.
    pub fn profile_garments(&self) -> Vec<(&'static str, f64)> {
        self.garments
            .as_ref()
            .map_or_else(Vec::new, |garments| garments.profile(&self.gpu))
    }

    /// The GPU time of the garments' pass.
    pub fn garment_timing(&self) -> Option<crate::timing::GpuPassTiming> {
        Some(self.garments.as_ref()?.timer.as_ref()?.readout())
    }

    fn placed_cones(&self, garment: &Garment) -> Option<Vec<[f32; 4]>> {
        let world = self.tables.nodes.get(&garment.request.character)?.world;
        let mut placed = Vec::with_capacity(garment.joints.len() * 2);
        for (cone, node) in garment.request.cones.iter().zip(&garment.joints) {
            let joint = match node {
                Some(node) => world * self.joint_pose_at(garment.request.character, *node)?,
                None => glam::Mat4::IDENTITY,
            };
            for (end, radius) in cone.ends.iter().zip(cone.radii) {
                placed.push(joint.transform_point3(*end).extend(radius).to_array());
            }
        }
        Some(placed)
    }

    /// Solve what is owed, over the vertices the skinning pass just posed.
    pub(crate) fn solve_garments(&mut self) {
        let Some(mut garments) = self.garments.take() else {
            return;
        };
        if garments.owed > 0.0 {
            garments.solve(self);
        }
        self.garments = Some(garments);
    }
}

impl Garments {
    fn new(
        renderer: &Renderer,
        weights: &[u8],
        settings: GarmentSettings,
        requests: Vec<GarmentRequest>,
    ) -> Result<Self, String> {
        let gpu = &renderer.gpu;
        let device = &gpu.device;
        if !device.features().contains(wgpu::Features::SHADER_F16) {
            return Err("the device has no 16-bit floats in shaders".to_owned());
        }
        let (packed, functions) = network::Packed::read(weights)?;
        let characters: BTreeSet<RenderHandle> =
            requests.iter().map(|request| request.character).collect();
        let cells = CELLS * (characters.len() as u32).next_power_of_two();
        let mut words = mesh::Words::default();
        let mut garments = Vec::new();
        let mut bodies: Vec<Body> = Vec::new();
        for request in requests {
            let refused = |what: &str| format!("garment {:?}: {what}", request.primitive);
            let model = renderer
                .animated_model(request.character)
                .ok_or_else(|| refused("its character is not here"))?;
            let drawn = |(node, primitive): (u32, u32)| {
                let row = model.nodes.get(node as usize)?;
                row.skin?;
                model.meshes[row.mesh?].get(primitive as usize)
            };
            let primitive =
                drawn(request.primitive).ok_or_else(|| refused("no skinned primitive is there"))?;
            if primitive.positions.len() != request.held.len() {
                return Err(refused(&format!(
                    "{} vertices, {} holds",
                    primitive.positions.len(),
                    request.held.len()
                )));
            }
            let mesh = GarmentMesh::weld(&primitive.positions, &primitive.indices, &request.held);
            let nodes = crate::animated::joint_nodes(&model);
            let joints = request
                .cones
                .iter()
                .map(|cone| {
                    cone.joint.as_ref().map_or(Ok(None), |joint| {
                        nodes
                            .get(joint)
                            .map(|node| Some(*node))
                            .ok_or_else(|| refused(&format!("no joint {joint}")))
                    })
                })
                .collect::<Result<_, _>>()?;
            let first = words.garment(&mesh, &request.fabric);
            let index = garments.len();
            let shared = garments
                .iter()
                .any(|other: &Garment| other.request.character == request.character);
            if !shared {
                for (key, triangles) in &request.body {
                    let key = *key;
                    let primitive =
                        drawn(key).ok_or_else(|| refused(&format!("no body {key:?}")))?;
                    let first = words.body(primitive.positions.len(), triangles);
                    bodies.push(Body {
                        garment: index,
                        key,
                        first,
                        count: primitive.positions.len() as u32,
                    });
                }
            }
            garments.push(Garment {
                request,
                mesh,
                joints,
                first,
                cones_before: Vec::new(),
                started: false,
                supplied: None,
            });
        }

        let vertices = words.vertices();
        let few = vertices < settings.share_below;
        let pooled = if few { 8 } else { WORKGROUP };
        let source = format!(
            "enable f16;\nalias h = f16;\nconst CELLS: u32 = {cells}u;\n\
             const SLOTS: u32 = {SLOTS}u;\nconst POOLED: u32 = {pooled}u;\n{}\n{functions}",
            include_str!("garments/garments.wgsl")
        );
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("render-wgpu garments"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });

        let body_vertices = words.body_vertices;
        let body_triangles = (words.body_triangles.len() / 3) as u32;
        let cones: Vec<usize> = garments
            .iter()
            .map(|garment| garment.joints.len())
            .collect();
        let body_words: Vec<[u32; 3]> = bodies
            .iter()
            .map(|body| [body.first, body.count, body.garment as u32])
            .collect();
        let frame_rows =
            garments.len() * FRAME_ROWS + bodies.len() + cones.iter().sum::<usize>() * 4;
        let first_cone = garments.len() * FRAME_ROWS + bodies.len();
        let (rest, mut tables) = words.tables(&cones, first_cone as u32, &body_words);
        let mut rows = vertices * SECTIONS;
        let mut take = |count: u32| {
            let first = rows;
            rows += count;
            first
        };
        tables.partials = take(vertices / WORKGROUP + vertices / pooled * network::LANES as u32);
        tables.scales = take(garments.len() as u32);
        tables.body = [take(body_vertices), take(body_vertices)];

        let storage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        let filled = |label, bytes: &[u8]| {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: bytes.len() as u64,
                usage: storage,
                mapped_at_creation: false,
            });
            gpu.queue.write_buffer(&buffer, 0, bytes);
            buffer
        };
        let empty = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let halves: Vec<half::f16> = packed
            .blocks
            .iter()
            .flatten()
            .map(|value| half::f16::from_f32(*value))
            .collect();
        let half_bytes: Vec<u8> = halves.iter().flat_map(|half| half.to_le_bytes()).collect();
        let rest = filled("render-wgpu garment rest", bytemuck::cast_slice(&rest));
        let weights = filled("render-wgpu garment weights", &half_bytes);
        let biases = filled(
            "render-wgpu garment biases",
            bytemuck::cast_slice(&packed.biases),
        );
        let state = empty(
            "render-wgpu garment state",
            u64::from(rows) * 16,
            storage | wgpu::BufferUsages::COPY_SRC,
        );
        let hidden = empty(
            "render-wgpu garment channels",
            u64::from(vertices) * 2 * network::WIDTH as u64 * 2,
            storage,
        );
        let frame = empty("render-wgpu garment frame", frame_rows as u64 * 16, storage);
        let grid = empty(
            "render-wgpu garment cells",
            u64::from(2 * cells * SLOTS + 3 * vertices) * 4,
            storage,
        );
        let stride = u64::from(device.limits().min_uniform_buffer_offset_alignment)
            .max(STEP_WORDS as u64 * 4);
        let most = 16
            + garments.len() as u64 * 2
            + bodies.len() as u64
            + u64::from(settings.substeps) * (5 + 5 * u64::from(settings.iterations));
        let steps = empty(
            "render-wgpu garment steps",
            most * stride,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );

        let bound = |binding, ty, dynamic| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: dynamic,
                min_binding_size: None,
            },
            count: None,
        };
        let read = wgpu::BufferBindingType::Storage { read_only: true };
        let write = wgpu::BufferBindingType::Storage { read_only: false };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu garments"),
            entries: &[
                bound(0, wgpu::BufferBindingType::Uniform, true),
                bound(1, read, false),
                bound(2, read, false),
                bound(3, read, false),
                bound(4, write, false),
                bound(5, write, false),
                bound(6, read, false),
                bound(7, write, false),
            ],
        });
        let drawn_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu garment vertices"),
            entries: &[bound(0, write, false)],
        });
        fn whole(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry {
                binding,
                resource: buffer.as_entire_binding(),
            }
        }
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu garments"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &steps,
                        offset: 0,
                        size: wgpu::BufferSize::new(STEP_WORDS as u64 * 4),
                    }),
                },
                whole(1, &rest),
                whole(2, &weights),
                whole(3, &biases),
                whole(4, &state),
                whole(5, &hidden),
                whole(6, &frame),
                whole(7, &grid),
            ],
        });
        let alone = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu garments"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let with_drawn = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu garment vertices"),
            bind_group_layouts: &[Some(&layout), Some(&drawn_layout)],
            immediate_size: 0,
        });
        let kernel = |entry: &str, layout: &wgpu::PipelineLayout| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: wgpu::PipelineCompilationOptions {
                    // Each is written before it is read.
                    zero_initialize_workgroup_memory: false,
                    ..Default::default()
                },
                cache: None,
            })
        };
        let kernels = Kernels {
            pull: kernel("cs_pull", &with_drawn),
            push: kernel("cs_push", &with_drawn),
            settle: kernel("cs_settle", &alone),
            predict: kernel("cs_predict", &alone),
            gradient: kernel("cs_gradient", &alone),
            encode: kernel("cs_encode", &alone),
            update: kernel(if few { "cs_update_shared" } else { "cs_update" }, &alone),
            scale: kernel("cs_scale", &alone),
            clear: kernel("cs_clear", &alone),
            body: kernel("cs_body", &with_drawn),
            body_cells: kernel("cs_body_cells", &alone),
            body_near: kernel("cs_body_near", &alone),
            cloth_cells: kernel("cs_cloth_cells", &alone),
            cloth_near: kernel("cs_cloth_near", &alone),
            cloth_push: kernel("cs_cloth_push", &alone),
        };
        Ok(Self {
            settings,
            garments,
            bodies,
            kernels,
            drawn_layout,
            group,
            steps,
            stride,
            frame,
            state,
            vertices,
            body_triangles,
            cells,
            pooled,
            tables,
            owed: 0.0,
            iterations: 0,
            frames: 0,
            timer: PassTimer::new(gpu, "garments"),
            cpu_ms: 0.0,
            dispatches: 0,
        })
    }

    fn told(&self, dt: f32, told: Told) -> [u32; STEP_WORDS] {
        let settings = &self.settings;
        let share = |substep: u32| substep as f32 / settings.substeps as f32;
        let query: f32 = 0.06;
        let flags = u32::from(settings.floor.is_some())
            | u32::from(self.body_triangles > 0) << 1
            | u32::from(settings.self_contact.is_some()) << 2;
        let tables = &self.tables;
        let cloth = settings.self_contact.unwrap_or(0.0);
        [
            dt.to_bits(),
            share(told.substep + 1).to_bits(),
            share(told.substep).to_bits(),
            u32::from(told.apply),
            told.candidate,
            told.gradient,
            self.vertices,
            flags,
            settings.gravity.to_bits(),
            settings.damping.to_bits(),
            settings.contact_radius.to_bits(),
            settings.contact_stiffness.to_bits(),
            settings.friction.to_bits(),
            // A centimetre a second.
            (0.01 * dt).to_bits(),
            // What NeDO's truncation keeps an update under.
            0.0085_f32.ln().to_bits(),
            settings.floor.unwrap_or(0.0).to_bits(),
            tables.vertices,
            tables.corners,
            tables.hinges,
            tables.neighbors,
            tables.groups,
            tables.garments,
            tables.bodies,
            told.garment,
            tables.partials,
            tables.scales,
            tables.body[(self.frames % 2) as usize],
            tables.body[((self.frames + 1) % 2) as usize],
            cloth.to_bits(),
            settings.contact_stiffness.to_bits(),
            query.to_bits(),
            self.garments.len() as u32,
        ]
    }

    fn solve(&mut self, renderer: &Renderer) {
        let began = crate::Instant::now();
        let gpu = &renderer.gpu;
        let settings = self.settings;
        let dt = std::mem::take(&mut self.owed) / settings.substeps as f32;
        if let Some(timer) = &mut self.timer {
            timer.collect(gpu);
        }
        // Where each garment's and body's posed vertices are, and its
        // character's place.
        let mut rows: Vec<[f32; 4]> = Vec::new();
        let mut streams: Vec<VertexStream> = Vec::new();
        let mut cones = Vec::new();
        for garment in &mut self.garments {
            let character = garment.request.character;
            let (Some(node), Some(instance)) = (
                renderer.tables.nodes.get(&character),
                renderer.tables.animated.get(&character),
            ) else {
                return;
            };
            let Some(mesh) = instance.skinned_mesh(garment.request.primitive) else {
                return;
            };
            let world = node.world;
            let inverse = world.inverse();
            for matrix in [world, inverse] {
                rows.extend([0, 1, 2].map(|row| matrix.row(row).to_array()));
            }
            rows.push(first_float(
                &mesh.vertices,
                f32::from(u8::from(!garment.started)),
            ));
            streams.push(mesh.vertices.clone());
            let now = renderer.placed_cones(garment).unwrap_or_default();
            if !garment.started || garment.cones_before.len() != now.len() {
                garment.cones_before.clone_from(&now);
            }
            for (before, after) in garment
                .cones_before
                .as_chunks::<2>()
                .0
                .iter()
                .zip(now.as_chunks::<2>().0)
            {
                cones.extend([before[0], before[1], after[0], after[1]]);
            }
            garment.cones_before = now;
            garment.started = true;
        }
        let mut body_streams = Vec::new();
        for body in &self.bodies {
            let character = self.garments[body.garment].request.character;
            let Some(mesh) = renderer
                .tables
                .animated
                .get(&character)
                .and_then(|instance| instance.skinned_mesh(body.key))
            else {
                return;
            };
            rows.push(first_float(&mesh.vertices, 0.0));
            body_streams.push(mesh.vertices.clone());
        }
        rows.extend(cones);
        gpu.queue
            .write_buffer(&self.frame, 0, bytemuck::cast_slice(&rows));

        // Every dispatch: its kernel, what it is told, its workgroups and
        // whose vertices it binds.
        let kernels = &self.kernels;
        let groups = |count: u32| count.div_ceil(WORKGROUP);
        let all = groups(self.vertices);
        let mut work: Vec<(&wgpu::ComputePipeline, Told, u32, Option<&VertexStream>)> = Vec::new();
        for (index, garment) in self.garments.iter().enumerate() {
            let told = Told {
                garment: index as u32,
                ..Told::default()
            };
            work.push((
                &kernels.pull,
                told,
                groups(garment.mesh.positions.len() as u32),
                Some(&streams[index]),
            ));
        }
        let supplied = self
            .garments
            .iter()
            .any(|garment| garment.supplied.is_some());
        if self.body_triangles > 0 && !supplied {
            for (index, body) in self.bodies.iter().enumerate() {
                let told = Told {
                    garment: index as u32,
                    ..Told::default()
                };
                work.push((
                    &kernels.body,
                    told,
                    groups(body.count),
                    Some(&body_streams[index]),
                ));
            }
            let told = Told {
                gradient: self.body_triangles,
                ..Told::default()
            };
            work.push((&kernels.clear, told, groups(self.cells), None));
            work.push((&kernels.body_cells, told, groups(self.body_triangles), None));
            work.push((&kernels.body_near, told, all, None));
        }
        let mut last = Told::default();
        for substep in 0..settings.substeps {
            if supplied {
                break;
            }
            work.push((&kernels.predict, Told { substep, ..last }, all, None));
            if settings.self_contact.is_some() && substep % settings.search_every == 0 {
                let told = Told {
                    candidate: 1,
                    ..Told::default()
                };
                work.push((&kernels.clear, told, groups(self.cells), None));
                work.push((&kernels.cloth_cells, told, all, None));
                work.push((&kernels.cloth_near, told, all, None));
            }
            for iteration in 0..settings.iterations {
                let told = Told {
                    substep,
                    apply: iteration > 0,
                    candidate: iteration % 2,
                    gradient: self.iterations % 2,
                    garment: 0,
                };
                self.iterations += 1;
                if settings.self_contact.is_some() {
                    work.push((&kernels.cloth_push, told, all, None));
                }
                work.push((&kernels.gradient, told, all, None));
                work.push((&kernels.encode, told, all, None));
                work.push((
                    &kernels.update,
                    told,
                    self.vertices.div_ceil(self.pooled),
                    None,
                ));
                work.push((&kernels.scale, told, self.garments.len() as u32, None));
            }
            // The last iteration read one section, wrote its vertices moved
            // to the other, and its direction is still to come.
            last = Told {
                substep,
                apply: true,
                candidate: settings.iterations % 2,
                ..Told::default()
            };
        }
        if !supplied {
            work.push((&kernels.settle, last, all, None));
        }
        for (index, garment) in self.garments.iter().enumerate() {
            let told = Told {
                garment: index as u32,
                ..Told::default()
            };
            work.push((
                &kernels.push,
                told,
                groups(garment.mesh.samples.len() as u32),
                Some(&streams[index]),
            ));
        }

        let mut steps = vec![0u8; work.len() * self.stride as usize];
        for ((_, told, _, _), into) in work
            .iter()
            .zip(steps.chunks_exact_mut(self.stride as usize))
        {
            into[..STEP_WORDS * 4].copy_from_slice(bytemuck::cast_slice(&self.told(dt, *told)));
        }
        gpu.queue.write_buffer(&self.steps, 0, &steps);
        // Each arena buffer the vertices are in, bound once.
        let mut drawn: Vec<(wgpu::Buffer, wgpu::BindGroup)> = Vec::new();
        for stream in streams.iter().chain(&body_streams) {
            if drawn.iter().all(|(buffer, _)| *buffer != stream.buffer) {
                let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("render-wgpu garment vertices"),
                    layout: &self.drawn_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: stream.buffer.as_entire_binding(),
                    }],
                });
                drawn.push((stream.buffer.clone(), group));
            }
        }
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("render-wgpu garments"),
            });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("render-wgpu garments"),
                timestamp_writes: self.timer.as_ref().and_then(PassTimer::compute_writes),
            });
            for (index, (kernel, _, count, stream)) in work.iter().enumerate() {
                pass.set_pipeline(kernel);
                pass.set_bind_group(0, &self.group, &[(index as u64 * self.stride) as u32]);
                if let Some(stream) = stream {
                    let group = drawn
                        .iter()
                        .find(|(buffer, _)| *buffer == stream.buffer)
                        .map(|(_, group)| group);
                    pass.set_bind_group(1, group, &[]);
                }
                pass.dispatch_workgroups(*count, 1, 1);
            }
        }
        if let Some(timer) = &mut self.timer {
            timer.resolve(&mut encoder);
        }
        self.dispatches = work.len() as u32;
        // Positions solved elsewhere go in before the pass that draws them.
        for garment in &mut self.garments {
            if let Some(positions) = garment.supplied.take() {
                let rows: Vec<[f32; 4]> = positions
                    .iter()
                    .map(|position| position.extend(0.0).to_array())
                    .collect();
                gpu.queue.write_buffer(
                    &self.state,
                    u64::from(garment.first) * 16,
                    bytemuck::cast_slice(&rows),
                );
            }
        }
        gpu.queue.submit([encoder.finish()]);
        if let Some(timer) = &mut self.timer {
            timer.submitted();
        }
        self.frames += 1;
        self.cpu_ms = began.elapsed().as_secs_f64() * 1000.0;
    }

    fn profile(&self, gpu: &Gpu) -> Vec<(&'static str, f64)> {
        const TIMES: u32 = 200;
        let kernels = &self.kernels;
        let all = self.vertices.div_ceil(WORKGROUP);
        let told = Told {
            gradient: self.body_triangles,
            ..Told::default()
        };
        let mut rows = vec![
            ("predict", &kernels.predict, all, Told::default()),
            ("gradient", &kernels.gradient, all, Told::default()),
            ("encode", &kernels.encode, all, Told::default()),
            (
                "update",
                &kernels.update,
                self.vertices.div_ceil(self.pooled),
                Told::default(),
            ),
            (
                "scale",
                &kernels.scale,
                self.garments.len() as u32,
                Told::default(),
            ),
        ];
        if self.body_triangles > 0 {
            rows.extend([
                (
                    "clear",
                    &kernels.clear,
                    self.cells.div_ceil(WORKGROUP),
                    told,
                ),
                (
                    "body cells",
                    &kernels.body_cells,
                    self.body_triangles.div_ceil(WORKGROUP),
                    told,
                ),
                ("body near", &kernels.body_near, all, told),
            ]);
        }
        if self.settings.self_contact.is_some() {
            let told = Told {
                candidate: 1,
                ..Told::default()
            };
            rows.extend([
                ("cloth cells", &kernels.cloth_cells, all, told),
                ("cloth near", &kernels.cloth_near, all, told),
                ("cloth push", &kernels.cloth_push, all, Told::default()),
            ]);
        }
        rows.into_iter()
            .map(|(name, kernel, groups, told)| {
                gpu.queue.write_buffer(
                    &self.steps,
                    0,
                    bytemuck::cast_slice(&self.told(1.0 / 240.0, told)),
                );
                let run = |times: u32| {
                    let mut encoder = gpu.device.create_command_encoder(&Default::default());
                    {
                        let mut pass = encoder.begin_compute_pass(&Default::default());
                        pass.set_pipeline(kernel);
                        pass.set_bind_group(0, &self.group, &[0]);
                        for _ in 0..times {
                            pass.dispatch_workgroups(groups, 1, 1);
                        }
                    }
                    let began = crate::Instant::now();
                    gpu.queue.submit([encoder.finish()]);
                    gpu.wait();
                    began.elapsed().as_secs_f64() * 1000.0
                };
                // Once to bring the clocks up; the least of a few after.
                run(TIMES);
                let least = |times| (0..5).map(|_| run(times)).fold(f64::MAX, f64::min);
                (name, (least(2 * TIMES) - least(TIMES)) / f64::from(TIMES))
            })
            .collect()
    }

    /// `count` rows of `state` from `first`, once the GPU has them.
    fn read(&self, gpu: &Gpu, first: u32, count: u32) -> Vec<[f32; 4]> {
        let size = u64::from(count) * 16;
        let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render-wgpu garment reading"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&self.state, u64::from(first) * 16, &staging, 0, size);
        gpu.queue.submit([encoder.finish()]);
        staging.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
        let bytes = staging.slice(..).get_mapped_range();
        bytemuck::cast_slice(&bytes.expect("mapped above")[..]).to_vec()
    }
}

/// The row of `frame` naming a stream's first float, and `again`.
fn first_float(stream: &VertexStream, again: f32) -> [f32; 4] {
    let first = stream.offset / 4;
    [(first / 1000) as f32, again, (first % 1000) as f32, 0.0]
}

/// `garments.wgsl` steps from vertex to vertex by it.
const _: () = assert!(VERTEX_FLOATS == 12);
