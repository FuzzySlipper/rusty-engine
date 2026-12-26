use crate::alloc_prelude::*;
use crate::dynamics::JointGraphEdge;
use crate::dynamics::solver::manifold_store::ManifoldStore;
use crate::dynamics::solver::solver_contact_graph::ContactRef;

use crate::dynamics::RigidBodyHandle;

pub(crate) struct ParallelInteractionGroups {
    bodies_color: Vec<u128>,         // Workspace.
    interaction_indices: Vec<usize>, // Workspace.
    interaction_colors: Vec<usize>,  // Workspace.
    sorted_interactions: Vec<usize>,
    groups: Vec<usize>,
    group_colors: Vec<u8>,
}

impl ParallelInteractionGroups {
    pub fn new() -> Self {
        Self {
            bodies_color: Vec::new(),
            interaction_indices: Vec::new(),
            interaction_colors: Vec::new(),
            sorted_interactions: Vec::new(),
            groups: Vec::new(),
            group_colors: Vec::new(),
        }
    }

    pub fn group(&self, i: usize) -> &[usize] {
        let range = self.groups[i]..self.groups[i + 1];
        &self.sorted_interactions[range]
    }

    /// The color id assigned to the `i`-th group.
    pub fn group_color(&self, i: usize) -> u8 {
        self.group_colors[i]
    }

    pub fn num_groups(&self) -> usize {
        self.groups.len().saturating_sub(1)
    }

    /// Greedy per-color grouping over the joints' stamped solver-body ids (`solver_body_ids`:
    /// `active_set_id` per side, or `u32::MAX` for a world-attached side — fixed, sleeping, or
    /// no body). Never dereferences the rigid-body set. NOTE: multibody-linked interactions
    /// must not be passed here (categorization routes them to the serial generic path): the
    /// coloring would need to remap a multibody's links to one representative body to keep
    /// same-color interactions truly independent.
    #[inline]
    fn keep_or_pick(stored: u8, color_mask: u128, pick: impl FnOnce() -> usize) -> usize {
        if stored < 128 && color_mask & (1u128 << stored) == 0 {
            return stored as usize;
        }
        pick()
    }

    pub fn group_interactions(
        &mut self,
        num_island_bodies: usize,
        interactions: &mut [JointGraphEdge],
        interaction_indices: &[usize],
        // Per-body masks (indexed by rigid-body arena index) of colors already used by another
        // constraint kind (e.g. the contacts' persistent solver colors): colors assigned here
        // avoid them, so same-id groups of both colorings never share a body. Empty = disabled.
        external_color_masks: &[u128],
    ) {
        self.bodies_color.clear();
        self.interaction_indices.clear();
        self.groups.clear();
        self.sorted_interactions.clear();
        self.interaction_colors.clear();
        self.group_colors.clear();

        let external_mask = |handle: RigidBodyHandle| {
            external_color_masks
                .get(handle.into_raw_parts().0 as usize)
                .copied()
                .unwrap_or(0)
        };

        // Color 128 is the "couldn't color" overflow bucket (used when a body's
        // 128-bit color mask is exhausted); consumers must solve it serially.
        let mut color_len = [0; 129];
        self.bodies_color.resize(num_island_bodies, 0u128);
        self.interaction_indices
            .extend_from_slice(interaction_indices);
        self.interaction_colors.resize(interaction_indices.len(), 0);
        let bcolors = &mut self.bodies_color;

        for (interaction_id, color) in self
            .interaction_indices
            .iter()
            .zip(self.interaction_colors.iter_mut())
        {
            // Solver-body ids stamped by the selection pass; `u32::MAX` is a
            // world-attached side (fixed, sleeping, or no body): it doesn't
            // conflict with anything.
            let joint = &interactions[*interaction_id].weight;
            let stored_color = joint.solver_color;
            let [id1, id2] = joint.solver_body_ids;
            let is_fixed1 = id1 == u32::MAX;
            let is_fixed2 = id2 == u32::MAX;
            // Colors used by the external coloring on the pair's bodies (indexed
            // by rigid-body arena index — no arena read); the color chosen below
            // must avoid them.
            let ext_mask = external_mask(joint.body1) | external_mask(joint.body2);

            // Grow the masks to cover appended (frontier) solver-body slots.
            let max_id = if is_fixed1 { 0 } else { id1 as usize }.max(if is_fixed2 {
                0
            } else {
                id2 as usize
            });
            if max_id >= bcolors.len() {
                bcolors.resize(max_id + 1, 0u128);
            }

            match (is_fixed1, is_fixed2) {
                (false, false) => {
                    // Reserve the top colors for dynamic-vs-fixed contacts so those are solved
                    // last (see `SOLVER_DYNAMIC_COLOR_COUNT`); dyn-vs-dyn overflows instead of
                    // encroaching on that band.
                    let color_mask = bcolors[id1 as usize] | bcolors[id2 as usize] | ext_mask;
                    let dynamic_free =
                        !color_mask & ((1u128 << crate::geometry::SOLVER_DYNAMIC_COLOR_COUNT) - 1);
                    *color = Self::keep_or_pick(stored_color, color_mask, || {
                        dynamic_free.trailing_zeros() as usize
                    });
                    color_len[*color] += 1;
                    if *color < 128 {
                        bcolors[id1 as usize] |= 1 << *color;
                        bcolors[id2 as usize] |= 1 << *color;
                    }
                }
                (true, false) | (false, true) => {
                    let id = if is_fixed1 { id2 } else { id1 } as usize;
                    let color_mask = bcolors[id] | ext_mask;
                    let free = !color_mask;
                    *color = Self::keep_or_pick(stored_color, color_mask, || {
                        if free == 0 {
                            128
                        } else {
                            127 - free.leading_zeros() as usize
                        }
                    });
                    color_len[*color] += 1;
                    if *color < 128 {
                        bcolors[id] |= 1 << *color;
                    }
                }
                (true, true) => unreachable!(),
            }
        }

        // Persist the assignment: the next rebuild starts from these colors, so a cold
        // assembly reproduces the layout a warm one is holding.
        for (interaction_id, color) in self
            .interaction_indices
            .iter()
            .zip(self.interaction_colors.iter())
        {
            interactions[*interaction_id].weight.solver_color = *color as u8;
        }

        let mut sort_offsets = [0; 129];
        let mut last_offset = 0;

        for i in 0..129 {
            if color_len[i] != 0 {
                self.groups.push(last_offset);
                self.group_colors.push(i as u8);
                sort_offsets[i] = last_offset;
                last_offset += color_len[i];
            }
        }

        self.sorted_interactions
            .resize(interaction_indices.len(), 0);

        for (interaction_id, color) in interaction_indices
            .iter()
            .zip(self.interaction_colors.iter())
        {
            self.sorted_interactions[sort_offsets[*color]] = *interaction_id;
            sort_offsets[*color] += 1;
        }

        self.groups.push(self.sorted_interactions.len());
    }
}

/// Rusty (#12818): colors for the manifolds that have none, each color of pairwise-disjoint
/// bodies: the 2nd+ of a pair, and those whose bodies are out of colors.
pub(crate) struct OverflowColors {
    /// By solver body, the colors of its manifolds.
    body_masks: Vec<u128>,
    colors: Vec<u8>,
    /// Where each color starts in what [`Self::group`] wrote last, and where the last one ends.
    starts: Vec<usize>,
}

impl OverflowColors {
    /// What does not fit into so many colors is a color of its own each.
    const COLORS: usize = 128;

    pub fn new() -> Self {
        Self {
            body_masks: Vec::new(),
            colors: Vec::new(),
            starts: Vec::new(),
        }
    }

    /// Appends `refs` to `out`, color by color.
    pub fn group(&mut self, refs: &[ContactRef], store: &ManifoldStore, out: &mut Vec<ContactRef>) {
        self.body_masks.clear();
        self.colors.clear();
        let mut lens = [0; Self::COLORS + 1];
        for r in refs {
            let ids = store.get(*r).data.solver_body_ids;
            let ids = ids.into_iter().filter(|id| *id != u32::MAX);
            let last = ids.clone().max().map_or(0, |id| id as usize + 1);
            if self.body_masks.len() < last {
                self.body_masks.resize(last, 0);
            }
            let taken = (ids.clone()).fold(0, |taken, id| taken | self.body_masks[id as usize]);
            // `COLORS` when all are taken.
            let color = (!taken).trailing_zeros();
            for id in ids {
                self.body_masks[id as usize] |= 1u128.checked_shl(color).unwrap_or(0);
            }
            self.colors.push(color as u8);
            lens[color as usize] += 1;
        }

        self.starts.clear();
        let mut start = out.len();
        let mut next = lens.map(|len| {
            start += len;
            start - len
        });
        self.starts
            .extend(next[..Self::COLORS].iter().zip(&lens).filter(|(_, len)| **len > 0).map(|(at, _)| *at));
        self.starts.extend(next[Self::COLORS]..=start);
        out.resize(start, ContactRef::PADDING);
        for (r, color) in refs.iter().zip(&self.colors) {
            out[next[*color as usize]] = *r;
            next[*color as usize] += 1;
        }
    }

    /// Where each color is in what [`Self::group`] wrote.
    pub fn groups(&self) -> impl Iterator<Item = core::ops::Range<usize>> + '_ {
        self.starts.windows(2).map(|ends| ends[0]..ends[1])
    }
}
