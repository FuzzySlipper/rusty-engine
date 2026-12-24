//! Marks pressed into soft ground: footprints, ruts, where a body lay.
//!
//! A soft ground is a layer lying over the ground, some way deep. A grid of
//! cells over the ground (x, z) keeps how far each place has been pressed
//! down from the layer's surface and how high what was pressed out heaps up
//! beside it. Nothing here knows how deep the layer lies where: who reads a
//! mark holds it to that depth.
//!
//! The grid is tiles of [`TILE_CELLS`] cells a side, made where something
//! presses and dropped when they have filled. It is kept on the CPU, so a
//! game reads the depth underfoot in the call that asks, and a drawn scene, a
//! snapshot and a save hold the same marks.

mod capture;
mod press;

use std::collections::BTreeMap;
use std::sync::Arc;

pub use press::{Press, Pressed, Shape, Stamp};

/// A tile's cells a side.
pub const TILE_CELLS: i64 = 64;
const CELLS: usize = (TILE_CELLS * TILE_CELLS) as usize;
/// The soft grounds a scene tells apart, by id from 1 on.
pub const MOST_GROUNDS: usize = 7;
/// The marks' steps, metres.
pub const STEP: f32 = 0.0001;
/// A rim is no higher than this many steps, and a mark no deeper.
const MOST_RIM: u16 = 0x1fff;
const MOST_PRESSED: f32 = 32767.0;
/// What a tile lets fall into its marks before it works it out, metres.
const FILL_STEP: f64 = 0.001;
/// A mark shallower than this is gone, in steps.
const LEAST: u16 = 4;

/// How a soft ground takes a mark.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ground {
    /// The share of what is pressed out that heaps up beside the mark.
    pub rim: f32,
    /// How steep a mark's side stands, metres up a metre.
    pub slope: f32,
}

impl Default for Ground {
    fn default() -> Self {
        Self {
            rim: 0.2,
            slope: 1.5,
        }
    }
}

/// The grid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grid {
    /// A cell's width, metres.
    pub cell_size: f64,
    /// Where several grounds lie one over another (a bridge, a cave), how
    /// high a level of marks is; 0 is one ground over each place.
    pub level_height: f64,
    /// The tiles kept: past these the one pressed longest ago goes.
    pub most_tiles: usize,
}

impl Default for Grid {
    fn default() -> Self {
        Self {
            cell_size: 0.025,
            level_height: 0.0,
            most_tiles: 2048,
        }
    }
}

impl Grid {
    /// A tile's width, metres.
    pub fn tile_size(&self) -> f64 {
        self.cell_size * TILE_CELLS as f64
    }

    /// The level a height is on.
    pub fn level(&self, y: f64) -> i32 {
        if self.level_height > 0.0 {
            (y / self.level_height).floor() as i32
        } else {
            0
        }
    }

    /// The levels a mark at height `y` is kept on: its own, and the next one
    /// where that is near, so ground that leaves a level does not cut it off.
    fn levels(&self, y: f64) -> std::ops::RangeInclusive<i32> {
        let near = (self.level_height * 0.25).min(1.0);
        self.level(y - near)..=self.level(y + near)
    }
}

/// A tile: `level`, then its place over the ground in tiles.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct TileKey {
    pub level: i32,
    pub z: i32,
    pub x: i32,
}

/// A tile as it is drawn: how high the ground stands at each cell over the
/// soft layer's surface, in [`STEP`]s, x fastest. Below 0 it is pressed.
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Marks(pub Vec<i16>);

impl std::fmt::Debug for Marks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Marks({} cells)", self.0.len())
    }
}

/// One cell: how far it is pressed, in steps, then its rim (13 bits) and its
/// soft ground's id (3 bits).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Cell {
    pressed: u16,
    beside: u16,
}

impl Cell {
    fn new(pressed: f32, rim: f32, ground: u8) -> Self {
        let pressed = (pressed / STEP).round().clamp(0.0, MOST_PRESSED) as u16;
        let rim = ((rim / STEP).round().max(0.0) as u16).min(MOST_RIM);
        let keep = |steps: u16| if steps < LEAST { 0 } else { steps };
        let (pressed, rim) = (keep(pressed), keep(rim));
        if pressed == 0 && rim == 0 {
            return Self::default();
        }
        Self {
            pressed,
            beside: rim | (u16::from(ground) << 13),
        }
    }

    fn pressed(self) -> f32 {
        f32::from(self.pressed) * STEP
    }

    fn rim(self) -> f32 {
        f32::from(self.beside & MOST_RIM) * STEP
    }

    fn ground(self) -> u8 {
        (self.beside >> 13) as u8
    }

    fn drawn(self) -> i16 {
        (i32::from(self.beside & MOST_RIM) - i32::from(self.pressed)).clamp(-32767, 32767) as i16
    }
}

#[derive(Clone)]
struct Tile {
    cells: Vec<Cell>,
    /// When it was last pressed, in presses.
    pressed_at: u64,
    /// What had been laid into each ground when its cells were last worked
    /// out, metres.
    filled: [f64; MOST_GROUNDS + 1],
    /// Which grounds its cells are, a bit each.
    grounds: u8,
}

/// What a place is like.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Mark {
    /// How far it is pressed down, metres.
    pub pressed: f32,
    /// How high it is heaped up, metres.
    pub rim: f32,
    /// The soft ground it was pressed into; 0 where there is no mark.
    pub ground: u8,
}

/// The marks of a scene.
#[derive(Clone, Default)]
pub struct GroundMarks {
    grid: Grid,
    grounds: [Ground; MOST_GROUNDS + 1],
    tiles: BTreeMap<TileKey, Tile>,
    filled: [f64; MOST_GROUNDS + 1],
    presses: u64,
    /// Tiles that draw differently since [`GroundMarks::changes`] last said.
    changed: std::collections::BTreeSet<TileKey>,
    scratch: press::Scratch,
}

impl std::fmt::Debug for GroundMarks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "GroundMarks({} tiles, {:?})",
            self.tiles.len(),
            self.grid
        )
    }
}

impl GroundMarks {
    pub fn new(grid: Grid) -> Self {
        Self {
            grid,
            ..Self::default()
        }
    }

    pub fn grid(&self) -> &Grid {
        &self.grid
    }

    /// How marks are taken by ground `id`, 1 to [`MOST_GROUNDS`].
    pub fn set_ground(&mut self, id: u8, ground: Ground) {
        if let Some(own) = self.grounds.get_mut(usize::from(id)) {
            *own = ground;
        }
    }

    pub fn tiles(&self) -> usize {
        self.tiles.len()
    }

    /// The bytes the tiles take.
    pub fn bytes(&self) -> usize {
        self.tiles.len() * (CELLS * size_of::<Cell>() + size_of::<Tile>())
    }

    /// Every mark gone.
    pub fn clear(&mut self) {
        self.changed.extend(self.tiles.keys());
        self.tiles.clear();
    }

    /// What place (x, z) of the grid is like, on the level height `y` is on.
    pub fn read(&self, x: f64, y: f64, z: f64) -> Mark {
        let at = [x, z].map(|v| (v / self.grid.cell_size).floor() as i64);
        self.cell(self.grid.level(y), at)
    }

    /// The grid's cells from `first` on, `across` by `down` of them, x
    /// fastest: how high each stands over the soft layer's surface, metres.
    pub fn read_area(&self, y: f64, first: [i64; 2], across: usize, down: usize) -> Vec<f32> {
        let mut marks = Vec::new();
        self.area(self.grid.level(y), first, across, down, &mut marks);
        marks.iter().map(|mark| mark.rim - mark.pressed).collect()
    }

    /// Those cells' marks, looking each tile up once.
    fn area(&self, level: i32, first: [i64; 2], across: usize, down: usize, into: &mut Vec<Mark>) {
        into.clear();
        into.resize(across * down, Mark::default());
        for (key, part) in parts(level, first, across, down) {
            let Some(tile) = self.tiles.get(&key) else {
                continue;
            };
            let laid = self.laid(tile);
            for (place, at) in part.cells(first, across) {
                into[at] = settled(tile.cells[place], &laid);
            }
        }
    }

    fn cell(&self, level: i32, at: [i64; 2]) -> Mark {
        let [tx, tz] = at.map(|v| v.div_euclid(TILE_CELLS));
        key(level, tx, tz)
            .and_then(|key| self.tiles.get(&key))
            .map_or(Mark::default(), |tile| {
                let [x, z] = at.map(|v| v.rem_euclid(TILE_CELLS));
                settled(tile.cells[index(x, z)], &self.laid(tile))
            })
    }

    /// What has been laid into each ground since a tile was worked out.
    fn laid(&self, tile: &Tile) -> [f32; MOST_GROUNDS + 1] {
        std::array::from_fn(|id| self.pending(tile, id as u8) as f32)
    }

    fn pending(&self, tile: &Tile, ground: u8) -> f64 {
        self.filled[usize::from(ground)] - tile.filled[usize::from(ground)]
    }

    /// Lay `metres` back into every mark in ground `id`: snow that fell, sand
    /// that blew in. Readings have it at once; what is drawn is worked out by
    /// [`GroundMarks::settle`].
    pub fn fill(&mut self, id: u8, metres: f64) {
        if let Some(filled) = self.filled.get_mut(usize::from(id)) {
            *filled += metres.max(0.0);
        }
    }

    /// Work what was laid into the marks out in at most `most` tiles, those
    /// it has gone furthest in first. Whether some are left to do.
    pub fn settle(&mut self, most: usize) -> bool {
        let mut due: Vec<(f64, TileKey)> = self
            .tiles
            .iter()
            .filter_map(|(key, tile)| {
                let pending = (1..=MOST_GROUNDS as u8)
                    .filter(|id| tile.grounds & (1 << id) != 0)
                    .map(|id| self.pending(tile, id))
                    .fold(0.0, f64::max);
                (pending >= FILL_STEP).then_some((pending, *key))
            })
            .collect();
        due.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        for (_, key) in due.iter().take(most) {
            self.settle_tile(*key);
        }
        due.len() > most
    }

    /// Lay into a tile's cells what is still to come. What falls in rounds a
    /// mark off as well: it slides from the edges to the bottom, so a cell
    /// goes toward the mean of those about it, half the way once as much has
    /// fallen as a cell is wide.
    fn settle_tile(&mut self, key: TileKey) {
        let Some(tile) = self.tiles.get(&key) else {
            return;
        };
        let share: [f32; MOST_GROUNDS + 1] = std::array::from_fn(|id| {
            let laid = self.pending(tile, id as u8) / self.grid.cell_size;
            laid.min(1.0) as f32 * 0.5
        });
        let start = [
            i64::from(key.x) * TILE_CELLS - 1,
            i64::from(key.z) * TILE_CELLS - 1,
        ];
        let side = TILE_CELLS as usize + 2;
        let mut about = Vec::new();
        self.area(key.level, start, side, side, &mut about);
        let mut cells = Vec::with_capacity(CELLS);
        let mut grounds = 0;
        for z in 0..TILE_CELLS as usize {
            for x in 0..TILE_CELLS as usize {
                let here = (z + 1) * side + x + 1;
                let own = about[here];
                let beside = [here - 1, here + 1, here - side, here + side].map(|at| about[at]);
                // An untouched cell takes the ground of a mark beside it.
                let ground = std::iter::once(own)
                    .chain(beside)
                    .map(|mark| mark.ground)
                    .find(|ground| *ground != 0)
                    .unwrap_or(0);
                let settled = |of: fn(Mark) -> f32| {
                    let mean = beside.iter().map(|mark| of(*mark)).sum::<f32>() / 4.0;
                    of(own) + (mean - of(own)) * share[usize::from(ground)]
                };
                let cell = Cell::new(
                    settled(|mark| mark.pressed),
                    settled(|mark| mark.rim),
                    ground,
                );
                grounds |= 1 << cell.ground();
                cells.push(cell);
            }
        }
        self.changed.insert(key);
        if grounds & !1 == 0 {
            self.tiles.remove(&key);
            return;
        }
        let tile = self.tiles.get_mut(&key).expect("the tile was here");
        tile.cells = cells;
        tile.grounds = grounds;
        tile.filled = self.filled;
    }

    /// The tiles that draw differently since this was last asked, each as it
    /// draws now, or none where it is gone.
    pub fn changes(&mut self) -> Vec<(TileKey, Option<Arc<Marks>>)> {
        std::mem::take(&mut self.changed)
            .into_iter()
            .map(|key| (key, self.drawn(key)))
            .collect()
    }

    /// Every tile draws anew, for who has seen none.
    pub fn change_all(&mut self) {
        self.changed.extend(self.tiles.keys());
    }

    /// Nobody draws these now, so nothing is kept for [`GroundMarks::changes`].
    pub fn pass_over_changes(&mut self) {
        self.changed.clear();
    }

    fn drawn(&self, key: TileKey) -> Option<Arc<Marks>> {
        let tile = self.tiles.get(&key)?;
        Some(Arc::new(Marks(
            tile.cells.iter().map(|cell| cell.drawn()).collect(),
        )))
    }

    /// Past the most tiles kept, those pressed longest ago go.
    fn forget(&mut self) {
        while self.tiles.len() > self.grid.most_tiles.max(1) {
            let oldest = self
                .tiles
                .iter()
                .min_by_key(|(key, tile)| (tile.pressed_at, **key))
                .map(|(key, _)| *key)
                .expect("there are tiles");
            self.tiles.remove(&oldest);
            self.changed.insert(oldest);
        }
    }
}

/// A cell with what has been laid into it, by ground.
fn settled(cell: Cell, laid: &[f32; MOST_GROUNDS + 1]) -> Mark {
    if cell == Cell::default() {
        return Mark::default();
    }
    let ground = cell.ground();
    let laid = laid[usize::from(ground)];
    let pressed = (cell.pressed() - laid).max(0.0);
    let rim = (cell.rim() - laid).max(0.0);
    if pressed == 0.0 && rim == 0.0 {
        return Mark::default();
    }
    Mark {
        pressed,
        rim,
        ground,
    }
}

/// The part of a tile that a rectangle of cells has, from `low` to before
/// `high`, x and z, in the grid's cells.
#[derive(Clone, Copy)]
struct Part {
    low: [i64; 2],
    high: [i64; 2],
}

impl Part {
    /// Each cell's place in the tile, and in the rectangle that starts at
    /// `first` and is `across` wide.
    fn cells(self, first: [i64; 2], across: usize) -> impl Iterator<Item = (usize, usize)> {
        let Self { low, high } = self;
        (low[1]..high[1]).flat_map(move |z| {
            let place = index(low[0].rem_euclid(TILE_CELLS), z.rem_euclid(TILE_CELLS));
            let at = (z - first[1]) as usize * across + (low[0] - first[0]) as usize;
            (0..(high[0] - low[0]) as usize).map(move |x| (place + x, at + x))
        })
    }
}

/// The tiles a rectangle of cells is on, each with what it has of it.
fn parts(
    level: i32,
    first: [i64; 2],
    across: usize,
    down: usize,
) -> impl Iterator<Item = (TileKey, Part)> {
    let last = [first[0] + across as i64, first[1] + down as i64];
    let tiles = [0, 1].map(|axis| {
        first[axis].div_euclid(TILE_CELLS)..(last[axis] + TILE_CELLS - 1).div_euclid(TILE_CELLS)
    });
    let [wide, deep] = tiles;
    deep.flat_map(move |z| wide.clone().map(move |x| [x, z]))
        .filter_map(move |tile| {
            let start = tile.map(|v| v * TILE_CELLS);
            let part = Part {
                low: [0, 1].map(|axis| start[axis].max(first[axis])),
                high: [0, 1].map(|axis| (start[axis] + TILE_CELLS).min(last[axis])),
            };
            key(level, tile[0], tile[1]).map(|key| (key, part))
        })
}

/// The tile at (x, z), in tiles, where the grid reaches that far.
fn key(level: i32, x: i64, z: i64) -> Option<TileKey> {
    Some(TileKey {
        level,
        z: i32::try_from(z).ok()?,
        x: i32::try_from(x).ok()?,
    })
}

fn index(x: i64, z: i64) -> usize {
    (z * TILE_CELLS + x) as usize
}

#[cfg(test)]
mod tests;
