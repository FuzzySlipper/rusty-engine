//! The world's HDR target and the finish pass (`finish_pass.wgsl`).
//!
//! A view draws its background (clear colour or sky) into its target's
//! single-sample image, then its world, sprites and particles into an
//! `Rgba16Float` target of the same size and the depth's sample count,
//! cleared to transparent: opaque draws cover their pixel, blended ones
//! accumulate premultiplied colour and coverage. The finish pass reads that
//! colour and the target's depth (every sample of a multisampled pair,
//! finished one by one and averaged), finishes each covered pixel and
//! composites it over the background in the image with premultiplied
//! blending. With bloom or auto exposure (`post.rs`) the world pass also
//! resolves the HDR colour to one sample for them to read.
//!
//! The first world view of a frame times its world pass, its bloom and
//! exposure passes together, and its finish pass (`timing.rs`).

use render_model::{AutoExposureDescriptor, BloomDescriptor};

use std::cell::Cell;

use crate::frame::ViewLayer;
use crate::gpu::Gpu;
use crate::motion::MotionWrite;
use crate::pipelines::standard;
use crate::post::{Chain, Post, ShaftTargets};
use crate::shaders::{Entry, Features, Shaders};
use crate::target::{ColorTarget, TargetView, DEPTH_FORMAT};
use crate::timing::{untimed, GpuPassTiming, PassTimer};

/// The world's linear HDR colour.
pub(crate) const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// HDR targets unused for this many frames are dropped.
const TARGET_FRAMES_KEPT: u64 = 120;

/// Bytes of `FinishParams`: viewport, output, post, fog.
const PARAMS_BYTES: u64 = 64;

const WORLD: &str = "world";
const POST: &str = "bloom-exposure";
const FINISH: &str = "finish";
const PARTICLES: &str = "particles";
const CLOUDS: &str = "clouds";
const CLOUDS_BEFORE: &str = "clouds-before";
const BACKDROP: &str = "backdrop";
const PRECIPITATION: &str = "precipitation";

/// A viewport clear's samples, whether it clears depth, beside a motion
/// target whether it clears the motion, and whether guide targets follow
/// (`Finish::clear_viewport`).
type ClearKey = (u32, bool, Option<bool>, bool);

/// One size and sample count of HDR target: the colour the world draws
/// into and the finish pass reads, and what bloom and auto exposure need of
/// it once either is on.
struct HdrTarget {
    width: u32,
    height: u32,
    samples: u32,
    color: wgpu::TextureView,
    /// A multisampled colour's single-sample resolve.
    resolve: Option<wgpu::TextureView>,
    /// What the draws that blend leave the finish of a view with distance fog
    /// (`target.rs` `FOG_APART_FORMATS`), and the frame that last drew some.
    apart: Option<([wgpu::TextureView; 3], u64)>,
    /// Bloom chains and sun shaft targets by viewport size, so each view
    /// treats its own viewport.
    bloom: Vec<Chain>,
    shafts: Vec<ShaftTargets>,
    luminance: Option<Chain>,
    used: u64,
}

impl HdrTarget {
    /// The single-sample world bloom and auto exposure read.
    fn resolved(&self) -> &wgpu::TextureView {
        self.resolve.as_ref().unwrap_or(&self.color)
    }
}

/// What the world pass draws into: the HDR colour and, when bloom or auto
/// exposure reads it, the single-sample resolve.
pub(crate) struct HdrViews {
    pub color: wgpu::TextureView,
    pub resolve: Option<wgpu::TextureView>,
    /// What draws into `ColorTarget::fog_apart` draws into beside them.
    pub apart: Option<ApartViews>,
}

/// Those targets, and whether a pass of the view has drawn into them: the
/// first clears them, and the finish reads them only after one.
pub(crate) struct ApartViews {
    pub views: [wgpu::TextureView; 3],
    pub drawn: Cell<bool>,
}

/// What a view's blended draws left the finish of its distance fog: the size
/// and samples of the target they drew into, and how many of its pixels go to
/// one of the image's, each way.
pub(crate) struct DrawnApart {
    pub size: (u32, u32, u32),
    pub scale: f32,
}

/// The most a target of `format` holds: a float one keeps what the finish
/// makes, and a normalized one clamps each sample to 1.
pub(crate) fn ceiling(format: wgpu::TextureFormat) -> f32 {
    match format {
        wgpu::TextureFormat::Rgba16Float
        | wgpu::TextureFormat::Rgba32Float
        | wgpu::TextureFormat::Rg11b10Ufloat => f32::MAX,
        _ => 1.0,
    }
}

/// What a view's finish adds and scales by.
#[derive(Clone, Copy, Default)]
pub(crate) struct FinishPost {
    /// Bloom's intensity; 0 for none.
    pub bloom: f32,
    /// Sun shafts' strength (their intensity, faded as the sun leaves the
    /// view or nears the horizon); 0 for none.
    pub shafts: f32,
    /// Scale the exposure by auto exposure's adapted value.
    pub auto_exposure: bool,
    /// Volumetric fog lies over the view's world.
    pub fog: bool,
    /// Where the analytic fog begins, in metres along each ray: the reach of
    /// the volumetric fog that stands in for it nearer (0: from the eye).
    pub analytic_start: f32,
}

pub(crate) struct Finish {
    shader: wgpu::ShaderModule,
    frame_layout: wgpu::BindGroupLayout,
    single_layout: wgpu::BindGroupLayout,
    multisampled_layout: wgpu::BindGroupLayout,
    single_pipeline: wgpu::PipelineLayout,
    multisampled_pipeline: wgpu::PipelineLayout,
    /// Group 2 of the finish of a view whose blended draws left something
    /// (`DrawnApart`), and the pipeline layouts with it, single-sample and
    /// multisampled.
    apart_layouts: [(wgpu::BindGroupLayout, wgpu::PipelineLayout); 2],
    params: wgpu::Buffer,
    bloom_sampler: wgpu::Sampler,
    /// Finish pipelines by the image's format and the world's samples, and
    /// whether its blended draws left something (`fog_apart`).
    pipelines: Vec<(ColorTarget, wgpu::RenderPipeline)>,
    /// Transparent viewport clears by HDR target samples, depth and motion
    /// (`clear_viewport`).
    clears: Vec<(ClearKey, wgpu::RenderPipeline)>,
    targets: Vec<HdrTarget>,
    /// The targets are copied from (`linear_tap.rs`).
    read_back: bool,
    pub post: Post,
    frame: u64,
    world_timer: Option<PassTimer>,
    /// The soft-particle pass, timed only in the frames that draw it.
    particles_timer: Option<PassTimer>,
    /// The sky's cloud layer, timed in the frames that draw it.
    clouds_timer: Option<PassTimer>,
    /// The clouds and rain before the world, in the views that draw them.
    clouds_before_timer: Option<PassTimer>,
    /// The backdrop's pass, timed in the frames that draw it.
    backdrop_timer: Option<PassTimer>,
    /// The precipitation pass, timed in the frames that draw it.
    precipitation_timer: Option<PassTimer>,
    post_timer: Option<PassTimer>,
    finish_timer: Option<PassTimer>,
    /// The bloom, adaptation, shafts and sun glow the post timer last timed.
    timed_post: (bool, bool, bool, bool),
}

impl Finish {
    pub fn new(gpu: &Gpu, shaders: &mut Shaders) -> Self {
        let device = &gpu.device;
        let shader = standard(shaders.module(device, Entry::Finish, Features::default()));
        let uniform = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let frame_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu finish frame"),
            entries: &[
                uniform(0),
                // The scene's weather map lies with its clouds' shade.
                wgpu::BindGroupLayoutEntry {
                    binding: 13,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let layout = |multisampled: bool| {
            let texture = |binding, sample_type, multisampled| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled,
                },
                count: None,
            };
            let float = wgpu::TextureSampleType::Float { filterable: false };
            let depth = wgpu::TextureSampleType::Depth;
            let (color, scene_depth) = if multisampled {
                (texture(4, float, true), texture(3, depth, true))
            } else {
                (texture(1, float, false), texture(2, depth, false))
            };
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("render-wgpu finish"),
                entries: &[
                    uniform(0),
                    color,
                    scene_depth,
                    texture(
                        5,
                        wgpu::TextureSampleType::Float { filterable: true },
                        false,
                    ),
                    wgpu::BindGroupLayoutEntry {
                        binding: 6,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    texture(7, float, false),
                    texture(
                        8,
                        wgpu::TextureSampleType::Float { filterable: true },
                        false,
                    ),
                ],
            })
        };
        let (single_layout, multisampled_layout) = (layout(false), layout(true));
        let pipeline_layout = |group: &wgpu::BindGroupLayout| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("render-wgpu finish"),
                bind_group_layouts: &[Some(&frame_layout), Some(group)],
                immediate_size: 0,
            })
        };
        let single_pipeline = pipeline_layout(&single_layout);
        let multisampled_pipeline = pipeline_layout(&multisampled_layout);
        let apart_layouts = [false, true].map(|multisampled| {
            let texture = |binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled,
                },
                count: None,
            };
            let first = 3 * u32::from(multisampled);
            let group = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("render-wgpu finish fogged apart"),
                entries: &[0, 1, 2].map(|target| texture(first + target)),
            });
            let own = if multisampled {
                &multisampled_layout
            } else {
                &single_layout
            };
            let pipeline = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("render-wgpu finish fogged apart"),
                bind_group_layouts: &[Some(&frame_layout), Some(own), Some(&group)],
                immediate_size: 0,
            });
            (group, pipeline)
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render-wgpu finish params"),
            size: PARAMS_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            shader,
            frame_layout,
            single_layout,
            multisampled_layout,
            single_pipeline,
            multisampled_pipeline,
            apart_layouts,
            params,
            bloom_sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("render-wgpu bloom"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            pipelines: Vec::new(),
            clears: Vec::new(),
            targets: Vec::new(),
            read_back: false,
            post: Post::new(gpu, shaders),
            frame: 0,
            world_timer: PassTimer::new(gpu, WORLD),
            particles_timer: PassTimer::new(gpu, PARTICLES),
            clouds_timer: PassTimer::new(gpu, CLOUDS),
            clouds_before_timer: PassTimer::new(gpu, CLOUDS_BEFORE),
            backdrop_timer: PassTimer::new(gpu, BACKDROP),
            precipitation_timer: PassTimer::new(gpu, PRECIPITATION),
            post_timer: PassTimer::new(gpu, POST),
            finish_timer: PassTimer::new(gpu, FINISH),
            timed_post: (false, false, false, false),
        }
    }

    /// A new frame: targets unused for a while are dropped and the timers
    /// take any times read back.
    pub fn begin_frame(&mut self, gpu: &Gpu) {
        self.frame += 1;
        self.post.begin_frame();
        for timer in [
            &mut self.world_timer,
            &mut self.particles_timer,
            &mut self.clouds_timer,
            &mut self.clouds_before_timer,
            &mut self.backdrop_timer,
            &mut self.precipitation_timer,
            &mut self.post_timer,
            &mut self.finish_timer,
        ]
        .into_iter()
        .flatten()
        {
            timer.collect(gpu);
        }
        let frame = self.frame;
        self.targets
            .retain(|target| frame - target.used <= TARGET_FRAMES_KEPT);
        for target in &mut self.targets {
            target.apart =
                (target.apart.take()).filter(|(_, drawn)| frame - drawn <= TARGET_FRAMES_KEPT);
            target
                .bloom
                .retain(|chain| frame - chain.used <= TARGET_FRAMES_KEPT);
            target
                .shafts
                .retain(|shafts| frame - shafts.used <= TARGET_FRAMES_KEPT);
        }
    }

    fn index(&self, width: u32, height: u32, samples: u32) -> Option<usize> {
        self.targets.iter().position(|target| {
            (target.width, target.height, target.samples) == (width, height, samples)
        })
    }

    /// Whether the targets are copied from: they are made again when it
    /// changes.
    pub fn set_read_back(&mut self, read_back: bool) {
        if self.read_back != read_back {
            self.read_back = read_back;
            self.targets.clear();
        }
    }

    /// The HDR target for a view target of this size and sample count, made
    /// if new; with `resolved`, its single-sample resolve too, and with
    /// `apart` what a view with distance fog has its blended draws leave.
    pub fn target(
        &mut self,
        gpu: &Gpu,
        (width, height, samples): (u32, u32, u32),
        resolved: bool,
        apart: bool,
    ) -> HdrViews {
        let read_back = if self.read_back {
            wgpu::TextureUsages::COPY_SRC
        } else {
            wgpu::TextureUsages::empty()
        };
        let texture = |samples| {
            gpu.device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("render-wgpu world HDR"),
                    size: crate::target::extent(width, height),
                    mip_level_count: 1,
                    sample_count: samples,
                    dimension: wgpu::TextureDimension::D2,
                    format: HDR_FORMAT,
                    // Copied into from Ray Reconstruction's result.
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING
                        | wgpu::TextureUsages::COPY_DST
                        | read_back,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let index = match self.index(width, height, samples) {
            Some(index) => index,
            None => {
                self.targets.push(HdrTarget {
                    width,
                    height,
                    samples,
                    color: texture(samples),
                    resolve: None,
                    apart: None,
                    bloom: Vec::new(),
                    shafts: Vec::new(),
                    luminance: None,
                    used: self.frame,
                });
                self.targets.len() - 1
            }
        };
        let target = &mut self.targets[index];
        target.used = self.frame;
        if resolved && samples > 1 && target.resolve.is_none() {
            target.resolve = Some(texture(1));
        }
        if apart {
            let made = target.apart.take().map_or_else(
                || {
                    crate::target::FOG_APART_FORMATS.map(|format| {
                        gpu.device
                            .create_texture(&wgpu::TextureDescriptor {
                                label: Some("render-wgpu world fogged apart"),
                                size: crate::target::extent(width, height),
                                mip_level_count: 1,
                                sample_count: samples,
                                dimension: wgpu::TextureDimension::D2,
                                format,
                                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                                    | wgpu::TextureUsages::TEXTURE_BINDING,
                                view_formats: &[],
                            })
                            .create_view(&Default::default())
                    })
                },
                |(made, _)| made,
            );
            target.apart = Some((made, self.frame));
        }
        HdrViews {
            color: target.color.clone(),
            apart: (target.apart.as_ref())
                .filter(|_| apart)
                .map(|(made, _)| ApartViews {
                    views: made.clone(),
                    drawn: Cell::new(false),
                }),
            resolve: if resolved && samples > 1 {
                target.resolve.clone()
            } else {
                None
            },
        }
    }

    /// The bloom chain for `viewport` (x, y, width, height in pixels) of
    /// the HDR target of this size and sample count, made if new.
    fn bloom_chain(
        &mut self,
        gpu: &Gpu,
        (width, height, samples): (u32, u32, u32),
        viewport: [u32; 4],
    ) -> Option<(usize, usize)> {
        let index = self.index(width, height, samples)?;
        let frame = self.frame;
        let size = (viewport[2], viewport[3]);
        let target = &mut self.targets[index];
        let chain = match target.bloom.iter().position(|chain| chain.key == size) {
            Some(chain) => chain,
            None => {
                target.bloom.push(Chain::bloom(gpu, size.0, size.1));
                target.bloom.len() - 1
            }
        };
        target.bloom[chain].used = frame;
        Some((index, chain))
    }

    /// The post timer's opening stamp for a world view's sun glow pass,
    /// which then begins its `bloom-exposure` time.
    pub fn glow_writes(&self) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        self.post_timer
            .as_ref()
            .and_then(|timer| timer.render_writes_between(true, false))
    }

    /// The sun's glow that `viewport`'s bloom adds (`Chain::glow`), at its
    /// first mip's size.
    pub fn glow_target(
        &mut self,
        gpu: &Gpu,
        size: (u32, u32, u32),
        viewport: [u32; 4],
    ) -> Option<wgpu::TextureView> {
        let (index, chain) = self.bloom_chain(gpu, size, viewport)?;
        self.targets[index].bloom[chain].glow.clone()
    }

    /// Keep `viewport`'s sun glow only where the backdrop just drawn into
    /// the HDR target of this size (resolved) leaves the sky open.
    pub fn uncover_glow(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        size: (u32, u32, u32),
        viewport: [u32; 4],
    ) {
        let Some((index, chain)) = self.bloom_chain(gpu, size, viewport) else {
            return;
        };
        let (width, height, _) = size;
        let [x, y, view_width, view_height] = viewport;
        let region = [
            x as f32 / width as f32,
            y as f32 / height as f32,
            view_width as f32 / width as f32,
            view_height as f32 / height as f32,
        ];
        let target = &self.targets[index];
        self.post.uncover_glow(
            gpu,
            encoder,
            (target.resolved(), region),
            (width, height),
            &target.bloom[chain],
        );
    }

    /// Bloom (with the sun's glow where `glow`; `glow_drawn` when this
    /// view's glow pass opened the time), auto exposure and sun shafts (the
    /// sun's place in the view's uv and how far the rays reach) from
    /// `viewport` (x, y, width, height in pixels) of the resolved world of
    /// the HDR target of this size and sample count, as of presentation time
    /// `now`; `timed` for a world view.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_post(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        (width, height, samples): (u32, u32, u32),
        viewport: [u32; 4],
        bloom: Option<BloomDescriptor>,
        (glow, glow_drawn): (bool, bool),
        drops: Option<crate::post::DrawGlow<'_>>,
        auto_exposure: Option<AutoExposureDescriptor>,
        shafts: Option<([f32; 2], f32)>,
        now: f64,
        timed: bool,
    ) {
        let Some(index) = self.index(width, height, samples) else {
            return;
        };
        let frame = self.frame;
        let [x, y, view_width, view_height] = viewport;
        let target = &mut self.targets[index];
        let chain = bloom.map(|_| {
            match target
                .bloom
                .iter()
                .position(|chain| chain.key == (view_width, view_height))
            {
                Some(chain) => chain,
                None => {
                    target
                        .bloom
                        .push(Chain::bloom(gpu, view_width, view_height));
                    target.bloom.len() - 1
                }
            }
        });
        if let Some(chain) = chain {
            target.bloom[chain].used = frame;
        }
        let shaft_targets = shafts.map(|_| {
            match target
                .shafts
                .iter()
                .position(|shafts| shafts.key == (view_width, view_height))
            {
                Some(index) => index,
                None => {
                    target
                        .shafts
                        .push(ShaftTargets::new(gpu, view_width, view_height));
                    target.shafts.len() - 1
                }
            }
        });
        if let Some(index) = shaft_targets {
            target.shafts[index].used = frame;
        }
        if auto_exposure.is_some() && target.luminance.is_none() {
            target.luminance = Some(Chain::luminance(gpu));
        }
        let target = &self.targets[index];
        let source = target.resolved().clone();
        let region = [
            x as f32 / width as f32,
            y as f32 / height as f32,
            view_width as f32 / width as f32,
            view_height as f32 / height as f32,
        ];
        // A median never mixes frames that did different work.
        let work = (
            bloom.is_some(),
            auto_exposure.is_some(),
            shafts.is_some(),
            glow_drawn,
        );
        if timed && work != self.timed_post {
            self.timed_post = work;
            if let Some(timer) = &mut self.post_timer {
                timer.restart();
            }
        }
        let timer = self.post_timer.as_ref().filter(|_| timed);
        // The stamps open on the first pass and close on the last.
        let last_is_bloom = auto_exposure.is_none() && shafts.is_none();
        if let (Some(bloom), Some(chain)) = (bloom, chain) {
            let stamps = timer.map(|timer| (timer, !glow_drawn, last_is_bloom));
            self.post.bloom(
                gpu,
                encoder,
                (&source, region),
                (width, height),
                &target.bloom[chain],
                bloom,
                glow,
                drops,
                stamps,
            );
        }
        if let (Some(auto), Some(chain)) = (auto_exposure, &target.luminance) {
            let stamps = timer.map(|timer| (timer, bloom.is_none(), shafts.is_none()));
            self.post.adapt(
                gpu,
                encoder,
                (&source, region),
                (width, height),
                chain,
                auto,
                now,
                stamps,
            );
        }
        if let (Some((sun, length)), Some(index)) = (shafts, shaft_targets) {
            let first = bloom.is_none() && auto_exposure.is_none();
            let stamps = timer.map(|timer| (timer, first, true));
            self.post.shafts(
                gpu,
                encoder,
                (&source, region),
                (width, height),
                &target.shafts[index],
                sun,
                length,
                stamps,
            );
        }
        if let Some(timer) = self.post_timer.as_mut().filter(|_| timed) {
            timer.resolve(encoder);
        }
    }

    /// The timer of a view layer's pass: the world's or the backdrop's (the
    /// viewmodel's is untimed).
    fn layer_timer(&self, layer: ViewLayer) -> Option<&PassTimer> {
        match layer {
            ViewLayer::World => self.world_timer.as_ref(),
            ViewLayer::Backdrop => self.backdrop_timer.as_ref(),
            ViewLayer::Viewmodel => None,
        }
    }

    /// A world or backdrop pass's stamps: `begin` on its first pass, `end`
    /// on its last (it splits around the water depth copy).
    pub fn layer_writes_between(
        &self,
        layer: ViewLayer,
        begin: bool,
        end: bool,
    ) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        self.layer_timer(layer)
            .and_then(|timer| timer.render_writes_between(begin, end))
    }

    /// After a timed world or backdrop pass, in its encoder.
    pub fn resolve_layer(&mut self, layer: ViewLayer, encoder: &mut wgpu::CommandEncoder) {
        let timer = match layer {
            ViewLayer::World => &mut self.world_timer,
            ViewLayer::Backdrop => &mut self.backdrop_timer,
            ViewLayer::Viewmodel => return,
        };
        if let Some(timer) = timer {
            timer.resolve(encoder);
        }
    }

    /// The soft-particle pass's stamps, for a world view.
    pub fn particles_writes(
        &self,
        timed: bool,
        begin: bool,
        end: bool,
    ) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        self.particles_timer
            .as_ref()
            .filter(|_| timed)
            .and_then(|timer| timer.render_writes_between(begin, end))
    }

    /// After a timed soft-particle pass, in its encoder.
    pub fn resolve_particles(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if let Some(timer) = &mut self.particles_timer {
            timer.resolve(encoder);
        }
    }

    /// The volumetric clouds' passes' stamps: `begin` on the march, `end` on
    /// the composite.
    pub fn clouds_writes_between(
        &self,
        begin: bool,
        end: bool,
    ) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        self.clouds_timer
            .as_ref()
            .and_then(|timer| timer.render_writes_between(begin, end))
    }

    /// After a cloud layer pass, in its encoder.
    pub fn resolve_clouds(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if let Some(timer) = &mut self.clouds_timer {
            timer.resolve(encoder);
        }
    }

    /// The stamps of the clouds before the world: on their first pass, and
    /// on their last.
    pub fn clouds_before_writes(&self) -> [Option<wgpu::RenderPassTimestampWrites<'_>>; 2] {
        [(true, false), (false, true)].map(|(begin, end)| {
            (self.clouds_before_timer.as_ref())
                .and_then(|timer| timer.render_writes_between(begin, end))
        })
    }

    /// After the clouds before the world, in their encoder.
    pub fn resolve_clouds_before(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if let Some(timer) = &mut self.clouds_before_timer {
            timer.resolve(encoder);
        }
    }

    /// The precipitation pass's stamps.
    pub fn precipitation_writes(&self) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        self.precipitation_timer
            .as_ref()
            .and_then(PassTimer::render_writes)
    }

    /// After a precipitation pass, in its encoder.
    pub fn resolve_precipitation(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if let Some(timer) = &mut self.precipitation_timer {
            timer.resolve(encoder);
        }
    }

    /// After a view's encoder was submitted: read its timed passes back.
    pub fn submitted(&mut self) {
        for timer in [
            &mut self.world_timer,
            &mut self.particles_timer,
            &mut self.clouds_timer,
            &mut self.clouds_before_timer,
            &mut self.backdrop_timer,
            &mut self.precipitation_timer,
            &mut self.post_timer,
            &mut self.finish_timer,
        ]
        .into_iter()
        .flatten()
        {
            timer.submitted();
        }
    }

    /// The clouds, backdrop, world, bloom and exposure, and finish timings,
    /// in frame order.
    pub fn timings(&self) -> Vec<GpuPassTiming> {
        [
            (&self.clouds_timer, CLOUDS),
            (&self.backdrop_timer, BACKDROP),
            (&self.world_timer, WORLD),
            (&self.particles_timer, PARTICLES),
            (&self.precipitation_timer, PRECIPITATION),
            (&self.post_timer, POST),
            (&self.finish_timer, FINISH),
            (&self.clouds_before_timer, CLOUDS_BEFORE),
        ]
        .into_iter()
        .map(|(timer, pass)| {
            timer
                .as_ref()
                .map_or_else(|| untimed(pass), PassTimer::readout)
        })
        .collect()
    }

    /// Clear the viewport of a multisampled or single-sample HDR target to
    /// transparent and, with `depth`, its depth to the far plane. Beside a
    /// motion target (`motion`), clear its motion too with `Some(true)` and
    /// keep it with `Some(false)`; guide targets after it (`guides`) are
    /// cleared and kept with the motion.
    pub fn clear_viewport(
        &mut self,
        device: &wgpu::Device,
        pass: &mut wgpu::RenderPass<'_>,
        samples: u32,
        depth: bool,
        motion: Option<bool>,
        guides: bool,
    ) {
        let index = match self
            .clears
            .iter()
            .position(|(key, _)| *key == (samples, depth, motion, guides))
        {
            Some(index) => index,
            None => {
                let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("render-wgpu world HDR clear"),
                    layout: Some(
                        &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                            label: Some("render-wgpu world HDR clear"),
                            bind_group_layouts: &[],
                            immediate_size: 0,
                        }),
                    ),
                    vertex: wgpu::VertexState {
                        module: &self.shader,
                        entry_point: Some("vs_clear"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: Default::default(),
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(depth),
                        depth_compare: Some(wgpu::CompareFunction::Always),
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    multisample: wgpu::MultisampleState {
                        count: samples,
                        ..Default::default()
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &self.shader,
                        entry_point: Some(match motion {
                            Some(true) if guides => "fs_clear_guides",
                            Some(true) => "fs_clear_motion",
                            _ => "fs_clear",
                        }),
                        compilation_options: Default::default(),
                        targets: &crate::pipelines::guided(
                            ColorTarget {
                                motion: motion.is_some(),
                                guides,
                                ..ColorTarget::new(HDR_FORMAT, samples)
                            }
                            .targets(
                                HDR_FORMAT.into(),
                                if motion == Some(true) {
                                    MotionWrite::Cover
                                } else {
                                    MotionWrite::None
                                },
                            ),
                            guides && motion == Some(true),
                        ),
                    }),
                    multiview_mask: None,
                    cache: None,
                });
                self.clears
                    .push(((samples, depth, motion, guides), pipeline));
                self.clears.len() - 1
            }
        };
        pass.set_pipeline(&self.clears[index].1);
        pass.draw(0..3, 0..1);
    }

    /// The formats of the images finished so far.
    pub fn formats(&self) -> Vec<wgpu::TextureFormat> {
        let mut formats: Vec<_> = self.pipelines.iter().map(|(key, _)| key.format).collect();
        formats.dedup();
        formats
    }

    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.pipelines.len()
    }

    /// Whether the pipeline of `key` (`Self::pipelines`) is there.
    pub fn made(&self, key: ColorTarget) -> bool {
        self.pipelines.iter().any(|(made, _)| *made == key)
    }

    pub fn keep(&mut self, key: ColorTarget, pipeline: wgpu::RenderPipeline) {
        if !self.made(key) {
            self.pipelines.push((key, pipeline));
        }
    }

    /// How the pipeline of `key` is made, by a frame or a worker.
    pub fn work(
        &self,
        key: ColorTarget,
    ) -> impl FnOnce(&wgpu::Device) -> wgpu::RenderPipeline + Send + 'static {
        let multisampled = key.samples > 1;
        let layout = if key.fog_apart {
            &self.apart_layouts[usize::from(multisampled)].1
        } else if multisampled {
            &self.multisampled_pipeline
        } else {
            &self.single_pipeline
        }
        .clone();
        let shader = self.shader.clone();
        move |device| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("render-wgpu finish"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_finish"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(match (key.fog_apart, multisampled) {
                        (false, false) => "fs_finish",
                        (false, true) => "fs_finish_multisampled",
                        (true, false) => "fs_finish_apart",
                        (true, true) => "fs_finish_apart_multisampled",
                    }),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: key.format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        }
    }

    /// Encode the finish pass of a view drawn into `target` within
    /// `viewport` (x, y, width, height), its world in the HDR target of the
    /// same size, finished with `frame` (the view's frame uniform); `timed`
    /// for a world view.
    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        target: &TargetView<'_>,
        viewport: [u32; 4],
        [frame, cloud_ground]: [&wgpu::Buffer; 2],
        post: FinishPost,
        apart: Option<DrawnApart>,
        timed: bool,
    ) {
        // The pipeline draws the image single-sample, averaging every sample
        // of a multisampled world.
        let left = apart.as_ref().and_then(|drawn| {
            let (width, height, samples) = drawn.size;
            let index = self.index(width, height, samples)?;
            Some(self.targets[index].apart.as_ref()?.0.clone())
        });
        let key = ColorTarget {
            fog_apart: left.is_some(),
            ..ColorTarget::new(target.format, target.samples)
        };
        let multisampled = key.samples > 1;
        if !self.made(key) {
            let pipeline = self.work(key)(&gpu.device);
            self.keep(key, pipeline);
        }
        let Some(index) = self.index(target.width, target.height, key.samples) else {
            return;
        };
        let hdr = &self.targets[index];
        let ceiling = ceiling(key.format);
        let bloom = hdr
            .bloom
            .iter()
            .find(|chain| chain.key == (viewport[2], viewport[3]))
            .filter(|_| post.bloom > 0.0);
        let shafts = hdr
            .shafts
            .iter()
            .find(|shafts| shafts.key == (viewport[2], viewport[3]))
            .filter(|_| post.shafts > 0.0);
        let [x, y, width, height] = viewport.map(|value| value as f32);
        let params = [
            x,
            y,
            width,
            height,
            ceiling,
            target.width as f32,
            target.height as f32,
            0.0,
            if bloom.is_some() { post.bloom } else { 0.0 },
            if post.auto_exposure { 1.0 } else { 0.0 },
            if shafts.is_some() { post.shafts } else { 0.0 },
            0.0,
            if post.fog { 1.0 } else { 0.0 },
            apart.as_ref().map_or(0.0, |drawn| drawn.scale),
            0.0,
            post.analytic_start,
        ];
        gpu.queue
            .write_buffer(&self.params, 0, bytemuck::cast_slice(&params));
        let frame_group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu finish frame"),
            layout: &self.frame_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: frame.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 13,
                    resource: cloud_ground.as_entire_binding(),
                },
            ],
        });
        let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu finish"),
            layout: if multisampled {
                &self.multisampled_layout
            } else {
                &self.single_layout
            },
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: if multisampled { 4 } else { 1 },
                    resource: wgpu::BindingResource::TextureView(&hdr.color),
                },
                wgpu::BindGroupEntry {
                    binding: if multisampled { 3 } else { 2 },
                    resource: wgpu::BindingResource::TextureView(target.depth),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(
                        bloom.map_or(&self.post.black, Chain::top),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::Sampler(&self.bloom_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(if post.auto_exposure {
                        self.post.exposure()
                    } else {
                        &self.post.unit
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(
                        shafts.map_or(&self.post.black, ShaftTargets::top),
                    ),
                },
            ],
        });
        let left = left.map(|[light, hidden, covers]| {
            let first = 3 * u32::from(multisampled);
            let entry = |binding, view| wgpu::BindGroupEntry {
                binding,
                resource: wgpu::BindingResource::TextureView(view),
            };
            gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu finish fogged apart"),
                layout: &self.apart_layouts[usize::from(multisampled)].0,
                entries: &[
                    entry(first, &light),
                    entry(first + 1, &hidden),
                    entry(first + 2, &covers),
                ],
            })
        });
        let pipeline = &self
            .pipelines
            .iter()
            .find(|(format, _)| *format == key)
            .expect("finish pipeline made")
            .1;
        let timer = self.finish_timer.as_ref().filter(|_| timed);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("render-wgpu finish"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target.color,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: timer.and_then(PassTimer::render_writes),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let [x, y, width, height] = viewport;
        pass.set_viewport(x as f32, y as f32, width as f32, height as f32, 0.0, 1.0);
        pass.set_scissor_rect(x, y, width, height);
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &frame_group, &[]);
        pass.set_bind_group(1, &group, &[]);
        if let Some(left) = &left {
            pass.set_bind_group(2, left, &[]);
        }
        pass.draw(0..3, 0..1);
        drop(pass);
        if let Some(timer) = self.finish_timer.as_mut().filter(|_| timed) {
            timer.resolve(encoder);
        }
    }
}
