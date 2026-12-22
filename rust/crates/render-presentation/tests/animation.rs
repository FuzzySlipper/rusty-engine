use std::collections::BTreeMap;

use render_model::RenderAssetKind;
use render_presentation::*;

fn assets() -> BTreeMap<String, RenderAssetKind> {
    BTreeMap::from([("animated-mesh/hero".into(), RenderAssetKind::AnimatedMesh)])
}

fn catalog() -> AnimationCatalog {
    AnimationCatalog {
        schema_version: ANIMATION_CATALOG_SCHEMA_VERSION,
        catalog_id: "hero.animation".into(),
        assets: vec![AnimationClipAsset {
            asset_id: "animated-mesh/hero".into(),
            identity: "ff".into(),
            clips: vec!["idle".into(), "walk".into(), "run".into(), "jump".into()],
        }],
        graphs: vec![AnimationGraphDefinition {
            graph_id: "hero.locomotion".into(),
            version: 2,
            asset_id: "animated-mesh/hero".into(),
            initial_state_id: "idle".into(),
            parameters: vec![
                AnimationParameterDefinition {
                    parameter_id: "speed".into(),
                    kind: AnimationParameterKind::Float,
                    default_value: AnimationParameterValue::Float(0),
                },
                AnimationParameterDefinition {
                    parameter_id: "grounded".into(),
                    kind: AnimationParameterKind::Bool,
                    default_value: AnimationParameterValue::Bool(true),
                },
                AnimationParameterDefinition {
                    parameter_id: "jump".into(),
                    kind: AnimationParameterKind::Trigger,
                    default_value: AnimationParameterValue::Trigger(false),
                },
            ],
            states: vec![
                AnimationStateDefinition {
                    state_id: "idle".into(),
                    motion: AnimationMotionDefinition::Clip {
                        clip_id: "idle".into(),
                        speed_milli: 1_000,
                    },
                },
                AnimationStateDefinition {
                    state_id: "move".into(),
                    motion: AnimationMotionDefinition::LinearBlend {
                        parameter_id: "speed".into(),
                        low_clip_id: "walk".into(),
                        high_clip_id: "run".into(),
                        minimum_milli: 0,
                        maximum_milli: 1_000,
                        speed_milli: 1_000,
                    },
                },
                AnimationStateDefinition {
                    state_id: "air".into(),
                    motion: AnimationMotionDefinition::Clip {
                        clip_id: "jump".into(),
                        speed_milli: 1_000,
                    },
                },
            ],
            transitions: vec![
                AnimationTransitionDefinition {
                    transition_id: "idle.jump".into(),
                    from_state_id: "idle".into(),
                    to_state_id: "air".into(),
                    priority: 0,
                    duration_ticks: 0,
                    conditions: vec![AnimationCondition::TriggerSet {
                        parameter_id: "jump".into(),
                    }],
                },
                AnimationTransitionDefinition {
                    transition_id: "idle.move".into(),
                    from_state_id: "idle".into(),
                    to_state_id: "move".into(),
                    priority: 1,
                    duration_ticks: 2,
                    conditions: vec![AnimationCondition::FloatGreaterThan {
                        parameter_id: "speed".into(),
                        threshold_milli: 0,
                    }],
                },
                AnimationTransitionDefinition {
                    transition_id: "move.jump".into(),
                    from_state_id: "move".into(),
                    to_state_id: "air".into(),
                    priority: 0,
                    duration_ticks: 0,
                    conditions: vec![AnimationCondition::TriggerSet {
                        parameter_id: "jump".into(),
                    }],
                },
                AnimationTransitionDefinition {
                    transition_id: "move.idle".into(),
                    from_state_id: "move".into(),
                    to_state_id: "idle".into(),
                    priority: 1,
                    duration_ticks: 1,
                    conditions: vec![AnimationCondition::FloatLessThanOrEqual {
                        parameter_id: "speed".into(),
                        threshold_milli: 0,
                    }],
                },
                AnimationTransitionDefinition {
                    transition_id: "air.idle".into(),
                    from_state_id: "air".into(),
                    to_state_id: "idle".into(),
                    priority: 0,
                    duration_ticks: 1,
                    conditions: vec![AnimationCondition::BoolEquals {
                        parameter_id: "grounded".into(),
                        value: true,
                    }],
                },
            ],
        }],
    }
}

fn validated_catalog() -> ValidatedAnimationCatalog {
    validate_animation_catalog(catalog(), &assets()).expect("fixture catalog validates")
}

#[test]
fn catalog_rejects_invalid_graphs_and_perceives_held_speeds() {
    let mut ambiguous = catalog();
    ambiguous.graphs[0].transitions[1].priority = 0;
    let error = validate_animation_catalog(ambiguous, &assets()).unwrap_err();
    assert!(error
        .diagnostics
        .iter()
        .any(|item| item.code == AnimationCatalogDiagnosticCode::AmbiguousTransition));

    let mut invalid_graph = catalog();
    invalid_graph.graphs[0].states[0].motion = AnimationMotionDefinition::Clip {
        clip_id: "missing".into(),
        speed_milli: 1_000,
    };
    invalid_graph.graphs[0]
        .states
        .push(AnimationStateDefinition {
            state_id: "orphan".into(),
            motion: AnimationMotionDefinition::Clip {
                clip_id: "idle".into(),
                speed_milli: 1_000,
            },
        });
    invalid_graph.graphs[0]
        .transitions
        .push(AnimationTransitionDefinition {
            transition_id: "idle.invalid".into(),
            from_state_id: "idle".into(),
            to_state_id: "move".into(),
            priority: 1,
            duration_ticks: 1,
            conditions: vec![AnimationCondition::FloatGreaterThan {
                parameter_id: "grounded".into(),
                threshold_milli: 0,
            }],
        });
    let error = validate_animation_catalog(invalid_graph, &assets()).unwrap_err();
    for expected in [
        AnimationCatalogDiagnosticCode::MissingClip,
        AnimationCatalogDiagnosticCode::UnreachableState,
        AnimationCatalogDiagnosticCode::AmbiguousTransition,
        AnimationCatalogDiagnosticCode::ParameterTypeMismatch,
    ] {
        assert!(
            error.diagnostics.iter().any(|item| item.code == expected),
            "missing diagnostic {expected:?}"
        );
    }

    for motion in [
        AnimationMotionDefinition::Clip {
            clip_id: "idle".into(),
            speed_milli: 0,
        },
        AnimationMotionDefinition::LinearBlend {
            parameter_id: "speed".into(),
            low_clip_id: "walk".into(),
            high_clip_id: "run".into(),
            minimum_milli: 0,
            maximum_milli: 1_000,
            speed_milli: -1,
        },
    ] {
        // A speed at or below 0 holds or reverses the clip: perceived, and
        // the catalog validates.
        let mut held = catalog();
        held.graphs[0].states[0].motion = motion;
        let validated = validate_animation_catalog(held, &assets()).expect("a held clip plays");
        assert!(validated
            .perceived()
            .iter()
            .any(|item| item.code == AnimationCatalogDiagnosticCode::InvalidPlaybackSpeed));
    }
    assert!(validated_catalog().perceived().is_empty());
}

#[test]
fn identical_explicit_inputs_produce_identical_state_without_replay_bookkeeping() {
    let mut left = AnimationControllerService::new(validated_catalog());
    let mut right = AnimationControllerService::new(validated_catalog());
    for controller in [&mut left, &mut right] {
        controller.attach(7, "hero.locomotion").unwrap();
        controller.set_float(7, "speed", 500).unwrap();
        controller.tick(7, 1).unwrap();
        controller.tick(7, 2).unwrap();
        controller.tick(7, 3).unwrap();
    }
    assert_eq!(left.state(7).unwrap(), right.state(7).unwrap());
}

#[test]
fn controller_resolves_blends_and_transition_timing_deterministically() {
    let mut controller = AnimationControllerService::new(validated_catalog());
    let attached = controller.attach(1, "hero.locomotion").unwrap();
    assert_eq!(attached.state.unwrap().motion.clip_a, "idle");

    controller.set_float(1, "speed", 500).unwrap();
    let started = controller.tick(1, 1).unwrap().state.unwrap();
    let transition = started.transition.as_ref().unwrap();
    assert_eq!(transition.transition_id, "idle.move");
    assert_eq!(transition.target_motion.blend_weight_milli, 500);
    let started_fact = started.transition_fact.as_ref().unwrap();
    assert_eq!(started_fact.controller_tick, 1);
    assert_eq!(started_fact.transition_id, "idle.move");
    assert_eq!(started_fact.from_state_id, "idle");
    assert_eq!(started_fact.to_state_id, "move");
    assert_eq!(started_fact.moment, AnimationTransitionFactMoment::Started);
    assert_eq!(started_fact.duration_ticks, 2);

    let advancing = controller.tick(1, 2).unwrap().state.unwrap();
    assert_eq!(advancing.transition.unwrap().elapsed_ticks, 1);
    let completed = controller.tick(1, 3).unwrap().state.unwrap();
    assert_eq!(completed.current_state_id, "move");
    assert_eq!(completed.motion.clip_a, "walk");
    assert_eq!(completed.motion.clip_b.as_deref(), Some("run"));
    assert_eq!(completed.motion.blend_weight_milli, 500);
    let completed_fact = completed.transition_fact.as_ref().unwrap();
    assert_eq!(completed_fact.controller_tick, 3);
    assert_eq!(completed_fact.transition_id, "idle.move");
    assert_eq!(completed_fact.from_state_id, "idle");
    assert_eq!(completed_fact.to_state_id, "move");
    assert_eq!(
        completed_fact.moment,
        AnimationTransitionFactMoment::Completed
    );
    assert_eq!(completed_fact.duration_ticks, 2);

    let error = controller.tick(1, 5).unwrap_err();
    assert_eq!(
        error,
        AnimationControllerError::TickNotContiguous {
            expected: 4,
            actual: 5
        }
    );
    assert_eq!(controller.state(1).unwrap().controller_tick, 3);
}

#[test]
fn a_blend_across_the_whole_i32_range_resolves() {
    let mut wide = catalog();
    for state in &mut wide.graphs[0].states {
        if let AnimationMotionDefinition::LinearBlend {
            minimum_milli,
            maximum_milli,
            ..
        } = &mut state.motion
        {
            (*minimum_milli, *maximum_milli) = (i32::MIN, i32::MAX);
        }
    }
    let wide = validate_animation_catalog(wide, &assets()).expect("wide blend validates");
    let mut controller = AnimationControllerService::new(wide);
    controller.attach(1, "hero.locomotion").unwrap();
    controller.set_float(1, "speed", i32::MAX).unwrap();
    let started = controller.tick(1, 1).unwrap().state.unwrap();
    assert_eq!(
        started.transition.unwrap().target_motion.blend_weight_milli,
        1_000
    );
}

#[test]
fn controller_priority_trigger_consumption_batch_rollback_and_reset_are_explicit() {
    let mut controller = AnimationControllerService::new(validated_catalog());
    controller.attach(2, "hero.locomotion").unwrap();
    controller.set_float(2, "speed", 500).unwrap();
    controller.fire_trigger(2, "jump").unwrap();
    let jumped = controller.tick(2, 1).unwrap().state.unwrap();
    assert_eq!(jumped.current_state_id, "air");
    assert_eq!(
        jumped.parameters.get("jump"),
        Some(&AnimationParameterValue::Trigger(false))
    );
    assert_eq!(jumped.transition_fact.unwrap().transition_id, "idle.jump");

    let error = controller
        .apply_batch(vec![
            (
                99,
                AnimationControllerInput::Attach {
                    graph_id: "hero.locomotion".into(),
                },
            ),
            (
                99,
                AnimationControllerInput::SetFloat {
                    parameter_id: "missing".into(),
                    value_milli: 1,
                },
            ),
        ])
        .unwrap_err();
    assert_eq!(
        error,
        AnimationControllerError::UnknownParameter("missing".into())
    );
    assert_eq!(
        controller.state(99).unwrap_err(),
        AnimationControllerError::ControllerMissing(99)
    );

    controller.reset();
    controller
        .attach(2, "hero.locomotion")
        .expect("controller may reopen after reset");
    assert_eq!(controller.state(2).unwrap().revision, 0);
}
