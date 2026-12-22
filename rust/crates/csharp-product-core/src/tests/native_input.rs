use super::*;
use crate::native_input::keyboard_control;

#[test]
fn backspace_and_function_keys_cross_to_the_product_abi() {
    for (code, native) in [
        (
            runtime_input_model::KeyboardControl::Backspace,
            NativeKeyboardControl::Backspace,
        ),
        (
            runtime_input_model::KeyboardControl::F1,
            NativeKeyboardControl::F1,
        ),
        (
            runtime_input_model::KeyboardControl::F2,
            NativeKeyboardControl::F2,
        ),
        (
            runtime_input_model::KeyboardControl::F3,
            NativeKeyboardControl::F3,
        ),
        (
            runtime_input_model::KeyboardControl::F4,
            NativeKeyboardControl::F4,
        ),
        (
            runtime_input_model::KeyboardControl::F5,
            NativeKeyboardControl::F5,
        ),
        (
            runtime_input_model::KeyboardControl::F6,
            NativeKeyboardControl::F6,
        ),
        (
            runtime_input_model::KeyboardControl::F7,
            NativeKeyboardControl::F7,
        ),
        (
            runtime_input_model::KeyboardControl::F8,
            NativeKeyboardControl::F8,
        ),
        (
            runtime_input_model::KeyboardControl::F9,
            NativeKeyboardControl::F9,
        ),
        (
            runtime_input_model::KeyboardControl::F10,
            NativeKeyboardControl::F10,
        ),
        (
            runtime_input_model::KeyboardControl::F11,
            NativeKeyboardControl::F11,
        ),
        (
            runtime_input_model::KeyboardControl::F12,
            NativeKeyboardControl::F12,
        ),
    ] {
        assert_eq!(keyboard_control(code), native);
    }
}

#[test]
fn direct_product_payload_is_snapshot_delivered_once_after_preceding_clear() {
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
    let (mut runtime, root) = direct_input_fixture_runtime("direct-payload-snapshot");

    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .expect("start direct-input fixture");
    runtime
        .admit_manual_step()
        .expect("drain start clear before the regression sequence");
    DIRECT_INPUT_CALLBACK_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();

    let binding = input_binding(&runtime.lifecycle);
    let payload = payload_intent(
        binding,
        2,
        "fixture.product.payload",
        "fixture.product.payload.v1",
    );
    runtime
        .input(ProductHostInputBatch::new(vec![
            input_clear(binding, 1),
            payload,
        ]))
        .expect("admit ordered clear and direct payload");
    assert!(
        DIRECT_INPUT_CALLBACK_EVENTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty(),
        "input admission must not call the product before an admitted snapshot"
    );

    runtime
        .admit_manual_step()
        .expect("deliver ordered clear and direct payload");
    assert_eq!(
        DIRECT_INPUT_CALLBACK_EVENTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_slice(),
        &[vec![
            DirectInputCallbackEvent {
                kind: NativeInputEventKind::Clear,
                provenance: NativeInputProvenance::Physical,
                phase: NativeInputPhase::None,
                sequence: 1,
                intent: Vec::new(),
                payload_contract: Vec::new(),
                payload_data: Vec::new(),
            },
            DirectInputCallbackEvent {
                kind: NativeInputEventKind::DirectProductPayload,
                provenance: NativeInputProvenance::DirectUi,
                phase: NativeInputPhase::DirectUi,
                sequence: 2,
                intent: b"fixture.product.payload".to_vec(),
                payload_contract: b"fixture.product.payload.v1".to_vec(),
                payload_data: br#"{"exercise":true}"#.to_vec(),
            },
        ]],
        "the admitted generated callback receives the clear then one direct semantic payload"
    );

    drop(runtime);
    fs::remove_dir_all(root).expect("remove direct-input fixture content");
}

#[test]
fn unlocked_pointer_facts_reach_csharp_with_their_position() {
    let binding = input_binding(&RuntimeLifecycle::new(
        RuntimeInstanceId::new(1),
        CsharpProductRuntime::standard_realtime_config(),
    ));
    let axis = |value| AxisValue::new(value).unwrap();
    let at = runtime_input::PointerPosition {
        x: axis(0.25),
        y: axis(0.75),
    };
    let click = native_event(&physical(
        binding,
        1,
        RuntimeInputFact::PointerButton {
            button: runtime_input_model::PointerButton::Primary,
            edge: runtime_input::PhysicalEdge::Pressed,
            position: Some(at),
        },
    ))
    .as_native();
    assert_eq!(click.kind, NativeInputEventKind::PointerButton);
    assert!(click.has_position);
    assert_eq!((click.x, click.y), (0.25, 0.75));
    let moved =
        native_event(&physical(binding, 2, RuntimeInputFact::PointerPosition(at))).as_native();
    assert_eq!(moved.kind, NativeInputEventKind::PointerPosition);
    assert_eq!(moved.channel, NativeInputChannel::PointerPosition);
    assert!(moved.has_position);
    let locked = native_event(&physical(
        binding,
        3,
        RuntimeInputFact::PointerButton {
            button: runtime_input_model::PointerButton::Primary,
            edge: runtime_input::PhysicalEdge::Released,
            position: None,
        },
    ))
    .as_native();
    assert!(!locked.has_position);
    assert_eq!((locked.x, locked.y), (0.0, 0.0));
}

#[test]
fn two_large_input_batches_before_one_update_reach_it_in_order_with_held_keys_kept() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut run, root) = gameplay_input_run("input-burst");
    // Held gameplay time: updates arrive without steps, so input piles up
    // between them as it does behind a slow update.
    run.request(FixtureTimeRequest::Rate(0.0));
    run.observe(1);
    take_seen();

    // Batch one presses W and S; batch two opens with W's release and
    // closes with an attack. S stays held across both.
    let binding = input_binding(&run.runtime.lifecycle);
    let page = run.runtime.binding();
    let count = 1_024_u64;
    let key = |code, edge| RuntimeInputFact::Key { code, edge };
    let event = |sequence: u64| {
        use runtime_input::PhysicalEdge::{Pressed, Released};
        use runtime_input_model::KeyboardControl::{KeyE, KeyS, KeyW};
        let fact = match sequence {
            1 => key(KeyW, Pressed),
            2 => key(KeyS, Pressed),
            s if s == count + 1 => key(KeyW, Released),
            s if s == 2 * count => key(KeyE, Pressed),
            _ => RuntimeInputFact::PointerDelta {
                x: AxisValue::new(1.0).unwrap(),
                y: AxisValue::new(0.0).unwrap(),
            },
        };
        physical(binding, sequence, fact)
    };
    for batch in [1..=count, count + 1..=2 * count] {
        let receipt = run
            .runtime
            .input(ProductHostInputBatch::new(batch.map(event).collect()))
            .unwrap();
        let result = serde_json::to_value(receipt.result()).unwrap();
        assert_eq!(result["disposition"], "accepted");
        assert_eq!(result["acceptedCount"], count);
    }
    assert_eq!(run.runtime.binding(), page, "no resynchronizing rebind");

    let first = take_seen_after(&mut run);
    assert_eq!(first.len(), 1);
    assert!(first[0]
        .iter()
        .all(|event| event.kind != NativeInputEventKind::Clear));
    let physical_sequences = first[0]
        .iter()
        .filter(|event| event.intent.is_empty())
        .map(|event| event.sequence)
        .collect::<Vec<_>>();
    assert_eq!(physical_sequences, (1..=2 * count).collect::<Vec<_>>());
    let w_edges = first[0]
        .iter()
        .filter(|event| event.intent.is_empty() && event.keyboard == NativeKeyboardControl::KeyW)
        .map(|event| event.edge)
        .collect::<Vec<_>>();
    assert_eq!(
        w_edges,
        [NativeInputEdge::Pressed, NativeInputEdge::Released]
    );
    assert_eq!(mapped(&first, b"fixture.back"), [1.0]);
    assert_eq!(mapped(&first, b"fixture.attack").len(), 1);

    // The release was not lost: W no longer reports, S still does, and
    // so it does once realtime resumes and the update admits steps.
    let second = take_seen_after(&mut run);
    assert!(mapped(&second, b"fixture.forward").is_empty());
    assert_eq!(mapped(&second, b"fixture.back"), [1.0]);
    run.request(FixtureTimeRequest::Rate(1.0));
    run.observe(1);
    take_seen();
    let held_at = run.admitted();
    let resumed = take_seen_after(&mut run);
    assert!(run.admitted() > held_at);
    assert!(mapped(&resumed, b"fixture.forward").is_empty());
    assert_eq!(mapped(&resumed, b"fixture.back"), [1.0]);

    drop(run);
    fs::remove_dir_all(root).unwrap();
}

/// The input events of the updates one more observed step delivers.
fn take_seen_after(run: &mut GameplayTimeRun) -> Vec<Vec<SeenEvent>> {
    run.observe(1);
    take_seen()
}
