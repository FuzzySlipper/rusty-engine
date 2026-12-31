//! The sea (`render_model::OceanDescriptor`), drawn from `svc-ocean`'s
//! waves: the bands transformed on the GPU at the presentation time
//! (`ocean/waves.rs`), a mesh that stands still in the sea around each
//! view's eye (`ocean/grid.rs`), and two passes over a world view. The
//! surface (`ocean_surface.wgsl`) draws after the opaque scene, over a copy
//! of it and of what blends under it (`ocean/submerged.rs`), and writes
//! depth, so what blends later lies over it; the
//! water between the eye and what it sees (`ocean_under.wgsl`) draws last,
//! where the eye may be in it.
//!
//! The maps are of the time, not of a view: every view of a frame, and a
//! reading between two frames, shares them.

use std::sync::Arc;

use glam::{DMat4, DQuat, DVec3, Mat4, Vec3};
use render_model::{OceanDescriptor, OceanDryVolumeDescriptor, OceanLook};
use render_shaders::{Entry, Features};
use svc_ocean::{Coast, CoastBeyond, SeaConditions, SeaState, BANDS, PATCH};

use crate::beside::{beside, Beside};
use crate::frame::PixelRect;
use crate::gpu::Gpu;
use crate::motion::MotionWrite;
use crate::pipelines::{guided, standard, Layouts};
use crate::shaders::Shaders;
use crate::slow_passes::{SlowPipelines, SlowWork};
use crate::target::{ColorTarget, DEPTH_FORMAT};
use crate::timing::{GpuPassTiming, PassTimer};

mod grid;
pub(crate) mod mirror;
pub(crate) mod rays;
mod shafts;
mod submerged;
pub(crate) mod waves;

use mirror::Mirror;
use rays::{Closeness, Rays, SeaMap, Told};
use shafts::Shafts;
pub(crate) use submerged::{Submerged, SURFACE_FORMAT};
use waves::{Amplitudes, Memory, Spread, Waves};

/// Rows of `Ocean` in `ocean.wgsl`: its own, two a band and four a dry
/// volume.
const DRY_VOLUMES: usize = 8;
const OWN: usize = 12;
const ROWS: usize = OWN + 2 * BANDS + 4 * DRY_VOLUMES;
/// The transform's side on a real GPU, and on a software adapter.
const SIZE: u32 = 256;
const SOFTWARE_SIZE: u32 = 64;
/// The foam pattern's side.
const PATTERN: u32 = 512;
/// How long broken water stays white: how fast the slow and the quick
/// memory of a crest sink (squeeze per second), and the squeeze a crest
/// breaks at.
const FOAM_SINKS: [f32; 2] = [0.075, 0.45];
const FOAM_SECONDS: f64 = 12.0;
const BREAKING: f32 = 0.48;
/// The surface water's drift as a share of the wind.
const DRIFT: f64 = 0.02;
/// The share of the slopes too short for any band that the two layers of
/// ripples draw, and their scales and turns (`RIPPLE_SCALES`,
/// `RIPPLE_TURNS`, `ocean_surface.wgsl`).
const RIPPLED: f64 = 0.8;
const RIPPLES: [(f64, [f64; 2]); 2] = [(10.0, [0.8, 0.6]), (26.0, [12.0 / 13.0, -5.0 / 13.0])];
/// How fast each layer runs, metres per second along x and z.
const RIPPLE_RUN: [[f64; 2]; 2] = [[0.24, 0.1], [-0.05, 0.16]];
/// The wash along a shore runs in this often, seconds.
const WASH_SECONDS: f64 = 7.0;
/// Waves stay within this many standard deviations of the mean surface
/// (`ocean.wgsl` `OCEAN_HIGHEST`).
const HIGHEST: f64 = 5.0;

/// The lattice radius of the waves that decide whether an eye is wet.
const WET_REACH: usize = 24;

const SURFACE: &str = "ocean-surface";
const UNDER: &str = "ocean-under";

/// One output frame's place of the mean surface, for the motion of the next.
#[derive(Clone, Copy)]
struct Placed {
    anchor: DVec3,
    level: f64,
    time: f64,
}

/// What a view of the sea needs beside its camera.
pub(crate) struct SeaView<'a> {
    pub eye: Vec3,
    /// The unjittered clip matrix.
    pub clip: Mat4,
    /// Near plane distance.
    pub near: f32,
    pub time: f64,
    /// Nothing of this view is shown as an output frame.
    pub reading: bool,
    /// The dry volumes and their nodes' places in the scene.
    pub dry: &'a [(Mat4, OceanDryVolumeDescriptor)],
}

/// A sea to draw from [`SeaState::start`] on. A thread works out its waves
/// meanwhile; without one to spare they are worked out as they are needed.
struct Coming {
    sea: SeaState,
    size: u32,
    thread: Option<std::thread::JoinHandle<Amplitudes>>,
}

impl Coming {
    fn new(sea: SeaState, size: u32) -> Self {
        let made = sea.clone();
        let thread = std::thread::Builder::new()
            .name("rusty-render-ocean".to_owned())
            .spawn(move || Amplitudes::new(made, size))
            .ok();
        Self { sea, size, thread }
    }

    fn amplitudes(self) -> Amplitudes {
        self.thread
            .and_then(|thread| thread.join().ok())
            .unwrap_or_else(|| Amplitudes::new(self.sea, self.size))
    }
}

struct CoastMap {
    coast: Arc<Coast>,
    view: wgpu::TextureView,
    bytes: u64,
}

/// What draws the sea into one target, made by [`Ocean::work`].
pub(crate) struct SeaPipelines {
    surface: wgpu::RenderPipeline,
    under: [wgpu::RenderPipeline; 2],
    /// Where the target's surface mirrors by rays.
    pub mirror: Option<mirror::MirrorPipelines>,
}

fn surface_pipeline(
    device: &wgpu::Device,
    layout: Option<&wgpu::PipelineLayout>,
    shader: &wgpu::ShaderModule,
    target: ColorTarget,
) -> wgpu::RenderPipeline {
    let color = |blend| wgpu::ColorTargetState {
        format: target.format,
        blend,
        write_mask: wgpu::ColorWrites::ALL,
    };
    let mut targets = guided(
        target.targets(color(None), MotionWrite::Cover),
        target.guides,
    );
    if target.ray_reflections {
        targets.push(Some(mirror::FORMAT.into()));
    }
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("render-wgpu ocean surface"),
        layout,
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_ocean"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: PATCH_BYTES,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![0 => Float32x4],
            })],
        },
        primitive: Default::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(crate::depth::NO_FARTHER),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: target.multisample(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_ocean"),
            compilation_options: Default::default(),
            targets: &targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn under_pipelines(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    target: ColorTarget,
) -> [wgpu::RenderPipeline; 2] {
    let color = |blend| wgpu::ColorTargetState {
        format: target.format,
        blend,
        write_mask: wgpu::ColorWrites::ALL,
    };
    let multisampled = target.samples > 1;
    let component = |src_factor, dst_factor| wgpu::BlendComponent {
        src_factor,
        dst_factor,
        operation: wgpu::BlendOperation::Add,
    };
    use wgpu::BlendFactor::{One, OneMinusSrcAlpha, Src, Zero};
    let blends = [
        // What the water keeps of what lies behind it.
        (
            "fs_kept",
            "fs_kept_multisampled",
            component(Zero, Src),
            component(Zero, One),
        ),
        // The light it adds, covering an open background.
        (
            "fs_added",
            "fs_added_multisampled",
            component(One, One),
            component(One, OneMinusSrcAlpha),
        ),
    ];
    blends.map(|(single, multi, color_blend, alpha)| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("render-wgpu ocean under"),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_under"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: target.multisample(),
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some(if multisampled { multi } else { single }),
                compilation_options: Default::default(),
                targets: &target
                    .targets(
                        color(Some(wgpu::BlendState {
                            color: color_blend,
                            alpha,
                        })),
                        MotionWrite::None,
                    )
                    .into_iter()
                    .enumerate()
                    .map(|(at, state)| if at == 0 { state } else { unwritten(state) })
                    .collect::<Vec<_>>(),
            }),
            multiview_mask: None,
            cache: None,
        })
    })
}

pub(crate) struct Ocean {
    waves: Waves,
    layout: wgpu::BindGroupLayout,
    /// Group 2 of the surface: the opaque scene's copies and the submerged
    /// layer (`water::sea_layout`).
    pub scene_layout: wgpu::BindGroupLayout,
    pub submerged: Submerged,
    shafts: Shafts,
    /// What it mirrors by rays, on a device that traces them.
    pub mirror: Option<Mirror>,
    /// The surface's pipeline layout, and the one with traced shadows.
    surface_layouts: [Option<wgpu::PipelineLayout>; 2],
    /// The under pass's, by single-sample or multisampled depth.
    under_layouts: [wgpu::PipelineLayout; 2],
    under_shader: wgpu::ShaderModule,
    uniform: wgpu::Buffer,
    patches: wgpu::Buffer,
    indices: wgpu::Buffer,
    samplers: [wgpu::Sampler; 2],
    pattern: wgpu::TextureView,
    /// No coast: one sample no shader reads.
    open: wgpu::TextureView,
    coast: Option<CoastMap>,
    outer_coast: Option<CoastMap>,
    bind_group: Option<((usize, usize), wgpu::BindGroup)>,

    /// The sea drawn now, and the one it becomes.
    sea: Option<OceanDescriptor>,
    coming: Option<Coming>,
    spread: Spread,
    /// The last output frame and the one before it.
    placed: [Option<Placed>; 2],
    selected: Vec<grid::Patch>,
    /// The view last prepared may see the sea from below.
    below: bool,
    /// The map of it rays read, while any look for a surface, and how many
    /// were made.
    rays: Option<Rays>,
    rays_made: u64,
    surface_timer: Option<PassTimer>,
    under_timer: Option<PassTimer>,
    timed: [bool; 2],
}

impl Ocean {
    /// Why the device draws no sea.
    pub fn refusal(gpu: &Gpu) -> Option<String> {
        Waves::refusal(gpu)
    }

    pub fn new(
        gpu: &Gpu,
        layouts: &mut Layouts,
        depth_layouts: [&wgpu::BindGroupLayout; 2],
    ) -> Self {
        let device = &gpu.device;
        let waves = Waves::new(gpu, &mut layouts.shaders);
        let texture = |binding, stages, sample_type, view_dimension| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: stages,
            ty: wgpu::BindingType::Texture {
                sample_type,
                view_dimension,
                multisampled: false,
            },
            count: None,
        };
        let filtered = wgpu::TextureSampleType::Float { filterable: true };
        let loaded = wgpu::TextureSampleType::Float { filterable: false };
        let array = wgpu::TextureViewDimension::D2Array;
        let plain = wgpu::TextureViewDimension::D2;
        let both = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let fragment = wgpu::ShaderStages::FRAGMENT;
        // `ocean_rays.wgsl` sums the bands for rays.
        let rays = wgpu::ShaderStages::COMPUTE;
        let sampler = |binding, stages| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: stages,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu ocean"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: both | rays,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(16 * ROWS as u64),
                    },
                    count: None,
                },
                texture(1, both | rays, filtered, array),
                texture(2, wgpu::ShaderStages::VERTEX, filtered, array),
                texture(3, fragment | rays, filtered, array),
                texture(4, fragment | rays, filtered, array),
                texture(5, fragment | rays, filtered, array),
                sampler(6, both | rays),
                sampler(7, fragment),
                texture(8, both | rays, loaded, plain),
                texture(9, fragment, filtered, plain),
                texture(10, both | rays, loaded, plain),
            ],
        });
        let scene_layout = crate::water::sea_layout(device);
        let surface_layout = |ray: Option<&wgpu::BindGroupLayout>| {
            let groups = [
                Some(&layouts.frame),
                Some(&layout),
                Some(&scene_layout),
                None,
                ray,
            ];
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("render-wgpu ocean surface"),
                bind_group_layouts: if ray.is_some() { &groups } else { &groups[..3] },
                immediate_size: 0,
            })
        };
        let surface_layouts = [
            Some(surface_layout(None)),
            layouts.ray.as_ref().map(|ray| surface_layout(Some(ray))),
        ];
        let submerged = Submerged::new(gpu);
        let under_layouts = depth_layouts.map(|depth| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("render-wgpu ocean under"),
                bind_group_layouts: &[
                    Some(&layouts.frame),
                    Some(&layout),
                    Some(depth),
                    Some(&submerged.layout),
                ],
                immediate_size: 0,
            })
        });
        let under_shader = standard(layouts.shaders.module(
            device,
            Entry::OceanUnder,
            Features::default(),
        ));
        let shafts = Shafts::new(gpu, &under_shader, &[Some(&layouts.frame), Some(&layout)]);
        let mirror = Mirror::new(gpu, layouts, depth_layouts);
        let buffer = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let indices = grid::indices();
        let index_buffer = buffer(
            "render-wgpu ocean patch",
            2 * indices.len() as u64,
            wgpu::BufferUsages::INDEX,
        );
        gpu.queue
            .write_buffer(&index_buffer, 0, bytemuck::cast_slice(&indices));
        let samplers = [1, 8].map(|anisotropy| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("render-wgpu ocean"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                anisotropy_clamp: anisotropy,
                ..Default::default()
            })
        });
        let pattern = pattern(gpu, &mut layouts.shaders);
        let open = coast_texture(gpu, 1, 1, &[[0.0, 0.0, 1.0, 0.0]]);
        Self {
            waves,
            layout,
            scene_layout,
            submerged,
            shafts,
            mirror,
            surface_layouts,
            under_layouts,
            under_shader,
            uniform: buffer(
                "render-wgpu ocean",
                16 * ROWS as u64,
                wgpu::BufferUsages::UNIFORM,
            ),
            patches: buffer(
                "render-wgpu ocean patches",
                1024 * PATCH_BYTES,
                wgpu::BufferUsages::VERTEX,
            ),
            indices: index_buffer,
            samplers,
            pattern,
            open,
            coast: None,
            outer_coast: None,
            bind_group: None,
            sea: None,
            coming: None,
            spread: Spread::default(),
            placed: [None; 2],
            selected: Vec::new(),
            below: false,
            rays: None,
            rays_made: 0,
            surface_timer: PassTimer::new(gpu, SURFACE),
            under_timer: PassTimer::new(gpu, UNDER),
            timed: [false; 2],
        }
    }

    /// Before an output frame's or a reading's views at a presentation time:
    /// the scene's sea and coasts.
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        sea: Option<&OceanDescriptor>,
        coast: Option<&Arc<Coast>>,
        outer_coast: Option<&Arc<Coast>>,
        presentation: f64,
        reading: bool,
    ) {
        for timer in [&mut self.surface_timer, &mut self.under_timer]
            .into_iter()
            .flatten()
        {
            timer.collect(gpu);
        }
        self.submerged.collect(gpu);
        if let Some(mirror) = &mut self.mirror {
            mirror.collect(gpu);
        }
        if let Some(rays) = &mut self.rays {
            rays.collect(gpu);
        }
        if !reading {
            self.waves.begin_frame(gpu);
            self.placed[1] = self.placed[0];
        }
        match sea {
            Some(sea) => self.follow(gpu, sea, presentation),
            None if self.sea.is_some() => {
                self.waves.clear();
                self.placed = [None; 2];
                self.bind_group = None;
                (self.sea, self.coming) = (None, None);
            }
            None => {}
        }
        let update_coast = |slot: &mut Option<CoastMap>, next: Option<&Arc<Coast>>| {
            let same = match (&*slot, next) {
                (None, None) => true,
                (Some(had), Some(next)) => Arc::ptr_eq(&had.coast, next),
                _ => false,
            };
            if !same {
                *slot = next.map(|coast| CoastMap {
                    view: coast_map(gpu, coast),
                    bytes: 16 * (coast.width * coast.length) as u64,
                    coast: Arc::clone(coast),
                });
                true
            } else {
                false
            }
        };
        let changed =
            update_coast(&mut self.coast, coast) | update_coast(&mut self.outer_coast, outer_coast);
        if changed {
            self.bind_group = None;
            self.rays_made += 1;
        }
    }

    /// Draws the scene's `sea` as it is at `presentation`, and starts on the
    /// waves of what it becomes next.
    fn follow(&mut self, gpu: &Gpu, sea: &OceanDescriptor, presentation: f64) {
        let size = if gpu.is_software() {
            SOFTWARE_SIZE
        } else {
            SIZE
        };
        let (now, next) = sea.at(presentation + sea.epoch);
        match &mut self.sea {
            Some(drawn) if drawn.sea == *now => {
                (drawn.epoch, drawn.anchor, drawn.look) = (sea.epoch, sea.anchor, sea.look);
            }
            _ => {
                let made = self.coming.take_if(|coming| coming.sea == *now);
                let made = made.unwrap_or_else(|| Coming::new(now.clone(), size));
                self.sea = Some(OceanDescriptor {
                    sea: now.clone(),
                    coming: Vec::new(),
                    ..*sea
                });
                self.spread = self.waves.set_sea(gpu, made.amplitudes());
                self.bind_group = None;
            }
        }
        if self.coming.as_ref().map(|coming| &coming.sea) != next {
            self.coming = next.map(|next| Coming::new(next.clone(), size));
        }
    }

    /// Whether there is a sea to draw.
    pub fn active(&self) -> bool {
        self.sea.is_some()
    }

    /// The sea's time at a presentation time.
    pub fn time(&self, presentation: f64) -> f64 {
        presentation + self.sea.as_ref().map_or(0.0, |sea| sea.epoch)
    }

    /// The heights in the scene no wave goes under or over at sea time `time`.
    pub fn between(&self, time: f64) -> [f32; 2] {
        let high = self.crest(time);
        let level = (self.sea.as_ref()).map_or(0.0, |sea| sea.anchor[1] + sea.sea.level(time));
        [2.0 * level as f32 - high, high]
    }

    /// The height in the scene no wave stands over at sea time `time`.
    pub fn crest(&self, time: f64) -> f32 {
        let Some(sea) = &self.sea else {
            return f32::NEG_INFINITY;
        };
        let deviation = self.spread.deviation(sea.sea.blend(time));
        (sea.anchor[1] + sea.sea.level(time) + HIGHEST * deviation) as f32
    }

    /// The share of the light a metre of the water takes, by colour.
    pub fn absorption(&self) -> [f32; 3] {
        (self.sea.as_ref()).map_or([0.0; 3], |sea| sea.look.absorption)
    }

    /// Whether an eye at `eye` is in the water at sea time `time`: under the waves
    /// `svc-ocean` says are there, and in no dry volume.
    pub fn wets(&self, eye: Vec3, time: f64, dry: &[(Mat4, OceanDryVolumeDescriptor)]) -> bool {
        let Some(sea) = &self.sea else {
            return false;
        };
        let Some((from, to)) = &self.spread.tables else {
            return false;
        };
        let state = &sea.sea;
        let place = eye.as_dvec3() - DVec3::from_array(sea.anchor);
        let level = state.level(time);
        let height = place.y - level;
        let blend = state.blend(time);
        let highest = HIGHEST * self.spread.deviation(blend);
        if height > highest || dry.iter().any(|(node, volume)| inside(eye, node, volume)) {
            return false;
        }
        let depth = state.sea.depth;
        let over = [place.x, place.z];
        let fine = self.coast.as_ref().map(|map| map.coast.as_ref());
        let outer = self.outer_coast.as_ref().map(|map| map.coast.as_ref());
        let Some(calm) = wets_calm(fine, outer, over, level, depth) else {
            return false;
        };
        if height < -highest {
            return true;
        }
        let chop = state.chop(time);
        let displacement = |q: [f64; 2]| {
            // The shortest band is ripples to an eye.
            (0..BANDS - 1).fold([0.0; 3], |sum: [f64; 3], band| {
                let of = |table| {
                    svc_ocean::direct::band(table, band, depth, chop, WET_REACH, q, time)
                        .displacement
                };
                let to = of(to);
                let from = from.as_ref().map_or(to, of);
                std::array::from_fn(|axis| {
                    sum[axis] + calm[band] * (from[axis] + (to[axis] - from[axis]) * blend)
                })
            })
        };
        // The water over the eye rested a little aside of it.
        let aside = displacement(over);
        displacement([over[0] - aside[0], over[1] - aside[2]])[1] > height
    }

    /// The lowest and highest the water stands at a presentation time.
    pub fn heights(&self, presentation: f64) -> Option<(f32, f32)> {
        let sea = self.sea.as_ref()?;
        let time = self.time(presentation);
        let level = sea.anchor[1] + sea.sea.level(time);
        let highest = HIGHEST * self.spread.deviation(sea.sea.blend(time));
        Some(((level - highest) as f32, (level + highest) as f32))
    }

    /// Where the water stands without its waves at a presentation time.
    pub fn level(&self, presentation: f64) -> Option<f32> {
        let sea = self.sea.as_ref()?;
        Some((sea.anchor[1] + sea.sea.level(self.time(presentation))) as f32)
    }

    /// Whether the view last encoded may see water from inside it.
    pub fn below(&self) -> bool {
        self.below
    }

    /// Bring the waves to `view`'s time in `encoder`, choose its patches and
    /// write what its passes read.
    pub fn encode_view(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        view: &SeaView<'_>,
    ) {
        let Some(sea) = self.sea.take() else {
            return;
        };
        let state = &sea.sea;
        let wind = mixed(state, view.time, |conditions| conditions.wind);
        self.waves.evaluate(
            gpu,
            encoder,
            view.time,
            &Memory {
                sinks: FOAM_SINKS,
                drift: wind.map(|speed| (speed * DRIFT) as f32),
                seconds: FOAM_SECONDS,
            },
            view.reading,
        );
        let now = Placed {
            anchor: DVec3::from_array(sea.anchor),
            level: state.level(view.time),
            time: view.time,
        };
        // A reading is a still: what it moves from is itself. So is the
        // first frame after a jump.
        let before = self.placed[1]
            .filter(|before| !view.reading && (0.0..=1.0).contains(&(now.time - before.time)))
            .unwrap_or(now);
        if !view.reading {
            self.placed[0] = Some(now);
        }
        let blend = state.blend(view.time);
        let Some(surface) = self.waves.surface() else {
            self.sea = Some(sea);
            return;
        };
        let eye = view.eye.as_dvec3();
        // The eye in the sea's own coordinates.
        let place = eye - now.anchor;
        let height = place.y - now.level;
        let deviation = self.spread.deviation(blend);
        let highest = HIGHEST * deviation;
        let sideways = highest * state.chop(view.time).max(0.0);
        self.below = height < highest + f64::from(view.near) * 2.0 + 0.1;
        let (_, from_origin) = grid::origin([place.x, place.z]);
        grid::select(
            from_origin,
            height,
            &(view.clip * Mat4::from_translation(view.eye)),
            [sideways + 1.0, highest + 0.5],
            &mut self.selected,
        );
        let bytes = self.selected.len() as u64 * PATCH_BYTES;
        if bytes > self.patches.size() {
            self.patches = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("render-wgpu ocean patches"),
                size: bytes.next_power_of_two(),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        gpu.queue
            .write_buffer(&self.patches, 0, bytemuck::cast_slice(&self.selected));

        let mut rows = [[0f32; 4]; ROWS];
        let moved = before.anchor - now.anchor;
        rows[0] = [
            (-height) as f32,
            (now.anchor.y + before.level - eye.y) as f32,
            state.sea.depth as f32,
            breaking(&sea.look),
        ];
        let dry = nearest_dry(eye, view.dry);
        rows[1] = [
            moved.x as f32,
            moved.y as f32,
            moved.z as f32,
            dry.len() as f32,
        ];
        if let Some(CoastMap { coast, .. }) = &self.coast {
            rows[2] = coast_row(coast, place);
            rows[3][0] = coast.width as f32;
            rows[3][1] = coast.length as f32;
            rows[11][2] = f32::from(coast.beyond == CoastBeyond::ClampEdge);
        }
        if let Some(CoastMap { coast, .. }) = &self.outer_coast {
            rows[10] = coast_row(coast, place);
            rows[11][0] = coast.width as f32;
            rows[11][1] = coast.length as f32;
            rows[11][3] = f32::from(coast.beyond == CoastBeyond::ClampEdge);
        }
        // The ripples no band carries: what the sea's whole slope variance
        // (Cox and Munk's measured line, by wind) has over the bands'.
        let speed = wind[0].hypot(wind[1]);
        let whole = 0.003 + 0.00512 * speed;
        let left = (whole - self.spread.slopes(blend)).max(0.0);
        let shortest = self.spread.shortest_slopes(blend);
        rows[3][2] = (left * (1.0 - RIPPLED)).max(0.0008) as f32;
        rows[8][0] = (0.5 * left * RIPPLED / shortest.max(1e-5)).sqrt().min(1.5) as f32;
        for (layer, (scale, [cos, sin])) in RIPPLES.into_iter().enumerate() {
            let shortest = PATCH[BANDS - 1];
            // Of the time alone, so a renderer that joins has the same.
            let [x, z] = RIPPLE_RUN[layer].map(|speed| -speed * view.time * scale / shortest);
            rows[9][2 * layer] = (cos * x + sin * z).rem_euclid(1.0) as f32;
            rows[9][2 * layer + 1] = (cos * z - sin * x).rem_euclid(1.0) as f32;
        }
        rows[3][3] = grid::FINEST as f32;
        let look = &sea.look;
        let with = |rgb: [f32; 3], w: f32| [rgb[0], rgb[1], rgb[2], w];
        rows[4] = with(look.water_color, look.foam_color[0]);
        rows[5] = with(look.absorption, look.foam_color[1]);
        rows[6] = with(look.crest_color, look.foam_color[2]);
        rows[7] = [
            from_origin[0] as f32,
            from_origin[1] as f32,
            (view.time / WASH_SECONDS).rem_euclid(1.0) as f32,
            deviation as f32,
        ];
        let size = self.waves.size() as f64;
        for (band, patch) in PATCH.iter().enumerate() {
            let turn = |metres: f64| (metres / patch).rem_euclid(1.0);
            rows[OWN + 2 * band] = [
                (turn(place.x) + 0.5 / size) as f32,
                (turn(place.z) + 0.5 / size) as f32,
                (1.0 / patch) as f32,
                (size / patch) as f32,
            ];
            rows[OWN + 1 + 2 * band] = [
                (-turn(surface.drifted[0])) as f32,
                (-turn(surface.drifted[1])) as f32,
                (std::f64::consts::TAU * svc_ocean::coast::MIDDLE / patch) as f32,
                svc_ocean::coast::SHELTERED[band] as f32,
            ];
        }
        for (slot, (node, volume)) in dry.into_iter().enumerate() {
            let at = OWN + 2 * BANDS + 4 * slot;
            rows[at..at + 4].copy_from_slice(&dry_rows(eye, node, volume));
        }
        gpu.queue
            .write_buffer(&self.uniform, 0, bytemuck::cast_slice(&rows));

        if self
            .bind_group
            .as_ref()
            .is_none_or(|(key, _)| *key != surface.key)
        {
            let coast = self.coast.as_ref().map_or(&self.open, |coast| &coast.view);
            let outer_coast = self
                .outer_coast
                .as_ref()
                .map_or(&self.open, |coast| &coast.view);
            let views = [
                surface.displacement,
                surface.previous,
                surface.gradient,
                surface.moments,
                surface.foam,
            ];
            let mut entries = vec![wgpu::BindGroupEntry {
                binding: 0,
                resource: self.uniform.as_entire_binding(),
            }];
            entries.extend(
                views
                    .iter()
                    .zip(1..)
                    .map(|(view, binding)| wgpu::BindGroupEntry {
                        binding,
                        resource: wgpu::BindingResource::TextureView(view),
                    }),
            );
            entries.extend(self.samplers.iter().zip(6..).map(|(sampler, binding)| {
                wgpu::BindGroupEntry {
                    binding,
                    resource: wgpu::BindingResource::Sampler(sampler),
                }
            }));
            entries.extend([(8, coast), (9, &self.pattern), (10, outer_coast)].map(
                |(binding, view)| wgpu::BindGroupEntry {
                    binding,
                    resource: wgpu::BindingResource::TextureView(view),
                },
            ));
            let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu ocean"),
                layout: &self.layout,
                entries: &entries,
            });
            self.bind_group = Some((surface.key, group));
        }
        self.sea = Some(sea);
    }

    /// Keep a map of the sea as close as rays `wanted` look, while there is a
    /// sea; none while none do.
    pub fn ready_rays(&mut self, gpu: &Gpu, shaders: &mut Shaders, wanted: Option<Closeness>) {
        let wanted = wanted.filter(|_| self.active());
        if self.rays.as_ref().map(|rays| rays.closeness) != wanted {
            self.rays = wanted.map(|closeness| {
                self.rays_made += 1;
                Rays::new(gpu, shaders, &self.layout, closeness)
            });
        }
    }

    /// What rays read of the sea and of its coasts, and which making of them
    /// this is.
    pub fn ray_map(&self) -> Option<(u64, &SeaMap, &wgpu::TextureView, &wgpu::TextureView)> {
        let coast = self.coast.as_ref().map_or(&self.open, |coast| &coast.view);
        let outer_coast = self
            .outer_coast
            .as_ref()
            .map_or(&self.open, |coast| &coast.view);
        Some((self.rays_made, &self.rays.as_ref()?.map, coast, outer_coast))
    }

    /// The map the rays of `view` read, after `encode_view`.
    pub fn encode_rays(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        view: &SeaView<'_>,
    ) {
        let (Some(rays), Some(sea), Some((_, group))) =
            (&mut self.rays, &self.sea, &self.bind_group)
        else {
            return;
        };
        let state = &sea.sea;
        let eye = view.eye.as_dvec3();
        let place = eye - DVec3::from_array(sea.anchor);
        let coast = self.coast.as_ref().map(|map| &map.coast);
        let outer_coast = self.outer_coast.as_ref().map(|map| &map.coast);
        let told = Told {
            eye: view.eye.to_array(),
            level: (sea.anchor[1] + state.level(view.time)) as f32,
            deviation: self.spread.deviation(state.blend(view.time)),
            look: sea.look,
            dry: nearest_dry(eye, view.dry)
                .into_iter()
                .map(|(node, volume)| dry_rows(eye, node, volume))
                .collect(),
            from_eye: (state.level(view.time) - place.y) as f32,
            coast: coast.map_or([0.0; 4], |coast| coast_row(coast, place)),
            samples: coast.map_or([0.0; 2], |coast| [coast.width as f32, coast.length as f32]),
            outer_coast: outer_coast.map_or([0.0; 4], |coast| coast_row(coast, place)),
            outer_samples: outer_coast
                .map_or([0.0; 2], |coast| [coast.width as f32, coast.length as f32]),
            clamp: [
                coast.is_some_and(|coast| coast.beyond == CoastBeyond::ClampEdge),
                outer_coast.is_some_and(|coast| coast.beyond == CoastBeyond::ClampEdge),
            ],
        };
        rays.encode(gpu, encoder, group, &told);
    }

    /// How what a view drawing into `target` needs is made.
    pub fn work(&self, target: ColorTarget) -> SlowWork {
        let surface = self.surface_layouts[usize::from(target.binds_rays())].clone();
        let under = self.under_layouts[usize::from(target.samples > 1)].clone();
        let under_shader = self.under_shader.clone();
        let mirror = (self.mirror.as_ref())
            .filter(|_| target.ray_reflections)
            .map(|mirror| mirror.work(target.samples));
        Box::new(move |device, shaders| {
            let features = Features::WATER
                .with(Features::MOTION, target.motion)
                .with(Features::GUIDES, target.guides)
                .with(Features::RAY_SHADOWS, target.ray_shadows)
                .with(Features::GLASS_RAYS, target.ray_shadows)
                .with(Features::RAY_REFLECTION, target.ray_reflections);
            let shader = standard(shaders.module(device, Entry::OceanSurface, features));
            // Either takes a driver ten seconds where it traces rays.
            std::thread::scope(|scope| {
                let mirror = mirror.map(|make| beside(scope, || make(device)));
                SlowPipelines::Sea(Box::new(SeaPipelines {
                    surface: surface_pipeline(device, surface.as_ref(), &shader, target),
                    under: under_pipelines(device, &under, &under_shader, target),
                    mirror: mirror.map(Beside::take),
                }))
            })
        })
    }

    /// The surface pass's stamps.
    pub fn surface_writes(&self) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        self.surface_timer
            .as_ref()
            .and_then(PassTimer::render_writes)
    }

    /// Draw the surface with its target's `pipelines` into a pass with depth, the frame in
    /// group 0 and what shows through it (`scene_layout`) in group 2.
    pub fn draw_surface(&self, pass: &mut wgpu::RenderPass<'_>, pipelines: &SeaPipelines) {
        let Some((_, group)) = &self.bind_group else {
            return;
        };
        if self.selected.is_empty() {
            return;
        }
        pass.set_pipeline(&pipelines.surface);
        pass.set_bind_group(1, group, &[]);
        pass.set_vertex_buffer(0, self.patches.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint16);
        pass.draw_indexed(
            0..6 * grid::CELLS * grid::CELLS,
            0,
            0..self.selected.len() as u32,
        );
    }

    pub fn resolve_surface(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if let Some(timer) = &mut self.surface_timer {
            timer.resolve(encoder);
            self.timed[0] = true;
        }
    }

    /// Before the under pass: the shafts of sunlight in the water of a view
    /// in `viewport` of a target of `size`, and group 3 of that pass, with
    /// what the view `blended` in the water.
    pub fn encode_shafts(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::BindGroup,
        size: (u32, u32),
        viewport: &PixelRect,
        blended: bool,
    ) -> Option<wgpu::BindGroup> {
        let (_, sea) = self.bind_group.as_ref()?;
        let writes = self
            .under_timer
            .as_ref()
            .and_then(|timer| timer.render_writes_between(true, false));
        self.shafts
            .encode(gpu, encoder, size, viewport, [frame, sea], writes);
        let shafts = self.shafts.views()?;
        Some(self.submerged.bind_group(gpu, blended, shafts))
    }

    pub fn under_writes(&self) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        self.under_timer
            .as_ref()
            .and_then(|timer| timer.render_writes_between(false, true))
    }

    /// Draw the water between the eye and the scene, with the frame in group
    /// 0, the view's depth in group 2 and what `encode_shafts` answered in
    /// group 3.
    pub fn draw_under(&self, pass: &mut wgpu::RenderPass<'_>, pipelines: &SeaPipelines) {
        let Some((_, group)) = &self.bind_group else {
            return;
        };
        pass.set_bind_group(1, group, &[]);
        for pipeline in &pipelines.under {
            pass.set_pipeline(pipeline);
            pass.draw(0..3, 0..1);
        }
    }

    pub fn resolve_under(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if let Some(timer) = &mut self.under_timer {
            timer.resolve(encoder);
            self.timed[1] = true;
        }
    }

    /// After the view's encoder was submitted.
    pub fn submitted(&mut self) {
        self.waves.submitted();
        self.submerged.submitted();
        if let Some(mirror) = &mut self.mirror {
            mirror.submitted();
        }
        if let Some(rays) = &mut self.rays {
            rays.submitted();
        }
        for (timer, timed) in [&mut self.surface_timer, &mut self.under_timer]
            .into_iter()
            .zip(&mut self.timed)
        {
            if let Some(timer) = timer.as_mut().filter(|_| *timed) {
                timer.submitted();
            }
            *timed = false;
        }
    }

    pub fn timings(&self) -> [GpuPassTiming; 6] {
        let timing = |timer: &Option<PassTimer>, pass| {
            timer
                .as_ref()
                .map_or_else(|| crate::timing::untimed(pass), PassTimer::readout)
        };
        [
            self.waves.timing(),
            self.submerged.timing(),
            self.rays
                .as_ref()
                .map_or_else(|| crate::timing::untimed(rays::PASS), Rays::timing),
            timing(&self.surface_timer, SURFACE),
            (self.mirror.as_ref())
                .map_or_else(|| crate::timing::untimed(mirror::PASS), Mirror::timing),
            timing(&self.under_timer, UNDER),
        ]
    }

    pub fn readout(&self) -> Option<OceanReadout> {
        self.sea.as_ref()?;
        let pattern = 8 * u64::from(PATTERN).pow(2) * 4 / 3;
        Some(OceanReadout {
            refused: None,
            size: self.waves.size(),
            patches: self.selected.len() as u32,
            foam_steps: self.waves.last_steps,
            bytes: self.waves.bytes()
                + self.submerged.bytes()
                + self.shafts.bytes()
                + self.rays.as_ref().map_or(0, Rays::bytes)
                + pattern
                + self.patches.size()
                + self.indices.size()
                + self.coast.as_ref().map_or(0, |coast| coast.bytes)
                + self.outer_coast.as_ref().map_or(0, |coast| coast.bytes),
        })
    }
}

/// The sea's cost and state (`GpuReadout::ocean`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OceanReadout {
    /// Why the device draws no sea; the rest is 0 then.
    pub refused: Option<String>,
    /// Texels along a wave band's map.
    pub size: u32,
    /// Patches of 512 triangles the last view drew.
    pub patches: u32,
    /// Moments of the sea the last evaluation ran through: 1 in a running
    /// frame, more where it found the foam again after a start or a jump.
    pub foam_steps: u32,
    /// What the sea keeps on the GPU.
    pub bytes: u64,
}

const PATCH_BYTES: u64 = std::mem::size_of::<grid::Patch>() as u64;

fn unwritten(state: Option<wgpu::ColorTargetState>) -> Option<wgpu::ColorTargetState> {
    state.map(|state| wgpu::ColorTargetState {
        write_mask: wgpu::ColorWrites::empty(),
        ..state
    })
}

/// The squeeze at which `look`'s sea foams.
fn breaking(look: &OceanLook) -> f32 {
    if look.foam <= 0.0 {
        return 1e9;
    }
    BREAKING / look.foam
}

/// A pair of the conditions' values at `time`, mixed as the waves are.
fn mixed(state: &SeaState, time: f64, value: impl Fn(&SeaConditions) -> [f64; 2]) -> [f64; 2] {
    let blend = state.blend(time);
    let to = value(&state.to).map(|v| v * blend);
    state.from.iter().fold(to, |sum, (conditions, weight)| {
        let part = value(conditions);
        [0, 1].map(|axis| sum[axis] + part[axis] * weight * (1.0 - blend))
    })
}

/// The dry volumes a view draws: all of them, or of a fleet's the nearest the
/// shader has room for, by the way from the eye to their boxes.
fn nearest_dry(
    eye: DVec3,
    dry: &[(Mat4, OceanDryVolumeDescriptor)],
) -> Vec<&(Mat4, OceanDryVolumeDescriptor)> {
    let mut nearest: Vec<_> = dry.iter().collect();
    if nearest.len() > DRY_VOLUMES {
        nearest.sort_by_cached_key(|(node, volume)| {
            let rows = dry_rows(eye, node, volume);
            let away = Vec3::from_array(std::array::from_fn(|axis| {
                (rows[axis][3].abs() - 1.0).max(0.0) * volume.half_extents[axis]
            }));
            // Whole millimetres order as well as metres do.
            (away.length() * 1000.0) as u64
        });
        nearest.truncate(DRY_VOLUMES);
    }
    nearest
}

/// A dry volume's rows: offsets from the eye to its own box, and its shape.
fn dry_rows(eye: DVec3, node: &Mat4, volume: &OceanDryVolumeDescriptor) -> [[f32; 4]; 4] {
    let [x, y, z, w] = volume.rotation.map(f64::from);
    let place = DMat4::from_translation(-eye)
        * node.as_dmat4()
        * DMat4::from_scale_rotation_translation(
            Vec3::from_array(volume.half_extents).as_dvec3(),
            DQuat::from_xyzw(x, y, z, w).normalize(),
            Vec3::from_array(volume.center).as_dvec3(),
        );
    let inverse = place.inverse();
    let row = |at: usize| inverse.row(at).as_vec4().to_array();
    [
        row(0),
        row(1),
        row(2),
        [volume.ends[0], volume.ends[1], volume.floor, 0.0],
    ]
}

/// Whether the coast allows `Ocean::wets` at sea coordinate `over`, returning
/// the wave attenuation when wet and `None` when the coast keeps the place dry.
/// Preserves the prior single-grid default behavior (dry across the partial
/// margin of a border with `share < 0.5`) when no outer coast is set.
fn wets_calm(
    fine: Option<&Coast>,
    outer: Option<&Coast>,
    over: [f64; 2],
    level: f64,
    depth: f64,
) -> Option<[f64; BANDS]> {
    if outer.is_none() {
        if fine
            .and_then(|coast| coast.at(over))
            .is_some_and(|shore| !shore.sea(level) || shore.share < 0.5)
        {
            return None;
        }
        return Some(svc_ocean::coast::resolve(fine, None, over, level, depth).calm);
    }
    let shore = svc_ocean::coast::resolve(fine, outer, over, level, depth);
    (shore.sea >= 0.5).then_some(shore.calm)
}

/// Whether `eye` is in `volume` (`ocean_dry`, `ocean.wgsl`).
fn inside(eye: Vec3, node: &Mat4, volume: &OceanDryVolumeDescriptor) -> bool {
    let rows = dry_rows(eye.as_dvec3(), node, volume);
    let [x, y, z] = [rows[0][3], rows[1][3], rows[2][3]];
    let end = volume.ends[usize::from(z > 0.0)];
    let width =
        (1.0 - (1.0 - end) * z * z) * (volume.floor + (1.0 - volume.floor) * (0.5 * y + 0.5));
    y.abs() <= 1.0 && z.abs() <= 1.0 && x.abs() <= width
}

/// `Ocean.coast` in `ocean.wgsl`, seen from `place` in the sea's coordinates.
fn coast_row(coast: &Coast, place: DVec3) -> [f32; 4] {
    [
        ((place.x - coast.origin[0]) / coast.spacing) as f32,
        ((place.z - coast.origin[1]) / coast.spacing) as f32,
        (1.0 / coast.spacing) as f32,
        (-place.y) as f32,
    ]
}

fn coast_map(gpu: &Gpu, coast: &Coast) -> wgpu::TextureView {
    let texels: Vec<[f32; 4]> = coast
        .bed
        .iter()
        .zip(&coast.shelter)
        .enumerate()
        .map(|(at, (bed, shelter))| {
            let share = coast.share.get(at).copied().unwrap_or(1.0);
            [*bed, *shelter, share, coast.sill[at]]
        })
        .collect();
    coast_texture(gpu, coast.width as u32, coast.length as u32, &texels)
}

fn coast_texture(gpu: &Gpu, width: u32, height: u32, texels: &[[f32; 4]]) -> wgpu::TextureView {
    use wgpu::util::DeviceExt as _;
    gpu.device
        .create_texture_with_data(
            &gpu.queue,
            &wgpu::TextureDescriptor {
                label: Some("render-wgpu ocean coast"),
                size: crate::target::extent(width, height),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            bytemuck::cast_slice(texels),
        )
        .create_view(&Default::default())
}

/// Foam's lace, made on the GPU (`ocean_pattern.wgsl`).
fn pattern(gpu: &Gpu, shaders: &mut Shaders) -> wgpu::TextureView {
    let device = &gpu.device;
    let module = standard(shaders.module(device, Entry::OceanPattern, Features::default()));
    let levels = PATTERN.ilog2() + 1;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("render-wgpu ocean foam pattern"),
        size: crate::target::extent(PATTERN, PATTERN),
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
        view_formats: &[],
    });
    let pipeline = |entry| {
        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("render-wgpu ocean foam pattern"),
            layout: None,
            module: &module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            cache: None,
        })
    };
    let [first, coarser] = ["cs_pattern", "cs_coarser"].map(pipeline);
    let level = |level| {
        texture.create_view(&wgpu::TextureViewDescriptor {
            base_mip_level: level,
            mip_level_count: Some(1),
            ..Default::default()
        })
    };
    let mut encoder = device.create_command_encoder(&Default::default());
    for at in 0..levels {
        let into = level(at);
        let from = (at > 0).then(|| level(at - 1));
        let pipeline = if at == 0 { &first } else { &coarser };
        let mut entries = vec![wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&into),
        }];
        if let Some(from) = &from {
            entries.push(wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(from),
            });
        }
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu ocean foam pattern"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &group, &[]);
        let groups = (PATTERN >> at).max(1).div_ceil(8);
        pass.dispatch_workgroups(groups, groups, 1);
    }
    gpu.queue.submit([encoder.finish()]);
    texture.create_view(&Default::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fleet_keeps_the_holds_nearest_the_eye_dry() {
        let volume = OceanDryVolumeDescriptor {
            node: None,
            center: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            half_extents: [4.0, 2.0, 15.0],
            ends: [1.0; 2],
            floor: 1.0,
        };
        // A line of ships, the furthest first.
        let fleet: Vec<_> = (0..12)
            .map(|at| {
                let place = Vec3::new(40.0 * (11 - at) as f32, 0.0, 0.0);
                (Mat4::from_translation(place), volume)
            })
            .collect();
        let places = |eye: DVec3, dry| {
            nearest_dry(eye, dry)
                .iter()
                .map(|(node, _)| node.w_axis.x)
                .collect::<Vec<_>>()
        };
        let aboard_the_last = places(DVec3::ZERO, &fleet);
        assert_eq!(aboard_the_last.len(), DRY_VOLUMES);
        assert_eq!(aboard_the_last[..3], [0.0, 40.0, 80.0]);
        // Off a ship's stern, that ship is the first.
        let astern = places(DVec3::new(400.0, 0.0, 30.0), &fleet);
        assert_eq!(astern[0], 400.0);
        // As few as there is room for keep their order.
        assert_eq!(places(DVec3::ZERO, &fleet[..2]), [440.0, 400.0]);
    }

    #[test]
    fn wets_preserves_single_grid_margin_and_respects_outer_and_clamped_coasts() {
        // 8 m fine grid [-32, 0] x [-32, 0] with border share = 0 along x = 0.
        let fine = Coast {
            share: vec![0.0; 25],
            ..Coast::new([-32.0, -32.0], 8.0, [5, 5], vec![-10.0; 25], vec![0.0; 25])
        };
        // Default single-grid (no outer, OpenSea): 6 m beyond the 8 m border (mapped = 0.25)
        // stays dry, matching prior behavior, while past the 8 m margin (x = 12) is open sea.
        assert!(wets_calm(Some(&fine), None, [6.0, -16.0], 0.0, 40.0).is_none());
        assert!(wets_calm(Some(&fine), None, [12.0, -16.0], 0.0, 40.0).is_some());

        // ClampEdge single-grid stays dry far past the border too.
        let clamped = Coast {
            beyond: CoastBeyond::ClampEdge,
            ..fine.clone()
        };
        assert!(wets_calm(Some(&clamped), None, [12.0, -16.0], 0.0, 40.0).is_none());

        // With a dry outer coast, both partial margin and far past the fine grid stay dry;
        // with a wet outer coast, the far side of the margin (sea = 0.75) is wet.
        let dry_outer = Coast {
            share: vec![0.0; 25],
            ..Coast::new(
                [-100.0, -100.0],
                50.0,
                [5, 5],
                vec![-10.0; 25],
                vec![0.0; 25],
            )
        };
        let wet_outer = Coast {
            share: vec![1.0; 25],
            ..dry_outer.clone()
        };
        assert!(wets_calm(Some(&fine), Some(&dry_outer), [6.0, -16.0], 0.0, 40.0).is_none());
        assert!(wets_calm(Some(&fine), Some(&dry_outer), [40.0, -16.0], 0.0, 40.0).is_none());
        assert!(wets_calm(Some(&fine), Some(&wet_outer), [6.0, -16.0], 0.0, 40.0).is_some());
    }
}
