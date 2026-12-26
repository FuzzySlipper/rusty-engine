//! Committing an edit to a voxel body, and the record it leaves.
//!
//! An edit is decided first ([`VoxelBodyPlan`]: which cells are destroyed or
//! repainted and which come loose) and then committed whole
//! ([`VoxelBodies::commit`]). [`VoxelBodies::edit`] does both for a batch of
//! brushes ([`crate::VoxelBodyBatch`]). The commit leaves one [`VoxelBodyEdit`], which
//! physics and every renderer read: it says *what* changed and where, and the
//! bodies say what is there now. A reader that falls several edits behind takes
//! the union of their changes and reads the bodies once; one that attaches late
//! reads the bodies alone.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_space::{ChunkDims, LocalVoxelCoord, LocalVoxelRegion, VoxelCoord, WorldPos};
use core_voxel::VoxelValue;

use crate::body_cut::{CutScratch, VoxelBodyBatch};
use crate::{
    BreakSide, BrokenSurface, CellMask, SurfaceBreak, SurfaceSample, VoxelBody, VoxelBodyId,
    VoxelBodyMotion, VoxelBodyPose, VoxelBodyState,
};

/// What one edit does to a body, decided against its cells as they are.
///
/// The commit takes the lists in the order they stand here: cells are
/// destroyed, the rest are repainted, and then the loose pieces leave carrying
/// their new paint. A cell that is no longer solid when its turn comes is
/// passed over. The solid cells that no list takes away stay in the body.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VoxelBodyPlan {
    pub destroyed: Vec<LocalVoxelCoord>,
    /// Which cut of a batch took each of `destroyed`: its cells count first,
    /// then its brushes. A plan that no batch made may leave them out.
    pub cuts: Vec<u32>,
    /// Solid cells and the solid values they take.
    pub repainted: Vec<(LocalVoxelCoord, VoxelValue)>,
    /// The cells of each piece that becomes a body of its own.
    pub children: Vec<Vec<LocalVoxelCoord>>,
    /// The cells of each fragment too small to become one.
    pub rubble: Vec<Vec<LocalVoxelCoord>>,
}

/// Where a cell that left a body went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VacatedTo {
    Destroyed,
    /// Into `children[index]` of the record.
    Child(u32),
    /// Into `rubble[index]` of the record.
    Rubble(u32),
}

/// A cell that was solid and is now empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VacatedCell {
    pub cell: LocalVoxelCoord,
    /// The value it had before the edit.
    pub before: VoxelValue,
    /// The value it left with, after any repaint in the same edit.
    pub value: VoxelValue,
    pub to: VacatedTo,
    /// Which cut destroyed it ([`VoxelBodyPlan::cuts`]).
    pub cut: Option<u32>,
}

/// A cell that stayed solid in the body and changed value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepaintedCell {
    pub cell: LocalVoxelCoord,
    pub before: VoxelValue,
    pub after: VoxelValue,
}

/// A piece that came loose as a body of its own, as the edit left it. Its cells
/// are in [`VoxelBodies`] under `id`.
#[derive(Debug, Clone, PartialEq)]
pub struct VoxelBodyChild {
    pub id: VoxelBodyId,
    /// The parent cell its cell `(0, 0, 0)` was: child cell `c` was parent cell
    /// `c + offset`.
    pub offset: LocalVoxelCoord,
    /// The child's grid, cropped to its cells.
    pub dims: ChunkDims,
    /// Where it stands: the parent's pose moved by `offset`, so every cell is
    /// where it was.
    pub pose: VoxelBodyPose,
    /// Fixed if it took support cells with it.
    pub state: VoxelBodyState,
}

/// A fragment returned to the product instead of becoming a body.
#[derive(Debug, Clone, PartialEq)]
pub struct VoxelBodyRubble {
    /// The box its cells filled, in the parent's grid.
    pub occupied: LocalVoxelRegion,
    /// The mean of its cells' centres, in the world.
    pub center: WorldPos,
    pub solid_count: u32,
    /// How many cells of each value it is made of, by value.
    pub materials: Vec<(VoxelValue, u32)>,
}

/// The record of one committed edit to one body.
///
/// Every solid cell the body had is in exactly one place after it: still in
/// the body, or in `vacated` as destroyed, a child's or rubble's.
#[derive(Debug, Clone, PartialEq)]
pub struct VoxelBodyEdit {
    /// The edited body. The surviving piece keeps this identity, its grid and
    /// its pose.
    pub body: VoxelBodyId,
    /// The body's grid, which the edit left as it was.
    pub dims: ChunkDims,
    /// Where the body stood when it was edited. Its children are placed from
    /// this.
    pub pose: VoxelBodyPose,
    pub before: VoxelBodyState,
    /// `None` when no cell was left: the body is gone from [`VoxelBodies`].
    pub after: Option<VoxelBodyState>,
    /// The cells that became empty, X-fastest: what a collider and mass take
    /// away, and what a drawing clears.
    pub vacated: Vec<VacatedCell>,
    /// The cells that stayed and changed value, X-fastest. They change drawing
    /// alone.
    pub repainted: Vec<RepaintedCell>,
    /// How many cells took another value in all: `repainted`, and those that
    /// left painted, with a child or as rubble.
    pub painted_count: u32,
    pub children: Vec<VoxelBodyChild>,
    pub rubble: Vec<VoxelBodyRubble>,
}

impl VoxelBodyEdit {
    /// Whether the edit took the body's last support: it was fixed and what is
    /// left of it is free to move.
    pub fn freed(&self) -> bool {
        self.before.motion() == VoxelBodyMotion::Fixed
            && self
                .after
                .is_some_and(|after| after.motion() == VoxelBodyMotion::Moving)
    }

    /// Every cell of the body whose value changed.
    pub fn changed_cells(&self) -> impl Iterator<Item = LocalVoxelCoord> + '_ {
        self.vacated
            .iter()
            .map(|vacated| vacated.cell)
            .chain(self.repainted.iter().map(|repainted| repainted.cell))
    }

    /// The changed cells as tight boxes, one in each `tile`-cell block of the
    /// grid that has any. Separate hits stay separate, whatever lies between
    /// them.
    pub fn changed_regions(&self, tile: u32) -> Vec<LocalVoxelRegion> {
        let mut regions = BTreeMap::<[u32; 3], LocalVoxelRegion>::new();
        for cell in self.changed_cells() {
            regions
                .entry([cell.z / tile, cell.y / tile, cell.x / tile])
                .and_modify(|region| *region = region.including(cell))
                .or_insert(LocalVoxelRegion::of(cell));
        }
        regions.into_values().collect()
    }

    /// The `tile`-cell blocks of the grid with a cell that reads a changed one
    /// from up to `reach` cells away along every axis, X-fastest: the mesh
    /// tiles to build again. Face visibility and cube corner shading read one
    /// cell away, so a changed cell at a three-axis corner reaches eight tiles.
    pub fn tiles_reading(&self, tile: u32, reach: u32) -> Vec<[u32; 3]> {
        let dims = self.dims.to_array();
        let mut tiles = BTreeSet::new();
        for cell in self.changed_cells() {
            let at = cell.to_array();
            let first = at.map(|value| value.saturating_sub(reach) / tile);
            let last: [u32; 3] =
                std::array::from_fn(|axis| (at[axis] + reach).min(dims[axis] - 1) / tile);
            for z in first[2]..=last[2] {
                for y in first[1]..=last[1] {
                    for x in first[0]..=last[0] {
                        tiles.insert([z, y, x]);
                    }
                }
            }
        }
        tiles.into_iter().map(|[z, y, x]| [x, y, z]).collect()
    }
}

/// Every live voxel body, by identity.
#[derive(Debug, Clone, Default)]
pub struct VoxelBodies {
    bodies: BTreeMap<VoxelBodyId, VoxelBody>,
    last_id: u64,
    scratch: CutScratch,
}

impl VoxelBodies {
    /// Has some of a body's support cells hold it no more, as when the wall
    /// behind them has gone. The record of that has no cell in it. `None` when
    /// they held nothing.
    pub fn let_go(&mut self, id: VoxelBodyId, cells: &[LocalVoxelCoord]) -> Option<VoxelBodyEdit> {
        let body = self.bodies.get_mut(&id)?;
        let before = body.state();
        body.let_go(cells);
        let after = body.state();
        (after.support_count != before.support_count).then(|| VoxelBodyEdit {
            body: id,
            dims: body.dims(),
            pose: body.pose(),
            before,
            after: Some(after),
            vacated: Vec::new(),
            repainted: Vec::new(),
            painted_count: 0,
            children: Vec::new(),
            rubble: Vec::new(),
        })
    }

    /// Hold `body` under a new identity. Identities count up and are never
    /// used again, so the same edits in the same order name the same pieces.
    pub fn insert(&mut self, mut body: VoxelBody) -> VoxelBodyId {
        self.last_id += 1;
        let id = VoxelBodyId(self.last_id);
        if body.grain == 0 {
            body.grain = id.0;
        }
        self.bodies.insert(id, body);
        id
    }

    /// Whether `id` ever named a body here, live or gone.
    pub fn issued(&self, id: VoxelBodyId) -> bool {
        (1..=self.last_id).contains(&id.0)
    }

    pub fn get(&self, id: VoxelBodyId) -> Option<&VoxelBody> {
        self.bodies.get(&id)
    }

    pub fn get_mut(&mut self, id: VoxelBodyId) -> Option<&mut VoxelBody> {
        self.bodies.get_mut(&id)
    }

    pub fn remove(&mut self, id: VoxelBodyId) -> Option<VoxelBody> {
        self.bodies.remove(&id)
    }

    /// Every body, in the order they were made.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (VoxelBodyId, &VoxelBody)> {
        self.bodies.iter().map(|(id, body)| (*id, body))
    }

    /// Land a batch of hits on a body: decide what it does and commit that.
    /// Returns `None`, with nothing changed, for a batch that changes no cell
    /// or a body that is not here.
    pub fn edit(&mut self, id: VoxelBodyId, batch: &VoxelBodyBatch<'_>) -> Option<VoxelBodyEdit> {
        let (plan, pieces) = self.scratch.decide(self.bodies.get(&id)?, batch);
        let edit = self.commit(id, &plan);
        if let Some(body) = self.bodies.get_mut(&id) {
            body.pieces = pieces;
        }
        let edit = edit?;
        // Each child is one piece the search found.
        for child in &edit.children {
            if let Some(body) = self.bodies.get_mut(&child.id) {
                body.pieces = Some(1);
            }
        }
        Some(edit)
    }

    /// Carry out `plan` on a body. Its children become bodies here, and a body
    /// with no cell left is removed. Returns `None`, with nothing changed, for
    /// a plan that changes no cell or a body that is not here.
    pub fn commit(&mut self, id: VoxelBodyId, plan: &VoxelBodyPlan) -> Option<VoxelBodyEdit> {
        let body = self.bodies.get_mut(&id)?;
        let before = body.state();
        // Read while every cell is still there.
        let breaks = body.has_surface().then(|| Breaks::new(body, plan));
        let mut vacated = Vec::new();
        take(body, &plan.destroyed, VacatedTo::Destroyed, &mut vacated);
        if vacated.len() == plan.cuts.len() {
            for (vacated, cut) in vacated.iter_mut().zip(&plan.cuts) {
                vacated.cut = Some(*cut);
            }
        }
        let mut repainted: Vec<_> = plan
            .repainted
            .iter()
            .filter_map(|&(cell, after)| {
                body.repaint(cell, after).map(|before| RepaintedCell {
                    cell,
                    before,
                    after,
                })
            })
            .collect();
        let painted_count = repainted.len() as u32;
        let mut pieces = Vec::new();
        if !plan.children.is_empty() {
            // A cell stops being support or protected as it leaves, so the
            // pieces look their own up here.
            let support = body.support().clone();
            let protected = body.protected().clone();
            for (at, cells) in plan.children.iter().enumerate() {
                let to = VacatedTo::Child(pieces.len() as u32);
                let taken = take(body, cells, to, &mut vacated);
                let broken = breaks.as_ref().map(|breaks| &breaks.children[at]);
                pieces.extend(piece(
                    body,
                    [&support, &protected],
                    &vacated[taken..],
                    broken,
                ));
            }
        }
        let mut rubble = Vec::new();
        for cells in &plan.rubble {
            let to = VacatedTo::Rubble(rubble.len() as u32);
            let taken = take(body, cells, to, &mut vacated);
            rubble.extend(fragment(body, &vacated[taken..]));
        }
        if let Some(breaks) = &breaks {
            body.break_surface(vacated.iter().map(|vacated| vacated.cell), &breaks.rest);
        }

        let order = |cell: LocalVoxelCoord| [cell.z, cell.y, cell.x];
        vacated.sort_by_key(|vacated| order(vacated.cell));
        // Paint on a cell that then left went with it.
        repainted.retain(|paint| {
            let left = vacated.binary_search_by_key(&order(paint.cell), |left| order(left.cell));
            if let Ok(left) = left {
                vacated[left].before = paint.before;
            }
            left.is_err()
        });
        if vacated.is_empty() && repainted.is_empty() {
            return None;
        }
        repainted.sort_by_key(|paint| order(paint.cell));
        body.revisions.occupancy += u64::from(!vacated.is_empty());
        body.revisions.material += u64::from(!repainted.is_empty());
        let (dims, pose, after) = (body.dims(), body.pose(), body.state());
        let after = (after.solid_count > 0).then_some(after);
        if after.is_none() {
            self.bodies.remove(&id);
        }
        let children = pieces
            .into_iter()
            .map(|(offset, child)| VoxelBodyChild {
                offset,
                dims: child.dims(),
                pose: child.pose(),
                state: child.state(),
                id: self.insert(child),
            })
            .collect();
        Some(VoxelBodyEdit {
            body: id,
            dims,
            pose,
            before,
            after,
            vacated,
            repainted,
            painted_count,
            children,
            rubble,
        })
    }
}

/// How the surface of a body breaks in an edit.
struct Breaks {
    /// In what stays.
    rest: BrokenSurface,
    /// In each child of the plan.
    children: Vec<BrokenSurface>,
}

impl Breaks {
    fn new(body: &VoxelBody, plan: &VoxelBodyPlan) -> Self {
        let lists = std::iter::once(&plan.destroyed)
            .chain(&plan.children)
            .chain(&plan.rubble);
        let left = lists.flatten().copied();
        Self {
            rest: broken(body, left, BreakSide::Rest),
            children: (plan.children.iter())
                .map(|cells| broken(body, cells.iter().copied(), BreakSide::Piece))
                .collect(),
        }
    }
}

/// How the surface of `body` breaks on one side when its solid cells among
/// `cells` leave, at texture addresses.
fn broken(
    body: &VoxelBody,
    cells: impl Iterator<Item = LocalVoxelCoord>,
    side: BreakSide,
) -> BrokenSurface {
    let mut leaves = CellMask::new(body.dims());
    let mut bounds: Option<LocalVoxelRegion> = None;
    for cell in cells.filter(|&cell| body.solid().contains(cell)) {
        leaves.insert(cell);
        bounds = Some(bounds.map_or(LocalVoxelRegion::of(cell), |bounds| bounds.including(cell)));
    }
    let Some(bounds) = bounds else {
        return BrokenSurface::default();
    };
    let origin = body.texture_origin().to_array();
    let address = |cell: LocalVoxelCoord| {
        let cell = cell.to_array();
        std::array::from_fn(|axis| origin[axis] + i64::from(cell[axis]))
    };
    let local = |at: [i64; 3]| {
        let cell = std::array::from_fn(|axis| u32::try_from(at[axis] - origin[axis]).ok());
        let [Some(x), Some(y), Some(z)] = cell else {
            return None;
        };
        Some(LocalVoxelCoord::new(x, y, z))
    };
    let sample = |at| {
        let density = local(at).and_then(|cell| body.cells().density(cell));
        density.map_or(SurfaceSample::AIR, |density| SurfaceSample {
            solid: density.is_sign_negative(),
            density,
        })
    };
    let leaves = |at| local(at).is_some_and(|cell| leaves.contains(cell));
    SurfaceBreak::new(address(bounds.min), address(bounds.max), sample, leaves)
        .side(side, |at, axis| {
            body.cells().edge_crossing(local(at)?, axis)
        })
}

/// Empty the solid cells among `cells` onto the end of `vacated`. Returns where
/// they start there.
fn take(
    body: &mut VoxelBody,
    cells: &[LocalVoxelCoord],
    to: VacatedTo,
    vacated: &mut Vec<VacatedCell>,
) -> usize {
    let start = vacated.len();
    body.vacate(cells, |cell, value| {
        vacated.push(VacatedCell {
            cell,
            before: value,
            value,
            to,
            cut: None,
        });
    });
    start
}

fn region(cells: &[VacatedCell]) -> Option<LocalVoxelRegion> {
    let (first, rest) = cells.split_first()?;
    Some(
        rest.iter()
            .fold(LocalVoxelRegion::of(first.cell), |region, vacated| {
                region.including(vacated.cell)
            }),
    )
}

/// The body `cells` make on their own, cropped to them, and the parent cell its
/// grid starts at. One with a surface has `broken` in it, and the empty cells
/// about it that its parent had.
fn piece(
    parent: &VoxelBody,
    [support, protected]: [&CellMask; 2],
    cells: &[VacatedCell],
    broken: Option<&BrokenSurface>,
) -> Option<(LocalVoxelCoord, VoxelBody)> {
    let region = region(cells)?;
    let margin = u32::from(broken.is_some());
    let [x, y, z] = region.min.to_array().map(|at| at - margin);
    let offset = LocalVoxelCoord::new(x, y, z);
    let [x, y, z] = region.size().map(|cells| cells + 2 * margin);
    let dims = ChunkDims::new(x, y, z)?;
    let local = |cell: LocalVoxelCoord| {
        LocalVoxelCoord::new(cell.x - offset.x, cell.y - offset.y, cell.z - offset.z)
    };
    let mut values = vec![VoxelValue::EMPTY; dims.volume() as usize];
    for vacated in cells {
        let at = local(vacated.cell);
        let index = at.x as usize + x as usize * (at.y as usize + y as usize * at.z as usize);
        values[index] = vacated.value;
    }
    let origin = parent.texture_origin();
    let among = |mask| {
        cells
            .iter()
            .filter(move |vacated| CellMask::contains(mask, vacated.cell))
            .map(|vacated| local(vacated.cell))
    };
    let mut child = VoxelBody::new(dims, parent.cell_size(), &values)
        .expect("a value for every cell")
        .with_support(among(support))
        .with_protected(among(protected))
        .with_pose(VoxelBodyPose {
            translation: parent.pose().to_world(parent.cell_min(offset)),
            rotation: parent.pose().rotation,
        })
        .with_texture_origin(VoxelCoord::new(
            origin.x + i64::from(offset.x),
            origin.y + i64::from(offset.y),
            origin.z + i64::from(offset.z),
        ));
    Arc::make_mut(&mut child.known).palette = parent.palette().clone();
    child.grain = parent.grain;
    if let Some(parts) = parent.parts() {
        child = child.with_parts(Arc::clone(parts));
    }
    if let Some(broken) = broken {
        let from = offset.to_array();
        let to = [from[0] + x, from[1] + y, from[2] + z];
        let mut densities = Vec::with_capacity(values.len());
        for z in from[2]..to[2] {
            for y in from[1]..to[1] {
                let row = (from[0]..to[0]).map(|x| LocalVoxelCoord::new(x, y, z));
                densities.extend(row.filter_map(|cell| parent.cells().density(cell)));
            }
        }
        let mut crossings = Vec::new();
        (parent.cells()).edge_crossings_within(from, to, |cell, axis, crossing| {
            let mut upper = cell.to_array();
            upper[axis] += 1;
            let holds = |[x, y, z]: [u32; 3]| {
                let cell = local(LocalVoxelCoord::new(x, y, z));
                child.solid().contains(cell)
            };
            if holds(cell.to_array()) != holds(upper) {
                crossings.push((local(cell), axis, crossing));
            }
        });
        child = child
            .with_surface(&densities, crossings)
            .expect("the parent's grid holds the child's")
            .with_break(broken);
    }
    Some((offset, child))
}

fn fragment(parent: &VoxelBody, cells: &[VacatedCell]) -> Option<VoxelBodyRubble> {
    let occupied = region(cells)?;
    let mut sum = [0.0; 3];
    let mut materials = BTreeMap::new();
    for vacated in cells {
        for (sum, at) in sum.iter_mut().zip(parent.cell_center(vacated.cell)) {
            *sum += at;
        }
        *materials.entry(vacated.value).or_insert(0) += 1;
    }
    Some(VoxelBodyRubble {
        occupied,
        center: parent
            .pose()
            .to_world(sum.map(|sum| sum / cells.len() as f64)),
        solid_count: cells.len() as u32,
        materials: materials.into_iter().collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_voxel::{VoxelMaterialId, VoxelState};

    fn l(x: u32, y: u32, z: u32) -> LocalVoxelCoord {
        LocalVoxelCoord::new(x, y, z)
    }

    fn block(x: u32, y: u32, z: u32) -> VoxelBody {
        let dims = ChunkDims::new(x, y, z).unwrap();
        let values = vec![VoxelValue::solid_raw(1); dims.volume() as usize];
        VoxelBody::new(dims, 0.5, &values).unwrap()
    }

    fn cells(body: &VoxelBody, keep: impl Fn(LocalVoxelCoord) -> bool) -> Vec<LocalVoxelCoord> {
        body.solid().iter().filter(|&cell| keep(cell)).collect()
    }

    #[test]
    fn a_plan_that_changes_no_cell_leaves_no_record() {
        let mut bodies = VoxelBodies::default();
        let id = bodies.insert(block(2, 2, 2));
        let before = bodies.get(id).unwrap().clone();
        let plan = VoxelBodyPlan {
            destroyed: vec![l(7, 0, 0)],
            repainted: vec![
                (l(0, 0, 0), VoxelValue::solid_raw(1)),
                (l(9, 0, 0), VoxelValue::solid_raw(2)),
            ],
            children: vec![vec![l(5, 5, 5)]],
            rubble: vec![vec![]],
            ..VoxelBodyPlan::default()
        };
        assert_eq!(bodies.commit(id, &plan), None);
        assert_eq!(bodies.get(id), Some(&before));
        assert_eq!(bodies.iter().len(), 1);
    }

    #[test]
    fn paint_alone_raises_the_material_revision_alone() {
        let mut bodies = VoxelBodies::default();
        let id = bodies.insert(block(3, 1, 1).with_support([l(0, 0, 0)]));
        let edit = bodies
            .commit(
                id,
                &VoxelBodyPlan {
                    repainted: vec![(l(1, 0, 0), VoxelValue::solid_raw(9))],
                    ..Default::default()
                },
            )
            .unwrap();
        let after = edit.after.unwrap();
        assert!(edit.vacated.is_empty() && !edit.freed());
        assert_eq!(
            (after.revisions.material, after.revisions.occupancy),
            (1, 0)
        );
        assert_eq!(after.solid_count, edit.before.solid_count);
        assert_eq!(after.support_count, edit.before.support_count);
        assert_eq!(
            edit.repainted,
            [RepaintedCell {
                cell: l(1, 0, 0),
                before: VoxelValue::solid_raw(1),
                after: VoxelValue::solid_raw(9),
            }]
        );
    }

    #[test]
    fn every_cell_of_a_shattered_body_is_accounted_for_and_the_body_is_gone() {
        let mut bodies = VoxelBodies::default();
        let id = bodies.insert(block(4, 1, 1));
        let paint = VoxelValue::solid_raw(2);
        let edit = bodies
            .commit(
                id,
                &VoxelBodyPlan {
                    destroyed: vec![l(1, 0, 0)],
                    repainted: vec![(l(2, 0, 0), paint)],
                    rubble: vec![vec![l(0, 0, 0)], vec![l(2, 0, 0), l(3, 0, 0)]],
                    ..VoxelBodyPlan::default()
                },
            )
            .unwrap();
        assert_eq!(edit.after, None);
        assert!(!edit.freed(), "nothing is left to move");
        assert!(bodies.get(id).is_none());
        assert_eq!(edit.vacated.len(), 4);
        assert!(edit.repainted.is_empty(), "the painted cell left");
        assert_eq!(edit.vacated[2].to, VacatedTo::Rubble(1));
        assert_eq!(edit.vacated[2].value, paint);
        assert_eq!(edit.vacated[2].before, VoxelValue::solid_raw(1));
        let fragment = &edit.rubble[1];
        assert_eq!(fragment.solid_count, 2);
        assert_eq!(fragment.center, WorldPos::new(1.5, 0.25, 0.25));
        assert_eq!(
            fragment.materials,
            [(VoxelValue::solid_raw(1), 1), (paint, 1)]
        );
        assert_eq!(
            fragment.occupied,
            LocalVoxelRegion::new(l(2, 0, 0), l(4, 1, 1))
        );
    }

    #[test]
    fn a_piece_of_a_turned_body_stays_where_its_cells_were() {
        let mut bodies = VoxelBodies::default();
        let half = std::f64::consts::FRAC_1_SQRT_2;
        let body = block(6, 5, 4)
            .with_support([l(5, 0, 0), l(5, 4, 3)])
            .with_texture_origin(VoxelCoord::new(-3, 10, 7))
            .with_pose(VoxelBodyPose {
                translation: WorldPos::new(2.0, 3.0, -4.0),
                rotation: [half * 0.6, 0.0, half * 0.8, half],
            });
        let plan = VoxelBodyPlan {
            destroyed: cells(&body, |cell| cell.x == 3),
            children: vec![cells(&body, |cell| cell.x > 3 && cell.y > 0)],
            rubble: vec![cells(&body, |cell| cell.x > 3 && cell.y == 0)],
            ..Default::default()
        };
        let id = bodies.insert(body.clone());
        let edit = bodies.commit(id, &plan).unwrap();
        let child = &edit.children[0];
        assert_eq!(child.offset, l(4, 1, 0));
        assert_eq!(child.dims.to_array(), [2, 4, 4]);
        assert_eq!(child.state.motion(), VoxelBodyMotion::Fixed);
        assert_eq!(child.state.support_count, 1, "the other went to rubble");
        assert!(
            edit.freed(),
            "the parent held on by the child's cells alone"
        );

        let piece = bodies.get(child.id).unwrap();
        assert_eq!(piece.texture_origin(), VoxelCoord::new(1, 11, 7));
        for cell in piece.solid().iter() {
            let was = l(cell.x + 4, cell.y + 1, cell.z);
            let now = piece.pose().to_world(piece.cell_center(cell));
            let moved = now - body.pose().to_world(body.cell_center(was));
            assert!(moved.x.abs().max(moved.y.abs()).max(moved.z.abs()) < 1e-12);
        }
    }

    #[test]
    fn hits_at_both_ends_stay_two_regions() {
        let mut bodies = VoxelBodies::default();
        let id = bodies.insert(block(64, 4, 4));
        let edit = bodies
            .commit(
                id,
                &VoxelBodyPlan {
                    destroyed: vec![l(0, 0, 0), l(1, 1, 0), l(63, 3, 3)],
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            edit.changed_regions(8),
            [
                LocalVoxelRegion::new(l(0, 0, 0), l(2, 2, 1)),
                LocalVoxelRegion::new(l(63, 3, 3), l(64, 4, 4)),
            ]
        );
    }

    #[test]
    fn a_cell_at_a_corner_is_read_by_eight_tiles_and_one_inside_by_its_own() {
        let mut bodies = VoxelBodies::default();
        let id = bodies.insert(block(40, 40, 40));
        let mut hit = |cell| {
            bodies
                .commit(
                    id,
                    &VoxelBodyPlan {
                        destroyed: vec![cell],
                        ..Default::default()
                    },
                )
                .unwrap()
        };
        let corner = hit(l(16, 15, 16));
        assert_eq!(corner.tiles_reading(16, 1).len(), 8);
        assert_eq!(corner.tiles_reading(16, 0), [[1, 0, 1]]);
        assert_eq!(hit(l(8, 8, 8)).tiles_reading(16, 1), [[0, 0, 0]]);
        assert_eq!(hit(l(39, 39, 39)).tiles_reading(16, 1), [[2, 2, 2]]);
    }

    #[test]
    fn hundreds_of_materials_stay_apart_and_keep_their_entries_in_a_piece() {
        // Two states of every slot: more values than a byte can name.
        let value = |cell: LocalVoxelCoord| {
            VoxelValue::solid(VoxelMaterialId::new((cell.x + 20 * cell.y) as u16))
                .with_state(VoxelState::from_raw((cell.z * 5) as u16).unwrap())
        };
        let dims = ChunkDims::new(20, 10, 2).unwrap();
        let grid = LocalVoxelRegion::new(l(0, 0, 0), l(20, 10, 2));
        let values: Vec<_> = grid.iter().map(value).collect();
        let body = VoxelBody::new(dims, 1.0, &values).unwrap();
        assert_eq!(body.palette().values().len(), 401);
        for cell in grid.iter() {
            let entry = body.palette().entry(value(cell)).unwrap();
            assert_ne!(entry, 0);
            assert_eq!(body.palette().values()[entry as usize], value(cell));
        }

        let mut bodies = VoxelBodies::default();
        let plan = VoxelBodyPlan {
            children: vec![cells(&body, |cell| cell.x > 9)],
            ..Default::default()
        };
        let id = bodies.insert(body.clone());
        let edit = bodies.commit(id, &plan).unwrap();
        let piece = bodies.get(edit.children[0].id).unwrap();
        assert_eq!(piece.palette(), body.palette());
        for cell in piece.solid().iter() {
            assert_eq!(piece.value(cell), value(l(cell.x + 10, cell.y, cell.z)));
        }
    }
}
