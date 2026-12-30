//! What voxel volumes' cells are made of (`rusty::volume_material`): a run of
//! rows a material, and the materials' maps in four arrays, so one draw's
//! cells may be of any of them.
//!
//! A material is here while a volume names it, at a place that does not
//! change. It is read as any part would draw it, but for what a cell has not
//! got: it draws without its terrain layers' weights. The faces of one with a
//! product shader have a draw of their own ([`ProductCells`]), and it is the
//! standard shading of them that rays and the indirect light read here. A
//! material that is not defined draws in its fallback hue, as a mesh's slot
//! does.
//!
//! Each map has a rectangle of an array's slice of its own size, with the
//! levels a surface reads, and is read inside it as its own texture is by a
//! mesh: what else the volumes are made of does not change how it looks. An
//! array's slices are as large as its largest map and smaller ones share them;
//! one a map no longer fits is made anew.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use glam::Vec3;
use render_model::RenderMaterialDescriptor;

use crate::apply::{blends, instance_colors, slot_color, MaterialParams};
use crate::layers::{array_view, Images, LayerArrays, LayerBuilder, Place};
use crate::probes::MaterialMean;
use crate::shaders::Features;
use crate::tables::{CellLook, GpuTexture, Look as Mean, MaterialRow, Tables};
use crate::volumes::{Row, Rows, NO_SLOT};
use crate::Gpu;

/// `rusty::volume_material` `MATERIAL_ROWS`.
const MATERIAL_ROWS: u32 = 9;
const MATERIAL_UNLIT: u32 = 1;
const MATERIAL_KEEPS_DRY: u32 = 2;
const MATERIAL_ORM: u32 = 4;
const MATERIAL_MASKED: u32 = 8;
const MATERIAL_BLENDED: u32 = 16;
const MATERIAL_CASTS: u32 = 32;
const MATERIAL_TWO_SIDED: u32 = 64;
const MATERIAL_TRIPLANAR: u32 = 128;
const MATERIAL_MAP_BITS: u32 = 8;
/// Where the flags hold the roughness up to which it reflects the scene, in
/// 255ths.
const MATERIAL_REFLECTS_SHIFT: u32 = 24;
const MATERIAL_TILED: u32 = 1 << 20;
const MATERIAL_FOLIAGE: u32 = 1 << 21;
const MATERIAL_REFRACTS: u32 = 1 << 22;
const MATERIAL_TINTED_SHADOW: u32 = 1 << 23;
const MAP_REPEATS: u32 = 1;
const MAP_NEAREST: u32 = 2;
const MAP_ONE_LEVEL: u32 = 4;
/// Texels the corners of maps are multiples of.
const CORNER_STEP: u32 = 16;
/// The bits of a map's slice, and of its corner's x in steps.
const SLICE_BITS: u32 = 12;
const CORNER_BITS: u32 = 10;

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

/// A material whose faces of a volume draw apart from the rest, by its product
/// shader (`volume_product.wgsl`).
#[derive(Clone)]
pub(crate) struct ProductCells {
    /// Its place among the volumes' materials.
    pub place: u32,
    /// Its `names` id and its realization.
    pub id: u32,
    pub row: Arc<MaterialRow>,
}

impl PartialEq for ProductCells {
    fn eq(&self, other: &Self) -> bool {
        self.place == other.place && Arc::ptr_eq(&self.row, &other.row)
    }
}

/// What the draw of a volume's faces of `material` compiles in: the material's
/// features, as a mesh of the cells has them.
pub(crate) fn cells_features(material: &MaterialRow) -> Features {
    // No leaf of a volume leans in the wind.
    let features = material.features.without(Features::WIND);
    (features | Features::VERTEX_OCCLUSION | Features::VOLUME)
        .with(Features::BLENDED_CELLS, is_blended(&material.descriptor))
}

fn is_blended(descriptor: &RenderMaterialDescriptor) -> bool {
    let ([.., alpha], _) = instance_colors(descriptor, None);
    alpha < 1.0 || blends(descriptor)
}

/// One of the arrays.
struct MapArray {
    texture: Option<wgpu::Texture>,
    view: wgpu::TextureView,
    held: Vec<Held>,
    reported_overflow: bool,
}

/// A map in its array, and the texture it was drawn from: one defined again
/// has another.
struct Held {
    id: String,
    source: wgpu::Texture,
    place: Place,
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
    pub sampler: wgpu::Sampler,
    /// The device can draw materials' faces by their product shaders
    /// (`Gpu::material_cells_refusal`).
    draws_products: bool,
}

impl VolumeMaterials {
    pub fn new(gpu: &Gpu, defaults: &LayerArrays) -> Self {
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
                held: Vec::new(),
                reported_overflow: false,
            }),
            sampler: gpu.device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("render-wgpu volume maps"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                // Match `apply::texture_sampler` so explicit-LOD sampling behaves identically on
                // Vulkan and DX12 drivers (NVIDIA Vulkan rounds `SampleLevel` differently when
                // `anisotropy_clamp > 1`).
                anisotropy_clamp: if gpu.is_software() {
                    1
                } else {
                    crate::apply::MATERIAL_ANISOTROPY
                },
                ..Default::default()
            }),
            draws_products: gpu.material_cells_refusal().is_none(),
        }
    }

    /// The material at `place` where its faces have a draw of their own.
    pub fn product(&self, place: u32, tables: &Tables) -> Option<ProductCells> {
        let named = self.named[place as usize].as_ref()?;
        let (id, row) = named.defined(tables)?;
        (self.draws_products && row.features.shades_cells()).then(|| ProductCells {
            place,
            id,
            row: row.clone(),
        })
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

    /// Whether a volume names material `id`.
    pub fn has(&self, id: &str) -> bool {
        self.places.contains_key(id)
    }

    /// Material `id` is not what it was: its place, if a volume names it.
    pub fn changed(&mut self, id: &str) -> Option<u32> {
        let place = self.places.get(id).copied();
        self.changed |= place.is_some();
        place
    }

    /// The material at `place` as the indirect light's bake has it of a mesh,
    /// its light the mean over all of it, and what shows through it.
    pub fn look(&self, place: u32, tables: &Tables) -> CellLook {
        let Some(named) = &self.named[place as usize] else {
            return CellLook::default();
        };
        let Some(row) = named.row(tables) else {
            let [r, g, b, _] = slot_color(named.fallback);
            return CellLook {
                look: Mean {
                    albedo: Vec3::new(r, g, b),
                    emission: Vec3::ZERO,
                },
                ..CellLook::default()
            };
        };
        let mean = row.mean.unwrap_or(MaterialMean::WHITE);
        let look = Look::of(named, tables);
        CellLook {
            look: Mean {
                albedo: (Vec3::from(look.color) * Vec3::from(mean.albedo)).min(Vec3::ONE),
                emission: Vec3::from(look.emission) * Vec3::from(mean.emission),
            },
            blended: look.flags & MATERIAL_BLENDED != 0,
            masked: look.flags & MATERIAL_MASKED != 0,
            two_sided: look.flags & MATERIAL_TWO_SIDED != 0,
            shadow_transmission: if look.flags & MATERIAL_TINTED_SHADOW != 0 {
                (Vec3::new(look.glass[0], look.glass[1], look.glass[2]) * Vec3::from(mean.albedo))
                    .clamp(Vec3::ZERO, Vec3::ONE)
            } else {
                Vec3::ZERO
            },
        }
    }

    /// What a volume compiles in for the material at `place`, which the bake
    /// does not read.
    pub fn features(&self, place: u32, tables: &Tables) -> Features {
        let flags =
            (self.named[place as usize].as_ref()).map_or(0, |named| Look::of(named, tables).flags);
        let apart = self.product(place, tables).is_some();
        Features::default()
            .with(
                Features::SCREEN_REFLECTION,
                flags >> MATERIAL_REFLECTS_SHIFT != 0 && !apart,
            )
            .with(
                Features::GLASS_REFRACTION,
                flags & MATERIAL_REFRACTS != 0 && !apart,
            )
            .with(Features::STOCHASTIC_TILING, flags & MATERIAL_TILED != 0)
            .with(Features::FOLIAGE, flags & MATERIAL_FOLIAGE != 0)
            .with(Features::PRODUCT_CELLS, apart)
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
            let wanted: BTreeMap<&str, &GpuTexture> = looks
                .iter()
                .flatten()
                .filter_map(|look| look.maps[map].as_deref())
                .filter_map(|id| Some((id, tables.textures.get(id)?)))
                .collect();
            anew |= maps.hold(gpu, builder, images, &wanted);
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
    /// Hold each of the `wanted` maps. Whether the array was made anew.
    fn hold(
        &mut self,
        gpu: &Gpu,
        builder: &LayerBuilder,
        images: Images,
        wanted: &BTreeMap<&str, &GpuTexture>,
    ) -> bool {
        self.held.retain(|held| {
            (wanted.get(held.id.as_str())).is_some_and(|source| source.texture == held.source)
        });
        let mut missing: Vec<(&str, &GpuTexture)> = wanted
            .iter()
            .filter(|(id, _)| self.place(id).is_none())
            .map(|(id, source)| (*id, *source))
            .collect();
        if missing.is_empty() {
            return false;
        }
        largest_first(&mut missing);
        let kept = self.held.len();
        let fits = self.texture.as_ref().is_some_and(|texture| {
            let within = (texture.width(), texture.height());
            let slices = texture.depth_or_array_layers();
            missing.iter().all(|(id, source)| {
                let mipped = source.mipped.is_some();
                let size = packed_size(source);
                let pad = pad_of(size, source.repeat, mipped, within);
                if size.0 + 2 * pad.0 > within.0 || size.1 + 2 * pad.1 > within.1 {
                    return false;
                }
                let place = room(&self.held, size, pad, mipped, within, slices);
                place.is_some_and(|place| {
                    let needed_levels = if mipped { place.levels() } else { 1 };
                    if needed_levels > texture.mip_level_count() {
                        return false;
                    }
                    self.held.push(Held::new(id, source, place));
                    true
                })
            })
        });
        if !fits {
            self.held.truncate(kept);
            let mut all: Vec<_> = wanted.iter().map(|(id, source)| (*id, *source)).collect();
            largest_first(&mut all);
            let limits = gpu.device.limits();
            let (held, extent, slices, dropped) = packed(&all, limits.max_texture_array_layers);
            if dropped > 0 {
                if !self.reported_overflow {
                    self.reported_overflow = true;
                    crate::gpu::report(&format!(
                        "render-wgpu: volume materials texture array exceeded max_texture_array_layers ({}); {} map(s) omitted at {}x{}",
                        limits.max_texture_array_layers, dropped, extent.0, extent.1,
                    ));
                }
            } else {
                self.reported_overflow = false;
            }
            let levels = held
                .iter()
                .map(|held| {
                    let source = wanted[held.id.as_str()];
                    if source.mipped.is_some() {
                        held.place.levels()
                    } else {
                        1
                    }
                })
                .max();
            let texture = builder.slices(
                gpu,
                "render-wgpu volume maps",
                images,
                extent,
                slices,
                levels.unwrap_or(1),
            );
            let Some(texture) = texture else {
                // The materials draw without the maps that are not held.
                return false;
            };
            self.view = array_view(&texture);
            self.texture = Some(texture);
            self.held = held;
        }
        let Some(array) = &self.texture else {
            return false;
        };
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("render-wgpu volume maps"),
            });
        for held in &self.held[if fits { kept } else { 0 }..] {
            let source = wanted[held.id.as_str()];
            builder.copy_into(&gpu.device, &mut encoder, images, array, held.place, source);
        }
        gpu.queue.submit([encoder.finish()]);
        !fits
    }

    fn place(&self, id: &str) -> Option<Place> {
        let held = self.held.iter().find(|held| held.id == id)?;
        Some(held.place)
    }
}

impl Held {
    fn new(id: &str, source: &GpuTexture, place: Place) -> Self {
        Self {
            id: id.to_owned(),
            source: source.texture.clone(),
            place,
        }
    }
}

impl Place {
    /// How many levels a surface reads of a map here: down to four texels
    /// (`rusty::surface::voxel_lod`), blended with the next.
    pub(crate) fn levels(&self) -> u32 {
        levels_of(self.size)
    }

    /// As `rusty::volume_material` `held_map` reads it.
    fn words(&self) -> [u32; 2] {
        let corner = (self.corner.0 / CORNER_STEP) | (self.corner.1 / CORNER_STEP) << CORNER_BITS;
        [
            self.slice | corner << SLICE_BITS,
            self.size.0 | self.size.1 << 16,
        ]
    }
}

fn levels_of(size: (u32, u32)) -> u32 {
    let least = size.0.min(size.1);
    least.next_power_of_two().ilog2().saturating_sub(2) + 1
}

/// Dimensions stored in the volume map array for `source`. Mipmapped maps are
/// rounded up to a multiple of `1 << (levels_of(size) - 1)` so every mip level
/// divides evenly without truncation and the 1-texel gutter always covers the
/// full hardware bilinear footprint (power-of-two maps keep their exact size).
fn packed_size(source: &GpuTexture) -> (u32, u32) {
    if source.mipped.is_none() {
        return source.size;
    }
    let align = 1u32 << levels_of(source.size).saturating_sub(1);
    (
        source.size.0.next_multiple_of(align),
        source.size.1.next_multiple_of(align),
    )
}

/// Alignment / gutter step for a map of `size` inside a shared slice.
fn map_step(size: (u32, u32), mipped: bool) -> u32 {
    if !mipped {
        CORNER_STEP
    } else {
        (1u32 << levels_of(size).saturating_sub(1)).max(CORNER_STEP)
    }
}

/// Per-axis border `(pad_x, pad_y)` reserved on each side of a map of packed
/// dimensions `size` inside slices of extent `within`.
///
/// - Clamped maps (`!repeats`) need zero gutter (`read_map` clamps UVs by half
///   a mip texel on each side), so they never inflate `within` across slices.
/// - Repeating maps wrap natively through the hardware repeat sampler along
///   any axis that spans the full slice (`size.axis == within.axis`), so that
///   axis takes zero gutter; sub-slice repeating axes reserve a mip-safe wrap
///   gutter.
fn pad_of(size: (u32, u32), repeats: bool, mipped: bool, within: (u32, u32)) -> (u32, u32) {
    if !repeats {
        return (0, 0);
    }
    let step = map_step(size, mipped);
    (
        if size.0 == within.0 { 0 } else { step },
        if size.1 == within.1 { 0 } else { step },
    )
}

/// So that small maps fill what large ones leave.
fn largest_first(maps: &mut [(&str, &GpuTexture)]) {
    maps.sort_by_key(|(_, source)| {
        let size = packed_size(source);
        Reverse(u64::from(size.0) * u64::from(size.1))
    });
}

/// Places for `maps` in an array of as few slices as they go into, `most` at
/// the most, with the slices' extent, slice count, and omitted count. The
/// extent is a multiple of `1 << (max_levels - 1)` so every packed map's
/// corner, size, and pad divide evenly down to its coarsest mip level without
/// inflating slices for clamped or full-axis repeating maps.
struct PackedSpecs {
    placed: Vec<(usize, Place)>,
    within: (u32, u32),
    slices: u32,
    dropped: usize,
}

fn packed(maps: &[(&str, &GpuTexture)], most: u32) -> (Vec<Held>, (u32, u32), u32, usize) {
    let entries: Vec<_> = maps
        .iter()
        .map(|(id, source)| {
            (
                *id,
                packed_size(source),
                source.repeat,
                source.mipped.is_some(),
            )
        })
        .collect();
    let result = pack_specs(&entries, most);
    let held = result
        .placed
        .into_iter()
        .map(|(index, place)| Held::new(maps[index].0, maps[index].1, place))
        .collect();
    (held, result.within, result.slices, result.dropped)
}

/// Pure packing core for `packed`, testable without GPU textures: takes
/// `(id, packed_size, repeats, mipped)` sorted largest-first and returns the
/// placed rectangles, slice extent, slice count, and omitted count.
fn pack_specs(maps: &[(&str, (u32, u32), bool, bool)], most: u32) -> PackedSpecs {
    let max_levels = maps
        .iter()
        .map(|&(_, size, _, mipped)| if mipped { levels_of(size) } else { 1 })
        .max()
        .unwrap_or(1);
    let align = 1u32 << max_levels.saturating_sub(1);
    let raw = maps
        .iter()
        .fold((1, 1), |(width, height), &(_, size, _, _)| {
            (width.max(size.0), height.max(size.1))
        });
    let mut within = (raw.0.next_multiple_of(align), raw.1.next_multiple_of(align));
    // Only grow an axis if a sub-slice repeating map's native padded width or
    // height cannot fit inside `within` (e.g. a repeating 768x768 beside a
    // 1024x1024). Repeating full-slice/full-axis maps and all clamped maps
    // never trigger growth.
    loop {
        let mut needed = within;
        for &(_, size, repeats, mipped) in maps {
            let pad = pad_of(size, repeats, mipped, within);
            needed.0 = needed.0.max(size.0 + 2 * pad.0);
            needed.1 = needed.1.max(size.1 + 2 * pad.1);
        }
        let next = (
            needed.0.next_multiple_of(align),
            needed.1.next_multiple_of(align),
        );
        if next == within {
            break;
        }
        within = next;
    }
    let mut placed: Vec<(usize, Place)> = Vec::new();
    let mut slices = 1;
    let mut dropped = 0;
    for (index, &(_, size, repeats, mipped)) in maps.iter().enumerate() {
        let pad = pad_of(size, repeats, mipped, within);
        let place = room_places(
            placed.iter().map(|(_, p)| *p),
            size,
            pad,
            mipped,
            within,
            slices,
        )
        .or_else(|| {
            let slice = slices;
            slices = (slices + 1).min(most);
            (slice < most).then_some(Place {
                slice,
                corner: pad,
                size,
                pad,
            })
        });
        let Some(place) = place else {
            dropped += 1;
            continue;
        };
        placed.push((index, place));
    }
    PackedSpecs {
        placed,
        within,
        slices,
        dropped,
    }
}

/// Where a map of `size` and per-axis border `pad` goes beside the `held`
/// ones: its outer box starts at a multiple of its mip step (at least
/// [`CORNER_STEP`]) so every mip level starts on a whole texel.
fn room(
    held: &[Held],
    size: (u32, u32),
    pad: (u32, u32),
    mipped: bool,
    within: (u32, u32),
    slices: u32,
) -> Option<Place> {
    room_places(
        held.iter().map(|h| h.place),
        size,
        pad,
        mipped,
        within,
        slices,
    )
}

fn room_places(
    held: impl Iterator<Item = Place> + Clone,
    size: (u32, u32),
    pad: (u32, u32),
    mipped: bool,
    within: (u32, u32),
    slices: u32,
) -> Option<Place> {
    if pad == (0, 0) && size == within {
        return (0..slices)
            .find(|&slice| held.clone().all(|other| other.slice != slice))
            .map(|slice| Place {
                slice,
                corner: (0, 0),
                size,
                pad: (0, 0),
            });
    }
    let (outer_w, outer_h) = (size.0 + 2 * pad.0, size.1 + 2 * pad.1);
    let step = map_step(size, mipped).max(pad.0).max(pad.1);
    for slice in 0..slices {
        if held
            .clone()
            .any(|other| other.slice == slice && other.size == within)
        {
            continue;
        }
        let mut y = 0;
        while y + outer_h <= within.1 {
            let mut x = 0;
            while x + outer_w <= within.0 {
                let in_the_way = held.clone().find(|other| {
                    other.slice == slice
                        && x < other.corner.0 + other.size.0 + other.pad.0
                        && other.corner.0 - other.pad.0 < x + outer_w
                        && y < other.corner.1 + other.size.1 + other.pad.1
                        && other.corner.1 - other.pad.1 < y + outer_h
                });
                match in_the_way {
                    Some(other) => {
                        x = (other.corner.0 + other.size.0 + other.pad.0).next_multiple_of(step);
                    }
                    None => {
                        return Some(Place {
                            slice,
                            corner: (x + pad.0, y + pad.1),
                            size,
                            pad,
                        })
                    }
                }
            }
            y += step;
        }
    }
    None
}

/// A material as its rows say it.
struct Look {
    color: [f32; 3],
    /// Its colour's alpha, and that under which it has a hole.
    alpha: f32,
    cutoff: f32,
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
    /// The light a leaf lets through, and the contrast of stochastic tiles.
    more: [f32; 4],
    /// Sun shadow transmission (rgb) and thin glass refraction (w).
    glass: [f32; 4],
}

impl Named {
    /// The material's `names` id and its row, if it is defined.
    fn defined<'a>(&self, tables: &'a Tables) -> Option<(u32, &'a Arc<MaterialRow>)> {
        let id = tables.names.get(&self.id)?;
        Some((id, tables.materials.get(id)?))
    }

    fn row<'a>(&self, tables: &'a Tables) -> Option<&'a MaterialRow> {
        self.defined(tables).map(|(_, row)| row.as_ref())
    }
}

impl Look {
    fn of(named: &Named, tables: &Tables) -> Self {
        let Some(row) = named.row(tables) else {
            let [r, g, b, _] = slot_color(named.fallback);
            return Self {
                color: [r, g, b],
                alpha: 1.0,
                cutoff: 0.0,
                emission: [0.0; 3],
                flags: 0,
                roughness: 1.0,
                metalness: 0.0,
                normal_scale: 1.0,
                occlusion: 0.0,
                tile: [1.0, 1.0, 0.0, 0.0],
                rect: [0.0, 0.0, 1.0, 1.0],
                maps: [None, None, None, None],
                more: [0.0; 4],
                glass: [0.0; 4],
            };
        };
        let descriptor = &row.descriptor;
        let size = |id: &String| tables.textures.get(id).map(|texture| texture.size);
        let params = MaterialParams::of(descriptor, descriptor.texture.as_ref().and_then(size));
        let ([r, g, b, alpha], emission) = instance_colors(descriptor, None);
        let blended = is_blended(descriptor);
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
        let reflects = match params.unlit {
            true => 0,
            false => (params.screen_reflection.clamp(0.0, 1.0) * 255.0).round() as u32,
        };
        let maps = &params.maps;
        // Never on a voxel surface, as on a mesh.
        let tiled = (params.stochastic_tiling).filter(|_| params.voxel_surface.is_none());
        let foliage = (descriptor.foliage).filter(|_| !params.unlit);
        let [red, green, blue] = foliage.map_or([0.0; 3], |foliage| foliage.transmission);
        let refraction = if blended && descriptor.water.is_none() {
            descriptor.refraction.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let shadow_transmission = if blended && descriptor.water.is_none() {
            descriptor.shadow_transmission.map(|v| v.clamp(0.0, 1.0))
        } else {
            [0.0; 3]
        };
        let tinted_shadow = shadow_transmission.iter().any(|&v| v > 0.0);
        Self {
            color: [r, g, b],
            alpha,
            cutoff: params.alpha_cutoff.unwrap_or(0.0),
            emission,
            flags: flag(params.unlit, MATERIAL_UNLIT)
                | flag(params.keep_dry, MATERIAL_KEEPS_DRY)
                | flag(maps.occlusion_roughness_metalness, MATERIAL_ORM)
                | flag(params.alpha_cutoff.is_some(), MATERIAL_MASKED)
                | flag(blended, MATERIAL_BLENDED)
                | flag(
                    !blends(descriptor) || (descriptor.translucent_shadow && !tinted_shadow),
                    MATERIAL_CASTS,
                )
                | flag(descriptor.double_sided, MATERIAL_TWO_SIDED)
                | flag(descriptor.triplanar.is_some(), MATERIAL_TRIPLANAR)
                | flag(tiled.is_some(), MATERIAL_TILED)
                | flag(foliage.is_some(), MATERIAL_FOLIAGE)
                | flag(refraction > 0.0, MATERIAL_REFRACTS)
                | flag(tinted_shadow, MATERIAL_TINTED_SHADOW)
                | reflects << MATERIAL_REFLECTS_SHIFT,
            roughness: params.roughness,
            metalness: params.metalness,
            normal_scale: maps.normal.as_ref().map_or(1.0, |(_, scale)| *scale),
            occlusion: maps
                .occlusion
                .as_ref()
                .map_or(0.0, |(_, strength)| *strength),
            tile,
            rect,
            more: [red, green, blue, tiled.unwrap_or(0.0)],
            glass: [
                shadow_transmission[0],
                shadow_transmission[1],
                shadow_transmission[2],
                refraction,
            ],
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
        let (mut places, mut sizes) = ([NO_SLOT; 4], [0; 4]);
        let mut flags = self.flags;
        for (map, texture) in self.maps.iter().enumerate() {
            let Some(id) = texture else { continue };
            let (Some(place), Some(texture)) = (arrays[map].place(id), textures.get(id)) else {
                continue;
            };
            [places[map], sizes[map]] = place.words();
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
        let [alpha, cutoff] =
            [self.alpha, self.cutoff].map(|share| (share.clamp(0.0, 1.0) * 65535.0).round() as u32);
        [
            [r, g, b, flags],
            [emitted_r, emitted_g, emitted_b, self.normal_scale.to_bits()],
            [
                self.roughness.to_bits(),
                self.metalness.to_bits(),
                self.occlusion.to_bits(),
                alpha | cutoff << 16,
            ],
            self.tile.map(f32::to_bits),
            self.rect.map(f32::to_bits),
            places,
            sizes,
            self.more.map(f32::to_bits),
            self.glass.map(f32::to_bits),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamped_map_does_not_bloat_repeating_slices() {
        let mut specs: Vec<(&str, (u32, u32), bool, bool)> = (0..20)
            .map(|_| ("repeat", (1024, 1024), true, true))
            .collect();
        specs.push(("clamped", (1024, 1024), false, true));
        let PackedSpecs {
            placed,
            within,
            slices,
            dropped,
        } = pack_specs(&specs, 256);
        assert_eq!(dropped, 0);
        assert_eq!(
            within,
            (1024, 1024),
            "clamped map must not inflate slices from 1024^2 to 1536^2"
        );
        assert_eq!(slices, 21);
        assert_eq!(placed.len(), 21);
        assert!(
            placed.iter().all(|(_, p)| p.pad == (0, 0)),
            "all full-slice repeating and clamped maps keep zero gutter"
        );
    }

    #[test]
    fn clamped_subrect_maps_pack_tightly_and_odd_repeating_does_not_bloat() {
        let specs = [
            ("repeat_full", (1024, 1024), true, true),
            ("repeat_wide", (1024, 512), true, true),
            ("clamp_a", (512, 512), false, true),
            ("clamp_b", (512, 512), false, true),
            ("clamp_c", (512, 512), false, true),
            ("clamp_d", (512, 512), false, true),
        ];
        let PackedSpecs {
            placed,
            within,
            slices,
            dropped,
        } = pack_specs(&specs, 256);
        assert_eq!(dropped, 0);
        assert_eq!(within, (1024, 1024));
        // 1 slice for repeat_full, 1 slice for native 1024x512 repeat_wide
        // (pad = (0, 128), zero stretching), and 1 shared slice holding all
        // four 512x512 clamped maps.
        assert_eq!(slices, 3);
        assert_eq!(placed.len(), 6);
        assert_eq!(placed[0].1.pad, (0, 0));
        assert_eq!(placed[1].1.size, (1024, 512));
        assert_eq!(placed[1].1.pad, (0, 128));
        let clamp_slice = placed[2].1.slice;
        for &(_, place) in &placed[2..] {
            assert_eq!(place.slice, clamp_slice);
            assert_eq!(place.pad, (0, 0));
            assert_eq!(place.size, (512, 512));
        }
    }

    #[test]
    fn layer_overflow_reports_exact_dropped_count() {
        let specs: Vec<_> = (0..6)
            .map(|_| ("repeat", (1024, 1024), true, true))
            .collect();
        let PackedSpecs {
            placed,
            within,
            slices,
            dropped,
        } = pack_specs(&specs, 4);
        assert_eq!(within, (1024, 1024));
        assert_eq!(slices, 4);
        assert_eq!(placed.len(), 4);
        assert_eq!(dropped, 2);
    }
}
