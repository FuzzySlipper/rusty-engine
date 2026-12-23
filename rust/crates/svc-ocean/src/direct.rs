//! The sea by adding its waves one by one, in f64. Far too slow to play with
//! and the answer every faster evaluation is measured against.

use std::ops::Range;

use crate::{frequency, orbit_width, table, time32, turned, turns, wavenumber, SeaTable, BANDS};

/// What the waves do to the water that rests at one sea coordinate.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Motion {
    /// Displacement `[χ D_x, η, χ D_z]`, metres.
    pub displacement: [f64; 3],
    /// Its rate of change, m/s: the water's velocity.
    pub velocity: [f64; 3],
    /// `[∂η/∂x, ∂η/∂z]`.
    pub slope: [f64; 2],
    /// `[χ ∂D_x/∂x, χ ∂D_z/∂z, χ ∂D_x/∂z]`.
    pub squeeze: [f64; 3],
}

impl Motion {
    /// Adds a band's motion, scaled by what the shore leaves of it.
    pub fn add(&mut self, other: &Self, scale: f64) {
        let sum = |into: &mut [f64], from: &[f64]| {
            for (a, b) in into.iter_mut().zip(from) {
                *a += b * scale;
            }
        };
        sum(&mut self.displacement, &other.displacement);
        sum(&mut self.velocity, &other.velocity);
        sum(&mut self.slope, &other.slope);
        sum(&mut self.squeeze, &other.squeeze);
    }

    /// The surface's unit normal, `∂P/∂q.z × ∂P/∂q.x`.
    pub fn normal(&self) -> [f64; 3] {
        let [xx, zz, xz] = self.squeeze;
        let [sx, sz] = self.slope;
        let normal = [
            sz * xz - sx * (1.0 + zz),
            (1.0 + xx) * (1.0 + zz) - xz * xz,
            sx * xz - sz * (1.0 + xx),
        ];
        let length = normal.iter().map(|v| v * v).sum::<f64>().sqrt();
        normal.map(|v| v / length)
    }

    /// The compression: 1 at rest, below 0 where the surface folds.
    pub fn compression(&self) -> f64 {
        let [xx, zz, xz] = self.squeeze;
        (1.0 + xx) * (1.0 + zz) - xz * xz
    }
}

/// One band's motion at `q` and `t`, from the table's waves out to lattice
/// radius `reach`.
pub fn band(
    table: &SeaTable,
    band: usize,
    depth: f64,
    chop: f64,
    reach: usize,
    q: [f64; 2],
    t: f64,
) -> Motion {
    let clock = time32(t);
    let mut motion = Motion::default();
    for (n, m) in table::lattice(reach) {
        let [re, im] = table.bands[band].wave(n, m).map(f64::from);
        if re == 0.0 && im == 0.0 {
            continue;
        }
        let k = wavenumber(band, n, m);
        let length = k[0].hypot(k[1]);
        let turns = turns(length, depth);
        let omega = frequency(turns);
        let (sin, cos) = (k[0] * q[0] + k[1] * q[1] - turned(turns, clock)).sin_cos();
        // c e^{iφ}: its real part is the height, its imaginary part the
        // quarter turn behind it.
        let (up, side) = (re * cos - im * sin, re * sin + im * cos);
        let reach = chop * orbit_width(length, depth);
        let heading = k.map(|v| v / length);
        motion.displacement[1] += up;
        motion.velocity[1] += omega * side;
        for axis in 0..2 {
            motion.displacement[axis * 2] -= reach * heading[axis] * side;
            motion.velocity[axis * 2] += reach * heading[axis] * omega * up;
            motion.slope[axis] -= k[axis] * side;
        }
        motion.squeeze[0] -= reach * heading[0] * k[0] * up;
        motion.squeeze[1] -= reach * heading[1] * k[1] * up;
        motion.squeeze[2] -= reach * heading[0] * k[1] * up;
    }
    motion
}

/// The open sea's motion at `q` and `t` from the bands named.
pub fn motion(
    table: &SeaTable,
    bands: Range<usize>,
    depth: f64,
    chop: f64,
    reach: usize,
    q: [f64; 2],
    t: f64,
) -> Motion {
    let mut sum = Motion::default();
    for index in bands.start..bands.end.min(BANDS) {
        sum.add(&band(table, index, depth, chop, reach, q, t), 1.0);
    }
    sum
}
