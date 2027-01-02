//! Cubes seen from afar: a world of cubes twice as wide made from another
//! ([`coarser_chunk`]), and the faces that close the step where chunks of two
//! such worlds are drawn side by side ([`mesh_level_seam`]).
//!
//! A cube of the wider world covers 2 × 2 × 2 of the finer one's and stands
//! where at least four of them do. So a wall or floor one cube thick stays
//! one cube thick however often its world is halved, and a single post or
//! blade goes. The cube is made of what most of its open sides show, not of
//! what most of it is: turf one cube deep stays green over its earth. Where
//! those are unlike, the sides beside them count too, so of a line one cube
//! wide nothing is left, not a dot at each crossing. Unless it glows: of a
//! lit window narrower than its frame the light is left.
//!
//! In a world that has reconstructed materials too, the cells of those stay
//! what they are, and show no face: their surface is drawn apart. Where a wider
//! cell covers both, [`cubes_show`] says which it is.

use std::cell::RefCell;

use core_space::{ChunkCoord, ChunkDims, Direction6, LocalVoxelCoord, VoxelGridSpec};
use core_voxel::VoxelValue;
use svc_cube_faces::CubeShape;
use svc_spatial::VoxelWorld;
use svc_volume::VoxelChunk;

use crate::{
    greedy_merge_faces, CubeFaces, Face, MeshError, SurfaceMeshLimits, SurfaceMeshOptions,
    VoxelMesh, OPEN_CORNERS,
};

/// How many of the eight cubes it covers must stand for a wider one to.
const STANDS_FROM: usize = 4;

/// What an open side of the cubes it covers counts for its look, and what one
/// that lies beside those counts.
const OWN_VOTE: u32 = 12;
const VOTE_BESIDE: u32 = 8;

/// How many times over a look that glows counts: enough for a line of light
/// one cube wide to stay, and few enough for a single cube of it to go.
const GLOW_COUNTS: u32 = 4;

/// How many cells a wider cube looks beyond those it covers: to either side,
/// and over it, where the block that stood on them is and what covers that.
const LOOKS_BESIDE: i64 = 1;
const LOOKS_ABOVE: i64 = 3;

/// Whether a block of cubes and cells of a reconstructed material is a cube:
/// where at least as many of its four columns end in one above as in that
/// material. The ground directly beneath a cube counts as that one's, so the
/// foot of a wall one cube thick reaches into it, and a post's goes.
///
/// `cubes` and `solid` are by cell: along x, then y (up), then z.
pub(crate) fn cubes_show(cubes: [bool; 8], solid: [bool; 8]) -> bool {
    if cubes == solid {
        return true;
    }
    let (mut cube, mut other, mut stands) = (0, 0, 0);
    for column in [0, 1, 4, 5] {
        let [low, high] = [column, column + 2];
        let top = if solid[high] { high } else { low };
        if cubes[top] {
            cube += 1;
            stands += 1 + usize::from(top == high && solid[low]);
        } else if solid[top] {
            other += 1;
        }
    }
    cube >= other && stands >= STANDS_FROM
}

/// Cells of a chunk, by their places in it: from `low` up to `high`, which is
/// past the last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellBox {
    pub low: [i64; 3],
    pub high: [i64; 3],
}

impl CellBox {
    /// All cells of a chunk.
    pub fn whole(dims: ChunkDims) -> Self {
        Self {
            low: [0; 3],
            high: dims.to_array().map(i64::from),
        }
    }

    fn at(self, offset: [i64; 3]) -> Self {
        Self {
            low: std::array::from_fn(|axis| self.low[axis] + offset[axis]),
            high: std::array::from_fn(|axis| self.high[axis] + offset[axis]),
        }
    }

    /// What is in both, if anything.
    fn within(self, other: Self) -> Option<Self> {
        let low: [i64; 3] = std::array::from_fn(|axis| self.low[axis].max(other.low[axis]));
        let high: [i64; 3] = std::array::from_fn(|axis| self.high[axis].min(other.high[axis]));
        (0..3)
            .all(|axis| low[axis] < high[axis])
            .then_some(Self { low, high })
    }

    /// The box around both.
    fn with(self, other: Self) -> Self {
        Self {
            low: std::array::from_fn(|axis| self.low[axis].min(other.low[axis])),
            high: std::array::from_fn(|axis| self.high[axis].max(other.high[axis])),
        }
    }

    /// The wider cubes that look at any of these cells.
    fn looked_at_by(self) -> Self {
        let above = [LOOKS_BESIDE, LOOKS_ABOVE, LOOKS_BESIDE];
        Self {
            low: std::array::from_fn(|axis| (self.low[axis] - above[axis]).div_euclid(2)),
            high: self.high.map(|high| high.div_euclid(2) + 1),
        }
    }

    /// The cells that these wider cubes look at.
    fn looks_at(self) -> Self {
        let above = [LOOKS_BESIDE, LOOKS_ABOVE, LOOKS_BESIDE];
        Self {
            low: self.low.map(|low| 2 * low - LOOKS_BESIDE),
            high: std::array::from_fn(|axis| 2 * self.high[axis] + above[axis]),
        }
    }
}

/// How far `chunk` lies from `other`, in cells of chunks of `size`.
fn cells_between(chunk: ChunkCoord, other: ChunkCoord, size: [i64; 3]) -> [i64; 3] {
    let [chunk, other] = [chunk, other].map(ChunkCoord::to_array);
    std::array::from_fn(|axis| (chunk[axis] - other[axis]) * size[axis])
}

/// The chunks whose cells make wider cubes that a change of `changed` in
/// `chunk` may make other ones: that chunk, and those around it that it is
/// near to.
pub fn chunks_reached(
    chunk: ChunkCoord,
    changed: CellBox,
    dims: ChunkDims,
) -> impl Iterator<Item = ChunkCoord> {
    let size = dims.to_array().map(i64::from);
    let half = CellBox {
        low: [0; 3],
        high: size.map(|edge| edge / 2),
    };
    chunks_around(chunk).filter(move |around| {
        let changed = changed.at(cells_between(chunk, *around, size));
        changed.looked_at_by().within(half).is_some()
    })
}

/// The chunk itself and the 26 around it: those whose cubes a change of it may
/// make wider ones of another look, and those its own are made from.
pub fn chunks_around(chunk: ChunkCoord) -> impl Iterator<Item = ChunkCoord> {
    let steps = || -1..=1;
    steps().flat_map(move |z| {
        steps().flat_map(move |y| {
            steps().map(move |x| ChunkCoord::new(chunk.x + x, chunk.y + y, chunk.z + z))
        })
    })
}

/// A cell as [`VoxelValue::to_encoded`] writes it, which is quicker to fill
/// and to compare: 0 where it is empty.
type Code = u32;
const AIR: Code = VoxelValue::EMPTY.to_encoded();

/// The material of a cell that is solid.
fn slot_of(code: Code) -> Option<u16> {
    let value = VoxelValue::from_encoded(code)?;
    value.material().map(|slot| slot.raw())
}

/// Scratch buffers reused across `coarser_chunk` calls on a thread, capped so
/// oversized chunks do not pin memory permanently.
#[derive(Default)]
struct CoarserScratch {
    cells: Vec<Code>,
    padded: Vec<Code>,
    rows: Vec<Option<Code>>,
}

const SCRATCH_CAP: usize = 68 * 68 * 68;

thread_local! {
    static COARSER_SCRATCH: RefCell<CoarserScratch> = RefCell::new(CoarserScratch::default());
}

/// A chunk of wider cubes that [`coarser_chunk`] made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coarser {
    /// `None` when nothing stands in it.
    pub chunk: Option<VoxelChunk>,
    /// Where it is not what was held.
    pub changed: CellBox,
}

/// The chunk at `coord` of the world whose cubes are twice as wide as
/// `finer`'s: the eight chunks of `finer` it covers. Of a chunk it had,
/// `held`, only the cubes that look at cells `changed` names are made again;
/// where it had none, all are. `None` when it is what it was. Chunk edges are
/// even.
pub fn coarser_chunk(
    finer: &VoxelWorld,
    coord: ChunkCoord,
    held: Option<&VoxelChunk>,
    changed: impl Fn(ChunkCoord) -> Option<CellBox>,
    options: &SurfaceMeshOptions,
) -> Option<Coarser> {
    let grid = finer.grid();
    let size = grid.chunk_dims().to_array().map(i64::from);
    let half = CellBox {
        low: [0; 3],
        high: size.map(|edge| edge / 2),
    };
    // The cubes to make of each of the eight chunks it covers.
    let children: [_; 8] = std::array::from_fn(|part| {
        let offset: [i64; 3] = std::array::from_fn(|axis| (part >> axis & 1) as i64);
        let child = ChunkCoord::new(
            coord.x * 2 + offset[0],
            coord.y * 2 + offset[1],
            coord.z * 2 + offset[2],
        );
        let made = match held {
            None => Some(half),
            Some(_) => chunks_around(child)
                .filter_map(|around| {
                    let changed = changed(around)?.at(cells_between(around, child, size));
                    changed.looked_at_by().within(half)
                })
                .reduce(CellBox::with),
        };
        (child, offset, made)
    });
    if children.iter().all(|(_, _, made)| made.is_none()) {
        return None;
    }
    let mixed = !options.all_greedy();
    COARSER_SCRATCH.with(|scratch| {
        let mut scratch = scratch.borrow_mut();
        let CoarserScratch {
            cells,
            padded: padded_buf,
            rows: rows_buf,
        } = &mut *scratch;
        let [width, height, depth] = size.map(|edge| edge as usize);
        cells.clear();
        cells.resize(width * height * depth, AIR);
        if let Some(held) = held {
            for z in 0..depth {
                for y in 0..height {
                    let row_start = width * (y + height * z);
                    let mut x = 0;
                    for (value, len) in held.row(y as u32, z as u32).runs() {
                        if !value.is_empty() {
                            cells[row_start + x..row_start + x + len].fill(value.to_encoded());
                        }
                        x += len;
                    }
                }
            }
        }
        let mut differs: Option<CellBox> = None;
        for (child, offset, made) in children {
            let Some(made) = made else { continue };
            let padded = Padded::around(finer, child, made, mixed, padded_buf, rows_buf);
            if padded.is_none() && held.is_none() {
                continue;
            }
            let into: [i64; 3] = std::array::from_fn(|axis| offset[axis] * half.high[axis]);
            let columns = made.low[0]..made.high[0];
            for z in made.low[2]..made.high[2] {
                for y in made.low[1]..made.high[1] {
                    let row = match &padded {
                        Some(padded) => padded.wider_row(columns.start, y, z),
                        None => Some(AIR),
                    };
                    let [x, y_into, z_into] = [columns.start + into[0], y + into[1], z + into[2]];
                    let first = x as usize + width * (y_into as usize + height * z_into as usize);
                    let was = &mut cells[first..first + (columns.end - columns.start) as usize];
                    let mut other: Option<[i64; 2]> = None;
                    for (index, cell) in was.iter_mut().enumerate() {
                        let index = index as i64;
                        let value = match (row, &padded) {
                            (None, Some(padded)) => {
                                padded.wider([columns.start + index, y, z], options)
                            }
                            (row, _) => row.unwrap_or(AIR),
                        };
                        if std::mem::replace(cell, value) != value {
                            other = Some([other.map_or(index, |[first, _]| first), index]);
                        }
                    }
                    if let Some([first, last]) = other {
                        let row = CellBox {
                            low: [x + first, y_into, z_into],
                            high: [x + last + 1, y_into + 1, z_into + 1],
                        };
                        differs = Some(differs.map_or(row, |all| all.with(row)));
                    }
                }
            }
        }
        let made = differs.map(|changed| {
            // Wider cubes are whole.
            let value = |code: &Code| {
                let value = VoxelValue::from_encoded(*code).expect("written from one");
                value.with_state(value.state().plain())
            };
            let cells = cells.iter().map(value);
            let chunk = VoxelChunk::from_cells(grid.id(), grid.chunk_dims(), cells)
                .expect("a cell for each of the chunk's");
            Coarser {
                chunk: (!chunk.is_empty()).then_some(chunk),
                changed,
            }
        });
        if cells.capacity() > SCRATCH_CAP {
            *cells = Vec::new();
        }
        if padded_buf.capacity() > SCRATCH_CAP {
            *padded_buf = Vec::new();
        }
        made
    })
}

/// The cells of a grid of its own, such as a tree's, with cubes twice as wide:
/// half as many along each edge, which is even. `None` when none stands.
pub fn coarser_grid(cells: &VoxelChunk, options: &SurfaceMeshOptions) -> Option<VoxelChunk> {
    let dims = cells.dims();
    // As a chunk of a world of it alone, it fills an eighth of the wider one.
    let grid = VoxelGridSpec::new(cells.grid_id(), 1.0, dims).expect("a cell one wide");
    let mut world = VoxelWorld::new(grid);
    world.insert(ChunkCoord::ORIGIN, cells.clone());
    let wide = coarser_chunk(&world, ChunkCoord::ORIGIN, None, |_| None, options)?.chunk?;
    let [width, height, depth] = dims.to_array().map(|edge| edge / 2);
    let rows = (0..depth).flat_map(|z| (0..height).map(move |y| (y, z)));
    let values: Vec<_> = rows
        .flat_map(|(y, z)| wide.row(y, z).columns(0..width as usize).iter())
        .collect();
    let dims = ChunkDims::new(width, height, depth)?;
    VoxelChunk::from_values(cells.grid_id(), dims, &values).ok()
}

/// The cells of a chunk and around it that some of the wider cubes it makes
/// look at.
struct Padded<'a> {
    /// The place of the first of them in the chunk, which may be outside it.
    first: [i64; 3],
    /// Steps to the next cell along y and z.
    steps: [usize; 2],
    cells: &'a mut Vec<Code>,
    /// By y and z as the cells are, what each row of them holds from end to
    /// end, where it is one value: of the chunk's own and those over it.
    rows: &'a mut Vec<Option<Code>>,
    /// Whether some cells may be of a reconstructed material.
    mixed: bool,
}

impl<'a> Padded<'a> {
    /// What the cubes `made` look at. `None` when the chunk is empty.
    fn around(
        world: &VoxelWorld,
        coord: ChunkCoord,
        made: CellBox,
        mixed: bool,
        buf: &'a mut Vec<Code>,
        rows: &'a mut Vec<Option<Code>>,
    ) -> Option<Self> {
        let chunk = world.get(coord).filter(|chunk| !chunk.is_empty())?;
        let size = chunk.dims().to_array().map(i64::from);
        let kept = made.looks_at();
        let [width, height, depth]: [usize; 3] =
            std::array::from_fn(|axis| (kept.high[axis] - kept.low[axis]) as usize);
        buf.clear();
        buf.resize(width * height * depth, AIR);
        rows.clear();
        rows.resize(height * depth, Some(AIR));
        let mut padded = Self {
            first: kept.low,
            steps: [width, width * height],
            cells: buf,
            rows,
            mixed,
        };
        for around in chunks_around(coord) {
            let offset = cells_between(around, coord, size);
            let whole = CellBox::whole(chunk.dims()).at(offset);
            let (Some(taken), Some(beside)) = (kept.within(whole), world.get(around)) else {
                continue;
            };
            padded.put(beside, offset, taken);
        }
        Some(padded)
    }

    /// Puts what `chunk` has of the cells `taken`, which is `offset` away.
    fn put(&mut self, chunk: &VoxelChunk, offset: [i64; 3], taken: CellBox) {
        let columns = (taken.low[0] - offset[0]) as usize..(taken.high[0] - offset[0]) as usize;
        for z in taken.low[2]..taken.high[2] {
            for y in taken.low[1]..taken.high[1] {
                let first = self.at([taken.low[0], y, z]);
                let row = chunk.row((y - offset[1]) as u32, (z - offset[2]) as u32);
                let mut x = 0;
                for (value, len) in row.columns(columns.clone()).runs() {
                    if !value.is_empty() {
                        self.cells[first + x..first + x + len].fill(value.to_encoded());
                    }
                    if offset[0] == 0 && x == 0 {
                        let all = len == columns.len();
                        self.rows[first / self.steps[0]] = all.then(|| value.to_encoded());
                    }
                    x += len;
                }
            }
        }
    }

    /// Where the cell at a place in the chunk is kept.
    fn at(&self, place: [i64; 3]) -> usize {
        let [x, y, z]: [usize; 3] =
            std::array::from_fn(|axis| (place[axis] - self.first[axis]) as usize);
        x + self.steps[0] * y + self.steps[1] * z
    }

    /// All of the wider cubes from `x` on at `y` and `z` that are to be made,
    /// where they are plainly alike: of air, or in ground of one stuff.
    fn wider_row(&self, x: i64, y: i64, z: i64) -> Option<Code> {
        let row =
            |up: i64, on: i64| self.rows[self.at([2 * x, 2 * y + up, 2 * z + on]) / self.steps[0]];
        let value = row(0, 0)?;
        let same = [(0, 1), (1, 0), (1, 1)];
        if same.into_iter().any(|(up, on)| row(up, on) != Some(value)) {
            return None;
        }
        if value == AIR {
            return Some(value);
        }
        // A single row over them may stand too thinly to stay.
        let mut over = 0;
        for (up, on) in [(2, 0), (2, 1), (3, 0), (3, 1)] {
            over += usize::from(row(up, on)? != AIR);
        }
        (over * 2 >= STANDS_FROM || over == 0).then_some(value)
    }

    /// The cube twice as wide at `place` among those the chunk makes.
    fn wider(&self, place: [i64; 3], options: &SurfaceMeshOptions) -> Code {
        let first = self.at(place.map(|edge| 2 * edge));
        // The cells it covers, from its first. The upper come first, for
        // of two that show as much the one seen from above is taken.
        let block: [usize; 8] = std::array::from_fn(|cell| {
            (cell & 1) + self.steps[0] * (1 - (cell >> 2)) + self.steps[1] * (cell >> 1 & 1)
        });
        let standing = |first: usize| {
            let cells = block.iter();
            cells
                .filter(|cell| self.cells[first + **cell] != AIR)
                .count()
        };
        let count = standing(first);
        if count == 0 || count < STANDS_FROM && !self.is_gap(first, &block) {
            return AIR;
        }
        // What stood too thinly on it goes, and leaves it its colour.
        let above = first + 2 * self.steps[0];
        let grown = matches!(standing(above), 1..STANDS_FROM) && !self.is_gap(above, &block);
        let any = self.cells[first];
        if !grown && block.iter().all(|cell| self.cells[first + cell] == any) {
            return any;
        }
        // Of cubes and a reconstructed material, it is one of the two.
        let cubes = self.mixed.then(|| {
            // By cell as `cubes_show` has them: the block's upper are first.
            let slots: [_; 8] = std::array::from_fn(|cell| {
                let (x, y, z) = (cell & 1, cell >> 1 & 1, cell >> 2);
                slot_of(self.cells[first + block[x | z << 1 | (1 - y) << 2]])
            });
            let cube = |slot: Option<u16>| slot.is_some_and(|slot| options.is_cube(slot));
            cubes_show(slots.map(cube), slots.map(|slot| slot.is_some()))
        });
        let is_wanted = |slot: u16| cubes.is_none_or(|cubes| options.is_cube(slot) == cubes);
        let mut votes = Votes::default();
        let steps = [1, self.steps[0], self.steps[1]].map(|step| step as isize);
        let mut open = [(0, [0; 2], 0); 8 * 6];
        let mut count = 0;
        for (index, cell) in block.iter().enumerate() {
            let at = first + cell;
            let value = self.cells[at];
            let Some(slot) = slot_of(value).filter(|slot| is_wanted(*slot)) else {
                continue;
            };
            // Where nothing is seen, what most of it is.
            votes.add(value, 1);
            let out = self.ways_out(index);
            for axis in 0..3 {
                for side in [steps[axis], -steps[axis]] {
                    if self.shows(slot, at.wrapping_add_signed(side), options) {
                        votes.add(value, OWN_VOTE);
                        open[count] = (at, [out[(axis + 1) % 3], out[(axis + 2) % 3]], side);
                        count += 1;
                    }
                }
            }
        }
        // Of unlike cubes, the one whose look goes on beside them is taken:
        // where two thin lines cross they have most of the four sides seen,
        // and little of what is around those.
        if votes.are_split() && !grown {
            for (at, [u, v], side) in open[..count].iter().copied() {
                let look = |step: isize| {
                    let at = at.wrapping_add_signed(step);
                    let value = self.cells[at];
                    let slot = slot_of(value).filter(|slot| is_wanted(*slot))?;
                    self.shows(slot, at.wrapping_add_signed(side), options)
                        .then_some(value)
                };
                for value in [u, v, u + v].into_iter().filter_map(look) {
                    votes.add_to_given(value, VOTE_BESIDE);
                }
            }
        }
        if grown {
            for cell in &block {
                let at = above + cell;
                let value = self.cells[at];
                if let Some(slot) = slot_of(value).filter(|slot| is_wanted(*slot)) {
                    if self.shows(slot, at + self.steps[0], options) {
                        votes.add(value, OWN_VOTE);
                    }
                }
            }
        }
        votes.most(options)
    }

    /// The steps out of a wider cube from the cell of its block at `index`.
    fn ways_out(&self, index: usize) -> [isize; 3] {
        let steps = [1, self.steps[0], self.steps[1]].map(|step| step as isize);
        let is_second = [index & 1 == 1, index < 4, index & 2 == 2];
        std::array::from_fn(|axis| {
            if is_second[axis] {
                steps[axis]
            } else {
                -steps[axis]
            }
        })
    }

    /// Whether a block too few of whose cubes stand is a gap in a sheet of
    /// them one cube thick, such as the joints of a wall whose stones stand
    /// out: beside one of its layers three of four stand, on both sides.
    fn is_gap(&self, first: usize, block: &[usize; 8]) -> bool {
        let stands = |at: usize| self.cells[at] != AIR;
        (0..3).any(|axis| {
            let across = [(axis + 1) % 3, (axis + 2) % 3];
            let mut own = [false; 2];
            // By layer, which way of the two across, and the side there.
            let mut beside = [[[0; 2]; 2]; 2];
            for (index, cell) in block.iter().enumerate() {
                let at = first + cell;
                let second = [index & 1 == 1, index < 4, index & 2 == 2].map(usize::from);
                let out = self.ways_out(index);
                let [u, v] = across.map(|axis| out[axis]);
                let sides = [u, v].map(|step| stands(at.wrapping_add_signed(step)));
                let corner = stands(at.wrapping_add_signed(u + v));
                own[second[axis]] |= stands(at);
                for way in 0..2 {
                    beside[second[axis]][way][second[across[way]]] +=
                        usize::from(sides[way]) + usize::from(corner);
                }
            }
            (0..2).any(|layer| {
                let is_between = |sides: &[usize; 2]| sides.iter().all(|stand| *stand >= 3);
                own[layer] && beside[layer].iter().any(is_between)
            })
        })
    }

    /// Whether a cube of `slot` is seen through the cell at `beside`.
    fn shows(&self, slot: u16, beside: usize, options: &SurfaceMeshOptions) -> bool {
        slot_of(self.cells[beside]).is_none_or(|beside| !options.hides(slot, beside))
    }
}

#[derive(Default)]
struct Votes {
    given: [(Code, u32); 16],
    count: usize,
}

impl Votes {
    fn add(&mut self, value: Code, votes: u32) {
        let given = &mut self.given[..self.count];
        if let Some((_, sum)) = given.iter_mut().find(|(held, _)| *held == value) {
            *sum += votes;
        } else {
            self.given[self.count] = (value, votes);
            self.count += 1;
        }
    }

    /// Whether more than one value has sides that are seen.
    fn are_split(&self) -> bool {
        let given = self.given[..self.count].iter();
        given.filter(|(_, votes)| *votes >= OWN_VOTE).count() > 1
    }

    /// Votes for a value that has some already.
    fn add_to_given(&mut self, value: Code, votes: u32) {
        let mut given = self.given[..self.count].iter_mut();
        if let Some((_, sum)) = given.find(|(held, _)| *held == value) {
            *sum += votes;
        }
    }

    /// The value with most votes, the first given of those that share them.
    /// One that glows has [`GLOW_COUNTS`] times its own.
    fn most(&self, options: &SurfaceMeshOptions) -> Code {
        let mut most = (AIR, 0);
        for (value, votes) in self.given[..self.count].iter().copied() {
            let glows = |slot: u16| options.glowing.contains(&slot);
            let counts = slot_of(value).is_some_and(glows);
            let votes = if counts { GLOW_COUNTS * votes } else { votes };
            if votes > most.1 {
                most = (value, votes);
            }
        }
        most.0
    }
}

/// The faces missing between a chunk and what lies on its `side` when that is
/// drawn from a world of wider cubes. Each mesh leaves out the faces that
/// cubes of its own world hide; where the two worlds differ, those faces are
/// seen, on whichever side stands higher. `coarse` has cubes `1 << doublings`
/// as wide as `fine`'s, and its grid starts where that one does.
///
/// The faces are `fine`'s, in its cells and from the chunk's origin, a mesh
/// of their own that belongs beside the chunk's. `None` when none is missing.
/// Cells of a reconstructed material have no faces and hide none.
pub fn mesh_level_seam(
    (fine, coord): (&VoxelWorld, ChunkCoord),
    side: Direction6,
    (coarse, doublings): (&VoxelWorld, u32),
    options: &SurfaceMeshOptions,
) -> Option<Result<VoxelMesh, MeshError>> {
    let grid = fine.grid();
    let size = grid.chunk_dims().to_array().map(i64::from);
    let origin = grid.chunk_origin_voxel(coord).to_array();
    let axis = side.axis().index();
    let (u_axis, v_axis) = svc_cube_faces::in_plane_axes(side);
    let reader = |world, coord: ChunkCoord| Cells {
        chunk: VoxelWorld::get(world, coord),
        size,
    };
    let across = coord.neighbor(side);
    let covering = |chunk: ChunkCoord| {
        ChunkCoord::new(
            chunk.x >> doublings,
            chunk.y >> doublings,
            chunk.z >> doublings,
        )
    };
    // This side and the far one, each in both worlds.
    let near = [reader(fine, coord), reader(coarse, covering(coord))];
    let far = [reader(fine, across), reader(coarse, covering(across))];
    if near[0].chunk.is_none() && far[1].chunk.is_none() {
        return None;
    }
    let hides = |cell: Option<VoxelValue>, slot: u16| {
        cell.and_then(|cell| cell.material())
            .is_some_and(|cell| options.is_cube(cell.raw()) && options.hides(slot, cell.raw()))
    };
    let standing =
        |cell: Option<VoxelValue>| standing(cell).filter(|(_, slot)| options.is_cube(*slot));
    let mut faces = Vec::new();
    let mut local = [0; 3];
    for v in 0..size[v_axis] {
        for u in 0..size[u_axis] {
            local[u_axis] = u;
            local[v_axis] = v;
            let place = |of: i64| {
                let mut cell = local;
                cell[axis] = of;
                cell
            };
            let (here, beyond) = if side.is_positive() {
                (place(size[axis] - 1), place(size[axis]))
            } else {
                (place(0), place(-1))
            };
            let voxel = |cell: [i64; 3]| std::array::from_fn(|axis| origin[axis] + cell[axis]);
            let wide = |cell: [i64; 3]| voxel(cell).map(|edge: i64| edge >> doublings);
            let mut face = |value: VoxelValue, cell: [i64; 3], dir| {
                faces.push(Face {
                    state: value.state().plain().raw(),
                    slot: value.material().expect("it stands").raw(),
                    // One cell in from the mesh's base, which is one out.
                    coordinate: cell.map(|edge| edge + 1),
                    dir,
                    occlusion: OPEN_CORNERS,
                });
            };
            let (near_fine, far_coarse) = (near[0].at(voxel(here)), far[1].at(wide(beyond)));
            if let Some((value, slot)) = standing(near_fine) {
                if hides(far[0].at(voxel(beyond)), slot) && !hides(far_coarse, slot) {
                    face(value, here, side);
                }
            }
            if let Some((value, slot)) = standing(far_coarse) {
                if hides(near[1].at(wide(here)), slot) && !hides(near_fine, slot) {
                    face(value, beyond, opposite(side));
                }
            }
        }
    }
    if faces.is_empty() {
        return None;
    }
    let source_faces = faces.len() as u32;
    let shape = CubeShape {
        base: [-1; 3],
        cell_size: grid.voxel_size(),
        tile_scale: 1.0,
        corner_light: (options.vertex_occlusion > 0.0)
            .then(|| crate::occlusion::corner_light(options.vertex_occlusion)),
        brighter_diagonal: false,
    };
    Some(greedy_merge_faces(faces).and_then(|quads| {
        CubeFaces::of(
            &quads,
            shape,
            origin,
            [source_faces, 0],
            SurfaceMeshLimits::default(),
        )
        .map(|cubes| {
            let mut mesh = cubes.layered(options);
            if let VoxelMesh::Triangles(mesh) = &mut mesh {
                crate::narrow_layer_weights(mesh, options);
            }
            mesh
        })
    }))
}

fn standing(cell: Option<VoxelValue>) -> Option<(VoxelValue, u16)> {
    let cell = cell?;
    Some((cell, cell.material()?.raw()))
}

fn opposite(direction: Direction6) -> Direction6 {
    let at = Direction6::ALL
        .iter()
        .position(|other| *other == direction)
        .expect("one of the six");
    Direction6::ALL[at ^ 1]
}

/// One chunk's cells by their place in its world, which is in the chunk.
struct Cells<'a> {
    chunk: Option<&'a VoxelChunk>,
    size: [i64; 3],
}

impl Cells<'_> {
    fn at(&self, voxel: [i64; 3]) -> Option<VoxelValue> {
        let [x, y, z] = std::array::from_fn(|axis| voxel[axis].rem_euclid(self.size[axis]) as u32);
        self.chunk?.get(LocalVoxelCoord::new(x, y, z))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use core_space::{GridId, VoxelCoord};
    use svc_cube_faces::{CubeFace, CubeMesh};

    use super::*;
    use crate::mesh_voxel_chunk;

    const EDGE: i64 = 8;
    const TURF: u16 = 1;
    const EARTH: u16 = 2;
    const GLASS: u16 = 3;

    fn grid(cell_size: f64) -> VoxelGridSpec {
        let dims = ChunkDims::cubic(EDGE as u32).unwrap();
        VoxelGridSpec::new(GridId::new(0), cell_size, dims).unwrap()
    }

    /// The world of `slot`'s cells within `low..high`, cut into chunks.
    fn world(low: [i64; 3], high: [i64; 3], slot: impl Fn([i64; 3]) -> u16) -> VoxelWorld {
        let grid = grid(1.0);
        let mut world = VoxelWorld::new(grid);
        for z in low[2]..high[2] {
            for y in low[1]..high[1] {
                for x in low[0]..high[0] {
                    let (chunk, local) = grid.voxel_to_chunk_local(VoxelCoord::new(x, y, z));
                    if world.get(chunk).is_none() {
                        world.insert(chunk, VoxelChunk::from_spec(&grid));
                    }
                    if let slot @ 1.. = slot([x, y, z]) {
                        let chunk = world.get_mut(chunk).unwrap();
                        chunk.set(local, VoxelValue::solid_raw(slot)).unwrap();
                    }
                }
            }
        }
        world
    }

    /// Every chunk of the world whose cubes are twice as wide.
    fn halved(finer: &VoxelWorld, options: &SurfaceMeshOptions) -> VoxelWorld {
        let mut wide = VoxelWorld::new(grid(2.0 * finer.grid().voxel_size()));
        let covering: BTreeSet<_> = finer
            .resident_chunks()
            .map(|(at, _)| ChunkCoord::new(at.x >> 1, at.y >> 1, at.z >> 1))
            .collect();
        for coord in covering {
            let made = coarser_chunk(finer, coord, None, |_| None, options);
            if let Some(chunk) = made.and_then(|made| made.chunk) {
                wide.insert(coord, chunk);
            }
        }
        wide
    }

    fn slot(world: &VoxelWorld, voxel: [i64; 3]) -> u16 {
        let [x, y, z] = voxel;
        let (chunk, local) = world.grid().voxel_to_chunk_local(VoxelCoord::new(x, y, z));
        world
            .get(chunk)
            .and_then(|chunk| chunk.get(local)?.material())
            .map_or(0, |slot| slot.raw())
    }

    fn chance([x, y, z]: [i64; 3]) -> u32 {
        let mut h = (x as u32).wrapping_mul(0x9e37_79b1)
            ^ (y as u32).wrapping_mul(0x85eb_ca77)
            ^ (z as u32).wrapping_mul(0xc2b2_ae3d);
        h = (h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d);
        h = (h ^ (h >> 12)).wrapping_mul(0x297a_2d39);
        (h ^ (h >> 15)) % 100
    }

    #[test]
    fn a_box_of_unlike_edges_halves_into_its_low_corner_and_again() {
        let origin = ChunkCoord::new(0, 0, 0);
        let mut edges = [12, 20, 8];
        let grid = |cell_size| {
            let dims = ChunkDims::new(12, 20, 8).unwrap();
            VoxelGridSpec::new(GridId::new(0), cell_size, dims).unwrap()
        };
        let cells = vec![VoxelValue::solid_raw(EARTH); 12 * 20 * 8];
        let whole = VoxelChunk::from_values(GridId::new(0), grid(1.0).chunk_dims(), &cells);
        let mut held = whole.unwrap();
        for cell_size in [1.0, 2.0] {
            let mut world = VoxelWorld::new(grid(cell_size));
            world.insert(origin, held);
            let made = coarser_chunk(&world, origin, None, |_| None, &Default::default());
            held = made.unwrap().chunk.unwrap();
            edges = edges.map(|edge| edge / 2);
            for (at, value) in held.iter() {
                let within = at.x < edges[0] && at.y < edges[1] && at.z < edges[2];
                assert_eq!(value.is_solid(), within, "{at:?}");
            }
        }
    }

    #[test]
    fn a_wall_one_cube_thick_stays_one_thick_and_a_post_goes() {
        let options = SurfaceMeshOptions::default();
        for at in 0..8 {
            let wall = world([0; 3], [EDGE * 2; 3], |[x, _, _]| u16::from(x == at));
            let post = world([0; 3], [EDGE * 2; 3], |[x, _, z]| {
                u16::from(x == at && z == 3)
            });
            let (mut wall, mut post) = (halved(&wall, &options), halved(&post, &options));
            assert_eq!(post.resident_len(), 0);
            for _ in 0..2 {
                for y in 0..4 {
                    let thick = (0..EDGE).filter(|x| slot(&wall, [*x, y, 1]) == 1).count();
                    assert_eq!(thick, 1);
                }
                wall = halved(&wall, &options);
                post = halved(&post, &options);
            }
        }
    }

    #[test]
    fn ground_keeps_the_colour_of_what_is_seen_of_it() {
        let options = SurfaceMeshOptions::default();
        for height in 5..9 {
            // Turf one cube deep over earth, and the ground of it thrice halved.
            let mut ground = world([0; 3], [EDGE * 4; 3], |[_, y, _]| {
                [EARTH, TURF, 0][usize::from(y >= height - 1) + usize::from(y >= height)]
            });
            for _ in 0..3 {
                ground = halved(&ground, &options);
                let top = (0..EDGE).rev().find(|y| slot(&ground, [1, *y, 1]) != 0);
                assert_eq!(slot(&ground, [1, top.unwrap(), 1]), TURF);
            }
        }
        // Flowers too thin to stand leave their colour where they cover it.
        let meadow = |share: u32| {
            let field = world([0; 3], [EDGE * 2; 3], |[x, y, z]| match y {
                0..4 => EARTH,
                4 if chance([x, 0, z]) < share => TURF,
                _ => 0,
            });
            // Never enough of them in a block of eight for it to stand.
            let wide = halved(&field, &options);
            (0..EDGE * EDGE)
                .filter(|at| slot(&wide, [at % EDGE, 1, at / EDGE]) == TURF)
                .count()
        };
        assert_eq!(meadow(0), 0);
        assert!(meadow(60) > meadow(35) && meadow(35) > 0);
    }

    /// The wide cubes and the coarse surface beside them, which another mesher
    /// makes, take each cell of their world for the same.
    #[test]
    fn a_wide_cell_is_a_cube_or_the_coarse_surface_and_never_both_or_neither() {
        const SOIL: u16 = 4;
        let soil = crate::MaterialSurface {
            mode: crate::SurfaceMode::DualContouring,
            character: Default::default(),
        };
        let options = SurfaceMeshOptions {
            materials: crate::SurfaceMaterials::new([(SOIL, soil)]).unwrap(),
            ..SurfaceMeshOptions::default()
        };
        // A wall, a post, a floor let into the ground, and soil in heaps.
        let cells = |[x, y, z]: [i64; 3]| {
            let wall = x == 5 && y < 14 || z == 10 && x > 6 && y < 12;
            let post = (x, z) == (2, 3) && y < 15;
            let floor = x > 9 && z < 7 && y == 6;
            if wall || post || floor {
                TURF
            } else if y < 7 + (x / 3 + z / 4) % 3 {
                SOIL
            } else {
                0
            }
        };
        let fine = world([0; 3], [EDGE * 2; 3], cells);
        let wide = halved(&fine, &options);
        let is_cube = |slot: u16| slot != SOIL;
        let (mut cubes, mut soils) = (0, 0);
        for chunk in 0..8_i64 {
            let coord = ChunkCoord::new(chunk & 1, chunk >> 1 & 1, chunk >> 2);
            let origin = coord.to_array().map(|edge| edge * EDGE);
            let lattice = crate::chunk_lattice(&fine, coord, 0, options.limits).unwrap();
            let lattice = (lattice.coarsened(Some(&is_cube), options.limits)).unwrap();
            let edge = EDGE / 2;
            for at in 0..edge * edge * edge {
                let cell = [at % edge, at / edge % edge, at / edge / edge];
                let solid = lattice.values[at as usize] > 0.0;
                let material = lattice.materials[at as usize];
                let place = std::array::from_fn(|axis| origin[axis] / 2 + cell[axis]);
                let other = slot(&wide, place);
                // The surface takes a block for solid only where all of it is.
                if solid {
                    assert_eq!(is_cube(material), is_cube(other), "{place:?}");
                    assert!(other != 0, "{place:?}");
                    *(if is_cube(other) {
                        &mut cubes
                    } else {
                        &mut soils
                    }) += 1;
                }
            }
        }
        assert!(cubes > 20 && soils > 50, "{cubes} {soils}");
    }

    #[test]
    fn thin_lines_leave_no_dot_where_they_cross_and_wide_ones_and_signs_stay() {
        const BAR: u16 = 2;
        let options = SurfaceMeshOptions::default();
        // Also where they cross at a chunk's corner, on either side of it.
        for at in 0..6 {
            // How many of the wider cubes of a wall two deep are bars.
            let bars = |is_bar: &dyn Fn(i64, i64) -> bool| {
                let wall = world([0; 3], [EDGE * 2; 3], |[x, y, z]| match x {
                    0..2 => 1 + u16::from(is_bar(y - at, z - at)),
                    _ => 0,
                });
                let wide = halved(&wall, &options);
                let places = (0..EDGE).flat_map(|y| (0..EDGE).map(move |z| [0, y, z]));
                places.filter(|at| slot(&wide, *at) == BAR).count()
            };
            assert_eq!(bars(&|y, z| y == 3 || z == 3), 0, "one wide, at {at}");
            let two = |along: i64| (3..5).contains(&along);
            // One more where they cross, when three of its four are bar.
            let whole = bars(&|y, z| two(y) || two(z));
            assert!((15..=16).contains(&whole), "{whole} two wide, at {at}");
            if at % 2 == 1 {
                assert_eq!(bars(&|y, z| two(y) && two(z)), 1, "a sign, at {at}");
            }
        }
    }

    #[test]
    fn a_line_of_light_stays_one_cube_wide_and_a_single_cube_of_it_goes() {
        const LIGHT: u16 = 2;
        let options = SurfaceMeshOptions {
            glowing: [LIGHT].into(),
            ..SurfaceMeshOptions::default()
        };
        for at in 0..2 {
            let lit = |is_lit: &dyn Fn(i64, i64) -> bool| {
                let wall = world([0; 3], [EDGE * 2; 3], |[x, y, z]| match x {
                    0..2 => 1 + u16::from(is_lit(y, z - at)),
                    _ => 0,
                });
                let wide = halved(&wall, &options);
                let places = (0..EDGE).flat_map(|y| (0..EDGE).map(move |z| [0, y, z]));
                places.filter(|at| slot(&wide, *at) == LIGHT).count()
            };
            assert_eq!(lit(&|y, z| z == 4 && (4..10).contains(&y)), 3, "at {at}");
            assert_eq!(lit(&|y, z| z == 4 && y == 4), 0, "at {at}");
        }
    }

    #[test]
    fn joints_set_back_in_a_thin_shell_close_and_what_stands_out_of_an_edge_goes() {
        let options = SurfaceMeshOptions::default();
        // Also joints that cross at a chunk's corner.
        for at in 0..5 {
            // How many of a wall's wider cubes stand but those of its rim, a wall
            // one cube thick.
            let standing = |stands: &dyn Fn(i64, i64) -> bool| {
                let wall = world([0; 3], [EDGE * 2; 3], |[x, y, z]| {
                    u16::from(x == 1 && stands(y - at, z - at))
                });
                let wide = halved(&wall, &options);
                let places = (1..EDGE - 1).flat_map(|y| (1..EDGE - 1).map(move |z| [0, y, z]));
                places.filter(|at| slot(&wide, *at) != 0).count()
            };
            let joint = |along: i64| along.rem_euclid(5) == 3;
            assert_eq!(standing(&|y, z| !joint(y) && !joint(z)), 36, "at {at}");
            // A bar from the edge of an opening leaves no stub on it.
            let whole = standing(&|_, z| z < 5);
            assert_eq!(standing(&|y, z| z < 5 || y == 4), whole, "at {at}");
        }
    }

    #[test]
    fn a_change_makes_again_only_what_it_reaches_and_the_same_as_all() {
        let options = SurfaceMeshOptions::default();
        let cells = |hole: bool| {
            move |at: [i64; 3]| {
                let ground = at[1] < 9 + (at[0] / 3 + at[2] / 5) % 4;
                let gone = hole && (9..12).contains(&at[0]) && at[1] > 6 && at[2] < 5;
                u16::from(ground && !gone) * (1 + (chance(at) % 2) as u16)
            }
        };
        let [before, after] = [false, true].map(|hole| world([0; 3], [EDGE * 2; 3], cells(hole)));
        let held = halved(&before, &options);
        let whole = halved(&after, &options);
        let mut reached = BTreeSet::new();
        let mut again = held.clone();
        for coord in held.resident_chunks().map(|(at, _)| at) {
            let changed = |chunk| changed_cells(&before, &after, chunk);
            let held = held.get(coord);
            if let Some(made) = coarser_chunk(&after, coord, held, changed, &options) {
                let differs = changed_cells(&again, &whole, coord);
                assert_eq!(Some(made.changed), differs);
                reached.insert(coord);
                again.insert(coord, made.chunk.unwrap());
            }
        }
        assert!(reached.contains(&ChunkCoord::ORIGIN));
        for (coord, chunk) in whole.resident_chunks() {
            assert_eq!(again.get(coord), Some(chunk));
        }
    }

    /// The box around the cells of a chunk that differ between two worlds.
    fn changed_cells(
        before: &VoxelWorld,
        after: &VoxelWorld,
        chunk: ChunkCoord,
    ) -> Option<CellBox> {
        let (before, after) = (before.get(chunk)?, after.get(chunk)?);
        let differ = before
            .iter()
            .zip(after.iter())
            .filter(|(was, is)| was != is);
        let cells = differ.map(|((at, _), _)| {
            let low = [at.x, at.y, at.z].map(i64::from);
            let high = low.map(|along| along + 1);
            CellBox { low, high }
        });
        cells.reduce(CellBox::with)
    }

    #[test]
    fn a_change_reaches_what_only_meets_it_at_a_corner() {
        let options = SurfaceMeshOptions::default();
        // Two bars that cross in the last cubes of a chunk; past its corner is
        // a pane, or more bar.
        let wall = |past: u16| {
            world([0; 3], [EDGE * 2; 3], |[x, y, z]| match (x, y, z) {
                (2.., ..) => 0,
                (_, 8.., 8..) => past,
                _ => 1 + u16::from(y == 7 || z == 7),
            })
        };
        let [fine, after] = [2, 1].map(wall);
        let before = halved(&fine, &options);
        let changed = |chunk| changed_cells(&fine, &after, chunk);
        let at = ChunkCoord::new(0, 1, 1);
        let mut reached = chunks_reached(at, changed(at).unwrap(), after.grid().chunk_dims());
        assert!(reached.any(|chunk| chunk == ChunkCoord::ORIGIN));
        let held = before.get(ChunkCoord::ORIGIN);
        let again = coarser_chunk(&after, ChunkCoord::ORIGIN, held, changed, &options);
        let whole = halved(&after, &options);
        assert_eq!(again.unwrap().chunk.as_ref(), whole.get(ChunkCoord::ORIGIN));
        assert_eq!([&before, &whole].map(|wide| slot(wide, [0, 3, 3])), [2, 1]);
    }

    /// The cell faces across one plane, in fine cells: their place in it,
    /// the way they look and what they are made of.
    type Seen = BTreeSet<(i64, i64, bool, u16)>;

    fn seen(mesh: &CubeFaces, wide: i64, axis: usize, plane: i64, seen: &mut Seen) {
        for group in &mesh.groups {
            for face in &mesh.faces[group.start as usize / 6..][..group.count as usize / 6] {
                let face = CubeFace::unpack(*face);
                if face.direction.axis().index() != axis {
                    continue;
                }
                let at = |corner: [u16; 3]| -> [i64; 3] {
                    std::array::from_fn(|axis| {
                        let cell = i64::from(mesh.shape.base[axis]) + i64::from(corner[axis]);
                        (mesh.origin[axis] + cell) * wide
                    })
                };
                let [low, _, high, _] = face.corners().map(at);
                if low[axis] != plane {
                    continue;
                }
                let (u, v) = svc_cube_faces::in_plane_axes(face.direction);
                for at_u in low[u].min(high[u])..low[u].max(high[u]) {
                    for at_v in low[v].min(high[v])..low[v].max(high[v]) {
                        let positive = face.direction.is_positive();
                        seen.insert((at_u, at_v, positive, group.material_slot));
                    }
                }
            }
        }
    }

    #[test]
    fn no_gap_is_left_where_two_levels_meet() {
        let options = SurfaceMeshOptions {
            non_occluding: BTreeSet::from([GLASS]),
            vertex_occlusion: 0.5,
            ..SurfaceMeshOptions::default()
        };
        let low = [-2 * EDGE; 3];
        let high = [2 * EDGE; 3];
        // Ground and loose cubes of three stuffs, one of them see-through.
        let fine = world(low, high, |at| {
            let high = (chance([at[0], 0, at[2]]) % 5) as i64 - 2;
            let share = if at[1] < high { 90 } else { 35 };
            u16::from(chance(at) < share) * (1 + chance([at[2], at[0], at[1]]) as u16 % 3)
        });
        let mut missing = 0;
        let mut coarse = fine.clone();
        for doublings in 1..=2_u32 {
            coarse = halved(&coarse, &options);
            let wide = 1 << doublings;
            for side in Direction6::ALL {
                let axis = side.axis().index();
                // The fine chunk on this side of the plane, the wide on that.
                let mut at = [0; 3];
                at[axis] = if side.is_positive() { -1 } else { 0 };
                let coord = ChunkCoord::new(at[0], at[1], at[2]);
                let across = coord.neighbor(side);
                let covering = ChunkCoord::new(
                    across.x >> doublings,
                    across.y >> doublings,
                    across.z >> doublings,
                );
                let cubes = |mesh: VoxelMesh| match mesh {
                    VoxelMesh::Cubes(cubes) => *cubes,
                    VoxelMesh::Triangles(_) => unreachable!("cubes alone"),
                };
                let meshed = |world, coord| {
                    let chunk = mesh_voxel_chunk(world, coord, &options).unwrap();
                    cubes(chunk.unwrap().mesh)
                };
                let mut drawn = Seen::new();
                seen(&meshed(&fine, coord), 1, axis, 0, &mut drawn);
                seen(&meshed(&coarse, covering), wide, axis, 0, &mut drawn);
                let seam = mesh_level_seam((&fine, coord), side, (&coarse, doublings), &options);
                let seam = cubes(seam.expect("two levels differ").unwrap());
                let before = drawn.clone();
                seen(&seam, 1, axis, 0, &mut drawn);
                missing += drawn.len() - before.len();
                let (u_axis, v_axis) = svc_cube_faces::in_plane_axes(side);
                for u in 0..EDGE {
                    for v in 0..EDGE {
                        let place = |along| {
                            let mut cell = [0; 3];
                            (cell[axis], cell[u_axis], cell[v_axis]) = (along, u, v);
                            cell
                        };
                        let beyond = if side.is_positive() { 0 } else { -1 };
                        let near = slot(&fine, place(-1 - beyond));
                        let far = slot(&coarse, place(beyond).map(|cell| cell >> doublings));
                        for (own, other, way) in [
                            (near, far, side.is_positive()),
                            (far, near, !side.is_positive()),
                        ] {
                            let open = own != 0 && (other == 0 || !options.hides(own, other));
                            if open {
                                assert!(drawn.contains(&(u, v, way, own)), "{side:?} {u} {v}");
                            }
                        }
                    }
                }
                // It lies where the chunk does and adds nothing drawn already.
                let area: i64 = seam
                    .faces
                    .iter()
                    .map(|face| CubeFace::unpack(*face).sides)
                    .map(|[u, v]| i64::from(u) * i64::from(v))
                    .sum();
                assert_eq!(area as usize, drawn.len() - before.len());
                let streams = CubeMesh {
                    faces: &seam.faces,
                    shape: seam.shape,
                }
                .streams();
                let plane = if side.is_positive() { EDGE as f32 } else { 0.0 };
                assert!(streams
                    .positions
                    .iter()
                    .skip(axis)
                    .step_by(3)
                    .all(|along| *along == plane));
            }
        }
        assert!(missing > 100, "{missing}");
    }
}
