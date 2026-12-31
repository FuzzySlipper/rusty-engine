//! Ray-traced global illumination (`RendererSettingsDescriptor::global_illumination`):
//! a port of Bevy's Solari (`bevy_solari`, read at 84e2d2cc5; see
//! `ray_gi.wgsl`) without its ReSTIR, for a forward renderer.
//!
//! A world view's opaque pipelines draw direct light alone (`RAY_GI`). The
//! world pass then splits, as it does for water, and between its halves:
//!
//! - **Light tiles:** points picked of the parts that glow (`ray_glow.rs`),
//!   which every path's light sampling reads beside the light rows.
//! - **World cache:** a hash grid of irradiance over the surfaces paths
//!   reach. Cells a path queried live on; each frame a share of the active
//!   ones samples the lights and one bounce into the cache.
//! - **Paths:** one per pixel of a checkerboard that turns each frame, and
//!   per smooth surface's pixel, from the view's depth and guides, in one of
//!   the surface's lobes, ending in the cache where the lobe is wide. The
//!   primary surface takes no light row: the forward pass drew those.
//! - **Composite:** each lobe's light times its guide's albedo, added to
//!   the HDR picture with its alpha untouched. Water's scene colour and the
//!   blended parts, which keep the probes and the sky's light, draw over it.
//!
//! Paths stop at the opaque parts that cast shadows
//! (`ray_scene::MASK_PATH`): grass that casts none would darken the ground
//! under it past anything the forward pass shows. The pool holds those parts'
//! vertices and each row their albedo, roughness and emission
//! (`ray_scene.rs` `Pools::All`, `ray_shadows.rs`). A texture past the slots reads
//! as its material's mean. Every ray tests masks. The ambient and hemisphere
//! rows are what a ray meets leaving the scene, and a leaf does not stop them:
//! past a masked part they count unless a solid part (`MASK_SOLID`) stands
//! beyond it. Paths alone carry too little through a canopy's dark layers.
//!
//! One sample a pixel is noise: Ray Reconstruction denoises it, so global
//! illumination draws only where it runs (`Renderer::ray_gi_refusal`).
//! Paths write what it reads ([`RayGi::guides`]): on a smooth surface the
//! motion of what it reflects, and on a mirror the surface its chain ends on,
//! in place of the mirror, in textures of their own: the composite keeps the
//! world's guides, and blended parts draw into the world's motion after the
//! paths. `resolve_guides` merges them once those have drawn.

use glam::{Mat4, Vec3};

use crate::beside::beside;
use crate::frame::PixelRect;
use crate::ray_glow::RayGlow;
use crate::readback::CounterReadback;
use crate::shaders::{Entry, Features};
use crate::slow_passes::{SlowPass, SlowPipelines, SlowWork};
use crate::timing::{untimed, GpuPassTiming, PassTimer};
use crate::{Renderer, SettingRefusal};

const CACHE_CELLS: u64 = 1 << 20;
/// `WorldCache` in `ray_gi.wgsl`: the cells' arrays (checksum, life,
/// light, cell, luminance delta, new light, a, active index), then
/// `b` before the active index, and the count.
const CACHE_CELL_BYTES: u64 = 4 + 4 + 16 + 32 + 4 + 16 + 4 + 4;
const CACHE_BLOCKS: u32 = 1024;
const CACHE_COUNT_OFFSET: u64 = CACHE_CELLS * CACHE_CELL_BYTES + CACHE_BLOCKS as u64 * 4;
/// `PATH_CLAIMS` and `CELL_CLAIMS` places after it.
const CACHE_BYTES: u64 = CACHE_COUNT_OFFSET + 16 + ((1 << 20) + (1 << 18)) * 16;
/// `GiParams` in `ray_gi.wgsl`.
const PARAMS_BYTES: u64 = 64 * 2 + 16 * 6;
const PIXEL_WORKGROUP: u32 = 8;
/// The cache's dispatches and the scale of the frame's random seed.
const CELL_WORKGROUP: u32 = 1024;
const FRAME_SEED: u32 = 5_782_582;
const IRRADIANCE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const GUIDE_RECORD_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
const ALBEDO_GUIDE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const NORMAL_GUIDE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const MOTION_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
const TILES_PASS: &str = "gi-light-tiles";
const CACHE_PASS: &str = "gi-world-cache";
const PATHS_PASS: &str = "gi-paths";

/// What light sampling and a miss read of the world's light rows.
#[derive(Default)]
pub(crate) struct LightRows {
    pub rows: Vec<u32>,
    /// The ambient rows' radiance and the hemisphere rows' above and below.
    pub ambient: [f32; 3],
    pub sky: [f32; 3],
    pub ground: [f32; 3],
}

/// A kind of light row (`ray_lights.wgsl` `sample_row`, `rusty::lighting`).
const LIGHT_AMBIENT: u32 = 0;
const LIGHT_HEMISPHERE: u32 = 1;

pub(crate) fn light_rows(rows: &[f32], floats: usize) -> LightRows {
    let mut lights = LightRows::default();
    for (index, row) in rows.chunks_exact(floats).enumerate() {
        let colour = [row[0], row[1], row[2]].map(|c| c / std::f32::consts::PI);
        match row[3] as u32 {
            LIGHT_AMBIENT => {
                lights.ambient = std::array::from_fn(|c| lights.ambient[c] + colour[c])
            }
            LIGHT_HEMISPHERE => {
                lights.sky = std::array::from_fn(|c| lights.sky[c] + colour[c]);
                lights.ground =
                    std::array::from_fn(|c| lights.ground[c] + row[12 + c] / std::f32::consts::PI);
            }
            _ => lights.rows.push(index as u32),
        }
    }
    lights
}

struct Targets {
    size: (u32, u32),
    irradiance: wgpu::TextureView,
    specular: wgpu::TextureView,
    /// What each path said of its pixel for `resolve_guides`.
    record: wgpu::TextureView,
    /// What Ray Reconstruction reads in place of the world's. The specular
    /// motion lasts: a pixel keeps it through frames its lobe says nothing.
    diffuse_guide: wgpu::TextureView,
    specular_guide: wgpu::TextureView,
    normal_guide: wgpu::TextureView,
    motion: wgpu::TextureView,
    depth: wgpu::TextureView,
    specular_motion: wgpu::TextureView,
}

/// What a world view drew for paths to start from.
pub(crate) struct ViewSurfaces<'a> {
    pub depth: &'a wgpu::TextureView,
    pub guides: [&'a wgpu::TextureView; 3],
    pub motion: &'a wgpu::TextureView,
}

/// What Ray Reconstruction reads of a frame global illumination drew.
#[cfg_attr(
    not(feature = "dlss"),
    allow(dead_code, reason = "read only by the built stage")
)]
pub(crate) struct RayGuides<'a> {
    pub guides: [&'a wgpu::TextureView; 3],
    pub motion: &'a wgpu::TextureView,
    pub depth: &'a wgpu::TextureView,
    pub specular_motion: &'a wgpu::TextureView,
}

/// Made by [`work`].
pub(crate) struct Pipelines {
    decay: wgpu::ComputePipeline,
    compact_block: wgpu::ComputePipeline,
    compact_blocks: wgpu::ComputePipeline,
    write_active: wgpu::ComputePipeline,
    sample_di: wgpu::ComputePipeline,
    sample_gi: wgpu::ComputePipeline,
    blend: wgpu::ComputePipeline,
    paths: wgpu::ComputePipeline,
    resolve: wgpu::ComputePipeline,
    composite: wgpu::RenderPipeline,
}

pub(crate) struct RayGi {
    cache: wgpu::Buffer,
    /// The light rows the paths sample.
    rows: wgpu::Buffer,
    /// The dispatch of the cache's active cells, which the compaction
    /// writes: bound alone, as a dispatch may not read what it binds.
    dispatch: wgpu::Buffer,
    params: wgpu::Buffer,
    view_layout: wgpu::BindGroupLayout,
    scene_layout: wgpu::BindGroupLayout,
    composite_layout: wgpu::BindGroupLayout,
    resolve_layout: wgpu::BindGroupLayout,
    /// Whether something bows in this frame's wind.
    bowed: bool,
    targets: Option<Targets>,
    /// This view's groups, as `prepare_ray_gi` made them.
    view_group: Option<wgpu::BindGroup>,
    composite_group: Option<wgpu::BindGroup>,
    resolve_group: Option<wgpu::BindGroup>,
    /// Whether the last view drew: it holds what Ray Reconstruction reads.
    drew: bool,
    /// Over the parts that glow too, by what of theirs it binds.
    scene_group: Option<(u64, wgpu::BindGroup)>,
    dispatch_group: wgpu::BindGroup,
    region: PixelRect,
    frames: u32,
    /// The next frame starts the cache's history again.
    reset: bool,
    /// Lights the paths sample, and the cells a readback last counted.
    sources_count: u32,
    active_cells: u32,
    count_readback: CounterReadback,
    timers: [Option<PassTimer>; 3],
}

/// What ray-traced global illumination reports while it draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RayGiReadout {
    /// World cache cells alive at the last count.
    pub world_cache_cells: u32,
    /// The tiles of points picked of what glows, and the lights paths sample.
    pub light_tiles: u32,
    pub light_sources: u32,
}

impl RayGi {
    pub fn new(gpu: &crate::Gpu) -> Self {
        let device = &gpu.device;
        let buffer = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let storage = wgpu::BufferUsages::STORAGE;
        let cache = buffer(
            "render-wgpu ray gi world cache",
            CACHE_BYTES,
            storage | wgpu::BufferUsages::COPY_SRC,
        );
        let dispatch = buffer(
            "render-wgpu ray gi dispatch",
            16,
            storage | wgpu::BufferUsages::INDIRECT,
        );
        let scene_layout = scene_layout(device);
        let dispatch_layout = dispatch_layout(device);
        let dispatch_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu ray gi dispatch"),
            layout: &dispatch_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: dispatch.as_entire_binding(),
            }],
        });
        Self {
            cache,
            rows: rows_buffer(device, 1),
            dispatch,
            params: buffer(
                "render-wgpu ray gi params",
                PARAMS_BYTES,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
            view_layout: view_layout(device),
            scene_layout,
            composite_layout: composite_layout(device),
            resolve_layout: resolve_layout(device),
            bowed: false,
            targets: None,
            view_group: None,
            composite_group: None,
            resolve_group: None,
            drew: false,
            scene_group: None,
            dispatch_group,
            region: PixelRect {
                x: 0,
                y: 0,
                width: 0,
                height: 0,
            },
            frames: 0,
            reset: true,
            sources_count: 0,
            active_cells: 0,
            count_readback: CounterReadback::new(device, "render-wgpu ray gi cells readback", 1),
            timers: [TILES_PASS, CACHE_PASS, PATHS_PASS].map(|pass| PassTimer::new(gpu, pass)),
        }
    }

    pub fn readout(&self) -> RayGiReadout {
        RayGiReadout {
            world_cache_cells: self.active_cells,
            light_tiles: crate::ray_glow::TILES,
            light_sources: self.sources_count,
        }
    }

    pub fn timings(&self) -> [GpuPassTiming; 3] {
        let timing = |at: usize, pass| {
            self.timers[at]
                .as_ref()
                .map_or_else(|| untimed(pass), PassTimer::readout)
        };
        [
            timing(0, TILES_PASS),
            timing(1, CACHE_PASS),
            timing(2, PATHS_PASS),
        ]
    }

    /// What Ray Reconstruction reads of the frame, when rays drew it.
    pub fn guides(&self) -> Option<RayGuides<'_>> {
        self.targets
            .as_ref()
            .filter(|_| self.drew)
            .map(|targets| RayGuides {
                guides: [
                    &targets.diffuse_guide,
                    &targets.specular_guide,
                    &targets.normal_guide,
                ],
                motion: &targets.motion,
                depth: &targets.depth,
                specular_motion: &targets.specular_motion,
            })
    }

    /// A view that does not draw leaves no guides for the frame.
    pub fn skipped(&mut self) {
        self.drew = false;
    }

    /// Trace the frame's light, in the view `prepare_ray_gi` readied, with
    /// the frame's group 0 and the rays' group 4.
    pub fn encode(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::BindGroup,
        rays: &wgpu::BindGroup,
        glow: &RayGlow,
        pipelines: &Pipelines,
        bowed_paths: Option<&wgpu::ComputePipeline>,
    ) {
        let (Some(view), Some((_, scene))) = (&self.view_group, &self.scene_group) else {
            return;
        };
        let groups = |pass: &mut wgpu::ComputePass<'_>| {
            pass.set_bind_group(0, frame, &[]);
            pass.set_bind_group(1, view, &[]);
            pass.set_bind_group(2, scene, &[]);
            pass.set_bind_group(4, rays, &[]);
        };
        let cells = (CACHE_CELLS / u64::from(CELL_WORKGROUP)) as u32;
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("render-wgpu ray gi light tiles"),
                timestamp_writes: self.timers[0].as_ref().and_then(PassTimer::compute_writes),
            });
            if glow.count() > 0 {
                glow.pick(&mut pass, frame, rays);
            }
            groups(&mut pass);
            pass.set_bind_group(3, &self.dispatch_group, &[]);
            pass.set_pipeline(&pipelines.decay);
            pass.dispatch_workgroups(cells, 1, 1);
            pass.set_pipeline(&pipelines.compact_block);
            pass.dispatch_workgroups(cells, 1, 1);
            pass.set_pipeline(&pipelines.compact_blocks);
            pass.dispatch_workgroups(1, 1, 1);
            pass.set_pipeline(&pipelines.write_active);
            pass.dispatch_workgroups(cells, 1, 1);
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("render-wgpu ray gi world cache"),
                timestamp_writes: self.timers[1].as_ref().and_then(PassTimer::compute_writes),
            });
            groups(&mut pass);
            for pipeline in [&pipelines.sample_di, &pipelines.sample_gi, &pipelines.blend] {
                pass.set_pipeline(pipeline);
                pass.dispatch_workgroups_indirect(&self.dispatch, 0);
            }
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("render-wgpu ray gi paths"),
                timestamp_writes: self.timers[2].as_ref().and_then(PassTimer::compute_writes),
            });
            groups(&mut pass);
            let bowed = bowed_paths.filter(|_| self.bowed);
            pass.set_pipeline(bowed.unwrap_or(&pipelines.paths));
            pass.dispatch_workgroups(
                self.region.width.div_ceil(2 * PIXEL_WORKGROUP),
                self.region.height.div_ceil(PIXEL_WORKGROUP),
                1,
            );
        }
        for timer in self.timers.iter_mut().flatten() {
            timer.resolve(encoder);
        }
        self.count_readback
            .copy(encoder, &self.cache, CACHE_COUNT_OFFSET);
    }

    /// Add the frame's light to `hdr`, single-sample, within the view.
    pub fn composite(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        hdr: &wgpu::TextureView,
        pipelines: &Pipelines,
    ) {
        let Some(group) = &self.composite_group else {
            return;
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("render-wgpu ray gi composite"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: hdr,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let region = self.region;
        pass.set_scissor_rect(region.x, region.y, region.width, region.height);
        pass.set_pipeline(&pipelines.composite);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Merge what Ray Reconstruction reads, once the world's blended parts
    /// have drawn.
    pub fn resolve(&self, encoder: &mut wgpu::CommandEncoder, pipelines: &Pipelines) {
        let Some(group) = &self.resolve_group else {
            return;
        };
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("render-wgpu ray gi guides"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&pipelines.resolve);
        pass.set_bind_group(3, group, &[]);
        pass.dispatch_workgroups(
            self.region.width.div_ceil(PIXEL_WORKGROUP),
            self.region.height.div_ceil(PIXEL_WORKGROUP),
            1,
        );
    }

    /// After the view's encoder is submitted.
    pub fn submitted(&mut self) {
        for timer in self.timers.iter_mut().flatten() {
            timer.submitted();
        }
        self.count_readback.submitted();
    }

    /// The cells the last readback counted, and the timers' results.
    fn collect(&mut self, gpu: &crate::Gpu) {
        for timer in self.timers.iter_mut().flatten() {
            timer.collect(gpu);
        }
        if let Some(count) = self.count_readback.take(&gpu.device) {
            self.active_cells = count[0];
        }
    }

    /// What the paths sample now: these light rows, and what glows.
    fn write_sources(&mut self, gpu: &crate::Gpu, rows: &[u32], glow: &RayGlow) {
        self.sources_count = rows.len() as u32 + glow.count();
        let needed = rows.len() as u64 * 4;
        if needed > self.rows.size() {
            self.rows = rows_buffer(&gpu.device, rows.len().next_power_of_two());
            self.scene_group = None;
        }
        if !rows.is_empty() {
            gpu.queue
                .write_buffer(&self.rows, 0, bytemuck::cast_slice(rows));
        }
        if (self.scene_group.as_ref()).is_none_or(|(made, _)| *made != glow.made) {
            let [tiles, sources] = glow.bound();
            let group = scene_group(
                &gpu.device,
                &self.scene_layout,
                [
                    self.cache.as_entire_binding(),
                    tiles,
                    sources,
                    self.rows.as_entire_binding(),
                ],
            );
            self.scene_group = Some((glow.made, group));
        }
    }

    /// The targets of a view of `size`.
    fn targets(&mut self, device: &wgpu::Device, size: (u32, u32)) {
        if self.targets.as_ref().is_none_or(|made| made.size != size) {
            let target = |label, format| {
                device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some(label),
                        size: wgpu::Extent3d {
                            width: size.0,
                            height: size.1,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format,
                        usage: wgpu::TextureUsages::STORAGE_BINDING
                            | wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    })
                    .create_view(&Default::default())
            };
            self.targets = Some(Targets {
                size,
                irradiance: target("render-wgpu ray gi irradiance", IRRADIANCE_FORMAT),
                specular: target("render-wgpu ray gi specular", IRRADIANCE_FORMAT),
                record: target("render-wgpu ray gi guide record", GUIDE_RECORD_FORMAT),
                diffuse_guide: target("render-wgpu ray gi diffuse guide", ALBEDO_GUIDE_FORMAT),
                specular_guide: target("render-wgpu ray gi specular guide", ALBEDO_GUIDE_FORMAT),
                normal_guide: target("render-wgpu ray gi normal guide", NORMAL_GUIDE_FORMAT),
                motion: target("render-wgpu ray gi motion", MOTION_FORMAT),
                depth: target("render-wgpu ray gi depth", DEPTH_FORMAT),
                specular_motion: target("render-wgpu ray gi specular motion", MOTION_FORMAT),
            });
        }
    }
}

/// A buffer of room for the numbers of `rows` light rows.
fn rows_buffer(device: &wgpu::Device, rows: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("render-wgpu ray gi light rows"),
        size: rows.max(1) as u64 * 4,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn scene_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    bound: [wgpu::BindingResource<'_>; 4],
) -> wgpu::BindGroup {
    let mut binding = 0..;
    let entries = bound.map(|resource| wgpu::BindGroupEntry {
        binding: binding.next().expect("endless"),
        resource,
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("render-wgpu ray gi scene"),
        layout,
        entries: &entries,
    })
}

fn storage_entry(binding: u32, read_only: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn texture_entry(binding: u32, stage: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: stage,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn written_entry(binding: u32, format: wgpu::TextureFormat) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format,
            view_dimension: wgpu::TextureViewDimension::D2,
        },
        count: None,
    }
}

/// Group 1 of `ray_gi.wgsl`.
fn view_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let compute = wgpu::ShaderStages::COMPUTE;
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("render-wgpu ray gi view"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: compute,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            texture_entry(1, compute),
            texture_entry(2, compute),
            texture_entry(3, compute),
            written_entry(4, IRRADIANCE_FORMAT),
            written_entry(5, IRRADIANCE_FORMAT),
            written_entry(6, GUIDE_RECORD_FORMAT),
            params_entry(7),
            written_entry(8, ALBEDO_GUIDE_FORMAT),
            written_entry(9, ALBEDO_GUIDE_FORMAT),
            written_entry(10, NORMAL_GUIDE_FORMAT),
            storage_entry(11, true),
        ],
    })
}

fn params_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

/// `resolve_guides`'s group 3 in `ray_gi.wgsl`.
fn resolve_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let compute = wgpu::ShaderStages::COMPUTE;
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("render-wgpu ray gi guides"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: compute,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            texture_entry(2, compute),
            texture_entry(3, compute),
            texture_entry(4, compute),
            written_entry(5, MOTION_FORMAT),
            written_entry(6, DEPTH_FORMAT),
            written_entry(7, MOTION_FORMAT),
            params_entry(8),
        ],
    })
}

/// Group 2 of `ray_gi.wgsl`.
fn scene_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("render-wgpu ray gi scene"),
        entries: &[
            storage_entry(0, false),
            storage_entry(1, true),
            storage_entry(2, true),
            storage_entry(3, true),
        ],
    })
}

/// Group 3 of `ray_gi.wgsl`, which the compaction alone binds.
fn dispatch_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("render-wgpu ray gi dispatch"),
        entries: &[storage_entry(0, false)],
    })
}

/// Group 0 of `ray_gi_composite.wgsl`.
fn composite_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let fragment = wgpu::ShaderStages::FRAGMENT;
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("render-wgpu ray gi composite"),
        entries: &[
            texture_entry(0, fragment),
            texture_entry(1, fragment),
            texture_entry(2, fragment),
            texture_entry(3, fragment),
        ],
    })
}

/// `GiParams` in `ray_gi.wgsl`.
fn params_words(
    view_proj: &Mat4,
    eye: Vec3,
    region: PixelRect,
    state: [u32; 4],
    lights: &LightRows,
) -> [u32; (PARAMS_BYTES / 4) as usize] {
    let mut words = [0u32; (PARAMS_BYTES / 4) as usize];
    let places = crate::ray_shadows::places_from_clip(view_proj, eye);
    words[..16].copy_from_slice(&places.to_cols_array().map(f32::to_bits));
    words[16..32].copy_from_slice(&view_proj.to_cols_array().map(f32::to_bits));
    words[32..35].copy_from_slice(&eye.to_array().map(f32::to_bits));
    words[36..40].copy_from_slice(&[region.x, region.y, region.width, region.height]);
    words[40..44].copy_from_slice(&state);
    words[44..47].copy_from_slice(&lights.ambient.map(f32::to_bits));
    words[48..51].copy_from_slice(&lights.sky.map(f32::to_bits));
    words[52..55].copy_from_slice(&lights.ground.map(f32::to_bits));
    words
}

impl Renderer {
    /// Why global illumination does not draw: the rays' refusal, then Ray
    /// Reconstruction's, which denoises it, then an antialiasing that does
    /// not run it.
    pub(crate) fn ray_gi_refusal(&self) -> Option<SettingRefusal> {
        if let Some((refusal, _)) = crate::ray_scene::refusal(&self.gpu) {
            return Some(refusal);
        }
        if self.ray_gi_without_denoiser {
            return None;
        }
        if !self.options.dlss() {
            return Some(SettingRefusal::NeedsDlss);
        }
        self.upscale
            .ray_reconstruction_refusal()
            .map(|refused| refused.refusal)
            .or_else(|| self.gpu.guides_refusal().map(|_| SettingRefusal::NeedsDlss))
    }

    /// Whether the setting is on and nothing refuses it.
    pub(crate) fn ray_gi_wanted(&self) -> bool {
        self.options.settings.global_illumination == render_model::GlobalIllumination::RayTraced
            && self.ray_gi_refusal().is_none()
    }

    /// Whether this frame's world takes rays' light: where Ray Reconstruction
    /// denoises it, on a single-sample target.
    pub(crate) fn ray_gi_draws(&self, samples: u32) -> bool {
        self.ray_gi.is_some()
            && samples == 1
            && (self.reconstructing || self.ray_gi_without_denoiser)
    }

    /// Ready a world view's light: `region` of a target of `size`, read from
    /// its `surfaces`. Whether it draws.
    pub(crate) fn prepare_ray_gi(
        &mut self,
        size: (u32, u32),
        view_proj: &Mat4,
        eye: Vec3,
        region: PixelRect,
        surfaces: ViewSurfaces<'_>,
    ) -> bool {
        if !self.sun_pass_ready(SlowPass::Paths) {
            return false;
        }
        let Some(mut gi) = self.ray_gi.take() else {
            return false;
        };
        let ViewSurfaces {
            depth,
            guides,
            motion,
        } = surfaces;
        let traceable = self.refresh_ray_trace_group();
        let mut bows = false;
        if traceable {
            self.prepare_ray_glow();
            gi.collect(&self.gpu);
            let mut rows = Vec::new();
            self.world_light_rows(&mut rows);
            let lights = light_rows(&rows, crate::frame::LIGHT_ROW_FLOATS);
            let shadows = (self.ray_shadows.as_ref()).expect("traceable rays have their rows");
            gi.bowed = shadows.bowed();
            bows = shadows.may_bow();
            let glow = &shadows.glow;
            gi.write_sources(&self.gpu, &lights.rows, glow);
            gi.frames = gi.frames.wrapping_add(1);
            let state = [
                gi.frames.wrapping_mul(FRAME_SEED),
                lights.rows.len() as u32,
                u32::from(std::mem::take(&mut gi.reset)),
                glow.count(),
            ];
            let params = params_words(view_proj, eye, region, state, &lights);
            self.gpu
                .queue
                .write_buffer(&gi.params, 0, bytemuck::cast_slice(&params));
            gi.region = region;
            let device = &self.gpu.device;
            gi.targets(device, size);
            let targets = gi.targets.as_ref().expect("made above");
            let view_entry = |binding, view| wgpu::BindGroupEntry {
                binding,
                resource: wgpu::BindingResource::TextureView(view),
            };
            let view_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu ray gi view"),
                layout: &gi.view_layout,
                entries: &[
                    view_entry(0, depth),
                    view_entry(1, guides[0]),
                    view_entry(2, guides[1]),
                    view_entry(3, guides[2]),
                    view_entry(4, &targets.irradiance),
                    view_entry(5, &targets.specular),
                    view_entry(6, &targets.record),
                    wgpu::BindGroupEntry {
                        binding: 7,
                        resource: gi.params.as_entire_binding(),
                    },
                    view_entry(8, &targets.diffuse_guide),
                    view_entry(9, &targets.specular_guide),
                    view_entry(10, &targets.normal_guide),
                    wgpu::BindGroupEntry {
                        binding: 11,
                        resource: self.temporal.previous_models().as_entire_binding(),
                    },
                ],
            });
            let resolve_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu ray gi guides"),
                layout: &gi.resolve_layout,
                entries: &[
                    view_entry(1, depth),
                    view_entry(2, motion),
                    view_entry(3, &targets.record),
                    view_entry(4, guides[2]),
                    view_entry(5, &targets.motion),
                    view_entry(6, &targets.depth),
                    view_entry(7, &targets.specular_motion),
                    wgpu::BindGroupEntry {
                        binding: 8,
                        resource: gi.params.as_entire_binding(),
                    },
                ],
            });
            let composite_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu ray gi composite"),
                layout: &gi.composite_layout,
                entries: &[
                    view_entry(0, guides[0]),
                    view_entry(1, guides[1]),
                    view_entry(2, &targets.irradiance),
                    view_entry(3, &targets.specular),
                ],
            });
            gi.view_group = Some(view_group);
            gi.composite_group = Some(composite_group);
            gi.resolve_group = Some(resolve_group);
        }
        gi.drew = traceable;
        self.ray_gi = Some(gi);
        if bows {
            // As the scene's other slow passes are asked for: a frame is the
            // first to know that something bows.
            self.slow_pass_ready(SlowPass::BowedPaths(false));
            if self.colours_sunlight {
                self.slow_pass_ready(SlowPass::BowedPaths(true));
            }
        }
        traceable
    }
}

struct PathLayouts {
    module: wgpu::ShaderModule,
    plain: wgpu::PipelineLayout,
    compacting: wgpu::PipelineLayout,
}

/// What the light's passes bind, over the frame's group 0 and what rays bind
/// as group 4.
fn path_layouts(
    device: &wgpu::Device,
    shaders: &mut crate::shaders::Shaders,
    frame: &wgpu::BindGroupLayout,
    rays: &wgpu::BindGroupLayout,
    features: Features,
) -> PathLayouts {
    let layout = |dispatch: Option<&wgpu::BindGroupLayout>| {
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu ray gi"),
            bind_group_layouts: &[
                Some(frame),
                Some(&view_layout(device)),
                Some(&scene_layout(device)),
                dispatch,
                Some(rays),
            ],
            immediate_size: 0,
        })
    };
    PathLayouts {
        module: shaders
            .module(device, Entry::RayGi, features)
            .expect("ray-traced global illumination composes"),
        plain: layout(None),
        compacting: layout(Some(&dispatch_layout(device))),
    }
}

fn path_pipeline(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    entry: &str,
) -> wgpu::ComputePipeline {
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("render-wgpu ray gi"),
        layout: Some(layout),
        module,
        entry_point: Some(entry),
        compilation_options: Default::default(),
        cache: None,
    })
}

/// How the paths are made where something bows in the wind: the ray that looks
/// for it costs a calm frame time by being in the shader. Asked for once the
/// scene has something that may bow, not when a wind rises.
pub(crate) fn bowed_work(
    frame: wgpu::BindGroupLayout,
    rays: wgpu::BindGroupLayout,
    features: Features,
) -> SlowWork {
    Box::new(move |device, shaders| {
        let PathLayouts { module, plain, .. } =
            path_layouts(device, shaders, &frame, &rays, features);
        SlowPipelines::Compute(path_pipeline(device, &module, &plain, "trace_pixels_bowed"))
    })
}

/// How the light's passes are made.
pub(crate) fn work(
    frame: wgpu::BindGroupLayout,
    rays: wgpu::BindGroupLayout,
    features: Features,
) -> SlowWork {
    Box::new(move |device, shaders| {
        let PathLayouts {
            module,
            plain,
            compacting,
        } = path_layouts(device, shaders, &frame, &rays, features);
        let resolving = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu ray gi guides"),
            bind_group_layouts: &[None, None, None, Some(&resolve_layout(device))],
            immediate_size: 0,
        });
        let composite_module = shaders
            .module(device, Entry::RayGiComposite, Default::default())
            .expect("the composite composes");
        let composite_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu ray gi composite"),
            bind_group_layouts: &[Some(&composite_layout(device))],
            immediate_size: 0,
        });
        let composite = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("render-wgpu ray gi composite"),
            layout: Some(&composite_layout),
            vertex: wgpu::VertexState {
                module: &composite_module,
                entry_point: Some("vs_composite"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &composite_module,
                entry_point: Some("fs_composite"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::finish::HDR_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::Zero,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let pipeline = |layout, entry| path_pipeline(device, &module, layout, entry);
        // Those that trace take a driver the longest by far.
        std::thread::scope(|scope| {
            let [sample_di, sample_gi, paths] = ["sample_di", "sample_gi", "trace_pixels"]
                .map(|entry| beside(scope, || pipeline(&plain, entry)));
            SlowPipelines::Paths(Box::new(Pipelines {
                decay: pipeline(&plain, "decay_world_cache"),
                compact_block: pipeline(&plain, "compact_world_cache_single_block"),
                compact_blocks: pipeline(&plain, "compact_world_cache_blocks"),
                write_active: pipeline(&compacting, "compact_world_cache_write_active_cells"),
                blend: pipeline(&plain, "blend_new_samples"),
                resolve: pipeline(&resolving, "resolve_guides"),
                composite,
                sample_di: sample_di.take(),
                sample_gi: sample_gi.take(),
                paths: paths.take(),
            }))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambient_and_hemisphere_rows_are_what_a_miss_meets_and_the_others_are_sampled() {
        let mut rows = vec![0.0; 16 * 3];
        rows[..4].copy_from_slice(&[std::f32::consts::PI, 0.0, 0.0, 0.0]);
        rows[16..20].copy_from_slice(&[std::f32::consts::PI * 2.0, 0.0, 0.0, 1.0]);
        rows[28] = std::f32::consts::PI * 4.0;
        rows[32..36].copy_from_slice(&[1.0, 1.0, 1.0, 2.0]);
        let lights = light_rows(&rows, 16);
        assert_eq!(lights.rows, vec![2]);
        assert!((lights.ambient[0] - 1.0).abs() < 1e-5);
        assert!((lights.sky[0] - 2.0).abs() < 1e-5);
        assert!((lights.ground[0] - 4.0).abs() < 1e-5);
    }
}
