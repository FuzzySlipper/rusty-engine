//! The offline reference of a view's light (`ray_reference.wgsl`), to judge
//! the live lighting against: independent paths from the surfaces the world
//! pass draws, through the scene the live rays trace, with nothing reused,
//! filtered, clamped or cut short. Its mean nears one answer as samples
//! gather, and the spread between batches says how near.
//!
//! [`Renderer::render_reference`] freezes the scene as it is: it waits for
//! the ray scene and the sky's light, then draws every sample from what
//! they hold. A sample is a raster of the view, jittered in its pixels, by
//! the world pipelines' `REFERENCE` variants, and one path a pixel.
//!
//! It gives linear radiance before exposure, tone mapping and fog.
//! [`ReferenceGaps`] counts what it leaves out: what the scene shows that is
//! no part, and parts the rays do not meet or meet simpler than the world
//! pass draws them. A thing missing from the live rays and from these is an
//! error neither picture shows.

use glam::Vec3;
use render_model::{RenderLayer, SettingRefusal};

use crate::camera::{self, CameraMatrices};
use crate::frame::{PassStart, PixelRect, ViewLayer, ViewPass};
use crate::ray_gi::light_rows;
use crate::ray_glow::{EmissivePart, Lamp};
use crate::shaders::{Entry, Features};
use crate::target::{extent, TargetView, DEPTH_FORMAT};
use crate::Renderer;

/// The surfaces of a sample (`world.wgsl` `ReferenceOut`): base colour,
/// emission and metalness, normal and roughness.
/// Whole floats: a device may cut a colour written to a half float short, and
/// 0.05% of an albedo is more than a converged reference is out by.
pub(crate) const SURFACE_FORMATS: [wgpu::TextureFormat; 3] = [wgpu::TextureFormat::Rgba32Float; 3];
/// `ReferenceParams` in `ray_reference.wgsl`.
const PARAMS_BYTES: u64 = 64 + 7 * 16;
/// `PARTS` there, each a vec4.
const PARTS: usize = 4;
const PIXEL_BYTES: u64 = PARTS as u64 * 16;
/// `AreaLight` and `SkyTexel` there.
const AREA_LIGHT_FLOATS: usize = 16;
const SKY_TEXEL_FLOATS: usize = 4;
const PIXEL_WORKGROUP: u32 = 8;
const LIST_WORKGROUP: u32 = 64;
const MOST_WORKGROUPS: u32 = 65_535;
/// Frames the scene is given to finish building before the reference gives
/// up on it.
const SETTLE_FRAMES: u32 = 10_000;
/// Samples the device holds at once.
const SAMPLES_IN_FLIGHT: u32 = 2;

/// Which of a material's lobes reflect: all of it, or one, to check the
/// paths against cases with known answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReferenceLobes {
    #[default]
    Material,
    Diffuse,
    Specular,
}

impl ReferenceLobes {
    /// `LOBE_*` in `ray_reference.wgsl`.
    fn bits(self) -> u32 {
        match self {
            Self::Material => 3,
            Self::Diffuse => 1,
            Self::Specular => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReferenceRequest {
    pub width: u32,
    pub height: u32,
    /// Samples a pixel takes in each batch.
    pub samples: u32,
    /// Independent batches, at least 2: their spread is the error reported.
    pub batches: u32,
    /// The same request with the same seed over the same scene gives the
    /// same light on one device.
    pub seed: u32,
    /// Surfaces a path may leave: 1 is direct light alone.
    pub surfaces: u32,
    pub lobes: ReferenceLobes,
}

impl Default for ReferenceRequest {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            samples: 16,
            batches: 16,
            seed: 1,
            surfaces: 64,
            lobes: ReferenceLobes::Material,
        }
    }
}

/// Light by how it reached the camera.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReferencePart {
    /// What the first surface gives off.
    Emission,
    /// The light rows' light straight on it.
    LightRows,
    /// Emissive parts', the sky's and the ambient rows' straight on it.
    Area,
    /// Everything that met another surface first.
    Indirect,
    /// Everything but `Indirect`.
    Direct,
    /// All of it.
    Total,
}

/// What one batch added.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReferenceProgress {
    pub batches: u32,
    /// Samples a pixel has.
    pub samples: u32,
    /// The root mean square over pixels and channels of the mean's standard
    /// error, as half the difference between the means of the even and of the
    /// odd batches so far, which share no sample; 0 until each has one. It
    /// falls as one over the root of the samples while the paths converge.
    pub halves_rms: f64,
    /// The mean of that difference: near 0 unless the halves disagree on the
    /// picture's brightness.
    pub halves_bias: f64,
    /// The mean radiance over pixels and channels.
    pub mean: f64,
}

/// The reference of one view: top to bottom, linear radiance times the share
/// of the pixel surfaces cover.
#[derive(Debug, Clone)]
pub struct ReferenceLight {
    pub width: u32,
    pub height: u32,
    /// Samples a pixel took over all batches.
    pub samples: u32,
    parts: [Vec<[f32; 4]>; PARTS],
    /// The standard error of `Total` and of `Direct`, by channel.
    pub total_error: Vec<[f32; 3]>,
    pub direct_error: Vec<[f32; 3]>,
    pub progress: Vec<ReferenceProgress>,
}

impl ReferenceLight {
    /// A part of the light, pixel by pixel.
    pub fn light(&self, part: ReferencePart) -> Vec<[f32; 3]> {
        let of = |parts: &[usize]| {
            (0..self.parts[0].len())
                .map(|pixel| {
                    std::array::from_fn(|channel| {
                        parts
                            .iter()
                            .map(|part| self.parts[*part][pixel][channel])
                            .sum()
                    })
                })
                .collect()
        };
        match part {
            ReferencePart::Emission => of(&[0]),
            ReferencePart::LightRows => of(&[1]),
            ReferencePart::Area => of(&[2]),
            ReferencePart::Indirect => of(&[3]),
            ReferencePart::Direct => of(&[0, 1, 2]),
            ReferencePart::Total => of(&[0, 1, 2, 3]),
        }
    }

    /// The share of each pixel's samples that met a surface.
    pub fn coverage(&self) -> Vec<f32> {
        self.count(0)
    }

    /// The share whose surface the ray scene lacks: light reaches it, but
    /// nothing meets it.
    pub fn absent(&self) -> Vec<f32> {
        self.count(1)
    }

    /// The share with something of the ray scene before the surface the
    /// world pass drew.
    pub fn covered(&self) -> Vec<f32> {
        self.count(2)
    }

    /// The share dropped as not a number.
    pub fn dropped(&self) -> Vec<f32> {
        self.count(3)
    }

    fn count(&self, part: usize) -> Vec<f32> {
        self.parts[part].iter().map(|texel| texel[3]).collect()
    }
}

/// What the scene shows that the reference does not draw, or that its rays
/// meet simpler than the world pass draws it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ReferenceGaps {
    /// Not drawn at all, though the live picture has them.
    pub sprites: u32,
    pub particles: bool,
    pub splats: bool,
    /// The camera may be in the sea, which rays meet from above alone.
    pub sea_from_below: bool,
    pub precipitation: bool,
    pub ghost_plates: u32,
    pub viewmodel_parts: u32,
    pub backdrop_parts: u32,
    /// Analytic fog, which the finish pass and the blended surfaces take
    /// after the light compared here.
    pub fog: bool,
    /// Volumetric fog, which the light compared here has in it when the
    /// frame is drawn with it, and the reference has not.
    pub volumetric_fog: bool,
    /// World parts no path meets after its first surface: blended parts,
    /// water among them, and opaque ones that cast no shadow.
    pub blended_parts: u32,
    pub parts_casting_nothing: u32,
    /// World parts whose normal, roughness, occlusion or emission maps,
    /// layers or triplanar colour a path sees at the first surface only.
    pub mapped_parts: u32,
    /// Heightfield tiles drawn as triangles that morph toward a coarser ring:
    /// rays meet them as they stand before it, so ground drawn lower is
    /// covered by its own.
    pub morphing_parts: u32,
    /// World parts a product's shader shades, which a path meets later by
    /// the material alone.
    pub product_shaded_parts: u32,
    /// World parts light comes through from behind (leaves): the reference
    /// lights the side it falls on.
    pub leaf_parts: u32,
    /// Scatter patches drawn as cards (`impostor.rs`): the reference lights
    /// what a card's fragment shows as one surface at its mean normal, where
    /// the world pass spreads the light over the normals it stands for.
    pub card_parts: u32,
    /// World parts shown at one colour whatever lights them, which a path
    /// meets later as a matt surface of it.
    pub unlit_parts: u32,
    /// Scatter copies further from the eye than this are not in the scene
    /// the rays trace, metres.
    pub copy_reach: f32,
    pub copies_dropped: u32,
}

struct Targets {
    size: (u32, u32),
    depth: wgpu::Texture,
    /// By layer: the opaque view's and the blended one's.
    depth_layers: [wgpu::TextureView; 2],
    color_layers: [[wgpu::TextureView; 3]; 2],
    sums: wgpu::Buffer,
    staging: wgpu::Buffer,
}

struct Pipelines {
    trace: wgpu::ComputePipeline,
    list_area_lights: wgpu::ComputePipeline,
    list_environment: wgpu::ComputePipeline,
}

/// What a reference holds while it renders.
pub(crate) struct RayReference {
    request: ReferenceRequest,
    layout: wgpu::BindGroupLayout,
    targets: Targets,
    depth_array: wgpu::TextureView,
    color_arrays: [wgpu::TextureView; 3],
    params: wgpu::Buffer,
    pipelines: Option<Pipelines>,
    /// The lights a path picks by their power, once listed.
    lights: Option<Lights>,
    group: Option<wgpu::BindGroup>,
    /// The sample being drawn.
    sample: u32,
    /// Why nothing was traced.
    failed: Option<String>,
}

/// The emissive triangles and the sky, weighed.
struct Lights {
    area: wgpu::Buffer,
    environment: wgpu::Buffer,
    triangles: u32,
    /// Texels along a side of the sky's faces, 0 without one.
    side: u32,
    /// One over the triangles' whole power.
    power: f32,
}

impl RayReference {
    /// Whether the sample drawn is the first.
    pub(crate) fn first_sample(&self) -> bool {
        self.sample == 0
    }

    fn new(gpu: &crate::Gpu, request: ReferenceRequest) -> Result<Self, String> {
        let device = &gpu.device;
        let size = (request.width, request.height);
        let bytes = u64::from(size.0) * u64::from(size.1) * PIXEL_BYTES;
        if bytes > gpu.storage_binding_bytes() {
            return Err(format!(
                "a {}x{} reference needs a buffer of {bytes} bytes, more than the device binds",
                size.0, size.1
            ));
        }
        let texture = |label, format, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    depth_or_array_layers: 2,
                    ..extent(size.0, size.1)
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | usage,
                view_formats: &[],
            })
        };
        let depth = texture(
            "render-wgpu reference depth",
            DEPTH_FORMAT,
            wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
        );
        let colors = SURFACE_FORMATS.map(|format| {
            texture(
                "render-wgpu reference surfaces",
                format,
                wgpu::TextureUsages::empty(),
            )
        });
        let layer = |texture: &wgpu::Texture, layer| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: layer,
                array_layer_count: Some(1),
                ..Default::default()
            })
        };
        let buffer = |label, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: bytes,
                usage,
                mapped_at_creation: false,
            })
        };
        Ok(Self {
            request,
            layout: layout(device),
            depth_array: depth.create_view(&Default::default()),
            color_arrays: std::array::from_fn(|index| {
                colors[index].create_view(&Default::default())
            }),
            targets: Targets {
                size,
                depth_layers: [layer(&depth, 0), layer(&depth, 1)],
                color_layers: [0, 1]
                    .map(|at| std::array::from_fn(|index| layer(&colors[index], at))),
                depth,
                sums: buffer(
                    "render-wgpu reference sums",
                    wgpu::BufferUsages::STORAGE
                        | wgpu::BufferUsages::COPY_SRC
                        | wgpu::BufferUsages::COPY_DST,
                ),
                staging: buffer(
                    "render-wgpu reference readback",
                    wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                ),
            },
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("render-wgpu reference params"),
                size: PARAMS_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            pipelines: None,
            lights: None,
            group: None,
            sample: 0,
            failed: None,
        })
    }

    /// What the surfaces' fragments draw their chances from.
    pub fn sample_word(&self) -> u32 {
        self.sample
            .wrapping_add(self.request.seed.wrapping_mul(0x9e37_79b9))
    }

    /// The pass that draws the opaque surfaces, or the `blended` ones over
    /// their depth.
    pub fn begin_surfaces<'a>(
        &self,
        encoder: &'a mut wgpu::CommandEncoder,
        blended: bool,
    ) -> wgpu::RenderPass<'a> {
        let targets = &self.targets;
        if blended {
            let place = |z| wgpu::TexelCopyTextureInfo {
                texture: &targets.depth,
                mip_level: 0,
                origin: wgpu::Origin3d { x: 0, y: 0, z },
                aspect: wgpu::TextureAspect::All,
            };
            encoder.copy_texture_to_texture(
                place(0),
                place(1),
                extent(targets.size.0, targets.size.1),
            );
        }
        let layer = usize::from(blended);
        let attachments = targets.color_layers[layer].each_ref().map(|view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })
        });
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("render-wgpu reference surfaces"),
            color_attachments: &attachments,
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &targets.depth_layers[layer],
                depth_ops: Some(wgpu::Operations {
                    load: if blended {
                        wgpu::LoadOp::Load
                    } else {
                        crate::depth::CLEAR
                    },
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        })
    }

    fn make_group(
        &self,
        device: &wgpu::Device,
        area: &wgpu::Buffer,
        sky: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        let view = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        fn buffer(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry {
                binding,
                resource: buffer.as_entire_binding(),
            }
        }
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu reference"),
            layout: &self.layout,
            entries: &[
                view(0, &self.depth_array),
                view(1, &self.color_arrays[0]),
                view(2, &self.color_arrays[1]),
                view(3, &self.color_arrays[2]),
                buffer(4, &self.params),
                buffer(5, &self.targets.sums),
                buffer(6, area),
                buffer(7, sky),
            ],
        })
    }

    /// The batch's sums, cleared after.
    fn take_batch(&self, gpu: &crate::Gpu) -> Result<Vec<[f32; 4]>, String> {
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let targets = &self.targets;
        encoder.copy_buffer_to_buffer(&targets.sums, 0, &targets.staging, 0, targets.sums.size());
        encoder.clear_buffer(&targets.sums, 0, None);
        gpu.queue.submit([encoder.finish()]);
        read_mapped(gpu, &targets.staging).map(|words| bytemuck::cast_slice(&words).to_vec())
    }
}

/// Group 1 of `ray_reference.wgsl`.
fn layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty,
        count: None,
    };
    let texture = |binding, sample_type| {
        entry(
            binding,
            wgpu::BindingType::Texture {
                sample_type,
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
        )
    };
    let color = wgpu::TextureSampleType::Float { filterable: false };
    let buffer = |binding, ty| {
        entry(
            binding,
            wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
        )
    };
    let written = wgpu::BufferBindingType::Storage { read_only: false };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("render-wgpu reference"),
        entries: &[
            texture(0, wgpu::TextureSampleType::Depth),
            texture(1, color),
            texture(2, color),
            texture(3, color),
            buffer(4, wgpu::BufferBindingType::Uniform),
            buffer(5, written),
            buffer(6, written),
            buffer(7, written),
        ],
    })
}

/// A staging buffer's floats, once what was copied into it is there.
fn read_mapped(gpu: &crate::Gpu, staging: &wgpu::Buffer) -> Result<Vec<f32>, String> {
    let slice = staging.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    gpu.wait();
    let mapped = slice
        .get_mapped_range()
        .map_err(|error| format!("the device did not hand back what it wrote: {error}"))?;
    let floats = bytemuck::cast_slice(&mapped).to_vec();
    drop(mapped);
    staging.unmap();
    Ok(floats)
}

fn storage(device: &wgpu::Device, label: &str, floats: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: floats as u64 * 4,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn luminance(rgb: &[f32]) -> f64 {
    0.2126 * f64::from(rgb[0]) + 0.7152 * f64::from(rgb[1]) + 0.0722 * f64::from(rgb[2])
}

/// Walker's alias table by Vose's method: picking an entry evenly, then it or
/// its other by the share it keeps, picks each in the share its weight is of
/// the sum.
fn alias_table(weights: &[f64]) -> Vec<(f32, u32)> {
    let total: f64 = weights.iter().sum();
    let scale = weights.len() as f64 / total;
    let mut shares: Vec<f64> = weights.iter().map(|weight| weight * scale).collect();
    let mut table: Vec<(f32, u32)> = (0..weights.len()).map(|at| (1.0, at as u32)).collect();
    let (mut small, mut large): (Vec<usize>, Vec<usize>) =
        (0..weights.len()).partition(|at| shares[*at] < 1.0);
    while let (Some(less), Some(&more)) = (small.pop(), large.last()) {
        table[less] = (shares[less] as f32, more as u32);
        shares[more] -= 1.0 - shares[less];
        if shares[more] < 1.0 {
            large.pop();
            small.push(more);
        }
    }
    table
}

/// Two numbers of the low discrepancy R2 sequence (Roberts 2018), shifted.
fn jitter(index: u32, shift: [f64; 2]) -> glam::Vec2 {
    const STEP: [f64; 2] = [0.754_877_666_246_692_7, 0.569_840_290_998_053_3];
    let at = |axis: usize| (shift[axis] + f64::from(index) * STEP[axis]).fract() - 0.5;
    glam::Vec2::new(at(0) as f32, at(1) as f32)
}

/// Two numbers in [0, 1) of a seed and a batch (SplitMix64).
fn batch_shift(seed: u32, batch: u32) -> [f64; 2] {
    let mut state = (u64::from(seed) << 32) | u64::from(batch);
    std::array::from_fn(|_| {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut word = state;
        word = (word ^ (word >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        word = (word ^ (word >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        word ^= word >> 31;
        (word >> 11) as f64 / (1u64 << 53) as f64
    })
}

/// The batches so far, pixel by pixel.
struct Gathered {
    parts: Vec<[[f64; 4]; PARTS]>,
    /// The squares of each batch's mean total and direct light.
    squares: Vec<[[f64; 3]; 2]>,
    /// The odd batches' share of the total.
    odd: Vec<[f64; 3]>,
    batches: u32,
}

impl Gathered {
    fn new(pixels: usize) -> Self {
        Self {
            parts: vec![Default::default(); pixels],
            squares: vec![Default::default(); pixels],
            odd: vec![Default::default(); pixels],
            batches: 0,
        }
    }

    fn add(&mut self, batch: &[[f32; 4]], samples: u32) {
        let odd = self.batches % 2 == 1;
        for (pixel, sums) in batch.as_chunks::<PARTS>().0.iter().enumerate() {
            let means = sums.map(|sum| sum.map(|value| f64::from(value) / f64::from(samples)));
            for (kept, mean) in self.parts[pixel].iter_mut().zip(&means) {
                for (kept, mean) in kept.iter_mut().zip(mean) {
                    *kept += mean;
                }
            }
            for channel in 0..3 {
                let direct: f64 = (0..PARTS - 1).map(|part| means[part][channel]).sum();
                let total = direct + means[PARTS - 1][channel];
                self.squares[pixel][0][channel] += total * total;
                self.squares[pixel][1][channel] += direct * direct;
                if odd {
                    self.odd[pixel][channel] += total;
                }
            }
        }
        self.batches += 1;
    }

    fn total(&self, pixel: usize, channel: usize, parts: usize) -> f64 {
        (0..parts)
            .map(|part| self.parts[pixel][part][channel])
            .sum()
    }

    fn progress(&self, samples: u32) -> ReferenceProgress {
        let odd_batches = f64::from(self.batches / 2);
        let even_batches = f64::from(self.batches - self.batches / 2);
        let (mut squares, mut bias, mut mean) = (0.0, 0.0, 0.0);
        for pixel in 0..self.parts.len() {
            for channel in 0..3 {
                let total = self.total(pixel, channel, PARTS);
                mean += total / f64::from(self.batches);
                if odd_batches > 0.0 {
                    let odd = self.odd[pixel][channel];
                    let half = 0.5 * ((total - odd) / even_batches - odd / odd_batches);
                    squares += half * half;
                    bias += half;
                }
            }
        }
        let count = 3.0 * self.parts.len() as f64;
        ReferenceProgress {
            batches: self.batches,
            samples: self.batches * samples,
            halves_rms: (squares / count).sqrt(),
            halves_bias: bias / count,
            mean: mean / count,
        }
    }

    fn finish(
        self,
        request: &ReferenceRequest,
        progress: Vec<ReferenceProgress>,
    ) -> ReferenceLight {
        let batches = f64::from(self.batches);
        let error = |which: usize, parts: usize| {
            (0..self.parts.len())
                .map(|pixel| {
                    std::array::from_fn(|channel| {
                        let mean = self.total(pixel, channel, parts) / batches;
                        let spread = self.squares[pixel][which][channel] / batches - mean * mean;
                        (spread.max(0.0) / (batches - 1.0).max(1.0)).sqrt() as f32
                    })
                })
                .collect()
        };
        ReferenceLight {
            width: request.width,
            height: request.height,
            samples: self.batches * request.samples,
            total_error: error(0, PARTS),
            direct_error: error(1, PARTS - 1),
            parts: std::array::from_fn(|part| {
                self.parts
                    .iter()
                    .map(|pixel| pixel[part].map(|sum| (sum / batches) as f32))
                    .collect()
            }),
            progress,
        }
    }
}

impl Renderer {
    /// Why the device cannot render a reference: what refuses its rays.
    pub fn ray_reference_refusal(&self) -> Option<(SettingRefusal, String)> {
        crate::ray_scene::refusal(&self.gpu)
    }

    /// Render the reference of the composition's first primary view at
    /// `time_seconds` (the observer's, when one is set), telling
    /// `on_progress` of every batch. The scene stands still as the last frame
    /// left it. Waits for the device throughout: for tools and tests.
    pub fn render_reference(
        &mut self,
        request: ReferenceRequest,
        time_seconds: f64,
        mut on_progress: impl FnMut(&ReferenceProgress),
    ) -> Result<ReferenceLight, String> {
        if let Some((_, detail)) = self.ray_reference_refusal() {
            return Err(detail);
        }
        let request = ReferenceRequest {
            samples: request.samples.max(1),
            batches: request.batches.max(2),
            surfaces: request.surfaces.max(1),
            ..request
        };
        let size = (request.width, request.height);
        let mut primary = self
            .primary_overlay_camera(time_seconds, size)
            .ok_or("the scene has no primary camera")?;
        if let Some(observer) = self.observer_pose() {
            primary.pose = observer;
        }
        let camera = camera::camera_matrices(primary.pose, &primary.projection, primary.aspect);
        self.ray_reference_wanted = true;
        let (reading, output_height) = (self.reading, self.output_height);
        self.reading = true;
        self.output_height = request.height;
        let light = self
            .settle_reference(&camera)
            .and_then(|()| RayReference::new(&self.gpu, request))
            .and_then(|reference| {
                self.ray_reference = Some(reference);
                self.gather_reference(&request, camera, &mut on_progress)
            });
        self.ray_reference = None;
        self.ray_reference_wanted = false;
        self.reading = reading;
        self.output_height = output_height;
        light
    }

    /// Wait until the scene's textures, meshes, acceleration structures and
    /// sky light are all there.
    fn settle_reference(&mut self, camera: &CameraMatrices) -> Result<(), String> {
        self.settle_prepared();
        for _ in 0..SETTLE_FRAMES {
            self.prepare();
            let clear = self.environment_clear();
            let captured = self.capture_sky(camera, None, clear);
            self.gpu.wait();
            let waiting = self
                .ray_scene_readout()
                .is_none_or(|scene| scene.refused.is_some() || scene.waiting > 0);
            if !waiting && !captured && !self.sky_light_unfinished() {
                // Once more, so its rows are of all that finished.
                self.prepare();
                return Ok(());
            }
        }
        Err(format!(
            "the scene the rays trace was not built after {SETTLE_FRAMES} frames"
        ))
    }

    fn gather_reference(
        &mut self,
        request: &ReferenceRequest,
        camera: CameraMatrices,
        on_progress: &mut dyn FnMut(&ReferenceProgress),
    ) -> Result<ReferenceLight, String> {
        let pixels = request.width as usize * request.height as usize;
        let mut gathered = Gathered::new(pixels);
        let mut progress = Vec::with_capacity(request.batches as usize);
        for batch in 0..request.batches {
            let shift = batch_shift(request.seed, batch);
            for sample in 0..request.samples {
                self.draw_reference_sample(
                    batch * request.samples + sample,
                    camera,
                    jitter(sample, shift),
                )?;
                if sample % SAMPLES_IN_FLIGHT == SAMPLES_IN_FLIGHT - 1 {
                    self.gpu.wait();
                }
            }
            let reference = self.ray_reference.as_ref().expect("made for these");
            let sums = reference.take_batch(&self.gpu)?;
            gathered.add(&sums, request.samples);
            let step = gathered.progress(request.samples);
            on_progress(&step);
            progress.push(step);
        }
        Ok(gathered.finish(request, progress))
    }

    fn draw_reference_sample(
        &mut self,
        sample: u32,
        camera: CameraMatrices,
        jitter: glam::Vec2,
    ) -> Result<(), String> {
        let mut reference = self.ray_reference.take().expect("made for these");
        reference.sample = sample;
        // Clones, so the renderer holds the reference while the view draws.
        let color = reference.targets.color_layers[0][0].clone();
        let depth = reference.targets.depth_layers[0].clone();
        let (width, height) = reference.targets.size;
        let view = ViewPass {
            target: TargetView {
                color: &color,
                depth: &depth,
                format: SURFACE_FORMATS[0],
                samples: 1,
                width,
                height,
            },
            viewport: PixelRect::whole(width, height),
            camera,
            layer: ViewLayer::World,
            start: PassStart::Target,
            clear: [0.0; 4],
            sky: false,
            backdrop: None,
            held: None,
            camera_id: None,
            overlays: None,
            jitter: Some(jitter),
            motion: None,
            reconstruct: None,
            render_scale: 1.0,
        };
        self.ray_reference = Some(reference);
        self.encode_view(view);
        match self
            .ray_reference
            .as_mut()
            .and_then(|reference| reference.failed.take())
        {
            Some(failed) => Err(failed),
            None => Ok(()),
        }
    }

    /// A path from each pixel's surface, after `encode_reference` drew them.
    pub(crate) fn trace_reference(&mut self, reference: &mut RayReference, view: &ViewPass<'_>) {
        if !self.refresh_ray_trace_group() {
            reference.failed = Some("the scene the rays trace is not built".to_owned());
            return;
        }
        if reference.pipelines.is_none() {
            reference.pipelines = Some(self.make_reference_pipelines(&reference.layout));
        }
        if reference.lights.is_none() {
            match self.list_reference_lights(reference, view) {
                Ok(lights) => {
                    reference.group = Some(reference.make_group(
                        &self.gpu.device,
                        &lights.area,
                        &lights.environment,
                    ));
                    reference.lights = Some(lights);
                }
                Err(error) => {
                    reference.failed = Some(error);
                    return;
                }
            }
        }
        let lights = reference.lights.as_ref().expect("listed above");
        self.write_reference_params(
            reference,
            view,
            (lights.triangles, lights.side, lights.power),
        );
        let (Some(pipelines), Some(group)) = (&reference.pipelines, &reference.group) else {
            return;
        };
        let (width, height) = reference.targets.size;
        self.dispatch_reference(
            &pipelines.trace,
            group,
            (
                width.div_ceil(PIXEL_WORKGROUP),
                height.div_ceil(PIXEL_WORKGROUP),
            ),
        );
    }

    fn dispatch_reference(
        &self,
        pipeline: &wgpu::ComputePipeline,
        group: &wgpu::BindGroup,
        groups: (u32, u32),
    ) {
        let rays = self
            .ray_shadows
            .as_ref()
            .and_then(crate::ray_shadows::RayShadows::trace_group);
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("render-wgpu reference"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &self.frame_bind_group, &[]);
            pass.set_bind_group(1, group, &[]);
            pass.set_bind_group(4, rays, &[]);
            pass.dispatch_workgroups(groups.0, groups.1, 1);
        }
        self.gpu.queue.submit([encoder.finish()]);
    }

    fn write_reference_params(
        &self,
        reference: &RayReference,
        view: &ViewPass<'_>,
        (triangles, side, power): (u32, u32, f32),
    ) {
        let mut rows = Vec::new();
        self.world_light_rows(&mut rows);
        let lights = light_rows(&rows, crate::frame::LIGHT_ROW_FLOATS);
        let request = &reference.request;
        let camera = view.drawn_camera();
        let inverse = camera.view_proj.as_dmat4().inverse().as_mat4();
        let mut words = [0u32; (PARAMS_BYTES / 4) as usize];
        words[..16].copy_from_slice(&inverse.to_cols_array().map(f32::to_bits));
        words[16..19].copy_from_slice(&camera.eye.to_array().map(f32::to_bits));
        words[19] = self.sun_spread().to_bits();
        words[20..24].copy_from_slice(&[
            request.width,
            request.height,
            reference.sample,
            request.seed,
        ]);
        words[24..28].copy_from_slice(&[request.surfaces, triangles, side, request.lobes.bits()]);
        words[28] = power.to_bits();
        words[32..35].copy_from_slice(&lights.ambient.map(f32::to_bits));
        words[36..39].copy_from_slice(&lights.sky.map(f32::to_bits));
        words[40..43].copy_from_slice(&lights.ground.map(f32::to_bits));
        self.gpu
            .queue
            .write_buffer(&reference.params, 0, bytemuck::cast_slice(&words));
    }

    /// Where every emissive triangle stands and what each texel of the sky
    /// gives, as the shader finds them, weighed into tables.
    fn list_reference_lights(
        &self,
        reference: &RayReference,
        view: &ViewPass<'_>,
    ) -> Result<Lights, String> {
        let device = &self.gpu.device;
        let emissive: &[EmissivePart] = self
            .ray_shadows
            .as_ref()
            .map_or(&[], |shadows| &shadows.glow.parts);
        // A volume's glowing cells are left to the rays that meet them.
        let emissive = emissive.iter().filter_map(|part| match &part.lamp {
            Lamp::Triangles(shares, _) => Some((part, shares.triangles())),
            Lamp::Faces(..) => None,
        });
        let triangles: usize = (emissive.clone())
            .map(|(_, triangles)| triangles as usize)
            .sum();
        let side = if self.sky_light_shown() {
            crate::sky_light::SKY_CUBE_SIZE
        } else {
            0
        };
        let texels = 6 * (side * side) as usize;
        let area_bytes = (triangles * AREA_LIGHT_FLOATS * 4) as u64;
        if area_bytes > self.gpu.storage_binding_bytes() {
            return Err(format!(
                "{triangles} emissive triangles are more than the device binds"
            ));
        }
        let area = storage(
            device,
            "render-wgpu reference area lights",
            triangles.max(1) * AREA_LIGHT_FLOATS,
        );
        let environment = storage(
            device,
            "render-wgpu reference sky",
            texels.max(1) * SKY_TEXEL_FLOATS,
        );
        let mut placed: Vec<f32> = Vec::with_capacity(triangles * AREA_LIGHT_FLOATS);
        for (part, triangles) in emissive {
            for triangle in 0..triangles {
                placed.extend(part.rows.iter().flatten());
                placed.extend([part.part, triangle, 0, 0].map(f32::from_bits));
            }
        }
        if !placed.is_empty() {
            self.gpu
                .queue
                .write_buffer(&area, 0, bytemuck::cast_slice(&placed));
        }
        self.write_reference_params(reference, view, (triangles as u32, side, 0.0));
        let group = reference.make_group(device, &area, &environment);
        let pipelines = reference.pipelines.as_ref().expect("made before");
        let groups = |count: usize| {
            let groups = (count as u32).div_ceil(LIST_WORKGROUP);
            (
                groups.min(MOST_WORKGROUPS),
                groups.div_ceil(MOST_WORKGROUPS),
            )
        };
        if triangles > 0 {
            self.dispatch_reference(&pipelines.list_area_lights, &group, groups(triangles));
        }
        if texels > 0 {
            self.dispatch_reference(&pipelines.list_environment, &group, groups(texels));
        }

        let mut rows = self.read_reference(&area, triangles * AREA_LIGHT_FLOATS)?;
        let power = weigh_triangles(&mut rows);
        let mut sky = self.read_reference(&environment, texels * SKY_TEXEL_FLOATS)?;
        let lit = weigh_sky(&mut sky, side);
        for (buffer, floats) in [(&area, &rows), (&environment, &sky)] {
            if !floats.is_empty() {
                self.gpu
                    .queue
                    .write_buffer(buffer, 0, bytemuck::cast_slice(floats));
            }
        }
        Ok(Lights {
            area,
            environment,
            triangles: if power > 0.0 { triangles as u32 } else { 0 },
            side: if lit { side } else { 0 },
            power: if power > 0.0 {
                (1.0 / power) as f32
            } else {
                0.0
            },
        })
    }

    fn read_reference(&self, source: &wgpu::Buffer, floats: usize) -> Result<Vec<f32>, String> {
        if floats == 0 {
            return Ok(Vec::new());
        }
        let staging = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render-wgpu reference readback"),
            size: floats as u64 * 4,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(source, 0, &staging, 0, staging.size());
        self.gpu.queue.submit([encoder.finish()]);
        read_mapped(&self.gpu, &staging)
    }

    fn make_reference_pipelines(&mut self, layout: &wgpu::BindGroupLayout) -> Pipelines {
        let device = &self.gpu.device;
        let module = self
            .layouts
            .shaders
            .module(device, Entry::RayReference, Features::RAY_TRACE)
            .expect("the offline reference composes");
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu reference"),
            bind_group_layouts: &[
                Some(&self.layouts.frame),
                Some(layout),
                None,
                None,
                self.layouts.ray.as_ref(),
            ],
            immediate_size: 0,
        });
        let pipeline = |entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("render-wgpu reference"),
                layout: Some(&layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        Pipelines {
            trace: pipeline("trace_reference"),
            list_area_lights: pipeline("list_area_lights"),
            list_environment: pipeline("list_environment"),
        }
    }

    /// What a reference of the scene as it stands leaves out.
    pub fn reference_gaps(&self) -> ReferenceGaps {
        let mut gaps = ReferenceGaps::default();
        let environment = &self.tables.environment;
        gaps.sprites = self.tables.sprites.len() as u32;
        gaps.particles = !self.particles.is_empty();
        gaps.splats = self.has_splats();
        gaps.sea_from_below = self.ocean.as_ref().is_some_and(|sea| sea.below());
        gaps.precipitation = environment.precipitation.is_some();
        gaps.ghost_plates = self.ghosts.len() as u32;
        gaps.fog = environment.fog != Default::default();
        gaps.volumetric_fog = environment.volumetric_fog.density > 0.0;
        let maps = [
            Features::NORMAL_MAP,
            Features::EMISSIVE_MAP,
            Features::OCCLUSION_MAP,
            Features::ORM_MAP,
            Features::TRIPLANAR,
            Features::TERRAIN_LAYERS,
            Features::LAYER_WEIGHTS,
            Features::STOCHASTIC_TILING,
        ];
        for state in self.tables.parts.state.iter().filter(|state| state.shown) {
            match state.layer {
                RenderLayer::Viewmodel => gaps.viewmodel_parts += 1,
                RenderLayer::Backdrop => gaps.backdrop_parts += 1,
                _ => {
                    let features = state.class.features;
                    if state.class.blend {
                        gaps.blended_parts += 1;
                    } else if crate::ray_scene::part_mask(state) & crate::ray_scene::MASK_PATH == 0
                    {
                        gaps.parts_casting_nothing += 1;
                    }
                    gaps.mapped_parts += u32::from(maps.iter().any(|map| features.contains(*map)));
                    gaps.morphing_parts += u32::from(
                        features.contains(Features::MORPH)
                            && !features.contains(Features::TERRAIN_PAGE),
                    );
                    gaps.product_shaded_parts += u32::from(features.product() != 0);
                    gaps.leaf_parts += u32::from(features.contains(Features::FOLIAGE));
                    gaps.card_parts += u32::from(features.contains(Features::IMPOSTOR));
                    gaps.unlit_parts += u32::from(features.contains(Features::UNLIT));
                }
            }
        }
        if let Some(scene) = &self.ray_scene {
            let scene = scene.readout();
            gaps.copy_reach = scene.reach;
            gaps.copies_dropped = scene.dropped_instances;
        }
        gaps
    }

    fn sky_light_shown(&self) -> bool {
        self.tables
            .environment
            .sky_light
            .is_some_and(|light| light.intensity > 0.0)
            && self.sky_light.built()
    }
}

/// Weigh the triangles `list_area_lights` placed by their power, but those of
/// cut-out materials, and write their table into them. Their whole power.
fn weigh_triangles(rows: &mut [f32]) -> f64 {
    let (rows, _) = rows.as_chunks_mut::<AREA_LIGHT_FLOATS>();
    let vector = |row: &[f32; AREA_LIGHT_FLOATS], at: usize| {
        Vec3::new(row[at], row[at + 1], row[at + 2]).as_dvec3()
    };
    let weights: Vec<f64> = rows
        .iter()
        .map(|row| {
            let masked = row[11] > 0.0;
            let area = 0.5 * vector(row, 4).cross(vector(row, 8)).length();
            if masked {
                0.0
            } else {
                luminance(&row[12..15]) * area
            }
        })
        .collect();
    let total: f64 = weights.iter().sum();
    if total <= 0.0 {
        return 0.0;
    }
    for ((row, weight), (keeps, other)) in rows.iter_mut().zip(&weights).zip(alias_table(&weights))
    {
        row[3] = keeps;
        row[7] = f32::from_bits(other);
        // Its share of the power over its area.
        row[15] = if *weight > 0.0 {
            (luminance(&row[12..15]) / total) as f32
        } else {
            0.0
        };
    }
    total
}

/// Weigh the sky's texels by the light each sends, and write their table over
/// their radiance. Whether any sends light.
fn weigh_sky(texels: &mut [f32], side: u32) -> bool {
    let (texels, _) = texels.as_chunks_mut::<SKY_TEXEL_FLOATS>();
    let centre = |at: u32| (2.0 * f64::from(at) + 1.0) / f64::from(side) - 1.0;
    let weights: Vec<f64> = texels
        .iter()
        .enumerate()
        .map(|(index, texel)| {
            let index = index as u32;
            let (u, v) = (centre(index % side), centre(index / side % side));
            luminance(&texel[..3]) / (1.0 + u * u + v * v).powf(1.5)
        })
        .collect();
    let total: f64 = weights.iter().sum();
    if total <= 0.0 {
        return false;
    }
    for ((texel, weight), (keeps, other)) in
        texels.iter_mut().zip(&weights).zip(alias_table(&weights))
    {
        *texel = [keeps, f32::from_bits(other), (weight / total) as f32, 0.0];
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_alias_table_picks_each_entry_by_its_weight() {
        let weights = [0.0, 3.0, 1.0, 0.5, 10.0, 0.0, 2.5];
        let total: f64 = weights.iter().sum();
        let mut picked = vec![0.0; weights.len()];
        for (at, (keeps, other)) in alias_table(&weights).into_iter().enumerate() {
            picked[at] += f64::from(keeps) / weights.len() as f64;
            picked[other as usize] += (1.0 - f64::from(keeps)) / weights.len() as f64;
        }
        for (picked, weight) in picked.iter().zip(weights) {
            assert!((picked - weight / total).abs() < 1e-6, "{picked} {weight}");
        }
    }

    #[test]
    fn batches_give_their_mean_and_the_error_of_it() {
        // One pixel whose batches hold 2, 4, 6 and 8 as direct light, of two
        // samples each.
        let mut gathered = Gathered::new(1);
        for value in [2.0f32, 4.0, 6.0, 8.0] {
            let mut sums = [[0.0; 4]; PARTS];
            sums[1] = [2.0 * value, 0.0, 0.0, 0.0];
            gathered.add(&sums, 2);
        }
        let step = gathered.progress(2);
        // Even batches mean 4, odd ones 6: half the difference is 1.
        assert!((step.halves_rms - (1.0f64 / 3.0).sqrt()).abs() < 1e-9);
        let light = gathered.finish(
            &ReferenceRequest {
                width: 1,
                height: 1,
                samples: 2,
                ..Default::default()
            },
            vec![step],
        );
        assert_eq!(light.samples, 8);
        assert_eq!(light.light(ReferencePart::Total)[0][0], 5.0);
        // The sample deviation over the root of 4: sqrt(20 / 3) / 2.
        let expected = (20.0f32 / 3.0).sqrt() / 2.0;
        assert!((light.total_error[0][0] - expected).abs() < 1e-5);
        assert!((light.direct_error[0][0] - expected).abs() < 1e-5);
    }
}
