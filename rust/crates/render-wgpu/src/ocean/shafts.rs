//! The shafts of sunlight under the sea (`ocean_under.wgsl` `fs_shafts`).
//!
//! A ray takes dozens of looks at the waves overhead, and shafts are soft, so
//! the rays run at a texel for every [`CELL`] pixels each way. A texel holds
//! how bright its ray's shafts are up to each of eight places along it, and
//! says nothing of what the ray meets: every pixel reads it at its own
//! distance, so a near fish and the water behind it need no texels of their
//! own.

use crate::finish::HDR_FORMAT;
use crate::frame::PixelRect;
use crate::gpu::Gpu;
use crate::target::extent;

/// `SHAFT_CELL` in `ocean_under.wgsl`.
const CELL: u32 = 2;

struct Kept {
    size: (u32, u32),
    views: [wgpu::TextureView; 2],
}

pub(crate) struct Shafts {
    pipeline: wgpu::RenderPipeline,
    kept: Option<Kept>,
}

impl Shafts {
    /// `shader` is the under pass's; `layouts` the frame's and the sea's
    /// groups.
    pub fn new(
        gpu: &Gpu,
        shader: &wgpu::ShaderModule,
        layouts: &[Option<&wgpu::BindGroupLayout>],
    ) -> Self {
        let device = &gpu.device;
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu ocean shafts"),
            bind_group_layouts: layouts,
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("render-wgpu ocean shafts"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_under"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs_shafts"),
                compilation_options: Default::default(),
                targets: &[Some(HDR_FORMAT.into()), Some(HDR_FORMAT.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self {
            pipeline,
            kept: None,
        }
    }

    /// Run the rays of a view that draws in `viewport` of a target of `size`,
    /// with the frame's group and the sea's.
    pub fn encode(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        size: (u32, u32),
        viewport: &PixelRect,
        groups: [&wgpu::BindGroup; 2],
        timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
    ) {
        let size = (size.0.div_ceil(CELL), size.1.div_ceil(CELL));
        if self.kept.as_ref().is_none_or(|kept| kept.size != size) {
            self.kept = Some(Kept {
                size,
                views: [(); 2].map(|()| {
                    gpu.device
                        .create_texture(&wgpu::TextureDescriptor {
                            label: Some("render-wgpu ocean shafts"),
                            size: extent(size.0, size.1),
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format: HDR_FORMAT,
                            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                                | wgpu::TextureUsages::TEXTURE_BINDING,
                            view_formats: &[],
                        })
                        .create_view(&Default::default())
                }),
            });
        }
        let views = self.views().expect("made above");
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("render-wgpu ocean shafts"),
            color_attachments: &views.each_ref().map(|view| {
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
            depth_stencil_attachment: None,
            timestamp_writes,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        // An odd side's last pixel has a texel too.
        let x = viewport.x / CELL;
        let y = viewport.y / CELL;
        pass.set_viewport(
            x as f32,
            y as f32,
            ((viewport.x + viewport.width).div_ceil(CELL) - x) as f32,
            ((viewport.y + viewport.height).div_ceil(CELL) - y) as f32,
            0.0,
            1.0,
        );
        pass.set_pipeline(&self.pipeline);
        for (at, group) in groups.into_iter().enumerate() {
            pass.set_bind_group(at as u32, group, &[]);
        }
        pass.draw(0..3, 0..1);
    }

    /// What the rays last run found.
    pub fn views(&self) -> Option<&[wgpu::TextureView; 2]> {
        self.kept.as_ref().map(|kept| &kept.views)
    }

    pub fn bytes(&self) -> u64 {
        self.kept.as_ref().map_or(0, |kept| {
            2 * 8 * u64::from(kept.size.0) * u64::from(kept.size.1)
        })
    }
}
