//! Every wave's amplitude, made once for each change of conditions.

use svc_rng::{RngSeed, ScopedRng};

use crate::{
    band_energy, reach, turns, wavenumber, Sea, SeaConditions, SeaState, Spectrum, BANDS, PATCH,
    SHARED_REACH,
};

/// One band's waves at one FFT size, stored in texel order: lattice point
/// `(n, m)` at `(m mod size) * size + (n mod size)`.
#[derive(Debug, Clone, PartialEq)]
pub struct BandTable {
    pub size: usize,
    /// `c_k`, metres, as `[re, im]`. Zero outside the reach and at `(0, 0)`.
    pub waves: Vec<[f32; 2]>,
}

/// Every band's waves for one set (or mixture) of conditions.
#[derive(Debug, Clone, PartialEq)]
pub struct SeaTable {
    pub bands: [BandTable; BANDS],
}

/// The texel lattice point `(n, m)` is stored at.
pub fn texel(size: usize, n: i32, m: i32) -> usize {
    let wrap = |v: i32| v.rem_euclid(size as i32) as usize;
    wrap(m) * size + wrap(n)
}

/// The lattice points a band keeps out to radius `reach`, without `(0, 0)`.
pub fn lattice(reach: usize) -> impl Iterator<Item = (i32, i32)> {
    let r = reach as i32;
    (-r..=r)
        .flat_map(move |m| (-r..=r).map(move |n| (n, m)))
        .filter(move |&(n, m)| (n, m) != (0, 0) && n * n + m * m <= r * r)
}

/// The random part of a wave: a complex Gaussian with a mean square of 1,
/// from the sea's seed, the band and the lattice point alone.
pub fn random_amplitude(seed: u64, band: usize, n: i32, m: i32) -> [f64; 2] {
    let key = (band as u64) << 32 | u64::from(n as i16 as u16) << 16 | u64::from(m as i16 as u16);
    let mut draws = ScopedRng::new(RngSeed::new(seed ^ key.rotate_left(20)), "ocean-wave");
    // (0, 1] and [0, 1), 53 bits each.
    let mut uniform = || (draws.next_u64() >> 11) as f64 / (1u64 << 53) as f64;
    let radius = (-(1.0 - uniform()).ln()).sqrt();
    let angle = std::f64::consts::TAU * uniform();
    [radius * angle.cos(), radius * angle.sin()]
}

impl BandTable {
    pub fn zero(size: usize) -> Self {
        Self {
            size,
            waves: vec![[0.0; 2]; size * size],
        }
    }

    pub fn wave(&self, n: i32, m: i32) -> [f32; 2] {
        self.waves[texel(self.size, n, m)]
    }
}

impl SeaTable {
    /// The waves of `conditions` at FFT size `size`.
    pub fn new(sea: Sea, conditions: &SeaConditions, size: usize) -> Self {
        let spectrum = Spectrum::new(conditions, sea.depth);
        let swell = swell_scale(sea, conditions, &spectrum);
        Self {
            bands: std::array::from_fn(|band| {
                let mut table = BandTable::zero(size);
                let cell = (std::f64::consts::TAU / PATCH[band]).powi(2);
                let radius = if band + 1 == BANDS {
                    reach(size)
                } else {
                    reach(size).min(SHARED_REACH)
                };
                for (n, m) in lattice(radius) {
                    let k = wavenumber(band, n, m);
                    let share = band_energy(band, k[0].hypot(k[1]));
                    if share == 0.0 {
                        continue;
                    }
                    let mut density = spectrum.wind_sea(k);
                    if swell > 0.0 {
                        density += swell * spectrum.swell_shape(k);
                    }
                    let amplitude = (2.0 * density * share * cell).sqrt();
                    let random = random_amplitude(sea.seed, band, n, m);
                    table.waves[texel(size, n, m)] = random.map(|part| (part * amplitude) as f32);
                }
                table
            }),
        }
    }

    pub fn zero(size: usize) -> Self {
        Self {
            bands: std::array::from_fn(|_| BandTable::zero(size)),
        }
    }

    /// The waves a state's change starts from, or `None` when nothing is
    /// changing, and the waves it goes to. A wave's amplitude at sea time `t`
    /// is `from + (to − from) · blend(t)`.
    pub fn of_state(state: &SeaState, size: usize) -> (Option<Self>, Self) {
        let to = Self::new(state.sea, &state.to, size);
        if state.from.is_empty() {
            return (None, to);
        }
        let mut from = Self::zero(size);
        for (conditions, weight) in &state.from {
            let part = Self::new(state.sea, conditions, size);
            for (sum, band) in from.bands.iter_mut().zip(&part.bands) {
                for (sum, wave) in sum.waves.iter_mut().zip(&band.waves) {
                    sum[0] += wave[0] * *weight as f32;
                    sum[1] += wave[1] * *weight as f32;
                }
            }
        }
        (Some(from), to)
    }

    /// The mean square height of the whole sea's waves, m².
    pub fn variance(&self) -> f64 {
        self.bands
            .iter()
            .flat_map(|band| &band.waves)
            .map(|c| 0.5 * (f64::from(c[0]).powi(2) + f64::from(c[1]).powi(2)))
            .sum()
    }

    /// The significant wave height: four standard deviations of the surface.
    pub fn significant_height(&self) -> f64 {
        4.0 * self.variance().sqrt()
    }
}

/// Turns in [`crate::PERIOD`] for every texel of a band, in the table's
/// order. They depend on the sea's depth only, not on its conditions.
pub fn band_turns(sea: Sea, band: usize, size: usize) -> Vec<u32> {
    let mut all = vec![0; size * size];
    for (n, m) in lattice(reach(size)) {
        let k = wavenumber(band, n, m);
        all[texel(size, n, m)] = turns(k[0].hypot(k[1]), sea.depth);
    }
    all
}

/// What the swell's shape is multiplied by so that the waves this seed draws
/// carry the stated height. Taken over the shared waves, so it is the same at
/// every size.
fn swell_scale(sea: Sea, conditions: &SeaConditions, spectrum: &Spectrum) -> f64 {
    if conditions.swell_height <= 0.0 {
        return 0.0;
    }
    let mut energy = 0.0;
    for (band, patch) in PATCH.iter().enumerate() {
        let cell = (std::f64::consts::TAU / patch).powi(2);
        for (n, m) in lattice(SHARED_REACH) {
            let k = wavenumber(band, n, m);
            let density = spectrum.swell_shape(k) * band_energy(band, k[0].hypot(k[1])) * cell;
            if density > 0.0 {
                let [re, im] = random_amplitude(sea.seed, band, n, m);
                energy += density * (re * re + im * im);
            }
        }
    }
    if energy > f64::MIN_POSITIVE {
        conditions.swell_height.powi(2) / 16.0 / energy
    } else {
        0.0
    }
}
