//! The volumetric clouds (`cloudscape.wgsl`): what the sky's march, the
//! light inside the clouds and their shade on the ground read alike.
//!
//! - **The weather map** says how much cloud stands where, of what kind and
//!   how high: two levels about the camera (`WEATHER_SIDES`), made anew each
//!   frame from the layer and its regions.
//! - **The noise** the layer's clouds are cut from, and **the storms**, each
//!   cumulonimbus region a volume of its own (`storms.rs`), are made on the
//!   GPU once, when they are first wanted.
//! - **The light**: for every place among the clouds, how much cloud lies
//!   toward the sun, the sky and the moons. A volume of three levels made a
//!   share a frame; the views cross over from the last to the next, so a
//!   turning sun never steps.
//! - **The shade**: the same toward the lights that shine on the ground, on
//!   a map every surface reads (`clouds.wgsl` `cloud_shade_at`), made a
//!   share a frame.
//!
//! All of it is placed in the world and belongs to no view: a frame makes it
//! about its first world view and every other view, reading and capture
//! reads the same. Each view then marches and gathers its own picture
//! (`views.rs`), and adds the lights within the clouds to it (`lamps.rs`).

mod lamps;
mod storms;
mod views;

use glam::{Vec2, Vec3};
use render_model::{
    CloudKind, CloudRegionDescriptor, CloudsDescriptor, VolumetricCloudsQuality, WeatherCells,
    WeatherReach,
};
use render_shaders::{Entry, Features};

use crate::frame::{layer_thickness, region_thickness, CLOUD_REGION_BYTES};
use crate::pipelines::{standard, Layouts};
use crate::timing::{GpuPassTiming, PassTimer};
use crate::Gpu;
pub(crate) use lamps::{lit, rows as lamp_rows, LampPipelines, Lit, LAMP_BYTES};
use storms::Storms;
pub(crate) use views::{CloudFrame, CloudViews, FrontView, LampFrames, ViewLayouts};

/// What the readout calls the work done ahead of the views.
pub(crate) const PASS: &str = "cloudscape";

const NOISE_CELLS: u32 = 128;
const DETAIL_CELLS: u32 = 64;
const WEATHER_CELLS: u32 = 256;
/// `cloudscape.wgsl` `BLOCK`.
const BLOCK: u32 = 8;
/// How far each level of the weather map reaches, metres.
const WEATHER_SIDES: [f32; 2] = [96_000.0, 409_600.0];
const LIGHT_CELLS: u32 = 128;
const LIGHT_SLICES: u32 = 32;
const LIGHT_LEVELS: u32 = 3;
const LIGHT_SIDES: [f32; 3] = [16_000.0, 64_000.0, 256_000.0];
/// The frames one light volume is made over.
const LIGHT_FRAMES: u32 = 16;
const SHADE_CELLS: u32 = 320;
const SHADE_SIDES: [f32; 2] = [16_000.0, 128_000.0];
const SHADE_LEVELS: u32 = 2;
/// The frames one shade map is made over.
const SHADE_FRAMES: u32 = 8;
/// An eye that moved this far since the light was begun has jumped, metres.
const JUMP: f32 = 6_000.0;

/// `CloudGround` (`types.wgsl`): the regions' rows, the maps' places, the
/// lights, the start, the lights within the clouds, then two shade maps, one
/// drawn while the other is made, and the weather over the land.
const GROUND_MAPS: u64 = CLOUD_REGION_BYTES * CloudRegionDescriptor::MAX_REGIONS as u64;
pub(crate) const GROUND_LAMPS: u64 = GROUND_MAPS + 5 * 16;
const GROUND_SHADE: u64 = GROUND_LAMPS + LAMP_BYTES;
const SHADE_WORDS: u32 = SHADE_CELLS * SHADE_CELLS * SHADE_LEVELS;
/// The words of the shade maps, which the weather map's follow.
pub(crate) const GROUND_LAND: u32 = 2 * SHADE_WORDS;
pub(crate) const GROUND_LAND_AT: u64 = GROUND_SHADE + 4 * GROUND_LAND as u64;
pub(crate) const GROUND_BYTES: u64 = GROUND_LAND_AT + 4 * WeatherCells::WORDS as u64;
/// The same without the maps, until volumetric clouds or a weather map are
/// drawn.
pub(crate) const GROUND_BYTES_FLAT: u64 = GROUND_SHADE + 16;

/// The planet's radius, metres: clouds sink behind the horizon over it.
const PLANET: f32 = 6_371_000.0;
/// The size of the layer's noise, and of the billows on its rims, in the
/// layer's `scale`s: one cloud is about `scale` across.
const SHAPE_TILE: f32 = 6.5;
const DETAIL_TILE: f32 = 1.3;
/// Extinction per metre of full cloud.
const EXTINCTION: f32 = 0.028;
/// The layer's edge sharpness and detail erosion where it leaves them 0.
const EDGE_SHARPNESS: f32 = 3.0;
const DETAIL_EROSION: f32 = 0.55;
/// How far a cloud's top leans down the wind, a metre a metre.
const SHEAR: f32 = 0.35;
/// How far the march goes and how far off a cloud is lost in the haze.
const REACH: f32 = 160_000.0;
const HAZE: f32 = 52_000.0;
/// How high the wisps are, metres.
const WISPS: f32 = 9_500.0;

/// The march's steps, its shortest step, its steps' growth with distance and
/// the taps each sample takes toward the light.
fn march_of(quality: VolumetricCloudsQuality) -> [f32; 4] {
    match quality {
        VolumetricCloudsQuality::High => [144.0, 42.0, 0.011, 2.0],
        _ => [72.0, 85.0, 0.021, 1.0],
    }
}

/// The sky a frame's clouds are made for.
#[derive(Clone, PartialEq)]
pub(crate) struct Sky {
    pub layer: CloudsDescriptor,
    pub regions: Vec<(u32, CloudRegionDescriptor)>,
    pub quality: VolumetricCloudsQuality,
    pub time: f64,
    /// Toward the sky's sun, while it shines, and the moons' light.
    pub sun: Option<Vec3>,
    pub moon: Option<Vec3>,
    /// Toward the brightest two directional lights.
    pub lights: [Option<Vec3>; 2],
    /// The wind over the ground, unit length.
    pub wind: Vec2,
    /// The weather over the land: its rows (`cloudscape.wgsl` `land`) and
    /// what its cells hold at the most.
    pub land: Option<([[f32; 4]; 3], WeatherReach)>,
}

/// The heights the clouds are looked for between go by so many metres where
/// the weather map says them: the light is made anew when they change.
const LAND_STEP: f32 = 500.0;

/// Where a region stands at `time` (world x, z).
pub(crate) fn centre(region: &CloudRegionDescriptor, time: f64) -> Vec2 {
    let [x, z] = region.center_at(time);
    Vec2::new(x as f32, z as f32)
}

impl Sky {
    fn drifted(&self) -> [f64; 3] {
        drifted(&self.layer, self.time)
    }
}

/// Why the device holds no weather over the land.
pub(crate) fn land_refusal(gpu: &Gpu) -> Option<String> {
    let most = gpu.device.limits().max_storage_buffer_binding_size;
    (most < GROUND_BYTES)
        .then(|| format!("the device binds {most} bytes at the most, of {GROUND_BYTES}"))
}

/// How far a layer's clouds have drifted by `time`, and how high the world's
/// zero they stand over is in the scene (x, y, z).
pub(crate) fn drifted(layer: &CloudsDescriptor, time: f64) -> [f64; 3] {
    let [x, z] = layer.drifted_at(time);
    [x, f64::from(layer.ground), z]
}

/// How far clouds that had drifted `before` metres have drifted since: past
/// a changed wind, and with a scene whose origin moved, which moves them
/// with what is drawn of them.
fn drifted_since(now: [f64; 3], before: [f64; 3]) -> Vec3 {
    Vec3::from([0, 1, 2].map(|axis| (now[axis] - before[axis]) as f32))
}

/// A map or volume placed in the world, while it is made and drawn.
#[derive(Clone, Copy)]
struct Placed<const LEVELS: usize> {
    corners: [Vec2; LEVELS],
    /// How far the clouds had drifted then.
    drifted: [f64; 3],
}

impl<const LEVELS: usize> Default for Placed<LEVELS> {
    fn default() -> Self {
        Self {
            corners: [Vec2::ZERO; LEVELS],
            drifted: [0.0; 3],
        }
    }
}

impl<const LEVELS: usize> Placed<LEVELS> {
    /// About `eye`, on whole cells so a moving camera reads the same cells.
    fn about(eye: Vec3, sides: [f32; LEVELS], cells: u32, drifted: [f64; 3]) -> Self {
        Self {
            corners: sides.map(|side| {
                let cell = side / cells as f32;
                ((Vec2::new(eye.x, eye.z) - side * 0.5) / cell).floor() * cell
            }),
            drifted,
        }
    }

    /// Its rows now: what it holds has drifted with the layer since.
    fn rows(&self, sides: [f32; LEVELS], cells: u32, drifted: [f64; 3]) -> [[f32; 4]; LEVELS] {
        let gone = drifted_since(drifted, self.drifted);
        std::array::from_fn(|level| {
            let corner = self.corners[level] + Vec2::new(gone.x, gone.z);
            [corner.x, corner.y, sides[level], cells as f32]
        })
    }
}

struct Layers {
    /// What makes the weather map reads: the uniform, samplers and noise.
    early: wgpu::BindGroupLayout,
    weather: wgpu::BindGroupLayout,
    /// The weather map alone, which its blocks are made from.
    mapped: wgpu::BindGroupLayout,
    blocks: wgpu::BindGroupLayout,
    light: wgpu::BindGroupLayout,
    shade: wgpu::BindGroupLayout,
    noise: wgpu::BindGroupLayout,
}

/// What is made when volumetric clouds first draw.
struct Kit {
    march: wgpu::RenderPipeline,
    resolve: wgpu::RenderPipeline,
    weather: wgpu::ComputePipeline,
    blocks: wgpu::ComputePipeline,
    light: wgpu::ComputePipeline,
    shade: wgpu::ComputePipeline,
    scape: wgpu::Buffer,
    share: wgpu::Buffer,
    /// Groups 2 and 3 of the kernels, and group 2 of the march.
    early: wgpu::BindGroup,
    full: wgpu::BindGroup,
    weather_out: wgpu::BindGroup,
    mapped: wgpu::BindGroup,
    blocks_out: wgpu::BindGroup,
    /// By the volume that is being made.
    light_out: [wgpu::BindGroup; 3],
    shade_out: wgpu::BindGroup,
    volumes: [wgpu::TextureView; 3],
    storms: Storms,
    lamps: Option<LampPipelines>,
    coming_lamps: Option<std::sync::mpsc::Receiver<LampPipelines>>,
    timer: Option<PassTimer>,

    /// The volume before the last, the last one and the one being made.
    order: [usize; 3],
    placed: [Placed<3>; 3],
    slices_made: u32,
    /// Which shade map draws; the other is made.
    shade_drawn: u32,
    shade_placed: [Placed<2>; 2],
    shade_toward: [[Option<Vec3>; 2]; 2],
    rows_made: u32,
    /// The eye the light was last begun about.
    eye: Vec3,
    /// The sky last made for, and for how many frames since it changed.
    made: Option<Sky>,
    unchanged: u32,
    /// The last light was made whole: there is none before it to cross from.
    afresh: bool,
}

#[derive(Default)]
pub(crate) struct Cloudscape {
    kit: Option<Kit>,
}

/// The kernels' uniform (`cloud_weather.wgsl` `Share`), one slot a dispatch
/// at the offset alignment every device takes.
const SHARE_STRIDE: u64 = 256;

impl Cloudscape {
    /// Make this frame's share of the clouds about `eye`, submitted by
    /// itself: every pass after it reads them. A `reading` takes the light and
    /// shade as far as the output's frames have made them; a `still` makes
    /// them whole.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        layouts: &mut Layouts,
        ground: &wgpu::Buffer,
        sky: &Sky,
        eye: Vec3,
        reading: bool,
        still: bool,
    ) {
        let kit = (self.kit).get_or_insert_with(|| Kit::new(gpu, layouts, ground));
        kit.prepare(gpu, ground, sky, eye, reading, still);
    }

    /// Have what draws the lights within the clouds: made now where there are
    /// some, and otherwise ahead of them, by a job this returns once.
    pub fn ready_lamps(
        &mut self,
        gpu: &Gpu,
        layouts: &mut Layouts,
        lit: bool,
    ) -> Option<crate::workers::Job> {
        let kit = self.kit.as_mut()?;
        if kit.lamps.is_some() || (!lit && kit.coming_lamps.is_some()) {
            return None;
        }
        if let Some(coming) = &kit.coming_lamps {
            kit.lamps = coming.try_recv().ok();
        }
        if kit.lamps.is_some() {
            return None;
        }
        let make = LampPipelines::maker(&gpu.device, layouts);
        if lit {
            kit.lamps = Some(make());
            return None;
        }
        let (send, coming) = std::sync::mpsc::channel();
        kit.coming_lamps = Some(coming);
        Some(Box::new(move || {
            // The renderer may be gone, or have made its own.
            let _ = send.send(make());
        }))
    }

    /// The march's and the gathering's pipelines, and the clouds they read:
    /// their groups 2 and, for the march, the light it draws from. `lit`: with
    /// the lights within the clouds.
    pub fn drawn(&self, lit: bool) -> Option<Drawn<'_>> {
        self.kit.as_ref().map(|kit| Drawn {
            lamps: kit.lamps.as_ref().filter(|_| lit),
            march: &kit.march,
            resolve: &kit.resolve,
            scape: &kit.full,
            light: [&kit.volumes[kit.order[1]], &kit.volumes[kit.order[0]]],
            light_key: kit.order[1],
        })
    }

    pub fn timing(&self) -> Option<GpuPassTiming> {
        (self.kit.as_ref())
            .and_then(|kit| kit.timer.as_ref())
            .map(PassTimer::readout)
    }
}

pub(crate) struct Drawn<'a> {
    pub march: &'a wgpu::RenderPipeline,
    pub resolve: &'a wgpu::RenderPipeline,
    /// What draws the lights within the clouds, where there are some.
    pub lamps: Option<&'a LampPipelines>,
    pub scape: &'a wgpu::BindGroup,
    /// The last volume of light and the one before it.
    pub light: [&'a wgpu::TextureView; 2],
    /// Which they are: the same key draws the same textures.
    pub light_key: usize,
}

fn texture_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    dimension: wgpu::TextureViewDimension,
    uint: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Texture {
            sample_type: if uint {
                wgpu::TextureSampleType::Uint
            } else {
                wgpu::TextureSampleType::Float { filterable: true }
            },
            view_dimension: dimension,
            multisampled: false,
        },
        count: None,
    }
}

fn buffer_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    ty: wgpu::BufferBindingType,
    dynamic: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: dynamic,
            min_binding_size: None,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

fn target_entry(
    binding: u32,
    format: wgpu::TextureFormat,
    dimension: wgpu::TextureViewDimension,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format,
            view_dimension: dimension,
        },
        count: None,
    }
}

/// Group 2 of the march (`cloudscape.wgsl`): the clouds.
pub(crate) fn scape_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    use wgpu::TextureViewDimension::{D2Array, D3};
    let stages = wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE;
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("render-wgpu cloudscape"),
        entries: &[
            buffer_entry(0, stages, wgpu::BufferBindingType::Uniform, false),
            sampler_entry(1, stages),
            sampler_entry(2, stages),
            texture_entry(3, stages, D3, false),
            texture_entry(4, stages, D3, false),
            texture_entry(5, stages, D2Array, false),
            texture_entry(6, stages, D2Array, false),
            texture_entry(7, stages, D2Array, true),
            texture_entry(8, stages, D3, false),
            texture_entry(9, stages, D2Array, false),
        ],
    })
}

fn bind(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::BindGroupLayout,
    entries: &[(u32, wgpu::BindingResource<'_>)],
) -> wgpu::BindGroup {
    let entries: Vec<_> = (entries.iter())
        .map(|(binding, resource)| wgpu::BindGroupEntry {
            binding: *binding,
            resource: resource.clone(),
        })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &entries,
    })
}

fn volume(
    device: &wgpu::Device,
    label: &str,
    [width, height, depth]: [u32; 3],
    levels: u32,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: depth,
        },
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

fn compute(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    entry: &str,
    groups: &[Option<&wgpu::BindGroupLayout>],
) -> wgpu::ComputePipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(entry),
        bind_group_layouts: groups,
        immediate_size: 0,
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(entry),
        layout: Some(&layout),
        module,
        entry_point: Some(entry),
        compilation_options: Default::default(),
        cache: None,
    })
}

/// The noise of `cells` a side by `entry`, with its smaller levels.
fn noise(
    gpu: &Gpu,
    module: &wgpu::ShaderModule,
    layout: &wgpu::BindGroupLayout,
    entry: &str,
    cells: u32,
    encoder: &mut wgpu::CommandEncoder,
) -> wgpu::TextureView {
    use wgpu::util::DeviceExt as _;
    let device = &gpu.device;
    let levels = cells.ilog2() - 1;
    let texture = volume(device, entry, [cells; 3], levels);
    let level = |level| {
        texture.create_view(&wgpu::TextureViewDescriptor {
            base_mip_level: level,
            mip_level_count: Some(1),
            ..Default::default()
        })
    };
    let blank =
        volume(device, "render-wgpu blank noise", [1; 3], 1).create_view(&Default::default());
    let make = compute(device, module, entry, &[Some(layout)]);
    let smaller = compute(device, module, "cs_smaller", &[Some(layout)]);
    for at in 0..levels {
        let side = cells >> at;
        let mut params = [0u32; 12];
        params[..3].copy_from_slice(&[side; 3]);
        let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("render-wgpu cloud noise"),
            contents: bytemuck::cast_slice(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let (into, from) = (level(at), (at > 0).then(|| level(at - 1)));
        let group = bind(
            device,
            "render-wgpu cloud noise",
            layout,
            &[
                (0, params.as_entire_binding()),
                (1, wgpu::BindingResource::TextureView(&into)),
                (
                    2,
                    wgpu::BindingResource::TextureView(from.as_ref().unwrap_or(&blank)),
                ),
            ],
        );
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(if at == 0 { &make } else { &smaller });
        pass.set_bind_group(0, &group, &[]);
        let groups = side.div_ceil(4);
        pass.dispatch_workgroups(groups, groups, groups);
    }
    texture.create_view(&Default::default())
}

impl Kit {
    fn new(gpu: &Gpu, layouts: &mut Layouts, ground: &wgpu::Buffer) -> Self {
        use wgpu::TextureViewDimension::{D2Array, D3};
        let device = &gpu.device;
        let stage = wgpu::ShaderStages::COMPUTE;
        let uniform = wgpu::BufferBindingType::Uniform;
        let group_layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        let rgba8 = wgpu::TextureFormat::Rgba8Unorm;
        let rgba16 = wgpu::TextureFormat::Rgba16Float;
        let own = Layers {
            early: group_layout(
                "render-wgpu cloud weather reads",
                &[
                    buffer_entry(0, stage, uniform, false),
                    sampler_entry(1, stage),
                    texture_entry(3, stage, D3, false),
                    buffer_entry(
                        10,
                        stage,
                        wgpu::BufferBindingType::Storage { read_only: true },
                        false,
                    ),
                ],
            ),
            weather: group_layout(
                "render-wgpu cloud weather",
                &[
                    target_entry(3, rgba16, D2Array),
                    target_entry(4, rgba16, D2Array),
                    target_entry(5, wgpu::TextureFormat::Rgba8Uint, D2Array),
                ],
            ),
            blocks: group_layout(
                "render-wgpu cloud weather blocks",
                &[target_entry(8, rgba16, D2Array)],
            ),
            mapped: group_layout(
                "render-wgpu cloud weather map",
                &[
                    buffer_entry(0, stage, uniform, false),
                    texture_entry(5, stage, D2Array, false),
                    texture_entry(6, stage, D2Array, false),
                    texture_entry(7, stage, D2Array, true),
                ],
            ),
            light: group_layout(
                "render-wgpu cloud light",
                &[
                    buffer_entry(2, stage, uniform, true),
                    target_entry(6, rgba8, D3),
                ],
            ),
            shade: group_layout(
                "render-wgpu cloud shade",
                &[
                    buffer_entry(2, stage, uniform, true),
                    buffer_entry(
                        7,
                        stage,
                        wgpu::BufferBindingType::Storage { read_only: false },
                        false,
                    ),
                ],
            ),
            noise: group_layout(
                "render-wgpu cloud noise",
                &[
                    buffer_entry(0, stage, uniform, false),
                    target_entry(1, rgba8, D3),
                    texture_entry(2, stage, D3, false),
                ],
            ),
        };
        let mut module =
            |entry| standard(layouts.shaders.module(device, entry, Features::default()));
        let noise_module = module(Entry::CloudNoise);
        let weather_module = module(Entry::CloudWeather);
        let sky_module = module(Entry::Sky);
        let scape_layout = &layouts.cloud_scape;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("render-wgpu cloud noise"),
        });
        let mut made =
            |entry, cells| noise(gpu, &noise_module, &own.noise, entry, cells, &mut encoder);
        let shape = made("cs_shape", NOISE_CELLS);
        let detail = made("cs_detail", DETAIL_CELLS);
        gpu.queue.submit([encoder.finish()]);

        let weather_map = |label, format, cells| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: cells,
                        height: cells,
                        depth_or_array_layers: WEATHER_SIDES.len() as u32,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::STORAGE_BINDING
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(D2Array),
                    ..Default::default()
                })
        };
        let cloud = weather_map("render-wgpu cloud weather", rgba16, WEATHER_CELLS);
        let more = weather_map("render-wgpu cloud weather", rgba16, WEATHER_CELLS);
        let blocks = weather_map(
            "render-wgpu cloud weather blocks",
            rgba16,
            WEATHER_CELLS / BLOCK,
        );
        let who = weather_map(
            "render-wgpu cloud weather storms",
            wgpu::TextureFormat::Rgba8Uint,
            WEATHER_CELLS,
        );
        let light = [(); 3].map(|()| {
            volume(
                device,
                "render-wgpu cloud light",
                [LIGHT_CELLS, LIGHT_CELLS, LIGHT_SLICES * LIGHT_LEVELS],
                1,
            )
            .create_view(&Default::default())
        });
        let buffer = |label, size| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let scape = buffer("render-wgpu cloudscape", SCAPE_BYTES);
        let share = buffer("render-wgpu cloud share", 2 * SHARE_STRIDE);
        let sampler = |label, address, mips| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(label),
                address_mode_u: address,
                address_mode_v: address,
                address_mode_w: address,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: mips,
                ..Default::default()
            })
        };
        let repeating = sampler(
            "render-wgpu cloud noise",
            wgpu::AddressMode::Repeat,
            wgpu::MipmapFilterMode::Linear,
        );
        let clamping = sampler(
            "render-wgpu cloud maps",
            wgpu::AddressMode::ClampToEdge,
            wgpu::MipmapFilterMode::Nearest,
        );
        let storms = Storms::new(gpu, &noise_module, &own.noise);
        let view = wgpu::BindingResource::TextureView;
        let sampled = wgpu::BindingResource::Sampler;
        let early = bind(
            device,
            "render-wgpu cloud weather reads",
            &own.early,
            &[
                (0, scape.as_entire_binding()),
                (1, sampled(&repeating)),
                (3, view(&shape)),
                (10, ground.as_entire_binding()),
            ],
        );
        let full = bind(
            device,
            "render-wgpu cloudscape",
            scape_layout,
            &[
                (0, scape.as_entire_binding()),
                (1, sampled(&repeating)),
                (2, sampled(&clamping)),
                (3, view(&shape)),
                (4, view(&detail)),
                (5, view(&cloud)),
                (6, view(&more)),
                (7, view(&who)),
                (8, view(storms.volumes())),
                (9, view(&blocks)),
            ],
        );
        let mapped = bind(
            device,
            "render-wgpu cloud weather map",
            &own.mapped,
            &[
                (0, scape.as_entire_binding()),
                (5, view(&cloud)),
                (6, view(&more)),
                (7, view(&who)),
            ],
        );
        let blocks_out = bind(
            device,
            "render-wgpu cloud weather blocks",
            &own.blocks,
            &[(8, view(&blocks))],
        );
        let slot = || {
            wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &share,
                offset: 0,
                size: wgpu::BufferSize::new(SHARE_STRIDE),
            })
        };
        let weather_out = bind(
            device,
            "render-wgpu cloud weather",
            &own.weather,
            &[(3, view(&cloud)), (4, view(&more)), (5, view(&who))],
        );
        let light_out = std::array::from_fn(|index| {
            bind(
                device,
                "render-wgpu cloud light",
                &own.light,
                &[(2, slot()), (6, view(&light[index]))],
            )
        });
        let shade_out = bind(
            device,
            "render-wgpu cloud shade",
            &own.shade,
            &[(2, slot()), (7, ground.as_entire_binding())],
        );
        let kernel = |entry, group, reads| {
            compute(
                device,
                &weather_module,
                entry,
                &[None, None, Some(reads), Some(group)],
            )
        };
        Self {
            march: views::pipeline(device, layouts, &sky_module, "fs_clouds_march"),
            resolve: views::pipeline(device, layouts, &sky_module, "fs_clouds_resolve"),
            weather: kernel("cs_weather", &own.weather, &own.early),
            blocks: kernel("cs_blocks", &own.blocks, &own.mapped),
            light: kernel("cs_light", &own.light, scape_layout),
            shade: kernel("cs_shade", &own.shade, scape_layout),
            scape,
            share,
            early,
            full,
            weather_out,
            mapped,
            blocks_out,
            light_out,
            shade_out,
            volumes: light,
            storms,
            lamps: None,
            coming_lamps: None,
            timer: PassTimer::new(gpu, PASS),
            order: [0, 1, 2],
            placed: Default::default(),
            slices_made: 0,
            shade_drawn: 0,
            shade_placed: Default::default(),
            shade_toward: Default::default(),
            rows_made: 0,
            eye: Vec3::INFINITY,
            made: None,
            unchanged: 0,
            afresh: true,
        }
    }

    fn prepare(
        &mut self,
        gpu: &Gpu,
        ground: &wgpu::Buffer,
        sky: &Sky,
        eye: Vec3,
        reading: bool,
        still: bool,
    ) {
        if let Some(timer) = &mut self.timer {
            timer.collect(gpu);
        }
        let drifted = sky.drifted();
        // The eye it was begun about, as the clouds since moved with it.
        let gone =
            (self.made.as_ref()).map_or(Vec3::ZERO, |made| drifted_since(drifted, made.drifted()));
        let begun = self.eye + gone;
        let jumped = eye.distance(begun) > JUMP
            || (self.made.as_ref()).is_none_or(|made| sky.time < made.time);
        let whole = still || jumped;
        let reading = reading && !whole;
        // A held sky's light is made once more after it stopped changing,
        // from what is there now, and crossed over to.
        let same = self.made.as_ref() == Some(sky);
        if !reading {
            self.eye = begun;
            self.unchanged = if same { self.unchanged + 1 } else { 0 };
        }
        let resting = same && !whole && self.unchanged > 3 * LIGHT_FRAMES && self.slices_made == 0;
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("render-wgpu cloudscape"),
            });
        self.storms.place(gpu, &mut encoder, sky);

        let light_slices = LIGHT_SLICES * LIGHT_LEVELS;
        let shade_rows = SHADE_CELLS * SHADE_LEVELS;
        let making = self.order[2];
        let next = 1 - self.shade_drawn;
        if whole {
            self.slices_made = 0;
            self.rows_made = 0;
        }
        if self.slices_made == 0 && !reading {
            self.placed[making] = Placed::about(eye, LIGHT_SIDES, LIGHT_CELLS, drifted);
            self.eye = eye;
        }
        if self.rows_made == 0 && !reading {
            self.shade_placed[next as usize] =
                Placed::about(eye, SHADE_SIDES, SHADE_CELLS, drifted);
            self.shade_toward[next as usize] = sky.lights;
        }
        let share = |all: u32, frames: u32| match (resting || reading, whole) {
            (true, _) => 0,
            (_, true) => all,
            _ => all / frames,
        };
        let slices = share(light_slices, LIGHT_FRAMES);
        let rows = share(shade_rows, SHADE_FRAMES);
        let now = |placed: &Placed<3>| placed.rows(LIGHT_SIDES, LIGHT_CELLS, drifted);
        let shade_rows_of = |placed: &Placed<2>| placed.rows(SHADE_SIDES, SHADE_CELLS, drifted);
        // What this frame's share makes stands where it began.
        let mut shares = vec![0u8; 2 * SHARE_STRIDE as usize];
        let light_maps = now(&self.placed[making]);
        shares[..48].copy_from_slice(bytemuck::cast_slice(light_maps.as_flattened()));
        shares[80..96].copy_from_slice(bytemuck::cast_slice(&[
            self.slices_made,
            LIGHT_CELLS,
            0,
            0,
        ]));
        let second = &mut shares[SHARE_STRIDE as usize..];
        let shade_maps = shade_rows_of(&self.shade_placed[next as usize]);
        second[..32].copy_from_slice(bytemuck::cast_slice(shade_maps.as_flattened()));
        let toward = |lights: [Option<Vec3>; 2]| {
            lights.map(|light| light.map_or([0.0; 4], |light| [light.x, light.y, light.z, 1.0]))
        };
        second[48..80].copy_from_slice(bytemuck::cast_slice(
            toward(self.shade_toward[next as usize]).as_flattened(),
        ));
        second[80..96].copy_from_slice(bytemuck::cast_slice(&[
            self.rows_made,
            SHADE_CELLS,
            GROUND_SHADE as u32 / 4 + next * SHADE_WORDS,
            0,
        ]));
        gpu.queue.write_buffer(&self.share, 0, &shares);

        // The weather map and the kernels read the uniform the views do; a
        // whole volume is drawn from at once.
        self.slices_made += slices;
        if self.slices_made >= light_slices {
            self.slices_made = 0;
            self.order = [self.order[1], making, self.order[0]];
            self.afresh = whole;
        }
        self.rows_made += rows;
        if self.rows_made >= shade_rows {
            self.rows_made = 0;
            self.shade_drawn = next;
        }
        let crossed = if self.afresh || resting {
            1.0
        } else {
            self.slices_made as f32 / light_slices as f32
        };
        let scape = self.scape(sky, eye, crossed);
        gpu.queue
            .write_buffer(&self.scape, 0, bytemuck::cast_slice(&scape));
        let drawn = self.shade_drawn as usize;
        let mut header: Vec<f32> = shade_rows_of(&self.shade_placed[drawn])
            .as_flattened()
            .to_vec();
        header.extend(toward(self.shade_toward[drawn]).as_flattened());
        header.extend([self.shade_drawn * SHADE_WORDS, SHADE_CELLS, 0, 0].map(f32::from_bits));
        gpu.queue
            .write_buffer(ground, GROUND_MAPS, bytemuck::cast_slice(&header));

        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("render-wgpu cloudscape"),
            timestamp_writes: self.timer.as_ref().and_then(PassTimer::compute_writes),
        });
        pass.set_pipeline(&self.weather);
        pass.set_bind_group(2, &self.early, &[]);
        pass.set_bind_group(3, &self.weather_out, &[]);
        let groups = WEATHER_CELLS / 8;
        pass.dispatch_workgroups(groups, groups, WEATHER_SIDES.len() as u32);
        pass.set_pipeline(&self.blocks);
        pass.set_bind_group(2, &self.mapped, &[]);
        pass.set_bind_group(3, &self.blocks_out, &[]);
        let groups = (WEATHER_CELLS / BLOCK).div_ceil(8);
        pass.dispatch_workgroups(groups, groups, WEATHER_SIDES.len() as u32);
        if slices > 0 {
            pass.set_pipeline(&self.light);
            pass.set_bind_group(2, &self.full, &[]);
            pass.set_bind_group(3, &self.light_out[making], &[0]);
            pass.dispatch_workgroups(LIGHT_CELLS / 4, LIGHT_CELLS / 4, slices);
        }
        if rows > 0 {
            pass.set_pipeline(&self.shade);
            pass.set_bind_group(2, &self.full, &[]);
            pass.set_bind_group(3, &self.shade_out, &[SHARE_STRIDE as u32]);
            pass.dispatch_workgroups(SHADE_CELLS / 8, rows.div_ceil(8), 1);
        }
        drop(pass);
        if let Some(timer) = &mut self.timer {
            timer.resolve(&mut encoder);
        }
        gpu.queue.submit([encoder.finish()]);
        if let Some(timer) = &mut self.timer {
            timer.submitted();
        }
        if !reading {
            self.made = Some(sky.clone());
        }
    }

    /// `cloudscape.wgsl` `Scape`.
    fn scape(&self, sky: &Sky, eye: Vec3, crossed: f32) -> Vec<f32> {
        let layer = &sky.layer;
        let own = layer_thickness(layer);
        let storm = |region: &CloudRegionDescriptor| region.kind == CloudKind::Cumulonimbus;
        let tallest = (sky.regions.iter())
            .map(|(_, region)| {
                let thickness = region_thickness(region, Some(*layer));
                if storm(region) {
                    thickness * storms::TALL
                } else {
                    thickness * 1.35
                }
            })
            .fold(own * 1.35, f32::max);
        let mut slab = [layer.altitude, layer.altitude + tallest];
        if let Some((_, reach)) = &sky.land {
            // The noise takes tops a third higher.
            let top = reach.top + 0.35 * (reach.top - reach.base).max(0.0);
            let [low, high] = [reach.base, top].map(|height| height / LAND_STEP);
            slab = [
                slab[0].min(layer.ground + low.floor() * LAND_STEP),
                slab[1].max(layer.ground + high.ceil() * LAND_STEP),
            ];
        }
        let mut out: Vec<f32> = Vec::with_capacity(SCAPE_BYTES as usize / 4);
        let mut put = |row: [f32; 4]| out.extend(row);
        let drifted = sky.drifted();
        let about = Placed::about(eye, WEATHER_SIDES, WEATHER_CELLS, drifted);
        for row in about.rows(WEATHER_SIDES, WEATHER_CELLS, drifted) {
            put(row);
        }
        for volume in [self.order[1], self.order[0]] {
            for row in self.placed[volume].rows(LIGHT_SIDES, LIGHT_CELLS, drifted) {
                put(row);
            }
        }
        put([slab[0], slab[1], LIGHT_SLICES as f32, PLANET]);
        let gone = drifted.map(|metres| metres as f32);
        put([
            gone[0],
            gone[2],
            layer.scale * SHAPE_TILE,
            layer.scale * DETAIL_TILE,
        ]);
        put([layer.coverage, layer.altitude, own, layer.kind.profile()]);
        let set = |value: f32, default: f32| if value > 0.0 { value } else { default };
        put([
            EXTINCTION,
            1.6 * set(layer.edge_sharpness, EDGE_SHARPNESS),
            set(layer.detail_erosion, DETAIL_EROSION),
            layer.wisps,
        ]);
        put([
            sky.wind.x,
            sky.wind.y,
            SHEAR,
            (layer.ground + WISPS).max(layer.altitude + own),
        ]);
        let [steps, shortest, growth, taps] = march_of(sky.quality);
        let (towers, patches): (Vec<_>, Vec<_>) =
            (sky.regions.iter()).partition(|(_, region)| storm(region));
        let towers: Vec<_> = (towers.iter())
            .filter_map(|(id, region)| self.storms.row(*id, region, layer, sky))
            .collect();
        put([towers.len() as f32, patches.len() as f32, steps, shortest]);
        put([REACH, HAZE, sky.time as f32, crossed]);
        let raining = sky.regions.iter().any(|(_, region)| region.rain > 0.0)
            || (sky.land.as_ref()).is_some_and(|(_, reach)| reach.rain > 0.0);
        put([growth, taps, f32::from(u8::from(raining)), layer.ground]);
        for toward in [sky.sun, sky.moon] {
            put(toward.map_or([0.0, 1.0, 0.0, 0.0], |toward| {
                [toward.x, toward.y, toward.z, 1.0]
            }));
        }
        for row in sky.land.map_or([[0.0; 4]; 3], |(rows, _)| rows) {
            put(row);
        }
        for index in 0..CloudRegionDescriptor::MAX_REGIONS {
            for row in towers.get(index).copied().unwrap_or_default() {
                put(row);
            }
        }
        for index in 0..CloudRegionDescriptor::MAX_REGIONS {
            let Some((_, region)) = patches.get(index) else {
                put([0.0; 4]);
                put([0.0; 4]);
                continue;
            };
            let centre = centre(region, sky.time);
            put([centre.x, centre.y, region.radius, region.coverage]);
            put([
                region_thickness(region, Some(*layer)),
                region.kind.profile(),
                region.darkness,
                region.rain,
            ]);
        }
        debug_assert_eq!(out.len() * 4, SCAPE_BYTES as usize);
        out
    }
}

/// `Scape`: 21 rows, then three a storm and two a patch.
const SCAPE_BYTES: u64 = 16 * (21 + (3 + 2) * CloudRegionDescriptor::MAX_REGIONS as u64);
