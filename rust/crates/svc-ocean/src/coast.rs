//! The bed and shelter near a shore, and how much they calm each band.

use crate::{BANDS, PATCH};

/// The lattice radius in the middle of what a band carries, in `ln k`: its
/// waves run from about 4.5 to 42.
const MIDDLE: f64 = 14.0;

/// What is left of each band's waves behind complete shelter: a headland
/// stops the long waves, and the wind still ruffles the water behind it.
pub const SHELTERED: [f64; BANDS] = [0.0, 0.05, 0.25, 0.7];

/// An authored map of the ground under the sea and the shelter around it. A
/// regular grid of samples; sample `(i, j)` stands at sea coordinate
/// `origin + (i, j) · spacing`, at index `j * width + i`. Between samples both
/// values are bilinear. Beyond the outermost samples the map gives way over
/// one spacing to open water of the sea's depth.
#[derive(Debug, Clone, PartialEq)]
pub struct Coast {
    pub origin: [f64; 2],
    pub spacing: f64,
    pub width: usize,
    pub length: usize,
    /// The bed's height above the sea's anchor, metres.
    pub bed: Vec<f32>,
    /// 0 is open to the sea, 1 is completely sheltered.
    pub shelter: Vec<f32>,
}

/// What a coast says about one place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shore {
    /// Bed height above the anchor.
    pub bed: f64,
    pub shelter: f64,
    /// 1 on the map, 0 past its margin, where the sea is open.
    pub mapped: f64,
}

impl Coast {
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
            shelter: read(&self.shelter),
            mapped,
        })
    }

    /// Still water over the bed at `q` (0 on dry ground), and what is left of
    /// each band's waves there. `level` is the mean surface now and `depth`
    /// the sea's.
    pub fn calm(&self, q: [f64; 2], level: f64, depth: f64) -> (f64, [f64; BANDS]) {
        match self.at(q) {
            None => (depth, [1.0; BANDS]),
            Some(shore) => {
                let here = (level - shore.bed).max(0.0);
                let water = depth + (here - depth) * shore.mapped;
                let shelter = shore.shelter * shore.mapped;
                (
                    water,
                    std::array::from_fn(|band| attenuation(band, water, shelter, depth)),
                )
            }
        }
    }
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
