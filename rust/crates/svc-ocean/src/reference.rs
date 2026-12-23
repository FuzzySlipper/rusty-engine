//! The cases both observers are tested on.

use crate::{table::texel, Motion, Sea, SeaConditions, SeaTable, PATCH};

/// One long-crested wave: 1 m high above the mean surface, 51.27 m long, in
/// band [`CREST_BAND`], travelling toward `(0.6, 0.8)`, with a crest at the
/// anchor at time 0.
pub const CREST_BAND: usize = 1;
pub const CREST_POINT: (i32, i32) = (9, 12);
pub const CREST_HEIGHT: f64 = 1.0;

/// The crest's sea: deep enough that its waves do not feel the bed.
pub const CREST_SEA: Sea = Sea {
    seed: 0,
    depth: 500.0,
};

/// Where and when to look at the crest: the crest that stood at the anchor
/// has moved on and the water here is on its way up.
pub const CREST_PLACE: [f64; 2] = [12.5, -7.25];
pub const CREST_TIME: f64 = 101.687_5;

/// The crest's table at any size of at least 64.
pub fn crest(size: usize) -> SeaTable {
    let mut table = SeaTable::zero(size);
    let (n, m) = CREST_POINT;
    table.bands[CREST_BAND].waves[texel(size, n, m)] = [CREST_HEIGHT as f32, 0.0];
    table
}

/// The crest in closed form, with chop 1.
pub fn crest_motion(q: [f64; 2], t: f64) -> Motion {
    // |(9, 12)| = 15, and deep water: k = 2π 15 / 769, ω² = g k rounded to
    // whole turns in 16384 s.
    let k = std::f64::consts::TAU * 15.0 / PATCH[CREST_BAND];
    let omega = crate::frequency(crate::turns(k, CREST_SEA.depth));
    let along = 0.6 * q[0] + 0.8 * q[1];
    let (sin, cos) = (k * along - omega * t).sin_cos();
    Motion {
        displacement: [-0.6 * sin, cos, -0.8 * sin],
        velocity: [0.6 * omega * cos, omega * sin, 0.8 * omega * cos],
        slope: [-0.6 * k * sin, -0.8 * k * sin],
        squeeze: [-0.36 * k * cos, -0.64 * k * cos, -0.48 * k * cos],
    }
}

/// A whole sea: a gale with an older swell across it over a shelf 60 m deep.
pub const SHARED_SEA: Sea = Sea {
    seed: 12_190,
    depth: 60.0,
};

/// The conditions of [`SHARED_SEA`].
pub fn shared_conditions() -> SeaConditions {
    SeaConditions::rough_sea()
}

/// Sea coordinates to compare the shared waves at: the anchor, lattice and
/// off-lattice places, a place a boat reaches in an afternoon and one so far
/// out that f32 coordinates would have lost the waves.
pub const PLACES: [[f64; 2]; 6] = [
    [0.0, 0.0],
    [96.0, -32.0],
    [12.5, -7.25],
    [-731.337, 415.071],
    [18_234.56, -9_321.09],
    [1_250_000.25, 2_400_000.75],
];

/// Sea times to compare at: the start, a gameplay keyframe, a fraction of a
/// step, an hour in, and past the period.
pub const TIMES: [f64; 5] = [0.0, 100.0, 100.437_5, 3_600.008_333, 20_000.123];
