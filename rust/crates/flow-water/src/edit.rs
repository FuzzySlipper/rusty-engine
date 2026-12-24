use std::collections::BTreeMap;

use voxel_pockets::{Change, Pockets, MAX_SIDE};

use crate::{
    space::{Node, NodeId},
    water::{LinkState, NodeState},
    Water,
};

/// What an edit did to the water.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Displaced {
    /// Water that stood where a voxel now is and was pushed aside, m³.
    pub aside: f64,
    /// Water with nowhere left to go, which is no longer in the place, m³.
    pub lost: f64,
}

/// A node that went, and the water that was in it.
struct Old {
    node: Node,
    state: NodeState,
    /// What it opened to, by the size of the opening.
    beyond: Vec<(NodeId, f32)>,
}

impl Water {
    /// Takes the water over to a reading of the changed voxels. What stands in
    /// voxels that stay open stays there, and what stood in ones that closed
    /// goes into the same node's others, or into what the node opened to when
    /// none are left.
    pub fn edit(&mut self, was: &Pockets, is: &Pockets, change: &Change) -> Displaced {
        let edited = self.space.edit(was, is, change);
        let mut displaced = Displaced::default();
        // The speeds through each cell's openings go on through the new ones.
        // Cells past the edge are all one here.
        let mut speeds: BTreeMap<(u32, u32, u8), (f32, f32)> = BTreeMap::new();
        let gone: BTreeMap<NodeId, &Node> = edited
            .removed
            .iter()
            .map(|(id, node)| (*id, node))
            .collect();
        let cell = |node: &Node| node.pocket.map_or(u32::MAX, |pocket| pocket.cell);
        let mut beyond: BTreeMap<NodeId, Vec<(NodeId, f32)>> = BTreeMap::new();
        for (id, link) in &edited.links_removed {
            let state = std::mem::take(&mut self.links[*id as usize]);
            let [low, high] = link.nodes.map(|node| match gone.get(&node) {
                Some(node) => cell(node),
                None => cell(self.space.node(node)),
            });
            let entry = speeds.entry((low, high, link.axis)).or_default();
            entry.0 += state.speed * link.area;
            entry.1 += link.area;
            for (node, other) in [(0, 1), (1, 0)].map(|(a, b)| (link.nodes[a], link.nodes[b])) {
                beyond.entry(node).or_default().push((other, link.area));
            }
        }
        self.awake_links
            .retain(|link| self.links[*link as usize].awake);
        // By their cells: what the old nodes there held.
        let mut old: BTreeMap<u32, Vec<Old>> = BTreeMap::new();
        for (id, node) in &edited.removed {
            let state = std::mem::take(&mut self.nodes[*id as usize]);
            self.past.remove(id);
            if let (Some(pocket), true) = (node.pocket, state.volume > 0.0) {
                old.entry(pocket.cell).or_default().push(Old {
                    node: node.clone(),
                    state,
                    beyond: beyond.remove(id).unwrap_or_default(),
                });
            }
        }
        self.awake_nodes
            .retain(|node| self.nodes[*node as usize].awake);
        self.make_room();
        for &id in &edited.added {
            self.read_node(id);
        }
        for &id in &edited.links_added {
            let link = self.space.link(id);
            let [low, high] = link.nodes.map(|node| cell(self.space.node(node)));
            if let Some((sum, area)) = speeds.get(&(low, high, link.axis)) {
                self.links[id as usize] = LinkState {
                    speed: sum / area,
                    ..LinkState::default()
                };
            }
        }
        let gone_cells: BTreeMap<NodeId, u32> =
            gone.iter().map(|(id, node)| (*id, cell(node))).collect();
        for (cell, old) in &old {
            for old in old {
                self.hand_over(was, is, *cell, old, &gone_cells, &mut displaced);
            }
        }
        for id in edited.added {
            if self.space.node(id).pocket.is_some() {
                self.look(id);
                if self.nodes[id as usize].volume > 0.0 {
                    self.wake(id);
                }
            }
        }
        // A hole opened beside standing water, or a wall gone from it.
        for id in edited.links_added.into_iter().chain(edited.links_renewed) {
            for node in self.space.link(id).nodes {
                let state = &self.nodes[node as usize];
                if state.volume > 0.0 && !state.held {
                    self.look(node);
                    self.wake(node);
                }
            }
        }
        self.read_springs(is);
        self.read_rain(is, change);
        self.account.lost += displaced.lost;
        displaced
    }

    /// Gives an old node's water to those of its cell that have its voxels.
    fn hand_over(
        &mut self,
        was: &Pockets,
        is: &Pockets,
        cell: u32,
        old: &Old,
        gone: &BTreeMap<NodeId, u32>,
        displaced: &mut Displaced,
    ) {
        let Old {
            node,
            state,
            beyond,
        } = old;
        let side = self.space.side();
        let place = self.space.cell_place(cell);
        let corner = place.map(|along| along * side);
        let base = place[1] as f32 * self.space.cell();
        // How much of each layer the water took up.
        let filled: [f32; MAX_SIDE] = std::array::from_fn(|layer| {
            if state.volume as f32 >= node.volume {
                return 1.0;
            }
            let foot = base + layer as f32 * self.space.edge();
            ((state.level - foot) / self.space.edge()).clamp(0.0, 1.0)
        });
        // The water that each heir has the voxels of, and all their voxels.
        let mut heirs: BTreeMap<NodeId, (f64, f64)> = BTreeMap::new();
        let mut stood = 0.0;
        for z in 0..side {
            for (y, share) in filled[..side].iter().enumerate() {
                for x in 0..side {
                    let at = [corner[0] + x, corner[1] + y, corner[2] + z];
                    if was.pocket_at(at) != node.pocket {
                        continue;
                    }
                    let share = f64::from(*share);
                    stood += share;
                    if let Some(pocket) = is.pocket_at(at) {
                        let heir = heirs.entry(self.space.id(pocket)).or_default();
                        heir.0 += share;
                        heir.1 += 1.0;
                    }
                }
            }
        }
        let mut left = state.volume;
        for (&heir, &(share, _)) in &heirs {
            let kept = (state.volume * share / stood.max(f64::MIN_POSITIVE)).min(left);
            let heir = &mut self.nodes[heir as usize];
            if kept > 0.0 {
                let before = heir.volume as f32;
                let all = before + kept as f32;
                heir.through = std::array::from_fn(|axis| {
                    (heir.through[axis] * before + state.through[axis] * kept as f32) / all
                });
            }
            heir.volume += kept;
            left -= kept;
        }
        if left <= state.volume * 1.0e-9 {
            if let Some((&heir, _)) = heirs.iter().next() {
                self.nodes[heir as usize].volume += left;
            }
            return;
        }
        displaced.aside += left;
        let mut room: Vec<(NodeId, f64)> = (heirs.iter())
            .map(|(&heir, &(_, voxels))| (heir, voxels))
            .collect();
        if room.is_empty() {
            // The nodes it opened to, or whatever their cells now hold.
            for &(beyond, area) in beyond {
                match gone.get(&beyond) {
                    None => room.push((beyond, f64::from(area))),
                    Some(&u32::MAX) => {}
                    Some(&cell) => room.extend(
                        (self.space.cell_nodes(cell).iter()).map(|&heir| (heir, f64::from(area))),
                    ),
                }
            }
        }
        let total: f64 = room.iter().map(|(_, open)| open).sum();
        if total <= 0.0 {
            displaced.lost += left;
            return;
        }
        for (heir, open) in room {
            let share = left * open / total;
            if self.nodes[heir as usize].held {
                self.account.left += share;
            } else {
                self.nodes[heir as usize].volume += share;
                self.look(heir);
                self.wake(heir);
            }
        }
    }
}
