//! The sea as rays meet it (`ray_sea.wgsl`): a map of the water around the
//! view's camera, made on the GPU from the wave bands before the view traces
//! (`ocean_rays.wgsl`), and what a ray needs beside it. Nothing is made while
//! no ray looks for a surface.

use super::{DRY_VOLUMES, HIGHEST};
use crate::gpu::Gpu;
use crate::pipelines::standard;
use crate::shaders::Shaders;
use crate::timing::PassTimer;
use render_shaders::{Entry, Features};

/// `SEA_LEVELS` in `ray_sea_map.wgsl`, and the layers of each.
const LEVELS: u32 = 8;
const LAYERS: u32 = 2;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const WORKGROUP: u32 = 8;
pub(super) const PASS: &str = "ocean-rays";

/// The least height waves are taken to reach over and under the mean surface,
/// metres: a ray marches between the two, and still water has no waves.
const LEAST_WAVES: f64 = 0.01;

/// How closely rays look at the sea.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Closeness {
    /// Texels along a level of the map.
    side: u32,
    /// The most looks a ray takes at it.
    looks: u32,
}

/// What a frame's rays take, and the offline reference's.
pub(crate) const LIVE: Closeness = Closeness {
    side: 256,
    looks: 32,
};
pub(crate) const REFERENCE: Closeness = Closeness {
    side: 1024,
    looks: 512,
};

/// Rows of `RaySea` in `ray_sea.wgsl`: its own, and four a dry volume.
const OWN: usize = 8;
const ROWS: usize = OWN + 4 * DRY_VOLUMES;

/// What a ray group binds.
pub(crate) struct SeaMap {
    pub rows: wgpu::Buffer,
    pub view: wgpu::TextureView,
}

impl SeaMap {
    fn new(device: &wgpu::Device, side: u32, usage: wgpu::TextureUsages) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render-wgpu ocean rays"),
            size: wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: LEVELS * LAYERS,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: usage | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        Self {
            rows: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("render-wgpu ocean rays"),
                size: 16 * ROWS as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            view: texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            }),
        }
    }

    /// Where there is no sea: rows of zeros, which no ray looks past.
    pub fn none(device: &wgpu::Device) -> Self {
        Self::new(device, 1, wgpu::TextureUsages::empty())
    }
}

/// What a view's rays are told of the sea.
pub(super) struct Told {
    pub eye: [f32; 3],
    /// The mean surface's height in the scene, and the waves' standard
    /// deviation about it.
    pub level: f32,
    pub deviation: f64,
    pub look: render_model::OceanLook,
    pub dry: Vec<[[f32; 4]; 4]>,
    /// `Ocean.level.x`, `Ocean.coast`, `Ocean.outer_coast`, their sample counts
    /// each way, and whether each clamps its edges, as the drawn sea has them.
    pub from_eye: f32,
    pub coast: [f32; 4],
    pub samples: [f32; 2],
    pub outer_coast: [f32; 4],
    pub outer_samples: [f32; 2],
    pub clamp: [bool; 2],
}

pub(super) struct Rays {
    pub closeness: Closeness,
    pub map: SeaMap,
    group: wgpu::BindGroup,
    pipeline: wgpu::ComputePipeline,
    timer: Option<PassTimer>,
    timed: bool,
}

impl Rays {
    /// `sea` is the layout of the sea's own group.
    pub fn new(
        gpu: &Gpu,
        shaders: &mut Shaders,
        sea: &wgpu::BindGroupLayout,
        closeness: Closeness,
    ) -> Self {
        let device = &gpu.device;
        let map = SeaMap::new(device, closeness.side, wgpu::TextureUsages::STORAGE_BINDING);
        let made = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu ocean rays"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format: FORMAT,
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu ocean rays"),
            bind_group_layouts: &[Some(&made), Some(sea)],
            immediate_size: 0,
        });
        let module = standard(shaders.module(device, Entry::OceanRays, Features::default()));
        Self {
            closeness,
            group: device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu ocean rays"),
                layout: &made,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&map.view),
                }],
            }),
            map,
            pipeline: device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("render-wgpu ocean rays"),
                layout: Some(&layout),
                module: &module,
                entry_point: Some("cs_rays"),
                compilation_options: Default::default(),
                cache: None,
            }),
            timer: PassTimer::new(gpu, PASS),
            timed: false,
        }
    }

    pub fn collect(&mut self, gpu: &Gpu) {
        if let Some(timer) = &mut self.timer {
            timer.collect(gpu);
        }
    }

    /// Make the map around the camera of the view whose `sea` group is
    /// written, and tell its rays the rest.
    pub fn encode(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        sea: &wgpu::BindGroup,
        told: &Told,
    ) {
        let with = |rgb: [f32; 3], w: f32| [rgb[0], rgb[1], rgb[2], w];
        let look = &told.look;
        let mut rows = [[0f32; 4]; ROWS];
        rows[0] = with(told.eye, 1.0);
        rows[1] = [
            told.level,
            (HIGHEST * told.deviation).max(LEAST_WAVES) as f32,
            self.closeness.looks as f32,
            told.dry.len() as f32,
        ];
        rows[2] = with(look.water_color, look.foam_color[0]);
        rows[3] = with(look.absorption, look.foam_color[1]);
        let [wide, long] = told.samples;
        rows[4] = [look.foam_color[2], wide, long, told.from_eye];
        rows[5] = told.coast;
        rows[6] = told.outer_coast;
        let [outer_wide, outer_long] = told.outer_samples;
        rows[7] = [
            outer_wide,
            outer_long,
            f32::from(told.clamp[0]),
            f32::from(told.clamp[1]),
        ];
        for (into, volume) in rows[OWN..].as_chunks_mut::<4>().0.iter_mut().zip(&told.dry) {
            *into = *volume;
        }
        gpu.queue
            .write_buffer(&self.map.rows, 0, bytemuck::cast_slice(&rows));
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("render-wgpu ocean rays"),
            timestamp_writes: self.timer.as_ref().and_then(PassTimer::compute_writes),
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.set_bind_group(1, sea, &[]);
        let groups = self.closeness.side.div_ceil(WORKGROUP);
        pass.dispatch_workgroups(groups, groups, LEVELS);
        drop(pass);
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

    pub fn timing(&self) -> crate::GpuPassTiming {
        self.timer
            .as_ref()
            .map_or_else(|| crate::timing::untimed(PASS), PassTimer::readout)
    }

    pub fn bytes(&self) -> u64 {
        u64::from(self.closeness.side).pow(2) * u64::from(LEVELS * LAYERS) * 8
    }
}
