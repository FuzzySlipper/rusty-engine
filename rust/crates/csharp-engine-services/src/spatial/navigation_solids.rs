//! What solid areas close of a derived grid (#12568): the cells in which the
//! grid's own body would touch one wherever it stood there, and the steps that
//! would go through one. Both are found as the grid itself was, with the areas
//! standing in its collision, and near them alone.

use super::collision_navigation::{
    edge_outcome, in_parallel, jump_outcome, support_beside, CollisionNavigationPolicy, Lane,
    Support,
};
use super::*;

/// Metres by which a support may lie elsewhere and be the one the grid has.
const SAME: f64 = 1.0e-3;

/// What the solid areas of one grid come to on it, in the grid's own frame.
#[derive(Debug, Clone, Default)]
pub(super) struct Solids {
    /// Those it was found for.
    areas: Vec<NavigationArea>,
    /// Where the body stands in cells beside them, if it can stand there.
    stands: BTreeMap<VoxelCoord, Option<Support>>,
    /// The steps they close between cells that are open.
    steps: BTreeSet<(VoxelCoord, VoxelCoord)>,
}

impl Solids {
    pub(super) fn closed(&self) -> impl Iterator<Item = VoxelCoord> + '_ {
        let closed = self.stands.iter().filter(|(_, stand)| stand.is_none());
        closed.map(|(cell, _)| *cell)
    }

    pub(super) fn steps(&self) -> &BTreeSet<(VoxelCoord, VoxelCoord)> {
        &self.steps
    }

    /// Where the body stands in an open cell that one of them makes it stand
    /// elsewhere in.
    pub(super) fn stand(&self, cell: VoxelCoord) -> Option<Support> {
        self.stands.get(&cell).copied().flatten()
    }
}

/// The areas near one that came or went, as what stands there.
struct Near {
    /// The one that came or went.
    changed: SolidBox,
    /// The columns whose cells it can change.
    columns: [[i64; 2]; 2],
    boxes: Vec<SolidBox>,
    bounds: Vec<[core_space::WorldPos; 2]>,
}

impl NavigationState {
    /// The solid areas that may lie within `reach` metres across of the way
    /// between two places.
    pub(super) fn solid_boxes(&self, ends: [Vec3; 2], reach: f64) -> Vec<SolidBox> {
        let ends = ends.map(|end| self.grid_position([end.x, end.y, end.z].map(f64::from)));
        let is_near = |area: &&NavigationArea| {
            let [low, high] = area.across();
            [0, 2]
                .into_iter()
                .zip(low.into_iter().zip(high))
                .all(|(axis, (low, high))| {
                    let [one, other] = ends.map(|end| end[axis]);
                    low - reach <= one.max(other) && one.min(other) <= high + reach
                })
        };
        let areas = self.traversal.solids().into_iter();
        let near = areas.flat_map(|solids| &solids.areas).filter(is_near);
        near.map(|area| area.solid(self.grid_origin)).collect()
    }

    /// Finds what the solid areas among the grid's areas close, as far as they
    /// are others than before. `policy` is what a derived grid was derived by;
    /// one that was not has no body, and a solid area closes there what a
    /// closed one does.
    pub(super) fn lay_solids(
        &mut self,
        policy: Option<&CollisionNavigationPolicy>,
        scene: &VoxelCollisionScene,
        lane: Lane,
    ) {
        let Some(policy) = policy else {
            self.traversal.set_solids(None);
            return;
        };
        let out = self.grid_origin.map(|along| -along);
        let areas: Vec<_> = (self.traversal.areas().iter())
            .filter(|area| area.is_solid())
            .map(|area| area.moved(out))
            .collect();
        let mut solids = self.traversal.take_solids().unwrap_or_default();
        let missing = |from: &[NavigationArea], of: &[NavigationArea]| -> Vec<NavigationArea> {
            let known = |area: &NavigationArea| of.iter().any(|other| area.is_at(other));
            from.iter().filter(|area| !known(area)).copied().collect()
        };
        let mut changed = missing(&areas, &solids.areas);
        changed.extend(missing(&solids.areas, &areas));
        solids.areas = areas;
        if !changed.is_empty() {
            self.lay_near(&mut solids, &changed, policy, scene, lane);
        }
        self.traversal.set_solids(Some(solids));
    }

    fn lay_near(
        &self,
        solids: &mut Solids,
        changed: &[NavigationArea],
        policy: &CollisionNavigationPolicy,
        scene: &VoxelCollisionScene,
        lane: Lane,
    ) {
        let Some(vertical) = &self.vertical_mapping else {
            return;
        };
        let (Some(edges), Some(kinds)) = (&self.edge_admission, &self.edge_kinds) else {
            return;
        };
        let [ox, oy, oz] = self.grid_origin;
        let plain = self.projection.grid();
        let grid = plain.with_origin(core_space::WorldPos::new(ox, oy, oz));
        let size = grid.voxel_size();
        let shape = policy.character.shape;
        let radius = f64::from(shape.radius);
        let skin = f64::from(shape.contact_skin);
        // Wherever in a cell the body stands, or is tried, it reaches no
        // further out of it.
        let margin = radius + skin;
        let far = policy.edge_cells().max(1);
        let near: Vec<Near> = (changed.iter())
            .map(|area| {
                // As far as any step that is looked at anew leads.
                let reach = margin + 2.0 * (far + 1) as f64 * size;
                let boxes = solids
                    .areas
                    .iter()
                    .filter(|other| area.is_near(other, reach + margin));
                let boxes: Vec<_> = boxes.map(|area| area.solid(self.grid_origin)).collect();
                Near {
                    changed: area.solid(self.grid_origin),
                    columns: area.columns_within(margin, size),
                    bounds: boxes.iter().map(SolidBox::bounds).collect(),
                    boxes,
                }
            })
            .collect();
        // Where the grid's own body stands, in the frame of the collision.
        let own = |cell: VoxelCoord, height: f64| {
            let center = plain.voxel_center_world(cell);
            let [x, z] = vertical.center(cell).unwrap_or([center.x, center.z]);
            Support {
                cell,
                height: height + oy,
                offset: [x - center.x, z - center.z],
            }
        };

        // From a cell's middle to its corner.
        let half = size * std::f64::consts::FRAC_1_SQRT_2;
        let mut cells: BTreeMap<VoxelCoord, (usize, Support)> = BTreeMap::new();
        for (index, near) in near.iter().enumerate() {
            let [low, high] = near.columns;
            for (cell, height) in vertical.supports_in(low, high) {
                let middle = grid.voxel_center_world(cell);
                if near.changed.across([middle; 2]) > margin + half {
                    continue;
                }
                solids.stands.remove(&cell);
                cells.entry(cell).or_insert((index, own(cell, height)));
            }
        }
        // All is as the grid has it where nothing stands in reach of the body,
        // nor within half a cell of one in the middle, which would have it
        // stand aside.
        let is_reached = |(index, own): &(usize, Support)| {
            let middle = grid.voxel_center_world(own.cell);
            let own = own.position(grid);
            let mut boxes = near[*index].boxes.iter();
            boxes.any(|solid| {
                solid.across([own; 2]) <= margin || solid.across([middle; 2]) <= margin + size * 0.5
            })
        };
        let cells: Vec<_> = cells.into_values().filter(is_reached).collect();
        let stands = in_parallel(&cells, lane, |(index, own)| {
            CharacterGround::with_boxes(scene, &near[*index].boxes, |ground| {
                support_beside(ground, grid, policy, *own)
            })
        });
        for ((_, own), stand) in cells.iter().zip(stands.into_iter().flatten()) {
            // A place that cannot be looked at is as closed as one that is full.
            let stand = stand.ok().flatten();
            let moved = |stand: &Support| {
                let off = [0, 1].map(|axis| stand.offset[axis] - own.offset[axis]);
                off[0].hypot(off[1]) > SAME || (stand.height - own.height).abs() > SAME
            };
            if stand.as_ref().is_none_or(moved) {
                let stand = stand.map(|stand| Support {
                    height: stand.height - oy,
                    ..stand
                });
                solids.stands.insert(own.cell, stand);
            }
        }

        // The support of a cell that is open, and whether it is another.
        let stand = |cell: VoxelCoord| -> Option<(Support, bool)> {
            match solids.stands.get(&cell) {
                Some(stand) => stand.map(|stand| {
                    let height = stand.height + oy;
                    (Support { height, ..stand }, true)
                }),
                None => Some((own(cell, vertical.height(cell)?), false)),
            }
        };
        let step = f64::from(policy.character.surface.maximum_step_height);
        let vertical_speed = &policy.character.vertical;
        let jump = f64::from(
            vertical_speed
                .jump_speed
                .min(vertical_speed.terminal_rise_speed),
        );
        let peak = 0.5 * jump * jump / f64::from(vertical_speed.gravity).max(1.0e-3);
        let mut from_cells: BTreeMap<VoxelCoord, usize> = BTreeMap::new();
        for (index, near) in near.iter().enumerate() {
            let [low, high] = near.columns;
            let (low, high) = (low.map(|at| at - far), high.map(|at| at + far));
            for (cell, _) in vertical.supports_in(low, high) {
                from_cells.entry(cell).or_insert(index);
            }
        }
        let mut asked = Vec::new();
        let beside = from_cells
            .iter()
            .filter(|(_, index)| !near[**index].boxes.is_empty());
        for (&from, &index) in beside {
            let Some((start, start_moved)) = stand(from) else {
                continue;
            };
            for to in edges.from(from) {
                let Some((end, end_moved)) = stand(to) else {
                    continue;
                };
                let jumps = kinds.is_jump(from, to);
                // All it passes through, and more.
                let [a, b] = [start, end].map(|support| support.position(grid));
                let (aside, up) = if jumps {
                    (radius + skin + size, peak)
                } else {
                    (radius + skin, step)
                };
                let tall = f64::from(shape.standing_height) + skin + up;
                let near = &near[index];
                let passes = |(solid, [low, high]): (&SolidBox, &[core_space::WorldPos; 2])| {
                    low.y <= a.y.max(b.y) + tall
                        && high.y >= a.y.min(b.y) - skin
                        && solid.across([a, b]) <= aside
                };
                let mut beside = near.boxes.iter().zip(&near.bounds);
                if start_moved || end_moved || beside.any(passes) {
                    asked.push((index, start, end, jumps));
                }
            }
        }
        let slope = f64::from(policy.character.surface.maximum_slope_radians).tan();
        // Each is looked at sooner than a thread begins, so a door's are not
        // spread.
        let runs: Vec<_> = asked.chunks(8).collect();
        let is_open = |&(index, start, end, jumps): &(usize, Support, Support, bool)| {
            CharacterGround::with_boxes(scene, &near[index].boxes, |ground| {
                if jumps {
                    let jump = jump_outcome(ground, grid, policy, start, end);
                    return matches!(jump, Ok(CharacterJumpOutcome::Traversable));
                }
                // No walk lifts its feet more than a step, or a slope as steep
                // as may be, over the higher end. Most are barred by that.
                let [a, b] = [start, end].map(|support| support.position(grid));
                let lift = step.max((b.x - a.x).hypot(b.z - a.z) * slope) + 2.0 * skin + SAME;
                let heights = [a.y.min(b.y), a.y.max(b.y) + lift];
                if ground.boxes_bar(&policy.character, a, b, heights) {
                    return false;
                }
                let walk = edge_outcome(ground, grid, policy, start, end);
                matches!(walk, Ok(CharacterEdgeOutcome::Traversable))
            })
        };
        let open = in_parallel(&runs, lane, |run| {
            run.iter().map(is_open).collect::<Vec<_>>()
        });
        let open = open.into_iter().flatten().flatten();
        solids
            .steps
            .retain(|(from, _)| !from_cells.contains_key(from));
        for ((_, start, end, _), open) in asked.iter().zip(open) {
            if !open {
                solids.steps.insert((start.cell, end.cell));
            }
        }
    }
}
