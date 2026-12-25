//! Voxel volumes: the cells of a voxel object, drawn by walking its grid
//! rather than from a mesh.
//!
//! A volume (`DefineVoxelVolume`) is a grid of cells, each holding an entry of
//! its palette. An instance (`CreateVoxelVolumeInstance`) is a node that draws
//! one, so a move changes the node alone. An edit (`UpdateVoxelVolume`) carries
//! the changed cells in boxes of whole [`VOLUME_BRICK_CELLS`] bricks, and
//! whoever holds a volume holds it as it now is: a snapshot defines the carved
//! volume, never the edits that made it.
//!
//! Cell `[x, y, z]` fills `[x, x + 1) × [y, y + 1) × [z, z + 1)` cells of the
//! instance's own space, times the cell size: a point on the face between two
//! cells belongs to the higher one. Entry 0 is empty.

use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{packed, InPlaceOf, RenderLayer, RenderMetadata, ShadowCasting, Transform};

/// Cells along the edge of a tile, the block a renderer stores a volume in.
pub const VOLUME_TILE_CELLS: u32 = 16;
/// Cells along the edge of a brick, the smallest block an edit replaces.
pub const VOLUME_BRICK_CELLS: u32 = 4;
/// The most cells along one edge of a volume.
pub const MAX_VOLUME_CELLS: u32 = 1024;

const TILE: usize = VOLUME_TILE_CELLS as usize;
const TILE_VOLUME: usize = TILE * TILE * TILE;

/// A box of cells, `max` exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VolumeBox {
    pub min: [u32; 3],
    pub max: [u32; 3],
}

impl VolumeBox {
    pub fn size(self) -> [u32; 3] {
        std::array::from_fn(|axis| self.max[axis] - self.min[axis])
    }

    /// The cells it holds.
    pub fn cells(self) -> usize {
        self.size().iter().map(|&edge| edge as usize).product()
    }

    /// The box of whole bricks around this one, cut to a grid of `dims`: what
    /// a patch covers.
    pub fn bricks(self, dims: [u32; 3]) -> Self {
        Self {
            min: self
                .min
                .map(|at| at / VOLUME_BRICK_CELLS * VOLUME_BRICK_CELLS),
            max: std::array::from_fn(|axis| {
                self.max[axis]
                    .next_multiple_of(VOLUME_BRICK_CELLS)
                    .min(dims[axis])
            }),
        }
    }
}

/// How one kind of cell looks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VolumePaletteEntry {
    /// The material each face draws with, by place in the volume's
    /// `materials`: the faces toward +X, -X, +Y, -Y, +Z and -Z.
    pub faces: [u16; 6],
    /// Quarter turns about +Y the cell carries its textures by, 0 to 3, as a
    /// voxel's state turns its faces (svc-mesh `voxel_tile_offset`).
    pub turns: u8,
    /// The slot of a cell that does not hide what is beside it, such as
    /// glass: it hides the faces of cells of its own slot alone, and darkens
    /// no corner. `None` for a cell that hides every face it touches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub see_through: Option<u16>,
}

/// The entries of a tile's cells, X-fastest.
pub type VolumeTile = [u16; TILE_VOLUME];

/// The cells of a volume, as palette entries.
///
/// Kept in tiles the copies of a volume share, so an edit copies the tiles it
/// touches and an empty tile takes nothing.
#[derive(Debug, Clone, PartialEq)]
pub struct VolumeCells {
    dims: [u32; 3],
    /// X-fastest, each tile's cells X-fastest within it. A tile past the
    /// grid's edge holds empty cells there.
    tiles: Vec<Option<Arc<VolumeTile>>>,
}

impl VolumeCells {
    /// A grid of `dims` cells holding what `entry` says of each, asked in
    /// X-fastest order.
    pub fn from_fn(dims: [u32; 3], mut entry: impl FnMut([u32; 3]) -> u16) -> Self {
        let mut cells = Self::empty(dims);
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                for x in 0..dims[0] {
                    let value = entry([x, y, z]);
                    if value != 0 {
                        cells.set([x, y, z], value);
                    }
                }
            }
        }
        cells
    }

    /// A grid without a solid cell.
    pub fn empty(dims: [u32; 3]) -> Self {
        let tiles = Self::tiles_along(dims)
            .iter()
            .map(|&count| count as usize)
            .product();
        Self {
            dims,
            tiles: vec![None; tiles],
        }
    }

    fn tiles_along(dims: [u32; 3]) -> [u32; 3] {
        dims.map(|edge| edge.div_ceil(VOLUME_TILE_CELLS))
    }

    pub fn dims(&self) -> [u32; 3] {
        self.dims
    }

    /// Its tiles, X-fastest; none for one without a solid cell. An edit
    /// leaves those it does not touch as they are, shared.
    pub fn tiles(&self) -> &[Option<Arc<VolumeTile>>] {
        &self.tiles
    }

    /// The tile holding `cell`, and its place there.
    fn place(&self, cell: [u32; 3]) -> (usize, usize) {
        let along = Self::tiles_along(self.dims);
        let [x, y, z] = cell.map(|at| (at / VOLUME_TILE_CELLS) as usize);
        let tile = x + (y + z * along[1] as usize) * along[0] as usize;
        let [x, y, z] = cell.map(|at| at as usize % TILE);
        (tile, x + (y + z * TILE) * TILE)
    }

    /// The entry of a cell of the grid.
    pub fn get(&self, cell: [u32; 3]) -> u16 {
        let (tile, at) = self.place(cell);
        self.tiles[tile].as_ref().map_or(0, |cells| cells[at])
    }

    fn set(&mut self, cell: [u32; 3], value: u16) {
        let (tile, at) = self.place(cell);
        let tile = &mut self.tiles[tile];
        if tile.is_none() && value == 0 {
            return;
        }
        Arc::make_mut(tile.get_or_insert_with(|| Arc::new([0; TILE_VOLUME])))[at] = value;
    }

    /// The entries of the cells in `region`, X-fastest.
    pub fn region(&self, region: VolumeBox) -> Vec<u16> {
        let [width, ..] = region.size();
        let mut cells = Vec::with_capacity(region.cells());
        for z in region.min[2]..region.max[2] {
            for y in region.min[1]..region.max[1] {
                let mut x = region.min[0];
                while x < region.min[0] + width {
                    // A run ends with its tile.
                    let end = ((x / VOLUME_TILE_CELLS + 1) * VOLUME_TILE_CELLS).min(region.max[0]);
                    let (tile, at) = self.place([x, y, z]);
                    let run = (end - x) as usize;
                    match &self.tiles[tile] {
                        Some(tile) => cells.extend_from_slice(&tile[at..at + run]),
                        None => cells.resize(cells.len() + run, 0),
                    }
                    x = end;
                }
            }
        }
        cells
    }

    /// Whether no cell of the tile at `tile` (in tiles) is solid.
    pub fn tile_is_empty(&self, tile: [u32; 3]) -> bool {
        let (tile, _) = self.place(tile.map(|at| at * VOLUME_TILE_CELLS));
        self.tiles[tile].is_none()
    }

    /// Whether any cell of `region` is solid.
    pub fn fills(&self, region: VolumeBox) -> bool {
        let first = region.min.map(|at| at / VOLUME_TILE_CELLS);
        let last = region.max.map(|at| at.div_ceil(VOLUME_TILE_CELLS));
        (first[2]..last[2]).any(|z| {
            (first[1]..last[1])
                .any(|y| (first[0]..last[0]).any(|x| self.tile_fills([x, y, z], region)))
        })
    }

    /// Whether any cell the tile at `tile` (in tiles) has in `region` is.
    fn tile_fills(&self, tile: [u32; 3], region: VolumeBox) -> bool {
        let start = tile.map(|at| at * VOLUME_TILE_CELLS);
        let Some(cells) = &self.tiles[self.place(start).0] else {
            return false;
        };
        let along = |axis: usize| {
            let from = region.min[axis].saturating_sub(start[axis]) as usize;
            from..TILE.min((region.max[axis] - start[axis]) as usize)
        };
        let [x, y, z] = [along(0), along(1), along(2)];
        // One that is there has a solid cell somewhere.
        [&x, &y, &z].iter().all(|cells| cells.len() == TILE)
            || z.into_iter().any(|z| {
                y.clone().any(|y| {
                    let row = (y + z * TILE) * TILE;
                    let cells = &cells[row + x.start..row + x.end];
                    cells.iter().any(|&cell| cell != 0)
                })
            })
    }

    /// Replace the cells a patch covers. A tile left without a solid cell is
    /// given up.
    pub fn apply(&mut self, patch: &VolumePatch) {
        let VolumeBox { min, max } = patch.region;
        let mut cells = patch.cells.iter();
        for z in min[2]..max[2] {
            for y in min[1]..max[1] {
                for x in min[0]..max[0] {
                    let value = cells.next().copied().unwrap_or(0);
                    if self.get([x, y, z]) != value {
                        self.set([x, y, z], value);
                    }
                }
            }
        }
        let first = min.map(|at| at / VOLUME_TILE_CELLS);
        let last = max.map(|at| at.div_ceil(VOLUME_TILE_CELLS));
        for z in first[2]..last[2] {
            for y in first[1]..last[1] {
                for x in first[0]..last[0] {
                    let (tile, _) = self.place([x, y, z].map(|at| at * VOLUME_TILE_CELLS));
                    let tile = &mut self.tiles[tile];
                    if tile
                        .as_ref()
                        .is_some_and(|tile| tile.iter().all(|&cell| cell == 0))
                    {
                        *tile = None;
                    }
                }
            }
        }
    }

    /// The whole grid.
    pub fn bounds(&self) -> VolumeBox {
        VolumeBox {
            min: [0; 3],
            max: self.dims,
        }
    }
}

/// The cells as they travel: the whole grid in one X-fastest run.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireCells {
    dims: [u32; 3],
    #[serde(with = "packed")]
    cells: Vec<u16>,
}

impl Serialize for VolumeCells {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        WireCells {
            dims: self.dims,
            cells: self.region(self.bounds()),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for VolumeCells {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let WireCells { dims, cells } = WireCells::deserialize(deserializer)?;
        let mut cells = cells.into_iter();
        Ok(Self::from_fn(dims, |_| cells.next().unwrap_or(0)))
    }
}

/// The new cells of a box of whole bricks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VolumePatch {
    /// Its corners are on bricks, or on the grid's far edge
    /// ([`VolumeBox::bricks`]).
    pub region: VolumeBox,
    /// The entries of every cell of it, X-fastest.
    #[serde(with = "packed")]
    pub cells: Vec<u16>,
}

/// What an edit changed of a volume.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VolumeEdit {
    /// The smallest box holding every solid cell after the edit.
    pub occupied: Option<VolumeBox>,
    pub patches: Vec<VolumePatch>,
    /// Entries added to the end of the palette, and materials to the end of
    /// the volume's. An entry never changes its meaning.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub palette: Vec<VolumePaletteEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub materials: Vec<String>,
}

/// A voxel volume as it now is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoxelVolume {
    pub id: String,
    /// The edge of a cell, in the instance's units.
    pub cell_size: f32,
    /// The cell that cell `[0, 0, 0]` is for placing textures, so a piece that
    /// broke off keeps the texture it had.
    pub texture_origin: [i32; 3],
    /// Its cells are halves of those its materials' pictures are sized by, and
    /// `texture_origin` counts whole ones.
    pub half_cells: bool,
    /// How dark the corners between its cells are, 0 (not) to 1: the light
    /// at a face's corner by the solid cells around it, as a mesh of cubes
    /// has it (svc-mesh `SurfaceMeshOptions::vertex_occlusion`).
    pub corner_occlusion: f32,
    /// The materials the palette's faces name.
    pub materials: Vec<String>,
    /// How each entry looks; entry 0 is empty and draws nothing.
    pub palette: Vec<VolumePaletteEntry>,
    /// The smallest box holding every solid cell; none draws nothing.
    pub occupied: Option<VolumeBox>,
    pub cells: VolumeCells,
}

impl VoxelVolume {
    /// Bring the volume to where an edit left it.
    pub fn apply(&mut self, edit: &VolumeEdit) {
        for patch in &edit.patches {
            self.cells.apply(patch);
        }
        self.occupied = edit.occupied;
        self.palette.extend_from_slice(&edit.palette);
        self.materials.extend_from_slice(&edit.materials);
    }

    /// The box its solid cells fill in its own space.
    pub fn local_bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        let metres = |corner: [u32; 3]| corner.map(|at| at as f32 * self.cell_size);
        self.occupied
            .map(|VolumeBox { min, max }| (metres(min), metres(max)))
    }
}

/// A node drawing a voxel volume.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoxelVolumeInstanceDescriptor {
    pub volume: String,
    pub transform: Transform,
    pub visible: bool,
    pub layer: RenderLayer,
    #[serde(default, skip_serializing_if = "ShadowCasting::is_cast")]
    pub shadow_casting: ShadowCasting,
    pub metadata: RenderMetadata,
    /// What it takes the place of, such as the node a piece broke off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_place_of: Option<InPlaceOf>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 20 × 9 × 5 grid with a floor of entry 1 and one cell of entry 300 in
    /// its second tile.
    fn grid() -> VolumeCells {
        VolumeCells::from_fn([20, 9, 5], |[x, y, z]| match [x, y, z] {
            [18, 6, 3] => 300,
            [_, 0, _] => 1,
            _ => 0,
        })
    }

    #[test]
    fn a_region_reads_across_tiles() {
        let cells = grid();
        let read = cells.region(VolumeBox {
            min: [14, 0, 3],
            max: [20, 7, 4],
        });
        assert_eq!(read.len(), 42);
        assert_eq!(&read[..6], &[1; 6]);
        assert_eq!(read[6 * 6 + 4], 300);
        assert_eq!(read.iter().filter(|&&cell| cell != 0).count(), 7);
    }

    #[test]
    fn a_box_is_filled_by_a_cell_in_it_and_not_by_one_beside_it() {
        let cells = VolumeCells::from_fn([48, 20, 20], |cell| u16::from(cell == [20, 6, 3]));
        let filled = |min, max| cells.fills(VolumeBox { min, max });
        assert!(filled([20, 6, 3], [21, 7, 4]));
        assert!(filled([0, 0, 0], [48, 20, 20]));
        assert!(filled([10, 0, 0], [21, 20, 20]));
        assert!(!filled([10, 0, 0], [20, 20, 20]));
        assert!(!filled([21, 0, 0], [48, 20, 20]));
        assert!(!filled([16, 7, 0], [32, 20, 20]));
        assert!(!filled([16, 0, 4], [32, 16, 16]));
        assert!(!filled([32, 0, 0], [48, 20, 20]));
        assert!(!filled([20, 6, 3], [20, 7, 4]));
    }

    #[test]
    fn a_patch_replaces_its_box_and_gives_up_an_empty_tile() {
        let mut cells = grid();
        let shared = cells.clone();
        let region = VolumeBox {
            min: [18, 0, 0],
            max: [19, 7, 5],
        }
        .bricks(cells.dims());
        assert_eq!(region.min, [16, 0, 0]);
        assert_eq!(region.max, [20, 8, 5]);
        cells.apply(&VolumePatch {
            region,
            cells: vec![0; region.cells()],
        });
        assert!(cells.tile_is_empty([1, 0, 0]));
        assert!(!cells.tile_is_empty([0, 0, 0]));
        assert_eq!(cells.get([15, 0, 4]), 1);
        // What another holder has is as it was.
        assert_eq!(shared, grid());
    }

    #[test]
    fn cells_travel_whole_in_json_and_as_bytes() {
        let cells = grid();
        let json = serde_json::to_string(&cells).unwrap();
        assert_eq!(serde_json::from_str::<VolumeCells>(&json).unwrap(), cells);
    }
}
