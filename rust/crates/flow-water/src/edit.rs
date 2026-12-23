use std::collections::BTreeMap;

use crate::space::{Mask, Node, NodeId, Space, CELL_VOXELS, VOXEL_METRES};

use super::{Basin, LinkState, NodeState, Water};

/// What an edit did to the water.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Edited {
    pub cells: usize,
    /// Water that stood where a voxel now is and was pushed aside, m³.
    pub displaced: f64,
    /// Water with nowhere left to go, which is no longer in the space, m³.
    pub lost: f64,
}

impl Water {
    /// Gives cells other open voxels, in the space and in its water. What
    /// stands in voxels that stay open stays there, and what stood in ones
    /// that closed goes into the same node's others, or into what the node
    /// opened to when none are left.
    pub fn edit(
        &mut self,
        space: &mut Space,
        cells: impl IntoIterator<Item = (usize, Mask)>,
    ) -> Edited {
        let change = space.edit(cells);
        let mut edited = Edited::default();
        if change.links_removed.is_empty() && change.removed.is_empty() && change.added.is_empty() {
            return edited;
        }
        // The speeds through each cell's openings go on through the new ones.
        type Faces = BTreeMap<(u32, u32, u8), (f32, f32)>;
        let mut speeds = Faces::new();
        let cell_of = |id: NodeId| {
            let gone = change.removed.iter().find(|(old, _)| *old == id);
            gone.map_or_else(|| space.node(id).cell, |(_, node)| node.cell)
        };
        for (id, link) in &change.links_removed {
            let state = std::mem::take(&mut self.links[*id as usize]);
            let [low, high] = link.nodes.map(cell_of);
            let entry = speeds.entry((low, high, link.axis)).or_default();
            entry.0 += state.speed * link.area;
            entry.1 += link.area;
            for node in link.nodes {
                self.joins[node as usize].retain(|join| join != id);
            }
        }
        self.awake_links
            .retain(|&link| self.links[link as usize].awake);
        let mut old: Vec<(&Node, NodeId, NodeState, Basin)> = Vec::new();
        for (id, node) in &change.removed {
            let state = std::mem::take(&mut self.nodes[*id as usize]);
            debug_assert!(!state.held, "a held node's cell was edited");
            old.push((node, *id, state, self.basins[*id as usize]));
            self.joins[*id as usize].clear();
        }
        self.awake_nodes
            .retain(|&node| self.nodes[node as usize].awake);
        self.make_room(space);
        let mut beds = Vec::new();
        for &id in &change.added {
            self.read_node(space, id);
        }
        for &id in &change.links_added {
            let link = space.link(id);
            for node in link.nodes {
                self.joins[node as usize].push(id);
            }
            beds.push(link.nodes[1]);
            let [low, high] = link.nodes.map(|node| space.node(node).cell);
            if let Some((sum, area)) = speeds.get(&(low, high, link.axis)) {
                self.links[id as usize] = LinkState {
                    speed: sum / area,
                    ..LinkState::default()
                };
            }
        }
        beds.extend(change.links_removed.iter().map(|(_, link)| link.nodes[1]));
        beds.sort_unstable();
        beds.dedup();
        for id in beds {
            if space.nodes()[id as usize].is_some() {
                self.read_bed(space, id);
            }
        }

        let mut cells: Vec<u32> = change.added.iter().map(|&id| space.node(id).cell).collect();
        cells.extend(change.removed.iter().map(|(_, node)| node.cell));
        cells.sort_unstable();
        cells.dedup();
        edited.cells = cells.len();
        for (node, id, state, basin) in &old {
            if state.volume <= 0.0 {
                continue;
            }
            // How much of each layer the water took up.
            let full = state.volume as f32 >= basin.volume;
            let filled: [f32; CELL_VOXELS] = std::array::from_fn(|layer| {
                let foot = basin.base + layer as f32 * VOXEL_METRES;
                if full {
                    1.0
                } else {
                    ((state.level - foot) / VOXEL_METRES).clamp(0.0, 1.0)
                }
            });
            let share = |other: &Mask, weight: &dyn Fn(usize) -> f32| -> f64 {
                (0..CELL_VOXELS)
                    .map(|layer| {
                        let both = (node.voxels[layer] & other[layer]).count_ones();
                        f64::from(both as f32 * weight(layer))
                    })
                    .sum()
            };
            let stood = share(&node.voxels, &|layer| filled[layer]);
            let heirs = space.cell_nodes(node.cell as usize);
            let mut left = state.volume;
            let mut room = Vec::new();
            for &heir in heirs {
                let voxels = &space.node(heir).voxels;
                let kept = share(voxels, &|layer| filled[layer]) / stood.max(f64::MIN_POSITIVE);
                let kept = (state.volume * kept).min(left);
                self.nodes[heir as usize].volume += kept;
                left -= kept;
                let open = share(voxels, &|_| 1.0);
                if open > 0.0 {
                    room.push((heir, open));
                }
            }
            if left <= state.volume * 1.0e-9 {
                if let Some(&(heir, _)) = room.first() {
                    self.nodes[heir as usize].volume += left;
                }
                continue;
            }
            edited.displaced += left;
            if room.is_empty() {
                // The nodes it opened to, or whatever their cells now hold.
                for (_, link) in &change.links_removed {
                    let Some(end) = link.nodes.iter().position(|end| end == id) else {
                        continue;
                    };
                    let beyond = link.nodes[1 - end];
                    let gone = change.removed.iter().find(|(old, _)| *old == beyond);
                    match gone {
                        None => room.push((beyond, f64::from(link.area))),
                        // Not what is across a wall in the same cell.
                        Some((_, node)) => room.extend(
                            (space.cell_nodes(node.cell as usize).iter())
                                .filter(|&&heir| {
                                    let now = &space.node(heir).voxels;
                                    node.voxels.iter().zip(now).any(|(old, now)| old & now != 0)
                                })
                                .map(|&heir| (heir, f64::from(link.area))),
                        ),
                    }
                }
            }
            let total: f64 = room.iter().map(|(_, open)| open).sum();
            if total <= 0.0 {
                edited.lost += left;
                continue;
            }
            for (heir, open) in room {
                let state = &mut self.nodes[heir as usize];
                if state.held {
                    *self.held.get_mut(&heir).expect("held") += left * open / total;
                } else {
                    state.volume += left * open / total;
                }
            }
        }
        for id in change.added {
            self.look(id);
            self.wake(id);
        }
        let mut beside: Vec<NodeId> = (change.links_added.iter())
            .flat_map(|&id| space.link(id).nodes)
            .chain((change.links_removed.iter()).flat_map(|(_, link)| link.nodes))
            .filter(|&id| space.nodes()[id as usize].is_some())
            .collect();
        beside.sort_unstable();
        beside.dedup();
        for id in beside {
            self.look(id);
            self.wake(id);
        }
        edited
    }
}
