//! What the samples of a multisampled view see of its voxel volumes
//! (`volume_edges.wgsl`).
//!
//! Nearly every pixel's samples see the one surface its own ray met, which the
//! view has kept (`volume_faces.rs`). To follow a ray through each sample where
//! they do not, and light each surface those meet, is a shader of its own: one
//! that lights what is kept and does that as well holds twice the registers,
//! and half as many of its fragments run at a time, though few need it.
//!
//! So a view of several samples a pixel, before it lights its volumes, lists
//! the blocks of two by two pixels with an edge and follows the rays of their
//! samples in a compute pass. That says which samples see what their pixel
//! kept, which the volumes' boxes light, and lists each surface that others
//! see. One draw for each kind of volume there is then lights those, a surface
//! at a time.

use crate::frame::PixelRect;
use crate::shaders::{Entry, Features, Shaders};
use crate::timing::{untimed, GpuPassTiming, PassTimer};
use crate::volume_faces::FACES_FORMAT;
use crate::Gpu;

const PASS: &str = "volume-edges";
/// Pixels across the blocks that a workgroup of `cs_gather` looks at.
const GATHERED_ACROSS: u32 = 16;
/// `volume_edges.wgsl` `ACROSS`.
const RAYS_ACROSS: u32 = 64;
/// `volume_edges.wgsl` `Gathered` before its blocks, a word each.
const GATHERED_BYTES: u64 = 16;
/// `volume_edges.wgsl` `Drawn` before its draws (`scatter_x/y/z`, `compact`,
/// `count`), and each draw's indirect arguments.
const DRAWN_BYTES: u64 = 20;
const DRAW_BYTES: u64 = 16;
/// `volume_edges.wgsl` `EdgeSurface`: a vertex buffer's row.
pub(crate) const SURFACE_BYTES: u64 = 16;
/// `volume_edges.wgsl` `surface_order` entry: `(draw_index, slot_in_draw)`.
const ORDER_BYTES: u64 = 8;
/// `volume_edges.wgsl` `draw_map` entry: `(tag, draw_index)`.
const MAP_ENTRY_BYTES: u64 = 8;
/// `volume_edges.wgsl` `MATERIAL_TAG`: distinguishes material-cell draws from
/// volume-kind draws that share the same number.
const MATERIAL_TAG: u32 = 1 << 31;
/// `volume_edges.wgsl` `NO_DRAW`.
const NO_DRAW: u32 = u32::MAX;
/// How many surfaces there is room for, for each block of the view: as many as
/// one of leaves lists, for a view full of them. A corridor in pieces lists one
/// for 17 blocks. The edges of blocks beyond that stay stepped.
const SURFACES_A_BLOCK: u64 = 3;

/// The bind groups and pipeline layouts of the compute pass, which binds a
/// volume's group 1 between them.
#[derive(Clone)]
pub(crate) struct EdgesLayouts {
    view: wgpu::BindGroupLayout,
    faces: wgpu::BindGroupLayout,
    gathering: wgpu::BindGroupLayout,
    following: wgpu::BindGroupLayout,
    offsets_group: wgpu::BindGroupLayout,
    scattering: wgpu::BindGroupLayout,
    gather: wgpu::PipelineLayout,
    rays: wgpu::PipelineLayout,
    offsets: wgpu::PipelineLayout,
    scatter: wgpu::PipelineLayout,
}

impl EdgesLayouts {
    pub fn new(device: &wgpu::Device, volumes: &wgpu::BindGroupLayout) -> Self {
        let layout = |entries: &[(u32, wgpu::BindingType)]| {
            let entries: Vec<_> = (entries.iter())
                .map(|&(binding, ty)| wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty,
                    count: None,
                })
                .collect();
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("render-wgpu volume edges"),
                entries: &entries,
            })
        };
        let buffer = |ty| wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let storage = |read_only| buffer(wgpu::BufferBindingType::Storage { read_only });
        let covers = wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: FACES_FORMAT,
            view_dimension: wgpu::TextureViewDimension::D2,
        };
        let view = layout(&[
            (0, buffer(wgpu::BufferBindingType::Uniform)),
            (1, storage(true)),
        ]);
        let faces = layout(&[(
            crate::volume_faces::FACES_BINDING,
            crate::volume_faces::FACES.ty,
        )]);
        let gathering = layout(&[(0, storage(false)), (1, covers)]);
        let following = layout(&[
            (1, covers),
            (2, storage(true)),
            (3, storage(false)),
            (4, storage(false)),
            (5, storage(true)),
            (6, storage(false)),
        ]);
        let offsets_group = layout(&[(3, storage(false)), (7, storage(false))]);
        let scattering = layout(&[
            (4, storage(false)),
            (6, storage(false)),
            (7, storage(false)),
            (8, storage(true)),
        ]);
        let pipeline = |last| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("render-wgpu volume edges"),
                bind_group_layouts: &[Some(&view), Some(volumes), Some(&faces), Some(last)],
                immediate_size: 0,
            })
        };
        let offsets = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu volume edges offsets"),
            bind_group_layouts: &[None, None, None, Some(&offsets_group)],
            immediate_size: 0,
        });
        let scatter = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu volume edges scatter"),
            bind_group_layouts: &[None, None, None, Some(&scattering)],
            immediate_size: 0,
        });
        Self {
            gather: pipeline(&gathering),
            rays: pipeline(&following),
            offsets,
            scatter,
            view,
            faces,
            gathering,
            following,
            offsets_group,
            scattering,
        }
    }
}

/// The pass's pipelines, of a view with volumes that rays go through
/// (`Features::volume_edges`) or of one without.
#[derive(Clone)]
pub(crate) struct EdgesPipelines {
    gather: wgpu::ComputePipeline,
    rays: wgpu::ComputePipeline,
    offsets: wgpu::ComputePipeline,
    scatter: wgpu::ComputePipeline,
}

impl EdgesPipelines {
    pub fn new(
        device: &wgpu::Device,
        shaders: &mut Shaders,
        layouts: &EdgesLayouts,
        seen_through: bool,
    ) -> Self {
        let module = shaders
            .module(
                device,
                Entry::VolumeEdges,
                Features::volume_edges(seen_through),
            )
            .unwrap_or_else(|error| panic!("{error}"));
        let pipeline = |layout, entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("render-wgpu volume edges"),
                layout: Some(layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        Self {
            gather: pipeline(&layouts.gather, "cs_gather"),
            rays: pipeline(&layouts.rays, "cs_rays"),
            offsets: pipeline(&layouts.offsets, "cs_offsets"),
            scatter: pipeline(&layouts.scatter, "cs_scatter"),
        }
    }
}

/// The buffers of a view, for its size and how many draws it has.
struct Held {
    size: (u32, u32),
    draws: usize,
    map_len: usize,
    compact: bool,
    gathered: wgpu::Buffer,
    drawn: wgpu::Buffer,
    draw_map: wgpu::Buffer,
    unsorted: wgpu::Buffer,
    order: wgpu::Buffer,
    surfaces: wgpu::Buffer,
}

pub(crate) struct VolumeEdges {
    /// Of the last view that had any, as `VolumeFaces` holds its target.
    held: Option<Held>,
    timer: Option<PassTimer>,
}

/// What of a view the pass reads.
pub(crate) struct Seen<'a> {
    pub frame: &'a wgpu::Buffer,
    pub parts: &'a wgpu::Buffer,
    pub volumes: &'a wgpu::BindGroup,
    /// The faces it kept, and where the samples that see them go
    /// (`VolumeFaces::levels`), of this size.
    pub faces: &'a wgpu::TextureView,
    pub covers: &'a wgpu::TextureView,
    pub size: (u32, u32),
    pub region: PixelRect,
}

impl VolumeEdges {
    pub fn new(gpu: &Gpu) -> Self {
        Self {
            held: None,
            timer: PassTimer::new(gpu, PASS),
        }
    }

    /// Find the edges of a view, whose surfaces are drawn by a draw of each of
    /// `draws` (`Self::draw`): `(number, is_material_cells)`, where `number` is
    /// a volume's kind or a material's place as the `y` of a part row's
    /// `instance` has it.
    pub fn encode(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        (layouts, pipelines): (&EdgesLayouts, &EdgesPipelines),
        seen: &Seen<'_>,
        draws: impl Iterator<Item = (u32, bool)>,
    ) {
        // Indirect scatter dispatch (0, 1, 1), compact flag, claimed count (0),
        // then each draw's arguments: a strip over a block, and no surface yet.
        // The first vertex says which draw it is.
        let compact = gpu
            .device
            .features()
            .contains(wgpu::Features::INDIRECT_FIRST_INSTANCE);
        let mut drawn = vec![0u32, 1, 1, u32::from(compact), 0];
        let mut tags = Vec::new();
        for (number, material_cells) in draws {
            drawn.extend([4, 0, number << 2, 0]);
            tags.push(if material_cells {
                number | MATERIAL_TAG
            } else {
                number
            });
        }
        let draws = tags.len();
        if draws == 0 {
            return;
        }
        let map_len = (draws * 2).max(4).next_power_of_two();
        let draw_map = build_draw_map(&tags, map_len);
        let fits =
            |held: &Held| held.size == seen.size && held.draws >= draws && held.map_len >= map_len;
        if !self.held.as_ref().is_some_and(fits) {
            let cap_draws = draws.next_power_of_two();
            let cap_map = (cap_draws * 2).max(4).next_power_of_two();
            self.held = Some(Held::new(gpu, seen.size, cap_draws, cap_map, compact));
        }
        let held = self.held.as_ref().expect("made above");
        gpu.queue.write_buffer(
            &held.gathered,
            0,
            bytemuck::bytes_of(&[RAYS_ACROSS, 0, 1, 0]),
        );
        gpu.queue
            .write_buffer(&held.drawn, 0, bytemuck::cast_slice(&drawn));
        gpu.queue
            .write_buffer(&held.draw_map, 0, bytemuck::cast_slice(&draw_map));
        let group = |layout, entries: &[(u32, wgpu::BindingResource<'_>)]| {
            let entries: Vec<_> = (entries.iter())
                .map(|(binding, resource)| wgpu::BindGroupEntry {
                    binding: *binding,
                    resource: resource.clone(),
                })
                .collect();
            gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu volume edges"),
                layout,
                entries: &entries,
            })
        };
        let covers = wgpu::BindingResource::TextureView(seen.covers);
        let drawn_binding = wgpu::BufferBinding {
            buffer: &held.drawn,
            offset: 0,
            size: wgpu::BufferSize::new(DRAWN_BYTES + DRAW_BYTES * draws as u64),
        };
        let map_binding = wgpu::BufferBinding {
            buffer: &held.draw_map,
            offset: 0,
            size: wgpu::BufferSize::new(MAP_ENTRY_BYTES * map_len as u64),
        };
        let view = group(
            &layouts.view,
            &[
                (0, seen.frame.as_entire_binding()),
                (1, seen.parts.as_entire_binding()),
            ],
        );
        let faces = group(
            &layouts.faces,
            &[(
                crate::volume_faces::FACES_BINDING,
                wgpu::BindingResource::TextureView(seen.faces),
            )],
        );
        let gathering = group(
            &layouts.gathering,
            &[(0, held.gathered.as_entire_binding()), (1, covers.clone())],
        );
        let following = group(
            &layouts.following,
            &[
                (1, covers),
                (2, held.gathered.as_entire_binding()),
                (3, wgpu::BindingResource::Buffer(drawn_binding.clone())),
                (4, held.unsorted.as_entire_binding()),
                (5, wgpu::BindingResource::Buffer(map_binding)),
                (6, held.order.as_entire_binding()),
            ],
        );
        let offsets = group(
            &layouts.offsets_group,
            &[
                (3, wgpu::BindingResource::Buffer(drawn_binding.clone())),
                (7, held.surfaces.as_entire_binding()),
            ],
        );
        let scattering = group(
            &layouts.scattering,
            &[
                (4, held.unsorted.as_entire_binding()),
                (6, held.order.as_entire_binding()),
                (7, held.surfaces.as_entire_binding()),
                (8, wgpu::BindingResource::Buffer(drawn_binding)),
            ],
        );
        if let Some(timer) = &mut self.timer {
            timer.collect(gpu);
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("render-wgpu volume edges"),
                timestamp_writes: self.timer.as_ref().and_then(PassTimer::compute_writes),
            });
            pass.set_bind_group(0, &view, &[]);
            pass.set_bind_group(1, seen.volumes, &[]);
            pass.set_bind_group(2, &faces, &[]);
            pass.set_bind_group(3, &gathering, &[]);
            pass.set_pipeline(&pipelines.gather);
            // From the block that the region begins in.
            let [across, down] = [
                seen.region.x % 2 + seen.region.width,
                seen.region.y % 2 + seen.region.height,
            ]
            .map(|pixels| pixels.div_ceil(GATHERED_ACROSS));
            pass.dispatch_workgroups(across, down, 1);
            pass.set_bind_group(3, &following, &[]);
            pass.set_pipeline(&pipelines.rays);
            pass.dispatch_workgroups_indirect(&held.gathered, 0);
            pass.set_bind_group(3, &offsets, &[]);
            pass.set_pipeline(&pipelines.offsets);
            pass.dispatch_workgroups(1, 1, 1);
            pass.set_bind_group(3, &scattering, &[]);
            pass.set_pipeline(&pipelines.scatter);
            pass.dispatch_workgroups_indirect(&held.drawn, 0);
        }
        if let Some(timer) = &mut self.timer {
            timer.resolve(encoder);
        }
    }

    /// Draw the edges' surfaces with the pipeline and the groups that are set,
    /// as the draw at `index` of those [`Self::encode`] had.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, index: usize) {
        let held = self.held.as_ref().expect("encoded for this view");
        let surfaces = if held.compact {
            &held.surfaces
        } else {
            &held.unsorted
        };
        pass.set_vertex_buffer(0, surfaces.slice(..));
        pass.draw_indirect(&held.drawn, DRAWN_BYTES + DRAW_BYTES * index as u64);
    }

    /// After the encoder of a view that had edges was submitted.
    pub fn submitted(&mut self) {
        if let Some(timer) = &mut self.timer {
            timer.submitted();
        }
    }

    pub fn timing(&self) -> GpuPassTiming {
        (self.timer.as_ref()).map_or_else(|| untimed(PASS), PassTimer::readout)
    }

    /// Test-only inspection of the last encoded draw arguments (`vertices`,
    /// `surfaces`, `first_vertex`, `first_surface`) and compacted surface list.
    #[cfg(test)]
    pub(crate) fn read_last_draws(&self, gpu: &Gpu, count: usize) -> Vec<[u32; 4]> {
        let held = self.held.as_ref().expect("encoded for this view");
        let bytes = DRAW_BYTES * count as u64;
        let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render-wgpu volume edges readback"),
            size: bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_buffer_to_buffer(&held.drawn, DRAWN_BYTES, &staging, 0, bytes);
        gpu.queue.submit([encoder.finish()]);
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv().unwrap().unwrap();
        let data = slice.get_mapped_range().expect("mapped");
        let out = bytemuck::cast_slice::<u8, [u32; 4]>(&data).to_vec();
        drop(data);
        staging.unmap();
        out
    }

    #[cfg(test)]
    pub(crate) fn read_last_surfaces(&self, gpu: &Gpu, count: usize) -> Vec<[u32; 4]> {
        if count == 0 {
            return Vec::new();
        }
        let held = self.held.as_ref().expect("encoded for this view");
        let source = if held.compact {
            &held.surfaces
        } else {
            &held.unsorted
        };
        let bytes = SURFACE_BYTES * count as u64;
        let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render-wgpu volume edges surfaces readback"),
            size: bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_buffer_to_buffer(source, 0, &staging, 0, bytes);
        gpu.queue.submit([encoder.finish()]);
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv().unwrap().unwrap();
        let data = slice.get_mapped_range().expect("mapped");
        let out = bytemuck::cast_slice::<u8, [u32; 4]>(&data).to_vec();
        drop(data);
        staging.unmap();
        out
    }
}

fn build_draw_map(tags: &[u32], map_len: usize) -> Vec<[u32; 2]> {
    let mut map = vec![[NO_DRAW, NO_DRAW]; map_len];
    let mask = map_len - 1;
    for (index, &tag) in tags.iter().enumerate() {
        let mut slot = (tag.wrapping_mul(0x9e37_79b1) as usize) & mask;
        while map[slot][1] != NO_DRAW {
            slot = (slot + 1) & mask;
        }
        map[slot] = [tag, index as u32];
    }
    map
}

impl Held {
    fn new(gpu: &Gpu, size: (u32, u32), draws: usize, map_len: usize, compact: bool) -> Self {
        let blocks = u64::from(size.0 / 2) * u64::from(size.1 / 2);
        let buffer = |label, size, usage| {
            gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: usage | wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            })
        };
        let indirect = wgpu::BufferUsages::INDIRECT
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC;
        let surfaces_usage = wgpu::BufferUsages::VERTEX
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST;
        Self {
            size,
            draws,
            map_len,
            compact,
            gathered: buffer(
                "render-wgpu volume edge blocks",
                GATHERED_BYTES + 4 * blocks,
                indirect,
            ),
            drawn: buffer(
                "render-wgpu volume edge draws",
                DRAWN_BYTES + DRAW_BYTES * draws as u64,
                indirect,
            ),
            draw_map: buffer(
                "render-wgpu volume edge draw map",
                MAP_ENTRY_BYTES * map_len as u64,
                wgpu::BufferUsages::COPY_DST,
            ),
            unsorted: buffer(
                "render-wgpu volume edge unsorted",
                SURFACE_BYTES * SURFACES_A_BLOCK * blocks,
                surfaces_usage,
            ),
            order: buffer(
                "render-wgpu volume edge order",
                ORDER_BYTES * SURFACES_A_BLOCK * blocks,
                wgpu::BufferUsages::COPY_DST,
            ),
            surfaces: buffer(
                "render-wgpu volume edge surfaces",
                SURFACE_BYTES * SURFACES_A_BLOCK * blocks,
                surfaces_usage,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draw_map_resolves_volume_and_material_tags() {
        let tags = [0u32, 1, MATERIAL_TAG, 1 | MATERIAL_TAG, 17 | MATERIAL_TAG];
        let map_len = (tags.len() * 2).max(4).next_power_of_two();
        let map = build_draw_map(&tags, map_len);
        let lookup = |tag: u32| -> Option<u32> {
            let mask = map_len - 1;
            let mut slot = (tag.wrapping_mul(0x9e37_79b1) as usize) & mask;
            for _ in 0..map_len {
                let [k, v] = map[slot];
                if v == NO_DRAW {
                    return None;
                }
                if k == tag {
                    return Some(v);
                }
                slot = (slot + 1) & mask;
            }
            None
        };
        for (expected, &tag) in tags.iter().enumerate() {
            assert_eq!(lookup(tag), Some(expected as u32));
        }
        assert_eq!(lookup(99), None);
        assert_eq!(lookup(99 | MATERIAL_TAG), None);
    }

    #[test]
    fn alternating_surfaces_compact_into_exact_per_draw_ranges() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let volumes = crate::volumes::layout(&gpu.device);
        let layouts = EdgesLayouts::new(&gpu.device, &volumes);
        let mut shaders = Shaders::new();
        let pipelines = EdgesPipelines::new(&gpu.device, &mut shaders, &layouts, false);

        const TOTAL: u32 = 1024;
        const HALF: u32 = TOTAL / 2;
        let held = Held::new(&gpu, (64, 64), 4, 8, true);

        // Interleave 1,024 alternating A/B surfaces across draws 0 and 1, with
        // draw 2 empty to verify zero-count draws stay empty.
        let mut unsorted = Vec::with_capacity(TOTAL as usize);
        let mut order = Vec::with_capacity(TOTAL as usize);
        for i in 0..TOTAL {
            let draw = i & 1;
            let slot = i >> 1;
            unsorted.push([i, (draw << 16) | 1, i + 10, 0]);
            order.push([draw, slot]);
        }
        let header_and_draws: Vec<u32> = vec![
            0, 1, 1, 1, TOTAL, // scatter=(0,1,1), compact=1, count=1024
            4, HALF, 0, 0, // draw 0: 512 surfaces
            4, HALF, 4, 0, // draw 1: 512 surfaces
            4, 0, 8, 0, // draw 2: 0 surfaces
        ];
        gpu.queue
            .write_buffer(&held.drawn, 0, bytemuck::cast_slice(&header_and_draws));
        gpu.queue
            .write_buffer(&held.unsorted, 0, bytemuck::cast_slice(&unsorted));
        gpu.queue
            .write_buffer(&held.order, 0, bytemuck::cast_slice(&order));

        let drawn_binding = wgpu::BufferBinding {
            buffer: &held.drawn,
            offset: 0,
            size: wgpu::BufferSize::new(DRAWN_BYTES + DRAW_BYTES * 3),
        };
        let offsets = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("volume edges offsets test"),
            layout: &layouts.offsets_group,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Buffer(drawn_binding.clone()),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: held.surfaces.as_entire_binding(),
                },
            ],
        });
        let scattering = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("volume edges scatter test"),
            layout: &layouts.scattering,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: held.unsorted.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: held.order.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: held.surfaces.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::Buffer(drawn_binding),
                },
            ],
        });

        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_bind_group(3, &offsets, &[]);
            pass.set_pipeline(&pipelines.offsets);
            pass.dispatch_workgroups(1, 1, 1);
            pass.set_bind_group(3, &scattering, &[]);
            pass.set_pipeline(&pipelines.scatter);
            pass.dispatch_workgroups_indirect(&held.drawn, 0);
        }
        gpu.queue.submit([encoder.finish()]);

        let edges = VolumeEdges {
            held: Some(held),
            timer: None,
        };
        let draws = edges.read_last_draws(&gpu, 3);
        assert_eq!(draws[0], [4, HALF, 0, 0], "draw 0 exact range [0..512)");
        assert_eq!(
            draws[1],
            [4, HALF, 4, HALF],
            "draw 1 exact range [512..1024)"
        );
        assert_eq!(
            draws[2],
            [4, 0, 8, TOTAL],
            "empty draw 2 submits 0 instances"
        );

        let compacted = edges.read_last_surfaces(&gpu, TOTAL as usize);
        for slot in 0..HALF {
            let a = compacted[slot as usize];
            assert_eq!(a[0], slot * 2, "draw 0 surface {slot} must be even index");
            assert_eq!(a[1] >> 16, 0, "draw 0 slice must hold only draw 0");
            let b = compacted[(HALF + slot) as usize];
            assert_eq!(
                b[0],
                slot * 2 + 1,
                "draw 1 surface {slot} must be odd index"
            );
            assert_eq!(b[1] >> 16, 1, "draw 1 slice must hold only draw 1");
        }
    }
}
