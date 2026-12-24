//! What blends under the sea: a layer the sea's surface reads.
//!
//! The surface writes depth over a copy of the opaque scene, so what blends
//! after it is hidden wherever it lies below. A view draws what may lie
//! there first, into a layer of its own at one sample
//! a pixel, tested against the opaque depth: its colour, premultiplied, and
//! where it stands (`rusty::submerged`). The surface then shows the layer as
//! it shows the bed, each thing bent, lit and dimmed by the water over it
//! (`ocean_surface.wgsl` `submerged_along`).
//!
//! The same things draw again after the sea, which hides what of them is
//! under it: a mast of weed that stands out of the water shows below it
//! through the layer and above it as ever.
//!
//! From inside the water those later draws are what shows, over no depth of
//! their own, and the water between them and the eye is taken from the layer
//! (`ocean_under.wgsl`).
//!
//! A texel keeps one depth, the mean of what it shows. Coarser levels of the
//! depths are what a bent line of sight is looked along, so that a few looks
//! miss nothing between them. The layer is made
//! when something first lies in the water, and costs nothing until then.

use crate::finish::HDR_FORMAT;
use crate::gpu::Gpu;
use crate::target::extent;
use crate::timing::{GpuPassTiming, PassTimer};

/// How near a texel's things stand and their weight.
pub(crate) const SURFACE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;
const PASS: &str = "ocean-submerged";
/// Levels of the surface: the coarsest's texels are 16 pixels wide.
const LEVELS: u32 = 5;

struct Layer {
    size: (u32, u32),
    /// What the surface reads: the colour and every level of the depths.
    views: [wgpu::TextureView; 2],
    /// The depths' levels to draw into, and each to draw the next from.
    levels: Vec<wgpu::TextureView>,
    finer: Vec<wgpu::BindGroup>,
    bytes: u64,
}

pub(crate) struct Submerged {
    layer: Option<Layer>,
    /// One empty texel, where nothing lies in the water.
    nothing: wgpu::TextureView,
    /// Group 3 of the water's own passes: the colour and the depths, and the
    /// shafts of sunlight (`Shafts::views`).
    pub layout: wgpu::BindGroupLayout,
    coarsen: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    timer: Option<PassTimer>,
    timed: bool,
}

fn texture(
    gpu: &Gpu,
    label: &str,
    size: (u32, u32),
    format: wgpu::TextureFormat,
    levels: u32,
) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: extent(size.0, size.1),
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

impl Submerged {
    pub fn new(gpu: &Gpu) -> Self {
        let shader = gpu
            .device
            .create_shader_module(wgpu::include_wgsl!("submerged_coarse.wgsl"));
        Self {
            layout: gpu
                .device
                .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("render-wgpu ocean submerged"),
                    entries: &[0, 1, 2, 3].map(|binding| wgpu::BindGroupLayoutEntry {
                        binding,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    }),
                }),
            coarsen: gpu
                .device
                .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("render-wgpu ocean submerged coarse"),
                    layout: None,
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("vs"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some("fs"),
                        compilation_options: Default::default(),
                        targets: &[Some(SURFACE_FORMAT.into())],
                    }),
                    multiview_mask: None,
                    cache: None,
                }),
            sampler: gpu.device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("render-wgpu ocean submerged coarse"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            layer: None,
            nothing: texture(
                gpu,
                "render-wgpu ocean nothing submerged",
                (1, 1),
                HDR_FORMAT,
                1,
            )
            .create_view(&Default::default()),
            timer: PassTimer::new(gpu, PASS),
            timed: false,
        }
    }

    pub fn collect(&mut self, gpu: &Gpu) {
        if let Some(timer) = &mut self.timer {
            timer.collect(gpu);
        }
    }

    /// Begin the layer's pass over a view of `size`, tested against the
    /// opaque scene's `depth`, which its soft draws read as well.
    pub fn begin<'e>(
        &mut self,
        gpu: &Gpu,
        encoder: &'e mut wgpu::CommandEncoder,
        size: (u32, u32),
        depth: &wgpu::TextureView,
    ) -> wgpu::RenderPass<'e> {
        if self.layer.as_ref().is_none_or(|layer| layer.size != size) {
            self.layer = Some(self.layer(gpu, size));
        }
        let layer = self.layer.as_ref().expect("made above");
        let views = [&layer.views[0], &layer.levels[0]];
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("render-wgpu ocean submerged"),
            color_attachments: &views.map(|view| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })
            }),
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: None,
                stencil_ops: None,
            }),
            timestamp_writes: self
                .timer
                .as_ref()
                .and_then(|timer| timer.render_writes_between(true, false)),
            occlusion_query_set: None,
            multiview_mask: None,
        })
    }

    fn layer(&self, gpu: &Gpu, size: (u32, u32)) -> Layer {
        let color = texture(
            gpu,
            "render-wgpu ocean submerged colour",
            size,
            HDR_FORMAT,
            1,
        );
        let count = LEVELS.min(size.0.max(size.1).ilog2() + 1);
        let surface = texture(
            gpu,
            "render-wgpu ocean submerged surface",
            size,
            SURFACE_FORMAT,
            count,
        );
        let levels: Vec<_> = (0..count)
            .map(|level| {
                surface.create_view(&wgpu::TextureViewDescriptor {
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let finer = levels[..levels.len() - 1]
            .iter()
            .map(|view| {
                gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("render-wgpu ocean submerged coarse"),
                    layout: &self.coarsen.get_bind_group_layout(0),
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&self.sampler),
                        },
                    ],
                })
            })
            .collect();
        let texels =
            |level: u32| u64::from((size.0 >> level).max(1)) * u64::from((size.1 >> level).max(1));
        Layer {
            size,
            views: [&color, &surface].map(|texture| texture.create_view(&Default::default())),
            levels,
            finer,
            bytes: 8 * texels(0) + 4 * (0..count).map(texels).sum::<u64>(),
        }
    }

    /// After the layer's pass: its depths' coarser levels.
    pub fn end(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if let Some(layer) = &self.layer {
            let last = layer.finer.len();
            for (level, finer) in layer.finer.iter().enumerate() {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("render-wgpu ocean submerged coarse"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &layer.levels[level + 1],
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: self
                        .timer
                        .as_ref()
                        .and_then(|timer| timer.render_writes_between(false, level + 1 == last)),
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.coarsen);
                pass.set_bind_group(0, finer, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        if let Some(timer) = &mut self.timer {
            timer.resolve(encoder);
            self.timed = true;
        }
    }

    pub fn submitted(&mut self) {
        if let Some(timer) = self.timer.as_mut().filter(|_| self.timed) {
            timer.submitted();
        }
        self.timed = false;
    }

    /// The layer's colour and surface, where this view `drew` them.
    pub fn views(&self, drew: bool) -> [&wgpu::TextureView; 2] {
        match &self.layer {
            Some(layer) if drew => layer.views.each_ref(),
            _ => [&self.nothing; 2],
        }
    }

    /// The same for the water's own passes, with the `shafts`, in `layout`.
    pub fn bind_group(
        &self,
        gpu: &Gpu,
        drew: bool,
        shafts: &[wgpu::TextureView; 2],
    ) -> wgpu::BindGroup {
        let [color, surface] = self.views(drew);
        let texture = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu ocean submerged"),
            layout: &self.layout,
            entries: &[
                texture(0, color),
                texture(1, surface),
                texture(2, &shafts[0]),
                texture(3, &shafts[1]),
            ],
        })
    }

    pub fn timing(&self) -> GpuPassTiming {
        self.timer
            .as_ref()
            .map_or_else(|| crate::timing::untimed(PASS), PassTimer::readout)
    }

    pub fn bytes(&self) -> u64 {
        self.layer.as_ref().map_or(0, |layer| layer.bytes)
    }
}
