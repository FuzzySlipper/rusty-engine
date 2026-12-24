//! What the calls read of the water: a copy of what is wet, so they never wait
//! for a step.

use voxel_pockets::{Node, Pockets};

use crate::sheet::{Patch, Stream};

/// One node with water in it, or right above some.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wet {
    pub node: Node,
    /// m³, and the share of the node that is.
    pub volume: f64,
    pub share: f32,
    /// The height its water presses like.
    pub head: f32,
    /// The share of it that falls through.
    pub falling: f32,
    pub velocity: [f32; 3],
    /// The surface over it, none where nothing stands.
    pub surface: Option<Patch>,
}

/// The water at a point.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sample {
    /// Whether the point is under the surface as it is drawn.
    pub wet: bool,
    /// How high the water here stands, over the point or under it, and which
    /// way up its surface is.
    pub surface: Option<(f32, [f32; 3])>,
    /// The depth that would press as the water does here, m: more than what
    /// is over the point in a filled tunnel.
    pub pressure: f32,
    /// The share of the air here that is falling water.
    pub falling: f32,
    /// m/s.
    pub velocity: [f32; 3],
}

/// The water of a box.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Room {
    /// Of the nodes whose middles are in the box, m³.
    pub volume: f64,
    /// The highest that any of it stands, none without any.
    pub level: Option<f32>,
}

/// A place's water as it was at one moment.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Readings {
    pub(crate) edge: f32,
    pub(crate) cell: f32,
    /// By their nodes.
    pub(crate) wet: Vec<Wet>,
    pub streams: Vec<Stream>,
}

impl Readings {
    pub fn wet(&self) -> &[Wet] {
        &self.wet
    }

    /// The water at a point of the reading of the place that these were taken
    /// with; none in solid and past the edge.
    pub fn sample(&self, pockets: &Pockets, point: [f32; 3]) -> Option<Sample> {
        let last = pockets.dims().map(|cells| cells * pockets.side());
        let at = point.map(|along| (along / self.edge).floor());
        if !(0..3).all(|k| at[k] >= 0.0 && at[k] < last[k] as f32) {
            return None;
        }
        let node = pockets.pocket_at(at.map(|along| along as usize))?;
        let Ok(found) = self.wet.binary_search_by_key(&node, |wet| wet.node) else {
            return Some(Sample::default());
        };
        let wet = &self.wet[found];
        let surface = wet.surface.map(|patch| {
            let [x, z] = [point[0], point[2]].map(|along| (along / self.cell).fract());
            let (height, slope) = patch.at(x, z);
            let [x, z] = slope.map(|slope| -slope / self.cell);
            let size = (x * x + z * z + 1.0).sqrt().recip();
            (height, [x * size, size, z * size])
        });
        let under = surface.map_or(0.0, |(height, _)| height - point[1]);
        Some(Sample {
            wet: under > 0.0,
            surface,
            pressure: if under > 0.0 {
                under.max(wet.head - point[1])
            } else {
                0.0
            },
            falling: wet.share * wet.falling,
            velocity: wet.velocity,
        })
    }

    /// The water of a box of the place, in metres.
    pub fn room(&self, pockets: &Pockets, min: [f32; 3], max: [f32; 3]) -> Room {
        let mut room = Room::default();
        for wet in &self.wet {
            let pocket = &pockets.pockets(wet.node.cell)[usize::from(wet.node.index)];
            let inside = (0..3).all(|k| {
                let along = pocket.middle[k] * self.edge;
                along >= min[k] && along < max[k]
            });
            if !inside || wet.volume <= 0.0 {
                continue;
            }
            room.volume += wet.volume;
            if let Some(patch) = &wet.surface {
                let height = patch.at(0.5, 0.5).0;
                room.level = Some(room.level.map_or(height, |level| level.max(height)));
            }
        }
        room
    }
}
