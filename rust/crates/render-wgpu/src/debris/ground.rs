//! Which cells are solid near the debris (`debris.wgsl` `solid`): bricks of
//! [`DEBRIS_BRICK_EDGE`] cells an edge, a bit a cell, found by their places in
//! a hashed table that is made on the processor.

use std::collections::{BTreeMap, HashMap};

use glam::{Quat, Vec3};
use render_presentation::{DebrisGround, DebrisPose, DEBRIS_BRICK_EDGE, DEBRIS_BRICK_WORDS};

/// The most bricks with cells of their own, and grids.
pub(super) const MOST_BRICKS: u32 = 4096;
pub(super) const MOST_GRIDS: usize = 64;
/// The most places the table has, and how many on from its own a brick may be
/// (`debris.wgsl` `PROBES`).
pub(super) const MOST_PLACES: usize = 1 << 14;
const LEAST_PLACES: usize = 1 << 8;
const PROBES: u32 = 16;
/// `debris.wgsl`: a place of the table that has a brick, where its grid's
/// number is, and that all of it is solid.
const KNOWN: u32 = 1 << 31;
const GRID_AT: u32 = 24;
const SOLID_WHOLE: u32 = 1 << 23;

pub(super) const GRID_FLOATS: usize = 5 * 4;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Held {
    Solid,
    /// Its place among the bricks with cells of their own.
    Cells(u32),
}

pub(super) struct Grid {
    pub pose: DebrisPose,
    pub cell_size: f32,
    pub bricks: HashMap<[i32; 3], Held>,
}

/// The grids' bricks, and what of them the card has not been told.
#[derive(Default)]
pub(super) struct Ground {
    pub grids: BTreeMap<u64, Grid>,
    /// The cells of the bricks that have some, by their places, as the card
    /// holds them.
    pub cells: Vec<u32>,
    free: Vec<u32>,
    /// The places in `cells` written since the last upload.
    pub written: Vec<u32>,
    /// The bricks there are changed, or where their grids stand.
    pub regrouped: bool,
    pub moved: bool,
}

/// `debris.wgsl` `brick_at`.
pub(super) fn hash(grid: u32, [x, y, z]: [i32; 3]) -> u32 {
    let place = (x as u32).wrapping_mul(73_856_093)
        ^ (y as u32).wrapping_mul(19_349_663)
        ^ (z as u32).wrapping_mul(83_492_791)
        ^ grid.wrapping_mul(2_654_435_769);
    place ^ (place >> 15)
}

impl Ground {
    /// Take in what `told` says of its grid.
    pub fn tell(&mut self, told: &DebrisGround) {
        if !self.grids.contains_key(&told.grid) && self.grids.len() >= MOST_GRIDS {
            return;
        }
        let grid = self.grids.entry(told.grid).or_insert_with(|| Grid {
            pose: told.pose,
            cell_size: told.cell_size,
            bricks: HashMap::new(),
        });
        (grid.pose, grid.cell_size) = (told.pose, told.cell_size);
        self.moved = true;
        self.regrouped |= !told.bricks.is_empty();
        let mut cells = told.cells.as_chunks::<DEBRIS_BRICK_WORDS>().0.iter();
        for &[x, y, z, kind] in &told.bricks {
            let at = [x, y, z].map(|place| place as i32);
            let had = match grid.bricks.get(&at) {
                Some(Held::Cells(place)) => Some(*place),
                _ => None,
            };
            if kind == DebrisGround::CELLS {
                let Some(words) = cells.next() else { break };
                let place = had.or_else(|| self.free.pop()).unwrap_or_else(|| {
                    self.cells.resize(self.cells.len() + DEBRIS_BRICK_WORDS, 0);
                    (self.cells.len() / DEBRIS_BRICK_WORDS) as u32 - 1
                });
                if place >= MOST_BRICKS {
                    // What flies there goes through it.
                    self.cells
                        .truncate(MOST_BRICKS as usize * DEBRIS_BRICK_WORDS);
                    continue;
                }
                self.cells[place as usize * DEBRIS_BRICK_WORDS..][..DEBRIS_BRICK_WORDS]
                    .copy_from_slice(words);
                self.written.push(place);
                grid.bricks.insert(at, Held::Cells(place));
                continue;
            }
            self.free.extend(had);
            if kind == DebrisGround::SOLID {
                grid.bricks.insert(at, Held::Solid);
            } else {
                grid.bricks.remove(&at);
            }
        }
    }

    pub fn drop_grid(&mut self, grid: u64) {
        if let Some(gone) = self.grids.remove(&grid) {
            let places = gone.bricks.into_values().filter_map(|held| match held {
                Held::Cells(place) => Some(place),
                Held::Solid => None,
            });
            self.free.extend(places);
            (self.regrouped, self.moved) = (true, true);
        }
    }

    pub fn shift(&mut self, offset: Vec3) {
        for grid in self.grids.values_mut() {
            grid.pose.position = (Vec3::from(grid.pose.position) + offset).to_array();
        }
        self.moved |= !self.grids.is_empty();
    }

    /// The table the bricks are found by, a power of two of places.
    pub fn table(&self) -> Vec<[u32; 4]> {
        let count: usize = self.grids.values().map(|grid| grid.bricks.len()).sum();
        let places = (count * 2)
            .next_power_of_two()
            .clamp(LEAST_PLACES, MOST_PLACES);
        let mut table = vec![[0; 4]; places];
        let mask = places as u32 - 1;
        for (number, grid) in (0u32..).zip(self.grids.values()) {
            for (&brick, held) in &grid.bricks {
                let holds = match held {
                    Held::Solid => SOLID_WHOLE,
                    Held::Cells(place) => place + 1,
                };
                let first = hash(number, brick);
                let free = (0..PROBES)
                    .map(|probe| (first.wrapping_add(probe) & mask) as usize)
                    .find(|&place| table[place][3] == 0);
                // Without one, what flies there goes through it.
                if let Some(place) = free {
                    let [x, y, z] = brick.map(|along| along as u32);
                    table[place] = [x, y, z, KNOWN | number << GRID_AT | holds];
                }
            }
        }
        table
    }

    /// The grids' rows (`debris.wgsl` `Grid`).
    pub fn rows(&self) -> Vec<f32> {
        let mut rows = Vec::with_capacity(self.grids.len() * GRID_FLOATS);
        for grid in self.grids.values() {
            let turn = Quat::from_array(grid.pose.rotation);
            let origin = Vec3::from(grid.pose.position);
            for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
                let along = turn * axis / grid.cell_size;
                rows.extend(along.extend(-along.dot(origin)).to_array());
            }
            let edge = DEBRIS_BRICK_EDGE as f32;
            let (low, high) = grid.bricks.keys().fold(
                (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
                |(low, high), brick| {
                    let at = Vec3::from(brick.map(|along| along as f32)) * edge;
                    (low.min(at), high.max(at + edge))
                },
            );
            rows.extend(low.extend(0.0).to_array());
            rows.extend(high.extend(grid.cell_size).to_array());
        }
        rows
    }
}
