use std::sync::Arc;
use std::time::Instant;

use catchlight_core::Puppet;
use catchlight_wgpu::{
    collect, FrameTargets, PipelineOptions, Pipelines, PrepareOptions, RenderCache, RenderList,
    RenderTarget, WgpuRenderer,
};

use crate::{error, PuppetError, PuppetModel, PUPPET_TEXTURE_FORMAT};

/// Catchlight's pipelines and the resolve pass, on one device: what a
/// realizer keeps to draw puppets.
#[derive(Debug)]
pub struct PuppetDrawer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipelines: Arc<Pipelines>,
    resolve_layout: wgpu::BindGroupLayout,
    resolve: wgpu::RenderPipeline,
}

/// One puppet's picture: Catchlight's premultiplied drawing and the
/// straight-alpha texture the realizer samples. The texture keeps its view
/// for the surface's life; a redraw writes into it.
#[derive(Debug)]
pub struct PuppetSurface {
    renderer: WgpuRenderer,
    cache: RenderCache,
    targets: FrameTargets,
    puppet: Puppet,
    list: RenderList,
    drawn: wgpu::Texture,
    drawn_view: wgpu::TextureView,
    resolve_group: wgpu::BindGroup,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

/// What one draw cost.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PuppetDrawStats {
    pub width: u32,
    pub height: u32,
    pub draw_calls: u32,
    /// CPU time recording and submitting the draw.
    pub cpu_seconds: f64,
}

impl PuppetDrawer {
    #[must_use]
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let pipelines = Arc::new(Pipelines::new(
            device,
            PUPPET_TEXTURE_FORMAT,
            PipelineOptions::default(),
        ));
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("puppet resolve"),
            source: wgpu::ShaderSource::Wgsl(include_str!("resolve.wgsl").into()),
        });
        let resolve_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("puppet resolve"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("puppet resolve"),
            bind_group_layouts: &[Some(&resolve_layout)],
            immediate_size: 0,
        });
        let resolve = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("puppet resolve"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: PUPPET_TEXTURE_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Self {
            device: device.clone(),
            queue: queue.clone(),
            pipelines,
            resolve_layout,
            resolve,
        }
    }

    /// Uploads `model`'s meshes and textures for a `width` by `height`
    /// picture. Nothing is drawn until [`Self::draw`].
    pub fn surface(
        &self,
        model: &PuppetModel,
        width: u32,
        height: u32,
    ) -> Result<PuppetSurface, PuppetError> {
        let (width, height) = (width.max(1), height.max(1));
        let mut renderer = WgpuRenderer::from_pipelines(
            self.device.clone(),
            self.queue.clone(),
            Arc::clone(&self.pipelines),
        );
        let cache = RenderCache::prepare(&mut renderer, model.model(), PrepareOptions::default())
            .map_err(|e| error(format_args!("uploading the puppet: {e}")))?;
        let texture = |label, usage| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: PUPPET_TEXTURE_FORMAT,
                usage,
                view_formats: &[],
            })
        };
        // Copied from by Catchlight's destination-reading blends.
        let drawn = texture(
            "puppet drawn",
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let output = texture(
            "puppet",
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        let drawn_view = drawn.create_view(&wgpu::TextureViewDescriptor::default());
        let view = output.create_view(&wgpu::TextureViewDescriptor::default());
        let resolve_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("puppet resolve"),
            layout: &self.resolve_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&drawn_view),
            }],
        });
        Ok(PuppetSurface {
            renderer,
            cache,
            targets: FrameTargets::new(),
            puppet: Puppet::new(model.model()),
            list: RenderList::default(),
            drawn,
            drawn_view,
            resolve_group,
            texture: output,
            view,
        })
    }

    /// Draws `model` posed at `values` (one per param, in order) over the
    /// model-unit rectangle `frame` (`[x0, y0, width, height]`, y up),
    /// mirrored across its vertical centre line when `mirror` is set, and
    /// submits it.
    pub fn draw(
        &self,
        surface: &mut PuppetSurface,
        model: &PuppetModel,
        values: &[f32],
        frame: [f32; 4],
        mirror: bool,
    ) -> Result<PuppetDrawStats, PuppetError> {
        Ok(self.record(surface, model, values, frame, mirror)?.submit())
    }

    /// [`Self::draw`] recorded but not yet submitted, so a caller can record
    /// several and submit them back to back.
    pub fn record<'s>(
        &self,
        surface: &'s mut PuppetSurface,
        model: &PuppetModel,
        values: &[f32],
        frame: [f32; 4],
        mirror: bool,
    ) -> Result<PuppetRecorded<'s>, PuppetError> {
        let started = Instant::now();
        model.pose(&mut surface.puppet, values);
        surface
            .cache
            .refresh(&mut surface.renderer, model.model(), &surface.puppet)
            .map_err(|e| error(format_args!("posing the puppet: {e}")))?;
        surface.list = collect(&surface.cache, &surface.puppet);
        let [x0, y0, w, h] = frame;
        let (left, right) = if mirror { (x0 + w, x0) } else { (x0, x0 + w) };
        surface
            .renderer
            .update_camera(glam::camera::rh::proj::directx::orthographic(
                left,
                right,
                y0,
                y0 + h,
                -1000.0,
                1000.0,
            ));
        let mut recorded = surface.renderer.frame().render(
            &[&surface.list],
            RenderTarget::copyable(&surface.drawn_view),
            &mut surface.targets,
            Some(wgpu::Color::TRANSPARENT),
        );
        let stats = recorded.stats();
        {
            let mut pass = recorded
                .encoder()
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("puppet resolve"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &surface.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
            pass.set_pipeline(&self.resolve);
            pass.set_bind_group(0, &surface.resolve_group, &[]);
            pass.draw(0..3, 0..1);
        }
        let stats = PuppetDrawStats {
            width: surface.texture.width(),
            height: surface.texture.height(),
            draw_calls: stats.total_draw_calls + 1,
            cpu_seconds: started.elapsed().as_secs_f64(),
        };
        Ok(PuppetRecorded { recorded, stats })
    }
}

/// A puppet's draw, recorded and waiting for its submit.
#[must_use = "a recorded puppet reaches the queue only through submit()"]
#[derive(Debug)]
pub struct PuppetRecorded<'s> {
    recorded: catchlight_wgpu::Recorded<'s>,
    stats: PuppetDrawStats,
}

impl PuppetRecorded<'_> {
    pub fn submit(self) -> PuppetDrawStats {
        let started = Instant::now();
        self.recorded.submit();
        PuppetDrawStats {
            cpu_seconds: self.stats.cpu_seconds + started.elapsed().as_secs_f64(),
            ..self.stats
        }
    }
}

impl PuppetSurface {
    /// The straight-alpha picture, [`crate::PUPPET_TEXTURE_FORMAT`].
    #[must_use]
    pub const fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }

    #[must_use]
    pub const fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// Catchlight's premultiplied drawing, before the resolve.
    #[must_use]
    pub const fn drawn(&self) -> &wgpu::Texture {
        &self.drawn
    }
}
