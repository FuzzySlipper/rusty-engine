//! Meshes of cubes as the ray scene is built of them (`ray_scene.rs`): the
//! corners of their faces, which a compute pass reads from the faces
//! (`cube_corners.wgsl`) into a buffer that is gone after the build. A ray
//! reads what it hit from the face itself (`rusty::cubes_ray`).

use svc_cube_faces::FACE_VERTICES;

use crate::Gpu;

/// A corner: its place.
pub(crate) const CORNER_BYTES: u64 = 12;
const WORKGROUP: u32 = 64;
/// A range's job, as far apart as a dynamic offset steps.
const JOB_WORDS: usize = 64;

/// A range of a mesh's faces to read: the mesh's first texel, and the range's
/// first face and count.
#[derive(Clone, Copy)]
pub(crate) struct Faces {
    pub mesh: u32,
    pub first: u32,
    pub count: u32,
}

/// The corners of some ranges, one after another.
pub(crate) struct Corners {
    pub buffer: wgpu::Buffer,
    /// Each range's first.
    pub first: Vec<u32>,
}

pub(crate) struct CornerKernel {
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
}

impl CornerKernel {
    pub fn new(gpu: &Gpu, module: &wgpu::ShaderModule) -> Self {
        let device = &gpu.device;
        let buffer = |binding, ty, has_dynamic_offset| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset,
                min_binding_size: None,
            },
            count: None,
        };
        let written = wgpu::BufferBindingType::Storage { read_only: false };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu cube corners"),
            entries: &[
                buffer(0, wgpu::BufferBindingType::Uniform, true),
                buffer(1, written, false),
                wgpu::BindGroupLayoutEntry {
                    binding: 17,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("render-wgpu cube corners"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("render-wgpu cube corners"),
                    bind_group_layouts: &[Some(&layout)],
                    immediate_size: 0,
                }),
            ),
            module,
            entry_point: Some("cs_corners"),
            compilation_options: Default::default(),
            cache: None,
        });
        Self { pipeline, layout }
    }

    /// Read the corners of `ranges` from the faces in `view`, for the BLAS the
    /// caller builds from them in the same `encoder`; none where the device
    /// has no room for them.
    pub fn corners(
        &self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        ranges: &[Faces],
    ) -> Option<Corners> {
        let device = &gpu.device;
        let mut jobs = vec![[0u32; JOB_WORDS]; ranges.len()];
        let mut first = Vec::with_capacity(ranges.len());
        let mut held = 0;
        for (job, range) in jobs.iter_mut().zip(ranges) {
            job[..4].copy_from_slice(&[range.mesh, range.first, range.count, held]);
            first.push(held);
            held += range.count * FACE_VERTICES as u32;
        }
        let buffer = crate::gpu::allocating(device, || {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("render-wgpu cube corners"),
                size: u64::from(held) * CORNER_BYTES,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::BLAS_INPUT,
                mapped_at_creation: false,
            })
        })
        .ok()?;
        let jobs = crate::gpu::buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("render-wgpu cube corner jobs"),
                contents: bytemuck::cast_slice(&jobs),
                usage: wgpu::BufferUsages::UNIFORM,
            },
        );
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu cube corners"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &jobs,
                        offset: 0,
                        size: wgpu::BufferSize::new(16),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 17,
                    resource: wgpu::BindingResource::TextureView(view),
                },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("render-wgpu cube corners"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipeline);
        for (index, range) in ranges.iter().enumerate() {
            pass.set_bind_group(0, &group, &[(index * JOB_WORDS * 4) as u32]);
            pass.dispatch_workgroups(range.count.div_ceil(WORKGROUP), 1, 1);
        }
        drop(pass);
        Some(Corners { buffer, first })
    }
}
