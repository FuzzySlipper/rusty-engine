//! Projected decals (`EnvironmentOp::SetDecal`, `CameraView.SetDecal`): marks
//! the world pass lays over the opaque surfaces inside a box each
//! (`rusty::decals::decaled`), lit with them, and the light they emit
//! added after. A world-space grid of
//! `CELL_METRES` cells over the ground, hashed into `BUCKETS` buckets, lists
//! the decals whose box reaches each cell, so a fragment tests only its
//! bucket's. The grid and the rows are built on the CPU when the decals
//! change and uploaded in one buffer; a still scene costs no upload.
//! World views lay them; viewmodel and backdrop views bind an empty set.
//!
//! Each decal draws a region of an atlas: its own (`DecalDescriptor::atlas`)
//! or the scene's (`SetDecalAtlas`), each a colour texture with an optional
//! normal and emission texture laid out the same. The world pass binds one
//! texture array per channel (colour, normals, emission). Where every decal
//! names one texture for a channel, that texture is bound as a one-layer
//! array of itself, nothing copied. Where they name several, each is copied
//! with its mip chain into a page: a square power-of-two slot per image (the
//! power of two holding its larger side), packed largest first in Morton
//! order into layers the size of the largest slot. A row carries each
//! channel's rectangle and layer, so decals in one view each sample their
//! own image. The pages are packed again only when a texture appears that
//! they lack, or one they hold is defined again; images no decal names any
//! more stay while they fit in pages no larger than before and are dropped
//! once they would not.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use render_model::{DecalAtlasDescriptor, DecalDescriptor};

use crate::gpu::Gpu;
use crate::tables::GpuTexture;

/// `decals.wgsl` DECAL_BUCKETS, DECAL_CELL_METRES and DECAL_ROW_WORDS.
const BUCKETS: usize = 16384;
const CELL_METRES: f32 = 2.0;
const ROW_WORDS: usize = 40;
const HEADER_WORDS: usize = 8;
const ANGLE_FALLOFF: u32 = 1;
const ON_VEGETATION: u32 = 2;
const ON_ANIMATED: u32 = 4;
/// `decals.wgsl` DECAL_CHANNEL_SHIFT, DECAL_CHANNEL_BITS and DECAL_PAGED:
/// each channel's bits in a row's flags, past the decal's own: 1 sampled,
/// then 2 bits its filter, then 8 in pages (the shader keeps its taps in
/// its region, whose side the header gives).
const CHANNEL_SHIFT: u32 = 8;
const CHANNEL_BITS: u32 = 4;
const SAMPLED: u32 = 1;
const PAGED: u32 = 8;
/// `decals.wgsl` filters: the mip chain trilinear (anisotropic on a GPU), the
/// chain magnified nearest (`NearestMipmapped`), the base level nearest
/// (`Nearest`), the base level linear (a texture of one level).
const FILTER_LINEAR: u32 = 0;
const FILTER_CRISP: u32 = 1;
const FILTER_NEAREST: u32 = 2;
const FILTER_BASE: u32 = 3;
/// The sampled textures a world pass binds with decals: the material's 8,
/// the frame's 4 (the fog grid, or on soft ground the terrain pages:
/// `Layouts::frame_marks`), the view's occlusion, then the decal colour, normal and
/// emission arrays (16, all WebGPU guarantees).
pub(crate) const WORLD_SAMPLED_TEXTURES: u32 = 16;
/// The channels, and the format of each one's pages: colour and emission
/// are read as sRGB, normals as linear.
const COLOR: usize = 0;
const NORMALS: usize = 1;
const EMISSION: usize = 2;
const PAGE_FORMATS: [wgpu::TextureFormat; 3] = [
    wgpu::TextureFormat::Rgba8UnormSrgb,
    wgpu::TextureFormat::Rgba8Unorm,
    wgpu::TextureFormat::Rgba8UnormSrgb,
];
const CHANNEL_NAMES: [&str; 3] = ["colour", "normal", "emission"];

/// What the decals hold and cost, for `engine.renderer`'s `gpu.decals`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DecalReadout {
    /// Decals placed.
    pub decals: u32,
    /// Grid entries: a decal counts once in each bucket its box reaches.
    pub entries: u32,
    /// The most decals one bucket lists, which a fragment there tests.
    pub busiest_bucket: u32,
    /// The bytes of the buffer the world pass reads, and of the last upload.
    pub bytes: u64,
    pub upload_bytes: u64,
    /// The CPU microseconds the last rebuild of the grid and rows took.
    pub build_micros: f64,
    /// Some decal's normal texture bends the surfaces.
    pub normals: bool,
    /// Decals that emit light, and whether some decal's emission texture
    /// gives it.
    pub emissive: u32,
    pub emission: bool,
    /// Distinct images the decals sample, over the three channels.
    pub images: u32,
    /// The pages they were copied into: layers over the three channels, the
    /// side of the largest channel's, and their GPU bytes. None for images
    /// bound directly.
    pub pages: u32,
    pub page_size: u32,
    pub page_bytes: u64,
    /// Times the pages were packed, and images left out of the last packing
    /// (a format a page cannot copy, or no room): their decals draw without
    /// them.
    pub packs: u32,
    pub left_out: u32,
}

pub(crate) fn layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let fragment = |binding, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty,
        count: None,
    };
    let pages = wgpu::BindingType::Texture {
        sample_type: wgpu::TextureSampleType::Float { filterable: true },
        view_dimension: wgpu::TextureViewDimension::D2Array,
        multisampled: false,
    };
    let sampler = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering);
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("render-wgpu decals"),
        entries: &[
            fragment(
                0,
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            ),
            fragment(1, pages),
            fragment(2, sampler),
            fragment(3, pages),
            fragment(4, pages),
            fragment(5, sampler),
            fragment(6, sampler),
        ],
    })
}

/// The bucket of the grid cell (x, z) (`decals.wgsl` `decal_bucket`).
fn bucket(cell_x: i32, cell_z: i32) -> usize {
    ((cell_x as u32).wrapping_mul(73_856_093) ^ (cell_z as u32).wrapping_mul(19_349_663)) as usize
        & (BUCKETS - 1)
}

/// Where a channel's image is: the layer, and its texels in level 0 of the
/// pages (origin and size); a directly bound image is layer 0 at the origin.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Placement {
    layer: u32,
    origin: [u32; 2],
    size: [u32; 2],
    filter: u32,
    paged: bool,
}

/// A channel's images as packed into pages.
struct Pages {
    view: wgpu::TextureView,
    side: u32,
    layers: u32,
    bytes: u64,
    placed: HashMap<String, Placement>,
    /// The images it was packed for, present or not, so a texture that
    /// arrives later or is defined again packs it anew.
    packed_for: BTreeSet<String>,
    left_out: u32,
}

/// What a channel binds.
enum Bound {
    /// No decal samples the channel.
    Nothing,
    /// One image, bound as itself.
    Direct(String),
    Pages(Pages),
}

/// The pages' sampler: trilinear, anisotropic on a GPU. `decals.wgsl`
/// reads a nearest image in pages texel by texel, and its taps never leave
/// an image's region, so the sampler's wrap is never reached.
fn page_sampler(gpu: &Gpu, anisotropy: u16) -> wgpu::Sampler {
    gpu.device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("render-wgpu decal pages"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        anisotropy_clamp: anisotropy,
        ..Default::default()
    })
}

/// How a texture is sampled (`decals.wgsl` filters).
fn filter_of(texture: &GpuTexture) -> u32 {
    match (texture.mipped.is_some(), texture.nearest) {
        (true, false) => FILTER_LINEAR,
        (true, true) => FILTER_CRISP,
        (false, true) => FILTER_NEAREST,
        (false, false) => FILTER_BASE,
    }
}

pub(crate) struct Decals {
    decals: BTreeMap<u64, DecalDescriptor>,
    atlas: Option<DecalAtlasDescriptor>,
    /// Per channel, how many decals name each texture as their own atlas's;
    /// and how many decals have no atlas of their own (the scene's).
    named: [HashMap<String, u32>; 3],
    scene_atlas_users: u32,
    bound: [Bound; 3],
    /// Textures defined again since the last prepare.
    redefined: HashSet<String>,
    /// Images already warned about, so each is said once.
    warned: HashSet<String>,
    page_sampler: wgpu::Sampler,
    /// The page sampler's anisotropy, which the header gives the shader.
    anisotropy: u16,
    /// Samplers for normal and emission images bound as themselves whose
    /// wrap differs from the colour image's: their filter, its wrap, by
    /// (nearest, repeat, mipped).
    rewrapped: HashMap<(bool, bool, bool), wgpu::Sampler>,
    /// The words the world pass reads, and the buffer holding them.
    words: Vec<u32>,
    buffer: Option<wgpu::Buffer>,
    world: Option<wgpu::BindGroup>,
    /// A set of no decals, for views that lay none.
    empty: wgpu::BindGroup,
    /// The decals changed since the last upload; the bind group must be
    /// made again (a new buffer, or the atlas or its textures changed).
    dirty: bool,
    rebind: bool,
    readout: DecalReadout,
}

/// A decal's atlas: its own, or the scene's.
fn atlas_of<'a>(
    decal: &'a DecalDescriptor,
    scene: Option<&'a DecalAtlasDescriptor>,
) -> Option<&'a DecalAtlasDescriptor> {
    decal.atlas.as_ref().or(scene)
}

/// An atlas's texture for each channel.
fn channels(atlas: &DecalAtlasDescriptor) -> [Option<&str>; 3] {
    [
        atlas.color.as_deref(),
        atlas.normals.as_deref(),
        atlas.emission.as_deref(),
    ]
}

impl Decals {
    pub fn new(gpu: &Gpu, layout: &wgpu::BindGroupLayout, white: &GpuTexture) -> Self {
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render-wgpu no decals"),
            size: (HEADER_WORDS * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let anisotropy = if gpu.is_software() {
            1
        } else {
            crate::apply::MATERIAL_ANISOTROPY
        };
        let page_sampler = page_sampler(gpu, anisotropy);
        let white_array = array_view(&white.texture);
        let empty = bind_group(
            gpu,
            layout,
            &buffer,
            [&white_array, &white_array, &white_array],
            [&page_sampler, &page_sampler, &page_sampler],
        );
        Self {
            decals: BTreeMap::new(),
            atlas: None,
            named: Default::default(),
            scene_atlas_users: 0,
            bound: [Bound::Nothing, Bound::Nothing, Bound::Nothing],
            redefined: HashSet::new(),
            warned: HashSet::new(),
            page_sampler,
            anisotropy,
            rewrapped: HashMap::new(),
            words: Vec::new(),
            buffer: None,
            world: None,
            empty,
            dirty: true,
            rebind: true,
            readout: DecalReadout::default(),
        }
    }

    /// Counts (`by` 1) or stops counting (`by` -1) the textures `decal`
    /// names as its own.
    fn count(&mut self, decal: &DecalDescriptor, by: i32) {
        let Some(atlas) = &decal.atlas else {
            self.scene_atlas_users = self.scene_atlas_users.saturating_add_signed(by);
            return;
        };
        for (channel, texture) in channels(atlas).into_iter().enumerate() {
            let Some(texture) = texture else { continue };
            let named = &mut self.named[channel];
            let count = named.entry(texture.to_owned()).or_default();
            *count = count.saturating_add_signed(by);
            if *count == 0 {
                named.remove(texture);
            }
        }
    }

    pub fn set(&mut self, id: u64, decal: DecalDescriptor) {
        self.count(&decal, 1);
        if let Some(previous) = self.decals.insert(id, decal) {
            self.count(&previous, -1);
        }
        self.dirty = true;
    }

    pub fn remove(&mut self, id: u64) {
        if let Some(previous) = self.decals.remove(&id) {
            self.count(&previous, -1);
            self.dirty = true;
        }
    }

    pub fn set_atlas(&mut self, atlas: Option<DecalAtlasDescriptor>) {
        if self.atlas != atlas {
            self.atlas = atlas;
            self.dirty = true;
        }
    }

    /// Texture `id` was defined or released: what binds or packs it does so
    /// again.
    pub fn texture_changed(&mut self, id: &str) {
        let scene = self
            .atlas
            .as_ref()
            .is_some_and(|atlas| channels(atlas).contains(&Some(id)));
        // Pages keep images no decal names while they fit (`kept`), and
        // would draw the old pixels if one came back.
        let held = self.bound.iter().any(|bound| match bound {
            Bound::Pages(pages) => pages.packed_for.contains(id),
            _ => false,
        });
        if scene || held || self.named.iter().any(|named| named.contains_key(id)) {
            self.redefined.insert(id.to_owned());
            self.dirty = true;
        }
    }

    /// The textures each channel samples.
    fn needed(&self) -> [BTreeSet<String>; 3] {
        let mut needed: [BTreeSet<String>; 3] = Default::default();
        for (channel, named) in self.named.iter().enumerate() {
            needed[channel].extend(named.keys().cloned());
        }
        if self.scene_atlas_users > 0 {
            if let Some(atlas) = &self.atlas {
                for (channel, texture) in channels(atlas).into_iter().enumerate() {
                    needed[channel].extend(texture.map(str::to_owned));
                }
            }
        }
        needed
    }

    /// Bind or pack each channel's images as the decals now name them.
    fn settle_channels(&mut self, gpu: &Gpu, textures: &HashMap<String, GpuTexture>) {
        let needed = self.needed();
        let redefined = std::mem::take(&mut self.redefined);
        for (channel, needed) in needed.iter().enumerate() {
            let bound = &self.bound[channel];
            let next = match needed.len() {
                0 => match bound {
                    Bound::Nothing => None,
                    _ => Some(Bound::Nothing),
                },
                1 => {
                    let id = needed.first().expect("one").as_str();
                    match bound {
                        Bound::Direct(bound) if bound == id && !redefined.contains(id) => None,
                        _ => Some(Bound::Direct(id.to_owned())),
                    }
                }
                _ => {
                    let current = match bound {
                        Bound::Pages(pages) => {
                            needed.is_subset(&pages.packed_for)
                                && !pages.packed_for.iter().any(|id| redefined.contains(id))
                        }
                        _ => false,
                    };
                    (!current).then(|| {
                        self.readout.packs += 1;
                        let ids = match bound {
                            Bound::Pages(pages) => kept(gpu, needed, pages, textures),
                            _ => needed.clone(),
                        };
                        match pack(gpu, channel, &ids, textures, &mut self.warned) {
                            Some(pages) => Bound::Pages(pages),
                            None => Bound::Nothing,
                        }
                    })
                }
            };
            if let Some(next) = next {
                self.bound[channel] = next;
                self.rebind = true;
            }
        }
        let mut readout = DecalReadout {
            packs: self.readout.packs,
            ..DecalReadout::default()
        };
        for bound in &self.bound {
            match bound {
                Bound::Nothing => {}
                Bound::Direct(_) => readout.images += 1,
                Bound::Pages(pages) => {
                    readout.images += pages.placed.len() as u32;
                    readout.pages += pages.layers;
                    readout.page_size = readout.page_size.max(pages.side);
                    readout.page_bytes += pages.bytes;
                    readout.left_out += pages.left_out;
                }
            }
        }
        (
            self.readout.images,
            self.readout.pages,
            self.readout.page_size,
            self.readout.page_bytes,
            self.readout.left_out,
        ) = (
            readout.images,
            readout.pages,
            readout.page_size,
            readout.page_bytes,
            readout.left_out,
        );
    }

    /// Where a channel's texture `id` is sampled, if it is.
    fn placement(
        &self,
        channel: usize,
        id: &str,
        textures: &HashMap<String, GpuTexture>,
    ) -> Option<Placement> {
        match &self.bound[channel] {
            Bound::Nothing => None,
            Bound::Direct(bound) => {
                let texture = textures.get(id).filter(|_| bound == id)?;
                Some(Placement {
                    layer: 0,
                    origin: [0, 0],
                    size: [texture.size.0, texture.size.1],
                    filter: filter_of(texture),
                    paged: false,
                })
            }
            Bound::Pages(pages) => pages.placed.get(id).copied(),
        }
    }

    /// The side of the texture a channel binds, which its placements are in.
    fn side(&self, channel: usize, textures: &HashMap<String, GpuTexture>) -> [u32; 2] {
        match &self.bound[channel] {
            Bound::Nothing => [1, 1],
            Bound::Direct(id) => textures
                .get(id)
                .map_or([1, 1], |texture| [texture.size.0, texture.size.1]),
            Bound::Pages(pages) => [pages.side; 2],
        }
    }

    /// Upload the grid and rows if the decals changed, and bind them again
    /// if their buffer or textures did. Call before the frame's views.
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        textures: &HashMap<String, GpuTexture>,
        white: &GpuTexture,
    ) {
        if !self.dirty && !self.rebind {
            return;
        }
        if self.dirty {
            self.settle_channels(gpu, textures);
            let started = crate::Instant::now();
            let sides = [
                self.side(COLOR, textures),
                self.side(NORMALS, textures),
                self.side(EMISSION, textures),
            ];
            let (mut words, mut readout) = (std::mem::take(&mut self.words), self.readout.clone());
            let scene = self.atlas.as_ref();
            let resolve = |decal: &DecalDescriptor| {
                let mut sampled = [None; 3];
                if let Some(atlas) = atlas_of(decal, scene) {
                    for (channel, texture) in channels(atlas).into_iter().enumerate() {
                        sampled[channel] = texture
                            .and_then(|id| self.placement(channel, id, textures))
                            .map(|placement| Sampled::of(placement, sides[channel], decal.uv_rect));
                    }
                }
                sampled
            };
            let page_sides = self.bound.each_ref().map(|bound| match bound {
                Bound::Pages(pages) => pages.side,
                _ => 0,
            });
            let [color, normals, emission] = page_sides;
            let pages = [u32::from(self.anisotropy), color, normals, emission];
            build(&self.decals, pages, resolve, &mut words, &mut readout);
            (self.words, self.readout) = (words, readout);
            self.readout.build_micros = started.elapsed().as_secs_f64() * 1e6;
            let bytes = (self.words.len() * 4) as u64;
            if self
                .buffer
                .as_ref()
                .is_none_or(|buffer| buffer.size() < bytes)
            {
                self.buffer = Some(gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("render-wgpu decals"),
                    size: bytes.next_power_of_two().max(4096),
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
                self.rebind = true;
            }
            let buffer = self.buffer.as_ref().expect("made above");
            gpu.queue
                .write_buffer(buffer, 0, bytemuck::cast_slice(&self.words));
            self.readout.bytes = buffer.size();
            self.readout.upload_bytes = bytes;
            self.dirty = false;
        }
        if self.rebind {
            // An image bound as itself keeps its own sampler, its filter and
            // wrap, as an atlas always did; normal and emission images laid
            // out as the colour image wrap as it does, as they always did.
            let direct = |channel: usize| match &self.bound[channel] {
                Bound::Direct(id) => textures.get(id),
                _ => None,
            };
            let wrap = direct(COLOR).map(|color| color.repeat);
            let key = |texture: &GpuTexture| {
                (
                    texture.nearest,
                    wrap.unwrap_or(texture.repeat),
                    texture.mipped.is_some(),
                )
            };
            for channel in [NORMALS, EMISSION] {
                if let Some(texture) =
                    direct(channel).filter(|texture| Some(texture.repeat) != wrap && wrap.is_some())
                {
                    let (nearest, repeat, mipped) = key(texture);
                    self.rewrapped.entry(key(texture)).or_insert_with(|| {
                        crate::apply::texture_sampler(
                            gpu,
                            "render-wgpu decal image",
                            nearest,
                            repeat,
                            mipped,
                        )
                    });
                }
            }
            let page_sampler = &self.page_sampler;
            let rewrapped = &self.rewrapped;
            let bound = std::array::from_fn::<_, 3, _>(|channel| match &self.bound[channel] {
                Bound::Nothing => (array_view(&white.texture), page_sampler),
                Bound::Direct(id) => match textures.get(id) {
                    Some(texture) => (
                        array_view(&texture.texture),
                        rewrapped
                            .get(&key(texture))
                            .filter(|_| channel != COLOR && Some(texture.repeat) != wrap)
                            .unwrap_or(texture.material_binding().1),
                    ),
                    None => (array_view(&white.texture), page_sampler),
                },
                Bound::Pages(pages) => (pages.view.clone(), page_sampler),
            });
            self.world = Some(bind_group(
                gpu,
                layout,
                self.buffer.as_ref().expect("uploaded above"),
                [&bound[0].0, &bound[1].0, &bound[2].0],
                [bound[0].1, bound[1].1, bound[2].1],
            ));
            self.rebind = false;
        }
    }

    /// The set a view's world pass binds as group 3: the decals for world
    /// views, none for the others.
    pub fn bind_group(&self, world: bool) -> &wgpu::BindGroup {
        match &self.world {
            Some(decals) if world => decals,
            _ => &self.empty,
        }
    }

    pub fn readout(&self) -> DecalReadout {
        self.readout.clone()
    }
}

/// A texture's every level as an array of its one layer.
fn array_view(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some("render-wgpu decal image"),
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    })
}

/// A decal's region of one channel's image, as its row holds it: the
/// rectangle in the bound texture's coordinates, the layer and the filter.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Sampled {
    rect: [f32; 4],
    /// Its image's place in the bound texture, in texels: origin, size.
    image: [u32; 4],
    layer: u32,
    filter: u32,
    paged: bool,
}

impl Sampled {
    fn of(placement: Placement, side: [u32; 2], region: [f32; 4]) -> Self {
        let at = |axis: usize, along: f32| {
            (placement.origin[axis] as f32 + along * placement.size[axis] as f32)
                / side[axis] as f32
        };
        Self {
            rect: [
                at(0, region[0]),
                at(1, region[1]),
                at(0, region[2]),
                at(1, region[3]),
            ],
            image: [
                placement.origin[0],
                placement.origin[1],
                placement.size[0],
                placement.size[1],
            ],
            layer: placement.layer,
            filter: placement.filter,
            paged: placement.paged,
        }
    }
}

/// The texel at Morton (Z-order) index `index`: its x from the even bits,
/// its y from the odd.
fn morton(index: u64) -> [u32; 2] {
    let compact = |mut bits: u64| {
        bits &= 0x5555_5555_5555_5555;
        bits = (bits | (bits >> 1)) & 0x3333_3333_3333_3333;
        bits = (bits | (bits >> 2)) & 0x0f0f_0f0f_0f0f_0f0f;
        bits = (bits | (bits >> 4)) & 0x00ff_00ff_00ff_00ff;
        bits = (bits | (bits >> 8)) & 0x0000_ffff_0000_ffff;
        bits = (bits | (bits >> 16)) & 0x0000_0000_ffff_ffff;
        bits as u32
    };
    [compact(index), compact(index >> 1)]
}

/// Slots for images of these slot sides (powers of two), largest first:
/// each image's layer and origin, in pages of `side` with at most
/// `max_layers` layers, None for an image past them. Slots largest first in
/// Morton order tile a page with no gaps.
fn place_slots(slots: &[u32], side: u32, max_layers: u32) -> Vec<Option<(u32, [u32; 2])>> {
    let page = u64::from(side) * u64::from(side);
    let mut cursor = 0u64;
    slots
        .iter()
        .map(|slot| {
            let layer = cursor / page;
            if layer >= u64::from(max_layers) {
                return None;
            }
            let origin = morton(cursor % page);
            cursor += u64::from(*slot) * u64::from(*slot);
            Some((layer as u32, origin))
        })
        .collect()
}

/// The page side and layer count for these slots (largest first): the
/// largest slot, doubled while the layers would pass `max_layers` and the
/// side may grow.
fn page_side(slots: &[u32], max_side: u32, max_layers: u32) -> (u32, u32) {
    let area: u64 = slots.iter().map(|slot| u64::from(*slot).pow(2)).sum();
    let mut side = slots.first().copied().unwrap_or(1);
    loop {
        let layers = area.div_ceil(u64::from(side).pow(2));
        if layers <= u64::from(max_layers) || side.saturating_mul(2) > max_side {
            return (side, layers.min(u64::from(max_layers)) as u32);
        }
        side *= 2;
    }
}

/// The images a repack packs: those the decals name, and the ones `pages`
/// already holds when keeping them needs no more page texels than `pages`
/// has, so images the decals cycle through stay packed while they fit and
/// are dropped once they would need larger pages.
fn kept(
    gpu: &Gpu,
    needed: &BTreeSet<String>,
    pages: &Pages,
    textures: &HashMap<String, GpuTexture>,
) -> BTreeSet<String> {
    let mut ids = needed.clone();
    ids.extend(
        pages
            .placed
            .keys()
            .filter(|id| textures.contains_key(*id))
            .cloned(),
    );
    if ids.len() == needed.len() {
        return ids;
    }
    let limits = gpu.device.limits();
    let mut slots: Vec<u32> = ids
        .iter()
        .filter_map(|id| textures.get(id))
        .map(|texture| {
            texture
                .size
                .0
                .max(texture.size.1)
                .max(1)
                .next_power_of_two()
        })
        .collect();
    slots.sort_unstable_by(|a, b| b.cmp(a));
    let (side, layers) = page_side(
        &slots,
        limits.max_texture_dimension_2d,
        limits.max_texture_array_layers.min(256),
    );
    let texels = |side: u32, layers: u32| u64::from(side).pow(2) * u64::from(layers);
    if texels(side, layers) <= texels(pages.side, pages.layers) {
        ids
    } else {
        needed.clone()
    }
}

/// Copy a channel's images into pages: each with its whole mip chain, at
/// its slot. An image the page cannot copy (another format) or hold (larger
/// than the device's side, or past its layers) is left out with a warning,
/// and so are all of them if the pages cannot be allocated.
fn pack(
    gpu: &Gpu,
    channel: usize,
    ids: &BTreeSet<String>,
    textures: &HashMap<String, GpuTexture>,
    warned: &mut HashSet<String>,
) -> Option<Pages> {
    let format = PAGE_FORMATS[channel];
    let limits = gpu.device.limits();
    // A row holds 8 bits of layer a channel.
    let (max_side, max_layers) = (
        limits.max_texture_dimension_2d,
        limits.max_texture_array_layers.min(256),
    );
    let mut warn = |id: &str, why: String| {
        if warned.insert(format!("{channel}/{id}")) {
            crate::gpu::report(&format!(
                "render-wgpu: decal {} image `{id}` {why}",
                CHANNEL_NAMES[channel]
            ));
        }
    };
    let mut left_out = 0u32;
    let mut images: Vec<(&str, &GpuTexture, u32)> = Vec::new();
    for id in ids {
        // One not yet uploaded is packed when it is (`texture_changed`).
        let Some(texture) = textures.get(id) else {
            continue;
        };
        let source = texture.texture.format();
        if source.remove_srgb_suffix() != format.remove_srgb_suffix() {
            warn(
                id,
                format!("is {source:?}, which decal pages ({format:?}) cannot copy; decals draw without it"),
            );
            left_out += 1;
            continue;
        }
        if source != format {
            warn(
                id,
                format!("is {source:?}; decal pages read it as {format:?}, so it looks wrong"),
            );
        }
        let slot = texture
            .size
            .0
            .max(texture.size.1)
            .max(1)
            .next_power_of_two();
        if slot > max_side {
            warn(
                id,
                format!("is larger than the device's {max_side} texels; decals draw without it"),
            );
            left_out += 1;
            continue;
        }
        images.push((id.as_str(), texture, slot));
    }
    if images.is_empty() {
        return None;
    }
    images.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(b.0)));
    let slots: Vec<u32> = images.iter().map(|image| image.2).collect();
    let (side, layers) = page_side(&slots, max_side, max_layers);
    let origins = place_slots(&slots, side, max_layers);
    let levels = side.ilog2() + 1;
    let pages = match crate::gpu::allocating(&gpu.device, || {
        gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render-wgpu decal pages"),
            size: wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: layers,
            },
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        })
    }) {
        Ok(pages) => pages,
        Err(error) => {
            if warned.insert(format!("{channel}/pages")) {
                crate::gpu::report(&format!(
                    "render-wgpu: decal {} pages ({side}x{side}, {layers} layers) could not be allocated; decals draw without them: {error}",
                    CHANNEL_NAMES[channel]
                ));
            }
            return None;
        }
    };
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("render-wgpu decal pages"),
        });
    let mut placed = HashMap::new();
    for ((id, texture, _), origin) in images.iter().zip(&origins) {
        let Some((layer, origin)) = *origin else {
            warn(
                id,
                format!("finds no room in {layers} decal pages; decals draw without it"),
            );
            left_out += 1;
            continue;
        };
        let (width, height) = texture.size;
        for level in 0..texture.texture.mip_level_count().min(levels) {
            // A level of an image whose side is no multiple of its texel
            // covers less than the image does: its last column and row are
            // copied again into the texel the region still reaches.
            let (along, up) = ((width >> level).max(1), (height >> level).max(1));
            let reach = |side: u32| side.div_ceil(1 << level).max(1);
            let (wide, tall) = (reach(width) > along, reach(height) > up);
            let mut copy = |from: [u32; 2], to: [u32; 2], extent: [u32; 2]| {
                encoder.copy_texture_to_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &texture.texture,
                        mip_level: level,
                        origin: wgpu::Origin3d {
                            x: from[0],
                            y: from[1],
                            z: 0,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyTextureInfo {
                        texture: &pages,
                        mip_level: level,
                        origin: wgpu::Origin3d {
                            x: (origin[0] >> level) + to[0],
                            y: (origin[1] >> level) + to[1],
                            z: layer,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::Extent3d {
                        width: extent[0],
                        height: extent[1],
                        depth_or_array_layers: 1,
                    },
                );
            };
            copy([0, 0], [0, 0], [along, up]);
            if wide {
                copy([along - 1, 0], [along, 0], [1, up]);
            }
            if tall {
                copy([0, up - 1], [0, up], [along, 1]);
            }
            if wide && tall {
                copy([along - 1, up - 1], [along, up], [1, 1]);
            }
        }
        placed.insert(
            (*id).to_owned(),
            Placement {
                layer,
                origin,
                size: [width, height],
                filter: filter_of(texture),
                paged: true,
            },
        );
    }
    gpu.queue.submit([encoder.finish()]);
    let bytes = (0..levels)
        .map(|level| u64::from((side >> level).max(1)).pow(2) * 4)
        .sum::<u64>()
        * u64::from(layers);
    Some(Pages {
        view: pages.create_view(&wgpu::TextureViewDescriptor {
            label: Some("render-wgpu decal pages"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        }),
        side,
        layers,
        bytes,
        placed,
        packed_for: ids.clone(),
        left_out,
    })
}

/// `decals`' words: the header, the buckets' first entries, their lists and
/// the rows.
fn build(
    decals: &BTreeMap<u64, DecalDescriptor>,
    pages: [u32; 4],
    resolve: impl Fn(&DecalDescriptor) -> [Option<Sampled>; 3],
    words: &mut Vec<u32>,
    readout: &mut DecalReadout,
) {
    let count = decals.len();
    // Each decal's buckets: every cell its box's footprint reaches, each
    // bucket once, so no decal lays twice over one fragment.
    let mut placed: Vec<(u32, u32)> = Vec::new();
    let mut buckets: Vec<usize> = Vec::new();
    let mut rows: Vec<u32> = Vec::with_capacity(count * ROW_WORDS);
    let (mut emissive, mut normals, mut emission) = (0, false, false);
    // Each packed image's place in its pages, once (origin, then size, as
    // two 16-bit halves a word), which a packed channel's taps keep inside.
    let mut images: Vec<u32> = Vec::new();
    let mut image_index: HashMap<[u32; 4], u32> = HashMap::new();
    for (index, decal) in decals.values().enumerate() {
        emissive += u32::from(decal.emission != [0.0; 3]);
        let sampled = resolve(decal);
        normals |= sampled[NORMALS].is_some() && decal.normal_strength > 0.0;
        emission |= sampled[EMISSION].is_some() && decal.emission != [0.0; 3];
        let indices = sampled.each_ref().map(|sampled| match sampled {
            Some(sampled) if sampled.paged => {
                *image_index.entry(sampled.image).or_insert_with(|| {
                    let [x, y, width, height] = sampled.image;
                    images.extend([x | y << 16, width | height << 16]);
                    (images.len() / 2 - 1) as u32
                })
            }
            _ => 0,
        });
        let (row, low, high) = row(decal, &sampled, indices);
        rows.extend(row.iter().map(|value| value.to_bits()));
        let cells = |low: f32, high: f32| {
            (low / CELL_METRES).floor() as i32..=(high / CELL_METRES).floor() as i32
        };
        let (xs, zs) = (cells(low[0], high[0]), cells(low[2], high[2]));
        buckets.clear();
        // Widened: a footprint wider than i32 cells (a huge finite size)
        // saturates its ends, and its span is then every bucket.
        let width = |cells: &std::ops::RangeInclusive<i32>| {
            u64::try_from(i64::from(*cells.end()) - i64::from(*cells.start()) + 1).unwrap_or(0)
        };
        let span = width(&xs).saturating_mul(width(&zs));
        if span >= BUCKETS as u64 {
            buckets.extend(0..BUCKETS);
        } else {
            for x in xs {
                for z in zs.clone() {
                    buckets.push(bucket(x, z));
                }
            }
            buckets.sort_unstable();
            buckets.dedup();
        }
        placed.extend(buckets.iter().map(|bucket| (*bucket as u32, index as u32)));
    }
    // A counting sort by bucket, keeping each bucket's decals in their
    // placing order.
    let mut first = vec![0u32; BUCKETS + 1];
    for (bucket, _) in &placed {
        first[*bucket as usize + 1] += 1;
    }
    readout.busiest_bucket = first.iter().copied().max().unwrap_or(0);
    for bucket in 0..BUCKETS {
        first[bucket + 1] += first[bucket];
    }
    let mut lists = vec![0u32; placed.len()];
    let mut next = first.clone();
    for (bucket, index) in &placed {
        lists[next[*bucket as usize] as usize] = *index;
        next[*bucket as usize] += 1;
    }
    let lists_at = HEADER_WORDS + BUCKETS + 1;
    let rows_at = lists_at + lists.len();
    let images_at = rows_at + rows.len();
    words.clear();
    words.extend([count as u32, rows_at as u32, lists_at as u32]);
    words.extend(pages);
    words.push(images_at as u32);
    words.extend(first);
    words.extend(lists);
    words.extend(rows);
    words.extend(images);
    readout.decals = count as u32;
    readout.entries = placed.len() as u32;
    readout.normals = normals;
    readout.emissive = emissive;
    readout.emission = emission;
}

/// A decal's row (`decals.wgsl`), sampling each channel as `sampled` says,
/// its packed images at `images` in the image table, and its box's world
/// bounds.
fn row(
    decal: &DecalDescriptor,
    sampled: &[Option<Sampled>; 3],
    images: [u32; 3],
) -> ([f32; ROW_WORDS], [f32; 3], [f32; 3]) {
    let rotation = glam::Quat::from_array(decal.rotation).normalize();
    let center = glam::Vec3::from_array(decal.center);
    let size = glam::Vec3::from_array(decal.size).max(glam::Vec3::splat(1e-6));
    let axes = [
        rotation * glam::Vec3::X,
        rotation * glam::Vec3::Y,
        rotation * glam::Vec3::Z,
    ];
    let mut row = [0.0f32; ROW_WORDS];
    for (axis, direction) in axes.iter().enumerate() {
        let to_box = *direction / size[axis];
        row[axis * 4..axis * 4 + 3].copy_from_slice(&to_box.to_array());
        row[axis * 4 + 3] = -to_box.dot(center);
    }
    row[16..20].copy_from_slice(&decal.color);
    let mut flags = if decal.angle_falloff {
        ANGLE_FALLOFF
    } else {
        0
    } | if decal.on_vegetation {
        ON_VEGETATION
    } else {
        0
    } | if decal.on_animated { ON_ANIMATED } else { 0 };
    // Each channel's rectangle (colour at word 12, normals 32, emission
    // 36), its layer in word 31 (8 bits a channel), and its bits in the
    // flags; layers below 256 and flags below 2^24 are exact as floats.
    let mut layers = 0u32;
    for (channel, (sampled, at)) in sampled.iter().zip([12, 32, 36]).enumerate() {
        let Some(sampled) = sampled else { continue };
        row[at..at + 4].copy_from_slice(&sampled.rect);
        layers |= sampled.layer.min(255) << (8 * channel);
        let paged = if sampled.paged { PAGED } else { 0 };
        flags |= (SAMPLED | sampled.filter << 1 | paged)
            << (CHANNEL_SHIFT + CHANNEL_BITS * channel as u32);
    }
    row[31] = layers as f32;
    row[20..24].copy_from_slice(&[
        decal.roughness,
        decal.normal_strength,
        flags as f32,
        decal.fade_start as f32,
    ]);
    // The box's +y comes from its transform's second row in the shader;
    // these words carry each channel's packed image in the image table.
    for (channel, image) in images.into_iter().enumerate() {
        row[24 + channel] = f32::from_bits(image);
    }
    row[27] = decal.fade_end as f32;
    row[28..31].copy_from_slice(&decal.emission);
    let reach: glam::Vec3 = axes
        .iter()
        .enumerate()
        .map(|(axis, direction)| direction.abs() * size[axis] * 0.5)
        .sum();
    (
        row,
        (center - reach).to_array(),
        (center + reach).to_array(),
    )
}

fn bind_group(
    gpu: &Gpu,
    layout: &wgpu::BindGroupLayout,
    buffer: &wgpu::Buffer,
    [color, normals, emission]: [&wgpu::TextureView; 3],
    [color_sampler, normal_sampler, emission_sampler]: [&wgpu::Sampler; 3],
) -> wgpu::BindGroup {
    let view = |binding, view| wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::TextureView(view),
    };
    let sampler = |binding, sampler| wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::Sampler(sampler),
    };
    gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("render-wgpu decals"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            },
            view(1, color),
            sampler(2, color_sampler),
            view(3, normals),
            view(4, emission),
            sampler(5, normal_sampler),
            sampler(6, emission_sampler),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decal(center: [f32; 3], size: [f32; 3]) -> DecalDescriptor {
        DecalDescriptor {
            center,
            rotation: [0.0, 0.0, 0.0, 1.0],
            size,
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            color: [1.0; 4],
            roughness: 0.0,
            normal_strength: 0.0,
            emission: [0.0; 3],
            angle_falloff: false,
            on_vegetation: false,
            on_animated: false,
            fade_start: 0.0,
            fade_end: 0.0,
            atlas: None,
        }
    }

    /// The shader takes a box's +y, which the angle falloff compares with
    /// the surface, as its transform's second row normalized: that is the
    /// box's +y however it is turned and scaled (#11971).
    #[test]
    fn a_turned_unevenly_scaled_box_keeps_its_up_in_its_transform() {
        let rotation = glam::Quat::from_euler(glam::EulerRot::XYZ, 0.7, -1.1, 0.4);
        let tilted = DecalDescriptor {
            rotation: rotation.to_array(),
            ..decal([2.0, -1.0, 5.0], [0.3, 2.5, 7.0])
        };
        let (row, _, _) = row(&tilted, &[None; 3], [0; 3]);
        let up = glam::Vec3::from_slice(&row[4..7]).normalize();
        assert!(
            up.abs_diff_eq(rotation * glam::Vec3::Y, 1e-5),
            "{up} against {}",
            rotation * glam::Vec3::Y
        );
    }

    /// A decal wider than i32 cells is listed in every bucket, and one
    /// placed past them in one, without its span overflowing.
    #[test]
    fn a_huge_finite_decal_lies_in_every_bucket() {
        let decals = BTreeMap::from([
            (1, decal([0.0, 0.0, 0.0], [1e10, 1.0, 1.0])),
            (2, decal([3e38, 0.0, -3e38], [1.0, 1.0, 1.0])),
        ]);
        let (mut words, mut readout) = (Vec::new(), DecalReadout::default());
        build(&decals, [0; 4], |_| [None; 3], &mut words, &mut readout);
        assert_eq!(words[0], 2);
        assert_eq!(readout.entries as usize, BUCKETS + 1);
    }

    /// A decal is listed once in every bucket of the cells its box reaches,
    /// and a fragment's bucket lists every decal over it.
    #[test]
    fn the_grid_lists_each_decal_once_in_every_bucket_it_reaches() {
        let decals = BTreeMap::from([
            (7, decal([0.5, 0.0, 0.5], [0.4, 1.0, 0.4])),
            (3, decal([3.0, 0.0, -1.0], [6.0, 1.0, 1.0])),
        ]);
        let (mut words, mut readout) = (Vec::new(), DecalReadout::default());
        build(&decals, [0; 4], |_| [None; 3], &mut words, &mut readout);
        let words = &words;
        assert_eq!(words[0], 2);
        let (rows, lists) = (words[1] as usize, words[2] as usize);
        let listed = |x: f32, z: f32| -> Vec<u32> {
            let b = bucket(
                (x / CELL_METRES).floor() as i32,
                (z / CELL_METRES).floor() as i32,
            );
            (words[HEADER_WORDS + b]..words[HEADER_WORDS + b + 1])
                .map(|entry| words[lists + entry as usize])
                .collect()
        };
        // Decals are rows in id order: 3 first, then 7.
        assert_eq!(listed(0.5, 0.5), [1]);
        for x in [0.1, 2.5, 5.9] {
            assert!(listed(x, -1.0).contains(&0), "the long decal at x {x}");
        }
        assert_eq!(readout.entries, 1 + 4);
        // The small decal's row maps its centre to the box's middle and its
        // corner to the box's.
        let row = &words[rows + ROW_WORDS..rows + 2 * ROW_WORDS];
        let local = |p: [f32; 3], axis: usize| {
            let r = &row[axis * 4..axis * 4 + 4];
            let r = r
                .iter()
                .map(|word| f32::from_bits(*word))
                .collect::<Vec<_>>();
            r[0] * p[0] + r[1] * p[1] + r[2] * p[2] + r[3]
        };
        assert!(local([0.5, 0.0, 0.5], 0).abs() < 1e-6);
        assert!((local([0.7, 0.0, 0.3], 0) - 0.5).abs() < 1e-5);
        assert!((local([0.7, 0.0, 0.3], 2) + 0.5).abs() < 1e-5);
    }

    /// Slots largest first fill a page in Morton order with no gaps or
    /// overlaps, then go on to the next layer; past the layers there is no
    /// room.
    #[test]
    fn slots_tile_pages_largest_first() {
        let slots = [16, 8, 8, 8, 4, 4, 4];
        let (side, layers) = page_side(&slots, 8192, 256);
        assert_eq!((side, layers), (16, 2));
        let placed = place_slots(&slots, side, layers);
        let mut covered = vec![0u8; (side * side * layers) as usize];
        for (slot, place) in slots.iter().zip(&placed) {
            let (layer, [x, y]) = place.expect("room");
            assert_eq!((x % slot, y % slot), (0, 0), "aligned to its size");
            for dy in 0..*slot {
                for dx in 0..*slot {
                    covered[((layer * side + y + dy) * side + x + dx) as usize] += 1;
                }
            }
        }
        assert!(covered[..256].iter().all(|texel| *texel == 1));
        assert_eq!(
            covered[256..].iter().filter(|texel| **texel == 1).count(),
            3 * 64 + 3 * 16
        );
        assert_eq!(place_slots(&slots, 16, 1)[1], None);
        // Past the layers the side doubles, up to the device's.
        assert_eq!(page_side(&[8; 10], 8192, 2), (32, 1));
        assert_eq!(page_side(&[8; 10], 16, 2), (16, 2));
    }

    #[test]
    fn morton_order_interleaves_x_and_y() {
        assert_eq!(
            (0..8).map(morton).collect::<Vec<_>>(),
            [
                [0, 0],
                [1, 0],
                [0, 1],
                [1, 1],
                [2, 0],
                [3, 0],
                [2, 1],
                [3, 1]
            ]
        );
    }

    /// A placement's rectangle is the region of its image in the pages'
    /// coordinates; each channel's layer and filter ride in the row.
    #[test]
    fn rows_carry_each_channels_region_layer_and_filter() {
        let placement = Placement {
            layer: 3,
            origin: [16, 8],
            size: [8, 4],
            filter: FILTER_CRISP,
            paged: true,
        };
        let sampled = Sampled::of(placement, [32, 32], [0.5, 0.0, 1.0, 1.0]);
        assert_eq!(
            sampled.rect,
            [20.0 / 32.0, 8.0 / 32.0, 24.0 / 32.0, 12.0 / 32.0]
        );
        let (row, _, _) = row(
            &decal([0.0; 3], [1.0; 3]),
            &[
                Some(sampled),
                None,
                Some(Sampled {
                    layer: 7,
                    ..sampled
                }),
            ],
            [4, 0, 9],
        );
        assert_eq!(sampled.image, [16, 8, 8, 4]);
        assert_eq!(
            [row[24], row[25], row[26]].map(f32::to_bits),
            [4, 0, 9],
            "each channel's packed image in the table"
        );
        assert_eq!(&row[12..16], &sampled.rect);
        assert_eq!(&row[36..40], &sampled.rect);
        assert_eq!(row[31] as u32, 3 | 7 << 16);
        let flags = row[22] as u32;
        let channel = |channel: u32| (flags >> (CHANNEL_SHIFT + CHANNEL_BITS * channel)) & 15;
        assert_eq!(
            [channel(0), channel(1), channel(2)],
            [
                1 | FILTER_CRISP << 1 | PAGED,
                0,
                1 | FILTER_CRISP << 1 | PAGED
            ]
        );
    }
}
