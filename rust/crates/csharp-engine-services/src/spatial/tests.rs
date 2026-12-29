mod character;
mod character_continuation;
mod collision_residency;
mod content_artifacts;
mod content_residency;
mod deferred_navigation;
mod doors;
mod heightfield_collider;
mod navigation_boxes;
mod navigation_grids;
mod navigation_paths;
mod navigation_solids;
mod queries;
mod triggers;
mod vegetation_collider;

use super::*;
pub(super) use navigation_grids::commit_world_origin;

fn utf8(value: &str) -> NativeUtf8Slice {
    NativeUtf8Slice {
        bytes: value.as_ptr(),
        len: value.len(),
    }
}

fn copied_utf8(value: NativeUtf8Slice) -> String {
    // SAFETY: this test copies the receipt before its exact Spatial backing
    // release, which is the generated binding's required lifetime rule.
    unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(value.bytes, value.len)) }
        .to_owned()
}

fn create_session(api: &NativeSpatialApi) -> NativeSpatialSessionHandle {
    let mut session = NativeSpatialSessionHandle::default();
    assert_eq!(
        unsafe {
            (api.create_session)(
                api.context,
                NativeSpatialSessionConfig {
                    collision_voxel_size: 1.0,
                    collision_chunk_size: 16,
                    voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                },
                &mut session,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    session
}

fn navigation_step_request(
    session: NativeSpatialSessionHandle,
    max_visited: u32,
) -> NativeNavigationStepRequest {
    NativeNavigationStepRequest {
        session,
        from: NativeVec3 {
            x: 0.5,
            y: 0.5,
            z: 0.5,
        },
        target: NativeVec3 {
            x: 2.5,
            y: 0.5,
            z: 0.5,
        },
        max_step_units: 0.5,
        max_visited,
        grid_id: 0,
        ..Default::default()
    }
}

/// The waypoint call answers as the step does, but for the path itself.
pub(super) fn assert_waypoint_matches_step(
    bridge: &mut RuntimeSpatialBridge,
    request: NativeNavigationStepRequest,
) -> NativeNavigationWaypointReadout {
    let step = bridge.evaluate_navigation(request).unwrap();
    let waypoint = bridge.evaluate_navigation_waypoint(request).unwrap();
    let expected = NativeNavigationWaypointReadout {
        outcome: step.outcome,
        next_waypoint: step.next_waypoint,
        next_path_cell: step.next_path_cell,
        next_edge_kind: step.next_edge_kind,
        next_jump_departure: step.next_jump_departure,
        path_cells: step.path_len as u32,
        reached: step.reached,
        visited: step.visited,
        navigation_revision: step.navigation_revision,
        projection_hash: step.projection_hash,
        nearest_present: step.nearest_present,
        nearest_cell: step.nearest_cell,
        nearest: step.nearest,
        start: step.start,
    };
    assert_eq!(format!("{waypoint:?}"), format!("{expected:?}"));
    waypoint
}

fn collision_navigation_request(
    session: NativeSpatialSessionHandle,
) -> NativeCollisionNavigationReplaceRequest {
    NativeCollisionNavigationReplaceRequest {
        session,
        world_min: NativeVec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        world_max: NativeVec3 {
            x: 3.0,
            y: 3.0,
            z: 1.0,
        },
        config: NativeCollisionNavigationConfig {
            grid_id: 91,
            chunk_size: 8,
            maximum_cells: 32,
            ..collision_navigation::flat_config(1.0, 1, 0.25, 1.0, 45.0)
        },
        deferred: false,
    }
}

fn navigation_state_fingerprint(
    bridge: &RuntimeSpatialBridge,
    session: NativeSpatialSessionHandle,
) -> (
    u64,
    u64,
    u64,
    NavTraversalOverlay,
    VolumetricNavTraversalOverlay,
    u64,
) {
    let session = bridge.sessions.get(&session.value).expect("live session");
    let navigation = session.grid(0).expect("installed navigation");
    (
        session.navigation_revision,
        navigation.revision,
        navigation.projection_hash(),
        navigation.traversal().clone(),
        navigation.volumetric_traversal.clone(),
        session.scene.static_mesh_collision_revision(),
    )
}

/// A spatial content artifact of 1 m cells `(column, row, level,
/// support)` at `level_quantum`, floored by two triangles.
fn spatial_artifact(
    name: &str,
    level_quantum: f64,
    cells: &[(i64, i64, i64, f64)],
) -> crate::ContentBytes {
    let width = cells.iter().map(|cell| cell.0 + 1).max().unwrap_or(1);
    let depth = cells.iter().map(|cell| cell.1 + 1).max().unwrap_or(1);
    let cells: Vec<String> = cells
        .iter()
        .map(|(column, row, level, support)| {
            format!(r#"{{"column":{column},"row":{row},"level":{level},"supportHeight":{support:?},"walkable":true}}"#)
        })
        .collect();
    crate::ContentBytes::from(format!(
        r#"{{"schemaVersion":1,"staticMeshArtifactId":"mesh/{name}","bounds":{{"min":[0.0,-1.0,0.0],"max":[{width}.0,1.0,{depth}.0]}},"collision":{{"positions":[[0.0,0.0,0.0],[{width}.0,0.0,0.0],[0.0,0.0,{depth}.0],[{width}.0,0.0,{depth}.0]],"triangles":[[0,1,2],[1,3,2]]}},"navigation":{{"id":"navigation/{name}","config":{{"schemaVersion":1,"cellSize":1.0,"levelQuantum":{level_quantum:?},"maximumSlopeDegrees":45.0,"requiredHeadroom":1.0,"supportProbeDrop":0.1}},"cells":[{}]}}}}"#,
        cells.join(",")
    ).into_bytes())
}

fn open_content(
    content: &mut crate::content::RuntimeContentBridge,
    path: &str,
) -> NativeContentReferenceHandle {
    let api = crate::content::api(content);
    let mut reference = NativeContentReferenceHandle::default();
    assert_eq!(
        unsafe {
            (api.open_reference)(
                api.context,
                &NativeContentOpenRequest { path: utf8(path) },
                &mut reference,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    reference
}

/// Square floor tiles of `n` × `n` quads, one asset a tile, as a terrain
/// window admits them: the tile's id, its vertices and its triangles.
fn floor_tiles(
    ids: &[u64],
    n: u32,
    lift: f32,
) -> (
    Vec<NativeStaticMeshAsset>,
    Vec<NativeVec3>,
    Vec<NativeTriangle>,
) {
    let (mut assets, mut vertices, mut triangles) = (Vec::new(), Vec::new(), Vec::new());
    for &id in ids {
        let (first_vertex, first_triangle) = (vertices.len() as u32, triangles.len() as u32);
        for z in 0..=n {
            for x in 0..=n {
                vertices.push(NativeVec3 {
                    x: x as f32 + id as f32 * n as f32,
                    y: id as f32 * 0.01 + lift,
                    z: z as f32,
                });
            }
        }
        for z in 0..n {
            for x in 0..n {
                let corner = z * (n + 1) + x;
                triangles.push(NativeTriangle {
                    a: corner,
                    b: corner + n + 1,
                    c: corner + 1,
                });
                triangles.push(NativeTriangle {
                    a: corner + 1,
                    b: corner + n + 1,
                    c: corner + n + 2,
                });
            }
        }
        assets.push(NativeStaticMeshAsset {
            id,
            mesh_resource: NativeMeshResourceReference { value: 0 },
            first_vertex,
            vertex_count: (n + 1) * (n + 1),
            first_triangle,
            triangle_count: 2 * n * n,
        });
    }
    (assets, vertices, triangles)
}

fn placed(id: u64, asset: u64) -> NativeStaticMeshInstance {
    NativeStaticMeshInstance {
        id,
        asset,
        transform: NativeTransform {
            translation: NativeVec3::default(),
            rotation: NativeQuat {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 1.0,
            },
            scale: NativeVec3 {
                x: 1.0,
                y: 1.0,
                z: 1.0,
            },
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn collision_residency(
    bridge: &mut RuntimeSpatialBridge,
    session: NativeSpatialSessionHandle,
    tiles: &[u64],
    instances: &[NativeStaticMeshInstance],
    removed_assets: &[u64],
    removed_instances: &[u64],
    lift: f32,
    deferred: bool,
) -> Result<NativeCollisionReplaceReceipt, CsharpEngineServicesError> {
    let (assets, vertices, triangles) = floor_tiles(tiles, 16, lift);
    bridge.apply_collision_residency(&NativeCollisionResidencyRequest {
        session,
        assets: assets.as_ptr(),
        assets_len: assets.len(),
        vertices: vertices.as_ptr(),
        vertices_len: vertices.len(),
        triangles: triangles.as_ptr(),
        triangles_len: triangles.len(),
        instances: instances.as_ptr(),
        instances_len: instances.len(),
        removed_assets: removed_assets.as_ptr(),
        removed_assets_len: removed_assets.len(),
        removed_instances: removed_instances.as_ptr(),
        removed_instances_len: removed_instances.len(),
        deferred,
    })
}

/// Begin calls until the session's deferred batches are done.
fn settle_collision(bridge: &mut RuntimeSpatialBridge, session: NativeSpatialSessionHandle) {
    while bridge
        .read_collision_residency(NativeCollisionResidencyReadRequest { session })
        .unwrap()
        .pending_batches
        > 0
    {
        bridge.settle_deferred_residency();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}
