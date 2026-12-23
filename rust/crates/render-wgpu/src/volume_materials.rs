//! What voxel volumes' cells are made of (`rusty::volume_material`): a run of
//! rows a material, and the materials' maps as slices of four arrays, so one
//! draw's cells may be of any of them.
//!
//! A material is here while a volume names it, at a place that does not
//! change. It is read as any part would draw it, but for what a cell has not
//! got: it draws opaque with the standard shading, whatever its alpha, its
//! product shader or its terrain layers. A material that is not defined draws
//! in its fallback hue, as a mesh's slot does.
//!
//! The arrays are as large as their largest map, a smaller one drawn up to
//! that size, and have a few slices to spare: a material an edit brings in
//! draws its maps into those.

use std::collections::{BTreeSet, HashMap};

use crate::apply::{instance_colors, slot_color, MaterialParams};
use crate::layers::{array_view, Images, LayerArrays, LayerBuilder};
use crate::tables::{GpuTexture, Tables};
use crate::volumes::{Row, Rows, NO_SLOT};
use crate::Gpu;

/// `rusty::volume_material` `MATERIAL_ROWS`.
const MATERIAL_ROWS: u32 = 6;
const MATERIAL_UNLIT: u32 = 1;
const MATERIAL_KEEPS_DRY: u32 = 2;
const MATERIAL_ORM: u32 = 4;
const MATERIAL_MAP_BITS: u32 = 8;
const MAP_REPEATS: u32 = 1;
const MAP_NEAREST: u32 = 2;
const MAP_ONE_LEVEL: u32 = 4;
/// Slices an array is made in steps of, so one more map seldom makes it anew.
const SLICE_STEP: u32 = 4;

/// The base, normal, occlusion (with roughness and metalness, or without) and
/// emission maps, in `VolumeMaterial.maps`' order.
const MAPS: [Images; 4] = [Images::Color, Images::Data, Images::Data, Images::Color];

/// A material volumes name.
struct Named {
    id: String,
    /// How many of the volumes' materials it is.
    uses: u32,
    /// Its hue while it is not defined.
    fallback: u16,
}

/// One of the arrays.
struct MapArray {
    texture: Option<wgpu::Texture>,
    view: wgpu::TextureView,
    size: (u32, u32),
    /// The map each slice holds, and the texture it was drawn from: one
    /// defined again has another.
    slices: Vec<Option<(String, wgpu::Texture)>>,
}

pub(crate) struct VolumeMaterials {
    places: HashMap<String, u32>,
    named: Vec<Option<Named>>,
    free: Vec<u32>,
    /// The first of their rows, and how many materials there is room for.
    rows: Option<(u32, u32)>,
    /// Something in them is not in the rows yet.
    changed: bool,
    maps: [MapArray; 4],
    pub smooth: wgpu::Sampler,
    pub repeating: wgpu::Sampler,
    pub nearest: wgpu::Sampler,
}

impl VolumeMaterials {
    pub fn new(gpu: &Gpu, defaults: &LayerArrays) -> Self {
        let sampler = |address, magnified| {
            gpu.device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("render-wgpu volume maps"),
                address_mode_u: address,
                address_mode_v: address,
                mag_filter: magnified,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            })
        };
        let (clamp, repeat) = (wgpu::AddressMode::ClampToEdge, wgpu::AddressMode::Repeat);
        Self {
            places: HashMap::new(),
            named: Vec::new(),
            free: Vec::new(),
            rows: None,
            changed: false,
            maps: MAPS.map(|images| MapArray {
                texture: None,
                view: match images {
                    Images::Color => defaults.albedo.clone(),
                    Images::Data => defaults.normal.clone(),
                },
                size: (0, 0),
                slices: Vec::new(),
            }),
            smooth: sampler(clamp, wgpu::FilterMode::Linear),
            repeating: sampler(repeat, wgpu::FilterMode::Linear),
            nearest: sampler(clamp, wgpu::FilterMode::Nearest),
        }
    }

    /// Name material `id`, a volume's `index`th: its place, until it is given
    /// back.
    pub fn take(&mut self, id: &str, index: usize) -> u32 {
        if let Some(&place) = self.places.get(id) {
            if let Some(named) = &mut self.named[place as usize] {
                named.uses += 1;
            }
            return place;
        }
        let place = self.free.pop().unwrap_or_else(|| {
            self.named.push(None);
            self.named.len() as u32 - 1
        });
        self.named[place as usize] = Some(Named {
            id: id.to_owned(),
            uses: 1,
            fallback: index as u16,
        });
        self.places.insert(id.to_owned(), place);
        self.changed = true;
        place
    }

    pub fn give(&mut self, place: u32) {
        let Some(named) = &mut self.named[place as usize] else {
            return;
        };
        named.uses -= 1;
        if named.uses == 0 {
            self.places.remove(&named.id);
            self.named[place as usize] = None;
            self.free.push(place);
        }
    }

    /// The material at `place`.
    pub fn name(&self, place: u32) -> Option<&str> {
        Some(self.named.get(place as usize)?.as_ref()?.id.as_str())
    }

    /// Material `id` is not what it was.
    pub fn changed(&mut self, id: &str) {
        self.changed |= self.places.contains_key(id);
    }

    pub fn views(&self) -> [&wgpu::TextureView; 4] {
        self.maps.each_ref().map(|maps| &maps.view)
    }

    /// Bytes the arrays hold.
    pub fn map_bytes(&self) -> u64 {
        self.maps
            .iter()
            .filter_map(|maps| maps.texture.as_ref())
            .map(|texture| {
                let levels: u64 = (0..texture.mip_level_count())
                    .map(|level| {
                        u64::from((texture.width() >> level).max(1))
                            * u64::from((texture.height() >> level).max(1))
                    })
                    .sum();
                levels * 4 * u64::from(texture.depth_or_array_layers())
            })
            .sum()
    }

    /// Bring the rows and the arrays to the materials as `tables` has them.
    /// Whether an array was made anew, so what binds it is stale.
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        builder: &LayerBuilder,
        tables: &Tables,
        rows: &mut Rows,
    ) -> bool {
        if !std::mem::take(&mut self.changed) {
            return false;
        }
        let looks: Vec<Option<Look>> = self
            .named
            .iter()
            .map(|named| named.as_ref().map(|named| Look::of(named, tables)))
            .collect();
        let mut anew = false;
        for (map, (maps, images)) in self.maps.iter_mut().zip(MAPS).enumerate() {
            let wanted: BTreeSet<&str> = looks
                .iter()
                .flatten()
                .filter_map(|look| look.maps[map].as_deref())
                .collect();
            anew |= maps.hold(gpu, builder, images, &wanted, &tables.textures);
        }
        let count = self.named.len() as u32;
        if self.rows.is_none_or(|(_, room)| room < count) {
            if let Some((start, room)) = self.rows.take() {
                rows.give(start, room * MATERIAL_ROWS);
            }
            let room = count.next_power_of_two();
            self.rows = rows
                .take(gpu, room * MATERIAL_ROWS)
                .map(|start| (start, room));
            if let Some((start, _)) = self.rows {
                rows.write(gpu, 0, &[[start, 0, 0, 0]]);
            }
        }
        if let Some((start, _)) = self.rows {
            let held: Vec<Row> = looks
                .iter()
                .flat_map(|look| match look {
                    Some(look) => look.rows(&self.maps, &tables.textures),
                    None => [[0; 4]; MATERIAL_ROWS as usize],
                })
                .collect();
            rows.write(gpu, start, &held);
        }
        anew
    }
}

impl MapArray {
    /// Hold each of the `wanted` textures in a slice. Whether the array was
    /// made anew.
    fn hold(
        &mut self,
        gpu: &Gpu,
        builder: &LayerBuilder,
        images: Images,
        wanted: &BTreeSet<&str>,
        textures: &HashMap<String, GpuTexture>,
    ) -> bool {
        for slice in &mut self.slices {
            if slice
                .as_ref()
                .is_some_and(|(id, _)| !wanted.contains(id.as_str()))
            {
                *slice = None;
            }
        }
        let most = gpu.device.limits().max_texture_array_layers as usize;
        let wanted: Vec<(&str, &GpuTexture)> = wanted
            .iter()
            .filter_map(|&id| Some((id, textures.get(id)?)))
            .take(most)
            .collect();
        let size = wanted.iter().fold((1, 1), |(width, height), (_, texture)| {
            (width.max(texture.size.0), height.max(texture.size.1))
        });
        let anew = wanted.len() > self.slices.len()
            || (!wanted.is_empty() && (size.0 > self.size.0 || size.1 > self.size.1));
        if anew {
            let slices = (wanted.len() as u32)
                .next_multiple_of(SLICE_STEP)
                .min(most as u32);
            let Some(texture) =
                builder.slices(gpu, "render-wgpu volume maps", images, size, slices)
            else {
                // The materials draw without the maps that are not held.
                return false;
            };
            self.view = array_view(&texture);
            self.texture = Some(texture);
            self.size = size;
            self.slices = vec![None; slices as usize];
        }
        let Some(array) = &self.texture else {
            return false;
        };
        let mut encoder = None;
        for (id, source) in wanted {
            let held = (self.slices.iter())
                .position(|slice| slice.as_ref().is_some_and(|(held, _)| held == id));
            if let Some(at) = held {
                if (self.slices[at].as_ref()).is_some_and(|(_, drawn)| *drawn == source.texture) {
                    continue;
                }
            }
            let Some(at) = held.or_else(|| self.slices.iter().position(Option::is_none)) else {
                continue;
            };
            let encoder = encoder.get_or_insert_with(|| {
                gpu.device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("render-wgpu volume maps"),
                    })
            });
            builder.fill_slice(&gpu.device, encoder, images, array, at as u32, source);
            self.slices[at] = Some((id.to_owned(), source.texture.clone()));
        }
        if let Some(encoder) = encoder {
            gpu.queue.submit([encoder.finish()]);
        }
        anew
    }

    fn slice(&self, id: &str) -> Option<u32> {
        self.slices
            .iter()
            .position(|slice| slice.as_ref().is_some_and(|(held, _)| held == id))
            .map(|at| at as u32)
    }
}

/// A material as its rows say it.
struct Look {
    color: [f32; 3],
    emission: [f32; 3],
    flags: u32,
    roughness: f32,
    metalness: f32,
    normal_scale: f32,
    occlusion: f32,
    /// The tile's scale and origin, and the part of the texture it shows.
    tile: [f32; 4],
    rect: [f32; 4],
    maps: [Option<String>; 4],
}

impl Look {
    fn of(named: &Named, tables: &Tables) -> Self {
        let row = (tables.names.get(&named.id)).and_then(|id| tables.materials.get(id));
        let Some(row) = row else {
            let [r, g, b, _] = slot_color(named.fallback);
            return Self {
                color: [r, g, b],
                emission: [0.0; 3],
                flags: 0,
                roughness: 1.0,
                metalness: 0.0,
                normal_scale: 1.0,
                occlusion: 0.0,
                tile: [1.0, 1.0, 0.0, 0.0],
                rect: [0.0, 0.0, 1.0, 1.0],
                maps: [None, None, None, None],
            };
        };
        let descriptor = &row.descriptor;
        let size = |id: &String| tables.textures.get(id).map(|texture| texture.size);
        let params = MaterialParams::of(descriptor, descriptor.texture.as_ref().and_then(size));
        let ([r, g, b, _], emission) = instance_colors(descriptor, None);
        let (tile, rect) = match (&params.voxel_surface, &descriptor.texture_transform) {
            (Some(surface), _) => {
                let ([width, height], [x, y]) = (surface.tile_scale, surface.tile_origin);
                let ([left, top], [right, bottom]) = (surface.uv_min, surface.uv_max);
                ([width, height, x, y], [left, top, right, bottom])
            }
            (None, Some(transform)) => {
                let tile = transform.scale.map(|scale| 1.0 / scale);
                let origin: [f32; 2] =
                    std::array::from_fn(|axis| -transform.offset[axis] * tile[axis]);
                (
                    [tile[0], tile[1], origin[0], origin[1]],
                    [0.0, 0.0, 1.0, 1.0],
                )
            }
            (None, None) => ([1.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 1.0]),
        };
        let flag = |on: bool, bit: u32| if on { bit } else { 0 };
        let maps = &params.maps;
        Self {
            color: [r, g, b],
            emission,
            flags: flag(params.unlit, MATERIAL_UNLIT)
                | flag(params.keep_dry, MATERIAL_KEEPS_DRY)
                | flag(maps.occlusion_roughness_metalness, MATERIAL_ORM),
            roughness: params.roughness,
            metalness: params.metalness,
            normal_scale: maps.normal.as_ref().map_or(1.0, |(_, scale)| *scale),
            occlusion: maps
                .occlusion
                .as_ref()
                .map_or(0.0, |(_, strength)| *strength),
            tile,
            rect,
            maps: if params.unlit {
                [descriptor.texture.clone(), None, None, None]
            } else {
                [
                    descriptor.texture.clone(),
                    maps.normal.as_ref().map(|(map, _)| map.texture.clone()),
                    maps.occlusion.as_ref().map(|(map, _)| map.texture.clone()),
                    maps.emissive.as_ref().map(|map| map.texture.clone()),
                ]
            },
        }
    }

    fn rows(
        &self,
        arrays: &[MapArray; 4],
        textures: &HashMap<String, GpuTexture>,
    ) -> [Row; MATERIAL_ROWS as usize] {
        let mut slices = [NO_SLOT; 4];
        let mut flags = self.flags;
        for (map, texture) in self.maps.iter().enumerate() {
            let Some(id) = texture else { continue };
            let (Some(slice), Some(texture)) = (arrays[map].slice(id), textures.get(id)) else {
                continue;
            };
            slices[map] = slice;
            let mut bits = 0;
            for (on, bit) in [
                (texture.repeat, MAP_REPEATS),
                (texture.nearest, MAP_NEAREST),
                (texture.mipped.is_none(), MAP_ONE_LEVEL),
            ] {
                bits |= if on { bit } else { 0 };
            }
            flags |= bits << (MATERIAL_MAP_BITS + map as u32 * 3);
        }
        let [r, g, b] = self.color.map(f32::to_bits);
        let [emitted_r, emitted_g, emitted_b] = self.emission.map(f32::to_bits);
        [
            [r, g, b, flags],
            [emitted_r, emitted_g, emitted_b, self.normal_scale.to_bits()],
            [
                self.roughness.to_bits(),
                self.metalness.to_bits(),
                self.occlusion.to_bits(),
                0,
            ],
            self.tile.map(f32::to_bits),
            self.rect.map(f32::to_bits),
            slices,
        ]
    }
}
