//! Garments solved on the GPU: the loose vertices of one near character's
//! skirt, robe or cloak, moved as cloth by NeDO's learned optimizer
//! (`RendererSettingsDescriptor::garment_solving`).
//!
//! **What.** The character's GLB states it: a skinned primitive with a
//! `_HELD` value a vertex is a garment (1 follows the pose, 0 is loose), and
//! the triangles whose corners all have `_OUTSIDE` 1 are what cloth rests on.
//! A garment rests on those before it in the model too: a cloak on a skirt.
//!
//! **Where.** A garment stays a skinned primitive of its character.
//! [`Skinning`](crate::skin::Skinning) poses it with the rest; then one pass
//! takes its posed vertices as where it is held and where it is drawn to,
//! solves the loose ones, and writes them back over the posed ones. So the
//! draws, shadows, motion vectors and rays read it as they read any skinned
//! mesh, no position passes through the CPU, and a garment not solved is
//! drawn skinned. Positions are kept from the character's place, so its
//! distance from the world's origin and a move of that origin do not matter.
//!
//! **Whom.** One character at a time, the one nearest the primary camera
//! ([`Renderer::choose_wearer`]). Its tables and buffers are made on a
//! thread; it is skinned until they are there.
//!
//! **When.** Once for each interval of presentation time, however many views
//! are drawn, in substeps of about 1/240 s.
//!
//! **Cost.** A substep is a dispatch and four for each iteration,
//! whatever the number of garments: the next iteration's gradient applies
//! the last one's direction, and each kernel sums its own workgroup's part.
//! The network is a long chain of work for each vertex, so its time hardly
//! depends on how many there are; eight lanes share a vertex's.

mod mesh;
mod network;

use std::collections::BTreeSet;
use std::sync::{mpsc, Arc};

use glam::{Mat4, Vec3};
use render_model::{RenderHandle, SettingRefusal};

use crate::arena::BufferRange;
use crate::glb::{GlbModel, GlbPrimitive};
use crate::pipelines::VERTEX_FLOATS;
use crate::timing::PassTimer;
use crate::{Gpu, Renderer};

use mesh::GarmentMesh;

/// NeDO's weights (`garments/NOTICE`); a browser's download goes without.
#[cfg(not(target_arch = "wasm32"))]
const WEIGHTS: &[u8] = include_bytes!("garments/nedo.fp16.nedw");
#[cfg(target_arch = "wasm32")]
const WEIGHTS: &[u8] = &[];

const WORKGROUP: u32 = 64;
/// Vertices to a workgroup of `cs_update`.
const POOLED: u32 = 8;
/// `garments.wgsl` `Step`, in words, padded to a uniform's alignment.
const STEP_WORDS: usize = 32;
/// Rows of `state` for each vertex: the kernels' sections.
const SECTIONS: u32 = 13;
/// Rows of a garment in `frame`.
const FRAME_ROWS: usize = 7;
/// Hashed cells for the body's triangles.
const CELLS: u32 = 16_384;

/// How near the primary camera a character's garments are solved from, and
/// until, in metres. One behind the camera counts as twice as far.
const NEAR: f32 = 12.0;
const FAR: f32 = 15.0;
/// How much nearer another must be to take the solving over.
const NEARER: f32 = 0.8;

/// How many garments of the character are solved: the first the GLB lists,
/// which are the inmost. Each costs about as much as the next.
const MOST_GARMENTS: usize = 2;

/// The longest substep the solver holds together at, and how many a frame
/// has at most. A frame longer than `MOST_SECONDS` solves only so much: the
/// cloth falls a little behind rather than apart.
const SUBSTEP_SECONDS: f64 = 1.0 / 240.0;
const MOST_SUBSTEPS: u32 = 4;
/// Contacts are looked up again at the substep nearest this long after: a
/// running leg goes five centimetres in twice that, and cloth slides off the
/// triangle it touched. Twice as often shows little less of the leg.
const LOOK_SECONDS: f64 = 1.0 / 120.0;
/// A garment is worn round a limb some loose vertex of it follows this much,
/// unless it hangs from it, its held vertices there: a skirt is worn round the
/// legs, and a cloak, which hangs from the chest, round nothing.
const FOLLOWS: f32 = 0.1;
const MOST_SECONDS: f64 = 1.0 / 30.0;
/// After this long without a frame the cloth starts again from the pose.
const PAUSE_SECONDS: f64 = 0.5;
const ITERATIONS: u32 = 5;
/// A character that goes farther than this in a frame, and faster, was
/// placed elsewhere (or the world's origin was): its cloth starts again.
const LEAP_METRES: f32 = 1.0;
const LEAP_SPEED: f32 = 60.0;
/// How far loose cloth is taken to reach beyond its posed bounds, in metres.
const REACH: f32 = 0.5;

struct Garment {
    /// Its primitive, by GLB node and the primitive in the node's mesh.
    key: (u32, u32),
    /// Its cloth's vertices, and its drawn ones.
    vertices: u32,
    samples: u32,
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
    layers: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    drawn_layout: wgpu::BindGroupLayout,
    weights: wgpu::Buffer,
    biases: wgpu::Buffer,
}

/// Word offsets of `rest`'s tables and row offsets of `state`'s.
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
    /// The substep contacts were last looked up before.
    looked: u32,
}

/// The garments of one character, and what the kernels keep of them.
struct Wardrobe {
    character: RenderHandle,
    model: Arc<GlbModel>,
    /// The size its character is drawn at: the cloth's rest shape is made
    /// for it.
    size: f32,
    garments: Vec<Garment>,
    /// The primitives they rest on, and their vertices.
    bodies: Vec<((u32, u32), u32)>,
    group: wgpu::BindGroup,
    steps: wgpu::Buffer,
    stride: u64,
    frame: wgpu::Buffer,
    vertices: u32,
    body_triangles: u32,
    /// The first body vertex of the garments others rest on.
    layers: Option<u32>,
    tables: Tables,
    /// Where positions are from: the character's place in the last solve.
    /// None starts the cloth from the pose.
    anchor: Option<Vec3>,
    /// Iterations made, for which gradient section is the last one's.
    iterations: u32,
    /// Frames solved, for which body section is the last frame's.
    frames: u32,
}

/// A character's garments being made on a thread.
struct Making {
    character: RenderHandle,
    model: Arc<GlbModel>,
    size: f32,
    made: mpsc::Receiver<(Arc<Kernels>, Wardrobe)>,
}

/// The garments being solved.
#[derive(Default)]
pub(crate) struct Garments {
    kernels: Option<Arc<Kernels>>,
    making: Option<Making>,
    worn: Option<Wardrobe>,
    /// The presentation time the cloth was solved to, and whether the last
    /// frame moved it.
    solved_at: f64,
    moved: bool,
    timer: Option<PassTimer>,
    /// Solve on a software adapter too: for tests.
    in_software: bool,
}

/// A character whose garments could be solved, for `engine.renderer`.
#[derive(Debug, Clone, PartialEq)]
pub struct GarmentReadout {
    pub character: RenderHandle,
    /// How many garments it has.
    pub garments: usize,
    /// Those that follow the pose even when the others are solved: it has
    /// more than are solved of one character.
    pub over_limit: Vec<String>,
    pub drawn: GarmentsDrawn,
}

/// Whether a character's garments are solved, or why they are skinned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GarmentsDrawn {
    Solved,
    /// The setting is off, or the device refuses it.
    Off,
    /// Its tables are being made.
    Preparing,
    /// Another character is nearer.
    AnotherNearer,
    /// It is far from the camera or hidden.
    Far,
    /// A piece of it is severed.
    Severed,
}

impl GarmentsDrawn {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Solved => "solved",
            Self::Off => "off",
            Self::Preparing => "preparing",
            Self::AnotherNearer => "anotherNearer",
            Self::Far => "far",
            Self::Severed => "severed",
        }
    }
}

/// Why garments cannot be solved on this device, if they cannot.
fn refusal(gpu: &Gpu, in_software: bool) -> Option<SettingRefusal> {
    if cfg!(target_arch = "wasm32") {
        Some(SettingRefusal::NotBuilt)
    } else if gpu.is_software() && !in_software {
        Some(SettingRefusal::SoftwareAdapter)
    } else if !gpu.device.features().contains(wgpu::Features::SHADER_F16) {
        Some(SettingRefusal::NoHalfFloats)
    } else {
        None
    }
}

impl Renderer {
    pub(crate) fn garment_refusal(&self) -> Option<SettingRefusal> {
        refusal(&self.gpu, self.garments.in_software)
    }

    /// Solve garments on a software adapter, which otherwise refuses: for
    /// tests.
    #[doc(hidden)]
    pub fn solve_garments_in_software(&mut self) {
        self.garments.in_software = true;
    }

    /// Wait for the garments being made: for tests and tools, whose first
    /// frame then solves them.
    #[doc(hidden)]
    pub fn wait_for_garments(&mut self) {
        self.choose_wearer();
        if let Some(making) = self.garments.making.take() {
            if let Ok((kernels, worn)) = making.made.recv() {
                self.garments.kernels = Some(kernels);
                self.garments.worn = Some(worn);
            }
        }
    }

    /// Every character with garments, and what is drawn of them.
    pub fn garment_readout(&self) -> Vec<GarmentReadout> {
        let on = self.options.settings.garment_solving && self.garment_refusal().is_none();
        let mut characters: Vec<GarmentReadout> = self
            .tables
            .animated
            .iter()
            .filter_map(|(&character, instance)| {
                let model = self.animated_model(character)?;
                if model.garments.is_empty() {
                    return None;
                }
                let garments = &self.garments;
                let drawn = if !on {
                    GarmentsDrawn::Off
                } else if instance.cut() {
                    GarmentsDrawn::Severed
                } else if garments.wearer() == Some(character) {
                    GarmentsDrawn::Solved
                } else if garments.making.as_ref().map(|making| making.character) == Some(character)
                {
                    GarmentsDrawn::Preparing
                } else if self.wearer_distance(character).is_none_or(|far| far > NEAR) {
                    GarmentsDrawn::Far
                } else {
                    GarmentsDrawn::AnotherNearer
                };
                Some(GarmentReadout {
                    character,
                    garments: model.garments.len(),
                    over_limit: (model.garments.iter().skip(MOST_GARMENTS))
                        .map(|garment| garment.name.clone())
                        .collect(),
                    drawn,
                })
            })
            .collect();
        characters.sort_by_key(|readout| readout.character);
        characters
    }

    pub(crate) fn garment_timing(&self) -> crate::timing::GpuPassTiming {
        self.garments
            .timer
            .as_ref()
            .map_or_else(|| crate::timing::untimed("garments"), PassTimer::readout)
    }

    /// How much farther than its posed vertices a character's garment may
    /// reach, in its own space: what its bounds are grown by.
    pub(crate) fn garment_reach(&self, character: RenderHandle) -> f32 {
        match &self.garments.worn {
            Some(worn) if worn.character == character => REACH / worn.size,
            _ => 0.0,
        }
    }

    /// How far a shown character is from the primary camera, one behind it
    /// twice as far; no distance where nothing draws a primary view.
    fn wearer_distance(&self, character: RenderHandle) -> Option<f32> {
        let node = self.tables.nodes.get(&character)?;
        if !node.world_visible {
            return None;
        }
        let Some(camera) = self.primary_drawn_camera((1, 1)) else {
            return Some(0.0);
        };
        let to = node.world.transform_point3(Vec3::ZERO) - camera.pose.position;
        let behind = to.dot(camera.pose.orientation * Vec3::NEG_Z) < 0.0;
        Some(to.length() * if behind { 2.0 } else { 1.0 })
    }

    /// Whose garments are solved: the nearest of those that have any, who
    /// keeps them until another is clearly nearer.
    fn choose_wearer(&mut self) {
        let on = self.options.settings.garment_solving && self.garment_refusal().is_none();
        let current = self.garments.wearer();
        let making = self.garments.making.as_ref().map(|making| making.character);
        let mut chosen: Option<(f32, RenderHandle)> = None;
        if on {
            for (&character, instance) in &self.tables.animated {
                let garments = (self.tables.animated_assets.get(instance.slot))
                    .is_some_and(|asset| !asset.model.garments.is_empty());
                if !garments || instance.cut() {
                    continue;
                }
                let Some(mut far) = self.wearer_distance(character) else {
                    continue;
                };
                let keeps = [current, making].contains(&Some(character));
                if far > if keeps { FAR } else { NEAR } {
                    continue;
                }
                if keeps {
                    far *= NEARER;
                }
                if chosen.is_none_or(|chosen| (far, character) < chosen) {
                    chosen = Some((far, character));
                }
            }
        }
        let chosen = chosen.and_then(|(_, character)| {
            let size = self.tables.nodes.get(&character)?.world.x_axis.length();
            Some((character, self.animated_model(character)?, size))
        });
        let fits = |whose: RenderHandle, model: &Arc<GlbModel>, size: f32| {
            chosen.as_ref().is_some_and(|(character, chosen, now)| {
                *character == whose && Arc::ptr_eq(chosen, model) && (size / now - 1.0).abs() < 0.01
            })
        };
        if let Some(making) = &self.garments.making {
            if !fits(making.character, &making.model, making.size) {
                self.garments.making = None;
            } else if let Ok((kernels, worn)) = making.made.try_recv() {
                self.garments.kernels = Some(kernels);
                self.garments.worn = Some(worn);
                self.garments.making = None;
            }
        }
        let keeps = (self.garments.worn.as_ref())
            .is_some_and(|worn| fits(worn.character, &worn.model, worn.size));
        if !keeps {
            if let Some(worn) = self.garments.worn.take() {
                // Skinned again where its pose is held.
                if let Some(instance) = self.tables.animated.get_mut(&worn.character) {
                    instance.mark_pose_pending();
                }
            }
        }
        let Some((character, model, size)) = chosen else {
            return;
        };
        if self.garments.worn.is_some() || self.garments.making.is_some() {
            return;
        }
        let (send, made) = mpsc::channel();
        let device = self.gpu.device.clone();
        let queue = self.gpu.queue.clone();
        let kernels = self.garments.kernels.clone();
        let making = model.clone();
        let started = std::thread::Builder::new()
            .name("rusty-garments".to_owned())
            .spawn(move || {
                let kernels = kernels.unwrap_or_else(|| Arc::new(Kernels::new(&device, &queue)));
                let worn = Wardrobe::new(&device, &queue, &kernels, character, making, size);
                // The renderer may have chosen another meanwhile.
                let _ = send.send((kernels, worn));
            });
        if started.is_ok() {
            self.garments.making = Some(Making {
                character,
                model,
                size,
                made,
            });
        }
    }

    /// Before poses are skinned: chooses whose garments are solved, and has
    /// it skinned again when time has gone on, though its pose is held.
    pub(crate) fn ready_garments(&mut self) {
        self.choose_wearer();
        let Some(worn) = &mut self.garments.worn else {
            return;
        };
        // Another shot: it starts again from the pose.
        if self.composition.cut {
            worn.anchor = None;
        }
        if self.presentation_time != self.garments.solved_at || worn.anchor.is_none() {
            if let Some(instance) = self.tables.animated.get_mut(&worn.character) {
                instance.mark_pose_pending();
            }
        }
    }

    /// Whose garments are being solved.
    pub(crate) fn garment_wearer(&self) -> Option<RenderHandle> {
        self.garments.wearer()
    }

    /// Solve up to the presentation time, over the vertices the skinning
    /// pass just posed. Without time to solve, the cloth stays as it was.
    pub(crate) fn solve_garments(&mut self) {
        let Some(mut worn) = self.garments.worn.take() else {
            return;
        };
        let seconds = self.presentation_time - self.garments.solved_at;
        self.garments.solved_at = self.presentation_time;
        self.garments.moved = seconds != 0.0;
        if !(0.0..PAUSE_SECONDS).contains(&seconds) {
            worn.anchor = None;
        }
        if self.garments.timer.is_none() {
            self.garments.timer = PassTimer::new(&self.gpu, "garments");
        }
        let mut timer = self.garments.timer.take();
        let kernels = self.garments.kernels.clone();
        if let Some(kernels) = kernels {
            worn.solve(self, &kernels, &mut timer, seconds.min(MOST_SECONDS));
        }
        self.garments.timer = timer;
        self.garments.worn = Some(worn);
    }
}

impl Garments {
    /// Whether the next frame differs from the last though nothing in the
    /// scene does: cloth goes on swinging under a pose that stands.
    pub(crate) fn moving(&self) -> bool {
        self.making.is_some() || (self.worn.is_some() && self.moved)
    }

    fn wearer(&self) -> Option<RenderHandle> {
        self.worn.as_ref().map(|worn| worn.character)
    }
}

impl Kernels {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let (packed, functions) = network::Packed::read(WEIGHTS);
        let source = format!(
            "enable f16;\nalias h = f16;\nconst CELLS: u32 = {CELLS}u;\n\
             const POOLED: u32 = {POOLED}u;\n{}\n{functions}",
            include_str!("garments/garments.wgsl")
        );
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("render-wgpu garments"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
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
        let halves: Vec<u8> = packed
            .blocks
            .iter()
            .flatten()
            .flat_map(|value| half::f16::from_f32(*value).to_le_bytes())
            .collect();
        Self {
            pull: kernel("cs_pull", &with_drawn),
            push: kernel("cs_push", &with_drawn),
            settle: kernel("cs_settle", &alone),
            predict: kernel("cs_predict", &alone),
            gradient: kernel("cs_gradient", &alone),
            encode: kernel("cs_encode", &alone),
            update: kernel("cs_update", &alone),
            scale: kernel("cs_scale", &alone),
            clear: kernel("cs_clear", &alone),
            body: kernel("cs_body", &with_drawn),
            body_cells: kernel("cs_body_cells", &alone),
            body_near: kernel("cs_body_near", &alone),
            layers: kernel("cs_layers", &alone),
            weights: filled(device, queue, "render-wgpu garment weights", &halves),
            biases: filled(
                device,
                queue,
                "render-wgpu garment biases",
                bytemuck::cast_slice(&packed.biases),
            ),
            layout,
            drawn_layout,
        }
    }
}

const STORAGE: wgpu::BufferUsages = wgpu::BufferUsages::STORAGE.union(wgpu::BufferUsages::COPY_DST);

fn filled(device: &wgpu::Device, queue: &wgpu::Queue, label: &str, bytes: &[u8]) -> wgpu::Buffer {
    let buffer = empty(device, label, bytes.len() as u64, STORAGE);
    queue.write_buffer(&buffer, 0, bytes);
    buffer
}

fn empty(device: &wgpu::Device, label: &str, size: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage,
        mapped_at_creation: false,
    })
}

/// The bones a vertex follows, by GLB node, and how much.
fn influences<'a>(
    primitive: &'a GlbPrimitive,
    bones: &'a [usize],
    vertex: usize,
) -> impl Iterator<Item = (usize, f32)> + 'a {
    let joints = primitive.joints.as_ref().map(|joints| joints[vertex]);
    let weights = primitive.weights.as_ref().map(|weights| weights[vertex]);
    (joints.into_iter().flatten())
        .zip(weights.into_iter().flatten())
        .map(|(joint, weight)| (bones[joint as usize], weight))
}

fn most_followed(primitive: &GlbPrimitive, bones: &[usize], vertex: usize) -> usize {
    influences(primitive, bones, vertex)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(usize::MAX, |(bone, _)| bone)
}

impl Wardrobe {
    fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        kernels: &Kernels,
        character: RenderHandle,
        model: Arc<GlbModel>,
        size: f32,
    ) -> Self {
        let mut words = mesh::Words::default();
        let mut garments = Vec::new();
        let mut meshes = Vec::new();
        let mut bodies = Vec::new();
        let mut body_words = Vec::new();
        let mut worn_round: Vec<BTreeSet<usize>> = Vec::new();
        for &node in &model.order {
            let row = &model.nodes[node];
            let (Some(mesh), Some(skin)) = (row.mesh, row.skin) else {
                continue;
            };
            let bones = &model.skins[skin].joints;
            for (index, primitive) in model.meshes[mesh].iter().enumerate() {
                let key = (node as u32, index as u32);
                let solved =
                    (model.garments.iter().take(MOST_GARMENTS)).any(|garment| garment.key == key);
                let held = primitive.held.as_ref().filter(|_| solved);
                if let Some(held) = held {
                    let mesh =
                        GarmentMesh::weld(&primitive.positions, size, &primitive.indices, held);
                    words.garment(&mesh);
                    let vertices = |loose: bool| {
                        (0..held.len()).filter(move |at| (held[*at] < mesh::HELD) == loose)
                    };
                    let mut limbs: BTreeSet<usize> = vertices(true)
                        .flat_map(|vertex| influences(primitive, bones, vertex))
                        .filter(|(_, weight)| *weight >= FOLLOWS)
                        .map(|(bone, _)| bone)
                        .collect();
                    for vertex in vertices(false) {
                        limbs.remove(&most_followed(primitive, bones, vertex));
                    }
                    worn_round.push(limbs);
                    garments.push(Garment {
                        key,
                        vertices: mesh.positions.len() as u32,
                        samples: mesh.samples.len() as u32,
                    });
                    meshes.push(mesh);
                }
                let Some(outside) = &primitive.outside else {
                    continue;
                };
                // Of a garment, what follows the pose.
                let rests = |vertex: &u32| {
                    let vertex = *vertex as usize;
                    outside[vertex] >= 0.5 && held.is_none_or(|held| held[vertex] >= mesh::HELD)
                };
                let triangles: Vec<u32> = primitive
                    .indices
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .filter(|triangle| triangle.iter().all(rests))
                    .flatten()
                    .copied()
                    .collect();
                if !triangles.is_empty() {
                    let count = primitive.positions.len() as u32;
                    body_words.push([words.body(count, &triangles), count]);
                    words.limbs.extend(
                        triangles
                            .as_chunks::<3>()
                            .0
                            .iter()
                            .map(|corners| most_followed(primitive, bones, corners[0] as usize)),
                    );
                    bodies.push((key, count));
                }
            }
        }
        let layers = words.layers(&meshes);
        words.wear(&worn_round);
        let vertices = words.vertices();
        let body_vertices = words.body_vertices;
        let body_triangles = (words.body_triangles.len() / 3) as u32;
        let (rest, mut tables) = words.tables(&body_words);
        let mut rows = vertices * SECTIONS;
        let mut take = |count: u32| {
            let first = rows;
            rows += count;
            first
        };
        tables.partials = take(vertices / WORKGROUP + vertices / POOLED * network::LANES as u32);
        tables.scales = take(garments.len() as u32);
        // The triangles' middles, before the vertices.
        take(body_triangles);
        tables.body = [take(body_vertices), take(body_vertices)];

        let rest = filled(
            device,
            queue,
            "render-wgpu garment rest",
            bytemuck::cast_slice(&rest),
        );
        let state = empty(
            device,
            "render-wgpu garment state",
            u64::from(rows) * 16,
            STORAGE | wgpu::BufferUsages::COPY_SRC,
        );
        let hidden = empty(
            device,
            "render-wgpu garment channels",
            u64::from(vertices) * 2 * network::WIDTH as u64 * 2,
            STORAGE,
        );
        let frame = empty(
            device,
            "render-wgpu garment frame",
            (garments.len() * FRAME_ROWS + bodies.len()) as u64 * 16,
            STORAGE,
        );
        let grid = empty(
            device,
            "render-wgpu garment cells",
            u64::from(CELLS + body_triangles) * 4,
            STORAGE,
        );
        let stride = u64::from(device.limits().min_uniform_buffer_offset_alignment)
            .max(STEP_WORDS as u64 * 4);
        let most = garments.len() as u64 * 2
            + bodies.len() as u64
            // Contacts looked up again, and the substep before each ended.
            + 5 * u64::from(MOST_SUBSTEPS)
            + u64::from(MOST_SUBSTEPS) * (1 + 4 * u64::from(ITERATIONS));
        let steps = empty(
            device,
            "render-wgpu garment steps",
            most * stride,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let mut entries = vec![wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &steps,
                offset: 0,
                size: wgpu::BufferSize::new(STEP_WORDS as u64 * 4),
            }),
        }];
        entries.extend(
            [
                &rest,
                &kernels.weights,
                &kernels.biases,
                &state,
                &hidden,
                &frame,
                &grid,
            ]
            .iter()
            .enumerate()
            .map(|(index, buffer)| wgpu::BindGroupEntry {
                binding: index as u32 + 1,
                resource: buffer.as_entire_binding(),
            }),
        );
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu garments"),
            layout: &kernels.layout,
            entries: &entries,
        });
        Self {
            character,
            model,
            size,
            garments,
            bodies,
            group,
            steps,
            stride,
            frame,
            vertices,
            body_triangles,
            layers,
            tables,
            anchor: None,
            iterations: 0,
            // From one: the kernels keep 0 for a garment never broken.
            frames: 1,
        }
    }

    fn told(&self, dt: f32, substeps: u32, shift: Vec3, told: Told) -> [u32; STEP_WORDS] {
        let share = |substep: u32| substep as f32 / substeps as f32;
        let tables = &self.tables;
        [
            dt.to_bits(),
            share(told.substep + 1).to_bits(),
            share(told.substep).to_bits(),
            u32::from(told.apply),
            told.candidate,
            told.gradient,
            self.vertices,
            self.body_triangles,
            shift.x.to_bits(),
            shift.y.to_bits(),
            shift.z.to_bits(),
            self.frames,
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
            self.garments.len() as u32,
            self.layers.unwrap_or(0),
            share(told.looked).to_bits(),
            0,
            0,
            0,
            0,
            0,
        ]
    }

    /// Solves over `seconds`, or with none, draws the cloth as it was.
    fn solve(
        &mut self,
        renderer: &Renderer,
        kernels: &Kernels,
        timer: &mut Option<PassTimer>,
        seconds: f64,
    ) {
        let gpu = &renderer.gpu;
        let (Some(node), Some(instance)) = (
            renderer.tables.nodes.get(&self.character),
            renderer.tables.animated.get(&self.character),
        ) else {
            return;
        };
        let stream = |key: (u32, u32)| Some(&instance.skinned_mesh(key)?.vertices);
        let garments: Option<Vec<&BufferRange>> =
            self.garments.iter().map(|one| stream(one.key)).collect();
        let bodies: Option<Vec<&BufferRange>> =
            self.bodies.iter().map(|(key, _)| stream(*key)).collect();
        // The device had no room for one of them.
        let (Some(garments), Some(bodies)) = (garments, bodies) else {
            return;
        };
        let place = node.world.w_axis.truncate();
        let gone = place - self.anchor.unwrap_or(place);
        let leapt = gone.length() > LEAP_METRES
            && f64::from(gone.length()) > f64::from(LEAP_SPEED) * seconds;
        let again = self.anchor.is_none() || leapt;
        // What the last frame's positions move by, from the new anchor.
        let shift = -gone;
        self.anchor = Some(place);
        let solves = again || seconds > 0.0;
        if solves {
            self.frames += 1;
        }
        let mut world = node.world;
        world.w_axis = glam::Vec4::W;
        let inverse = world.inverse();
        let mut rows: Vec<[f32; 4]> = Vec::new();
        for stream in &garments {
            for matrix in [world, inverse] {
                rows.extend([0, 1, 2].map(|row| Mat4::row(&matrix, row).to_array()));
            }
            rows.push(first_float(stream, f32::from(u8::from(again))));
        }
        rows.extend(bodies.iter().map(|stream| first_float(stream, 0.0)));
        gpu.queue
            .write_buffer(&self.frame, 0, bytemuck::cast_slice(&rows));

        // Every dispatch: its kernel, what it is told, its workgroups and
        // whose vertices it binds.
        let groups = |count: u32| count.div_ceil(WORKGROUP);
        let all = groups(self.vertices);
        let alone = |index: usize| Told {
            garment: index as u32,
            ..Told::default()
        };
        let mut work: Vec<(&wgpu::ComputePipeline, Told, u32, Option<&BufferRange>)> = Vec::new();
        let substeps = ((seconds / SUBSTEP_SECONDS).ceil() as u32).clamp(1, MOST_SUBSTEPS);
        if solves {
            for (index, garment) in self.garments.iter().enumerate() {
                let stream = Some(garments[index]);
                work.push((
                    &kernels.pull,
                    alone(index),
                    groups(garment.vertices),
                    stream,
                ));
            }
            for (index, (_, count)) in self.bodies.iter().enumerate() {
                let stream = Some(bodies[index]);
                work.push((&kernels.body, alone(index), groups(*count), stream));
            }
        }
        // Started again, it is where the pose has it.
        if seconds > 0.0 && !again {
            let mut last = Told::default();
            let apart = (LOOK_SECONDS * f64::from(substeps) / seconds).round() as u32;
            for substep in 0..substeps {
                let look = substep.is_multiple_of(apart.max(1));
                if look && self.body_triangles > 0 {
                    if substep > 0 {
                        work.push((&kernels.settle, last, all, None));
                    }
                    last = Told {
                        looked: substep,
                        ..Told::default()
                    };
                    if self.layers.is_some() {
                        work.push((&kernels.layers, last, all, None));
                    }
                    work.push((&kernels.clear, last, groups(CELLS), None));
                    work.push((&kernels.body_cells, last, groups(self.body_triangles), None));
                    work.push((&kernels.body_near, last, all, None));
                }
                work.push((&kernels.predict, Told { substep, ..last }, all, None));
                for iteration in 0..ITERATIONS {
                    let told = Told {
                        substep,
                        apply: iteration > 0,
                        candidate: iteration % 2,
                        gradient: self.iterations % 2,
                        looked: last.looked,
                        ..Told::default()
                    };
                    self.iterations += 1;
                    work.push((&kernels.gradient, told, all, None));
                    work.push((&kernels.encode, told, all, None));
                    work.push((&kernels.update, told, self.vertices / POOLED, None));
                    work.push((&kernels.scale, told, self.garments.len() as u32, None));
                }
                // The last iteration read one section, wrote its vertices
                // moved to the other, and its direction is still to come.
                last = Told {
                    substep,
                    apply: true,
                    candidate: ITERATIONS % 2,
                    looked: last.looked,
                    ..Told::default()
                };
            }
            work.push((&kernels.settle, last, all, None));
        }
        for (index, garment) in self.garments.iter().enumerate() {
            let stream = Some(garments[index]);
            work.push((&kernels.push, alone(index), groups(garment.samples), stream));
        }

        let dt = (seconds / f64::from(substeps)) as f32;
        let mut steps = vec![0u8; work.len() * self.stride as usize];
        for ((_, told, _, _), into) in work
            .iter()
            .zip(steps.chunks_exact_mut(self.stride as usize))
        {
            let words = self.told(dt, substeps, shift, *told);
            into[..STEP_WORDS * 4].copy_from_slice(bytemuck::cast_slice(&words));
        }
        gpu.queue.write_buffer(&self.steps, 0, &steps);
        // Each arena buffer the vertices are in, bound once.
        let mut drawn: Vec<(&wgpu::Buffer, wgpu::BindGroup)> = Vec::new();
        for stream in garments.iter().chain(&bodies) {
            if drawn.iter().all(|(buffer, _)| **buffer != stream.buffer) {
                let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("render-wgpu garment vertices"),
                    layout: &kernels.drawn_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: stream.buffer.as_entire_binding(),
                    }],
                });
                drawn.push((&stream.buffer, group));
            }
        }
        if let Some(timer) = timer {
            timer.collect(gpu);
        }
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("render-wgpu garments"),
            });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("render-wgpu garments"),
                timestamp_writes: timer.as_ref().and_then(PassTimer::compute_writes),
            });
            for (index, (kernel, _, count, stream)) in work.iter().enumerate() {
                pass.set_pipeline(kernel);
                pass.set_bind_group(0, &self.group, &[(index as u64 * self.stride) as u32]);
                if let Some(stream) = stream {
                    let group = drawn
                        .iter()
                        .find(|(buffer, _)| **buffer == stream.buffer)
                        .map(|(_, group)| group);
                    pass.set_bind_group(1, group, &[]);
                }
                pass.dispatch_workgroups(*count, 1, 1);
            }
        }
        if let Some(timer) = timer {
            timer.resolve(&mut encoder);
        }
        gpu.queue.submit([encoder.finish()]);
        if let Some(timer) = timer {
            timer.submitted();
        }
    }
}

/// The row of `frame` naming a stream's first float, and `again`.
fn first_float(stream: &BufferRange, again: f32) -> [f32; 4] {
    let first = stream.offset / 4;
    [(first / 1000) as f32, again, (first % 1000) as f32, 0.0]
}

/// `garments.wgsl` steps from vertex to vertex by it.
const _: () = assert!(VERTEX_FLOATS == 12);
