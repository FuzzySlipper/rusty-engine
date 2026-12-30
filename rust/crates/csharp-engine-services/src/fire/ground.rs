//! What a fire stands on: the session's voxels, and the tiles of open ground a
//! product gave, read into the cells and kinds [`flow_fire`] knows.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::RangeInclusive,
    sync::Arc,
};

use csharp_engine_abi::{NativeFireMatter, NativeFireRemains};
use flow_fire::{cell_of, Cell, Columns, Ground, Matter, Remains, CELLS, SIDE};
use svc_volume::VoxelChunk;

/// The kind of what never burns, whatever its slot.
pub(super) const PLAIN: u8 = 1;

/// 16 by 16 columns of open ground, x first, then z.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Tile {
    /// In cells.
    pub(super) heights: Vec<f32>,
    pub(super) slots: Vec<u16>,
    pub(super) covers: Vec<Option<u16>>,
}

/// For the chunks of a column, by their lowest, how high something stands over
/// each of its columns of voxels.
type Tops = BTreeMap<i64, Vec<i64>>;

/// The material slots a fire tells apart, each with its kind.
#[derive(Debug, Default)]
pub(super) struct Kinds {
    /// The slot of kind [`PLAIN`] + 1, and on.
    slots: Vec<u16>,
}

impl Kinds {
    /// The kind of a slot; plain for one nobody said anything of.
    pub(super) fn known(&self, slot: u16) -> u8 {
        let at = self.slots.iter().position(|known| *known == slot);
        at.map_or(PLAIN, |at| at as u8 + PLAIN + 1)
    }

    /// The same, told apart from now on.
    pub(super) fn of(&mut self, slot: u16) -> u8 {
        if self.known(slot) == PLAIN && self.slots.len() < usize::from(u8::MAX - PLAIN) {
            self.slots.push(slot);
        }
        self.known(slot)
    }

    pub(super) fn slot(&self, kind: u8) -> Option<u16> {
        let at = usize::from(kind).checked_sub(usize::from(PLAIN) + 1)?;
        self.slots.get(at).copied()
    }

    pub(super) fn len(&self) -> usize {
        self.slots.len()
    }

    pub(super) fn matter(&mut self, given: &NativeFireMatter) -> Matter {
        // Divided by.
        let some = |value: f32, least: f32| {
            if value > least {
                value
            } else {
                least
            }
        };
        Matter {
            ignites: some(given.ignites, 1.0),
            skin: some(given.skin, 1.0),
            sheds: some(given.sheds, 0.0),
            power: some(given.power, 0.0),
            seconds: some(given.seconds, 0.1),
            grows: some(given.grows, 0.1),
            sustains: some(given.sustains, 0.0),
            creeps: some(given.creeps, 0.0),
            smoke: some(given.smoke, 0.0) * 1e-6,
            holds: some(given.holds, 0.0),
            chars: given.chars.then(|| self.of(given.char_slot as u16)),
            remains: match given.remains {
                NativeFireRemains::Nothing => Remains::Air,
                NativeFireRemains::Same => Remains::Same,
                NativeFireRemains::Slot => Remains::Kind(self.of(given.remains_slot as u16)),
            },
            breaks: given.breaks,
        }
    }
}

/// The ground as the session and the product last had it, near the fire.
#[derive(Debug, Default)]
pub(super) struct Land {
    /// Voxels along a side of the session's chunks.
    pub(super) chunk: i64,
    /// Session voxels pooled along each side of a fire cell.
    pub(super) coarsen: u32,
    /// By their lowest voxels.
    chunks: BTreeMap<[i64; 3], Option<Arc<VoxelChunk>>>,
    /// The highest solid voxel of each column of those that have any, x first,
    /// by where the columns stand and then by the chunk's lowest voxel.
    tops: BTreeMap<[i64; 2], Tops>,
    pub(super) tiles: BTreeMap<[i32; 2], Arc<Tile>>,
}

impl Land {
    pub(super) fn new(chunk: i64, coarsen: u32) -> Self {
        Self {
            chunk,
            coarsen: coarsen.max(1),
            ..Self::default()
        }
    }

    /// Takes in chunks of the session. Says which of them have another top than
    /// before: what lies under those may be out of the rain now, or in it.
    pub(super) fn take(
        &mut self,
        chunks: BTreeMap<[i64; 3], Option<Arc<VoxelChunk>>>,
    ) -> Vec<[i64; 3]> {
        let mut others = Vec::new();
        for (lowest, chunk) in chunks {
            let [x, y, z] = lowest;
            let top = chunk.as_deref().and_then(|chunk| tops(chunk, y));
            let column = self.tops.entry([x, z]).or_default();
            if column.get(&y) != top.as_ref() {
                others.push(lowest);
            }
            match top {
                Some(top) => column.insert(y, top),
                None => column.remove(&y),
            };
            self.chunks.insert(lowest, chunk);
        }
        others
    }

    /// The columns of a chunk of the fire's that something stands over above
    /// it.
    pub(super) fn roof(&self, at: Cell) -> Columns {
        let k = i64::from(self.coarsen);
        let over_cells = (i64::from(at[1]) + 1) * SIDE as i64;
        let over = over_cells * k;
        let mut roofed = Columns::default();
        // The columns of the session's chunks looked at last: they come in runs.
        let mut last: Option<([i64; 2], Option<&Tops>)> = None;
        for column in 0..SIDE * SIDE {
            let (x, z) = (column % SIDE, column / SIDE);
            let base = [(at[0], x), (at[2], z)]
                .map(|(chunk, along)| (i64::from(chunk) * SIDE as i64 + along as i64) * k);
            let lowest = base.map(|along| along.div_euclid(self.chunk) * self.chunk);
            let tops = match last {
                Some((at, tops)) if at == lowest => tops,
                _ => self.tops.get(&lowest),
            };
            last = Some((lowest, tops));
            let voxel_roofed = if k == 1 {
                let within = (base[0] - lowest[0] + self.chunk * (base[1] - lowest[1])) as usize;
                tops.is_some_and(|tops| tops.values().any(|top| top[within] >= over))
            } else {
                tops.is_some_and(|tops| {
                    let mut count = 0_usize;
                    let lx0 = base[0] - lowest[0];
                    let lz0 = base[1] - lowest[1];
                    for dz in 0..k {
                        for dx in 0..k {
                            let within = (lx0 + dx + self.chunk * (lz0 + dz)) as usize;
                            if tops.values().any(|top| top[within] >= over) {
                                count += 1;
                            }
                        }
                    }
                    count * 2 >= (k * k) as usize
                })
            };
            let stands = voxel_roofed
                || self
                    .tile_height([at[0], at[2]], x, z)
                    .is_some_and(|height| i64::from(top_of(height)) >= over_cells);
            roofed[z] |= u16::from(stands) << x;
        }
        roofed
    }

    /// Whether a fire cell has any solid session voxel in its `coarsen³` block.
    pub(super) fn has_voxel(&self, cell: Cell) -> bool {
        self.has_voxels()(cell)
    }

    /// The same for one fire cell after another: most are in the chunk of the
    /// one before.
    pub(super) fn has_voxels(&self) -> impl FnMut(Cell) -> bool + '_ {
        let k = i64::from(self.coarsen);
        let ku = self.coarsen as usize;
        let mask_k = (1_u64 << ku) - 1;
        let mut last: Option<([i64; 3], Option<&VoxelChunk>)> = None;
        move |cell| {
            let at = cell.map(|along| i64::from(along) * k);
            let lowest = at.map(|along| along.div_euclid(self.chunk) * self.chunk);
            let chunk = match last {
                Some((at, chunk)) if at == lowest => chunk,
                _ => (self.chunks.get(&lowest)).and_then(|chunk| chunk.as_deref()),
            };
            last = Some((lowest, chunk));
            let Some(chunk) = chunk else {
                return false;
            };
            let [lx, ly, lz] = [0, 1, 2].map(|axis| (at[axis] - lowest[axis]) as usize);
            if ku == 1 {
                return chunk.row(ly as u32, lz as u32).at(lx).material().is_some();
            }
            let rows = chunk.solid_rows();
            for dz in 0..ku {
                for dy in 0..ku {
                    if ((rows.row(ly + dy, lz + dz) >> lx) & mask_k) != 0 {
                        return true;
                    }
                }
            }
            false
        }
    }

    /// The same for one cell after another at `coarsen == 1`: most are in the
    /// chunk of the one before.
    fn voxels_1(&self) -> impl FnMut(Cell) -> Option<u16> + '_ {
        let mut last: Option<([i64; 3], Option<&VoxelChunk>)> = None;
        move |cell| {
            let at = cell.map(i64::from);
            let lowest = at.map(|along| along.div_euclid(self.chunk) * self.chunk);
            let chunk = match last {
                Some((at, chunk)) if at == lowest => chunk,
                _ => (self.chunks.get(&lowest)).and_then(|chunk| chunk.as_deref()),
            };
            last = Some((lowest, chunk));
            let [x, y, z] = [0, 1, 2].map(|axis| (at[axis] - lowest[axis]) as u32);
            Some(chunk?.row(y, z).at(x as usize).material()?.raw())
        }
    }

    /// Pooled open-ground height (in fire cells) for local column `(cx, cz)` of
    /// fire chunk column `chunk`. Each fire chunk spans `coarsen × coarsen`
    /// session tiles (`NativeFireTile`).
    fn tile_height(&self, chunk: [i32; 2], cx: usize, cz: usize) -> Option<f32> {
        let ku = self.coarsen as usize;
        if ku == 1 {
            return self
                .tiles
                .get(&chunk)
                .map(|tile| tile.heights[cx + SIDE * cz]);
        }
        debug_assert!(SIDE.is_multiple_of(ku));
        let k = self.coarsen as i32;
        let tile_at = [
            chunk[0] * k + ((cx * ku) / SIDE) as i32,
            chunk[1] * k + ((cz * ku) / SIDE) as i32,
        ];
        let tile = self.tiles.get(&tile_at)?;
        let (lx0, lz0) = ((cx * ku) % SIDE, (cz * ku) % SIDE);
        let mut highest = f32::NEG_INFINITY;
        for dz in 0..ku {
            for dx in 0..ku {
                highest = highest.max(tile.heights[lx0 + dx + SIDE * (lz0 + dz)]);
            }
        }
        Some(highest)
    }

    /// How high open ground is in a fire-cell column, in fire cells.
    pub(super) fn height(&self, x: i32, z: i32) -> Option<f32> {
        let side = SIDE as i32;
        let chunk = [x, z].map(|along| along.div_euclid(side));
        let (cx, cz) = (x.rem_euclid(side) as usize, z.rem_euclid(side) as usize);
        self.tile_height(chunk, cx, cz)
    }

    /// Reads a chunk of the fire's.
    pub(super) fn ground(&self, at: Cell, kinds: &Kinds) -> Ground {
        let mut ground = Ground::air();
        let mut covers = Ground::air().kinds;
        if self.coarsen == 1 {
            let tile = self.tiles.get(&[at[0], at[2]]);
            let mut voxels = self.voxels_1();
            // The last material looked up: they come in runs.
            let mut last = (None, 0);
            for index in 0..CELLS {
                let cell = cell_of(at, index);
                let column = index % SIDE + SIDE * (index / (SIDE * SIDE));
                let top = tile.map(|tile| top_of(tile.heights[column]));
                let voxel = voxels(cell);
                let slot =
                    voxel.or_else(|| tile.filter(|_| Some(cell[1]) <= top)?.slots[column].into());
                if slot != last.0 {
                    last = (slot, slot.map_or(0, |slot| kinds.known(slot)));
                }
                ground.kinds[index] = last.1;
                let mut bare = || voxels([cell[0], cell[1] + 1, cell[2]]).is_none();
                if let (Some(tile), None, true) = (tile, voxel, Some(cell[1]) == top) {
                    if let Some(cover) = tile.covers[column].filter(|_| bare()) {
                        covers[index] = kinds.known(cover);
                    }
                }
            }
            if covers.iter().any(|kind| *kind != 0) {
                ground.covers = Some(covers);
            }
            return ground;
        }
        let k = i64::from(self.coarsen);
        let ki = self.coarsen as i32;
        let ku = self.coarsen as usize;
        debug_assert!(SIDE.is_multiple_of(ku));
        let whole = (ku * ku * ku) as u32;
        let whole_cols = (ku * ku) as u32;
        let mask_k = (1_u64 << ku) - 1;
        let mut filled = Box::new([u8::MAX; CELLS]);
        let mut any_partial = false;
        let mut last_chunk: Option<([i64; 3], Option<&VoxelChunk>)> = None;
        let mut last_slot: (Option<u16>, u8) = (None, 0);
        let mut counts: Vec<(u8, u32)> = Vec::new();
        let mut has_above = self.has_voxels();

        #[derive(Clone, Copy, Default)]
        struct PooledColumn {
            present: bool,
            top: i32,
            kind: u8,
            frac: u8,
            cover: u8,
        }

        // Pre-pool the k×k underlying session tiles into the 16×16 fire-chunk
        // columns once when any session tile overlaps this fire chunk.
        let has_any_tile = (0..ki).any(|tz| {
            (0..ki).any(|tx| self.tiles.contains_key(&[at[0] * ki + tx, at[2] * ki + tz]))
        });
        let pooled_tiles: Option<[PooledColumn; SIDE * SIDE]> = has_any_tile.then(|| {
            let mut cols = [PooledColumn::default(); SIDE * SIDE];
            let mut slot_counts: Vec<(u8, u32)> = Vec::new();
            let mut cover_counts: Vec<(u8, u32)> = Vec::new();
            for (column, entry) in cols.iter_mut().enumerate() {
                let (cx, cz) = (column % SIDE, column / SIDE);
                let tile_at = [
                    at[0] * ki + ((cx * ku) / SIDE) as i32,
                    at[2] * ki + ((cz * ku) / SIDE) as i32,
                ];
                let Some(tile) = self.tiles.get(&tile_at) else {
                    continue;
                };
                let (lx0, lz0) = ((cx * ku) % SIDE, (cz * ku) % SIDE);
                let mut highest = f32::NEG_INFINITY;
                let mut plain_cover = false;
                slot_counts.clear();
                cover_counts.clear();
                for dz in 0..ku {
                    for dx in 0..ku {
                        let sub = lx0 + dx + SIDE * (lz0 + dz);
                        highest = highest.max(tile.heights[sub]);
                        let slot = tile.slots[sub];
                        let kind = kinds.known(slot);
                        if kind != PLAIN {
                            if let Some((_, count)) =
                                slot_counts.iter_mut().find(|(of, _)| *of == kind)
                            {
                                *count += 1;
                            } else {
                                slot_counts.push((kind, 1));
                            }
                        }
                        if let Some(cover_slot) = tile.covers[sub] {
                            let ckind = kinds.known(cover_slot);
                            if ckind == PLAIN {
                                plain_cover = true;
                            } else if let Some((_, count)) =
                                cover_counts.iter_mut().find(|(of, _)| *of == ckind)
                            {
                                *count += 1;
                            } else {
                                cover_counts.push((ckind, 1));
                            }
                        }
                    }
                }
                let (ground_kind, ground_frac) = if let Some((kind, _)) = slot_counts
                    .iter()
                    .copied()
                    .max_by_key(|(kind, count)| (*count, u8::MAX - kind))
                {
                    let acts_cols: u32 = slot_counts.iter().map(|(_, count)| *count).sum();
                    let frac = ((acts_cols * 255).div_ceil(whole_cols) as u8).max(1);
                    (kind, frac)
                } else {
                    (PLAIN, u8::MAX)
                };
                let cover_kind = cover_counts
                    .iter()
                    .copied()
                    .max_by_key(|(kind, count)| (*count, u8::MAX - kind))
                    .map_or(if plain_cover { PLAIN } else { 0 }, |(kind, _)| kind);
                *entry = PooledColumn {
                    present: true,
                    top: top_of(highest),
                    kind: ground_kind,
                    frac: ground_frac,
                    cover: cover_kind,
                };
            }
            cols
        });

        for index in 0..CELLS {
            let cell = cell_of(at, index);
            let column = index % SIDE + SIDE * (index / (SIDE * SIDE));
            let low = cell.map(|along| i64::from(along) * k);
            let lowest = low.map(|along| along.div_euclid(self.chunk) * self.chunk);
            let chunk = match last_chunk {
                Some((cached, chunk)) if cached == lowest => chunk,
                _ => (self.chunks.get(&lowest)).and_then(|chunk| chunk.as_deref()),
            };
            last_chunk = Some((lowest, chunk));
            let mut pooled: Option<(u8, u8)> = None;
            if let Some(chunk) = chunk {
                let [lx, ly, lz] = [0, 1, 2].map(|axis| (low[axis] - lowest[axis]) as usize);
                let rows = chunk.solid_rows();
                let mut any_solid = false;
                'probe: for dz in 0..ku {
                    for dy in 0..ku {
                        if ((rows.row(ly + dy, lz + dz) >> lx) & mask_k) != 0 {
                            any_solid = true;
                            break 'probe;
                        }
                    }
                }
                if any_solid {
                    counts.clear();
                    let mut plain_any = false;
                    for dz in 0..ku {
                        for dy in 0..ku {
                            let bits = (rows.row(ly + dy, lz + dz) >> lx) & mask_k;
                            if bits == 0 {
                                continue;
                            }
                            let row = chunk.row((ly + dy) as u32, (lz + dz) as u32);
                            for dx in 0..ku {
                                if (bits >> dx) & 1 == 0 {
                                    continue;
                                }
                                let Some(slot) = row.at(lx + dx).material().map(|s| s.raw()) else {
                                    continue;
                                };
                                let kind = if last_slot.0 == Some(slot) {
                                    last_slot.1
                                } else {
                                    let kind = kinds.known(slot);
                                    last_slot = (Some(slot), kind);
                                    kind
                                };
                                if kind == PLAIN {
                                    plain_any = true;
                                } else if let Some((_, count)) =
                                    counts.iter_mut().find(|(of, _)| *of == kind)
                                {
                                    *count += 1;
                                } else {
                                    counts.push((kind, 1));
                                }
                            }
                        }
                    }
                    let most = counts
                        .iter()
                        .copied()
                        .max_by_key(|(kind, count)| (*count, u8::MAX - kind));
                    if let Some((kind, _)) = most {
                        let acts_total: u32 = counts.iter().map(|(_, count)| *count).sum();
                        let frac = ((acts_total * 255).div_ceil(whole) as u8).max(1);
                        pooled = Some((kind, frac));
                    } else if plain_any {
                        pooled = Some((PLAIN, u8::MAX));
                    }
                }
            }
            if let Some((kind, frac)) = pooled {
                ground.kinds[index] = kind;
                filled[index] = frac;
                any_partial |= frac < u8::MAX;
            } else if let Some(cols) = &pooled_tiles {
                let col = cols[column];
                if col.present && cell[1] <= col.top {
                    ground.kinds[index] = col.kind;
                    filled[index] = col.frac;
                    any_partial |= col.frac < u8::MAX;
                    if cell[1] == col.top
                        && col.cover != 0
                        && !has_above([cell[0], cell[1] + 1, cell[2]])
                    {
                        covers[index] = col.cover;
                    }
                }
            }
        }
        if covers.iter().any(|kind| *kind != 0) {
            ground.covers = Some(covers);
        }
        if any_partial {
            ground.filled = Some(filled);
        }
        ground
    }

    /// Lets go of session chunks that lie neither in nor over any of the fire's
    /// `known`.
    pub(super) fn keep(&mut self, known: &BTreeSet<Cell>) {
        let (side, coarsen, under) = (self.chunk, self.coarsen, Under::new(known));
        self.chunks
            .retain(|lowest, _| under.meets(*lowest, side, coarsen));
        self.tops.retain(|[x, z], tops| {
            tops.retain(|y, _| under.meets([*x, *y, *z], side, coarsen));
            !tops.is_empty()
        });
    }
}

/// The highest cell of ground this high, in cells: those whose middles are
/// under it are of it.
fn top_of(height: f32) -> i32 {
    (height - 0.5).ceil() as i32 - 1
}

/// The highest solid voxel of each column of a chunk whose lowest is at
/// `lowest`, if it has any.
fn tops(chunk: &VoxelChunk, lowest: i64) -> Option<Vec<i64>> {
    let [wide, high, deep] = chunk.dims().to_array();
    let mut tops = vec![i64::MIN; (wide * deep) as usize];
    for z in 0..deep {
        let row = &mut tops[(wide * z) as usize..][..wide as usize];
        for y in 0..high {
            for (top, voxel) in row.iter_mut().zip(chunk.row(y, z).iter()) {
                if voxel.is_solid() {
                    *top = lowest + i64::from(y);
                }
            }
        }
    }
    tops.iter().any(|top| *top != i64::MIN).then_some(tops)
}

/// Where the fire's chunks begin, by their columns: ground and what is over
/// it matters from there up.
pub(super) struct Under(BTreeMap<[i32; 2], i32>);

impl Under {
    pub(super) fn new<'a>(chunks: impl IntoIterator<Item = &'a Cell>) -> Self {
        let mut lowest = BTreeMap::new();
        for [x, y, z] in chunks {
            let least = lowest.entry([*x, *z]).or_insert(*y);
            *least = (*least).min(*y);
        }
        Self(lowest)
    }

    /// Whether a chunk of a session, `side` voxels along each axis, has cells
    /// in any of the fire's chunks or over one.
    pub(super) fn meets(&self, lowest: [i64; 3], side: i64, coarsen: u32) -> bool {
        let [xs, ys, zs] = spans(lowest, side, coarsen);
        xs.into_iter().any(|x| {
            zs.clone()
                .any(|z| self.0.get(&[x, z]).is_some_and(|y| *y <= *ys.end()))
        })
    }

    /// The lowest voxel of the fire's in each column of a session's chunks, by
    /// where those stand.
    pub(super) fn columns(&self, side: i64, coarsen: u32) -> BTreeMap<[i64; 2], i64> {
        let own = SIDE as i64 * i64::from(coarsen);
        let mut columns = BTreeMap::new();
        for ([x, z], y) in &self.0 {
            let first = [*x, *z].map(|along| i64::from(along) * own);
            let chunks = |from: i64| from.div_euclid(side)..=(from + own - 1).div_euclid(side);
            for x in chunks(first[0]) {
                for z in chunks(first[1]) {
                    let y = i64::from(*y) * own;
                    let least = columns.entry([x * side, z * side]).or_insert(y);
                    *least = y.min(*least);
                }
            }
        }
        columns
    }
}

/// The fire's chunks along each axis that a session's chunk has cells in.
pub(super) fn spans(lowest: [i64; 3], side: i64, coarsen: u32) -> [RangeInclusive<i32>; 3] {
    let span = SIDE as i64 * i64::from(coarsen);
    lowest.map(|along| {
        let of = |voxel: i64| voxel.div_euclid(span) as i32;
        of(along)..=of(along + side - 1)
    })
}
