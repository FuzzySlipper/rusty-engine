use super::*;
use svc_pathfinding::{
    find_path_with_traversal_and_edge_admission, find_path_with_traversal_policy,
    find_shortest_open_path, find_volumetric_path, find_weighted_path_with_edge_admission,
    find_weighted_path_with_policy, find_weighted_volumetric_path, propose_direct_nav_movement,
    DirectNavMovementRequest, NavPathOutcome, NavPathQuery, VolumetricNavError,
    VolumetricNavOutcome, VolumetricNavQuery, WeightedNavPathError, WeightedNavPathOutcome,
    WeightedVolumetricNavPathError,
};

impl RuntimeSpatialBridge {
    pub(super) fn request_navigation_path(
        &mut self,
        request: NativeNavigationPathRequest,
    ) -> Result<NativeNavigationPathResult, CsharpEngineServicesError> {
        let ignored = unsafe {
            borrowed_slice(
                request.ignored_areas,
                request.ignored_areas_len,
                "navigation path ignored areas",
            )
        }?;
        let session = self.planar_session(request.session, request.grid_id)?;
        let Some(navigation) = session.grid_mut(request.grid_id) else {
            return Ok(NativeNavigationPathResult {
                outcome: NativeNavigationPathOutcome::ProjectionUnavailable,
                ..Default::default()
            });
        };
        let query = NavPathQuery {
            start: nav_cell(request.start),
            goal: nav_cell(request.goal),
            max_visited: request.max_visited as usize,
        };
        let edges = navigation.edge_admission.as_ref();
        let overlay = navigation.traversal_without(ignored);
        let result = find_shortest_open_path(
            &navigation.projection,
            &overlay,
            edges.map(|edges| (edges, navigation.components.as_ref())),
            query,
            navigation.policy,
        );
        let (outcome, visited, path) = match result {
            Ok(result) => (
                match result.outcome {
                    NavPathOutcome::Reached => NativeNavigationPathOutcome::Reached,
                    NavPathOutcome::NoPath => NativeNavigationPathOutcome::NoPath,
                },
                result.visited,
                result.path,
            ),
            Err(error) => (weighted_navigation_outcome(error), 0, Vec::new()),
        };
        let edge_kinds = navigation.path_edge_kinds(&path);
        let path = native_path(&path);
        let result = NativeNavigationPathResult {
            path: path.as_ptr(),
            path_len: path.len(),
            edges: edge_kinds.as_ptr(),
            edges_len: edge_kinds.len(),
            outcome,
            kind: navigation.kind(),
            visited: u32::try_from(visited).unwrap_or(u32::MAX),
            navigation_revision: navigation.revision,
            projection_hash: navigation.projection_hash(),
        };
        self.borrowed.hold((path, edge_kinds));
        Ok(result)
    }

    pub(super) fn request_weighted_navigation_path(
        &mut self,
        request: NativeNavigationWeightedPathRequest,
    ) -> Result<NativeNavigationWeightedPathResult, CsharpEngineServicesError> {
        let ignored = unsafe {
            borrowed_slice(
                request.ignored_areas,
                request.ignored_areas_len,
                "weighted navigation path ignored areas",
            )
        }?;
        let session = self.planar_session(request.session, request.grid_id)?;
        let Some(navigation) = session.grid_mut(request.grid_id) else {
            return Ok(NativeNavigationWeightedPathResult {
                outcome: NativeNavigationPathOutcome::ProjectionUnavailable,
                ..Default::default()
            });
        };
        let query = NavPathQuery {
            start: nav_cell(request.start),
            goal: nav_cell(request.goal),
            max_visited: request.max_visited as usize,
        };
        let overlay = navigation.traversal_without(ignored);
        let result = navigation.edge_admission.as_ref().map_or_else(
            || {
                find_weighted_path_with_policy(
                    &navigation.projection,
                    &overlay,
                    query,
                    navigation.policy,
                )
            },
            |edges| {
                find_weighted_path_with_edge_admission(
                    &navigation.projection,
                    &overlay,
                    edges,
                    navigation.components.as_ref(),
                    query,
                    navigation.policy,
                )
            },
        );
        let (outcome, visited, total_traversal_cost, path) = match result {
            Ok(result) => (
                match result.outcome {
                    WeightedNavPathOutcome::Reached => NativeNavigationPathOutcome::Reached,
                    WeightedNavPathOutcome::NoPath => NativeNavigationPathOutcome::NoPath,
                    WeightedNavPathOutcome::BudgetExhausted => {
                        NativeNavigationPathOutcome::BudgetExhausted
                    }
                },
                result.visited,
                result.total_cost,
                result.path,
            ),
            Err(error) => (weighted_navigation_outcome(error), 0, 0, Vec::new()),
        };
        let edge_kinds = navigation.path_edge_kinds(&path);
        let path = native_path(&path);
        let result = NativeNavigationWeightedPathResult {
            path: path.as_ptr(),
            path_len: path.len(),
            edges: edge_kinds.as_ptr(),
            edges_len: edge_kinds.len(),
            outcome,
            kind: navigation.kind(),
            visited: u32::try_from(visited).unwrap_or(u32::MAX),
            total_traversal_cost,
            navigation_revision: navigation.revision,
            projection_hash: navigation.projection_hash(),
        };
        self.borrowed.hold((path, edge_kinds));
        Ok(result)
    }

    fn request_volumetric_navigation_path(
        &mut self,
        request: NativeNavigationVolumetricPathRequest,
    ) -> Result<NativeNavigationPathResult, CsharpEngineServicesError> {
        let session = self.planar_session(request.session, request.grid_id)?;
        let Some(navigation) = session.grid_mut(request.grid_id) else {
            return Ok(NativeNavigationPathResult {
                outcome: NativeNavigationPathOutcome::ProjectionUnavailable,
                ..Default::default()
            });
        };
        let kind = navigation.kind();
        let revision = navigation.revision;
        let projection_hash = navigation.projection_hash();
        let Some(world) = navigation.voxel_world() else {
            return Ok(NativeNavigationPathResult {
                outcome: NativeNavigationPathOutcome::ProjectionUnavailable,
                kind,
                navigation_revision: revision,
                projection_hash,
                ..Default::default()
            });
        };
        let result = find_volumetric_path(
            world,
            VolumetricNavQuery {
                start: nav_cell(request.start),
                goal: nav_cell(request.goal),
                max_visited: request.max_visited as usize,
                config: volumetric_config(request.config),
            },
        );
        let (outcome, visited, path) = match result {
            Ok(result) => (
                match result.outcome {
                    VolumetricNavOutcome::Reached => NativeNavigationPathOutcome::Reached,
                    VolumetricNavOutcome::NoPath => NativeNavigationPathOutcome::NoPath,
                    VolumetricNavOutcome::BudgetExhausted => {
                        NativeNavigationPathOutcome::BudgetExhausted
                    }
                },
                result.visited,
                result.path,
            ),
            Err(error) => (volumetric_navigation_outcome(error), 0, Vec::new()),
        };
        let edge_kinds = vec![NativeNavigationPathEdge::default(); path.len()].into_boxed_slice();
        let path = native_path(&path);
        let result = NativeNavigationPathResult {
            path: path.as_ptr(),
            path_len: path.len(),
            edges: edge_kinds.as_ptr(),
            edges_len: edge_kinds.len(),
            outcome,
            kind,
            visited: u32::try_from(visited).unwrap_or(u32::MAX),
            navigation_revision: revision,
            projection_hash,
        };
        self.borrowed.hold((path, edge_kinds));
        Ok(result)
    }

    fn request_weighted_volumetric_navigation_path(
        &mut self,
        request: NativeNavigationVolumetricWeightedPathRequest,
    ) -> Result<NativeNavigationVolumetricWeightedPathResult, CsharpEngineServicesError> {
        let session = self.planar_session(request.session, request.grid_id)?;
        let Some(navigation) = session.grid_mut(request.grid_id) else {
            return Ok(NativeNavigationVolumetricWeightedPathResult {
                outcome: NativeNavigationPathOutcome::ProjectionUnavailable,
                ..Default::default()
            });
        };
        let kind = navigation.kind();
        let revision = navigation.revision;
        let (Some(world), Some(source_hash)) = (
            navigation.voxel_world(),
            navigation.volumetric_source_hash(),
        ) else {
            return Ok(NativeNavigationVolumetricWeightedPathResult {
                outcome: NativeNavigationPathOutcome::ProjectionUnavailable,
                kind,
                navigation_revision: revision,
                ..Default::default()
            });
        };
        let result = find_weighted_volumetric_path(
            world,
            &navigation.volumetric_traversal,
            VolumetricNavQuery {
                start: nav_cell(request.start),
                goal: nav_cell(request.goal),
                max_visited: request.max_visited as usize,
                config: volumetric_config(request.config),
            },
        );
        let (outcome, visited, total_traversal_cost, path) = match result {
            Ok(result) => (
                match result.outcome {
                    WeightedNavPathOutcome::Reached => NativeNavigationPathOutcome::Reached,
                    WeightedNavPathOutcome::NoPath => NativeNavigationPathOutcome::NoPath,
                    WeightedNavPathOutcome::BudgetExhausted => {
                        NativeNavigationPathOutcome::BudgetExhausted
                    }
                },
                result.visited,
                result.total_cost,
                result.path,
            ),
            Err(error) => (
                weighted_volumetric_navigation_outcome(error),
                0,
                0,
                Vec::new(),
            ),
        };
        let path = native_path(&path);
        let result = NativeNavigationVolumetricWeightedPathResult {
            path: path.as_ptr(),
            path_len: path.len(),
            outcome,
            kind,
            visited: u32::try_from(visited).unwrap_or(u32::MAX),
            total_traversal_cost,
            navigation_revision: revision,
            volumetric_source_hash: source_hash,
        };
        self.borrowed.hold(path);
        Ok(result)
    }

    pub(super) fn evaluate_navigation(
        &mut self,
        request: NativeNavigationStepRequest,
    ) -> Result<NativeNavigationStepResult, CsharpEngineServicesError> {
        let ignored = unsafe {
            borrowed_slice(
                request.ignored_areas,
                request.ignored_areas_len,
                "navigation step ignored areas",
            )
        }?;
        let session = self.planar_session(request.session, request.grid_id)?;
        let Some(navigation) = session.grid(request.grid_id) else {
            return Ok(NativeNavigationStepResult {
                outcome: NativeNavigationPathOutcome::ProjectionUnavailable,
                ..Default::default()
            });
        };
        let (mut result, path_cells) =
            evaluate_navigation_step_facts_with(session, navigation, request, ignored);
        let edge_kinds = navigation.path_edge_kinds(&path_cells);
        let path = native_path(&path_cells);
        result.path = path.as_ptr();
        result.path_len = path.len();
        result.edges = edge_kinds.as_ptr();
        result.edges_len = edge_kinds.len();
        (result.next_edge_kind, result.next_jump_departure) = next_edge(
            session,
            request.grid_id,
            navigation,
            &path_cells,
            &edge_kinds,
        )?;
        self.borrowed.hold((path, edge_kinds));
        Ok(result)
    }

    /// The step [`Self::evaluate_navigation`] takes, without its path.
    pub(super) fn evaluate_navigation_waypoint(
        &mut self,
        request: NativeNavigationStepRequest,
    ) -> Result<NativeNavigationWaypointReadout, CsharpEngineServicesError> {
        let ignored = unsafe {
            borrowed_slice(
                request.ignored_areas,
                request.ignored_areas_len,
                "navigation waypoint ignored areas",
            )
        }?;
        let session = self.planar_session(request.session, request.grid_id)?;
        let Some(navigation) = session.grid(request.grid_id) else {
            return Ok(NativeNavigationWaypointReadout {
                outcome: NativeNavigationPathOutcome::ProjectionUnavailable,
                ..Default::default()
            });
        };
        let (step, path) =
            evaluate_navigation_step_facts_with(session, navigation, request, ignored);
        let next = &path[..path.len().min(2)];
        let (next_edge_kind, next_jump_departure) = next_edge(
            session,
            request.grid_id,
            navigation,
            next,
            &navigation.path_edge_kinds(next),
        )?;
        Ok(NativeNavigationWaypointReadout {
            outcome: step.outcome,
            next_waypoint: step.next_waypoint,
            next_path_cell: step.next_path_cell,
            next_edge_kind,
            next_jump_departure,
            path_cells: u32::try_from(path.len()).unwrap_or(u32::MAX),
            reached: step.reached,
            visited: step.visited,
            navigation_revision: step.navigation_revision,
            projection_hash: step.projection_hash,
            nearest_present: step.nearest_present,
            nearest_cell: step.nearest_cell,
            nearest: step.nearest,
            start: step.start,
        })
    }
}

/// How the second path cell is reached and, for a jump, when to hold toward it.
fn next_edge(
    session: &SpatialSession,
    grid_id: u64,
    navigation: &NavigationState,
    path: &[VoxelCoord],
    kinds: &[NativeNavigationPathEdge],
) -> Result<(NativeNavigationEdgeKind, f32), CsharpEngineServicesError> {
    let kind = kinds.get(1).map(|edge| edge.kind).unwrap_or_default();
    let departure = match kind {
        NativeNavigationEdgeKind::Jump => next_jump_departure(session, grid_id, navigation, path)?,
        _ => 0.0,
    };
    Ok((kind, departure))
}

/// When the mover, standing on the first path cell's support, holds toward
/// the second after jumping, as the derivation's jump model plans it.
pub(super) fn next_jump_departure(
    session: &SpatialSession,
    grid_id: u64,
    navigation: &NavigationState,
    path: &[VoxelCoord],
) -> Result<f32, CsharpEngineServicesError> {
    let (Some(cache), &[from, to, ..]) = (session.grid_cache(grid_id), path) else {
        return Ok(0.0);
    };
    let [from, to] = [from, to].map(|cell| navigation.standing_place(cell));
    let policy = &cache.key().policy;
    let plan = collision_navigation::jump_plan((&*session.scene).into(), policy, from, to)
        .map_err(collision_navigation::projection_error)?;
    Ok(plan.departure as f32)
}

#[cfg(test)]
pub(super) fn evaluate_navigation_step_facts(
    session: &SpatialSession,
    navigation: &NavigationState,
    request: NativeNavigationStepRequest,
) -> (NativeNavigationStepResult, Vec<VoxelCoord>) {
    let ignored = unsafe {
        borrowed_slice(
            request.ignored_areas,
            request.ignored_areas_len,
            "navigation step ignored areas",
        )
    }
    .unwrap_or(&[]);
    evaluate_navigation_step_facts_with(session, navigation, request, ignored)
}

fn evaluate_navigation_step_facts_with(
    session: &SpatialSession,
    navigation: &NavigationState,
    request: NativeNavigationStepRequest,
    ignored: &[u64],
) -> (NativeNavigationStepResult, Vec<VoxelCoord>) {
    let from = native_vec3_value(request.from);
    let target = native_vec3_value(request.target);
    if !finite_vec3(from) || !finite_vec3(target) {
        return (
            navigation_step_failure(navigation, NativeNavigationPathOutcome::NonFinitePosition),
            Vec::new(),
        );
    }
    if !request.max_step_units.is_finite() || request.max_step_units <= 0.0 {
        return (
            navigation_step_failure(navigation, NativeNavigationPathOutcome::InvalidStep),
            Vec::new(),
        );
    }
    let overlay = navigation.traversal_without(ignored);
    let [start, goal] = [from, target]
        .map(|end| navigation_ends::route_end(session, navigation, request.grid_id, &overlay, end));
    let failed = |outcome| NativeNavigationStepResult {
        start: starting_place(navigation, &overlay, start),
        ..navigation_step_failure(navigation, outcome)
    };
    // Evaluation is the read-only route used by assisted movement. It must use
    // the same retained traversal overlay as the weighted full-path query so
    // product-owned door or hazard facts cannot be bypassed by a pure step.
    let query = NavPathQuery {
        start,
        goal,
        max_visited: request.max_visited as usize,
    };
    let path = navigation.edge_admission.as_ref().map_or_else(
        || {
            find_path_with_traversal_policy(
                &navigation.projection,
                &overlay,
                query,
                navigation.policy,
            )
        },
        |edges| {
            find_path_with_traversal_and_edge_admission(
                &navigation.projection,
                &overlay,
                edges,
                navigation.components.as_ref(),
                query,
                navigation.policy,
            )
        },
    );
    let path = match path {
        Ok(path) => path,
        Err(error) => return (failed(weighted_navigation_outcome(error)), Vec::new()),
    };
    if path.outcome == NavPathOutcome::NoPath {
        let mut failure = failed(NativeNavigationPathOutcome::NoPath);
        failure.visited = path.visited as u32;
        if let Some(nearest) = path.nearest {
            failure.nearest_present = true;
            failure.nearest_cell = native_nav_cell(nearest);
            failure.nearest = native_vec3(navigation.cell_center(nearest));
        }
        return (failure, Vec::new());
    }
    let next_cell = path.path.get(1).copied().unwrap_or(start);
    let step_target = if next_cell == goal {
        target
    } else {
        navigation.cell_center(next_cell)
    };
    let movement = propose_direct_nav_movement(DirectNavMovementRequest {
        from,
        target: step_target,
        max_step_units: request.max_step_units,
    });
    let Ok(movement) = movement else {
        // An intermediate cell centre carries an unbounded content support
        // height, so the computed step target can still be non-finite.
        return (
            failed(NativeNavigationPathOutcome::NonFinitePosition),
            Vec::new(),
        );
    };
    (
        NativeNavigationStepResult {
            outcome: NativeNavigationPathOutcome::Reached,
            next_waypoint: native_vec3(movement.next_waypoint),
            next_path_cell: native_nav_cell(next_cell),
            reached: u32::from(next_cell == goal && movement.reached),
            visited: path.visited as u32,
            navigation_revision: navigation.revision,
            projection_hash: navigation.projection_hash(),
            start: starting_place(navigation, &overlay, start),
            ..Default::default()
        },
        path.path,
    )
}

/// Where a body stands in the cell a route starts in, if that is open.
fn starting_place(
    navigation: &NavigationState,
    overlay: &NavTraversalOverlay,
    start: VoxelCoord,
) -> NativeVec3 {
    if navigation.is_open_under(start, overlay) {
        native_vec3(navigation.cell_center(start))
    } else {
        NativeVec3::default()
    }
}

pub(super) unsafe extern "C" fn request_navigation_path(
    context: *mut c_void,
    request: *const NativeNavigationPathRequest,
    readout: *mut NativeNavigationPathResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.request_navigation_path(*request),
    )
}

pub(super) unsafe extern "C" fn request_weighted_navigation_path(
    context: *mut c_void,
    request: *const NativeNavigationWeightedPathRequest,
    readout: *mut NativeNavigationWeightedPathResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.request_weighted_navigation_path(*request),
    )
}

pub(super) unsafe extern "C" fn request_volumetric_navigation_path(
    context: *mut c_void,
    request: NativeNavigationVolumetricPathRequest,
    readout: *mut NativeNavigationPathResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.request_volumetric_navigation_path(request),
    )
}

pub(super) unsafe extern "C" fn request_weighted_volumetric_navigation_path(
    context: *mut c_void,
    request: NativeNavigationVolumetricWeightedPathRequest,
    readout: *mut NativeNavigationVolumetricWeightedPathResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeSpatialBridge| {
            bridge.request_weighted_volumetric_navigation_path(request)
        },
    )
}

pub(super) unsafe extern "C" fn evaluate_navigation_step(
    context: *mut c_void,
    request: *const NativeNavigationStepRequest,
    receipt: *mut NativeNavigationStepResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        receipt,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.evaluate_navigation(*request),
    )
}

pub(super) unsafe extern "C" fn evaluate_navigation_waypoint(
    context: *mut c_void,
    request: *const NativeNavigationStepRequest,
    readout: *mut NativeNavigationWaypointReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.evaluate_navigation_waypoint(*request),
    )
}

fn weighted_navigation_outcome(error: WeightedNavPathError) -> NativeNavigationPathOutcome {
    match error {
        WeightedNavPathError::InvalidQueryBudget => NativeNavigationPathOutcome::InvalidQueryBudget,
        WeightedNavPathError::StartNotWalkable { .. } => {
            NativeNavigationPathOutcome::StartNotWalkable
        }
        WeightedNavPathError::GoalNotWalkable { .. } => {
            NativeNavigationPathOutcome::GoalNotWalkable
        }
        WeightedNavPathError::StartBlocked { .. } => NativeNavigationPathOutcome::StartBlocked,
        WeightedNavPathError::GoalBlocked { .. } => NativeNavigationPathOutcome::GoalBlocked,
        WeightedNavPathError::CostOverflow => NativeNavigationPathOutcome::CostOverflow,
    }
}

fn weighted_volumetric_navigation_outcome(
    error: WeightedVolumetricNavPathError,
) -> NativeNavigationPathOutcome {
    match error {
        WeightedVolumetricNavPathError::InvalidAgentVolume => {
            NativeNavigationPathOutcome::InvalidAgentVolume
        }
        WeightedVolumetricNavPathError::InvalidQueryBudget => {
            NativeNavigationPathOutcome::InvalidQueryBudget
        }
        WeightedVolumetricNavPathError::StartNotTraversable { .. } => {
            NativeNavigationPathOutcome::StartNotTraversable
        }
        WeightedVolumetricNavPathError::GoalNotTraversable { .. } => {
            NativeNavigationPathOutcome::GoalNotTraversable
        }
        WeightedVolumetricNavPathError::StartBlocked { .. } => {
            NativeNavigationPathOutcome::StartBlocked
        }
        WeightedVolumetricNavPathError::GoalBlocked { .. } => {
            NativeNavigationPathOutcome::GoalBlocked
        }
        WeightedVolumetricNavPathError::CostOverflow => NativeNavigationPathOutcome::CostOverflow,
    }
}

fn volumetric_navigation_outcome(error: VolumetricNavError) -> NativeNavigationPathOutcome {
    match error {
        VolumetricNavError::InvalidAgentVolume => NativeNavigationPathOutcome::InvalidAgentVolume,
        VolumetricNavError::InvalidQueryBudget => NativeNavigationPathOutcome::InvalidQueryBudget,
        VolumetricNavError::StartNotTraversable { .. } => {
            NativeNavigationPathOutcome::StartNotTraversable
        }
        VolumetricNavError::GoalNotTraversable { .. } => {
            NativeNavigationPathOutcome::GoalNotTraversable
        }
    }
}

fn native_path(path: &[VoxelCoord]) -> Box<[NativePlanarNavCell]> {
    path.iter().copied().map(native_nav_cell).collect()
}

fn navigation_step_failure(
    navigation: &NavigationState,
    outcome: NativeNavigationPathOutcome,
) -> NativeNavigationStepResult {
    NativeNavigationStepResult {
        outcome,
        navigation_revision: navigation.revision,
        projection_hash: navigation.projection_hash(),
        ..Default::default()
    }
}
