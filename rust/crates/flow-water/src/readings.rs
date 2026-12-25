//! What the calls read of the water: a copy of what is wet, so they never wait
//! for a step.

use voxel_pockets::{Label, Node, Pockets};

use crate::{
    sheet::{Patch, Stream},
    Saved,
};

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
    /// The nodes alone, to look one up in: hundreds of bodies do each step.
    pub(crate) nodes: Vec<Node>,
    pub streams: Vec<Stream>,
}

impl Readings {
    pub fn wet(&self) -> &[Wet] {
        &self.wet
    }

    /// How wide a cell of the water is, m.
    pub fn cell(&self) -> f32 {
        self.cell
    }

    /// What to keep of the water while its place is not there: for each node
    /// that holds some, its lowest voxel and the volume. What flows stops.
    pub fn save(&self, pockets: &Pockets) -> Vec<Saved> {
        let side = pockets.side();
        let at = |voxel: usize| [voxel % side, voxel / side % side, voxel / (side * side)];
        let held = self.wet.iter().filter(|wet| wet.volume > 0.0);
        held.filter_map(|wet| {
            let corner = pockets.cell_place(wet.node.cell).map(|along| along * side);
            let voxel = (0..side.pow(3))
                .filter(|&voxel| {
                    let at = at(voxel);
                    pockets.pocket_at([0, 1, 2].map(|k| corner[k] + at[k])) == Some(wet.node)
                })
                .min_by_key(|&voxel| at(voxel)[1])?;
            Some(Saved {
                cell: wet.node.cell,
                voxel: voxel as u32,
                volume: wet.volume,
            })
        })
        .collect()
    }

    /// The water at a point of the reading of the place that these were taken
    /// with; none in solid and past the edge.
    pub fn sample(&self, pockets: &Pockets, point: [f32; 3]) -> Option<Sample> {
        let voxel = self.voxel(pockets, point)?;
        Some(self.sample_of(pockets.pocket_at(voxel)?, point))
    }

    /// The fine voxel a point is in, none past the edge.
    fn voxel(&self, pockets: &Pockets, point: [f32; 3]) -> Option<[usize; 3]> {
        let last = pockets.dims().map(|cells| cells * pockets.side());
        let at = point.map(|along| (along / self.edge).floor());
        let inside = (0..3).all(|k| at[k] >= 0.0 && at[k] < last[k] as f32);
        inside.then(|| at.map(|along| along as usize))
    }

    /// The water at a point of a pocket.
    fn sample_of(&self, node: Node, point: [f32; 3]) -> Sample {
        let Ok(found) = self.nodes.binary_search(&node) else {
            return Sample::default();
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
        Sample {
            wet: under > 0.0,
            surface,
            pressure: if under > 0.0 {
                under.max(wet.head - point[1])
            } else {
                0.0
            },
            falling: wet.share * wet.falling,
            velocity: wet.velocity,
        }
    }

    /// The first water that stands at a point or below it, down to what is
    /// solid: what a body at the point floats in, or would fall into.
    pub fn under(&self, pockets: &Pockets, point: [f32; 3]) -> Option<Sample> {
        let side = pockets.side();
        let mut at = point;
        loop {
            let [x, y, z] = self.voxel(pockets, at)?;
            let node = pockets.pocket_at([x, y, z])?;
            let sample = self.sample_of(node, at);
            if sample.surface.is_some() {
                return Some(sample);
            }
            // On through the floor of the cell, if that is open here.
            let foot = x % side + side * side * (z % side);
            if pockets.label_in(node.cell, foot) != Label::Pocket(node.index) {
                return None;
            }
            at[1] = ((y - y % side) as f32 - 0.5) * self.edge;
        }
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
