//! The upscale stage: the step from the primary picture, drawn at render
//! resolution, to the output at output resolution
//! (`Renderer::draw_primary`). Timed as `upscale`.
//!
//! A primary frame has two resolutions ([`FrameResolution`]): the output's
//! (the streamed frame or the window) and the render resolution the primary
//! views draw at. Where each pass runs:
//! - **Render resolution:** everything a primary view draws. That is the
//!   world with its sky, clouds, ambient occlusion, water copy and
//!   reflections, volumetric fog, bloom, exposure and finish; the overlay
//!   lines, drawn inside the world and viewmodel passes against their
//!   depth; the labels; the viewmodel; offscreen targets presented into the
//!   primary; and inspection views.
//! - **Output resolution:** this stage, a product image effect
//!   (`image_effect.rs`) sampling the picture into the output itself, or a
//!   temporal method resolving into a picture of the effect's at output
//!   resolution and the effect over that. Then a playing video and the
//!   hosts' UI.
//!
//! Offscreen composition targets draw at their own size either way.
//!
//! Labels and overlay lines stay at render resolution. Depth-layer labels
//! and overlay lines test the world's depth, which exists only at render
//! resolution and only until the viewmodel pass clears it. A later primary
//! view also covers an earlier view's labels, which drawing them over the
//! output after a whole-picture stage would undo.
//!
//! The stage reads the picture's colour and depth at render resolution, and
//! a temporal method also its motion target, jitter and history reset
//! (`motion.rs`), which the frame draws whenever such a method is selected.
//! At render scale 1 with no method selected and no image effect, there is
//! no picture and no stage: the views draw straight into the output. A
//! tool's capture draws without a temporal method, and leaves its history
//! to the output's frames (`PrimaryDraw::Reading`).
//!
//! Three methods draw:
//! - **Bilinear:** each output pixel samples the picture. A render scale
//!   below 1 selects it.
//! - **TAAU** (`upscale.wgsl`): the temporal anti-aliasing and upscaling
//!   stage. `Antialiasing::Temporal` selects it at any render scale: at 1
//!   it is native-resolution TAA, and below it upscales (the named modes,
//!   `render_model::TEMPORAL_MODES`). The views jitter, and each output
//!   pixel gathers their frames into a history at output resolution: the
//!   previous history reprojected by the motion target (dilated to a
//!   nearer surface, and to what blends over the same one), clipped to this frame's neighbourhood in YCoCg, dropped
//!   where the previous frame saw nothing as deep as the surface now shown
//!   (a hole opened, or something moved off it), and blended by how many frames it holds (fewer the more it moves and the
//!   further between the history's texels it lands) and how near this
//!   frame's samples fall. Pixels with no motion of their own (water,
//!   `motion.rs`) lean on the current frame. The history is lightly
//!   sharpened into the output, more below render scale 1. The stage reads
//!   the finished picture, after tone mapping, so it needs no exposure.
//!   With at least two output pixels to a render pixel, a pass of its own
//!   gathers each render pixel's neighbourhood first (`Gather`), which the
//!   resolve would otherwise do for every output pixel.
//!
//!   A software adapter refuses it (`Renderer::temporal_refusal`) and
//!   draws bilinear at the render scale, without anti-aliasing. Its history
//!   starts again whenever the frame says it no longer holds
//!   (`TemporalInputs`), the output's size changes, or a frame draws
//!   without it.
//! - **DLSS** (`dlss.rs`): NVIDIA's temporal upscaler, from the same inputs.
//!   `Antialiasing::Dlss` selects it, in builds with it, on adapters that
//!   run it; where it is refused, TAAU draws.
//! - **DLSS Ray Reconstruction** (`dlss.rs`): `Antialiasing::Dlss` with Ray
//!   Reconstruction asked for (`Renderer::set_ray_reconstruction`). It runs
//!   on the world's HDR inside the view, so this frame's other way round:
//!   the picture is at output resolution, only the world draws at render
//!   resolution, and every pass after RR draws at output size against a
//!   copy of the world's depth (`Compose::carry_depth`).

use render_shaders::{Entry, Features};

use crate::compose::Compose;
use crate::motion::TemporalInputs;
use crate::shaders::Shaders;
use crate::target::{RenderPicture, TargetView};
use crate::timing::{untimed, GpuPassTiming, PassTimer};
use crate::{Gpu, RendererOptions};

const PASS: &str = "upscale";
const RECONSTRUCTION_PASS: &str = "ray-reconstruction";

/// The history's format: colour and its frames.
const HISTORY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// The deepest each frame saw around a pixel (`seen` in `upscale.wgsl`).
const SEEN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;

/// What `fs_gather` writes for each render pixel (`Gathered` in
/// `upscale.wgsl`): the colour box's middle and reach, and the motion.
const GATHERED_FORMATS: [wgpu::TextureFormat; 3] = [wgpu::TextureFormat::Rgba16Float; 3];

/// `Params` in `upscale.wgsl`: sizes, then jitter, reset and sharpening.
const UNIFORM_FLOATS: usize = 8;

/// TAAU's sharpening at a render scale (`fs_sharpen`, 0 to 1):
/// `NATIVE_SHARPENING` at native resolution, where the gathered frames
/// read a little softer than 4x MSAA's, rising to `MOST_SHARPENING` at half
/// resolution and below, where the history's resampling softens most.
const NATIVE_SHARPENING: f32 = 0.25;
const MOST_SHARPENING: f32 = 0.5;

fn sharpening(render_scale: f32) -> f32 {
    let rise = (1.0 - render_scale).clamp(0.0, 0.5) / 0.5;
    NATIVE_SHARPENING + (MOST_SHARPENING - NATIVE_SHARPENING) * rise
}

/// The two sizes of a primary frame, in pixels: the output's and the render
/// resolution its views drew at. They are equal when nothing upscales.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameResolution {
    pub render: (u32, u32),
    pub output: (u32, u32),
}

impl FrameResolution {
    /// `scale` of the output's size, rounded, at least one pixel a side.
    pub(crate) fn scaled(output: (u32, u32), scale: f32) -> Self {
        let side = |side: u32| ((side as f32 * scale).round() as u32).max(1);
        Self {
            render: (side(output.0), side(output.1)),
            output,
        }
    }
}

/// How the stage brings the picture to output resolution
/// (`FrameStats::upscale`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpscaleMethod {
    /// Each output pixel samples the picture bilinearly.
    Bilinear,
    /// Temporal anti-aliasing and upscaling: jittered frames gathered into
    /// a history at output resolution.
    Taau,
    /// NVIDIA DLSS super resolution, from the same jittered frames.
    Dlss,
    /// NVIDIA DLSS Ray Reconstruction, which denoises and upscales the
    /// world's HDR inside its view (`dlss.rs`): the picture is at output
    /// resolution already, and the stage draws it across.
    DlssRr,
}

impl UpscaleMethod {
    /// The method `options` select, or `None` to draw straight into the
    /// output. `temporal` is whether the device and frame can run a
    /// temporal stage (no refusal, and not a reading), and `dlss` whether
    /// DLSS can (no refusal).
    ///
    /// `Antialiasing::Temporal` selects TAAU at any render scale, and
    /// `Antialiasing::Dlss` DLSS, or TAAU where DLSS is refused; otherwise
    /// a render scale below 1 selects bilinear. One setting holds MSAA and
    /// the temporal stages, so they exclude each other by its shape.
    pub(crate) fn selected(options: &RendererOptions, temporal: bool, dlss: bool) -> Option<Self> {
        if options.settings.antialiasing.temporal() && temporal {
            Some(if options.dlss() && dlss {
                Self::Dlss
            } else {
                Self::Taau
            })
        } else {
            (options.settings.render_scale < 1.0).then_some(Self::Bilinear)
        }
    }

    /// Whether the method accumulates frames: the primary views then jitter
    /// and draw their motion for it (`motion.rs`).
    pub fn temporal(self) -> bool {
        match self {
            Self::Bilinear => false,
            Self::Taau | Self::Dlss | Self::DlssRr => true,
        }
    }

    /// Its name in readouts: `bilinear`, `taau` or `dlss`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Bilinear => "bilinear",
            Self::Taau => "taau",
            Self::Dlss => "dlss",
            Self::DlssRr => "dlss-rr",
        }
    }
}

/// TAAU's history: two textures at output resolution, the one the last
/// frame wrote and the one this frame writes.
struct History {
    size: (u32, u32),
    textures: [wgpu::TextureView; 2],
    seen: [wgpu::TextureView; 2],
    /// Which texture the last frame wrote.
    last: usize,
}

/// A texture one pass of the stage writes and another reads.
fn texture(
    gpu: &Gpu,
    label: &str,
    (width, height): (u32, u32),
    format: wgpu::TextureFormat,
) -> wgpu::TextureView {
    gpu.device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: crate::target::extent(width, height),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

impl History {
    fn new(gpu: &Gpu, size: (u32, u32)) -> Self {
        let texture = |format| texture(gpu, "render-wgpu upscale history", size, format);
        Self {
            size,
            textures: [texture(HISTORY_FORMAT), texture(HISTORY_FORMAT)],
            seen: [texture(SEEN_FORMAT), texture(SEEN_FORMAT)],
            last: 0,
        }
    }
}

/// Each render pixel's neighbourhood, gathered once where several output
/// pixels stand over it (`fs_gather`), and the resolve that reads it.
struct Gather {
    gather: wgpu::RenderPipeline,
    resolve: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    gathered: Gathered,
}

/// What it gathered, at one render resolution.
struct Gathered {
    size: (u32, u32),
    textures: [wgpu::TextureView; 3],
    group: wgpu::BindGroup,
}

impl Gathered {
    fn new(gpu: &Gpu, layout: &wgpu::BindGroupLayout, size: (u32, u32)) -> Self {
        let label = "render-wgpu upscale gathered";
        let textures = GATHERED_FORMATS.map(|format| texture(gpu, label, size, format));
        let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[0, 1, 2].map(|binding| wgpu::BindGroupEntry {
                binding,
                resource: wgpu::BindingResource::TextureView(&textures[binding as usize]),
            }),
        });
        Self {
            size,
            textures,
            group,
        }
    }
}

impl Gather {
    /// Whether it pays: from two output pixels to a render pixel on. Fewer
    /// gather for themselves, which saves writing and reading the textures.
    fn pays(render: (u32, u32), output: (u32, u32)) -> bool {
        2 * u64::from(render.0) * u64::from(render.1) <= u64::from(output.0) * u64::from(output.1)
    }

    fn new(
        gpu: &Gpu,
        module: &wgpu::ShaderModule,
        taau: &wgpu::BindGroupLayout,
        size: (u32, u32),
    ) -> Self {
        let device = &gpu.device;
        let label = "render-wgpu upscale gathered";
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries: &[0, 1, 2].map(|binding| {
                read(
                    binding,
                    wgpu::TextureSampleType::Float { filterable: false },
                )
            }),
        });
        let pipeline = |groups: &[Option<&wgpu::BindGroupLayout>], entry, formats: &[_]| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: groups,
                immediate_size: 0,
            });
            let targets: Vec<_> = (formats.iter())
                .map(|format: &wgpu::TextureFormat| Some((*format).into()))
                .collect();
            pipeline(device, &layout, module, entry, &targets)
        };
        Self {
            gather: pipeline(&[Some(taau)], "fs_gather", &GATHERED_FORMATS),
            resolve: pipeline(
                &[Some(taau), Some(&layout)],
                "fs_resolve_gathered",
                &[HISTORY_FORMAT, SEEN_FORMAT],
            ),
            gathered: Gathered::new(gpu, &layout, size),
            layout,
        }
    }
}

/// A texture the stage's passes read.
fn read(binding: u32, sample_type: wgpu::TextureSampleType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

/// TAAU's shader, layout and pipelines, made when it first runs.
struct Taau {
    module: wgpu::ShaderModule,
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    /// The history, for the sharpening pass to read.
    resolve: wgpu::RenderPipeline,
    /// The sharpening pass, by output format.
    sharpen: Vec<(wgpu::TextureFormat, wgpu::RenderPipeline)>,
    uniform: wgpu::Buffer,
    sampler: wgpu::Sampler,
    history: Option<History>,
    gather: Option<Gather>,
    /// How each pass begins, all of whose pixels it paints (`cheapest_start`).
    start: wgpu::LoadOp<wgpu::Color>,
}

/// AMD's PCI vendor id.
const AMD: u32 = 0x1002;

/// What costs a pass that paints every pixel least at its start. An Intel
/// HD 630 and graphics cards gain by not clearing (0.4 ms of 8 at 1080p, a
/// tenth on an RX 9070 XT); integrated Radeons lose by it (0.3 ms of 2.4 at
/// 1440p on a 780M).
fn cheapest_start(info: &wgpu::AdapterInfo) -> wgpu::LoadOp<wgpu::Color> {
    if info.vendor == AMD && info.device_type == wgpu::DeviceType::IntegratedGpu {
        wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
    } else {
        wgpu::LoadOp::Load
    }
}

impl Taau {
    fn new(gpu: &Gpu, shaders: &mut Shaders) -> Self {
        let device = &gpu.device;
        let module = shaders
            .module(device, Entry::Upscale, Features::default())
            .expect("the upscale shader composes");
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu upscale taau"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new((UNIFORM_FLOATS * 4) as u64),
                    },
                    count: None,
                },
                read(1, wgpu::TextureSampleType::Float { filterable: true }),
                read(2, wgpu::TextureSampleType::Depth),
                read(3, wgpu::TextureSampleType::Float { filterable: false }),
                read(4, wgpu::TextureSampleType::Float { filterable: true }),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                read(6, wgpu::TextureSampleType::Depth),
                read(7, wgpu::TextureSampleType::Float { filterable: false }),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu upscale taau"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let resolve = pipeline(
            device,
            &pipeline_layout,
            &module,
            "fs_resolve",
            &[Some(HISTORY_FORMAT.into()), Some(SEEN_FORMAT.into())],
        );
        Self {
            module,
            layout,
            pipeline_layout,
            resolve,
            sharpen: Vec::new(),
            uniform: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("render-wgpu upscale taau"),
                size: (UNIFORM_FLOATS * 4) as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("render-wgpu upscale history"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            history: None,
            gather: None,
            start: cheapest_start(&gpu.adapter.get_info()),
        }
    }

    /// The pipeline `entry` makes for `format` among `made`, made once.
    fn by_format<'a>(
        made: &'a mut Vec<(wgpu::TextureFormat, wgpu::RenderPipeline)>,
        device: &wgpu::Device,
        layout: &wgpu::PipelineLayout,
        module: &wgpu::ShaderModule,
        entry: &str,
        format: wgpu::TextureFormat,
    ) -> &'a wgpu::RenderPipeline {
        let index = match made.iter().position(|(known, _)| *known == format) {
            Some(index) => index,
            None => {
                let targets = [Some(format.into())];
                made.push((format, pipeline(device, layout, module, entry, &targets)));
                made.len() - 1
            }
        };
        &made[index].1
    }
}

fn pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    module: &wgpu::ShaderModule,
    entry: &str,
    targets: &[Option<wgpu::ColorTargetState>],
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("render-wgpu upscale taau"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("vs_fullscreen"),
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
            targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

pub(crate) struct Upscale {
    /// Bilinear's sampler.
    sampler: wgpu::Sampler,
    /// TAAU, from the first frame it runs.
    taau: Option<Taau>,
    /// DLSS, which starts the first time it is asked for.
    pub(crate) dlss: crate::dlss::Dlss,
    /// The temporal method the last frame ran: each keeps its own
    /// history, which a frame of the other breaks.
    last_temporal: Option<UpscaleMethod>,
    timer: Option<PassTimer>,
    /// Ray Reconstruction's own stage, in its view.
    reconstruction_timer: Option<PassTimer>,
}

impl Upscale {
    pub fn new(gpu: &Gpu) -> Self {
        Self {
            sampler: gpu.device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("render-wgpu upscale"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            taau: None,
            dlss: crate::dlss::Dlss::new(),
            last_temporal: None,
            timer: PassTimer::new(gpu, PASS),
            reconstruction_timer: PassTimer::new(gpu, RECONSTRUCTION_PASS),
        }
    }

    /// The render resolution Ray Reconstruction draws from in a frame of
    /// `resolution`, or None if it refused.
    pub fn ray_reconstruction_size(
        &mut self,
        gpu: &Gpu,
        resolution: FrameResolution,
        render_scale: f32,
    ) -> Option<(u32, u32)> {
        self.dlss
            .ray_reconstruction_size(gpu, resolution.output, resolution.render, render_scale)
            .ok()
    }

    /// Why Ray Reconstruction does not draw, if it cannot.
    pub fn ray_reconstruction_refusal(&self) -> Option<crate::DlssRefusal> {
        self.dlss
            .ray_reconstruction_refusal()
            .map(|refused| crate::DlssRefusal {
                refusal: refused.refusal,
                detail: refused.detail,
            })
    }

    /// Run Ray Reconstruction over `work`, finishing and submitting
    /// `encoder`. Refused as it ran, the encoder comes back.
    pub fn reconstruct(
        &mut self,
        gpu: &Gpu,
        encoder: wgpu::CommandEncoder,
        work: &crate::dlss::Reconstruction<'_>,
    ) -> Result<(), wgpu::CommandEncoder> {
        if let Some(timer) = &mut self.reconstruction_timer {
            timer.collect(gpu);
        }
        self.dlss
            .reconstruct(gpu, self.reconstruction_timer.as_mut(), encoder, work)
            .map_err(|(_, encoder)| encoder)
    }

    /// The sampler that scales a picture, which a refused Ray
    /// Reconstruction's frame scales the world's HDR with.
    pub fn sampler(&self) -> &wgpu::Sampler {
        &self.sampler
    }

    /// A primary frame drew without a temporal stage: their histories no
    /// longer hold, and go.
    pub fn forget_history(&mut self) {
        if let Some(taau) = &mut self.taau {
            taau.history = None;
        }
        self.dlss.forget_history();
        self.last_temporal = None;
    }

    /// Start DLSS on this device, once: the settings ask for it.
    pub fn prepare_dlss(&mut self, gpu: &Gpu) {
        self.dlss.prepare(gpu);
    }

    /// The output's frames are of `size` from here on (`dlss.rs`).
    pub fn draw_at(&mut self, gpu: &Gpu, size: (u32, u32)) {
        self.dlss.draw_at(gpu, size);
    }

    /// The render resolution DLSS draws from in a frame of `resolution`
    /// at `render_scale` (`dlss.rs`), or None if it refused as it started.
    pub fn dlss_render_size(
        &mut self,
        gpu: &Gpu,
        resolution: FrameResolution,
        render_scale: f32,
    ) -> Option<(u32, u32)> {
        self.dlss
            .render_size(gpu, resolution.output, resolution.render, render_scale)
            .ok()
    }

    /// Why DLSS does not draw, if it cannot.
    pub fn dlss_refusal(&self) -> Option<crate::DlssRefusal> {
        self.dlss.refusal().map(|refused| crate::DlssRefusal {
            refusal: refused.refusal,
            detail: refused.detail,
        })
    }

    /// Bring `picture` to `output` by `method`, over the whole output, and
    /// say which method drew: TAAU where DLSS fails as it runs, bilinear
    /// where a temporal method has no inputs. A temporal method reads
    /// `temporal`, which the frame drew for it, over a single-sample
    /// picture.
    #[allow(clippy::too_many_arguments, reason = "one stage's inputs")]
    pub fn run(
        &mut self,
        gpu: &Gpu,
        shaders: &mut Shaders,
        compose: &mut Compose,
        method: UpscaleMethod,
        picture: &RenderPicture,
        temporal: Option<TemporalInputs<'_>>,
        render_scale: f32,
        output: &TargetView<'_>,
    ) -> UpscaleMethod {
        if let Some(timer) = &mut self.timer {
            timer.collect(gpu);
        }
        if method.temporal() {
            if self.last_temporal != Some(method) {
                self.forget_history();
            }
            self.last_temporal = Some(method);
        }
        let drawn = match (method, temporal) {
            (UpscaleMethod::Taau, Some(inputs)) => {
                self.taau(gpu, shaders, picture, &inputs, render_scale, output);
                UpscaleMethod::Taau
            }
            (UpscaleMethod::Dlss, Some(inputs)) => {
                let drawn = self.dlss.run(
                    gpu,
                    &self.sampler,
                    self.timer.as_mut(),
                    picture,
                    &inputs,
                    render_scale,
                    output,
                );
                // Refused as it ran: TAAU draws this frame, and the next
                // selects it.
                if drawn.is_ok() {
                    UpscaleMethod::Dlss
                } else {
                    self.last_temporal = Some(UpscaleMethod::Taau);
                    self.taau(gpu, shaders, picture, &inputs, render_scale, output);
                    UpscaleMethod::Taau
                }
            }
            // The picture is at output resolution, reconstructed in its view.
            (UpscaleMethod::DlssRr, _) => {
                self.bilinear(gpu, compose, picture, output);
                UpscaleMethod::DlssRr
            }
            // A temporal method without its inputs breaks its history; a
            // frame that chose bilinear has none (`Renderer::draw_primary`),
            // or is a reading that leaves the output's alone.
            (method, _) => {
                if method.temporal() {
                    self.forget_history();
                }
                self.bilinear(gpu, compose, picture, output);
                UpscaleMethod::Bilinear
            }
        };
        if let Some(timer) = &mut self.timer {
            timer.submitted();
        }
        drawn
    }

    fn taau(
        &mut self,
        gpu: &Gpu,
        shaders: &mut Shaders,
        picture: &RenderPicture,
        inputs: &TemporalInputs<'_>,
        render_scale: f32,
        output: &TargetView<'_>,
    ) {
        let taau = self.taau.get_or_insert_with(|| Taau::new(gpu, shaders));
        let size = (output.width, output.height);
        let mut reset = inputs.history_reset;
        if taau
            .history
            .as_ref()
            .is_none_or(|history| history.size != size)
        {
            taau.history = Some(History::new(gpu, size));
            reset = true;
        }
        let (width, height) = picture.size();
        let sharpening = sharpening(render_scale);
        let values: [f32; UNIFORM_FLOATS] = [
            width as f32,
            height as f32,
            output.width as f32,
            output.height as f32,
            inputs.jitter.x,
            inputs.jitter.y,
            if reset { 1.0 } else { 0.0 },
            sharpening,
        ];
        gpu.queue
            .write_buffer(&taau.uniform, 0, bytemuck::cast_slice(&values));
        let render_size = (width, height);
        let gather = if Gather::pays(render_size, size) {
            let gather = (taau.gather)
                .get_or_insert_with(|| Gather::new(gpu, &taau.module, &taau.layout, render_size));
            if gather.gathered.size != render_size {
                gather.gathered = Gathered::new(gpu, &gather.layout, render_size);
            }
            Some(&*gather)
        } else {
            None
        };
        let history = taau.history.as_mut().expect("made above");
        let (read, write) = (history.last, 1 - history.last);
        history.last = write;
        let bind_group = |source: &wgpu::TextureView| {
            gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu upscale taau"),
                layout: &taau.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: taau.uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(picture.image()),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(picture.depth()),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(inputs.motion),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(source),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::Sampler(&taau.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: wgpu::BindingResource::TextureView(
                            picture.viewmodel_depth().unwrap_or(picture.depth()),
                        ),
                    },
                    wgpu::BindGroupEntry {
                        binding: 7,
                        resource: wgpu::BindingResource::TextureView(&history.seen[read]),
                    },
                ],
            })
        };
        let resolving = bind_group(&history.textures[read]);
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("render-wgpu upscale taau"),
            });
        let attachment = |view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: taau.start,
                    store: wgpu::StoreOp::Store,
                },
            })
        };
        let writes = |begin, end| {
            let timer = self.timer.as_ref()?;
            timer.render_writes_between(begin, end)
        };
        if let Some(gather) = gather {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("render-wgpu upscale gather"),
                color_attachments: &gather.gathered.textures.each_ref().map(attachment),
                depth_stencil_attachment: None,
                timestamp_writes: writes(true, false),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&gather.gather);
            pass.set_bind_group(0, &resolving, &[]);
            pass.draw(0..3, 0..1);
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("render-wgpu upscale taau"),
                color_attachments: &[
                    attachment(&history.textures[write]),
                    attachment(&history.seen[write]),
                ],
                depth_stencil_attachment: None,
                timestamp_writes: writes(gather.is_none(), false),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            match gather {
                Some(gather) => {
                    pass.set_pipeline(&gather.resolve);
                    pass.set_bind_group(1, &gather.gathered.group, &[]);
                }
                None => pass.set_pipeline(&taau.resolve),
            }
            pass.set_bind_group(0, &resolving, &[]);
            pass.draw(0..3, 0..1);
        }
        let sharpening = bind_group(&history.textures[write]);
        let sharpen = Taau::by_format(
            &mut taau.sharpen,
            &gpu.device,
            &taau.pipeline_layout,
            &taau.module,
            "fs_sharpen",
            output.format,
        );
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("render-wgpu upscale sharpen"),
                color_attachments: &[attachment(output.color)],
                depth_stencil_attachment: None,
                timestamp_writes: writes(false, true),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(sharpen);
            pass.set_bind_group(0, &sharpening, &[]);
            pass.draw(0..3, 0..1);
        }
        if let Some(timer) = &mut self.timer {
            timer.resolve(&mut encoder);
        }
        gpu.queue.submit([encoder.finish()]);
    }

    fn bilinear(
        &mut self,
        gpu: &Gpu,
        compose: &mut Compose,
        picture: &RenderPicture,
        output: &TargetView<'_>,
    ) {
        compose.prepare_blit(&gpu.device, output.format);
        let group = compose.blit_bind_group(&gpu.device, picture.image(), &self.sampler);
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("render-wgpu upscale"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("render-wgpu upscale"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: output.color,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: self.timer.as_ref().and_then(PassTimer::render_writes),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            compose.blit(&mut pass, output.format, &group);
        }
        if let Some(timer) = &mut self.timer {
            timer.resolve(&mut encoder);
        }
        gpu.queue.submit([encoder.finish()]);
    }

    /// The stage's timing, for `gpu.passes`.
    pub fn timing(&self) -> GpuPassTiming {
        self.timer
            .as_ref()
            .map_or_else(|| untimed(PASS), PassTimer::readout)
    }

    /// Ray Reconstruction's timing, for `gpu.passes`.
    pub fn reconstruction_timing(&self) -> GpuPassTiming {
        self.reconstruction_timer
            .as_ref()
            .map_or_else(|| untimed(RECONSTRUCTION_PASS), PassTimer::readout)
    }
}
