//! What the product puts in and takes out, and what stands past the place's
//! edge.

use std::collections::BTreeMap;

use voxel_pockets::Pockets;

use crate::{space::NodeId, Water};

/// The head over a room's ceiling that a feed still gives against, m.
const FEED_HEAD: f32 = 10.0;

/// Water that keeps coming into a box of voxels, or going out of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Source {
    /// The lowest voxel, and one past the highest.
    pub min: [usize; 3],
    pub max: [usize; 3],
    /// Cubic metres a second; less than nothing drains what is there.
    pub rate: f64,
}

/// Water that stands past the place's edge, at the openings whose middles are
/// in the box: a sea, a river, a sewer. Elsewhere is open air.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Outside {
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub level: f32,
}

/// A source and the nodes its box reaches.
#[derive(Debug, Clone)]
pub(crate) struct Spring {
    pub(crate) source: Source,
    nodes: Vec<(NodeId, f64)>,
    /// Whether it gave or took anything in the last step.
    pub(crate) runs: bool,
}

impl Water {
    /// Sets a source by its id, or takes it away.
    pub fn set_source(&mut self, pockets: &Pockets, id: u64, source: Option<Source>) {
        match source {
            Some(source) => {
                let spring = self.spring(pockets, source);
                self.springs.insert(id, spring);
            }
            None => {
                self.springs.remove(&id);
            }
        }
    }

    fn spring(&self, pockets: &Pockets, source: Source) -> Spring {
        let nodes = self.shares(pockets, source.min, source.max);
        Spring {
            source,
            runs: !nodes.is_empty() && source.rate != 0.0,
            nodes,
        }
    }

    /// Finds the sources' nodes again, after an edit.
    pub(crate) fn read_springs(&mut self, pockets: &Pockets) {
        let springs = std::mem::take(&mut self.springs);
        self.springs = springs
            .into_iter()
            .map(|(id, spring)| (id, self.spring(pockets, spring.source)))
            .collect();
    }

    /// The nodes with voxels in a box and their shares of its air.
    fn shares(&self, pockets: &Pockets, min: [usize; 3], max: [usize; 3]) -> Vec<(NodeId, f64)> {
        let mut nodes: Vec<(NodeId, f64)> = Vec::new();
        let mut all = 0.0;
        for z in min[2]..max[2] {
            for y in min[1]..max[1] {
                for x in min[0]..max[0] {
                    let Some(pocket) = pockets.pocket_at([x, y, z]) else {
                        continue;
                    };
                    let node = self.space.id(pocket);
                    all += 1.0;
                    match nodes.iter_mut().rev().find(|(id, _)| *id == node) {
                        Some((_, share)) => *share += 1.0,
                        None => nodes.push((node, 1.0)),
                    }
                }
            }
        }
        for (_, share) in &mut nodes {
            *share /= all;
        }
        nodes
    }

    pub(crate) fn run_springs(&mut self, dt: f32) {
        let mut springs = std::mem::take(&mut self.springs);
        for spring in springs.values_mut() {
            spring.runs = false;
            let amount = spring.source.rate * f64::from(dt);
            for &(node, share) in &spring.nodes {
                let amount = amount * share;
                if amount < 0.0 {
                    // Only what stands higher than its foot reaches it.
                    let foot = spring.source.min[1] as f32 * self.space.edge();
                    let under = f64::from(self.space.node(node).volume_below(foot));
                    let reached = (self.node_volume(node) - under).max(0.0);
                    if reached > 0.0 {
                        self.account.taken += self.take(node, reached.min(-amount));
                        spring.runs = true;
                    }
                } else if self.head(node) < self.space.node(node).top + FEED_HEAD {
                    self.add(node, amount);
                    self.account.given += amount;
                    spring.runs |= amount > 0.0;
                }
            }
        }
        self.springs = springs;
    }

    /// Puts so much into a box at once, m³, or takes up to so much out of it.
    pub fn pour(&mut self, pockets: &Pockets, min: [usize; 3], max: [usize; 3], volume: f64) {
        let nodes = self.shares(pockets, min, max);
        if volume < 0.0 {
            let mut left = -volume;
            for (node, _) in nodes {
                let taken = self.take(node, left);
                self.account.taken += taken;
                left -= taken;
            }
            return;
        }
        self.account.given += volume;
        if nodes.is_empty() {
            self.account.lost += volume;
        }
        for (node, share) in nodes {
            self.add(node, volume * share);
        }
    }

    /// Fills what is open in a box up to a height, as water that has long
    /// stood there: what is under it already presses as it will.
    pub fn fill(&mut self, pockets: &Pockets, min: [usize; 3], max: [usize; 3], level: f32) {
        let edge = self.space.edge();
        let mut nodes: BTreeMap<NodeId, f32> = BTreeMap::new();
        let mut highest = 0.0_f32;
        for y in min[1]..max[1] {
            let under = (level / edge - y as f32).clamp(0.0, 1.0);
            for z in min[2]..max[2] {
                for x in min[0]..max[0] {
                    let Some(pocket) = pockets.pocket_at([x, y, z]).filter(|_| under > 0.0) else {
                        continue;
                    };
                    *nodes.entry(self.space.id(pocket)).or_default() += under * edge.powi(3);
                    highest = highest.max((y as f32 + under) * edge);
                }
            }
        }
        for (node, volume) in nodes {
            let volume = if volume >= self.space.node(node).volume * 0.9999 {
                self.volume_under(node, highest)
            } else {
                volume
            };
            let added = f64::from(volume) - self.node_volume(node);
            if added > 0.0 {
                self.add(node, added);
                self.account.given += added;
            }
        }
    }

    /// Sets what stands past the edge by its id, or takes it away.
    pub fn set_outside(&mut self, id: u64, outside: Option<Outside>) {
        let was = match outside {
            Some(outside) => self.outsides.insert(id, outside),
            None => self.outsides.remove(&id),
        };
        if was == outside {
            return;
        }
        let past: Vec<NodeId> = self.past.keys().copied().collect();
        for node in past {
            self.read_outside(node);
        }
    }

    /// What has gone out to an outside since this was last asked, m³, less
    /// what came in from it.
    pub fn crossed(&mut self) -> BTreeMap<u64, f64> {
        std::mem::take(&mut self.crossed)
    }

    /// Holds a node past the edge at the water that stands there, or below
    /// its opening.
    pub(crate) fn read_outside(&mut self, id: NodeId) {
        let Some(&link) = self.space.links_of(id).first() else {
            return;
        };
        let link = self.space.link(link);
        let middle = [0, 1, 2].map(|k| 0.5 * (link.min[k] + link.max[k]));
        let slack = 0.5 * self.space.edge();
        let whose = self.outsides.iter().find(|(_, outside)| {
            (0..3).all(|k| (outside.min[k] - slack..=outside.max[k] + slack).contains(&middle[k]))
        });
        let dry = self.space.node(id).floor - 1.0;
        let head = whose.map_or(dry, |(_, outside)| outside.level);
        let whose = whose.map(|(id, _)| *id);
        let state = &mut self.nodes[id as usize];
        let (changed, was) = (!state.held || state.head != head, state.head);
        state.held = true;
        (state.head, state.level) = (head, head);
        let known = self.past.insert(id, whose).flatten();
        let inner = link.nodes[usize::from(link.nodes[0] == id)];
        let meets = was.max(head) > link.sill || self.nodes[inner as usize].volume > 0.0;
        if changed && meets && (whose.is_some() || known.is_some()) {
            self.wake(id);
        }
    }
}
