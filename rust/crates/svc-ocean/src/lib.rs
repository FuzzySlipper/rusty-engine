//! One sea, defined once and evaluated by both of its observers: gameplay on
//! the CPU and the renderer on the GPU (#12190, #12191).
//!
//! # Lane
//!
//! `rust-service`. It knows waves on open water, an authored bed and shelter,
//! and time as a number. It does not know what draws the sea, what floats on
//! it, or who advances its clock.
//!
//! # Coordinates and units
//!
//! Metres, seconds, radians, `y` up. The product anchors a sea at a world
//! point. A **sea coordinate** `q` is a horizontal place `[x, z]` measured
//! from the anchor, and heights are measured up from the anchor. Work out
//! `q` in f64 and wrap it to a band's patch in f64 ([`wrap`]); only the
//! remainder goes to f32. A rebased world origin moves the anchor's place in
//! the scene and leaves `q`, and so every wave, where it was.
//!
//! Sea time `t` is a number of seconds. Gameplay evaluates at the admitted
//! simulation time and the renderer at the Engine's presentation time.
//!
//! # Waves
//!
//! The surface is a sum of plane waves. Wave `k` (a horizontal wavenumber
//! vector, radians a metre) travels **toward** `+k`:
//!
//! ```text
//! phase(k)   = k·q − ω(k) t
//! η(q, t)    = Re Σ_k c_k e^{i phase}                      height
//! D(q, t)    = Re Σ_k i k̂ coth(|k| d) c_k e^{i phase}      horizontal displacement
//! E |c_k|²   = 2 S(k) Δk²                                  energy: ⟨η²⟩ = Σ |c_k|² / 2
//! ```
//!
//! `c_k` is metres. The water that rests at `q` is drawn, and floats a boat,
//! at
//!
//! ```text
//! P(q, t) = (q.x + χ D_x,  level + η,  q.z + χ D_z)
//! ```
//!
//! with the conditions' chop `χ`; at `χ = 1` each wave moves its water in the
//! orbit linear theory gives it, which sharpens crests and widens troughs.
//! The surface's normal is `∂P/∂q.z × ∂P/∂q.x`, the water's velocity is
//! `∂P/∂t` at fixed `q`, and the compression is the Jacobian
//! `(1 + χ ∂D_x/∂x)(1 + χ ∂D_z/∂z) − (χ ∂D_x/∂z)²`: below 1 the surface is
//! squeezed, below 0 it folds.
//!
//! In the half-spectrum form an inverse FFT takes,
//!
//! ```text
//! h̃(k, t) = ½ (c_k e^{−iωt} + conj(c_{−k}) e^{+iωt})
//! η = Σ_k h̃ e^{ik·q},   χD = Σ_k i χ k̂ coth(|k| d) h̃ e^{ik·q},   ∂/∂x = i k_x
//! ```
//!
//! # Dispersion and phase
//!
//! `ω² = g k tanh(k d)` for the sea's depth `d`, then rounded to a whole
//! number of turns in [`PERIOD`] seconds ([`turns`]). The rounding is under
//! 0.2 % for the longest wave a band carries. It lets both observers compute
//! the same phase at any time without f64: with
//! `time32 = `[`time32`]`(t)`, a wave has turned by
//! `turns.wrapping_mul(time32)` parts in 2³² of a whole turn. The sea repeats
//! after [`PERIOD`] (about four and a half hours).
//!
//! # Bands
//!
//! The waves are split into [`BANDS`] bands, longest first. A band is a
//! square patch of side [`PATCH`]`[b]`, periodic in both directions, whose
//! waves lie on the lattice `k = 2π (n, m) / PATCH[b]`. At FFT size `N` a band
//! keeps the lattice points with `|(n, m)| ≤ N / 3` ([`reach`]), so the
//! shortest wave spans three texels.
//!
//! - Every wavenumber's energy is split between at most two neighbouring
//!   bands by weights that add to 1 ([`band_energy`]). The handover runs from
//!   lattice radius [`FADE_FROM`] to [`SHARED_REACH`] of the longer band.
//! - The random part of `c_k` is keyed by the seed, the band and `(n, m)`
//!   ([`table::random_amplitude`]). The FFT size takes no part in it.
//!
//! So a size of 128 carries every wave all sizes share ([`SHARED_REACH`] =
//! 128 / 3), with the same coefficients to the bit, and a larger size adds
//! only shorter waves to the last band. 64 loses waves the others have: it is
//! for a restricted renderer.
//!
//! Lattice point `(n, m)` is stored at texel `(n mod N, m mod N)`, row `m`,
//! and texel `(i, j)` of an evaluated band is the water at
//! `q = (i, j) · PATCH[b] / N` exactly: sample it at
//! `uv = q / PATCH[b] + 0.5 / N`. The inverse FFT has the `+i` exponent and no
//! `1 / N²` factor.
//!
//! # Conditions
//!
//! A sea keeps its seed and depth for life ([`Sea`]). Its conditions (wind,
//! swell, level, chop) may change over a stated time ([`SeaState`]): every
//! wave keeps its phase and its random part, and only its amplitude moves
//! from the old conditions' to the new ones'.
//!
//! # Near the shore
//!
//! A [`Coast`] holds an authored bed height and shelter. Each band's
//! displacement is scaled by [`coast::attenuation`] at `q`, before the bands
//! are added. The scale's own gradient is left out of slopes and compression
//! by both observers.
//!
//! Low ground is the sea's only where the sea can get to it: each sample's
//! [`Coast::sill`] is the mean level at which it does, and [`coast::Shore::sea`]
//! the rule both observers read it by.
//!
//! # Gameplay's evaluator
//!
//! [`waves::SeaWaves`] turns the shared waves into keyframes by inverse FFT,
//! and [`surface::Moment`] reads the sea at any time between them: the height,
//! normal and velocity over a world place, and rays.
//!
//! # Testing an observer
//!
//! [`direct`] adds the waves one by one in f64: the answer both observers are
//! measured against. [`reference`] holds the cases both use: one crest with a
//! closed form, and a sea with the shared waves at fixed places and times.

#![forbid(unsafe_code)]

pub mod coast;
pub mod direct;
mod fft;
pub mod reference;
pub mod spectrum;
pub mod state;
pub mod surface;
pub mod table;
pub mod waves;

pub use coast::{Coast, CoastBeyond};
pub use direct::Motion;
pub use spectrum::{SeaConditions, Spectrum};
pub use state::SeaState;
pub use surface::{Hit, Moment, Sample};
pub use table::{BandTable, SeaTable};
pub use waves::{Keyframe, SeaWaves};

use std::f64::consts::TAU;

/// Standard gravity, m/s².
pub const GRAVITY: f64 = 9.81;

/// Sea water at 15 °C, kg/m³.
pub const SEA_WATER_DENSITY: f64 = 1025.0;

/// How many bands a sea is split into.
pub const BANDS: usize = 4;

/// The side of each band's periodic patch, metres, longest waves first. No
/// two share a short common multiple, so the whole sea does not visibly
/// repeat where one band does.
pub const PATCH: [f64; BANDS] = [4096.0, 769.0, 143.9, 27.1];

/// The lattice radius at which a band starts handing its energy to the next
/// shorter one. The handover ends at [`SHARED_REACH`].
pub const FADE_FROM: f64 = 24.0;

/// The lattice radius every FFT size of at least 128 carries in every band.
pub const SHARED_REACH: usize = 42;

/// Seconds after which the whole sea repeats: every wave turns a whole
/// number of times in it.
pub const PERIOD: f64 = 16_384.0;

/// A sea's identity: what stays the same while its conditions change.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Sea {
    /// Chooses the random part of every wave.
    pub seed: u64,
    /// The open sea's still-water depth, metres. It sets how fast long waves
    /// travel and limits how high they stand.
    pub depth: f64,
}

/// The lattice radius a band keeps at FFT size `size`.
pub const fn reach(size: usize) -> usize {
    size / 3
}

/// A lattice point's wavenumber vector `[k_x, k_z]`, radians a metre.
pub fn wavenumber(band: usize, n: i32, m: i32) -> [f64; 2] {
    let step = TAU / PATCH[band];
    [f64::from(n) * step, f64::from(m) * step]
}

/// The share of the energy at wavenumber `k` that `band` carries. Shares over
/// all bands add to 1: each handover is a raised cosine in `ln k`.
pub fn band_energy(band: usize, k: f64) -> f64 {
    // How much of the energy at k has been handed on by band b, 0 to 1.
    let passed = |b: usize| {
        let radius = k * PATCH[b] / TAU;
        let u = (radius / FADE_FROM).ln() / (SHARED_REACH as f64 / FADE_FROM).ln();
        0.5 - 0.5 * (std::f64::consts::PI * u.clamp(0.0, 1.0)).cos()
    };
    let received = if band == 0 { 1.0 } else { passed(band - 1) };
    let kept = if band + 1 == BANDS {
        1.0
    } else {
        1.0 - passed(band)
    };
    received * kept
}

/// The angular frequency of a wave of wavenumber `k` over depth `depth`,
/// before it is rounded to whole turns.
pub fn dispersion(k: f64, depth: f64) -> f64 {
    (GRAVITY * k * (k * depth).tanh()).sqrt()
}

/// How many whole turns a wave makes in [`PERIOD`].
pub fn turns(k: f64, depth: f64) -> u32 {
    (dispersion(k, depth) * PERIOD / TAU).round() as u32
}

/// The angular frequency of a wave that makes `turns` turns in [`PERIOD`].
pub fn frequency(turns: u32) -> f64 {
    f64::from(turns) * TAU / PERIOD
}

/// Sea time as a 32-bit fraction of [`PERIOD`], under 4 µs a step.
pub fn time32(t: f64) -> u32 {
    // The cast saturates only for the fraction that rounds up to a whole
    // period, which is time zero again.
    let steps = (t / PERIOD).rem_euclid(1.0) * 4_294_967_296.0;
    steps.round() as u64 as u32
}

/// The angle `ω t` a wave has turned through, in `[0, 2π)`, from the wrapped
/// product both observers compute.
pub fn turned(turns: u32, time32: u32) -> f64 {
    f64::from(turns.wrapping_mul(time32)) * (TAU / 4_294_967_296.0)
}

/// `coth(k d)`: how much further a wave moves its water sideways than up.
pub fn orbit_width(k: f64, depth: f64) -> f64 {
    1.0 / (k * depth).tanh()
}

/// A sea coordinate wrapped into a band's patch, `[0, PATCH[band])` on each
/// axis. Do this in f64 before going to f32.
pub fn wrap(band: usize, q: [f64; 2]) -> [f64; 2] {
    q.map(|v| v.rem_euclid(PATCH[band]))
}
