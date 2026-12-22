use super::*;

fn take_operation_diagnostic_code(
    _api: &NativeSpatialApi,
    receipt: NativeOperationErrorReceipt,
) -> String {
    assert_eq!(receipt.diagnostics_len, 1);
    copied_utf8(unsafe { *receipt.diagnostics }.code)
}

#[test]
fn trigger_callbacks_retain_copyable_diagnostics_and_release_spatial_leases() {
    let mut bridge = RuntimeSpatialBridge::new();
    let api = api(&mut bridge);
    let session = create_session(&api);
    let scope = "fixture.trigger";
    let tag = "fixture";
    let request = NativeSpatialTriggerRegisterRequest {
        session,
        trigger: 41,
        scope: utf8(scope),
        tag: utf8(tag),
        geometry: NativeSpatialTriggerGeometry::EntityBounds,
    };
    let mut receipt: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };

    assert_eq!(
        unsafe { (api.register_trigger)(api.context, &request, &mut receipt) },
        ABI_OK
    );
    assert_eq!(receipt.diagnostics_len, 0);

    // Registering the same trigger again replaces its definition.
    receipt = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe { (api.register_trigger)(api.context, &request, &mut receipt) },
        ABI_OK
    );
    assert_eq!(receipt.diagnostics_len, 0);

    let mut lifecycle: NativeSpatialTriggerLifecycleResult = unsafe { std::mem::zeroed() };
    receipt = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe {
            (api.set_trigger_active)(
                api.context,
                &NativeSpatialTriggerSetActiveRequest {
                    session,
                    trigger: 999,
                    active: false,
                    tick: 1,
                },
                &mut lifecycle,
                &mut receipt,
            )
        },
        0
    );
    assert_eq!(receipt.diagnostics_len, 1);
    let diagnostic = unsafe { *receipt.diagnostics };
    assert_eq!(copied_utf8(diagnostic.code), "missing-trigger-definition");
    assert_eq!(
        copied_utf8(diagnostic.message),
        "trigger definition is not registered"
    );
    assert_eq!(copied_utf8(diagnostic.source), "entity:999");

    let mut read: NativeSpatialTriggerReadResult = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe {
            (api.read_trigger)(
                api.context,
                NativeSpatialTriggerReadRequest {
                    session,
                    trigger: 41,
                },
                &mut read,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(read.trigger, 41);

    let mut reconcile: NativeSpatialTriggerReconcileResult = unsafe { std::mem::zeroed() };
    receipt = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe {
            (api.reconcile_triggers)(
                api.context,
                &NativeSpatialTriggerReconcileRequest {
                    session,
                    tick: 7,
                    cause: NativeSpatialTriggerCause::Scheduled,
                    entities: std::ptr::null(),
                    entities_len: 1,
                },
                &mut reconcile,
                &mut receipt,
            )
        },
        0
    );
    assert_eq!(receipt.diagnostics_len, 1);
    let diagnostic = unsafe { *receipt.diagnostics };
    assert_eq!(copied_utf8(diagnostic.code), "CSHARP_SPATIAL_POINTER");
    assert!(!copied_utf8(diagnostic.message).is_empty());

    let mut unchanged: NativeSpatialTriggerReadResult = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe {
            (api.read_trigger)(
                api.context,
                NativeSpatialTriggerReadRequest {
                    session,
                    trigger: 41,
                },
                &mut unchanged,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(unchanged.trigger, read.trigger);
    assert_eq!(unchanged.subjects_len, read.subjects_len);
}

/// Copies borrowed trigger facts before the next call, as generated C# does.
fn trigger_facts(
    facts: *const NativeSpatialTriggerFact,
    len: usize,
) -> Vec<NativeSpatialTriggerFact> {
    if len == 0 {
        return Vec::new();
    }
    unsafe { std::slice::from_raw_parts(facts, len) }.to_vec()
}

#[test]
fn trigger_reconcile_reports_enter_stay_and_exit_from_collider_rows() {
    let mut bridge = RuntimeSpatialBridge::new();
    let api = api(&mut bridge);
    let session = create_session(&api);
    let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe {
            (api.register_trigger)(
                api.context,
                &NativeSpatialTriggerRegisterRequest {
                    session,
                    trigger: 41,
                    scope: utf8("fixture.zone"),
                    tag: utf8("fixture"),
                    geometry: NativeSpatialTriggerGeometry::ActiveCollision,
                },
                &mut error,
            )
        },
        ABI_OK
    );
    let cube = |entity, x: f32, half: f32| NativeSpatialEntityCollider {
        entity,
        min: NativeVec3 {
            x: x - half,
            y: -half,
            z: -half,
        },
        max: NativeVec3 {
            x: x + half,
            y: half,
            z: half,
        },
        enabled: true,
        ..Default::default()
    };
    let mut reconcile = |tick, subject_x: Option<f32>| {
        let mut rows = vec![cube(41, 0.0, 0.5)];
        rows.extend(subject_x.map(|x| cube(50, x, 0.25)));
        let mut receipt: NativeSpatialTriggerReconcileResult = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                (api.reconcile_triggers)(
                    api.context,
                    &NativeSpatialTriggerReconcileRequest {
                        session,
                        tick,
                        cause: NativeSpatialTriggerCause::Movement,
                        entities: rows.as_ptr(),
                        entities_len: rows.len(),
                    },
                    &mut receipt,
                    &mut error,
                )
            },
            ABI_OK
        );
        let facts = trigger_facts(receipt.facts, receipt.facts_len);
        let first = facts.first().map(|fact| {
            assert!(fact.trigger == 41 && fact.subject == 50 && fact.tick == tick);
            fact.enter
        });
        (receipt, facts.len(), first)
    };

    let (_, count, fact) = reconcile(1, Some(2.0));
    assert_eq!((count, fact), (0, None));
    let (_, count, fact) = reconcile(2, Some(0.5));
    assert_eq!((count, fact), (1, Some(true)));
    let (stayed, count, fact) = reconcile(3, Some(-0.5));
    assert_eq!((count, stayed.continued_count, fact), (0, 1, None));
    let (exited, count, fact) = reconcile(4, Some(-2.0));
    assert_eq!((count, fact), (1, Some(false)));
    assert_eq!(exited.active_overlap_count, 0);

    // A removed subject row exits like any other departure; a trigger
    // without a row senses nothing and reports why.
    reconcile(5, Some(0.0));
    let (_, count, fact) = reconcile(6, None);
    assert_eq!((count, fact), (1, Some(false)));
    let mut receipt: NativeSpatialTriggerReconcileResult = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe {
            (api.reconcile_triggers)(
                api.context,
                &NativeSpatialTriggerReconcileRequest {
                    session,
                    tick: 7,
                    cause: NativeSpatialTriggerCause::Scheduled,
                    entities: std::ptr::null(),
                    entities_len: 0,
                },
                &mut receipt,
                &mut error,
            )
        },
        ABI_OK
    );
    assert_eq!((receipt.facts_len, receipt.diagnostic_count), (0, 1));
}

#[test]
fn trigger_point_queries_read_the_last_reconciled_geometry_of_active_triggers() {
    let mut bridge = RuntimeSpatialBridge::new();
    let api = api(&mut bridge);
    let session = create_session(&api);
    let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
    for trigger in [41_u64, 42] {
        assert_eq!(
            unsafe {
                (api.register_trigger)(
                    api.context,
                    &NativeSpatialTriggerRegisterRequest {
                        session,
                        trigger,
                        scope: utf8("fixture.pool"),
                        tag: utf8("water"),
                        geometry: NativeSpatialTriggerGeometry::ActiveCollision,
                    },
                    &mut error,
                )
            },
            ABI_OK
        );
    }
    let cube = |entity, x: f32, half: f32| NativeSpatialEntityCollider {
        entity,
        min: NativeVec3 {
            x: x - half,
            y: -half,
            z: -half,
        },
        max: NativeVec3 {
            x: x + half,
            y: half,
            z: half,
        },
        enabled: true,
        ..Default::default()
    };
    let point = |x: f32| NativeVec3 { x, y: 0.0, z: 0.0 };
    let query = |bridge: &mut RuntimeSpatialBridge, points: &[NativeVec3]| {
        let result = bridge
            .query_triggers_at_points(&NativeSpatialTriggerPointQueryRequest {
                session,
                points: points.as_ptr(),
                points_len: points.len(),
            })
            .unwrap();
        assert_eq!(result.points as usize, points.len());
        unsafe { std::slice::from_raw_parts(result.hits, result.hits_len) }
            .iter()
            .map(|hit| (hit.point, hit.trigger))
            .collect::<Vec<_>>()
    };
    // Before any reconcile the triggers have no geometry.
    assert!(query(&mut bridge, &[point(0.0)]).is_empty());

    // A nested pair: 42 inside 41. Points need not be subjects.
    let rows = [cube(41, 0.0, 4.0), cube(42, 0.0, 1.0)];
    let mut receipt: NativeSpatialTriggerReconcileResult = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe {
            (api.reconcile_triggers)(
                api.context,
                &NativeSpatialTriggerReconcileRequest {
                    session,
                    tick: 1,
                    cause: NativeSpatialTriggerCause::Scheduled,
                    entities: rows.as_ptr(),
                    entities_len: rows.len(),
                },
                &mut receipt,
                &mut error,
            )
        },
        ABI_OK
    );
    assert_eq!(
        query(
            &mut bridge,
            &[point(0.0), point(2.0), point(4.0), point(9.0)]
        ),
        [(0, 41), (0, 42), (1, 41)]
    );

    // An inactive trigger contains nothing.
    let mut lifecycle: NativeSpatialTriggerLifecycleResult = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe {
            (api.set_trigger_active)(
                api.context,
                &NativeSpatialTriggerSetActiveRequest {
                    session,
                    trigger: 42,
                    active: false,
                    tick: 2,
                },
                &mut lifecycle,
                &mut error,
            )
        },
        ABI_OK
    );
    assert_eq!(query(&mut bridge, &[point(0.0)]), [(0, 41)]);
    assert!(query(&mut bridge, &[]).is_empty());
}

#[test]
fn trigger_lifecycle_and_restore_are_fail_atomic_and_session_owned() {
    let mut bridge = RuntimeSpatialBridge::new();
    let api = api(&mut bridge);
    let session = create_session(&api);
    for (trigger, scope) in [(41, "fixture.first"), (42, "fixture.second")] {
        let request = NativeSpatialTriggerRegisterRequest {
            session,
            trigger,
            scope: utf8(scope),
            tag: utf8("fixture"),
            geometry: NativeSpatialTriggerGeometry::EntityBounds,
        };
        let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe { (api.register_trigger)(api.context, &request, &mut error) },
            ABI_OK
        );
    }
    let entities = [
        NativeSpatialEntityCollider {
            entity: 41,
            min: NativeVec3::default(),
            max: NativeVec3 {
                x: 1.0,
                y: 1.0,
                z: 1.0,
            },
            enabled: true,
            ..Default::default()
        },
        NativeSpatialEntityCollider {
            entity: 42,
            min: NativeVec3::default(),
            max: NativeVec3 {
                x: 1.0,
                y: 1.0,
                z: 1.0,
            },
            enabled: true,
            ..Default::default()
        },
        NativeSpatialEntityCollider {
            entity: 50,
            min: NativeVec3 {
                x: 0.25,
                y: 0.25,
                z: 0.25,
            },
            max: NativeVec3 {
                x: 0.75,
                y: 0.75,
                z: 0.75,
            },
            enabled: true,
            ..Default::default()
        },
    ];
    let mut reconcile: NativeSpatialTriggerReconcileResult = unsafe { std::mem::zeroed() };
    let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe {
            (api.reconcile_triggers)(
                api.context,
                &NativeSpatialTriggerReconcileRequest {
                    session,
                    tick: 1,
                    cause: NativeSpatialTriggerCause::Spawn,
                    entities: entities.as_ptr(),
                    entities_len: entities.len(),
                },
                &mut reconcile,
                &mut error,
            )
        },
        ABI_OK
    );
    assert_eq!(reconcile.facts_len, 2);

    let mut lifecycle: NativeSpatialTriggerLifecycleResult = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe {
            (api.set_trigger_active)(
                api.context,
                &NativeSpatialTriggerSetActiveRequest {
                    session,
                    trigger: 41,
                    active: false,
                    tick: 2,
                },
                &mut lifecycle,
                &mut error,
            )
        },
        ABI_OK
    );
    assert_eq!(lifecycle.removed_overlap_count, 1);
    let exits = trigger_facts(lifecycle.facts, lifecycle.facts_len);
    assert_eq!(exits.len(), 1);
    assert!(!exits[0].enter && exits[0].trigger == 41 && exits[0].subject == 50);
    let mut read: NativeSpatialTriggerReadResult = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe {
            (api.read_trigger)(
                api.context,
                NativeSpatialTriggerReadRequest {
                    session,
                    trigger: 41,
                },
                &mut read,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert!(!read.active && read.subjects_len == 0);

    // Deactivating an inactive trigger is idempotent.
    error = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe {
            (api.set_trigger_active)(
                api.context,
                &NativeSpatialTriggerSetActiveRequest {
                    session,
                    trigger: 41,
                    active: false,
                    tick: 3,
                },
                &mut lifecycle,
                &mut error,
            )
        },
        ABI_OK
    );
    assert!(!lifecycle.active && lifecycle.facts_len == 0);
    assert_eq!(lifecycle.removed_overlap_count, 0);
    error = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe {
            (api.set_trigger_active)(
                api.context,
                &NativeSpatialTriggerSetActiveRequest {
                    session,
                    trigger: 999,
                    active: false,
                    tick: 3,
                },
                &mut lifecycle,
                &mut error,
            )
        },
        0
    );
    assert_eq!(
        take_operation_diagnostic_code(&api, error),
        "missing-trigger-definition"
    );
    assert_eq!(
        unsafe {
            (api.set_trigger_active)(
                api.context,
                &NativeSpatialTriggerSetActiveRequest {
                    session,
                    trigger: 41,
                    active: true,
                    tick: 4,
                },
                &mut lifecycle,
                &mut error,
            )
        },
        ABI_OK
    );
    assert_eq!(lifecycle.facts_len, 0);

    let active = [42_u64];
    let mut restored = NativeSpatialTriggerRestoreReceipt::default();
    assert_eq!(
        unsafe {
            (api.restore_triggers)(
                api.context,
                &NativeSpatialTriggerRestoreRequest {
                    session,
                    active_triggers: active.as_ptr(),
                    active_triggers_len: active.len(),
                    entities: entities.as_ptr(),
                    entities_len: entities.len(),
                },
                &mut restored,
                &mut error,
            )
        },
        ABI_OK
    );
    assert_eq!(
        (
            restored.registered_count,
            restored.active_count,
            restored.active_overlap_count,
        ),
        (2, 1, 1)
    );
    // Trigger 42 still overlaps subject 50 after restore.
    assert_eq!(
        unsafe {
            (api.read_trigger)(
                api.context,
                NativeSpatialTriggerReadRequest {
                    session,
                    trigger: 42,
                },
                &mut read,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let subjects = unsafe { std::slice::from_raw_parts(read.subjects, read.subjects_len) };
    assert!(read.active && subjects.len() == 1 && subjects[0].subject == 50);

    let repeated_active = [42_u64, 42_u64];
    error = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe {
            (api.restore_triggers)(
                api.context,
                &NativeSpatialTriggerRestoreRequest {
                    session,
                    active_triggers: repeated_active.as_ptr(),
                    active_triggers_len: repeated_active.len(),
                    entities: entities.as_ptr(),
                    entities_len: entities.len(),
                },
                &mut restored,
                &mut error,
            )
        },
        ABI_OK
    );
    assert_eq!(
        (
            restored.registered_count,
            restored.active_count,
            restored.active_overlap_count,
        ),
        (2, 1, 1)
    );

    assert_eq!(
        unsafe { (api.destroy_session)(api.context, session, std::ptr::null_mut()) },
        ABI_OK
    );
    assert_eq!(
        unsafe {
            (api.read_trigger)(
                api.context,
                NativeSpatialTriggerReadRequest {
                    session,
                    trigger: 42,
                },
                &mut read,
                std::ptr::null_mut(),
            )
        },
        0
    );
}
