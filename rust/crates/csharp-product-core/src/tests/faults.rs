use super::*;

static VOXEL_FAILURE_ENABLED: AtomicBool = AtomicBool::new(false);
static VOXEL_FAILURE_SESSION: AtomicU64 = AtomicU64::new(0);
static VOXEL_FAILURE_PRESENTATION: AtomicU64 = AtomicU64::new(0);
static VOXEL_FAILURE_SPATIAL_CONTEXT: AtomicUsize = AtomicUsize::new(0);
static VOXEL_FAILURE_DESTROY_SESSION: AtomicUsize = AtomicUsize::new(0);
static VOXEL_FAILURE_DESTROY_SESSION_ENABLED: AtomicBool = AtomicBool::new(false);
static VOXEL_FAILURE_DESTROY_SESSION_STATUS: AtomicI32 = AtomicI32::new(0);
static VOXEL_FAILURE_VOXEL_CONTEXT: AtomicUsize = AtomicUsize::new(0);
static VOXEL_FAILURE_APPLY_EDITS: AtomicUsize = AtomicUsize::new(0);
static VOXEL_FAILURE_PRESENTATION_CONTEXT: AtomicUsize = AtomicUsize::new(0);
static VOXEL_FAILURE_REFRESH_SCENE: AtomicUsize = AtomicUsize::new(0);
static VOXEL_FAILURE_APPLY_STATUS: AtomicI32 = AtomicI32::new(0);
static VOXEL_FAILURE_REFRESH_STATUS: AtomicI32 = AtomicI32::new(0);

static PRODUCT_ERROR_RELEASES: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn voxel_failure_fixture_create(
    args: *const NativeProductCreateArgs,
    handle: *mut *mut c_void,
    error: *mut NativeProductCallError,
) -> i32 {
    let status = unsafe { drop_fixture_create(args, handle, error) };
    if status == ABI_OK {
        // SAFETY: product creation receives the live Engine service table.
        // The focused fixture uses these function pointers only during one
        // synchronous update callback in this same runtime incarnation.
        let engine = unsafe { (*args).engine };
        VOXEL_FAILURE_SPATIAL_CONTEXT.store(engine.spatial.context as usize, Ordering::SeqCst);
        VOXEL_FAILURE_DESTROY_SESSION
            .store(engine.spatial.destroy_session as usize, Ordering::SeqCst);
        VOXEL_FAILURE_VOXEL_CONTEXT.store(engine.voxel.context as usize, Ordering::SeqCst);
        VOXEL_FAILURE_APPLY_EDITS.store(engine.voxel.apply_edits as usize, Ordering::SeqCst);
        VOXEL_FAILURE_PRESENTATION_CONTEXT.store(
            engine.voxel_scene_presentation.context as usize,
            Ordering::SeqCst,
        );
        VOXEL_FAILURE_REFRESH_SCENE.store(
            engine.voxel_scene_presentation.refresh_scene as usize,
            Ordering::SeqCst,
        );
    }
    status
}

unsafe extern "C" fn voxel_failure_fixture_update(
    _handle: *mut c_void,
    _args: *const NativeProductUpdateArgs,
    result: *mut NativeProductUpdateResult,
) -> i32 {
    UPDATE_CALLBACK_CALLS.fetch_add(1, Ordering::SeqCst);
    if VOXEL_FAILURE_DESTROY_SESSION_ENABLED.swap(false, Ordering::SeqCst) {
        // SAFETY: the fixture stores the spatial function pointer from its
        // own live Engine table and invokes it synchronously in this
        // generated product callback.
        let destroy: NativeDestroySpatialSession =
            unsafe { std::mem::transmute(VOXEL_FAILURE_DESTROY_SESSION.load(Ordering::SeqCst)) };
        let status = unsafe {
            destroy(
                VOXEL_FAILURE_SPATIAL_CONTEXT.load(Ordering::SeqCst) as *mut c_void,
                NativeSpatialSessionHandle {
                    value: VOXEL_FAILURE_SESSION.load(Ordering::SeqCst),
                },
                std::ptr::null_mut(),
            )
        };
        VOXEL_FAILURE_DESTROY_SESSION_STATUS.store(status, Ordering::SeqCst);
    }
    if VOXEL_FAILURE_ENABLED.swap(false, Ordering::SeqCst) {
        // SAFETY: the fixture stores exact function pointers from its own
        // live Engine table in create, and invokes them synchronously in
        // this generated product callback.
        let apply: NativeApplyVoxelEdits =
            unsafe { std::mem::transmute(VOXEL_FAILURE_APPLY_EDITS.load(Ordering::SeqCst)) };
        let refresh: NativeRefreshVoxelScenePresentation =
            unsafe { std::mem::transmute(VOXEL_FAILURE_REFRESH_SCENE.load(Ordering::SeqCst)) };
        let clear = [NativeVoxelEdit {
            state: 0,
            kind: NativeVoxelEditKind::Clear,
            address: NativeVoxelAddress { x: 0, y: 0, z: 0 },
            material_slot: 0,
        }];
        let mut receipt = NativeVoxelEditReceipt::default();
        let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        let apply_status = unsafe {
            apply(
                VOXEL_FAILURE_VOXEL_CONTEXT.load(Ordering::SeqCst) as *mut c_void,
                &NativeVoxelEditTransaction {
                    session: NativeSpatialSessionHandle {
                        value: VOXEL_FAILURE_SESSION.load(Ordering::SeqCst),
                    },
                    edits: clear.as_ptr(),
                    edits_len: clear.len(),
                    ..Default::default()
                },
                &mut receipt,
                &mut error,
            )
        };
        VOXEL_FAILURE_APPLY_STATUS.store(apply_status, Ordering::SeqCst);
        let mut readout = NativeVoxelScenePresentationReadout::default();
        let refresh_status = unsafe {
            refresh(
                VOXEL_FAILURE_PRESENTATION_CONTEXT.load(Ordering::SeqCst) as *mut c_void,
                NativeVoxelScenePresentationHandle {
                    value: VOXEL_FAILURE_PRESENTATION.load(Ordering::SeqCst),
                },
                &mut readout,
                &mut std::mem::zeroed::<NativeOperationErrorReceipt>(),
            )
        };
        VOXEL_FAILURE_REFRESH_STATUS.store(refresh_status, Ordering::SeqCst);
        if apply_status != ABI_OK || refresh_status != ABI_OK || receipt.accepted_revision != 2 {
            return 0;
        }
    }
    // SAFETY: the fixture owns the provided writable result pointer.
    unsafe { *result = NativeProductUpdateResult::None };
    UPDATE_CALLBACK_STATUS.load(Ordering::SeqCst)
}

unsafe extern "C" fn product_error_fixture_create(
    _args: *const NativeProductCreateArgs,
    handle: *mut *mut c_void,
    result: *mut NativeProductCallError,
) -> i32 {
    let service = b"Animation";
    let operation = b"OpenAnimatedMesh";
    let message = b"CSHARP_ANIMATION_RESOURCE_UNKNOWN: missing-diagnostic.glb";
    // SAFETY: the fixture writes the caller-owned output pointers and
    // exposes static bytes until the matching release callback.
    unsafe {
        *handle = std::ptr::NonNull::<u8>::dangling().as_ptr().cast();
        *result = NativeProductCallError {
            service: NativeUtf8Slice {
                bytes: service.as_ptr(),
                len: service.len(),
            },
            operation: NativeUtf8Slice {
                bytes: operation.as_ptr(),
                len: operation.len(),
            },
            status: 0,
            message: NativeUtf8Slice {
                bytes: message.as_ptr(),
                len: message.len(),
            },
        };
    }
    99
}

unsafe extern "C" fn product_error_fixture_read(
    _handle: *mut c_void,
    result: *mut NativeProductCallError,
) -> i32 {
    // SAFETY: the fixture receives the call helper's writable result.
    unsafe { *result = NativeProductCallError::default() };
    ABI_OK
}

unsafe extern "C" fn product_error_fixture_release(
    _handle: *mut c_void,
    _result: *const NativeProductCallError,
) {
    PRODUCT_ERROR_RELEASES.fetch_add(1, Ordering::SeqCst);
}

fn product_error_fixture_api() -> LoadedProductApi {
    let mut api = drop_fixture_api();
    api.create = product_error_fixture_create;
    api.read_call_error = product_error_fixture_read;
    api.release_call_error = product_error_fixture_release;
    api
}

fn voxel_failure_fixture_api() -> LoadedProductApi {
    let mut api = drop_fixture_api();
    api.create = voxel_failure_fixture_create;
    api.update = voxel_failure_fixture_update;
    api
}

fn voxel_failure_fixture_runtime_with_diagnostics(
    label: &str,
    diagnostics: ProductHostLog,
) -> (CsharpProductRuntime, PathBuf) {
    let root = content_fixture_root(label);
    fs::create_dir_all(&root).expect("voxel failure fixture content root");
    let content = staged_content(&root).expect("voxel failure fixture content");
    let runtime = CsharpProductRuntime::load_admitted_with(
        content,
        CsharpProductRuntimeConfig::new(
            RuntimeInstanceId::new(1),
            CsharpProductRuntime::standard_realtime_config(),
            Vec::new(),
        )
        .with_diagnostics(diagnostics),
        || Ok(voxel_failure_fixture_api()),
    )
    .expect("voxel failure fixture runtime");
    (runtime, root)
}

#[test]
fn escaped_update_faults_keeps_the_product_and_resume_continues() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    DROP_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    let diagnostics = ProductHostLog::new(Default::default()).expect("fixture diagnostics");
    UPDATE_CALLBACK_CALLS.store(0, Ordering::SeqCst);
    UPDATE_CALLBACK_PUBLISH_DIAGNOSTIC.store(true, Ordering::SeqCst);
    UPDATE_CALLBACK_DIAGNOSTIC_STATUS.store(0, Ordering::SeqCst);
    UPDATE_CALLBACK_STATUS.store(ABI_OK, Ordering::SeqCst);
    UPDATE_CALLBACK_PUBLISH_DIAGNOSTIC.store(false, Ordering::SeqCst);
    UPDATE_CALLBACK_PUBLISH_UI.store(true, Ordering::SeqCst);
    let (mut runtime, root) =
        drop_fixture_runtime_with_diagnostics("faulted-update", diagnostics.clone());
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .expect("fixture start");
    // An ordinary update publishes the HUD before the throwing one.
    runtime.admit_manual_step().expect("ordinary update");
    assert_eq!(
        runtime
            .services
            .snapshot_ui_projections(ui_binding(&runtime.lifecycle))
            .len(),
        1
    );
    UPDATE_CALLBACK_CALLS.store(0, Ordering::SeqCst);
    UPDATE_CALLBACK_PUBLISH_DIAGNOSTIC.store(true, Ordering::SeqCst);
    UPDATE_CALLBACK_STATUS.store(99, Ordering::SeqCst);
    let (_, outputs) = runtime
        .admit_manual_step()
        .expect("an escaped exception faults instead of failing the operation")
        .into_parts();
    assert_eq!(runtime.lifecycle.state(), RuntimeState::Faulted);
    assert!(
        outputs
            .iter()
            .any(|output| publication_kind(output) == "complete-baseline"),
        "renderers get a fresh baseline after the fault"
    );
    // The browser clears UI when the binding changes, so the fault
    // binding carries the retained HUD projection with it.
    let kinds: Vec<_> = outputs
        .iter()
        .map(|output| publication_kind(output).to_owned())
        .collect();
    let binding = kinds.iter().rposition(|kind| kind == "binding").unwrap();
    assert!(
        kinds[binding..].iter().any(|kind| kind == "ui-projection"),
        "fault outputs after the binding: {kinds:?}"
    );
    assert_eq!(
        UPDATE_CALLBACK_DIAGNOSTIC_STATUS.load(Ordering::SeqCst),
        ABI_OK
    );
    assert!(
        diagnostics
            .snapshot()
            .events
            .iter()
            .any(|event| event.code() == "FIXTURE_IMMEDIATE_MUTATION"),
        "what the call did before the exception is kept"
    );
    runtime
        .admit_manual_step()
        .expect_err("a faulted lifecycle admits no simulation");
    assert_eq!(UPDATE_CALLBACK_CALLS.load(Ordering::SeqCst), 1);

    UPDATE_CALLBACK_STATUS.store(ABI_OK, Ordering::SeqCst);
    runtime
        .lifecycle(ProductHostLifecycleOperation::Resume)
        .expect("resume continues the same product");
    runtime.admit_manual_step().expect("simulation continues");
    assert_eq!(UPDATE_CALLBACK_CALLS.load(Ordering::SeqCst), 2);
    drop(runtime);
    let events = DROP_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    assert!(events.contains(&"shutdown"));
    assert!(events.contains(&"destroy"));
    fs::remove_dir_all(root).expect("remove faulted fixture content");
}

fn long_product_error() -> &'static str {
    static MESSAGE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    MESSAGE.get_or_init(|| {
        let mut message = String::from("System.InvalidOperationException: fixture failure\n");
        for frame in 0..64 {
            message.push_str(&format!(
                "   at Fixture.Frame{frame}() in /src/Fixture.cs:line {frame}\n"
            ));
        }
        message
    })
}

unsafe extern "C" fn long_product_error_read(
    _handle: *mut c_void,
    result: *mut NativeProductCallError,
) -> i32 {
    let message = long_product_error().as_bytes();
    // SAFETY: the fixture writes the call helper's result and exposes
    // static bytes until the matching release callback.
    unsafe {
        *result = NativeProductCallError {
            service: NativeUtf8Slice::default(),
            operation: NativeUtf8Slice::default(),
            status: 99,
            message: NativeUtf8Slice {
                bytes: message.as_ptr(),
                len: message.len(),
            },
        };
    }
    ABI_OK
}

#[test]
fn a_fault_line_is_the_first_detail_line_bounded() {
    let failure = CsharpProductRuntimeError::new(
        "CSHARP_PRODUCT_CALL",
        format!(
            "product callback returned status 99: {}",
            long_product_error()
        ),
    );
    assert_eq!(
        fault_line("update", &failure),
        "rusty: product update faulted: CSHARP_PRODUCT_CALL: product callback returned status 99: System.InvalidOperationException: fixture failure"
    );
    let long = CsharpProductRuntimeError::new("CSHARP_PRODUCT_CALL", "é".repeat(2_000));
    let line = fault_line("start", &long);
    assert!(line.ends_with("..."));
    assert!(!line.contains('\n'));
    assert!(line.chars().count() < 900);
}

#[test]
fn long_multiline_product_error_is_reported_whole_without_panicking() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let diagnostics = ProductHostLog::new(Default::default()).expect("fixture diagnostics");
    UPDATE_CALLBACK_PUBLISH_DIAGNOSTIC.store(false, Ordering::SeqCst);
    UPDATE_CALLBACK_STATUS.store(99, Ordering::SeqCst);
    let (mut runtime, root) =
        drop_fixture_runtime_with_diagnostics("long-product-error", diagnostics.clone());
    runtime.api.read_call_error = long_product_error_read;
    runtime.api.release_call_error = product_error_fixture_release;
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .expect("fixture start");
    runtime
        .admit_manual_step()
        .expect("a failed callback still returns its receipt");
    UPDATE_CALLBACK_STATUS.store(ABI_OK, Ordering::SeqCst);
    assert_eq!(runtime.lifecycle.state(), RuntimeState::Faulted);
    assert!(long_product_error().len() > 1_024);
    assert!(
        diagnostics
            .snapshot()
            .events
            .iter()
            .any(|event| event.message().contains(long_product_error())),
        "the complete multiline product error reaches runtime diagnostics"
    );
    drop(runtime);
    fs::remove_dir_all(root).expect("remove long-error fixture content");
}

#[test]
fn exception_after_a_voxel_edit_publishes_the_edit_and_a_fresh_baseline() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let diagnostics = ProductHostLog::new(Default::default()).expect("fixture diagnostics");
    UPDATE_CALLBACK_CALLS.store(0, Ordering::SeqCst);
    UPDATE_CALLBACK_STATUS.store(99, Ordering::SeqCst);
    VOXEL_FAILURE_DESTROY_SESSION_ENABLED.store(false, Ordering::SeqCst);
    VOXEL_FAILURE_DESTROY_SESSION_STATUS.store(0, Ordering::SeqCst);
    VOXEL_FAILURE_APPLY_STATUS.store(0, Ordering::SeqCst);
    VOXEL_FAILURE_REFRESH_STATUS.store(0, Ordering::SeqCst);
    let (mut runtime, root) =
        voxel_failure_fixture_runtime_with_diagnostics("voxel-edit-exception", diagnostics);
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .expect("start voxel failure fixture");
    let (session, presentation) = commit_voxel_presentation_for_recovery(&mut runtime);
    VOXEL_FAILURE_SESSION.store(session.value, Ordering::SeqCst);
    VOXEL_FAILURE_PRESENTATION.store(presentation.value, Ordering::SeqCst);
    VOXEL_FAILURE_ENABLED.store(true, Ordering::SeqCst);
    let (_, outputs) = runtime
        .admit_manual_step()
        .expect("the fault still publishes the call's work")
        .into_parts();
    VOXEL_FAILURE_ENABLED.store(false, Ordering::SeqCst);
    UPDATE_CALLBACK_STATUS.store(ABI_OK, Ordering::SeqCst);
    assert_eq!(VOXEL_FAILURE_APPLY_STATUS.load(Ordering::SeqCst), ABI_OK);
    assert_eq!(VOXEL_FAILURE_REFRESH_STATUS.load(Ordering::SeqCst), ABI_OK);
    let encoded = outputs.iter().map(publication_value).collect::<Vec<_>>();
    assert!(encoded.iter().any(|output| {
        output["kind"] == "frame"
            && output["frame"]["ops"]
                .as_array()
                .is_some_and(|ops| ops.iter().any(|operation| operation["destroy"].is_object()))
    }));
    assert!(encoded
        .iter()
        .any(|output| output["kind"] == "complete-baseline"));
    assert_eq!(runtime.lifecycle.state(), RuntimeState::Faulted);
    drop(runtime);
    fs::remove_dir_all(root).expect("remove voxel edit fixture content");
}

#[test]
fn failed_create_copies_named_engine_diagnostic_and_destroys_the_product() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    PRODUCT_ERROR_RELEASES.store(0, Ordering::SeqCst);
    DROP_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();

    let root = content_fixture_root("product-create-diagnostic");
    fs::create_dir_all(&root).expect("product error fixture content root");
    let content = staged_content(&root).expect("product error fixture content");
    let error = match CsharpProductRuntime::load_admitted_with(
        content,
        CsharpProductRuntimeConfig::new(
            RuntimeInstanceId::new(1),
            CsharpProductRuntime::standard_realtime_config(),
            Vec::new(),
        ),
        || Ok(product_error_fixture_api()),
    ) {
        Ok(_) => panic!("named Engine create failure must reject the product"),
        Err(error) => error,
    };

    assert_eq!(error.code(), "CSHARP_PRODUCT_CALL");
    assert!(error
        .detail()
        .contains("Animation.OpenAnimatedMesh returned status 0"));
    assert!(error
        .detail()
        .contains("CSHARP_ANIMATION_RESOURCE_UNKNOWN: missing-diagnostic.glb"));
    assert_eq!(PRODUCT_ERROR_RELEASES.load(Ordering::SeqCst), 1);
    assert_eq!(
        DROP_EVENTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_slice(),
        ["destroy"]
    );
    fs::remove_dir_all(root).expect("remove product error fixture content");
}

#[test]
fn lifecycle_readout_projects_owner_fault_and_restart_reset() {
    let mut lifecycle = RuntimeLifecycle::new(
        RuntimeInstanceId::new(1),
        CsharpProductRuntime::standard_realtime_config(),
    );
    lifecycle.start().expect("start lifecycle");
    lifecycle.admit_manual_step().expect("admit one step");
    let before_fault = lifecycle.readout();
    lifecycle
        .report_fault(runtime_lifecycle::RuntimeFault::OwnerReported)
        .expect("report owner fault");

    let faulted = lifecycle.readout();
    let expected_faulted =
        ProductHostRuntimeReadout::new(dev_binding(faulted), ProductHostRuntimeState::Faulted)
            .with_counters(
                before_fault.admitted_simulation_steps(),
                before_fault
                    .dropped_realtime_steps()
                    .min(u128::from(u64::MAX)) as u64,
                before_fault.clock_regressions(),
            )
            .with_clock(0, None)
            .with_fault(ProductHostRuntimeFault::OwnerReported);
    assert_eq!(dev_readout(faulted), expected_faulted);

    lifecycle.restart().expect("restart lifecycle");
    let restarted = lifecycle.readout();
    let expected_restarted =
        ProductHostRuntimeReadout::new(dev_binding(restarted), ProductHostRuntimeState::Running)
            .with_counters(0, 0, 0)
            .with_clock(0, None);
    assert_eq!(dev_readout(restarted), expected_restarted);
}

#[test]
fn lifecycle_and_input_fault_codes_preserve_variant_identity() {
    let clock_regression = runtime_lifecycle::RuntimeLifecycleError::ClockRegression {
        previous: HostMonotonicTime::from_nanoseconds(2),
        observed: HostMonotonicTime::from_nanoseconds(1),
    };
    assert_eq!(
        lifecycle_runtime_error(clock_regression).code(),
        "CSHARP_LIFECYCLE_CLOCK_REGRESSION"
    );
    assert_eq!(
        lifecycle_runtime_error(
            runtime_lifecycle::RuntimeLifecycleError::GameplayAdvanceWithoutRate
        )
        .code(),
        "CSHARP_LIFECYCLE_GAMEPLAY_ADVANCE_WITHOUT_RATE"
    );
    assert_eq!(
        input_error_code(&runtime_input::RuntimeInputError::BindingMismatch),
        "CSHARP_INPUT_BINDING_MISMATCH"
    );
}
