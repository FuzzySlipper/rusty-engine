//! Cubes drawn with relief: in cubes half as wide, some of which are cut away
//! on the sides that show. What stands, collides, is picked and is saved stays
//! the whole cubes; the half ones are made for a drawing and go with it.
//!
//! What is cut is a picture of its material's, laid on each flat patch as a
//! frame is on a window: its corners on the patch's corners, its edges along
//! the patch's edges and its middle over and over between them. So it follows
//! whatever is built, and what is shot open has its frame anew. Where the
//! patch turns about a cube's corner that is left whole, so a line of cubes
//! laid diagonally stays one.
//!
//! A cell of a reconstructed material has no relief and hides what is behind
//! it. Its surface has no side toward a cube, so a half cube against it stays.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use core_space::{ChunkCoord, Direction6, LocalVoxelRegion};
use core_voxel::{SideCover, VoxelShape, VoxelValue};
use svc_cube_faces::{in_plane_axes, CubeShape};
use svc_spatial::VoxelWorld;
use svc_volume::{CellRow, VoxelChunk};

use crate::{
    binary, greedy_merge_faces, occlusion, CubeFaces, Face, MeshError, SurfaceMeshOptions,
    OPEN_CORNERS,
};

/// How many cubes past the drawn ones their relief reads: half the widest
/// border and what is before the last of those, and one for a cube beside the
/// drawn ones.
pub const RELIEF_REACH: usize = MAX_BORDER / 2 + 2;

/// The widest border of a picture, in half cubes.
pub const MAX_BORDER: usize = 8;

/// A chip runs for so many half cubes, and some of those stay.
const CHIP_LENGTH: i64 = 3;
const CHIPPED_IN_A_CHIP: f32 = 0.8;

/// What is cut from the sides of a material's cubes, one half cube deep.
#[derive(Debug, Clone, PartialEq)]
pub struct CubeRelief {
    width: usize,
    /// Whether a half cube is cut, by rows from the top one, each from the
    /// left.
    cut: Vec<bool>,
    border: usize,
    wear: f32,
}

impl CubeRelief {
    /// A picture `width` half cubes wide. `border` of it on each side is for
    /// a patch's edges, at most [`MAX_BORDER`] and less than half the picture;
    /// `wear` is the share of the outer edges that is chipped. `None` for one
    /// without a whole row.
    pub fn new(width: usize, cut: Vec<bool>, border: usize, wear: f32) -> Option<Self> {
        let height = cut.len().checked_div(width)?;
        (height > 0 && cut.len() == width * height).then(|| Self {
            width,
            border: border.min(MAX_BORDER).min((width.min(height) - 1) / 2),
            wear: wear.clamp(0.0, 1.0),
            cut,
        })
    }

    fn height(&self) -> usize {
        self.cut.len() / self.width
    }
}

/// The relief of each material that has any. Materials with equal pictures
/// share one, and cubes of theirs side by side are one patch.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reliefs {
    pictures: Vec<Arc<CubeRelief>>,
    /// By material slot, which picture.
    slots: BTreeMap<u16, u8>,
}

impl Reliefs {
    /// The relief of each material slot. A 256th picture is left out.
    pub fn of(slots: impl IntoIterator<Item = (u16, Arc<CubeRelief>)>) -> Self {
        let mut reliefs = Self::default();
        for (slot, relief) in slots {
            let known = reliefs.pictures.iter().position(|known| *known == relief);
            let at = known.unwrap_or(reliefs.pictures.len());
            // Pictures are named from 1 in a byte.
            let Some(at) = u8::try_from(at).ok().filter(|at| *at < u8::MAX) else {
                continue;
            };
            if known.is_none() {
                reliefs.pictures.push(relief);
            }
            reliefs.slots.insert(slot, at);
        }
        reliefs
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Whether cubes of a material slot have relief.
    pub fn shows_on(&self, slot: u16) -> bool {
        self.slots.contains_key(&slot)
    }

    /// Whether any of `cells` may have relief: quick, and true for a grid that
    /// had such a cell and lost it.
    pub fn may_show_on(&self, cells: &VoxelChunk) -> bool {
        self.may_show_on_cubes(cells, |_| true)
    }

    /// [`Self::may_show_on`] for a scene some of whose materials may be
    /// reconstructed, which have none.
    pub fn may_show_in(&self, cells: &VoxelChunk, options: &SurfaceMeshOptions) -> bool {
        self.may_show_on_cubes(cells, |slot| options.is_cube(slot))
    }

    fn may_show_on_cubes(&self, cells: &VoxelChunk, is_cube: impl Fn(u16) -> bool) -> bool {
        cells.may_hold(|value| {
            let slot = value.material().map(|slot| slot.raw());
            slot.is_some_and(|slot| self.slots.contains_key(&slot) && is_cube(slot))
        })
    }
}

/// A chunk with its relief.
#[derive(Debug)]
pub struct ReliefMesh {
    pub mesh: Option<CubeFaces>,
    /// By [`Direction6::ALL`], the faces of what is beside it that show where
    /// a half cube is cut: they are missing where that is drawn without
    /// relief.
    pub seams: [Option<CubeFaces>; 6],
}

fn chance(of: [i64; 3], seed: u32) -> f32 {
    let mut h = (of[0] as u32).wrapping_mul(0x9e37_79b1)
        ^ (of[1] as u32).wrapping_mul(0x85eb_ca77)
        ^ (of[2] as u32).wrapping_mul(0xc2b2_ae3d)
        ^ seed.wrapping_mul(0x27d4_eb2f);
    h = (h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d);
    h = (h ^ (h >> 12)).wrapping_mul(0x297a_2d39);
    (h ^ (h >> 15)) as f32 / u32::MAX as f32
}

/// Largest scratch capacities kept on a worker thread between calls: covers
/// 64³ chunks (`76³` around, `130³` halves) while releasing one-off huge grids.
const MAX_RETAINED_AROUND: usize = (64 + 2 * RELIEF_REACH).pow(3);
const MAX_RETAINED_HALVES: usize = (2usize * 64 + 2).pow(3);

#[derive(Default)]
struct Scratch {
    around_cells: Vec<VoxelValue>,
    around_picture: Vec<u8>,
    around_open: Vec<bool>,
    halves_cells: Vec<VoxelValue>,
}

thread_local! {
    static SCRATCH: RefCell<Scratch> = RefCell::new(Scratch::default());
}

fn with_scratch<R>(run: impl FnOnce(&mut Scratch) -> R) -> R {
    SCRATCH.with_borrow_mut(|scratch| {
        let out = run(scratch);
        if scratch.around_cells.capacity() > MAX_RETAINED_AROUND {
            scratch.around_cells = Vec::new();
            scratch.around_picture = Vec::new();
            scratch.around_open = Vec::new();
        }
        if scratch.halves_cells.capacity() > MAX_RETAINED_HALVES {
            scratch.halves_cells = Vec::new();
        }
        out
    })
}

fn prepare<T: Copy>(buf: &mut Vec<T>, count: usize, value: T) -> &mut [T] {
    buf.clear();
    buf.resize(count, value);
    buf.as_mut_slice()
}

/// A box of cubes and those within [`RELIEF_REACH`] about it.
struct Around<'a> {
    reliefs: &'a Reliefs,
    options: &'a SurfaceMeshOptions,
    /// Whether any cell is of a reconstructed material.
    has_smooth: bool,
    size: [usize; 3],
    /// `size` with those about it.
    edges: [usize; 3],
    /// The address of the box's first cube, by which pictures are placed.
    first: [i64; 3],
    cells: &'a mut [VoxelValue],
    /// One more than the picture of each; 0 for none.
    picture: &'a mut [u8],
    /// Whether what is beside it shows a side there.
    open: &'a mut [bool],
}

impl<'a> Around<'a> {
    fn new(
        reliefs: &'a Reliefs,
        options: &'a SurfaceMeshOptions,
        size: [usize; 3],
        first: [i64; 3],
        cells: &'a mut Vec<VoxelValue>,
        picture: &'a mut Vec<u8>,
        open: &'a mut Vec<bool>,
    ) -> Self {
        let edges = size.map(|edge| edge + 2 * RELIEF_REACH);
        let count = edges.iter().product();
        Self {
            reliefs,
            options,
            has_smooth: false,
            size,
            edges,
            first,
            cells: prepare(cells, count, VoxelValue::EMPTY),
            picture: prepare(picture, count, 0),
            open: prepare(open, count, true),
        }
    }

    /// Put in the cells `from` of a grid whose first cell is `at` from the
    /// box's, as far as there is room.
    fn put(&mut self, grid: &VoxelChunk, at: [i64; 3]) {
        let reach = RELIEF_REACH as i64;
        let dims = grid.dims().to_array();
        let from: [Range<i64>; 3] = std::array::from_fn(|axis| {
            let low = (-reach - at[axis]).max(0);
            let high = (self.size[axis] as i64 + reach - at[axis]).min(i64::from(dims[axis]));
            low..high.max(low)
        });
        if from.iter().any(Range::is_empty) {
            return;
        }
        let [xs, ys, zs] = from;
        for z in zs {
            for y in ys.clone() {
                let mut to = self.index([at[0] + xs.start, at[1] + y, at[2] + z]);
                let row = grid.row(y as u32, z as u32);
                for (value, count) in row.columns(xs.start as usize..xs.end as usize).runs() {
                    if let Some(slot) = value.material() {
                        let slot = slot.raw();
                        let is_smooth = !self.options.is_cube(slot);
                        self.has_smooth |= is_smooth;
                        let (is_cut, see_through) = (
                            !value.state().shape().is_cube(),
                            self.options.non_occluding.contains(&slot),
                        );
                        // A cell that is cut has no relief, and what it
                        // stands against keeps its side whole.
                        let picture = (self.reliefs.slots.get(&slot))
                            .filter(|_| !is_cut && !is_smooth)
                            .map_or(0, |at| at + 1);
                        // Glass is drawn whole, and so are its halves. Of a
                        // reconstructed cell only that it is there counts.
                        let value = if is_cut && (see_through || is_smooth) {
                            value.with_state(value.state().plain())
                        } else {
                            value
                        };
                        self.cells[to..to + count].fill(value);
                        self.picture[to..to + count].fill(picture);
                        self.open[to..to + count].fill(see_through);
                    }
                    to += count;
                }
            }
        }
    }

    fn index(&self, at: [i64; 3]) -> usize {
        let [x, y, z] = at.map(|edge| (edge + RELIEF_REACH as i64) as usize);
        x + self.edges[0] * (y + self.edges[1] * z)
    }

    fn step(&self, axis: usize) -> isize {
        [1, self.edges[0], self.edges[0] * self.edges[1]][axis] as isize
    }

    fn step_to(&self, side: Direction6) -> isize {
        let step = self.step(side.axis().index());
        if side.is_positive() {
            step
        } else {
            -step
        }
    }

    /// How many cubes the patch goes on from `at` by `step`, as far as its
    /// picture's border reads.
    fn goes_on(&self, at: usize, step: isize, out: isize) -> usize {
        let picture = self.picture[at];
        (1..=self.picture(at).border.div_ceil(2))
            .take_while(|by| {
                let there = at.wrapping_add_signed(step * *by as isize);
                self.picture[there] == picture && self.open[there.wrapping_add_signed(out)]
            })
            .count()
    }

    /// Whether the patch turns about a corner of the cube, as it does on both
    /// sides of a diagonal line of cubes: its edge passes by there though the
    /// patch goes on both ways.
    fn turns(&self, at: usize, side: Direction6) -> bool {
        let (u, v) = in_plane_axes(side);
        let out = self.step_to(side);
        let is_patch = |step: isize| {
            let there = at.wrapping_add_signed(step);
            self.picture[there] == self.picture[at] && self.open[there.wrapping_add_signed(out)]
        };
        let us = [-self.step(u), self.step(u)].map(|step| (step, is_patch(step)));
        let vs = [-self.step(v), self.step(v)].map(|step| (step, is_patch(step)));
        let mut corners = us.iter().flat_map(|u| vs.iter().map(move |v| (u, v)));
        corners.any(|((u, u_is), (v, v_is))| *u_is && *v_is && !is_patch(u + v))
    }

    /// Whether a cell is one of a reconstructed material that hides what is
    /// behind it.
    fn is_smooth(&self, at: usize) -> bool {
        let slot = self.cells[at].material().map(|slot| slot.raw());
        !self.open[at] && slot.is_some_and(|slot| !self.options.is_cube(slot))
    }

    /// The sides of a cell with such a one against them.
    fn against_smooth(&self, at: usize) -> [bool; 6] {
        if !self.has_smooth {
            return [false; 6];
        }
        Direction6::ALL.map(|side| self.is_smooth(at.wrapping_add_signed(self.step_to(side))))
    }

    fn picture(&self, at: usize) -> &CubeRelief {
        &self.reliefs.pictures[usize::from(self.picture[at]) - 1]
    }

    /// Which half cubes of a side of a cube its picture cuts, by `u + 2 * v`
    /// along the side's plane.
    fn cut(&self, cube: [i64; 3], at: usize, side: Direction6) -> [bool; 4] {
        let relief = self.picture(at);
        let (u_axis, v_axis) = in_plane_axes(side);
        let out = self.step_to(side);
        // The picture stands upright on the sides.
        let (across, up) = if u_axis == 1 {
            (v_axis, u_axis)
        } else {
            (u_axis, v_axis)
        };
        let along = |axis: usize, length: usize| {
            let border = relief.border;
            let lows = 2 * self.goes_on(at, -self.step(axis), out);
            let highs = 2 * self.goes_on(at, self.step(axis), out);
            [0, 1].map(|half| {
                let (low, high) = (lows + half, highs + 1 - half);
                if low < border && low <= high {
                    low
                } else if high < border {
                    length - 1 - high
                } else {
                    let place = 2 * (self.first[axis] + cube[axis]) + half as i64;
                    border + place.rem_euclid((length - 2 * border) as i64) as usize
                }
            })
        };
        let columns = along(across, relief.width);
        let rows = along(up, relief.height()).map(|row| relief.height() - 1 - row);
        std::array::from_fn(|part| {
            let (u, v) = (part & 1, part >> 1);
            let (column, row) = if u_axis == 1 { (v, u) } else { (u, v) };
            relief.cut[columns[column] + relief.width * rows[row]]
        })
    }

    /// Which of a cube's eight halves are cut, one that shows and has a
    /// picture.
    fn halves_cut(&self, cube: [i64; 3], at: usize, shows: [bool; 6]) -> [bool; 8] {
        // A side whose other side shows too is left: it would be cut through.
        let cuts: [Option<[bool; 4]>; 6] = std::array::from_fn(|side| {
            (shows[side] && !shows[side ^ 1]).then(|| {
                let side = Direction6::ALL[side];
                let cut = self.cut(cube, at, side);
                if cut != [false; 4] && self.turns(at, side) {
                    return [false; 4];
                }
                cut
            })
        });
        let relief = self.picture(at);
        let held = self.against_smooth(at);
        std::array::from_fn(|part| {
            let half = [part & 1, part >> 1 & 1, part >> 2];
            let is_held = Direction6::ALL.into_iter().any(|side| {
                held[side as usize] && (half[side.axis().index()] == 1) == side.is_positive()
            });
            if is_held {
                return false;
            }
            let (mut seen, mut pictured, mut cut) = (0, 0, 0);
            for (index, side) in Direction6::ALL.into_iter().enumerate() {
                let axis = side.axis().index();
                if !shows[index] || (half[axis] == 1) != side.is_positive() {
                    continue;
                }
                seen += 1;
                let (u, v) = in_plane_axes(side);
                if let Some(picture) = &cuts[index] {
                    pictured += 1;
                    cut += usize::from(picture[half[u] + 2 * half[v]]);
                }
            }
            // An edge stays where only one of its sides is cut.
            if seen == 0 || cut == seen {
                return seen > 0;
            }
            if (seen, pictured) != (2, 2) || relief.wear == 0.0 {
                return false;
            }
            let place: [i64; 3] =
                std::array::from_fn(|axis| 2 * (self.first[axis] + cube[axis]) + half[axis] as i64);
            let chip = place.map(|edge| edge.div_euclid(CHIP_LENGTH));
            chance(chip, 7) < relief.wear && chance(place, 11) < CHIPPED_IN_A_CHIP
        })
    }

    /// Expand the whole cubes into `cells` (with a 1-half-cube halo), without
    /// cutting any relief.
    fn fill_halves<'b>(&self, cells: &'b mut Vec<VoxelValue>) -> Halves<'b> {
        let edges = self.size.map(|edge| 2 * edge + 2);
        let halves = Halves {
            edges,
            cells: prepare(cells, edges.iter().product(), VoxelValue::EMPTY),
        };
        let last = self.size.map(|edge| edge as i64);
        for z in -1..=last[2] {
            for y in -1..=last[1] {
                let row = self.index([-1, y, z]);
                let cells = row..row + self.size[0] + 2;
                for (value, xs) in runs(&self.cells[cells]).filter(|(value, _)| value.is_solid()) {
                    let shape = value.state().shape();
                    if !shape.is_cube() {
                        // Its halves have its shape between them.
                        for (x, part) in xs.flat_map(|x| (0..8_u8).map(move |part| (x, part))) {
                            let [dx, dy, dz] = [0, 1, 2].map(|axis| i64::from(part >> axis & 1));
                            let half = [2 * (x as i64 - 1) + dx, 2 * y + dy, 2 * z + dz];
                            // One open toward a reconstructed cell is whole,
                            // as without relief.
                            let held = self.against_smooth(row + x);
                            let is_whole = Direction6::ALL.into_iter().any(|side| {
                                let (axis, far) = (side.axis().index(), side.is_positive());
                                held[side as usize] && shape.side(axis, far) != SideCover::Whole
                            });
                            let shape = if is_whole { VoxelShape::CUBE } else { shape };
                            let (Some(at), Some(shape)) = (halves.index(half), shape.half(part))
                            else {
                                continue;
                            };
                            let state = value.state().with_shape(shape);
                            halves.cells[at] = value.with_state(state);
                        }
                        continue;
                    }
                    let from = (2 * xs.start).saturating_sub(1);
                    let to = (2 * xs.end - 1).min(edges[0]);
                    for part in 0..4 {
                        let [y, z] = [2 * y + (part & 1), 2 * z + (part >> 1)];
                        if let Some(row) = halves.row(y, z) {
                            halves.cells[row + from..row + to].fill(value);
                        }
                    }
                }
            }
        }
        halves
    }

    /// The box in half cubes, with one about it, or `None` when 0 half cubes
    /// were cut anywhere inside the box or its 1-half-cube halo.
    fn halves_if_cut<'b>(&self, cells: &'b mut Vec<VoxelValue>) -> Option<Halves<'b>> {
        let edges = self.size.map(|edge| 2 * edge + 2);
        let last = self.size.map(|edge| edge as i64);
        let sides = Direction6::ALL.map(|side| self.step_to(side));
        let mut halves: Option<Halves<'b>> = None;
        let mut cells = Some(cells);
        for z in -1..=last[2] {
            for y in -1..=last[1] {
                let row = self.index([-1, y, z]);
                let range = row..row + self.size[0] + 2;
                for (x, at) in (-1..).zip(range) {
                    if self.picture[at] == 0 {
                        continue;
                    }
                    let shows = sides.map(|side| self.open[at.wrapping_add_signed(side)]);
                    // Most are within a wall.
                    if shows == [false; 6] {
                        continue;
                    }
                    let cut = self.halves_cut([x, y, z], at, shows);
                    for part in (0..8_i64).filter(|part| cut[*part as usize]) {
                        let half = [
                            2 * x + (part & 1),
                            2 * y + (part >> 1 & 1),
                            2 * z + (part >> 2),
                        ];
                        let in_bounds = (0..3).all(|axis| {
                            usize::try_from(half[axis] + 1).is_ok_and(|c| c < edges[axis])
                        });
                        if !in_bounds {
                            continue;
                        }
                        let halves = halves.get_or_insert_with(|| {
                            self.fill_halves(cells.take().expect("initialized once"))
                        });
                        if let Some(at) = halves.index(half) {
                            halves.cells[at] = VoxelValue::EMPTY;
                        }
                    }
                }
            }
        }
        halves
    }

    /// Mesh the uncut whole-cube box directly on whole-cell bitboards (`u64`
    /// for 32³ chunks instead of `u128` 66³ half-cube bitboards).
    fn mesh_whole(
        &self,
        base: [i32; 3],
        cell_size: f64,
        options: &SurfaceMeshOptions,
    ) -> Result<Option<CubeFaces>, MeshError> {
        let shaded = options.vertex_occlusion > 0.0;
        let parts = self.size.map(|edge| edge.div_ceil(binary::MAX_EDGE));
        let spans = |axis: usize| {
            let wide = self.size[axis].div_ceil(parts[axis]);
            (0..parts[axis]).map(move |part| part * wide..((part + 1) * wide).min(self.size[axis]))
        };
        let shape = CubeShape {
            base: [0; 3],
            cell_size,
            tile_scale: 1.0,
            corner_light: shaded.then(|| occlusion::corner_light(options.vertex_occlusion)),
            brighter_diagonal: false,
        };
        let mut meshes = Vec::new();
        for zs in spans(2) {
            for ys in spans(1) {
                for xs in spans(0) {
                    let spans = [&xs, &ys, &zs];
                    let faces = binary::with_boards(spans.map(|span| span.len()), |boards| {
                        for z in 0..zs.len() + 2 {
                            for y in 0..ys.len() + 2 {
                                let row = self.index([
                                    xs.start as i64 - 1,
                                    (ys.start + y) as i64 - 1,
                                    (zs.start + z) as i64 - 1,
                                ]);
                                let cells = &self.cells[row..row + xs.len() + 2];
                                boards.put_row([0, y, z], CellRow::of(cells), options);
                            }
                        }
                        boards.faces(shaded)
                    });
                    if faces.quads.is_empty() {
                        continue;
                    }
                    meshes.push(CubeFaces::of(
                        &faces.quads,
                        CubeShape {
                            base: spans.map(|span| span.start as i32),
                            ..shape
                        },
                        [0; 3],
                        [faces.source_faces, faces.faces_culled],
                        options.limits,
                    )?);
                }
            }
        }
        CubeFaces::joined(meshes, base.map(|edge| -edge), options.limits)
    }
}

/// The runs of like values in a row, with where they are.
fn runs(row: &[VoxelValue]) -> impl Iterator<Item = (VoxelValue, Range<usize>)> + '_ {
    let mut at = 0;
    row.chunk_by(|one, other| one == other).map(move |run| {
        let from = at;
        at += run.len();
        (run[0], from..at)
    })
}

/// A box of half cubes, with one about it.
struct Halves<'a> {
    /// With those about it.
    edges: [usize; 3],
    cells: &'a mut [VoxelValue],
}

impl Halves<'_> {
    /// Where the row at `y` and `z` starts, one before the box.
    fn row(&self, y: i64, z: i64) -> Option<usize> {
        let [y, z] = [usize::try_from(y + 1).ok()?, usize::try_from(z + 1).ok()?];
        (y < self.edges[1] && z < self.edges[2]).then_some(self.edges[0] * (y + self.edges[1] * z))
    }

    fn index(&self, [x, y, z]: [i64; 3]) -> Option<usize> {
        let x = usize::try_from(x + 1).ok().filter(|x| *x < self.edges[0])?;
        Some(self.row(y, z)? + x)
    }

    /// The faces of the box, whose first half cube is `base` from its mesh's
    /// origin.
    fn mesh(
        &self,
        base: [i32; 3],
        cell_size: f64,
        options: &SurfaceMeshOptions,
    ) -> Result<Option<CubeFaces>, MeshError> {
        let shaded = options.vertex_occlusion > 0.0;
        let size = self.edges.map(|edge| edge - 2);
        // Each in parts the boards have room for.
        let parts = size.map(|edge| edge.div_ceil(binary::MAX_EDGE));
        let spans = |axis: usize| {
            let wide = size[axis].div_ceil(parts[axis]);
            (0..parts[axis]).map(move |part| part * wide..((part + 1) * wide).min(size[axis]))
        };
        let mut meshes = Vec::new();
        for zs in spans(2) {
            for ys in spans(1) {
                for xs in spans(0) {
                    let spans = [&xs, &ys, &zs];
                    let faces = binary::with_boards(spans.map(|span| span.len()), |boards| {
                        for z in 0..zs.len() + 2 {
                            for y in 0..ys.len() + 2 {
                                let row =
                                    self.edges[0] * (ys.start + y + self.edges[1] * (zs.start + z));
                                let cells = &self.cells[row + xs.start..row + xs.end + 2];
                                boards.put_row([0, y, z], CellRow::of(cells), options);
                            }
                        }
                        boards.faces(shaded)
                    });
                    if faces.quads.is_empty() {
                        continue;
                    }
                    meshes.push(CubeFaces::of(
                        &faces.quads,
                        CubeShape {
                            base: spans.map(|span| span.start as i32),
                            ..half_shape(cell_size, options)
                        },
                        [0; 3],
                        [faces.source_faces, faces.faces_culled],
                        options.limits,
                    )?);
                }
            }
        }
        CubeFaces::joined(meshes, base.map(|edge| -edge), options.limits)
    }
}

/// What the faces of half cubes in a grid of `cell_size` share.
fn half_shape(cell_size: f64, options: &SurfaceMeshOptions) -> CubeShape {
    CubeShape {
        base: [0; 3],
        cell_size: cell_size / 2.0,
        tile_scale: 0.5,
        corner_light: (options.vertex_occlusion > 0.0)
            .then(|| occlusion::corner_light(options.vertex_occlusion)),
        brighter_diagonal: false,
    }
}

fn populate_chunk_around<'a>(
    world: &VoxelWorld,
    coord: ChunkCoord,
    reliefs: &'a Reliefs,
    options: &'a SurfaceMeshOptions,
    around_cells: &'a mut Vec<VoxelValue>,
    around_picture: &'a mut Vec<u8>,
    around_open: &'a mut Vec<bool>,
) -> (Around<'a>, [i64; 3], f64) {
    let grid = world.grid();
    let size = grid.chunk_dims().to_array().map(|edge| edge as usize);
    let first = grid.chunk_origin_voxel(coord).to_array();
    let mut around = Around::new(
        reliefs,
        options,
        size,
        first,
        around_cells,
        around_picture,
        around_open,
    );
    let steps = size.map(|edge| {
        let chunks = RELIEF_REACH.div_ceil(edge) as i64;
        -chunks..=chunks
    });
    for z in steps[2].clone() {
        for y in steps[1].clone() {
            for x in steps[0].clone() {
                let there = ChunkCoord::new(coord.x + x, coord.y + y, coord.z + z);
                if let Some(chunk) = world.get(there).filter(|chunk| !chunk.is_empty()) {
                    let by = [x, y, z];
                    around.put(
                        chunk,
                        std::array::from_fn(|axis| by[axis] * size[axis] as i64),
                    );
                }
            }
        }
    }
    (around, first, grid.voxel_size())
}

impl ReliefMesh {
    /// Mesh a chunk with its relief only if at least one half cube was cut
    /// inside it or its 1-half-cube border; returns `Ok(None)` without running
    /// any greedy meshing or seam scan when the chunk is completely uncut so
    /// callers that already hold the plain whole-cube chunk mesh can keep it.
    pub fn for_chunk_if_cut(
        world: &VoxelWorld,
        coord: ChunkCoord,
        reliefs: &Reliefs,
        options: &SurfaceMeshOptions,
    ) -> Option<Result<Option<Self>, MeshError>> {
        world.get(coord)?;
        with_scratch(|scratch| {
            let (around, first, voxel_size) = populate_chunk_around(
                world,
                coord,
                reliefs,
                options,
                &mut scratch.around_cells,
                &mut scratch.around_picture,
                &mut scratch.around_open,
            );
            let Some(halves) = around.halves_if_cut(&mut scratch.halves_cells) else {
                return Some(Ok(None));
            };
            let mesh = halves.mesh([0; 3], voxel_size, options);
            Some(mesh.map(|mesh| {
                Some(ReliefMesh {
                    mesh: mesh.map(|mut mesh| {
                        mesh.origin = first;
                        mesh
                    }),
                    seams: seams(&around, &halves, voxel_size, options),
                })
            }))
        })
    }
}

/// Mesh the cubes of a chunk with their relief, placed as its own mesh is. `None` for one that is not there.
pub fn mesh_relief_chunk(
    world: &VoxelWorld,
    coord: ChunkCoord,
    reliefs: &Reliefs,
    options: &SurfaceMeshOptions,
) -> Option<Result<ReliefMesh, MeshError>> {
    world.get(coord)?;
    with_scratch(|scratch| {
        let (around, first, voxel_size) = populate_chunk_around(
            world,
            coord,
            reliefs,
            options,
            &mut scratch.around_cells,
            &mut scratch.around_picture,
            &mut scratch.around_open,
        );
        match around.halves_if_cut(&mut scratch.halves_cells) {
            Some(halves) => {
                let mesh = halves.mesh([0; 3], voxel_size, options);
                Some(mesh.map(|mesh| ReliefMesh {
                    mesh: mesh.map(|mut mesh| {
                        mesh.origin = first;
                        mesh
                    }),
                    seams: seams(&around, &halves, voxel_size, options),
                }))
            }
            None => {
                let mesh = around.mesh_whole([0; 3], voxel_size, options);
                Some(mesh.map(|mesh| ReliefMesh {
                    mesh: mesh.map(|mut mesh| {
                        mesh.origin = first;
                        mesh
                    }),
                    seams: std::array::from_fn(|_| None),
                }))
            }
        }
    })
}

/// Mesh the cells of one region of a grid with nothing beyond it with their
/// relief, as [`crate::mesh_cube_region`] does without. `address` is the
/// address its first cell has, by which pictures are placed. A region reads
/// [`RELIEF_REACH`] cells around itself.
pub fn mesh_relief_region(
    cells: &VoxelChunk,
    region: LocalVoxelRegion,
    cell_size: f64,
    address: [i64; 3],
    reliefs: &Reliefs,
    options: &SurfaceMeshOptions,
) -> Result<Option<CubeFaces>, MeshError> {
    let low = region.min.to_array().map(i64::from);
    let size = region.size().map(|edge| edge as usize);
    if size.contains(&0) {
        return Ok(None);
    }
    let first = std::array::from_fn(|axis| address[axis] + low[axis]);
    let base = low.map(|edge| 2 * edge as i32);
    let mesh = with_scratch(|scratch| {
        let mut around = Around::new(
            reliefs,
            options,
            size,
            first,
            &mut scratch.around_cells,
            &mut scratch.around_picture,
            &mut scratch.around_open,
        );
        around.put(cells, low.map(|edge| -edge));
        match around.halves_if_cut(&mut scratch.halves_cells) {
            Some(halves) => halves.mesh(base, cell_size, options),
            None => around.mesh_whole(low.map(|edge| edge as i32), cell_size, options),
        }
    })?;
    Ok(mesh.map(|mut mesh| {
        mesh.shape.brighter_diagonal = options.vertex_occlusion > 0.0;
        // Its pictures are placed from the grid's first cell, as without.
        mesh.origin = [0; 3];
        mesh
    }))
}

/// The most cells along an edge of a grid that [`mesh_relief_grid`] takes: a
/// face counts half ones.
pub const RELIEF_GRID_MAX_EDGE: u32 = svc_cube_faces::MAX_EDGE / 2;

/// Mesh all of a grid with its relief as one mesh, as [`crate::mesh_cube_grid`]
/// does without. `address` is the address its first cell has, by which
/// pictures are placed. A grid with an edge above [`RELIEF_GRID_MAX_EDGE`] is
/// refused.
pub fn mesh_relief_grid(
    cells: &VoxelChunk,
    foot: [i32; 3],
    cell_size: f64,
    address: [i64; 3],
    reliefs: &Reliefs,
    options: &SurfaceMeshOptions,
) -> Result<Option<CubeFaces>, MeshError> {
    let dims = cells.dims().to_array();
    if dims.iter().any(|edge| *edge > RELIEF_GRID_MAX_EDGE) {
        return Err(MeshError::CoordinateRangeTooLarge);
    }
    let base = foot.map(|cell| -2 * cell);
    let mesh = with_scratch(|scratch| {
        let mut around = Around::new(
            reliefs,
            options,
            dims.map(|edge| edge as usize),
            address,
            &mut scratch.around_cells,
            &mut scratch.around_picture,
            &mut scratch.around_open,
        );
        around.put(cells, [0; 3]);
        match around.halves_if_cut(&mut scratch.halves_cells) {
            Some(halves) => halves.mesh(base, cell_size, options),
            None => around.mesh_whole(foot.map(|cell| -cell), cell_size, options),
        }
    })?;
    Ok(mesh.map(|mut mesh| {
        mesh.shape.brighter_diagonal = options.vertex_occlusion > 0.0;
        mesh.origin = foot.map(i64::from);
        mesh
    }))
}

/// The cells of one region of a grid with nothing beyond it in half cubes,
/// with their relief: twice as many along each edge, X-fastest. As
/// [`mesh_relief_region`] else.
pub fn relief_cells(
    cells: &VoxelChunk,
    region: LocalVoxelRegion,
    address: [i64; 3],
    reliefs: &Reliefs,
    options: &SurfaceMeshOptions,
) -> Vec<VoxelValue> {
    let low = region.min.to_array().map(i64::from);
    let size = region.size().map(|edge| edge as usize);
    if size.contains(&0) {
        return Vec::new();
    }
    let first = std::array::from_fn(|axis| address[axis] + low[axis]);
    with_scratch(|scratch| {
        let mut around = Around::new(
            reliefs,
            options,
            size,
            first,
            &mut scratch.around_cells,
            &mut scratch.around_picture,
            &mut scratch.around_open,
        );
        around.put(cells, low.map(|edge| -edge));
        let [x, y, z] = size.map(|edge| 2 * edge);
        let mut values = Vec::with_capacity(x * y * z);
        if let Some(halves) = around.halves_if_cut(&mut scratch.halves_cells) {
            for row in (0..z as i64).flat_map(|z| (0..y as i64).map(move |y| (y, z))) {
                let row = halves.row(row.0, row.1).expect("a row of the box") + 1;
                values.extend_from_slice(&halves.cells[row..row + x]);
            }
        } else {
            for cz in 0..size[2] as i64 {
                for _half_z in 0..2 {
                    for cy in 0..size[1] as i64 {
                        let start = around.index([0, cy, cz]);
                        let row = &around.cells[start..start + size[0]];
                        for _half_y in 0..2 {
                            for &value in row {
                                values.push(value);
                                values.push(value);
                            }
                        }
                    }
                }
            }
        }
        values
    })
}

/// The faces of what is beside a chunk that a half cube cut from it shows,
/// where that has no relief.
fn seams(
    around: &Around<'_>,
    halves: &Halves<'_>,
    cell_size: f64,
    options: &SurfaceMeshOptions,
) -> [Option<CubeFaces>; 6] {
    let last = around.size.map(|edge| 2 * edge as i64 - 1);
    Direction6::ALL.map(|side| {
        let axis = side.axis().index();
        let (u_axis, v_axis) = in_plane_axes(side);
        let (border, step) = if side.is_positive() {
            (last[axis], 1)
        } else {
            (0, -1)
        };
        let toward = Direction6::ALL[side as usize ^ 1];
        let mut faces = Vec::new();
        for v in 0..=last[v_axis] {
            for u in 0..=last[u_axis] {
                let mut half = [border; 3];
                half[u_axis] = u;
                half[v_axis] = v;
                let whole = around.index(half.map(|edge| edge >> 1));
                let at = halves.index(half).expect("in the box");
                if around.picture[whole] == 0 || halves.cells[at].is_solid() {
                    continue;
                }
                half[axis] += step;
                let beyond = around.cells[around.index(half.map(|edge| edge >> 1))];
                // A reconstructed surface has no side toward a cube.
                if let Some(slot) = (beyond.material()).filter(|slot| options.is_cube(slot.raw())) {
                    faces.push(Face {
                        state: beyond.state().plain().raw(),
                        slot: slot.raw(),
                        // One in from the mesh's base, which is one out.
                        coordinate: half.map(|edge| edge + 1),
                        dir: toward,
                        occlusion: OPEN_CORNERS,
                    });
                }
            }
        }
        if faces.is_empty() {
            return None;
        }
        let count = faces.len() as u32;
        let shape = CubeShape {
            base: [-1; 3],
            ..half_shape(cell_size, options)
        };
        let quads = greedy_merge_faces(faces).ok()?;
        CubeFaces::of(&quads, shape, around.first, [count, 0], options.limits).ok()
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use core_space::{ChunkDims, GridId, LocalVoxelCoord, VoxelGridSpec};
    use svc_cube_faces::CubeFace;

    use super::*;

    /// All of a grid in half cubes.
    fn carved(cells: &VoxelChunk, reliefs: &Reliefs, options: &SurfaceMeshOptions) -> VoxelChunk {
        let [x, y, z] = cells.dims().to_array();
        let whole =
            LocalVoxelRegion::new(LocalVoxelCoord::new(0, 0, 0), LocalVoxelCoord::new(x, y, z));
        let values = relief_cells(cells, whole, [0; 3], reliefs, options);
        let dims = ChunkDims::new(2 * x, 2 * y, 2 * z).unwrap();
        VoxelChunk::from_values(cells.grid_id(), dims, &values).unwrap()
    }

    const EDGE: u32 = 8;

    /// A picture drawn as a game draws it: `.` is cut.
    fn drawn(rows: &[&str], border: usize, wear: f32) -> Arc<CubeRelief> {
        let cut = rows.iter().flat_map(|row| row.bytes().map(|at| at == b'.'));
        Arc::new(CubeRelief::new(rows[0].len(), cut.collect(), border, wear).unwrap())
    }

    /// A plate with a rim, a dent in its upper left corner and a rivet in its
    /// middle.
    fn plate(wear: f32) -> Arc<CubeRelief> {
        let rows = [
            "########", "#.....##", "#......#", "#......#", "#......#", "#......#", "#......#",
            "########",
        ];
        drawn(&rows, 3, wear)
    }

    fn grid(size: [u32; 3], solid: impl Fn([i64; 3]) -> Option<u16>) -> VoxelChunk {
        let dims = ChunkDims::new(size[0], size[1], size[2]).unwrap();
        let mut chunk = VoxelChunk::new(GridId::new(1), dims);
        for z in 0..size[2] {
            for y in 0..size[1] {
                for x in 0..size[0] {
                    if let Some(slot) = solid([x, y, z].map(i64::from)) {
                        let at = LocalVoxelCoord::new(x, y, z);
                        chunk.set(at, VoxelValue::solid_raw(slot)).unwrap();
                    }
                }
            }
        }
        chunk
    }

    /// A block of a plated material 1 on a floor of plain 2, a pillar on it
    /// and a thin wall, over several chunks.
    fn built([x, y, z]: [i64; 3]) -> Option<u16> {
        let block = (3..19).contains(&x) && (2..13).contains(&y) && (4..14).contains(&z);
        let hole = (8..11).contains(&x) && (6..9).contains(&y) && z < 6;
        let pillar = (10..13).contains(&x) && y >= 13 && (7..10).contains(&z);
        let thin = x == 21 && (2..12).contains(&y);
        match y < 2 {
            true => Some(2),
            false => (block && !hole || pillar || thin).then_some(1),
        }
    }

    const SIZE: [u32; 3] = [3 * EDGE, 2 * EDGE, 2 * EDGE];

    type HalfFace = ([i64; 3], Direction6);

    /// Each face of a mesh as faces of half cubes, by where those are, for a
    /// mesh whose origin is `origin` half cubes from the first.
    fn half_faces(mesh: &CubeFaces, origin: [i64; 3], found: &mut Vec<HalfFace>) {
        let wide = (2.0 * mesh.shape.tile_scale) as i64;
        for face in mesh.faces.iter().map(|face| CubeFace::unpack(*face)) {
            let (u_axis, v_axis) = in_plane_axes(face.direction);
            for v in 0..i64::from(face.sides[1]) * wide {
                for u in 0..i64::from(face.sides[0]) * wide {
                    let mut at: [i64; 3] = std::array::from_fn(|axis| {
                        let cell = i64::from(mesh.shape.base[axis]) + i64::from(face.cell[axis]);
                        origin[axis] + cell * wide
                    });
                    at[u_axis] += u;
                    at[v_axis] += v;
                    let axis = face.direction.axis().index();
                    at[axis] += i64::from(face.direction.is_positive()) * (wide - 1);
                    found.push((at, face.direction));
                }
            }
        }
    }

    /// The faces of a grid of half cubes, one by one.
    fn shown(halves: &VoxelChunk) -> Vec<HalfFace> {
        let dims = halves.dims().to_array();
        let solid = |at: [i64; 3]| {
            let inside = (0..3).all(|axis| (0..i64::from(dims[axis])).contains(&at[axis]));
            let [x, y, z] = at.map(|edge| edge as u32);
            inside
                && !halves
                    .get(LocalVoxelCoord::new(x, y, z))
                    .unwrap()
                    .is_empty()
        };
        let mut found = Vec::new();
        for (at, _) in halves.iter().filter(|(_, value)| value.is_solid()) {
            let at = at.to_array().map(i64::from);
            for side in Direction6::ALL {
                let step = side.offset();
                if !solid(std::array::from_fn(|axis| at[axis] + i64::from(step[axis]))) {
                    found.push((at, side));
                }
            }
        }
        found.sort();
        found
    }

    fn world() -> VoxelWorld {
        let dims = ChunkDims::cubic(EDGE).unwrap();
        let mut world = VoxelWorld::new(VoxelGridSpec::new(GridId::new(1), 1.0, dims).unwrap());
        let whole = grid(SIZE, built);
        for (at, value) in whole.iter().filter(|(_, value)| value.is_solid()) {
            let at = at.to_array().map(i64::from);
            let chunk = at.map(|edge| edge.div_euclid(i64::from(EDGE)));
            let coord = ChunkCoord::new(chunk[0], chunk[1], chunk[2]);
            if world.get(coord).is_none() {
                world.insert_shared(coord, Arc::new(VoxelChunk::new(GridId::new(1), dims)));
            }
            let [x, y, z] = at.map(|edge| edge.rem_euclid(i64::from(EDGE)) as u32);
            let chunk = world.get_mut(coord).unwrap();
            chunk.set(LocalVoxelCoord::new(x, y, z), value).unwrap();
        }
        world
    }

    #[test]
    fn a_picture_is_laid_on_a_patch_as_a_frame_with_its_middle_repeated() {
        // A plate of 6 by 5 cubes on the front of a wall two thick.
        let wall = grid([6, 5, 2], |_| Some(1));
        let reliefs = Reliefs::of([(1, plate(0.0))]);
        let options = SurfaceMeshOptions::default();
        let halves = carved(&wall, &reliefs, &options);
        assert_eq!(halves.dims().to_array(), [12, 10, 4]);
        let row = |y: u32| {
            let cells = halves.row(y, 3).iter();
            cells
                .map(|cell| if cell.is_solid() { '#' } else { '.' })
                .collect::<String>()
        };
        assert_eq!(row(9), "############");
        assert_eq!(row(8), "#.........##");
        for y in 1..8 {
            assert_eq!(row(y), "#..........#", "{y}");
        }
        assert_eq!(row(0), "############");
        // One deep: nothing behind it is cut. The back of the wall has it too.
        let behind = |y| halves.row(y, 2).columns(1..11);
        assert!((1..9).all(|y| behind(y).iter().all(VoxelValue::is_solid)));
        assert_eq!(
            halves
                .row(4, 0)
                .iter()
                .filter(|cell| cell.is_solid())
                .count(),
            2
        );
    }

    #[test]
    fn a_diagonal_line_of_cubes_is_not_cut_along_its_middle() {
        // A brace three cubes wide on a wall.
        let options = SurfaceMeshOptions::default();
        let reliefs = Reliefs::of([(1, plate(0.0))]);
        let wall = grid([12, 12, 4], |[x, y, z]| match z {
            0..2 => Some(2),
            _ => ((x - y).abs() < 2).then_some(1),
        });
        let halves = carved(&wall, &reliefs, &options);
        for cube in 1..11 {
            let rows = (0..2).map(|half| halves.row(2 * cube + half, 7));
            let columns = 2 * cube as usize..2 * cube as usize + 2;
            for row in rows {
                let cells = row.columns(columns.clone());
                assert!(cells.iter().all(|cell| cell.is_solid()), "{cube}");
            }
        }
    }

    #[test]
    fn what_shows_on_both_sides_or_has_no_picture_stays_whole() {
        let options = SurfaceMeshOptions::default();
        let reliefs = Reliefs::of([(1, plate(1.0))]);
        for (cells, slot) in [([6, 5, 1], 1), ([6, 5, 3], 2)] {
            let wall = grid(cells, |_| Some(slot));
            let halves = carved(&wall, &reliefs, &options);
            let cut = halves.dims().volume() as usize - halves.solid_count();
            assert_eq!(cut, 0, "{cells:?}");
        }
    }

    #[test]
    fn edges_are_chipped_as_often_as_a_picture_says() {
        let block = grid([20, 20, 20], |_| Some(1));
        let options = SurfaceMeshOptions::default();
        let cut = |wear| {
            let reliefs = Reliefs::of([(1, plate(wear))]);
            let halves = carved(&block, &reliefs, &options);
            halves.dims().volume() as usize - halves.solid_count()
        };
        let edges = 12 * (40 - 4);
        let chipped = cut(0.5) - cut(0.0);
        assert!(
            (edges / 4..edges / 2).contains(&chipped),
            "{chipped} of {edges}"
        );
    }

    #[test]
    fn chunks_show_every_face_of_the_whole_once_and_regions_too() {
        let whole = grid(SIZE, built);
        let world = world();
        let options = SurfaceMeshOptions::default();
        let reliefs = Reliefs::of([(1, plate(0.4))]);
        let expected = shown(&carved(&whole, &reliefs, &options));
        let mut chunks = Vec::new();
        for (coord, _) in world.resident_chunks() {
            let made = mesh_relief_chunk(&world, coord, &reliefs, &options);
            let mesh = made.unwrap().unwrap().mesh;
            let origin = coord.to_array().map(|edge| 2 * edge * i64::from(EDGE));
            mesh.iter()
                .for_each(|mesh| half_faces(mesh, origin, &mut chunks));
        }
        chunks.sort();
        assert_eq!(chunks, expected);

        let mut regions = Vec::new();
        for part in 0..12 {
            let at = [part % 3, part / 3 % 2, part / 6].map(|by| by * EDGE);
            let corner = |[x, y, z]: [u32; 3]| LocalVoxelCoord::new(x, y, z);
            let region = LocalVoxelRegion::new(corner(at), corner(at.map(|edge| edge + EDGE)));
            let mesh = mesh_relief_region(&whole, region, 1.0, [0; 3], &reliefs, &options);
            let mesh = mesh.unwrap();
            mesh.iter()
                .for_each(|mesh| half_faces(mesh, [0; 3], &mut regions));
        }
        regions.sort();
        assert_eq!(regions, expected);

        let foot = [5, 0, 3];
        let mesh = mesh_relief_grid(&whole, foot, 1.0, [0; 3], &reliefs, &options);
        let mut one = Vec::new();
        half_faces(
            &mesh.unwrap().unwrap(),
            foot.map(|cell| 2 * i64::from(cell)),
            &mut one,
        );
        one.sort();
        assert_eq!(one, expected);
    }

    #[test]
    fn a_chunk_with_relief_has_no_gap_beside_one_without() {
        let world = world();
        let options = SurfaceMeshOptions::default();
        let reliefs = Reliefs::of([(1, plate(0.4))]);
        // The middle column of chunks has relief, those beside it have none.
        let with = |x: i64| x == 1;
        let (mut found, mut solid) = (Vec::new(), BTreeSet::new());
        for (coord, chunk) in world.resident_chunks() {
            let origin = coord.to_array().map(|edge| 2 * edge * i64::from(EDGE));
            let halves = if with(coord.x) {
                let made = mesh_relief_chunk(&world, coord, &reliefs, &options);
                let made = made.unwrap().unwrap();
                let sides = [Direction6::PosX, Direction6::NegX];
                let seams = sides.map(|side| made.seams[side as usize].as_ref());
                assert!(seams.iter().any(Option::is_some));
                for mesh in made.mesh.iter().chain(seams.into_iter().flatten()) {
                    half_faces(mesh, origin, &mut found);
                }
                let whole = grid(SIZE, built);
                let halves = carved(&whole, &reliefs, &options);
                let own = |at: &[i64; 3]| {
                    (0..3).all(|axis| {
                        at[axis].div_euclid(2 * i64::from(EDGE)) == coord.to_array()[axis]
                    })
                };
                let cells = halves.iter().filter(|(_, value)| value.is_solid());
                let cells = cells.map(|(at, _)| at.to_array().map(i64::from));
                cells.filter(own).collect::<Vec<_>>()
            } else {
                let mesh = crate::mesh_voxel_chunk(&world, coord, &options)
                    .unwrap()
                    .unwrap();
                let crate::VoxelMesh::Cubes(mesh) = mesh.mesh else {
                    panic!("cubes")
                };
                half_faces(&mesh, origin, &mut found);
                let cells = chunk.iter().filter(|(_, value)| value.is_solid());
                let halves = cells.flat_map(|(at, _)| {
                    let at = at.to_array();
                    (0..8).map(move |part| {
                        std::array::from_fn(|axis| {
                            origin[axis] + 2 * i64::from(at[axis]) + (part >> axis & 1)
                        })
                    })
                });
                halves.collect()
            };
            solid.extend(halves);
        }
        found.sort();
        let count = found.len();
        found.dedup();
        assert_eq!(found.len(), count, "a face is drawn twice");
        let found: BTreeSet<_> = found.into_iter().collect();
        for at in &solid {
            for side in Direction6::ALL {
                let step = side.offset();
                let beside = std::array::from_fn(|axis| at[axis] + i64::from(step[axis]));
                if !solid.contains(&beside) {
                    assert!(found.contains(&(*at, side)), "{at:?} {side:?}");
                }
            }
        }
    }

    #[test]
    fn materials_with_one_picture_are_one_patch() {
        let options = SurfaceMeshOptions::default();
        let reliefs = |other| Reliefs::of([(1, plate(0.0)), (2, other)]);
        let wall = grid([12, 5, 2], |[x, ..]| Some(1 + (x % 2) as u16));
        let one = grid([12, 5, 2], |_| Some(1));
        let solid = |cells: &VoxelChunk, reliefs: &Reliefs| {
            let halves = carved(cells, reliefs, &options);
            halves.solid_count()
        };
        let same = reliefs(plate(0.0));
        assert_eq!(solid(&wall, &same), solid(&one, &same));
        let bricks = drawn(&["##", ".."], 0, 0.0);
        assert_ne!(solid(&wall, &reliefs(bricks)), solid(&one, &same));
    }

    #[test]
    fn a_32_cubed_relief_chunk_meshes_in_one_pass_without_midline_splits() {
        let dims = ChunkDims::cubic(32).unwrap();
        let mut world = VoxelWorld::new(VoxelGridSpec::new(GridId::new(1), 0.03125, dims).unwrap());
        let chunk = grid([32, 32, 32], |[x, y, z]| {
            if z == 0 {
                // Plain backing wall covering the full 32x32 face (64x64 half-cubes).
                Some(2)
            } else if z == 1 && (4..28).contains(&x) && (4..28).contains(&y) {
                // Plated panel spanning across the x=16 / y=16 chunk midlines.
                Some(1)
            } else {
                None
            }
        });
        world.insert(ChunkCoord::ORIGIN, chunk.clone());
        let reliefs = Reliefs::of([(1, plate(0.0))]);
        let options = SurfaceMeshOptions::default();
        let made = mesh_relief_chunk(&world, ChunkCoord::ORIGIN, &reliefs, &options)
            .unwrap()
            .unwrap();
        let mesh = made.mesh.expect("relief mesh");
        let mut found = Vec::new();
        half_faces(&mesh, [0; 3], &mut found);
        found.sort();
        assert_eq!(found, shown(&carved(&chunk, &reliefs, &options)));

        // The plain 64x64 back face (-Z) merges into a single quad instead of
        // splitting into four across x=32 and y=32.
        let back_faces = mesh
            .faces
            .iter()
            .map(|face| CubeFace::unpack(*face))
            .filter(|face| face.direction == Direction6::NegZ && face.cell[2] == 0)
            .count();
        assert_eq!(back_faces, 1, "64x64 half-cube face should not split");
    }

    #[test]
    fn mesh_relief_grid_accepts_edges_past_128() {
        let chunk = grid([160, 4, 4], |_| Some(1));
        let reliefs = Reliefs::of([(1, plate(0.0))]);
        let options = SurfaceMeshOptions::default();
        let mesh = mesh_relief_grid(&chunk, [0; 3], 0.03125, [0; 3], &reliefs, &options)
            .expect("grid <= 1024 succeeds")
            .expect("non-empty relief mesh");
        let max_x = mesh
            .faces
            .iter()
            .map(|face| CubeFace::unpack(*face).cell[0])
            .max()
            .unwrap_or(0);
        assert!(
            max_x >= 256,
            "expected packed half-cube x >= 256, got {max_x}"
        );
    }

    #[test]
    fn uncut_chunk_fast_path_matches_full_halves_meshing() {
        let dims = ChunkDims::cubic(32).unwrap();
        let reliefs = Reliefs::of([(1, plate(0.0))]);
        let options = SurfaceMeshOptions::default();

        // Case 1: thin 1-voxel wall of relief material 1 (both sides exposed, so
        // 0 half-cubes are cut) + plain material 2 floor.
        let mut world = VoxelWorld::new(VoxelGridSpec::new(GridId::new(1), 0.03125, dims).unwrap());
        let thin_chunk = grid([32, 32, 32], |[x, y, z]| {
            if y == 0 {
                Some(2)
            } else if z == 16 && (4..28).contains(&x) && (1..24).contains(&y) {
                Some(1)
            } else {
                None
            }
        });
        world.insert(ChunkCoord::ORIGIN, thin_chunk.clone());

        // `for_chunk_if_cut` skips meshing completely when 0 half-cubes were cut.
        assert!(
            ReliefMesh::for_chunk_if_cut(&world, ChunkCoord::ORIGIN, &reliefs, &options)
                .unwrap()
                .unwrap()
                .is_none(),
            "uncut chunk should return None from for_chunk_if_cut"
        );

        // `mesh_relief_chunk` takes the whole-cube fast path (`tile_scale == 1.0`,
        // zero seams) and emits the exact same geometric half-faces as full meshing.
        let fast = mesh_relief_chunk(&world, ChunkCoord::ORIGIN, &reliefs, &options)
            .unwrap()
            .unwrap();
        assert!(fast.seams.iter().all(Option::is_none));
        let fast_mesh = fast.mesh.expect("uncut chunk still has visible faces");
        assert_eq!(fast_mesh.shape.tile_scale, 1.0);

        let full_mesh = with_scratch(|scratch| {
            let (around, first, voxel_size) = populate_chunk_around(
                &world,
                ChunkCoord::ORIGIN,
                &reliefs,
                &options,
                &mut scratch.around_cells,
                &mut scratch.around_picture,
                &mut scratch.around_open,
            );
            let halves = around.fill_halves(&mut scratch.halves_cells);
            let mut mesh = halves.mesh([0; 3], voxel_size, &options).unwrap().unwrap();
            mesh.origin = first;
            assert!(seams(&around, &halves, voxel_size, &options)
                .iter()
                .all(Option::is_none));
            mesh
        });
        let (mut fast_faces, mut full_faces) = (Vec::new(), Vec::new());
        half_faces(&fast_mesh, [0; 3], &mut fast_faces);
        half_faces(&full_mesh, [0; 3], &mut full_faces);
        fast_faces.sort();
        full_faces.sort();
        assert_eq!(fast_faces, full_faces);

        // Region, grid, and `relief_cells` uncut fast paths also match full halves.
        let whole = LocalVoxelRegion::new(
            LocalVoxelCoord::new(0, 0, 0),
            LocalVoxelCoord::new(32, 32, 32),
        );
        let region_mesh =
            mesh_relief_region(&thin_chunk, whole, 0.03125, [0; 3], &reliefs, &options)
                .unwrap()
                .unwrap();
        assert_eq!(region_mesh.shape.tile_scale, 1.0);
        let mut region_faces = Vec::new();
        half_faces(&region_mesh, [0; 3], &mut region_faces);
        region_faces.sort();
        assert_eq!(region_faces, full_faces);

        let grid_mesh =
            mesh_relief_grid(&thin_chunk, [2, 1, 3], 0.03125, [0; 3], &reliefs, &options)
                .unwrap()
                .unwrap();
        assert_eq!(grid_mesh.shape.tile_scale, 1.0);
        let mut grid_faces = Vec::new();
        half_faces(&grid_mesh, [4, 2, 6], &mut grid_faces);
        grid_faces.sort();
        assert_eq!(grid_faces, full_faces);
    }
}
