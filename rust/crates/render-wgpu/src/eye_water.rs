//! The water of a voxel place or a water field, for an eye in it or at its
//! surface (`rusty::eye_water`). The surface itself is a mesh they draw; what is
//! seen from beneath it is seen through the water
//! (`WaterBodyDescriptor`), and that is what this adds.
//!
//! For a view whose near plane reaches into such water ([`seen`]) the
//! frame says how the water takes the light, where its box is, and how high its
//! surface is drawn about the eye, to the triangle: every shader tells by those
//! which of the picture's rays start in it. A compute pass finds the light on
//! the water at places a metre apart round the eye, which is copied into the
//! frame, and two draws lay the water over the view's solid surfaces and its
//! background (`fog_pass.wgsl`), in the fog's place. What blends after them has
//! it by itself.
//!
//! A view whose eye is in no water makes and draws nothing.

use std::collections::BTreeMap;

use glam::{DVec4, Vec3};
use render_model::{MaterialWaterDescriptor, WaterBodyDescriptor, WaterBodyId};
use render_shaders::{Entry, Features};

use crate::camera::CameraMatrices;
use crate::frame::{frame_float, FRAME_EYE_LIGHT_BYTES};
use crate::pipelines::standard;
use crate::shaders::Shaders;
use crate::timing::{GpuPassTiming, PassTimer};
use crate::volumetric_fog::{LaidView, PASS_TURNS};
use crate::Gpu;

/// As in `eye_water.wgsl`.
const HEIGHTS: usize = 5;
const LIGHTS: [usize; 3] = [8, 5, 8];
pub(crate) const PLACES: usize = LIGHTS[0] * LIGHTS[1] * LIGHTS[2];
/// The rows of `EyeWater` before its light.
pub(crate) const ROWS: usize = 17;
/// How far apart the light is found, metres, and how deep the highest of its
/// places lie.
const SPACING: f32 = 1.0;
const UNDER: f32 = 0.15;
const WORKGROUP: u32 = 64;
const LABEL: &str = "render-wgpu water about the eye";
pub(crate) const PASS: &str = "eye-water";

/// The water one view's eye is in or at.
pub(crate) struct EyeWaterSeen {
    /// `EyeWater`, up to its light.
    pub rows: [[f32; 4]; ROWS],
    /// Where its light is found, in the world, and whether each is in it.
    places: Vec<[f32; 4]>,
}

/// The water among `bodies` that the near plane of `camera` reaches into.
/// `material` finds the water and the colour of a material by its id.
pub(crate) fn seen(
    bodies: &BTreeMap<WaterBodyId, WaterBodyDescriptor>,
    camera: &CameraMatrices,
    material: impl Fn(&str) -> Option<(MaterialWaterDescriptor, [f32; 4])>,
) -> Option<EyeWaterSeen> {
    if bodies.is_empty() {
        return None;
    }
    let from_plane = camera.relative_view_proj().as_dmat4().inverse();
    let near = |x: f64, y: f64| {
        let at = from_plane * DVec4::new(x, y, f64::from(crate::depth::NEAR), 1.0);
        (at.truncate() / at.w).as_vec3()
    };
    let top_left = near(-1.0, 1.0);
    let (right, down) = (near(1.0, 1.0) - top_left, near(-1.0, -1.0) - top_left);
    let corners = [
        top_left,
        top_left + right,
        top_left + down,
        top_left + right + down,
    ];
    let lowest = (corners.iter()).fold(f32::INFINITY, |low, corner| low.min(corner.y));
    let aside = (corners.iter()).fold(0.0_f32, |far, corner| {
        far.max(corner.x.abs()).max(corner.z.abs())
    });
    bodies.values().find_map(|body| {
        let water = &body.water;
        let origin = Vec3::from_array(body.origin);
        let eye = camera.eye - origin;
        let stands = (water.surface(eye.to_array()))
            .or_else(|| water.surface([eye.x, eye.y + lowest, eye.z]))?;
        let surface = water.drawn(eye.x, stands, eye.z).unwrap_or(stands);
        // The heights lie where the mesh has corners, or as many of its
        // quads apart as it takes to reach across the near plane.
        let step = water.edge() * (aside / (1.5 * water.edge())).ceil().max(1.0);
        let first = [eye.x, eye.z].map(|along| (along / step).round() - (HEIGHTS / 2) as f32);
        let mut rows = [[0.0; 4]; ROWS];
        let mut highest = f32::NEG_INFINITY;
        for index in 0..HEIGHTS * HEIGHTS {
            let x = (first[0] + (index % HEIGHTS) as f32) * step;
            let z = (first[1] + (index / HEIGHTS) as f32) * step;
            let height = water.drawn(x, surface, z).unwrap_or(surface) - eye.y;
            highest = highest.max(height);
            rows[9 + index / 4][index % 4] = height;
        }
        if highest <= lowest {
            return None;
        }
        let (look, color) = material(&body.material)?;
        let tinted = |own: [f32; 3]| [own[0] * color[0], own[1] * color[1], own[2] * color[2], 0.0];
        let takes = look.absorption_color.map(|share| {
            if look.absorption_distance > 0.0 {
                -share.max(1.0e-4).ln() / look.absorption_distance
            } else {
                0.0
            }
        });
        let (low, high) = water.bounds();
        let light = [
            ((eye.x / SPACING).floor() - (LIGHTS[0] / 2 - 1) as f32) * SPACING,
            surface - UNDER,
            ((eye.z / SPACING).floor() - (LIGHTS[2] / 2 - 1) as f32) * SPACING,
        ];
        let row = |at: Vec3, last: f32| at.extend(last).to_array();
        rows[0] = [takes[0], takes[1], takes[2], look.depth_scale.recip()];
        rows[1] = tinted(look.shallow_color);
        rows[2] = tinted(look.deep_color);
        rows[3] = row(top_left, 0.0);
        rows[4] = row(right, 0.0);
        rows[5] = row(down, 0.0);
        rows[6] = row(Vec3::from_array(low) - eye, 0.0);
        rows[7] = row(Vec3::from_array(high) - eye, 0.0);
        rows[8] = [first[0] * step - eye.x, first[1] * step - eye.z, step, 0.0];
        rows[16] = row(Vec3::from_array(light) - eye, SPACING);
        let mut places = Vec::with_capacity(PLACES);
        for z in 0..LIGHTS[2] {
            for y in 0..LIGHTS[1] {
                for x in 0..LIGHTS[0] {
                    let at = [
                        light[0] + x as f32 * SPACING,
                        light[1] - y as f32 * SPACING,
                        light[2] + z as f32 * SPACING,
                    ];
                    let holds = f32::from(u8::from(water.holds(at)));
                    places.push(row(Vec3::from_array(at) + origin, holds));
                }
            }
        }
        Some(EyeWaterSeen { rows, places })
    })
}

/// What draws it.
pub(crate) struct EyeWater {
    layout: wgpu::BindGroupLayout,
    light_pipeline: wgpu::ComputePipeline,
    /// The same with the sun's shadow traced, once rays trace it.
    traced: Option<wgpu::ComputePipeline>,
    places: wgpu::Buffer,
    light: wgpu::Buffer,
    group: wgpu::BindGroup,
    shader: wgpu::ShaderModule,
    /// By the view's samples: what keeps the light behind, and what adds its
    /// own.
    passes: Vec<(u32, [wgpu::RenderPipeline; 2])>,
    timer: Option<PassTimer>,
}

/// The layouts it draws with.
#[derive(Clone)]
pub(crate) struct SceneLayouts {
    pub frame: wgpu::BindGroupLayout,
    /// The world's depth as a texture, of one sample and of several.
    pub depth: [wgpu::BindGroupLayout; 2],
}

impl EyeWater {
    /// Why `gpu` does not draw it, if it does not.
    pub fn refusal(gpu: &Gpu) -> Option<String> {
        gpu.compute_refusal([WORKGROUP, 1, 1], 0)
    }

    pub fn new(
        gpu: &Gpu,
        shaders: &mut Shaders,
        scene: &SceneLayouts,
        samples: impl IntoIterator<Item = u32>,
    ) -> Self {
        let device = &gpu.device;
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(LABEL),
            entries: &[
                entry(0, wgpu::BufferBindingType::Uniform),
                entry(1, wgpu::BufferBindingType::Storage { read_only: false }),
            ],
        });
        let buffer = |usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(LABEL),
                size: FRAME_EYE_LIGHT_BYTES,
                usage,
                mapped_at_creation: false,
            })
        };
        let places = buffer(wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST);
        let light = buffer(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(LABEL),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: places.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: light.as_entire_binding(),
                },
            ],
        });
        let mut module = |entry| standard(shaders.module(device, entry, Features::default()));
        let light_module = module(Entry::EyeWaterLight);
        let mut made = Self {
            light_pipeline: light_pipeline(
                device,
                &light_module,
                &[Some(&scene.frame), Some(&layout)],
            ),
            traced: None,
            layout,
            places,
            light,
            group,
            shader: module(Entry::FogPass),
            passes: Vec::new(),
            timer: PassTimer::new(gpu, PASS),
        };
        for samples in samples {
            made.ready(
                gpu,
                samples,
                &scene.frame,
                &scene.depth[usize::from(samples > 1)],
            );
        }
        made
    }

    /// Make what its light needs to trace the sun's shadow.
    pub fn ready_traced(
        &mut self,
        gpu: &Gpu,
        shaders: &mut Shaders,
        frame: &wgpu::BindGroupLayout,
        rays: &wgpu::BindGroupLayout,
    ) {
        if self.traced.is_some() {
            return;
        }
        let module = shaders
            .module(&gpu.device, Entry::EyeWaterLight, Features::GLASS_RAYS)
            .expect("the light's rays compose");
        let groups = [Some(frame), Some(&self.layout), None, None, Some(rays)];
        self.traced = Some(light_pipeline(&gpu.device, &module, &groups));
    }

    fn ready(
        &mut self,
        gpu: &Gpu,
        samples: u32,
        frame: &wgpu::BindGroupLayout,
        depth: &wgpu::BindGroupLayout,
    ) -> usize {
        if let Some(index) = (self.passes.iter()).position(|(made, _)| *made == samples) {
            return index;
        }
        let device = &gpu.device;
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(LABEL),
            bind_group_layouts: &[Some(frame), None, Some(depth)],
            immediate_size: 0,
        });
        use wgpu::BlendFactor::{One, OneMinusSrcAlpha, Src, Zero};
        let add = |src_factor, dst_factor| wgpu::BlendComponent {
            src_factor,
            dst_factor,
            operation: wgpu::BlendOperation::Add,
        };
        let draws = [
            (
                ["fs_water_kept", "fs_water_kept_multisampled"],
                add(Zero, Src),
                add(Zero, One),
            ),
            (
                ["fs_water_added", "fs_water_added_multisampled"],
                add(One, One),
                add(One, OneMinusSrcAlpha),
            ),
        ];
        let pipelines = draws.map(|(entries, color, alpha)| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(LABEL),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &self.shader,
                    entry_point: Some("vs_fog"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState {
                    count: samples,
                    ..Default::default()
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.shader,
                    entry_point: Some(entries[usize::from(samples > 1)]),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: crate::finish::HDR_FORMAT,
                        blend: Some(wgpu::BlendState { color, alpha }),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        });
        self.passes.push((samples, pipelines));
        self.passes.len() - 1
    }

    /// Light the water of `seen` for the view whose frame is in `frame`, and
    /// lay it over what the view drew so far. `rays` are the ray scene's
    /// group where they trace the sun ([`Self::ready_traced`]).
    pub fn encode(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::Buffer,
        rays: Option<&wgpu::BindGroup>,
        seen: &EyeWaterSeen,
        view: LaidView<'_>,
    ) {
        if let Some(timer) = &mut self.timer {
            timer.collect(gpu);
        }
        (gpu.queue).write_buffer(&self.places, 0, bytemuck::cast_slice(&seen.places));
        let traced = self.traced.as_ref().zip(rays);
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some(LABEL),
                timestamp_writes: (self.timer.as_ref())
                    .and_then(|timer| timer.compute_writes_between(true, false)),
            });
            pass.set_pipeline(traced.map_or(&self.light_pipeline, |(pipeline, _)| pipeline));
            pass.set_bind_group(0, view.frame, &[]);
            pass.set_bind_group(1, &self.group, &[]);
            if let Some((_, rays)) = traced {
                pass.set_bind_group(4, rays, &[]);
            }
            pass.dispatch_workgroups((PLACES as u32).div_ceil(WORKGROUP), 1, 1);
        }
        encoder.copy_buffer_to_buffer(
            &self.light,
            0,
            frame,
            4 * frame_float::EYE_LIGHT as u64,
            FRAME_EYE_LIGHT_BYTES,
        );
        let index = self.ready(gpu, view.samples, view.frame_layout, view.depth_layout);
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(LABEL),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: view.color,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: (self.timer.as_ref())
                    .and_then(|timer| timer.render_writes_between(false, true)),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            view.area.set_on(&mut pass);
            pass.set_bind_group(0, view.frame, &[]);
            pass.set_bind_group(2, view.depth, &[]);
            let turns = if view.samples > 1 { PASS_TURNS } else { 1 };
            for pipeline in &self.passes[index].1 {
                pass.set_pipeline(pipeline);
                pass.draw(0..3, 0..turns);
            }
        }
        if let Some(timer) = &mut self.timer {
            timer.resolve(encoder);
        }
    }

    /// After the view's encoder was submitted.
    pub fn submitted(&mut self) {
        if let Some(timer) = &mut self.timer {
            timer.submitted();
        }
    }

    pub fn timing(&self) -> Option<GpuPassTiming> {
        self.timer.as_ref().map(PassTimer::readout)
    }
}

fn light_pipeline(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    groups: &[Option<&wgpu::BindGroupLayout>],
) -> wgpu::ComputePipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(LABEL),
        bind_group_layouts: groups,
        immediate_size: 0,
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(LABEL),
        layout: Some(&layout),
        module,
        entry_point: Some("cs_light"),
        compilation_options: Default::default(),
        cache: None,
    })
}
