//! The picture a view's broad billboards draw into: soft ones so large on
//! the screen that their textures are magnified (`particles.wgsl`
//! `BROAD_PIXELS`). It is half the view's size each way, so filling the view
//! with dust costs a quarter of the pixels, and goes over the view by which of
//! its texels met the world as far off as the pixel did (`effects.wgsl`
//! `fs_broad_over`).

use super::*;

/// Frames a picture no view drew into is kept.
const KEPT: u64 = 240;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

pub(super) struct Broad {
    layout: wgpu::BindGroupLayout,
    /// By the samples of the world's depth, as the soft billboards' are.
    pipeline_layouts: [wgpu::PipelineLayout; 2],
    pictures: Vec<Picture>,
    frames: u64,
}

struct Picture {
    size: [u32; 2],
    color: wgpu::TextureView,
    motion: wgpu::TextureView,
    group: wgpu::BindGroup,
    used: u64,
}

/// What a view's broad billboards draw into, beside a motion target when the
/// view has one.
pub(super) fn target(view: ColorTarget) -> ColorTarget {
    ColorTarget {
        motion: view.motion,
        ..ColorTarget::new(FORMAT, 1)
    }
}

fn size_of(viewport: PixelRect) -> [u32; 2] {
    [viewport.width, viewport.height].map(|side| side.div_ceil(2).max(1))
}

/// The view's place in its target and the picture's scale to it
/// (`effects.wgsl` `broad_place`).
pub(super) fn place(viewport: PixelRect) -> [f32; 4] {
    let [width, height] = size_of(viewport);
    [
        viewport.x as f32,
        viewport.y as f32,
        viewport.width as f32 / width as f32,
        viewport.height as f32 / height as f32,
    ]
}

impl Broad {
    pub fn new(
        device: &wgpu::Device,
        frame_layout: &wgpu::BindGroupLayout,
        soft: &[SoftLayouts; 2],
    ) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu broad particles"),
            entries: &[texture_entry(22), texture_entry(23)],
        });
        let pipeline_layouts = [0, 1].map(|index: usize| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("render-wgpu broad particles"),
                bind_group_layouts: &[Some(frame_layout), Some(&layout), Some(&soft[index].seen)],
                immediate_size: 0,
            })
        });
        Self {
            layout,
            pipeline_layouts,
            pictures: Vec::new(),
            frames: 0,
        }
    }

    pub fn begin_frame(&mut self) {
        self.frames += 1;
        let frames = self.frames;
        self.pictures.retain(|made| frames - made.used <= KEPT);
    }

    /// The picture for a view at `viewport`, by its index.
    fn picture(&mut self, device: &wgpu::Device, viewport: PixelRect) -> usize {
        let size = size_of(viewport);
        let index =
            (self.pictures.iter().position(|made| made.size == size)).unwrap_or_else(|| {
                let texture = |label, format| {
                    device
                        .create_texture(&wgpu::TextureDescriptor {
                            label: Some(label),
                            size: crate::target::extent(size[0], size[1]),
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format,
                            usage: wgpu::TextureUsages::TEXTURE_BINDING
                                | wgpu::TextureUsages::RENDER_ATTACHMENT,
                            view_formats: &[],
                        })
                        .create_view(&Default::default())
                };
                let color = texture("render-wgpu broad particles", FORMAT);
                let motion = texture(
                    "render-wgpu broad particles' motion",
                    crate::motion::MOTION_FORMAT,
                );
                let view = |binding, view| wgpu::BindGroupEntry {
                    binding,
                    resource: wgpu::BindingResource::TextureView(view),
                };
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("render-wgpu broad particles"),
                    layout: &self.layout,
                    entries: &[view(22, &color), view(23, &motion)],
                });
                self.pictures.push(Picture {
                    size,
                    color,
                    motion,
                    group,
                    used: 0,
                });
                self.pictures.len() - 1
            });
        self.pictures[index].used = self.frames;
        index
    }
}

impl Effects {
    /// Draw the view's broad billboards into their picture, groups 0 and 2
    /// those of the pass `draw_broad_over` is in. Its index.
    pub fn encode_broad(
        &mut self,
        device: &wgpu::Device,
        (encoder, timestamp_writes): (
            &mut wgpu::CommandEncoder,
            Option<wgpu::RenderPassTimestampWrites<'_>>,
        ),
        (frame, scene): (&wgpu::BindGroup, &wgpu::BindGroup),
        (view, format): (PixelRect, ColorTarget),
        effects: &EffectsPass,
        card: Option<&crate::particles::Card>,
    ) -> usize {
        let index = self.broad.picture(device, view);
        let picture = &self.broad.pictures[index];
        let attachment = |view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })
        };
        let attachments = [attachment(&picture.color), attachment(&picture.motion)];
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("render-wgpu broad particles"),
            color_attachments: &attachments[..1 + usize::from(format.motion)],
            depth_stencil_attachment: None,
            timestamp_writes,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, frame, &[]);
        pass.set_bind_group(2, scene, &[]);
        self.draw_particle_runs(&mut pass, format, effects, card, None, Part::Broad);
        index
    }

    /// Draw the picture `encode_broad` made over the view.
    pub fn draw_broad_over(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        format: ColorTarget,
        effects: &EffectsPass,
        card: Option<&crate::particles::Card>,
        picture: usize,
    ) {
        let set = self.formats.iter().find(|set| set.format == format);
        let (Some(pipeline), Some(card)) = (set.and_then(|set| set.broad_over.as_ref()), card)
        else {
            return;
        };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(1, &self.broad.pictures[picture].group, &[]);
        // None when the list found none (`particles.wgsl` `cs_draws`).
        let draw = effects.particles.0.len() as u64 * crate::particles::DRAW_BYTES;
        pass.draw_indirect(card.drawn(false).1, draw);
    }

    pub(super) fn broad_over_pipeline(
        &self,
        device: &wgpu::Device,
        format: ColorTarget,
    ) -> wgpu::RenderPipeline {
        let index = soft_index(format.samples);
        self.pipeline(
            device,
            "render-wgpu broad particles over the view",
            &self.broad.pipeline_layouts[index],
            (
                "vs_broad_over",
                ["fs_broad_over", "fs_broad_over_multisampled"][index],
            ),
            &[],
            wgpu::PrimitiveTopology::TriangleList,
            None,
            format,
            None,
            Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            MotionWrite::BlendMarked,
        )
    }
}
