//! The shadow maps as they stand, for a test or an offline run that compares
//! them with maps drawn from nothing. It waits for the GPU.

use crate::shadows::PAGE_SIZE;
use crate::Renderer;

/// Copies a page's depths into a buffer: the atlas is no copy source.
const COPY: &str = "
@group(0) @binding(0) var page: texture_depth_2d;
@group(0) @binding(1) var<storage, read_write> depths: array<f32>;
@compute @workgroup_size(8, 8)
fn copy(@builtin(global_invocation_id) at: vec3<u32>) {
    let side = textureDimensions(page).x;
    depths[at.y * side + at.x] = textureLoad(page, at.xy, 0);
}
";

/// One layer's map.
#[derive(Debug, PartialEq)]
pub struct ShadowMap {
    /// Its texels a side.
    pub size: u32,
    /// Row by row.
    pub depths: Vec<f32>,
}

impl Renderer {
    /// Every shadow layer's map, in the layers' order.
    pub fn read_shadow_maps(&self) -> Vec<ShadowMap> {
        let device = &self.gpu.device;
        let bytes = u64::from(PAGE_SIZE) * u64::from(PAGE_SIZE) * 4;
        let buffer = |usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("render-wgpu shadow readback"),
                size: bytes,
                usage,
                mapped_at_creation: false,
            })
        };
        let depths = buffer(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("render-wgpu shadow readback"),
            source: wgpu::ShaderSource::Wgsl(COPY.into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("render-wgpu shadow readback"),
            layout: None,
            module: &module,
            entry_point: Some("copy"),
            compilation_options: Default::default(),
            cache: None,
        });
        let mut pages = std::collections::HashMap::new();
        for page in self.shadows.layers.iter().map(|layer| layer.tile.page) {
            pages.entry(page).or_insert_with(|| {
                let read = buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
                let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("render-wgpu shadow readback"),
                    layout: &pipeline.get_bind_group_layout(0),
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(
                                self.shadows.page_view(page),
                            ),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: depths.as_entire_binding(),
                        },
                    ],
                });
                let mut encoder = device.create_command_encoder(&Default::default());
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &bind_group, &[]);
                pass.dispatch_workgroups(PAGE_SIZE / 8, PAGE_SIZE / 8, 1);
                drop(pass);
                encoder.copy_buffer_to_buffer(&depths, 0, &read, 0, bytes);
                self.gpu.queue.submit([encoder.finish()]);
                read.slice(..).map_async(wgpu::MapMode::Read, |_| ());
                self.gpu.wait();
                let mapped = read.slice(..).get_mapped_range().expect("the page maps");
                bytemuck::cast_slice::<u8, f32>(&mapped).to_vec()
            });
        }
        (self.shadows.layers.iter())
            .map(|layer| {
                let tile = layer.tile;
                let row = |y: u32| {
                    let start = ((tile.y + y) * PAGE_SIZE + tile.x) as usize;
                    &pages[&tile.page][start..start + tile.size as usize]
                };
                ShadowMap {
                    size: tile.size,
                    depths: (0..tile.size).flat_map(row).copied().collect(),
                }
            })
            .collect()
    }
}
