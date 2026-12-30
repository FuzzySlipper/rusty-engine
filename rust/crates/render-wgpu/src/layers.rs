//! A layered material's terrain layer arrays (`material.wgsl` `layer_albedo`,
//! `layer_normal` and `layer_params`): every layer's base texture, layer 0
//! the material's own, as one slice of an array at the largest layer's
//! size, and the same for their normal maps, so a pixel samples any four of
//! up to 32 layers by index. Made when the material's bind group is, on the
//! GPU: each layer's texture drawn into its slice, then each mip level
//! averaged from the one above. The arrays hold copies of the layers'
//! textures; a material without normal maps binds the flat default for
//! them.

use crate::apply::MaterialParams;
use crate::tables::GpuTexture;

/// The floats of `rusty::types::TerrainLayerUniform`: each layer's tile,
/// sample rect and look, the normal scales four to a vec4, and the settings.
const UNIFORM_FLOATS: usize = (render_model::MAX_TERRAIN_LAYERS * 3 + 8 + 1) * 4;
const RECT_START: usize = render_model::MAX_TERRAIN_LAYERS * 4;
const LOOK_START: usize = RECT_START * 2;
const SCALE_START: usize = RECT_START * 3;
const SETTINGS_START: usize = SCALE_START + 32;

const ALBEDO_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const NORMAL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// The flat normal a layer without a normal map reads.
const FLAT_NORMAL: wgpu::Color = wgpu::Color {
    r: 0.5,
    g: 0.5,
    b: 1.0,
    a: 1.0,
};

/// The look of a layer that draws in the material's own colour and roughness.
const AS_THE_BASE: [f32; 4] = [1.0, 1.0, 1.0, 0.0];

/// What a material binds at its layer bindings.
pub(crate) struct LayerArrays {
    pub albedo: wgpu::TextureView,
    pub normal: wgpu::TextureView,
    pub params: wgpu::Buffer,
}

/// The pipelines that fill layer arrays, and the arrays a material without
/// layers binds: one white slice, one flat normal slice.
pub(crate) struct LayerBuilder {
    layout: wgpu::BindGroupLayout,
    albedo: wgpu::RenderPipeline,
    normal: wgpu::RenderPipeline,
    repeat: wgpu::Sampler,
    clamp: wgpu::Sampler,
    pub defaults: LayerArrays,
}

/// What an array's slices hold: colours, averaged in linear light, or data.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Images {
    Color,
    Data,
}

/// All of an array, to bind.
pub(crate) fn array_view(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some("render-wgpu layer arrays"),
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    })
}

/// Where a texture is in an array, in the texels of its first level.
/// `pad` is the border reserved around it on each side along `(x, y)` (0 along
/// any axis that fills the slice as a repeating map, or for clamped maps).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    pub slice: u32,
    pub corner: (u32, u32),
    pub size: (u32, u32),
    pub pad: (u32, u32),
}

/// One layer to draw into a slice: its texture and normal map.
pub(crate) struct LayerSource<'a> {
    pub texture: &'a GpuTexture,
    pub normal: Option<&'a GpuTexture>,
}

impl LayerBuilder {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("render-wgpu layer arrays"),
            source: wgpu::ShaderSource::Wgsl(include_str!("layers.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-wgpu layer arrays"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-wgpu layer arrays"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |format: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("render-wgpu layer arrays"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_layer"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_layer"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let sampler = |mode: wgpu::AddressMode| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("render-wgpu layer arrays"),
                address_mode_u: mode,
                address_mode_v: mode,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            })
        };
        let defaults = LayerArrays {
            albedo: single_slice(device, queue, ALBEDO_FORMAT, [255; 4]),
            normal: single_slice(device, queue, NORMAL_FORMAT, [128, 128, 255, 255]),
            params: crate::gpu::buffer_init(
                device,
                &wgpu::util::BufferInitDescriptor {
                    label: Some("render-wgpu layer arrays"),
                    contents: bytemuck::cast_slice(&uniform(None)),
                    usage: wgpu::BufferUsages::UNIFORM,
                },
            ),
        };
        Self {
            albedo: pipeline(ALBEDO_FORMAT),
            normal: pipeline(NORMAL_FORMAT),
            layout,
            repeat: sampler(wgpu::AddressMode::Repeat),
            clamp: sampler(wgpu::AddressMode::ClampToEdge),
            defaults,
        }
    }

    /// `params`' layer arrays from `layers` (layer 0 first, each layer's
    /// texture retained), or None when the device has no room for them,
    /// and the material then draws its own maps alone.
    pub fn build(
        &self,
        gpu: &crate::Gpu,
        label: &str,
        params: &MaterialParams,
        layers: &[LayerSource<'_>],
    ) -> Option<LayerArrays> {
        let (width, height) = layers.iter().fold((1, 1), |(width, height), layer| {
            (
                width.max(layer.texture.size.0),
                height.max(layer.texture.size.1),
            )
        });
        let albedo = self.array(
            gpu,
            label,
            Images::Color,
            (width, height),
            layers.iter().map(|layer| Some(layer.texture)),
        )?;
        let normal = if layers.iter().any(|layer| layer.normal.is_some()) {
            self.array(
                gpu,
                label,
                Images::Data,
                (width, height),
                layers.iter().map(|layer| layer.normal),
            )?
        } else {
            self.defaults.normal.clone()
        };
        let params = crate::gpu::buffer_init(
            &gpu.device,
            &wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: bytemuck::cast_slice(&uniform(Some(params))),
                usage: wgpu::BufferUsages::UNIFORM,
            },
        );
        Some(LayerArrays {
            albedo,
            normal,
            params,
        })
    }

    /// An array of a slice per source at `size` with every mip level: each
    /// source drawn into its slice (a missing one flat), then each level
    /// averaged from the one above.
    fn array<'a>(
        &self,
        gpu: &crate::Gpu,
        label: &str,
        images: Images,
        size: (u32, u32),
        sources: impl ExactSizeIterator<Item = Option<&'a GpuTexture>>,
    ) -> Option<wgpu::TextureView> {
        let slices = sources.len() as u32;
        let levels = size.0.max(size.1).ilog2() + 1;
        let texture = self.slices(gpu, label, images, size, slices, levels)?;
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) });
        for (slice, source) in (0..slices).zip(sources) {
            let source = source.map(|source| {
                let sampler = if source.repeat {
                    &self.repeat
                } else {
                    &self.clamp
                };
                (source, sampler)
            });
            self.fill(&gpu.device, &mut encoder, images, &texture, slice, source);
        }
        gpu.queue.submit([encoder.finish()]);
        Some(array_view(&texture))
    }

    /// An array of `slices` slices at `size` with `levels` mip levels, for
    /// [`Self::copy_into`]; none where the device has no room for it.
    pub fn slices(
        &self,
        gpu: &crate::Gpu,
        label: &str,
        images: Images,
        (width, height): (u32, u32),
        slices: u32,
        levels: u32,
    ) -> Option<wgpu::Texture> {
        crate::gpu::allocating(&gpu.device, || {
            gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: slices,
                },
                mip_level_count: levels,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: match images {
                    Images::Color => ALBEDO_FORMAT,
                    Images::Data => NORMAL_FORMAT,
                },
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_DST
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            })
        })
        .ok()
    }

    /// Copy `source` to its `place` in an array, each level the array has of
    /// it as the texture has it, filling a 1-texel wrap or clamp gutter around
    /// each level when `place.pad > 0`.
    pub fn copy_into(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        images: Images,
        array: &wgpu::Texture,
        place: Place,
        source: &GpuTexture,
    ) {
        let levels = match &source.mipped {
            Some(_) => place.levels(),
            None => 1,
        };
        // The place has the texture's texels one for one when its stored size
        // matches `source.size` (power-of-two or already mip-aligned). wgpu
        // gives each pass a command buffer and keeps them with the encoder for
        // its next use: passes for tens of maps would hold tens of megabytes of
        // the driver's for good.
        let copied = source.size == place.size
            && source.texture.format() == array.format()
            && (source.texture.usage()).contains(wgpu::TextureUsages::COPY_SRC)
            && source.texture.mip_level_count() >= levels;
        let copy_with_gutter = |encoder: &mut wgpu::CommandEncoder,
                                src: &wgpu::Texture,
                                src_level: u32,
                                dst_level: u32,
                                [x, y, width, height]: [u32; 4]| {
            let mut blit = |origin_src: (u32, u32), origin_dst: (u32, u32), w: u32, h: u32| {
                encoder.copy_texture_to_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: src,
                        mip_level: src_level,
                        origin: wgpu::Origin3d {
                            x: origin_src.0,
                            y: origin_src.1,
                            z: 0,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyTextureInfo {
                        texture: array,
                        mip_level: dst_level,
                        origin: wgpu::Origin3d {
                            x: origin_dst.0,
                            y: origin_dst.1,
                            z: place.slice,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    crate::target::extent(w, h),
                );
            };
            blit((0, 0), (x, y), width, height);
            let (pad_x, pad_y) = (place.pad.0 > 0, place.pad.1 > 0);
            if !pad_x && !pad_y {
                return;
            }
            let (lx, rx, ty, by) = if source.repeat {
                (width - 1, 0, height - 1, 0)
            } else {
                (0, width - 1, 0, height - 1)
            };
            // Four edges and four corners: a 1-texel gutter along each padded
            // axis for hardware bilinear filtering.
            if pad_x {
                blit((lx, 0), (x - 1, y), 1, height);
                blit((rx, 0), (x + width, y), 1, height);
            }
            if pad_y {
                blit((0, ty), (x, y - 1), width, 1);
                blit((0, by), (x, y + height), width, 1);
            }
            if pad_x && pad_y {
                blit((lx, ty), (x - 1, y - 1), 1, 1);
                blit((rx, ty), (x + width, y - 1), 1, 1);
                blit((lx, by), (x - 1, y + height), 1, 1);
                blit((rx, by), (x + width, y + height), 1, 1);
            }
        };
        let scratch = (!copied
            && (place.pad != (0, 0) || place.size != (array.width(), array.height())))
            .then(|| {
                device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("render-wgpu layer gutter scratch"),
                    size: crate::target::extent(place.size.0, place.size.1),
                    mip_level_count: levels,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: array.format(),
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::COPY_SRC
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
            });
        let sampler = if source.repeat {
            &self.repeat
        } else {
            &self.clamp
        };
        for level in 0..levels {
            let [x, y, width, height] =
                [place.corner.0, place.corner.1, place.size.0, place.size.1]
                    .map(|length| length >> level);
            if copied {
                copy_with_gutter(
                    encoder,
                    &source.texture,
                    level,
                    level,
                    [x, y, width, height],
                );
                continue;
            }
            if let Some(scratch) = &scratch {
                let from = if level == 0 {
                    source.texture.create_view(&wgpu::TextureViewDescriptor {
                        label: Some("render-wgpu layer arrays"),
                        base_mip_level: 0,
                        mip_level_count: Some(1),
                        ..Default::default()
                    })
                } else {
                    scratch.create_view(&wgpu::TextureViewDescriptor {
                        label: Some("render-wgpu layer gutter scratch"),
                        base_mip_level: level - 1,
                        mip_level_count: Some(1),
                        ..Default::default()
                    })
                };
                let target = scratch.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("render-wgpu layer gutter scratch"),
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..Default::default()
                });
                self.draw(
                    device,
                    encoder,
                    images,
                    &target,
                    Some((from, sampler)),
                    None,
                );
                copy_with_gutter(encoder, scratch, level, level, [x, y, width, height]);
            } else {
                let from = if level == 0 {
                    source.texture.create_view(&wgpu::TextureViewDescriptor {
                        label: Some("render-wgpu layer arrays"),
                        base_mip_level: 0,
                        mip_level_count: Some(1),
                        ..Default::default()
                    })
                } else {
                    slice_level(array, place.slice, level - 1)
                };
                self.draw(
                    device,
                    encoder,
                    images,
                    &slice_level(array, place.slice, level),
                    Some((from, sampler)),
                    Some((place, level)),
                );
            }
        }
    }

    /// Draw `source` through its sampler over a slice (flat without one),
    /// then each mip level from the one above.
    fn fill(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        images: Images,
        texture: &wgpu::Texture,
        slice: u32,
        source: Option<(&GpuTexture, &wgpu::Sampler)>,
    ) {
        let level = |level: u32| slice_level(texture, slice, level);
        let source = source.map(|(source, sampler)| (source.view.clone(), sampler));
        self.draw(device, encoder, images, &level(0), source, None);
        for down in 1..texture.mip_level_count() {
            let above = (level(down - 1), &self.clamp);
            self.draw(device, encoder, images, &level(down), Some(above), None);
        }
    }

    /// Fill `target`, or what a place takes up of a level and leave the rest,
    /// from `source` through its sampler, or with the flat normal without
    /// one.
    fn draw(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        images: Images,
        target: &wgpu::TextureView,
        source: Option<(wgpu::TextureView, &wgpu::Sampler)>,
        within: Option<(Place, u32)>,
    ) {
        let pipeline = match images {
            Images::Color => &self.albedo,
            Images::Data => &self.normal,
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("render-wgpu layer arrays"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: match within {
                        Some(_) => wgpu::LoadOp::Load,
                        None => wgpu::LoadOp::Clear(FLAT_NORMAL),
                    },
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let Some((view, sampler)) = source else {
            return;
        };
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu layer arrays"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        if let Some((place, level)) = within {
            let [x, y, width, height] =
                [place.corner.0, place.corner.1, place.size.0, place.size.1]
                    .map(|length| (length >> level) as f32);
            pass.set_viewport(x, y, width, height, 0.0, 1.0);
        }
        pass.draw(0..3, 0..1);
    }
}

/// Level `level` of slice `slice`, to draw into or sample.
fn slice_level(texture: &wgpu::Texture, slice: u32, level: u32) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some("render-wgpu layer arrays"),
        dimension: Some(wgpu::TextureViewDimension::D2),
        base_mip_level: level,
        mip_level_count: Some(1),
        base_array_layer: slice,
        array_layer_count: Some(1),
        ..Default::default()
    })
}

/// A one-texel, one-slice array of `pixel`.
fn single_slice(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    format: wgpu::TextureFormat,
    pixel: [u8; 4],
) -> wgpu::TextureView {
    use wgpu::util::DeviceExt;
    device
        .create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("render-wgpu layer arrays"),
                size: crate::target::extent(1, 1),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &pixel,
        )
        .create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        })
}

/// `rusty::types::TerrainLayerUniform` for `params`' layers, layer 0 the
/// material's own surface and normal scale. A slot without a layer keeps a
/// unit tiling: a zero scale would make a sample's uv NaN.
fn uniform(params: Option<&MaterialParams>) -> [f32; UNIFORM_FLOATS] {
    let mut floats = [0f32; UNIFORM_FLOATS];
    for layer in 0..render_model::MAX_TERRAIN_LAYERS {
        floats[layer * 4..layer * 4 + 2].copy_from_slice(&[1.0, 1.0]);
        floats[RECT_START + layer * 4 + 2..RECT_START + layer * 4 + 4].copy_from_slice(&[1.0, 1.0]);
        floats[LOOK_START + layer * 4..LOOK_START + layer * 4 + 4].copy_from_slice(&AS_THE_BASE);
    }
    floats[SETTINGS_START] = 1.0;
    floats[SETTINGS_START + 1] = 1.0;
    let Some(params) = params else {
        return floats;
    };
    let own = params.voxel_surface.map(|surface| {
        (
            surface,
            params.maps.normal.as_ref().map_or(0.0, |(_, scale)| *scale),
            AS_THE_BASE,
        )
    });
    let layers = params.terrain_layers.iter().flat_map(|layers| {
        layers.layers.iter().map(|layer| {
            (
                layer.surface,
                layer.normal.as_ref().map_or(0.0, |(_, scale)| *scale),
                layer.look,
            )
        })
    });
    let mut count = 0;
    for (index, (surface, scale, look)) in own
        .into_iter()
        .chain(layers)
        .take(render_model::MAX_TERRAIN_LAYERS)
        .enumerate()
    {
        count = index + 1;
        let tile = index * 4;
        floats[tile..tile + 2].copy_from_slice(&surface.tile_scale);
        floats[tile + 2..tile + 4].copy_from_slice(&surface.tile_origin);
        let rect = RECT_START + index * 4;
        floats[rect..rect + 2].copy_from_slice(&surface.uv_min);
        floats[rect + 2..rect + 4].copy_from_slice(&surface.uv_max);
        floats[LOOK_START + index * 4..LOOK_START + index * 4 + 4].copy_from_slice(&look);
        floats[SCALE_START + index] = scale;
    }
    if let Some(layers) = &params.terrain_layers {
        floats[SETTINGS_START] = layers.contrast;
    }
    floats[SETTINGS_START + 1] = count.max(1) as f32;
    floats
}
