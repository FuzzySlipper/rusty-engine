use super::*;
use render_presentation::{
    ParticleAnchor, ParticleCollisionLimitBehavior, ParticleCollisionVolume,
};

#[test]
fn particle_recoverable_admission_diagnostics_use_the_product_sink_once_per_code() {
    let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("bounded diagnostics sink");
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.bind_diagnostics_sink(sink.clone());
    bridge.report_particle_recoverable(
        "CSHARP_PARTICLE_EMISSION_DROPPED",
        "optional particle emission was dropped because the retained particle budget is exhausted",
    );
    bridge.report_particle_recoverable(
        "CSHARP_PARTICLE_EMISSION_DROPPED",
        "optional particle emission was dropped because the retained particle budget is exhausted",
    );
    let snapshot = sink.snapshot();
    assert_eq!(snapshot.events.len(), 1);
    assert_eq!(
        snapshot.events[0].code(),
        "CSHARP_PARTICLE_EMISSION_DROPPED"
    );
}

#[test]
fn particle_descriptor_enums_left_at_default_take_their_zero_meaning() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    let color = NativeColor {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };
    let size_curve = [
        NativePresentationParticleScalarKey {
            age: 0.0,
            value: 1.0,
        },
        NativePresentationParticleScalarKey {
            age: 1.0,
            value: 0.0,
        },
    ];
    let color_curve = [
        NativePresentationParticleColorKey { age: 0.0, color },
        NativePresentationParticleColorKey { age: 1.0, color },
    ];
    // SAFETY: a C# descriptor left at `default` is all zeros, and every
    // field of this one, its enums included, declares zero.
    let mut descriptor: NativePresentationParticleDescriptor = unsafe { std::mem::zeroed() };
    assert_eq!(descriptor.anchor.kind, NativePresentationAnchorKind::World);
    assert_eq!(
        descriptor.visual,
        NativePresentationParticleVisual::Billboard
    );
    assert_eq!(
        descriptor.collision.limit_behavior,
        NativePresentationParticleCollisionLimitBehavior::Sleep
    );
    descriptor.logical_id = 41;
    // A billboard also needs a sprite; the anchor stays at its default.
    descriptor.visual = NativePresentationParticleVisual::Cube;
    descriptor.burst_count = 2;
    descriptor.max_particles = 8;
    descriptor.lifetime_min_seconds = 0.1;
    descriptor.lifetime_max_seconds = 1.0;
    descriptor.size_curve = size_curve.as_ptr();
    descriptor.size_curve_len = size_curve.len();
    descriptor.color_curve = color_curve.as_ptr();
    descriptor.color_curve_len = color_curve.len();
    descriptor.visible = true;

    bridge.begin_call();
    bridge
        .presentation_create_emitter(&descriptor)
        .expect("default-anchored emitter create");
    bridge.settle_call();
    bridge.warn_missing_references();
    let retained = bridge
        .call
        .state
        .particle_projector
        .descriptor(ParticleEmitterHandle::new(41))
        .expect("retained emitter");
    assert!(matches!(
        retained.anchor,
        ParticleAnchor::World { position } if position == [0.0; 3]
    ));
}

#[test]
fn particle_collision_create_update_and_emit_preserve_projected_facts() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    let signal = b"collision-burst";
    let slice = |value: &[u8]| NativeUtf8Slice {
        bytes: value.as_ptr(),
        len: value.len(),
    };
    let color = NativeColor {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };
    let size_curve = [
        NativePresentationParticleScalarKey {
            age: 0.0,
            value: 1.0,
        },
        NativePresentationParticleScalarKey {
            age: 1.0,
            value: 0.0,
        },
    ];
    let color_curve = [
        NativePresentationParticleColorKey { age: 0.0, color },
        NativePresentationParticleColorKey { age: 1.0, color },
    ];
    let plane = [NativePresentationParticleCollisionVolume {
        kind: NativePresentationParticleCollisionVolumeKind::Plane,
        normal: NativeVec3 {
            x: 0.0,
            y: 1.0,
            z: 0.0,
        },
        offset: 0.0,
        minimum: NativeVec3::default(),
        maximum: NativeVec3::default(),
    }];
    let descriptor = |volumes: &[NativePresentationParticleCollisionVolume]| {
        NativePresentationParticleDescriptor {
            logical_id: 31,
            signal_id: slice(signal),
            anchor: NativePresentationAnchor {
                kind: NativePresentationAnchorKind::World,
                position: NativeVec3::default(),
                entity: 0,
                offset: NativeVec3::default(),
            },
            visual: NativePresentationParticleVisual::Cube,
            size_mode: Default::default(),
            blend: Default::default(),
            softness_metres: 0.0,
            backdrop: false,
            motion: Default::default(),
            meets_world: false,
            places: 0,
            scaled_by_places: false,
            lit: false,
            sprite: NativeRenderResourceReference::default(),
            sprite_frame_count: 0,
            rate_per_second: 1.0,
            burst_count: 2,
            lifetime_min_seconds: 0.1,
            lifetime_max_seconds: 1.0,
            velocity_min: NativeVec3::default(),
            velocity_max: NativeVec3::default(),
            acceleration: NativeVec3::default(),
            size_curve: size_curve.as_ptr(),
            size_curve_len: size_curve.len(),
            color_curve: color_curve.as_ptr(),
            color_curve_len: color_curve.len(),
            flipbook_frames_per_second: 0.0,
            seed: 7,
            max_particles: 8,
            visible: true,
            has_collision: true,
            collision: NativePresentationParticleCollision {
                radius: 0.1,
                restitution: 0.5,
                friction: 0.25,
                maximum_impacts: 3,
                sleep_speed: 0.5,
                limit_behavior: NativePresentationParticleCollisionLimitBehavior::Sleep,
            },
            collision_volumes: volumes.as_ptr(),
            collision_volumes_len: volumes.len(),
        }
    };

    bridge.begin_call();
    let owner = bridge
        .presentation_create_emitter(&descriptor(&plane))
        .expect("collision emitter create");
    bridge.settle_call();
    bridge.warn_missing_references();
    let retained = bridge
        .call
        .state
        .particle_projector
        .descriptor(ParticleEmitterHandle::new(31))
        .expect("retained collision emitter");
    assert!(matches!(
        retained
            .collision
            .as_ref()
            .expect("collision")
            .volumes
            .as_slice(),
        [ParticleCollisionVolume::Plane { .. }]
    ));

    let aabb = [NativePresentationParticleCollisionVolume {
        kind: NativePresentationParticleCollisionVolumeKind::Aabb,
        normal: NativeVec3::default(),
        offset: 0.0,
        minimum: NativeVec3 {
            x: -1.0,
            y: -1.0,
            z: -1.0,
        },
        maximum: NativeVec3 {
            x: 1.0,
            y: 1.0,
            z: 1.0,
        },
    }];
    let mut update = descriptor(&aabb);
    update.collision.limit_behavior = NativePresentationParticleCollisionLimitBehavior::Kill;
    bridge.begin_call();
    bridge
        .presentation_update_emitter(owner, &update)
        .expect("collision emitter update");
    bridge.settle_call();
    bridge.warn_missing_references();
    let retained = bridge
        .call
        .state
        .particle_projector
        .descriptor(ParticleEmitterHandle::new(31))
        .expect("updated collision emitter");
    assert!(matches!(
        retained
            .collision
            .as_ref()
            .expect("collision")
            .volumes
            .as_slice(),
        [ParticleCollisionVolume::Aabb { .. }]
    ));
    assert_eq!(
        retained
            .collision
            .as_ref()
            .expect("collision")
            .limit_behavior,
        ParticleCollisionLimitBehavior::Kill
    );

    bridge.begin_call();
    bridge
        .presentation_emit_particles(slice(signal), &update)
        .expect("collision particle emit");
    bridge.settle_call();
    assert!(matches!(
        &bridge.call.presentation()[0].ops[0],
        render_presentation::PresentationOp::Particle {
            op: ParticleProjectionOp::Emit { descriptor, .. },
            ..
        } if matches!(descriptor.collision.as_ref().map(|collision| collision.volumes.as_slice()), Some([ParticleCollisionVolume::Aabb { .. }]))
    ));
    bridge.warn_missing_references();

    // A plane with no normal never collides: it is kept as given.
    let unnormal = [NativePresentationParticleCollisionVolume {
        normal: NativeVec3::default(),
        ..plane[0]
    }];
    bridge.begin_call();
    bridge
        .presentation_update_emitter(owner, &descriptor(&unnormal))
        .expect("a plane without a normal is drawn as given");
    bridge.settle_call();
    bridge.warn_missing_references();
    assert_eq!(bridge.presentation_readout().particle_diagnostics_len, 0);
    let retained = bridge
        .call
        .state
        .particle_projector
        .descriptor(ParticleEmitterHandle::new(31))
        .expect("updated collision emitter");
    assert!(matches!(
        retained
            .collision
            .as_ref()
            .expect("collision")
            .volumes
            .as_slice(),
        [ParticleCollisionVolume::Plane { .. }]
    ));
}
