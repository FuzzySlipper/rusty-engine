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
use crate::Renderer;

/// Two light rows a word, the last one's share, the distance to the surface
/// and the way it faces (`ray.wgsl` `direct_words`).
const STORE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Uint;
/// The way toward the light of the parts that glow, and its colour
/// (`ray.wgsl` `glow_words`).
const GLOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Uint;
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
    params: wgpu::Buffer,
    /// The pass's group 1, dropped when what it binds is made again.
    pass_group: Option<wgpu::BindGroup>,
    /// The world pipelines' group 4 over the stores, and what it was made
    /// from (`RayShadows::bound`).
    world: Option<(crate::ray_shadows::Bound, wgpu::BindGroup)>,
}

pub(crate) struct RayDirect {
    layout: wgpu::BindGroupLayout,
    pipeline: Option<wgpu::ComputePipeline>,
    /// Keeps the nearest of each pixel's samples, made with the first view
    /// that has several.
    nearest: Option<wgpu::RenderPipeline>,
    views: Vec<View>,
    /// The parts that glow, as `ray_gi::source_words` lists them, and what
    /// is written into `sources`.
    glowing: Vec<u32>,
    sources: wgpu::Buffer,
    faces: crate::ray_gi::GlowingFaces,
    /// In place of a view's glow while nothing glows.
    unbound_glow: wgpu::TextureView,
    timer: Option<crate::timing::PassTimer>,
}

impl RayDirect {
    pub fn new(gpu: &crate::Gpu) -> Self {
        Self {
            layout: pass_layout(&gpu.device),
            pipeline: None,
            nearest: None,
            views: Vec::new(),
            glowing: Vec::new(),
            sources: crate::ray_gi::sources_buffer(&gpu.device, 1),
            faces: crate::ray_gi::GlowingFaces::new(&gpu.device),
            unbound_glow: store(&gpu.device, (1, 1), GLOW_FORMAT),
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

    /// Trace a view of `size`, whose pre-pass has drawn, then read the
    /// pass's time.
    pub fn encode(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        size: (u32, u32),
        viewport: PixelRect,
        frame: &wgpu::BindGroup,
        rays: &wgpu::BindGroup,
    ) {
        let view = self.views.iter().find(|view| view.size == size);
        let (Some(group), Some(pipeline)) = (
            view.and_then(|view| view.pass_group.as_ref()),
            &self.pipeline,
        ) else {
            return;
        };
        if let Some(((_, group), pipeline)) = view
            .and_then(|view| view.sampled.as_ref())
            .zip(self.nearest.as_ref())
        {
            let depth = &view.expect("its samples were found").depth;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("render-wgpu ray direct nearest depth"),
                color_attachments: &[],
                depth_stencil_attachment: Some(crate::target::depth_attachment(
                    depth,
                    crate::depth::CLEAR,
                )),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..3, 0..1);
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("render-wgpu ray direct light"),
                timestamp_writes: self
                    .timer
                    .as_ref()
                    .and_then(|timer| timer.compute_writes_between(false, true)),
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, frame, &[]);
            pass.set_bind_group(1, group, &[]);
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
    /// held when `glows`.
    fn view(
        &mut self,
        device: &wgpu::Device,
        size: (u32, u32),
        samples: u32,
        glows: bool,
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
                        layout: &device.create_bind_group_layout(&SAMPLED),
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
                    params: device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("render-wgpu ray direct params"),
                        size: PARAMS_BYTES,
                        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    }),
                    pass_group: None,
                    world: None,
                });
                self.views.len() - 1
            });
        let view = &mut self.views[at];
        if glows != view.glow.is_some() {
            view.glow = glows.then(|| store(device, size, GLOW_FORMAT));
            view.pass_group = None;
            view.world = None;
        }
        if view.pass_group.is_none() {
            let texture = |binding, view| wgpu::BindGroupEntry {
                binding,
                resource: wgpu::BindingResource::TextureView(view),
            };
            fn buffer(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
                wgpu::BindGroupEntry {
                    binding,
                    resource: buffer.as_entire_binding(),
                }
            }
            view.pass_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu ray direct light"),
                layout: &self.layout,
                entries: &[
                    texture(0, &view.depth),
                    texture(1, &view.light),
                    buffer(2, &view.params),
                    buffer(3, &self.sources),
                    texture(4, view.glow.as_ref().unwrap_or(&self.unbound_glow)),
                    buffer(5, &self.faces.buffer),
                ],
            }));
        }
        at
    }

    /// List the parts that glow for the pass, `emissive` or none; how many.
    fn write_glowing(&mut self, gpu: &crate::Gpu, emissive: &[crate::ray_gi::EmissivePart]) -> u32 {
        let (words, lit) = crate::ray_gi::source_words(&[], emissive);
        let mut grows = self.faces.write(gpu, lit);
        if words != self.glowing {
            let needed = words.len() as u64 * 4;
            if needed > self.sources.size() {
                self.sources = crate::ray_gi::sources_buffer(
                    &gpu.device,
                    (emissive.len() as u64).next_power_of_two(),
                );
                grows = true;
            }
            if !words.is_empty() {
                gpu.queue
                    .write_buffer(&self.sources, 0, bytemuck::cast_slice(&words));
            }
            self.glowing = words;
        }
        if grows {
            for view in &mut self.views {
                view.pass_group = None;
            }
        }
        emissive.len() as u32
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

/// What group 4 binds where no direct light is traced: no lights, no glow.
pub(crate) fn unbound_stores(device: &wgpu::Device) -> [wgpu::TextureView; 2] {
    [STORE_FORMAT, GLOW_FORMAT].map(|format| store(device, (1, 1), format))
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
            entry(
                3,
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            ),
            entry(4, stored(GLOW_FORMAT)),
            entry(
                5,
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            ),
        ],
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
        let mut direct = self.ray_direct.take()?;
        let emissive = (self.ray_shadows.as_ref())
            .filter(|_| glow)
            .map_or(&[][..], crate::ray_shadows::RayShadows::emissive);
        let glowing = direct.write_glowing(&self.gpu, emissive);
        let at = direct.view(&self.gpu.device, size, samples, glowing > 0);
        let group = self.ray_shadows.as_ref().and_then(|shadows| {
            let bound = shadows.bound()?;
            let view = &mut direct.views[at];
            if view.world.as_ref().is_none_or(|(was, _)| *was != bound) {
                view.world = self
                    .ray_direct_group(shadows, &view.light, view.glow.as_ref())
                    .map(|group| (bound, group));
            }
            view.world.as_ref().map(|(_, group)| group.clone())
        });
        if group.is_some() {
            self.make_ray_direct_pipeline(&mut direct);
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
            params[20..25].copy_from_slice(&[
                viewport.x,
                viewport.y,
                viewport.width,
                viewport.height,
                glowing,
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

    fn make_ray_direct_pipeline(&mut self, direct: &mut RayDirect) {
        if direct.pipeline.is_some() {
            return;
        }
        let device = &self.gpu.device;
        let module = self
            .layouts
            .shaders
            .module(
                device,
                crate::shaders::Entry::RayDirect,
                crate::shaders::Features::RAY_TRACE,
            )
            .expect("the traced direct light composes");
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu ray direct light"),
            bind_group_layouts: &[
                Some(&self.layouts.frame),
                Some(&direct.layout),
                None,
                None,
                self.layouts.ray.as_ref(),
            ],
            immediate_size: 0,
        });
        direct.pipeline = Some(
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("render-wgpu ray direct light"),
                layout: Some(&layout),
                module: &module,
                entry_point: Some("cs_direct"),
                compilation_options: Default::default(),
                cache: None,
            }),
        );
    }
}
