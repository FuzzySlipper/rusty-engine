//! The volumetric clouds as each view sees them, at reduced resolution and
//! gathered over frames (`sky.wgsl` `fs_clouds_march`, `fs_clouds_resolve`,
//! `fs_clouds_composite`). Each world view (by camera and viewport) keeps a
//! target smaller than itself and a history of it: every frame the clouds
//! are marched from starts that move each frame, joined with each pixel's
//! cloud as the previous frame saw it (reprojected by the camera's move, the
//! cloud's distance and the clouds' drift, and held to what the pixels about
//! it show now), copied out as the next history, and drawn over the view's
//! background, upscaled. A view seen for the first time, a new size, or a
//! camera that jumped starts afresh: that frame has no history.
//!
//! Under a temporal upscale stage the two histories run in series: this
//! one gathers the march's starts in the reduced target, and the stage
//! gathers the jittered picture the composite draws into, following the
//! clouds' motion (`sky.wgsl` `fs_sky_motion_marched`: the drift and the
//! camera's move at the distance kept beside the colour). Both reproject by
//! the same drift, so a cloud keeps its place in each; the stage's own reset
//! does not reach this one, which resets on its own terms above.
//!
//! A reading beside the output's frames (a tool's capture,
//! `Renderer::reading`) marches against a matching view's history but keeps
//! nothing: no history, camera, time or count of its own frames. A still
//! (`still.rs`) marches with no history.

use glam::{Mat4, Vec3};
use render_model::VolumetricCloudsQuality;
use render_shaders::{Entry, Features};

use super::{bind, buffer_entry, sampler_entry, texture_entry, Drawn};
use crate::camera::CameraMatrices;
use crate::frame::PixelRect;
use crate::pipelines::{standard, Layouts};
use crate::Gpu;

pub(crate) const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The clouds' distance, kilometres.
pub(crate) const FAR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;
/// The reduced target's size: the view's divided by this, each way.
const REDUCTION: u32 = 2;
/// `CloudMarchParams`: a matrix and three vectors, the last the front's.
const PARAMS_BYTES: u64 = 64 + 16 + 16 + 16;
const PARAMS_WORLD: u64 = 64 + 16 + 16;
/// The share of a pixel's new march blended into its history each frame,
/// by quality.
const WEIGHT_LOW: f32 = 0.12;
const WEIGHT_HIGH: f32 = 0.08;
/// A camera that moves farther than this in one frame has cut, metres.
const CUT_DISTANCE: f32 = 50.0;
/// A view's history unused for this many cloudy views is dropped.
const HISTORY_KEPT: u64 = 240;
/// The step phase's increment each frame (the golden ratio's fraction), so
/// successive offsets spread evenly.
const PHASE_STEP: f32 = 0.618_034;

/// One view's reduced clouds and their history.
struct History {
    camera: Option<String>,
    viewport: PixelRect,
    size: [u32; 2],
    gathered: Gathered,
    params: wgpu::Buffer,
    /// By the light it reads (`Drawn::light_key`).
    march_groups: [Option<wgpu::BindGroup>; 3],
    composite_group: wgpu::BindGroup,
    front: Option<Front>,
    view_proj: Mat4,
    eye: Vec3,
    time: f64,
    /// How far the clouds had drifted then (`clouds::drifted`).
    drifted: [f64; 3],
    frames: u32,
    used: u64,
}

/// A march's colour and distance, gathered over the frames.
struct Gathered {
    /// This frame's march, then it with the frames before.
    marched: [wgpu::TextureView; 2],
    /// The light within the clouds in this frame's march, once there was some.
    lamps: Option<Within>,
    current: wgpu::Texture,
    current_views: [wgpu::TextureView; 2],
    history: wgpu::Texture,
    resolve_group: wgpu::BindGroup,
}

/// The light within the clouds of a march, apart from its colour, and that of
/// the frame before for a temporal stage, which starts anew where they differ
/// (`sky.wgsl` `fs_sky_motion_marched_lamps`).
struct Within {
    /// Each with the group that adds it to the clouds; one until a temporal
    /// stage reads them.
    drawn: Vec<(wgpu::TextureView, wgpu::BindGroup)>,
    /// The one drawn last, and whether there was light in it.
    newest: usize,
    lit: bool,
    /// A reading drew it: the frames' own last one is the other.
    read: bool,
    /// What the sky's motion reads, by the newest.
    relit: [Option<wgpu::BindGroup>; 2],
}

/// How a march's light stands to the frames about it.
#[derive(Clone, Copy)]
pub(crate) struct LampFrames {
    /// A reading keeps no history.
    pub reading: bool,
    /// A temporal stage follows, which compares it with the last frame's.
    pub compared: bool,
}

/// What a view's clouds before its world draw into, and read.
struct Front {
    /// How far the world stands.
    until: wgpu::TextureView,
    gathered: Gathered,
    until_group: wgpu::BindGroup,
    /// By the light it reads (`Drawn::light_key`).
    before_groups: [Option<wgpu::BindGroup>; 3],
    over_group: wgpu::BindGroup,
}

/// The pipelines of the clouds before the world: by the depth's samples (one,
/// or more), and what draws over the world by its image's format too.
struct FrontPipelines {
    until: [Option<wgpu::RenderPipeline>; 2],
    before: Option<wgpu::RenderPipeline>,
    over: Vec<((wgpu::TextureFormat, bool), wgpu::RenderPipeline)>,
}

/// The world a view drew, whose clouds before it `encode_front` draws.
pub(crate) struct FrontView<'a> {
    pub samples: u32,
    /// The world's depth, for group 2 (`Effects::scene_depth_bind_group`),
    /// and its viewport there.
    pub depth: &'a wgpu::BindGroup,
    pub depth_layouts: [&'a wgpu::BindGroupLayout; 2],
    pub depth_viewport: PixelRect,
    /// The finished image, and the view's place in it.
    pub image: &'a wgpu::TextureView,
    pub format: wgpu::TextureFormat,
    pub area: PixelRect,
    /// A reading keeps no history.
    pub reading: bool,
}

/// Group 3 of the views' passes (`sky.wgsl`): the march's, the resolve's
/// and the composite's, which the glow and the sky's motion share.
pub(crate) struct ViewLayouts {
    pub march: wgpu::BindGroupLayout,
    pub resolve: wgpu::BindGroupLayout,
    pub composite: wgpu::BindGroupLayout,
    pub lamps: wgpu::BindGroupLayout,
    /// The composite's with the light within the clouds, this frame's and the
    /// last one's.
    pub relit: wgpu::BindGroupLayout,
    until: wgpu::BindGroupLayout,
    pub before: wgpu::BindGroupLayout,
    over: wgpu::BindGroupLayout,
}

impl ViewLayouts {
    pub fn new(device: &wgpu::Device) -> Self {
        use wgpu::TextureViewDimension::{D2, D3};
        let stage = wgpu::ShaderStages::FRAGMENT;
        let uniform = buffer_entry(8, stage, wgpu::BufferBindingType::Uniform, false);
        let flat = |binding| texture_entry(binding, stage, D2, false);
        let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        Self {
            march: layout(
                "render-wgpu cloud march",
                &[
                    texture_entry(0, stage, D3, false),
                    texture_entry(1, stage, D3, false),
                    uniform,
                    flat(15),
                ],
            ),
            resolve: layout(
                "render-wgpu cloud resolve",
                &[
                    uniform,
                    flat(9),
                    flat(10),
                    flat(11),
                    sampler_entry(14, stage),
                ],
            ),
            composite: layout(
                "render-wgpu cloud composite",
                &[flat(12), flat(13), sampler_entry(14, stage)],
            ),
            lamps: layout("render-wgpu clouds' lamps", &[flat(17)]),
            relit: layout(
                "render-wgpu clouds relit",
                &[
                    flat(12),
                    flat(13),
                    sampler_entry(14, stage),
                    flat(17),
                    flat(18),
                ],
            ),
            until: layout("render-wgpu clouds until", &[uniform]),
            before: layout(
                "render-wgpu clouds before",
                &[
                    texture_entry(0, stage, D3, false),
                    texture_entry(1, stage, D3, false),
                    uniform,
                    flat(15),
                    flat(16),
                ],
            ),
            over: layout("render-wgpu clouds over", &[uniform, flat(12), flat(16)]),
        }
    }
}

/// The march's or the resolve's pipeline: colour and distance, replaced.
pub(super) fn pipeline(
    device: &wgpu::Device,
    layouts: &Layouts,
    module: &wgpu::ShaderModule,
    entry: &str,
) -> wgpu::RenderPipeline {
    let marches = entry == "fs_clouds_march";
    let groups = if marches {
        [
            Some(&layouts.frame),
            Some(&layouts.sky),
            Some(&layouts.cloud_scape),
            Some(&layouts.cloud_views.march),
        ]
    } else {
        [
            Some(&layouts.frame),
            None,
            None,
            Some(&layouts.cloud_views.resolve),
        ]
    };
    covering(
        device,
        module,
        entry,
        &groups,
        &[Some(FORMAT.into()), Some(FAR_FORMAT.into())],
    )
}

/// A pipeline that covers its targets by one fragment `entry` of the sky's.
pub(super) fn covering(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    entry: &str,
    groups: &[Option<&wgpu::BindGroupLayout>],
    targets: &[Option<wgpu::ColorTargetState>],
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(entry),
        bind_group_layouts: groups,
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(entry),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("vs_sky"),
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

pub(crate) struct CloudViews {
    sampler: wgpu::Sampler,
    /// Blue noise that says how far into a step each pixel starts.
    grain: wgpu::TextureView,
    histories: Vec<History>,
    front: FrontPipelines,
    views_drawn: u64,
}

/// What a view's composite needs: its reduced target's bind group.
pub(crate) struct CloudFrame {
    pub index: usize,
}

impl CloudViews {
    pub fn new(gpu: &Gpu) -> Self {
        use wgpu::util::DeviceExt as _;
        Self {
            sampler: gpu.device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("render-wgpu cloud views"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                ..Default::default()
            }),
            grain: gpu
                .device
                .create_texture_with_data(
                    &gpu.queue,
                    &wgpu::TextureDescriptor {
                        label: Some("render-wgpu cloud grain"),
                        size: wgpu::Extent3d {
                            width: 64,
                            height: 64,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: wgpu::TextureFormat::Rg8Unorm,
                        usage: wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    },
                    wgpu::util::TextureDataOrder::LayerMajor,
                    crate::ray_shadows::BLUE_NOISE,
                )
                .create_view(&Default::default()),
            histories: Vec::new(),
            front: FrontPipelines {
                until: [None, None],
                before: None,
                over: Vec::new(),
            },
            views_drawn: 0,
        }
    }

    /// Ready the view's reduced target and write its march parameters, for
    /// `encode` and the composite. A `reading` reads the view's history and leaves it
    /// as it was (and does not `keep`); a `still` starts afresh.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        layouts: &ViewLayouts,
        camera: Option<&str>,
        viewport: PixelRect,
        matrices: &CameraMatrices,
        quality: VolumetricCloudsQuality,
        time: f64,
        drifted: [f64; 3],
        reading: bool,
        still: bool,
    ) -> CloudFrame {
        self.views_drawn += 1;
        let drawn = self.views_drawn;
        self.histories
            .retain(|history| drawn - history.used <= HISTORY_KEPT);
        // A still has no frames to gather the finer picture from.
        let reduction = if still { 1 } else { REDUCTION };
        let size = [
            viewport.width.div_ceil(reduction).max(1),
            viewport.height.div_ceil(reduction).max(1),
        ];
        let found = self.histories.iter().position(|history| {
            history.camera.as_deref() == camera
                && history.viewport == viewport
                && history.size == size
        });
        let index = match found {
            Some(index) => index,
            None => {
                let history = self.make(gpu, layouts, camera, viewport, size);
                self.histories.push(history);
                self.histories.len() - 1
            }
        };
        let history = &mut self.histories[index];
        history.used = drawn;
        // The eye as the clouds then saw it, who moved since.
        let gone = super::drifted_since(drifted, history.drifted);
        let eye = history.eye + gone;
        let cut = still || eye.distance(matrices.eye) > CUT_DISTANCE || time < history.time;
        let frames = if cut { 0 } else { history.frames };
        if !reading {
            history.frames = frames;
        }
        let weight = match (frames, quality) {
            _ if still => -1.0,
            (0, _) => 0.0,
            (_, VolumetricCloudsQuality::High) => WEIGHT_HIGH,
            _ => WEIGHT_LOW,
        };
        let phase = if frames == 0 {
            0.0
        } else {
            (frames as f32 * PHASE_STEP).fract()
        };
        let values: Vec<f32> = history
            .view_proj
            .to_cols_array()
            .into_iter()
            .chain([gone.x, gone.y, gone.z, 0.0])
            .chain([weight, phase, size[0] as f32, size[1] as f32])
            .collect();
        gpu.queue
            .write_buffer(&history.params, 0, bytemuck::cast_slice(&values));
        CloudFrame { index }
    }

    fn make(
        &self,
        gpu: &Gpu,
        layouts: &ViewLayouts,
        camera: Option<&str>,
        viewport: PixelRect,
        size: [u32; 2],
    ) -> History {
        let device = &gpu.device;
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render-wgpu cloud march params"),
            size: PARAMS_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let gathered = Gathered::new(device, layouts, size, &params, &self.sampler);
        let view = wgpu::BindingResource::TextureView;
        let composite_group = bind(
            device,
            "render-wgpu cloud composite",
            &layouts.composite,
            &[
                (12, view(&gathered.current_views[0])),
                (13, view(&gathered.current_views[1])),
                (14, wgpu::BindingResource::Sampler(&self.sampler)),
            ],
        );
        History {
            camera: camera.map(str::to_owned),
            viewport,
            size,
            gathered,
            params,
            march_groups: Default::default(),
            composite_group,
            front: None,
            view_proj: Mat4::IDENTITY,
            eye: Vec3::ZERO,
            time: 0.0,
            drifted: [0.0; 3],
            frames: 0,
            used: 0,
        }
    }

    pub fn composite_group(&self, frame: &CloudFrame) -> &wgpu::BindGroup {
        &self.histories[frame.index].composite_group
    }

    /// What the sky's motion reads in a frame whose lights within the clouds
    /// changed; none where the view drew no such light.
    pub fn relit_group(&self, frame: &CloudFrame) -> Option<&wgpu::BindGroup> {
        let within = self.histories[frame.index].gathered.lamps.as_ref()?;
        within.relit[within.newest].as_ref()
    }

    /// March `frame`'s clouds, join them with its history and, unless `frames`
    /// is a reading's, keep them for the next. `groups` are the frame's and the
    /// sky's, `stamps` the first pass's.
    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &mut self,
        gpu: &Gpu,
        layouts: &ViewLayouts,
        encoder: &mut wgpu::CommandEncoder,
        clouds: &Drawn<'_>,
        frame: &CloudFrame,
        [frame_group, sky_group]: [&wgpu::BindGroup; 2],
        frames: LampFrames,
        stamps: Option<wgpu::RenderPassTimestampWrites<'_>>,
    ) {
        let history = &mut self.histories[frame.index];
        let view = wgpu::BindingResource::TextureView;
        let march_group = history.march_groups[clouds.light_key].get_or_insert_with(|| {
            bind(
                &gpu.device,
                "render-wgpu cloud march",
                &layouts.march,
                &[
                    (0, view(clouds.light[0])),
                    (1, view(clouds.light[1])),
                    (8, history.params.as_entire_binding()),
                    (15, view(&self.grain)),
                ],
            )
        });
        let gathered = &mut history.gathered;
        let label = "render-wgpu clouds march";
        let lit = clouds.lamps.is_some();
        let sampler = &self.sampler;
        gathered.ready_lamps(&gpu.device, layouts, sampler, encoder, lit, frames);
        let mut march = gathered.march(encoder, label, lit, stamps);
        march.set_bind_group(0, frame_group, &[]);
        march.set_pipeline(clouds.lamps.map_or(clouds.march, |lamps| &lamps.march));
        march.set_bind_group(1, sky_group, &[]);
        march.set_bind_group(2, clouds.scape, &[]);
        march.set_bind_group(3, &*march_group, &[]);
        march.draw(0..3, 0..1);
        drop(march);
        gathered.resolve(encoder, clouds, frame_group, frames.reading);
    }

    /// Draw the clouds and rain between the eye and the world of `frame`'s
    /// view over its finished image. `groups` are the frame's and the sky's;
    /// `stamps` the first pass's and the last's.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_front(
        &mut self,
        gpu: &Gpu,
        layouts: &mut Layouts,
        encoder: &mut wgpu::CommandEncoder,
        clouds: &Drawn<'_>,
        frame: &CloudFrame,
        world: &FrontView<'_>,
        [frame_group, sky_group]: [&wgpu::BindGroup; 2],
        stamps: [Option<wgpu::RenderPassTimestampWrites<'_>>; 2],
    ) {
        let device = &gpu.device;
        self.front.ready(device, layouts, world);
        let own = &layouts.cloud_views;
        let history = &mut self.histories[frame.index];
        let place = world.depth_viewport;
        gpu.queue.write_buffer(
            &history.params,
            PARAMS_WORLD,
            bytemuck::cast_slice(
                &[place.x, place.y, place.width, place.height].map(|side| side as f32),
            ),
        );
        let view = wgpu::BindingResource::TextureView;
        let size = history.size;
        let params = &history.params;
        let front = history.front.get_or_insert_with(|| {
            let texture = |label, format| {
                device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some(label),
                        size: wgpu::Extent3d {
                            width: size[0],
                            height: size[1],
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    })
                    .create_view(&Default::default())
            };
            let until = texture("render-wgpu clouds until", FAR_FORMAT);
            let gathered = Gathered::new(device, own, size, params, &self.sampler);
            Front {
                until_group: bind(
                    device,
                    "render-wgpu clouds until",
                    &own.until,
                    &[(8, params.as_entire_binding())],
                ),
                over_group: bind(
                    device,
                    "render-wgpu clouds over",
                    &own.over,
                    &[
                        (8, params.as_entire_binding()),
                        (
                            12,
                            wgpu::BindingResource::TextureView(&gathered.current_views[0]),
                        ),
                        (16, wgpu::BindingResource::TextureView(&until)),
                    ],
                ),
                before_groups: Default::default(),
                until,
                gathered,
            }
        });
        let before_group = front.before_groups[clouds.light_key].get_or_insert_with(|| {
            bind(
                device,
                "render-wgpu clouds before the world",
                &own.before,
                &[
                    (0, view(clouds.light[0])),
                    (1, view(clouds.light[1])),
                    (8, params.as_entire_binding()),
                    (15, view(&self.grain)),
                    (16, view(&front.until)),
                ],
            )
        });
        let [first, last] = stamps;
        let clear = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
        let mut until = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("render-wgpu clouds until"),
            color_attachments: &[attached(&front.until, clear)],
            depth_stencil_attachment: None,
            timestamp_writes: first,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        until.set_bind_group(0, frame_group, &[]);
        until.set_pipeline(
            self.front.until[sampled(world.samples)]
                .as_ref()
                .expect("made"),
        );
        until.set_bind_group(2, world.depth, &[]);
        until.set_bind_group(3, &front.until_group, &[]);
        until.draw(0..3, 0..1);
        drop(until);
        let gathered = &mut front.gathered;
        let label = "render-wgpu clouds before the world";
        let lit = clouds.lamps.is_some();
        // These draw over the finished image, after any temporal stage.
        let frames = LampFrames {
            reading: world.reading,
            compared: false,
        };
        gathered.ready_lamps(device, own, &self.sampler, encoder, lit, frames);
        let mut before = gathered.march(encoder, label, lit, None);
        before.set_bind_group(0, frame_group, &[]);
        let unlit = self.front.before.as_ref().expect("made");
        before.set_pipeline(clouds.lamps.map_or(unlit, |lamps| &lamps.before));
        before.set_bind_group(1, sky_group, &[]);
        before.set_bind_group(2, clouds.scape, &[]);
        before.set_bind_group(3, &*before_group, &[]);
        before.draw(0..3, 0..1);
        drop(before);
        gathered.resolve(encoder, clouds, frame_group, world.reading);
        let mut over = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("render-wgpu clouds over"),
            color_attachments: &[attached(world.image, wgpu::LoadOp::Load)],
            depth_stencil_attachment: None,
            timestamp_writes: last,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        world.area.set_on(&mut over);
        over.set_bind_group(0, frame_group, &[]);
        over.set_pipeline(self.front.over(world).expect("made"));
        over.set_bind_group(2, world.depth, &[]);
        over.set_bind_group(3, &front.over_group, &[]);
        over.draw(0..3, 0..1);
    }

    /// Of a march that was kept: where the camera stood.
    pub fn keep(
        &mut self,
        frame: &CloudFrame,
        matrices: &CameraMatrices,
        time: f64,
        drifted: [f64; 3],
    ) {
        let history = &mut self.histories[frame.index];
        history.view_proj = matrices.view_proj;
        history.eye = matrices.eye;
        history.time = time;
        history.drifted = drifted;
        history.frames = history.frames.saturating_add(1);
    }
}

fn attached(
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
) -> Option<wgpu::RenderPassColorAttachment<'_>> {
    Some(wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: wgpu::Operations {
            load,
            store: wgpu::StoreOp::Store,
        },
    })
}

/// A pass into a march's colour and distance, and the light within it.
fn gathering<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    label: &str,
    [color, far]: &[wgpu::TextureView; 2],
    lamps: Option<&wgpu::TextureView>,
    stamps: Option<wgpu::RenderPassTimestampWrites<'_>>,
) -> wgpu::RenderPass<'e> {
    let clear = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
    let targets = [Some(color), Some(far), lamps];
    let targets = targets.map(|view| view.and_then(|view| attached(view, clear)));
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &targets[..if lamps.is_some() { 3 } else { 2 }],
        depth_stencil_attachment: None,
        timestamp_writes: stamps,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

impl Gathered {
    fn new(
        device: &wgpu::Device,
        layouts: &ViewLayouts,
        size: [u32; 2],
        params: &wgpu::Buffer,
        sampler: &wgpu::Sampler,
    ) -> Self {
        let texture = |label, format, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: extent(size),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: usage | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let drawn = wgpu::TextureUsages::RENDER_ATTACHMENT;
        let whole = |texture: &wgpu::Texture| texture.create_view(&Default::default());
        let marched = [FORMAT, FAR_FORMAT]
            .map(|format| whole(&texture("render-wgpu clouds marched", format, drawn)));
        let current = texture(
            "render-wgpu clouds",
            FORMAT,
            drawn | wgpu::TextureUsages::COPY_SRC,
        );
        let current_views = [
            whole(&current),
            whole(&texture("render-wgpu clouds' distance", FAR_FORMAT, drawn)),
        ];
        let history = texture(
            "render-wgpu clouds before",
            FORMAT,
            wgpu::TextureUsages::COPY_DST,
        );
        let before = whole(&history);
        let view = wgpu::BindingResource::TextureView;
        let resolve_group = bind(
            device,
            "render-wgpu cloud resolve",
            &layouts.resolve,
            &[
                (8, params.as_entire_binding()),
                (9, view(&marched[0])),
                (10, view(&marched[1])),
                (11, view(&before)),
                (14, wgpu::BindingResource::Sampler(sampler)),
            ],
        );
        Self {
            marched,
            lamps: None,
            current,
            current_views,
            history,
            resolve_group,
        }
    }

    /// Have what this frame's light within the clouds draws into, where it is
    /// `lit`, and where the last one was and the two are compared.
    fn ready_lamps(
        &mut self,
        device: &wgpu::Device,
        layouts: &ViewLayouts,
        sampler: &wgpu::Sampler,
        encoder: &mut wgpu::CommandEncoder,
        lit: bool,
        frames: LampFrames,
    ) {
        let after = !frames.reading && self.lamps.as_ref().is_some_and(|within| within.lit);
        if !lit && !after {
            return;
        }
        let size = self.current.size();
        let within = self.lamps.get_or_insert_with(|| Within {
            drawn: Vec::new(),
            newest: 0,
            lit: false,
            read: false,
            relit: [None, None],
        });
        while within.drawn.len() < if frames.compared { 2 } else { 1 } {
            let label = "render-wgpu clouds' lamps";
            let light = device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default());
            let entries = [(17, wgpu::BindingResource::TextureView(&light))];
            let group = bind(device, label, &layouts.lamps, &entries);
            within.drawn.push((light, group));
        }
        if let [first, second] = &within.drawn[..] {
            let view = wgpu::BindingResource::TextureView;
            if !within.read {
                within.newest = 1 - within.newest;
            }
            within.read = frames.reading;
            within.relit[within.newest].get_or_insert_with(|| {
                let mut lights = [first, second];
                lights.rotate_left(within.newest);
                let [now, before] = lights;
                bind(
                    device,
                    "render-wgpu clouds relit",
                    &layouts.relit,
                    &[
                        (12, view(&self.current_views[0])),
                        (13, view(&self.current_views[1])),
                        (14, wgpu::BindingResource::Sampler(sampler)),
                        (17, view(&now.0)),
                        (18, view(&before.0)),
                    ],
                )
            });
        }
        if !lit {
            // The frame after the last light: none of it, which the march
            // without lights does not write.
            let dark = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("render-wgpu clouds' lamps out"),
                color_attachments: &[attached(&within.drawn[within.newest].0, dark)],
                ..Default::default()
            });
        }
        if !frames.reading {
            within.lit = lit;
        }
    }

    /// A pass into this frame's march, where it is `lit` into the light within
    /// the clouds too.
    fn march<'e>(
        &self,
        encoder: &'e mut wgpu::CommandEncoder,
        label: &str,
        lit: bool,
        stamps: Option<wgpu::RenderPassTimestampWrites<'_>>,
    ) -> wgpu::RenderPass<'e> {
        let within = (self.lamps.as_ref().filter(|_| lit)).map(|w| &w.drawn[w.newest].0);
        gathering(encoder, label, &self.marched, within, stamps)
    }

    /// This frame's march joined with the frames before, kept as the next
    /// frame's history unless it is a `reading`, and then with the light
    /// within it, which no history holds.
    fn resolve(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        clouds: &Drawn<'_>,
        frame_group: &wgpu::BindGroup,
        reading: bool,
    ) {
        let label = "render-wgpu clouds resolve";
        let mut resolve = gathering(encoder, label, &self.current_views, None, None);
        resolve.set_bind_group(0, frame_group, &[]);
        resolve.set_pipeline(clouds.resolve);
        resolve.set_bind_group(3, &self.resolve_group, &[]);
        resolve.draw(0..3, 0..1);
        drop(resolve);
        if !reading {
            encoder.copy_texture_to_texture(
                self.current.as_image_copy(),
                self.history.as_image_copy(),
                self.current.size(),
            );
        }
        let (Some(lamps), Some(within)) = (clouds.lamps, &self.lamps) else {
            return;
        };
        let mut add = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("render-wgpu clouds' lamps"),
            color_attachments: &[attached(&self.current_views[0], wgpu::LoadOp::Load)],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        add.set_pipeline(&lamps.add);
        add.set_bind_group(3, &within.drawn[within.newest].1, &[]);
        add.draw(0..3, 0..1);
    }
}

fn extent([width, height]: [u32; 2]) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    }
}

/// Which of the depth's two kinds has `samples`.
fn sampled(samples: u32) -> usize {
    usize::from(samples > 1)
}

impl FrontPipelines {
    fn over(&self, world: &FrontView<'_>) -> Option<&wgpu::RenderPipeline> {
        let key = (world.format, world.samples > 1);
        (self.over.iter()).find_map(|(made, pipeline)| (*made == key).then_some(pipeline))
    }

    /// Make what `world` draws with, where it is not made yet.
    fn ready(&mut self, device: &wgpu::Device, layouts: &mut Layouts, world: &FrontView<'_>) {
        let kind = sampled(world.samples);
        if self.before.is_some() && self.until[kind].is_some() && self.over(world).is_some() {
            return;
        }
        let module = standard(
            layouts
                .shaders
                .module(device, Entry::Sky, Features::default()),
        );
        let own = &layouts.cloud_views;
        let depth = world.depth_layouts[kind];
        let entry = |names: [&'static str; 2]| names[kind];
        self.before.get_or_insert_with(|| {
            covering(
                device,
                &module,
                "fs_clouds_before",
                &[
                    Some(&layouts.frame),
                    Some(&layouts.sky),
                    Some(&layouts.cloud_scape),
                    Some(&own.before),
                ],
                &[Some(FORMAT.into()), Some(FAR_FORMAT.into())],
            )
        });
        self.until[kind].get_or_insert_with(|| {
            covering(
                device,
                &module,
                entry(["fs_clouds_until", "fs_clouds_until_multisampled"]),
                &[Some(&layouts.frame), None, Some(depth), Some(&own.until)],
                &[Some(FAR_FORMAT.into())],
            )
        });
        if self.over(world).is_none() {
            let pipeline = covering(
                device,
                &module,
                entry(["fs_clouds_over", "fs_clouds_over_multisampled"]),
                &[Some(&layouts.frame), None, Some(depth), Some(&own.over)],
                &[Some(wgpu::ColorTargetState {
                    format: world.format,
                    // Premultiplied, over an image that keeps its alpha.
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING.color,
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::Zero,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            );
            self.over
                .push(((world.format, world.samples > 1), pipeline));
        }
    }
}
