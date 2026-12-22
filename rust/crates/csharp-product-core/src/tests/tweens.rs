use super::*;

/// The graphics and tween tables from the tween fixture's create.
struct FixtureTweenTables(NativeGraphicsApi, NativeTweenApi);

// SAFETY: tests serialize fixture products with DROP_FIXTURE_GATE and use
// the tables only inside that product's callbacks.
unsafe impl Send for FixtureTweenTables {}
static FIXTURE_TWEEN_TABLES: Mutex<Option<FixtureTweenTables>> = Mutex::new(None);
static TWEEN_FIXTURE_UPDATES: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn tween_fixture_create(
    args: *const NativeProductCreateArgs,
    handle: *mut *mut c_void,
    error: *mut NativeProductCallError,
) -> i32 {
    // SAFETY: product creation receives the live Engine service table.
    let engine = unsafe { (*args).engine };
    *FIXTURE_TWEEN_TABLES
        .lock()
        .unwrap_or_else(PoisonError::into_inner) =
        Some(FixtureTweenTables(engine.graphics, engine.tween));
    unsafe { drop_fixture_create(args, handle, error) }
}

/// Its first update publishes a cube as object 7 at x = 2 and starts a
/// one-second world hop from one unit behind it; later updates do
/// nothing, so whatever moves the cube afterwards is the Engine.
unsafe extern "C" fn tween_fixture_update(
    _handle: *mut c_void,
    _args: *const NativeProductUpdateArgs,
    result: *mut NativeProductUpdateResult,
) -> i32 {
    unsafe { *result = NativeProductUpdateResult::None };
    if TWEEN_FIXTURE_UPDATES.fetch_add(1, Ordering::SeqCst) > 0 {
        return ABI_OK;
    }
    let tables = FIXTURE_TWEEN_TABLES
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let FixtureTweenTables(graphics, tween) = tables.as_ref().expect("fixture tables");
    let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
    let mut cube = NativeAppearanceHandle::default();
    let request = NativePrimitiveAppearanceRequest {
        geometry: NativePrimitiveGeometry::Cube,
        wireframe: false,
        color: NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        },
    };
    let unit = NativeVec3 {
        x: 1.0,
        y: 1.0,
        z: 1.0,
    };
    // SAFETY: the tables and their contexts are live for this call.
    unsafe {
        assert_eq!(
            (graphics.create_primitive)(graphics.context, request, &mut cube, &mut error),
            ABI_OK
        );
        let fact = NativeAppearanceFact {
            object_id: 7,
            has_parent_object: false,
            parent_object_id: 0,
            transform: NativeTransform {
                translation: NativeVec3 {
                    x: 2.0,
                    y: 0.0,
                    z: 0.0,
                },
                rotation: NativeQuat {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    w: 1.0,
                },
                scale: unit,
            },
            appearance: cube,
            visible: true,
            layer: NativeRenderLayer::Scene,
            shadow_casting: Default::default(),
        };
        assert_eq!(
            (graphics.publish_snapshot)(graphics.context, &fact, 1, &mut error),
            ABI_OK
        );
        let zero = NativeVec4 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 0.0,
        };
        let segment = NativeTweenSegment {
            start_seconds: 0.0,
            duration_seconds: 1.0,
            channel: NativeTweenChannel::Translation,
            layer: NativeTweenLayer::Base,
            shape: NativeTweenShape::Tween,
            easing: NativeTweenEasing {
                kind: NativeTweenEasingKind::Linear,
                parameter_0: 0.0,
                parameter_1: 0.0,
                parameter_2: 0.0,
                parameter_3: 0.0,
            },
            from: NativeVec4 { x: -1.0, ..zero },
            to: zero,
            arc: NativeVec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            frequency: 0.0,
            seed: 0,
            before: zero,
            after: zero,
        };
        let start = NativeTweenStartRequest {
            object_id: 7,
            segments: &segment,
            segments_len: 1,
            markers: std::ptr::null(),
            markers_len: 0,
            iterations: 1,
            forever: false,
            yoyo: false,
            clock: NativeTweenClock::World,
            start: NativeTweenStart::Replace,
            elapsed_seconds: 0.0,
        };
        let mut readout = std::mem::zeroed::<NativeTweenReadout>();
        assert_eq!(
            (tween.start)(tween.context, &start, &mut readout, &mut error),
            ABI_OK
        );
    }
    ABI_OK
}

/// The x of every transform the publications wrote, in order.
fn written_x(publications: &[RuntimePublication]) -> Vec<f32> {
    publications
        .iter()
        .filter_map(|publication| match publication {
            RuntimePublication::Frame(frame) => Some(frame),
            _ => None,
        })
        .flat_map(|frame| &frame.ops)
        .filter_map(|op| match op {
            render_model::RenderDiff::Update {
                transform: Some(transform),
                ..
            } => Some(transform.translation[0]),
            _ => None,
        })
        .collect()
}

#[test]
fn world_tweens_move_at_every_observation_between_fixed_steps() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    TWEEN_FIXTURE_UPDATES.store(0, Ordering::SeqCst);
    let root = content_fixture_root("tween-presentation-cadence");
    fs::create_dir_all(&root).expect("tween fixture content root");
    let content = staged_content(&root).expect("tween fixture content");
    let mut runtime = CsharpProductRuntime::load_admitted_with(
        content,
        CsharpProductRuntimeConfig::new(
            RuntimeInstanceId::new(1),
            RuntimeLifecycleConfig::new(30, 2).expect("30 Hz realtime"),
            Vec::new(),
        ),
        || {
            let mut api = drop_fixture_api();
            api.create = tween_fixture_create;
            api.update = tween_fixture_update;
            Ok(api)
        },
    )
    .expect("tween fixture runtime");
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .unwrap();
    let mut observe = |milliseconds: u64| {
        let (_, publications) = runtime
            .advance_realtime(CanonicalU64::new(milliseconds * 1_000_000))
            .unwrap()
            .into_parts();
        written_x(&publications)
    };
    observe(0);
    // The first 30 Hz step: the product publishes and starts the hop,
    // which shows its start.
    let started = observe(34);
    assert_eq!(TWEEN_FIXTURE_UPDATES.load(Ordering::SeqCst), 1);
    assert!(
        (started.last().unwrap() - 1.0).abs() < 1.0e-4,
        "{started:?}"
    );
    // Observations between steps call no product, yet the hop moves by
    // the world time owed toward the next step.
    let mut shown = Vec::new();
    for milliseconds in [44, 54, 64] {
        let written = observe(milliseconds);
        assert_eq!(written.len(), 1, "at {milliseconds} ms: {written:?}");
        shown.push(written[0]);
    }
    assert_eq!(TWEEN_FIXTURE_UPDATES.load(Ordering::SeqCst), 1);
    for (x, elapsed) in shown.iter().zip([0.010_f32, 0.020, 0.030]) {
        assert!((x - (1.0 + elapsed)).abs() < 1.0e-3, "{shown:?}");
    }
    // The next step's update continues from there.
    let stepped = observe(70);
    assert_eq!(TWEEN_FIXTURE_UPDATES.load(Ordering::SeqCst), 2);
    assert!(
        (stepped.last().unwrap() - 1.036).abs() < 1.0e-3,
        "{stepped:?}"
    );
    drop(runtime);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn presentation_between_observations_moves_tweens_without_calling_the_product() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    TWEEN_FIXTURE_UPDATES.store(0, Ordering::SeqCst);
    let root = content_fixture_root("tween-presentation-ticks");
    fs::create_dir_all(&root).expect("tween fixture content root");
    let content = staged_content(&root).expect("tween fixture content");
    let cadence = PresentationCadence::default();
    cadence.set(std::time::Duration::from_millis(10));
    let mut runtime = CsharpProductRuntime::load_admitted_with(
        content,
        CsharpProductRuntimeConfig::new(
            RuntimeInstanceId::new(1),
            RuntimeLifecycleConfig::new(30, 2).expect("30 Hz realtime"),
            Vec::new(),
        )
        .with_presentation_cadence(cadence),
        || {
            let mut api = drop_fixture_api();
            api.create = tween_fixture_create;
            api.update = tween_fixture_update;
            Ok(api)
        },
    )
    .expect("tween fixture runtime");
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .unwrap();
    let ns = |milliseconds: u64| CanonicalU64::new(milliseconds * 1_000_000);
    runtime.advance_realtime(ns(0)).unwrap();
    // Nothing plays yet, so the host is offered no presentation.
    assert_eq!(runtime.presentation_interval(), None);
    let (_, publications) = runtime.advance_realtime(ns(34)).unwrap().into_parts();
    assert!((written_x(&publications).last().unwrap() - 1.0).abs() < 1.0e-4);
    // A hop plays and the display is faster than the 30 Hz steps.
    assert_eq!(
        runtime.presentation_interval(),
        Some(std::time::Duration::from_millis(10))
    );
    let mut shown = Vec::new();
    for milliseconds in [44, 54, 64] {
        let receipt = runtime
            .present_realtime(ns(milliseconds))
            .unwrap()
            .expect("a presentation while the hop plays");
        let written = written_x(&receipt.into_parts().1);
        assert_eq!(written.len(), 1, "at {milliseconds} ms: {written:?}");
        shown.push(written[0]);
    }
    assert_eq!(TWEEN_FIXTURE_UPDATES.load(Ordering::SeqCst), 1);
    for (x, elapsed) in shown.iter().zip([0.010_f32, 0.020, 0.030]) {
        assert!((x - (1.0 + elapsed)).abs() < 1.0e-3, "{shown:?}");
    }
    // The next step neither repeats nor loses the time they showed.
    let (_, publications) = runtime.advance_realtime(ns(70)).unwrap().into_parts();
    assert_eq!(TWEEN_FIXTURE_UPDATES.load(Ordering::SeqCst), 2);
    assert!(
        (written_x(&publications).last().unwrap() - 1.036).abs() < 1.0e-3,
        "{:?}",
        written_x(&publications)
    );
    // Held inspection time shows nothing between observations.
    runtime
        .execute_time_debug("engine.time.mode manual")
        .unwrap();
    assert_eq!(runtime.presentation_interval(), None);
    assert!(runtime.present_realtime(ns(80)).unwrap().is_none());
    drop(runtime);
    fs::remove_dir_all(root).unwrap();
}
