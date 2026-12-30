//! Voxel volumes (`render_model::voxel_volume`): the cells of voxel objects
//! in textures all volumes share, which a volume's fragments walk
//! (`rusty::volume`) in place of a mesh.
//!
//! A volume is stored in tiles of 16 cells an edge. A tile with a solid cell
//! holds a slot: a byte a cell in the cell atlas (its palette entry) and a
//! bit a cell in the brick atlas. One with entries past a byte holds a second
//! slot for their high bytes. An empty tile holds none, so a volume takes
//! what its solid parts need and gives it back as they go. A table of rows
//! says where each tile's slot is and which of its bricks have a solid cell,
//! how each palette entry looks, and what each material is.
//!
//! An edit writes the bricks it covers, and its volume's node keeps its part.
//! A tile's row says all an edit needs to know of what the atlases hold of it;
//! the cells kept beside them are shared with whoever published them, for the
//! indirect light's bake and the list of the faces that give off light, which
//! rays aim at. Both atlases double when they are full, up to the device's largest
//! 3D texture; past it a tile draws empty and says so.
//!
//! A volume is drawn as the box around its solid cells, one part of its node
//! on the built-in cube (VOLUME, `pipelines.rs`). One with cells a ray may go
//! on through (glass, or a material with holes) draws with a walk that asks
//! what each cell is of ([`Sees`]), and its blended faces with a second part.
//! Those draw with one bind group, whatever volumes they are of. The faces of
//! each material with a product shader have another part, which draws with the
//! material's own ([`ProductCells`]).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap};
use std::sync::Arc;

use render_model::{
    RenderHandle, VolumeBox, VolumeEdit, VolumePaletteEntry, VolumePatch, VoxelVolume,
    MAX_VOLUME_CELLS, VOLUME_BRICK_CELLS, VOLUME_TILE_CELLS,
};

use crate::shaders::Features;
use crate::tables::{Aabb, CellLook, Tables, VolumeSurface};
use crate::volume_materials::{ProductCells, VolumeMaterials};
use crate::Gpu;

/// `rusty::volume`: slots along x and y per 2D-array layer (`volume_cells`
/// is 1024×1024 per layer, `volume_bricks` is 256×64 per layer, Z slices
/// unrolled along Y).
const SLOTS_ACROSS_X: u32 = 64;
const SLOTS_ACROSS_Y: u32 = 4;
const SLOTS_PER_LAYER: u32 = SLOTS_ACROSS_X * SLOTS_ACROSS_Y;
/// Layers of slots the atlases start with (`4 * 256 = 1024` slots, 4.5 MiB).
const INITIAL_LAYERS: u32 = 4;
/// `rusty::volume` `ROWS_ACROSS`.
const ROWS_ACROSS: u32 = 1024;
const INITIAL_LINES: u32 = 4;
/// `rusty::volume` `NO_SLOT`.
pub(crate) const NO_SLOT: u32 = u32::MAX;
/// `tile.w` encoding for a tile-local 8-bit palette stored in `volume_rows`
/// (`LOCAL_PALETTE_TAG | ((rows - 1) << 22) | base_row`).
const LOCAL_PALETTE_TAG: u32 = 0x8000_0000;
const LOCAL_PALETTE_BASE: u32 = 0x003f_ffff;
const LOCAL_PALETTE_ROWS_SHIFT: u32 = 22;
const LOCAL_PALETTE_ROWS_MASK: u32 = 0x1f;
/// Lines of the rows a part can name a macro table in (`rusty::volume`
/// `volume_grid`, 22-bit base row).
const MOST_LINES: u32 = (1 << 22) / ROWS_ACROSS;
/// Tiles per edge of a `64³` macro cell (`4×4×4 = 64` tile rows per block).
const MACRO_TILES: u32 = 4;
const MACRO_CELLS: u32 = VOLUME_TILE_CELLS * MACRO_TILES;
const MACRO_BLOCK_ROWS: u32 = MACRO_TILES * MACRO_TILES * MACRO_TILES;

const TILE: usize = VOLUME_TILE_CELLS as usize;
const BRICK: usize = VOLUME_BRICK_CELLS as usize;
/// Bricks along the edge of a tile.
const BRICKS: usize = TILE / BRICK;
const SLOT_CELLS: usize = TILE * TILE * TILE;
const SLOT_BRICKS: usize = BRICKS * BRICKS * BRICKS;
const BRICK_BYTES: usize = 8;
/// What a slot takes of both atlases.
const SLOT_BYTES: u64 = (SLOT_CELLS + SLOT_BRICKS * BRICK_BYTES) as u64;

pub(crate) type Row = [u32; 4];

/// Free runs of rows, by where they start.
#[derive(Clone, Default)]
pub(crate) struct Ranges(BTreeMap<u32, u32>);

impl Ranges {
    /// The first run with room for `count`.
    pub fn take(&mut self, count: u32) -> Option<u32> {
        let (&start, &free) = self.0.iter().find(|(_, &free)| free >= count)?;
        self.0.remove(&start);
        if free > count {
            self.0.insert(start + count, free - count);
        }
        Some(start)
    }

    pub fn give(&mut self, mut start: u32, mut count: u32) {
        if count == 0 {
            return;
        }
        if let Some(after) = self.0.remove(&(start + count)) {
            count += after;
        }
        if let Some((&before, &free)) = self.0.range(..start).next_back() {
            if before + free == start {
                self.0.remove(&before);
                (start, count) = (before, free + count);
            }
        }
        self.0.insert(start, count);
    }

    /// Nothing from `end` on is free any more.
    pub fn end_at(&mut self, end: u32) {
        self.0.split_off(&end);
        if let Some((&start, free)) = self.0.iter_mut().next_back() {
            *free = (*free).min(end - start);
        }
    }
}

/// The rows, as `rusty::volume` `volume_rows` reads them, and a copy to fill
/// a larger texture from.
pub(crate) struct Rows {
    texture: wgpu::Texture,
    copy: Vec<Row>,
    free: Ranges,
    /// Bytes written, and those sent again to a larger texture.
    written: u64,
    moved: u64,
    /// The texture was made anew: what binds it is stale.
    grown: bool,
}

impl Rows {
    fn new(gpu: &Gpu) -> Self {
        let mut free = Ranges::default();
        // Row 0 says where the materials are.
        free.give(1, INITIAL_LINES * ROWS_ACROSS - 1);
        Self {
            texture: Self::texture(gpu, INITIAL_LINES),
            copy: vec![[0; 4]; (INITIAL_LINES * ROWS_ACROSS) as usize],
            free,
            written: 0,
            moved: 0,
            grown: false,
        }
    }

    fn texture(gpu: &Gpu, lines: u32) -> wgpu::Texture {
        gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render-wgpu volume rows"),
            size: crate::target::extent(ROWS_ACROSS, lines),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        })
    }

    fn lines(&self) -> u32 {
        self.copy.len() as u32 / ROWS_ACROSS
    }

    /// `count` rows one after another; none past [`MOST_LINES`], or where the
    /// device has no room for a larger texture.
    pub fn take(&mut self, gpu: &Gpu, count: u32) -> Option<u32> {
        if let Some(start) = self.free.take(count) {
            return Some(start);
        }
        let had = self.copy.len() as u32;
        let needed = (had + count).div_ceil(ROWS_ACROSS);
        if needed > MOST_LINES {
            return None;
        }
        let lines = needed.max(self.lines() * 2).min(MOST_LINES);
        let texture = crate::gpu::allocating(&gpu.device, || Self::texture(gpu, lines)).ok()?;
        self.texture = texture;
        self.grown = true;
        self.copy.resize((lines * ROWS_ACROSS) as usize, [0; 4]);
        self.free.give(had, lines * ROWS_ACROSS - had);
        self.moved += self.upload(gpu, 0, had);
        self.free.take(count)
    }

    pub fn give(&mut self, start: u32, count: u32) {
        self.free.give(start, count);
    }

    pub fn row(&self, at: u32) -> Row {
        self.copy[at as usize]
    }

    /// Set the rows from `start` on.
    pub fn write(&mut self, gpu: &Gpu, start: u32, rows: &[Row]) {
        let count = rows.len() as u32;
        self.copy[start as usize..(start + count) as usize].copy_from_slice(rows);
        self.written += self.upload(gpu, start, count);
    }

    /// Send `count` rows from `start` on, a write for each line they are on;
    /// the bytes sent.
    fn upload(&self, gpu: &Gpu, start: u32, count: u32) -> u64 {
        let end = start + count;
        let mut at = start;
        while at < end {
            // Whole lines go together.
            let whole = at.is_multiple_of(ROWS_ACROSS) && end - at >= ROWS_ACROSS;
            let (width, lines) = if whole {
                (ROWS_ACROSS, (end - at) / ROWS_ACROSS)
            } else {
                ((ROWS_ACROSS - at % ROWS_ACROSS).min(end - at), 1)
            };
            let next = at + width * lines;
            let bytes: &[u8] = bytemuck::cast_slice(&self.copy[at as usize..next as usize]);
            gpu.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: at % ROWS_ACROSS,
                        y: at / ROWS_ACROSS,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * size_of::<Row>() as u32),
                    rows_per_image: None,
                },
                crate::target::extent(width, lines),
            );
            at = next;
        }
        u64::from(count) * size_of::<Row>() as u64
    }
}

/// The two atlases, and their free slots.
struct Atlas {
    cells: wgpu::Texture,
    bricks: wgpu::Texture,
    layers: u32,
    /// The lowest slot goes first, so the atlas fills from its start and the
    /// tiles of a new volume are written together.
    free: BinaryHeap<Reverse<u32>>,
    /// The most layers the textures may have.
    most_layers: u32,
    /// Bytes written, and those copied into larger atlases.
    written: u64,
    moved: u64,
    grown: bool,
    /// Why it cannot grow, once it could not.
    full: Option<String>,
}

fn atlas_texture(gpu: &Gpu, label: &str, texels: u32, layers: u32, cells: bool) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: SLOTS_ACROSS_X * texels,
            height: SLOTS_ACROSS_Y * texels * texels,
            depth_or_array_layers: layers,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: if cells {
            wgpu::TextureFormat::R8Uint
        } else {
            wgpu::TextureFormat::Rg32Uint
        },
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn atlas_textures(gpu: &Gpu, layers: u32) -> (wgpu::Texture, wgpu::Texture) {
    (
        atlas_texture(gpu, "render-wgpu volume cells", TILE as u32, layers, true),
        atlas_texture(
            gpu,
            "render-wgpu volume bricks",
            BRICKS as u32,
            layers,
            false,
        ),
    )
}

/// A slot's origin in its 2D-array atlas (`z` is the array layer, and `within`'s
/// z slice is unrolled along `y`).
fn slot_origin(slot: u32, texels: u32, within: [u32; 3]) -> wgpu::Origin3d {
    wgpu::Origin3d {
        x: (slot % SLOTS_ACROSS_X) * texels + within[0],
        y: ((slot / SLOTS_ACROSS_X) % SLOTS_ACROSS_Y) * texels * texels
            + within[1]
            + within[2] * texels,
        z: slot / SLOTS_PER_LAYER,
    }
}

impl Atlas {
    fn new(gpu: &Gpu) -> Self {
        let (cells, bricks) = atlas_textures(gpu, INITIAL_LAYERS);
        Self {
            cells,
            bricks,
            layers: INITIAL_LAYERS,
            free: (0..INITIAL_LAYERS * SLOTS_PER_LAYER).map(Reverse).collect(),
            most_layers: gpu.device.limits().max_texture_array_layers,
            written: 0,
            moved: 0,
            grown: false,
            full: None,
        }
    }

    fn slots(&self) -> u32 {
        self.layers * SLOTS_PER_LAYER
    }

    fn take(&mut self, gpu: &Gpu) -> Option<u32> {
        if self.free.is_empty() {
            self.grow(gpu);
        }
        self.free.pop().map(|Reverse(slot)| slot)
    }

    fn give(&mut self, slot: u32) {
        self.free.push(Reverse(slot));
        self.full = None;
    }

    /// Make room for twice the slots, or for as many as the device's 2D array
    /// layers allow, copying existing layers intact.
    fn grow(&mut self, gpu: &Gpu) {
        if self.full.is_some() {
            return;
        }
        let layers = (self.layers * 2).min(self.most_layers);
        let made = if layers > self.layers {
            crate::gpu::allocating(&gpu.device, || atlas_textures(gpu, layers))
                .map_err(|error| error.to_string())
        } else {
            Err("they fill the device's texture array layers".to_owned())
        };
        let (cells, bricks) = match made {
            Ok(made) => made,
            Err(error) => {
                crate::gpu::report(&format!(
                    "render-wgpu: voxel volumes hold {} tiles and have room for no more; the tiles past them draw empty: {error}",
                    self.slots()
                ));
                self.full = Some(error);
                return;
            }
        };
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("render-wgpu volume atlas"),
            });
        for (old, new) in [(&self.cells, &cells), (&self.bricks, &bricks)] {
            encoder.copy_texture_to_texture(old.as_image_copy(), new.as_image_copy(), old.size());
        }
        // What was written to the old textures goes first.
        gpu.queue.submit([encoder.finish()]);
        self.moved += u64::from(self.slots()) * SLOT_BYTES;
        self.free
            .extend((self.slots()..layers * SLOTS_PER_LAYER).map(Reverse));
        (self.cells, self.bricks, self.layers) = (cells, bricks, layers);
        self.grown = true;
    }

    /// Write a 2D slab of `size` texels (`size[2] == 1`) at `origin`.
    fn write_2d(
        &mut self,
        gpu: &Gpu,
        cells: bool,
        origin: wgpu::Origin3d,
        bytes: &[u8],
        stride: usize,
        size: [u32; 2],
    ) {
        let texel = if cells { 1 } else { BRICK_BYTES };
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: if cells { &self.cells } else { &self.bricks },
                mip_level: 0,
                origin,
                aspect: wgpu::TextureAspect::All,
            },
            bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride as u32),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
        );
        self.written += u64::from(size[0]) * u64::from(size[1]) * texel as u64;
    }

    /// Write a 3D sub-box of a slot (`size` texels from `within` on), unrolling
    /// its Z slices along Y inside the slot's 2D rectangle.
    #[allow(clippy::too_many_arguments, reason = "one sub-box atlas upload")]
    fn write_box(
        &mut self,
        gpu: &Gpu,
        cells: bool,
        slot: u32,
        within: [u32; 3],
        bytes: &[u8],
        (width, height): (usize, usize),
        size: [u32; 3],
    ) {
        let texels = if cells { TILE as u32 } else { BRICKS as u32 };
        let texel_bytes = if cells { 1 } else { BRICK_BYTES };
        let stride = width * texel_bytes;
        if size[1] == texels && height == texels as usize {
            let origin = slot_origin(slot, texels, within);
            self.write_2d(
                gpu,
                cells,
                origin,
                bytes,
                stride,
                [size[0], size[1] * size[2]],
            );
            return;
        }
        let slice_bytes = stride * height;
        for z in 0..size[2] {
            let origin = slot_origin(slot, texels, [within[0], within[1], within[2] + z]);
            let start = z as usize * slice_bytes;
            self.write_2d(
                gpu,
                cells,
                origin,
                &bytes[start..start + slice_bytes],
                stride,
                [size[0], size[1]],
            );
        }
    }
}

/// Slots next to each other along x within a row of [`SLOTS_ACROSS_X`] whose
/// texels go to the atlases together.
#[derive(Default)]
struct Run {
    first: u32,
    cells: Vec<[u8; SLOT_CELLS]>,
    bricks: Vec<[u64; SLOT_BRICKS]>,
}

impl Run {
    fn holds(&self, slot: u32) -> bool {
        !self.cells.is_empty()
            && slot == self.first + self.cells.len() as u32
            && !slot.is_multiple_of(SLOTS_ACROSS_X)
    }

    fn write(&mut self, gpu: &Gpu, atlas: &mut Atlas) {
        let count = self.cells.len();
        if count == 0 {
            return;
        }
        let tile = TILE as u32;
        let rows = TILE * TILE;
        let mut cells = vec![0; count * SLOT_CELLS];
        for (slot, held) in self.cells.iter().enumerate() {
            for row in 0..rows {
                let src = row * TILE;
                let dst = (row * count + slot) * TILE;
                cells[dst..dst + TILE].copy_from_slice(&held[src..src + TILE]);
            }
        }
        atlas.write_2d(
            gpu,
            true,
            slot_origin(self.first, tile, [0; 3]),
            &cells,
            count * TILE,
            [count as u32 * tile, rows as u32],
        );
        let edge = BRICKS as u32;
        let brick_rows = BRICKS * BRICKS;
        let mut bricks = vec![0u64; count * SLOT_BRICKS];
        for (slot, held) in self.bricks.iter().enumerate() {
            for row in 0..brick_rows {
                let src = row * BRICKS;
                let dst = (row * count + slot) * BRICKS;
                bricks[dst..dst + BRICKS].copy_from_slice(&held[src..src + BRICKS]);
            }
        }
        atlas.write_2d(
            gpu,
            false,
            slot_origin(self.first, edge, [0; 3]),
            &brick_bytes(&bricks),
            count * BRICKS * BRICK_BYTES,
            [count as u32 * edge, brick_rows as u32],
        );
        self.cells.clear();
        self.bricks.clear();
    }
}

/// Bricks' solid cells as the atlas holds them: the low word first.
fn brick_bytes(bricks: &[u64]) -> Vec<u8> {
    bricks.iter().flat_map(|bits| bits.to_le_bytes()).collect()
}

/// Where a volume is in the textures.
struct Stored {
    /// Its grid in tiles (for `lit`/`relight`).
    across: [u32; 3],
    /// Its grid in `64³` macro cells.
    macro_across: [u32; 3],
    /// Its first macro row; none when the rows had no room for them.
    macros: Option<u32>,
    /// Its palette's first row, the entries there and the rows it holds.
    palette: Option<u32>,
    entries: u32,
    held: u32,
    /// The table's place for each of its materials.
    materials: Vec<u32>,
    /// The volume as it now is, its tiles shared with whoever else holds it.
    volume: Arc<VoxelVolume>,
    /// Its number among all that were defined.
    number: u64,
    /// Each of its materials, by what the indirect light's bake reads of it.
    looks: Arc<[CellLook]>,
    sees: Sees,
    /// The materials its cells have that are to draw apart.
    products: Arc<[ProductCells]>,
    /// The table's places of those that do ([`Volumes::draw_apart`]).
    apart: Vec<u32>,
    /// Each entry's faces that give off light, a bit a face.
    glowing: Vec<u8>,
    /// The faces that do and are open to it, by the tile their cells are in,
    /// in their numbers' order; and all of them by material, for whoever
    /// lights by them, then by the axis they face along, with how many each has.
    lit: BTreeMap<u32, Vec<GlowingFace>>,
    faces: Arc<[GlowingFace]>,
    faces_of: Vec<((u16, usize), u32)>,
}

/// An open face of a voxel volume that gives off light, as `ray_glow.wgsl`
/// `pick_face` reads it: its cell ([`packed_cell`]), then which of
/// the cell's faces it is, by a palette entry's, under the cell's entry.
pub(crate) type GlowingFace = [u32; 2];
const FACE_BITS: u32 = 3;

/// The faces of one material that face along one axis, among a volume's glowing
/// ones: those from `first`, `count` of them. A part may stretch its cells, so
/// that faces of one axis are larger than another's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FaceLamp {
    pub first: u32,
    pub count: u32,
    pub axis: usize,
    /// Of the material's mean emission.
    pub luminance: f32,
}

/// What a ray may see through a volume, by the looks its cells may have.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Sees {
    /// It may go on through some of its cells: they do not hide what is
    /// beside them, or their faces have holes or blend.
    pub through: bool,
    /// Some of them have blended faces that its own draws show.
    pub blended: bool,
    /// What its opaque cells' materials have it compile in.
    pub features: Features,
    /// What its blended cells' materials have it compile in.
    pub blended_features: Features,
    /// Some of its blended cells cast a coloured sun shadow
    /// (`MATERIAL_TINTED_SHADOW`).
    pub tinted_shadow: bool,
}

impl Stored {
    /// Read what its materials are. Whether that is not what it was.
    fn look(&mut self, materials: &VolumeMaterials, tables: &Tables) -> bool {
        let looks: Arc<[CellLook]> = (self.materials.iter())
            .map(|&place| materials.look(place, tables))
            .collect();
        let mut anew = looks != self.looks;
        self.looks = looks;
        let features: Vec<Features> = (self.materials.iter())
            .map(|&place| materials.features(place, tables))
            .collect();
        let sees = self.seen_through(&features);
        anew |= sees != self.sees;
        self.sees = sees;
        let mut faces: BTreeSet<u16> = BTreeSet::new();
        faces.extend((self.volume.palette.iter().skip(1)).flat_map(|look| look.faces));
        let products: Arc<[ProductCells]> = (faces.into_iter())
            .filter_map(|material| self.materials.get(usize::from(material)))
            .filter_map(|&place| materials.product(place, tables))
            .collect();
        anew |= products != self.products;
        self.products = products;
        // A blended face gives no light to aim at, as a blended part does not.
        let faces = |look: &VolumePaletteEntry| {
            (look.faces.iter().enumerate())
                .filter(|(_, &material)| self.luminance(material) > 0.0)
                .filter(|(_, &material)| !self.cell_look(material).blended)
                .fold(0, |faces, (face, _)| faces | 1 << face)
        };
        let entries = self.volume.palette.iter().enumerate();
        let glowing: Vec<u8> = entries
            .map(|(entry, look)| if entry == 0 { 0 } else { faces(look) })
            .collect();
        // An entry an edit added is of no cell yet but those of its patches.
        let same = !self.glowing.is_empty() && glowing.starts_with(&self.glowing);
        self.glowing = glowing;
        if !same {
            self.light();
        }
        anew
    }

    /// `features`: what each of its materials has it compile in.
    fn seen_through(&self, features: &[Features]) -> Sees {
        let mut sees = Sees::default();
        for look in self.volume.palette.iter().skip(1) {
            sees.through |= look.see_through.is_some();
            for material in look.faces {
                let look = self.cell_look(material);
                let has = features.get(usize::from(material)).copied();
                let has = has.unwrap_or_default();
                sees.through |= look.masked || look.blended;
                sees.tinted_shadow |= look.shadow_transmission.max_element() > 0.0;
                if look.blended {
                    if has.contains(Features::PRODUCT_CELLS) {
                        sees.blended_features = sees.blended_features | Features::PRODUCT_CELLS;
                    } else {
                        sees.blended = true;
                        sees.blended_features = sees.blended_features | has;
                    }
                } else {
                    sees.features = sees.features | has;
                }
            }
        }
        sees
    }

    fn cell_look(&self, material: u16) -> CellLook {
        (self.looks.get(usize::from(material)).copied()).unwrap_or_default()
    }

    fn glows(&self) -> bool {
        self.glowing.iter().any(|&faces| faces != 0)
    }

    /// Whether a cell of palette entry `own` has a face toward one of
    /// `beside` (`rusty::volume` `has_face`).
    fn has_face(&self, own: u16, beside: u16) -> bool {
        let kind = |entry: u16| self.volume.palette[usize::from(entry)].see_through;
        beside == 0 || kind(beside).is_some_and(|slot| kind(own) != Some(slot))
    }

    /// Find all the faces that give off light.
    fn light(&mut self) {
        let tiles = 0..self.volume.cells.tiles().len() as u32;
        let everywhere = VolumeBox {
            min: [0; 3],
            max: self.volume.cells.dims(),
        };
        self.lit = (tiles.filter(|_| self.glows()))
            .map(|tile| (tile, self.lit_faces(tile, everywhere)))
            .filter(|(_, lit)| !lit.is_empty())
            .collect();
        self.gather();
    }

    /// Put the faces that give off light in one list, by material and axis.
    fn gather(&mut self) {
        let mut faces: BTreeMap<(u16, usize), Vec<GlowingFace>> = BTreeMap::new();
        for &face in self.lit.values().flatten() {
            let axis = (face[1] & ((1 << FACE_BITS) - 1)) as usize / 2;
            let of = (self.material_of(face), axis);
            faces.entry(of).or_default().push(face);
        }
        self.faces_of = (faces.iter())
            .map(|(&of, faces)| (of, faces.len() as u32))
            .collect();
        self.faces = faces.into_values().flatten().collect();
    }

    fn material_of(&self, [_, face]: GlowingFace) -> u16 {
        let look = &self.volume.palette[(face >> FACE_BITS) as usize];
        look.faces[(face & ((1 << FACE_BITS) - 1)) as usize]
    }

    /// The luminance of a material's mean emission.
    fn luminance(&self, material: u16) -> f32 {
        crate::probes::luminance_of(self.cell_look(material).look.emission)
    }

    /// The light `faces` give off: their luminance times their area.
    fn glow<'a>(&self, faces: impl IntoIterator<Item = &'a GlowingFace>) -> f32 {
        let area = self.volume.cell_size * self.volume.cell_size;
        faces.into_iter().fold(0.0, |glow, &face| {
            glow + self.luminance(self.material_of(face)) * area
        })
    }

    /// The faces of a tile's cells in `within` that give off light and are
    /// open to it, in the order of their numbers.
    fn lit_faces(&self, tile: u32, within: VolumeBox) -> Vec<GlowingFace> {
        let Some(held) = &self.volume.cells.tiles()[tile as usize] else {
            return Vec::new();
        };
        let corner = [
            tile % self.across[0],
            tile / self.across[0] % self.across[1],
            tile / self.across[0] / self.across[1],
        ]
        .map(|at| at * VOLUME_TILE_CELLS);
        let of = |axis: usize| {
            let first = within.min[axis].max(corner[axis]) - corner[axis];
            let end = within.max[axis].min(corner[axis] + VOLUME_TILE_CELLS);
            first..end.saturating_sub(corner[axis])
        };
        let mut lit = Vec::new();
        for (z, y) in of(2).flat_map(|z| of(1).map(move |y| (z, y))) {
            for x in of(0) {
                let at = x + (y + z * VOLUME_TILE_CELLS) * VOLUME_TILE_CELLS;
                let entry = held[at as usize];
                let faces = self.glowing[usize::from(entry)];
                if faces == 0 {
                    continue;
                }
                let cell = [corner[0] + x, corner[1] + y, corner[2] + z];
                for face in (0..6).filter(|face| faces & 1 << face != 0) {
                    let axis = face as usize / 2;
                    let mut beside = cell;
                    let step = if face % 2 == 0 { 1 } else { u32::MAX };
                    beside[axis] = beside[axis].wrapping_add(step);
                    let open = beside[axis] >= self.volume.cells.dims()[axis]
                        || self.has_face(entry, self.volume.cells.get(beside));
                    if open {
                        lit.push([packed_cell(cell), face | u32::from(entry) << FACE_BITS]);
                    }
                }
            }
        }
        lit
    }

    /// Find the faces that give off light anew where `patches` changed cells:
    /// the light of those that came and went.
    fn relight(&mut self, patches: &[VolumePatch]) -> f32 {
        if !self.glows() {
            return 0.0;
        }
        let mut glow = 0.0;
        for VolumePatch { region, .. } in patches {
            // A cell opens and covers the faces beside it, in the next tile too.
            let dims = self.volume.cells.dims();
            let around = VolumeBox {
                min: region.min.map(|at| at.saturating_sub(1)),
                max: std::array::from_fn(|axis| (region.max[axis] + 1).min(dims[axis])),
            };
            let first = around.min.map(|at| at / VOLUME_TILE_CELLS);
            let last = around.max.map(|at| at.div_ceil(VOLUME_TILE_CELLS));
            for (z, y) in (first[2]..last[2]).flat_map(|z| (first[1]..last[1]).map(move |y| (z, y)))
            {
                for x in first[0]..last[0] {
                    glow +=
                        self.relight_tile(x + (y + z * self.across[1]) * self.across[0], around);
                }
            }
        }
        if glow > 0.0 {
            self.gather();
        }
        glow
    }

    /// As [`Self::relight`], for a tile's cells in `around`.
    fn relight_tile(&mut self, tile: u32, around: VolumeBox) -> f32 {
        let now = self.lit_faces(tile, around);
        let mut lit = self.lit.remove(&tile).unwrap_or_default();
        let before: Vec<_> = lit
            .extract_if(.., |[cell, _]| {
                let at = [0, 10, 20].map(|bits| *cell >> bits & 0x3ff);
                (0..3).all(|axis| (around.min[axis]..around.max[axis]).contains(&at[axis]))
            })
            .collect();
        let gone = |from: &[GlowingFace], to: &[GlowingFace]| {
            self.glow((from.iter()).filter(|face| to.binary_search(face).is_err()))
        };
        let glow = gone(&before, &now) + gone(&now, &before);
        lit.extend(now);
        lit.sort_unstable();
        if !lit.is_empty() {
            self.lit.insert(tile, lit);
        }
        glow
    }

    /// A box of cells in the volume's own space.
    fn metres(&self, VolumeBox { min, max }: VolumeBox) -> Aabb {
        let metres =
            |corner: [u32; 3]| glam::Vec3::from(corner.map(|at| at as f32)) * self.volume.cell_size;
        Aabb {
            min: metres(min),
            max: metres(max),
        }
    }
}

/// What a volume's part says of it: its row's `palette`
/// (`rusty::volume` `volume_grid`), texture space and local bounds.
pub(crate) struct VolumePart {
    pub words: [u32; 4],
    pub texture_space: [f32; 4],
    pub bounds: Aabb,
    pub sees: Sees,
    pub products: Arc<[ProductCells]>,
}

/// The voxel volumes, for diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VolumeReadout {
    pub volumes: u32,
    /// Tiles with a solid cell that hold a slot, those with a second for
    /// entries past a byte counted twice, and the slots there are.
    pub slots_used: u32,
    pub slots: u32,
    /// Bytes of the cell and brick atlases, of the rows, and of the
    /// materials' maps.
    pub atlas_bytes: u64,
    pub row_bytes: u64,
    pub map_bytes: u64,
    /// Volumes defined and edits applied since the renderer was made, and
    /// what each sent the device: a definition its whole grid, an edit its
    /// bricks. Texels and rows, without the rows' padding.
    pub defined: u64,
    pub defined_bytes: u64,
    pub edits: u64,
    pub edited_bytes: u64,
    /// Times the atlases were made larger, and the bytes moved to larger
    /// atlases and rows, which `defined_bytes` and `edited_bytes` leave out.
    pub grown: u32,
    pub grown_bytes: u64,
    /// Tiles that draw empty, for want of room or of a volume larger than one
    /// may be, and why the last of them do.
    pub tiles_refused: u64,
    pub refused: Option<String>,
}

pub(crate) struct Volumes {
    rows: Rows,
    atlas: Atlas,
    volumes: HashMap<String, Stored>,
    /// The nodes drawing each, whether it is defined or not.
    drawn: HashMap<String, BTreeSet<RenderHandle>>,
    materials: VolumeMaterials,
    /// The last volume that has no tiles here, while it is defined, and why.
    unstored: Option<(String, String)>,
    layout: wgpu::BindGroupLayout,
    /// The rows', brick atlas's and cell atlas's textures as bound.
    views: [wgpu::TextureView; 3],
    bind_group: Option<wgpu::BindGroup>,
    /// Counts the times what a group binds was made anew.
    bound: u64,
    readout: VolumeReadout,
}

fn store_views(rows: &Rows, atlas: &Atlas) -> [wgpu::TextureView; 3] {
    let array = |texture: &wgpu::Texture| {
        texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        })
    };
    [
        rows.texture.create_view(&Default::default()),
        array(&atlas.bricks),
        array(&atlas.cells),
    ]
}

/// What a volume's passes bind in group 1 (`rusty::volume`,
/// `rusty::volume_material`).
pub(crate) fn layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("render-wgpu volumes"),
        entries: &store_entries(
            0,
            wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE,
        ),
    })
}

/// The store's part of a group's layout, from binding `first` on
/// ([`Volumes::bindings`]).
pub(crate) fn store_entries(
    first: u32,
    visibility: wgpu::ShaderStages,
) -> [wgpu::BindGroupLayoutEntry; 8] {
    let texture = |sample_type, view_dimension| wgpu::BindingType::Texture {
        sample_type,
        view_dimension,
        multisampled: false,
    };
    let uint = wgpu::TextureSampleType::Uint;
    let color = texture(
        wgpu::TextureSampleType::Float { filterable: true },
        wgpu::TextureViewDimension::D2Array,
    );
    let mut binding = first;
    [
        texture(uint, wgpu::TextureViewDimension::D2),
        texture(uint, wgpu::TextureViewDimension::D2Array),
        texture(uint, wgpu::TextureViewDimension::D2Array),
        color,
        color,
        color,
        color,
        wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
    ]
    .map(|ty| {
        binding += 1;
        wgpu::BindGroupLayoutEntry {
            binding: binding - 1,
            visibility,
            ty,
            count: None,
        }
    })
}

/// Which of the store's entries find a cell and its holes: its rows, bricks
/// and cells, its materials' base maps and their sampler.
const WALKED: [usize; 5] = [0, 1, 2, 3, 7];

/// Those of the store's layout, from binding `first` on ([`Volumes::walked`]).
pub(crate) fn walked_entries(
    first: u32,
    visibility: wgpu::ShaderStages,
) -> Vec<wgpu::BindGroupLayoutEntry> {
    let store = store_entries(0, visibility);
    (WALKED.into_iter().zip(first..))
        .map(|(entry, binding)| wgpu::BindGroupLayoutEntry {
            binding,
            ..store[entry]
        })
        .collect()
}

const FACE_APART_SHIFT: u32 = 24;

/// A palette entry's row: the table's place for each face's material, two to
/// a word, then the turns, its kind (`rusty::volume` `see_through_kind`) and a
/// bit for each face whose material is of `apart`
/// (`rusty::volume_material` `FACE_APART_SHIFT`).
fn palette_row(entry: &VolumePaletteEntry, materials: &[u32], apart: &[u32]) -> Row {
    let place = |face: usize| {
        materials
            .get(usize::from(entry.faces[face]))
            .copied()
            .unwrap_or(0)
    };
    let pair = |face: usize| place(face) | place(face + 1) << 16;
    let kind = (entry.see_through).map_or(0, |slot| u32::from(slot) + 1);
    let faces = (0..entry.faces.len()).filter(|&face| apart.contains(&place(face)));
    let faces = faces.fold(0, |faces, face| faces | 1 << face);
    [
        pair(0),
        pair(2),
        pair(4),
        u32::from(entry.turns & 3) | kind << 2 | faces << FACE_APART_SHIFT,
    ]
}

fn packed_cell(cell: [u32; 3]) -> u32 {
    cell[0] | cell[1] << 10 | cell[2] << 20
}

impl Volumes {
    pub fn new(
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        defaults: &crate::layers::LayerArrays,
    ) -> Self {
        let (rows, atlas) = (Rows::new(gpu), Atlas::new(gpu));
        Self {
            views: store_views(&rows, &atlas),
            rows,
            atlas,
            volumes: HashMap::new(),
            drawn: HashMap::new(),
            materials: VolumeMaterials::new(gpu, defaults),
            unstored: None,
            layout: layout.clone(),
            bind_group: None,
            bound: 0,
            readout: VolumeReadout::default(),
        }
    }

    /// Store a volume, in place of one with its id.
    pub fn define(&mut self, gpu: &Gpu, tables: &Tables, volume: &VoxelVolume) {
        self.release(&volume.id);
        let before = self.written();
        let dims = volume.cells.dims();
        let across = dims.map(|edge| edge.div_ceil(VOLUME_TILE_CELLS));
        let macro_across = dims.map(|edge| edge.div_ceil(MACRO_CELLS));
        let macro_count: u32 = macro_across.iter().product();
        let fits = dims.iter().all(|&edge| edge <= MAX_VOLUME_CELLS);
        let macros = fits.then(|| self.rows.take(gpu, macro_count)).flatten();
        let mut stored = Stored {
            across,
            macro_across,
            macros,
            palette: None,
            entries: 0,
            held: 0,
            materials: Vec::new(),
            volume: Arc::new(volume.clone()),
            number: self.readout.defined,
            looks: Arc::default(),
            sees: Sees::default(),
            products: Arc::new([]),
            apart: Vec::new(),
            glowing: Vec::new(),
            lit: BTreeMap::new(),
            faces: Arc::default(),
            faces_of: Vec::new(),
        };
        self.extend_look(gpu, &mut stored, &volume.palette, &volume.materials);
        stored.look(&self.materials, tables);
        if let Some(macros) = macros {
            let mut macro_rows = Vec::with_capacity(macro_count as usize);
            let mut run = Run::default();
            for mz in 0..macro_across[2] {
                for my in 0..macro_across[1] {
                    for mx in 0..macro_across[0] {
                        let base_t = [mx, my, mz].map(|at| at * MACRO_TILES);
                        let end_t: [u32; 3] = std::array::from_fn(|axis| {
                            (base_t[axis] + MACRO_TILES).min(across[axis])
                        });
                        let populated = (base_t[2]..end_t[2]).any(|tz| {
                            (base_t[1]..end_t[1]).any(|ty| {
                                (base_t[0]..end_t[0])
                                    .any(|tx| !volume.cells.tile_is_empty([tx, ty, tz]))
                            })
                        });
                        if !populated {
                            macro_rows.push([NO_SLOT, 0, 0, 0]);
                            continue;
                        }
                        let Some(block_base) = self.rows.take(gpu, MACRO_BLOCK_ROWS) else {
                            self.readout.tiles_refused += u64::from(MACRO_BLOCK_ROWS);
                            macro_rows.push([NO_SLOT, 0, 0, 0]);
                            continue;
                        };
                        let mut tile_rows = [[NO_SLOT, 0, 0, NO_SLOT]; MACRO_BLOCK_ROWS as usize];
                        for tz in base_t[2]..end_t[2] {
                            for ty in base_t[1]..end_t[1] {
                                for tx in base_t[0]..end_t[0] {
                                    if volume.cells.tile_is_empty([tx, ty, tz]) {
                                        continue;
                                    }
                                    let min = [tx, ty, tz].map(|at| at * VOLUME_TILE_CELLS);
                                    let region = VolumeBox {
                                        min,
                                        max: std::array::from_fn(|axis| {
                                            (min[axis] + VOLUME_TILE_CELLS).min(dims[axis])
                                        }),
                                    };
                                    let sub = (tx - base_t[0])
                                        + ((ty - base_t[1]) + (tz - base_t[2]) * MACRO_TILES)
                                            * MACRO_TILES;
                                    tile_rows[sub as usize] = self.store_tile(
                                        gpu,
                                        &mut run,
                                        region,
                                        &volume.cells.region(region),
                                    );
                                }
                            }
                        }
                        self.rows.write(gpu, block_base, &tile_rows);
                        macro_rows.push([block_base, 0, 0, 0]);
                    }
                }
            }
            run.write(gpu, &mut self.atlas);
            self.rows.write(gpu, macros, &macro_rows);
        } else {
            let count: u32 = across.iter().product();
            // A part and a kept face have ten bits for a cell along each axis.
            let why = match fits {
                true => format!("there is no room for the rows of its {macro_count} macro cells"),
                false => {
                    format!("its {dims:?} cells are more than {MAX_VOLUME_CELLS} along an edge")
                }
            };
            let why = format!("voxel volume {} draws nothing: {why}", volume.id);
            crate::gpu::report(&format!("render-wgpu: {why}"));
            self.unstored = Some((volume.id.clone(), why));
            self.readout.tiles_refused += u64::from(count);
        }
        self.volumes.insert(volume.id.clone(), stored);
        self.readout.defined += 1;
        self.readout.defined_bytes += self.written() - before;
    }

    fn written(&self) -> u64 {
        self.rows.written + self.atlas.written
    }

    /// Encode a full `16³` tile into `low` bytes plus either `NO_SLOT`, a
    /// compact tile-local 8-bit palette in `volume_rows` (up to 255 distinct
    /// non-zero `u16` entries), or raw `high` bytes when one tile alone holds
    /// more than 255 distinct entries.
    fn encode_tile(
        &mut self,
        gpu: &Gpu,
        raw: &[u16; SLOT_CELLS],
    ) -> ([u8; SLOT_CELLS], Option<[u8; SLOT_CELLS]>, u32) {
        let mut low = [0u8; SLOT_CELLS];
        if raw.iter().all(|&entry| entry <= 0xff) {
            for (dst, &src) in low.iter_mut().zip(raw) {
                *dst = src as u8;
            }
            return (low, None, NO_SLOT);
        }
        let mut map = HashMap::<u16, u8>::new();
        let mut unique = Vec::<u16>::new();
        let mut fits_local = true;
        for (dst, &entry) in low.iter_mut().zip(raw) {
            if entry == 0 {
                continue;
            }
            if let Some(&idx) = map.get(&entry) {
                *dst = idx;
                continue;
            }
            if unique.len() >= 255 {
                fits_local = false;
                break;
            }
            let idx = unique.len() as u8 + 1;
            unique.push(entry);
            map.insert(entry, idx);
            *dst = idx;
        }
        if fits_local {
            let rows_needed = unique.len().div_ceil(8) as u32;
            if let Some(base) = self.rows.take(gpu, rows_needed) {
                let mut rows = vec![[0u32; 4]; rows_needed as usize];
                for (i, &entry) in unique.iter().enumerate() {
                    rows[i >> 3][(i >> 1) & 3] |= u32::from(entry) << ((i & 1) * 16);
                }
                self.rows.write(gpu, base, &rows);
                let tag =
                    LOCAL_PALETTE_TAG | ((rows_needed - 1) << LOCAL_PALETTE_ROWS_SHIFT) | base;
                return (low, None, tag);
            }
        }
        let mut high = [0u8; SLOT_CELLS];
        for ((lo, hi), &entry) in low.iter_mut().zip(&mut high).zip(raw) {
            [*lo, *hi] = entry.to_le_bytes();
        }
        (low, Some(high), NO_SLOT)
    }

    fn store_full_tile(&mut self, gpu: &Gpu, run: &mut Run, raw: &[u16; SLOT_CELLS]) -> Row {
        let mut bricks = [0u64; SLOT_BRICKS];
        for z in 0..TILE {
            for y in 0..TILE {
                for x in 0..TILE {
                    if raw[x + (y + z * TILE) * TILE] == 0 {
                        continue;
                    }
                    let brick = x / BRICK + (y / BRICK + z / BRICK * BRICKS) * BRICKS;
                    bricks[brick] |= 1 << (x % BRICK + (y % BRICK + z % BRICK * BRICK) * BRICK);
                }
            }
        }
        let held = brick_mask(&bricks);
        if held == 0 {
            return [NO_SLOT, 0, 0, NO_SLOT];
        }
        let Some(slot) = self.atlas.take(gpu) else {
            self.readout.tiles_refused += 1;
            return [NO_SLOT, 0, 0, NO_SLOT];
        };
        let (low, high, mut w) = self.encode_tile(gpu, raw);
        if !run.holds(slot) {
            run.write(gpu, &mut self.atlas);
            run.first = slot;
        }
        run.cells.push(low);
        run.bricks.push(bricks);
        if let Some(high) = high {
            if let Some(wide) = self.atlas.take(gpu) {
                self.atlas.write_box(
                    gpu,
                    true,
                    wide,
                    [0; 3],
                    &high,
                    (TILE, TILE),
                    [TILE as u32; 3],
                );
                w = wide;
            }
        }
        [slot, held as u32, (held >> 32) as u32, w]
    }

    fn free_tile_row(&mut self, [slot, _, _, w]: Row) {
        if slot != NO_SLOT {
            self.atlas.give(slot);
        }
        if w == NO_SLOT {
            return;
        }
        if w & LOCAL_PALETTE_TAG != 0 {
            let base = w & LOCAL_PALETTE_BASE;
            let count = ((w >> LOCAL_PALETTE_ROWS_SHIFT) & LOCAL_PALETTE_ROWS_MASK) + 1;
            self.rows.give(base, count);
        } else {
            self.atlas.give(w);
        }
    }

    /// A new tile's row, its cells (X first over `region`, which starts at
    /// the tile's corner) added to `run`, which is written when the tile's
    /// slot does not follow it.
    fn store_tile(&mut self, gpu: &Gpu, run: &mut Run, region: VolumeBox, cells: &[u16]) -> Row {
        let mut raw = [0u16; SLOT_CELLS];
        let size = region.size().map(|edge| edge as usize);
        for (row, entries) in cells.chunks_exact(size[0]).enumerate() {
            let (y, z) = (row % size[1], row / size[1]);
            let dst = (y + z * TILE) * TILE;
            raw[dst..dst + size[0]].copy_from_slice(entries);
        }
        self.store_full_tile(gpu, run, &raw)
    }

    /// Add `palette` and `materials` to the end of a volume's.
    fn extend_look(
        &mut self,
        gpu: &Gpu,
        stored: &mut Stored,
        palette: &[VolumePaletteEntry],
        materials: &[String],
    ) {
        for material in materials {
            stored
                .materials
                .push(self.materials.take(material, stored.materials.len()));
        }
        if palette.is_empty() {
            return;
        }
        let entries = stored.entries + palette.len() as u32;
        if entries > stored.held {
            let held = entries.next_power_of_two();
            let start = self.rows.take(gpu, held);
            if let (Some(start), Some(old)) = (start, stored.palette) {
                let kept: Vec<Row> = (old..old + stored.entries)
                    .map(|at| self.rows.row(at))
                    .collect();
                self.rows.write(gpu, start, &kept);
            }
            if let Some(old) = stored.palette {
                self.rows.give(old, stored.held);
            }
            stored.palette = start;
            stored.held = start.map_or(0, |_| held);
        }
        if let Some(start) = stored.palette {
            let rows: Vec<Row> = palette
                .iter()
                .map(|entry| palette_row(entry, &stored.materials, &stored.apart))
                .collect();
            self.rows.write(gpu, start + stored.entries, &rows);
        }
        stored.entries = entries;
    }

    /// The parts drawing a volume are now these for its materials that draw
    /// apart. Until then the faces of a new one draw with the rest: its part
    /// may wait for its shader.
    pub fn draw_apart(&mut self, gpu: &Gpu, id: &str, products: &[ProductCells]) {
        let Some(stored) = self.volumes.get_mut(id) else {
            return;
        };
        let apart: Vec<u32> = products.iter().map(|cells| cells.place).collect();
        if stored.apart == apart {
            return;
        }
        stored.apart = apart;
        if let Some(start) = stored.palette {
            let rows: Vec<Row> = (stored.volume.palette.iter())
                .map(|entry| palette_row(entry, &stored.materials, &stored.apart))
                .collect();
            self.rows.write(gpu, start, &rows);
        }
    }

    /// Bring a stored volume to where `edit` left it: the boxes whose cells
    /// changed, in its own space, and the light the edit gave or took
    /// (`Parts::carve`). None for one that is not stored.
    pub fn update(
        &mut self,
        gpu: &Gpu,
        tables: &Tables,
        id: &str,
        edit: &VolumeEdit,
    ) -> Option<Vec<(Aabb, f32)>> {
        let mut stored = self.volumes.remove(id)?;
        let before = self.written();
        self.extend_look(gpu, &mut stored, &edit.palette, &edit.materials);
        for patch in &edit.patches {
            self.patch(gpu, &stored, patch);
            Arc::make_mut(&mut stored.volume).apply(&VolumeEdit {
                palette: Vec::new(),
                materials: Vec::new(),
                occupied: edit.occupied,
                patches: std::slice::from_ref(patch).to_vec(),
            });
        }
        {
            let volume = Arc::make_mut(&mut stored.volume);
            volume.palette.extend_from_slice(&edit.palette);
            volume.materials.extend(edit.materials.iter().cloned());
            volume.occupied = edit.occupied;
        }
        if !(edit.palette.is_empty() && edit.materials.is_empty()) {
            stored.look(&self.materials, tables);
        }
        let glow = stored.relight(&edit.patches);
        let carved = (edit.patches.iter())
            .map(|patch| (stored.metres(patch.region), glow))
            .collect();
        self.volumes.insert(id.to_owned(), stored);
        self.readout.edits += 1;
        self.readout.edited_bytes += self.written() - before;
        Some(carved)
    }

    /// Write the bricks a patch covers, a tile at a time, allocating or
    /// freeing `64³` macro blocks as they become populated or empty.
    fn patch(&mut self, gpu: &Gpu, stored: &Stored, patch: &VolumePatch) {
        let Some(macros) = stored.macros else {
            return;
        };
        let VolumeBox { min, max } = patch.region;
        let size = patch.region.size().map(|edge| edge as usize);
        let first = min.map(|at| at / VOLUME_TILE_CELLS);
        let last = max.map(|at| at.div_ceil(VOLUME_TILE_CELLS));
        let mut touched_macros = BTreeSet::new();
        for z in first[2]..last[2] {
            for y in first[1]..last[1] {
                for x in first[0]..last[0] {
                    let corner = [x, y, z].map(|at| at * VOLUME_TILE_CELLS);
                    let part = VolumeBox {
                        min: std::array::from_fn(|axis| corner[axis].max(min[axis])),
                        max: std::array::from_fn(|axis| {
                            (corner[axis] + VOLUME_TILE_CELLS).min(max[axis])
                        }),
                    };
                    let from: [usize; 3] =
                        std::array::from_fn(|axis| (part.min[axis] - min[axis]) as usize);
                    let entry = |cell: [usize; 3]| {
                        patch.cells[from[0]
                            + cell[0]
                            + (from[1] + cell[1] + (from[2] + cell[2]) * size[1]) * size[0]]
                    };
                    let within = std::array::from_fn(|axis| part.min[axis] - corner[axis]);
                    let m = [x, y, z].map(|at| at / MACRO_TILES);
                    let macro_row_at = macros
                        + m[0]
                        + (m[1] + m[2] * stored.macro_across[1]) * stored.macro_across[0];
                    let mut block_base = self.rows.row(macro_row_at)[0];
                    let part_size = part.size();
                    let has_solid = (0..part_size[2] as usize).any(|cz| {
                        (0..part_size[1] as usize)
                            .any(|cy| (0..part_size[0] as usize).any(|cx| entry([cx, cy, cz]) != 0))
                    });
                    if block_base == NO_SLOT {
                        if !has_solid {
                            continue;
                        }
                        let Some(new_base) = self.rows.take(gpu, MACRO_BLOCK_ROWS) else {
                            self.readout.tiles_refused += 1;
                            continue;
                        };
                        self.rows.write(
                            gpu,
                            new_base,
                            &[[NO_SLOT, 0, 0, NO_SLOT]; MACRO_BLOCK_ROWS as usize],
                        );
                        self.rows.write(gpu, macro_row_at, &[[new_base, 0, 0, 0]]);
                        block_base = new_base;
                    }
                    let sub = (x % MACRO_TILES)
                        + ((y % MACRO_TILES) + (z % MACRO_TILES) * MACRO_TILES) * MACRO_TILES;
                    let at = block_base + sub;
                    self.patch_tile(gpu, stored, [x, y, z], at, within, part_size, entry);
                    touched_macros.insert((macro_row_at, block_base));
                }
            }
        }
        for (macro_row_at, block_base) in touched_macros {
            let empty = (block_base..block_base + MACRO_BLOCK_ROWS)
                .all(|at| self.rows.row(at)[0] == NO_SLOT);
            if empty {
                self.rows.give(block_base, MACRO_BLOCK_ROWS);
                self.rows.write(gpu, macro_row_at, &[[NO_SLOT, 0, 0, 0]]);
            }
        }
    }

    /// Replace the bricks of the tile whose row is at `at`: `size` cells from
    /// `within` on, `entry` saying what each is. Fast partial-brick path when
    /// both existing and new entries fit in a raw byte; full tile re-encoding
    /// when a tile-local 8-bit palette or wide slot is involved.
    #[allow(clippy::too_many_arguments)]
    fn patch_tile(
        &mut self,
        gpu: &Gpu,
        stored: &Stored,
        tile: [u32; 3],
        at: u32,
        within: [u32; 3],
        size: [u32; 3],
        entry: impl Fn([usize; 3]) -> u16,
    ) {
        let old_row = self.rows.row(at);
        let [slot, low, high, w] = old_row;
        let [width, height, depth] = size.map(|edge| edge as usize);
        let patch_wide =
            (0..depth).any(|z| (0..height).any(|y| (0..width).any(|x| entry([x, y, z]) > 0xff)));
        if w != NO_SLOT || patch_wide {
            let dims = stored.volume.cells.dims();
            let corner = tile.map(|at| at * VOLUME_TILE_CELLS);
            let tile_box = VolumeBox {
                min: corner,
                max: std::array::from_fn(|axis| (corner[axis] + VOLUME_TILE_CELLS).min(dims[axis])),
            };
            let tile_size = tile_box.size().map(|edge| edge as usize);
            let existing = stored.volume.cells.region(tile_box);
            let mut raw = [0u16; SLOT_CELLS];
            for (row, entries) in existing.chunks_exact(tile_size[0]).enumerate() {
                let (y, z) = (row % tile_size[1], row / tile_size[1]);
                let dst = (y + z * TILE) * TILE;
                raw[dst..dst + tile_size[0]].copy_from_slice(entries);
            }
            for z in 0..depth {
                for y in 0..height {
                    for x in 0..width {
                        let dst = within[0] as usize
                            + x
                            + (within[1] as usize + y + (within[2] as usize + z) * TILE) * TILE;
                        raw[dst] = entry([x, y, z]);
                    }
                }
            }
            self.free_tile_row(old_row);
            let mut run = Run::default();
            let row = self.store_full_tile(gpu, &mut run, &raw);
            run.write(gpu, &mut self.atlas);
            self.rows.write(gpu, at, &[row]);
            return;
        }
        let mut held = u64::from(low) | u64::from(high) << 32;
        let bricks_along = size.map(|edge| edge.div_ceil(VOLUME_BRICK_CELLS));
        let [across, down, _] = bricks_along.map(|edge| edge as usize);
        let first = within.map(|at| at as usize / BRICK);
        let mut lows = vec![0u8; width * height * depth];
        let mut masks = vec![0u64; bricks_along.iter().product::<u32>() as usize];
        for z in 0..depth {
            for y in 0..height {
                for x in 0..width {
                    let value = entry([x, y, z]);
                    let cell = x + (y + z * height) * width;
                    lows[cell] = value as u8;
                    if value != 0 {
                        masks[x / BRICK + (y / BRICK + z / BRICK * down) * across] |=
                            1 << (x % BRICK + (y % BRICK + z % BRICK * BRICK) * BRICK);
                    }
                }
            }
        }
        for (index, &mask) in masks.iter().enumerate() {
            let brick = [
                index % across,
                index / across % down,
                index / (across * down),
            ];
            let bit = 1u64
                << (first[0]
                    + brick[0]
                    + (first[1] + brick[1] + (first[2] + brick[2]) * BRICKS) * BRICKS);
            held = if mask == 0 { held & !bit } else { held | bit };
        }
        if held == 0 {
            self.free_tile_row(old_row);
            if slot != NO_SLOT {
                self.rows.write(gpu, at, &[[NO_SLOT, 0, 0, NO_SLOT]]);
            }
            return;
        }
        let slot = match slot {
            NO_SLOT => match self.atlas.take(gpu) {
                Some(slot) => slot,
                None => {
                    self.readout.tiles_refused += 1;
                    return;
                }
            },
            slot => slot,
        };
        self.atlas
            .write_box(gpu, true, slot, within, &lows, (width, height), size);
        self.atlas.write_box(
            gpu,
            false,
            slot,
            first.map(|at| at as u32),
            &brick_bytes(&masks),
            (across, down),
            bricks_along,
        );
        self.rows.write(
            gpu,
            at,
            &[[slot, held as u32, (held >> 32) as u32, NO_SLOT]],
        );
    }

    /// Give back all a volume holds.
    pub fn release(&mut self, id: &str) {
        let Some(stored) = self.volumes.remove(id) else {
            return;
        };
        self.unstored.take_if(|(volume, _)| volume == id);
        if let Some(macros) = stored.macros {
            let macro_count: u32 = stored.macro_across.iter().product();
            for m_at in macros..macros + macro_count {
                let block_base = self.rows.row(m_at)[0];
                if block_base == NO_SLOT {
                    continue;
                }
                for at in block_base..block_base + MACRO_BLOCK_ROWS {
                    let row = self.rows.row(at);
                    self.free_tile_row(row);
                }
                self.rows.give(block_base, MACRO_BLOCK_ROWS);
            }
            self.rows.give(macros, macro_count);
        }
        if let Some(palette) = stored.palette {
            self.rows.give(palette, stored.held);
        }
        for place in stored.materials {
            self.materials.give(place);
        }
    }

    /// A stored volume as its part draws it; none for one without a solid
    /// cell, or one the renderer had no room for.
    pub fn part(&self, id: &str) -> Option<VolumePart> {
        let stored = self.volumes.get(id)?;
        let volume = &stored.volume;
        let occupied = volume.occupied?;
        let (macros, palette) = (stored.macros?, stored.palette?);
        let [x, y, z] = volume.texture_origin.map(|at| at as f32);
        Some(VolumePart {
            words: [
                macros | (stored.macro_across[0] - 1) << 22 | (stored.macro_across[1] - 1) << 26,
                // In steps of 1/255, over the most rows there are.
                palette | ((volume.corner_occlusion.clamp(0.0, 1.0) * 255.0).round() as u32) << 24,
                packed_cell(occupied.min)
                    | u32::from(stored.sees.through) << 30
                    | u32::from(volume.half_cells) << 31,
                packed_cell(occupied.max.map(|at| at - 1)),
            ],
            texture_space: [x, y, z, 1.0 / volume.cell_size],
            bounds: stored.metres(occupied),
            sees: stored.sees,
            products: stored.products.clone(),
        })
    }

    /// Whether a volume has a solid cell within `bounds`, in its own space.
    pub fn fills(&self, id: &str, bounds: &Aabb) -> bool {
        self.volumes.get(id).is_some_and(|stored| {
            let volume = &*stored.volume;
            let dims = volume.cells.dims();
            // A cell below the grid is its first, which converting makes it.
            let min = (bounds.min / volume.cell_size).floor().to_array();
            let max = (bounds.max / volume.cell_size).ceil().to_array();
            volume.cells.fills(VolumeBox {
                min: std::array::from_fn(|axis| (min[axis] as u32).min(dims[axis])),
                max: std::array::from_fn(|axis| (max[axis] as u32).min(dims[axis])),
            })
        })
    }

    /// A stored volume as the indirect light's bake reads it.
    pub fn surface(&self, id: &str) -> Option<VolumeSurface> {
        let stored = self.volumes.get(id)?;
        let mut first = 0;
        let lamps: Arc<[FaceLamp]> = (stored.faces_of.iter())
            .map(|&((material, axis), count)| {
                let lamp = FaceLamp {
                    first,
                    count,
                    axis,
                    luminance: stored.luminance(material),
                };
                first += count;
                lamp
            })
            .collect();
        let area = stored.volume.cell_size * stored.volume.cell_size;
        let glow = |lamp: &FaceLamp| lamp.luminance * lamp.count as f32 * area;
        Some(VolumeSurface {
            number: stored.number,
            looks: stored.looks.clone(),
            faces: stored.faces.clone(),
            glow: lamps.iter().map(glow).sum(),
            lamps,
        })
    }

    /// Every stored volume as it now is, by its number.
    pub fn held(&self) -> Vec<(u64, Arc<VoxelVolume>)> {
        (self.volumes.values())
            .map(|stored| (stored.number, stored.volume.clone()))
            .collect()
    }

    /// The materials of a stored volume's cells.
    pub fn materials(&self, id: &str) -> impl Iterator<Item = &str> {
        self.volumes
            .get(id)
            .into_iter()
            .flat_map(|stored| &stored.materials)
            .filter_map(|&place| self.materials.name(place))
    }

    /// Whether a volume is of material `id`.
    pub fn has_material(&self, id: &str) -> bool {
        self.materials.has(id)
    }

    /// Node `handle` draws volume `id`, until [`Self::drawn_no_more`].
    pub fn draw_with(&mut self, id: &str, handle: RenderHandle) {
        self.drawn.entry(id.to_owned()).or_default().insert(handle);
    }

    pub fn drawn_no_more(&mut self, id: &str, handle: RenderHandle) {
        if let Some(nodes) = self.drawn.get_mut(id) {
            nodes.remove(&handle);
            if nodes.is_empty() {
                self.drawn.remove(id);
            }
        }
    }

    /// The nodes drawing volume `id`.
    pub fn drawn_by(&self, id: &str) -> Vec<RenderHandle> {
        self.drawn
            .get(id)
            .map(|nodes| nodes.iter().copied().collect())
            .unwrap_or_default()
    }

    /// Material `id` was defined, defined again or released. The volumes that
    /// have another light for it, or that a ray sees through another way.
    pub fn material_changed(&mut self, id: &str, tables: &Tables) -> Vec<String> {
        let Some(place) = self.materials.changed(id) else {
            return Vec::new();
        };
        (self.volumes.iter_mut())
            .filter(|(_, stored)| stored.materials.contains(&place))
            .filter_map(|(id, stored)| {
                // Where its holes are is in its map too.
                let anew = stored.look(&self.materials, tables) || stored.sees.through;
                anew.then(|| id.clone())
            })
            .collect()
    }

    /// Bring the materials' rows and maps to where `tables` has them, and the
    /// bind group to the textures as they are now: before anything draws.
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        builder: &crate::layers::LayerBuilder,
        tables: &crate::tables::Tables,
    ) {
        let mut stale = !self.volumes.is_empty()
            && (self.materials).prepare(gpu, builder, tables, &mut self.rows);
        stale |= std::mem::take(&mut self.rows.grown);
        if std::mem::take(&mut self.atlas.grown) {
            self.readout.grown += 1;
            stale = true;
        }
        if stale || self.bind_group.is_none() {
            self.views = store_views(&self.rows, &self.atlas);
            self.bind_group = Some(self.bind(gpu));
            self.bound += 1;
        }
    }

    fn bind(&self, gpu: &Gpu) -> wgpu::BindGroup {
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-wgpu volumes"),
            layout: &self.layout,
            entries: &self.bindings(0).collect::<Vec<_>>(),
        })
    }

    /// The store as a group binds it, from binding `first` on
    /// ([`store_entries`]), until [`Self::bound`] counts another.
    pub fn bindings(&self, first: u32) -> impl Iterator<Item = wgpu::BindGroupEntry<'_>> {
        self.views
            .iter()
            .chain(self.materials.views())
            .map(wgpu::BindingResource::TextureView)
            .chain([wgpu::BindingResource::Sampler(&self.materials.sampler)])
            .zip(first..)
            .map(|(resource, binding)| wgpu::BindGroupEntry { binding, resource })
    }

    /// What of the store finds a cell, from binding `first` on
    /// ([`walked_entries`]).
    pub fn walked(&self, first: u32) -> impl Iterator<Item = wgpu::BindGroupEntry<'_>> {
        let store: Vec<_> = self.bindings(0).collect();
        (WALKED.into_iter().zip(first..)).map(move |(entry, binding)| wgpu::BindGroupEntry {
            binding,
            ..store[entry].clone()
        })
    }

    /// Which of the store's textures a group made now binds.
    pub fn bound(&self) -> u64 {
        self.bound
    }

    /// What every volume's draw binds in group 1. A volume's part is made
    /// with its volume, and what draws it prepares first.
    pub fn bind_group(&self) -> &wgpu::BindGroup {
        self.bind_group
            .as_ref()
            .expect("volumes are prepared before they draw")
    }

    pub fn readout(&self) -> VolumeReadout {
        let slots = self.atlas.slots();
        VolumeReadout {
            volumes: self.volumes.len() as u32,
            slots_used: slots - self.atlas.free.len() as u32,
            slots,
            atlas_bytes: u64::from(slots) * SLOT_BYTES,
            row_bytes: size_of_val(self.rows.copy.as_slice()) as u64,
            map_bytes: self.materials.map_bytes(),
            grown_bytes: self.rows.moved + self.atlas.moved,
            refused: (self.atlas.full.clone())
                .or_else(|| self.unstored.as_ref().map(|(_, why)| why.clone())),
            ..self.readout.clone()
        }
    }
}

/// Which of a tile's bricks have a solid cell.
fn brick_mask(bricks: &[u64; SLOT_BRICKS]) -> u64 {
    bricks
        .iter()
        .enumerate()
        .filter(|(_, bits)| **bits != 0)
        .fold(0, |mask, (brick, _)| mask | 1 << brick)
}

#[cfg(test)]
mod tests {
    use super::*;
    use render_model::{RenderDiff, RenderFrameDiff, RenderMaterialDescriptor, VolumeCells};

    /// A ray through `point`, in cells, from the time `start` along
    /// `direction`.
    #[derive(Clone, Copy, Debug)]
    struct Ray {
        point: [f32; 3],
        start: f32,
        direction: [f32; 3],
        sees_out: bool,
        /// After how many others the face it asks for comes, of a volume that
        /// is seen through.
        face: u32,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    struct Hit {
        cell: [i32; 3],
        /// The axis of the face the ray came in by; 3 for a start inside.
        axis: u32,
        entry: u32,
        time: f32,
        point: [f32; 3],
        side: f32,
        light: f32,
    }

    struct Fixture {
        gpu: Gpu,
        volumes: Volumes,
        builder: crate::layers::LayerBuilder,
        tables: crate::tables::Tables,
        pipeline: wgpu::ComputePipeline,
    }

    impl Fixture {
        /// The walk of `features`: MASK for volumes that are seen through.
        fn new(gpu: &Gpu, features: crate::shaders::Features) -> Self {
            let device = &gpu.device;
            let builder = crate::layers::LayerBuilder::new(device, &gpu.queue);
            let volumes_layout = layout(device);
            let volumes = Volumes::new(gpu, &volumes_layout, &builder.defaults);
            let module = crate::shaders::Shaders::new()
                .module(device, crate::shaders::Entry::VolumeRays, features)
                .expect("the ray walk composes");
            let buffer = |binding, ty| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            };
            let storage = |read_only| wgpu::BufferBindingType::Storage { read_only };
            let rays = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: None,
                entries: &[
                    buffer(0, wgpu::BufferBindingType::Uniform),
                    buffer(1, storage(true)),
                    buffer(2, storage(false)),
                ],
            });
            let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: None,
                layout: Some(
                    &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: None,
                        bind_group_layouts: &[Some(&rays), Some(&volumes_layout)],
                        immediate_size: 0,
                    }),
                ),
                module: &module,
                entry_point: Some("cs_walk"),
                compilation_options: Default::default(),
                cache: None,
            });
            Self {
                gpu: gpu.clone(),
                volumes,
                builder,
                tables: crate::tables::Tables::new(),
                pipeline,
            }
        }

        fn walk(&mut self, id: &str, rays: &[Ray]) -> Vec<Option<Hit>> {
            self.volumes.prepare(&self.gpu, &self.builder, &self.tables);
            let Some(part) = self.volumes.part(id) else {
                return vec![None; rays.len()];
            };
            let device = &self.gpu.device;
            let floats: Vec<f32> = rays
                .iter()
                .flat_map(|ray| {
                    let ([x, y, z], [dx, dy, dz]) = (ray.point, ray.direction);
                    let asked = f32::from(ray.sees_out) + 2.0 * ray.face as f32;
                    [x, y, z, ray.start, dx, dy, dz, asked]
                })
                .collect();
            let input = |contents: &[u8], usage| {
                crate::gpu::buffer_init(
                    device,
                    &wgpu::util::BufferInitDescriptor {
                        label: None,
                        contents,
                        usage,
                    },
                )
            };
            let words = input(
                bytemuck::cast_slice(&part.words),
                wgpu::BufferUsages::UNIFORM,
            );
            let input = input(bytemuck::cast_slice(&floats), wgpu::BufferUsages::STORAGE);
            const HIT_WORDS: usize = 12;
            let size = (rays.len() * HIT_WORDS * 4) as u64;
            let buffer = |usage| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: None,
                    size,
                    usage,
                    mapped_at_creation: false,
                })
            };
            let output = buffer(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
            let readback = buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &self.pipeline.get_bind_group_layout(0),
                entries: &[&words, &input, &output]
                    .into_iter()
                    .zip(0..)
                    .map(|(buffer, binding)| wgpu::BindGroupEntry {
                        binding,
                        resource: buffer.as_entire_binding(),
                    })
                    .collect::<Vec<_>>(),
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &group, &[]);
                pass.set_bind_group(1, self.volumes.bind_group(), &[]);
                pass.dispatch_workgroups((rays.len() as u32).div_ceil(64), 1, 1);
            }
            encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, size);
            self.gpu.queue.submit([encoder.finish()]);
            let slice = readback.slice(..);
            slice.map_async(wgpu::MapMode::Read, |_| {});
            device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("the walk ends");
            let mapped = slice.get_mapped_range().expect("mapped");
            bytemuck::cast_slice::<u8, u32>(&mapped)
                .as_chunks::<HIT_WORDS>()
                .0
                .iter()
                .map(|hit| {
                    let float = |word: usize| f32::from_bits(hit[word]);
                    (hit[9] != 0).then(|| Hit {
                        cell: [hit[0], hit[1], hit[2]].map(|word| word as i32),
                        axis: hit[3],
                        point: [float(4), float(5), float(6)],
                        time: float(7),
                        entry: hit[8],
                        side: float(10),
                        light: float(11),
                    })
                })
                .collect()
        }
    }

    fn volume(id: &str, cells: VolumeCells) -> VoxelVolume {
        let dims = cells.dims();
        let mut occupied: Option<VolumeBox> = None;
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                for x in 0..dims[0] {
                    if cells.get([x, y, z]) == 0 {
                        continue;
                    }
                    let held = occupied.get_or_insert(VolumeBox {
                        min: [x, y, z],
                        max: [x, y, z],
                    });
                    for (axis, at) in [x, y, z].into_iter().enumerate() {
                        held.min[axis] = held.min[axis].min(at);
                        held.max[axis] = held.max[axis].max(at + 1);
                    }
                }
            }
        }
        VoxelVolume {
            id: id.to_owned(),
            cell_size: 0.25,
            texture_origin: [0; 3],
            half_cells: false,
            corner_occlusion: 0.0,
            materials: vec!["voxel-material/1".to_owned()],
            palette: vec![VolumePaletteEntry::default(); 2],
            occupied,
            cells,
        }
    }

    /// Small deterministic values.
    struct Random(u32);

    impl Random {
        fn next(&mut self) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            self.0
        }
    }

    /// A plain walk, one cell at a time, by the rules the shader states: a ray
    /// on a plane is in the cell it goes on into, one running along a plane is
    /// in the higher cell, and planes crossed at once are crossed x, y, z. In
    /// whole numbers of 1/8 cells, so nothing rounds; `direction` in whole
    /// cells. Each cell is visited with the axis it was come into across, 3 at
    /// first, and its entry, to the first past the grid or the one that ends
    /// it.
    fn plain_walk<T>(
        cells: &VolumeCells,
        point: [i64; 3],
        direction: [i64; 3],
        mut visit: impl FnMut([i32; 3], usize, u16) -> Option<T>,
    ) -> Option<T> {
        const UNIT: i64 = 8;
        let dims = cells.dims().map(i64::from);
        let mut cell: [i64; 3] = std::array::from_fn(|axis| {
            (point[axis] - i64::from(direction[axis] < 0)).div_euclid(UNIT)
        });
        let entry = |cell: [i64; 3]| {
            let within = (0..3).all(|axis| (0..dims[axis]).contains(&cell[axis]));
            within.then(|| cells.get(cell.map(|at| at as u32)))
        };
        let mut axis = 3;
        loop {
            let ended = visit(
                cell.map(|at| at as i32),
                axis as usize,
                entry(cell).unwrap_or(0),
            );
            if ended.is_some() {
                return ended;
            }
            // The next plane: the least (plane - point) / direction, as a
            // fraction over a positive denominator.
            let mut next: Option<(i64, i64, u32)> = None;
            for along in 0..3 {
                let speed = direction[along];
                if speed == 0 {
                    continue;
                }
                let plane = (cell[along] + i64::from(speed > 0)) * UNIT;
                let time = ((plane - point[along]) * speed.signum(), speed.abs());
                if next.is_none_or(|(over, under, _)| time.0 * under < over * time.1) {
                    next = Some((time.0, time.1, along as u32));
                }
            }
            axis = next?.2;
            let along = axis as usize;
            cell[along] += direction[along].signum();
            if cell[along] < -1 && direction[along] < 0
                || cell[along] > dims[along] && direction[along] > 0
            {
                return None;
            }
        }
    }

    /// The first solid cell a ray meets. One that `sees_out` passes those it
    /// starts in.
    fn reference(
        cells: &VolumeCells,
        point: [i64; 3],
        direction: [i64; 3],
        sees_out: bool,
    ) -> Option<([i32; 3], u32)> {
        let mut within = sees_out;
        plain_walk(cells, point, direction, |cell, axis, entry| {
            within &= entry != 0;
            (entry != 0 && !within).then_some((cell, axis as u32))
        })
    }

    /// Every face a ray meets of cells that may be seen through, by the cell
    /// it is of, its axis and the way it looks.
    fn reference_faces(
        volume: &VoxelVolume,
        point: [i64; 3],
        direction: [i64; 3],
        sees_out: bool,
    ) -> Vec<([i32; 3], u32, f32)> {
        let kind = |entry: u16| volume.palette[usize::from(entry)].see_through;
        let has_face = |own: u16, beside: u16| {
            own != 0 && (beside == 0 || kind(beside).is_some() && kind(beside) != kind(own))
        };
        let mut faces = Vec::new();
        let mut left = 0;
        plain_walk(&volume.cells, point, direction, |cell, axis, entry| {
            if axis == 3 {
                if entry != 0 && !sees_out && kind(entry).is_none() {
                    faces.push((cell, 3, 0.0));
                    return Some(());
                }
            } else {
                let onward = direction[axis].signum() as i32;
                if has_face(left, entry) {
                    let mut out = cell;
                    out[axis] -= onward;
                    faces.push((out, axis as u32, onward as f32));
                }
                if has_face(entry, left) {
                    faces.push((cell, axis as u32, -onward as f32));
                }
            }
            left = entry;
            None
        });
        faces
    }

    /// Tiles of every kind: a thin floor, a wall one cell thick with a door,
    /// a diagonal of cells that touch along edges, and scattered cells, over
    /// a grid that ends inside a brick.
    fn corridor() -> VolumeCells {
        let mut random = Random(7);
        VolumeCells::from_fn([53, 34, 47], |[x, y, z]| {
            let door = (20..26).contains(&z) && y < 17;
            let scattered = random.next().is_multiple_of(97) && x > 36;
            u16::from(
                y == 0
                    || x == 18 && !door
                    || (x == z && y == 5)
                    || (x + y == 40 && z == 30)
                    || scattered,
            ) * if x == 18 { 300 } else { 1 }
        })
    }

    /// Rays that ask for one of the first `faces` they meet, each with what
    /// `expected` makes of its point, direction, whether it sees out and which
    /// face it asks for.
    fn exact_rays<T>(
        dims: [u32; 3],
        faces: u32,
        expected: impl Fn([i64; 3], [i64; 3], bool, u32) -> T,
    ) -> (Vec<Ray>, Vec<T>) {
        let mut random = Random(99);
        // Directions whose times are exact in floats: along an axis, and
        // diagonals that cross two and three planes at once, over and over.
        (0..60_000)
            .filter_map(|_| {
                let direction: [i64; 3] =
                    std::array::from_fn(|_| [0, 1, -1, 2, -2, 4][(random.next() % 6) as usize]);
                if direction == [0; 3] {
                    return None;
                }
                // On planes and edges as often as not.
                let point: [i64; 3] = std::array::from_fn(|axis| {
                    let edge = i64::from(dims[axis]) + 8;
                    let cell = i64::from(random.next()) % edge - 4;
                    cell * 8 + [0, 0, 0, 1, 4, 6][(random.next() % 6) as usize]
                });
                // Told from another point of its line than the one it starts at.
                let start = [0, 0, 3, -5][(random.next() % 4) as usize];
                let sees_out = random.next().is_multiple_of(2);
                let face = random.next() % faces;
                let ray = Ray {
                    point: std::array::from_fn(|axis| {
                        (point[axis] - start * direction[axis] * 8) as f32 / 8.0
                    }),
                    start: start as f32,
                    direction: direction.map(|along| along as f32),
                    sees_out,
                    face,
                };
                Some((ray, expected(point, direction, sees_out, face)))
            })
            .unzip()
    }

    /// Glass, more of it that turns its maps, and cells with holes stand among
    /// the solid ones, against them and against each other. A ray that goes on
    /// through them meets the faces their mesh has, each in its turn.
    #[test]
    fn a_ray_that_goes_on_meets_every_face_a_plain_walk_does() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut fixture = Fixture::new(&gpu, crate::shaders::Features::MASK);
        let solid = corridor();
        let mut random = Random(23);
        let cells = VolumeCells::from_fn(solid.dims(), |cell @ [x, y, z]| {
            let lump = (x / 3 + y / 5 + z / 4) % 7;
            match (solid.get(cell), lump) {
                (0, 1) => 2,
                (0, 2) => 3,
                (0, 3) if random.next().is_multiple_of(3) => 4,
                (own, _) => own,
            }
        });
        let mut volume = volume("glass", cells);
        volume.palette = vec![VolumePaletteEntry::default(); 301];
        for (entry, slot) in [(2, 5), (3, 9), (4, 5)] {
            volume.palette[entry].see_through = Some(slot);
        }
        volume.palette[4].turns = 1;
        fixture.volumes.define(&gpu, &fixture.tables, &volume);
        let (rays, expected) = exact_rays(
            volume.cells.dims(),
            7,
            |point, direction, sees_out, face| {
                let faces = reference_faces(&volume, point, direction, sees_out);
                faces.get(face as usize).copied()
            },
        );
        let met = fixture.walk("glass", &rays);
        let hits = expected.iter().flatten().count();
        assert!((10_000..50_000).contains(&hits), "{hits} rays meet a face");
        for ((ray, met), expected) in rays.iter().zip(&met).zip(&expected) {
            let face = met.map(|hit| (hit.cell, hit.axis, hit.side));
            assert_eq!(face, *expected, "{ray:?} met {met:?}");
            if let Some(hit) = met {
                let entry = volume.cells.get(hit.cell.map(|at| at as u32));
                assert_eq!(hit.entry, u32::from(entry), "{ray:?}");
            }
        }
    }

    #[test]
    fn a_ray_meets_the_cell_a_plain_walk_does() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut fixture = Fixture::new(&gpu, Default::default());
        let cells = corridor();
        fixture
            .volumes
            .define(&gpu, &fixture.tables, &volume("corridor", cells.clone()));
        let (rays, expected) = exact_rays(cells.dims(), 1, |point, direction, sees_out, _| {
            reference(&cells, point, direction, sees_out)
        });
        let met = fixture.walk("corridor", &rays);
        let hits = expected.iter().flatten().count();
        assert!((10_000..50_000).contains(&hits), "{hits} rays meet a cell");
        for ((ray, met), expected) in rays.iter().zip(&met).zip(&expected) {
            assert_eq!(
                met.map(|hit| (hit.cell, hit.axis)),
                *expected,
                "{ray:?} met {met:?}"
            );
            if let Some(hit) = met {
                assert_eq!(
                    hit.entry,
                    u32::from(cells.get(hit.cell.map(|at| at as u32))),
                    "{ray:?}"
                );
            }
        }
    }

    /// The corners of a mesh's triangles and the light at each, by the axis,
    /// side and plane they lie on.
    type Faces = HashMap<(u32, bool, i32), Vec<([[f32; 3]; 3], [f32; 3])>>;

    /// The cells as cube meshes shade them, in cells.
    fn meshed(cells: &VolumeCells, strength: f32) -> Faces {
        let [width, height, depth] = cells.dims();
        let dims = core_space::ChunkDims::new(width, height, depth).expect("a grid");
        let values: Vec<_> = (0..width * height * depth)
            .map(|at| {
                let cell = [at % width, at / width % height, at / (width * height)];
                match cells.get(cell) {
                    0 => core_voxel::VoxelValue::EMPTY,
                    _ => core_voxel::VoxelValue::solid_raw(1),
                }
            })
            .collect();
        let body = engine_spatial::VoxelBody::new(dims, 1.0, &values).expect("a body");
        let mesh = svc_mesh::mesh_cube_region(
            body.cells(),
            core_space::LocalVoxelRegion {
                min: core_space::LocalVoxelCoord::new(0, 0, 0),
                max: core_space::LocalVoxelCoord::new(width, height, depth),
            },
            1.0,
            &svc_mesh::SurfaceMeshOptions {
                vertex_occlusion: strength,
                ..Default::default()
            },
        )
        .expect("a mesh")
        .expect("solid")
        .into_payload();
        let vector = |values: &[f32], at: u32| -> [f32; 3] {
            std::array::from_fn(|axis| values[at as usize * 3 + axis])
        };
        let mut faces = Faces::new();
        for triangle in mesh.indices.as_chunks::<3>().0 {
            let corners = triangle.map(|at| vector(&mesh.positions, at));
            let normal = vector(&mesh.normals, triangle[0]);
            let axis = normal
                .iter()
                .position(|along| *along != 0.0)
                .expect("a normal");
            faces
                .entry((axis as u32, normal[axis] > 0.0, corners[0][axis] as i32))
                .or_default()
                .push((corners, triangle.map(|at| mesh.occlusion[at as usize])));
        }
        faces
    }

    /// The light a mesh has at `hit`, by its triangle there.
    fn mesh_light(faces: &Faces, hit: &Hit) -> f32 {
        let axis = hit.axis as usize;
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        let plane = (hit.axis, hit.side > 0.0, hit.point[axis] as i32);
        let area = |a: [f32; 3], b: [f32; 3], c: [f32; 3]| {
            (b[u] - a[u]) * (c[v] - a[v]) - (b[v] - a[v]) * (c[u] - a[u])
        };
        faces[&plane]
            .iter()
            .find_map(|(corners, light)| {
                let [a, b, c] = *corners;
                let whole = area(a, b, c);
                let parts = [
                    area(hit.point, b, c) / whole,
                    area(a, hit.point, c) / whole,
                    area(a, b, hit.point) / whole,
                ];
                parts.iter().all(|part| *part >= -1e-5).then(|| {
                    parts
                        .iter()
                        .zip(light)
                        .map(|(part, light)| part * light)
                        .sum()
                })
            })
            .expect("the mesh has the face a ray met")
    }

    #[test]
    fn corners_are_as_dark_as_a_cube_meshs() {
        const STRENGTH: f32 = 0.8;
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut fixture = Fixture::new(&gpu, Default::default());
        // Cells one in five: every arrangement of neighbours.
        let mut random = Random(3);
        let cells =
            VolumeCells::from_fn([39, 22, 35], |_| u16::from(random.next().is_multiple_of(5)));
        let mut drawn = volume("crumbs", cells.clone());
        drawn.corner_occlusion = STRENGTH;
        fixture.volumes.define(&gpu, &fixture.tables, &drawn);
        let rays: Vec<_> = (0..6000)
            .map(|_| {
                let mut random = || ((random.next() >> 8) as f32 / 16_777_216.0) * 2.0 - 1.0;
                let middle = [19.5, 11.0, 17.5];
                Ray {
                    point: std::array::from_fn(|axis| middle[axis] * (1.0 + 0.9 * random())),
                    start: 0.0,
                    direction: std::array::from_fn(|_| random() + 0.001),
                    sees_out: true,
                    face: 0,
                }
            })
            .collect();
        let faces = meshed(&cells, STRENGTH);
        let hits: Vec<_> = fixture
            .walk("crumbs", &rays)
            .into_iter()
            .flatten()
            .collect();
        assert!(hits.len() > 4000, "{} rays meet a cell", hits.len());
        for hit in &hits {
            let mesh = mesh_light(&faces, hit);
            // The strength goes to the shader in steps of 1/255.
            assert!(
                (hit.light - mesh).abs() < 4e-3,
                "{hit:?}: a mesh has {mesh}"
            );
        }
        assert!(hits.iter().any(|hit| hit.light < 0.6));
        assert!(hits.iter().any(|hit| hit.light == 1.0));
    }

    /// A volume of `tiles` tiles along x, each with one solid cell of entry
    /// `entry(tile)`, at a place of its own.
    fn beads(id: &str, tiles: u32, entry: impl Fn(u32) -> u16) -> VoxelVolume {
        let cells = VolumeCells::from_fn([tiles * 16, 16, 16], |[x, y, z]| {
            let tile = x / 16;
            u16::from([x % 16, y, z] == bead(tile)) * entry(tile)
        });
        volume(id, cells)
    }

    fn bead(tile: u32) -> [u32; 3] {
        [tile * 5 % 16, tile * 3 % 16, tile * 7 % 16]
    }

    /// The entries a ray down each tile's bead finds.
    fn read(fixture: &mut Fixture, id: &str, tiles: u32) -> Vec<Option<u32>> {
        let rays: Vec<_> = (0..tiles)
            .map(|tile| {
                let [x, y, _] = bead(tile);
                Ray {
                    point: [(tile * 16 + x) as f32 + 0.5, y as f32 + 0.5, -1.0],
                    start: 0.0,
                    direction: [0.0, 0.0, 1.0],
                    sees_out: true,
                    face: 0,
                }
            })
            .collect();
        let met = fixture.walk(id, &rays);
        met.into_iter()
            .map(|hit| hit.map(|hit| hit.entry))
            .collect()
    }

    fn edit(volume: &mut VoxelVolume, region: VolumeBox, entry: u16) -> VolumeEdit {
        let size = region.size();
        let edit = VolumeEdit {
            palette: Vec::new(),
            materials: Vec::new(),
            patches: vec![VolumePatch {
                region,
                cells: vec![entry; size.iter().product::<u32>() as usize],
            }],
            occupied: volume.occupied,
        };
        volume.apply(&edit);
        edit
    }

    #[test]
    fn volumes_keep_their_cells_as_the_atlases_grow_and_say_when_they_cannot() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut fixture = Fixture::new(&gpu, Default::default());
        let first = INITIAL_LAYERS * SLOTS_PER_LAYER;
        // More tiles than the first atlases hold, over several volumes no
        // wider than a grid may be, one with entries past a byte.
        let entries = |volume: u32| move |tile: u32| (volume * 90 + tile + 1) as u16;
        let volumes = first / 64 + 1;
        for index in 0..volumes {
            let volume = beads(&format!("beads/{index}"), 64, entries(index));
            fixture.volumes.define(&gpu, &fixture.tables, &volume);
        }
        let readout = fixture.volumes.readout();
        assert!(
            readout.slots > first && readout.refused.is_none(),
            "{readout:?}"
        );
        assert!(readout.grown_bytes >= u64::from(first) * SLOT_BYTES);
        for index in 0..volumes {
            let expected: Vec<_> = (0..64)
                .map(|tile| Some(u32::from(entries(index)(tile))))
                .collect();
            assert_eq!(read(&mut fixture, &format!("beads/{index}"), 64), expected);
        }

        // As large as they get: what is stored stays, and tiles past it are
        // counted and draw empty, until a volume gives its room back.
        fixture.volumes.atlas.most_layers = fixture.volumes.atlas.layers;
        let free = (readout.slots - readout.slots_used) / 64;
        for index in 0..=free {
            fixture.volumes.define(
                &gpu,
                &fixture.tables,
                &beads(&format!("more/{index}"), 64, |_| 1),
            );
        }
        let full = fixture.volumes.readout();
        assert!(full.refused.is_some());
        assert_eq!(full.slots_used, full.slots);
        assert!((1..=64).contains(&full.tiles_refused), "{full:?}");
        let last = read(&mut fixture, &format!("more/{free}"), 64);
        assert_eq!(
            last.iter().filter(|met| met.is_none()).count() as u64,
            full.tiles_refused
        );
        assert_eq!(read(&mut fixture, "beads/0", 1), [Some(1)]);
        fixture.volumes.release("more/0");
        fixture.volumes.define(
            &gpu,
            &fixture.tables,
            &beads("again", 64, |tile| tile as u16 + 2),
        );
        let again = fixture.volumes.readout();
        assert_eq!((again.refused, again.slots), (None, full.slots));
        assert_eq!(read(&mut fixture, "again", 2), [Some(2), Some(3)]);
    }

    /// A volume as long as one may be is met at its far end; a cell longer, it
    /// draws nothing and says so, for as long as it is there.
    #[test]
    fn a_volume_longer_than_one_may_be_draws_nothing_and_says_so() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut fixture = Fixture::new(&gpu, Default::default());
        let wall = |length| volume("wall", VolumeCells::from_fn([length, 16, 1], |_| 1));
        let along = [0, 15, 16, 512, 1022, 1023].map(|x| Ray {
            point: [x as f32 + 0.5, 0.5, -1.0],
            start: 0.0,
            direction: [0.0, 0.0, 1.0],
            sees_out: true,
            face: 0,
        });
        for axis in 0..2 {
            let mut dims = [16, 16, 1];
            dims[axis] = MAX_VOLUME_CELLS;
            let last = |cell: [u32; 3]| 1 + u16::from(cell[axis] == MAX_VOLUME_CELLS - 1);
            let longest = volume("wall", VolumeCells::from_fn(dims, last));
            fixture.volumes.define(&gpu, &fixture.tables, &longest);
            assert_eq!(fixture.volumes.readout().refused, None);
            let rays = along.map(|mut ray| {
                ray.point.swap(0, axis);
                ray
            });
            let met = fixture.walk("wall", &rays);
            let entries: Vec<_> = met.iter().map(|hit| hit.map(|hit| hit.entry)).collect();
            assert_eq!(entries, [1, 1, 1, 1, 1, 2].map(Some), "along axis {axis}");
        }

        let refused = fixture.volumes.readout().tiles_refused;
        let longer = wall(MAX_VOLUME_CELLS + 1);
        fixture.volumes.define(&gpu, &fixture.tables, &longer);
        let readout = fixture.volumes.readout();
        assert_eq!(readout.tiles_refused, refused + 65);
        assert!(readout.refused.is_some_and(|why| why.contains("1025")));
        assert!(fixture.volumes.part("wall").is_none());
        // Its edits find nothing to change.
        let mut held = longer;
        let end = VolumeBox {
            min: [1020, 0, 0],
            max: [1024, 4, 1],
        };
        let cleared = edit(&mut held, end, 0);
        (fixture.volumes).update(&gpu, &fixture.tables, "wall", &cleared);
        assert!(fixture.volumes.part("wall").is_none());
        fixture.volumes.define(&gpu, &fixture.tables, &wall(32));
        assert_eq!(fixture.volumes.readout().refused, None);
        assert!(fixture.volumes.part("wall").is_some());
    }

    /// Edits that bring a volume its first glowing entry and use it, and that
    /// fill a tile there was nothing in, leave the light of a volume defined
    /// so.
    #[test]
    fn an_edits_glowing_cells_are_those_of_a_volume_defined_so() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut renderer = crate::Renderer::new(&gpu, crate::RendererOptions::default());
        let material = |(id, emission)| RenderDiff::DefineMaterial {
            material: RenderMaterialDescriptor {
                emission_color: [1.0; 3],
                emission_intensity: emission,
                ..RenderMaterialDescriptor::plain(id)
            },
        };
        let ops = [("dull", 0.0), ("lamp", 2.0)].map(material).into();
        let nothing = crate::resources::NoResources;
        let issues = renderer.apply(&RenderFrameDiff { ops }, &nothing);
        assert!(issues.is_empty(), "{issues:?}");
        let crate::Renderer {
            volumes, tables, ..
        } = &mut renderer;
        let faces = |material| VolumePaletteEntry {
            faces: [material; 6],
            ..VolumePaletteEntry::default()
        };
        let mut held = volume(
            "volume/lit",
            VolumeCells::from_fn([48, 16, 16], |cell| u16::from(cell == [1, 1, 1])),
        );
        held.materials = vec!["dull".to_owned()];
        held.palette = vec![faces(0); 2];
        volumes.define(&gpu, tables, &held);

        let brick = |min: [u32; 3]| VolumeBox {
            min,
            max: min.map(|at| at + VOLUME_BRICK_CELLS),
        };
        let one = |region: VolumeBox, entry: u16| {
            let mut cells = vec![0; region.size().iter().product::<u32>() as usize];
            cells[1 + (1 + 4) * 4] = entry;
            VolumePatch { region, cells }
        };
        let face = 2.0 * held.cell_size * held.cell_size;
        // The one cell comes to glow by an entry of the same edit; one in the
        // empty second tile does; it goes; and the first is dull again.
        let edits = [
            (vec![one(brick([0; 3]), 2)], 6.0),
            (vec![one(brick([20, 4, 4]), 2)], 6.0),
            (vec![one(brick([20, 4, 4]), 0)], 6.0),
            (vec![one(brick([0; 3]), 1)], 6.0),
        ];
        for (index, (patches, changed)) in edits.into_iter().enumerate() {
            let first = index == 0;
            let edit = VolumeEdit {
                palette: Vec::from_iter(first.then(|| faces(1))),
                materials: Vec::from_iter(first.then(|| "lamp".to_owned())),
                occupied: Some(brick([0; 3])),
                patches,
            };
            held.apply(&edit);
            let carved = volumes.update(&gpu, tables, &held.id, &edit);
            let carved = carved.expect("it is defined");
            assert_eq!(carved.len(), 1);
            let faces = carved[0].1 / face;
            assert!(
                (faces - changed).abs() < 1e-3,
                "edit {index}: {faces} faces"
            );
            let fresh = VoxelVolume {
                id: "volume/fresh".to_owned(),
                ..held.clone()
            };
            volumes.define(&gpu, tables, &fresh);
            let [now, fresh] = [&held.id, &fresh.id].map(|id| &volumes.volumes[id]);
            assert_eq!(now.glowing, fresh.glowing, "edit {index}");
            assert_eq!(now.faces, fresh.faces, "edit {index}");
        }
    }

    /// Boxes of cells written over each other, some of which give off light by
    /// all of their faces and some by the upper one, leave the faces a look at
    /// every cell finds.
    #[test]
    fn edits_keep_the_faces_that_give_off_light() {
        const DIMS: [u32; 3] = [40, 24, 36];
        let mut random = Random(0x51ab_3e77);
        let mut volume = volume("volume/lit", VolumeCells::empty(DIMS));
        volume.materials.push("voxel-material/2".to_owned());
        let faces = |faces| VolumePaletteEntry {
            faces,
            ..VolumePaletteEntry::default()
        };
        volume.palette = [[0; 6], [0; 6], [1; 6], [0, 0, 1, 0, 0, 0]]
            .map(faces)
            .into();
        // Seen through, and of one kind.
        for entry in [1, 3] {
            volume.palette[entry].see_through = Some(4);
        }
        let look = |emission| CellLook {
            look: crate::tables::Look {
                albedo: glam::Vec3::ONE,
                emission: glam::Vec3::splat(emission),
            },
            ..CellLook::default()
        };
        let mut stored = Stored {
            across: DIMS.map(|edge| edge.div_ceil(VOLUME_TILE_CELLS)),
            macro_across: DIMS.map(|edge| edge.div_ceil(MACRO_CELLS)),
            macros: None,
            palette: None,
            entries: 0,
            held: 0,
            materials: Vec::new(),
            volume: Arc::new(volume),
            number: 0,
            looks: [look(0.0), look(2.0)].into(),
            sees: Sees::default(),
            products: Arc::new([]),
            apart: Vec::new(),
            glowing: vec![0, 0, 0b11_1111, 0b100],
            lit: BTreeMap::new(),
            faces: Arc::default(),
            faces_of: Vec::new(),
        };
        for round in 0..200 {
            let patches: Vec<_> = (0..1 + random.next() % 2)
                .map(|_| {
                    let bricks = DIMS.map(|edge| edge / VOLUME_BRICK_CELLS);
                    let min = bricks.map(|bricks| random.next() % bricks);
                    let max: [u32; 3] = std::array::from_fn(|axis| {
                        (min[axis] + 1 + random.next() % 4).min(bricks[axis])
                    });
                    let region = VolumeBox {
                        min: min.map(|at| at * VOLUME_BRICK_CELLS),
                        max: max.map(|at| at * VOLUME_BRICK_CELLS),
                    };
                    let kind = random.next() % 5;
                    let cells = (0..region.size().iter().product::<u32>())
                        .map(|_| kind.min(random.next() % 4) as u16)
                        .collect();
                    VolumePatch { region, cells }
                })
                .collect();
            let before: BTreeSet<_> = stored.faces.iter().copied().collect();
            let edit = VolumeEdit {
                palette: Vec::new(),
                materials: Vec::new(),
                occupied: None,
                patches: patches.clone(),
            };
            Arc::make_mut(&mut stored.volume).apply(&edit);
            let glow = stored.relight(&patches);

            let cells = &stored.volume.cells;
            let mut expected = BTreeSet::new();
            for at in 0..DIMS.iter().product::<u32>() {
                let cell = [at % DIMS[0], at / DIMS[0] % DIMS[1], at / DIMS[0] / DIMS[1]];
                let entry = u32::from(cells.get(cell));
                for face in 0..6u32 {
                    let mut beside = cell.map(i64::from);
                    beside[face as usize / 2] += 1 - i64::from(face % 2) * 2;
                    let within =
                        (0..3).all(|axis| (0..i64::from(DIMS[axis])).contains(&beside[axis]));
                    let open = match within.then(|| cells.get(beside.map(|at| at as u32))) {
                        None | Some(0) => true,
                        Some(beside) => entry == 2 && beside != 2,
                    };
                    if open && (entry == 2 || entry == 3 && face == 2) {
                        expected.insert([packed_cell(cell), face | entry << FACE_BITS]);
                    }
                }
            }
            let now: BTreeSet<_> = stored.faces.iter().copied().collect();
            assert_eq!(now.len(), stored.faces.len(), "round {round}");
            assert_eq!(now, expected, "round {round}");
            let changed = before.symmetric_difference(&now).count();
            let area = stored.volume.cell_size.powi(2);
            assert!(
                (glow - changed as f32 * 2.0 * area).abs() < 1e-2,
                "round {round}: {changed} faces changed by {glow}"
            );
        }
        assert!(!stored.faces.is_empty());
    }

    #[test]
    fn an_edit_sends_its_bricks_and_empties_what_it_clears() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut fixture = Fixture::new(&gpu, Default::default());
        let mut held = beads("beads", 3, |_| 7);
        fixture.volumes.define(&gpu, &fixture.tables, &held);
        let defined = fixture.volumes.readout();
        let brick_of = |tile: u32| {
            let [x, y, z] = bead(tile);
            let min = [tile * 16 + x, y, z].map(|at| at / 4 * 4);
            VolumeBox {
                min,
                max: min.map(|at| at + 4),
            }
        };
        let apply = |fixture: &mut Fixture, held: &mut VoxelVolume, region, entry| {
            let edit = edit(held, region, entry);
            let tables = &fixture.tables;
            assert!((fixture.volumes.update(&gpu, tables, "beads", &edit)).is_some());
            fixture.volumes.readout()
        };

        // An entry past a byte uses a tile-local 8-bit palette with zero extra
        // atlas slots.
        let wide = apply(&mut fixture, &mut held, brick_of(1), 300);
        assert_eq!(wide.slots_used, defined.slots_used);
        assert_eq!(
            read(&mut fixture, "beads", 3),
            [Some(7), Some(300), Some(7)]
        );
        let again = apply(&mut fixture, &mut held, brick_of(1), 301);
        assert!(again.edited_bytes > wide.edited_bytes);
        assert_eq!(
            read(&mut fixture, "beads", 3),
            [Some(7), Some(301), Some(7)]
        );

        // The last solid brick of a tile gone, a ray passes the tile whole
        // and its slots are free.
        let cleared = apply(&mut fixture, &mut held, brick_of(1), 0);
        assert_eq!(cleared.slots_used, defined.slots_used - 1);
        assert_eq!(read(&mut fixture, "beads", 3), [Some(7), None, Some(7)]);

        // A new occupant takes the freed slot, none of what it held left.
        let other = VolumeBox {
            min: [28, 12, 12],
            max: [32, 16, 16],
        };
        let filled = apply(&mut fixture, &mut held, other, 9);
        assert_eq!(filled.slots_used, defined.slots_used);
        assert_eq!(read(&mut fixture, "beads", 3), [Some(7), None, Some(7)]);
        assert_eq!((filled.defined, filled.edits), (1, 4));
        assert_eq!(filled.defined_bytes, defined.defined_bytes);
        assert_eq!((filled.grown, filled.grown_bytes), (0, 0));
    }

    #[test]
    fn four_sparse_1024_volumes_fit_in_macro_grid() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut fixture = Fixture::new(&gpu, Default::default());
        for index in 0..4u32 {
            let mut cells = VolumeCells::empty([MAX_VOLUME_CELLS; 3]);
            let corner = [1000, 1000, 1000];
            let patch = VolumePatch {
                region: VolumeBox {
                    min: corner,
                    max: corner.map(|at| at + VOLUME_BRICK_CELLS),
                },
                cells: vec![1; 64],
            };
            cells.apply(&patch);
            let vol = VoxelVolume {
                id: format!("sparse/{index}"),
                cell_size: 0.25,
                texture_origin: [0; 3],
                half_cells: false,
                corner_occlusion: 0.0,
                materials: vec!["voxel-material/1".to_owned()],
                palette: vec![VolumePaletteEntry::default(); 2],
                occupied: Some(patch.region),
                cells,
            };
            fixture.volumes.define(&gpu, &fixture.tables, &vol);
            let hit = fixture.walk(
                &vol.id,
                &[Ray {
                    point: [1000.5, 1000.5, -1.0],
                    start: 0.0,
                    direction: [0.0, 0.0, 1.0],
                    sees_out: true,
                    face: 0,
                }],
            );
            assert_eq!(hit[0].map(|h| h.entry), Some(1), "volume {index}");
        }
        let readout = fixture.volumes.readout();
        assert_eq!(readout.refused, None, "{readout:?}");
        assert_eq!(readout.tiles_refused, 0);
        assert_eq!(readout.slots_used, 4);
    }

    #[test]
    fn tile_with_more_than_255_distinct_entries_falls_back_to_wide_slot() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut fixture = Fixture::new(&gpu, Default::default());
        let cells = VolumeCells::from_fn([16, 16, 16], |[x, y, z]| {
            let idx = x + y * 16 + z * 256;
            if idx < 260 {
                (idx + 1) as u16
            } else {
                0
            }
        });
        let mut vol = volume("wide_fallback", cells);
        vol.palette = vec![VolumePaletteEntry::default(); 261];
        fixture.volumes.define(&gpu, &fixture.tables, &vol);
        let readout = fixture.volumes.readout();
        assert_eq!(readout.slots_used, 2, "one tile >255 unique needs 2 slots");
        let rays = [
            Ray {
                point: [0.5, 0.5, -1.0],
                start: 0.0,
                direction: [0.0, 0.0, 1.0],
                sees_out: true,
                face: 0,
            },
            Ray {
                point: [3.5, 0.5, 2.5],
                start: 0.0,
                direction: [0.0, 0.0, -1.0],
                sees_out: true,
                face: 0,
            },
            // Cell [15, 15, 0] holds entry 256 (low byte 0, high byte 1).
            Ray {
                point: [15.5, 15.5, -1.0],
                start: 0.0,
                direction: [0.0, 0.0, 1.0],
                sees_out: true,
                face: 0,
            },
        ];
        let hits = fixture.walk("wide_fallback", &rays);
        assert_eq!(hits[0].map(|h| h.entry), Some(1));
        assert_eq!(hits[1].map(|h| h.entry), Some(260));
        assert_eq!(hits[2].map(|h| h.entry), Some(256));
    }
}
