//! Lists of places that emitters give birth at, as the card reads them
//! (`particles.wgsl` `born`): they lie among the descriptions, so a step finds
//! them there and an emitter costs the processor the same however many places
//! it has.

use std::ops::Range;

use glam::{Vec2, Vec3};
use render_presentation::ParticlePlace;
use serde::{Deserialize, Serialize};

use super::rows::Vector;

/// The most of what is asked for at any place.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(super) struct Most {
    /// 1 where the places do not say how large their particles are.
    pub scale: f32,
    /// The air's own speed there.
    pub wind: f32,
}

impl Most {
    /// Of an emitter at its anchor.
    pub const NONE: Self = Self {
        scale: 1.0,
        wind: 0.0,
    };

    pub fn with(self, other: Self) -> Self {
        Self {
            scale: self.scale.max(other.scale),
            wind: self.wind.max(other.wind),
        }
    }
}

/// A list the card has.
pub(super) struct Places {
    pub vectors: Range<u32>,
    /// The corners all are born between, but for what the emitter adds.
    pub low: Vec3,
    pub high: Vec3,
    pub most: Most,
    /// The root of the scale, over all that are born: how much longer than
    /// their description says they live.
    pub mean_root: f32,
}

impl Places {
    pub fn count(&self) -> u32 {
        self.vectors.len() as u32 / 2
    }
}

/// Lays `places` out: two vectors for each. The first is where it is and the
/// share of all births that are at it or at one before it; the second how far
/// to either side, how large, and its own wind. Places without a weight are
/// left out; `None` when none is left.
pub(super) fn laid_out(places: &[ParticlePlace]) -> Option<(Vec<Vector>, Places)> {
    let having = || places.iter().filter(|place| place.weight > 0.0);
    let all: f64 = having().map(|place| f64::from(place.weight)).sum();
    let mut vectors = Vec::with_capacity(places.len() * 2);
    let mut laid = Places {
        vectors: 0..0,
        low: Vec3::INFINITY,
        high: Vec3::NEG_INFINITY,
        most: Most {
            scale: 0.0,
            wind: 0.0,
        },
        mean_root: 0.0,
    };
    let mut passed = 0.0;
    for place in having() {
        let scale = if place.scale > 0.0 { place.scale } else { 1.0 };
        let share = f64::from(place.weight) / all;
        passed += share;
        laid.mean_root += share as f32 * scale.sqrt();
        let [x, y, z] = place.position;
        vectors.push([x, y, z, passed as f32]);
        let [wind_x, wind_z] = place.wind;
        vectors.push([place.half_width, scale, wind_x, wind_z]);
        let at = Vec3::from(place.position);
        let side = Vec3::new(place.half_width.abs(), 0.0, place.half_width.abs());
        (laid.low, laid.high) = (laid.low.min(at - side), laid.high.max(at + side));
        laid.most = laid.most.with(Most {
            scale,
            wind: Vec2::from(place.wind).length(),
        });
    }
    // The last one's share ends where all of them do, whatever was rounded.
    let [.., last, _] = vectors.as_mut_slice() else {
        return None;
    };
    last[3] = 1.0;
    Some((vectors, laid))
}
