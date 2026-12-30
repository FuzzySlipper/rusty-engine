use super::*;
use crate::spatial::content_residency::{quarter_turned_cell, quarter_turned_point};

/// The composition's navigation at `revision` composed whole: one planar
/// projection over the base artifact's cells and every placed artifact's,
/// moved by its offset. A cell two artifacts both declare takes the higher
/// support. All must share the grid's cell size and one level quantum.
/// Residency recomposes only the cells it changes; tests hold that to this.
fn compose_content_navigation<'a>(
    grid: VoxelGridSpec,
    max_step_cells: u8,
    grid_origin: [f64; 3],
    revision: u64,
    base: Option<&'a ContentNavigationCells>,
    placed: impl IntoIterator<Item = &'a PlacedContentArtifact>,
) -> Result<NavigationState, CsharpEngineServicesError> {
    let mut supports: BTreeMap<VoxelCoord, f64> = BTreeMap::new();
    let mut cell_centers: BTreeMap<VoxelCoord, [f64; 2]> = BTreeMap::new();
    let mut has_continuous_horizontal_translation = false;
    let mut level_quantum = None;
    let layers = base
        .map(|cells| (cells, [0; 3], 0, [0.0; 3]))
        .into_iter()
        .chain(placed.into_iter().map(|placed| {
            (
                &placed.content.navigation,
                placed.offset,
                placed.turns,
                placed.translation,
            )
        }));
    for (cells, [column, level, row], turns, [translation_x, translation_y, translation_z]) in
        layers
    {
        if cells.cell_size != grid.voxel_size()
            || level_quantum.is_some_and(|quantum| quantum != cells.level_quantum)
        {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SPATIAL_CONTENT_NAVIGATION_GRID",
                "composed spatial artifacts must share one navigation cell size and level quantum",
            ));
        }
        level_quantum = Some(cells.level_quantum);
        let rise = level as f64 * cells.level_quantum + translation_y;
        for (cell, support) in &cells.cells {
            let [x, z] = quarter_turned_cell([cell.x, cell.z], turns);
            let at = VoxelCoord::new(x + column, cell.y + level, z + row);
            let local_center = [
                (cell.x as f64 + 0.5) * cells.cell_size,
                (cell.z as f64 + 0.5) * cells.cell_size,
            ];
            let [turned_center_x, turned_center_z] = quarter_turned_point(local_center, turns);
            let center = [
                turned_center_x + column as f64 * cells.cell_size + translation_x,
                turned_center_z + row as f64 * cells.cell_size + translation_z,
            ];
            let grid_center = grid.voxel_center_world(at);
            has_continuous_horizontal_translation |= (center[0] - grid_center.x).abs()
                > f64::EPSILON
                || (center[1] - grid_center.z).abs() > f64::EPSILON;
            let support = support + rise;
            if supports.get(&at).is_none_or(|current| support > *current) {
                supports.insert(at, support);
                cell_centers.insert(at, center);
            }
        }
    }
    let projection = NavProjection::from_walkable_cells(grid, supports.keys().copied());
    let stands = supports.iter().map(|(&cell, &height)| {
        let place = cell_centers[&cell];
        (cell, Stand { height, place })
    });
    Ok(NavigationState {
        source: NavigationSource::HostWalkableCells,
        traversal: NavigationRules::default(),
        projection_hash: projection.projection_hash(),
        projection,
        policy: PlanarNavNeighborPolicy {
            max_step_cells,
            diagonal: false,
            long_diagonals: false,
        },
        edge_admission: None,
        components: None,
        agent_height_voxels: 0,
        require_solid_floor: false,
        volumetric_traversal: VolumetricNavTraversalOverlay::empty(),
        vertical_mapping: Some(NavigationVerticalMapping::new(
            level_quantum.unwrap_or(1.0),
            ColumnTable::new(stands),
            has_continuous_horizontal_translation,
            None,
            true,
            grid,
        )),
        revision,
        grid_origin,
        edge_kinds: None,
    })
}

/// Everything a composed navigation answers queries from.
#[allow(clippy::type_complexity)]
fn composed_navigation_view(
    navigation: &NavigationState,
) -> (
    (
        VoxelGridSpec,
        u64,
        Vec<VoxelCoord>,
        u8,
        [u64; 3],
        u64,
        NavTraversalOverlay,
    ),
    (
        u64,
        Vec<(VoxelCoord, u64, [u64; 2])>,
        bool,
        Vec<([i64; 2], VoxelCoord)>,
    ),
) {
    let vertical = navigation
        .vertical_mapping
        .as_ref()
        .expect("composed mapping");
    (
        (
            navigation.projection.grid(),
            navigation.projection_hash,
            navigation.projection.walkable_cells().collect(),
            navigation.policy.max_step_cells,
            navigation.grid_origin.map(f64::to_bits),
            navigation.revision,
            navigation.traversal().clone(),
        ),
        (
            vertical.level_quantum.to_bits(),
            vertical
                .stood_on()
                .map(|(cell, height, center)| (cell, height.to_bits(), center.map(f64::to_bits)))
                .collect(),
            vertical.has_continuous_horizontal_translation,
            vertical.centred.iter().flatten().copied().collect(),
        ),
    )
}

/// The cells a position query may answer for `position`, read from
/// every support rather than the column lookup: the nearest support
/// across, then in height, whose footprint (the integer cell, or the cell
/// around a translated centre) lies within a cell of it and whose height
/// is within a step (`max_step_cells` levels, at least one).
fn composed_position_cells(navigation: &NavigationState, position: Vec3) -> Vec<VoxelCoord> {
    let vertical = navigation.vertical_mapping.as_ref().unwrap();
    let [px, y, pz] = navigation.grid_position([position.x, position.y, position.z].map(f64::from));
    let grid = navigation.projection.grid();
    let base = grid.world_to_voxel(core_space::WorldPos::new(px, y, pz));
    let cell_size = grid.voxel_size();
    let step = f64::from(navigation.policy.max_step_cells.max(1)) * vertical.level_quantum;
    let keyed: Vec<((f64, f64), VoxelCoord)> = vertical
        .stood_on()
        .filter_map(|(cell, support, center)| {
            let [low_x, low_z] = if vertical.has_continuous_horizontal_translation {
                center.map(|center| center - cell_size * 0.5)
            } else {
                [cell.x as f64 * cell_size, cell.z as f64 * cell_size]
            };
            let across = (low_x - px)
                .max(px - (low_x + cell_size))
                .max(0.0)
                .hypot((low_z - pz).max(pz - (low_z + cell_size)).max(0.0));
            let rise = (y - support).abs();
            (across <= cell_size && rise <= step).then_some(((across, rise), cell))
        })
        .collect();
    let Some(&(best, _)) = keyed.iter().min_by(|(left, _), (right, _)| {
        left.0.total_cmp(&right.0).then(left.1.total_cmp(&right.1))
    }) else {
        return vec![VoxelCoord::new(base.x, i64::MIN, base.z)];
    };
    keyed
        .into_iter()
        .filter(|(key, _)| *key == best)
        .map(|(_, cell)| cell)
        .collect()
}

#[test]
fn residency_recomposes_only_changed_artifacts_as_a_whole_composition_would() {
    let paths = [
        "spatial/a.json",
        "spatial/b.json",
        "spatial/c.json",
        "spatial/d.json",
        "spatial/e.json",
        "spatial/f.json",
    ];
    let mut content = crate::content::RuntimeContentBridge::new(BTreeMap::from([
        // A base with a cell it declares twice and two levels.
        (
            paths[0].to_owned(),
            spatial_artifact(
                "a",
                0.25,
                &[
                    (0, 0, 0, 0.0),
                    (1, 0, 0, 0.25),
                    (2, 0, 1, 0.5),
                    (1, 0, 0, 0.5),
                    (0, 1, 0, 0.0),
                ],
            ),
        ),
        (
            paths[1].to_owned(),
            spatial_artifact(
                "b",
                0.25,
                &[(0, 0, 0, 0.5), (1, 0, 0, 0.0), (0, 1, 0, 0.25)],
            ),
        ),
        // The same supports as the base: overlaps tie.
        (
            paths[2].to_owned(),
            spatial_artifact(
                "c",
                0.25,
                &[(0, 0, 0, 0.0), (1, 0, 0, 0.25), (0, 1, 0, 0.0)],
            ),
        ),
        // Another level quantum.
        (
            paths[3].to_owned(),
            spatial_artifact("d", 0.5, &[(0, 0, 0, 0.0)]),
        ),
        // A wider floor, and one small cell to translate beside it.
        (
            paths[4].to_owned(),
            spatial_artifact(
                "e",
                0.25,
                &(0..6)
                    .flat_map(|column| (0..6).map(move |row| (column, row, 0, 0.0)))
                    .collect::<Vec<_>>(),
            ),
        ),
        (
            paths[5].to_owned(),
            spatial_artifact("f", 0.25, &[(0, 0, 0, 0.5)]),
        ),
    ]));
    let [a, b, c, d, e, f] = paths.map(|path| open_content(&mut content, path));
    let mut bridge = RuntimeSpatialBridge::new();
    bridge.bind_content(&content);
    let session = create_session(&api(&mut bridge));
    let place =
        |id, content, [column, level, row]: [i64; 3], quarter_turns, [x, y, z]: [f32; 3]| {
            NativeSpatialContentArtifactInstance {
                id,
                content,
                column_offset: column,
                level_offset: level,
                row_offset: row,
                quarter_turns,
                translation: NativeVec3 { x, y, z },
            }
        };
    let residency = |bridge: &mut RuntimeSpatialBridge,
                     admitted: &[NativeSpatialContentArtifactInstance],
                     removed: &[u64]| {
        bridge.apply_content_artifact_residency(&NativeSpatialContentArtifactResidencyRequest {
            session,
            admitted: admitted.as_ptr(),
            admitted_len: admitted.len(),
            removed: removed.as_ptr(),
            removed_len: removed.len(),
            navigation_grid_id: 7,
            navigation_chunk_size: 8,
            navigation_max_step_cells: 1,
            deferred: false,
        })
    };
    let remove_instances = |bridge: &mut RuntimeSpatialBridge, removed: &[u64]| {
        bridge
            .apply_collision_residency(&NativeCollisionResidencyRequest {
                session,
                assets: std::ptr::null(),
                assets_len: 0,
                vertices: std::ptr::null(),
                vertices_len: 0,
                triangles: std::ptr::null(),
                triangles_len: 0,
                instances: std::ptr::null(),
                instances_len: 0,
                removed_assets: std::ptr::null(),
                removed_assets_len: 0,
                removed_instances: removed.as_ptr(),
                removed_instances_len: removed.len(),
                deferred: false,
            })
            .expect("collision residency applies");
    };
    // The installed navigation against the whole composition composed
    // afresh.
    let assert_whole = |bridge: &RuntimeSpatialBridge| {
        let session = &bridge.sessions[&session.value];
        let navigation = session.grid(0).expect("composed navigation");
        let whole = compose_content_navigation(
            navigation.projection.grid(),
            navigation.policy.max_step_cells,
            navigation.grid_origin,
            navigation.revision,
            session
                .content
                .base
                .as_ref()
                .map(|(_, content)| &content.navigation),
            session.content.placed.values(),
        )
        .expect("the composition composes");
        assert_eq!(
            composed_navigation_view(navigation),
            composed_navigation_view(&whole)
        );
        // Positions over every cell, changed or not, find what the
        // supports say they should.
        for x in (-16..72).map(|step| step as f32 * 0.25 + 0.1) {
            for z in (-16..72).map(|step| step as f32 * 0.25 + 0.1) {
                for y in [0.0, 0.3, 1.0] {
                    let position = Vec3::new(x, y, z);
                    let cell = navigation.world_cell(position);
                    assert!(
                        composed_position_cells(navigation, position).contains(&cell),
                        "{position:?} found {cell:?}"
                    );
                }
            }
        }
        navigation.projection.walkable_len()
    };
    let continuous = |bridge: &RuntimeSpatialBridge| {
        bridge.sessions[&session.value]
            .grid(0)
            .unwrap()
            .vertical_mapping
            .as_ref()
            .unwrap()
            .has_continuous_horizontal_translation
    };

    bridge
        .replace_content_artifact(&NativeSpatialContentArtifactReplaceRequest {
            session,
            content: a,
            navigation_grid_id: 7,
            navigation_chunk_size: 8,
            navigation_max_step_cells: 1,
        })
        .expect("base admits");
    assert_whole(&bridge);
    let quarter = [0.25, 0.125, 0.25];
    residency(
        &mut bridge,
        &[
            place(1, b, [1, 0, 0], 0, [0.0; 3]),
            place(2, c, [0, 0, 1], 1, [0.0; 3]),
            place(3, a, [2, 1, 0], 0, quarter),
        ],
        &[],
    )
    .unwrap();
    assert_whole(&bridge);
    assert!(continuous(&bridge));
    // Replace one, remove another, and tie with the base.
    residency(&mut bridge, &[place(2, b, [0, 0, 1], 2, [0.0; 3])], &[1]).unwrap();
    assert_whole(&bridge);
    residency(&mut bridge, &[place(4, c, [0, 0, 0], 0, [0.0; 3])], &[]).unwrap();
    assert_whole(&bridge);
    residency(&mut bridge, &[place(1, b, [1, 0, 0], 3, [0.0; 3])], &[4]).unwrap();
    assert_whole(&bridge);
    // Ties whose centres differ: the earliest layer's centre holds.
    let across = [0.25, 0.0, 0.0];
    residency(
        &mut bridge,
        &[
            place(4, c, [0, 0, 0], 0, across),
            place(7, c, [0, 0, 0], 0, [0.0; 3]),
        ],
        &[],
    )
    .unwrap();
    assert_whole(&bridge);
    residency(&mut bridge, &[place(4, c, [0, 0, 0], 0, [0.0; 3])], &[7]).unwrap();
    assert_whole(&bridge);
    residency(&mut bridge, &[place(7, c, [0, 0, 0], 0, across)], &[]).unwrap();
    assert_whole(&bridge);
    // Another grid composes it whole.
    bridge
        .apply_content_artifact_residency(&NativeSpatialContentArtifactResidencyRequest {
            session,
            admitted: std::ptr::null(),
            admitted_len: 0,
            removed: std::ptr::null(),
            removed_len: 0,
            navigation_grid_id: 8,
            navigation_chunk_size: 4,
            navigation_max_step_cells: 2,
            deferred: false,
        })
        .unwrap();
    assert_whole(&bridge);

    // A refusal changes nothing.
    let unchanged = |bridge: &RuntimeSpatialBridge| {
        let held = &bridge.sessions[&session.value];
        (
            composed_navigation_view(held.grid(0).unwrap()),
            held.navigation_revision,
            held.scene.static_mesh_collision_revision(),
            held.content.placed.keys().copied().collect::<Vec<_>>(),
            bridge.collision_source.cursor_identity(session).unwrap(),
        )
    };
    let before = unchanged(&bridge);
    assert_eq!(
        residency(&mut bridge, &[place(5, d, [5, 0, 5], 0, [0.0; 3])], &[1])
            .unwrap_err()
            .code(),
        "CSHARP_SPATIAL_CONTENT_NAVIGATION_GRID"
    );
    assert_eq!(unchanged(&bridge), before);

    // Collision residency takes out placed artifacts, then the base.
    remove_instances(&mut bridge, &[3, 7]);
    assert_whole(&bridge);
    let base_instance = bridge.sessions[&session.value]
        .content
        .base
        .as_ref()
        .unwrap()
        .1
        .asset()
        .unwrap()
        .0;
    remove_instances(&mut bridge, &[base_instance]);
    assert!(bridge.sessions[&session.value].content.base.is_none());
    assert_whole(&bridge);
    // The last translated artifact is gone: positions look up their own
    // column again.
    assert!(!continuous(&bridge));
    // A translated arrival looks them up by footprint again.
    residency(&mut bridge, &[place(6, a, [-3, 0, 0], 0, quarter)], &[]).unwrap();
    assert_whole(&bridge);
    assert!(continuous(&bridge));
    // Beside a wider aligned floor, one small translated cell arrives
    // and leaves, by content residency and by collision residency,
    // changing only its own cell.
    residency(&mut bridge, &[place(8, e, [8, 0, 8], 0, [0.0; 3])], &[6]).unwrap();
    assert!(assert_whole(&bridge) > 36);
    assert!(!continuous(&bridge));
    let small = place(9, f, [9, 1, 9], 0, [0.25, 0.0, 0.0]);
    residency(&mut bridge, &[small], &[]).unwrap();
    assert_whole(&bridge);
    assert!(continuous(&bridge));
    residency(&mut bridge, &[], &[9]).unwrap();
    assert_whole(&bridge);
    assert!(!continuous(&bridge));
    // Its centre further than the next column over.
    let small = place(9, f, [9, 1, 9], 0, [2.75, 0.0, 0.0]);
    residency(&mut bridge, &[small], &[]).unwrap();
    assert_whole(&bridge);
    remove_instances(&mut bridge, &[9]);
    assert_whole(&bridge);
    assert!(!continuous(&bridge));
    // Removing everything leaves an empty composition; another level
    // quantum may start it again.
    residency(&mut bridge, &[], &[1, 2, 4, 6, 7, 8]).unwrap();
    assert_eq!(assert_whole(&bridge), 0);
    residency(&mut bridge, &[place(5, d, [5, 0, 5], 0, [0.0; 3])], &[]).unwrap();
    assert_eq!(assert_whole(&bridge), 1);
}

/// A grid of the product's own cells laid while placed artifacts under its id
/// are still being admitted, or wait to be, comes after them and stays.
#[test]
fn host_navigation_follows_the_artifacts_placed_before_it() {
    let path = "spatial/a.json";
    let mut content = crate::content::RuntimeContentBridge::new(BTreeMap::from([(
        path.to_owned(),
        spatial_artifact("a", 0.25, &[(0, 0, 0, 0.0), (1, 0, 0, 0.0)]),
    )]));
    let artifact = open_content(&mut content, path);
    let mut bridge = RuntimeSpatialBridge::new();
    bridge.bind_content(&content);
    let session = create_session(&api(&mut bridge));
    // Two batches, so that the second waits for the first.
    for id in [1, 2] {
        let admitted = [NativeSpatialContentArtifactInstance {
            id,
            content: artifact,
            column_offset: id as i64 * 4,
            level_offset: 0,
            row_offset: 0,
            quarter_turns: 0,
            translation: NativeVec3::default(),
        }];
        bridge
            .apply_content_artifact_residency(&NativeSpatialContentArtifactResidencyRequest {
                session,
                admitted: admitted.as_ptr(),
                admitted_len: admitted.len(),
                removed: std::ptr::null(),
                removed_len: 0,
                navigation_grid_id: 7,
                navigation_chunk_size: 8,
                navigation_max_step_cells: 1,
                deferred: true,
            })
            .unwrap();
    }
    let cells = [NativePlanarNavCell { x: 40, y: 0, z: 0 }];
    for (grid_id, waits) in [(9, false), (7, true)] {
        bridge
            .replace_navigation(&NativeNavigationReplaceRequest {
                session,
                config: NativePlanarNavConfig {
                    grid_id,
                    cell_size: 16.0,
                    chunk_size: 8,
                    max_step_cells: 1,
                    steps: NativeNavigationSteps::Straight,
                },
                cells: cells.as_ptr(),
                cells_len: cells.len(),
                edges: std::ptr::null(),
                edges_len: 0,
            })
            .unwrap();
        let deferred = &bridge.sessions[&session.value].static_deferred;
        assert_eq!(deferred.is_empty(), waits, "grid {grid_id}");
    }
    bridge.settle_deferred(session).unwrap();
    let held = &bridge.sessions[&session.value];
    assert!(!held.content.active);
    for grid_id in [7, 9] {
        let walkable = held.grid(grid_id).unwrap().projection.walkable_cells();
        assert_eq!(walkable.collect::<Vec<_>>(), [VoxelCoord::new(40, 0, 0)]);
    }
}

/// Content navigation, however it arrives, replaces only the collision
/// grid on its own id: the others stand beside it, a grid id stands in
/// one place, and naming the composition's grid clears it alone.
#[test]
fn content_residency_replaces_only_its_own_grid() {
    let path = "spatial/a.json";
    for (content_grid, deferred) in [(1, false), (7, false), (1, true), (7, true)] {
        let mut content = crate::content::RuntimeContentBridge::new(BTreeMap::from([(
            path.to_owned(),
            spatial_artifact("a", 0.25, &[(0, 0, 0, 0.0), (1, 0, 0, 0.0)]),
        )]));
        let artifact = open_content(&mut content, path);
        let mut bridge = RuntimeSpatialBridge::new();
        bridge.bind_content(&content);
        let session = create_session(&api(&mut bridge));
        for grid_id in [1, 2] {
            let mut publish = collision_navigation_request(session);
            publish.config.grid_id = grid_id;
            bridge.replace_collision_navigation(&publish).unwrap();
        }
        let admitted = [NativeSpatialContentArtifactInstance {
            id: 1,
            content: artifact,
            column_offset: 0,
            level_offset: 0,
            row_offset: 0,
            quarter_turns: 0,
            translation: NativeVec3::default(),
        }];
        bridge
            .apply_content_artifact_residency(&NativeSpatialContentArtifactResidencyRequest {
                session,
                admitted: admitted.as_ptr(),
                admitted_len: admitted.len(),
                removed: std::ptr::null(),
                removed_len: 0,
                navigation_grid_id: content_grid,
                navigation_chunk_size: 8,
                navigation_max_step_cells: 1,
                deferred,
            })
            .unwrap();
        bridge.settle_deferred(session).unwrap();

        let held = |bridge: &mut RuntimeSpatialBridge| {
            let grids = bridge
                .read_navigation_grids(NativeNavigationGridsRequest { session })
                .unwrap();
            unsafe { std::slice::from_raw_parts(grids.grids, grids.grids_len) }
                .iter()
                .map(|grid| grid.grid_id)
                .collect::<Vec<_>>()
        };
        let mut all = vec![1, 2, content_grid];
        all.sort_unstable();
        all.dedup();
        assert_eq!(held(&mut bridge), all, "deferred: {deferred}");
        // A grid of the product's own cells stands beside them too, and over
        // the composition's grid it ends the composition.
        let cells = [NativePlanarNavCell::default()];
        let lay = |bridge: &mut RuntimeSpatialBridge, grid_id| {
            bridge
                .replace_navigation(&NativeNavigationReplaceRequest {
                    session,
                    config: NativePlanarNavConfig {
                        grid_id,
                        cell_size: 16.0,
                        chunk_size: 8,
                        max_step_cells: 1,
                        steps: NativeNavigationSteps::Straight,
                    },
                    cells: cells.as_ptr(),
                    cells_len: cells.len(),
                    edges: std::ptr::null(),
                    edges_len: 0,
                })
                .unwrap()
        };
        lay(&mut bridge, 9);
        all.push(9);
        assert_eq!(held(&mut bridge), all, "deferred: {deferred}");
        assert!(bridge.sessions[&session.value].content.active);
        if deferred {
            lay(&mut bridge, content_grid);
            assert_eq!(held(&mut bridge), all, "deferred: {deferred}");
            assert!(!bridge.sessions[&session.value].content.active);
        }
        bridge
            .clear_navigation(NativeNavigationClearRequest {
                session,
                grid_id: content_grid,
            })
            .unwrap();
        all.retain(|grid| *grid != content_grid);
        assert_eq!(held(&mut bridge), all, "deferred: {deferred}");
        assert!(!bridge.sessions[&session.value].content.active);
        let projection = bridge
            .read_navigation_projection(NativeNavigationProjectionReadRequest {
                session,
                grid_id: content_grid,
            })
            .unwrap();
        assert!(!projection.present, "deferred: {deferred}");
    }
}

/// A position over a column whose only support is on another level
/// stands on a neighbouring column's support within a step of its
/// height, or nowhere; never on the other level. The translated
/// footprints of a placement with a continuous translation answer the
/// same.
#[test]
fn artifact_positions_map_within_a_step_of_their_height() {
    const UPPER: f64 = 19.0;
    let upper = (UPPER / 0.25) as i64;
    let path = "spatial/levels.json";
    // Floor in columns 0, 2 and 3; column 1 holds only a support 19 m
    // up; columns 5 and 6 hold only supports up there, with nothing in
    // column 4.
    let mut content = crate::content::RuntimeContentBridge::new(BTreeMap::from([(
        path.to_owned(),
        spatial_artifact(
            "levels",
            0.25,
            &[
                (0, 0, 0, 0.0),
                (1, 0, upper, UPPER),
                (2, 0, 0, 0.0),
                (3, 0, 0, 0.0),
                (5, 0, upper, UPPER),
                (6, 0, upper, UPPER),
            ],
        ),
    )]));
    let artifact = open_content(&mut content, path);
    for shift in [0.0, 0.25] {
        let mut bridge = RuntimeSpatialBridge::new();
        bridge.bind_content(&content);
        let session = create_session(&api(&mut bridge));
        let admitted = [NativeSpatialContentArtifactInstance {
            id: 1,
            content: artifact,
            column_offset: 0,
            level_offset: 0,
            row_offset: 0,
            quarter_turns: 0,
            translation: NativeVec3 {
                x: shift as f32,
                y: 0.0,
                z: 0.0,
            },
        }];
        bridge
            .apply_content_artifact_residency(&NativeSpatialContentArtifactResidencyRequest {
                session,
                admitted: admitted.as_ptr(),
                admitted_len: admitted.len(),
                removed: std::ptr::null(),
                removed_len: 0,
                navigation_grid_id: 7,
                navigation_chunk_size: 8,
                navigation_max_step_cells: 2,
                deferred: false,
            })
            .unwrap();
        let navigation = bridge.sessions[&session.value].grid(0).unwrap();
        assert_eq!(
            navigation
                .vertical_mapping
                .as_ref()
                .unwrap()
                .has_continuous_horizontal_translation,
            shift != 0.0
        );
        let step = |bridge: &mut RuntimeSpatialBridge, from: f64, target: f64| {
            let at = |x: f64| NativeVec3 {
                x: (x + shift) as f32,
                y: 0.02,
                z: 0.5,
            };
            let result = bridge
                .evaluate_navigation(NativeNavigationStepRequest {
                    session,
                    from: at(from),
                    target: at(target),
                    max_step_units: 0.5,
                    max_visited: 64,
                    grid_id: 0,
                    ..Default::default()
                })
                .unwrap();
            let first = (result.path_len > 0)
                .then(|| unsafe { *result.path })
                .map(|cell| [cell.x, cell.y, cell.z]);
            (result.outcome, first)
        };

        // Standing in column 1, a quarter metre from column 2's floor,
        // the walker starts on that floor and reaches column 3.
        assert_eq!(
            step(&mut bridge, 1.75, 3.5),
            (NativeNavigationPathOutcome::Reached, Some([2, 0, 0])),
            "shift {shift}"
        );
        // Standing on the floor, column 1 is the floor beside it too.
        assert_eq!(
            step(&mut bridge, 3.5, 1.75).0,
            NativeNavigationPathOutcome::Reached,
            "shift {shift}"
        );
        // In column 5 no floor lies within a cell: not walkable, at
        // either end.
        assert_eq!(
            step(&mut bridge, 5.5, 3.5).0,
            NativeNavigationPathOutcome::StartNotWalkable,
            "shift {shift}"
        );
        assert_eq!(
            step(&mut bridge, 3.5, 5.5).0,
            NativeNavigationPathOutcome::GoalNotWalkable,
            "shift {shift}"
        );
    }
}

/// A spatial content artifact: a strip of `columns` walkable cells of
/// `cell_size` floored by two triangles.
fn content_strip(columns: usize, cell_size: f64) -> crate::ContentBytes {
    let cells: Vec<String> = (0..columns)
        .map(|column| {
            format!(
                r#"{{"column":{column},"row":0,"level":0,"supportHeight":0.0,"walkable":true}}"#
            )
        })
        .collect();
    let length = columns as f64 * cell_size;
    crate::ContentBytes::from(format!(
        r#"{{"schemaVersion":1,"staticMeshArtifactId":"mesh/strip","bounds":{{"min":[0.0,-1.0,0.0],"max":[{length},1.0,{cell_size}]}},"collision":{{"positions":[[0.0,0.0,0.0],[{length},0.0,0.0],[0.0,0.0,{cell_size}],[{length},0.0,{cell_size}]],"triangles":[[0,1,2],[1,3,2]]}},"navigation":{{"id":"navigation/strip","config":{{"schemaVersion":1,"cellSize":{cell_size},"levelQuantum":0.25,"maximumSlopeDegrees":45.0,"requiredHeadroom":1.0,"supportProbeDrop":0.1}},"cells":[{}]}}}}"#,
        cells.join(",")
    ).into_bytes())
}

#[test]
fn deferred_content_residency_installs_as_the_synchronous_calls_leave_it() {
    let paths = [
        "spatial/long.json",
        "spatial/short.json",
        "spatial/coarse.json",
    ];
    let mut content = crate::content::RuntimeContentBridge::new(BTreeMap::from([
        (paths[0].to_owned(), content_strip(400, 1.0)),
        (paths[1].to_owned(), content_strip(40, 1.0)),
        (paths[2].to_owned(), content_strip(40, 2.0)),
    ]));
    let open = |content: &mut crate::content::RuntimeContentBridge, path: &str| {
        let api = crate::content::api(content);
        let mut reference = NativeContentReferenceHandle::default();
        assert_eq!(
            unsafe {
                (api.open_reference)(
                    api.context,
                    &NativeContentOpenRequest {
                        path: NativeUtf8Slice {
                            bytes: path.as_ptr(),
                            len: path.len(),
                        },
                    },
                    &mut reference,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        reference
    };
    let [long, short, coarse] = paths.map(|path| open(&mut content, path));
    let (mut sync, mut deferred) = (RuntimeSpatialBridge::new(), RuntimeSpatialBridge::new());
    sync.bind_content(&content);
    deferred.bind_content(&content);
    let sink =
        RuntimeDiagnosticsSink::new(runtime_diagnostics::RuntimeDiagnosticsConfig::default())
            .unwrap();
    deferred.bind_diagnostics_sink(sink.clone());
    let config = NativeSpatialSessionConfig {
        collision_voxel_size: 1.0,
        collision_chunk_size: 8,
        voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
    };
    let session = sync.create(config).unwrap();
    assert_eq!(deferred.create(config).unwrap(), session);
    let place = |id, content, column_offset, quarter_turns| NativeSpatialContentArtifactInstance {
        id,
        content,
        column_offset,
        level_offset: 0,
        row_offset: 4,
        quarter_turns,
        translation: NativeVec3 {
            x: 0.0,
            y: 0.5,
            z: 0.0,
        },
    };
    let residency = |bridge: &mut RuntimeSpatialBridge,
                     admitted: &[NativeSpatialContentArtifactInstance],
                     removed: &[u64],
                     deferred: bool| {
        bridge.apply_content_artifact_residency(&NativeSpatialContentArtifactResidencyRequest {
            session,
            admitted: admitted.as_ptr(),
            admitted_len: admitted.len(),
            removed: removed.as_ptr(),
            removed_len: removed.len(),
            navigation_grid_id: 7,
            navigation_chunk_size: 8,
            navigation_max_step_cells: 1,
            deferred,
        })
    };
    let read = |bridge: &mut RuntimeSpatialBridge| {
        bridge
            .read_collision_residency(NativeCollisionResidencyReadRequest { session })
            .unwrap()
    };
    // What queries see: the navigation and collision live now.
    let live = |bridge: &RuntimeSpatialBridge| {
        let session = &bridge.sessions[&session.value];
        let navigation = session.grid(0);
        let projection = session.scene.static_mesh_projection();
        (
            navigation.map(|navigation| {
                (
                    navigation.projection.walkable_len(),
                    navigation.projection_hash,
                    navigation.revision,
                )
            }),
            session.navigation_revision,
            (projection.instance_count(), projection.projection_hash()),
            session.content.placed.keys().copied().collect::<Vec<_>>(),
            session.content.cells.layers.len(),
        )
    };
    let hit_at = |bridge: &RuntimeSpatialBridge, x: f64, z: f64| {
        bridge.sessions[&session.value]
            .scene
            .raycast_world([x, 10.0, z], [0.0, -1.0, 0.0], 20.0)
            .is_some()
    };

    // Two placements, one turned, then a removal and a refused
    // placement while they are in flight: nothing is live until a call
    // installs them, and then they leave what the synchronous calls do.
    let receipt = residency(
        &mut deferred,
        &[place(1, long, 0, 0), place(2, short, 500, 2)],
        &[],
        true,
    )
    .unwrap();
    assert_eq!((receipt.deferred_batch, receipt.instance_count), (1, 0));
    residency(
        &mut sync,
        &[place(1, long, 0, 0), place(2, short, 500, 2)],
        &[],
        false,
    )
    .unwrap();
    // A deferred collision batch may not take out a placement still in
    // flight.
    let refusal =
        collision_residency(&mut deferred, session, &[], &[], &[], &[2], 0.0, true).unwrap_err();
    assert_eq!(refusal.code(), "CSHARP_COLLISION_DEFERRED_CONTENT");
    let receipt = residency(&mut deferred, &[place(3, short, 700, 1)], &[1], true).unwrap();
    assert_eq!(receipt.deferred_batch, 2);
    residency(&mut sync, &[place(3, short, 700, 1)], &[1], false).unwrap();
    let refused = residency(&mut deferred, &[place(4, coarse, 900, 0)], &[], true).unwrap();
    assert_eq!(
        residency(&mut sync, &[place(4, coarse, 900, 0)], &[], false)
            .unwrap_err()
            .code(),
        "CSHARP_SPATIAL_CONTENT_NAVIGATION_GRID"
    );
    assert!(deferred.sessions[&session.value].grid(0).is_none());
    assert!(!hit_at(&deferred, 100.5, 4.5));
    let reading = read(&mut deferred);
    assert_eq!((reading.pending_batches, reading.completed_batch), (3, 0));
    settle_collision(&mut deferred, session);
    let reading = read(&mut deferred);
    assert_eq!(
        (
            reading.completed_batch,
            reading.refused_batches,
            reading.last_refused_batch
        ),
        (refused.deferred_batch, 1, refused.deferred_batch)
    );
    // Nobody waits on its receipt, so the refusal is reported to the
    // host's diagnostics.
    let reported = sink.snapshot().events;
    assert!(reported
        .iter()
        .any(|event| event.code() == "CSHARP_COLLISION_RESIDENCY_DEFERRED"));
    assert_eq!(live(&deferred), live(&sync));
    // The first went with the removal; the second is turned a half turn
    // and the third a quarter turn about their origins.
    assert!(!hit_at(&deferred, 100.5, 4.5));
    assert!(hit_at(&deferred, 480.5, 3.5));
    assert!(hit_at(&deferred, 700.5, -10.0));

    // A synchronous change after a deferred one installs it first; the
    // refused batch handed the composition back whole, so later
    // placements recompose from it.
    residency(&mut deferred, &[place(5, long, 1000, 3)], &[], true).unwrap();
    residency(&mut deferred, &[], &[3], false).unwrap();
    residency(&mut sync, &[place(5, long, 1000, 3)], &[], false).unwrap();
    residency(&mut sync, &[], &[3], false).unwrap();
    assert_eq!(read(&mut deferred).pending_batches, 0);
    assert_eq!(live(&deferred), live(&sync));
    let navigation = deferred.sessions[&session.value].grid(0).unwrap();
    let whole = deferred.sessions[&session.value].content.cells.navigation(
        navigation.projection.grid(),
        1,
        navigation.grid_origin,
        navigation.revision,
        0.25,
    );
    assert_eq!(whole.projection_hash, navigation.projection_hash);
}
