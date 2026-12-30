//! What a cut leaves without support: the pieces of a scene beside it that
//! reach no ground any more.
//!
//! Voxels hold together by their faces, as in a body's split. The search goes
//! a row of a chunk at a time, and reads only the rows it comes to.

use std::collections::HashMap;
use std::hash::BuildHasherDefault;

use core_space::{ChunkCoord, VoxelCoord, VoxelRegion};
use core_voxel::VoxelValue;
use svc_spatial::VoxelWorld;
use svc_volume::{spread, SolidRows, VoxelChunk};

use crate::air_graph::NodeHasher;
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
    /// The voxels of all the pieces, one piece after another, each in the order
    /// of z, then y, then x.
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
    chunk: Option<(&'a VoxelChunk, SolidRows<'a>)>,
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

/// A row's place: its chunk, and where it is in it along y and z.
#[derive(Clone, Copy)]
struct Place {
    chunk: usize,
    y: usize,
    z: usize,
}

/// Voxels of a row to go on from.
#[derive(Clone, Copy)]
struct Ahead {
    place: Place,
    bits: u64,
    /// Whether they are known to belong to the part, and all that is left is
    /// to look at their sides but for the one below.
    aside: bool,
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
    /// Whether a voxel's material says anything.
    sorts: bool,
    dims: [usize; 3],
    chunks: Vec<Visited<'a>>,
    /// Where each row of each chunk is among `rows`, zero for one that the
    /// search did not come to: it comes to few of a chunk's.
    table: Vec<u32>,
    /// The rows it came to, after one that is none of them.
    rows: Vec<Row>,
    known: HashMap<ChunkCoord, usize, BuildHasherDefault<NodeHasher>>,
    ahead: Vec<Ahead>,
    /// The voxels of the part that is being followed: their row's place, where
    /// that is among `rows`, and bits of it.
    part: Vec<(Place, usize, u64)>,
    /// The part's rows by z, y and x of their first voxel, to put in order.
    ordered: Vec<([i64; 3], u64)>,
    found: LooseVoxels,
}

impl<'a> Search<'a> {
    fn new(world: &'a VoxelWorld, ask: &'a LooseSearch<'a>) -> Self {
        Self {
            world,
            ask,
            ground: Slots::new(ask.ground_slots),
            ignored: Slots::new(ask.ignored_slots),
            sorts: !(ask.ground_slots.is_empty() && ask.ignored_slots.is_empty()),
            dims: world
                .grid()
                .chunk_dims()
                .to_array()
                .map(|size| size as usize),
            chunks: Vec::new(),
            table: Vec::new(),
            rows: vec![Row::default()],
            known: HashMap::default(),
            ahead: Vec::new(),
            part: Vec::new(),
            ordered: Vec::new(),
            found: LooseVoxels::default(),
        }
    }

    fn run(mut self) -> LooseVoxels {
        let grid = self.world.grid();
        let mut cut: Vec<(Place, usize)> = Vec::new();
        // The chunk of the last one, and its first voxel.
        let mut last: Option<(usize, [i64; 3])> = None;
        let dims = self.dims;
        let local = |voxel: [i64; 3], origin: [i64; 3]| {
            let local: [usize; 3] =
                std::array::from_fn(|axis| voxel[axis].wrapping_sub(origin[axis]) as usize);
            (0..3).all(|axis| local[axis] < dims[axis]).then_some(local)
        };
        for &voxel in self.ask.cut {
            let known = last.and_then(|(chunk, origin)| Some((chunk, local(voxel, origin)?)));
            let (chunk, [x, y, z]) = known.unwrap_or_else(|| {
                let [x, y, z] = voxel;
                let (at, local) = grid.voxel_to_chunk_local(VoxelCoord::new(x, y, z));
                let chunk = self.visit(at);
                last = Some((chunk, grid.chunk_origin_voxel(at).to_array()));
                (chunk, local.to_array().map(|at| at as usize))
            });
            let place = Place { chunk, y, z };
            let row = self.entry(place);
            let cells = &mut self.rows[row].cut;
            if *cells == 0 {
                cut.push((place, row));
            }
            *cells |= 1 << x;
        }
        for (place, row) in cut {
            let bits = self.rows[row].cut;
            self.follow_all(place, bits << 1 | bits >> 1);
            for side in 0..6 {
                if let Some((place, bits)) = self.beside(place, bits, side) {
                    self.follow_all(place, bits);
                }
            }
        }
        if !self.ask.cut_regions.is_empty() {
            let resident = self.world.resident_len() as u128;
            for region in self.ask.cut_regions {
                let (min, max) = (region.min.to_array(), region.max.to_array());
                if !(0..3).all(|axis| min[axis] < max[axis]) {
                    continue;
                }
                let min_chunk = grid.voxel_to_chunk(VoxelCoord::new(
                    min[0].saturating_sub(1),
                    min[1].saturating_sub(1),
                    min[2].saturating_sub(1),
                ));
                let max_chunk = grid.voxel_to_chunk(VoxelCoord::new(
                    max[0],
                    max[1],
                    max[2],
                ));
                let span = [
                    max_chunk.x.saturating_sub(min_chunk.x).saturating_add(1) as u128,
                    max_chunk.y.saturating_sub(min_chunk.y).saturating_add(1) as u128,
                    max_chunk.z.saturating_sub(min_chunk.z).saturating_add(1) as u128,
                ];
                let bbox_count = span[0].saturating_mul(span[1]).saturating_mul(span[2]);
                let mut follow_chunk = |at: ChunkCoord| {
                    let origin = grid.chunk_origin_voxel(at).to_array();
                    let Some(part) = LocalBox::of(region, 1, origin, self.dims) else {
                        return;
                    };
                    let chunk = self.visit(at);
                    for z in part.min[2]..part.max[2] {
                        for y in part.min[1]..part.max[1] {
                            self.follow_all(Place { chunk, y, z }, part.bits());
                        }
                    }
                };
                if bbox_count < resident {
                    for z in min_chunk.z..=max_chunk.z {
                        for y in min_chunk.y..=max_chunk.y {
                            for x in min_chunk.x..=max_chunk.x {
                                let at = ChunkCoord::new(x, y, z);
                                if self.world.get(at).is_some() {
                                    follow_chunk(at);
                                }
                            }
                        }
                    }
                } else {
                    for (at, _) in self.world.resident_chunks() {
                        follow_chunk(at);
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
        let chunk = (self.world.get(at)).map(|chunk| (chunk, chunk.solid_rows()));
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
            beside: [None; 6],
            ground: within(self.ask.ground_regions),
            ignored: within(self.ask.ignored_regions),
        });
        let rows = self.dims[1] * self.dims[2];
        self.table.resize(self.table.len() + rows, 0);
        self.known.insert(at, self.chunks.len() - 1);
        self.chunks.len() - 1
    }

    /// Where a row is among the search's, read or not.
    #[inline]
    fn entry(&mut self, place: Place) -> usize {
        let [_, height, depth] = self.dims;
        let entry = &mut self.table[place.y + height * (place.z + depth * place.chunk)];
        if *entry == 0 {
            *entry = self.rows.len() as u32;
            self.rows.push(Row::default());
        }
        *entry as usize
    }

    /// Where a row is that is read.
    #[inline]
    fn row(&mut self, place: Place) -> usize {
        let row = self.entry(place);
        if !self.rows[row].read {
            self.read(place, row);
        }
        row
    }

    fn read(&mut self, Place { chunk, y, z }: Place, row: usize) {
        let visited = &self.chunks[chunk];
        let (mut solid, mut ground, mut ignored) = (0, 0, 0);
        if let Some((chunk, rows)) = visited.chunk {
            solid = rows.row(y, z);
            // What the voxels are is asked only where that matters.
            if solid != 0 && self.sorts {
                let mut x = 0;
                for (value, length) in chunk.row(y as u32, z as u32).runs() {
                    let bits = u64::MAX >> (64 - length) << x;
                    if self.ground.holds(value) {
                        ground |= bits;
                    }
                    if self.ignored.holds(value) {
                        ignored |= bits;
                    }
                    x += length;
                }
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
        let row = &mut self.rows[row];
        row.solid = solid & (ground | !ignored) & !row.cut;
        row.ground = ground & row.solid;
        row.read = true;
    }

    /// The places on one side of `bits` of a row; for east and west those of
    /// the next chunk alone, as the row's own are found along it.
    #[inline]
    fn beside(&mut self, place: Place, bits: u64, side: usize) -> Option<(Place, u64)> {
        let [width, height, depth] = self.dims;
        let Place { chunk, y, z } = place;
        let (within, y, z, bits) = match side {
            DOWN if y > 0 => (true, y - 1, z, bits),
            DOWN => (false, height - 1, z, bits),
            UP if y + 1 < height => (true, y + 1, z, bits),
            UP => (false, 0, z, bits),
            EAST => (false, y, z, bits >> (width - 1) & 1),
            WEST => (false, y, z, (bits & 1) << (width - 1)),
            SOUTH if z + 1 < depth => (true, y, z + 1, bits),
            SOUTH => (false, y, 0, bits),
            NORTH if z > 0 => (true, y, z - 1, bits),
            _ => (false, y, depth - 1, bits),
        };
        if bits == 0 {
            return None;
        }
        if within {
            return Some((Place { chunk, y, z }, bits));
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
            .then_some((Place { chunk: next, y, z }, bits))
    }

    /// Follow every part with a voxel at `bits` that is not known yet.
    fn follow_all(&mut self, place: Place, bits: u64) {
        let row = self.row(place);
        loop {
            let cells = &self.rows[row];
            let left = cells.solid & !cells.seen & bits;
            if left == 0 {
                return;
            }
            self.follow(place, left.isolate_lowest_one());
        }
    }

    /// What is on one side of `bits` of a row: whether it is known to stand,
    /// and if not, what of it is not known yet.
    #[inline]
    fn look(&mut self, place: Place, bits: u64, side: usize) -> (bool, Option<Ahead>) {
        let Some((place, bits)) = self.beside(place, bits, side) else {
            return (false, None);
        };
        let row = self.row(place);
        let cells = &self.rows[row];
        let left = cells.solid & !cells.seen & bits;
        let ahead = Ahead {
            place,
            bits: left,
            aside: false,
        };
        (cells.stands & bits != 0, (left != 0).then_some(ahead))
    }

    /// Follow what holds together with `bits` until it is known to stand, or
    /// to its end.
    fn follow(&mut self, place: Place, bits: u64) {
        self.ahead.clear();
        self.part.clear();
        self.ahead.push(Ahead {
            place,
            bits,
            aside: false,
        });
        let mut count = 0;
        let mut stands = false;
        'part: while let Some(Ahead { place, bits, aside }) = self.ahead.pop() {
            let mut reached = bits;
            if !aside {
                let row = self.row(place);
                let cells = &mut self.rows[row];
                reached = spread(cells.solid & !cells.seen, bits & !cells.seen);
                if reached == 0 {
                    continue;
                }
                cells.seen |= reached;
                stands = cells.ground & reached != 0;
                count += u64::from(reached.count_ones());
                self.part.push((place, row, reached));
                if stands {
                    break;
                }
                if self.ask.most_voxels.is_some_and(|most| count > most) {
                    self.found.too_large += 1;
                    stands = true;
                    break;
                }
                // Down first, and the sides only if that leads nowhere: what
                // stands is found to stand soon.
                let (known, below) = self.look(place, reached, DOWN);
                if known {
                    stands = true;
                    break;
                }
                if let Some(below) = below {
                    self.ahead.push(Ahead {
                        place,
                        bits: reached,
                        aside: true,
                    });
                    self.ahead.push(below);
                    continue;
                }
            }
            for side in [UP, NORTH, SOUTH, WEST, EAST] {
                let (known, next) = self.look(place, reached, side);
                if known {
                    stands = true;
                    break 'part;
                }
                self.ahead.extend(next);
            }
        }
        self.found.visited += count;
        if stands {
            for &(_, row, bits) in &self.part {
                self.rows[row].stands |= bits;
            }
        } else {
            self.keep(count as usize);
        }
    }

    /// Put the part that was followed, of `count` voxels, among the loose.
    fn keep(&mut self, count: usize) {
        let grid = self.world.grid();
        self.ordered.clear();
        self.ordered
            .extend(self.part.iter().map(|&(place, _, bits)| {
                let chunk = self.chunks[place.chunk].at;
                let [x, y, z] = grid.chunk_origin_voxel(chunk).to_array();
                ([z + place.z as i64, y + place.y as i64, x], bits)
            }));
        self.ordered.sort_unstable_by_key(|&(at, _)| at);
        let voxels = &mut self.found.voxels;
        let first = voxels.len();
        voxels.reserve(count);
        let (mut min, mut max) = ([i64::MAX; 3], [i64::MIN; 3]);
        // The search may have come to a row's voxels in several goes.
        for row in self.ordered.chunk_by(|one, next| one.0 == next.0) {
            let [z, y, x] = row[0].0;
            let bits = row.iter().fold(0, |all, (_, bits)| all | bits);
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
