//! Where a reconstructed surface breaks when some of its voxels leave: the
//! face the piece breaks off with, and the same face in what it left.
//!
//! The break is a signed distance over the voxels about it, taken from which
//! of them leave: a blur of that, so it runs smoothly between them, and a
//! little noise by address, so it is rough as a break is. Both sides read the
//! one distance, each with its own sign, and so they fit.
//!
//! A voxel at the old outside keeps the density it had, and so the outside
//! keeps its shape up to the cells the break comes out in. Those hold two
//! surfaces that densities alone would round into one: every crossing in them
//! is stored with its place and normal, and the mesher keeps the edge between.

use crate::EdgeCrossing;

/// How far the blur reads, in voxels.
const BLUR: usize = 2;
/// The blur's weight one and two voxels away along an axis: `exp(-d² / 3)`.
const WEIGHTS: [f32; BLUR + 1] = [1.0, 0.716_531_3, 0.263_597_1];
/// Voxels of distance for a blur that is all of one side.
const DEPTH: f32 = 2.0;
/// How far the noise moves the break, in voxels.
const ROUGHNESS: f32 = 0.35;
/// The least distance of a solid voxel from the break. A smaller one puts the
/// surface through the voxel's centre, and thin triangles beside it.
const CLEAR: f32 = 0.12;
/// Voxels about those that leave whose samples can change or are read.
const READ: usize = 5;

/// How far from a voxel that left a body's surface can change, in voxels: two
/// for the densities that place it, one for the cells that read them, and one
/// for the faces those belong to. A corner's shade reads three about its
/// vertex, which is as far.
pub const BROKEN_SURFACE_REACH: u32 = 4;

/// A voxel as it was before the break.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceSample {
    pub solid: bool,
    /// Its signed density, negative inside.
    pub density: f32,
}

impl SurfaceSample {
    pub const AIR: Self = Self {
        solid: false,
        density: crate::DEFAULT_DENSITY_MAGNITUDE,
    };
}

/// Which part of what broke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakSide {
    /// The voxels that leave.
    Piece,
    /// The solid voxels that stay.
    Rest,
}

/// What one side of a break writes over the samples it had. The voxels of the
/// other side are empty in it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BrokenSurface {
    /// Voxels and their new signed densities.
    pub densities: Vec<([i64; 3], f32)>,
    /// Edges, by their lower voxel and axis, and what crosses them now.
    pub crossings: Vec<([i64; 3], usize, EdgeCrossing)>,
}

/// The samples about one break.
pub struct SurfaceBreak {
    /// The first voxel of the box, and how many along each axis.
    low: [i64; 3],
    dims: [usize; 3],
    before: Vec<SurfaceSample>,
    leaves: Vec<bool>,
    /// The signed distance from the break, negative in the piece.
    distance: Vec<f32>,
    /// Whether both sides are within the blur.
    near: Vec<bool>,
}

impl SurfaceBreak {
    /// The break between the voxels that `leaves` names, all of them within
    /// `min..max`, and the others that `sample` says are solid.
    pub fn new(
        min: [i64; 3],
        max: [i64; 3],
        sample: impl Fn([i64; 3]) -> SurfaceSample,
        leaves: impl Fn([i64; 3]) -> bool,
    ) -> Self {
        let low = min.map(|at| at - READ as i64);
        let dims: [usize; 3] =
            std::array::from_fn(|axis| (max[axis] - min[axis]) as usize + 2 * READ);
        let count = dims.iter().product();
        let mut cut = Self {
            low,
            dims,
            before: Vec::with_capacity(count),
            leaves: Vec::with_capacity(count),
            distance: vec![0.0; count],
            near: vec![false; count],
        };
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                for x in 0..dims[0] {
                    let at = cut.address([x, y, z]);
                    let sample = sample(at);
                    let inside = (0..3).all(|axis| (min[axis]..max[axis]).contains(&at[axis]));
                    cut.before.push(sample);
                    cut.leaves.push(sample.solid && inside && leaves(at));
                }
            }
        }
        cut.measure();
        cut
    }

    fn measure(&mut self) {
        let weigh = |held: &dyn Fn(usize) -> bool| {
            let mut weight: Vec<f32> = (0..self.before.len())
                .map(|at| if held(at) { 1.0 } else { 0.0 })
                .collect();
            let mut stride = 1;
            for size in self.dims {
                blur(&mut weight, size, stride);
                stride *= size;
            }
            weight
        };
        let piece = weigh(&|at| self.leaves[at]);
        let rest = weigh(&|at| self.before[at].solid && !self.leaves[at]);
        for at in 0..self.before.len() {
            let (piece, rest) = (piece[at], rest[at]);
            if piece + rest == 0.0 {
                continue;
            }
            let noise = ROUGHNESS * noise(self.address(self.place(at)));
            let distance = DEPTH * (rest - piece) / (rest + piece) + noise;
            self.near[at] = piece > 0.0 && rest > 0.0;
            self.distance[at] = match (self.before[at].solid, self.leaves[at]) {
                (true, true) => distance.min(-CLEAR),
                (true, false) => distance.max(CLEAR),
                _ => distance,
            };
        }
    }

    /// What `side` writes. `stored` gives the crossing already stored for an
    /// edge of the old outside.
    pub fn side(
        &self,
        side: BreakSide,
        stored: impl Fn([i64; 3], usize) -> Option<EdgeCrossing>,
    ) -> BrokenSurface {
        let mut broken = BrokenSurface::default();
        let sign = match side {
            BreakSide::Piece => 1.0,
            BreakSide::Rest => -1.0,
        };
        let own =
            |at: usize| self.before[at].solid && self.leaves[at] == (side == BreakSide::Piece);
        let air = |at: usize| !self.before[at].solid;
        let [dx, dy, dz] = self.dims;
        let strides = [1, dx, dx * dy];
        let mut crossed = std::collections::BTreeSet::new();
        // A cell between eight samples, by its first. The samples that can
        // change lie well within the box.
        for z in 1..dz - 2 {
            for y in 1..dy - 2 {
                let row = dx * (y + dy * z);
                for first in row + 1..row + dx - 2 {
                    // Every sample of a cell with both sides in it is near.
                    if !self.near[first] {
                        continue;
                    }
                    let corners = CORNERS
                        .map(|[x, y, z]| first + x * strides[0] + y * strides[1] + z * strides[2]);
                    let broken = corners.iter().any(|&at| own(at))
                        && corners.iter().any(|&at| !air(at) && !own(at));
                    if !broken || !corners.iter().any(|&at| self.outside(at, strides)) {
                        continue;
                    }
                    for (corner, &from) in CORNERS.iter().zip(&corners) {
                        for (axis, stride) in strides.iter().enumerate() {
                            if corner[axis] == 0 && own(from) != own(from + stride) {
                                crossed.insert((from, axis));
                            }
                        }
                    }
                }
            }
        }
        for at in 0..self.before.len() {
            if self.near[at] && !air(at) && (!own(at) || !self.outside(at, strides)) {
                let address = self.address(self.place(at));
                broken.densities.push((address, sign * self.distance[at]));
            }
        }
        for (from, axis) in crossed {
            let to = from + strides[axis];
            let address = self.address(self.place(from));
            let crossing = if air(from) || air(to) {
                let density = |at: usize| self.before[at].density;
                stored(address, axis).unwrap_or_else(|| crossing(density, from, axis, strides))
            } else {
                crossing(|at| sign * self.distance[at], from, axis, strides)
            };
            broken.crossings.push((address, axis, crossing));
        }
        broken
    }

    /// Whether a sample shares a cell with air: its density places the old
    /// outside.
    fn outside(&self, at: usize, strides: [usize; 3]) -> bool {
        let [x, y, z] = self.place(at);
        if [x, y, z].contains(&0) || (0..3).any(|axis| [x, y, z][axis] + 1 == self.dims[axis]) {
            return true;
        }
        let first = at - strides[0] - strides[1] - strides[2];
        (0..3).any(|z| {
            (0..3).any(|y| {
                let row = first + y * strides[1] + z * strides[2];
                self.before[row..row + 3].iter().any(|sample| !sample.solid)
            })
        })
    }

    fn place(&self, at: usize) -> [usize; 3] {
        let [dx, dy, _] = self.dims;
        [at % dx, at / dx % dy, at / (dx * dy)]
    }

    fn address(&self, place: [usize; 3]) -> [i64; 3] {
        std::array::from_fn(|axis| self.low[axis] + place[axis] as i64)
    }
}

/// A cell's samples, by their steps from the first.
const CORNERS: [[usize; 3]; 8] = [
    [0, 0, 0],
    [1, 0, 0],
    [0, 1, 0],
    [1, 1, 0],
    [0, 0, 1],
    [1, 0, 1],
    [0, 1, 1],
    [1, 1, 1],
];

/// Where `field`, negative inside, is zero along the edge from `from`, and the
/// way it rises there: the mean of what it says in the four cells about the
/// edge.
fn crossing(
    field: impl Fn(usize) -> f32,
    from: usize,
    axis: usize,
    strides: [usize; 3],
) -> EdgeCrossing {
    let to = from + strides[axis];
    let (a, b) = (field(from), field(to));
    let at = if a == b {
        0.5
    } else {
        (a / (a - b)).clamp(0.0, 1.0)
    };
    let slope =
        |sample: usize, stride: usize| 0.5 * (field(sample + stride) - field(sample - stride));
    let mut normal: [f32; 3] = std::array::from_fn(|side| {
        let stride = strides[side];
        match side == axis {
            true => b - a,
            false => (1.0 - at) * slope(from, stride) + at * slope(to, stride),
        }
    });
    let length = normal.iter().map(|part| part * part).sum::<f32>().sqrt();
    if length > 0.0 {
        normal = normal.map(|part| part / length);
    }
    EdgeCrossing { at, normal }
}

/// Weigh every value along one axis by those beside it, in place.
fn blur(values: &mut [f32], size: usize, stride: usize) {
    let mut line = vec![0.0; size + 2 * BLUR];
    let block = size * stride;
    for block in values.chunks_exact_mut(block) {
        for start in 0..stride {
            let mut held = 0.0_f32;
            for at in 0..size {
                line[at + BLUR] = block[start + at * stride];
                held = held.max(line[at + BLUR]);
            }
            if held == 0.0 {
                continue;
            }
            for at in 0..size {
                let near = &line[at..at + 2 * BLUR + 1];
                block[start + at * stride] = WEIGHTS[0] * near[BLUR]
                    + WEIGHTS[1] * (near[BLUR - 1] + near[BLUR + 1])
                    + WEIGHTS[2] * (near[BLUR - 2] + near[BLUR + 2]);
            }
        }
    }
}

/// A number from -1 to 1 for an address, always the same.
fn noise(address: [i64; 3]) -> f32 {
    let mut mixed = 0x9e37_79b9_7f4a_7c15_u64;
    for part in address {
        mixed = (mixed ^ part as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed ^= mixed >> 29;
    }
    (mixed >> 40) as f32 / (1_u32 << 23) as f32 - 1.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// A slope of solid ground, and a lump of it that leaves.
    fn ground(at: [i64; 3]) -> SurfaceSample {
        let density = at[1] as f32 - 0.3 * at[0] as f32 + 0.2;
        SurfaceSample {
            solid: density < 0.0,
            density,
        }
    }

    fn lump(at: [i64; 3]) -> bool {
        at[0] * at[0] + at[1] * at[1] + at[2] * at[2] < 20
    }

    #[test]
    fn both_sides_of_a_break_have_one_face_and_the_outside_keeps_its_densities() {
        let cut = SurfaceBreak::new([-5; 3], [6; 3], ground, lump);
        let [piece, rest] =
            [BreakSide::Piece, BreakSide::Rest].map(|side| cut.side(side, |_, _| None));
        let of =
            |broken: &BrokenSurface| broken.densities.iter().copied().collect::<BTreeMap<_, _>>();
        let (piece_densities, rest_densities) = (of(&piece), of(&rest));
        assert!(piece_densities.len() > 100);
        let touches_air = |at: [i64; 3]| {
            (-1..=1).any(|x| {
                (-1..=1).any(|y| (-1..=1).any(|z| !ground([at[0] + x, at[1] + y, at[2] + z]).solid))
            })
        };
        for (at, density) in &piece_densities {
            assert!(ground(*at).solid);
            assert_eq!(*density < 0.0, lump(*at), "{at:?}");
            assert!(!(lump(*at) && touches_air(*at)), "{at:?} is outside");
            if let (Some(other), false) = (rest_densities.get(at), touches_air(*at)) {
                assert_eq!(*other, -density);
            }
        }
        // Every edge of the break both sides store is crossed at one place,
        // each with its solid on its own side.
        let crossings: BTreeMap<_, _> = (rest.crossings.iter())
            .map(|(at, axis, crossing)| ((*at, *axis), *crossing))
            .collect();
        let mut shared = 0;
        for (at, axis, crossing) in &piece.crossings {
            let mut to = *at;
            to[*axis] += 1;
            if !(ground(*at).solid && ground(to).solid) {
                // The slope's own normal, where it was.
                assert!((crossing.normal[1] - 0.957_83).abs() < 1e-3, "{crossing:?}");
                continue;
            }
            shared += 1;
            let other = crossings[&(*at, *axis)];
            assert_eq!(other.at, crossing.at);
            assert_eq!(other.normal, crossing.normal.map(|part| -part));
        }
        assert!(shared > 10);
    }

    #[test]
    fn a_piece_nothing_held_has_no_break() {
        let cut = SurfaceBreak::new(
            [0; 3],
            [2; 3],
            |at| SurfaceSample {
                solid: at.iter().all(|at| (0..2).contains(at)),
                density: 0.4,
            },
            |_| true,
        );
        assert_eq!(
            cut.side(BreakSide::Piece, |_, _| None),
            BrokenSurface::default()
        );
    }
}
