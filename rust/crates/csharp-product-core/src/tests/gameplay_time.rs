use super::*;

#[test]
fn inspection_advance_delivers_realtime_fixed_steps_to_the_product() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut runtime, root) = realtime_drop_fixture_runtime("manual-realtime-facts");
    runtime.api.update = manual_time_fixture_update;
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .unwrap();
    for mode in ["manual", "action-driven"] {
        MANUAL_UPDATE_FACTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        runtime
            .execute_time_debug(&format!("engine.time.mode {mode}"))
            .unwrap();
        runtime
            .execute_time_debug("engine.time.advance 100")
            .unwrap();
        let facts = MANUAL_UPDATE_FACTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        assert_eq!(facts.len(), 3);
        for fact in facts.iter() {
            assert_eq!(fact.lifecycle_state, NativeProductLifecycleState::Running);
            assert_eq!(fact.fixed_step_hz, 30);
            assert_eq!(fact.fixed_delta_seconds, 1.0 / 30.0);
            assert_eq!(fact.admitted_step_count, 1);
        }
        assert!(facts
            .windows(2)
            .all(|pair| pair[1].simulation_step > pair[0].simulation_step));
    }
    drop(runtime);
    fs::remove_dir_all(root).unwrap();
}

fn gameplay_time_run(label: &str) -> (GameplayTimeRun, PathBuf) {
    let (mut runtime, root) = realtime_drop_fixture_runtime(label);
    runtime.api.update = gameplay_time_fixture_update;
    GAMEPLAY_FIXTURE_STATUS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .unwrap();
    runtime.advance_realtime(CanonicalU64::new(0)).unwrap();
    (
        GameplayTimeRun {
            runtime,
            observed: 0,
        },
        root,
    )
}

#[test]
fn product_gameplay_time_holds_slows_and_advances_without_wall_time_debt() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut run, root) = gameplay_time_run("gameplay-time");

    // A product that has not selected gameplay time updates only with steps.
    let first = run.observe(1);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].admitted_step_count, 1);
    assert!(!first[0].gameplay_time_selected);
    assert_eq!(first[0].gameplay_rate, 1.0);

    // The product holds the world from an ordinary update. The request
    // applies from the next observation.
    run.request(FixtureTimeRequest::Rate(0.0));
    assert_eq!(run.observe(1)[0].admitted_step_count, 1);
    let held_at = run.admitted();
    // Ten seconds held: an update per observation, no step and no debt.
    for _ in 0..300 {
        let updates = run.observe(1);
        assert_eq!(updates.len(), 1, "one update per observation while held");
        assert_eq!(updates[0].admitted_step_count, 0);
        assert_eq!(updates[0].simulation_step, held_at);
        assert!(updates[0].gameplay_time_selected);
        assert_eq!(updates[0].gameplay_rate, 0.0);
    }
    assert_eq!(run.admitted(), held_at);
    assert!(
        run.runtime.frame_simulation().held,
        "frames report the hold"
    );

    // A tenth of realtime: three steps a second, still an update per
    // observation.
    run.request(FixtureTimeRequest::Rate(0.1));
    run.observe(1);
    assert!(!run.runtime.frame_simulation().held, "slow time moves");
    let slow_from = run.admitted();
    let mut updates = 0;
    for _ in 0..30 {
        updates += run.observe(1).len();
    }
    assert_eq!(updates, 30);
    assert_eq!(run.admitted() - slow_from, 3);

    // A bounded half-second advance: exactly fifteen steps, then held.
    run.request(FixtureTimeRequest::Advance(0.5, 1.0));
    run.observe(1);
    let advance_from = run.admitted();
    let mut last = None;
    for _ in 0..20 {
        last = run.observe(1).last().copied();
    }
    assert_eq!(run.admitted() - advance_from, 15);
    let last = last.unwrap();
    assert_eq!(last.gameplay_rate, 0.0);
    assert_eq!(last.gameplay_advance_remaining_steps, 0);
    let (status, receipt) = GAMEPLAY_FIXTURE_STATUS.lock().unwrap()[2];
    assert_eq!(status, ABI_OK);
    assert_eq!(receipt.advance_remaining_steps, 15);
    assert_eq!(receipt.fixed_step_hz, 30);

    // An invalid request is refused to the product and changes nothing.
    run.request(FixtureTimeRequest::Rate(2.0));
    run.observe(1);
    assert_eq!(GAMEPLAY_FIXTURE_STATUS.lock().unwrap()[3].0, 0);
    assert!(run.runtime.lifecycle.gameplay_time().held());

    // Back to realtime; a request inside a multi-step update leaves that
    // update's steps alone and holds from the next observation.
    // (Three steps of host time admit the fixture's catch-up cap of two.)
    run.request(FixtureTimeRequest::Rate(1.0));
    run.observe(1);
    run.request(FixtureTimeRequest::Rate(0.0));
    let batch = run.observe(3);
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].admitted_step_count, 2);
    assert_eq!(run.observe(5)[0].admitted_step_count, 0);

    drop(run);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn held_gameplay_time_delivers_look_and_controls_once_without_steps() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut run, root) = gameplay_input_run("gameplay-input");
    run.request(FixtureTimeRequest::Rate(0.0));
    run.observe(1);
    let held_at = run.admitted();
    take_seen();

    // Aim and attack while held: a mouse turn, a stick pushed and held,
    // and one press.
    let binding = input_binding(&run.runtime.lifecycle);
    let axis = |value| AxisValue::new(value).unwrap();
    run.runtime
        .input(ProductHostInputBatch::new(vec![
            physical(
                binding,
                1,
                RuntimeInputFact::PointerDelta {
                    x: axis(12.0),
                    y: axis(-3.0),
                },
            ),
            physical(
                binding,
                2,
                RuntimeInputFact::ControllerAxis {
                    axis: runtime_input_model::ControllerAxis::Axis2,
                    value: axis(0.8),
                },
            ),
            physical(
                binding,
                3,
                RuntimeInputFact::Key {
                    code: runtime_input_model::KeyboardControl::KeyE,
                    edge: runtime_input::PhysicalEdge::Pressed,
                },
            ),
        ]))
        .unwrap();
    let facts = run.observe(1);
    assert_eq!(facts.len(), 1);
    assert_eq!(facts[0].admitted_step_count, 0);
    assert!((facts[0].host_elapsed_seconds - 1.0 / 30.0).abs() < 1e-6);
    let first = take_seen();
    assert_eq!(first.len(), 1);
    let kinds = first[0].iter().map(|event| event.kind).collect::<Vec<_>>();
    for kind in [
        NativeInputEventKind::PointerDelta,
        NativeInputEventKind::ControllerAxis,
        NativeInputEventKind::Key,
    ] {
        assert_eq!(
            kinds.iter().filter(|seen| **seen == kind).count(),
            1,
            "{kind:?}"
        );
    }
    assert_eq!(mapped(&first, b"fixture.attack").len(), 1);
    assert!(mapped(&first, b"fixture.look").contains(&0.8));

    // Held a second of host time with no new events: the stick keeps
    // reporting every update, the press and the mouse turn do not repeat,
    // and the world stays at its step.
    for _ in 0..30 {
        let facts = run.observe(1);
        assert_eq!(facts[0].admitted_step_count, 0);
    }
    let held = take_seen();
    assert_eq!(held.len(), 30);
    assert!(held
        .iter()
        .all(|update| mapped(std::slice::from_ref(update), b"fixture.look") == [0.8]));
    assert!(mapped(&held, b"fixture.attack").is_empty());
    assert!(held
        .iter()
        .flatten()
        .all(|event| event.kind != NativeInputEventKind::PointerDelta));
    assert_eq!(run.admitted(), held_at);

    // A physical control resumes (product policy picks the rate); the
    // attack consumed while held is not replayed by the steps.
    run.request(FixtureTimeRequest::Rate(1.0));
    run.observe(1);
    take_seen();
    for _ in 0..3 {
        run.observe(1);
    }
    let resumed = take_seen();
    assert!(run.admitted() > held_at);
    assert!(mapped(&resumed, b"fixture.attack").is_empty());

    // Focus loss clears what was held: the stick stops reporting.
    let binding = input_binding(&run.runtime.lifecycle);
    run.runtime
        .input(ProductHostInputBatch::new(vec![physical(
            binding,
            4,
            RuntimeInputFact::Clear {
                reason: InputClearReason::FocusLoss,
            },
        )]))
        .unwrap();
    run.request(FixtureTimeRequest::Rate(0.0));
    run.observe(1);
    run.observe(1);
    assert!(mapped(&take_seen(), b"fixture.look")
        .iter()
        .all(|value| *value == 0.0));

    drop(run);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn gameplay_time_composes_with_pause_inspection_and_restart() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut run, root) = gameplay_time_run("gameplay-time-lifecycle");
    run.request(FixtureTimeRequest::Rate(0.5));
    run.observe(1);
    assert!(run.runtime.lifecycle.gameplay_time().selected());

    // A lifecycle pause stops every update and keeps the product's rate;
    // resuming owes none of the paused wall time.
    run.runtime
        .lifecycle(ProductHostLifecycleOperation::Pause)
        .unwrap();
    assert_eq!(
        run.runtime.realtime_schedule_state(),
        ProductHostRuntimeScheduleState::Paused
    );
    run.observed += 600;
    run.runtime
        .lifecycle(ProductHostLifecycleOperation::Resume)
        .unwrap();
    let resumed_at = run.admitted();
    run.observed += 6000;
    run.runtime
        .advance_realtime(CanonicalU64::new(at_30_hz(run.observed)))
        .unwrap();
    assert_eq!(run.admitted(), resumed_at, "a fresh baseline after resume");
    for _ in 0..4 {
        run.observe(1);
    }
    assert_eq!(run.admitted() - resumed_at, 2, "half of four steps");

    // Inspection holds everything and keeps the product's choice.
    run.runtime
        .execute_time_debug("engine.time.mode manual")
        .unwrap();
    assert_eq!(
        run.runtime.realtime_schedule_state(),
        ProductHostRuntimeScheduleState::Held
    );
    assert!(run.observe(30).is_empty());
    let inspected_at = run.admitted();
    run.runtime
        .execute_time_debug("engine.time.advance 100")
        .unwrap();
    assert_eq!(run.admitted() - inspected_at, 3);
    run.runtime
        .execute_time_debug("engine.time.mode realtime")
        .unwrap();
    assert_eq!(
        run.runtime.lifecycle.gameplay_time().rate(),
        runtime_lifecycle::GameplayRate::from_parts_per_million(500_000).unwrap()
    );

    // A restart returns the new generation to realtime, step-only updates.
    run.request(FixtureTimeRequest::Rate(0.0));
    run.observe(1);
    run.runtime
        .lifecycle(ProductHostLifecycleOperation::Restart)
        .unwrap();
    assert!(!run.runtime.lifecycle.gameplay_time().selected());
    run.runtime
        .advance_realtime(CanonicalU64::new(at_30_hz(run.observed)))
        .unwrap();
    let after = run.observe(1);
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].admitted_step_count, 1);
    assert!(!after[0].gameplay_time_selected);

    drop(run);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn realtime_schedule_state_tracks_lifecycle_and_uses_admitted_hz() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut realtime, root) = realtime_drop_fixture_runtime("realtime-schedule-seam");
    assert_eq!(
        realtime.realtime_schedule_state(),
        ProductHostRuntimeScheduleState::Created
    );
    assert_eq!(
        realtime.realtime_schedule_interval(),
        std::time::Duration::from_nanos(33_333_334)
    );

    realtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .expect("start realtime fixture");
    assert_eq!(
        realtime.realtime_schedule_state(),
        ProductHostRuntimeScheduleState::Running
    );
    // Pause and resume rebind in place: a new binding and completion, but
    // no world snapshot for the browser to replace its renderer with.
    let in_place = |outputs: &[RuntimePublication]| {
        matches!(outputs.first(), Some(RuntimePublication::Binding { .. }))
            && matches!(
                outputs.last(),
                Some(RuntimePublication::CompleteBaseline { .. })
            )
            && !outputs
                .iter()
                .any(|output| matches!(output, RuntimePublication::Frame(_)))
    };
    let (_, paused) = realtime
        .lifecycle(ProductHostLifecycleOperation::Pause)
        .expect("pause realtime fixture")
        .into_parts();
    assert!(in_place(&paused), "pause rebinds in place");
    assert_eq!(
        realtime.realtime_schedule_state(),
        ProductHostRuntimeScheduleState::Paused
    );
    let (_, resumed) = realtime
        .lifecycle(ProductHostLifecycleOperation::Resume)
        .expect("resume realtime fixture")
        .into_parts();
    assert!(in_place(&resumed), "resume rebinds in place");
    assert_eq!(
        realtime.realtime_schedule_state(),
        ProductHostRuntimeScheduleState::Running
    );
    realtime
        .lifecycle(ProductHostLifecycleOperation::Shutdown)
        .expect("shutdown realtime fixture");
    assert_eq!(
        realtime.realtime_schedule_state(),
        ProductHostRuntimeScheduleState::Shutdown
    );
    drop(realtime);
    fs::remove_dir_all(root).expect("remove realtime schedule fixture content");
}
