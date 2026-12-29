//! What of a grid is closed or dear: cells the product listed for the grid as
//! it is, and areas, which belong to the grid's id and so count on every grid
//! laid under it (#12521).

use super::collision_navigation::Lane;
use super::navigation_solids::Solids;
use super::*;
use std::collections::HashMap;
use std::ops::Deref;
use std::sync::{Mutex, OnceLock};
use svc_pathfinding::NavTraversalCell;

/// Maximum per-grid omitted-area overlays cached at once.
const CACHED_WITHOUT: usize = 64;

/// Metres by which feet may stand below an area or above it and still be in
/// it: a derived support lies a little off the floor it stands on.
const OFF: f64 = 0.05;
/// Metres an area may reach into a cell and not count there: one that ends on
/// a cell's edge does not take the next, however far out that is.
const TOUCHES: f64 = 0.01;

/// A box in the session's frame.
#[derive(Debug, Clone, Copy)]
pub(crate) struct NavigationArea {
    pub(super) id: u64,
    min: [f64; 3],
    max: [f64; 3],
    /// Radians it is turned about the vertical through its middle, from +z
    /// towards +x.
    turn: f64,
    kind: NativeNavigationAreaKind,
    cost: u64,
}

impl NavigationArea {
    pub(super) fn is_solid(&self) -> bool {
        self.kind == NativeNavigationAreaKind::Solid
    }

    pub(super) fn moved(mut self, by: [f64; 3]) -> Self {
        for (axis, by) in by.into_iter().enumerate() {
            self.min[axis] += by;
            self.max[axis] += by;
        }
        self
    }

    /// Whether it is the same box, but for what moving with the world rounds.
    pub(super) fn is_at(&self, other: &Self) -> bool {
        let same = |one: [f64; 3], other: [f64; 3]| {
            (one.iter().zip(other)).all(|(one, other)| (one - other).abs() < 1.0e-6)
        };
        self.turn == other.turn && same(self.min, other.min) && same(self.max, other.max)
    }

    /// Whether another lies within so many metres across.
    pub(super) fn is_near(&self, other: &Self, reach: f64) -> bool {
        let ([low, high], [other_low, other_high]) = (self.across(), other.across());
        (0..2).all(|axis| {
            low[axis] - reach <= other_high[axis] && high[axis] + reach >= other_low[axis]
        })
    }

    /// As what a body meets, moved by `by`.
    pub(super) fn solid(&self, by: [f64; 3]) -> SolidBox {
        let middle = |axis: usize| (self.min[axis] + self.max[axis]) * 0.5 + by[axis];
        let half = |axis: usize| (self.max[axis] - self.min[axis]) * 0.5;
        SolidBox::new(
            core_space::WorldPos::new(middle(0), middle(1), middle(2)),
            core_space::WorldVec::new(half(0), half(1), half(2)),
            self.turn,
        )
    }

    /// Its middle, half its sides, and how it is turned, across.
    fn lies(&self) -> ([f64; 2], [f64; 2], [f64; 2]) {
        let middle = [0, 2].map(|axis| (self.min[axis] + self.max[axis]) * 0.5);
        let half = [0, 2].map(|axis| (self.max[axis] - self.min[axis]) * 0.5);
        (middle, half, self.turn.sin_cos().into())
    }

    /// The least and the most of x and z in it.
    pub(super) fn across(&self) -> [[f64; 2]; 2] {
        if self.turn == 0.0 {
            return [self.min, self.max].map(|at| [at[0], at[2]]);
        }
        let (middle, half, [sin, cos]) = self.lies();
        let (sin, cos) = (sin.abs(), cos.abs());
        let out = [half[0] * cos + half[1] * sin, half[0] * sin + half[1] * cos];
        [-1.0, 1.0].map(|side| [0, 1].map(|axis| middle[axis] + side * out[axis]))
    }

    /// The columns within so many metres of it on a grid whose corner lies at
    /// nought.
    pub(super) fn columns_within(&self, reach: f64, size: f64) -> [[i64; 2]; 2] {
        let [low, high] = self.across();
        [
            low.map(|at| ((at - reach) / size).floor() as i64),
            high.map(|at| ((at + reach) / size).floor() as i64),
        ]
    }

    /// Whether it reaches into a column between those [`Self::columns`] says.
    pub(super) fn takes(&self, corner: [f64; 3], size: f64, [x, z]: [i64; 2]) -> bool {
        if self.turn == 0.0 {
            return true;
        }
        // Along its own sides; along the grid's it does.
        let (middle, half, [sin, cos]) = self.lies();
        let off = [
            corner[0] + (x as f64 + 0.5) * size - middle[0],
            corner[2] + (z as f64 + 0.5) * size - middle[1],
        ];
        let reach = 0.5 * size * (sin.abs() + cos.abs()) - TOUCHES;
        (off[0] * cos - off[1] * sin).abs() < half[0] + reach
            && (off[0] * sin + off[1] * cos).abs() < half[1] + reach
    }

    /// The first and the last column it reaches into of a grid whose corner
    /// lies at `corner`.
    pub(super) fn columns(&self, corner: [f64; 3], size: f64) -> [[i64; 2]; 2] {
        let corner = [corner[0], corner[2]];
        let along = |axis: usize, at: f64| (at - corner[axis]) / size;
        let [low, high] = self.across();
        let first = [0, 1].map(|axis| along(axis, low[axis] + TOUCHES).floor() as i64);
        let last = [0, 1].map(|axis| along(axis, high[axis] - TOUCHES).ceil() as i64 - 1);
        // A thin one on the edge between two columns still takes the one that
        // has its middle.
        let mut columns = [first, last];
        for axis in 0..2 {
            if last[axis] < first[axis] {
                let middle = along(axis, (low[axis] + high[axis]) * 0.5).floor() as i64;
                (columns[0][axis], columns[1][axis]) = (middle, middle);
            }
        }
        columns
    }

    /// Whether feet at a height stand in it.
    pub(super) fn holds(&self, height: f64) -> bool {
        (self.min[1] - OFF..=self.max[1] + OFF).contains(&height)
    }

    /// Whether ways lead through it.
    fn allowed(&self) -> bool {
        self.kind == NativeNavigationAreaKind::Dear
    }

    /// What a metre in it costs, infinite for a closed one.
    pub(super) fn dear(&self) -> f32 {
        if self.allowed() {
            self.cost as f32
        } else {
            f32::INFINITY
        }
    }
}

/// The areas of one grid id, by their numbers.
#[derive(Debug, Clone, Default)]
pub(super) struct NavigationAreas {
    by_id: BTreeMap<u64, NavigationArea>,
    listed: Arc<[NavigationArea]>,
}

impl NavigationAreas {
    fn change(&mut self, areas: &[NativeNavigationArea], removed: &[u64]) {
        for id in removed {
            self.by_id.remove(id);
        }
        for area in areas {
            let [one, other] = [area.min, area.max].map(|at| [at.x, at.y, at.z].map(f64::from));
            let area_here = NavigationArea {
                id: area.id,
                min: [0, 1, 2].map(|axis| one[axis].min(other[axis])),
                max: [0, 1, 2].map(|axis| one[axis].max(other[axis])),
                turn: f64::from(area.turn),
                kind: area.kind,
                cost: area.traversal_cost.max(1),
            };
            self.by_id.insert(area.id, area_here);
        }
        self.listed = self.by_id.values().copied().collect();
    }

    /// Goes with the world when its origin moves.
    fn shift(&mut self, by: [f64; 3]) {
        for area in self.by_id.values_mut() {
            *area = area.moved(by);
        }
        self.listed = self.by_id.values().copied().collect();
    }
}

/// The cells covered by one `Dear` or `Closed` area on a grid.
#[derive(Debug)]
struct AreaCells {
    id: u64,
    allowed: bool,
    cost: u64,
    cells: Box<[VoxelCoord]>,
}

/// A borrowed default traversal overlay or a cached overlay with some areas
/// left out.
pub(super) enum TraversalOverlay<'a> {
    Borrowed(&'a NavTraversalOverlay),
    Shared(Arc<NavTraversalOverlay>),
}

impl Deref for TraversalOverlay<'_> {
    type Target = NavTraversalOverlay;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Borrowed(overlay) => overlay,
            Self::Shared(overlay) => overlay,
        }
    }
}

/// The rules of one grid as it is.
#[derive(Debug, Default)]
pub(super) struct NavigationRules {
    /// By cell, as the product listed them for this very grid.
    rows: NavTraversalOverlay,
    areas: Arc<[NavigationArea]>,
    /// What the solid ones close, on a grid that has a body.
    solids: Option<Solids>,
    /// All together, once somebody asks for a cell.
    all: OnceLock<NavTraversalOverlay>,
    /// Cells of each non-solid area, computed once when a query first leaves
    /// an area out.
    area_cells: OnceLock<Box<[AreaCells]>>,
    /// Cached overlays when some `Dear` or `Closed` areas on this grid are
    /// left out, keyed by their sorted ids.
    without: Mutex<HashMap<Box<[u64]>, Arc<NavTraversalOverlay>>>,
}

impl NavigationRules {
    pub(super) fn rows(&self) -> &NavTraversalOverlay {
        &self.rows
    }

    pub(super) fn areas(&self) -> &Arc<[NavigationArea]> {
        &self.areas
    }

    fn invalidate(&mut self) {
        self.all = OnceLock::new();
        self.area_cells = OnceLock::new();
        self.without = Mutex::new(HashMap::new());
    }

    pub(super) fn set_rows(&mut self, rows: NavTraversalOverlay) {
        self.rows = rows;
        self.invalidate();
    }

    pub(super) fn set_areas(&mut self, areas: Arc<[NavigationArea]>) {
        self.areas = areas;
        self.invalidate();
    }

    pub(super) fn solids(&self) -> Option<&Solids> {
        self.solids.as_ref()
    }

    pub(super) fn take_solids(&mut self) -> Option<Solids> {
        self.solids.take()
    }

    pub(super) fn set_solids(&mut self, solids: Option<Solids>) {
        self.solids = solids;
        self.invalidate();
    }
}

impl NavigationState {
    /// What each cell costs and whether it is open, leaving out the `Dear` and
    /// `Closed` areas named in `ignored`. Leaving out nothing returns the
    /// default overlay directly at no extra cost.
    pub(super) fn traversal_without(&self, ignored: &[u64]) -> TraversalOverlay<'_> {
        let rules = &self.traversal;
        if ignored.is_empty() || rules.areas.is_empty() {
            return TraversalOverlay::Borrowed(self.traversal());
        }
        let omitted = |area: &NavigationArea| !area.is_solid() && ignored.contains(&area.id);
        if !rules.areas.iter().any(omitted) {
            return TraversalOverlay::Borrowed(self.traversal());
        }
        // `rules.areas` comes from a BTreeMap keyed by id, so `key` is sorted
        // and deduplicated.
        let key: Box<[u64]> = rules
            .areas
            .iter()
            .filter(|area| omitted(area))
            .map(|a| a.id)
            .collect();
        let mut cache = rules
            .without
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(overlay) = cache.get(&key) {
            return TraversalOverlay::Shared(Arc::clone(overlay));
        }
        let area_cells = rules.area_cells.get_or_init(|| {
            rules
                .areas
                .iter()
                .filter(|area| !area.is_solid())
                .map(|area| {
                    let mut cells = Vec::new();
                    self.cells_in(area, &mut |coord| cells.push(coord));
                    AreaCells {
                        id: area.id,
                        allowed: area.allowed(),
                        cost: area.cost,
                        cells: cells.into_boxed_slice(),
                    }
                })
                .collect()
        });
        let mut cells: Vec<NavTraversalCell> = rules.rows.cells().copied().collect();
        for area in area_cells.iter() {
            if key.binary_search(&area.id).is_ok() {
                continue;
            }
            cells.extend(area.cells.iter().map(|&coord| NavTraversalCell {
                coord,
                allowed: area.allowed,
                cost: area.cost,
            }));
        }
        if rules.solids.is_none() {
            for area in rules.areas.iter().filter(|area| area.is_solid()) {
                self.cells_in(area, &mut |coord| {
                    cells.push(NavTraversalCell {
                        coord,
                        allowed: false,
                        cost: area.cost,
                    });
                });
            }
        }
        let solids = rules.solids.iter();
        cells.extend(
            solids
                .clone()
                .flat_map(Solids::closed)
                .map(|coord| NavTraversalCell {
                    coord,
                    allowed: false,
                    cost: 1,
                }),
        );
        // The last row for a cell is the one that counts.
        cells.sort_unstable_by_key(|cell| (cell.coord, !cell.allowed, cell.cost));
        let overlay = Arc::new(
            NavTraversalOverlay::from_cells(cells)
                .expect("a cost is at least one")
                .without_steps(solids.flat_map(Solids::steps).copied()),
        );
        if cache.len() >= CACHED_WITHOUT {
            cache.clear();
        }
        cache.insert(key, Arc::clone(&overlay));
        TraversalOverlay::Shared(overlay)
    }

    /// What each cell costs and whether it is open. Where rules meet, closed
    /// wins and else the highest cost.
    pub(super) fn traversal(&self) -> &NavTraversalOverlay {
        let rules = &self.traversal;
        if rules.areas.is_empty() {
            return &rules.rows;
        }
        rules.all.get_or_init(|| {
            let mut cells: Vec<NavTraversalCell> = rules.rows.cells().copied().collect();
            for area in rules.areas.iter() {
                if area.is_solid() && rules.solids.is_some() {
                    continue;
                }
                let mut put = |coord| {
                    cells.push(NavTraversalCell {
                        coord,
                        allowed: area.allowed(),
                        cost: area.cost,
                    });
                };
                self.cells_in(area, &mut put);
            }
            let solids = rules.solids.iter();
            cells.extend(
                solids
                    .clone()
                    .flat_map(Solids::closed)
                    .map(|coord| NavTraversalCell {
                        coord,
                        allowed: false,
                        cost: 1,
                    }),
            );
            // The last row for a cell is the one that counts.
            cells.sort_unstable_by_key(|cell| (cell.coord, !cell.allowed, cell.cost));
            NavTraversalOverlay::from_cells(cells)
                .expect("a cost is at least one")
                .without_steps(solids.flat_map(Solids::steps).copied())
        })
    }

    fn cells_in(&self, area: &NavigationArea, put: &mut dyn FnMut(VoxelCoord)) {
        let size = self.projection.grid().voxel_size();
        let [low, high] = area.columns(self.grid_origin, size);
        let mut put = |cell: VoxelCoord| {
            if area.takes(self.grid_origin, size, [cell.x, cell.z]) {
                put(cell);
            }
        };
        if let Some(vertical) = &self.vertical_mapping {
            for (cell, height) in vertical.supports_in(low, high) {
                if area.holds(height + self.grid_origin[1]) {
                    put(cell);
                }
            }
            return;
        }
        // Cells without supports stand at their own level.
        for cell in self.projection.walkable_cells() {
            if (low[0]..=high[0]).contains(&cell.x)
                && (low[1]..=high[1]).contains(&cell.z)
                && area.holds(f64::from(self.cell_center(cell).y))
            {
                put(cell);
            }
        }
    }
}

impl SpatialSession {
    /// The areas of a grid id.
    pub(super) fn areas_of(&self, grid_id: u64) -> Arc<[NavigationArea]> {
        let areas = self.navigation_areas.get(&grid_id);
        areas.map_or_else(Default::default, |areas| areas.listed.clone())
    }

    /// Gives a grid that is laid the areas of its id.
    pub(super) fn lay_areas(
        &self,
        navigation: &mut NavigationState,
        cache: Option<&CollisionNavigationCache>,
    ) {
        let areas = self.areas_of(navigation.grid_id());
        navigation.traversal.set_areas(areas);
        navigation.lay_solids(
            cache.map(|cache| &cache.key().policy),
            &self.scene,
            Lane::Call,
        );
    }

    /// The areas and the grids they lie on go with the world.
    pub(super) fn shift_areas(&mut self, by: [f64; 3]) {
        for areas in self.navigation_areas.values_mut() {
            areas.shift(by);
        }
        for (id, grid) in &mut self.grids {
            if let Some(areas) = self.navigation_areas.get(id) {
                grid.navigation.traversal.set_areas(areas.listed.clone());
            }
        }
    }
}

impl RuntimeSpatialBridge {
    fn set_navigation_areas(
        &mut self,
        request: &NativeNavigationAreasRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let areas =
            unsafe { borrowed_slice(request.areas, request.areas_len, "navigation areas") }?;
        let removed = unsafe {
            borrowed_slice(
                request.removed,
                request.removed_len,
                "removed navigation areas",
            )
        }?;
        let session = self.planar_session(request.session, request.grid_id)?;
        let id = session.named(request.grid_id);
        let known = session.navigation_areas.entry(id).or_default();
        known.change(areas, removed);
        let listed = known.listed.clone();
        if listed.is_empty() {
            session.navigation_areas.remove(&id);
        }
        // Without a grid they wait for the first that is laid.
        if let Some(grid) = session.grids.get_mut(&id) {
            session.navigation_revision += 1;
            grid.navigation.revision = session.navigation_revision;
            grid.navigation.traversal.set_areas(listed);
            let policy = grid.cache.as_ref().map(|cache| &cache.key().policy);
            grid.navigation
                .lay_solids(policy, &session.scene, Lane::Call);
        }
        Ok(())
    }
}

pub(super) unsafe extern "C" fn set_areas(
    context: *mut c_void,
    request: *const NativeNavigationAreasRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.set_navigation_areas(&*request),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(min: f32, max: f32) -> NavigationArea {
        NavigationArea {
            id: 0,
            min: [f64::from(min), 0.0, 0.0],
            max: [f64::from(max), 1.0, 1.0],
            turn: 0.0,
            kind: NativeNavigationAreaKind::Closed,
            cost: 1,
        }
    }

    /// Edges as a product reckons them, in numbers that are half a millimetre
    /// apart so far out.
    #[test]
    fn an_area_that_ends_on_an_edge_takes_nothing_beyond_it() {
        for corner in [0.0, 6_000.3, -7_123.7] {
            let columns = |min: f32, max: f32| {
                let [low, high] = area(min, max).columns([corner, 0.0, 0.0], 0.25);
                [low[0], high[0]]
            };
            for at in 0..400i64 {
                let edge = |at: i64| (corner + at as f64 * 0.25) as f32;
                assert_eq!(columns(edge(at), edge(at + 3)), [at, at + 2]);
                // A leaf thinner than a centimetre, on an edge or in a cell.
                let [low, high] = columns(edge(at) - 0.002, edge(at) + 0.002);
                assert!(low == high && (at - 1..=at).contains(&low), "{low} {high}");
                let [low, high] = columns(edge(at) + 0.12, edge(at) + 0.125);
                assert_eq!([low, high], [at, at]);
                // One that ends on an edge, or begins there.
                assert_eq!(columns(edge(at) - 0.005, edge(at)), [at - 1, at - 1]);
                assert_eq!(columns(edge(at), edge(at) + 0.005), [at, at]);
            }
        }
    }
}
