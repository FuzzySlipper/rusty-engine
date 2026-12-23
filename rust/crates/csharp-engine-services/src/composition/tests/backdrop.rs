use super::*;

/// A backdrop link anchored in a spatial session's world, and the indirect
/// light that names one, stay put when that session's origin rebases, with no
/// product call; a camera's own link names its camera.
#[test]
fn backdrop_links_follow_their_camera_and_their_sessions_rebase() {
    use crate::operation_diagnostics::{empty_receipt, receipt_codes};
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).expect("default catalog"),
        BTreeMap::new(),
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .expect("service set");
    services.begin_call(binding());
    let api = services.api();
    let mut session = NativeSpatialSessionHandle::default();
    let mut camera = NativeCameraHandle::default();
    let backdrop = |camera, session| NativeBackdropRequest {
        camera: NativeOptionalCamera { camera },
        session: NativeOptionalSpatialSession { session },
        anchor: NativeWorldOriginGlobalPosition {
            cell_x: 5000,
            cell_y: 0,
            cell_z: -3000,
            offset_x: 0.5,
            offset_y: 0.0,
            offset_z: 0.25,
        },
        origin: NativeVec3 {
            x: 1.0,
            y: 0.0,
            z: 0.0,
        },
        scale: 1000.0,
    };
    unsafe {
        assert_eq!(
            (api.spatial.create_session)(
                api.spatial.context,
                NativeSpatialSessionConfig {
                    collision_voxel_size: 1.0,
                    collision_chunk_size: 16,
                    voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                },
                &mut session,
                std::ptr::null_mut(),
            ),
            ABI_OK
        );
        let view = &api.camera_view;
        let descriptor = NativeCameraDescriptor {
            pose: NativeCameraPose::default(),
            basis_mode: NativeCameraBasisMode::Derived,
            basis: NativeCameraBasis::default(),
            projection: NativeCameraProjection {
                kind: NativeCameraProjectionKind::Perspective,
                fov_y_degrees: 60.0,
                vertical_size: 1.0,
                near: 0.1,
                far: 100.0,
            },
            viewport: NativeCameraViewport {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
            viewmodel_fov_y_degrees: 0.0,
        };
        assert_eq!(
            (view.create_camera)(view.context, &descriptor, &mut camera, std::ptr::null_mut()),
            ABI_OK
        );
        assert_eq!(
            (view.set_backdrop)(
                view.context,
                &backdrop(camera, session),
                std::ptr::null_mut()
            ),
            ABI_OK
        );
        let mut refusal = empty_receipt();
        assert_eq!(
            (view.set_backdrop)(
                view.context,
                &backdrop(camera, NativeSpatialSessionHandle { value: 999 }),
                &mut refusal
            ),
            0,
            "a session that does not live is refused"
        );
        assert_eq!(receipt_codes(&refusal), ["CSHARP_BACKDROP"]);
        let volume = |session| NativeIndirectLightRequest {
            center: NativeVec3 {
                x: 5000.0,
                y: 2.0,
                z: -3000.0,
            },
            extent: NativeVec3 {
                x: 8.0,
                y: 4.0,
                z: 8.0,
            },
            spacing: 2.0,
            bounces: 2,
            ambient: NativeIndirectAmbient::Sky,
            session: NativeOptionalSpatialSession { session },
        };
        assert_eq!(
            (view.set_indirect_light)(view.context, &volume(session), std::ptr::null_mut()),
            ABI_OK
        );
        let mut refusal = empty_receipt();
        let gone = volume(NativeSpatialSessionHandle { value: 999 });
        assert_eq!(
            (view.set_indirect_light)(view.context, &gone, &mut refusal),
            0
        );
        assert_eq!(receipt_codes(&refusal), ["CSHARP_INDIRECT_LIGHT"]);
    }
    let lights = std::cell::RefCell::new(Vec::new());
    let backdrops = |call: &mut CsharpEngineCall| -> Vec<(Option<String>, Option<[f64; 3]>)> {
        call.take_output()
            .frames
            .iter()
            .flat_map(|frame| frame.ops.iter())
            .filter_map(|op| match op {
                render_model::RenderDiff::Environment(
                    render_model::EnvironmentOp::SetIndirectLight { indirect_light },
                ) => {
                    let light = indirect_light.expect("a volume");
                    lights.borrow_mut().push((light.center, light.origin));
                    None
                }
                render_model::RenderDiff::Environment(
                    render_model::EnvironmentOp::SetBackdrop { camera, backdrop },
                ) => Some((camera.clone(), backdrop.map(|backdrop| backdrop.anchor))),
                _ => None,
            })
            .collect()
    };
    let mut call = services.finish_call().expect("backdrop call");
    let camera_id = Some(format!("csharp-camera-{}", camera.value));
    assert_eq!(
        backdrops(&mut call),
        [(camera_id.clone(), Some([5000.5, 0.0, -2999.75]))],
        "the camera's link, its anchor at the session's zero origin"
    );
    // A call with no backdrop call emits nothing.
    services.begin_call(binding());
    let mut call = services.finish_call().expect("quiet call");
    assert!(backdrops(&mut call).is_empty());
    // The session's origin rebases by 4096 m east and 1024 m north: the
    // next call re-anchors the link in the new frame, untouched by the
    // product.
    services.begin_call(binding());
    let api = services.api();
    unsafe {
        let origin = &api.world_origin;
        let mut prepared = NativeWorldOriginPreparedHandle::default();
        assert_eq!(
            (origin.prepare)(
                origin.context,
                &NativeWorldOriginPrepareRequest {
                    session,
                    target_cell_x: 4096,
                    target_cell_y: 0,
                    target_cell_z: -1024,
                    entities: std::ptr::null(),
                    entities_len: 0,
                    exclude_outside_envelope: false,
                },
                &mut prepared,
                std::ptr::null_mut(),
            ),
            ABI_OK
        );
        let mut receipt = NativeWorldOriginCommitReceipt::default();
        assert_eq!(
            (origin.commit)(
                origin.context,
                NativeWorldOriginCommitRequest { prepared },
                &mut receipt,
                std::ptr::null_mut(),
            ),
            ABI_OK
        );
    }
    let mut call = services.finish_call().expect("rebase call");
    assert_eq!(
        backdrops(&mut call),
        [(camera_id.clone(), Some([904.5, 0.0, -1975.75]))],
        "re-anchored in the rebased frame"
    );
    assert_eq!(
        lights.take(),
        [
            ([5000.0, 2.0, -3000.0], [0; 3]),
            ([904.0, 2.0, -1976.0], [4096, 0, -1024]),
        ],
        "the volume as asked for, nothing in the quiet call, and once in the rebased frame"
    );
    // Clearing the camera's link removes it.
    services.begin_call(binding());
    let api = services.api();
    unsafe {
        let view = &api.camera_view;
        assert_eq!(
            (view.clear_backdrop)(
                view.context,
                &NativeClearBackdropRequest {
                    camera: NativeOptionalCamera { camera },
                },
                std::ptr::null_mut()
            ),
            ABI_OK
        );
    }
    let mut call = services.finish_call().expect("clear call");
    assert_eq!(backdrops(&mut call), [(camera_id, None)]);
}

/// Backdrop voxel presentations measure their level of detail from where
/// the primary camera stands in the backdrop, under the link its view
/// takes as each call settles: walking 100 m at 1:1000 moves that eye
/// 0.1 units, and clearing the link leaves only the world camera.
#[test]
fn backdrop_presentations_measure_from_the_primary_cameras_backdrop_eye() {
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).expect("default catalog"),
        BTreeMap::new(),
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .expect("service set");
    let descriptor = |z: f32| NativeCameraDescriptor {
        pose: NativeCameraPose {
            position: NativeVec3 { x: 0.0, y: 1.0, z },
            pitch_degrees: 0.0,
            yaw_degrees: 0.0,
        },
        basis_mode: NativeCameraBasisMode::Derived,
        basis: NativeCameraBasis::default(),
        projection: NativeCameraProjection {
            kind: NativeCameraProjectionKind::Perspective,
            fov_y_degrees: 60.0,
            vertical_size: 1.0,
            near: 0.1,
            far: 100.0,
        },
        viewport: NativeCameraViewport {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        },
        viewmodel_fov_y_degrees: 0.0,
    };
    services.begin_call(binding());
    let api = services.api();
    let mut camera = NativeCameraHandle::default();
    unsafe {
        let view = &api.camera_view;
        assert_eq!(
            (view.create_camera)(
                view.context,
                &descriptor(0.0),
                &mut camera,
                std::ptr::null_mut()
            ),
            ABI_OK
        );
        assert_eq!(
            (view.set_active_camera)(view.context, camera, std::ptr::null_mut()),
            ABI_OK
        );
        assert_eq!(
            (view.set_backdrop)(
                view.context,
                &NativeBackdropRequest {
                    camera: NativeOptionalCamera::default(),
                    session: NativeOptionalSpatialSession::default(),
                    anchor: NativeWorldOriginGlobalPosition::default(),
                    origin: NativeVec3 {
                        x: 2.0,
                        y: 0.0,
                        z: 0.0,
                    },
                    scale: 1000.0,
                },
                std::ptr::null_mut()
            ),
            ABI_OK
        );
    }
    services.finish_call().expect("link call");
    let viewer = services.voxel_scene_presentation.viewer().expect("viewer");
    assert_eq!(viewer.world, [0.0, 1.0, 0.0]);
    assert_eq!(viewer.backdrop, Some([2.0, 0.001, 0.0]));

    // Walking 100 m north moves the backdrop's eye 0.1 units.
    services.begin_call(binding());
    let api = services.api();
    unsafe {
        let view = &api.camera_view;
        assert_eq!(
            (view.update_camera)(
                view.context,
                &NativeCameraUpdateRequest {
                    camera,
                    descriptor: descriptor(-100.0),
                },
                std::ptr::null_mut()
            ),
            ABI_OK
        );
    }
    services.finish_call().expect("walk call");
    let viewer = services.voxel_scene_presentation.viewer().expect("viewer");
    assert_eq!(viewer.backdrop, Some([2.0, 0.001, -0.1]));

    // Clearing the link leaves the world camera alone.
    services.begin_call(binding());
    let api = services.api();
    unsafe {
        let view = &api.camera_view;
        assert_eq!(
            (view.clear_backdrop)(
                view.context,
                &NativeClearBackdropRequest {
                    camera: NativeOptionalCamera::default(),
                },
                std::ptr::null_mut()
            ),
            ABI_OK
        );
    }
    services.finish_call().expect("clear call");
    let viewer = services.voxel_scene_presentation.viewer().expect("viewer");
    assert_eq!(viewer.world, [0.0, 1.0, -100.0]);
    assert_eq!(viewer.backdrop, None);
}
