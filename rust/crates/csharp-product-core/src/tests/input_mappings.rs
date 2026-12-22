use super::*;

static REMAPPING_CALLBACK_CONTEXT: AtomicUsize = AtomicUsize::new(0);
static REMAPPING_CALLBACK_REPLACE: AtomicUsize = AtomicUsize::new(0);
static REMAPPING_CALLBACK_STAGE: AtomicBool = AtomicBool::new(false);
static REMAPPING_CALLBACK_STATUS: AtomicI32 = AtomicI32::new(0);
static REMAPPING_CALLBACK_OUTCOME: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn remapping_callback_fixture_create(
    args: *const NativeProductCreateArgs,
    handle: *mut *mut c_void,
    error: *mut NativeProductCallError,
) -> i32 {
    let status = unsafe { drop_fixture_create(args, handle, error) };
    if status == ABI_OK {
        let input = unsafe { (*args).engine.input };
        REMAPPING_CALLBACK_CONTEXT.store(input.context as usize, Ordering::SeqCst);
        REMAPPING_CALLBACK_REPLACE
            .store(input.replace_physical_mappings as usize, Ordering::SeqCst);
    }
    status
}

unsafe extern "C" fn remapping_callback_fixture_update(
    handle: *mut c_void,
    args: *const NativeProductUpdateArgs,
    result: *mut NativeProductUpdateResult,
) -> i32 {
    if REMAPPING_CALLBACK_STAGE.swap(false, Ordering::SeqCst) {
        let mapping = NativeInputMapping {
            id: b"attack-f".as_ptr(),
            id_len: b"attack-f".len(),
            intent: b"fixture.attack".as_ptr(),
            intent_len: b"fixture.attack".len(),
            trigger_kind: NativeInputTriggerKind::Key,
            edge: NativeInputEdge::Pressed,
            axis: NativeInputAxis::None,
            keyboard: NativeKeyboardControl::KeyF,
            pointer_button: NativePointerButton::None,
            controller_button: NativeControllerButton::None,
            controller_axis: NativeControllerAxis::None,
            chord: ptr::null(),
            chord_len: 0,
            context: ptr::null(),
            context_len: 0,
        };
        let replace: NativeReplaceInputMappings =
            unsafe { std::mem::transmute(REMAPPING_CALLBACK_REPLACE.load(Ordering::SeqCst)) };
        let mut outcome = NativeInputMappingReplacementOutcome::Unavailable;
        let status = unsafe {
            replace(
                REMAPPING_CALLBACK_CONTEXT.load(Ordering::SeqCst) as *mut c_void,
                &mapping,
                1,
                &mut outcome,
                std::ptr::null_mut(),
            )
        };
        REMAPPING_CALLBACK_STATUS.store(status, Ordering::SeqCst);
        REMAPPING_CALLBACK_OUTCOME.store(outcome as usize, Ordering::SeqCst);
    }
    unsafe { direct_input_fixture_update(handle, args, result) }
}

fn remapping_callback_fixture_api() -> LoadedProductApi {
    let mut api = direct_input_fixture_api();
    api.create = remapping_callback_fixture_create;
    api.update = remapping_callback_fixture_update;
    api
}

#[test]
fn declared_mappings_are_refused_before_the_product_loads() {
    let root = content_fixture_root("mapping-refusal");
    fs::create_dir_all(&root).expect("mapping fixture content root");
    let content = staged_content(&root).expect("mapping fixture content");
    let config = CsharpProductRuntimeConfig::new(
        RuntimeInstanceId::new(1),
        CsharpProductRuntime::standard_realtime_config(),
        vec![
            DirectInputIntentDescriptor::new("move.forward", IntentValueKind::Digital)
                .expect("mapping fixture descriptor"),
        ],
    )
    .with_physical_mappings(vec![RuntimeInputMapping::new(
        "move",
        "move.missing",
        RuntimeInputTrigger::Key {
            code: runtime_input_model::KeyboardControl::KeyW,
            edge: InputEdge::Held,
            chord: Vec::new(),
            context: None,
        },
    )]);
    let error = CsharpProductRuntime::load_admitted_with(content, config, || {
        panic!("the product must not load with refused mappings")
    })
    .err()
    .expect("an unknown intent refuses");
    assert_eq!(error.code(), "CSHARP_INPUT_ADMISSION");
    assert!(error.to_string().contains("UnknownIntent"), "{error}");
    fs::remove_dir_all(root).expect("remove mapping fixture");
}

fn callback_remapping_fixture_runtime(label: &str) -> (CsharpProductRuntime, PathBuf) {
    let root = content_fixture_root(label);
    fs::create_dir_all(&root).expect("callback remapping fixture content root");
    let content = staged_content(&root).expect("callback remapping fixture content");
    let descriptor = DirectInputIntentDescriptor::new("fixture.attack", IntentValueKind::Digital)
        .expect("callback remapping descriptor");
    let old_mapping = RuntimeInputMapping::new(
        "attack-w",
        "fixture.attack",
        RuntimeInputTrigger::Key {
            code: runtime_input_model::KeyboardControl::KeyW,
            edge: InputEdge::Pressed,
            chord: Vec::new(),
            context: None,
        },
    );
    let runtime = CsharpProductRuntime::load_admitted_with(
        content,
        CsharpProductRuntimeConfig::new(
            RuntimeInstanceId::new(1),
            CsharpProductRuntime::standard_realtime_config(),
            vec![descriptor],
        )
        .with_physical_mappings(vec![old_mapping]),
        || Ok(remapping_callback_fixture_api()),
    )
    .expect("callback remapping runtime");
    (runtime, root)
}

#[test]
fn settled_mapping_replacement_fences_old_browser_input_and_delivers_fresh_edges() {
    let _guard = DIRECT_INPUT_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let _drop_guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    DIRECT_INPUT_CALLBACK_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    let (mut runtime, root) = remapping_fixture_runtime("mapping-replacement-fence");
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .expect("start fixture");
    runtime.admit_manual_step().expect("drain start clear");
    DIRECT_INPUT_CALLBACK_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();

    let old_binding = input_binding(&runtime.lifecycle);
    let old_press = RuntimeInputEvent::Physical(RuntimeInputIngress::new(
        old_binding,
        1,
        standard_input_context(),
        RuntimeInputFact::Key {
            code: runtime_input_model::KeyboardControl::KeyW,
            edge: runtime_input::PhysicalEdge::Pressed,
        },
    ));
    runtime
        .input(ProductHostInputBatch::new(vec![old_press]))
        .expect("queue old physical edge");
    let replacement = CompiledInputMappings::standard(
        runtime.direct_intents.clone(),
        [RuntimeInputMapping::new(
            "attack-f",
            "fixture.attack",
            RuntimeInputTrigger::Key {
                code: runtime_input_model::KeyboardControl::KeyF,
                edge: InputEdge::Pressed,
                chord: Vec::new(),
                context: None,
            },
        )],
    )
    .expect("compile replacement");
    runtime
        .settle_input_mapping_replacement(replacement)
        .expect("settle replacement");
    let fresh_binding = input_binding(&runtime.lifecycle);
    assert_ne!(fresh_binding, old_binding);
    assert_eq!(
        runtime.pending_inputs.len(),
        1,
        "old queued facts are replaced by one clear"
    );
    let stale = runtime
        .input(ProductHostInputBatch::new(vec![
            RuntimeInputEvent::Physical(RuntimeInputIngress::new(
                old_binding,
                2,
                standard_input_context(),
                RuntimeInputFact::Key {
                    code: runtime_input_model::KeyboardControl::KeyW,
                    edge: runtime_input::PhysicalEdge::Pressed,
                },
            )),
        ]))
        .expect("old binding is a safe stale drop");
    assert!(
        !stale.result().is_accepted(),
        "old-binding inflight input cannot be remapped"
    );
    runtime
        .input(ProductHostInputBatch::new(vec![
            RuntimeInputEvent::Physical(RuntimeInputIngress::new(
                fresh_binding,
                1,
                standard_input_context(),
                RuntimeInputFact::Key {
                    code: runtime_input_model::KeyboardControl::KeyF,
                    edge: runtime_input::PhysicalEdge::Pressed,
                },
            )),
        ]))
        .expect("fresh physical edge is admitted");
    runtime.admit_manual_step().expect("deliver fresh edge");
    let events = DIRECT_INPUT_CALLBACK_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    assert_eq!(events.len(), 1);
    assert!(events[0]
        .iter()
        .any(|event| event.kind == NativeInputEventKind::MappedDigital
            && event.intent == b"fixture.attack"));
    assert!(!events[0].iter().any(|event| event.intent == b"attack-w"));
    drop(runtime);
    fs::remove_dir_all(root).expect("remove remapping fixture content");
}

#[test]
fn update_callback_staged_mapping_rebinds_the_browser_and_delivers_fresh_edges() {
    let _guard = DIRECT_INPUT_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let _drop_guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    REMAPPING_CALLBACK_STAGE.store(false, Ordering::SeqCst);
    REMAPPING_CALLBACK_STATUS.store(0, Ordering::SeqCst);
    REMAPPING_CALLBACK_OUTCOME.store(0, Ordering::SeqCst);
    DIRECT_INPUT_CALLBACK_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    let (mut runtime, root) = callback_remapping_fixture_runtime("callback-mapping-replacement");
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .expect("start fixture");
    runtime.admit_manual_step().expect("drain start clear");
    let old_binding = input_binding(&runtime.lifecycle);
    REMAPPING_CALLBACK_STAGE.store(true, Ordering::SeqCst);
    let (_, outputs) = runtime
        .admit_manual_step()
        .expect("settle callback mapping")
        .into_parts();
    assert_eq!(REMAPPING_CALLBACK_STATUS.load(Ordering::SeqCst), ABI_OK);
    assert_eq!(
        REMAPPING_CALLBACK_OUTCOME.load(Ordering::SeqCst) as u32,
        NativeInputMappingReplacementOutcome::Staged as u32
    );
    let fresh_binding = input_binding(&runtime.lifecycle);
    assert_ne!(fresh_binding, old_binding);
    assert!(outputs.iter().any(|output| matches!(output, RuntimePublication::Binding { runtime, .. } if *runtime == fresh_binding)));
    assert!(outputs.iter().any(|output| matches!(output, RuntimePublication::CompleteBaseline { runtime, .. } if *runtime == fresh_binding)));
    assert!(
        !outputs
            .iter()
            .any(|output| matches!(output, RuntimePublication::Frame(_))),
        "a mapping replacement rebinds in place without a world snapshot"
    );
    assert_eq!(
        runtime.pending_inputs.len(),
        1,
        "callback replacement leaves one clear fact"
    );

    DIRECT_INPUT_CALLBACK_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    runtime
        .input(ProductHostInputBatch::new(vec![
            RuntimeInputEvent::Physical(RuntimeInputIngress::new(
                fresh_binding,
                1,
                standard_input_context(),
                RuntimeInputFact::Key {
                    code: runtime_input_model::KeyboardControl::KeyF,
                    edge: runtime_input::PhysicalEdge::Pressed,
                },
            )),
        ]))
        .expect("fresh binding input");
    runtime
        .admit_manual_step()
        .expect("deliver fresh mapped edge");
    let events = DIRECT_INPUT_CALLBACK_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    assert_eq!(events.len(), 1);
    assert!(events[0]
        .iter()
        .any(|event| event.kind == NativeInputEventKind::MappedDigital
            && event.intent == b"fixture.attack"));
    drop(runtime);
    fs::remove_dir_all(root).expect("remove callback remapping fixture content");
}
