//! What a product puts into a place: fires, smoke let out, and shafts.

use std::collections::BTreeMap;

use voxel_pockets::{Node, Pockets};

use crate::transport::Feed;

/// Something that gives heat and smoke for as long as it is there.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Source {
    /// The voxels it fills, from the first corner up to but not with the
    /// second.
    pub min: [usize; 3],
    pub max: [usize; 3],
    pub watts: f64,
    /// Grams a second.
    pub smoke: f64,
    /// The share of its heat that leaves it as light and warms the solid it
    /// meets, not the air.
    pub radiant: f64,
    /// Watts burnt in the air it fills, which uses that up.
    pub burnt: f64,
    /// Grams a second.
    pub steam: f64,
}

/// A shaft or a pipe that is not in the voxels: air goes from one end to the
/// other, driven by a fan or by its own warmth. Ends are in voxels from the
/// place's corner; one that is past the place's edge leads outside.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shaft {
    pub from: [f64; 3],
    pub to: [f64; 3],
    /// Square metres.
    pub area: f64,
    /// Metres a second a fan drives the air at towards `to`.
    pub fan: Option<f64>,
}

/// Rays a fire's light is followed by. One of them is a four thousandth of
/// the sphere, a patch 13 cm wide from 2 m.
const RAYS: usize = 4096;

/// What a source reaches, by node, with the watts, grams of smoke, watts burnt
/// and grams of steam each second.
#[derive(Debug, Clone, Default)]
pub(crate) struct Reach {
    pub airs: Vec<(Node, [f64; 4])>,
    pub solids: Vec<(Node, f64)>,
}

impl Source {
    pub(crate) fn gives(&self) -> bool {
        [self.watts, self.smoke, self.burnt, self.steam] != [0.0; 4]
    }

    /// The air its voxels are part of gets its smoke and heat. One with no air
    /// in it warms the solid it is buried in.
    pub(crate) fn reach(&self, pockets: &Pockets) -> Reach {
        let mut airs: BTreeMap<Node, f64> = BTreeMap::new();
        let mut solids: BTreeMap<Node, f64> = BTreeMap::new();
        let mut buried: BTreeMap<Node, f64> = BTreeMap::new();
        for z in self.min[2]..self.max[2] {
            for y in self.min[1]..self.max[1] {
                for x in self.min[0]..self.max[0] {
                    if let Some(pocket) = pockets.pocket_at([x, y, z]) {
                        *airs.entry(pocket).or_default() += 1.0;
                    } else if let Some(part) = pockets.part_at([x, y, z]) {
                        *buried.entry(part).or_default() += 1.0;
                    }
                }
            }
        }
        let air: f64 = airs.values().sum();
        if air == 0.0 {
            let voxels: f64 = buried.values().sum();
            return Reach {
                airs: Vec::new(),
                solids: (buried.into_iter())
                    .map(|(part, count)| (part, self.watts * count / voxels))
                    .collect(),
            };
        }
        let light = self.radiant * self.watts;
        if light != 0.0 {
            let from = [0, 1, 2].map(|axis| (self.min[axis] + self.max[axis]) as f64 * 0.5);
            for ray in 0..RAYS {
                if let Some(part) = first_solid(pockets, from, direction(ray)) {
                    *solids.entry(part).or_default() += light / RAYS as f64;
                }
            }
        }
        let warm = self.watts - light;
        Reach {
            airs: (airs.into_iter())
                .map(|(pocket, count)| {
                    let gives = [warm, self.smoke, self.burnt, self.steam];
                    (pocket, gives.map(|all| all * count / air))
                })
                .collect(),
            solids: solids.into_iter().collect(),
        }
    }
}

impl Reach {
    pub fn cells(&self) -> impl Iterator<Item = u32> + '_ {
        (self.airs.iter().map(|(node, _)| node.cell))
            .chain(self.solids.iter().map(|(node, _)| node.cell))
    }

    pub fn feed(
        &self,
        air: impl Fn(Node) -> Option<usize>,
        solid: impl Fn(Node) -> Option<usize>,
    ) -> Feed {
        let airs = self.airs.iter();
        let solids = self.solids.iter();
        Feed {
            airs: airs
                .filter_map(|(node, gives)| Some((air(*node)? as u32, *gives)))
                .collect(),
            solids: solids
                .filter_map(|(node, watts)| Some((solid(*node)? as u32, *watts)))
                .collect(),
        }
    }
}

/// Directions spread evenly over a sphere, along a spiral.
fn direction(ray: usize) -> [f64; 3] {
    let up = 1.0 - (2 * ray + 1) as f64 / RAYS as f64;
    let turn = (ray as f64 + 0.5) * 2.399_963_229_728_653;
    let out = (1.0 - up * up).sqrt();
    [out * turn.cos(), up, out * turn.sin()]
}

/// The first solid along a ray, from a point in voxels.
fn first_solid(pockets: &Pockets, from: [f64; 3], direction: [f64; 3]) -> Option<Node> {
    let size = pockets.dims().map(|cells| (cells * pockets.side()) as i64);
    let mut at = from.map(|along| along as i64);
    let mut next = [0, 1, 2].map(|axis| {
        let ahead = at[axis] + i64::from(direction[axis] > 0.0);
        (ahead as f64 - from[axis]) / direction[axis]
    });
    loop {
        let axis = (0..3).min_by(|a, b| next[*a].total_cmp(&next[*b]))?;
        at[axis] += direction[axis].signum() as i64;
        next[axis] += 1.0 / direction[axis].abs();
        if at[axis] < 0 || at[axis] >= size[axis] {
            return None;
        }
        if let Some(part) = pockets.part_at(at.map(|along| along as usize)) {
            return Some(part);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel_pockets::{Voxels, AIR};

    /// The share of its light a small fire gives a wall is the part of the
    /// sphere the wall fills, which has a formula for a rectangle.
    #[test]
    fn a_wall_gets_the_part_of_a_fires_light_that_it_fills_of_the_view() {
        // A plate of 24 by 16 voxels, 10 from the fire, nothing else around.
        let mut voxels = Voxels::filled([64, 64, 64], AIR);
        voxels.fill([42, 24, 20], [43, 40, 44], 1);
        let pockets = Pockets::read(&voxels, 8);
        let fire = Source {
            min: [31; 3],
            max: [33; 3],
            watts: 1000.0,
            smoke: 1.0,
            radiant: 1.0,
            burnt: 0.0,
            steam: 0.0,
        };
        let reach = fire.reach(&pockets);
        let lit: f64 = reach.solids.iter().map(|(_, watts)| watts).sum();
        let (wide, high, far) = (12.0_f64, 8.0, 10.0);
        let squares = wide * wide + high * high + far * far;
        let quarter = (wide * high / (far * squares.sqrt())).atan();
        let expected = 1000.0 * 4.0 * quarter / (4.0 * std::f64::consts::PI);
        println!("{lit:.1} W of {expected:.1} W");
        assert!((lit / expected - 1.0).abs() < 0.02);
        assert_eq!(
            reach.airs.iter().map(|(_, [watts, ..])| watts).sum::<f64>(),
            0.0
        );
    }
}
