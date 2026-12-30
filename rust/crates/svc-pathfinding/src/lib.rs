//! Deterministic navigation/pathfinding projection over host-derived cells or
//! voxel authority.
//!
//! # Lane
//!
//! `rust-service` — builds read-only navigation projections from authoritative
//! voxel worlds and answers deterministic path queries. It does not own AI,
//! policy mutation, movement application, render state, or demo behavior.

#![forbid(unsafe_code)]

mod columns;
mod surface;

pub use surface::{find_surface_path, SurfaceGraph, SurfacePath, SurfacePathOutcome};

use std::{
    cell::RefCell,
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, BinaryHeap, VecDeque},
};

use columns::moved;
pub use columns::ColumnTable;
use core_math::Vec3;
use core_space::{VoxelCoord, VoxelGridSpec};
use svc_spatial::VoxelWorld;

/// Configuration for deriving walkable nav cells from voxel authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NavProjectionConfig {
    /// Number of empty vertical cells required for an agent to stand.
    pub agent_height_voxels: u32,
    /// Whether the cell immediately below the agent must be solid.
    pub require_solid_floor: bool,
}

impl Default for NavProjectionConfig {
    fn default() -> Self {
        Self {
            agent_height_voxels: 2,
            require_solid_floor: true,
        }
    }
}

/// Read-only navigation projection suitable for policy/devtools inspection.
///
/// The walkable cells are held by X/Z column in flat arrays: every column of
/// their bounds while the cells fill enough of it, else only the occupied
/// columns.
#[derive(Debug, Clone)]
pub struct NavProjection {
    grid: VoxelGridSpec,
    walkable: ColumnTable<()>,
    projection_hash: u64,
}

impl PartialEq for NavProjection {
    fn eq(&self, other: &Self) -> bool {
        self.grid == other.grid
            && self.projection_hash == other.projection_hash
            && self.walkable.len() == other.walkable.len()
            && self
                .walkable
                .iter()
                .all(|(cell, _)| other.walkable.position(cell).is_some())
    }
}

impl NavProjection {
    /// Build a projection from walkable cells derived by a host-owned authority.
    ///
    /// Input order and duplicate cells do not affect the retained cells or
    /// projection hash. The caller remains responsible for deriving walkability
    /// according to its collision and agent policy.
    pub fn from_walkable_cells(
        grid: VoxelGridSpec,
        cells: impl IntoIterator<Item = VoxelCoord>,
    ) -> Self {
        let walkable = ColumnTable::new(cells.into_iter().map(|cell| (cell, ())));
        let projection_hash = projection_hash(&walkable);
        Self {
            grid,
            walkable,
            projection_hash,
        }
    }

    pub fn grid(&self) -> VoxelGridSpec {
        self.grid
    }

    pub fn walkable_len(&self) -> usize {
        self.walkable.len()
    }

    pub fn projection_hash(&self) -> u64 {
        self.projection_hash
    }

    pub fn is_walkable(&self, coord: VoxelCoord) -> bool {
        self.walkable.position(coord).is_some()
    }

    #[cfg(test)]
    fn without_walkable(mut self, coord: VoxelCoord) -> Self {
        self.set_walkable(coord, false);
        self
    }

    /// Moves every cell by the same number of cells. The hash follows.
    pub fn translate(&mut self, by: VoxelCoord) {
        self.walkable.translate(by);
        self.projection_hash = projection_hash(&self.walkable);
    }

    /// The walkable cells in coordinate order.
    pub fn walkable_cells(&self) -> impl Iterator<Item = VoxelCoord> + '_ {
        let mut cells: Vec<_> = self.walkable.iter().map(|(cell, _)| cell).collect();
        cells.sort_unstable();
        cells.into_iter()
    }

    /// Adds (`true`) or removes one walkable cell, as an owner that keeps
    /// its projection current applies a local change. The hash follows.
    pub fn set_walkable(&mut self, cell: VoxelCoord, walkable: bool) {
        self.set_walkable_cells([(cell, walkable)]);
    }

    /// [`Self::set_walkable`] for many cells in turn; the cells' columns are
    /// laid out again at most once.
    pub fn set_walkable_cells(&mut self, changes: impl IntoIterator<Item = (VoxelCoord, bool)>) {
        // Cells new to the table, added together at the end.
        let mut added = BTreeSet::new();
        for (cell, walkable) in changes {
            let changed = if self.walkable.position(cell).is_some() {
                !walkable && self.walkable.remove(cell).is_some()
            } else if walkable {
                added.insert(cell)
            } else {
                added.remove(&cell)
            };
            if changed && walkable {
                self.projection_hash = self.projection_hash.wrapping_add(cell_hash(cell));
            } else if changed {
                self.projection_hash = self.projection_hash.wrapping_sub(cell_hash(cell));
            }
        }
        self.walkable
            .insert_new(added.into_iter().map(|cell| (cell, ())).collect());
    }
}

fn projection_hash(walkable: &ColumnTable<()>) -> u64 {
    walkable
        .iter()
        .fold(0u64, |sum, (cell, _)| sum.wrapping_add(cell_hash(cell)))
}

/// Path query over an existing nav projection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NavPathQuery {
    pub start: VoxelCoord,
    pub goal: VoxelCoord,
    pub max_visited: usize,
}

/// Vertical tolerance for horizontal neighbors in walkable-surface navigation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlanarNavNeighborPolicy {
    /// Maximum upward or downward cell difference across one X/Z edge.
    pub max_step_cells: u8,
    /// Also step to the four diagonal X/Z neighbours. Where no
    /// [`NavEdgeAdmission`] says which steps lead there, one does only between
    /// two open cells: never over the corner of a cell that is closed or
    /// missing.
    pub diagonal: bool,
    /// The weighted search charges a diagonal step for its length, 1.41 times
    /// the cost of the cell it enters, rounded down. Otherwise it costs what a
    /// straight step does.
    pub long_diagonals: bool,
}

/// What a diagonal step of `cost` costs beyond a straight one.
const fn diagonal_extra(cost: u64) -> u64 {
    const PERCENT: u64 = 41;
    cost / 100 * PERCENT + cost % 100 * PERCENT / 100
}

/// Canonical directed surface edges admitted by the collision owner.
///
/// A surface projection owns which columns can hold an agent. Some collision
/// scenes also need an edge test: a thin wall can separate two otherwise
/// walkable columns, while a character-sized step can connect columns at
/// different support heights. Keeping this distinct from cell traversal facts
/// lets the collision owner retain its geometry authority without teaching the
/// general pathfinding service about collision shapes.
///
/// An admitted edge may also reach past a cell's planar neighbours (a jump
/// across a gap); searches then offer it as a neighbour too. An edge may carry
/// an extra cost the weighted search adds to its destination cell's.
///
/// The edges are held by origin cell, in the same flat column layout as a
/// projection: per origin, the rise of one edge toward each planar
/// neighbour column. A side table holds the rest: edges past the planar
/// neighbours or within a column, a second edge toward one neighbour column,
/// and rises too large to hold inline.
#[derive(Debug, Clone)]
pub struct NavEdgeAdmission {
    origins: ColumnTable<OriginEdges>,
    /// Admitted edges an origin's inline rises do not hold, by origin.
    others: BTreeMap<VoxelCoord, BTreeSet<VoxelCoord>>,
    /// The edges of `others` by where they lead: the end, then the origin.
    others_to: BTreeSet<(VoxelCoord, VoxelCoord)>,
    costs: BTreeMap<(VoxelCoord, VoxelCoord), u64>,
    /// How many edges past the planar neighbours reach how far, at what extra
    /// cost: what bounds a search's estimate of the cost still to come.
    reaches: BTreeMap<FarReach, usize>,
    admission_hash: u64,
}

/// The edges an origin holds inline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OriginEdges {
    /// Per direction of [`planar_nav_offsets`], the rise of the admitted edge
    /// to that neighbour column held here, or [`NO_EDGE`].
    rise: [i8; 8],
    /// Whether [`NavEdgeAdmission::others`] holds edges from this origin.
    others: bool,
    /// Whether an edge from this origin carries an extra cost.
    costed: bool,
}

const NO_EDGE: i8 = i8::MIN;

impl Default for OriginEdges {
    fn default() -> Self {
        Self {
            rise: [NO_EDGE; 8],
            others: false,
            costed: false,
        }
    }
}

impl OriginEdges {
    /// The direction this record would hold the edge to `to` in.
    fn inline_direction(from: VoxelCoord, to: VoxelCoord) -> Option<(usize, i8)> {
        let direction = planar_direction(from, to)?;
        let rise = i8::try_from(to.y.checked_sub(from.y)?).ok()?;
        (rise != NO_EDGE).then_some((direction, rise))
    }

    fn holds(&self, from: VoxelCoord, to: VoxelCoord) -> bool {
        Self::inline_direction(from, to)
            .is_some_and(|(direction, rise)| self.rise[direction] == rise)
    }

    fn is_empty(&self) -> bool {
        !self.others && self.rise == [NO_EDGE; 8]
    }
}

/// How far one edge past the planar neighbours reaches, and its extra cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct FarReach {
    chebyshev: u64,
    manhattan: u64,
    extra: u64,
}

impl FarReach {
    fn of(from: VoxelCoord, to: VoxelCoord, extra: u64) -> Self {
        let (across, along) = (from.x.abs_diff(to.x), from.z.abs_diff(to.z));
        Self {
            chebyshev: across.max(along),
            manhattan: across.saturating_add(along),
            extra,
        }
    }
}

/// The index in [`planar_nav_offsets`] of the step from `from` to `to`.
fn planar_direction(from: VoxelCoord, to: VoxelCoord) -> Option<usize> {
    // By X step, then Z step, each from -1.
    const DIRECTIONS: [Option<usize>; 9] = [
        Some(6),
        Some(2),
        Some(5),
        Some(3),
        None,
        Some(1),
        Some(7),
        Some(0),
        Some(4),
    ];
    let step = |from: i64, to: i64| match to.checked_sub(from)? {
        step @ -1..=1 => Some((step + 1) as usize),
        _ => None,
    };
    DIRECTIONS[step(from.x, to.x)? * 3 + step(from.z, to.z)?]
}

/// Whether a step leads to a diagonal neighbour.
fn is_diagonal(from: VoxelCoord, to: VoxelCoord) -> bool {
    from.x.abs_diff(to.x) == 1 && from.z.abs_diff(to.z) == 1
}

/// Whether an edge reaches past its origin's planar neighbours, or to another
/// level of its own column.
fn is_far(from: VoxelCoord, to: VoxelCoord) -> bool {
    from != to && planar_direction(from, to).is_none()
}

impl NavEdgeAdmission {
    /// Retain deterministic directed edges from a collision-derived surface.
    pub fn from_allowed_edges(edges: impl IntoIterator<Item = (VoxelCoord, VoxelCoord)>) -> Self {
        let mut admission = Self {
            origins: ColumnTable::new([]),
            others: BTreeMap::new(),
            others_to: BTreeSet::new(),
            costs: BTreeMap::new(),
            reaches: BTreeMap::new(),
            admission_hash: 0,
        };
        admission.set_allowed_edges(edges.into_iter().map(|(from, to)| (from, to, true)));
        admission
    }

    /// Moves both ends of every edge by the same number of cells. The hash
    /// follows.
    pub fn translate(&mut self, by: VoxelCoord) {
        self.origins.translate(by);
        self.others = std::mem::take(&mut self.others)
            .into_iter()
            .map(|(from, targets)| {
                let targets = targets.into_iter().map(|to| moved(to, by));
                (moved(from, by), targets.collect())
            })
            .collect();
        self.others_to = std::mem::take(&mut self.others_to)
            .into_iter()
            .map(|(to, from)| (moved(to, by), moved(from, by)))
            .collect();
        self.costs = std::mem::take(&mut self.costs)
            .into_iter()
            .map(|((from, to), cost)| ((moved(from, by), moved(to, by)), cost))
            .collect();
        let mut hash = 0u64;
        for (from, _) in self.origins.iter() {
            for to in self.from(from) {
                hash = hash.wrapping_add(edge_hash(from, to));
            }
        }
        for (&(from, to), &cost) in &self.costs {
            hash = hash.wrapping_add(edge_cost_hash(from, to, cost));
        }
        self.admission_hash = hash;
    }

    /// Admits (`true`) or withdraws one directed edge, as an owner that keeps
    /// its admission current applies a local change. Withdrawing drops its
    /// extra cost. The hash follows.
    pub fn set_allowed(&mut self, from: VoxelCoord, to: VoxelCoord, allowed: bool) {
        self.set_allowed_edges([(from, to, allowed)]);
    }

    /// [`Self::set_allowed`] for many edges in turn; the origins' columns are
    /// laid out again at most once.
    pub fn set_allowed_edges(
        &mut self,
        changes: impl IntoIterator<Item = (VoxelCoord, VoxelCoord, bool)>,
    ) {
        let changes: Vec<_> = changes.into_iter().collect();
        // Origins new to the table, added together, and origins left without
        // edges, dropped at the end unless admitted again.
        let mut added: Vec<VoxelCoord> = Vec::new();
        for &(from, _, allowed) in &changes {
            if allowed && added.last() != Some(&from) && self.origins.get(from).is_none() {
                added.push(from);
            }
        }
        added.sort_unstable();
        added.dedup();
        let added = added.into_iter().map(|from| (from, OriginEdges::default()));
        self.origins.insert_new(added.collect());
        let mut emptied = Vec::new();
        for (from, to, allowed) in changes {
            let Some(record) = self.origins.get_mut(from) else {
                continue;
            };
            let inline = OriginEdges::inline_direction(from, to);
            let held = inline.is_some_and(|(direction, rise)| record.rise[direction] == rise)
                || record.others && self.others.get(&from).is_some_and(|set| set.contains(&to));
            if held == allowed {
                continue;
            }
            if allowed {
                self.admission_hash = self.admission_hash.wrapping_add(edge_hash(from, to));
                match inline.filter(|&(direction, _)| record.rise[direction] == NO_EDGE) {
                    Some((direction, rise)) => record.rise[direction] = rise,
                    None => {
                        record.others = true;
                        self.others.entry(from).or_default().insert(to);
                        self.others_to.insert((to, from));
                        if is_far(from, to) {
                            *self.reaches.entry(FarReach::of(from, to, 0)).or_default() += 1;
                        }
                    }
                }
                continue;
            }
            self.admission_hash = self.admission_hash.wrapping_sub(edge_hash(from, to));
            match inline.filter(|&(direction, rise)| record.rise[direction] == rise) {
                Some((direction, _)) => record.rise[direction] = NO_EDGE,
                None => {
                    let targets = self.others.get_mut(&from).expect("a held edge");
                    targets.remove(&to);
                    self.others_to.remove(&(to, from));
                    if targets.is_empty() {
                        self.others.remove(&from);
                        record.others = false;
                    }
                }
            }
            let extra = self.costs.remove(&(from, to));
            if let Some(extra) = extra {
                self.admission_hash = self
                    .admission_hash
                    .wrapping_sub(edge_cost_hash(from, to, extra));
                record.costed = has_costs_from(&self.costs, from);
            }
            if is_far(from, to) {
                remove_reach(
                    &mut self.reaches,
                    FarReach::of(from, to, extra.unwrap_or(0)),
                );
            }
            if record.is_empty() {
                emptied.push(from);
            }
        }
        for from in emptied {
            if self.origins.get(from).is_some_and(OriginEdges::is_empty) {
                self.origins.remove(from);
            }
        }
    }

    /// Sets the extra cost the weighted search pays for one admitted edge;
    /// zero removes it. The hash follows.
    pub fn set_cost(&mut self, from: VoxelCoord, to: VoxelCoord, cost: u64) {
        if !self.allows(from, to) {
            return;
        }
        let previous = self.costs.remove(&(from, to));
        if let Some(previous) = previous {
            self.admission_hash = self
                .admission_hash
                .wrapping_sub(edge_cost_hash(from, to, previous));
        }
        if cost > 0 {
            self.costs.insert((from, to), cost);
            self.admission_hash = self
                .admission_hash
                .wrapping_add(edge_cost_hash(from, to, cost));
        }
        if is_far(from, to) {
            remove_reach(
                &mut self.reaches,
                FarReach::of(from, to, previous.unwrap_or(0)),
            );
            *self
                .reaches
                .entry(FarReach::of(from, to, cost))
                .or_default() += 1;
        }
        let costed = has_costs_from(&self.costs, from);
        if let Some(record) = self.origins.get_mut(from) {
            record.costed = costed;
        }
    }

    /// The extra weighted cost of one edge, zero for most.
    pub fn extra_cost(&self, from: VoxelCoord, to: VoxelCoord) -> u64 {
        self.costs.get(&(from, to)).copied().unwrap_or(0)
    }

    /// Admitted edges from `from` that reach past its planar neighbours.
    pub fn beyond(&self, from: VoxelCoord) -> impl Iterator<Item = VoxelCoord> + '_ {
        self.others
            .get(&from)
            .into_iter()
            .flatten()
            .copied()
            .filter(move |&to| is_far(from, to))
    }

    /// Every admitted edge from `from`.
    pub fn from(&self, from: VoxelCoord) -> impl Iterator<Item = VoxelCoord> + '_ {
        let record = self.origins.get(from);
        let beside = record.into_iter().flat_map(move |record| {
            planar_nav_offsets(true)
                .iter()
                .zip(record.rise)
                .filter(|(_, rise)| *rise != NO_EDGE)
                .map(move |(&(dx, dz), rise)| {
                    VoxelCoord::new(from.x + dx, from.y + i64::from(rise), from.z + dz)
                })
        });
        beside.chain(self.others.get(&from).into_iter().flatten().copied())
    }

    /// Per direction of [`planar_nav_offsets`], how many levels up the
    /// admitted step from `from` to that neighbour column leads; the nearest
    /// level where there are several.
    pub fn rises(&self, from: VoxelCoord) -> [Option<i8>; 8] {
        let Some(record) = self.origins.get(from) else {
            return [None; 8];
        };
        let mut rises = record.rise.map(|rise| (rise != NO_EDGE).then_some(rise));
        if record.others {
            for to in self.others.get(&from).into_iter().flatten() {
                if let Some((direction, rise)) = OriginEdges::inline_direction(from, *to) {
                    let nearer = |held: i8| held.unsigned_abs() > rise.unsigned_abs();
                    if rises[direction].is_none_or(nearer) {
                        rises[direction] = Some(rise);
                    }
                }
            }
        }
        rises
    }

    /// Whether the directed step is admitted by the owning collision policy.
    pub fn allows(&self, from: VoxelCoord, to: VoxelCoord) -> bool {
        self.origins.get(from).is_some_and(|record| {
            record.holds(from, to)
                || record.others && self.others.get(&from).is_some_and(|set| set.contains(&to))
        })
    }

    /// Stable identity for the retained directed-edge policy.
    pub const fn admission_hash(&self) -> u64 {
        self.admission_hash
    }

    /// The least cost per column crossed that any admitted edge can cost, as
    /// `(cost, columns)`, at most one: an edge past the planar neighbours
    /// crosses several columns at once. A step costs one, or under `weighted`
    /// at least one plus the edge's extra cost.
    fn cost_per_column(&self, diagonal: bool, weighted: bool) -> (u64, u64) {
        self.reaches.keys().fold((1, 1), |least, reach| {
            let columns = if diagonal {
                reach.chebyshev
            } else {
                reach.manhattan
            };
            let cost = if weighted {
                reach.extra.saturating_add(1)
            } else {
                1
            };
            if u128::from(cost) * u128::from(least.1) < u128::from(least.0) * u128::from(columns) {
                (cost, columns)
            } else {
                least
            }
        })
    }
}

fn has_costs_from(costs: &BTreeMap<(VoxelCoord, VoxelCoord), u64>, from: VoxelCoord) -> bool {
    let lowest = VoxelCoord::new(i64::MIN, i64::MIN, i64::MIN);
    costs
        .range((from, lowest)..)
        .next()
        .is_some_and(|((origin, _), _)| *origin == from)
}

fn remove_reach(reaches: &mut BTreeMap<FarReach, usize>, reach: FarReach) {
    if let Some(count) = reaches.get_mut(&reach) {
        *count -= 1;
        if *count == 0 {
            reaches.remove(&reach);
        }
    }
}

/// The connected components of a projection's cells over an edge admission,
/// or over the steps to its neighbours without one, labelled once by the owner after it installs both, so that a query whose
/// goal no path can reach is answered without a search.
///
/// Cells are joined when an admitted edge the search would take leads from
/// one to the other, in either direction: a one-way drop joins the cells
/// above and below. So cells with different labels have no path between
/// them either way, while cells with the same label leave the one-way case
/// to the search. Traversal overlays are product facts applied at query
/// time and take no part in the labels: while one closes cells, a query past
/// it searches for the cell nearest its goal.
///
/// The labels describe the projection and admission they were made from; the
/// owner labels again when either changes, or follows a small change
/// ([`Self::changing`]).
#[derive(Debug, Clone)]
pub struct NavComponents {
    projection_hash: u64,
    admission_hash: u64,
    /// Per projection position, its component.
    labels: Vec<u32>,
    /// Per projection position, where its component's `members` have it.
    places: Vec<u32>,
    /// The positions of each component.
    members: Vec<Vec<u32>>,
    /// The components without a member.
    unused: Vec<u32>,
}

/// [`NavComponents`] while the columns [`NavComponents::changing`] was given
/// change.
#[derive(Debug)]
pub struct ChangingNavComponents<'a> {
    /// Without the cells of the columns.
    components: NavComponents,
    columns: &'a [(i64, i64)],
    /// The cells of the columns, in order, and the component each had.
    had: Vec<(VoxelCoord, u32)>,
    /// The edges from those cells.
    led: Vec<(VoxelCoord, VoxelCoord)>,
    layouts: u64,
}

/// The edges a search under a policy would take.
#[derive(Clone, Copy)]
struct TakenEdges<'a> {
    table: &'a ColumnTable<()>,
    edges: &'a NavEdgeAdmission,
    offsets: &'static [(i64, i64)],
    max_step: u64,
}

impl<'a> TakenEdges<'a> {
    fn new(
        projection: &'a NavProjection,
        edges: &'a NavEdgeAdmission,
        policy: PlanarNavNeighborPolicy,
    ) -> Self {
        Self {
            table: &projection.walkable,
            edges,
            offsets: planar_nav_offsets(policy.diagonal),
            max_step: u64::from(policy.max_step_cells),
        }
    }

    /// Whether a search takes an edge that is not held inline.
    fn takes(self, from: VoxelCoord, to: VoxelCoord) -> bool {
        let stepped = || {
            planar_direction(from, to).is_some_and(|way| way < self.offsets.len())
                && from.y.abs_diff(to.y) <= self.max_step
        };
        is_far(from, to) || stepped()
    }

    /// The positions that edges lead to from a cell.
    fn from(self, cell: VoxelCoord, mut lead: impl FnMut(usize)) {
        let Some(record) = self.edges.origins.get(cell) else {
            return;
        };
        for (&(dx, dz), rise) in self.offsets.iter().zip(record.rise) {
            if rise != NO_EDGE && u64::from(rise.unsigned_abs()) <= self.max_step {
                let to = VoxelCoord::new(cell.x + dx, cell.y + i64::from(rise), cell.z + dz);
                if let Some(to) = self.table.position(to) {
                    lead(to);
                }
            }
        }
        if record.others {
            let others = self.edges.others.get(&cell).into_iter().flatten();
            let taken = others.filter(|&&to| self.takes(cell, to));
            for to in taken.filter_map(|&to| self.table.position(to)) {
                lead(to);
            }
        }
    }

    /// The positions that edges held inline lead to a cell from, of those that
    /// are `asked` about.
    fn to(self, cell: VoxelCoord, asked: impl Fn(usize) -> bool, mut lead: impl FnMut(usize)) {
        for (way, &(dx, dz)) in self.offsets.iter().enumerate() {
            let back = opposite(way);
            let (start, cells) = self.table.column(cell.x + dx, cell.z + dz);
            for (at, &from) in cells.iter().enumerate() {
                if !asked(start + at) {
                    continue;
                }
                let rise = self.edges.origins.get(from).map(|from| from.rise[back]);
                if rise.is_some_and(|rise| {
                    rise != NO_EDGE
                        && from.y + i64::from(rise) == cell.y
                        && u64::from(rise.unsigned_abs()) <= self.max_step
                }) {
                    lead(start + at);
                }
            }
        }
    }

    /// The positions that edges not held inline lead to a cell from.
    fn others_to(self, cell: VoxelCoord) -> impl Iterator<Item = usize> + 'a {
        let lowest = VoxelCoord::new(i64::MIN, i64::MIN, i64::MIN);
        let leading = self.edges.others_to.range((cell, lowest)..);
        leading
            .take_while(move |(to, _)| *to == cell)
            .filter(move |&&(to, from)| self.takes(from, to))
            .filter_map(move |&(_, from)| self.table.position(from))
    }
}

/// The direction of [`planar_nav_offsets`] that leads back.
const fn opposite(way: usize) -> usize {
    way ^ 2
}

/// The first of the ones joined with `of`.
fn root(joined: &mut [u32], of: usize) -> usize {
    let mut of = as_u32(of);
    loop {
        let next = joined[of as usize];
        if next == of {
            return of as usize;
        }
        let after = joined[next as usize];
        joined[of as usize] = after;
        of = after;
    }
}

/// Joins two.
fn join(joined: &mut [u32], a: usize, b: usize) {
    if joined[a] == joined[b] {
        return;
    }
    let (a, b) = (root(joined, a), root(joined, b));
    joined[a.max(b)] = as_u32(a.min(b));
}

/// A part of what changed, spreading over the cells it is joined with until
/// it meets another part or has all of them.
#[derive(Default)]
struct Spread {
    reached: Vec<usize>,
    /// Those of `reached` whose edges were not followed yet.
    open: VecDeque<usize>,
}

const NO_COMPONENT: u32 = u32::MAX;

/// A change is followed while it leads to no more than one in this many of
/// the cells; past that they are all labelled again, which costs about a
/// quarter as much a cell.
const FOLLOWED_SHARE: usize = 16;

fn as_u32(value: usize) -> u32 {
    u32::try_from(value).expect("fewer than 2^32 cells")
}

impl NavComponents {
    /// Labels every cell of `projection` with its component over the edges
    /// of `edges` that a search under `policy` would take.
    pub fn label(
        projection: &NavProjection,
        edges: &NavEdgeAdmission,
        policy: PlanarNavNeighborPolicy,
    ) -> Self {
        let taken = TakenEdges::new(projection, edges, policy);
        Self::labelled(projection, edges.admission_hash(), |cell, lead| {
            taken.from(cell, lead);
        })
    }

    /// [`Self::label`] for a projection without an edge admission: over the
    /// steps to a cell's neighbours.
    pub fn label_neighbours(projection: &NavProjection, policy: PlanarNavNeighborPolicy) -> Self {
        let table = &projection.walkable;
        let offsets = planar_nav_offsets(policy.diagonal);
        let max_step = u64::from(policy.max_step_cells);
        let mut steps = Vec::new();
        Self::labelled(projection, 0, |cell, lead| {
            steps.clear();
            column_steps(table, None, cell, offsets, max_step, &mut steps);
            steps
                .iter()
                .filter_map(|&to| table.position(to))
                .for_each(lead);
        })
    }

    /// The cells labelled over the steps `lead` gives from each.
    fn labelled(
        projection: &NavProjection,
        admission_hash: u64,
        mut lead: impl FnMut(VoxelCoord, &mut dyn FnMut(usize)),
    ) -> Self {
        let table = &projection.walkable;
        let positions = table.positions();
        let mut joined: Vec<u32> = (0..as_u32(positions)).collect();
        for (position, cell) in table.held() {
            lead(cell, &mut |to| join(&mut joined, position, to));
        }
        let mut components = Self {
            projection_hash: projection.projection_hash(),
            admission_hash,
            labels: vec![NO_COMPONENT; positions],
            places: vec![0; positions],
            members: Vec::new(),
            unused: Vec::new(),
        };
        let mut of_root = vec![NO_COMPONENT; positions];
        for (position, _) in table.held() {
            let label = &mut of_root[root(&mut joined, position)];
            if *label == NO_COMPONENT {
                *label = components.unused_label();
            }
            components.put(position, *label);
        }
        components
    }

    /// Before the cells of `columns`, which are in order, or the edges from
    /// them change; [`ChangingNavComponents::changed`] follows the change. An
    /// edge from any other column stays, and so do its ends.
    pub fn changing<'a>(
        mut self,
        projection: &NavProjection,
        edges: &NavEdgeAdmission,
        columns: &'a [(i64, i64)],
    ) -> ChangingNavComponents<'a> {
        let table = &projection.walkable;
        let mut had = Vec::new();
        let mut led = Vec::new();
        for &(x, z) in columns {
            let (start, cells) = table.column(x, z);
            for (at, &cell) in cells.iter().enumerate() {
                had.push((cell, self.take(start + at)));
                led.extend(edges.from(cell).map(|to| (cell, to)));
            }
        }
        had.sort_unstable();
        ChangingNavComponents {
            components: self,
            columns,
            had,
            led,
            layouts: table.layouts(),
        }
    }

    fn unused_label(&mut self) -> u32 {
        self.unused.pop().unwrap_or_else(|| {
            self.members.push(Vec::new());
            as_u32(self.members.len() - 1)
        })
    }

    /// Puts a cell that has none in a component.
    fn put(&mut self, position: usize, label: u32) {
        let members = &mut self.members[label as usize];
        self.labels[position] = label;
        self.places[position] = as_u32(members.len());
        members.push(as_u32(position));
    }

    /// Takes a cell out of its component, which it returns.
    fn take(&mut self, position: usize) -> u32 {
        let label = std::mem::replace(&mut self.labels[position], NO_COMPONENT);
        let members = &mut self.members[label as usize];
        let place = self.places[position];
        members.swap_remove(place as usize);
        if let Some(&last) = members.get(place as usize) {
            self.places[last as usize] = place;
        }
        label
    }

    /// Puts all that are in one of two components in the larger, which it
    /// returns.
    fn merge(&mut self, a: u32, b: u32) -> u32 {
        let of = |label: u32| self.members[label as usize].len();
        let (large, small) = if of(a) < of(b) { (b, a) } else { (a, b) };
        for position in std::mem::take(&mut self.members[small as usize]) {
            self.put(position as usize, large);
        }
        large
    }

    /// Follows the projection and the edges it was labelled over as both are
    /// translated.
    pub fn translated(&mut self, projection: &NavProjection, edges: &NavEdgeAdmission) {
        self.projection_hash = projection.projection_hash();
        self.admission_hash = edges.admission_hash();
    }

    /// How many components the cells form.
    pub fn len(&self) -> usize {
        self.members.len() - self.unused.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// When no path from the query's start to its goal can exist, the cell of
    /// the start's component nearest the goal that `overlay` leaves open,
    /// ranked as a search ranks the cells it reached. Past one-way edges or
    /// closed cells, the cell can be one the start does not reach. Both cells
    /// are walkable, and the start is open.
    fn separation(
        &self,
        projection: &NavProjection,
        edges: Option<&NavEdgeAdmission>,
        overlay: Option<&NavTraversalOverlay>,
        query: NavPathQuery,
    ) -> Option<VoxelCoord> {
        let table = &projection.walkable;
        let goal = query.goal;
        let label = self.apart(projection, edges, query)? as usize;
        let open = |cell| overlay.is_none_or(|overlay| overlay.is_allowed(cell));
        let mut nearest = None;
        for &position in &self.members[label] {
            let cell = table.cell(position as usize);
            let near = (squared_distance(cell, goal), cell);
            if nearest.is_none_or(|nearest| near < nearest) && open(cell) {
                nearest = Some(near);
            }
        }
        nearest.map(|(_, cell)| cell)
    }

    /// The component of the query's start, when its goal is in another.
    fn apart(
        &self,
        projection: &NavProjection,
        edges: Option<&NavEdgeAdmission>,
        NavPathQuery { start, goal, .. }: NavPathQuery,
    ) -> Option<u32> {
        debug_assert_eq!(
            (self.projection_hash, self.admission_hash),
            (
                projection.projection_hash(),
                edges.map_or(0, NavEdgeAdmission::admission_hash)
            ),
            "the components describe another projection or admission"
        );
        let table = &projection.walkable;
        let label = |cell| Some(self.labels[table.position(cell)?]);
        let start = label(start)?;
        (start != label(goal)?).then_some(start)
    }
}

impl ChangingNavComponents<'_> {
    /// The components after the change: those [`NavComponents::label`] finds.
    /// The cost follows the columns, the smaller side of what the change
    /// joins or splits, and how long the way round it is between cells that
    /// stay joined.
    pub fn changed(
        self,
        projection: &NavProjection,
        edges: &NavEdgeAdmission,
        policy: PlanarNavNeighborPolicy,
    ) -> NavComponents {
        let same_layout = projection.walkable.layouts() == self.layouts;
        let taken = TakenEdges::new(projection, edges, policy);
        let most = taken.table.len() / FOLLOWED_SHARE;
        let followed = same_layout.then(|| self.follow(taken, most)).flatten();
        match followed {
            Some(mut components) => {
                components.translated(projection, edges);
                components
            }
            None => NavComponents::label(projection, edges, policy),
        }
    }

    /// `None` once it leads to more than `most` cells.
    fn follow(self, taken: TakenEdges<'_>, mut most: usize) -> Option<NavComponents> {
        let Self {
            mut components,
            columns,
            had,
            led,
            ..
        } = self;
        let table = taken.table;
        components.labels.resize(table.positions(), NO_COMPONENT);
        components.places.resize(table.positions(), 0);

        let columns = columns.iter().map(|&(x, z)| table.column(x, z));
        let within: Vec<_> = columns
            .flat_map(|(start, cells)| (start..).zip(cells.iter().copied()))
            .collect();
        let mut seeds: Vec<usize> = within.iter().map(|&(position, _)| position).collect();
        // Per position, one more than the seed that it is or was reached from.
        let mut seed_of = vec![0_u32; table.positions()];
        for (seed, &position) in seeds.iter().enumerate() {
            seed_of[position] = as_u32(seed + 1);
        }
        let mut seed_at = |position: usize| {
            if seed_of[position] == 0 {
                seeds.push(position);
                seed_of[position] = as_u32(seeds.len());
            }
            seed_of[position] as usize - 1
        };
        // The ends of the edges that went: whatever a component comes apart
        // into has one of them.
        let mut parted = Vec::new();
        for (from, to) in led {
            if !taken.edges.allows(from, to) {
                let ends = [from, to].into_iter().filter_map(|end| table.position(end));
                parted.extend(ends.map(&mut seed_at));
            }
        }
        let mut joins = Vec::new();
        for (seed, &(_, cell)) in within.iter().enumerate() {
            taken.from(cell, |to| joins.push((seed, seed_at(to))));
        }
        let mut joined: Vec<u32> = (0..as_u32(seeds.len())).collect();
        for (a, b) in joins {
            join(&mut joined, a, b);
        }

        // The components that a part of the seeds had are one now.
        let mut now: BTreeMap<u32, u32> = had.iter().map(|&(_, label)| (label, label)).collect();
        let mut label_of: Vec<Option<u32>> = vec![None; seeds.len()];
        for seed in 0..seeds.len() {
            let had = match within.get(seed) {
                Some((_, cell)) => {
                    let found = had.binary_search_by_key(cell, |&(cell, _)| cell);
                    found.ok().map(|at| had[at].1)
                }
                None => Some(components.labels[seeds[seed]]),
            };
            let Some(had) = had else {
                continue;
            };
            let had = *now.entry(had).or_insert(had);
            let label = &mut label_of[root(&mut joined, seed)];
            match *label {
                Some(other) if now[&other] != had => {
                    let (a, b) = (now[&other], had);
                    let one = components.merge(a, b);
                    for label in now.values_mut().filter(|label| [a, b].contains(*label)) {
                        *label = one;
                    }
                }
                Some(_) => {}
                None => *label = Some(had),
            }
        }

        let mut label_at = |joined: &mut [u32], seed: usize| {
            let label = label_of[root(joined, seed)].get_or_insert_with(|| {
                let label = components.unused_label();
                now.insert(label, label);
                label
            });
            now[label]
        };
        let labels: Vec<_> = (0..within.len())
            .map(|seed| label_at(&mut joined, seed))
            .collect();

        // Those of each component that may have come apart, until they meet.
        let mut parts: BTreeMap<u32, BTreeMap<usize, Spread>> = BTreeMap::new();
        for seed in parted {
            let label = label_at(&mut joined, seed);
            let part = root(&mut joined, seed);
            parts.entry(label).or_default().entry(part).or_default();
        }
        for (seed, &position) in seeds.iter().enumerate() {
            let part = root(&mut joined, seed);
            let label = label_at(&mut joined, seed);
            match parts.get_mut(&label).and_then(|parts| parts.get_mut(&part)) {
                Some(part) => {
                    part.reached.push(position);
                    part.open.push_back(position);
                }
                None => seed_of[position] = 0,
            }
        }
        let mut found = Vec::new();
        for parts in parts.values_mut() {
            while parts.len() > 1 {
                let least = parts.iter().min_by_key(|(_, part)| part.reached.len());
                let part = *least.expect("more than one").0;
                let Some(from) = parts.get_mut(&part).and_then(|part| part.open.pop_front()) else {
                    // It met no other and has all it is joined with.
                    let part = parts.remove(&part).expect("just found");
                    let own = components.unused_label();
                    now.insert(own, own);
                    for position in part.reached {
                        if components.labels[position] != NO_COMPONENT {
                            components.take(position);
                        }
                        components.put(position, own);
                    }
                    continue;
                };
                most = most.checked_sub(1)?;
                let cell = table.cell(from);
                let here = seed_of[from];
                found.clear();
                taken.from(cell, |to| found.push(to));
                taken.to(cell, |to| seed_of[to] != here, |to| found.push(to));
                found.extend(taken.others_to(cell));
                for &to in &found {
                    let here = root(&mut joined, here as usize - 1);
                    if seed_of[to] == 0 {
                        seed_of[to] = as_u32(here + 1);
                        let part = parts.get_mut(&here).expect("a part not joined away");
                        part.reached.push(to);
                        part.open.push_back(to);
                        continue;
                    }
                    let there = root(&mut joined, seed_of[to] as usize - 1);
                    if here != there {
                        join(&mut joined, here, there);
                        let gone = parts.remove(&here.max(there)).expect("a part");
                        let part = parts.get_mut(&here.min(there)).expect("a part");
                        part.reached.extend(gone.reached);
                        part.open.extend(gone.open);
                    }
                }
            }
        }
        for ((position, _), label) in within.into_iter().zip(labels) {
            if components.labels[position] == NO_COMPONENT {
                components.put(position, label);
            }
        }
        let without = |label: &u32| components.members[*label as usize].is_empty();
        let unused: Vec<_> = now.into_keys().filter(without).collect();
        components.unused.extend(unused);
        Some(components)
    }
}

/// The squared distance between two cells, by which a search ranks the cells
/// it reached by their nearness to the goal.
fn squared_distance(a: VoxelCoord, b: VoxelCoord) -> u128 {
    [a.x.abs_diff(b.x), a.y.abs_diff(b.y), a.z.abs_diff(b.z)]
        .map(|delta| u128::from(delta) * u128::from(delta))
        .into_iter()
        .fold(0_u128, u128::saturating_add)
}

/// Deterministic path readout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavPathReadout {
    pub outcome: NavPathOutcome,
    pub visited: usize,
    pub path: Vec<VoxelCoord>,
    /// On `NoPath`, the visited cell nearest the goal.
    pub nearest: Option<VoxelCoord>,
}

/// One purpose-neutral traversal rule for a projected navigation cell.
///
/// A missing cell remains allowed with the unit cost. Costs are charged when a
/// path enters a cell; the start cell contributes no traversal cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NavTraversalCell {
    pub coord: VoxelCoord,
    pub allowed: bool,
    pub cost: u64,
}

/// Canonical, owned traversal rules for a [`NavProjection`]: by cell, and
/// steps that are closed between cells which are open.
///
/// The map deliberately carries no product interpretation: callers decide
/// the values while this owner keeps deterministic lookup. A record for a cell the projection does not walk is retained but
/// never read, since search only enters walkable cells.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NavTraversalOverlay {
    cells: BTreeMap<VoxelCoord, NavTraversalCell>,
    /// Directed steps that are closed, from one cell to another.
    steps: BTreeSet<(VoxelCoord, VoxelCoord)>,
    /// Whether any allowed cell costs more than one.
    costly: bool,
    /// Whether any cell or step is not allowed.
    closes: bool,
}

impl NavTraversalOverlay {
    /// Build canonical traversal rules. The last record for a coordinate
    /// wins; otherwise input order does not affect retained state.
    pub fn from_cells(
        cells: impl IntoIterator<Item = NavTraversalCell>,
    ) -> Result<Self, NavTraversalOverlayError> {
        let mut canonical = BTreeMap::new();
        for cell in cells {
            // The planar A* estimate (`PlanarEstimate`) is a lower bound only
            // while every entered cell costs at least one; a zero cost would
            // let it return a path that is not the cheapest.
            if cell.cost == 0 {
                return Err(NavTraversalOverlayError::ZeroCost { coord: cell.coord });
            }
            canonical.insert(cell.coord, cell);
        }
        let costly = canonical.values().any(|cell| cell.allowed && cell.cost > 1);
        let closes = canonical.values().any(|cell| !cell.allowed);
        Ok(Self {
            cells: canonical,
            steps: BTreeSet::new(),
            costly,
            closes,
        })
    }

    /// The same rules with these directed steps closed besides.
    pub fn without_steps(
        mut self,
        steps: impl IntoIterator<Item = (VoxelCoord, VoxelCoord)>,
    ) -> Self {
        self.steps.extend(steps);
        self.closes |= !self.steps.is_empty();
        self
    }

    /// The empty overlay preserves ordinary allowed, unit-cost traversal.
    pub fn empty() -> Self {
        Self::from_cells(std::iter::empty()).expect("empty overlay is valid")
    }

    /// How many cells have a rule.
    pub fn len(&self) -> usize {
        self.cells.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty() && self.steps.is_empty()
    }

    /// The rules, by cell.
    pub fn cells(&self) -> impl Iterator<Item = &NavTraversalCell> {
        self.cells.values()
    }

    pub fn is_allowed(&self, coord: VoxelCoord) -> bool {
        self.cells.get(&coord).is_none_or(|cell| cell.allowed)
    }

    /// Whether a directed step is open, as are both its cells.
    pub fn allows_step(&self, from: VoxelCoord, to: VoxelCoord) -> bool {
        self.is_allowed(from) && self.enters(from, to)
    }

    /// [`Self::allows_step`] from a cell known to be open.
    fn enters(&self, from: VoxelCoord, to: VoxelCoord) -> bool {
        self.is_allowed(to) && (self.steps.is_empty() || !self.steps.contains(&(from, to)))
    }

    pub fn cost_for(&self, coord: VoxelCoord) -> u64 {
        self.cells.get(&coord).map_or(1, |cell| cell.cost)
    }
}

/// Why a caller-provided traversal overlay was rejected before replacement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavTraversalOverlayError {
    ZeroCost { coord: VoxelCoord },
}

/// One purpose-neutral traversal rule for a volumetric navigation cell.
///
/// Volumetric queries use dynamic voxel/agent-volume occupancy rather than the
/// planar [`NavProjection`] membership set. A missing record is allowed with
/// the unit cost, just as it is for [`NavTraversalOverlay`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VolumetricNavTraversalCell {
    pub coord: VoxelCoord,
    pub allowed: bool,
    pub cost: u64,
}

/// Canonical traversal rules for a volumetric navigation query.
///
/// The overlay is independent of the planar surface projection. It owns
/// last-record-wins canonical order; a zero cost is
/// valid, since the volumetric search uses no distance estimate. Voxel
/// occupancy and agent-volume validity remain query concerns owned by the
/// volumetric pathfinding service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumetricNavTraversalOverlay {
    cells: BTreeMap<VoxelCoord, VolumetricNavTraversalCell>,
}

impl VolumetricNavTraversalOverlay {
    /// Build canonical traversal rules without requiring planar projection
    /// membership. The last record for a coordinate wins; otherwise input
    /// order does not affect retained state.
    pub fn from_cells(cells: impl IntoIterator<Item = VolumetricNavTraversalCell>) -> Self {
        let canonical = cells
            .into_iter()
            .map(|cell| (cell.coord, cell))
            .collect::<BTreeMap<_, _>>();
        Self { cells: canonical }
    }

    /// The empty overlay preserves ordinary allowed, unit-cost traversal.
    pub fn empty() -> Self {
        Self::from_cells(std::iter::empty())
    }

    pub fn len(&self) -> usize {
        self.cells.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    pub fn is_allowed(&self, coord: VoxelCoord) -> bool {
        self.cells.get(&coord).is_none_or(|cell| cell.allowed)
    }

    pub fn cost_for(&self, coord: VoxelCoord) -> u64 {
        self.cells.get(&coord).map_or(1, |cell| cell.cost)
    }
}

impl NavTraversalOverlayError {
    pub const fn label(self) -> &'static str {
        match self {
            NavTraversalOverlayError::ZeroCost { .. } => "zeroCost",
        }
    }
}

/// Deterministic weighted-path outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeightedNavPathOutcome {
    Reached,
    NoPath,
    BudgetExhausted,
}

/// Deterministic weighted path facts, including the exact accumulated cost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeightedNavPathReadout {
    pub outcome: WeightedNavPathOutcome,
    pub visited: usize,
    pub total_cost: u64,
    pub path: Vec<VoxelCoord>,
}

/// Why a weighted navigation query could not produce an ordinary readout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeightedNavPathError {
    InvalidQueryBudget,
    StartNotWalkable { start: VoxelCoord },
    GoalNotWalkable { goal: VoxelCoord },
    StartBlocked { start: VoxelCoord },
    GoalBlocked { goal: VoxelCoord },
    CostOverflow,
}

/// Which query substrate produced a path readout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavQueryMode {
    PlanarSurface,
    Volumetric3d,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavPathOutcome {
    Reached,
    NoPath,
}

/// A voxel-space agent volume used by opt-in volumetric navigation.
///
/// `find_volumetric_path` treats the query coordinate as the minimum corner of
/// this axis-aligned volume. Dimensions are measured in whole voxels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VolumetricAgentVolume {
    pub size_x: u32,
    pub size_y: u32,
    pub size_z: u32,
}

impl VolumetricAgentVolume {
    pub const fn single_cell() -> Self {
        Self {
            size_x: 1,
            size_y: 1,
            size_z: 1,
        }
    }

    pub const fn is_valid(self) -> bool {
        self.size_x > 0 && self.size_y > 0 && self.size_z > 0
    }
}

impl Default for VolumetricAgentVolume {
    fn default() -> Self {
        Self::single_cell()
    }
}

/// Deterministic neighbor set for opt-in volumetric navigation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VolumetricNeighborSet {
    /// Four horizontal face neighbors in the same X/Z order as planar nav.
    Planar4,
    /// Six axis-aligned face neighbors: planar X/Z first, then +Y, then -Y.
    Faces6,
}

/// Whether vertical steps are allowed when the neighbor set contains them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VolumetricVerticalPolicy {
    DisallowVertical,
    AllowVertical,
}

/// Which resident voxel values may be traversed by volumetric navigation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VolumetricTraversalRule {
    EmptyCells,
    SolidCells,
}

/// Explicit opt-in configuration for 3D/volumetric pathfinding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VolumetricNavConfig {
    pub agent_volume: VolumetricAgentVolume,
    pub neighbor_set: VolumetricNeighborSet,
    pub vertical_policy: VolumetricVerticalPolicy,
    pub traversal_rule: VolumetricTraversalRule,
}

impl Default for VolumetricNavConfig {
    fn default() -> Self {
        Self {
            agent_volume: VolumetricAgentVolume::single_cell(),
            neighbor_set: VolumetricNeighborSet::Faces6,
            vertical_policy: VolumetricVerticalPolicy::AllowVertical,
            traversal_rule: VolumetricTraversalRule::EmptyCells,
        }
    }
}

/// Opt-in bounded 3D query over resident voxel authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VolumetricNavQuery {
    pub start: VoxelCoord,
    pub goal: VoxelCoord,
    pub max_visited: usize,
    pub config: VolumetricNavConfig,
}

/// Deterministic opt-in 3D path readout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumetricNavReadout {
    pub mode: NavQueryMode,
    pub outcome: VolumetricNavOutcome,
    pub visited: usize,
    pub path_len: usize,
    pub path: Vec<VoxelCoord>,
}

/// Deterministic weighted path facts over resident voxel space.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeightedVolumetricNavPathReadout {
    pub outcome: WeightedNavPathOutcome,
    pub visited: usize,
    pub total_cost: u64,
    pub path: Vec<VoxelCoord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VolumetricNavOutcome {
    Reached,
    NoPath,
    BudgetExhausted,
}

/// Why nav projection/query failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavError {
    InvalidAgentHeight,
    InvalidQueryBudget,
    StartNotWalkable { start: VoxelCoord },
    GoalNotWalkable { goal: VoxelCoord },
}

/// Why an opt-in volumetric path query failed validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VolumetricNavError {
    InvalidAgentVolume,
    InvalidQueryBudget,
    StartNotTraversable { start: VoxelCoord },
    GoalNotTraversable { goal: VoxelCoord },
}

/// Why a weighted volumetric path query could not produce an ordinary readout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeightedVolumetricNavPathError {
    InvalidAgentVolume,
    InvalidQueryBudget,
    StartNotTraversable { start: VoxelCoord },
    GoalNotTraversable { goal: VoxelCoord },
    StartBlocked { start: VoxelCoord },
    GoalBlocked { goal: VoxelCoord },
    CostOverflow,
}

/// A bounded live-position path request for an authority caller.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DirectNavMovementRequest {
    pub from: Vec3,
    pub target: Vec3,
    /// Finite and positive; the caller checks it once, before its path search.
    pub max_step_units: f32,
}

/// Deterministic direct-navigation movement proposal.
///
/// This readout is owned by `svc-pathfinding`; applying it to a runtime
/// transform remains a state/rule responsibility.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DirectNavMovementReadout {
    pub from: Vec3,
    pub target: Vec3,
    pub next_waypoint: Vec3,
    pub distance_units: f32,
    pub reached: bool,
}

/// Why a direct-nav movement request was rejected. A step target can be a
/// cell centre whose height comes from content support heights, which no
/// earlier owner bounds to the f32 range, so the computed positions are
/// checked here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectNavMovementError {
    NonFinitePosition,
}

impl DirectNavMovementError {
    pub const fn label(self) -> &'static str {
        match self {
            DirectNavMovementError::NonFinitePosition => "nonFinitePosition",
        }
    }
}

impl NavError {
    pub const fn label(self) -> &'static str {
        match self {
            NavError::InvalidAgentHeight => "invalidAgentHeight",
            NavError::InvalidQueryBudget => "invalidQueryBudget",
            NavError::StartNotWalkable { .. } => "startNotWalkable",
            NavError::GoalNotWalkable { .. } => "goalNotWalkable",
        }
    }
}

impl WeightedNavPathError {
    pub const fn label(self) -> &'static str {
        match self {
            WeightedNavPathError::InvalidQueryBudget => "invalidQueryBudget",
            WeightedNavPathError::StartNotWalkable { .. } => "startNotWalkable",
            WeightedNavPathError::GoalNotWalkable { .. } => "goalNotWalkable",
            WeightedNavPathError::StartBlocked { .. } => "startBlocked",
            WeightedNavPathError::GoalBlocked { .. } => "goalBlocked",
            WeightedNavPathError::CostOverflow => "costOverflow",
        }
    }
}

impl VolumetricNavError {
    pub const fn label(self) -> &'static str {
        match self {
            VolumetricNavError::InvalidAgentVolume => "invalidAgentVolume",
            VolumetricNavError::InvalidQueryBudget => "invalidQueryBudget",
            VolumetricNavError::StartNotTraversable { .. } => "startNotTraversable",
            VolumetricNavError::GoalNotTraversable { .. } => "goalNotTraversable",
        }
    }
}

impl WeightedVolumetricNavPathError {
    pub const fn label(self) -> &'static str {
        match self {
            Self::InvalidAgentVolume => "invalidAgentVolume",
            Self::InvalidQueryBudget => "invalidQueryBudget",
            Self::StartNotTraversable { .. } => "startNotTraversable",
            Self::GoalNotTraversable { .. } => "goalNotTraversable",
            Self::StartBlocked { .. } => "startBlocked",
            Self::GoalBlocked { .. } => "goalBlocked",
            Self::CostOverflow => "costOverflow",
        }
    }
}

/// Build a read-only nav projection from authoritative voxel data.
pub fn build_nav_projection(
    world: &VoxelWorld,
    config: NavProjectionConfig,
) -> Result<NavProjection, NavError> {
    if config.agent_height_voxels == 0 {
        return Err(NavError::InvalidAgentHeight);
    }
    let grid = world.grid();
    let mut walkable = Vec::new();
    for (chunk_coord, chunk) in world.resident_chunks() {
        for (local, value) in chunk.iter() {
            if value.is_solid() {
                continue;
            }
            let coord = grid.chunk_local_to_voxel(chunk_coord, local);
            if is_walkable_cell(world, coord, config) {
                walkable.push(coord);
            }
        }
    }
    Ok(NavProjection::from_walkable_cells(grid, walkable))
}

fn is_walkable_cell(world: &VoxelWorld, coord: VoxelCoord, config: NavProjectionConfig) -> bool {
    if config.require_solid_floor
        && !voxel_is_solid(world, VoxelCoord::new(coord.x, coord.y - 1, coord.z))
    {
        return false;
    }
    for dy in 0..config.agent_height_voxels {
        let check = VoxelCoord::new(coord.x, coord.y + dy as i64, coord.z);
        if voxel_is_solid(world, check) {
            return false;
        }
    }
    true
}

fn voxel_is_solid(world: &VoxelWorld, coord: VoxelCoord) -> bool {
    let grid = world.grid();
    let (chunk, local) = grid.voxel_to_chunk_local(coord);
    world
        .get(chunk)
        .and_then(|data| data.get(local))
        .is_some_and(|value| value.is_solid())
}

/// Query a deterministic shortest path with explicit vertical step tolerance.
///
/// Candidate neighbors retain the canonical planar direction order. Within
/// each adjacent X/Z column, same-level cells are considered first, followed
/// by upward then downward cells at increasing distance. Between equally
/// short paths, the search prefers cells nearer the goal, then that order.
pub fn find_path_with_policy(
    projection: &NavProjection,
    query: NavPathQuery,
    policy: PlanarNavNeighborPolicy,
) -> Result<NavPathReadout, NavError> {
    find_path_over_links(projection, query, policy, NavLinks::default())
}

/// Query a deterministic shortest path while requiring every transition to be
/// admitted by a collision-derived edge set. With `components`, a goal in
/// another component than the start is `NoPath` without a search: no cell
/// visited, and the nearest cell is the start's component's nearest the goal
/// (see [`NavComponents`]).
pub fn find_path_with_edge_admission(
    projection: &NavProjection,
    edges: &NavEdgeAdmission,
    components: Option<&NavComponents>,
    query: NavPathQuery,
    policy: PlanarNavNeighborPolicy,
) -> Result<NavPathReadout, NavError> {
    find_path_over_links(
        projection,
        query,
        policy,
        NavLinks {
            edges: Some(edges),
            components,
        },
    )
}

fn find_path_over_links(
    projection: &NavProjection,
    query: NavPathQuery,
    policy: PlanarNavNeighborPolicy,
    links: NavLinks<'_>,
) -> Result<NavPathReadout, NavError> {
    if query.max_visited == 0 {
        return Err(NavError::InvalidQueryBudget);
    }
    if !projection.is_walkable(query.start) {
        return Err(NavError::StartNotWalkable { start: query.start });
    }
    if !projection.is_walkable(query.goal) {
        return Err(NavError::GoalNotWalkable { goal: query.goal });
    }
    if let Some(nearest) = links.separated(projection, None, query) {
        return Ok(nav_readout(PlanarSearch::Stopped {
            visited: 0,
            budget_spent: false,
            nearest,
        }));
    }
    match search_planar(projection, None, links.edges, query, policy, false) {
        Ok(search) => Ok(nav_readout(search)),
        Err(_) => unreachable!("a step of one cannot overflow"),
    }
}

/// How a projection's cells are joined: by the edges admitted between them,
/// or without any by the steps to their neighbours, and the components that
/// makes, where they are labelled.
#[derive(Debug, Clone, Copy, Default)]
pub struct NavLinks<'a> {
    pub edges: Option<&'a NavEdgeAdmission>,
    pub components: Option<&'a NavComponents>,
}

impl NavLinks<'_> {
    /// The nearest open cell a labelled query cannot reach its goal from, if
    /// the labels say no path exists.
    fn separated(
        self,
        projection: &NavProjection,
        overlay: Option<&NavTraversalOverlay>,
        query: NavPathQuery,
    ) -> Option<VoxelCoord> {
        self.components?
            .separation(projection, self.edges, overlay, query)
    }
}

/// Query a deterministic path while respecting a retained traversal overlay,
/// for read-only assisted steps. While an allowed cell costs more than one it
/// is the cheapest path [`find_weighted_path`] finds, which can expand many
/// more cells of `max_visited`; otherwise it is a shortest path, at the
/// ordinary planar query's cost. With components, a query that fails only
/// because of the overlay still searches. So does one for a goal in another
/// component while the overlay closes cells, which can cut the start off from
/// the nearest cell the labels give: it searches for a way there, and where
/// there is none its nearest cell is the one it reached nearest the goal.
pub fn find_open_path(
    projection: &NavProjection,
    overlay: &NavTraversalOverlay,
    links: NavLinks<'_>,
    query: NavPathQuery,
    policy: PlanarNavNeighborPolicy,
) -> Result<NavPathReadout, WeightedNavPathError> {
    find_path_over(projection, overlay, query, policy, links, overlay.costly)
}

/// The path with the fewest steps over what an overlay leaves open, whatever
/// its cells cost; else as [`find_open_path`].
pub fn find_shortest_open_path(
    projection: &NavProjection,
    overlay: &NavTraversalOverlay,
    links: NavLinks<'_>,
    query: NavPathQuery,
    policy: PlanarNavNeighborPolicy,
) -> Result<NavPathReadout, WeightedNavPathError> {
    find_path_over(projection, overlay, query, policy, links, false)
}

fn find_path_over(
    projection: &NavProjection,
    overlay: &NavTraversalOverlay,
    query: NavPathQuery,
    policy: PlanarNavNeighborPolicy,
    links: NavLinks<'_>,
    weighted: bool,
) -> Result<NavPathReadout, WeightedNavPathError> {
    check_traversal_query(projection, overlay, query)?;
    let edges = links.edges;
    if let Some(nearest) = links.separated(projection, Some(overlay), query) {
        let mut stopped = (0, nearest);
        if overlay.closes {
            let there = NavPathQuery {
                goal: nearest,
                ..query
            };
            stopped = match search_planar(projection, Some(overlay), edges, there, policy, false)? {
                PlanarSearch::Reached { visited, .. } => (visited, nearest),
                PlanarSearch::Stopped { visited, .. } => {
                    (visited, nearest_reached(projection, query.goal))
                }
            };
        }
        let (visited, nearest) = stopped;
        return Ok(nav_readout(PlanarSearch::Stopped {
            visited,
            budget_spent: false,
            nearest,
        }));
    }
    search_planar(projection, Some(overlay), edges, query, policy, weighted).map(nav_readout)
}

/// Query a deterministic, bounded minimum-cost path through a planar
/// projection using caller-supplied [`NavTraversalOverlay`] facts: the same
/// search as [`find_path_with_policy`], charging each cell's traversal cost
/// and each edge's extra cost instead of one per step. With components, a goal
/// in another than the start is `NoPath` with no cell visited.
pub fn find_weighted_path(
    projection: &NavProjection,
    overlay: &NavTraversalOverlay,
    links: NavLinks<'_>,
    query: NavPathQuery,
    policy: PlanarNavNeighborPolicy,
) -> Result<WeightedNavPathReadout, WeightedNavPathError> {
    check_traversal_query(projection, overlay, query)?;
    let components = links.components;
    if components.is_some_and(|within| within.apart(projection, links.edges, query).is_some()) {
        return Ok(weighted_nav_readout(
            WeightedNavPathOutcome::NoPath,
            0,
            0,
            Vec::new(),
        ));
    }
    let (outcome, visited, total_cost, path) =
        match search_planar(projection, Some(overlay), links.edges, query, policy, true)? {
            PlanarSearch::Reached {
                visited,
                cost,
                path,
            } => (WeightedNavPathOutcome::Reached, visited, cost, path),
            PlanarSearch::Stopped {
                visited,
                budget_spent,
                ..
            } => (
                if budget_spent {
                    WeightedNavPathOutcome::BudgetExhausted
                } else {
                    WeightedNavPathOutcome::NoPath
                },
                visited,
                0,
                Vec::new(),
            ),
        };
    Ok(weighted_nav_readout(outcome, visited, total_cost, path))
}

fn check_traversal_query(
    projection: &NavProjection,
    overlay: &NavTraversalOverlay,
    query: NavPathQuery,
) -> Result<(), WeightedNavPathError> {
    if query.max_visited == 0 {
        return Err(WeightedNavPathError::InvalidQueryBudget);
    }
    if !projection.is_walkable(query.start) {
        return Err(WeightedNavPathError::StartNotWalkable { start: query.start });
    }
    if !projection.is_walkable(query.goal) {
        return Err(WeightedNavPathError::GoalNotWalkable { goal: query.goal });
    }
    if !overlay.is_allowed(query.start) {
        return Err(WeightedNavPathError::StartBlocked { start: query.start });
    }
    if !overlay.is_allowed(query.goal) {
        return Err(WeightedNavPathError::GoalBlocked { goal: query.goal });
    }
    Ok(())
}

fn nav_readout(search: PlanarSearch) -> NavPathReadout {
    match search {
        PlanarSearch::Reached { visited, path, .. } => NavPathReadout {
            outcome: NavPathOutcome::Reached,
            visited,
            path,
            nearest: None,
        },
        PlanarSearch::Stopped {
            visited, nearest, ..
        } => NavPathReadout {
            outcome: NavPathOutcome::NoPath,
            visited,
            path: Vec::new(),
            nearest: Some(nearest),
        },
    }
}

/// What a planar search found.
enum PlanarSearch {
    Reached {
        visited: usize,
        cost: u64,
        path: Vec<VoxelCoord>,
    },
    /// The search expanded every cell it could reach, or `budget_spent`
    /// first. `nearest` is the cell it reached nearest the goal.
    Stopped {
        visited: usize,
        budget_spent: bool,
        nearest: VoxelCoord,
    },
}

/// A lower bound on the cost from a cell to the goal: the planar distance,
/// Chebyshev with diagonal neighbours (a diagonal costs one step, as an
/// orthogonal one does) and Manhattan without, scaled by the least cost an
/// admitted edge pays per column it crosses. Its rounding up keeps it
/// consistent, so a cell's first expansion is along a cheapest path.
struct PlanarEstimate {
    goal: VoxelCoord,
    diagonal: bool,
    cost: u64,
    columns: u64,
}

impl PlanarEstimate {
    fn of(&self, cell: VoxelCoord) -> u64 {
        let (across, along) = (cell.x.abs_diff(self.goal.x), cell.z.abs_diff(self.goal.z));
        let distance = if self.diagonal {
            u128::from(across.max(along))
        } else {
            u128::from(across) + u128::from(along)
        };
        let scaled = distance
            .saturating_mul(u128::from(self.cost))
            .div_ceil(u128::from(self.columns));
        u64::try_from(scaled).unwrap_or(u64::MAX)
    }
}

/// The cells from `start` to `goal` along the search's parents.
fn planar_path(
    table: &ColumnTable<()>,
    parent: &[usize],
    start: usize,
    goal: usize,
) -> Vec<VoxelCoord> {
    let mut path = vec![table.cell(goal)];
    let mut at = goal;
    while at != start {
        at = parent[at];
        path.push(table.cell(at));
    }
    path.reverse();
    path
}

const UNSEEN: u8 = 0;
const OPEN: u8 = 1;
const CLOSED: u8 = 2;

/// Per-position search state reused by each search on a thread, so that a
/// search costs the cells it reaches rather than the projection's size. It
/// keeps the size of the largest projection the thread has searched.
#[derive(Default)]
struct SearchScratch {
    state: Vec<u8>,
    best: Vec<u64>,
    parent: Vec<usize>,
    /// The positions the last search marked; every other one is unseen.
    touched: Vec<usize>,
    frontier: BinaryHeap<Reverse<(u64, u64, u64, usize)>>,
    candidates: Vec<VoxelCoord>,
}

thread_local! {
    static SEARCH_SCRATCH: RefCell<SearchScratch> = RefCell::new(SearchScratch::default());
}

impl SearchScratch {
    /// Ready for a search over `positions`, whatever the last search left.
    fn reset(&mut self, positions: usize) {
        for &position in &self.touched {
            self.state[position] = UNSEEN;
        }
        self.touched.clear();
        self.frontier.clear();
        if self.state.len() < positions {
            self.state.resize(positions, UNSEEN);
            self.best.resize(positions, 0);
            self.parent.resize(positions, 0);
        }
    }
}

/// Of the cells this thread's last search reached, in `projection`, the one
/// nearest `goal`.
fn nearest_reached(projection: &NavProjection, goal: VoxelCoord) -> VoxelCoord {
    SEARCH_SCRATCH.with_borrow(|scratch| {
        let reached = scratch.touched.iter();
        reached
            .map(|&position| projection.walkable.cell(position))
            .min_by_key(|&cell| (squared_distance(cell, goal), cell))
            .expect("a search reaches its start")
    })
}

/// A* from `query.start` to `query.goal`, both walkable and allowed. A step
/// costs one, or under `weighted` the entered cell's traversal cost plus the
/// edge's extra cost. Of cells with equal estimates, the one nearer the goal
/// is expanded first, then the one found first; neighbours are found in the
/// canonical order. At most `query.max_visited` cells are expanded, and
/// `visited` counts them.
///
/// Unweighted, the goal is reached as soon as it is found, counting as
/// visited, as in a breadth-first search: every step costs one and a cell
/// beside the goal is at least one column from it, so the cell being
/// expanded already lies on a shortest path.
fn search_planar(
    projection: &NavProjection,
    overlay: Option<&NavTraversalOverlay>,
    edges: Option<&NavEdgeAdmission>,
    query: NavPathQuery,
    policy: PlanarNavNeighborPolicy,
    weighted: bool,
) -> Result<PlanarSearch, WeightedNavPathError> {
    SEARCH_SCRATCH.with_borrow_mut(|scratch| {
        scratch.reset(projection.walkable.positions());
        search_planar_with(scratch, projection, overlay, edges, query, policy, weighted)
    })
}

fn search_planar_with(
    scratch: &mut SearchScratch,
    projection: &NavProjection,
    overlay: Option<&NavTraversalOverlay>,
    edges: Option<&NavEdgeAdmission>,
    query: NavPathQuery,
    policy: PlanarNavNeighborPolicy,
    weighted: bool,
) -> Result<PlanarSearch, WeightedNavPathError> {
    let SearchScratch {
        state,
        best,
        parent,
        touched,
        frontier,
        candidates,
    } = scratch;
    let table = &projection.walkable;
    let overlay = overlay.filter(|overlay| !overlay.is_empty());
    let (cost, columns) = edges.map_or((1, 1), |edges| {
        edges.cost_per_column(policy.diagonal, weighted)
    });
    let estimate = PlanarEstimate {
        goal: query.goal,
        diagonal: policy.diagonal,
        cost,
        columns,
    };
    let offsets = planar_nav_offsets(policy.diagonal);
    let max_step = u64::from(policy.max_step_cells);

    let start = table.position(query.start).expect("the start is walkable");
    let goal = table.position(query.goal).expect("the goal is walkable");
    // `Reverse` makes the max-heap a min-heap over (estimate, remaining,
    // order found, position); the order found makes every key distinct.
    let mut found = 0_u64;
    let distance_to_goal = |cell: VoxelCoord| squared_distance(cell, query.goal);
    let mut nearest = (distance_to_goal(query.start), query.start);
    state[start] = OPEN;
    best[start] = 0;
    touched.push(start);
    let remaining = estimate.of(query.start);
    frontier.push(Reverse((remaining, remaining, found, start)));
    let mut visited = 0_usize;

    while let Some(Reverse((_, _, _, position))) = frontier.pop() {
        if state[position] == CLOSED {
            continue;
        }
        if visited == query.max_visited {
            return Ok(PlanarSearch::Stopped {
                visited,
                budget_spent: true,
                nearest: nearest.1,
            });
        }
        visited += 1;
        state[position] = CLOSED;
        let current = table.cell(position);
        let cost = best[position];
        if position == goal {
            return Ok(PlanarSearch::Reached {
                visited,
                cost,
                path: planar_path(table, parent, start, goal),
            });
        }

        candidates.clear();
        let costed = match edges {
            Some(edges) => admitted_steps(edges, current, offsets, max_step, candidates),
            None => {
                column_steps(table, overlay, current, offsets, max_step, candidates);
                false
            }
        };

        for &next_cell in candidates.iter() {
            let Some(next) = table.position(next_cell) else {
                continue;
            };
            if overlay.is_some_and(|overlay| !overlay.enters(current, next_cell)) {
                continue;
            }
            let next_cost = if weighted {
                let extra = match edges {
                    Some(edges) if costed => edges.extra_cost(current, next_cell),
                    _ => 0,
                };
                let entered = overlay.map_or(1, |overlay| overlay.cost_for(next_cell));
                let longer = policy.long_diagonals && is_diagonal(current, next_cell);
                let longer = if longer { diagonal_extra(entered) } else { 0 };
                cost.checked_add(entered)
                    .and_then(|cost| cost.checked_add(longer))
                    .and_then(|cost| cost.checked_add(extra))
                    .ok_or(WeightedNavPathError::CostOverflow)?
            } else {
                cost.saturating_add(1)
            };
            match state[next] {
                CLOSED => continue,
                OPEN if best[next] <= next_cost => continue,
                UNSEEN => {
                    touched.push(next);
                    nearest = nearest.min((distance_to_goal(next_cell), next_cell));
                }
                _ => {}
            }
            state[next] = OPEN;
            best[next] = next_cost;
            parent[next] = position;
            if next == goal && !weighted {
                return Ok(PlanarSearch::Reached {
                    visited: visited + 1,
                    cost: next_cost,
                    path: planar_path(table, parent, start, goal),
                });
            }
            found += 1;
            let remaining = estimate.of(next_cell);
            frontier.push(Reverse((
                next_cost.saturating_add(remaining),
                remaining,
                found,
                next,
            )));
        }
    }
    Ok(PlanarSearch::Stopped {
        visited,
        budget_spent: false,
        nearest: nearest.1,
    })
}

/// Within an adjacent column, same-level cells come first, then upward and
/// downward cells at increasing distance.
fn rank(from: VoxelCoord, to: VoxelCoord) -> (u64, bool) {
    (from.y.abs_diff(to.y), to.y < from.y)
}

/// The cells a search steps to from `current` under `edges`, whether or not
/// they are walkable, appended to `candidates` in the canonical order: per
/// direction of `offsets` the edges within `max_step` by [`rank`], then the
/// edges past the planar neighbours. Returns whether an edge from `current`
/// carries an extra cost.
fn admitted_steps(
    edges: &NavEdgeAdmission,
    current: VoxelCoord,
    offsets: &[(i64, i64)],
    max_step: u64,
    candidates: &mut Vec<VoxelCoord>,
) -> bool {
    let Some(record) = edges.origins.get(current) else {
        return false;
    };
    let others = if record.others {
        edges.others.get(&current)
    } else {
        None
    };
    for (direction, &(dx, dz)) in offsets.iter().enumerate() {
        let first = candidates.len();
        let rise = record.rise[direction];
        if rise != NO_EDGE && u64::from(rise.unsigned_abs()) <= max_step {
            candidates.push(VoxelCoord::new(
                current.x + dx,
                current.y + i64::from(rise),
                current.z + dz,
            ));
        }
        candidates.extend(others.into_iter().flatten().copied().filter(|&to| {
            planar_direction(current, to) == Some(direction) && current.y.abs_diff(to.y) <= max_step
        }));
        candidates[first..].sort_by_key(|&to| rank(current, to));
    }
    candidates.extend(
        others
            .into_iter()
            .flatten()
            .copied()
            .filter(|&to| is_far(current, to)),
    );
    record.costed
}

/// The walkable cells a search without an edge admission steps to from
/// `current`: those of each adjacent column within `max_step`, appended to
/// `candidates` in the canonical order. A diagonal one is stepped to only
/// between a cell of either column beside both that `overlay` leaves open and
/// that is within a step of each.
fn column_steps(
    table: &ColumnTable<()>,
    overlay: Option<&NavTraversalOverlay>,
    current: VoxelCoord,
    offsets: &[(i64, i64)],
    max_step: u64,
    candidates: &mut Vec<VoxelCoord>,
) {
    for &(dx, dz) in offsets {
        let (Some(x), Some(z)) = (current.x.checked_add(dx), current.z.checked_add(dz)) else {
            continue;
        };
        let first = candidates.len();
        let within = |a: VoxelCoord, b: VoxelCoord| a.y.abs_diff(b.y) <= max_step;
        let passes = |(x, z): (i64, i64), to: VoxelCoord| {
            table.column(x, z).1.iter().any(|&beside| {
                within(current, beside)
                    && within(beside, to)
                    && overlay.is_none_or(|overlay| overlay.is_allowed(beside))
            })
        };
        let (_, column) = table.column(x, z);
        candidates.extend(column.iter().copied().filter(|&to| {
            within(current, to)
                && (dx == 0 || dz == 0 || passes((x, current.z), to) && passes((current.x, z), to))
        }));
        candidates[first..].sort_by_key(|&to| rank(current, to));
    }
}

/// Query a deterministic, bounded 3D path through resident voxel space.
///
/// This is intentionally separate from [`find_path_with_policy`]: planar walkable-surface
/// navigation remains the default runtime movement substrate, while this opt-in
/// query exists for procgen/conformance checks that need vertical connectivity.
/// Missing/unloaded chunks are non-traversable so searches cannot leak into
/// infinite implicit empty space.
pub fn find_volumetric_path(
    world: &VoxelWorld,
    query: VolumetricNavQuery,
) -> Result<VolumetricNavReadout, VolumetricNavError> {
    if !query.config.agent_volume.is_valid() {
        return Err(VolumetricNavError::InvalidAgentVolume);
    }
    if query.max_visited == 0 {
        return Err(VolumetricNavError::InvalidQueryBudget);
    }
    if !is_volumetric_traversable(world, query.start, query.config) {
        return Err(VolumetricNavError::StartNotTraversable { start: query.start });
    }
    if !is_volumetric_traversable(world, query.goal, query.config) {
        return Err(VolumetricNavError::GoalNotTraversable { goal: query.goal });
    }
    if query.start == query.goal {
        let path = vec![query.start];
        return Ok(volumetric_readout(VolumetricNavOutcome::Reached, 1, path));
    }

    let mut queue = VecDeque::new();
    let mut visited = BTreeSet::new();
    let mut came_from = BTreeMap::new();
    queue.push_back(query.start);
    visited.insert(query.start);

    while let Some(current) = queue.pop_front() {
        for next in volumetric_neighbors(current, query.config) {
            if visited.contains(&next) {
                continue;
            }
            if !is_volumetric_traversable(world, next, query.config) {
                continue;
            }
            if visited.len() >= query.max_visited {
                return Ok(volumetric_readout(
                    VolumetricNavOutcome::BudgetExhausted,
                    visited.len(),
                    Vec::new(),
                ));
            }
            came_from.insert(next, current);
            visited.insert(next);
            if next == query.goal {
                let path = reconstruct_path(query.start, query.goal, &came_from);
                return Ok(volumetric_readout(
                    VolumetricNavOutcome::Reached,
                    visited.len(),
                    path,
                ));
            }
            queue.push_back(next);
        }
    }

    Ok(volumetric_readout(
        VolumetricNavOutcome::NoPath,
        visited.len(),
        Vec::new(),
    ))
}

/// Query a deterministic, bounded minimum-cost path through resident voxel
/// space using a purpose-neutral volumetric traversal overlay.
///
/// This reuses the ordinary volumetric occupancy, agent-volume, neighbor, and
/// budget rules. The overlay only changes admission and accumulated traversal
/// cost for coordinates it contains; omitted coordinates remain allowed at
/// unit cost. It does not consult the planar [`NavProjection`], because a
/// volumetric route is allowed to occupy cells outside that surface set.
pub fn find_weighted_volumetric_path(
    world: &VoxelWorld,
    overlay: &VolumetricNavTraversalOverlay,
    query: VolumetricNavQuery,
) -> Result<WeightedVolumetricNavPathReadout, WeightedVolumetricNavPathError> {
    if !query.config.agent_volume.is_valid() {
        return Err(WeightedVolumetricNavPathError::InvalidAgentVolume);
    }
    if query.max_visited == 0 {
        return Err(WeightedVolumetricNavPathError::InvalidQueryBudget);
    }
    if !is_volumetric_traversable(world, query.start, query.config) {
        return Err(WeightedVolumetricNavPathError::StartNotTraversable { start: query.start });
    }
    if !is_volumetric_traversable(world, query.goal, query.config) {
        return Err(WeightedVolumetricNavPathError::GoalNotTraversable { goal: query.goal });
    }
    if !overlay.is_allowed(query.start) {
        return Err(WeightedVolumetricNavPathError::StartBlocked { start: query.start });
    }
    if !overlay.is_allowed(query.goal) {
        return Err(WeightedVolumetricNavPathError::GoalBlocked { goal: query.goal });
    }

    if query.start == query.goal {
        let path = vec![query.start];
        return Ok(weighted_volumetric_readout(
            WeightedNavPathOutcome::Reached,
            1,
            0,
            path,
        ));
    }

    // The priority tuple is `(cost, coordinate)`. `Reverse` makes Rust's
    // max-heap a min-heap while preserving the coordinate's stable total
    // ordering for equal-cost candidates.
    let mut frontier = BinaryHeap::new();
    let mut best_cost = BTreeMap::new();
    let mut came_from = BTreeMap::new();
    frontier.push(Reverse((0_u64, query.start)));
    best_cost.insert(query.start, 0_u64);
    let mut visited = 0_usize;

    while let Some(Reverse((cost, current))) = frontier.pop() {
        if best_cost.get(&current) != Some(&cost) {
            continue;
        }
        if visited == query.max_visited {
            return Ok(weighted_volumetric_readout(
                WeightedNavPathOutcome::BudgetExhausted,
                visited,
                0,
                Vec::new(),
            ));
        }
        visited += 1;
        if current == query.goal {
            let path = reconstruct_path(query.start, query.goal, &came_from);
            return Ok(weighted_volumetric_readout(
                WeightedNavPathOutcome::Reached,
                visited,
                cost,
                path,
            ));
        }

        for next in volumetric_neighbors(current, query.config) {
            if !overlay.is_allowed(next) || !is_volumetric_traversable(world, next, query.config) {
                continue;
            }
            let next_cost = cost
                .checked_add(overlay.cost_for(next))
                .ok_or(WeightedVolumetricNavPathError::CostOverflow)?;
            if best_cost
                .get(&next)
                .is_some_and(|known| *known <= next_cost)
            {
                continue;
            }
            best_cost.insert(next, next_cost);
            came_from.insert(next, current);
            frontier.push(Reverse((next_cost, next)));
        }
    }

    Ok(weighted_volumetric_readout(
        WeightedNavPathOutcome::NoPath,
        visited,
        0,
        Vec::new(),
    ))
}

/// Propose one deterministic, bounded waypoint toward a live target position.
///
/// This is intentionally small: it is not a full pathfinding replacement, nor
/// does it mutate authority. It gives host callers a canonical service readout
/// for simple enemy approach behavior while fuller
/// voxel-derived path following remains on [`find_path_with_policy`].
pub fn propose_direct_nav_movement(
    request: DirectNavMovementRequest,
) -> Result<DirectNavMovementReadout, DirectNavMovementError> {
    if !vec3_is_finite(request.from) || !vec3_is_finite(request.target) {
        return Err(DirectNavMovementError::NonFinitePosition);
    }

    let delta = request.target - request.from;
    let distance = delta.length();
    let reached = distance <= request.max_step_units;
    let next_waypoint = if distance <= f32::EPSILON || reached {
        request.target
    } else {
        request.from + (delta * (request.max_step_units / distance))
    };
    Ok(DirectNavMovementReadout {
        from: round_vec3(request.from),
        target: round_vec3(request.target),
        next_waypoint: round_vec3(next_waypoint),
        distance_units: round_f32(distance),
        reached,
    })
}

fn nav_neighbors(coord: VoxelCoord) -> [VoxelCoord; 4] {
    [
        VoxelCoord::new(coord.x + 1, coord.y, coord.z),
        VoxelCoord::new(coord.x, coord.y, coord.z + 1),
        VoxelCoord::new(coord.x - 1, coord.y, coord.z),
        VoxelCoord::new(coord.x, coord.y, coord.z - 1),
    ]
}

/// X/Z neighbour offsets: orthogonal first, then diagonal when asked.
pub fn planar_nav_offsets(diagonal: bool) -> &'static [(i64, i64)] {
    const OFFSETS: [(i64, i64); 8] = [
        (1, 0),
        (0, 1),
        (-1, 0),
        (0, -1),
        (1, 1),
        (-1, 1),
        (-1, -1),
        (1, -1),
    ];
    if diagonal {
        &OFFSETS
    } else {
        &OFFSETS[..4]
    }
}

fn volumetric_neighbors(
    coord: VoxelCoord,
    config: VolumetricNavConfig,
) -> impl Iterator<Item = VoxelCoord> {
    let mut neighbors = Vec::with_capacity(6);
    neighbors.extend(nav_neighbors(coord));
    if config.neighbor_set == VolumetricNeighborSet::Faces6
        && config.vertical_policy == VolumetricVerticalPolicy::AllowVertical
    {
        neighbors.push(VoxelCoord::new(coord.x, coord.y + 1, coord.z));
        neighbors.push(VoxelCoord::new(coord.x, coord.y - 1, coord.z));
    }
    neighbors.into_iter()
}

fn is_volumetric_traversable(
    world: &VoxelWorld,
    coord: VoxelCoord,
    config: VolumetricNavConfig,
) -> bool {
    let volume = config.agent_volume;
    for dz in 0..volume.size_z {
        for dy in 0..volume.size_y {
            for dx in 0..volume.size_x {
                let check = VoxelCoord::new(
                    coord.x + dx as i64,
                    coord.y + dy as i64,
                    coord.z + dz as i64,
                );
                if !voxel_matches_traversal_rule(world, check, config.traversal_rule) {
                    return false;
                }
            }
        }
    }
    true
}

fn voxel_matches_traversal_rule(
    world: &VoxelWorld,
    coord: VoxelCoord,
    rule: VolumetricTraversalRule,
) -> bool {
    let grid = world.grid();
    let (chunk, local) = grid.voxel_to_chunk_local(coord);
    world
        .get(chunk)
        .and_then(|data| data.get(local))
        .is_some_and(|value| match rule {
            VolumetricTraversalRule::EmptyCells => value.is_empty(),
            VolumetricTraversalRule::SolidCells => value.is_solid(),
        })
}

fn volumetric_readout(
    outcome: VolumetricNavOutcome,
    visited: usize,
    path: Vec<VoxelCoord>,
) -> VolumetricNavReadout {
    VolumetricNavReadout {
        mode: NavQueryMode::Volumetric3d,
        outcome,
        visited,
        path_len: path.len(),
        path,
    }
}

fn weighted_volumetric_readout(
    outcome: WeightedNavPathOutcome,
    visited: usize,
    total_cost: u64,
    path: Vec<VoxelCoord>,
) -> WeightedVolumetricNavPathReadout {
    WeightedVolumetricNavPathReadout {
        outcome,
        visited,
        total_cost,
        path,
    }
}

fn weighted_nav_readout(
    outcome: WeightedNavPathOutcome,
    visited: usize,
    total_cost: u64,
    path: Vec<VoxelCoord>,
) -> WeightedNavPathReadout {
    WeightedNavPathReadout {
        outcome,
        visited,
        total_cost,
        path,
    }
}

fn reconstruct_path(
    start: VoxelCoord,
    goal: VoxelCoord,
    came_from: &BTreeMap<VoxelCoord, VoxelCoord>,
) -> Vec<VoxelCoord> {
    let mut path = vec![goal];
    let mut current = goal;
    while current != start {
        current = came_from[&current];
        path.push(current);
    }
    path.reverse();
    path
}

/// A projection hashes to the sum of its cells' hashes, so local refreshes
/// can maintain it cell by cell.
fn cell_hash(coord: VoxelCoord) -> u64 {
    let mut h = fnv_offset();
    feed_coord(&mut h, coord);
    h
}

/// A sum of per-edge hashes, like the walkable hash, so a local change
/// updates it without visiting every edge.
fn edge_cost_hash(from: VoxelCoord, to: VoxelCoord, cost: u64) -> u64 {
    let mut h = edge_hash(from, to);
    feed_u64(&mut h, cost);
    h.rotate_left(29)
}

fn edge_hash(from: VoxelCoord, to: VoxelCoord) -> u64 {
    let mut h = fnv_offset();
    feed_coord(&mut h, from);
    feed_coord(&mut h, to);
    h
}

fn feed_coord(h: &mut u64, coord: VoxelCoord) {
    for value in coord.to_array() {
        feed_u64(h, value as u64);
    }
}

fn fnv_offset() -> u64 {
    0xcbf2_9ce4_8422_2325
}

/// A word at a time: a grid has several edges for each of its cells.
fn feed_u64(h: &mut u64, value: u64) {
    *h = (*h ^ value).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    *h ^= *h >> 32;
}

fn vec3_is_finite(value: Vec3) -> bool {
    value.x.is_finite() && value.y.is_finite() && value.z.is_finite()
}

fn round_vec3(value: Vec3) -> Vec3 {
    Vec3::new(round_f32(value.x), round_f32(value.y), round_f32(value.z))
}

fn round_f32(value: f32) -> f32 {
    (value * 1000.0).round() / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find_path(
        projection: &NavProjection,
        query: NavPathQuery,
    ) -> Result<NavPathReadout, NavError> {
        find_path_with_policy(projection, query, PlanarNavNeighborPolicy::default())
    }
    use core_space::{ChunkCoord, ChunkDims, GridId, LocalVoxelCoord, VoxelGridSpec};
    use core_voxel::VoxelValue;
    use svc_volume::VoxelChunk;

    fn projection() -> NavProjection {
        build_nav_projection(&tunnel_world(), NavProjectionConfig::default()).expect("nav")
    }

    fn tunnel_world() -> VoxelWorld {
        let grid = VoxelGridSpec::new(
            GridId::new(0),
            1.0,
            ChunkDims::new(8, 6, 12).expect("non-zero tunnel fixture dimensions"),
        )
        .expect("valid tunnel fixture grid");
        let mut chunk = VoxelChunk::from_spec(&grid);
        for z in 0..11 {
            for y in 0..6 {
                for x in 0..7 {
                    let shell = x == 0 || x == 6 || y == 0 || y == 5 || z == 0 || z == 10;
                    if shell {
                        chunk
                            .set(LocalVoxelCoord::new(x, y, z), VoxelValue::solid_raw(1))
                            .expect("tunnel fixture coordinate is in bounds");
                    }
                }
            }
        }
        let mut world = VoxelWorld::new(grid);
        world.insert(ChunkCoord::ORIGIN, chunk);
        world
    }

    #[test]
    fn host_walkable_cells_are_canonical_and_reuse_path_queries() {
        let voxel_projection = projection();
        let mut cells = voxel_projection.walkable_cells().collect::<Vec<_>>();
        cells.reverse();
        cells.push(cells[0]);

        let host_projection = NavProjection::from_walkable_cells(voxel_projection.grid(), cells);
        assert_eq!(host_projection, voxel_projection);
        assert_eq!(
            host_projection.projection_hash(),
            voxel_projection.projection_hash()
        );

        let (start, goal) = tunnel_nav_endpoints();
        assert_eq!(
            find_path(
                &host_projection,
                NavPathQuery {
                    start,
                    goal,
                    max_visited: 128,
                },
            ),
            find_path(
                &voxel_projection,
                NavPathQuery {
                    start,
                    goal,
                    max_visited: 128,
                },
            ),
        );
    }

    #[test]
    fn planar_step_policy_connects_a_staircase_in_both_directions() {
        let cells = [
            VoxelCoord::new(0, 0, 0),
            VoxelCoord::new(1, 1, 0),
            VoxelCoord::new(2, 2, 0),
            VoxelCoord::new(3, 3, 0),
        ];
        let projection = NavProjection::from_walkable_cells(test_grid(), cells);
        let policy = PlanarNavNeighborPolicy {
            max_step_cells: 1,
            diagonal: false,
            long_diagonals: false,
        };

        for (start, goal, expected) in [
            (cells[0], cells[3], cells.to_vec()),
            (cells[3], cells[0], cells.into_iter().rev().collect()),
        ] {
            let readout = find_path_with_policy(
                &projection,
                NavPathQuery {
                    start,
                    goal,
                    max_visited: 16,
                },
                policy,
            )
            .expect("stair path");
            assert_eq!(readout.outcome, NavPathOutcome::Reached);
            assert_eq!(readout.path, expected);
        }
    }

    #[test]
    fn planar_step_policy_rejects_ledges_above_tolerance() {
        let start = VoxelCoord::new(0, 3, 0);
        let goal = VoxelCoord::new(1, 1, 0);
        let projection = NavProjection::from_walkable_cells(test_grid(), [start, goal]);

        let blocked = find_path_with_policy(
            &projection,
            NavPathQuery {
                start,
                goal,
                max_visited: 16,
            },
            PlanarNavNeighborPolicy {
                max_step_cells: 1,
                diagonal: false,
                long_diagonals: false,
            },
        )
        .expect("bounded drop query");
        assert_eq!(blocked.outcome, NavPathOutcome::NoPath);

        let allowed = find_path_with_policy(
            &projection,
            NavPathQuery {
                start,
                goal,
                max_visited: 16,
            },
            PlanarNavNeighborPolicy {
                max_step_cells: 2,
                diagonal: false,
                long_diagonals: false,
            },
        )
        .expect("explicit drop query");
        assert_eq!(allowed.path, vec![start, goal]);
    }

    /// Cells added and removed singly and in batches, beyond the first cells'
    /// box and into columns already full or emptied, leave the projection
    /// that the final cells give at once.
    #[test]
    fn cells_changed_in_place_match_the_cells_at_once() {
        let cell =
            |i: i64| VoxelCoord::new((i * 37) % 300 - 100, (i * 13) % 7, (i * 91) % 200 - 50);
        let mut projection = NavProjection::from_walkable_cells(test_grid(), (0..50).map(cell));
        let mut walkable: BTreeSet<_> = (0..50).map(cell).collect();
        let mut i = 0;
        while i < 5_000 {
            let batch: Vec<_> = (i..i + i % 7 + 1).map(|i| (cell(i), i % 3 != 0)).collect();
            projection.set_walkable_cells(batch.iter().copied());
            for (cell, walk) in batch {
                if walk {
                    walkable.insert(cell);
                } else {
                    walkable.remove(&cell);
                }
            }
            i += i % 7 + 1;
        }
        assert_eq!(
            projection,
            NavProjection::from_walkable_cells(test_grid(), walkable.iter().copied())
        );
        assert!(projection.walkable_cells().eq(walkable.iter().copied()));

        // A column emptied inside the box, refilled beside one outside it.
        let row = |x: i64| VoxelCoord::new(x, 0, 0);
        let held = [0, 5, 6, 7, 8, 9, 10];
        let mut projection = NavProjection::from_walkable_cells(test_grid(), held.map(row));
        projection.set_walkable(row(0), false);
        projection.set_walkable_cells([(row(0), true), (row(20), true)]);
        assert_eq!(
            projection,
            NavProjection::from_walkable_cells(
                test_grid(),
                held.map(row).into_iter().chain([row(20)])
            )
        );
    }

    /// Cells too far apart for a box of columns keep only their own columns
    /// and are searched as any others.
    #[test]
    fn far_apart_cells_route_within_and_report_between() {
        const FAR: i64 = 1_000_000_000;
        let row = |x0: i64| (0..4).map(move |x| VoxelCoord::new(x0 + x, 0, 0));
        let query = |start: VoxelCoord, goal: VoxelCoord| NavPathQuery {
            start,
            goal,
            max_visited: 64,
        };
        let mut projection =
            NavProjection::from_walkable_cells(test_grid(), row(0).chain(row(FAR)));
        let along = find_path(
            &projection,
            query(VoxelCoord::new(FAR, 0, 0), VoxelCoord::new(FAR + 3, 0, 0)),
        )
        .unwrap();
        assert_eq!(along.path, row(FAR).collect::<Vec<_>>());
        let between = find_path(
            &projection,
            query(VoxelCoord::new(0, 0, 0), VoxelCoord::new(FAR, 0, 0)),
        )
        .unwrap();
        assert_eq!(
            (between.outcome, between.visited, between.nearest),
            (NavPathOutcome::NoPath, 4, Some(VoxelCoord::new(3, 0, 0)))
        );
        // Growing by another far row is the projection built with it.
        projection.set_walkable_cells(row(-FAR).map(|cell| (cell, true)));
        assert_eq!(
            projection,
            NavProjection::from_walkable_cells(
                test_grid(),
                row(0).chain(row(FAR)).chain(row(-FAR))
            )
        );
        let grown = find_path(
            &projection,
            query(VoxelCoord::new(-FAR + 3, 0, 0), VoxelCoord::new(-FAR, 0, 0)),
        )
        .unwrap();
        assert_eq!(grown.path.len(), 4);
    }

    /// Diagonal steps over ground with holes, levels, closed and dear cells,
    /// against every way walked out: none leads over the corner of a missing
    /// or a closed cell, the weighted search finds the least cost with a
    /// diagonal's length in it, and cells are labelled together exactly where
    /// a way leads.
    #[test]
    fn diagonal_steps_keep_off_corners_and_cost_their_length() {
        const SIDE: i64 = 9;
        let policy = PlanarNavNeighborPolicy {
            max_step_cells: 1,
            diagonal: true,
            long_diagonals: true,
        };
        let mut apart = 0;
        for seed in 1..60_u64 {
            let drawn = |x: i64, z: i64, of: u64| {
                let mixed =
                    ((x * SIDE + z + 1) as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ seed << 32;
                (mixed ^ mixed >> 29).wrapping_mul(0xbf58_476d_1ce4_e5b9) >> 33 & 0xffff_ffff
                    ^ of.wrapping_mul(0x94d0_49bb)
            };
            let columns = || (0..SIDE).flat_map(|x| (0..SIDE).map(move |z| (x, z)));
            let cells: Vec<_> = columns()
                .filter(|&(x, z)| drawn(x, z, 1) % 3 != 0)
                .map(|(x, z)| VoxelCoord::new(x, (drawn(x, z, 2) % 5 / 2) as i64, z))
                .collect();
            let projection = NavProjection::from_walkable_cells(test_grid(), cells.clone());
            let overlay = NavTraversalOverlay::from_cells(cells.iter().map(|&coord| {
                let drawn = drawn(coord.x, coord.z, 3);
                NavTraversalCell {
                    coord,
                    allowed: drawn % 7 != 0,
                    cost: 10 + drawn % 50,
                }
            }))
            .unwrap();
            let steps = |from: VoxelCoord, overlay: &NavTraversalOverlay| -> Vec<VoxelCoord> {
                let level = |a: VoxelCoord, b: VoxelCoord| (a.y - b.y).abs() <= 1;
                let open = |x, z| {
                    let cell = cells
                        .iter()
                        .copied()
                        .find(|cell| (cell.x, cell.z) == (x, z));
                    cell.filter(|&cell| overlay.is_allowed(cell))
                };
                let around = (-1..=1).flat_map(|dx| (-1..=1).map(move |dz| (dx, dz)));
                around
                    .filter(|&step| step != (0, 0))
                    .filter_map(|(dx, dz)| {
                        let to = open(from.x + dx, from.z + dz)?;
                        let beside = [(from.x + dx, from.z), (from.x, from.z + dz)];
                        let clear = beside.iter().all(|&(x, z)| {
                            open(x, z)
                                .is_some_and(|beside| level(from, beside) && level(beside, to))
                        });
                        (level(from, to) && (dx == 0 || dz == 0 || clear)).then_some(to)
                    })
                    .collect()
            };
            let reach = |start: VoxelCoord, overlay: &NavTraversalOverlay| {
                let mut least = BTreeMap::from([(start, 0_u64)]);
                let mut open = vec![start];
                while let Some(from) = open.pop() {
                    for to in steps(from, overlay) {
                        let entered = overlay.cost_for(to);
                        let diagonal = from.x != to.x && from.z != to.z;
                        let longer = if diagonal { entered * 41 / 100 } else { 0 };
                        let cost = least[&from] + entered + longer;
                        if least.get(&to).is_none_or(|&least| cost < least) {
                            least.insert(to, cost);
                            open.push(to);
                        }
                    }
                }
                least
            };
            let components = NavComponents::label_neighbours(&projection, policy);
            let links = NavLinks {
                edges: None,
                components: Some(&components),
            };
            let start = *cells
                .iter()
                .find(|&&cell| overlay.is_allowed(cell))
                .unwrap();
            let (least, joined) = (
                reach(start, &overlay),
                reach(start, &NavTraversalOverlay::empty()),
            );
            for &goal in cells.iter().filter(|&&cell| overlay.is_allowed(cell)) {
                let query = NavPathQuery {
                    start,
                    goal,
                    max_visited: 1_000,
                };
                let found =
                    find_weighted_path(&projection, &overlay, links, query, policy).unwrap();
                match least.get(&goal) {
                    Some(&cost) => {
                        assert_eq!(found.outcome, WeightedNavPathOutcome::Reached);
                        assert_eq!(found.total_cost, cost, "{seed}: {start:?} to {goal:?}");
                        for pair in found.path.windows(2) {
                            assert!(steps(pair[0], &overlay).contains(&pair[1]));
                        }
                    }
                    None => assert_eq!(found.outcome, WeightedNavPathOutcome::NoPath),
                }
                let is_apart = components.apart(&projection, None, query).is_some();
                assert_eq!(is_apart, !joined.contains_key(&goal), "{seed}: {goal:?}");
                if is_apart {
                    apart += 1;
                    assert_eq!(found.visited, 0);
                }
            }
        }
        assert!(apart > 100, "{apart} goals lay apart");
    }

    /// An admitted edge across a gap is a neighbour too, and its extra cost
    /// sends the weighted search the long way round when that is cheaper.
    #[test]
    fn far_admitted_edges_are_neighbours_with_their_extra_cost() {
        let (start, goal) = (VoxelCoord::new(0, 0, 0), VoxelCoord::new(4, 0, 0));
        // Two islands joined only by the gap edge, and a detour row.
        let detour: Vec<_> = (0..5).map(|x| VoxelCoord::new(x, 0, 1)).collect();
        let cells = [start, goal].into_iter().chain(detour.iter().copied());
        let projection = NavProjection::from_walkable_cells(test_grid(), cells);
        let policy = PlanarNavNeighborPolicy {
            max_step_cells: 0,
            diagonal: false,
            long_diagonals: false,
        };
        let neighbours = |coord: VoxelCoord| {
            [(1, 0), (-1, 0), (0, 1), (0, -1)]
                .map(|(dx, dz)| VoxelCoord::new(coord.x + dx, coord.y, coord.z + dz))
        };
        let mut edges = NavEdgeAdmission::from_allowed_edges(
            [start, goal]
                .into_iter()
                .chain(detour.iter().copied())
                .flat_map(|from| neighbours(from).map(move |to| (from, to))),
        );
        let without_gap = edges.admission_hash();
        edges.set_allowed(start, goal, true);
        assert_ne!(edges.admission_hash(), without_gap);
        let query = NavPathQuery {
            start,
            goal,
            max_visited: 64,
        };
        let path = find_path_with_edge_admission(&projection, &edges, None, query, policy).unwrap();
        assert_eq!(path.path, vec![start, goal]);

        let overlay = NavTraversalOverlay::empty();
        let weighted = |edges: &NavEdgeAdmission| {
            find_weighted_path(&projection, &overlay, links(edges, None), query, policy).unwrap()
        };
        assert_eq!(weighted(&edges).path, vec![start, goal]);
        edges.set_cost(start, goal, 10);
        let around = weighted(&edges);
        assert_eq!(around.path.len(), 7, "{:?}", around.path);
        // Withdrawing the edge drops its cost and restores the hash.
        edges.set_allowed(start, goal, false);
        assert_eq!(edges.admission_hash(), without_gap);
    }

    /// Edges and cells moved together are those admitted where they land, and
    /// the components are what following every edge joins, before and after.
    #[test]
    fn a_moved_grid_is_the_grid_laid_where_it_lands() {
        let mut state = 7u64;
        let mut random = |below: i64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            ((state >> 33) % below as u64) as i64
        };
        for round in 0..40 {
            // Some lie too far apart for a box of columns.
            let far = if round % 4 == 3 { 100_000 } else { 1 };
            let cells: Vec<_> = (0..120)
                .map(|_| VoxelCoord::new(random(14) * far, random(4), random(14)))
                .collect();
            let edges: Vec<_> = (0..260)
                .map(|_| {
                    let from = cells[random(120) as usize];
                    let near = |to: &VoxelCoord| {
                        from.x.abs_diff(to.x) <= 2 && from.z.abs_diff(to.z) <= 2 && *to != from
                    };
                    let around: Vec<_> = cells.iter().copied().filter(near).collect();
                    let to = around.get(random(around.len().max(1) as i64) as usize);
                    (from, to.copied().unwrap_or(from))
                })
                .collect();
            let by = VoxelCoord::new(random(500) - 250, random(9) - 4, random(500) - 250);
            let lay = |by: VoxelCoord| {
                let place = |cell: &VoxelCoord| moved(*cell, by);
                let projection =
                    NavProjection::from_walkable_cells(test_grid(), cells.iter().map(place));
                let ends = edges.iter().map(|(from, to)| (place(from), place(to)));
                let mut admission = NavEdgeAdmission::from_allowed_edges(ends);
                for (cost, (from, to)) in edges.iter().step_by(9).enumerate() {
                    admission.set_cost(place(from), place(to), cost as u64);
                }
                (projection, admission)
            };
            let policy = PlanarNavNeighborPolicy {
                max_step_cells: (round % 3) as u8,
                diagonal: round % 2 == 0,
                long_diagonals: false,
            };
            let (mut projection, mut admission) = lay(VoxelCoord::new(0, 0, 0));
            let mut components = NavComponents::label(&projection, &admission, policy);
            projection.translate(by);
            admission.translate(by);
            components.translated(&projection, &admission);

            let (at_once, admitted) = lay(by);
            assert_eq!(projection, at_once);
            assert_eq!(admission.admission_hash(), admitted.admission_hash());
            assert_eq!(admission.reaches, admitted.reaches);
            let mut joined: BTreeMap<_, _> = projection.walkable_cells().map(|c| (c, c)).collect();
            for cell in projection.walkable_cells() {
                let targets: BTreeSet<_> = admission.from(cell).collect();
                assert_eq!(targets, admitted.from(cell).collect());
                for to in targets {
                    let cost = admission.extra_cost(cell, to);
                    assert_eq!(cost, admitted.extra_cost(cell, to));
                    let across = (cell.x.abs_diff(to.x), cell.z.abs_diff(to.z));
                    let steps = cell.y.abs_diff(to.y) <= u64::from(policy.max_step_cells)
                        && (across.0 + across.1 == 1 || policy.diagonal && across == (1, 1));
                    if steps || is_far(cell, to) {
                        let (a, b) = (joined[&cell], joined[&to]);
                        joined
                            .values_mut()
                            .filter(|c| **c == a)
                            .for_each(|c| *c = b);
                    }
                }
            }
            let named: BTreeSet<_> = projection
                .walkable
                .held()
                .map(|(position, cell)| (components.labels[position], joined[&cell]))
                .collect();
            assert_eq!(named.len(), components.len());
            assert_eq!(
                joined.values().collect::<BTreeSet<_>>().len(),
                components.len()
            );
        }
    }

    /// Over many changes in turn, small ones and larger, of cells and of
    /// edges, the components followed are those labelled anew: the same cells
    /// share one, there are as many, and each lists its cells.
    #[test]
    fn components_that_follow_a_change_are_those_labelled_anew() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = move |below: i64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            ((state >> 33) % below as u64) as i64
        };
        const WIDE: i64 = 40;
        let (mut followed, mut split, mut merged) = (0, 0, 0);
        for round in 0..24 {
            let policy = PlanarNavNeighborPolicy {
                max_step_cells: 1 + (round % 2) as u8,
                diagonal: round % 3 == 0,
                long_diagonals: false,
            };
            // How many of a hundred cells are there, and edges between them.
            let (cells, open) = [(100, 97), (80, 90), (62, 95), (95, 60)][round % 4];
            let reach = if round % 5 == 0 { 3 } else { 1 };
            let target = |random: &mut dyn FnMut(i64) -> i64, from: VoxelCoord| {
                let far = if random(12) == 0 { reach } else { 1 };
                let (dx, dz) = planar_nav_offsets(true)[random(8) as usize];
                VoxelCoord::new(from.x + dx * far, from.y + random(3) - 1, from.z + dz * far)
            };
            let level = |x: i64, z: i64| (x * 3 + z) / 17;
            let mut held = BTreeSet::new();
            for (x, z) in (0..WIDE).flat_map(|x| (0..WIDE).map(move |z| (x, z))) {
                for y in [level(x, z), level(x, z) + 4] {
                    if random(100) < if y < 4 { cells } else { 30 } {
                        held.insert(VoxelCoord::new(x, y, z));
                    }
                }
            }
            let mut projection =
                NavProjection::from_walkable_cells(test_grid(), held.iter().copied());
            let every = |random: &mut dyn FnMut(i64) -> i64, from: VoxelCoord| {
                let mut targets: Vec<_> = planar_nav_offsets(true)
                    .iter()
                    .filter(|_| random(100) < open)
                    .flat_map(|&(dx, dz)| {
                        (-1..2)
                            .map(move |up| VoxelCoord::new(from.x + dx, from.y + up, from.z + dz))
                    })
                    .collect();
                if random(4) == 0 {
                    targets.push(target(random, from));
                }
                targets
            };
            let mut edges = NavEdgeAdmission::from_allowed_edges(held.iter().flat_map(|&from| {
                let targets = every(&mut random, from);
                let targets = targets.into_iter().filter(|to| held.contains(to));
                targets.map(|to| (from, to)).collect::<Vec<_>>()
            }));
            let mut components = NavComponents::label(&projection, &edges, policy);
            for step in 0..80 {
                // A wall across, a block, or a cell, put up or taken away,
                // and at times another somewhere else.
                let sites: Vec<_> = (0..1 + step % 3 / 2)
                    .map(|site| {
                        let size = [(1, 1), (WIDE, 1), (3, 5), (1, WIDE), (2, 2)];
                        let (wide, deep) = size[(step + site) % 5];
                        (random(WIDE), random(WIDE), wide, deep, random(100) < 50)
                    })
                    .collect();
                let within = |by: i64, (x, z): (i64, i64)| {
                    let mut at = sites.iter().filter(move |&&(from, along, wide, deep, _)| {
                        (from - by..from + wide + by).contains(&x)
                            && (along - by..along + deep + by).contains(&z)
                    });
                    at.next().map(|&(.., there)| there)
                };
                let columns: Vec<_> = (-reach..WIDE + reach)
                    .flat_map(|x| (-reach..WIDE + reach).map(move |z| (x, z)))
                    .filter(|&column| within(reach, column).is_some())
                    .collect();
                let before = components.len();
                let changing = components.changing(&projection, &edges, &columns);
                let mut changes = Vec::new();
                for &(x, z) in &columns {
                    let inside = (0..WIDE).contains(&x) && (0..WIDE).contains(&z);
                    if let Some(there) = within(0, (x, z)).filter(|_| inside && random(10) > 0) {
                        changes.push((VoxelCoord::new(x, level(x, z), z), there));
                    }
                }
                let was: Vec<_> = held
                    .iter()
                    .copied()
                    .filter(|cell| columns.binary_search(&(cell.x, cell.z)).is_ok())
                    .collect();
                for (cell, there) in &changes {
                    if *there {
                        held.insert(*cell);
                    } else {
                        held.remove(cell);
                    }
                }
                projection.set_walkable_cells(changes);
                let withdrawn: Vec<_> = was
                    .iter()
                    .flat_map(|&from| edges.from(from).map(move |to| (from, to, false)))
                    .collect();
                edges.set_allowed_edges(withdrawn);
                let from: Vec<_> = held
                    .iter()
                    .copied()
                    .filter(|cell| columns.binary_search(&(cell.x, cell.z)).is_ok())
                    .collect();
                let admitted: Vec<_> = from
                    .into_iter()
                    .flat_map(|from| {
                        let targets = every(&mut random, from);
                        targets.into_iter().map(move |to| (from, to, true))
                    })
                    .filter(|(_, to, _)| held.contains(to))
                    .collect();
                edges.set_allowed_edges(admitted);
                let others = edges.others.iter();
                let others: BTreeSet<_> = others
                    .flat_map(|(&from, targets)| targets.iter().map(move |&to| (to, from)))
                    .collect();
                assert_eq!(edges.others_to, others, "round {round}, step {step}");

                components = if changing.layouts == projection.walkable.layouts() {
                    let taken = TakenEdges::new(&projection, &edges, policy);
                    let mut found = changing.follow(taken, usize::MAX).unwrap();
                    found.translated(&projection, &edges);
                    followed += 1;
                    split += usize::from(found.len() > before);
                    merged += usize::from(found.len() < before);
                    found
                } else {
                    changing.changed(&projection, &edges, policy)
                };
                let anew = NavComponents::label(&projection, &edges, policy);
                let table = &projection.walkable;
                let pairs: BTreeSet<_> = table
                    .held()
                    .map(|(at, _)| (components.labels[at], anew.labels[at]))
                    .collect();
                assert_eq!(components.len(), anew.len(), "round {round}, step {step}");
                assert_eq!(pairs.len(), anew.len(), "round {round}, step {step}");
                let listed: usize = components.members.iter().map(Vec::len).sum();
                assert_eq!(listed, table.len());
                for (label, members) in components.members.iter().enumerate() {
                    for (place, &at) in members.iter().enumerate() {
                        assert_eq!(components.labels[at as usize] as usize, label);
                        assert_eq!(components.places[at as usize] as usize, place);
                    }
                }
            }
        }
        assert!(
            followed > 1_500 && split > 300 && merged > 300,
            "{followed} {split} {merged}"
        );
    }

    /// The columns of a box come in order with what they hold, whether the
    /// table keeps a box of columns or only the occupied ones.
    #[test]
    fn a_box_of_columns_gives_the_cells_in_it() {
        for far in [1, 1_000_000] {
            let cell = |i: i64| VoxelCoord::new((i * 37 % 23 - 9) * far, i % 5, i * 91 % 19 - 6);
            let entries: BTreeMap<_, _> = (0..150).map(|i| (cell(i), i)).collect();
            let table = ColumnTable::new(entries.iter().map(|(&cell, &i)| (cell, i)));
            for (low, high) in [
                ((-3 * far, -2), (6 * far, 5)),
                ((-900 * far, -900), (900 * far, 900)),
                ((i64::MIN, i64::MIN), (i64::MAX, i64::MAX)),
                ((4 * far, 3), (4 * far, 3)),
                ((5 * far, 3), (4 * far, 3)),
                ((800 * far, 0), (900 * far, 3)),
            ] {
                let mut expected: Vec<_> = entries
                    .iter()
                    .filter(|(cell, _)| {
                        (low.0..=high.0).contains(&cell.x) && (low.1..=high.1).contains(&cell.z)
                    })
                    .map(|(&cell, &i)| (cell, i))
                    .collect();
                expected.sort_by_key(|(cell, _)| (cell.x, cell.z, cell.y));
                let found: Vec<_> = table
                    .columns_in(low, high)
                    .flat_map(|(cells, values)| cells.iter().copied().zip(values.iter().copied()))
                    .collect();
                assert_eq!(found, expected);
            }
        }
    }

    /// A row of cells with every step between neighbours admitted both ways.
    fn admitted_row(cells: &[VoxelCoord]) -> impl Iterator<Item = (VoxelCoord, VoxelCoord)> + '_ {
        cells
            .windows(2)
            .flat_map(|pair| [(pair[0], pair[1]), (pair[1], pair[0])])
    }

    #[test]
    fn components_answer_a_disconnected_goal_without_a_search() {
        let near: Vec<_> = (0..4).map(|x| VoxelCoord::new(x, 0, 0)).collect();
        let far: Vec<_> = (0..4).map(|x| VoxelCoord::new(x, 0, 2)).collect();
        let projection =
            NavProjection::from_walkable_cells(test_grid(), near.iter().chain(&far).copied());
        let edges =
            NavEdgeAdmission::from_allowed_edges(admitted_row(&near).chain(admitted_row(&far)));
        let policy = PlanarNavNeighborPolicy {
            max_step_cells: 1,
            diagonal: true,
            long_diagonals: false,
        };
        let components = NavComponents::label(&projection, &edges, policy);
        assert_eq!(components.len(), 2);
        let overlay = NavTraversalOverlay::empty();
        let query = NavPathQuery {
            start: near[0],
            goal: far[3],
            max_visited: 64,
        };
        let searched =
            find_path_with_edge_admission(&projection, &edges, None, query, policy).unwrap();
        let labelled =
            find_path_with_edge_admission(&projection, &edges, Some(&components), query, policy)
                .unwrap();
        assert_eq!(searched.outcome, NavPathOutcome::NoPath);
        assert_eq!(searched.visited, 4);
        assert_eq!(labelled.outcome, NavPathOutcome::NoPath);
        assert_eq!(labelled.visited, 0);
        assert_eq!(labelled.nearest, searched.nearest);
        assert_eq!(labelled.nearest, Some(near[3]));
        let stepped = find_open_path(
            &projection,
            &overlay,
            links(&edges, Some(&components)),
            query,
            policy,
        )
        .unwrap();
        assert_eq!(stepped, labelled);
        let weighted = find_weighted_path(
            &projection,
            &overlay,
            links(&edges, Some(&components)),
            query,
            policy,
        )
        .unwrap();
        assert_eq!(weighted.outcome, WeightedNavPathOutcome::NoPath);
        assert_eq!(weighted.visited, 0);
        // Within a component the search runs as before.
        let within = NavPathQuery {
            goal: near[3],
            ..query
        };
        assert_eq!(
            find_path_with_edge_admission(&projection, &edges, Some(&components), within, policy),
            find_path_with_edge_admission(&projection, &edges, None, within, policy)
        );
    }

    /// Closed cells take no part in the labels, so past them the nearest cell
    /// is searched for: the labels' own if the start can get to it, else the
    /// one it can get to nearest the goal, as a search without labels says.
    #[test]
    fn closed_cells_leave_the_nearest_cell_one_the_start_can_get_to() {
        // A row with a way round from 3 to 6, and the goal beyond its end.
        let row: Vec<_> = (0..8).map(|x| VoxelCoord::new(x, 0, 0)).collect();
        let round: Vec<_> = [(3, 0), (3, 1), (4, 1), (5, 1), (6, 1), (6, 0)]
            .map(|(x, z)| VoxelCoord::new(x, 0, z))
            .to_vec();
        let goal = VoxelCoord::new(20, 0, 0);
        let projection = NavProjection::from_walkable_cells(
            test_grid(),
            row.iter().chain(&round).copied().chain([goal]),
        );
        let edges =
            NavEdgeAdmission::from_allowed_edges(admitted_row(&row).chain(admitted_row(&round)));
        let policy = PlanarNavNeighborPolicy {
            max_step_cells: 1,
            diagonal: false,
            long_diagonals: false,
        };
        let components = NavComponents::label(&projection, &edges, policy);
        let query = NavPathQuery {
            start: row[0],
            goal,
            max_visited: 64,
        };
        let ask = |closed: &[(i64, i64)], labels, max_visited| {
            let closed = closed.iter().map(|&(x, z)| NavTraversalCell {
                coord: VoxelCoord::new(x, 0, z),
                allowed: false,
                cost: 1,
            });
            find_open_path(
                &projection,
                &NavTraversalOverlay::from_cells(closed).unwrap(),
                links(&edges, labels),
                NavPathQuery {
                    max_visited,
                    ..query
                },
                policy,
            )
            .unwrap()
        };
        for (closed, end, searches) in [
            (&[][..], (7, 0), false),
            // The way round is open.
            (&[(4, 0)], (7, 0), true),
            // The row's end itself is closed.
            (&[(7, 0)], (6, 0), true),
            // Cut off, and no nearer than the far side of the start's part.
            (&[(4, 0), (5, 1)], (4, 1), true),
            (&[(2, 0)], (1, 0), true),
            (&[(1, 0)], (0, 0), true),
        ] {
            let labelled = ask(closed, Some(&components), 64);
            assert_eq!(labelled.outcome, NavPathOutcome::NoPath);
            assert_eq!(
                labelled.nearest,
                Some(VoxelCoord::new(end.0, 0, end.1)),
                "{closed:?}"
            );
            assert_eq!(labelled.visited > 0, searches, "{closed:?}");
            assert_eq!(labelled.nearest, ask(closed, None, 64).nearest);
        }
        // Out of budget, it is still a cell the start gets to.
        let short = ask(&[(4, 0)], Some(&components), 2);
        assert_eq!((short.visited, short.nearest), (2, Some(row[2])));
    }

    /// Labels join the cells of a one-way edge, and take no account of a
    /// traversal overlay: both leave the answer to the search.
    #[test]
    fn one_way_edges_and_overlays_leave_the_search_to_run() {
        let cells: Vec<_> = (0..3).map(|x| VoxelCoord::new(x, 0, 0)).collect();
        let projection = NavProjection::from_walkable_cells(test_grid(), cells.iter().copied());
        // The last step is a drop: admitted one way only.
        let edges = NavEdgeAdmission::from_allowed_edges(
            admitted_row(&cells[..2]).chain([(cells[1], cells[2])]),
        );
        let policy = PlanarNavNeighborPolicy {
            max_step_cells: 1,
            diagonal: false,
            long_diagonals: false,
        };
        let components = NavComponents::label(&projection, &edges, policy);
        assert_eq!(components.len(), 1);
        let back = find_path_with_edge_admission(
            &projection,
            &edges,
            Some(&components),
            NavPathQuery {
                start: cells[2],
                goal: cells[0],
                max_visited: 64,
            },
            policy,
        )
        .unwrap();
        assert_eq!(back.outcome, NavPathOutcome::NoPath);
        assert_eq!(back.visited, 1);
        assert_eq!(back.nearest, Some(cells[2]));
        let overlay = NavTraversalOverlay::from_cells([NavTraversalCell {
            coord: cells[1],
            allowed: false,
            cost: 1,
        }])
        .unwrap();
        let blocked = find_open_path(
            &projection,
            &overlay,
            links(&edges, Some(&components)),
            NavPathQuery {
                start: cells[0],
                goal: cells[2],
                max_visited: 64,
            },
            policy,
        )
        .unwrap();
        assert_eq!(blocked.outcome, NavPathOutcome::NoPath);
        assert_eq!(blocked.visited, 1);
    }

    #[test]
    fn weighted_overlay_prefers_a_longer_lower_cost_route() {
        let start = VoxelCoord::new(0, 0, 0);
        let goal = VoxelCoord::new(4, 0, 0);
        let direct = [
            start,
            VoxelCoord::new(1, 0, 0),
            VoxelCoord::new(2, 0, 0),
            VoxelCoord::new(3, 0, 0),
            goal,
        ];
        let detour = [
            VoxelCoord::new(0, 0, 1),
            VoxelCoord::new(1, 0, 1),
            VoxelCoord::new(2, 0, 1),
            VoxelCoord::new(3, 0, 1),
            VoxelCoord::new(4, 0, 1),
        ];
        let projection =
            NavProjection::from_walkable_cells(test_grid(), direct.into_iter().chain(detour));
        let overlay = NavTraversalOverlay::from_cells([
            NavTraversalCell {
                coord: direct[1],
                allowed: true,
                cost: 10,
            },
            NavTraversalCell {
                coord: direct[2],
                allowed: true,
                cost: 10,
            },
            NavTraversalCell {
                coord: direct[3],
                allowed: true,
                cost: 10,
            },
        ])
        .expect("overlay");

        let readout = find_weighted_path(
            &projection,
            &overlay,
            NavLinks::default(),
            NavPathQuery {
                start,
                goal,
                max_visited: 32,
            },
            PlanarNavNeighborPolicy::default(),
        )
        .expect("weighted path");

        assert_eq!(readout.outcome, WeightedNavPathOutcome::Reached);
        assert_eq!(
            readout.path,
            vec![start, detour[0], detour[1], detour[2], detour[3], detour[4], goal]
        );
        assert_eq!(readout.total_cost, 6);
    }

    #[test]
    fn weighted_overlay_blocks_cells_and_reports_no_path() {
        let start = VoxelCoord::new(0, 0, 0);
        let goal = VoxelCoord::new(2, 0, 0);
        let alternate = [
            VoxelCoord::new(0, 0, 1),
            VoxelCoord::new(1, 0, 1),
            VoxelCoord::new(2, 0, 1),
        ];
        let direct = [start, VoxelCoord::new(1, 0, 0), goal];
        let projection =
            NavProjection::from_walkable_cells(test_grid(), direct.into_iter().chain(alternate));

        let fallback = NavTraversalOverlay::from_cells([NavTraversalCell {
            coord: direct[1],
            allowed: false,
            cost: 1,
        }])
        .expect("fallback overlay");
        let fallback_readout = find_weighted_path(
            &projection,
            &fallback,
            NavLinks::default(),
            NavPathQuery {
                start,
                goal,
                max_visited: 16,
            },
            PlanarNavNeighborPolicy::default(),
        )
        .expect("fallback path");
        assert_eq!(fallback_readout.outcome, WeightedNavPathOutcome::Reached);
        assert_eq!(
            fallback_readout.path,
            vec![start, alternate[0], alternate[1], alternate[2], goal]
        );

        let no_path = NavTraversalOverlay::from_cells([
            NavTraversalCell {
                coord: direct[1],
                allowed: false,
                cost: 1,
            },
            NavTraversalCell {
                coord: alternate[1],
                allowed: false,
                cost: 1,
            },
        ])
        .expect("no-path overlay");
        let no_path_readout = find_weighted_path(
            &projection,
            &no_path,
            NavLinks::default(),
            NavPathQuery {
                start,
                goal,
                max_visited: 16,
            },
            PlanarNavNeighborPolicy::default(),
        )
        .expect("no-path readout");
        assert_eq!(no_path_readout.outcome, WeightedNavPathOutcome::NoPath);
        assert!(no_path_readout.path.is_empty());
    }

    #[test]
    fn traversal_overlay_is_canonical_last_wins_and_rejects_invalid_records() {
        let cells = [
            VoxelCoord::new(0, 0, 0),
            VoxelCoord::new(1, 0, 0),
            VoxelCoord::new(2, 0, 0),
        ];
        let projection = NavProjection::from_walkable_cells(test_grid(), cells);
        let records = [
            NavTraversalCell {
                coord: cells[1],
                allowed: false,
                cost: 7,
            },
            NavTraversalCell {
                coord: cells[2],
                allowed: true,
                cost: 3,
            },
        ];
        let forward = NavTraversalOverlay::from_cells(records).expect("forward");
        let reverse = NavTraversalOverlay::from_cells(records.into_iter().rev()).expect("reverse");
        assert_eq!(forward, reverse);
        assert_eq!(forward.len(), 2);

        assert_eq!(
            NavTraversalOverlay::from_cells([NavTraversalCell {
                coord: cells[1],
                allowed: true,
                cost: 0,
            }],),
            Err(NavTraversalOverlayError::ZeroCost { coord: cells[1] })
        );
        let repeated = NavTraversalOverlay::from_cells([
            NavTraversalCell {
                coord: cells[1],
                allowed: true,
                cost: 1,
            },
            NavTraversalCell {
                coord: cells[1],
                allowed: false,
                cost: 1,
            },
        ])
        .expect("a repeated coordinate keeps its last record");
        assert_eq!(repeated.len(), 1);
        assert!(!repeated.is_allowed(cells[1]));
        assert_eq!(
            repeated,
            NavTraversalOverlay::from_cells([NavTraversalCell {
                coord: cells[1],
                allowed: false,
                cost: 1,
            }],)
            .unwrap()
        );
        // A rule for a cell the projection does not walk is kept but never
        // read: search enters only walkable cells.
        let outside = VoxelCoord::new(1, 0, 1);
        let unwalked = NavTraversalOverlay::from_cells([NavTraversalCell {
            coord: outside,
            allowed: false,
            cost: 9,
        }])
        .expect("a rule for an unwalkable cell is admitted");
        assert_eq!(unwalked.len(), 1);
        let query = NavPathQuery {
            start: cells[0],
            goal: cells[2],
            max_visited: 16,
        };
        let policy = PlanarNavNeighborPolicy {
            diagonal: true,
            long_diagonals: false,
            ..PlanarNavNeighborPolicy::default()
        };
        let plain = find_weighted_path(
            &projection,
            &NavTraversalOverlay::empty(),
            NavLinks::default(),
            query,
            policy,
        )
        .expect("plain path");
        let ruled = find_weighted_path(&projection, &unwalked, NavLinks::default(), query, policy)
            .expect("path beside an unwalkable rule");
        assert_eq!(ruled.outcome, WeightedNavPathOutcome::Reached);
        assert_eq!(
            (ruled.path, ruled.total_cost, ruled.visited),
            (plain.path, plain.total_cost, plain.visited)
        );

        // The product decides how many cells it rules; 70,000 records simply work.
        let large_cells = (0..70_000)
            .map(|x| VoxelCoord::new(x, 1, 0))
            .collect::<Vec<_>>();
        let large = NavTraversalOverlay::from_cells(large_cells.iter().copied().map(|coord| {
            NavTraversalCell {
                coord,
                allowed: coord.x != 50_000,
                cost: 2,
            }
        }))
        .expect("large overlay");
        assert_eq!(large.len(), 70_000);
        assert!(!large.is_allowed(VoxelCoord::new(50_000, 1, 0)));
        assert_eq!(large.cost_for(VoxelCoord::new(69_999, 1, 0)), 2);
    }

    #[test]
    fn weighted_search_reports_budget_and_checked_cost_overflow() {
        let cells = [
            VoxelCoord::new(0, 0, 0),
            VoxelCoord::new(1, 0, 0),
            VoxelCoord::new(2, 0, 0),
        ];
        let projection = NavProjection::from_walkable_cells(test_grid(), cells);
        let empty = NavTraversalOverlay::empty();
        let budget = find_weighted_path(
            &projection,
            &empty,
            NavLinks::default(),
            NavPathQuery {
                start: cells[0],
                goal: cells[2],
                max_visited: 1,
            },
            PlanarNavNeighborPolicy::default(),
        )
        .expect("budget readout");
        assert_eq!(budget.outcome, WeightedNavPathOutcome::BudgetExhausted);
        assert_eq!(budget.visited, 1);

        let overflow = NavTraversalOverlay::from_cells([
            NavTraversalCell {
                coord: cells[1],
                allowed: true,
                cost: u64::MAX,
            },
            NavTraversalCell {
                coord: cells[2],
                allowed: true,
                cost: 1,
            },
        ])
        .expect("overflow overlay");
        assert_eq!(
            find_weighted_path(
                &projection,
                &overflow,
                NavLinks::default(),
                NavPathQuery {
                    start: cells[0],
                    goal: cells[2],
                    max_visited: 8,
                },
                PlanarNavNeighborPolicy::default()
            ),
            Err(WeightedNavPathError::CostOverflow)
        );
    }

    fn tunnel_nav_endpoints() -> (VoxelCoord, VoxelCoord) {
        (VoxelCoord::new(4, 1, 8), VoxelCoord::new(2, 1, 2))
    }

    fn links<'a>(
        edges: &'a NavEdgeAdmission,
        components: Option<&'a NavComponents>,
    ) -> NavLinks<'a> {
        NavLinks {
            edges: Some(edges),
            components,
        }
    }

    fn test_grid() -> VoxelGridSpec {
        VoxelGridSpec::new(GridId::new(99), 1.0, ChunkDims::cubic(8).unwrap()).unwrap()
    }

    fn solid_test_world() -> VoxelWorld {
        let grid = test_grid();
        let mut world = VoxelWorld::new(grid);
        world.insert(
            ChunkCoord::ORIGIN,
            VoxelChunk::filled(grid.id(), grid.chunk_dims(), VoxelValue::solid_raw(1)),
        );
        world
    }

    fn set_test_voxel(world: &mut VoxelWorld, coord: VoxelCoord, value: VoxelValue) {
        let grid = world.grid();
        let (chunk, local) = grid.voxel_to_chunk_local(coord);
        world
            .get_mut(chunk)
            .expect("resident test chunk")
            .set(LocalVoxelCoord::new(local.x, local.y, local.z), value)
            .expect("local coordinate in bounds");
    }

    fn carve_empty(world: &mut VoxelWorld, coord: VoxelCoord) {
        set_test_voxel(world, coord, VoxelValue::EMPTY);
    }

    fn volumetric_query(
        start: VoxelCoord,
        goal: VoxelCoord,
        max_visited: usize,
    ) -> VolumetricNavQuery {
        VolumetricNavQuery {
            start,
            goal,
            max_visited,
            config: VolumetricNavConfig::default(),
        }
    }

    #[test]
    fn generated_tunnel_has_reachable_player_path() {
        let projection = projection();
        let (start, goal) = tunnel_nav_endpoints();
        let readout = find_path(
            &projection,
            NavPathQuery {
                start,
                goal,
                max_visited: 128,
            },
        )
        .expect("path");
        assert_eq!(readout.outcome, NavPathOutcome::Reached);
        assert_eq!(readout.path.first(), Some(&start));
        assert_eq!(readout.path.last(), Some(&goal));
    }

    #[test]
    fn blocked_tunnel_reports_no_path() {
        let mut projection = projection();
        let (start, goal) = tunnel_nav_endpoints();
        for x in 1..=5 {
            projection = projection.without_walkable(VoxelCoord::new(x, 1, 4));
        }
        let readout = find_path(
            &projection,
            NavPathQuery {
                start,
                goal,
                max_visited: 128,
            },
        )
        .expect("no path readout");
        assert_eq!(readout.outcome, NavPathOutcome::NoPath);
        assert_eq!(readout.visited, 25);
        assert!(readout.path.is_empty());
    }

    #[test]
    fn invalid_query_rejects_unwalkable_start() {
        let projection = projection();
        let (_, goal) = tunnel_nav_endpoints();
        assert_eq!(
            find_path(
                &projection,
                NavPathQuery {
                    start: VoxelCoord::new(0, 1, 0),
                    goal,
                    max_visited: 128,
                },
            ),
            Err(NavError::StartNotWalkable {
                start: VoxelCoord::new(0, 1, 0)
            })
        );
    }

    #[test]
    fn a_path_leaves_the_tunnel_by_its_cells() {
        let projection = projection();
        let (start, goal) = tunnel_nav_endpoints();
        let readout = find_path(
            &projection,
            NavPathQuery {
                start,
                goal,
                max_visited: 128,
            },
        )
        .expect("path");
        assert_eq!(readout.outcome, NavPathOutcome::Reached);
        assert_eq!(readout.visited, 9);
        assert_eq!(
            readout.path,
            [
                (4, 8),
                (3, 8),
                (2, 8),
                (2, 7),
                (2, 6),
                (2, 5),
                (2, 4),
                (2, 3),
                (2, 2)
            ]
            .map(|(x, z)| VoxelCoord::new(x, 1, z))
        );
    }

    #[test]
    fn volumetric_path_reaches_vertical_connected_space() {
        let mut world = solid_test_world();
        let vertical_path = [
            VoxelCoord::new(1, 1, 1),
            VoxelCoord::new(1, 2, 1),
            VoxelCoord::new(1, 3, 1),
            VoxelCoord::new(1, 4, 1),
        ];
        for coord in vertical_path {
            carve_empty(&mut world, coord);
        }

        let readout = find_volumetric_path(
            &world,
            volumetric_query(vertical_path[0], vertical_path[3], 16),
        )
        .expect("vertical volumetric path");

        assert_eq!(readout.mode, NavQueryMode::Volumetric3d);
        assert_eq!(readout.outcome, VolumetricNavOutcome::Reached);
        assert_eq!(readout.path, vertical_path);
        assert_eq!(readout.path_len, 4);
        assert_eq!(readout.visited, 4);
    }

    #[test]
    fn volumetric_path_reports_unreachable_separated_volumes() {
        let mut world = solid_test_world();
        let start = VoxelCoord::new(1, 1, 1);
        let goal = VoxelCoord::new(3, 1, 1);
        carve_empty(&mut world, start);
        carve_empty(&mut world, goal);

        let readout =
            find_volumetric_path(&world, volumetric_query(start, goal, 16)).expect("no path");

        assert_eq!(readout.outcome, VolumetricNavOutcome::NoPath);
        assert_eq!(readout.visited, 1);
        assert_eq!(readout.path_len, 0);
        assert!(readout.path.is_empty());
    }

    #[test]
    fn volumetric_path_reports_budget_exhaustion() {
        let mut world = solid_test_world();
        let line = [
            VoxelCoord::new(1, 1, 1),
            VoxelCoord::new(2, 1, 1),
            VoxelCoord::new(3, 1, 1),
            VoxelCoord::new(4, 1, 1),
            VoxelCoord::new(5, 1, 1),
        ];
        for coord in line {
            carve_empty(&mut world, coord);
        }

        let readout =
            find_volumetric_path(&world, volumetric_query(line[0], line[4], 3)).expect("budget");

        assert_eq!(readout.outcome, VolumetricNavOutcome::BudgetExhausted);
        assert_eq!(readout.visited, 3);
        assert_eq!(readout.path_len, 0);
        assert!(readout.path.is_empty());
    }

    #[test]
    fn volumetric_path_rejects_invalid_or_non_traversable_endpoints() {
        let mut world = solid_test_world();
        let start = VoxelCoord::new(1, 1, 1);
        let goal = VoxelCoord::new(2, 1, 1);
        carve_empty(&mut world, goal);

        assert_eq!(
            find_volumetric_path(&world, volumetric_query(start, goal, 16)),
            Err(VolumetricNavError::StartNotTraversable { start })
        );

        carve_empty(&mut world, start);
        set_test_voxel(&mut world, goal, VoxelValue::solid_raw(1));
        assert_eq!(
            find_volumetric_path(&world, volumetric_query(start, goal, 16)),
            Err(VolumetricNavError::GoalNotTraversable { goal })
        );

        assert_eq!(
            find_volumetric_path(
                &world,
                VolumetricNavQuery {
                    max_visited: 0,
                    ..volumetric_query(start, start, 16)
                },
            ),
            Err(VolumetricNavError::InvalidQueryBudget)
        );
        assert_eq!(
            find_volumetric_path(
                &world,
                VolumetricNavQuery {
                    config: VolumetricNavConfig {
                        agent_volume: VolumetricAgentVolume {
                            size_x: 1,
                            size_y: 0,
                            size_z: 1,
                        },
                        ..VolumetricNavConfig::default()
                    },
                    ..volumetric_query(start, start, 16)
                },
            ),
            Err(VolumetricNavError::InvalidAgentVolume)
        );
    }

    #[test]
    fn volumetric_agent_volume_requires_empty_occupied_cells() {
        let mut world = solid_test_world();
        let start = VoxelCoord::new(1, 1, 1);
        let goal = VoxelCoord::new(2, 1, 1);
        carve_empty(&mut world, start);
        carve_empty(&mut world, goal);
        carve_empty(&mut world, VoxelCoord::new(2, 2, 1));

        assert_eq!(
            find_volumetric_path(
                &world,
                VolumetricNavQuery {
                    config: VolumetricNavConfig {
                        agent_volume: VolumetricAgentVolume {
                            size_x: 1,
                            size_y: 2,
                            size_z: 1,
                        },
                        ..VolumetricNavConfig::default()
                    },
                    ..volumetric_query(start, goal, 16)
                },
            ),
            Err(VolumetricNavError::StartNotTraversable { start })
        );
    }

    #[test]
    fn volumetric_vertical_policy_can_disable_vertical_neighbors() {
        let mut world = solid_test_world();
        let start = VoxelCoord::new(1, 1, 1);
        let goal = VoxelCoord::new(1, 2, 1);
        carve_empty(&mut world, start);
        carve_empty(&mut world, goal);

        let readout = find_volumetric_path(
            &world,
            VolumetricNavQuery {
                config: VolumetricNavConfig {
                    vertical_policy: VolumetricVerticalPolicy::DisallowVertical,
                    ..VolumetricNavConfig::default()
                },
                ..volumetric_query(start, goal, 16)
            },
        )
        .expect("vertical disallowed");

        assert_eq!(readout.outcome, VolumetricNavOutcome::NoPath);
        assert_eq!(readout.visited, 1);
    }

    #[test]
    fn volumetric_path_output_is_deterministic() {
        let mut world = solid_test_world();
        let path = [
            VoxelCoord::new(1, 1, 1),
            VoxelCoord::new(2, 1, 1),
            VoxelCoord::new(3, 1, 1),
        ];
        for coord in path {
            carve_empty(&mut world, coord);
        }
        let query = volumetric_query(path[0], path[2], 16);
        let first = find_volumetric_path(&world, query).expect("first volumetric path");
        let second = find_volumetric_path(&world, query).expect("second volumetric path");

        assert_eq!(first, second);
        assert_eq!(first.outcome, VolumetricNavOutcome::Reached);
        assert_eq!(first.path, path);
    }

    #[test]
    fn weighted_volumetric_overlay_is_independent_of_surface_projection() {
        let mut world = solid_test_world();
        let path = [
            VoxelCoord::new(1, 1, 1),
            VoxelCoord::new(1, 2, 1),
            VoxelCoord::new(1, 3, 1),
        ];
        for coord in path {
            carve_empty(&mut world, coord);
        }

        let surface = build_nav_projection(&world, NavProjectionConfig::default())
            .expect("surface projection");
        assert!(surface.is_walkable(path[0]));
        assert!(!surface.is_walkable(path[1]));
        assert!(!surface.is_walkable(path[2]));

        let records = [
            VolumetricNavTraversalCell {
                coord: path[1],
                allowed: true,
                cost: 5,
            },
            VolumetricNavTraversalCell {
                coord: path[2],
                allowed: true,
                cost: 2,
            },
        ];
        let forward = VolumetricNavTraversalOverlay::from_cells(records);
        let reverse = VolumetricNavTraversalOverlay::from_cells(records.into_iter().rev());
        assert_eq!(forward, reverse);
        assert_eq!(forward.cost_for(path[0]), 1);
        assert!(forward.is_allowed(path[0]));

        let readout =
            find_weighted_volumetric_path(&world, &forward, volumetric_query(path[0], path[2], 16))
                .expect("weighted volumetric path");
        assert_eq!(readout.outcome, WeightedNavPathOutcome::Reached);
        assert_eq!(readout.path, path);
        assert_eq!(readout.total_cost, 7);
    }

    #[test]
    fn weighted_volumetric_overlay_blocks_and_keeps_last_record() {
        let mut world = solid_test_world();
        let start = VoxelCoord::new(1, 1, 1);
        let goal = VoxelCoord::new(1, 2, 1);
        carve_empty(&mut world, start);
        carve_empty(&mut world, goal);

        let blocked = VolumetricNavTraversalOverlay::from_cells([VolumetricNavTraversalCell {
            coord: goal,
            allowed: false,
            cost: 1,
        }]);
        assert_eq!(
            find_weighted_volumetric_path(&world, &blocked, volumetric_query(start, goal, 16)),
            Err(WeightedVolumetricNavPathError::GoalBlocked { goal })
        );

        let repeated = VolumetricNavTraversalOverlay::from_cells([
            VolumetricNavTraversalCell {
                coord: goal,
                allowed: true,
                cost: 1,
            },
            VolumetricNavTraversalCell {
                coord: goal,
                allowed: false,
                cost: 2,
            },
        ]);
        assert_eq!(repeated.len(), 1);
        assert_eq!(repeated.cost_for(goal), 2);
        assert_eq!(
            find_weighted_volumetric_path(&world, &repeated, volumetric_query(start, goal, 16)),
            Err(WeightedVolumetricNavPathError::GoalBlocked { goal })
        );
    }

    #[test]
    fn weighted_volumetric_zero_cost_cells_give_the_cheapest_route() {
        let mut world = solid_test_world();
        let start = VoxelCoord::new(1, 1, 1);
        let goal = VoxelCoord::new(3, 1, 1);
        let direct = VoxelCoord::new(2, 1, 1);
        let detour = [
            VoxelCoord::new(1, 1, 2),
            VoxelCoord::new(2, 1, 2),
            VoxelCoord::new(3, 1, 2),
        ];
        for coord in [start, direct, goal].into_iter().chain(detour) {
            carve_empty(&mut world, coord);
        }
        // The volumetric search has no distance estimate, so free cells are
        // ordinary weights: the longer free detour costs 1, the direct route 2.
        let overlay = VolumetricNavTraversalOverlay::from_cells(detour.map(|coord| {
            VolumetricNavTraversalCell {
                coord,
                allowed: true,
                cost: 0,
            }
        }));
        let readout =
            find_weighted_volumetric_path(&world, &overlay, volumetric_query(start, goal, 32))
                .expect("weighted volumetric path");
        assert_eq!(readout.outcome, WeightedNavPathOutcome::Reached);
        assert_eq!(readout.total_cost, 1);
        assert_eq!(
            readout.path,
            vec![start, detour[0], detour[1], detour[2], goal]
        );
    }

    #[test]
    fn direct_nav_movement_proposes_bounded_next_waypoint() {
        let readout = propose_direct_nav_movement(DirectNavMovementRequest {
            from: Vec3::new(0.0, 0.5, -2.6),
            target: Vec3::new(0.0, 1.62, 1.25),
            max_step_units: 0.35,
        })
        .expect("direct nav movement");

        assert_eq!(readout.from, Vec3::new(0.0, 0.5, -2.6));
        assert_eq!(readout.target, Vec3::new(0.0, 1.62, 1.25));
        assert_eq!(readout.next_waypoint, Vec3::new(0.0, 0.598, -2.264));
        assert_eq!(readout.distance_units, 4.01);
        assert!(!readout.reached);
    }

    /// Path queries over a rolling 64×64 box of columns with diagonal
    /// neighbours and edges admitted within two cells of height, the shape a
    /// collision-derived publication has, with a 4,096-cell budget. Routes run
    /// from the centre; one goes round a ridge, one ends on a pillar no edge
    /// reaches.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn measure_planar_query_cost() {
        const SIDE: i64 = 64;
        const BUDGET: usize = 4_096;
        const REPEATS: u32 = 50;
        const LIFT: i64 = 10;
        let height = |x: i64, z: i64| {
            ((x as f64 * 0.3).sin() * 3.0 + (z as f64 * 0.25).cos() * 3.0).round() as i64
        };
        let pillar = (40, 52);
        let ridge = |x: i64, z: i64| x == 24 && (16..=48).contains(&z);
        let cell = |x: i64, z: i64| {
            let lift = if (x, z) == pillar || ridge(x, z) {
                LIFT
            } else {
                0
            };
            VoxelCoord::new(x, height(x, z) + lift, z)
        };
        let cells: Vec<_> = (0..SIDE)
            .flat_map(|x| (0..SIDE).map(move |z| (x, z)))
            .map(|(x, z)| cell(x, z))
            .collect();
        let projection = NavProjection::from_walkable_cells(test_grid(), cells.iter().copied());
        let policy = PlanarNavNeighborPolicy {
            max_step_cells: 2,
            diagonal: true,
            long_diagonals: false,
        };
        let edges = NavEdgeAdmission::from_allowed_edges(cells.iter().flat_map(|&from| {
            planar_nav_offsets(true)
                .iter()
                .map(move |&(dx, dz)| (from.x + dx, from.z + dz))
                .filter(|&(x, z)| (0..SIDE).contains(&x) && (0..SIDE).contains(&z))
                .map(move |(x, z)| (from, cell(x, z)))
                .filter(|(from, to)| (to.y - from.y).abs() <= 2)
        }));
        let overlay = NavTraversalOverlay::empty();
        let started = std::time::Instant::now();
        for _ in 0..REPEATS {
            std::hint::black_box(NavComponents::label(&projection, &edges, policy));
        }
        let per_label = started.elapsed() / REPEATS;
        let components = NavComponents::label(&projection, &edges, policy);
        println!(
            "labelling {} cells into {} components: {per_label:?}",
            projection.walkable_len(),
            components.len()
        );
        let start = cell(32, 32);
        for (label, goal) in [
            ("5 cells", cell(37, 32)),
            ("15 cells", cell(47, 32)),
            ("30 cells", cell(62, 32)),
            ("round a ridge", cell(16, 32)),
            ("unreachable", cell(pillar.0, pillar.1)),
        ] {
            let query = NavPathQuery {
                start,
                goal,
                max_visited: BUDGET,
            };
            for (labelled, components) in [("unlabelled", None), ("labelled", Some(&components))] {
                let run = || {
                    find_open_path(
                        &projection,
                        &overlay,
                        links(&edges, components),
                        query,
                        policy,
                    )
                    .expect("query")
                };
                let readout = run();
                let started = std::time::Instant::now();
                for _ in 0..REPEATS {
                    std::hint::black_box(run());
                }
                let per_query = started.elapsed() / REPEATS;
                let weighted = || {
                    find_weighted_path(
                        &projection,
                        &overlay,
                        links(&edges, components),
                        query,
                        policy,
                    )
                    .expect("weighted query")
                };
                let weighted_readout = weighted();
                let started = std::time::Instant::now();
                for _ in 0..REPEATS {
                    std::hint::black_box(weighted());
                }
                let per_weighted = started.elapsed() / REPEATS;
                println!(
                    "{label} {labelled}: {:?} path {} visited {} nearest {:?} in {per_query:?}; weighted {:?} cost {} visited {} in {per_weighted:?}",
                    readout.outcome,
                    readout.path.len(),
                    readout.visited,
                    readout.nearest,
                    weighted_readout.outcome,
                    weighted_readout.total_cost,
                    weighted_readout.visited,
                );
            }
        }
    }

    #[test]
    fn direct_nav_movement_rejects_invalid_inputs() {
        assert_eq!(
            propose_direct_nav_movement(DirectNavMovementRequest {
                from: Vec3::new(f32::NAN, 0.0, 0.0),
                target: Vec3::ZERO,
                max_step_units: 0.35,
            }),
            Err(DirectNavMovementError::NonFinitePosition)
        );
    }
}
