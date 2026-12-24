//! What a crowd walks on: a published navigation grid's cells and the steps
//! between them, without its jumps and drops.

use super::*;
use svc_crowd::{CellIn, Ground, WAYS};

/// What a grid was when a crowd took it in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GroundMark {
    revision: u64,
    /// The same while only costs and closed cells change.
    shape: u64,
}

impl GroundMark {
    pub(crate) fn same_cells(&self, other: &Self) -> bool {
        self.shape == other.shape
    }
}

/// What a metre over the cells of a grid that have rules costs, infinite for a
/// closed one.
pub(crate) type CellCosts = Vec<([i32; 3], f32)>;

/// A grid's cells, before a worker makes a ground of them.
pub(crate) struct CrowdCells {
    size: f32,
    cells: Vec<CellIn>,
}

impl CrowdCells {
    pub(crate) fn ground(self) -> Ground {
        Ground::new(self.size, self.cells)
    }
}

fn index(cell: VoxelCoord) -> [i32; 3] {
    [cell.x as i32, cell.y as i32, cell.z as i32]
}

impl RuntimeSpatialBridge {
    fn crowd_grid(
        &self,
        session: NativeSpatialSessionHandle,
        grid_id: u64,
    ) -> Option<&NavigationState> {
        self.sessions.get(&session.value)?.grid(grid_id)
    }

    /// The grid a crowd's body names as it is published now, and where its
    /// corner lies.
    pub(crate) fn crowd_mark(
        &self,
        session: NativeSpatialSessionHandle,
        grid_id: u64,
    ) -> Option<(GroundMark, [f32; 3])> {
        let grid = self.crowd_grid(session, grid_id)?;
        let mark = GroundMark {
            revision: grid.revision,
            shape: grid.projection_hash,
        };
        Some((mark, grid.grid_origin.map(|along| along as f32)))
    }

    pub(crate) fn crowd_costs(
        &self,
        session: NativeSpatialSessionHandle,
        grid_id: u64,
    ) -> CellCosts {
        let grid = self.crowd_grid(session, grid_id);
        let cells = grid.into_iter().flat_map(|grid| grid.traversal.cells());
        cells
            .map(|cell| {
                let cost = if cell.allowed {
                    cell.cost as f32
                } else {
                    f32::INFINITY
                };
                (index(cell.coord), cost)
            })
            .collect()
    }

    pub(crate) fn crowd_cells(
        &self,
        session: NativeSpatialSessionHandle,
        grid_id: u64,
    ) -> Option<CrowdCells> {
        let grid = self.crowd_grid(session, grid_id)?;
        let spec = grid.projection.grid();
        let supports = grid.vertical_mapping.as_ref();
        let supports = supports.map(|vertical| &vertical.support_heights);
        let height = |cell: VoxelCoord| {
            let support = supports.and_then(|supports| supports.get(&cell).copied());
            support.unwrap_or_else(|| spec.voxel_center_world(cell).y)
        };
        let step_height = grid.edge_kinds.as_ref().map(|kinds| kinds.step_height);
        let beside = |cell: VoxelCoord, way: usize, rise: i64| {
            let (x, z) = WAYS[way];
            VoxelCoord::new(cell.x + i64::from(x), cell.y + rise, cell.z + i64::from(z))
        };
        let rises = |cell: VoxelCoord, floor: f64| -> [Option<i8>; 8] {
            if let Some(admission) = &grid.edge_admission {
                let mut rises = admission.rises(cell);
                for (way, rise) in rises.iter_mut().enumerate() {
                    // What is no step up or down is a jump or a drop.
                    *rise = rise.filter(|rise| {
                        *rise == 0
                            || step_height.is_none_or(|step| {
                                let to = height(beside(cell, way, i64::from(*rise)));
                                (to - floor).abs() <= step + 0.01
                            })
                    });
                }
                return rises;
            }
            let most = i64::from(grid.policy.max_step_cells);
            let to = |way: usize| {
                (0..=most)
                    .flat_map(|rise| [rise, -rise])
                    .find(|rise| grid.projection.is_walkable(beside(cell, way, *rise)))
                    .map(|rise| rise as i8)
            };
            std::array::from_fn(|way| {
                let (x, z) = WAYS[way];
                let straight = |along: (i32, i32)| {
                    to(WAYS.iter().position(|way| *way == along).expect("a side")).is_some()
                };
                // Never over the corner of a wall.
                (way < 4 || straight((x, 0)) && straight((0, z)))
                    .then(|| to(way))
                    .flatten()
            })
        };
        let cells = grid.projection.walkable_cells().map(|cell| {
            let floor = height(cell);
            CellIn {
                at: index(cell),
                floor: floor as f32,
                cost: 1.0,
                rises: rises(cell, floor),
            }
        });
        Some(CrowdCells {
            size: spec.voxel_size() as f32,
            cells: cells.collect(),
        })
    }
}
