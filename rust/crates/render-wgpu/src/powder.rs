//! Powder smoke in the open air (`powder.wgsl`, `powder_view.wgsl`): the
//! scene's Gaussian clouds of it (`PowderSmokeDescriptor`), drawn as one
//! volume that light goes through.
//!
//! Each world view keeps five boxes of 64 by 32 by 64 cells: four round its
//! eye, each three times the last's size, from 0.35 m cells within ten metres
//! to 9.5 m ones out to 300, and one over all the smoke there is, which is
//! what a battle a kilometre off is drawn from. Every frame the clouds are added up in them, each
//! widened by a box's cells so that a small cloud is not lost between two,
//! and each cell with smoke finds its light, through the scene's shadows and
//! the smoke. Then a picture half the view's size is marched through them as
//! far as the world drawn there, its smoke broken up by billows finer than
//! the cells, joined with the frames before and drawn over the world. A still
//! (`still.rs`), which has none, marches each ray several times instead.
//!
//! The clouds are the committed scene's. What a renderer keeps of its own is
//! the wake of what goes through the smoke (the fog's stirrers), which fills
//! again in seconds and does not cross into a snapshot.
//!
//! It draws after the world's opaque and blended surfaces and water, and
//! before soft particles, precipitation, the finish pass's analytic fog and the
//! temporal stage, to which it gives its motion and a part of the reactive
//! mask. The soft particles behind some of it are dimmed by as much
//! (`smoke_leaves` in `effects.wgsl`).

use glam::{Mat4, Vec3};
use render_model::{FogStirrerDescriptor, PowderSmokeDescriptor, SmokeCloud};
use render_shaders::{Entry, Features};

use crate::camera::CameraMatrices;
use crate::effects::SeenSmoke;
use crate::frame::PixelRect;
use crate::motion::MotionWrite;
use crate::pipelines::standard;
use crate::shaders::Shaders;
use crate::target::ColorTarget;
use crate::timing::{GpuPassTiming, PassTimer};
use crate::volumetric_fog::PASS_TURNS;
use crate::Gpu;

/// As in `powder_common.wgsl`.
const LEVELS: usize = 5;
const CELLS: [u32; 3] = [64, 32, 64];
const BRICK: u32 = 8;
const BRICKS: [usize; 3] = [8, 4, 8];
const BOX_BRICKS: usize = 256;
const STIRRERS: usize = 32;
/// The side of the finest box's cells, metres, and of each next one's by the
/// last's.
const FINEST: f32 = 0.35;
const COARSER: f32 = 3.0;
/// The steps the box over all the smoke grows in.
const GROWING: f32 = 1.25;
/// Over how many cells at its sides a box gives way to the next: the smoke is
/// kept that far inside where a box can hold its height.
const EDGE: f32 = 4.5;
/// The most clouds drawn, the thickest to the eye.
const CLOUDS: usize = 2048;
/// How far a cloud is drawn from its middle, in deviations.
const REACH: f32 = 3.5;
const PARAMS_WORDS: usize = LEVELS * 8 + 4 * 4 + 16 + 3 * 4 + STIRRERS * 8;
const CLOUD_WORDS: usize = 12;
const NOISE_SIDE: u32 = 64;
const CELL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const FAR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;
/// A blast this fast leaves no smoke in it, metres per second.
const PARTING: f32 = 10.0;
/// The share of a pixel's new march joined to its history each frame.
const WEIGHT: f32 = 0.14;
/// In place of a frame's phase of the steps: a still marches them at several.
const STILL: f32 = 1.0;
/// A camera that moves farther than this in one frame has cut, metres.
const CUT: f32 = 20.0;
/// A view unused for this many smoky views is let go.
const KEPT: u64 = 240;
const WORKGROUP: [u32; 3] = [4, 4, 4];

/// The scene's smoke, and what goes through it.
pub(crate) struct SmokeScene<'a> {
    pub smoke: &'a PowderSmokeDescriptor,
    pub stirrers: Vec<FogStirrerDescriptor>,
    /// Metres per second.
    pub wind: Vec3,
    pub time: f64,
}

/// The view it is drawn for.
pub(crate) struct SmokeView<'a> {
    pub camera: Option<&'a str>,
    pub viewport: PixelRect,
    pub matrices: &'a CameraMatrices,
    pub samples: u32,
    /// The world's depth, for group 2.
    pub depth: &'a wgpu::BindGroup,
    /// The ray scene, for group 4, where rays trace the sun (`ready_traced`).
    pub rays: Option<&'a wgpu::BindGroup>,
    /// A reading leaves the view's own cells and history as they are.
    pub reading: bool,
    /// A still has no frames before it.
    pub still: bool,
}

/// One view's cells and pictures.
struct ViewState {
    camera: Option<String>,
    viewport: PixelRect,
    /// The cells of the last frame, and those the next writes.
    cells: [wgpu::TextureView; 2],
    light: wgpu::TextureView,
    size: [u32; 2],
    marched: [wgpu::TextureView; 2],
    /// The gathered picture of the last frame, and the next.
    pictures: [wgpu::TextureView; 2],
    boxes: [Cells; LEVELS],
    view_proj: Mat4,
    eye: Vec3,
    time: f64,
    frames: u32,
    used: u64,
    /// Which of the pictures was gathered last, and its group to draw over
    /// the world.
    shown: usize,
    over: Option<wgpu::BindGroup>,
}

/// The powder smoke's state (`GpuReadout::powder_smoke`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PowderSmokeReadout {
    /// Why the device draws none.
    pub refused: Option<String>,
    /// The clouds the scene has.
    pub clouds: u32,
    /// What the smoke keeps on the GPU, for every view.
    pub bytes: u64,
}

struct Pipelines {
    fill: wgpu::ComputePipeline,
    lit: Lit,
    /// `lit` for a view whose sun rays trace: a cell and a surface behind the
    /// smoke send one toward it. Made with the rest while the renderer traces
    /// them, or else when a view first does.
    traced: Option<Lit>,
    gather: wgpu::RenderPipeline,
}

/// The passes that read the scene's lights.
struct Lit {
    light: wgpu::ComputePipeline,
    /// By whether the view's depth is multisampled.
    march: [wgpu::RenderPipeline; 2],
}

pub(crate) struct Powder {
    pipelines: Pipelines,
    layouts: Layouts,
    /// The view's shader, without and with a motion target, then the same for a
    /// view with distance fog (FOG_APART).
    shaders: [wgpu::ShaderModule; 4],
    over: Vec<(ColorTarget, wgpu::RenderPipeline)>,
    params: wgpu::Buffer,
    viewport: wgpu::Buffer,
    bricks: wgpu::Buffer,
    noise: wgpu::TextureView,
    smooth: wgpu::Sampler,
    tiling: wgpu::Sampler,
    views: Vec<ViewState>,
    drawn: u64,
    timer: Option<PassTimer>,
}

struct Layouts {
    fill: wgpu::BindGroupLayout,
    light: wgpu::BindGroupLayout,
    march: wgpu::BindGroupLayout,
    gather: wgpu::BindGroupLayout,
    over: wgpu::BindGroupLayout,
    over_pipeline: [wgpu::PipelineLayout; 2],
}

#[derive(Clone, Copy)]
enum Binding {
    Uniform,
    Read,
    Volume,
    Picture,
    Sampler,
    WriteCells,
}

fn layout(
    device: &wgpu::Device,
    label: &str,
    stage: wgpu::ShaderStages,
    bindings: &[(u32, Binding)],
) -> wgpu::BindGroupLayout {
    use wgpu::TextureViewDimension::{D2, D3};
    let entries: Vec<_> = bindings
        .iter()
        .map(|&(binding, kind)| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: stage,
            ty: match kind {
                Binding::Uniform | Binding::Read => wgpu::BindingType::Buffer {
                    ty: match kind {
                        Binding::Uniform => wgpu::BufferBindingType::Uniform,
                        _ => wgpu::BufferBindingType::Storage { read_only: true },
                    },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                Binding::Volume | Binding::Picture => wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: if matches!(kind, Binding::Volume) {
                        D3
                    } else {
                        D2
                    },
                    multisampled: false,
                },
                Binding::Sampler => wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                Binding::WriteCells => wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format: CELL_FORMAT,
                    view_dimension: D3,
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

#[derive(Clone, Copy)]
enum Bound<'a> {
    Buffer(&'a wgpu::Buffer),
    View(&'a wgpu::TextureView),
    Sampler(&'a wgpu::Sampler),
}

fn group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    bound: &[(u32, Bound<'_>)],
) -> wgpu::BindGroup {
    let entries: Vec<_> = bound
        .iter()
        .map(|(binding, bound)| wgpu::BindGroupEntry {
            binding: *binding,
            resource: match bound {
                Bound::Buffer(buffer) => buffer.as_entire_binding(),
                Bound::View(view) => wgpu::BindingResource::TextureView(view),
                Bound::Sampler(sampler) => wgpu::BindingResource::Sampler(sampler),
            },
        })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("render-wgpu powder smoke"),
        layout,
        entries: &entries,
    })
}

fn volume(device: &wgpu::Device, [width, height, deep]: [u32; 3]) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("render-wgpu powder smoke cells"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: deep,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: CELL_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

fn picture(
    device: &wgpu::Device,
    [width, height]: [u32; 2],
    format: wgpu::TextureFormat,
) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("render-wgpu powder smoke picture"),
            size: crate::target::extent(width, height),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

/// The bind groups of a view's that the smoke's passes take: the frame's, and
/// the world's depth, single-sample and multisampled.
pub(crate) struct SceneLayouts {
    pub frame: wgpu::BindGroupLayout,
    pub depth: [wgpu::BindGroupLayout; 2],
    /// The ray scene's, while rays trace the sun's shadows.
    pub rays: Option<wgpu::BindGroupLayout>,
}

const LABEL: &str = "render-wgpu powder smoke";

fn pipeline_layout(
    device: &wgpu::Device,
    groups: &[Option<&wgpu::BindGroupLayout>],
) -> wgpu::PipelineLayout {
    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(LABEL),
        bind_group_layouts: groups,
        immediate_size: 0,
    })
}

fn kernel(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    entry: &str,
    groups: &[Option<&wgpu::BindGroupLayout>],
) -> wgpu::ComputePipeline {
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(entry),
        layout: Some(&pipeline_layout(device, groups)),
        module,
        entry_point: Some(entry),
        compilation_options: Default::default(),
        cache: None,
    })
}

/// A pass over the whole of a picture of `formats`.
fn covering(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    entry: &str,
    groups: &[Option<&wgpu::BindGroupLayout>],
    formats: &[wgpu::TextureFormat],
) -> wgpu::RenderPipeline {
    let targets: Vec<Option<wgpu::ColorTargetState>> = (formats.iter())
        .map(|format| Some((*format).into()))
        .collect();
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(entry),
        layout: Some(&pipeline_layout(device, groups)),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("vs_whole"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

const PICTURES: [wgpu::TextureFormat; 2] = [CELL_FORMAT, FAR_FORMAT];

impl Lit {
    fn new(
        device: &wgpu::Device,
        [cells, view]: [&wgpu::ShaderModule; 2],
        scene: &SceneLayouts,
        [light, march]: [&wgpu::BindGroupLayout; 2],
        rays: Option<&wgpu::BindGroupLayout>,
    ) -> Self {
        let groups = |own, depth| [Some(&scene.frame), Some(own), depth, None, rays];
        // Without rays, no more groups than what is bound.
        let march = |kind: usize, entry| {
            let groups = groups(march, Some(&scene.depth[kind]));
            let bound = if rays.is_some() { 5 } else { 3 };
            covering(device, view, entry, &groups[..bound], &PICTURES)
        };
        let bound = if rays.is_some() { 5 } else { 2 };
        Self {
            light: kernel(device, cells, "cs_light", &groups(light, None)[..bound]),
            march: [march(0, "fs_march"), march(1, "fs_march_multisampled")],
        }
    }

    fn traced(
        device: &wgpu::Device,
        shaders: &mut Shaders,
        scene: &SceneLayouts,
        own: [&wgpu::BindGroupLayout; 2],
    ) -> Option<Self> {
        let rays = scene.rays.as_ref()?;
        let [cells, view] = [Entry::PowderCells, Entry::PowderView]
            .map(|entry| standard(shaders.module(device, entry, Features::GLASS_RAYS)));
        Some(Self::new(device, [&cells, &view], scene, own, Some(rays)))
    }
}

impl Powder {
    /// Why `gpu` draws no powder smoke, if it does not.
    pub fn refusal(gpu: &Gpu) -> Option<String> {
        if gpu.is_software() {
            return Some("a software adapter draws no powder smoke".to_owned());
        }
        gpu.compute_refusal(WORKGROUP, 0)
    }

    pub fn new(
        gpu: &Gpu,
        shaders: &mut Shaders,
        scene: &SceneLayouts,
        targets: &[ColorTarget],
    ) -> Self {
        let frame_layout = &scene.frame;
        use Binding::{Picture, Read, Sampler, Uniform, Volume, WriteCells};
        let device = &gpu.device;
        let (compute, fragment) = (wgpu::ShaderStages::COMPUTE, wgpu::ShaderStages::FRAGMENT);
        let label = LABEL;
        let fill = layout(
            device,
            label,
            compute,
            &[
                (0, Uniform),
                (2, Read),
                (3, WriteCells),
                (4, Volume),
                (5, Sampler),
            ],
        );
        let light = layout(
            device,
            label,
            compute,
            &[
                (0, Uniform),
                (2, Read),
                (5, Sampler),
                (6, Volume),
                (7, WriteCells),
            ],
        );
        let march = layout(
            device,
            label,
            fragment,
            &[
                (0, Uniform),
                (2, Read),
                (5, Sampler),
                (6, Volume),
                (9, Volume),
                (10, Volume),
                (11, Sampler),
            ],
        );
        let gather = layout(
            device,
            label,
            fragment,
            &[
                (0, Uniform),
                (5, Sampler),
                (12, Picture),
                (13, Picture),
                (14, Picture),
            ],
        );
        let over = layout(
            device,
            label,
            fragment,
            &[
                (0, Uniform),
                (2, Read),
                (5, Sampler),
                (6, Volume),
                (9, Volume),
                (10, Volume),
                (11, Sampler),
                (12, Picture),
                (13, Picture),
            ],
        );
        let cells = standard(shaders.module(device, Entry::PowderCells, Features::default()));
        let view = standard(shaders.module(device, Entry::PowderView, Features::default()));
        let shown = [
            Features::default(),
            Features::MOTION,
            Features::FOG_APART,
            Features::FOG_APART | Features::MOTION,
        ]
        .map(|features| standard(shaders.module(device, Entry::PowderView, features)));
        let own = [&light, &march];
        let pipelines = Pipelines {
            fill: kernel(
                device,
                &cells,
                "cs_fill",
                &[Some(frame_layout), Some(&fill)],
            ),
            lit: Lit::new(device, [&cells, &view], scene, own, None),
            traced: Lit::traced(device, shaders, scene, own),
            gather: covering(
                device,
                &view,
                "fs_gather",
                &[Some(frame_layout), Some(&gather)],
                &PICTURES[..1],
            ),
        };
        let noise = noise(gpu, &cells);
        let buffer = |size: usize, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size as u64 * 4,
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let sampler = |address| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(label),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                address_mode_u: address,
                address_mode_v: address,
                address_mode_w: address,
                ..Default::default()
            })
        };
        let over_pipeline = (scene.depth.each_ref())
            .map(|depth| pipeline_layout(device, &[Some(frame_layout), Some(&over), Some(depth)]));
        let mut made = Self {
            pipelines,
            layouts: Layouts {
                fill,
                light,
                march,
                gather,
                over,
                over_pipeline,
            },
            shaders: shown,
            over: Vec::new(),
            params: buffer(PARAMS_WORDS, wgpu::BufferUsages::UNIFORM),
            viewport: SeenSmoke::viewport(device),
            bricks: buffer(2 * LEVELS * BOX_BRICKS, wgpu::BufferUsages::STORAGE),
            noise,
            smooth: sampler(wgpu::AddressMode::ClampToEdge),
            tiling: sampler(wgpu::AddressMode::Repeat),
            views: Vec::new(),
            drawn: 0,
            timer: PassTimer::new(gpu, "powder-smoke"),
        };
        for target in targets {
            made.ready_over(device, *target);
        }
        made
    }

    pub fn timing(&self) -> Option<GpuPassTiming> {
        self.timer.as_ref().map(PassTimer::readout)
    }

    pub fn bytes(&self) -> u64 {
        let texture = |view: &wgpu::TextureView| {
            let texture = view.texture();
            let size = texture.size();
            u64::from(size.width * size.height * size.depth_or_array_layers)
                * u64::from(texture.format().block_copy_size(None).unwrap_or(0))
        };
        let views = (self.views.iter()).flat_map(|view| {
            (view.cells.iter().chain([&view.light]))
                .chain(&view.marched)
                .chain(&view.pictures)
        });
        views.map(texture).sum::<u64>() + texture(&self.noise) + self.bricks.size()
    }

    pub fn submitted(&mut self) {
        if let Some(timer) = &mut self.timer {
            timer.submitted();
        }
    }

    /// Fill and light the view's cells and march its picture, for `draw`.
    /// `frame` is the pass's frame bind group. False where no smoke is near
    /// enough to draw.
    pub fn encode(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::BindGroup,
        view: &SmokeView<'_>,
        scene: &SmokeScene<'_>,
    ) -> Option<usize> {
        let eye = view.matrices.eye;
        let boxes = boxes(eye, &scene.smoke.clouds.0);
        let binned = Binned::new(&boxes, eye, &scene.smoke.clouds.0);
        if binned.clouds == 0 {
            return None;
        }
        if let Some(timer) = &mut self.timer {
            timer.collect(gpu);
        }
        self.hold(gpu, &binned);
        let index = self.view_for(gpu, view);
        self.write_params(gpu, index, view, scene, &boxes);
        let device = &gpu.device;
        let state = &self.views[index];
        let (params, smooth) = (Bound::Buffer(&self.params), Bound::Sampler(&self.smooth));
        let fill = group(
            device,
            &self.layouts.fill,
            &[
                (0, params),
                (2, Bound::Buffer(&self.bricks)),
                (3, Bound::View(&state.cells[1])),
                (4, Bound::View(&state.cells[0])),
                (5, smooth),
            ],
        );
        let light = group(
            device,
            &self.layouts.light,
            &[
                (0, Bound::Buffer(&self.params)),
                (2, Bound::Buffer(&self.bricks)),
                (5, Bound::Sampler(&self.smooth)),
                (6, Bound::View(&state.cells[1])),
                (7, Bound::View(&state.light)),
            ],
        );
        let march = group(
            device,
            &self.layouts.march,
            &[
                (0, Bound::Buffer(&self.params)),
                (2, Bound::Buffer(&self.bricks)),
                (5, Bound::Sampler(&self.smooth)),
                (6, Bound::View(&state.cells[1])),
                (9, Bound::View(&state.light)),
                (10, Bound::View(&self.noise)),
                (11, Bound::Sampler(&self.tiling)),
            ],
        );
        let gather = group(
            device,
            &self.layouts.gather,
            &[
                (0, Bound::Buffer(&self.params)),
                (5, Bound::Sampler(&self.smooth)),
                (12, Bound::View(&state.marched[0])),
                (13, Bound::View(&state.marched[1])),
                (14, Bound::View(&state.pictures[0])),
            ],
        );
        let over = group(
            device,
            &self.layouts.over,
            &[
                (0, Bound::Buffer(&self.params)),
                (2, Bound::Buffer(&self.bricks)),
                (5, Bound::Sampler(&self.smooth)),
                (6, Bound::View(&state.cells[1])),
                (9, Bound::View(&state.light)),
                (10, Bound::View(&self.noise)),
                (11, Bound::Sampler(&self.tiling)),
                (12, Bound::View(&state.pictures[1])),
                (13, Bound::View(&state.marched[1])),
            ],
        );
        let traced = self.pipelines.traced.as_ref().zip(view.rays);
        let lit = traced.map_or(&self.pipelines.lit, |(lit, _)| lit);
        for (pipeline, own, first) in [
            (&self.pipelines.fill, &fill, true),
            (&lit.light, &light, false),
        ] {
            let stamps = (self.timer.as_ref())
                .filter(|_| first)
                .and_then(|timer| timer.compute_writes_between(true, false));
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("render-wgpu powder smoke cells"),
                timestamp_writes: stamps,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, frame, &[]);
            pass.set_bind_group(1, own, &[]);
            if let Some((_, rays)) = traced {
                pass.set_bind_group(4, rays, &[]);
            }
            let [x, y, z] = CELLS.map(|side| side / WORKGROUP[0]);
            pass.dispatch_workgroups(x, y, z * LEVELS as u32);
        }
        let kind = usize::from(view.samples > 1);
        for (targets, pipeline, own, depth) in [
            (
                &state.marched[..],
                &lit.march[kind],
                &march,
                Some(view.depth),
            ),
            (&state.pictures[1..], &self.pipelines.gather, &gather, None),
        ] {
            let attachments: Vec<_> = targets
                .iter()
                .map(|view| {
                    Some(wgpu::RenderPassColorAttachment {
                        view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })
                })
                .collect();
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("render-wgpu powder smoke march"),
                color_attachments: &attachments,
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, frame, &[]);
            pass.set_bind_group(1, own, &[]);
            if let Some(depth) = depth {
                pass.set_bind_group(2, depth, &[]);
            }
            if let Some((_, rays)) = traced {
                pass.set_bind_group(4, rays, &[]);
            }
            pass.draw(0..3, 0..1);
        }
        let state = &mut self.views[index];
        state.over = Some(over);
        state.shown = 1;
        if !view.reading {
            state.shown = 0;
            state.cells.swap(0, 1);
            state.pictures.swap(0, 1);
            state.boxes = boxes;
            state.view_proj = view.matrices.view_proj;
            state.eye = eye;
            state.time = scene.time;
            state.frames = state.frames.saturating_add(1);
        }
        Some(index)
    }

    /// Make what a view takes whose sun rays trace, if it was not made with
    /// the rest.
    pub fn ready_traced(&mut self, gpu: &Gpu, shaders: &mut Shaders, scene: &SceneLayouts) {
        if self.pipelines.traced.is_none() {
            let own = [&self.layouts.light, &self.layouts.march];
            self.pipelines.traced = Lit::traced(&gpu.device, shaders, scene, own);
        }
    }

    /// The picture `encode` gathered, and how far off its smoke stands: for
    /// the billboards that draw after it, and the finish pass, whose analytic
    /// fog is by distance.
    pub fn seen(&self, view: usize) -> SeenSmoke {
        let state = &self.views[view];
        SeenSmoke {
            picture: state.pictures[state.shown].clone(),
            distances: state.marched[1].clone(),
            viewport: self.viewport.clone(),
        }
    }

    /// The stamps of the pass `draw` is in: the last of its timer.
    pub fn last_writes(&self) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        (self.timer.as_ref()).and_then(|timer| timer.render_writes_between(false, true))
    }

    /// After that pass, in its encoder.
    pub fn resolve(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if let Some(timer) = &mut self.timer {
            timer.resolve(encoder);
        }
    }

    /// Draw what `encode` marched over the world, in a pass whose groups 0
    /// and 2 are the frame's and the world's depth.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        pass: &mut wgpu::RenderPass<'_>,
        format: ColorTarget,
        view: usize,
    ) {
        self.ready_over(device, format);
        let pipeline = (self.over.iter()).find(|(made, _)| *made == format);
        let (Some((_, pipeline)), Some(over)) = (pipeline, &self.views[view].over) else {
            return;
        };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(1, over, &[]);
        let turns = if format.samples > 1 { PASS_TURNS } else { 1 };
        pass.draw(0..3, 0..turns);
    }

    fn ready_over(&mut self, device: &wgpu::Device, format: ColorTarget) {
        if !self.over.iter().any(|(made, _)| *made == format) {
            let pipeline = self.over_pipeline(device, format);
            self.over.push((format, pipeline));
        }
    }

    fn over_pipeline(&self, device: &wgpu::Device, format: ColorTarget) -> wgpu::RenderPipeline {
        let shader = &self.shaders[usize::from(format.motion) + 2 * usize::from(format.fog_apart)];
        let kind = usize::from(format.samples > 1);
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("render-wgpu powder smoke over the world"),
            layout: Some(&self.layouts.over_pipeline[kind]),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some(["vs_whole", "vs_turned"][kind]),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: format.multisample(),
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some(["fs_over", "fs_over_multisampled"][kind]),
                compilation_options: Default::default(),
                targets: &crate::target::leaving_fog(
                    format,
                    format.targets(
                        wgpu::ColorTargetState {
                            format: format.format,
                            blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                            write_mask: wgpu::ColorWrites::ALL,
                        },
                        MotionWrite::BlendMarked,
                    ),
                ),
            }),
            multiview_mask: None,
            cache: None,
        })
    }

    /// Write the bricks' lists and the clouds, in a buffer that holds them.
    fn hold(&mut self, gpu: &Gpu, binned: &Binned) {
        let bytes: &[u8] = bytemuck::cast_slice(&binned.words);
        if self.bricks.size() < bytes.len() as u64 {
            self.bricks = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("render-wgpu powder smoke"),
                size: (bytes.len() as u64).next_power_of_two(),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        gpu.queue.write_buffer(&self.bricks, 0, bytes);
    }

    fn view_for(&mut self, gpu: &Gpu, view: &SmokeView<'_>) -> usize {
        self.drawn += 1;
        let drawn = self.drawn;
        self.views.retain(|state| drawn - state.used <= KEPT);
        let size = [view.viewport.width, view.viewport.height].map(|side| side.div_ceil(2).max(1));
        let found = (self.views.iter()).position(|state| {
            state.camera.as_deref() == view.camera && state.viewport == view.viewport
        });
        let index = found.unwrap_or_else(|| {
            let device = &gpu.device;
            let deep = [CELLS[0], CELLS[1], CELLS[2] * LEVELS as u32];
            self.views.push(ViewState {
                camera: view.camera.map(str::to_owned),
                viewport: view.viewport,
                cells: [volume(device, deep), volume(device, deep)],
                light: volume(device, deep),
                size,
                marched: [CELL_FORMAT, FAR_FORMAT].map(|format| picture(device, size, format)),
                pictures: [CELL_FORMAT; 2].map(|format| picture(device, size, format)),
                boxes: [Cells::default(); LEVELS],
                view_proj: Mat4::IDENTITY,
                eye: view.matrices.eye,
                time: 0.0,
                frames: 0,
                used: drawn,
                shown: 1,
                over: None,
            });
            self.views.len() - 1
        });
        self.views[index].used = drawn;
        index
    }

    fn write_params(
        &self,
        gpu: &Gpu,
        index: usize,
        view: &SmokeView<'_>,
        scene: &SmokeScene<'_>,
        boxes: &[Cells; LEVELS],
    ) {
        let state = &self.views[index];
        let smoke = scene.smoke;
        let seconds = since(state, scene.time);
        let fresh = state.frames == 0;
        let cut = fresh || view.still || state.eye.distance(view.matrices.eye) > CUT;
        let mut words = Vec::with_capacity(PARAMS_WORDS);
        for (now, before) in boxes.iter().zip(&state.boxes) {
            words.extend(now.corner.extend(now.side).to_array());
            words.extend(before.corner.extend(before.side).to_array());
        }
        let [red, green, blue] = smoke.albedo;
        let stirrers = scene.stirrers.iter().filter(|of| of.radius > 0.0);
        let stirrers: Vec<_> = stirrers.take(STIRRERS).collect();
        words.extend([red, green, blue, smoke.anisotropy.clamp(0.0, 0.95)]);
        words.extend([
            stirrers.len() as f32,
            seconds,
            f32::from(u8::from(!fresh)),
            if view.still {
                STILL
            } else {
                (state.frames as f32 * 0.618_034).fract()
            },
        ]);
        let drifted = Vec3::from(smoke.drifted);
        words.extend(drifted.extend(smoke.billows.clamp(0.0, 1.0)).to_array());
        let ends = (smoke.clouds.0.iter())
            .map(|cloud| bounds(cloud).furthest(view.matrices.eye))
            .fold(0.0, f32::max);
        words.extend(scene.wind.extend(ends).to_array());
        words.extend(state.view_proj.to_cols_array());
        words.extend(state.eye.extend(if cut { 1.0 } else { WEIGHT }).to_array());
        let area = view.viewport;
        let [width, height] = state.size.map(|side| side as f32);
        words.extend([
            width,
            height,
            1.0 / area.width.max(1) as f32,
            1.0 / area.height.max(1) as f32,
        ]);
        words.extend([area.x, area.y, area.width, area.height].map(|side| side as f32));
        for of in stirrers {
            let [x, y, z] = of.position;
            words.extend([x, y, z, of.radius]);
            let [x, y, z] = of.velocity;
            // What pushes smoke aside leaves less of it, too.
            let parts = of.clear.max(0.8 * of.push).max(of.outward / PARTING);
            words.extend([x, y, z, parts.clamp(0.0, 1.0)]);
        }
        words.resize(PARAMS_WORDS, 0.0);
        gpu.queue
            .write_buffer(&self.params, 0, bytemuck::cast_slice(&words));
        let place = [area.x, area.y, area.width, area.height].map(|side| side as f32);
        gpu.queue
            .write_buffer(&self.viewport, 0, bytemuck::cast_slice(&place));
    }
}

/// Seconds of the scene since the view's last frame.
fn since(state: &ViewState, time: f64) -> f32 {
    if state.frames == 0 {
        return 0.0;
    }
    (time - state.time).clamp(0.0, 0.25) as f32
}

/// A box of cells: its low corner and the side of a cell, metres.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Cells {
    corner: Vec3,
    side: f32,
}

/// None of a cloud's smoke stands outside this.
pub(crate) fn bounds(cloud: &SmokeCloud) -> crate::tables::Aabb {
    let [xx, yy, zz, ..] = cloud.spread;
    let reach = Vec3::new(xx, yy, zz).max(Vec3::ZERO).map(f32::sqrt) * REACH;
    let at = Vec3::from(cloud.at);
    let mut min = at - reach;
    min.y = min.y.max(cloud.ground);
    crate::tables::Aabb {
        min,
        max: at + reach,
    }
}

/// The boxes of cells for `eye`, the finest first.
fn boxes(eye: Vec3, clouds: &[SmokeCloud]) -> [Cells; LEVELS] {
    let (mut low, mut high) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
    for cloud in clouds {
        let bounds = bounds(cloud);
        low = low.min(bounds.min);
        high = high.max(bounds.max);
    }
    let count = Vec3::from(CELLS.map(|count| count as f32));
    let snapped = |middle: Vec3, side: f32| Cells {
        corner: ((middle - 0.5 * count * side) / side).floor() * side,
        side,
    };
    // Over all of it, in steps, so that its cells do not grow by the frame.
    let least = ((high - low) / (count - 2.0 * EDGE))
        .max_element()
        .max(FINEST);
    let side = FINEST * GROWING.powf(((least / FINEST).ln() / GROWING.ln()).ceil());
    let over_all = snapped(0.5 * (low + high), side);
    let mut boxes: [Cells; LEVELS] = std::array::from_fn(|level| {
        if level + 1 == LEVELS {
            return over_all;
        }
        let side = FINEST * COARSER.powi(level as i32);
        let half = 0.5 * count.y * side;
        let (lowest, highest) = (low.y + half - EDGE * side, high.y - half + EDGE * side);
        let mut middle = eye;
        // As low or high as the smoke is, its foot first, but round the eye.
        middle.y = (eye.y.min(highest).max(lowest)).clamp(eye.y - 0.7 * half, eye.y + 0.7 * half);
        snapped(middle, side)
    });
    boxes.sort_by(|a, b| a.side.total_cmp(&b.side));
    boxes
}

/// The clouds by the bricks of cells they reach.
struct Binned {
    clouds: usize,
    /// As `powder.wgsl` `bricks`.
    words: Vec<u32>,
}

impl Binned {
    fn new(boxes: &[Cells; LEVELS], eye: Vec3, clouds: &[SmokeCloud]) -> Self {
        let mut near: Vec<SmokeCloud> = clouds
            .iter()
            .filter(|cloud| cloud.hides > 0.0)
            .copied()
            .collect();
        if near.len() > CLOUDS {
            let small =
                |of: &SmokeCloud| Vec3::from(of.at).distance_squared(eye).max(1.0) / of.hides;
            near.sort_by(|a, b| small(a).total_cmp(&small(b)));
            near.truncate(CLOUDS);
        }
        let mut rows = Vec::with_capacity(near.len() * LEVELS);
        let mut held: Vec<Vec<u32>> = vec![Vec::new(); LEVELS * BOX_BRICKS];
        for (level, of) in boxes.iter().enumerate() {
            let (corner, side) = (of.corner, of.side);
            for cloud in &near {
                // Widened where it is less than the cells' middles would tell.
                let mut spread = cloud.spread;
                let least = spread[0].min(spread[1]).min(spread[2]);
                let wider = (0.3 * side * side - least).max(0.0);
                spread[..3].iter_mut().for_each(|of| *of += wider);
                let row = rows.len() as u32;
                rows.push(row_of(cloud, spread));
                let reach = Vec3::new(spread[0], spread[1], spread[2])
                    .max(Vec3::ZERO)
                    .map(f32::sqrt)
                    * REACH;
                let at = Vec3::from(cloud.at);
                let mut low = at - reach;
                low.y = low.y.min(cloud.ground);
                let brick = side * BRICK as f32;
                let low = ((low - corner) / brick).floor();
                let high = ((at + reach - corner) / brick).floor();
                let range = |axis: usize| {
                    let last = BRICKS[axis] as i32;
                    (low[axis] as i32).clamp(0, last) as usize
                        ..(high[axis] as i32 + 1).clamp(0, last) as usize
                };
                for z in range(2) {
                    for y in range(1) {
                        for x in range(0) {
                            let brick = x + BRICKS[0] * (y + BRICKS[1] * z);
                            held[level * BOX_BRICKS + brick].push(row);
                        }
                    }
                }
            }
        }
        let listed: usize = held.iter().map(Vec::len).sum();
        let first = 2 * held.len() + listed;
        let mut words = vec![0u32; 2 * held.len()];
        words.reserve(listed + rows.len() * CLOUD_WORDS);
        for (index, held) in held.iter().enumerate() {
            words[2 * index] = words.len() as u32;
            words[2 * index + 1] = held.len() as u32;
            words.extend(
                held.iter()
                    .map(|row| (first + *row as usize * CLOUD_WORDS) as u32),
            );
        }
        words.extend(rows.iter().flatten().map(|word: &f32| word.to_bits()));
        Self {
            clouds: if listed > 0 { near.len() } else { 0 },
            words,
        }
    }
}

/// `Cloud` in `powder.wgsl`.
fn row_of(cloud: &SmokeCloud, [xx, yy, zz, xy, xz, yz]: [f32; 6]) -> [f32; CLOUD_WORDS] {
    let spread = glam::Mat3::from_cols(
        Vec3::new(xx, xy, xz),
        Vec3::new(xy, yy, yz),
        Vec3::new(xz, yz, zz),
    );
    let whole = spread.determinant().max(1e-9);
    let turned = spread.inverse();
    let thick = cloud.hides / (std::f32::consts::TAU.powf(1.5) * whole.sqrt());
    let [x, y, z] = cloud.at;
    [
        x,
        y,
        z,
        thick,
        turned.x_axis.x,
        turned.y_axis.y,
        turned.z_axis.z,
        cloud.ground,
        turned.y_axis.x,
        turned.z_axis.x,
        turned.z_axis.y,
        thick,
    ]
}

/// The noise the billows are of, made once.
fn noise(gpu: &Gpu, shader: &wgpu::ShaderModule) -> wgpu::TextureView {
    let device = &gpu.device;
    let label = "render-wgpu powder smoke noise";
    let view = volume(device, [NOISE_SIDE; 3]);
    let own = layout(
        device,
        label,
        wgpu::ShaderStages::COMPUTE,
        &[(8, Binding::WriteCells)],
    );
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(label),
        layout: Some(
            &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[None, Some(&own)],
                immediate_size: 0,
            }),
        ),
        module: shader,
        entry_point: Some("cs_noise"),
        compilation_options: Default::default(),
        cache: None,
    });
    let own = group(device, &own, &[(8, Bound::View(&view))]);
    let mut encoder = device.create_command_encoder(&Default::default());
    let mut pass = encoder.begin_compute_pass(&Default::default());
    pass.set_pipeline(&pipeline);
    pass.set_bind_group(1, &own, &[]);
    let groups = NOISE_SIDE / WORKGROUP[0];
    pass.dispatch_workgroups(groups, groups, groups);
    drop(pass);
    gpu.queue.submit([encoder.finish()]);
    view
}
