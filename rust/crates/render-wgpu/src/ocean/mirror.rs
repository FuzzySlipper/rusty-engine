//! What the sea mirrors that the view does not show, by one ray for two pixels
//! (`ocean_mirror.wgsl`), after its surface has drawn.
//!
//! The surface writes where each of its pixels still wants a ray, which way
//! and for how much of its colour ([`FORMAT`]). One pass sends the rays, into
//! a target half as wide as the view, and another gives each pixel what its
//! ray or those beside it met. Rays sent by the surface itself cost many times
//! as much: far waves are slivers of triangles, each of which shades whole
//! quads of pixels, and nearer waves draw over farther ones.

use crate::finish::HDR_FORMAT;
use crate::frame::PixelRect;
use crate::gpu::Gpu;
use crate::pipelines::{standard, Layouts};
use crate::target::extent;
use crate::timing::{GpuPassTiming, PassTimer};

/// `rusty::ray` `mirrored_words`.
pub(crate) const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Uint;
/// What the rays met.
const TRACED_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
pub(super) const PASS: &str = "ocean-mirror";
const LABEL: Option<&str> = Some("render-wgpu ocean mirror");

struct Kept {
    size: (u32, u32),
    samples: u32,
    /// What the surface writes.
    view: wgpu::TextureView,
    traced: wgpu::TextureView,
    /// The surface's words, and what the rays met beside them.
    trace_group: wgpu::BindGroup,
    fill_group: wgpu::BindGroup,
}

/// The two passes, for single-sample or multisampled views.
struct Stage {
    trace_layout: wgpu::BindGroupLayout,
    fill_layout: wgpu::BindGroupLayout,
    trace_pipeline_layout: wgpu::PipelineLayout,
    fill_pipeline_layout: wgpu::PipelineLayout,
}

fn begin<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    color: wgpu::RenderPassColorAttachment<'_>,
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
) -> wgpu::RenderPass<'e> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: LABEL,
        color_attachments: &[Some(color)],
        depth_stencil_attachment: None,
        timestamp_writes,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

pub(crate) struct Mirror {
    stages: [Stage; 2],
    /// By the samples a pixel of the view has: the one that sends the rays, and
    /// the one that fills the view.
    pipelines: Vec<(u32, [wgpu::RenderPipeline; 2])>,
    shader: wgpu::ShaderModule,
    kept: Option<Kept>,
    timer: Option<PassTimer>,
    timed: bool,
}

impl Mirror {
    /// None on a device that traces no rays. `depth_layouts` bind the view's
    /// depth.
    pub fn new(
        gpu: &Gpu,
        layouts: &mut Layouts,
        depth_layouts: [&wgpu::BindGroupLayout; 2],
    ) -> Option<Self> {
        let ray = layouts.ray.as_ref()?;
        let device = &gpu.device;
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
        let layout = |entries: &[_]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: LABEL,
                entries,
            })
        };
        let pipeline_layout = |groups: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: LABEL,
                bind_group_layouts: groups,
                immediate_size: 0,
            })
        };
        let stages = [false, true].map(|multisampled| {
            let words = texture(
                u32::from(multisampled),
                wgpu::TextureSampleType::Uint,
                multisampled,
            );
            let traced = texture(
                2,
                wgpu::TextureSampleType::Float { filterable: false },
                false,
            );
            let trace_layout = layout(&[words]);
            let fill_layout = layout(&[words, traced]);
            let depth = depth_layouts[usize::from(multisampled)];
            let groups = [Some(&layouts.frame), None, Some(depth)];
            Stage {
                trace_pipeline_layout: pipeline_layout(
                    &[&groups[..], &[Some(&trace_layout), Some(ray)]].concat(),
                ),
                fill_pipeline_layout: pipeline_layout(
                    &[&groups[..], &[Some(&fill_layout)]].concat(),
                ),
                trace_layout,
                fill_layout,
            }
        });
        let shader = standard(layouts.shaders.module(
            device,
            render_shaders::Entry::OceanMirror,
            render_shaders::Features::RAY_REFLECTION,
        ));
        Some(Self {
            stages,
            pipelines: Vec::new(),
            shader,
            kept: None,
            timer: PassTimer::new(gpu, PASS),
            timed: false,
        })
    }

    /// Compile what a view of `samples` a pixel needs, before its passes.
    pub fn prepare(&mut self, gpu: &Gpu, samples: u32) {
        if self.pipelines.iter().any(|(kept, _)| *kept == samples) {
            return;
        }
        let at = usize::from(samples > 1);
        let stage = &self.stages[at];
        let pipeline = |layout, entry_point, count, target| {
            gpu.device
                .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: LABEL,
                    layout: Some(layout),
                    vertex: wgpu::VertexState {
                        module: &self.shader,
                        entry_point: Some("vs_mirror"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState {
                        count,
                        ..Default::default()
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &self.shader,
                        entry_point: Some(entry_point),
                        compilation_options: Default::default(),
                        targets: &[Some(target)],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
        };
        let add = |src_factor| wgpu::BlendComponent {
            src_factor,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let pipelines = [
            pipeline(
                &stage.trace_pipeline_layout,
                ["fs_trace", "fs_trace_multisampled"][at],
                1,
                TRACED_FORMAT.into(),
            ),
            pipeline(
                &stage.fill_pipeline_layout,
                ["fs_fill", "fs_fill_multisampled"][at],
                samples,
                wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: add(wgpu::BlendFactor::One),
                        alpha: add(wgpu::BlendFactor::Zero),
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                },
            ),
        ];
        self.pipelines.push((samples, pipelines));
    }

    /// Where the surface of a view of `size` writes what waits for a ray.
    pub fn target(&mut self, gpu: &Gpu, size: (u32, u32), samples: u32) -> &wgpu::TextureView {
        let same = |kept: &Kept| (kept.size, kept.samples) == (size, samples);
        if !self.kept.as_ref().is_some_and(same) {
            let at = usize::from(samples > 1);
            let texture = |width, samples, format| {
                gpu.device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: LABEL,
                        size: extent(width, size.1),
                        mip_level_count: 1,
                        sample_count: samples,
                        dimension: wgpu::TextureDimension::D2,
                        format,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    })
                    .create_view(&Default::default())
            };
            let view = texture(size.0, samples, FORMAT);
            let traced = texture(size.0.div_ceil(2), 1, TRACED_FORMAT);
            let entry = |binding, view| wgpu::BindGroupEntry {
                binding,
                resource: wgpu::BindingResource::TextureView(view),
            };
            let group = |layout, entries: &[_]| {
                gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: LABEL,
                    layout,
                    entries,
                })
            };
            let words = entry(at as u32, &view);
            let trace_group = group(&self.stages[at].trace_layout, std::slice::from_ref(&words));
            let fill_group = group(&self.stages[at].fill_layout, &[words, entry(2, &traced)]);
            self.kept = Some(Kept {
                size,
                samples,
                view,
                traced,
                trace_group,
                fill_group,
            });
        }
        &self.kept.as_ref().expect("made above").view
    }

    /// Send the rays, with the ray scene's group, and lay what they met over
    /// the view's `color` in `viewport`. `bind` binds the frame in group 0 and
    /// the view's depth in 2.
    pub fn encode(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        rays: &wgpu::BindGroup,
        color: wgpu::RenderPassColorAttachment<'_>,
        viewport: PixelRect,
        bind: impl Fn(&mut wgpu::RenderPass<'_>),
    ) {
        let Some(kept) = &self.kept else {
            return;
        };
        let made = (self.pipelines.iter()).find(|(samples, _)| *samples == kept.samples);
        let Some((_, pipelines)) = made else {
            return;
        };
        let stamps = |first: bool| {
            (self.timer.as_ref()).and_then(|timer| timer.render_writes_between(first, !first))
        };
        let traced = wgpu::RenderPassColorAttachment {
            view: &kept.traced,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        };
        let mut pass = begin(encoder, traced, stamps(true));
        bind(&mut pass);
        pass.set_pipeline(&pipelines[0]);
        pass.set_bind_group(3, &kept.trace_group, &[]);
        pass.set_bind_group(4, rays, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        let mut pass = begin(encoder, color, stamps(false));
        viewport.set_on(&mut pass);
        bind(&mut pass);
        pass.set_pipeline(&pipelines[1]);
        pass.set_bind_group(3, &kept.fill_group, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        if let Some(timer) = &mut self.timer {
            timer.resolve(encoder);
            self.timed = true;
        }
    }

    pub fn collect(&mut self, gpu: &Gpu) {
        if let Some(timer) = &mut self.timer {
            timer.collect(gpu);
        }
    }

    pub fn submitted(&mut self) {
        if let Some(timer) = self.timer.as_mut().filter(|_| self.timed) {
            timer.submitted();
        }
        self.timed = false;
    }

    pub fn timing(&self) -> GpuPassTiming {
        (self.timer.as_ref()).map_or_else(|| crate::timing::untimed(PASS), PassTimer::readout)
    }
}
