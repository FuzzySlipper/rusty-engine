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
/// `volume_edges.wgsl` `Drawn` before its draws, and each of those.
const DRAWN_BYTES: u64 = 4;
const DRAW_BYTES: u64 = 16;
/// `volume_edges.wgsl` `EdgeSurface`: a vertex buffer's row.
pub(crate) const SURFACE_BYTES: u64 = 16;
/// `volume_edges.wgsl` `MATERIAL_TAG`: distinguishes material-cell draws from
/// volume-kind draws that share the same number.
const MATERIAL_TAG: u32 = 1 << 31;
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
    gather: wgpu::PipelineLayout,
    rays: wgpu::PipelineLayout,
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
        ]);
        let pipeline = |last| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("render-wgpu volume edges"),
                bind_group_layouts: &[Some(&view), Some(volumes), Some(&faces), Some(last)],
                immediate_size: 0,
            })
        };
        Self {
            gather: pipeline(&gathering),
            rays: pipeline(&following),
            view,
            faces,
            gathering,
            following,
        }
    }
}

/// The pass's pipelines, of a view with volumes that rays go through
/// (`Features::volume_edges`) or of one without.
#[derive(Clone)]
pub(crate) struct EdgesPipelines {
    gather: wgpu::ComputePipeline,
    rays: wgpu::ComputePipeline,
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
        }
    }
}

/// The buffers of a view, for its size and how many draws it has.
struct Held {
    size: (u32, u32),
    draws: usize,
    gathered: wgpu::Buffer,
    drawn: wgpu::Buffer,
    draw_tags: wgpu::Buffer,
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
        // Their count, then each draw's arguments: a strip over a block, and no
        // surface yet. The first vertex says which draw it is.
        let mut drawn = vec![0u32];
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
        let fits = |held: &Held| held.size == seen.size && held.draws >= draws;
        if !self.held.as_ref().is_some_and(fits) {
            self.held = Some(Held::new(gpu, seen.size, draws.next_power_of_two()));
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
            .write_buffer(&held.draw_tags, 0, bytemuck::cast_slice(&tags));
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
        let tags_binding = wgpu::BufferBinding {
            buffer: &held.draw_tags,
            offset: 0,
            size: wgpu::BufferSize::new(4 * draws as u64),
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
                (3, wgpu::BindingResource::Buffer(drawn_binding)),
                (4, held.surfaces.as_entire_binding()),
                (5, wgpu::BindingResource::Buffer(tags_binding)),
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
        }
        if let Some(timer) = &mut self.timer {
            timer.resolve(encoder);
        }
    }

    /// Draw the edges' surfaces with the pipeline and the groups that are set,
    /// as the draw at `index` of those [`Self::encode`] had.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, index: usize) {
        let held = self.held.as_ref().expect("encoded for this view");
        pass.set_vertex_buffer(0, held.surfaces.slice(..));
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
}

impl Held {
    fn new(gpu: &Gpu, size: (u32, u32), draws: usize) -> Self {
        let blocks = u64::from(size.0 / 2) * u64::from(size.1 / 2);
        let buffer = |label, size, usage| {
            gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: usage | wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            })
        };
        let indirect = wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST;
        Self {
            size,
            draws,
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
            draw_tags: buffer(
                "render-wgpu volume edge draw tags",
                4 * draws as u64,
                wgpu::BufferUsages::COPY_DST,
            ),
            surfaces: buffer(
                "render-wgpu volume edge surfaces",
                SURFACE_BYTES * SURFACES_A_BLOCK * blocks,
                wgpu::BufferUsages::VERTEX,
            ),
        }
    }
}
