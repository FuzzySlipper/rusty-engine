//! Heightfield pages as the ray scene holds them (`ray_scene.rs`): a BLAS of
//! boxes, one for each block of a page's cells, which a compute pass reads
//! from the page (`terrain_boxes.wgsl`). A ray meets a block's triangles in
//! its shader (`rusty::terrain_ray`), so no mesh of them is made.

use crate::Gpu;

/// Cells along a block's side (`rusty::terrain_ray::TERRAIN_BLOCK`).
/// On a Radeon 8060S rays cost no less with 2, for four times the memory, and
/// more with 8.
const BLOCK: u32 = 4;
const WORKGROUP: u32 = 8;
/// A page's job, as far apart as a dynamic offset steps.
const JOB_WORDS: usize = 64;
const BOX_BYTES: u64 = wgpu::AABB_GEOMETRY_MIN_STRIDE;

/// A page's part to build: its page's first texel, its material's place in
/// it, and the page's cells along a side.
#[derive(Clone, Copy)]
pub(crate) struct Page {
    pub base: u32,
    pub owner: u32,
    pub cells: u32,
}

impl Page {
    fn blocks(self) -> u32 {
        self.cells.div_ceil(BLOCK)
    }
}

/// A BLAS to build from `Boxes::buffer`.
pub(crate) struct PageBlas {
    pub blas: wgpu::Blas,
    pub size: wgpu::BlasAABBGeometrySizeDescriptor,
    first: u32,
}

pub(crate) struct Boxes {
    buffer: wgpu::Buffer,
    /// By page; none where the device has no room for it.
    pub pages: Vec<Option<PageBlas>>,
}

impl Boxes {
    pub fn entry<'a>(&'a self, page: &'a PageBlas) -> wgpu::BlasBuildEntry<'a> {
        wgpu::BlasBuildEntry {
            blas: &page.blas,
            geometry: wgpu::BlasGeometries::AabbGeometries(vec![wgpu::BlasAabbGeometry {
                size: &page.size,
                stride: BOX_BYTES,
                aabb_buffer: &self.buffer,
                primitive_offset: page.first * BOX_BYTES as u32,
            }]),
        }
    }
}

pub(crate) const FLAGS: wgpu::AccelerationStructureFlags =
    wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE
        .union(wgpu::AccelerationStructureFlags::ALLOW_COMPACTION);

pub(crate) struct BoxKernel {
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
}

impl BoxKernel {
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
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu terrain boxes"),
            entries: &[
                buffer(0, wgpu::BufferBindingType::Uniform, true),
                buffer(
                    1,
                    wgpu::BufferBindingType::Storage { read_only: false },
                    false,
                ),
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
            label: Some("render-wgpu terrain boxes"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("render-wgpu terrain boxes"),
                    bind_group_layouts: &[Some(&layout)],
                    immediate_size: 0,
                }),
            ),
            module,
            entry_point: Some("cs_boxes"),
            compilation_options: Default::default(),
            cache: None,
        });
        Self { pipeline, layout }
    }

    /// Read the boxes of `pages` from the pages' texture `view`, for the
    /// BLAS the caller builds from them in the same `encoder`.
    pub fn boxes(
        &self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        pages: &[Page],
    ) -> Boxes {
        let device = &gpu.device;
        let mut jobs = vec![[0u32; JOB_WORDS]; pages.len()];
        let mut held = 0;
        let mut made = Vec::with_capacity(pages.len());
        for (job, page) in jobs.iter_mut().zip(pages) {
            let blocks = page.blocks();
            job[..5].copy_from_slice(&[page.base, page.owner, held, blocks, f32::NAN.to_bits()]);
            let size = wgpu::BlasAABBGeometrySizeDescriptor {
                primitive_count: blocks * blocks,
                flags: wgpu::AccelerationStructureGeometryFlags::empty(),
            };
            let blas = crate::gpu::allocating(device, || {
                device.create_blas(
                    &wgpu::CreateBlasDescriptor {
                        label: Some("render-wgpu terrain boxes"),
                        flags: FLAGS,
                        update_mode: wgpu::AccelerationStructureUpdateMode::Build,
                    },
                    wgpu::BlasGeometrySizeDescriptors::AABBs {
                        descriptors: vec![size.clone()],
                    },
                )
            });
            made.push(blas.ok().map(|blas| PageBlas {
                blas,
                size,
                first: held,
            }));
            held += blocks * blocks;
        }
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render-wgpu terrain boxes"),
            size: u64::from(held) * BOX_BYTES,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::BLAS_INPUT,
            mapped_at_creation: false,
        });
        let jobs = crate::gpu::buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("render-wgpu terrain box jobs"),
                contents: bytemuck::cast_slice(&jobs),
                usage: wgpu::BufferUsages::UNIFORM,
            },
        );
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu terrain boxes"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &jobs,
                        offset: 0,
                        size: wgpu::BufferSize::new(32),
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
            label: Some("render-wgpu terrain boxes"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipeline);
        for (index, page) in pages.iter().enumerate() {
            pass.set_bind_group(0, &group, &[(index * JOB_WORDS * 4) as u32]);
            let groups = page.blocks().div_ceil(WORKGROUP);
            pass.dispatch_workgroups(groups, groups, 1);
        }
        drop(pass);
        Boxes {
            buffer,
            pages: made,
        }
    }
}
