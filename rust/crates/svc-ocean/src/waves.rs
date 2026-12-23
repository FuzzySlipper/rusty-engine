//! The waves gameplay evaluates: every shared wave of a sea, turned into
//! **keyframes** by inverse FFT.
//!
//! A keyframe holds one instant of the sea, [`KEYFRAME_SECONDS`] after the one
//! before it. It is a function of the sea's state and its index alone: whoever
//! computes keyframe 812, on whatever thread, gets the same one.
//!
//! What a keyframe stores is not the surface at its texels but the
//! coefficients of a cubic B-spline through it, in space and in time. In
//! frequency space that is a division by the spline's own response, so it
//! costs nothing, and the surface read between texels and between keyframes is
//! smooth: its slopes and its velocity are the spline's derivatives.

use std::f32::consts::TAU;

use crate::{
    fft::{Fft, Grid},
    orbit_width,
    table::texel,
    time32, wavenumber, SeaState, SeaTable, BANDS, PATCH, SHARED_REACH,
};

/// The FFT size gameplay evaluates at: the smallest that carries every wave
/// all sizes share.
pub const GRID: usize = 128;

/// Sea time between keyframes. The shortest shared wave, 0.65 m, turns by a
/// fifth of a whole turn in it.
pub const KEYFRAME_SECONDS: f64 = 0.125;

/// Keyframes the surface at any time is read from.
pub const KEYFRAMES_READ: i64 = 4;

/// One band's waves in the half plane `n > 0, or n = 0 and m > 0`; each stands
/// for itself and the opposite one.
#[derive(Debug, Clone, Default)]
struct BandWaves {
    /// Where the wave and its opposite are stored.
    at: Vec<u32>,
    opposite: Vec<u32>,
    turns: Vec<u32>,
    /// Sideways displacement per metre of height, before the chop.
    side_x: Vec<f32>,
    side_z: Vec<f32>,
    /// ½ of `c_k` and of `c_{−k}`, over the spline's response: what a change
    /// of conditions starts from, and goes to.
    from: Vec<[f32; 4]>,
    to: Vec<[f32; 4]>,
}

/// A sea's waves between two changes of its conditions.
#[derive(Debug, Clone)]
pub struct SeaWaves {
    state: SeaState,
    fft: Fft,
    bands: [BandWaves; BANDS],
    /// Mean square height of the waves a change starts from, and goes to.
    variance: [f64; 2],
}

/// The sea at one instant.
#[derive(Debug, Clone)]
pub struct Keyframe {
    /// Its sea time, in units of [`KEYFRAME_SECONDS`].
    pub index: i64,
    /// For each band and texel, spline coefficients of height and sideways
    /// displacement `[η, D_x, D_z, 0]`, before the chop.
    pub(crate) bands: [Vec<[f32; 4]>; BANDS],
    /// The largest coefficient of height and of sideways displacement in each
    /// band. A spline never passes its coefficients, so these bound the
    /// surface between keyframes too.
    pub(crate) highest: [[f32; 2]; BANDS],
}

impl Keyframe {
    /// Memory the keyframe holds.
    pub fn bytes(&self) -> usize {
        self.bands
            .iter()
            .map(|band| std::mem::size_of_val(band.as_slice()))
            .sum()
    }
}

/// Working memory for [`SeaWaves::keyframe`].
#[derive(Debug, Clone)]
pub struct Workspace {
    first: Grid,
    second: Grid,
    paired: Grid,
    spare: Grid,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            first: Grid::zero(GRID),
            second: Grid::zero(GRID),
            paired: Grid::zero(GRID),
            spare: Grid::zero(GRID),
        }
    }
}

/// How much of a wave that turns `angle` radians a sample a cubic B-spline
/// through its own values would show: its coefficients are divided by this.
fn spline_response(angle: f64) -> f64 {
    (2.0 + angle.cos()) / 3.0
}

impl SeaWaves {
    pub fn new(state: &SeaState) -> Self {
        let (from, to) = SeaTable::of_state(state, GRID);
        Self::from_tables(state, from.as_ref(), &to)
    }

    /// The waves of tables of size [`GRID`], in place of the ones the state's
    /// conditions give: a sea with one crest in it, say.
    pub fn from_tables(state: &SeaState, from: Option<&SeaTable>, to: &SeaTable) -> Self {
        let sea = state.sea;
        let bands = std::array::from_fn(|band| {
            let mut waves = BandWaves::default();
            for (n, m) in crate::table::lattice(SHARED_REACH) {
                if n < 0 || (n == 0 && m < 0) {
                    continue;
                }
                let pair = |table: &SeaTable| {
                    let (a, b) = (table.bands[band].wave(n, m), table.bands[band].wave(-n, -m));
                    [a[0], a[1], b[0], b[1]]
                };
                let goes_to = pair(to);
                let comes_from = from.map_or(goes_to, pair);
                if goes_to == [0.0; 4] && comes_from == [0.0; 4] {
                    continue;
                }
                let k = wavenumber(band, n, m);
                let length = k[0].hypot(k[1]);
                let turns = crate::turns(length, sea.depth);
                let across = std::f64::consts::TAU / GRID as f64;
                let response = spline_response(f64::from(n) * across)
                    * spline_response(f64::from(m) * across)
                    * spline_response(crate::frequency(turns) * KEYFRAME_SECONDS);
                let scale = (0.5 / response) as f32;
                let side = orbit_width(length, sea.depth) / length;
                waves.at.push(texel(GRID, n, m) as u32);
                waves.opposite.push(texel(GRID, -n, -m) as u32);
                waves.turns.push(turns);
                waves.side_x.push((k[0] * side) as f32);
                waves.side_z.push((k[1] * side) as f32);
                waves.from.push(comes_from.map(|v| v * scale));
                waves.to.push(goes_to.map(|v| v * scale));
            }
            waves
        });
        Self {
            state: state.clone(),
            fft: Fft::new(GRID),
            bands,
            variance: [from.unwrap_or(to).variance(), to.variance()],
        }
    }

    pub fn state(&self) -> &SeaState {
        &self.state
    }

    /// Four standard deviations of the open sea's surface at sea time `t`.
    /// Every wave keeps its phase through a change, so heights mix as the
    /// waves do.
    pub fn significant_height(&self, t: f64) -> f64 {
        let [from, to] = self.variance.map(f64::sqrt);
        4.0 * (from + (to - from) * self.state.blend(t))
    }

    /// Memory the waves hold.
    pub fn bytes(&self) -> usize {
        // Two texels, turns, two sideways factors and two pairs of amplitudes.
        self.bands.iter().map(|band| band.at.len() * 52).sum()
    }

    /// The sea at `index · KEYFRAME_SECONDS`.
    pub fn keyframe(&self, index: i64, work: &mut Workspace) -> Keyframe {
        let t = index as f64 * KEYFRAME_SECONDS;
        let clock = time32(t);
        let blend = self.state.blend(t) as f32;
        let mut frame = Keyframe {
            index,
            bands: std::array::from_fn(|_| Vec::new()),
            highest: [[0.0; 2]; BANDS],
        };
        // Two real fields fit in one complex transform: each band's height
        // with its D_x, and two bands' D_z together.
        for pair in 0..BANDS / 2 {
            let bands = [2 * pair, 2 * pair + 1];
            work.paired.clear();
            for (slot, &band) in bands.iter().enumerate() {
                let grid = if slot == 0 {
                    &mut work.first
                } else {
                    &mut work.second
                };
                grid.clear();
                self.bands[band].place(clock, blend, slot == 1, grid, &mut work.paired);
                self.fft.inverse(grid, &mut work.spare);
            }
            self.fft.inverse(&mut work.paired, &mut work.spare);
            for (slot, &band) in bands.iter().enumerate() {
                let (grid, sideways) = if slot == 0 {
                    (&work.first, &work.paired.re)
                } else {
                    (&work.second, &work.paired.im)
                };
                let texels: Vec<[f32; 4]> = grid
                    .re
                    .iter()
                    .zip(&grid.im)
                    .zip(sideways)
                    .map(|((&up, &x), &z)| [up, x, z, 0.0])
                    .collect();
                frame.highest[band] = texels.iter().fold([0.0f32; 2], |most, texel| {
                    [
                        most[0].max(texel[0].abs()),
                        most[1].max(texel[1].abs()).max(texel[2].abs()),
                    ]
                });
                frame.bands[band] = texels;
            }
        }
        frame
    }
}

impl BandWaves {
    /// Writes the half-spectrum of `η + i D_x` to `own`, and adds that of
    /// `D_z` to `shared`, or of `i D_z` for the band that has its imaginary
    /// part.
    fn place(&self, clock: u32, blend: f32, imaginary: bool, own: &mut Grid, shared: &mut Grid) {
        for i in 0..self.at.len() {
            let (sin, cos) = sin_cos(self.turns[i].wrapping_mul(clock));
            let (a, b) = (&self.from[i], &self.to[i]);
            let [cr, ci, dr, di] = [0, 1, 2, 3].map(|v| a[v] + (b[v] - a[v]) * blend);
            // h̃(k) = ½ (c_k e^{−iωt} + conj(c_{−k} e^{−iωt})), and h̃(−k) is
            // its conjugate.
            let re = (cr * cos + ci * sin) + (dr * cos + di * sin);
            let im = (ci * cos - cr * sin) - (di * cos - dr * sin);
            let (at, opposite) = (self.at[i] as usize, self.opposite[i] as usize);
            // D̃ = i side h̃, so η + i D_x is h̃ (1 − side) here and
            // conj(h̃) (1 + side) at the opposite wave.
            let side = self.side_x[i];
            own.re[at] = re * (1.0 - side);
            own.im[at] = im * (1.0 - side);
            own.re[opposite] = re * (1.0 + side);
            own.im[opposite] = -im * (1.0 + side);
            let side = self.side_z[i];
            if imaginary {
                // i D̃_z = −side h̃.
                shared.re[at] -= side * re;
                shared.im[at] -= side * im;
                shared.re[opposite] += side * re;
                shared.im[opposite] -= side * im;
            } else {
                // D̃_z = i side h̃.
                shared.re[at] -= side * im;
                shared.im[at] += side * re;
                shared.re[opposite] -= side * im;
                shared.im[opposite] -= side * re;
            }
        }
    }
}

/// Sine and cosine of `phase` parts in 2³² of a turn, within 4e-7.
fn sin_cos(phase: u32) -> (f32, f32) {
    // The nearest quarter turn, and what is left: an eighth of a turn at most.
    let quarter = phase.wrapping_add(1 << 29) >> 30;
    let left = phase.wrapping_sub(quarter << 30) as i32 as f32 * (TAU / 4_294_967_296.0);
    let square = left * left;
    let sin =
        left * (1.0 + square * (-1.0 / 6.0 + square * (1.0 / 120.0 - square * (1.0 / 5_040.0))));
    let cos = 1.0
        + square
            * (-0.5 + square * (1.0 / 24.0 + square * (-1.0 / 720.0 + square * (1.0 / 40_320.0))));
    match quarter {
        0 => (sin, cos),
        1 => (cos, -sin),
        2 => (-sin, -cos),
        _ => (-cos, sin),
    }
}

/// The texel a wrapped sea coordinate lies in along one axis, and how far
/// into it: `(texel, fraction)`.
pub(crate) fn texel_at(band: usize, q: f64) -> (usize, f32) {
    let at = q * (GRID as f64 / PATCH[band]);
    let low = at.floor();
    (
        (low as i64).rem_euclid(GRID as i64) as usize,
        (at - low) as f32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sine_and_cosine_hold_all_the_way_round() {
        for i in 0..100_000u32 {
            let phase = i.wrapping_mul(42_949_673).wrapping_add(i);
            let angle = f64::from(phase) * std::f64::consts::TAU / 4_294_967_296.0;
            let (sin, cos) = sin_cos(phase);
            assert!((f64::from(sin) - angle.sin()).abs() < 4e-7);
            assert!((f64::from(cos) - angle.cos()).abs() < 4e-7);
        }
    }
}
