//! Volumetric fog (`volumetric_fog.wgsl`): once a world view's solid surfaces
//! are drawn, two compute dispatches light a froxel grid over the view (the
//! medium and the fog volumes, lit by the pass's lights through their
//! shadows, the cloud layer and the sky) and integrate it front to back; a
//! pass of its own then lays the scattered light and transmittance at each
//! sample's distance over them and the background (`fog_pass.wgsl`), after
//! the copies that water and reflections read of them are taken. What blends
//! over them reads the grid at its own distance as it draws
//! (`rusty::fog_reach`). The grid's resolution follows the
//! `volumetric_fog` setting; a device without compute shaders, or a
//! software one, refuses it and draws the analytic fog alone.
//!
//! Temporal filtering: each world view (by camera and viewport) keeps a
//! history grid. Each frame the light pass samples every cell at a jittered
//! point within it (a Halton sequence) and blends it with the cell's centre
//! reprojected into the previous frame's grid, by the quality's weight;
//! the result becomes the next history. A view seen for the first time, a
//! grid or reach that changed, or a camera that jumped resets it: that frame
//! samples cell centres with no history. A reading beside the output's
//! frames (a tool's capture, `FogView::reading`) lights against a matching
//! view's history but keeps nothing; a still (`still.rs`) samples cell centres
//! with no history.
//!
//! While rays trace the sun's shadows (`ray_shadows.rs`), which then has no
//! cascades to read, each cell with fog in it sends one ray toward the sun.
//!
//! Fog regions (`fog_regions.rs`) add to the medium like fog volumes; the
//! light pass reads their cells from the same row buffer as the volumes,
//! after the volume and region rows, and an output frame moves the cells on
//! before it lights them.

use std::collections::BTreeMap;

use render_model::{
    FogFieldDescriptor, FogRegionDescriptor, FogStirrerDescriptor, FogVolumeDescriptor,
    FogVolumeShape, VolumetricFogDescriptor, VolumetricFogQuality,
};

use glam::{Mat4, Vec3};

use crate::camera::CameraMatrices;
use crate::fog_regions::{FogRegions, CELL_BYTES};
use crate::shaders::{Entry, Features, Shaders};
use crate::timing::{GpuPassTiming, PassTimer};
use crate::Gpu;

const PASS: &str = "volumetric-fog";
const LIGHT_WORKGROUP: [u32; 3] = [4, 4, 4];
const INTEGRATE_WORKGROUP: [u32; 3] = [8, 8, 1];
/// `FogParams`: four vectors, the previous frame's view-projection, its eye
/// and the temporal row.
const PARAMS_BYTES: u64 = 64 + 64 + 16 + 16;
/// The share of a cell's new sample blended into its history each frame, by
/// quality: High remembers longer for smoother shafts.
const TEMPORAL_WEIGHT_LOW: f32 = 0.25;
const TEMPORAL_WEIGHT_HIGH: f32 = 0.1;
/// A camera that moves farther than this share of the grid's reach in one
/// frame has cut: its history is dropped.
const CUT_SHARE: f32 = 0.1;
/// Jitter positions cycle through this many Halton points.
const JITTER_PERIOD: u32 = 16;
/// A view's history unused for this many fogged views is dropped.
const HISTORY_KEPT: u64 = 240;
/// `FogVolume`, and `FogRegion`: six vectors.
const ROW_BYTES: u64 = 96;
/// The volume rows, then the region rows; the regions' cells follow (a
/// multiple of 256 bytes, so the cells bind at that offset).
const REGION_ROWS_BYTE: u64 = ROW_BYTES * FogVolumeDescriptor::MAX_VOLUMES as u64;
const FIRST_CELL_BYTE: u64 =
    ROW_BYTES * (FogVolumeDescriptor::MAX_VOLUMES + FogRegionDescriptor::MAX_REGIONS) as u64;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// Cells across, down and deep at a quality.
pub(crate) fn grid(quality: VolumetricFogQuality) -> Option<[u32; 3]> {
    match quality {
        VolumetricFogQuality::Off => None,
        VolumetricFogQuality::Low => Some([96, 54, 48]),
        VolumetricFogQuality::High => Some([160, 90, 64]),
    }
}

/// The world view a fog grid is lit for: its camera and viewport name its
/// temporal history.
pub(crate) struct FogView<'a> {
    pub camera: Option<&'a str>,
    pub viewport: [u32; 4],
    pub matrices: &'a CameraMatrices,
    /// A reading (`Renderer::reading`): it reads the view's history and
    /// leaves it as it was.
    pub reading: bool,
    /// A still (`still.rs`): it takes nothing from the history.
    pub still: bool,
}

/// The scene's fog: its medium, fog volumes, fog regions and the stirrers
/// moving them.
pub(crate) struct FogScene<'a> {
    pub medium: &'a VolumetricFogDescriptor,
    pub volumes: &'a BTreeMap<u32, FogVolumeDescriptor>,
    pub regions: &'a BTreeMap<u32, FogRegionDescriptor>,
    pub fields: &'a BTreeMap<u32, FogFieldDescriptor>,
    pub stirrers: &'a BTreeMap<u32, FogStirrerDescriptor>,
}

impl<'a> FogScene<'a> {
    pub fn of(environment: &'a render_model::SceneEnvironment) -> Self {
        Self {
            medium: &environment.volumetric_fog,
            volumes: &environment.fog_volumes,
            regions: &environment.fog_regions,
            fields: &environment.fog_fields,
            stirrers: &environment.fog_stirrers,
        }
    }
}

/// `fog_pass.wgsl` `TURNS`.
pub(crate) const PASS_TURNS: u32 = 3;

/// The view `VolumetricFog::lay` lays its fog over.
pub(crate) struct LaidView<'a> {
    pub color: &'a wgpu::TextureView,
    pub samples: u32,
    pub area: crate::frame::PixelRect,
    /// The view's frame, and its depth as a texture (`bind_scene_depth`).
    pub frame: &'a wgpu::BindGroup,
    pub frame_layout: &'a wgpu::BindGroupLayout,
    pub depth: &'a wgpu::BindGroup,
    pub depth_layout: &'a wgpu::BindGroupLayout,
}

/// The volumetric fog the last world view drew, for diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumetricFogReadout {
    /// Why this device does not draw it; `None` while it can.
    pub refused: Option<String>,
    /// The grid the last view lit, or `None` when it drew none.
    pub grid: Option<[u32; 3]>,
    /// The fog volumes it took.
    pub volumes: u32,
    /// The fog regions it took, their cells together, and the stirrers
    /// moving them.
    pub regions: u32,
    pub region_cells: u32,
    pub stirrers: u32,
    /// The regions among them resting at a field, and the fields uploaded
    /// since the renderer was made.
    pub fields: u32,
    pub field_uploads: u64,
}

/// A grid's views keep its textures.
struct Grid {
    size: [u32; 3],
    scatter: wgpu::Texture,
    scatter_view: wgpu::TextureView,
    integrated_view: wgpu::TextureView,
    integrate_group: wgpu::BindGroup,
}

/// One view's temporal history: last frame's filtered grid and where its
/// camera stood.
struct History {
    camera: Option<String>,
    viewport: [u32; 4],
    size: [u32; 3],
    reach: f32,
    texture: wgpu::Texture,
    light_group: wgpu::BindGroup,
    view_proj: Mat4,
    eye: Vec3,
    /// Frames accumulated since the last reset (0: none yet).
    frames: u32,
    used: u64,
}

/// The `n`th point of the Halton sequence in `base`, in [0, 1): the fog's
/// froxel offsets, and the primary views' jitter (`motion.rs`).
pub(crate) fn halton(mut n: u32, base: u32) -> f32 {
    let (mut result, mut fraction) = (0.0, 1.0);
    while n > 0 {
        fraction /= base as f32;
        result += fraction * (n % base) as f32;
        n /= base;
    }
    result
}

pub(crate) struct VolumetricFog {
    pipelines: Option<(wgpu::ComputePipeline, wgpu::ComputePipeline)>,
    /// The light pass that sends a ray from each cell with fog toward the sun
    /// whose shadows rays trace; made for the first frame that has both.
    traced_light: Option<wgpu::ComputePipeline>,
    refused: Option<String>,
    light_layout: wgpu::BindGroupLayout,
    integrate_layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    /// The volume and region rows, then the regions' cells: as many as
    /// `cell_capacity`.
    rows: wgpu::Buffer,
    cell_capacity: u64,
    regions: FogRegions,
    grid: Option<Grid>,
    histories: Vec<History>,
    /// Fogged views drawn, for dropping unused histories.
    views_drawn: u64,
    /// What a frame binds until a view draws fog.
    clear: wgpu::TextureView,
    sampler: wgpu::Sampler,
    /// `fog_pass.wgsl`, and its pipelines by the world's samples.
    pass_shader: wgpu::ShaderModule,
    passes: Vec<(u32, wgpu::RenderPipeline)>,
    timer: Option<PassTimer>,
    /// The pass that lays it over the view.
    lay_timer: Option<PassTimer>,
    last_grid: Option<[u32; 3]>,
    last_volumes: u32,
    last_regions: (u32, u32, u32),
}

fn rows_buffer(device: &wgpu::Device, cells: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("render-wgpu fog rows"),
        size: FIRST_CELL_BYTE + cells * CELL_BYTES,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

fn texture_3d(
    device: &wgpu::Device,
    label: &str,
    size: [u32; 3],
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: size[2],
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: FORMAT,
        usage,
        view_formats: &[],
    })
}

fn pipeline(
    device: &wgpu::Device,
    label: &str,
    module: &wgpu::ShaderModule,
    entry_point: &str,
    groups: &[Option<&wgpu::BindGroupLayout>],
) -> wgpu::ComputePipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: groups,
        immediate_size: 0,
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        module,
        entry_point: Some(entry_point),
        compilation_options: Default::default(),
        cache: None,
    })
}

impl VolumetricFog {
    /// `shader` lights and integrates the grid, `pass_shader` lays it over
    /// the world; `region_shader` moves the fog regions' cells.
    pub fn new(
        gpu: &Gpu,
        [shader, pass_shader, region_shader]: [wgpu::ShaderModule; 3],
        frame_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let device = &gpu.device;
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty,
            count: None,
        };
        let uniform = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let storage_texture = wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: FORMAT,
            view_dimension: wgpu::TextureViewDimension::D3,
        };
        let light_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu volumetric fog light"),
            entries: &[
                entry(0, uniform),
                entry(
                    1,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
                entry(2, storage_texture),
                entry(
                    5,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                ),
                entry(
                    6,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
            ],
        });
        let integrate_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu volumetric fog integrate"),
            entries: &[
                entry(0, uniform),
                entry(
                    3,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                ),
                entry(4, storage_texture),
            ],
        });
        let refused = if gpu.is_software() {
            Some("a software adapter draws the analytic fog alone".to_owned())
        } else {
            gpu.compute_refusal(LIGHT_WORKGROUP, 0)
                .or_else(|| gpu.compute_refusal(INTEGRATE_WORKGROUP, 0))
        };
        let pipelines = refused.is_none().then(|| {
            let pipeline = |label, frame, layout, entry_point| {
                pipeline(device, label, &shader, entry_point, &[frame, Some(layout)])
            };
            (
                pipeline(
                    "render-wgpu volumetric fog light",
                    Some(frame_layout),
                    &light_layout,
                    "cs_light",
                ),
                pipeline(
                    "render-wgpu volumetric fog integrate",
                    // The frame binds the grid this writes.
                    None,
                    &integrate_layout,
                    "cs_integrate",
                ),
            )
        });
        let clear_texture = texture_3d(
            device,
            "render-wgpu volumetric fog clear",
            [1, 1, 1],
            wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let regions = FogRegions::new(gpu, region_shader, refused.is_some());
        let buffer = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        Self {
            pipelines,
            traced_light: None,
            refused,
            light_layout,
            integrate_layout,
            params: buffer(
                "render-wgpu volumetric fog params",
                PARAMS_BYTES,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
            rows: rows_buffer(device, 0),
            cell_capacity: 0,
            regions,
            grid: None,
            histories: Vec::new(),
            views_drawn: 0,
            clear: clear_texture.create_view(&wgpu::TextureViewDescriptor::default()),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("render-wgpu volumetric fog"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                address_mode_w: wgpu::AddressMode::ClampToEdge,
                ..Default::default()
            }),
            pass_shader,
            passes: Vec::new(),
            timer: PassTimer::new(gpu, PASS),
            lay_timer: PassTimer::new(gpu, PASS),
            last_grid: None,
            last_volumes: 0,
            last_regions: (0, 0, 0),
        }
    }

    /// Make the light pass that traces, `rays` the layout of what it binds as
    /// group 4 (`ray_shadows.rs`).
    pub fn ready_rays(
        &mut self,
        gpu: &Gpu,
        shaders: &mut Shaders,
        frame: &wgpu::BindGroupLayout,
        rays: &wgpu::BindGroupLayout,
    ) {
        if self.traced_light.is_some() || self.pipelines.is_none() {
            return;
        }
        let module = shaders
            .module(&gpu.device, Entry::VolumetricFog, Features::RAY_TRACE)
            .expect("the fog's rays compose");
        let groups = [
            Some(frame),
            Some(&self.light_layout),
            None,
            None,
            Some(rays),
        ];
        self.traced_light = Some(pipeline(
            &gpu.device,
            "render-wgpu volumetric fog light traced",
            &module,
            "cs_light",
            &groups,
        ));
    }

    pub fn refused(&self) -> Option<&str> {
        self.refused.as_deref()
    }

    /// Make the grid that views at `quality` light. Whether the frame has
    /// another to bind ([`Self::frame_view`]).
    pub fn prepare(&mut self, gpu: &Gpu, quality: VolumetricFogQuality) -> bool {
        let Some(size) = grid(quality) else {
            return false;
        };
        if self.grid.as_ref().is_none_or(|grid| grid.size != size) {
            // The histories bind the old grid's scatter texture.
            self.histories.clear();
            let device = &gpu.device;
            let usage = wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING;
            let scatter = texture_3d(
                device,
                "render-wgpu volumetric fog scatter",
                size,
                usage | wgpu::TextureUsages::COPY_SRC,
            );
            let integrated =
                texture_3d(device, "render-wgpu volumetric fog integrated", size, usage);
            let scatter_view = scatter.create_view(&wgpu::TextureViewDescriptor::default());
            let integrated_view = integrated.create_view(&wgpu::TextureViewDescriptor::default());
            let integrate_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("render-wgpu volumetric fog integrate"),
                layout: &self.integrate_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.params.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(&scatter_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(&integrated_view),
                    },
                ],
            });
            self.grid = Some(Grid {
                size,
                scatter,
                scatter_view,
                integrated_view,
                integrate_group,
            });
            return true;
        }
        false
    }

    /// The history of the view drawn by `camera` in `viewport`, made (empty)
    /// if new, and the frames it holds to reproject: none after a new grid
    /// or reach, a camera that jumped, or for a `still`. A `reading` leaves it
    /// as it was.
    #[allow(clippy::too_many_arguments)]
    fn history_for(
        &mut self,
        gpu: &Gpu,
        camera: Option<&str>,
        viewport: [u32; 4],
        size: [u32; 3],
        reach: f32,
        eye: Vec3,
        (reading, still): (bool, bool),
    ) -> (usize, u32) {
        self.views_drawn += 1;
        let drawn = self.views_drawn;
        self.histories
            .retain(|history| drawn - history.used <= HISTORY_KEPT);
        let found = self.histories.iter().position(|history| {
            history.camera.as_deref() == camera && history.viewport == viewport
        });
        let index = match found {
            Some(index) if self.histories[index].size == size => index,
            other => {
                if let Some(index) = other {
                    self.histories.remove(index);
                }
                let device = &gpu.device;
                let texture = texture_3d(
                    device,
                    "render-wgpu volumetric fog history",
                    size,
                    wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                );
                let history_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                let grid = self.grid.as_ref().expect("the grid is made first");
                let light_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("render-wgpu volumetric fog light"),
                    layout: &self.light_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: self.params.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: self.rows.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(&grid.scatter_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 5,
                            resource: wgpu::BindingResource::TextureView(&history_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 6,
                            resource: wgpu::BindingResource::Sampler(&self.sampler),
                        },
                    ],
                });
                self.histories.push(History {
                    camera: camera.map(str::to_owned),
                    viewport,
                    size,
                    reach,
                    texture,
                    light_group,
                    view_proj: Mat4::IDENTITY,
                    eye,
                    frames: 0,
                    used: drawn,
                });
                self.histories.len() - 1
            }
        };
        let history = &mut self.histories[index];
        history.used = drawn;
        let cut = still || history.reach != reach || history.eye.distance(eye) > reach * CUT_SHARE;
        let frames = if cut { 0 } else { history.frames };
        if !reading {
            history.frames = frames;
            history.reach = reach;
        }
        (index, frames)
    }

    /// Whether a view would draw fog at `quality` with this scene's fog:
    /// the device takes it and there is fog to light.
    pub fn would_draw(&self, quality: VolumetricFogQuality, scene: &FogScene<'_>) -> bool {
        grid(quality).is_some()
            && self.pipelines.is_some()
            && (scene.medium.density > 0.0
                || !scene.volumes.is_empty()
                || (!scene.regions.is_empty() && self.regions.available()))
    }

    /// Lays the scene's regions out in the row buffer, growing it (and
    /// starting the histories, which bind it, over) when they need more
    /// cells than it holds; returns their rows.
    fn lay_out_regions(
        &mut self,
        gpu: &Gpu,
        regions: &BTreeMap<u32, FogRegionDescriptor>,
        fields: &BTreeMap<u32, FogFieldDescriptor>,
    ) -> Vec<[f32; 24]> {
        if !self.regions.available() {
            return Vec::new();
        }
        let placed = crate::fog_regions::lay_out(regions);
        if placed.is_empty() {
            self.regions.clear();
            return Vec::new();
        }
        let cells: u64 = placed
            .iter()
            .map(|placed| u64::from(placed.cells.iter().product::<u32>()))
            .sum();
        let grown = cells > self.cell_capacity;
        if grown {
            // Room for the scene's limit at once past a first small region,
            // so growing happens at most twice.
            self.cell_capacity = if self.cell_capacity == 0 {
                cells
            } else {
                u64::from(FogRegionDescriptor::MAX_SCENE_CELLS)
            };
            self.rows = rows_buffer(&gpu.device, self.cell_capacity);
            self.histories.clear();
        }
        self.regions.lay_out(
            gpu,
            &self.rows,
            grown,
            FIRST_CELL_BYTE,
            self.cell_capacity,
            placed,
            fields,
        );
        self.regions
            .placed()
            .iter()
            .map(|placed| {
                let region = &placed.region;
                let [cx, cy, cz] = region.center;
                let [hx, hy, hz] = region.half_extents;
                let [ar, ag, ab] = region.albedo;
                let [er, eg, eb] = region.emission;
                let [vx, vy, vz] = region.current;
                let [nx, ny, nz] = placed.cells.map(|n| n as f32);
                [
                    cx,
                    cy,
                    cz,
                    region.yaw_degrees.to_radians(),
                    hx,
                    hy,
                    hz,
                    placed.first as f32,
                    region.density,
                    region.edge,
                    region.noise_scale,
                    region.noise_strength,
                    ar,
                    ag,
                    ab,
                    nx,
                    er,
                    eg,
                    eb,
                    ny,
                    vx,
                    vy,
                    vz,
                    nz,
                ]
            })
            .collect()
    }

    /// A world view draws no fog.
    pub fn skipped(&mut self) {
        self.last_grid = None;
        self.last_volumes = 0;
        self.last_regions = (0, 0, 0);
    }

    /// Lights and integrates the fog of a world view that draws some
    /// (`would_draw`) into the grid made for it (`prepare`), with the view's
    /// frame bind group; `lay` then lays it over the view.
    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        frame_group: &wgpu::BindGroup,
        rays: Option<&wgpu::BindGroup>,
        view: FogView<'_>,
        quality: VolumetricFogQuality,
        scene: FogScene<'_>,
        time_seconds: f64,
    ) {
        let size = self.grid.as_ref().expect("the view prepared it").size;
        let medium = scene.medium;
        let rows: Vec<[f32; 24]> = scene
            .volumes
            .values()
            .take(FogVolumeDescriptor::MAX_VOLUMES)
            .map(|volume| {
                let [cx, cy, cz] = volume.center;
                let [hx, hy, hz] = volume.half_extents;
                let [ar, ag, ab] = volume.albedo;
                let [er, eg, eb] = volume.emission;
                let [vx, vy, vz] = volume.noise_velocity;
                let shape = match volume.shape {
                    FogVolumeShape::Box => 0.0,
                    FogVolumeShape::Ellipsoid => 1.0,
                };
                [
                    cx,
                    cy,
                    cz,
                    shape,
                    hx,
                    hy,
                    hz,
                    volume.yaw_degrees.to_radians(),
                    volume.density,
                    volume.edge,
                    volume.noise_scale,
                    volume.noise_strength,
                    ar,
                    ag,
                    ab,
                    0.0,
                    er,
                    eg,
                    eb,
                    0.0,
                    vx,
                    vy,
                    vz,
                    0.0,
                ]
            })
            .collect();
        let region_rows = self.lay_out_regions(gpu, scene.regions, scene.fields);
        for timer in [&mut self.timer, &mut self.lay_timer].into_iter().flatten() {
            timer.collect(gpu);
        }
        let (light, integrate) = self.pipelines.as_ref().expect("fog this device draws");
        let rays = rays.zip(self.traced_light.as_ref());
        let light = rays.map_or(light, |(_, traced)| traced).clone();
        let (rays, integrate) = (rays.map(|(rays, _)| rays), integrate.clone());
        let (index, frames) = self.history_for(
            gpu,
            view.camera,
            view.viewport,
            size,
            medium.distance,
            view.matrices.eye,
            (view.reading, view.still),
        );
        // The temporal row: the history's weight (0: none to reproject) and
        // the frame's jitter within each cell (the centre without history).
        let history = &self.histories[index];
        let (weight, jitter) = if frames == 0 {
            (0.0, [0.5; 3])
        } else {
            let point = frames % JITTER_PERIOD + 1;
            let weight = match quality {
                VolumetricFogQuality::High => TEMPORAL_WEIGHT_HIGH,
                _ => TEMPORAL_WEIGHT_LOW,
            };
            (
                weight,
                [halton(point, 2), halton(point, 3), halton(point, 5)],
            )
        };
        let mut params = [0u32; (PARAMS_BYTES / 4) as usize];
        params[..4].copy_from_slice(&[size[0], size[1], size[2], rows.len() as u32]);
        let floats = [
            medium.density,
            medium.base_height,
            medium.falloff_height,
            medium.distance,
            medium.albedo[0],
            medium.albedo[1],
            medium.albedo[2],
            medium.anisotropy,
            medium.ambient,
            // Presentation time wraps hourly, so noise keeps its precision.
            (time_seconds % 3600.0) as f32,
            region_rows.len() as f32,
            0.0,
        ];
        let temporal = history
            .view_proj
            .to_cols_array()
            .into_iter()
            .chain([history.eye.x, history.eye.y, history.eye.z, 0.0])
            .chain([weight, jitter[0], jitter[1], jitter[2]]);
        for (slot, value) in params[4..]
            .iter_mut()
            .zip(floats.into_iter().chain(temporal))
        {
            *slot = value.to_bits();
        }
        gpu.queue
            .write_buffer(&self.params, 0, bytemuck::cast_slice(&params));
        if !rows.is_empty() {
            gpu.queue
                .write_buffer(&self.rows, 0, bytemuck::cast_slice(&rows));
        }
        if !region_rows.is_empty() {
            gpu.queue.write_buffer(
                &self.rows,
                REGION_ROWS_BYTE,
                bytemuck::cast_slice(&region_rows),
            );
            // An output frame moves the cells on before lighting them; a
            // reading draws them as they are.
            if !view.reading {
                self.regions.step(
                    gpu,
                    encoder,
                    &self.rows,
                    scene.stirrers.values(),
                    time_seconds,
                    true,
                );
            }
        }
        let light_group = self.histories[index].light_group.clone();
        let grid = self.grid.as_ref().expect("made above");
        let integrate_group = grid.integrate_group.clone();
        {
            let writes = self
                .timer
                .as_ref()
                .and_then(|timer| timer.compute_writes_between(true, false));
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("render-wgpu volumetric fog light"),
                timestamp_writes: writes,
            });
            pass.set_bind_group(0, frame_group, &[]);
            pass.set_pipeline(&light);
            pass.set_bind_group(1, &light_group, &[]);
            if let Some(rays) = rays {
                pass.set_bind_group(4, rays, &[]);
            }
            pass.dispatch_workgroups(
                size[0].div_ceil(LIGHT_WORKGROUP[0]),
                size[1].div_ceil(LIGHT_WORKGROUP[1]),
                size[2].div_ceil(LIGHT_WORKGROUP[2]),
            );
        }
        // This frame's filtered grid is the view's next history, unless it
        // is a reading's.
        if !view.reading {
            encoder.copy_texture_to_texture(
                grid.scatter.as_image_copy(),
                self.histories[index].texture.as_image_copy(),
                wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: size[2],
                },
            );
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("render-wgpu volumetric fog integrate"),
                timestamp_writes: self
                    .timer
                    .as_ref()
                    .and_then(|timer| timer.compute_writes_between(false, true)),
            });
            pass.set_pipeline(&integrate);
            pass.set_bind_group(1, &integrate_group, &[]);
            pass.dispatch_workgroups(
                size[0].div_ceil(INTEGRATE_WORKGROUP[0]),
                size[1].div_ceil(INTEGRATE_WORKGROUP[1]),
                1,
            );
        }
        if let Some(timer) = &mut self.timer {
            timer.resolve(encoder);
        }
        if !view.reading {
            let history = &mut self.histories[index];
            history.view_proj = view.matrices.view_proj;
            history.eye = view.matrices.eye;
            history.frames = history.frames.saturating_add(1);
        }
        self.last_grid = Some(size);
        self.last_volumes = rows.len() as u32;
        self.last_regions = (
            region_rows.len() as u32,
            self.regions
                .placed()
                .iter()
                .map(|placed| placed.cells.iter().product::<u32>())
                .sum(),
            if region_rows.is_empty() {
                0
            } else {
                scene.stirrers.len().min(FogStirrerDescriptor::MAX_STIRRERS) as u32
            },
        );
    }

    /// Lay the fog [`Self::encode`] integrated over the solid surfaces and the
    /// background of a view's linear HDR `color`, by its depth.
    pub fn lay(&mut self, gpu: &Gpu, encoder: &mut wgpu::CommandEncoder, view: LaidView<'_>) {
        let index = match (self.passes.iter()).position(|(samples, _)| *samples == view.samples) {
            Some(index) => index,
            None => {
                let pipeline = self.pass_pipeline(gpu, &view);
                self.passes.push((view.samples, pipeline));
                self.passes.len() - 1
            }
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("render-wgpu volumetric fog"),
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
            timestamp_writes: self.lay_timer.as_ref().and_then(PassTimer::render_writes),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        view.area.set_on(&mut pass);
        pass.set_pipeline(&self.passes[index].1);
        pass.set_bind_group(0, view.frame, &[]);
        pass.set_bind_group(2, view.depth, &[]);
        let turns = if view.samples > 1 { PASS_TURNS } else { 1 };
        pass.draw(0..3, 0..turns);
        drop(pass);
        if let Some(timer) = &mut self.lay_timer {
            timer.resolve(encoder);
        }
    }

    fn pass_pipeline(&self, gpu: &Gpu, view: &LaidView<'_>) -> wgpu::RenderPipeline {
        let label = Some("render-wgpu volumetric fog");
        let layout = gpu
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label,
                bind_group_layouts: &[Some(view.frame_layout), None, Some(view.depth_layout)],
                immediate_size: 0,
            });
        gpu.device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label,
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &self.pass_shader,
                    entry_point: Some("vs_fog"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState {
                    count: view.samples,
                    ..Default::default()
                },
                fragment: Some(wgpu::FragmentState {
                    module: &self.pass_shader,
                    entry_point: Some(if view.samples > 1 {
                        "fs_fog_multisampled"
                    } else {
                        "fs_fog"
                    }),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: crate::finish::HDR_FORMAT,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
    }

    /// What the frame binds for its views' passes to read their fog from.
    pub fn frame_view(&self) -> &wgpu::TextureView {
        (self.grid.as_ref()).map_or(&self.clear, |grid| &grid.integrated_view)
    }

    /// The grid's depth in cells at a quality.
    pub fn slices(quality: VolumetricFogQuality) -> u32 {
        grid(quality).map_or(0, |[_, _, slices]| slices)
    }

    /// After the frame that drew fog is submitted.
    pub fn submitted(&mut self) {
        for timer in [&mut self.timer, &mut self.lay_timer].into_iter().flatten() {
            timer.submitted();
        }
        self.regions.submitted();
    }

    /// The fog regions' cells as the GPU holds them now
    /// ([`crate::Renderer::read_fog_field`]).
    pub fn read_field(&self, gpu: &Gpu) -> crate::FogField {
        self.regions.read(gpu, &self.rows)
    }

    /// Starts the regions `field` fits from its cells when they are next
    /// laid out.
    pub fn seed_field(&mut self, field: crate::FogField) {
        self.regions.seed(field);
    }

    /// The light and integrate passes' with that over the world, and the fog
    /// regions' step.
    pub fn timings(&self) -> [GpuPassTiming; 2] {
        [
            self.timer.as_ref().map_or_else(
                || crate::timing::untimed(PASS),
                |timer| timer.readout_with(self.lay_timer.iter()),
            ),
            self.regions.timing(),
        ]
    }

    pub fn readout(&self) -> VolumetricFogReadout {
        VolumetricFogReadout {
            refused: self.refused.clone(),
            grid: self.last_grid,
            volumes: self.last_volumes,
            regions: self.last_regions.0,
            region_cells: self.last_regions.1,
            stirrers: self.last_regions.2,
            fields: self.regions.fields().0,
            field_uploads: self.regions.fields().1,
        }
    }
}
