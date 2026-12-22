use std::collections::BTreeMap;

use render_model::RenderAssetKind;
use render_presentation::*;

fn assets() -> BTreeMap<String, RenderAssetKind> {
    [
        ("audio/pulse", RenderAssetKind::Audio),
        ("font/ui", RenderAssetKind::Font),
        ("texture/alert", RenderAssetKind::Texture),
        ("sprite-sheet/sparks", RenderAssetKind::SpriteAtlas),
    ]
    .into_iter()
    .map(|(id, kind)| (id.to_owned(), kind))
    .collect()
}

fn audio_descriptor() -> AudioSourceDescriptor {
    AudioSourceDescriptor {
        clip: AudioClipRef {
            asset: "audio/pulse".into(),
            identity: "aa".into(),
            container: None,
            duration_seconds: Some(2.0),
        },
        bus: AudioBus::Sfx,
        volume: 0.8,
        pitch: 1.0,
        looping: true,
        spatial_blend: 1.0,
        max_distance: 12.0,
        rolloff: AudioRolloff::Linear,
        pan: 0.0,
        emitter: AudioEmitter::World3d {
            position: [1.0, 2.0, 3.0],
        },
        acoustics: render_presentation::AudioAcoustics::World,
    }
}

fn billboard_descriptor() -> BillboardDescriptor {
    BillboardDescriptor {
        anchor: BillboardAnchor::EntityAttached {
            entity: 42,
            offset: [0.0, 1.8, 0.0],
        },
        content: BillboardContent::Icon {
            texture: BillboardTextureRef {
                asset: "texture/alert".into(),
                identity: "cc".into(),
            },
            alt_key: "warning".into(),
            fallback_alt: "Warning".into(),
        },
        font: BillboardFontRef::Asset {
            asset: "font/ui".into(),
            identity: "bb".into(),
            family: "Rusty UI".into(),
        },
        height_pixels: 24.0,
        color: [1.0, 1.0, 1.0, 1.0],
        background: [0.0, 0.0, 0.0, 0.7],
        max_distance: 40.0,
        layer: BillboardLayer::Occluded,
        visible: true,
        layout: None,
    }
}

fn particle_descriptor() -> ParticleEmitterDescriptor {
    ParticleEmitterDescriptor {
        anchor: ParticleAnchor::World {
            position: [1.0, 2.0, 3.0],
        },
        visual: ParticleVisual::Billboard {
            sprite: ParticleSpriteRef {
                asset: "sprite-sheet/sparks".into(),
                identity: "dd".into(),
                frame_count: 4,
            },
        },
        size_mode: Default::default(),
        blend: Default::default(),
        softness_metres: 0.0,
        rate_per_second: 12.0,
        burst_count: 8,
        lifetime_seconds: [0.2, 0.6],
        velocity_min: [-1.0, 1.0, -1.0],
        velocity_max: [1.0, 3.0, 1.0],
        acceleration: [0.0, -4.0, 0.0],
        size_curve: vec![
            ParticleScalarKey {
                age: 0.0,
                value: 0.2,
            },
            ParticleScalarKey {
                age: 1.0,
                value: 0.0,
            },
        ],
        color_curve: vec![
            ParticleColorKey {
                age: 0.0,
                color: [1.0, 0.8, 0.2, 1.0],
            },
            ParticleColorKey {
                age: 1.0,
                color: [1.0, 0.2, 0.0, 0.0],
            },
        ],
        flipbook_frames_per_second: 16.0,
        seed: 44,
        max_particles: 64,
        visible: true,
        collision: None,
        backdrop: false,
    }
}

#[test]
fn audio_batch_is_atomic_and_reset_clears_retained_and_impulse_state() {
    let assets = assets();
    let handle = AudioHandle::new(1);
    let mut projector = AudioProjector::default();
    let error = projector
        .project_batch(
            &assets,
            vec![
                (
                    PresentationOpMeta::new(0),
                    AudioProjectionOp::Create {
                        handle,
                        descriptor: audio_descriptor(),
                    },
                ),
                (
                    PresentationOpMeta::new(1),
                    AudioProjectionOp::Update {
                        handle,
                        patch: AudioSourcePatch {
                            pitch: Some(0.0),
                            ..AudioSourcePatch::default()
                        },
                    },
                ),
            ],
        )
        .expect_err("invalid later update rejects the complete batch");
    assert_eq!(error.code, AudioProjectionDiagnosticCode::InvalidDescriptor);
    assert_eq!(projector.readout().active_sources, 0);
    assert_eq!(projector.readout().diagnostics.len(), 1);

    projector
        .project(
            &assets,
            PresentationOpMeta::new(0),
            AudioProjectionOp::Emit {
                signal_handle: AudioSignalHandle::new(1),
                signal_id: "shot:1".into(),
                descriptor: AudioSourceDescriptor {
                    looping: false,
                    ..audio_descriptor()
                },
            },
        )
        .unwrap();
    // A repeated product label is a second, distinct one-shot.
    projector
        .project(
            &assets,
            PresentationOpMeta::new(1),
            AudioProjectionOp::Emit {
                signal_handle: AudioSignalHandle::new(2),
                signal_id: "shot:1".into(),
                descriptor: AudioSourceDescriptor {
                    looping: false,
                    ..audio_descriptor()
                },
            },
        )
        .unwrap();
    assert_eq!(projector.readout().emitted_signals, 2);
    projector.reset();
    assert_eq!(projector.readout().emitted_signals, 0);
    assert!(projector.readout().diagnostics.is_empty());
}

#[test]
fn audio_diagnostics_are_bounded_oldest_first_and_reset_eviction_state() {
    let assets = assets();
    let mut projector = AudioProjector::default();
    let total = MAX_AUDIO_DIAGNOSTICS + 2;

    for sequence in 0..total {
        let diagnostic = projector
            .project(
                &assets,
                PresentationOpMeta::new(sequence as u32),
                AudioProjectionOp::Destroy {
                    handle: AudioHandle::new(sequence as u64 + 1),
                },
            )
            .expect_err("unknown handles produce retained diagnostics");
        assert_eq!(
            diagnostic.code,
            AudioProjectionDiagnosticCode::UnknownHandle
        );
    }

    let readout = projector.readout();
    assert_eq!(
        readout.retained_diagnostic_count,
        MAX_AUDIO_DIAGNOSTICS as u32
    );
    assert_eq!(readout.evicted_diagnostic_count, 2);
    assert_eq!(readout.diagnostics.len(), MAX_AUDIO_DIAGNOSTICS);
    assert_eq!(readout.diagnostics.first().unwrap().sequence, 2);
    assert_eq!(
        readout.diagnostics.last().unwrap().sequence,
        (total - 1) as u32
    );

    projector.reset();
    let readout = projector.readout();
    assert_eq!(readout.retained_diagnostic_count, 0);
    assert_eq!(readout.evicted_diagnostic_count, 0);
    assert!(readout.diagnostics.is_empty());
}

#[test]
fn audio_diagnostics_coalesce_repeated_failures_without_consuming_ring_capacity() {
    let assets = assets();
    let mut projector = AudioProjector::default();
    for sequence in [1, 2, 3] {
        projector
            .project(
                &assets,
                PresentationOpMeta::new(sequence),
                AudioProjectionOp::Destroy {
                    handle: AudioHandle::new(7),
                },
            )
            .expect_err("the same unknown handle remains rejected");
    }
    let readout = projector.readout();
    assert_eq!(readout.retained_diagnostic_count, 1);
    assert_eq!(readout.evicted_diagnostic_count, 0);
    assert_eq!(readout.diagnostics[0].sequence, 3);
}

#[test]
fn audio_retained_voice_controls_and_fixed_bus_state_are_owner_truth() {
    let assets = assets();
    let handle = AudioHandle::new(7);
    let descriptor = audio_descriptor();
    let mut projector = AudioProjector::default();

    projector
        .project(
            &assets,
            PresentationOpMeta::new(0),
            AudioProjectionOp::Create {
                handle,
                descriptor: descriptor.clone(),
            },
        )
        .unwrap();
    assert_eq!(
        projector.voice(handle).unwrap().desired_state,
        AudioVoiceDesiredState::Playing
    );

    for (sequence, control, expected) in [
        (1, AudioVoiceControl::Pause, AudioVoiceDesiredState::Paused),
        // Repeating the same desired state is intentionally idempotent.
        (2, AudioVoiceControl::Pause, AudioVoiceDesiredState::Paused),
        (
            3,
            AudioVoiceControl::Resume,
            AudioVoiceDesiredState::Playing,
        ),
        (
            4,
            AudioVoiceControl::Resume,
            AudioVoiceDesiredState::Playing,
        ),
        // Retrigger stays on the same retained handle and has the same
        // descriptor; the wire operation directs host realization to offset 0.
        (
            5,
            AudioVoiceControl::Retrigger,
            AudioVoiceDesiredState::Playing,
        ),
    ] {
        projector
            .project(
                &assets,
                PresentationOpMeta::new(sequence),
                AudioProjectionOp::VoiceControl { handle, control },
            )
            .unwrap();
        let voice = projector.voice(handle).unwrap();
        assert_eq!(voice.desired_state, expected);
        assert_eq!(voice.descriptor, descriptor);
        assert_eq!(
            projector.readout().paused_sources,
            u32::from(expected == AudioVoiceDesiredState::Paused)
        );
    }

    let unknown = projector
        .project(
            &assets,
            PresentationOpMeta::new(6),
            AudioProjectionOp::VoiceControl {
                handle: AudioHandle::new(99),
                control: AudioVoiceControl::Pause,
            },
        )
        .unwrap_err();
    assert_eq!(unknown.code, AudioProjectionDiagnosticCode::UnknownHandle);

    assert_eq!(projector.bus(AudioBus::Ambient).volume, 1.0);
    assert!(!projector.bus(AudioBus::Ambient).muted);
    projector
        .project(
            &assets,
            PresentationOpMeta::new(7),
            AudioProjectionOp::BusControl {
                bus: AudioBus::Sfx,
                control: AudioBusControl::SetVolume { volume: 0.25 },
            },
        )
        .unwrap();
    projector
        .project(
            &assets,
            PresentationOpMeta::new(8),
            AudioProjectionOp::BusControl {
                bus: AudioBus::Sfx,
                control: AudioBusControl::SetMuted { muted: true },
            },
        )
        .unwrap();
    assert_eq!(
        projector.bus(AudioBus::Sfx),
        AudioBusReadout {
            bus: AudioBus::Sfx,
            volume: 0.25,
            muted: true,
            clock: AudioClock::World,
        }
    );
    assert_eq!(projector.readout().active_sources, 1);
    assert_eq!(projector.readout().paused_sources, 0);

    let error = projector
        .project_batch(
            &assets,
            vec![
                (
                    PresentationOpMeta::new(9),
                    AudioProjectionOp::BusControl {
                        bus: AudioBus::Ui,
                        control: AudioBusControl::SetMuted { muted: true },
                    },
                ),
                (
                    PresentationOpMeta::new(10),
                    AudioProjectionOp::BusControl {
                        bus: AudioBus::Sfx,
                        control: AudioBusControl::SetVolume { volume: -1.0 },
                    },
                ),
            ],
        )
        .unwrap_err();
    assert_eq!(error.code, AudioProjectionDiagnosticCode::InvalidControl);
    assert!(!projector.bus(AudioBus::Ui).muted);

    projector.reset();
    assert!(projector.voice(handle).is_none());
    assert_eq!(projector.bus(AudioBus::Sfx).volume, 1.0);
    assert!(!projector.bus(AudioBus::Sfx).muted);
}

#[test]
fn audio_rejects_wrong_kind() {
    let mut wrong_kind_assets = assets();
    *wrong_kind_assets.get_mut("audio/pulse").unwrap() = RenderAssetKind::Font;
    let mut projector = AudioProjector::default();
    assert_eq!(
        projector
            .project(
                &wrong_kind_assets,
                PresentationOpMeta::new(0),
                AudioProjectionOp::Create {
                    handle: AudioHandle::new(1),
                    descriptor: audio_descriptor(),
                },
            )
            .unwrap_err()
            .code,
        AudioProjectionDiagnosticCode::AssetKindMismatch
    );
}

#[test]
fn billboard_assets_bounds_and_retained_lifecycle_are_checked() {
    let assets = assets();
    let handle = BillboardHandle::new(7);
    let mut projector = BillboardProjector::default();
    projector
        .project(
            &assets,
            PresentationOpMeta::new(0),
            BillboardProjectionOp::Create {
                handle,
                descriptor: billboard_descriptor(),
            },
        )
        .unwrap();
    assert_eq!(projector.readout().referenced_fonts, 1);
    assert_eq!(projector.readout().referenced_icons, 1);

    // A height of 0 is drawn as given and named for a warning; one past
    // 256 px would size the label past the device's largest texture.
    let (_, perceived) = projector
        .project(
            &assets,
            PresentationOpMeta::new(1),
            BillboardProjectionOp::Update {
                handle,
                patch: BillboardPatch {
                    height_pixels: Some(0.0),
                    ..BillboardPatch::default()
                },
            },
        )
        .unwrap();
    assert_eq!(perceived, Some("a height not above 0 pixels"));
    assert_eq!(projector.descriptor(handle).unwrap().height_pixels, 0.0);
    assert!(projector
        .project(
            &assets,
            PresentationOpMeta::new(1),
            BillboardProjectionOp::Update {
                handle,
                patch: BillboardPatch {
                    height_pixels: Some(300.0),
                    ..BillboardPatch::default()
                },
            },
        )
        .is_err());
    assert_eq!(projector.descriptor(handle).unwrap().height_pixels, 0.0);
    // A NaN height reaches the placement's clamp: refused, nothing changed.
    let error = projector
        .project(
            &assets,
            PresentationOpMeta::new(1),
            BillboardProjectionOp::Update {
                handle,
                patch: BillboardPatch {
                    height_pixels: Some(f32::NAN),
                    ..BillboardPatch::default()
                },
            },
        )
        .unwrap_err();
    assert_eq!(
        error.code,
        BillboardProjectionDiagnosticCode::InvalidDescriptor
    );
    assert_eq!(projector.descriptor(handle).unwrap().height_pixels, 0.0);

    // Creating the live handle again replaces its billboard.
    let replacement = BillboardDescriptor {
        height_pixels: 32.0,
        ..billboard_descriptor()
    };
    projector
        .project(
            &assets,
            PresentationOpMeta::new(2),
            BillboardProjectionOp::Create {
                handle,
                descriptor: replacement.clone(),
            },
        )
        .unwrap();
    assert_eq!(projector.descriptor(handle), Some(&replacement));
    assert_eq!(projector.readout().active_billboards, 1);
    projector
        .project(
            &assets,
            PresentationOpMeta::new(3),
            BillboardProjectionOp::Destroy { handle },
        )
        .unwrap();
    assert_eq!(projector.readout().active_billboards, 0);
}

#[test]
fn particle_curves_repeated_labels_and_reservation_budget() {
    let assets = assets();
    let limits = ParticleProjectionLimits {
        max_reserved_particles: 64,
    };
    let mut projector = ParticleProjector::new(limits);
    // A curve out of order is read pair by pair and named for a warning;
    // a colour key at a NaN age blends NaN and is refused.
    let mut unordered = particle_descriptor();
    unordered.size_curve[1].age = 0.0;
    assert_eq!(
        projector
            .project(
                &assets,
                PresentationOpMeta::new(0),
                ParticleProjectionOp::Emit {
                    signal_id: "unordered".into(),
                    descriptor: unordered,
                },
            )
            .unwrap()
            .1,
        Some("a size curve not from age 0 to 1 in order, or a negative size")
    );
    let mut invalid = particle_descriptor();
    invalid.color_curve[1].age = f32::NAN;
    assert_eq!(
        projector
            .project(
                &assets,
                PresentationOpMeta::new(0),
                ParticleProjectionOp::Emit {
                    signal_id: "invalid".into(),
                    descriptor: invalid,
                },
            )
            .unwrap_err()
            .code,
        ParticleProjectionDiagnosticCode::InvalidDescriptor
    );

    let handle = ParticleEmitterHandle::new(1);
    projector
        .project(
            &assets,
            PresentationOpMeta::new(0),
            ParticleProjectionOp::Create {
                handle,
                descriptor: particle_descriptor(),
            },
        )
        .unwrap();
    let error = projector
        .project(
            &assets,
            PresentationOpMeta::new(1),
            ParticleProjectionOp::Create {
                handle: ParticleEmitterHandle::new(2),
                descriptor: particle_descriptor(),
            },
        )
        .unwrap_err();
    assert_eq!(error.code, ParticleProjectionDiagnosticCode::BudgetExceeded);
    // The refused create changes nothing; the admitted emitter is intact.
    assert_eq!(projector.readout().active_emitters, 1);
    assert_eq!(projector.descriptor(handle), Some(&particle_descriptor()));
    // Created again, the emitter is replaced and its reservation with it.
    let replacement = ParticleEmitterDescriptor {
        rate_per_second: 2.0,
        ..particle_descriptor()
    };
    projector
        .project(
            &assets,
            PresentationOpMeta::new(1),
            ParticleProjectionOp::Create {
                handle,
                descriptor: replacement.clone(),
            },
        )
        .unwrap();
    assert_eq!(projector.readout().active_emitters, 1);
    assert_eq!(projector.descriptor(handle), Some(&replacement));
    projector
        .project(
            &assets,
            PresentationOpMeta::new(2),
            ParticleProjectionOp::Destroy { handle },
        )
        .unwrap();
    assert_eq!(projector.readout().active_emitters, 0);

    projector
        .project(
            &assets,
            PresentationOpMeta::new(0),
            ParticleProjectionOp::Emit {
                signal_id: "impact:1".into(),
                descriptor: particle_descriptor(),
            },
        )
        .unwrap();
    // A repeated product label is a second, distinct burst.
    projector
        .project(
            &assets,
            PresentationOpMeta::new(1),
            ParticleProjectionOp::Emit {
                signal_id: "impact:1".into(),
                descriptor: particle_descriptor(),
            },
        )
        .unwrap();
    // With the unordered burst above.
    assert_eq!(projector.readout().emitted_bursts, 3);
    projector.reset();
    assert_eq!(projector.readout().emitted_bursts, 0);
}

#[test]
fn optional_particle_emission_reports_budget_pressure() {
    let assets = assets();
    let limits = ParticleProjectionLimits {
        max_reserved_particles: 64,
    };
    let mut projector = ParticleProjector::new(limits);
    let handle = ParticleEmitterHandle::new(1);
    projector
        .project(
            &assets,
            PresentationOpMeta::new(0),
            ParticleProjectionOp::Create {
                handle,
                descriptor: particle_descriptor(),
            },
        )
        .expect("retained budget is full");

    let (dropped, operation) = projector
        .project_optional_emit(
            &assets,
            PresentationOpMeta::new(1),
            "impact:retry".into(),
            particle_descriptor(),
        )
        .expect("ordinary pressure is a receipt");
    assert_eq!(dropped.outcome, ParticleEmissionAdmissionOutcome::Dropped);
    assert_eq!(dropped.requested_particles, 8);
    assert_eq!(dropped.admitted_particles, 0);
    assert_eq!(dropped.reserved_particles, 64);
    assert!(operation.is_none());

    projector
        .project(
            &assets,
            PresentationOpMeta::new(2),
            ParticleProjectionOp::Destroy { handle },
        )
        .expect("release retained capacity");
    let (admitted, operation) = projector
        .project_optional_emit(
            &assets,
            PresentationOpMeta::new(3),
            "impact:retry".into(),
            particle_descriptor(),
        )
        .expect("dropped signal remains eligible after capacity returns");
    assert_eq!(admitted.outcome, ParticleEmissionAdmissionOutcome::Admitted);
    assert_eq!(admitted.admitted_particles, 8);
    assert!(operation.is_some());
    let (repeated, _) = projector
        .project_optional_emit(
            &assets,
            PresentationOpMeta::new(4),
            "impact:retry".into(),
            particle_descriptor(),
        )
        .expect("a repeated label is an ordinary burst");
    assert_eq!(repeated.outcome, ParticleEmissionAdmissionOutcome::Admitted);

    let mut partially_reserved = ParticleProjector::new(limits);
    let mut retained = particle_descriptor();
    retained.max_particles = 60;
    partially_reserved
        .project(
            &assets,
            PresentationOpMeta::new(5),
            ParticleProjectionOp::Create {
                handle,
                descriptor: retained,
            },
        )
        .expect("leave a bounded remainder");
    let (clamped, operation) = partially_reserved
        .project_optional_emit(
            &assets,
            PresentationOpMeta::new(6),
            "impact:clamped".into(),
            particle_descriptor(),
        )
        .expect("partial capacity is recoverable");
    assert_eq!(clamped.outcome, ParticleEmissionAdmissionOutcome::Clamped);
    assert_eq!(clamped.admitted_particles, 4);
    assert!(matches!(
        operation,
        Some(PresentationOp::Particle {
            op: ParticleProjectionOp::Emit { descriptor, .. },
            ..
        }) if descriptor.burst_count == 4
    ));

    // A burst of 0 spawns nothing; a non-finite colour is refused.
    let mut empty = particle_descriptor();
    empty.burst_count = 0;
    let (admission, projected) = partially_reserved
        .project_optional_emit(
            &assets,
            PresentationOpMeta::new(7),
            "impact:empty".into(),
            empty,
        )
        .unwrap();
    assert_eq!(admission.admitted_particles, 0);
    assert!(projected.is_none());
    let mut malformed = particle_descriptor();
    malformed.color_curve[0].color[0] = f32::INFINITY;
    assert_eq!(
        partially_reserved
            .project_optional_emit(
                &assets,
                PresentationOpMeta::new(8),
                "impact:malformed".into(),
                malformed,
            )
            .expect_err("a non-finite colour is refused")
            .code,
        ParticleProjectionDiagnosticCode::InvalidDescriptor
    );
}

#[test]
fn cube_particles_validate_local_collision_without_an_asset_reference() {
    let mut descriptor = particle_descriptor();
    descriptor.visual = ParticleVisual::Cube;
    descriptor.flipbook_frames_per_second = 0.0;
    descriptor.collision = Some(ParticleCollisionDescriptor {
        radius: 0.1,
        restitution: 0.5,
        friction: 0.25,
        maximum_impacts: 4,
        sleep_speed: 0.1,
        limit_behavior: ParticleCollisionLimitBehavior::Sleep,
        volumes: vec![ParticleCollisionVolume::Plane {
            normal: [0.0, 1.0, 0.0],
            offset: -1.0,
        }],
    });
    let mut projector = ParticleProjector::default();
    projector
        .project(
            &BTreeMap::<String, RenderAssetKind>::new(),
            PresentationOpMeta::new(0),
            ParticleProjectionOp::Emit {
                signal_id: "cube:1".into(),
                descriptor: descriptor.clone(),
            },
        )
        .unwrap();
    assert_eq!(projector.readout().referenced_sprites, 0);

    // A plane normal that is not unit length measures distance as it says.
    descriptor.collision.as_mut().unwrap().volumes[0] = ParticleCollisionVolume::Plane {
        normal: [0.0, 2.0, 0.0],
        offset: 0.0,
    };
    assert_eq!(
        projector
            .project(
                &BTreeMap::<String, RenderAssetKind>::new(),
                PresentationOpMeta::new(1),
                ParticleProjectionOp::Emit {
                    signal_id: "cube:long-normal".into(),
                    descriptor,
                },
            )
            .unwrap()
            .1,
        Some("collision values outside their ranges")
    );
}

#[test]
fn every_retained_domain_rejects_unknown_handles() {
    let assets = assets();
    assert_eq!(
        AudioProjector::default()
            .project(
                &assets,
                PresentationOpMeta::new(0),
                AudioProjectionOp::Destroy {
                    handle: AudioHandle::new(99),
                },
            )
            .unwrap_err()
            .code,
        AudioProjectionDiagnosticCode::UnknownHandle
    );
    assert_eq!(
        BillboardProjector::default()
            .project(
                &assets,
                PresentationOpMeta::new(0),
                BillboardProjectionOp::Destroy {
                    handle: BillboardHandle::new(99),
                },
            )
            .unwrap_err()
            .code,
        BillboardProjectionDiagnosticCode::UnknownHandle
    );
    assert_eq!(
        ParticleProjector::default()
            .project(
                &assets,
                PresentationOpMeta::new(0),
                ParticleProjectionOp::Destroy {
                    handle: ParticleEmitterHandle::new(99),
                },
            )
            .unwrap_err()
            .code,
        ParticleProjectionDiagnosticCode::UnknownHandle
    );
}

#[test]
fn particle_billboards_accept_admitted_textures() {
    for frame_count in [1, 4] {
        let mut descriptor = particle_descriptor();
        descriptor.visual = ParticleVisual::Billboard {
            sprite: ParticleSpriteRef {
                asset: "texture/alert".into(),
                identity: "cc".into(),
                frame_count,
            },
        };
        let mut projector = ParticleProjector::default();
        projector
            .project_optional_emit(
                &assets(),
                PresentationOpMeta::new(0),
                "valid".into(),
                descriptor.clone(),
            )
            .unwrap();
    }
}

#[test]
fn particle_emitter_count_is_bounded_only_by_the_particle_budget() {
    // 100 emitters of 16 particles: past the former 64-emitter cap, inside
    // the 4,096-particle simulation budget.
    let assets = assets();
    let mut projector = ParticleProjector::new(ParticleProjectionLimits::default());
    for raw in 1..=100 {
        let mut descriptor = particle_descriptor();
        descriptor.max_particles = 16;
        descriptor.burst_count = 0;
        projector
            .project(
                &assets,
                PresentationOpMeta::new(raw),
                ParticleProjectionOp::Create {
                    handle: ParticleEmitterHandle::new(u64::from(raw)),
                    descriptor,
                },
            )
            .unwrap();
    }
    assert_eq!(projector.readout().active_emitters, 100);
}

#[test]
fn particle_descriptors_take_long_curves_high_rates_and_long_lifetimes() {
    // Past the former 8 curve keys, 10,000/s rate, 60 s lifetime and 120 fps.
    let assets = assets();
    let mut descriptor = particle_descriptor();
    descriptor.rate_per_second = 20_000.0;
    descriptor.lifetime_seconds = [0.5, 120.0];
    descriptor.flipbook_frames_per_second = 240.0;
    descriptor.size_curve = (0..=12)
        .map(|index| ParticleScalarKey {
            age: index as f32 / 12.0,
            value: 0.1,
        })
        .collect();
    let mut projector = ParticleProjector::default();
    projector
        .project(
            &assets,
            PresentationOpMeta::new(0),
            ParticleProjectionOp::Create {
                handle: ParticleEmitterHandle::new(1),
                descriptor,
            },
        )
        .unwrap();
    assert_eq!(projector.readout().active_emitters, 1);
}

#[test]
fn a_zero_rate_pauses_a_retained_emitter_and_a_negative_rate_spawns_nothing() {
    let assets = assets();
    let mut projector = ParticleProjector::new(ParticleProjectionLimits {
        max_reserved_particles: 64,
    });
    let handle = ParticleEmitterHandle::new(1);
    let mut paused = particle_descriptor();
    paused.rate_per_second = 0.0;
    projector
        .project(
            &assets,
            PresentationOpMeta::new(0),
            ParticleProjectionOp::Create {
                handle,
                descriptor: paused,
            },
        )
        .expect("a paused emitter is created");
    let update = |rate: f32| ParticleProjectionOp::Update {
        handle,
        patch: ParticleEmitterPatch {
            rate_per_second: Some(rate),
            ..ParticleEmitterPatch::default()
        },
    };
    projector
        .project(&assets, PresentationOpMeta::new(1), update(12.0))
        .expect("resumed");
    projector
        .project(&assets, PresentationOpMeta::new(2), update(0.0))
        .expect("paused again");
    assert_eq!(
        projector
            .project(&assets, PresentationOpMeta::new(3), update(-1.0))
            .unwrap()
            .1,
        Some("a negative rate")
    );
    assert_eq!(projector.descriptor(handle).unwrap().rate_per_second, -1.0);
}

#[test]
fn look_values_without_a_resource_behind_them_are_accepted() {
    let assets = assets();
    let mut audio = AudioProjector::default();
    let loud = AudioSourceDescriptor {
        volume: 2.0,
        pitch: 6.0,
        ..audio_descriptor()
    };
    audio
        .project(
            &assets,
            PresentationOpMeta::new(0),
            AudioProjectionOp::Create {
                handle: AudioHandle::new(1),
                descriptor: loud.clone(),
            },
        )
        .unwrap();
    assert_eq!(audio.voice(AudioHandle::new(1)).unwrap().descriptor, loud);
    audio
        .project(
            &assets,
            PresentationOpMeta::new(1),
            AudioProjectionOp::BusControl {
                bus: AudioBus::Sfx,
                control: AudioBusControl::SetVolume { volume: 3.0 },
            },
        )
        .unwrap();
    assert_eq!(audio.bus(AudioBus::Sfx).volume, 3.0);
    for pitch in [0.0, f32::NAN] {
        let error = audio
            .project(
                &assets,
                PresentationOpMeta::new(2),
                AudioProjectionOp::Create {
                    handle: AudioHandle::new(2),
                    descriptor: AudioSourceDescriptor {
                        pitch,
                        ..audio_descriptor()
                    },
                },
            )
            .unwrap_err();
        assert_eq!(error.code, AudioProjectionDiagnosticCode::InvalidDescriptor);
    }

    let mut billboards = BillboardProjector::default();
    billboards
        .project(
            &assets,
            PresentationOpMeta::new(0),
            BillboardProjectionOp::Create {
                handle: BillboardHandle::new(1),
                descriptor: BillboardDescriptor {
                    height_pixels: 2.0,
                    max_distance: 50_000.0,
                    ..billboard_descriptor()
                },
            },
        )
        .unwrap();
    // A NaN anchor would reach the frame diffs a scene snapshot cannot read
    // back: refused.
    assert!(billboards
        .project(
            &assets,
            PresentationOpMeta::new(1),
            BillboardProjectionOp::Create {
                handle: BillboardHandle::new(2),
                descriptor: BillboardDescriptor {
                    anchor: BillboardAnchor::World {
                        position: [f32::NAN, 0.0, 0.0],
                    },
                    ..billboard_descriptor()
                },
            },
        )
        .is_err());

    let mut descriptor = particle_descriptor();
    descriptor.visual = ParticleVisual::Cube;
    descriptor.flipbook_frames_per_second = 0.0;
    descriptor.color_curve[0].color = [4.0, 2.0, 1.0, 1.0];
    descriptor.collision = Some(ParticleCollisionDescriptor {
        radius: 5.0,
        restitution: 0.5,
        friction: 0.25,
        maximum_impacts: 4,
        sleep_speed: 500.0,
        limit_behavior: ParticleCollisionLimitBehavior::Sleep,
        volumes: vec![ParticleCollisionVolume::Plane {
            normal: [0.0, 1.0, 0.0],
            offset: -1.0,
        }],
    });
    let mut particles = ParticleProjector::default();
    particles
        .project(
            &BTreeMap::<String, RenderAssetKind>::new(),
            PresentationOpMeta::new(0),
            ParticleProjectionOp::Emit {
                signal_id: "bright".into(),
                descriptor: descriptor.clone(),
            },
        )
        .unwrap();
    descriptor.color_curve[0].color = [1.0, 1.0, 1.0, 1.5];
    assert_eq!(
        particles
            .project(
                &BTreeMap::<String, RenderAssetKind>::new(),
                PresentationOpMeta::new(1),
                ParticleProjectionOp::Emit {
                    signal_id: "overopaque".into(),
                    descriptor: descriptor.clone(),
                },
            )
            .unwrap()
            .1,
        Some("a colour curve not from age 0 to 1 in order, or a negative channel or an alpha outside 0 to 1")
    );
    descriptor.color_curve[0].color = [1.0, f32::NAN, 1.0, 1.0];
    assert_eq!(
        particles
            .project(
                &BTreeMap::<String, RenderAssetKind>::new(),
                PresentationOpMeta::new(2),
                ParticleProjectionOp::Emit {
                    signal_id: "nan".into(),
                    descriptor,
                },
            )
            .unwrap_err()
            .code,
        ParticleProjectionDiagnosticCode::InvalidDescriptor
    );
}

#[test]
fn particle_reservation_total_follows_create_replace_update_and_destroy() {
    let assets = assets();
    let mut projector = ParticleProjector::new(ParticleProjectionLimits {
        max_reserved_particles: 100,
    });
    let fresh_sum = |projector: &ParticleProjector| -> u32 {
        projector
            .active_emitters()
            .map(|(_, descriptor)| descriptor.max_particles)
            .sum()
    };
    let with_max = |max_particles| ParticleEmitterDescriptor {
        max_particles,
        ..particle_descriptor()
    };
    let mut sequence = 0;
    let mut apply = |projector: &mut ParticleProjector, op| {
        sequence += 1;
        let result = projector.project(&assets, PresentationOpMeta::new(sequence), op);
        assert_eq!(projector.readout().reserved_particles, fresh_sum(projector));
        result.map(|_| ()).map_err(|diagnostic| diagnostic.code)
    };
    let first = ParticleEmitterHandle::new(1);
    let second = ParticleEmitterHandle::new(2);
    let create = |handle, max| ParticleProjectionOp::Create {
        handle,
        descriptor: with_max(max),
    };
    let update = |handle, max| ParticleProjectionOp::Update {
        handle,
        patch: ParticleEmitterPatch {
            max_particles: Some(max),
            ..Default::default()
        },
    };

    apply(&mut projector, create(first, 40)).unwrap();
    apply(&mut projector, create(second, 50)).unwrap();
    assert_eq!(projector.readout().reserved_particles, 90);
    // Replacing a live handle gives its old reservation back first.
    apply(&mut projector, create(first, 50)).unwrap();
    assert_eq!(projector.readout().reserved_particles, 100);
    assert_eq!(
        apply(&mut projector, create(first, 51)),
        Err(ParticleProjectionDiagnosticCode::BudgetExceeded)
    );
    assert_eq!(
        apply(&mut projector, update(second, 51)),
        Err(ParticleProjectionDiagnosticCode::BudgetExceeded)
    );
    assert_eq!(
        apply(
            &mut projector,
            create(ParticleEmitterHandle::new(3), u32::MAX)
        ),
        Err(ParticleProjectionDiagnosticCode::BudgetExceeded)
    );
    assert_eq!(projector.readout().reserved_particles, 100);
    apply(&mut projector, update(second, 20)).unwrap();
    assert_eq!(projector.readout().reserved_particles, 70);
    apply(
        &mut projector,
        ParticleProjectionOp::Destroy { handle: first },
    )
    .unwrap();
    assert_eq!(projector.readout().reserved_particles, 20);
    assert_eq!(
        apply(
            &mut projector,
            ParticleProjectionOp::Destroy { handle: first }
        ),
        Err(ParticleProjectionDiagnosticCode::UnknownHandle)
    );
    apply(
        &mut projector,
        ParticleProjectionOp::Destroy { handle: second },
    )
    .unwrap();
    assert_eq!(projector.readout().reserved_particles, 0);
    apply(&mut projector, create(first, 100)).unwrap();
    projector.reset();
    assert_eq!(projector.readout().reserved_particles, 0);
}

#[test]
fn an_attached_label_or_burst_names_the_entity_it_follows() {
    let assets = assets();
    let mut labels = BillboardProjector::default();
    let handle = BillboardHandle::new(1);
    let created = labels
        .project(
            &assets,
            PresentationOpMeta::new(0),
            BillboardProjectionOp::Create {
                handle,
                descriptor: billboard_descriptor(),
            },
        )
        .unwrap();
    let mut burst = particle_descriptor();
    burst.anchor = ParticleAnchor::EntityAttached {
        entity: 7,
        offset: [0.0; 3],
    };
    let emitted = PresentationOp::Particle {
        meta: PresentationOpMeta::new(1),
        op: ParticleProjectionOp::Emit {
            signal_id: "hit".into(),
            descriptor: burst,
        },
    };
    let frame = PresentationFrameDiff::from_ops(vec![created, emitted]);
    assert_eq!(frame.followed_entities().collect::<Vec<_>>(), [42, 7]);
    // The burst is over with its call; the label goes on following, until it
    // is anchored in the world.
    assert_eq!(labels.followed_entities().collect::<Vec<_>>(), [42]);
    labels
        .project(
            &assets,
            PresentationOpMeta::new(2),
            BillboardProjectionOp::Update {
                handle,
                patch: BillboardPatch {
                    anchor: Some(BillboardAnchor::World { position: [0.0; 3] }),
                    ..BillboardPatch::default()
                },
            },
        )
        .unwrap();
    assert_eq!(labels.followed_entities().count(), 0);
}
