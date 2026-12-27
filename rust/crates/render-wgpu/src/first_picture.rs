//! A window's first picture, drawn beside the window, and what the window
//! shows until then.
//!
//! The first picture is the one a driver compiles for: what the scene's parts
//! draw with, which workers make (`prepare.rs`), and each pass the first time
//! it runs. On a PC that never ran the game that is half a minute or more. So
//! it is drawn on a thread of its own into a picture nobody sees, shaped as
//! the window's, and the window goes on: it shows the game's page, answers
//! its keys, and turns a small sign to say that something is going on. The
//! next picture is the window's own and finds everything made.

use crate::composition::PrimaryDraw;
use crate::target::{self, TargetView};
use crate::{Gpu, Renderer, SurfaceFrame, WindowSurface};

/// What a window's pictures are drawn into.
#[derive(Debug, Clone, Copy)]
pub struct PictureShape {
    format: wgpu::TextureFormat,
    size: (u32, u32),
}

/// What the renderer wants of the window it drew a first picture for.
#[derive(Debug, Clone, Copy)]
pub struct FirstPicture {
    samples: u32,
    vsync: bool,
}

impl WindowSurface {
    pub fn picture_shape(&self) -> PictureShape {
        PictureShape {
            format: self.scene_format(),
            size: self.size(),
        }
    }

    /// Take up what the renderer wants of the window, for its next acquire.
    pub fn follow(&mut self, first: FirstPicture) {
        self.request(first.samples, first.vsync);
    }
}

impl Renderer {
    /// Take in everything being prepared that something waits for, then draw the scene as an output's
    /// frame at `time_seconds` into a picture of `shape`, which is dropped.
    pub fn draw_first_picture(&mut self, shape: PictureShape, time_seconds: f64) -> FirstPicture {
        let issues = self.settle_batches();
        self.late_issues.extend(issues);
        self.prepare();
        let samples = self.samples();
        let (width, height) = shape.size;
        let color = (self.gpu.device)
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("render-wgpu first picture"),
                size: target::extent(width, height),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: shape.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
            .create_view(&Default::default());
        let depth = target::multisampled_depth(&self.gpu, width, height, samples);
        let view = TargetView {
            color: &color,
            depth: &depth,
            format: shape.format,
            samples,
            width,
            height,
        };
        self.draw_primary(view, PrimaryDraw::Output, |renderer, view| {
            renderer.render_composition(view, time_seconds)
        });
        FirstPicture {
            samples,
            vsync: self.vsync(),
        }
    }
}

/// How long a window shows no sign: a first picture that takes no longer than
/// this needs none.
const SIGN_AFTER_SECONDS: f32 = 1.0;
const SIGN_FADES_IN_SECONDS: f32 = 0.6;
/// In CSS pixels: the ring's radius, and its centre from the window's bottom
/// right corner.
const SIGN_RADIUS: f32 = 13.0;
const SIGN_INSET: f32 = 44.0;

/// What a window shows until its first picture: black, a small turning ring in
/// the corner, and over both the game's page. A page that shows a loading
/// screen of its own covers the ring.
pub struct WaitingPicture {
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    group: wgpu::BindGroup,
}

impl WaitingPicture {
    pub fn new(gpu: &Gpu, surface: &WindowSurface) -> Self {
        let device = &gpu.device;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("render-wgpu waiting picture"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render-wgpu waiting picture"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("render-wgpu waiting picture"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_sign"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_sign"),
                compilation_options: Default::default(),
                targets: &[Some(surface.gamma_format().into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu waiting picture"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        Self {
            pipeline,
            uniform,
            group,
        }
    }

    /// Draw it into `frame`, `waited_seconds` after the wait began, without
    /// the page (`WebOverlay::draw_over`).
    pub fn draw(
        &self,
        gpu: &Gpu,
        surface: &WindowSurface,
        frame: &SurfaceFrame,
        waited_seconds: f32,
        pixel_ratio: f32,
    ) {
        let (_, target) = surface.views(frame);
        let seen = ((waited_seconds - SIGN_AFTER_SECONDS) / SIGN_FADES_IN_SECONDS).clamp(0.0, 1.0);
        let inset = SIGN_INSET * pixel_ratio;
        let words = [
            target.width as f32 - inset,
            target.height as f32 - inset,
            SIGN_RADIUS * pixel_ratio,
            pixel_ratio,
            waited_seconds,
            seen,
            0.0,
            0.0,
        ];
        gpu.queue
            .write_buffer(&self.uniform, 0, bytemuck::cast_slice(&words));
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("render-wgpu waiting picture"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("render-wgpu waiting picture"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target.color,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if seen > 0.0 {
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.group, &[]);
                // The ring's corner alone.
                let reach = (2.0 * inset).ceil() as u32;
                let (width, height) = (reach.min(target.width), reach.min(target.height));
                let (left, top) = (target.width - width, target.height - height);
                pass.set_scissor_rect(left, top, width, height);
                pass.draw(0..3, 0..1);
            }
        }
        gpu.queue.submit([encoder.finish()]);
    }
}

/// A ring whose light runs round it once in a little over a second and fades
/// behind itself, in gamma space over black.
const SHADER: &str = r#"
struct Sign {
    center: vec2<f32>,
    radius: f32,
    pixel_ratio: f32,
    seconds: f32,
    seen: f32,
}
@group(0) @binding(0) var<uniform> sign: Sign;

const TAU: f32 = 6.2831853;
const TURNS_PER_SECOND: f32 = 0.8;
const WIDTH: f32 = 2.5;
const BRIGHTEST: f32 = 0.85;
const DIMMEST: f32 = 0.12;

@vertex
fn vs_sign(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_sign(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let from_center = position.xy - sign.center;
    let off_ring = abs(length(from_center) - sign.radius);
    let ring = saturate(0.5 * WIDTH * sign.pixel_ratio + 0.5 - off_ring);
    let turned = atan2(from_center.y, from_center.x) / TAU - sign.seconds * TURNS_PER_SECOND;
    let light = mix(DIMMEST, BRIGHTEST, pow(fract(turned), 2.0));
    return vec4<f32>(vec3<f32>(ring * light * sign.seen), 1.0);
}
"#;
