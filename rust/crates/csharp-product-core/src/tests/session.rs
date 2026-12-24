use runtime_replay::Tape;

use super::*;

fn take_updates() -> Vec<Vec<DirectInputCallbackEvent>> {
    let mut events = DIRECT_INPUT_CALLBACK_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    std::mem::take(&mut events)
}

fn claim(runtime: &SessionRuntime, sequence: u64) -> ProductHostInputBatch {
    let binding = input_binding(&runtime.runtime().lifecycle);
    ProductHostInputBatch::new(vec![payload_intent(
        binding,
        sequence,
        "fixture.product.payload",
        "fixture.product.payload.v1",
    )])
}

fn loaded(tape: Tape, label: &str) -> (SessionRuntime, PathBuf) {
    let mut root = PathBuf::new();
    let runtime = SessionRuntime::load(Some(tape), ReplayRate::Fastest, || {
        let (runtime, content) = direct_input_fixture_runtime(label);
        root = content;
        Ok::<_, ()>(runtime)
    });
    (runtime.unwrap(), root)
}

#[test]
fn a_replayed_session_gives_the_product_its_recorded_input_at_the_recorded_steps() {
    let _guard = DIRECT_INPUT_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let _drop_guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("session.jsonl.zst");
    take_updates();

    let (mut session, root) = loaded(Tape::record(&path).unwrap(), "session-recorded");
    session.connect().unwrap();
    let advance = |session: &mut SessionRuntime, milliseconds: u64| {
        let observed = CanonicalU64::new(milliseconds * 1_000_000);
        session.advance_realtime(observed).unwrap()
    };
    advance(&mut session, 1);
    session.input(claim(&session, 1)).unwrap();
    advance(&mut session, 60);
    let binding = session.runtime().binding();
    session
        .control(ProductHostControlOperation::Replace, binding)
        .unwrap();
    // A page that has not heard of the change is refused, then and again.
    assert!(session
        .control(ProductHostControlOperation::Replace, binding)
        .is_err());
    session.input(claim(&session, 0)).unwrap();
    session.execute_debug("engine.time.mode manual").unwrap();
    session.execute_debug("engine.time.advance 50").unwrap();
    session.execute_debug("engine.time.mode realtime").unwrap();
    advance(&mut session, 120);
    let recorded = (take_updates(), session.runtime().readout());
    assert!(recorded.0.iter().flatten().count() > 2, "{recorded:?}");
    drop(session);
    fs::remove_dir_all(root).unwrap();
    take_updates();

    let (mut session, root) = loaded(Tape::replay(&path).unwrap(), "session-replayed");
    session.connect().unwrap();
    // Whoever watches changes nothing.
    session.input(claim(&session, 1)).unwrap();
    let binding = session.runtime().binding();
    assert!(session
        .control(ProductHostControlOperation::Replace, binding)
        .is_err());
    // Asked once more than there is to play: a replay holds at its end.
    advance(&mut session, 5);
    advance(&mut session, 5000);
    assert_eq!((take_updates(), session.runtime().readout()), recorded);
    let answer = session.execute_debug("engine.replay").unwrap();
    let progress: serde_json::Value = serde_json::from_str(answer.result().message()).unwrap();
    assert_eq!(progress["finished"], true, "{progress}");
    assert_eq!(progress["differences"], serde_json::json!([]), "{progress}");
    drop(session);
    fs::remove_dir_all(root).unwrap();
}
