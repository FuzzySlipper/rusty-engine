//! What the product puts in and takes out, and what stands past the place's
//! edge.

use std::collections::{BTreeMap, BTreeSet};

use voxel_pockets::Pockets;

use crate::{
    space::{NodeId, Space},
    water::FILM,
    Water,
};

/// The head over a room's ceiling that a feed still gives against, m.
const FEED_HEAD: f32 = 10.0;
/// Kilograms in a cubic metre of water.
const WEIGHS: f32 = 1000.0;

/// Water that keeps coming into a box of voxels, or going out of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Source {
    /// The lowest voxel, and one past the highest.
    pub min: [usize; 3],
    pub max: [usize; 3],
    /// Cubic metres a second; less than nothing drains what is there.
    pub rate: f64,
}

/// A box of voxels with water in it up to a height, m.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tank {
    pub min: [usize; 3],
    pub max: [usize; 3],
    pub level: f32,
}

impl Tank {
    fn contains(&self, voxel: [usize; 3]) -> bool {
        (0..3).all(|k| (self.min[k]..self.max[k]).contains(&voxel[k]))
    }

    /// The share of a layer of voxels that is under its water.
    fn under(&self, layer: usize, edge: f32) -> f32 {
        (self.level / edge - layer as f32).clamp(0.0, 1.0)
    }
}

/// Water that stands past the place's edge, at the openings whose middles are
/// in the box: a sea, a river, a sewer. Elsewhere is open air.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Outside {
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub level: f64,
    /// Which of [`Water::crossed`] counts what runs out to it and comes in.
    pub account: u64,
    /// None for water that nothing raises or lowers, as a sea.
    pub pool: Option<Pool>,
    /// Whether a channel goes on there as it is in the place: waves run out
    /// into it, and what the place takes or gives stands lower or higher at the
    /// edge meanwhile. Where it does not, they come back as from a lake.
    pub goes_on: bool,
}

/// Water past the edge that what crosses raises and lowers, so that neither
/// side runs on after the other by a reading that is already old.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pool {
    /// How high its ground lies: a dry one gives nothing.
    pub bed: f32,
    /// m².
    pub area: f64,
    /// What of [`Water::crossed`] its level already counts, m³.
    pub had: f64,
    /// How much may ever have come in on its account, less what went out, m³:
    /// others may draw on the same water.
    pub most: f64,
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

    /// Pushes the water by some voxels of air, each N·s on a cubic metre: what
    /// presses on it from one side more than from the other, as a blast does.
    pub fn shove(&mut self, pockets: &Pockets, pushes: &[([usize; 3], [f32; 3])]) {
        let mut nodes: BTreeMap<NodeId, ([f32; 3], f32)> = BTreeMap::new();
        for (voxel, push) in pushes {
            let Some(pocket) = pockets.pocket_at(*voxel) else {
                continue;
            };
            let node = self.space.id(pocket);
            let state = &self.nodes[node as usize];
            if state.volume > 0.0 && !state.held {
                let (sum, count) = nodes.entry(node).or_default();
                *count += 1.0;
                for (sum, push) in sum.iter_mut().zip(push) {
                    *sum += push;
                }
            }
        }
        for (node, (push, count)) in nodes {
            self.wake(node);
            for &id in self.space.links_of(node) {
                let link = self.space.link(id);
                // Each of its two ends has half of what is between them.
                if link.axis != 1 {
                    let speed = push[usize::from(link.axis)] / count / WEIGHS * 0.5;
                    self.links[id as usize].speed += speed;
                }
            }
        }
    }

    /// Fills what is open in the boxes, as water that has long stood there:
    /// what is under it already presses as it will. Boxes that share a room
    /// fill it together, and what already stands there counts for them.
    pub fn fill(&mut self, pockets: &Pockets, tanks: &[Tank]) {
        let edge = self.space.edge();
        // Each node's water, and the top of what stands over it.
        let mut nodes: BTreeMap<NodeId, (f32, f32)> = BTreeMap::new();
        for (index, tank) in tanks.iter().enumerate() {
            let mut filled: BTreeSet<NodeId> = BTreeSet::new();
            let mut highest = 0.0_f32;
            for y in tank.min[1]..tank.max[1] {
                let under = tank.under(y, edge);
                for z in tank.min[2]..tank.max[2] {
                    for x in tank.min[0]..tank.max[0] {
                        let before = (tanks[..index].iter())
                            .filter(|tank| tank.contains([x, y, z]))
                            .fold(0.0, |most: f32, tank| most.max(tank.under(y, edge)));
                        let Some(pocket) = pockets.pocket_at([x, y, z]).filter(|_| under > before)
                        else {
                            continue;
                        };
                        let id = self.space.id(pocket);
                        filled.insert(id);
                        nodes.entry(id).or_default().0 += (under - before) * edge.powi(3);
                        highest = highest.max((y as f32 + under) * edge);
                    }
                }
            }
            for id in filled {
                let top = &mut nodes.get_mut(&id).expect("filled").1;
                *top = top.max(highest);
            }
        }
        // What is full is pressed by the highest water it is joined to under
        // water, whichever box that is in.
        let full =
            |space: &Space, id: NodeId, volume: f32| volume >= space.node(id).volume * 0.9999;
        let mut look: Vec<NodeId> = nodes.keys().copied().collect();
        while let Some(id) = look.pop() {
            let top = nodes[&id].1;
            for &link in self.space.links_of(id) {
                let link = self.space.link(link);
                let other = link.nodes[usize::from(link.nodes[0] == id)];
                if let Some((volume, pressed)) = nodes.get_mut(&other) {
                    if *pressed < top && link.sill < top && full(&self.space, other, *volume) {
                        *pressed = top;
                        look.push(other);
                    }
                }
            }
        }
        for (node, (volume, highest)) in nodes {
            let volume = if full(&self.space, node, volume) {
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
        let most = |of: Option<Outside>| Some(of?.pool?.most);
        let more = most(outside) > most(was);
        let past: Vec<NodeId> = self.past.keys().copied().collect();
        for node in past {
            self.read_outside(node);
            // It may have come to rest for want of any.
            let starved = self.nodes[node as usize].short > 0.0;
            if more && starved && self.past[&node] == Some(id) {
                self.wake(node);
            }
        }
    }

    /// What has ever gone out on each outside's account, m³, less what came
    /// in.
    pub fn crossed(&self) -> &BTreeMap<u64, f64> {
        &self.crossed
    }

    /// The height an outside presses at now, and whether it has any water to
    /// give.
    fn stands(&self, outside: &Outside) -> (f32, bool) {
        let Some(pool) = outside.pool else {
            return (outside.level as f32, true);
        };
        let crossed = self.crossed.get(&outside.account).copied().unwrap_or(0.0);
        let level = (outside.level + (crossed - pool.had) / pool.area) as f32;
        (level.max(pool.bed), level > pool.bed + FILM)
    }

    /// Raises and lowers the pools past the edge by what crossed.
    pub(crate) fn move_pools(&mut self) {
        if self.outsides.values().all(|outside| outside.pool.is_none()) {
            return;
        }
        let stands: BTreeMap<u64, (f32, bool)> = (self.outsides.iter())
            .filter(|(_, outside)| outside.pool.is_some())
            .map(|(id, outside)| (*id, self.stands(outside)))
            .collect();
        for (node, whose) in &self.past {
            if let Some((head, gives)) = whose.and_then(|id| stands.get(&id)) {
                self.nodes[*node as usize].hold(*head, *gives);
            }
        }
    }

    /// Lets the pools past the edge give no more in a step than they have.
    pub(crate) fn share_pools(&mut self) {
        for (id, outside) in &self.outsides {
            let Some(pool) = outside.pool else { continue };
            let nodes = (self.past.iter())
                .filter(|(node, whose)| **whose == Some(*id) && self.nodes[**node as usize].awake)
                .map(|(node, _)| *node as usize);
            let asked: f64 = (nodes.clone())
                .map(|node| f64::from(self.nodes[node].out))
                .sum();
            let crossed = self.crossed.get(&outside.account).copied().unwrap_or(0.0);
            let has = (pool.most + crossed).max(0.0);
            let short = if asked > has {
                (1.0 - has / asked) as f32
            } else {
                0.0
            };
            for node in nodes.collect::<Vec<_>>() {
                self.nodes[node].short = short;
            }
        }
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
        let pooled = whose.is_some_and(|(_, outside)| outside.pool.is_some());
        let dry = self.space.node(id).floor - 1.0;
        let (head, gives) = whose.map_or((dry, true), |(_, outside)| self.stands(outside));
        let goes_on = whose.is_some_and(|(_, outside)| outside.goes_on);
        let whose = whose.map(|(id, _)| *id);
        let state = &mut self.nodes[id as usize];
        let (changed, was) = (!state.held || state.head != head, state.head);
        (state.held, state.goes_on) = (true, goes_on);
        state.hold(head, gives);
        if !pooled {
            state.short = 0.0;
        }
        let known = self.past.insert(id, whose).flatten();
        let inner = link.nodes[usize::from(link.nodes[0] == id)];
        let meets = was.max(head) > link.sill || self.nodes[inner as usize].volume > 0.0;
        if changed && meets && (whose.is_some() || known.is_some()) {
            self.wake(id);
        }
    }
}
