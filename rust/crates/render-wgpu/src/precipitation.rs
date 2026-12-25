//! Precipitation around the camera (`EnvironmentOp::SetPrecipitation`,
//! `precipitation.wgsl`): one instanced quad per drop, placed by its index
//! in a box around the camera that wraps as the camera moves, drawn over
//! the finished picture, before a temporal stage reads it, with the world's
//! depth bound for hiding and fading, in a timed pass of its own
//! (`gpu.passes` "precipitation"). So a drop needs nothing of the finish pass:
//! its shader tones its one colour and lays the fog before it over that.
//! Where bloom would take of its light, it draws that into bloom's first mip.
//! Nothing is simulated: the drops' travel is the presentation time, taken
//! here in double precision so drops do not jitter late in a long session.

use render_model::{BloomDescriptor, PrecipitationDescriptor, PrecipitationShape};
use render_shaders::{Entry, Features};

use crate::gpu::Gpu;
use crate::motion::MotionWrite;
use crate::pipelines::standard;
use crate::shaders::Shaders;
use crate::target::ColorTarget;

/// Bytes of `Precipitation` in `precipitation.wgsl`: eight rows.
const UNIFORM_BYTES: u64 = 8 * 16;

/// The view a frame's drops draw in, and the picture they draw over.
pub(crate) struct DropView {
    /// Render pixels per output pixel.
    pub scale: f32,
    /// The viewport's size, render pixels.
    pub size: [f32; 2],
    /// The projection's jitter, render pixels.
    pub jitter: [f32; 2],
    /// The corner of the view in the picture, its pixels.
    pub corner: [f32; 2],
    /// Render pixels per pixel of the picture: below 1 where Ray
    /// Reconstruction drew it larger.
    pub drawn: f32,
    /// The largest value the picture holds.
    pub ceiling: f32,
    /// The sea's level where the eye may be in it: none falls below.
    pub sea: Option<f32>,
}

/// What a frame's drops draw: themselves over the finished picture, or before
/// that their glow into bloom's first mip, which is taken from a picture
/// without them.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Drawn {
    Drops,
    Glow(BloomDescriptor),
}

pub(crate) struct Precipitation {
    shader: wgpu::ShaderModule,
    /// The same with MOTION, beside a motion target (`motion.rs`), made
    /// when one first draws (`prepare_target`).
    motion_shader: Option<wgpu::ShaderModule>,
    /// Of the drops, and of their glow.
    uniforms: [(wgpu::Buffer, wgpu::BindGroup); 2],
    /// Single-sample and multisampled depth: the pipeline layout.
    layouts: [wgpu::PipelineLayout; 2],
    /// Per picture, samples of the depth, and blend (alpha, additive).
    pipelines: Vec<((ColorTarget, u32), [wgpu::RenderPipeline; 2])>,
    /// Of their glow, by whether the depth is multisampled.
    glow: [Option<wgpu::RenderPipeline>; 2],
}

impl Precipitation {
    pub fn new(
        device: &wgpu::Device,
        shaders: &mut Shaders,
        frame_layout: &wgpu::BindGroupLayout,
        depth_layouts: [&wgpu::BindGroupLayout; 2],
    ) -> Self {
        let shader = standard(shaders.module(device, Entry::Precipitation, Features::default()));
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu precipitation"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(UNIFORM_BYTES),
                },
                count: None,
            }],
        });
        let uniforms = ["drops", "glow of drops"].map(|label| {
            let uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: UNIFORM_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                }],
            });
            (uniform, bind_group)
        });
        let layouts = depth_layouts.map(|depth| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("render-wgpu precipitation"),
                bind_group_layouts: &[Some(frame_layout), Some(&layout), Some(depth)],
                immediate_size: 0,
            })
        });
        Self {
            shader,
            motion_shader: None,
            uniforms,
            layouts,
            pipelines: Vec::new(),
            glow: [None, None],
        }
    }

    /// Write the volume's parameters for presentation time `time` (seconds)
    /// and `view`, before the view's pass.
    pub fn write(
        &self,
        gpu: &Gpu,
        precipitation: &PrecipitationDescriptor,
        time: f64,
        view: DropView,
        drawn: Drawn,
    ) {
        let glow = match drawn {
            Drawn::Drops => [0.0, 0.0, 1.0],
            Drawn::Glow(bloom) => [
                bloom.threshold,
                bloom.threshold * crate::post::BLOOM_KNEE,
                2.0,
            ],
        };
        let box_size = [
            precipitation.radius * 2.0,
            precipitation.height * 2.0,
            precipitation.radius * 2.0,
        ];
        // How far the drops have fallen, as a share of the box per axis.
        let phase: [f32; 3] = std::array::from_fn(|axis| {
            (f64::from(precipitation.velocity[axis]) * time / f64::from(box_size[axis]))
                .rem_euclid(1.0) as f32
        });
        let shape = match precipitation.shape {
            PrecipitationShape::Streak => 0.0,
            PrecipitationShape::Flake => 1.0,
        };
        let [vx, vy, vz] = precipitation.velocity;
        let values: [f32; 32] = [
            box_size[0],
            box_size[1],
            box_size[2],
            shape,
            vx,
            vy,
            vz,
            precipitation.streak_seconds,
            phase[0],
            phase[1],
            phase[2],
            precipitation.size,
            precipitation.color[0],
            precipitation.color[1],
            precipitation.color[2],
            precipitation.color[3],
            if precipitation.additive { 1.0 } else { 0.0 },
            view.ceiling,
            view.jitter[0],
            view.jitter[1],
            precipitation.pixel_size * view.scale,
            view.size[0],
            view.size[1],
            view.sea.unwrap_or(f32::MIN),
            view.corner[0],
            view.corner[1],
            view.drawn,
            0.0,
            glow[0],
            glow[1],
            glow[2],
            0.0,
        ];
        let uniform = &self.uniforms[usize::from(drawn != Drawn::Drops)].0;
        gpu.queue
            .write_buffer(uniform, 0, bytemuck::cast_slice(&values));
    }

    /// Compile the variant drawing into `format`, before the first pass that
    /// does.
    pub fn prepare_target(
        &mut self,
        device: &wgpu::Device,
        shaders: &mut Shaders,
        format: ColorTarget,
    ) {
        if format.motion && self.motion_shader.is_none() {
            self.motion_shader = Some(standard(shaders.module(
                device,
                Entry::Precipitation,
                Features::MOTION,
            )));
        }
    }

    /// Draw `drops` drops into a pass over the finished picture, with the
    /// frame in group 0 and the world's depth, of `samples`, in group 2.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        pass: &mut wgpu::RenderPass<'_>,
        (format, samples): (ColorTarget, u32),
        precipitation: &PrecipitationDescriptor,
    ) {
        let index = match self
            .pipelines
            .iter()
            .position(|(key, _)| *key == (format, samples))
        {
            Some(index) => index,
            None => {
                let pipelines =
                    [false, true].map(|additive| self.pipeline(device, format, samples, additive));
                self.pipelines.push(((format, samples), pipelines));
                self.pipelines.len() - 1
            }
        };
        pass.set_pipeline(&self.pipelines[index].1[usize::from(precipitation.additive)]);
        pass.set_bind_group(1, &self.uniforms[0].1, &[]);
        pass.draw(0..4, 0..precipitation.drops);
    }

    /// Whether drops are bright enough for `bloom` to take some of their
    /// light: rain seldom is, and snow in the sun or falling glints are.
    pub fn glows(precipitation: &PrecipitationDescriptor, bloom: BloomDescriptor) -> bool {
        let [red, green, blue, opacity] = precipitation.color;
        red.max(green).max(blue) * opacity > bloom.threshold * (1.0 - crate::post::BLOOM_KNEE)
    }

    /// Draw the glow of `drops` drops into a pass over bloom's first mip, with
    /// the groups that `draw` has.
    pub fn draw_glow(
        &mut self,
        device: &wgpu::Device,
        pass: &mut wgpu::RenderPass<'_>,
        samples: u32,
        drops: u32,
    ) {
        let multisampled = usize::from(samples > 1);
        if self.glow[multisampled].is_none() {
            let entry = ["fs_glow", "fs_glow_multisampled"][multisampled];
            let format = ColorTarget::new(crate::post::BLOOM_FORMAT, 1);
            let light = blend_adding(wgpu::BlendFactor::One);
            let layout = &self.layouts[multisampled];
            self.glow[multisampled] =
                Some(pipeline(device, &self.shader, layout, entry, format, light));
        }
        pass.set_pipeline(self.glow[multisampled].as_ref().expect("just made"));
        pass.set_bind_group(1, &self.uniforms[1].1, &[]);
        pass.draw(0..4, 0..drops);
    }

    fn pipeline(
        &self,
        device: &wgpu::Device,
        format: ColorTarget,
        samples: u32,
        additive: bool,
    ) -> wgpu::RenderPipeline {
        let multisampled = samples > 1;
        let own = self.motion_shader.as_ref().filter(|_| format.motion);
        let shader = own.unwrap_or(&self.shader);
        // Light added to a picture that ends at white takes the room that is
        // left there, as light added before the tone mapping does.
        let room = if crate::finish::ceiling(format.format) > 1.0 {
            wgpu::BlendFactor::One
        } else {
            wgpu::BlendFactor::OneMinusDst
        };
        let blend = if additive {
            blend_adding(room)
        } else {
            wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING
        };
        let entry = ["fs_drop", "fs_drop_multisampled"][usize::from(multisampled)];
        let layout = &self.layouts[usize::from(multisampled)];
        pipeline(device, shader, layout, entry, format, blend)
    }
}

/// Light added to what is there, by `room`.
fn blend_adding(room: wgpu::BlendFactor) -> wgpu::BlendState {
    wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: room,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendState::ALPHA_BLENDING.alpha,
    }
}

fn pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    entry: &str,
    format: ColorTarget,
    blend: wgpu::BlendState,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("render-wgpu precipitation"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_drop"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            // A drop's motion covers where it is at least half opaque,
            // and every drop marks the reactive mask.
            targets: &format.targets(
                wgpu::ColorTargetState {
                    format: format.format,
                    blend: Some(blend),
                    write_mask: wgpu::ColorWrites::ALL,
                },
                MotionWrite::BlendMarked,
            ),
        }),
        multiview_mask: None,
        cache: None,
    })
}
