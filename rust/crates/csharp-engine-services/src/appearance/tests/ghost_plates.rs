use super::*;

#[test]
fn ghost_plate_is_product_id_owned_and_preserves_live_state_on_failed_update() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.begin_call();
    let appearance = bridge.create_primitive(primitive_request()).unwrap();
    let source = appearance_fact(appearance);
    unsafe { bridge.stage_snapshot(&source, 1) }.expect("source snapshot");

    let request = ghost_plate_request(source.object_id);
    let plate = bridge
        .presentation_create_ghost_plate(request)
        .expect("create ghost plate from product object id");
    let initial = bridge
        .presentation_read_ghost_plate(plate)
        .expect("initial readout");
    assert_eq!(initial.source_object_id, source.object_id);
    assert!(initial.source_present);
    assert!(!initial.has_renderer_observation);
    assert_eq!(initial.config.sector_count, 4);

    let mut update = request.config;
    update.sector_count = 8;
    bridge
        .presentation_update_ghost_plate(NativeUpdateGhostPlatePresentationRequest {
            presentation: plate,
            placement: request.placement,
            config: update,
        })
        .expect("hard-snap ghost update");
    bridge
        .presentation_recapture_ghost_plate(NativeRecaptureGhostPlatePresentationRequest {
            presentation: plate,
            capture: NativeGhostPlateCaptureSettings {
                azimuth_degrees: 45.0,
                ..request.capture
            },
        })
        .expect("recapture ghost plate");
    assert_eq!(
        bridge
            .presentation_read_ghost_plate(plate)
            .unwrap()
            .config
            .sector_count,
        8
    );

    // A sector count of 0 is refused: the sector counts bound what a
    // plate allocates.
    update.sector_count = 0;
    assert!(bridge
        .presentation_update_ghost_plate(NativeUpdateGhostPlatePresentationRequest {
            presentation: plate,
            placement: request.placement,
            config: update,
        })
        .is_err());
    assert_eq!(
        bridge
            .presentation_read_ghost_plate(plate)
            .unwrap()
            .config
            .sector_count,
        8,
        "a rejected replacement leaves the live presentation intact"
    );
    // A capture with a near plane at 0 is refused and leaves the plate.
    let mut capture = request.capture;
    capture.near = 0.0;
    assert_eq!(
        bridge
            .presentation_recapture_ghost_plate(NativeRecaptureGhostPlatePresentationRequest {
                presentation: plate,
                capture,
            })
            .unwrap_err()
            .code(),
        "CSHARP_GHOST_PLATE"
    );
    assert_eq!(
        bridge
            .presentation_read_ghost_plate(plate)
            .unwrap()
            .capture
            .near,
        0.1,
        "a refused recapture leaves the live presentation intact"
    );

    bridge.settle_call();
    bridge.warn_missing_references();
    bridge.begin_call();
    let error = unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.unwrap_err();
    assert_eq!(error.code(), "CSHARP_GHOST_PLATE_SNAPSHOT_ORDER");
    bridge
        .presentation_destroy_ghost_plate(plate)
        .expect("destroy before source removal");
    unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }
        .expect("source removal is ordered after ghost disposal");
}

#[test]
fn ghost_plate_realization_snapshot_replaces_active_observations_with_empty() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.ingest_ghost_plate_realization(
        false,
        [GhostPlateRealizationFact {
            handle: 9,
            source_matches: true,
            current_sector: 2,
            local_angular_offset_degrees: Some(12.0),
            limitation_mask: NativeGhostPlateLimitationMask::SingleCaptureViewProfile,
            preparation_cpu_milliseconds: Some(1.0),
            capture_cpu_submission_milliseconds: Some(2.0),
            retained_sector_count: 4,
            retained_mesh_count: 1,
            retained_material_count: 1,
            retained_borrowed_texture_count: 0,
        }],
    );
    assert!(bridge.ghost_plate_realization.contains_key(&9));
    bridge.ingest_ghost_plate_realization(false, []);
    assert!(bridge.ghost_plate_realization.is_empty());
}
