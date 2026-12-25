use super::*;

#[test]
fn physical_input_while_paused_is_admitted_and_never_reaches_the_product() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut runtime, root) = drop_fixture_runtime("paused-input");
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .unwrap();
    runtime
        .lifecycle(ProductHostLifecycleOperation::Pause)
        .unwrap();
    let binding = runtime.binding();
    let events = [serde_json::json!({
        "runtime": binding, "sequence": "1", "context": "gameplay.default",
        "fact": {"kind": "key", "code": "digit-1", "edge": "pressed"},
    })];
    let batch = ProductHostInputBatch::decode_json(&serde_json::to_vec(&events).unwrap()).unwrap();
    let pending_before = runtime.pending_inputs.len();
    let receipt = runtime.input(batch).expect("paused input is admitted");
    assert!(receipt.result().is_accepted());
    assert_eq!(
        runtime.pending_inputs.len(),
        pending_before,
        "nothing queued"
    );
    // Resume rebinds: the product's next update sees only the clear.
    runtime
        .lifecycle(ProductHostLifecycleOperation::Resume)
        .unwrap();
    assert_eq!(runtime.pending_inputs.len(), 1);
    assert_eq!(
        runtime.pending_inputs[0].clear_reason,
        NativeInputClearReason::ControlRevisionChange
    );
    drop(runtime);
    fs::remove_dir_all(root).unwrap();
}

fn payload_callback_event(sequence: u64) -> DirectInputCallbackEvent {
    DirectInputCallbackEvent {
        kind: NativeInputEventKind::DirectProductPayload,
        provenance: NativeInputProvenance::DirectUi,
        phase: NativeInputPhase::DirectUi,
        sequence,
        intent: b"fixture.product.payload".to_vec(),
        payload_contract: b"fixture.product.payload.v1".to_vec(),
        payload_data: br#"{"exercise":true}"#.to_vec(),
    }
}

#[test]
fn paused_direct_claims_reach_the_product_once_and_never_replay() {
    let _guard = DIRECT_INPUT_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let _drop_guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut runtime, root) = direct_input_fixture_runtime("paused-direct-claims");
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .unwrap();
    runtime.admit_manual_step().unwrap();
    let running_binding = input_binding(&runtime.lifecycle);
    runtime
        .lifecycle(ProductHostLifecycleOperation::Pause)
        .unwrap();
    DIRECT_INPUT_CALLBACK_EVENTS.lock().unwrap().clear();
    PAUSED_INTENT_CALLBACK_EVENTS.lock().unwrap().clear();
    let paused_readout = runtime.lifecycle.readout();
    let pending_before = runtime.pending_inputs.len();

    // One batch: a held key (gameplay input) and two claims around it.
    let binding = input_binding(&runtime.lifecycle);
    let key = RuntimeInputEvent::Physical(RuntimeInputIngress::new(
        binding,
        2,
        standard_input_context(),
        RuntimeInputFact::Key {
            code: runtime_input_model::KeyboardControl::KeyW,
            edge: runtime_input::PhysicalEdge::Pressed,
        },
    ));
    let receipt = runtime
        .input(ProductHostInputBatch::new(vec![
            payload_intent(
                binding,
                1,
                "fixture.product.payload",
                "fixture.product.payload.v1",
            ),
            key,
            payload_intent(
                binding,
                3,
                "fixture.product.payload",
                "fixture.product.payload.v1",
            ),
        ]))
        .expect("paused claims are admitted");
    assert!(receipt.result().is_accepted());
    assert_eq!(
        PAUSED_INTENT_CALLBACK_EVENTS.lock().unwrap().as_slice(),
        &[vec![payload_callback_event(1), payload_callback_event(3)]],
        "one call with the claims in order and no physical fact"
    );
    assert!(DIRECT_INPUT_CALLBACK_EVENTS.lock().unwrap().is_empty());
    assert_eq!(
        runtime.pending_inputs.len(),
        pending_before,
        "nothing queued for Update"
    );
    let readout = runtime.lifecycle.readout();
    assert_eq!(readout.state(), RuntimeState::Paused);
    assert_eq!(
        readout.admitted_simulation_steps(),
        paused_readout.admitted_simulation_steps()
    );
    assert_eq!(
        readout.control_revision(),
        paused_readout.control_revision()
    );

    // A claim from before the pause is stale: dropped, never delivered.
    let stale = runtime
        .input(ProductHostInputBatch::new(vec![payload_intent(
            running_binding,
            9,
            "fixture.product.payload",
            "fixture.product.payload.v1",
        )]))
        .expect("a stale claim is answered");
    assert_eq!(
        serde_json::to_value(stale.result()).unwrap()["droppedCount"],
        1
    );
    assert_eq!(PAUSED_INTENT_CALLBACK_EVENTS.lock().unwrap().len(), 1);

    // Resume: Update sees only the clear, not the claims or the key.
    runtime
        .lifecycle(ProductHostLifecycleOperation::Resume)
        .unwrap();
    runtime.admit_manual_step().unwrap();
    let updates = DIRECT_INPUT_CALLBACK_EVENTS.lock().unwrap().clone();
    assert_eq!(updates.len(), 1);
    assert!(updates[0]
        .iter()
        .all(|event| event.kind == NativeInputEventKind::Clear));
    assert_eq!(PAUSED_INTENT_CALLBACK_EVENTS.lock().unwrap().len(), 1);
    drop(runtime);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_failed_paused_claim_faults_the_runtime_with_a_fresh_input_binding() {
    let _guard = DIRECT_INPUT_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let _drop_guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut runtime, root) = direct_input_fixture_runtime("paused-claim-failure");
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .unwrap();
    runtime
        .lifecycle(ProductHostLifecycleOperation::Pause)
        .unwrap();
    let binding = input_binding(&runtime.lifecycle);
    PAUSED_INTENT_CALLBACK_STATUS.store(99, Ordering::SeqCst);
    let receipt = runtime.input(ProductHostInputBatch::new(vec![payload_intent(
        binding,
        1,
        "fixture.product.payload",
        "fixture.product.payload.v1",
    )]));
    PAUSED_INTENT_CALLBACK_STATUS.store(ABI_OK, Ordering::SeqCst);
    let receipt = receipt.expect("the claim was admitted before the product failed");
    assert_eq!(runtime.lifecycle.state(), RuntimeState::Faulted);
    let rebound = input_binding(&runtime.lifecycle);
    assert_ne!(rebound, binding);
    // The cursor is the rebound lane's, not the faulted binding's.
    let result = serde_json::to_value(receipt.result()).unwrap();
    assert_eq!(result["nextInputSequence"], "1");
    assert_eq!(
        result["binding"]["controlRevision"],
        serde_json::to_value(runtime.binding().control_revision).unwrap()
    );
    drop(runtime);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn paused_mapped_input_is_consumed_without_accumulating() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut runtime, root) = remapping_fixture_runtime("paused-mapped-input");
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .unwrap();
    runtime
        .lifecycle(ProductHostLifecycleOperation::Pause)
        .unwrap();
    let binding = input_binding(&runtime.lifecycle);
    // W maps to an intent; more presses than the pending-intent capacity.
    for sequence in 1..=2050_u64 {
        let event = RuntimeInputEvent::Physical(RuntimeInputIngress::new(
            binding,
            sequence,
            standard_input_context(),
            RuntimeInputFact::Key {
                code: runtime_input_model::KeyboardControl::KeyW,
                edge: if sequence % 2 == 1 {
                    runtime_input::PhysicalEdge::Pressed
                } else {
                    runtime_input::PhysicalEdge::Released
                },
            },
        ));
        let receipt = runtime
            .input(ProductHostInputBatch::new(vec![event]))
            .unwrap_or_else(|error| panic!("paused input {sequence} is consumed: {error:?}"));
        assert!(receipt.result().is_accepted(), "paused input {sequence}");
    }
    // Resume: the product's next update sees only the clear.
    runtime
        .lifecycle(ProductHostLifecycleOperation::Resume)
        .unwrap();
    assert_eq!(runtime.pending_inputs.len(), 1);
    assert_eq!(
        runtime.pending_inputs[0].clear_reason,
        NativeInputClearReason::ControlRevisionChange
    );
    drop(runtime);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_readout_says_whether_a_pause_is_for_the_menu() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut runtime, root) = drop_fixture_runtime("paused-for-menu");
    let mut after = |operation| {
        runtime.lifecycle(operation).unwrap();
        serde_json::to_value(runtime.readout()).unwrap()["pausedForMenu"] == true
    };
    assert!(!after(ProductHostLifecycleOperation::Start));
    assert!(after(ProductHostLifecycleOperation::PauseForMenu));
    assert!(!after(ProductHostLifecycleOperation::Resume));
    // Somebody else's pause after the menu's.
    assert!(!after(ProductHostLifecycleOperation::Pause));
    drop(runtime);
    let _ = std::fs::remove_dir_all(root);
}
