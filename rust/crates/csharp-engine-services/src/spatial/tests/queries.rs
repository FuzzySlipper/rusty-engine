use super::*;
use crate::spatial::queries::cast_ray_parts;

#[test]
fn ray_reads_borrowed_colliders_with_filter_ignore_and_hitbox_override() {
    let collider = |entity, min_x, max_x| NativeSpatialEntityCollider {
        entity,
        min: NativeVec3 {
            x: min_x,
            y: -1.0,
            z: -1.0,
        },
        max: NativeVec3 {
            x: max_x,
            y: 2.0,
            z: 2.0,
        },
        enabled: true,
        ..Default::default()
    };
    let entities = [
        collider(10, 4.0, 5.0),
        collider(11, 6.0, 7.0),
        NativeSpatialEntityCollider {
            enabled: false,
            ..collider(12, 1.0, 1.5)
        },
        NativeSpatialEntityCollider {
            collision_group: 0b10,
            ..collider(13, 1.0, 1.5)
        },
    ];
    let filter = NativeSpatialQueryFilter {
        collision_group: 0b1,
        collision_mask: 0b1,
    };
    let origin = NativeVec3 {
        x: 0.0,
        y: 0.5,
        z: 0.5,
    };
    let direction = NativeVec3 {
        x: 1.0,
        y: 0.0,
        z: 0.0,
    };
    let empty = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();
    let cast = |scene: &VoxelCollisionScene, ignored: &[u64], overrides: &[_]| {
        cast_ray_parts(
            scene, origin, direction, 20.0, filter, &entities, ignored, overrides,
        )
        .unwrap()
    };

    // Disabled and filtered-out records never occlude.
    let hit = cast(&empty, &[], &[]);
    assert_eq!(
        (hit.kind, hit.entity, hit.distance),
        (NativeSpatialHitKind::Entity, 10, 4.0)
    );
    assert_eq!((hit.normal.x, hit.normal.y, hit.normal.z), (-1.0, 0.0, 0.0));
    let hit = cast(&empty, &[10], &[]);
    assert_eq!((hit.entity, hit.distance), (11, 6.0));
    // An override replaces only the named active collider's box.
    let hit = cast(
        &empty,
        &[],
        &[collider(10, 8.0, 9.0), collider(12, 0.5, 0.6)],
    );
    assert_eq!((hit.entity, hit.distance), (11, 6.0));
    // World geometry takes part in the same nearest ordering.
    let wall = VoxelCollisionScene::from_solid_voxels(1.0, 8, [[2, 0, 0]]).unwrap();
    let hit = cast(&wall, &[], &[]);
    assert_eq!((hit.kind, hit.distance), (NativeSpatialHitKind::Voxel, 2.0));
    assert_eq!((hit.normal.x, hit.normal.y, hit.normal.z), (-1.0, 0.0, 0.0));
}

#[test]
fn capsule_queries_ignore_disabled_and_trigger_colliders() {
    let mut bridge = RuntimeSpatialBridge::new();
    let api = api(&mut bridge);
    let session = create_session(&api);
    for (enabled, trigger) in [(true, false), (false, false), (true, true)] {
        let collider = NativeSpatialEntityCollider {
            entity: 42,
            min: NativeVec3 {
                x: 1.0,
                y: -1.0,
                z: -1.0,
            },
            max: NativeVec3 {
                x: 2.0,
                y: 1.0,
                z: 1.0,
            },
            enabled,
            trigger,
            ..Default::default()
        };
        let mut request = NativeSpatialCapsuleQueryRequest {
            session,
            center: NativeVec3::default(),
            half_height: 0.5,
            radius: 0.25,
            translation: NativeVec3 {
                x: 3.0,
                y: 0.0,
                z: 0.0,
            },
            contact_skin: 0.02,
            filter: NativeSpatialQueryFilter::default(),
            entities: &collider,
            entities_len: 1,
            ignored_entities: std::ptr::null(),
            ignored_entities_len: 0,
        };
        assert_eq!(
            bridge.cast_capsule(&request).unwrap().present,
            enabled && !trigger,
            "cast enabled={enabled} trigger={trigger}"
        );
        request.center.x = 1.5;
        assert_eq!(
            bridge.overlap_capsule(&request).unwrap().present,
            enabled && !trigger,
            "overlap enabled={enabled} trigger={trigger}"
        );
    }
}

#[test]
fn aabb_queries_read_reversed_corners_as_the_same_box_and_refuse_non_finite_ones() {
    let mut bridge = RuntimeSpatialBridge::new();
    let api = api(&mut bridge);
    let entity_session = create_session(&api);
    let voxel_session = create_session(&api);
    bridge.sessions.get_mut(&voxel_session.value).unwrap().scene =
        Arc::new(VoxelCollisionScene::from_solid_voxels(1.0, 8, [[1, 1, 1]]).unwrap());
    let corner = |value: f32| NativeVec3 {
        x: value,
        y: value,
        z: value,
    };
    let collider = NativeSpatialEntityCollider {
        entity: 7,
        min: corner(1.0),
        max: corner(2.0),
        enabled: true,
        ..Default::default()
    };
    for (session, entities) in [(entity_session, 1), (voxel_session, 0)] {
        for (min, max) in [(0.0, 3.0), (3.0, 0.0)] {
            let request = NativeSpatialAabbQueryRequest {
                session,
                min: corner(min),
                max: corner(max),
                translation: NativeVec3 {
                    x: 0.5,
                    y: 0.0,
                    z: 0.0,
                },
                filter: NativeSpatialQueryFilter::default(),
                entities: &collider,
                entities_len: entities,
                ignored_entities: std::ptr::null(),
                ignored_entities_len: 0,
            };
            let what = format!("entities={entities} corners={min}..{max}");
            assert!(
                bridge.overlap_aabb(&request).unwrap().present,
                "overlap {what}"
            );
            assert!(bridge.sweep_aabb(&request).unwrap().present, "sweep {what}");
        }
    }

    // A non-finite corner is refused, not answered.
    for bad in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN] {
        let base = NativeSpatialAabbQueryRequest {
            session: voxel_session,
            min: corner(0.0),
            max: corner(3.0),
            translation: NativeVec3::default(),
            filter: NativeSpatialQueryFilter::default(),
            entities: &collider,
            entities_len: 1,
            ignored_entities: std::ptr::null(),
            ignored_entities_len: 0,
        };
        let mut low = base;
        low.min.x = bad;
        let mut high = base;
        high.max.y = bad;
        for request in [low, high] {
            for (kind, result) in [
                ("overlap", bridge.overlap_aabb(&request)),
                ("sweep", bridge.sweep_aabb(&request)),
            ] {
                let error = result.expect_err(kind);
                assert_eq!(error.code(), "CSHARP_SPATIAL_AABB", "{kind} {bad}");
            }
        }
    }
}

#[test]
fn a_query_of_an_unknown_session_says_so() {
    use crate::operation_diagnostics::{empty_receipt, receipt_codes};
    let mut bridge = RuntimeSpatialBridge::new();
    let api = api(&mut bridge);
    let mut receipt = empty_receipt();
    // SAFETY: a request whose session is not live is read no further; its
    // slices are empty.
    let status = unsafe {
        (api.cast_ray)(
            api.context,
            &std::mem::zeroed(),
            &mut NativeSpatialHit::default(),
            &mut receipt,
        )
    };
    assert_eq!(status, 0);
    assert_eq!(receipt_codes(&receipt), ["CSHARP_SPATIAL_SESSION"]);
    let status = unsafe {
        (api.destroy_session)(
            api.context,
            NativeSpatialSessionHandle::default(),
            &mut receipt,
        )
    };
    assert_eq!(status, 0);
    assert_eq!(receipt_codes(&receipt), ["CSHARP_SPATIAL_SESSION"]);
}

#[test]
fn non_finite_capsule_queries_are_refused_and_rays_outside_their_rules_meet_nothing() {
    let mut bridge = RuntimeSpatialBridge::new();
    let api = api(&mut bridge);
    let session = create_session(&api);
    let mut capsule = NativeSpatialCapsuleQueryRequest {
        session,
        center: NativeVec3 {
            x: f32::NAN,
            y: 0.0,
            z: 0.0,
        },
        half_height: 0.5,
        radius: 0.25,
        translation: NativeVec3::default(),
        contact_skin: 0.02,
        filter: NativeSpatialQueryFilter::default(),
        entities: std::ptr::null(),
        entities_len: 0,
        ignored_entities: std::ptr::null(),
        ignored_entities_len: 0,
    };
    for result in [
        bridge.cast_capsule(&capsule),
        bridge.overlap_capsule(&capsule),
    ] {
        let error = result.unwrap_err();
        assert_eq!(
            (error.code(), error.detail()),
            ("CSHARP_SPATIAL_CAPSULE", "InvalidCapsule")
        );
    }
    capsule.center.x = 0.0;
    capsule.translation.x = f32::INFINITY;
    let error = bridge.cast_capsule(&capsule).unwrap_err();
    assert_eq!(
        (error.code(), error.detail()),
        ("CSHARP_SPATIAL_CAPSULE", "InvalidTranslation")
    );

    let mut ray = NativeSpatialRaycastRequest {
        session,
        origin: NativeVec3 {
            x: f32::NAN,
            y: 0.0,
            z: 0.0,
        },
        direction: NativeVec3 {
            x: 1.0,
            y: 0.0,
            z: 0.0,
        },
        max_distance: 10.0,
        filter: NativeSpatialQueryFilter::default(),
        entities: std::ptr::null(),
        entities_len: 0,
        ignored_entities: std::ptr::null(),
        ignored_entities_len: 0,
        hitbox_overrides: std::ptr::null(),
        hitbox_overrides_len: 0,
    };
    // A ray outside its documented rules meets nothing.
    let nothing =
        |result: Result<NativeSpatialHit, CsharpEngineServicesError>| !result.unwrap().present;
    assert!(nothing(bridge.cast_ray(&ray)));
    ray.origin.x = 0.0;
    ray.max_distance = 0.0;
    assert!(nothing(bridge.cast_ray(&ray)));
    // A segment from a point to itself has no length to cast.
    let segment = NativeSpatialSegmentCastRequest {
        session,
        start: NativeVec3::default(),
        end: NativeVec3::default(),
        filter: NativeSpatialQueryFilter::default(),
        entities: std::ptr::null(),
        entities_len: 0,
        ignored_entities: std::ptr::null(),
        ignored_entities_len: 0,
        hitbox_overrides: std::ptr::null(),
        hitbox_overrides_len: 0,
    };
    assert!(nothing(bridge.cast_segment(&segment)));
}

#[test]
fn native_voxel_pick_returns_the_editable_hit_cell_from_the_same_session_revision() {
    let mut bridge = RuntimeSpatialBridge::new();
    let spatial_api = api(&mut bridge);
    let session = create_session(&spatial_api);
    let voxel_api = crate::voxel::api(&mut bridge);
    let address = NativeVoxelAddress { x: 8, y: 3, z: 7 };
    let admitted = [NativeVoxelEdit {
        state: 0,
        kind: NativeVoxelEditKind::Set,
        address,
        material_slot: 1,
    }];
    let mut admitted_receipt = NativeVoxelEditReceipt::default();
    let mut admitted_error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
    assert_eq!(
        unsafe {
            (voxel_api.apply_edits)(
                voxel_api.context,
                &NativeVoxelEditTransaction {
                    session,
                    edits: admitted.as_ptr(),
                    edits_len: admitted.len(),
                    ..Default::default()
                },
                &mut admitted_receipt,
                &mut admitted_error,
            )
        },
        ABI_OK
    );
    assert_eq!(admitted_error.diagnostics_len, 0);

    let mut cast = NativeSpatialHit::default();
    assert_eq!(
        unsafe {
            (spatial_api.cast_ray)(
                spatial_api.context,
                &NativeSpatialRaycastRequest {
                    session,
                    origin: NativeVec3 {
                        x: 12.5,
                        y: 3.5,
                        z: 7.5,
                    },
                    direction: NativeVec3 {
                        x: -1.0,
                        y: 0.0,
                        z: 0.0,
                    },
                    max_distance: 10.0,
                    filter: NativeSpatialQueryFilter::default(),
                    entities: std::ptr::null(),
                    entities_len: 0,
                    ignored_entities: std::ptr::null(),
                    ignored_entities_len: 0,
                    hitbox_overrides: std::ptr::null(),
                    hitbox_overrides_len: 0,
                },
                &mut cast,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert!(cast.present);
    assert_eq!(cast.kind, NativeSpatialHitKind::Voxel);
    assert_eq!([cast.voxel_x, cast.voxel_y, cast.voxel_z], [8, 3, 7]);
    assert_eq!(cast.face, NativeSpatialFace::PosX);

    let mut picked = NativeSpatialHit::default();
    assert_eq!(
        unsafe {
            (spatial_api.pick_voxel)(
                spatial_api.context,
                NativeSpatialPickRequest {
                    session,
                    origin: NativeVec3 {
                        x: 12.5,
                        y: 3.5,
                        z: 7.5,
                    },
                    direction: NativeVec3 {
                        x: -1.0,
                        y: 0.0,
                        z: 0.0,
                    },
                    max_distance: 10.0,
                },
                &mut picked,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert!(picked.present);
    assert_eq!(picked.kind, NativeSpatialHitKind::Voxel);
    assert_eq!([picked.voxel_x, picked.voxel_y, picked.voxel_z], [8, 3, 7]);
    assert_eq!(picked.face, NativeSpatialFace::PosX);

    // A ray that meets no voxel is an absent hit, not a refusal.
    let mut missed = NativeSpatialHit::default();
    assert_eq!(
        unsafe {
            (spatial_api.pick_voxel)(
                spatial_api.context,
                NativeSpatialPickRequest {
                    session,
                    origin: NativeVec3 {
                        x: 12.5,
                        y: 3.5,
                        z: 7.5,
                    },
                    direction: NativeVec3 {
                        x: 1.0,
                        y: 0.0,
                        z: 0.0,
                    },
                    max_distance: 10.0,
                },
                &mut missed,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert!(!missed.present);

    let mut before_clear = NativeVoxelReadout::default();
    assert_eq!(
        unsafe {
            (voxel_api.read)(
                voxel_api.context,
                NativeVoxelReadRequest {
                    session,
                    address: NativeVoxelAddress {
                        x: picked.voxel_x,
                        y: picked.voxel_y,
                        z: picked.voxel_z,
                    },
                },
                &mut before_clear,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert!(before_clear.present);
    assert_eq!(before_clear.address, address);

    let clear = [NativeVoxelEdit {
        state: 0,
        kind: NativeVoxelEditKind::Clear,
        address: before_clear.address,
        material_slot: 0,
    }];
    let mut clear_receipt = NativeVoxelEditReceipt::default();
    let mut clear_error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
    assert_eq!(
        unsafe {
            (voxel_api.apply_edits)(
                voxel_api.context,
                &NativeVoxelEditTransaction {
                    session,
                    edits: clear.as_ptr(),
                    edits_len: clear.len(),
                    ..Default::default()
                },
                &mut clear_receipt,
                &mut clear_error,
            )
        },
        ABI_OK
    );
    assert_eq!(clear_error.diagnostics_len, 0);
    assert_eq!(
        clear_receipt.revision_before,
        admitted_receipt.accepted_revision
    );
    assert_eq!(
        clear_receipt.accepted_revision,
        admitted_receipt.accepted_revision + 1
    );

    let mut after_clear = NativeVoxelReadout::default();
    assert_eq!(
        unsafe {
            (voxel_api.read)(
                voxel_api.context,
                NativeVoxelReadRequest {
                    session,
                    address: before_clear.address,
                },
                &mut after_clear,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert!(!after_clear.present);
    assert_eq!(after_clear.address, address);
}
