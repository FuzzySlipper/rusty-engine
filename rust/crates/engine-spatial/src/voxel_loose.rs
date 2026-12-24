//! What a cut leaves without support: the pieces of a scene beside it that
//! reach no ground any more.
//!
//! Voxels hold together by their faces, as in a body's split. The search goes
//! a row of a chunk at a time, and reads only the rows it comes to.

use std::collections::HashMap;

use core_space::{ChunkCoord, VoxelCoord, VoxelRegion};
use core_voxel::VoxelValue;
use svc_spatial::VoxelWorld;
use svc_volume::{spread, VoxelChunk};

use crate::VoxelCollisionScene;

/// Where to look for loose pieces, and what holds.
#[derive(Debug, Clone, Copy, Default)]
pub struct LooseSearch<'a> {
    /// Voxels that are gone or about to go, empty to the search whatever the
    /// scene has there. It starts from those beside them.
    pub cut: &'a [[i64; 3]],
    /// Boxes something changed in. It starts from every voxel in and beside
    /// them.
    pub cut_regions: &'a [VoxelRegion],
    /// The solid voxels of these boxes and materials hold all that reaches
    /// them.
    pub ground_regions: &'a [VoxelRegion],
    pub ground_slots: &'a [u16],
    /// The voxels of these boxes and materials are empty to the search, but
    /// for those that are ground.
    pub ignored_regions: &'a [VoxelRegion],
    pub ignored_slots: &'a [u16],
    /// What is found to have more voxels than this stands.
    pub most_voxels: Option<u64>,
}

/// One piece that nothing holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoosePiece {
    /// Its voxels among [`LooseVoxels::voxels`].
    pub first: usize,
    pub count: usize,
    /// The box about them.
    pub region: VoxelRegion,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LooseVoxels {
    /// The voxels of all the pieces, one piece after another.
    pub voxels: Vec<[i64; 3]>,
    pub pieces: Vec<LoosePiece>,
    /// How many parts beside the cut were given up at `most_voxels` and count
    /// as standing for that, whether or not they do.
    pub too_large: u32,
    /// How many voxels the search went over.
    pub visited: u64,
}

impl VoxelCollisionScene {
    /// The pieces beside a cut that nothing holds. The scene is not changed.
    pub fn find_loose(&self, search: &LooseSearch<'_>) -> LooseVoxels {
        Search::new(&self.voxel_world, search).run()
    }
}

/// Material slots as a set.
struct Slots(Vec<u64>);

impl Slots {
    fn new(slots: &[u16]) -> Self {
        let words = slots
            .iter()
            .max()
            .map_or(0, |&slot| usize::from(slot) / 64 + 1);
        let mut set = vec![0; words];
        for &slot in slots {
            set[usize::from(slot) / 64] |= 1 << (slot % 64);
        }
        Self(set)
    }

    fn holds(&self, value: VoxelValue) -> bool {
        let slot = value.material().map_or(0, |slot| slot.raw());
        self.0
            .get(usize::from(slot) / 64)
            .is_some_and(|word| word >> (slot % 64) & 1 != 0)
    }
}

/// The voxels of a chunk's row along x, a bit each.
#[derive(Clone, Copy, Default)]
struct Row {
    /// Whether the others are read yet.
    read: bool,
    solid: u64,
    ground: u64,
    cut: u64,
    seen: u64,
    /// Those seen that stand. A piece that is loose is seen whole, so what is
    /// seen and does not stand is no other piece's neighbour.
    stands: u64,
}

/// A chunk the search came to.
struct Visited<'a> {
    at: ChunkCoord,
    chunk: Option<&'a VoxelChunk>,
    /// Where each of its rows is among the search's, zero for one that it did
    /// not come to: it comes to few of a chunk's.
    rows: Vec<u32>,
    /// The chunks on its six sides, once they are asked for.
    beside: [Option<usize>; 6],
    ground: Vec<LocalBox>,
    ignored: Vec<LocalBox>,
}

/// A box in a chunk's cells, half-open.
#[derive(Clone, Copy)]
struct LocalBox {
    min: [usize; 3],
    max: [usize; 3],
}

impl LocalBox {
    /// The part of `region`, grown by `grow`, that is in the chunk.
    fn of(region: &VoxelRegion, grow: i64, origin: [i64; 3], dims: [usize; 3]) -> Option<Self> {
        let within = |at: i64, axis: usize| {
            at.saturating_sub(origin[axis]).clamp(0, dims[axis] as i64) as usize
        };
        let (min, max) = (region.min.to_array(), region.max.to_array());
        let min = std::array::from_fn(|axis| within(min[axis].saturating_sub(grow), axis));
        let max = std::array::from_fn(|axis| within(max[axis].saturating_add(grow), axis));
        (0..3)
            .all(|axis| min[axis] < max[axis])
            .then_some(Self { min, max })
    }

    fn bits(&self) -> u64 {
        u64::MAX >> (64 - (self.max[0] - self.min[0])) << self.min[0]
    }

    /// Its cells in the row at `y`, `z`.
    fn row(&self, y: usize, z: usize) -> u64 {
        let within = |axis: usize, at: usize| (self.min[axis]..self.max[axis]).contains(&at);
        if within(1, y) && within(2, z) {
            self.bits()
        } else {
            0
        }
    }
}

const DOWN: usize = 0;
const UP: usize = 1;
const EAST: usize = 2;
const WEST: usize = 3;
const SOUTH: usize = 4;
const NORTH: usize = 5;
const SIDES: [[i64; 3]; 6] = [
    [0, -1, 0],
    [0, 1, 0],
    [1, 0, 0],
    [-1, 0, 0],
    [0, 0, 1],
    [0, 0, -1],
];

struct Search<'a> {
    world: &'a VoxelWorld,
    ask: &'a LooseSearch<'a>,
    ground: Slots,
    ignored: Slots,
    dims: [usize; 3],
    chunks: Vec<Visited<'a>>,
    /// The rows it came to, after one that is none of them.
    rows: Vec<Row>,
    known: HashMap<ChunkCoord, usize>,
    /// Voxels to go on from: a chunk, a row of it and bits of that.
    ahead: Vec<(usize, usize, u64)>,
    /// The voxels of the part that is being followed.
    part: Vec<(usize, usize, u64)>,
    found: LooseVoxels,
}

impl<'a> Search<'a> {
    fn new(world: &'a VoxelWorld, ask: &'a LooseSearch<'a>) -> Self {
        Self {
            world,
            ask,
            ground: Slots::new(ask.ground_slots),
            ignored: Slots::new(ask.ignored_slots),
            dims: world
                .grid()
                .chunk_dims()
                .to_array()
                .map(|size| size as usize),
            chunks: Vec::new(),
            rows: vec![Row::default()],
            known: HashMap::new(),
            ahead: Vec::new(),
            part: Vec::new(),
            found: LooseVoxels::default(),
        }
    }

    fn run(mut self) -> LooseVoxels {
        let grid = self.world.grid();
        let mut cut: Vec<(usize, usize)> = Vec::new();
        let mut last: Option<(ChunkCoord, usize)> = None;
        for &[x, y, z] in self.ask.cut {
            let (at, local) = grid.voxel_to_chunk_local(VoxelCoord::new(x, y, z));
            let chunk = match last {
                Some((known, chunk)) if known == at => chunk,
                _ => self.visit(at),
            };
            last = Some((at, chunk));
            let row = local.y as usize + self.dims[1] * local.z as usize;
            let cells = &mut self.entry(chunk, row).cut;
            if *cells == 0 {
                cut.push((chunk, row));
            }
            *cells |= 1 << local.x;
        }
        for (chunk, row) in cut {
            let bits = self.entry(chunk, row).cut;
            self.follow_all(chunk, row, bits << 1 | bits >> 1);
            for side in 0..6 {
                if let Some((chunk, row, bits)) = self.beside(chunk, row, bits, side) {
                    self.follow_all(chunk, row, bits);
                }
            }
        }
        if !self.ask.cut_regions.is_empty() {
            for (at, _) in self.world.resident_chunks() {
                let origin = grid.chunk_origin_voxel(at).to_array();
                for region in self.ask.cut_regions {
                    let Some(part) = LocalBox::of(region, 1, origin, self.dims) else {
                        continue;
                    };
                    let chunk = self.visit(at);
                    for z in part.min[2]..part.max[2] {
                        for y in part.min[1]..part.max[1] {
                            self.follow_all(chunk, y + self.dims[1] * z, part.bits());
                        }
                    }
                }
            }
        }
        self.found
    }

    /// The chunk at `at`, resident or not.
    fn visit(&mut self, at: ChunkCoord) -> usize {
        if let Some(&chunk) = self.known.get(&at) {
            return chunk;
        }
        let chunk = self.world.get(at);
        let origin = self.world.grid().chunk_origin_voxel(at).to_array();
        let within = |regions: &[VoxelRegion]| {
            let parts = regions.iter();
            parts
                .filter_map(|region| LocalBox::of(region, 0, origin, self.dims))
                .collect()
        };
        self.chunks.push(Visited {
            at,
            chunk,
            rows: vec![0; self.dims[1] * self.dims[2]],
            beside: [None; 6],
            ground: within(self.ask.ground_regions),
            ignored: within(self.ask.ignored_regions),
        });
        self.known.insert(at, self.chunks.len() - 1);
        self.chunks.len() - 1
    }

    /// A row, read or not.
    fn entry(&mut self, chunk: usize, row: usize) -> &mut Row {
        let entry = &mut self.chunks[chunk].rows[row];
        if *entry == 0 {
            *entry = self.rows.len() as u32;
            self.rows.push(Row::default());
        }
        &mut self.rows[*entry as usize]
    }

    /// A row that is read.
    fn row(&mut self, chunk: usize, row: usize) -> &mut Row {
        if !self.entry(chunk, row).read {
            let visited = &self.chunks[chunk];
            let (y, z) = (row % self.dims[1], row / self.dims[1]);
            let (mut solid, mut ground, mut ignored) = (0, 0, 0);
            if let Some(chunk) = visited.chunk {
                let mut x = 0;
                for (value, length) in chunk.row(y as u32, z as u32).runs() {
                    if value.is_solid() {
                        let bits = u64::MAX >> (64 - length) << x;
                        solid |= bits;
                        if self.ground.holds(value) {
                            ground |= bits;
                        }
                        if self.ignored.holds(value) {
                            ignored |= bits;
                        }
                    }
                    x += length;
                }
            }
            if solid != 0 {
                for part in &visited.ground {
                    ground |= part.row(y, z);
                }
                for part in &visited.ignored {
                    ignored |= part.row(y, z);
                }
            }
            let row = self.entry(chunk, row);
            row.solid = solid & (ground | !ignored) & !row.cut;
            row.ground = ground & row.solid;
            row.read = true;
        }
        self.entry(chunk, row)
    }

    /// The places on one side of `bits` of a row; for east and west those of
    /// the next chunk alone, as the row's own are found along it.
    fn beside(
        &mut self,
        chunk: usize,
        row: usize,
        bits: u64,
        side: usize,
    ) -> Option<(usize, usize, u64)> {
        let [width, height, depth] = self.dims;
        let (y, z) = (row % height, row / height);
        let (within, row, bits) = match side {
            DOWN if y > 0 => (true, row - 1, bits),
            DOWN => (false, row + height - 1, bits),
            UP if y + 1 < height => (true, row + 1, bits),
            UP => (false, row + 1 - height, bits),
            EAST => (false, row, bits >> (width - 1) & 1),
            WEST => (false, row, (bits & 1) << (width - 1)),
            SOUTH if z + 1 < depth => (true, row + height, bits),
            SOUTH => (false, row - z * height, bits),
            NORTH if z > 0 => (true, row - height, bits),
            _ => (false, row + (depth - 1) * height, bits),
        };
        if bits == 0 {
            return None;
        }
        if within {
            return Some((chunk, row, bits));
        }
        let next = match self.chunks[chunk].beside[side] {
            Some(next) => next,
            None => {
                let at = self.chunks[chunk].at;
                let [x, y, z] = SIDES[side];
                let next = self.visit(ChunkCoord::new(at.x + x, at.y + y, at.z + z));
                self.chunks[chunk].beside[side] = Some(next);
                next
            }
        };
        self.chunks[next]
            .chunk
            .is_some()
            .then_some((next, row, bits))
    }

    /// Follow every part with a voxel at `bits` that is not known yet.
    fn follow_all(&mut self, chunk: usize, row: usize, bits: u64) {
        loop {
            let cells = *self.row(chunk, row);
            let left = cells.solid & !cells.seen & bits;
            if left == 0 {
                return;
            }
            self.follow(chunk, row, left.isolate_lowest_one());
        }
    }

    /// Follow what holds together with `bits` until it is known to stand, or
    /// to its end.
    fn follow(&mut self, chunk: usize, row: usize, bits: u64) {
        self.ahead.clear();
        self.part.clear();
        self.ahead.push((chunk, row, bits));
        let mut count = 0;
        let mut stands = false;
        'part: while let Some((chunk, row, bits)) = self.ahead.pop() {
            let cells = self.row(chunk, row);
            let reached = spread(cells.solid & !cells.seen, bits & !cells.seen);
            if reached == 0 {
                continue;
            }
            cells.seen |= reached;
            stands = cells.ground & reached != 0;
            count += u64::from(reached.count_ones());
            self.part.push((chunk, row, reached));
            if stands {
                break;
            }
            if self.ask.most_voxels.is_some_and(|most| count > most) {
                self.found.too_large += 1;
                stands = true;
                break;
            }
            // Down is looked at first: what stands is found to stand soon.
            for side in [UP, NORTH, SOUTH, WEST, EAST, DOWN] {
                let Some((chunk, row, bits)) = self.beside(chunk, row, reached, side) else {
                    continue;
                };
                let cells = *self.row(chunk, row);
                if cells.stands & bits != 0 {
                    stands = true;
                    break 'part;
                }
                let bits = cells.solid & !cells.seen & bits;
                if bits != 0 {
                    self.ahead.push((chunk, row, bits));
                }
            }
        }
        self.found.visited += count;
        if stands {
            for at in 0..self.part.len() {
                let (chunk, row, bits) = self.part[at];
                self.entry(chunk, row).stands |= bits;
            }
        } else {
            self.keep(count as usize);
        }
    }

    /// Put the part that was followed, of `count` voxels, among the loose.
    fn keep(&mut self, count: usize) {
        let grid = self.world.grid();
        let voxels = &mut self.found.voxels;
        let first = voxels.len();
        voxels.reserve(count);
        let (mut min, mut max) = ([i64::MAX; 3], [i64::MIN; 3]);
        for &(chunk, row, bits) in &self.part {
            let [x, y, z] = grid.chunk_origin_voxel(self.chunks[chunk].at).to_array();
            let y = y + (row % self.dims[1]) as i64;
            let z = z + (row / self.dims[1]) as i64;
            let ends = [
                [x + i64::from(bits.trailing_zeros()), y, z],
                [x + 64 - i64::from(bits.leading_zeros()), y + 1, z + 1],
            ];
            for axis in 0..3 {
                min[axis] = min[axis].min(ends[0][axis]);
                max[axis] = max[axis].max(ends[1][axis]);
            }
            let mut left = bits;
            while left != 0 {
                voxels.push([x + i64::from(left.trailing_zeros()), y, z]);
                left &= left - 1;
            }
        }
        let corner = |[x, y, z]: [i64; 3]| VoxelCoord::new(x, y, z);
        self.found.pieces.push(LoosePiece {
            first,
            count,
            region: VoxelRegion::new(corner(min), corner(max)),
        });
    }
}
