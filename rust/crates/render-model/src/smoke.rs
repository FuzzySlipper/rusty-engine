//! Powder smoke in the open air, as it is drawn: Gaussian clouds of it. The
//! service that moves them (`flow-powder`) says where they are.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// All the powder smoke of a scene.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PowderSmokeDescriptor {
    pub clouds: Arc<SmokeClouds>,
    /// The share of light it scatters, linear RGB.
    pub albedo: [f32; 3],
    /// How much of the light it scatters goes on forward, from 0 to under 1.
    pub anisotropy: f32,
    /// How broken by billows it is: 0 is even haze, 1 all lumps and holes.
    pub billows: f32,
    /// How far the wind has taken it, metres: its billows go with it.
    pub drifted: [f32; 3],
}

impl Default for PowderSmokeDescriptor {
    /// None, of black powder's: white, a little warm.
    fn default() -> Self {
        Self {
            clouds: Arc::default(),
            albedo: [0.97, 0.965, 0.95],
            anisotropy: 0.55,
            billows: 0.6,
            drifted: [0.0; 3],
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SmokeClouds(pub Vec<SmokeCloud>);

impl PartialEq for SmokeClouds {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other) || self.0 == other.0
    }
}

/// A Gaussian of smoke.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SmokeCloud {
    pub at: [f32; 3],
    /// The square metres it hides in all.
    pub hides: f32,
    /// Its covariance: xx, yy, zz, xy, xz, yz, in square metres.
    pub spread: [f32; 6],
    /// The height of the ground under it.
    pub ground: f32,
}
