//! What a crowd walks on: a published navigation grid's cells and the steps
//! between them, and its jumps and drops for those who take them.

use super::*;
use svc_crowd::{Air, CellIn, Ground, LeapIn, Shut, WAYS};

/// The metres of way one goes round rather than drop at all, and for each
/// metre it is down.
const DROPS: f32 = 1.0;
const DROPS_EACH: f32 = 2.0;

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

/// What the product says is closed or dear on a grid.
pub(crate) struct CellCosts {
    /// By cell, infinite for a closed one.
    rows: Vec<([i32; 3], f32)>,
    /// From the grid's corner, so that they stay with it as the world's origin
    /// moves.
    areas: Vec<NavigationArea>,
    /// The steps that are closed between open cells.
    shut: Vec<[[i32; 3]; 2]>,
}

impl CellCosts {
    pub(crate) fn shut(&self, ground: &Ground) -> Shut {
        ground.shut(self.shut.iter().copied())
    }

    /// What a metre over each cell of a ground costs before `Dear` and `Closed`
    /// navigation areas (rows and solid areas still apply).
    pub(crate) fn base_price(&self, ground: &Ground) -> Vec<f32> {
        let mut cost = vec![1.0f32; ground.len()];
        let mut put = |cell: u32, dear: f32| {
            let cost = &mut cost[cell as usize];
            *cost = cost.max(dear);
        };
        for ([x, y, z], dear) in &self.rows {
            let cell = ground.cell_at(*x, *y, *z);
            if cell != svc_crowd::NONE {
                put(cell, *dear);
            }
        }
        let size = f64::from(ground.size());
        for area in self.areas.iter().filter(|area| area.is_solid()) {
            let [low, high] = area.columns([0.0; 3], size);
            for cell in ground.within_columns(low, high) {
                let [x, _, z] = ground.cells()[cell as usize].map(i64::from);
                let height = f64::from(ground.middle(cell)[1] - ground.origin()[1]);
                if area.holds(height) && area.takes([0.0; 3], size, [x, z]) {
                    put(cell, area.dear());
                }
            }
        }
        cost
    }

    /// The `Dear` and `Closed` navigation areas mapped onto `ground`'s cells.
    pub(crate) fn crowd_areas(&self, ground: &Ground) -> Vec<svc_crowd::Area> {
        let size = f64::from(ground.size());
        let mut out = Vec::new();
        for area in self.areas.iter().filter(|area| !area.is_solid()) {
            let [low, high] = area.columns([0.0; 3], size);
            let mut cells = Vec::new();
            for cell in ground.within_columns(low, high) {
                let [x, _, z] = ground.cells()[cell as usize].map(i64::from);
                let height = f64::from(ground.middle(cell)[1] - ground.origin()[1]);
                if area.holds(height) && area.takes([0.0; 3], size, [x, z]) {
                    cells.push(cell);
                }
            }
            if !cells.is_empty() {
                out.push(svc_crowd::Area {
                    id: area.id,
                    cost: area.dear(),
                    cells,
                });
            }
        }
        out
    }
}

/// A grid's cells, before a worker makes a ground of them.
pub(crate) struct CrowdCells {
    size: f32,
    cells: Vec<CellIn>,
    leaps: Vec<LeapIn>,
    air: Air,
}

impl CrowdCells {
    pub(crate) fn ground(self) -> Ground {
        Ground::new(self.size, self.cells).with_leaps(self.air, self.leaps)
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
    ) -> Option<(GroundMark, [f64; 3])> {
        let grid = self.crowd_grid(session, grid_id)?;
        let mark = GroundMark {
            revision: grid.revision,
            shape: grid.projection_hash,
        };
        Some((mark, grid.grid_origin))
    }

    pub(crate) fn crowd_costs(
        &self,
        session: NativeSpatialSessionHandle,
        grid_id: u64,
    ) -> CellCosts {
        let grid = self.crowd_grid(session, grid_id);
        let rules = grid.map(|grid| &grid.traversal);
        let rows = rules.into_iter().flat_map(|rules| rules.rows().cells());
        let rows = rows.map(|cell| {
            let cost = if cell.allowed {
                cell.cost as f32
            } else {
                f32::INFINITY
            };
            (index(cell.coord), cost)
        });
        let solids = rules.and_then(|rules| rules.solids());
        let closed = solids.into_iter().flat_map(|solids| solids.closed());
        let steps = solids.into_iter().flat_map(|solids| solids.steps());
        // Solid areas close what closed ones do where nothing says what they
        // close for the grid's body.
        let areas = grid.into_iter().flat_map(|grid| {
            let out = grid.grid_origin.map(|along| -along);
            let areas = grid.traversal.areas().iter();
            let areas = areas.filter(|area| solids.is_none() || !area.is_solid());
            areas.map(move |area| area.moved(out))
        });
        CellCosts {
            rows: rows
                .chain(closed.map(|cell| (index(cell), f32::INFINITY)))
                .collect(),
            areas: areas.collect(),
            shut: steps.map(|(from, to)| [index(*from), index(*to)]).collect(),
        }
    }

    pub(crate) fn crowd_cells(
        &self,
        session: NativeSpatialSessionHandle,
        grid_id: u64,
    ) -> Option<CrowdCells> {
        let grid = self.crowd_grid(session, grid_id)?;
        let spec = grid.projection.grid();
        let supports = grid.vertical_mapping.as_ref();
        let height = |cell: VoxelCoord| {
            let support = supports.and_then(|supports| supports.height(cell));
            support.unwrap_or_else(|| spec.voxel_center_world(cell).y)
        };
        let stand = |cell: VoxelCoord| {
            let middle = spec.voxel_center_world(cell);
            let center = supports.and_then(|supports| supports.center(cell));
            center.map_or([0.0; 2], |[x, z]| [x - middle.x, z - middle.z])
        };
        let kinds = grid.edge_kinds.as_ref();
        let beside = |cell: VoxelCoord, way: usize, rise: i64| {
            let (x, z) = WAYS[way];
            VoxelCoord::new(cell.x + i64::from(x), cell.y + rise, cell.z + i64::from(z))
        };
        let rises = |cell: VoxelCoord, floor: f64| -> [Option<i8>; 8] {
            if let Some(admission) = &grid.edge_admission {
                let mut rises = admission.rises(cell);
                for (way, rise) in rises.iter_mut().enumerate() {
                    *rise = rise.filter(|rise| {
                        let to = beside(cell, way, i64::from(*rise));
                        *rise == 0
                            || kinds.is_none_or(|kinds| {
                                let up = height(to) - floor;
                                kinds.is_step(up)
                                    || grid.edge_kind(cell, to, up)
                                        == NativeNavigationEdgeKind::Walk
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
                stand: stand(cell).map(|off| off as f32),
                cost: 1.0,
                rises: rises(cell, floor),
            }
        });
        let character = self.sessions.get(&session.value);
        let character = character.and_then(|session| session.grid_cache(grid_id));
        let air = character.map_or(Air::default(), |cache| {
            let vertical = &cache.key().policy.character.vertical;
            Air {
                gravity: vertical.gravity,
                jump: vertical.jump_speed.min(vertical.terminal_rise_speed),
            }
        });
        Some(CrowdCells {
            size: spec.voxel_size() as f32,
            cells: cells.collect(),
            leaps: self.crowd_leaps(grid, height),
            air,
        })
    }

    /// What of a grid's edges is no step: its drops and jumps.
    fn crowd_leaps(
        &self,
        grid: &NavigationState,
        height: impl Fn(VoxelCoord) -> f64,
    ) -> Vec<LeapIn> {
        let Some(admission) = &grid.edge_admission else {
            return Vec::new();
        };
        let size = grid.projection.grid().voxel_size();
        let mut leaps = Vec::new();
        for from in grid.projection.walkable_cells() {
            let floor = height(from);
            let beside = admission.rises(from).into_iter().enumerate();
            let beside = beside.filter_map(|(way, rise)| {
                let (x, z) = WAYS[way];
                let (x, z) = (from.x + i64::from(x), from.z + i64::from(z));
                Some(VoxelCoord::new(x, from.y + i64::from(rise?), z))
            });
            for to in beside.chain(admission.beyond(from)) {
                let down = floor - height(to);
                let kind = grid.edge_kind(from, to, -down);
                if kind == NativeNavigationEdgeKind::Walk {
                    continue;
                }
                let jump = kind == NativeNavigationEdgeKind::Jump;
                let cost = if jump {
                    (admission.extra_cost(from, to) as f64 * size) as f32
                } else {
                    DROPS + DROPS_EACH * down as f32
                };
                leaps.push(LeapIn {
                    from: index(from),
                    to: index(to),
                    jump,
                    cost,
                });
            }
        }
        leaps
    }
}
