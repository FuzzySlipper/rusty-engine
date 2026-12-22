use super::*;

fn replace_navigation(
    api: &NativeSpatialApi,
    session: NativeSpatialSessionHandle,
    cells: &[NativePlanarNavCell],
) {
    let mut receipt = NativeNavigationReplaceReceipt::default();
    assert_eq!(
        unsafe {
            (api.replace_navigation)(
                api.context,
                &NativeNavigationReplaceRequest {
                    session,
                    config: NativePlanarNavConfig {
                        grid_id: 1,
                        cell_size: 1.0,
                        chunk_size: 8,
                        max_step_cells: 1,
                    },
                    cells: cells.as_ptr(),
                    cells_len: cells.len(),
                },
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
}

#[test]
fn evaluate_navigation_step_returns_typed_facts_without_retained_state_mutation() {
    let mut bridge = RuntimeSpatialBridge::new();
    let api = api(&mut bridge);
    let session = create_session(&api);
    let cells = [
        NativePlanarNavCell { x: 0, y: 0, z: 0 },
        NativePlanarNavCell { x: 1, y: 0, z: 0 },
        NativePlanarNavCell { x: 2, y: 0, z: 0 },
    ];
    replace_navigation(&api, session, &cells);

    let retained = navigation_state_fingerprint(&bridge, session);
    let mut step = NativeNavigationStepResult::default();
    assert_eq!(
        unsafe {
            (api.evaluate_navigation_step)(
                api.context,
                navigation_step_request(session, 32),
                &mut step,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(step.outcome, NativeNavigationPathOutcome::Reached);
    // The step returns its whole path; copy it before the next call.
    let path = unsafe { std::slice::from_raw_parts(step.path, step.path_len) }.to_vec();
    assert_eq!(
        path.iter().map(|cell| cell.x).collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
    assert_eq!(step.next_path_cell.x, 1);

    let assert_unchanged = |receipt: NativeNavigationStepResult,
                            expected: NativeNavigationPathOutcome| {
        assert_eq!(receipt.outcome, expected);
        assert_eq!(navigation_state_fingerprint(&bridge, session), retained);
    };

    let mut receipt = NativeNavigationStepResult::default();
    assert_eq!(
        unsafe {
            (api.evaluate_navigation_step)(
                api.context,
                navigation_step_request(session, 32),
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_unchanged(receipt, NativeNavigationPathOutcome::Reached);

    let mut non_finite = navigation_step_request(session, 32);
    non_finite.from.x = f32::NAN;
    assert_eq!(
        unsafe {
            (api.evaluate_navigation_step)(
                api.context,
                non_finite,
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_unchanged(receipt, NativeNavigationPathOutcome::NonFinitePosition);

    // A bad step is refused before the path search: even with a budget
    // the search would refuse, the step is what is reported.
    for (max_step_units, max_visited) in [(0.0, 32), (-0.5, 32), (f32::NAN, 32), (-0.5, 0)] {
        let mut invalid_step = navigation_step_request(session, max_visited);
        invalid_step.max_step_units = max_step_units;
        assert_eq!(
            unsafe {
                (api.evaluate_navigation_step)(
                    api.context,
                    invalid_step,
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_unchanged(receipt, NativeNavigationPathOutcome::InvalidStep);
        assert_eq!(receipt.visited, 0);
    }

    assert_eq!(
        unsafe {
            (api.evaluate_navigation_step)(
                api.context,
                navigation_step_request(session, 0),
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_unchanged(receipt, NativeNavigationPathOutcome::InvalidQueryBudget);

    assert_eq!(
        unsafe {
            (api.evaluate_navigation_step)(
                api.context,
                navigation_step_request(session, 2),
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_unchanged(receipt, NativeNavigationPathOutcome::Reached);

    assert_eq!(
        unsafe {
            (api.evaluate_navigation_step)(
                api.context,
                navigation_step_request(session, 1),
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_unchanged(receipt, NativeNavigationPathOutcome::NoPath);

    let invalid_session = NativeSpatialSessionHandle { value: u64::MAX };
    assert_eq!(
        unsafe {
            (api.evaluate_navigation_step)(
                api.context,
                navigation_step_request(invalid_session, 32),
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        0
    );
    assert_eq!(navigation_state_fingerprint(&bridge, session), retained);
}

#[test]
fn evaluate_navigation_step_reports_no_path_and_missing_projection_without_state_changes() {
    let mut bridge = RuntimeSpatialBridge::new();
    let api = api(&mut bridge);
    let session = create_session(&api);
    let cells = [
        NativePlanarNavCell { x: 0, y: 0, z: 0 },
        NativePlanarNavCell { x: 2, y: 0, z: 0 },
    ];
    replace_navigation(&api, session, &cells);
    let retained = navigation_state_fingerprint(&bridge, session);

    let mut receipt = NativeNavigationStepResult::default();
    assert_eq!(
        unsafe {
            (api.evaluate_navigation_step)(
                api.context,
                navigation_step_request(session, 32),
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(receipt.outcome, NativeNavigationPathOutcome::NoPath);
    assert_eq!(navigation_state_fingerprint(&bridge, session), retained);

    let no_navigation = create_session(&api);
    let no_navigation_revision = bridge
        .sessions
        .get(&no_navigation.value)
        .expect("live session")
        .navigation_revision;
    assert_eq!(
        unsafe {
            (api.evaluate_navigation_step)(
                api.context,
                navigation_step_request(no_navigation, 32),
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(
        receipt.outcome,
        NativeNavigationPathOutcome::ProjectionUnavailable
    );
    let missing = bridge
        .sessions
        .get(&no_navigation.value)
        .expect("live session");
    assert!(missing.grid(0).is_none());
    assert_eq!(missing.navigation_revision, no_navigation_revision);
}

#[test]
fn a_non_finite_intermediate_cell_centre_refuses_the_step() {
    // The fixture strip with only the middle cell's support height raised
    // past the f32 range: the artifact admits it, and the step toward
    // that cell's centre would otherwise carry a NaN height.
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../fixtures/csharp-spatial-artifact/valid.json");
    let valid: serde_json::Value =
        serde_json::from_slice(&std::fs::read(fixture).unwrap()).unwrap();
    let step = |support_height: f64| {
        let mut artifact = valid.clone();
        artifact["navigation"]["cells"][1]["supportHeight"] = support_height.into();
        let path = "spatial/floor.json";
        let mut content = crate::content::RuntimeContentBridge::new(BTreeMap::from([(
            path.to_owned(),
            crate::ContentBytes::from(serde_json::to_vec(&artifact).unwrap()),
        )]));
        let api = crate::content::api(&mut content);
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
        let mut bridge = RuntimeSpatialBridge::new();
        bridge.bind_content(&content);
        let session = bridge
            .create(NativeSpatialSessionConfig {
                collision_voxel_size: 1.0,
                collision_chunk_size: 8,
                voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
            })
            .expect("session creates");
        bridge
            .replace_content_artifact(&NativeSpatialContentArtifactReplaceRequest {
                session,
                content: reference,
                navigation_grid_id: 7,
                navigation_chunk_size: 8,
                navigation_max_step_cells: 1,
            })
            .expect("artifact admits");
        bridge
            .evaluate_navigation(NativeNavigationStepRequest {
                session,
                from: NativeVec3 {
                    x: 0.5,
                    y: 0.0,
                    z: 0.5,
                },
                target: NativeVec3 {
                    x: 2.5,
                    y: 0.0,
                    z: 0.5,
                },
                max_step_units: 0.5,
                max_visited: 32,
                grid_id: 0,
            })
            .expect("step evaluates")
    };

    let flat = step(0.0);
    assert_eq!(flat.outcome, NativeNavigationPathOutcome::Reached);
    assert_eq!(
        (
            flat.next_waypoint.x,
            flat.next_waypoint.y,
            flat.next_waypoint.z
        ),
        (1.0, 0.0, 0.5)
    );
    assert_eq!(flat.next_path_cell.x, 1);

    let raised = step(1e39);
    assert_eq!(
        raised.outcome,
        NativeNavigationPathOutcome::NonFinitePosition
    );
    assert_eq!(raised.reached, 0);
}
