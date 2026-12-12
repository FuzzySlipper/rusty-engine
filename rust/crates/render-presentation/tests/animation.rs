use std::collections::{BTreeMap, BTreeSet};

use render_model::{RenderAssetKind, RenderHandle};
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
fn projector_retains_per_clip_phase_across_transition_and_state_completion() {
    let assets = assets();
    let target = RenderHandle::new(41);
    let targets = BTreeSet::from([target]);
    let mut controller = AnimationControllerService::new(validated_catalog());
    let initial = controller
        .attach(1, "hero.locomotion")
        .unwrap()
        .state
        .unwrap();
    let mut projector = AnimationProjector::new();
    projector
        .create_for_state(
            &assets,
            &targets,
            AnimationProjectionTarget {
                target,
                identity: "ff".into(),
                tick_duration_millis: 1_000,
            },
            &initial,
            PresentationOpMeta::new(0),
        )
        .unwrap();
    controller.set_float(1, "speed", 500).unwrap();
    let started = controller.tick(1, 1).unwrap().state.unwrap();
    projector
        .update_for_state(&assets, &targets, &started, PresentationOpMeta::new(1))
        .unwrap();
    let phases = &projector
        .descriptor(AnimationProjectionHandle::new(1))
        .unwrap()
        .controller
        .clip_phases;
    assert_eq!(
        phases,
        &[
            AnimationControllerClipPhase {
                clip: "idle".into(),
                time_seconds: 1.0
            },
            AnimationControllerClipPhase {
                clip: "run".into(),
                time_seconds: 0.0
            },
            AnimationControllerClipPhase {
                clip: "walk".into(),
                time_seconds: 0.0
            },
        ],
    );

    let advancing = controller.tick(1, 2).unwrap().state.unwrap();
    projector
        .update_for_state(&assets, &targets, &advancing, PresentationOpMeta::new(2))
        .unwrap();
    let completed = controller.tick(1, 3).unwrap().state.unwrap();
    projector
        .update_for_state(&assets, &targets, &completed, PresentationOpMeta::new(3))
        .unwrap();
    let phases = &projector
        .descriptor(AnimationProjectionHandle::new(1))
        .unwrap()
        .controller
        .clip_phases;
    assert_eq!(
        phases,
        &[
            AnimationControllerClipPhase {
                clip: "run".into(),
                time_seconds: 2.0
            },
            AnimationControllerClipPhase {
                clip: "walk".into(),
                time_seconds: 2.0
            },
        ],
        "the transition target carries its own accumulated phase into the new state",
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

fn descriptor(
    target: RenderHandle,
    state: &AnimationControllerState,
) -> AnimationProjectionDescriptor {
    AnimationProjectionDescriptor {
        received_seconds: None,
        target,
        asset: state.asset_id.clone(),
        identity: "ff".into(),
        tick_duration_millis: 16,
        controller: state.into(),
    }
}

#[test]
fn animation_projection_validates_handles_targets_revisions_and_batches_atomically() {
    let assets = assets();
    let target = RenderHandle::new(41);
    let targets = BTreeSet::from([target]);
    let mut controller = AnimationControllerService::new(validated_catalog());
    let initial = controller
        .attach(7, "hero.locomotion")
        .unwrap()
        .state
        .unwrap();
    let mut projector = AnimationProjector::new();

    let error = projector
        .project_batch(
            &assets,
            &targets,
            vec![
                (
                    PresentationOpMeta::new(0),
                    AnimationProjectionOp::Create {
                        handle: AnimationProjectionHandle::new(10),
                        descriptor: descriptor(target, &initial),
                    },
                ),
                (
                    PresentationOpMeta::new(1),
                    AnimationProjectionOp::Create {
                        handle: AnimationProjectionHandle::new(11),
                        descriptor: descriptor(
                            RenderHandle::new(999),
                            &AnimationControllerState {
                                entity: 8,
                                ..initial.clone()
                            },
                        ),
                    },
                ),
            ],
        )
        .unwrap_err();
    assert_eq!(error.code, AnimationProjectionDiagnosticCode::UnknownTarget);
    assert_eq!(projector.readout().active_controllers, 0);

    projector
        .create_for_state(
            &assets,
            &targets,
            AnimationProjectionTarget {
                target,
                identity: "ff".into(),
                tick_duration_millis: 16,
            },
            &initial,
            PresentationOpMeta::new(0),
        )
        .unwrap();
    assert_eq!(projector.handle(7), Some(AnimationProjectionHandle::new(1)));

    // Another handle cannot drive the same entity.
    assert_eq!(
        projector
            .project(
                &assets,
                &targets,
                PresentationOpMeta::new(1),
                AnimationProjectionOp::Create {
                    handle: AnimationProjectionHandle::new(2),
                    descriptor: descriptor(target, &initial),
                },
            )
            .unwrap_err()
            .code,
        AnimationProjectionDiagnosticCode::DuplicateController
    );
    // Creating the live handle again replaces its controller, and the entity
    // it drives moves with it.
    let moved = AnimationControllerState {
        entity: 8,
        ..initial.clone()
    };
    projector
        .project(
            &assets,
            &targets,
            PresentationOpMeta::new(1),
            AnimationProjectionOp::Create {
                handle: AnimationProjectionHandle::new(1),
                descriptor: descriptor(target, &moved),
            },
        )
        .unwrap();
    assert_eq!(projector.handle(7), None);
    assert_eq!(projector.handle(8), Some(AnimationProjectionHandle::new(1)));
    projector
        .project(
            &assets,
            &targets,
            PresentationOpMeta::new(1),
            AnimationProjectionOp::Create {
                handle: AnimationProjectionHandle::new(1),
                descriptor: descriptor(target, &initial),
            },
        )
        .unwrap();
    assert_eq!(projector.handle(7), Some(AnimationProjectionHandle::new(1)));
    assert_eq!(projector.handle(8), None);
    assert_eq!(projector.readout().active_controllers, 1);

    let changed = controller
        .set_float(7, "speed", 500)
        .unwrap()
        .state
        .unwrap();
    projector
        .update_for_state(&assets, &targets, &changed, PresentationOpMeta::new(2))
        .unwrap();

    projector
        .destroy_entity(7, PresentationOpMeta::new(4))
        .unwrap();
    assert_eq!(projector.readout().active_controllers, 0);
    projector.reset();
    projector
        .create_for_state(
            &assets,
            &targets,
            AnimationProjectionTarget {
                target,
                identity: "ff".into(),
                tick_duration_millis: 16,
            },
            &changed,
            PresentationOpMeta::new(0),
        )
        .unwrap();
    assert_eq!(projector.handle(7), Some(AnimationProjectionHandle::new(1)));
}

#[test]
fn animation_projector_diagnostics_coalesce_repeated_failures() {
    let mut projector = AnimationProjector::new();
    for entity in 0..200 {
        projector
            .destroy_entity(entity, PresentationOpMeta::new(entity as u32))
            .expect_err("unknown controller remains rejected");
    }
    assert_eq!(projector.readout().diagnostics.len(), 1);

    projector
        .destroy_entity(199, PresentationOpMeta::new(999))
        .expect_err("the retained unknown controller remains rejected");
    let readout = projector.readout();
    assert_eq!(readout.diagnostics.len(), 1);
    assert_eq!(readout.diagnostics[0].sequence, 999);
}
