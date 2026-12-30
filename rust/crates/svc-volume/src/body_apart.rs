//! Bodies that come apart where no cell is lost: brittle matter in shards, and
//! glued parts at their joints.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use core_space::{ChunkDims, LocalVoxelCoord, VoxelCoord};
use core_voxel::VoxelMaterialId;

use crate::body::VoxelBody;
use crate::body_cut::{Stamp, VoxelBodyBatch, VoxelPieces};
use crate::body_pieces::Found;

/// A brittle material: what is near a brush comes apart in shards.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoxelShatter {
    pub slot: u16,
    /// How wide a shard is, in metres.
    pub shard: f64,
    /// How far beyond a brush's shape the cracks run, in metres.
    pub reach: f64,
}

/// A blow that a body's glue has to stand.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoxelJolt {
    /// In the body's frame, in metres.
    pub center: [f64; 3],
    /// A joint whose glue is weaker gives way where it lands.
    pub strength: f32,
    /// How many metres away nothing of it is left. It weakens evenly to there.
    pub reach: f64,
}

/// The parts something was glued together from, for a body of its cells and the
/// pieces of that. They go by the addresses of the cells' pictures
/// ([`VoxelBody::texture_origin`]), which a piece's cells keep.
#[derive(Debug, Clone, PartialEq)]
pub struct GluedParts {
    dims: ChunkDims,
    origin: VoxelCoord,
    /// Which part each cell of the grid is of, X-fastest.
    parts: Vec<u8>,
    /// How strongly each part is held to those it touches; the weaker of two
    /// decides.
    glues: Vec<f32>,
}

impl GluedParts {
    /// The parts of a grid of `dims` whose first cell is at `origin`: one of
    /// `glues` for each cell, X-fastest.
    pub fn new(dims: ChunkDims, origin: VoxelCoord, parts: Vec<u8>, glues: Vec<f32>) -> Self {
        assert_eq!(parts.len() as u64, dims.volume(), "a part for every cell");
        assert!(parts.iter().all(|&part| usize::from(part) < glues.len()));
        Self {
            dims,
            origin,
            parts,
            glues,
        }
    }

    /// The part of the cell at an address.
    fn at(&self, address: [i64; 3]) -> Option<u8> {
        let origin = self.origin.to_array();
        let dims = self.dims.to_array();
        let mut index = 0;
        for axis in (0..3).rev() {
            let at = u32::try_from(address[axis] - origin[axis]).ok()?;
            if at >= dims[axis] {
                return None;
            }
            index = index * dims[axis] as usize + at as usize;
        }
        self.parts.get(index).copied()
    }

    /// The glue that gives way first.
    pub fn weakest(&self) -> f32 {
        self.glues.iter().copied().fold(f32::INFINITY, f32::min)
    }

    fn glue(&self, one: u8, other: u8) -> f32 {
        self.glues[usize::from(one)].min(self.glues[usize::from(other)])
    }
}

/// Two parts that touch, the lower first.
type Joint = (u8, u8);

/// Where a batch has a body come apart.
pub(crate) struct Apart<'a> {
    body: &'a VoxelBody,
    /// By cell, X-fastest: which shard it is in, or 0. None when nothing
    /// shatters.
    shards: Vec<u32>,
    /// A piece of fewer cells stays with the shard it touches most.
    sliver: u32,
    parts: Option<Arc<GluedParts>>,
    /// The joints that give way.
    broken: BTreeSet<Joint>,
}

impl<'a> Apart<'a> {
    /// `None` when all that is not `taken` holds together as before.
    pub fn of(
        body: &'a VoxelBody,
        batch: &VoxelBodyBatch<'_>,
        stamps: &[Stamp],
        taken: &[u64],
    ) -> Option<Self> {
        let mut apart = Self {
            body,
            shards: Vec::new(),
            sliver: 0,
            parts: body.parts().cloned(),
            broken: BTreeSet::new(),
        };
        for shatter in batch.shatters {
            apart.shatter(shatter, stamps, taken);
        }
        // Cracks lose nothing: what would be rubble stays with a shard too.
        if let (true, VoxelPieces::Split { rubble_below }) = (apart.sliver > 0, batch.pieces) {
            apart.sliver = apart.sliver.max(rubble_below);
        }
        if !batch.jolts.is_empty() {
            apart.jolt(batch.jolts, taken);
        }
        (!apart.shards.is_empty() || !apart.broken.is_empty()).then_some(apart)
    }

    fn index(&self, cell: LocalVoxelCoord) -> usize {
        let [x, y, _] = self.body.dims().to_array();
        (cell.x + x * (cell.y + y * cell.z)) as usize
    }

    fn address(&self, cell: LocalVoxelCoord) -> [i64; 3] {
        let (origin, cell) = (self.body.texture_origin().to_array(), cell.to_array());
        std::array::from_fn(|axis| origin[axis] + i64::from(cell[axis]))
    }

    fn shatter(&mut self, shatter: &VoxelShatter, stamps: &[Stamp], taken: &[u64]) {
        let (body, solid) = (self.body, self.body.solid());
        let width = (shatter.shard / body.cell_size()).max(2.0);
        let mut seeds = Seeds::new(width, body.grain());
        let mut numbers = HashMap::new();
        // Shards of another material are others.
        let first = self.shards.iter().copied().max().unwrap_or(0) + 1;
        let reach = shatter.reach / body.cell_size();
        let breaks = |cell| {
            let slot = body.value(cell).material().map(VoxelMaterialId::raw);
            let (word, bit) = solid.at(cell);
            let stays = taken[word] & bit != 0 || body.protected().contains(cell);
            slot == Some(shatter.slot) && !stays
        };
        let mut inner = Vec::new();
        for stamp in stamps {
            stamp.cells(solid, reach, |cell| {
                if breaks(cell) {
                    let seed = seeds.nearest(self.address(cell));
                    let next = first + numbers.len() as u32;
                    let number = *numbers.entry(seed).or_insert(next);
                    inner.push((cell, number));
                }
            });
        }
        if numbers.is_empty() {
            return;
        }
        self.sliver = self.sliver.max((0.5 * width * width) as u32);
        if self.shards.is_empty() {
            self.shards = vec![0; body.dims().volume() as usize];
        }
        for (cell, number) in inner {
            let index = self.index(cell);
            self.shards[index] = number;
        }
        // A shard that is reached is broken out whole; cells already stamped
        // in the inner pass skip a second 27-Voronoi lookup.
        for stamp in stamps {
            stamp.cells(solid, reach + 2.0 * width, |cell| {
                let index = self.index(cell);
                if self.shards[index] >= first || !breaks(cell) {
                    return;
                }
                if let Some(&number) = numbers.get(&seeds.nearest(self.address(cell))) {
                    self.shards[index] = number;
                }
            });
        }
    }

    fn jolt(&mut self, jolts: &[VoxelJolt], taken: &[u64]) {
        let Some(parts) = self.parts.clone() else {
            return;
        };
        let (body, solid) = (self.body, self.body.solid());
        let there = |cell| {
            let (word, bit) = solid.at(cell);
            taken[word] & bit == 0
        };
        let mut strongest = BTreeMap::<Joint, f32>::new();
        for cell in solid.iter().filter(|&cell| there(cell)) {
            for axis in 0..3 {
                let Some(beside) = next(cell, axis) else {
                    continue;
                };
                if !solid.contains(beside) || !there(beside) {
                    continue;
                }
                let Some(joint) = self.joint(&parts, cell, beside) else {
                    continue;
                };
                let mut at = body.cell_center(cell);
                at[axis] += 0.5 * body.cell_size();
                let felt = jolts.iter().map(|jolt| {
                    let apart: f64 = (0..3)
                        .map(|axis| (at[axis] - jolt.center[axis]).powi(2))
                        .sum();
                    jolt.strength * (1.0 - apart.sqrt() / jolt.reach).max(0.0) as f32
                });
                let felt = felt.fold(0.0, f32::max);
                let strongest = strongest.entry(joint).or_default();
                *strongest = strongest.max(felt);
            }
        }
        let gives = |((one, other), felt): (Joint, f32)| {
            (felt > parts.glue(one, other)).then_some((one, other))
        };
        self.broken = strongest.into_iter().filter_map(gives).collect();
    }

    /// The joint between two cells that touch, if they are of two parts.
    fn joint(
        &self,
        parts: &GluedParts,
        cell: LocalVoxelCoord,
        beside: LocalVoxelCoord,
    ) -> Option<Joint> {
        let [one, other] = [cell, beside].map(|cell| parts.at(self.address(cell)));
        let (one, other) = one.zip(other)?;
        (one != other).then_some((one.min(other), one.max(other)))
    }

    fn shard(&self, cell: LocalVoxelCoord) -> u32 {
        self.shards.get(self.index(cell)).copied().unwrap_or(0)
    }

    fn is_glued(&self, cell: LocalVoxelCoord, beside: LocalVoxelCoord) -> bool {
        let parts = self.parts.as_ref().filter(|_| !self.broken.is_empty());
        let joint = parts.and_then(|parts| self.joint(parts, cell, beside));
        joint.is_none_or(|joint| !self.broken.contains(&joint))
    }

    /// The pieces the cells that are not `taken` are in now, in the order of
    /// their first cells.
    pub fn pieces(&self, taken: &[u64]) -> Vec<(Found, Vec<LocalVoxelCoord>)> {
        let (solid, support) = (self.body.solid(), self.body.support());
        let [dx, dy, dz] = self.body.dims().to_array();
        let (has_shards, has_breaks) = (!self.shards.is_empty(), !self.broken.is_empty());
        let shards = self.shards.as_slice();
        let shard_at = |cell: LocalVoxelCoord| {
            if has_shards {
                shards[(cell.x + dx * (cell.y + dy * cell.z)) as usize]
            } else {
                0
            }
        };
        let mut left: Vec<u64> = (solid.words().iter().zip(taken))
            .map(|(solid, taken)| solid & !taken)
            .collect();
        let mut pieces = Vec::new();
        for word in 0..left.len() {
            while left[word] != 0 {
                let bit = left[word] & left[word].wrapping_neg();
                left[word] &= !bit;
                let mut cells: Vec<_> = solid.cells_of(word, bit).collect();
                let mut at = 0;
                while let Some(&cell) = cells.get(at) {
                    at += 1;
                    let own_shard = shard_at(cell);
                    let [x, y, z] = cell.to_array();
                    let neighbors = [
                        (x + 1 < dx).then(|| LocalVoxelCoord::new(x + 1, y, z)),
                        (x > 0).then(|| LocalVoxelCoord::new(x - 1, y, z)),
                        (y + 1 < dy).then(|| LocalVoxelCoord::new(x, y + 1, z)),
                        (y > 0).then(|| LocalVoxelCoord::new(x, y - 1, z)),
                        (z + 1 < dz).then(|| LocalVoxelCoord::new(x, y, z + 1)),
                        (z > 0).then(|| LocalVoxelCoord::new(x, y, z - 1)),
                    ];
                    for beside in neighbors.into_iter().flatten() {
                        let (word, bit) = solid.at(beside);
                        if left[word] & bit == 0 {
                            continue;
                        }
                        if (!has_shards || own_shard == shard_at(beside))
                            && (!has_breaks || self.is_glued(cell, beside))
                        {
                            left[word] &= !bit;
                            cells.push(beside);
                        }
                    }
                }
                pieces.push(cells);
            }
        }
        if self.sliver > 0 {
            self.keep_slivers(&mut pieces);
        }
        let found = |cells: Vec<LocalVoxelCoord>| {
            let found = Found {
                count: cells.len() as u32,
                supported: cells.iter().any(|&cell| support.contains(cell)),
            };
            (found, cells)
        };
        pieces.into_iter().map(found).collect()
    }

    /// Puts what is too small for a shard with the one it touches most, the
    /// smallest first.
    fn keep_slivers(&self, pieces: &mut Vec<Vec<LocalVoxelCoord>>) {
        let mut within = vec![usize::MAX; self.shards.len()];
        for (piece, cells) in pieces.iter().enumerate() {
            for &cell in cells {
                within[self.index(cell)] = piece;
            }
        }
        let small = |cells: &[LocalVoxelCoord]| (cells.len() as u32) < self.sliver;
        let mut slivers: Vec<_> = (0..pieces.len())
            .filter(|&piece| small(&pieces[piece]) && self.shard(pieces[piece][0]) != 0)
            .collect();
        slivers.sort_by_key(|&piece| pieces[piece].len());
        for piece in slivers {
            // Others may have come to it since.
            if !small(&pieces[piece]) {
                continue;
            }
            let mut touched = BTreeMap::new();
            for &cell in &pieces[piece] {
                for axis in 0..3 {
                    for beside in [next(cell, axis), before(cell, axis)] {
                        let solid = beside.filter(|&beside| self.body.solid().contains(beside));
                        let Some(beside) = solid else {
                            continue;
                        };
                        let other = within[self.index(beside)];
                        if other != usize::MAX
                            && other != piece
                            && self.shard(beside) != 0
                            && self.is_glued(cell, beside)
                        {
                            *touched.entry(other).or_insert(0) += 1;
                        }
                    }
                }
            }
            let most = touched
                .into_iter()
                .max_by_key(|&(other, touching)| (touching, std::cmp::Reverse(other)));
            if let Some((most, _)) = most {
                let cells = std::mem::take(&mut pieces[piece]);
                for &cell in &cells {
                    within[self.index(cell)] = most;
                }
                pieces[most].extend(cells);
            }
        }
        pieces.retain(|cells| !cells.is_empty());
    }
}

fn next(cell: LocalVoxelCoord, axis: usize) -> Option<LocalVoxelCoord> {
    let mut at = cell.to_array();
    at[axis] = at[axis].checked_add(1)?;
    Some(LocalVoxelCoord::new(at[0], at[1], at[2]))
}

fn before(cell: LocalVoxelCoord, axis: usize) -> Option<LocalVoxelCoord> {
    let mut at = cell.to_array();
    at[axis] = at[axis].checked_sub(1)?;
    Some(LocalVoxelCoord::new(at[0], at[1], at[2]))
}

/// The middles of shards: one in each cube of a grid as wide as a shard, at a
/// chance place in it. Caches the 27 neighbour seed positions for the most
/// recently queried `home` cube so adjacent cells reuse them without hashing.
struct Seeds {
    width: f64,
    inv_width: f64,
    grain: u64,
    cached_home: Option<[i64; 3]>,
    cached: [([f64; 3], [i64; 3]); 27],
}

impl Seeds {
    fn new(width: f64, grain: u64) -> Self {
        Self {
            width,
            inv_width: 1.0 / width,
            grain,
            cached_home: None,
            cached: [([0.0; 3], [0; 3]); 27],
        }
    }

    fn middle(&self, cube: [i64; 3]) -> [f64; 3] {
        let mut mixed = self.grain;
        for at in cube {
            mixed = (mixed ^ at as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            mixed ^= mixed >> 29;
        }
        std::array::from_fn(|axis| {
            mixed = mixed.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut chance = mixed;
            chance = (chance ^ (chance >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            chance = (chance ^ (chance >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            let chance = ((chance ^ (chance >> 31)) >> 11) as f64 / (1_u64 << 53) as f64;
            (cube[axis] as f64 + chance) * self.width
        })
    }

    /// The cube whose shard the cell at an address is in.
    fn nearest(&mut self, address: [i64; 3]) -> [i64; 3] {
        let at = address.map(|at| at as f64 + 0.5);
        let home = at.map(|at| (at * self.inv_width).floor() as i64);
        if self.cached_home != Some(home) {
            for near in 0..27_i64 {
                let cube = [
                    home[0] + near % 3 - 1,
                    home[1] + near / 3 % 3 - 1,
                    home[2] + near / 9 - 1,
                ];
                self.cached[near as usize] = (self.middle(cube), cube);
            }
            self.cached_home = Some(home);
        }
        let mut best_dist = f64::INFINITY;
        let mut best_cube = home;
        for &(middle, cube) in &self.cached {
            let dx = middle[0] - at[0];
            let dx2 = dx * dx;
            if dx2 >= best_dist {
                continue;
            }
            let dy = middle[1] - at[1];
            let dxy2 = dx2 + dy * dy;
            if dxy2 >= best_dist {
                continue;
            }
            let dz = middle[2] - at[2];
            let dist = dxy2 + dz * dz;
            if dist < best_dist {
                best_dist = dist;
                best_cube = cube;
            }
        }
        best_cube
    }
}
