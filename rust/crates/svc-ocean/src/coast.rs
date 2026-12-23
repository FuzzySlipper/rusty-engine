//! The bed and shelter near a shore, and how much they calm each band.

use std::{cmp::Ordering, collections::BinaryHeap};

use crate::{BANDS, PATCH};

/// The lattice radius in the middle of what a band carries, in `ln k`: its
/// waves run from about 4.5 to 42.
pub const MIDDLE: f64 = 14.0;

/// What is left of each band's waves behind complete shelter: a headland
/// stops the long waves, and the wind still ruffles the water behind it.
pub const SHELTERED: [f64; BANDS] = [0.0, 0.05, 0.25, 0.7];

/// An authored map of the ground under the sea and the shelter around it. A
/// regular grid of samples; sample `(i, j)` stands at sea coordinate
/// `origin + (i, j) · spacing`, at index `j * width + i`. Between samples both
/// values are bilinear. Beyond the outermost samples the map gives way over
/// one spacing to open water of the sea's depth.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Coast {
    pub origin: [f64; 2],
    pub spacing: f64,
    pub width: usize,
    pub length: usize,
    /// The bed's height above the sea's anchor, metres.
    pub bed: Vec<f32>,
    /// 0 is open to the sea, 1 is completely sheltered.
    pub shelter: Vec<f32>,
    /// The lowest mean level at which the sea gets here from the map's edge
    /// over the ground between: the bed itself on a sea floor or a beach, the
    /// height of the lowest pass in a hollow behind higher ground.
    pub sill: Vec<f32>,
    /// The sea's share of the water: 1 where it is the sea's, 0 where another
    /// water owns the surface, a river above its mouth or a lake. The sea's
    /// waves die out toward it, so the two meet level; the other water's
    /// surface runs on under the sea's to where the share is 1. Empty is the
    /// sea's everywhere, as [`Coast::new`] makes it.
    pub share: Vec<f32>,
}

/// What a coast says about one place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shore {
    /// Bed height above the anchor.
    pub bed: f64,
    /// The mean level the sea needs to get here ([`Coast::sill`]).
    pub sill: f64,
    pub shelter: f64,
    /// The sea's share of the water ([`Coast::share`]).
    pub share: f64,
    /// 1 on the map, 0 past its margin, where the sea is open.
    pub mapped: f64,
}

/// How far a place's sill may stand over its bed before it is a hollow the
/// sea has to rise to, metres.
pub const HOLLOW: f64 = 1.0e-3;

impl Shore {
    /// Whether the water here is the sea's, when its mean surface stands at
    /// `level`. A beach above the level is: waves run up it. A hollow behind
    /// ground higher than the level is not, however deep it lies.
    pub fn sea(&self, level: f64) -> bool {
        level >= self.sill || self.sill - self.bed < HOLLOW
    }
}

impl Coast {
    /// A map of `width` by `length` samples (both at least 1) with as many
    /// `bed` heights and shelters.
    pub fn new(
        origin: [f64; 2],
        spacing: f64,
        [width, length]: [usize; 2],
        bed: Vec<f32>,
        shelter: Vec<f32>,
    ) -> Self {
        let sill = sills(&bed, width, length);
        Self {
            origin,
            spacing,
            width,
            length,
            bed,
            shelter,
            sill,
            share: Vec::new(),
        }
    }

    /// The bed and shelter at sea coordinate `q`, or `None` past the map's
    /// margin.
    pub fn at(&self, q: [f64; 2]) -> Option<Shore> {
        let place = |axis: usize, count: usize| {
            let at = (q[axis] - self.origin[axis]) / self.spacing;
            let last = (count - 1) as f64;
            let inside = at.clamp(0.0, last);
            let low = inside.floor().min((count.max(2) - 2) as f64);
            (low as usize, inside - low, (at - inside).abs())
        };
        let (i, u, out_x) = place(0, self.width);
        let (j, v, out_z) = place(1, self.length);
        let mapped = (1.0 - out_x).max(0.0) * (1.0 - out_z).max(0.0);
        if mapped <= 0.0 {
            return None;
        }
        let read = |values: &[f32]| {
            let next = |low: usize, count: usize| (low + 1).min(count - 1);
            let (i1, j1) = (next(i, self.width), next(j, self.length));
            let value = |i: usize, j: usize| f64::from(values[j * self.width + i]);
            let row = |j: usize| value(i, j) + (value(i1, j) - value(i, j)) * u;
            row(j) + (row(j1) - row(j)) * v
        };
        Some(Shore {
            bed: read(&self.bed),
            sill: read(&self.sill),
            shelter: read(&self.shelter),
            share: if self.share.is_empty() {
                1.0
            } else {
                read(&self.share)
            },
            mapped,
        })
    }

    /// Still water over the bed at `q` (0 where the sea has none), and what is left of
    /// each band's waves there. `level` is the mean surface now and `depth`
    /// the sea's.
    pub fn calm(&self, q: [f64; 2], level: f64, depth: f64) -> (f64, [f64; BANDS]) {
        match self.at(q) {
            None => (depth, [1.0; BANDS]),
            Some(shore) => {
                let here = if shore.sea(level) {
                    (level - shore.bed).max(0.0)
                } else {
                    0.0
                };
                let water = depth + (here - depth) * shore.mapped;
                let shelter = shore.shelter * shore.mapped;
                (
                    water,
                    std::array::from_fn(|band| {
                        attenuation(band, water, shelter, depth)
                            * (1.0 + (shore.share - 1.0) * shore.mapped)
                    }),
                )
            }
        }
    }
}

/// Every sample's sill: water poured in at the map's edge spreads over the
/// lowest ground first, and each sample keeps the highest it had to cross.
fn sills(bed: &[f32], width: usize, length: usize) -> Vec<f32> {
    // The next place water reaches is the lowest; heights compare as f32's
    // total order, turned round for a max-heap.
    struct Next(f32, usize);
    impl PartialEq for Next {
        fn eq(&self, other: &Self) -> bool {
            self.cmp(other).is_eq()
        }
    }
    impl Eq for Next {}
    impl PartialOrd for Next {
        fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
            Some(self.cmp(other))
        }
    }
    impl Ord for Next {
        fn cmp(&self, other: &Self) -> Ordering {
            other.0.total_cmp(&self.0).then(other.1.cmp(&self.1))
        }
    }
    let mut sill = vec![f32::NAN; bed.len()];
    let mut next = BinaryHeap::new();
    for j in 0..length {
        for i in 0..width {
            if i == 0 || j == 0 || i + 1 == width || j + 1 == length {
                let at = j * width + i;
                sill[at] = bed[at];
                next.push(Next(bed[at], at));
            }
        }
    }
    while let Some(Next(height, at)) = next.pop() {
        let (i, j) = (at % width, at / width);
        let beside = [
            (i > 0).then(|| at - 1),
            (i + 1 < width).then(|| at + 1),
            (j > 0).then(|| at - width),
            (j + 1 < length).then(|| at + width),
        ];
        for to in beside.into_iter().flatten() {
            if sill[to].is_nan() {
                sill[to] = bed[to].max(height);
                next.push(Next(sill[to], to));
            }
        }
    }
    sill
}

/// What is left of a band's waves over `water` metres of still water with
/// `shelter` from 0 to 1, in a sea of depth `depth`.
///
/// `tanh(k w) / tanh(k d)` for the band's middle wavenumber: 1 in the open,
/// and close to the shore in proportion to the depth, which keeps a wave
/// under the height at which it would break.
pub fn attenuation(band: usize, water: f64, shelter: f64, depth: f64) -> f64 {
    let k = std::f64::consts::TAU * MIDDLE / PATCH[band];
    let shoal = ((k * water).tanh() / (k * depth).tanh()).min(1.0);
    shoal * (1.0 - shelter.clamp(0.0, 1.0) * (1.0 - SHELTERED[band]))
}
