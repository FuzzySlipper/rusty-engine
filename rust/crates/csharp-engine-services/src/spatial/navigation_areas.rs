//! What of a grid is closed or dear: cells the product listed for the grid as
//! it is, and areas, which belong to the grid's id and so count on every grid
//! laid under it (#12521).

use super::*;
use std::sync::OnceLock;
use svc_pathfinding::NavTraversalCell;

/// Metres by which feet may stand below an area or above it and still be in
/// it: a derived support lies a little off the floor it stands on.
const OFF: f64 = 0.05;
/// Metres an area may reach into a cell and not count there: one that ends on
/// a cell's edge does not take the next, however far out that is.
const TOUCHES: f64 = 0.01;

/// A box in the session's frame.
#[derive(Debug, Clone, Copy)]
pub(crate) struct NavigationArea {
    min: [f64; 3],
    max: [f64; 3],
    allowed: bool,
    cost: u64,
}

impl NavigationArea {
    pub(super) fn moved(mut self, by: [f64; 3]) -> Self {
        for (axis, by) in by.into_iter().enumerate() {
            self.min[axis] += by;
            self.max[axis] += by;
        }
        self
    }

    /// The first and the last column it reaches into of a grid whose corner
    /// lies at `corner`.
    pub(super) fn columns(&self, corner: [f64; 3], size: f64) -> [[i64; 2]; 2] {
        let along = |axis: usize, at: f64| (at - corner[axis]) / size;
        let low = [0, 2].map(|axis| along(axis, self.min[axis] + TOUCHES).floor() as i64);
        let high = [0, 2].map(|axis| along(axis, self.max[axis] - TOUCHES).ceil() as i64 - 1);
        // A thin one on the edge between two columns still takes the one that
        // has its middle.
        let mut columns = [low, high];
        for (side, axis) in [0, 2].into_iter().enumerate() {
            if high[side] < low[side] {
                let middle = along(axis, (self.min[axis] + self.max[axis]) * 0.5).floor() as i64;
                (columns[0][side], columns[1][side]) = (middle, middle);
            }
        }
        columns
    }

    /// Whether feet at a height stand in it.
    pub(super) fn holds(&self, height: f64) -> bool {
        (self.min[1] - OFF..=self.max[1] + OFF).contains(&height)
    }

    /// What a metre in it costs, infinite for a closed one.
    pub(super) fn dear(&self) -> f32 {
        if self.allowed {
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
                min: [0, 1, 2].map(|axis| one[axis].min(other[axis])),
                max: [0, 1, 2].map(|axis| one[axis].max(other[axis])),
                allowed: area.allowed,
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

/// The rules of one grid as it is.
#[derive(Debug, Default)]
pub(super) struct NavigationRules {
    /// By cell, as the product listed them for this very grid.
    rows: NavTraversalOverlay,
    areas: Arc<[NavigationArea]>,
    /// Both together, once somebody asks for a cell.
    all: OnceLock<NavTraversalOverlay>,
}

impl NavigationRules {
    pub(super) fn rows(&self) -> &NavTraversalOverlay {
        &self.rows
    }

    pub(super) fn areas(&self) -> &Arc<[NavigationArea]> {
        &self.areas
    }

    pub(super) fn set_rows(&mut self, rows: NavTraversalOverlay) {
        self.rows = rows;
        self.all = OnceLock::new();
    }

    fn set_areas(&mut self, areas: Arc<[NavigationArea]>) {
        self.areas = areas;
        self.all = OnceLock::new();
    }
}

impl NavigationState {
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
                let mut put = |coord| {
                    cells.push(NavTraversalCell {
                        coord,
                        allowed: area.allowed,
                        cost: area.cost,
                    });
                };
                self.cells_in(area, &mut put);
            }
            // The last row for a cell is the one that counts.
            cells.sort_unstable_by_key(|cell| (cell.coord, !cell.allowed, cell.cost));
            NavTraversalOverlay::from_cells(cells).expect("a cost is at least one")
        })
    }

    fn cells_in(&self, area: &NavigationArea, put: &mut dyn FnMut(VoxelCoord)) {
        let grid = self.projection.grid();
        let [low, high] = area.columns(self.grid_origin, grid.voxel_size());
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
    /// Gives a grid that is laid the areas of its id.
    pub(super) fn lay_areas(&self, navigation: &mut NavigationState) {
        let areas = self.navigation_areas.get(&navigation.grid_id());
        navigation
            .traversal
            .set_areas(areas.map_or_else(Default::default, |areas| areas.listed.clone()));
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
            min: [f64::from(min), 0.0, 0.0],
            max: [f64::from(max), 1.0, 1.0],
            allowed: false,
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
