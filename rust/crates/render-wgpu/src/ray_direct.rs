//! The direct light of a world view's opaque surfaces, traced as rays
//! (`RendererSettingsDescriptor::ray_traced_direct_light`,
//! `ray_direct.wgsl`): every light that casts shadows, the sun among them,
//! in place of its shadow map.
//!
//! - **Trace, then shade:** the view draws its opaque depth once more by the
//!   camera it draws with, jitter and all, so each pixel's surface is the
//!   world pass's own fragment. A compute pass picks the lights that could
//!   light it most from its light cluster, traces a ray to each, and stores
//!   which arrive ([`STORE_FORMAT`]). The opaque world pipelines
//!   (`RAY_DIRECT`) shade those with the fragment's normal and material, and
//!   leave them out of their own light loops; lights that cast nothing stay
//!   there.
//! - **Glowing parts** light what is around them through one more ray a
//!   pixel, its light kept in a store of its own ([`GLOW_FORMAT`]) made once
//!   something glows. Global illumination's paths bring that light where they
//!   draw, and an indirect light volume's probes inside it.
//! - **Shadow maps** keep their layers for what still reads them
//!   (`shadow_readers.rs`): blended surfaces, sprites, splats and fog are
//!   lit as ever.
//! - **Until it can draw** (the ray scene's first build, the pipelines a
//!   target's first use compiles), the world is lit through its shadow maps.

use crate::frame::PixelRect;
use crate::ray_glow::RayGlow;
use crate::slow_passes::{SlowPass, SlowPipelines, SlowWork};
use crate::Renderer;

/// Two light rows a word, the last one's share, the distance to the surface
/// and the way it faces (`ray.wgsl` `direct_words`).
const STORE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Uint;
/// The way toward the light of the parts that glow, and its colour
/// (`ray.wgsl` `glow_words`).
const GLOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Uint;
/// Per-slot tinted sun transmittance for all five selected direct lights
/// (`ray.wgsl` `ray_direct_tint`, `direct_tint_words`), allocated only when a
/// tinted-shadow caster exists.
const SUN_TINT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Uint;
/// `DirectParams` in `ray_direct.wgsl`.
const PARAMS_BYTES: u64 = 64 + 16 * 3;
const WORKGROUP: u32 = 8;
/// The most lights a view's rows may hold: a stored row is 16 bits, 0 for
/// none.
const MOST_LIGHTS: u32 = 0xffff;

/// A world view size's targets and groups.
struct View {
    size: (u32, u32),
    /// Samples per pixel the view draws with.
    samples: u32,
    depth: wgpu::TextureView,
    /// Where the pre-pass draws at several samples per pixel, and what binds
    /// it to the pass that keeps the nearest in `depth`.
    sampled: Option<(wgpu::TextureView, wgpu::BindGroup)>,
    light: wgpu::TextureView,
    /// Made once a part glows for the view.
    glow: Option<wgpu::TextureView>,
    /// Made once a tinted-shadow caster exists in the ray scene.
    sun_tint: Option<wgpu::TextureView>,
    params: wgpu::Buffer,
    /// The pass's group 1, dropped when what it binds is made again.
    pass_group: Option<wgpu::BindGroup>,
    /// Cached group 1 reading a shared single-sample target depth directly
    /// (`shared_occlusion_depth`), avoiding a redundant depth prepass copy.
    shared_pass: Option<(wgpu::TextureView, wgpu::BindGroup)>,
    /// Cached `SAMPLED` group reading a shared multisampled target depth into
    /// `nearest_depth_pipeline`.
    shared_sampled: Option<(wgpu::TextureView, wgpu::BindGroup)>,
    /// The world pipelines' group 4 over the stores, and what it was made
    /// from (`RayShadows::bound`).
    world: Option<(crate::ray_shadows::Bound, wgpu::BindGroup)>,
}

pub(crate) struct RayDirect {
    layout: wgpu::BindGroupLayout,
    sampled_layout: wgpu::BindGroupLayout,
    /// Keeps the nearest of each pixel's samples, made with the first view
    /// that has several.
    nearest: Option<wgpu::RenderPipeline>,
    views: Vec<View>,
    /// The pass's group 2 over the parts that glow (`ray_glow.rs`), by what
    /// of theirs it binds.
    glow_layout: wgpu::BindGroupLayout,
    glow_group: Option<(u64, wgpu::BindGroup)>,
    /// In place of a view's glow while nothing glows.
    unbound_glow: wgpu::TextureView,
    /// In place of a view's sun tint while no tinted caster exists.
    unbound_sun_tint: wgpu::TextureView,
    timer: Option<crate::timing::PassTimer>,
}

impl RayDirect {
    pub fn new(gpu: &crate::Gpu) -> Self {
        Self {
            layout: pass_layout(&gpu.device),
            sampled_layout: gpu.device.create_bind_group_layout(&SAMPLED),
            nearest: None,
            views: Vec::new(),
            glow_layout: glow_layout(&gpu.device),
            glow_group: None,
            unbound_glow: store(&gpu.device, (1, 1), GLOW_FORMAT),
            unbound_sun_tint: store(&gpu.device, (1, 1), SUN_TINT_FORMAT),
            timer: crate::timing::PassTimer::new(gpu, "ray-direct"),
        }
    }

    pub fn timing(&self) -> crate::GpuPassTiming {
        self.timer.as_ref().map_or_else(
            || crate::timing::untimed("ray-direct"),
            crate::timing::PassTimer::readout,
        )
    }

    pub fn timer(&self) -> Option<&crate::timing::PassTimer> {
        self.timer.as_ref()
    }

    /// The depth a view of `size` draws its pre-pass into.
    pub fn depth(&self, size: (u32, u32)) -> Option<&wgpu::TextureView> {
        let view = self.views.iter().find(|view| view.size == size)?;
        Some(
            view.sampled
                .as_ref()
                .map_or(&view.depth, |(depth, _)| depth),
        )
    }

    /// Trace a view of `size`, whose depth is in `shared_depth` (reused from
    /// `shared_occlusion_depth`) or in `self.depth(size)`, with `pipeline`
    /// ([`work`]). `depth_drawn` says whether a depth prepass wrote the start
    /// timestamp for this timer already.
    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::ComputePipeline,
        size: (u32, u32),
        viewport: PixelRect,
        frame: &wgpu::BindGroup,
        rays: &wgpu::BindGroup,
        glow: &RayGlow,
        shared_depth: Option<&wgpu::TextureView>,
        depth_drawn: bool,
    ) {
        let Some(at) = self.views.iter().position(|view| view.size == size) else {
            return;
        };
        let Some((_, glowing)) = &self.glow_group else {
            return;
        };
        let view = &mut self.views[at];
        let use_shared_single = shared_depth.is_some() && view.samples == 1;
        if let Some(target_depth) = shared_depth {
            if view.samples > 1 {
                if view
                    .shared_sampled
                    .as_ref()
                    .is_none_or(|(cached, _)| cached != target_depth)
                {
                    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("render-wgpu ray direct shared nearest depth"),
                        layout: &self.sampled_layout,
                        entries: &[wgpu::BindGroupEntry {
                            binding: SAMPLED.entries[0].binding,
                            resource: wgpu::BindingResource::TextureView(target_depth),
                        }],
                    });
                    view.shared_sampled = Some((target_depth.clone(), group));
                }
            } else if view
                .shared_pass
                .as_ref()
                .is_none_or(|(cached, _)| cached != target_depth)
            {
                let texture = |binding, view| wgpu::BindGroupEntry {
                    binding,
                    resource: wgpu::BindingResource::TextureView(view),
                };
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("render-wgpu ray direct light shared"),
                    layout: &self.layout,
                    entries: &[
                        texture(0, target_depth),
                        texture(1, &view.light),
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: view.params.as_entire_binding(),
                        },
                        texture(3, view.glow.as_ref().unwrap_or(&self.unbound_glow)),
                        texture(4, view.sun_tint.as_ref().unwrap_or(&self.unbound_sun_tint)),
                    ],
                });
                view.shared_pass = Some((target_depth.clone(), group));
            }
        }
        let sampled_group = if shared_depth.is_some() {
            view.shared_sampled.as_ref().map(|(_, group)| group)
        } else {
            view.sampled.as_ref().map(|(_, group)| group)
        };
        let group = if use_shared_single {
            view.shared_pass.as_ref().map(|(_, group)| group)
        } else {
            view.pass_group.as_ref()
        };
        let Some(group) = group else {
            return;
        };
        if let (Some(sampled_group), Some(nearest)) = (sampled_group, self.nearest.as_ref()) {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("render-wgpu ray direct nearest depth"),
                color_attachments: &[],
                depth_stencil_attachment: Some(crate::target::depth_attachment(
                    &view.depth,
                    crate::depth::CLEAR,
                )),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(nearest);
            pass.set_bind_group(0, sampled_group, &[]);
            pass.draw(0..3, 0..1);
        }
        {
            let writes = self.timer.as_ref().and_then(|timer| {
                if depth_drawn {
                    timer.compute_writes_between(false, true)
                } else {
                    timer.compute_writes()
                }
            });
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("render-wgpu ray direct light"),
                timestamp_writes: writes,
            });
            if view.glow.is_some() {
                glow.pick(&mut pass, frame, rays);
            }
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, frame, &[]);
            pass.set_bind_group(1, group, &[]);
            pass.set_bind_group(2, glowing, &[]);
            pass.set_bind_group(4, rays, &[]);
            pass.dispatch_workgroups(
                viewport.width.div_ceil(WORKGROUP),
                viewport.height.div_ceil(WORKGROUP),
                1,
            );
        }
        if let Some(timer) = &mut self.timer {
            timer.resolve(encoder);
        }
    }

    /// After the view's encoder is submitted.
    pub fn submitted(&mut self) {
        if let Some(timer) = &mut self.timer {
            timer.submitted();
        }
    }

    /// The view of `size`, drawn with `samples` per pixel, its glow's store
    /// held when `glows` and its sun-tint store held when `tinted`.
    fn view(
        &mut self,
        device: &wgpu::Device,
        size: (u32, u32),
        samples: u32,
        glows: bool,
        tinted: bool,
    ) -> usize {
        (self.views).retain(|view| view.size != size || view.samples == samples);
        let at = self
            .views
            .iter()
            .position(|view| view.size == size)
            .unwrap_or_else(|| {
                let depth = |samples| {
                    device
                        .create_texture(&wgpu::TextureDescriptor {
                            label: Some("render-wgpu ray direct depth"),
                            size: crate::target::extent(size.0, size.1),
                            mip_level_count: 1,
                            sample_count: samples,
                            dimension: wgpu::TextureDimension::D2,
                            format: crate::target::DEPTH_FORMAT,
                            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                                | wgpu::TextureUsages::TEXTURE_BINDING,
                            view_formats: &[],
                        })
                        .create_view(&Default::default())
                };
                let sampled = (samples > 1).then(|| {
                    let depth = depth(samples);
                    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("render-wgpu ray direct nearest depth"),
                        layout: &self.sampled_layout,
                        entries: &[wgpu::BindGroupEntry {
                            binding: SAMPLED.entries[0].binding,
                            resource: wgpu::BindingResource::TextureView(&depth),
                        }],
                    });
                    (depth, group)
                });
                self.views.push(View {
                    size,
                    samples,
                    depth: depth(1),
                    sampled,
                    light: store(device, size, STORE_FORMAT),
                    glow: None,
                    sun_tint: None,
                    params: device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("render-wgpu ray direct params"),
                        size: PARAMS_BYTES,
                        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    }),
                    pass_group: None,
                    shared_pass: None,
                    shared_sampled: None,
                    world: None,
                });
                self.views.len() - 1
            });
        let view = &mut self.views[at];
        if glows != view.glow.is_some() {
            view.glow = glows.then(|| store(device, size, GLOW_FORMAT));
            view.pass_group = None;
            view.shared_pass = None;
            view.world = None;
        }
        if tinted != view.sun_tint.is_some() {
            view.sun_tint = tinted.then(|| store(device, size, SUN_TINT_FORMAT));
            view.pass_group = None;
            view.shared_pass = None;
            view.world = None;
        }
        if view.pass_group.is_none() {
            let texture = |binding, view| wgpu::BindGroupEntry {
                binding,
                resource: wgpu::BindingResource::TextureView(view),
            };
            view.pass_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu ray direct light"),
                layout: &self.layout,
                entries: &[
                    texture(0, &view.depth),
                    texture(1, &view.light),
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: view.params.as_entire_binding(),
                    },
                    texture(3, view.glow.as_ref().unwrap_or(&self.unbound_glow)),
                    texture(4, view.sun_tint.as_ref().unwrap_or(&self.unbound_sun_tint)),
                ],
            }));
        }
        at
    }
}

/// The pre-pass's depth at several samples per pixel (`water_depth.wgsl`).
const SAMPLED: wgpu::BindGroupLayoutDescriptor<'static> = wgpu::BindGroupLayoutDescriptor {
    label: Some("render-wgpu ray direct sampled depth"),
    entries: &[wgpu::BindGroupLayoutEntry {
        binding: 1,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: true,
        },
        count: None,
    }],
};

/// A texture of `size` the pass writes and the world reads.
fn store(
    device: &wgpu::Device,
    size: (u32, u32),
    format: wgpu::TextureFormat,
) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("render-wgpu ray direct light"),
            size: crate::target::extent(size.0, size.1),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

/// What group 4 binds where no direct light is traced: no lights, no glow, no
/// tinted sun transmittance.
pub(crate) fn unbound_stores(device: &wgpu::Device) -> [wgpu::TextureView; 3] {
    [STORE_FORMAT, GLOW_FORMAT, SUN_TINT_FORMAT].map(|format| store(device, (1, 1), format))
}

/// Group 1 of the pass; group 0 is the frame's and 4 the ray scene's.
fn pass_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty,
        count: None,
    };
    let stored = |format| wgpu::BindingType::StorageTexture {
        access: wgpu::StorageTextureAccess::WriteOnly,
        format,
        view_dimension: wgpu::TextureViewDimension::D2,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("render-wgpu ray direct light"),
        entries: &[
            entry(
                0,
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
            ),
            entry(1, stored(STORE_FORMAT)),
            entry(
                2,
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            ),
            entry(3, stored(GLOW_FORMAT)),
            entry(4, stored(SUN_TINT_FORMAT)),
        ],
    })
}

/// Group 2 of the pass: the points picked of what glows and its sources,
/// where `ray_lights.wgsl` binds them.
fn glow_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("render-wgpu ray direct glow"),
        entries: &[1, 2].map(|binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }),
    })
}

impl Renderer {
    /// Whether the opaque world's direct light draws as rays: asked for,
    /// with shadows on, on a device that traces rays.
    pub(crate) fn ray_direct_drawn(&self) -> bool {
        self.options.settings.ray_traced_direct_light
            && self.options.settings.shadows
            && crate::ray_scene::refusal(&self.gpu).is_none()
    }

    /// Ready a world view of `size` to trace its direct light by the camera
    /// it draws with (`view_proj`, `eye`), and return the world pipelines'
    /// group 4. None while it cannot. The parts that `glow` light it too.
    pub(crate) fn prepare_ray_direct(
        &mut self,
        size: (u32, u32),
        samples: u32,
        view_proj: &glam::Mat4,
        eye: glam::Vec3,
        viewport: PixelRect,
        glow: bool,
    ) -> Option<wgpu::BindGroup> {
        if !self.traces_direct || self.lights.world.count >= MOST_LIGHTS {
            return None;
        }
        self.refresh_ray_trace_group().then_some(())?;
        // The parts are listed since the frame asked for it: with glass now.
        self.sun_pass_ready(SlowPass::Lamps).then_some(())?;
        if glow {
            self.prepare_ray_glow();
        }
        let mut direct = self.ray_direct.take()?;
        let mut glowing = 0;
        if let Some(shadows) = &self.ray_shadows {
            let list = &shadows.glow;
            if glow {
                glowing = list.count();
            }
            if (direct.glow_group.as_ref()).is_none_or(|(made, _)| *made != list.made) {
                let mut binding = 1..;
                let group = self
                    .gpu
                    .device
                    .create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("render-wgpu ray direct glow"),
                        layout: &direct.glow_layout,
                        entries: &list.bound().map(|resource| wgpu::BindGroupEntry {
                            binding: binding.next().expect("endless"),
                            resource,
                        }),
                    });
                direct.glow_group = Some((list.made, group));
            }
        }
        let tinted = self.glass_in_sun();
        let at = direct.view(&self.gpu.device, size, samples, glowing > 0, tinted);
        let group = self.ray_shadows.as_ref().and_then(|shadows| {
            let bound = shadows.bound()?;
            let view = &mut direct.views[at];
            if view.world.as_ref().is_none_or(|(was, _)| *was != bound) {
                view.world = self
                    .ray_direct_group(
                        shadows,
                        &view.light,
                        view.glow.as_ref(),
                        view.sun_tint.as_ref(),
                    )
                    .map(|group| (bound, group));
            }
            view.world.as_ref().map(|(_, group)| group.clone())
        });
        if group.is_some() {
            if samples > 1 && direct.nearest.is_none() {
                direct.nearest = Some(self.nearest_depth_pipeline());
            }
            if let Some(timer) = &mut direct.timer {
                timer.collect(&self.gpu);
            }
            let mut params = [0u32; (PARAMS_BYTES / 4) as usize];
            params[..16].copy_from_slice(
                &crate::ray_shadows::places_from_clip(view_proj, eye)
                    .to_cols_array()
                    .map(f32::to_bits),
            );
            params[16..19].copy_from_slice(&eye.to_array().map(f32::to_bits));
            params[20..26].copy_from_slice(&[
                viewport.x,
                viewport.y,
                viewport.width,
                viewport.height,
                glowing,
                u32::from(tinted),
            ]);
            self.gpu
                .queue
                .write_buffer(&direct.views[at].params, 0, bytemuck::cast_slice(&params));
        }
        self.ray_direct = Some(direct);
        group
    }

    /// What keeps the nearest of the samples a [`SAMPLED`] group binds.
    fn nearest_depth_pipeline(&mut self) -> wgpu::RenderPipeline {
        let device = &self.gpu.device;
        let module = crate::pipelines::standard(self.layouts.shaders.module(
            device,
            crate::shaders::Entry::WaterDepth,
            crate::shaders::Features::default(),
        ));
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu ray direct nearest depth"),
            bind_group_layouts: &[Some(&device.create_bind_group_layout(&SAMPLED))],
            immediate_size: 0,
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("render-wgpu ray direct nearest depth"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_fullscreen"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: crate::target::DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_nearest_depth"),
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview_mask: None,
            cache: None,
        })
    }
}

/// How the pass is made.
pub(crate) fn work(
    frame: wgpu::BindGroupLayout,
    rays: wgpu::BindGroupLayout,
    features: crate::shaders::Features,
) -> SlowWork {
    Box::new(move |device, shaders| {
        let module = shaders
            .module(device, crate::shaders::Entry::RayDirect, features)
            .expect("the traced direct light composes");
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu ray direct light"),
            bind_group_layouts: &[
                Some(&frame),
                Some(&pass_layout(device)),
                Some(&glow_layout(device)),
                None,
                Some(&rays),
            ],
            immediate_size: 0,
        });
        SlowPipelines::Compute(
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("render-wgpu ray direct light"),
                layout: Some(&layout),
                module: &module,
                entry_point: Some("cs_direct"),
                compilation_options: Default::default(),
                cache: None,
            }),
        )
    })
}
