//! The sea a scene shows: `svc-ocean`'s sea where it stands in the scene,
//! what its water looks like, and what keeps it out of a hull.

use serde::{Deserialize, Serialize};
use svc_ocean::SeaState;

use crate::RenderHandle;

/// The scene's sea. It holds what the sea is, not how it lies at a moment:
/// the renderer works out every wave from it at the presentation time, so
/// it is sent when the sea changes and never for a frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OceanDescriptor {
    /// The waves (`svc-ocean`), the same ones gameplay floats boats on.
    pub sea: SeaState,
    /// What it becomes by the changes that had not begun when it was sent,
    /// in the order they begin.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub coming: Vec<SeaState>,
    /// The sea's time when the presentation time is 0, seconds. The two run
    /// together, so it stays as the sea was created with.
    pub epoch: f64,
    /// Where the sea's anchor (its coordinate 0, at height 0) stands in the
    /// scene. A world-origin rebase moves it with everything else.
    pub anchor: [f64; 3],
    pub look: OceanLook,
}

impl OceanDescriptor {
    /// The sea at sea time `time`, and what it becomes next.
    pub fn at(&self, time: f64) -> (&SeaState, Option<&SeaState>) {
        let begun = (self.coming.iter())
            .take_while(|sea| sea.begun(time))
            .count();
        let now = begun.checked_sub(1).map_or(&self.sea, |i| &self.coming[i]);
        (now, self.coming.get(begun))
    }
}

/// What the sea's water looks like. Colours are linear.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OceanLook {
    /// The share of the daylight deep water sends back up, by channel: its
    /// colour seen from above.
    pub water_color: [f32; 3],
    /// How much light each metre of water takes, by channel (per metre).
    /// Red goes first in clear water; silt takes blue too.
    pub absorption: [f32; 3],
    /// The light that comes through a crest with the sun behind it, by
    /// channel, as a share of the sun's.
    pub crest_color: [f32; 3],
    /// The share of light foam sends back, by channel.
    pub foam_color: [f32; 3],
    /// How readily crests break into foam: 0 never, 1 as a sea does, more
    /// for a whiter one.
    pub foam: f32,
}

impl Default for OceanLook {
    /// Clear, deep, temperate water.
    fn default() -> Self {
        Self {
            water_color: [0.004, 0.030, 0.046],
            absorption: [0.42, 0.085, 0.055],
            crest_color: [0.010, 0.085, 0.070],
            foam_color: [0.86, 0.90, 0.92],
            foam: 1.0,
        }
    }
}

/// A space the sea stays out of, whatever its waves do: the inside of a
/// hull. The sea's surface is not drawn in it, and an eye in it sees air
/// below sea level.
///
/// It is a box in its node's space that may narrow toward its ends and its
/// floor, so it lies inside a hull's planking without showing past it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OceanDryVolumeDescriptor {
    /// The node it moves with; None stands in the scene.
    pub node: Option<RenderHandle>,
    /// Its centre and its turn (a unit quaternion x, y, z, w) in the node's
    /// space. Its own z runs along the hull, y up and x across.
    pub center: [f32; 3],
    pub rotation: [f32; 4],
    pub half_extents: [f32; 3],
    /// The share of its width left at its −z end and at its +z end; between
    /// them it follows a parabola from the whole width at the middle.
    pub ends: [f32; 2],
    /// The share of its width left at its floor, straight from its top.
    pub floor: f32,
}

impl Default for OceanDryVolumeDescriptor {
    fn default() -> Self {
        Self {
            node: None,
            center: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            half_extents: [1.0; 3],
            ends: [1.0; 2],
            floor: 1.0,
        }
    }
}
