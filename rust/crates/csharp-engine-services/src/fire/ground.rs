//! What a fire stands on: the session's voxels, and the tiles of open ground a
//! product gave, read into the cells and kinds [`flow_fire`] knows.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use csharp_engine_abi::{NativeFireMatter, NativeFireRemains};
use flow_fire::{cell_of, Cell, Ground, Matter, Remains, CELLS, SIDE};
use svc_volume::VoxelChunk;

/// The kind of what never burns, whatever its slot.
const PLAIN: u8 = 1;

/// 16 by 16 columns of open ground, x first, then z.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Tile {
    /// In cells.
    pub(super) heights: Vec<f32>,
    pub(super) slots: Vec<u16>,
    pub(super) covers: Vec<Option<u16>>,
}

/// The material slots a fire tells apart, each with its kind.
#[derive(Debug, Default)]
pub(super) struct Kinds {
    /// The slot of kind [`PLAIN`] + 1, and on.
    slots: Vec<u16>,
}

impl Kinds {
    /// The kind of a slot; plain for one nobody said anything of.
    fn known(&self, slot: u16) -> u8 {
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
        }
    }
}

/// The ground as the session and the product last had it, near the fire.
#[derive(Debug, Default)]
pub(super) struct Land {
    /// Voxels along a side of the session's chunks.
    pub(super) chunk: i64,
    /// By their lowest voxels.
    pub(super) chunks: BTreeMap<[i64; 3], Option<Arc<VoxelChunk>>>,
    pub(super) tiles: BTreeMap<[i32; 2], Arc<Tile>>,
}

impl Land {
    /// The slot of the voxel at a cell, if there is one.
    pub(super) fn voxel(&self, cell: Cell) -> Option<u16> {
        let at = cell.map(i64::from);
        let lowest = at.map(|along| along.div_euclid(self.chunk) * self.chunk);
        let chunk = self.chunks.get(&lowest)?.as_deref()?;
        let [x, y, z] = [0, 1, 2].map(|axis| (at[axis] - lowest[axis]) as u32);
        Some(chunk.row(y, z).at(x as usize).material()?.raw())
    }

    /// How high open ground is in a column, in cells.
    pub(super) fn height(&self, x: i32, z: i32) -> Option<f32> {
        let side = SIDE as i32;
        let tile = self
            .tiles
            .get(&[x, z].map(|along| along.div_euclid(side)))?;
        Some(tile.heights[(x.rem_euclid(side) + side * z.rem_euclid(side)) as usize])
    }

    /// Reads a chunk of the fire's.
    pub(super) fn ground(&self, at: Cell, kinds: &Kinds) -> Ground {
        let mut ground = Ground::air();
        let mut covers = Ground::air().kinds;
        let tile = self.tiles.get(&[at[0], at[2]]);
        // The last material looked up: they come in runs.
        let mut last = (None, 0);
        for index in 0..CELLS {
            let cell = cell_of(at, index);
            let column = index % SIDE + SIDE * (index / (SIDE * SIDE));
            // The cells whose middles are under the ground are of it.
            let top = tile.map(|tile| (tile.heights[column] - 0.5).ceil() as i32 - 1);
            let voxel = self.voxel(cell);
            let slot =
                voxel.or_else(|| tile.filter(|_| Some(cell[1]) <= top)?.slots[column].into());
            if slot != last.0 {
                last = (slot, slot.map_or(0, |slot| kinds.known(slot)));
            }
            ground.kinds[index] = last.1;
            let bare = || self.voxel([cell[0], cell[1] + 1, cell[2]]).is_none();
            if let (Some(tile), None, true) = (tile, voxel, Some(cell[1]) == top) {
                if let Some(cover) = tile.covers[column].filter(|_| bare()) {
                    covers[index] = kinds.known(cover);
                }
            }
        }
        if covers.iter().any(|kind| *kind != 0) {
            ground.covers = Some(covers);
        }
        ground
    }

    /// Lets go of session chunks that none of the fire's `known` lies in.
    pub(super) fn keep(&mut self, known: &BTreeSet<Cell>) {
        let chunk = self.chunk;
        self.chunks.retain(|lowest, _| meets(*lowest, chunk, known));
    }
}

/// Whether a chunk of a session, `side` voxels along each axis, has cells of
/// any of the fire's chunks.
pub(super) fn meets(lowest: [i64; 3], side: i64, of: &BTreeSet<Cell>) -> bool {
    let own = SIDE as i64;
    let first = lowest.map(|along| along.div_euclid(own));
    let last = lowest.map(|along| (along + side - 1).div_euclid(own));
    (first[0]..=last[0]).any(|x| {
        (first[1]..=last[1])
            .any(|y| (first[2]..=last[2]).any(|z| of.contains(&[x as i32, y as i32, z as i32])))
    })
}
