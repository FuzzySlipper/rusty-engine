//! Water that stands in a place's air. It takes the room at the bottom of a
//! pocket, so the pressures push out what was there, and it covers openings and
//! walls from below. A pocket that is full of it has no way in or out.
//!
//! What little a pocket holds as it fills up goes on by its last ways. With
//! none it is kept, shut in and not seen, until the water falls.

use std::cmp::Ordering;

use voxel_pockets::{Change, Node, Pocket, Pockets};

/// The share of a pocket from which on it counts as full, and that a full one
/// has to fall below.
const FILLS: f64 = 0.98;
const FALLS: f64 = 0.95;
/// A change of the share that is not worth measuring its openings again.
const LAPS: f64 = 0.03;
/// The part of a pocket that the water rises or falls by in a step at most: a
/// surge is no blast of air.
const RISES: f64 = 0.05;
/// The part of a pocket that is left to its air at the least.
const LEFT: f64 = 1.0 - FILLS;

/// The share of a pocket that water fills: by now, and where it is going.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Wet {
    now: f64,
    to: f64,
}

/// What is dry of a pocket.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Dry {
    /// Its share of the pocket.
    pub share: f64,
    /// How high the water stands, in voxels from the cell's floor.
    pub level: f64,
    /// The height of its middle, in voxels from the place's.
    pub middle: f64,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Flood {
    /// By their nodes, in order.
    wet: Vec<(Node, Wet)>,
    /// Those that are not yet where they are going.
    moves: Vec<Node>,
}

impl Flood {
    pub fn is_empty(&self) -> bool {
        self.wet.is_empty()
    }

    fn at(&self, node: Node) -> Option<usize> {
        self.wet.binary_search_by_key(&node, |(node, _)| *node).ok()
    }

    /// The share of a pocket that is water now.
    pub fn share(&self, node: Node) -> f64 {
        self.at(node).map_or(0.0, |at| self.wet[at].1.now)
    }

    pub fn is_full(&self, node: Node) -> bool {
        self.share(node) == 1.0
    }

    /// The pockets with water in them, and the share of each that it fills now.
    pub fn shares(&self) -> impl Iterator<Item = (Node, f64)> + '_ {
        self.wet.iter().map(|(node, wet)| (*node, wet.now))
    }

    /// What is dry of a pocket; none where all of it is.
    pub fn dry(&self, pocket: &Pocket, node: Node) -> Option<Dry> {
        let share = match self.wet.is_empty() {
            true => 0.0,
            false => self.share(node),
        };
        if share == 0.0 {
            return None;
        }
        let mut water = share * f64::from(pocket.voxels);
        let mut dry = Dry {
            share: (1.0 - share).max(LEFT),
            level: pocket.by_layer.len() as f64,
            middle: pocket.middle[1].into(),
        };
        if share == 1.0 {
            return Some(dry);
        }
        // From the floor up: what is over the water, and its height.
        let (mut over, mut sum, mut all, mut raised) = (0.0, 0.0, 0.0, 0.0);
        let mut level = None;
        for (layer, voxels) in pocket.by_layer.iter().enumerate() {
            let (floor, voxels) = (layer as f64, f64::from(*voxels));
            all += voxels;
            raised += voxels * (floor + 0.5);
            let under = water.min(voxels);
            water -= under;
            if under < voxels {
                let covered = under / voxels;
                level.get_or_insert(floor + covered);
                over += voxels - under;
                sum += (voxels - under) * (floor + 0.5 * (1.0 + covered));
            }
        }
        if let (Some(level), true) = (level, over > 0.0) {
            dry.level = level;
            dry.middle += sum / over - raised / all;
        }
        Some(dry)
    }

    /// Whether a height in voxels from the cell's floor is under water.
    pub fn covers(&self, pocket: &Pocket, node: Node, height: f64) -> bool {
        self.dry(pocket, node).is_some_and(|dry| dry.level > height)
    }

    /// Takes in where water stands, by nodes in order, with the share of each
    /// that it fills: none stands in others, but in the cells `but`, which are
    /// left as they are.
    pub fn set(&mut self, water: impl Iterator<Item = (Node, f64)>, but: &[u32]) {
        let mut water = water
            .filter(|(node, _)| but.binary_search(&node.cell).is_err())
            .peekable();
        let mut known = std::mem::take(&mut self.wet).into_iter().peekable();
        loop {
            let first = match (known.peek(), water.peek()) {
                (None, None) => break,
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (Some((was, _)), Some((is, _))) => was.cmp(is),
            };
            let was = (first != Ordering::Greater).then(|| known.next()).flatten();
            let is = (first != Ordering::Less).then(|| water.next()).flatten();
            let node = (was.map(|was| was.0)).or(is.map(|is| is.0));
            let node = node.expect("either of them");
            let mut wet = was.map_or_else(Wet::default, |was| was.1);
            if but.binary_search(&node.cell).is_err() {
                let share = is.map_or(0.0, |is| is.1);
                let full = share >= FILLS || wet.to == 1.0 && share >= FALLS;
                if full {
                    wet.to = 1.0;
                } else if is.is_none() || wet.to == 1.0 || (share - wet.to).abs() > LAPS {
                    wet.to = share.max(0.0);
                }
            }
            if wet != Wet::default() {
                self.wet.push((node, wet));
            }
        }
        self.look();
    }

    fn look(&mut self) {
        let moves = self.wet.iter().filter(|(_, wet)| wet.now != wet.to);
        self.moves = moves.map(|(node, _)| *node).collect();
    }

    /// Has the water where it is going at once where the air `sleeps`. Gives
    /// the pockets where it moved.
    pub fn leap(&mut self, sleeps: impl Fn(Node) -> bool) -> Vec<Node> {
        let moves = self.moves.iter().copied().filter(|node| sleeps(*node));
        self.go(moves.collect(), 1.0)
    }

    /// Lets the water go on by a step. Gives the pockets where it did.
    pub fn rise(&mut self) -> Vec<Node> {
        let moves = std::mem::take(&mut self.moves);
        self.go(moves, RISES)
    }

    fn go(&mut self, moves: Vec<Node>, by: f64) -> Vec<Node> {
        for node in &moves {
            let at = self.at(*node).expect("wet, as it moves");
            let wet = &mut self.wet[at].1;
            let way = wet.to - wet.now;
            if way.abs() <= by {
                wet.now = wet.to;
            } else {
                wet.now += by.copysign(way);
            }
        }
        if !moves.is_empty() {
            self.wet.retain(|(_, wet)| *wet != Wet::default());
            self.look();
        }
        moves
    }

    /// Carries it over to the pockets after an edit: a new one has what was in
    /// its voxels.
    pub fn edit(&mut self, is: &Pockets, change: &Change) {
        if self.wet.is_empty() {
            return;
        }
        let touched = |node: Node| change.cells.binary_search(&node.cell).is_ok();
        let mut wet: Vec<(Node, Wet)> = Vec::new();
        for moved in &change.pockets {
            let (Some(from), Some(to)) = (moved.from, moved.to) else {
                continue;
            };
            if let Some(at) = self.at(from) {
                let whole = is.pockets(to.cell)[usize::from(to.index)].voxels;
                let part = f64::from(moved.voxels) / f64::from(whole);
                let Wet { now, to: goes } = self.wet[at].1;
                let had = Wet {
                    now: now * part,
                    to: goes * part,
                };
                wet.push((to, had));
            }
        }
        self.wet.retain(|(node, _)| !touched(*node));
        self.wet.extend(wet);
        self.wet.sort_by_key(|(node, _)| *node);
        self.wet.dedup_by(|(node, more), (first, all)| {
            let same = node == first;
            if same {
                (all.now, all.to) = (all.now + more.now, all.to + more.to);
            }
            same
        });
        for (_, wet) in self.wet.iter_mut().filter(|(node, _)| touched(*node)) {
            for share in [&mut wet.now, &mut wet.to] {
                if *share >= FILLS {
                    *share = 1.0;
                }
            }
        }
        self.look();
    }
}
