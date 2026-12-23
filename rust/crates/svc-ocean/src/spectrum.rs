//! How much energy each wave carries, from the conditions a product sets.
//!
//! The wind sea is a TMA spectrum: JONSWAP (Hasselmann et al. 1973) with its
//! peak from wind and fetch, Mitsuyasu's peakedness (1980), and the
//! Kitaigorodskii depth factor (Thompson and Vincent's fit). Its directions
//! follow Donelan and Banner's spreading. Horvath, "Empirical directional wave
//! spectra for computer graphics" (2015), collects all of these. The swell is
//! a separate narrow peak whose height the product states.

use crate::{dispersion, GRAVITY};

/// Peak widening below and above the wind sea's peak frequency.
const PEAK_WIDTH: [f64; 2] = [0.07, 0.09];

/// `g F / U²` at which a wind sea is fully developed: the fetch where the
/// JONSWAP peak meets the Pierson–Moskowitz peak `0.855 g / U`.
const DEVELOPED_FETCH: f64 = 17_036.0;

/// The slowest wind that raises a sea, m/s.
const CALM_WIND: f64 = 0.5;

/// The shortest fetch a wind sea grows over, metres.
const SHORTEST_FETCH: f64 = 100.0;

/// A swell's standard deviation in frequency, as a part of its peak, and the
/// sharpness of its spread (half its energy lies within 5° of its heading).
/// Any narrower and the longest swells would fall between lattice points.
const SWELL_WIDTH: f64 = 0.12;
const SWELL_SHARPNESS: f64 = 7.0;

/// What a product sets, and may change over time. The defaults are a calm
/// sea at the anchor's height.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SeaConditions {
    /// The mean surface's height above the sea's anchor, metres.
    pub level: f64,
    /// The wind's velocity over the ground 10 m up, `[x, z]` in m/s: it blows
    /// toward this direction and the wind sea follows it.
    pub wind: [f64; 2],
    /// How far the wind has blown over open water, metres. A sea stops
    /// growing with fetch once it is fully developed.
    pub fetch: f64,
    /// The swell's significant height, metres; 0 is no swell. The sea carries
    /// exactly this energy as swell, whatever its seed.
    pub swell_height: f64,
    /// The swell's peak period, seconds.
    pub swell_period: f64,
    /// The direction the swell travels toward, `[x, z]`, of any length.
    pub swell_direction: [f64; 2],
    /// How far waves carry their water sideways: 0 for rounded waves, 1 for
    /// the orbits of linear theory, more for sharper crests.
    pub chop: f64,
}

impl Default for SeaConditions {
    fn default() -> Self {
        Self {
            level: 0.0,
            wind: [0.0, 0.0],
            fetch: 100_000.0,
            swell_height: 0.0,
            swell_period: 12.0,
            swell_direction: [1.0, 0.0],
            chop: 1.0,
        }
    }
}

impl SeaConditions {
    /// Small waves behind a headland, with a trace of swell.
    pub fn sheltered_bay() -> Self {
        Self {
            wind: [4.0, 0.0],
            fetch: 3_000.0,
            swell_height: 0.12,
            swell_period: 9.0,
            ..Self::default()
        }
    }

    /// Long swell under a light breeze.
    pub fn open_swell() -> Self {
        Self {
            wind: [6.0, 0.0],
            fetch: 80_000.0,
            swell_height: 2.2,
            swell_period: 13.0,
            swell_direction: [0.8, 0.6],
            ..Self::default()
        }
    }

    /// A gale over a long fetch with an older swell across it.
    pub fn rough_sea() -> Self {
        Self {
            wind: [18.0, 0.0],
            fetch: 250_000.0,
            swell_height: 2.5,
            swell_period: 14.0,
            swell_direction: [0.5, 0.866],
            ..Self::default()
        }
    }
}

/// A sea's energy density over wavenumber, for one set of conditions.
#[derive(Debug, Clone, Copy)]
pub struct Spectrum {
    depth: f64,
    wind: Option<WindSea>,
    swell_peak: f64,
    swell_heading: [f64; 2],
}

#[derive(Debug, Clone, Copy)]
struct WindSea {
    heading: [f64; 2],
    alpha: f64,
    peak: f64,
    peakedness: f64,
}

impl Spectrum {
    pub fn new(conditions: &SeaConditions, depth: f64) -> Self {
        let speed = conditions.wind[0].hypot(conditions.wind[1]);
        let wind = (speed >= CALM_WIND).then(|| {
            let growth = (GRAVITY * conditions.fetch.max(SHORTEST_FETCH) / (speed * speed))
                .min(DEVELOPED_FETCH);
            WindSea {
                heading: unit(conditions.wind),
                alpha: 0.076 * growth.powf(-0.22),
                peak: 22.0 * GRAVITY / speed * growth.powf(-1.0 / 3.0),
                peakedness: (7.0 * growth.powf(-1.0 / 7.0)).clamp(1.0, 7.0),
            }
        });
        Self {
            depth,
            wind,
            swell_peak: std::f64::consts::TAU / conditions.swell_period.max(1.0),
            swell_heading: unit(conditions.swell_direction),
        }
    }

    /// The wind sea's peak angular frequency, if there is wind.
    pub fn wind_peak(&self) -> Option<f64> {
        self.wind.map(|wind| wind.peak)
    }

    /// The wind sea's energy density at wavenumber `k`, m² per (rad/m)².
    pub fn wind_sea(&self, k: [f64; 2]) -> f64 {
        let Some(wind) = self.wind else {
            return 0.0;
        };
        let (length, omega, slope) = self.polar(k);
        let ratio = omega / wind.peak;
        let width = PEAK_WIDTH[usize::from(ratio > 1.0)];
        let bump = (-(ratio - 1.0).powi(2) / (2.0 * width * width)).exp();
        let jonswap = wind.alpha
            * GRAVITY
            * GRAVITY
            * omega.powi(-5)
            * (-1.25 * ratio.powi(-4)).exp()
            * wind.peakedness.powf(bump);
        jonswap
            * depth_factor(omega, self.depth)
            * spreading(wind_sharpness(ratio), angle(k, wind.heading))
            * slope
            / length
    }

    /// The swell's shape at wavenumber `k`, with total energy near 1; the
    /// table scales it to the height the conditions state.
    pub fn swell_shape(&self, k: [f64; 2]) -> f64 {
        let (length, omega, slope) = self.polar(k);
        let width = SWELL_WIDTH * self.swell_peak;
        let offset = (omega - self.swell_peak) / width;
        let density = (-0.5 * offset * offset).exp() / (width * std::f64::consts::TAU.sqrt());
        density * spreading(SWELL_SHARPNESS, angle(k, self.swell_heading)) * slope / length
    }

    /// `|k|`, `ω` and `dω/d|k|`.
    fn polar(&self, k: [f64; 2]) -> (f64, f64, f64) {
        let length = k[0].hypot(k[1]);
        let omega = dispersion(length, self.depth);
        let kd = length * self.depth;
        let sech2 = 1.0 - kd.tanh().powi(2);
        let slope = GRAVITY * (kd.tanh() + kd * sech2) / (2.0 * omega);
        (length, omega, slope)
    }
}

fn unit(v: [f64; 2]) -> [f64; 2] {
    let length = v[0].hypot(v[1]);
    if length > 0.0 {
        [v[0] / length, v[1] / length]
    } else {
        [1.0, 0.0]
    }
}

/// The angle between two directions, 0 to π.
fn angle(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] * b[1] - a[1] * b[0])
        .atan2(a[0] * b[0] + a[1] * b[1])
        .abs()
}

/// Waves this long feel the bed: the Kitaigorodskii factor.
fn depth_factor(omega: f64, depth: f64) -> f64 {
    let w = omega * (depth / GRAVITY).sqrt();
    if w <= 1.0 {
        0.5 * w * w
    } else if w < 2.0 {
        1.0 - 0.5 * (2.0 - w) * (2.0 - w)
    } else {
        1.0
    }
}

/// Donelan and Banner's sharpness at `ratio = ω / ω_peak`.
fn wind_sharpness(ratio: f64) -> f64 {
    if ratio < 0.95 {
        2.61 * ratio.max(0.56).powf(1.3)
    } else if ratio < 1.6 {
        2.28 * ratio.powf(-1.3)
    } else {
        10f64.powf(-0.4 + 0.8393 * (-0.567 * (ratio * ratio).ln()).exp())
    }
}

/// Energy per radian at `angle` from the heading; it integrates to 1 over a
/// whole turn.
fn spreading(sharpness: f64, angle: f64) -> f64 {
    let scale = sharpness / (2.0 * (sharpness * std::f64::consts::PI).tanh());
    scale / (sharpness * angle).cosh().powi(2)
}
