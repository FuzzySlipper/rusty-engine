use super::*;
use render_presentation::ParticleAnchor;

#[test]
fn presentation_facts_stage_projected_billboard_and_particle_frames() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    let key = b"status";
    let text = b"Ready";
    let font = b"sans-serif";
    let empty = NativeUtf8Slice {
        bytes: std::ptr::null(),
        len: 0,
    };
    let slice = |value: &[u8]| NativeUtf8Slice {
        bytes: value.as_ptr(),
        len: value.len(),
    };
    let anchor = NativePresentationAnchor {
        kind: NativePresentationAnchorKind::World,
        position: NativeVec3::default(),
        entity: 0,
        offset: NativeVec3::default(),
    };
    let color = NativeColor {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };
    bridge.begin_call();
    let billboard = bridge
        .presentation_create_billboard(&NativePresentationBillboardDescriptor {
            logical_id: 7,
            anchor,
            content_kind: NativeBillboardContentKind::Text,
            localization_key: slice(key),
            fallback_text: slice(text),
            value: empty,
            unit_key: empty,
            fallback_unit: empty,
            texture: NativeRenderResourceReference::default(),
            font_kind: NativePresentationFontKind::System,
            font_asset: NativeRenderResourceReference::default(),
            font_family: slice(font),
            height_pixels: 16.0,
            color,
            background: NativeColor::default(),
            max_distance: 100.0,
            layer: NativePresentationBillboardLayer::AlwaysOnTop,
            visible: true,
        })
        .expect("text billboard");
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
    let emitter = bridge
        .presentation_create_emitter(&NativePresentationParticleDescriptor {
            logical_id: 8,
            signal_id: empty,
            anchor,
            visual: NativePresentationParticleVisual::Cube,
            size_mode: Default::default(),
            blend: Default::default(),
            softness_metres: 0.0,
            backdrop: false,
            motion: Default::default(),
            meets_world: false,
            places: 3,
            scaled_by_places: false,
            lit: false,
            sprite: NativeRenderResourceReference::default(),
            sprite_frame_count: 0,
            rate_per_second: 1.0,
            burst_count: 1,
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
            seed: 3,
            max_particles: 4,
            visible: true,
            has_collision: false,
            collision: inert_particle_collision(),
            collision_volumes: std::ptr::null(),
            collision_volumes_len: 0,
        })
        .expect("cube emitter");
    let burning = [NativePresentationParticlePlace {
        weight: 1.0,
        ..Default::default()
    }];
    bridge
        .presentation_set_particle_places(&NativePresentationParticlePlacesRequest {
            list: 3,
            places: burning.as_ptr(),
            places_len: burning.len(),
        })
        .expect("a list of places");
    bridge
        .presentation_update_billboard(
            billboard,
            &NativePresentationBillboardDescriptor {
                logical_id: 7,
                anchor,
                content_kind: NativeBillboardContentKind::Text,
                localization_key: slice(key),
                fallback_text: slice(text),
                value: empty,
                unit_key: empty,
                fallback_unit: empty,
                texture: NativeRenderResourceReference::default(),
                font_kind: NativePresentationFontKind::System,
                font_asset: NativeRenderResourceReference::default(),
                font_family: slice(font),
                height_pixels: 18.0,
                color,
                background: NativeColor::default(),
                max_distance: 100.0,
                layer: NativePresentationBillboardLayer::AlwaysOnTop,
                visible: true,
            },
        )
        .expect("full billboard update");
    bridge
        .presentation_emit_particles(
            slice(b"burst-1"),
            &NativePresentationParticleDescriptor {
                logical_id: 9,
                signal_id: slice(b"burst-1"),
                anchor,
                visual: NativePresentationParticleVisual::Cube,
                size_mode: Default::default(),
                blend: Default::default(),
                softness_metres: 0.0,
                sprite: NativeRenderResourceReference::default(),
                sprite_frame_count: 0,
                rate_per_second: 0.0,
                burst_count: 1,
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
                seed: 4,
                max_particles: 4,
                visible: true,
                has_collision: false,
                collision: inert_particle_collision(),
                backdrop: false,
                motion: Default::default(),
                meets_world: false,
                places: 0,
                scaled_by_places: false,
                lit: false,
                collision_volumes: std::ptr::null(),
                collision_volumes_len: 0,
            },
        )
        .expect("direct burst");
    assert_eq!(bridge.presentation_readout().active_billboards, 1);
    assert_eq!(bridge.presentation_readout().active_emitters, 1);
    assert_eq!(bridge.presentation_readout().emitted_bursts, 1);
    bridge.settle_call();
    assert_eq!(bridge.call.presentation().len(), 5);
    bridge.warn_missing_references();

    let before = bridge.presentation_readout();
    let baseline = RuntimeAppearanceBridge::snapshot_presentation_state(&bridge.call.state);
    assert_eq!(baseline.len(), 1);
    assert!(baseline[0].ops.iter().all(|op| !matches!(
        op,
        PresentationOp::Particle {
            op: ParticleProjectionOp::Emit { .. },
            ..
        }
    )));
    assert_eq!(
        baseline[0].ops.len(),
        3,
        "retained billboard, places and emitter only"
    );
    assert!(matches!(
        baseline[0].ops[0],
        PresentationOp::Billboard {
            op: BillboardProjectionOp::Create { .. },
            ..
        }
    ));
    assert!(matches!(
        baseline[0].ops[1],
        PresentationOp::Particle {
            op: ParticleProjectionOp::SetPlaces { list: 3, .. },
            ..
        }
    ));
    let PresentationOp::Particle {
        op: ParticleProjectionOp::Create { descriptor, .. },
        ..
    } = &baseline[0].ops[2]
    else {
        panic!("the emitter comes after the places it is born at");
    };
    assert!(matches!(
        descriptor.anchor,
        ParticleAnchor::Places {
            list: 3,
            scaled: false,
            ..
        }
    ));
    let after = bridge.presentation_readout();
    assert_eq!(after.active_billboards, before.active_billboards);
    assert_eq!(after.active_emitters, before.active_emitters);
    assert_eq!(after.reserved_particles, before.reserved_particles);
    assert_eq!(after.emitted_bursts, before.emitted_bursts);
    assert_eq!(
        after.billboard_diagnostics_len,
        before.billboard_diagnostics_len
    );
    assert_eq!(
        after.particle_diagnostics_len,
        before.particle_diagnostics_len
    );
    let _ = emitter;
}

#[test]
fn rejected_presentation_fact_keeps_bounded_diagnostic_after_call_commit() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    let key = b"status";
    let text = b"Ready";
    let font = b"sans-serif";
    let empty = NativeUtf8Slice {
        bytes: std::ptr::null(),
        len: 0,
    };
    let slice = |value: &[u8]| NativeUtf8Slice {
        bytes: value.as_ptr(),
        len: value.len(),
    };
    let descriptor = NativePresentationBillboardDescriptor {
        logical_id: 7,
        anchor: NativePresentationAnchor {
            kind: NativePresentationAnchorKind::World,
            position: NativeVec3::default(),
            entity: 0,
            offset: NativeVec3::default(),
        },
        content_kind: NativeBillboardContentKind::Text,
        localization_key: slice(key),
        fallback_text: slice(text),
        value: empty,
        unit_key: empty,
        fallback_unit: empty,
        texture: NativeRenderResourceReference::default(),
        font_kind: NativePresentationFontKind::System,
        font_asset: NativeRenderResourceReference::default(),
        font_family: slice(font),
        height_pixels: 16.0,
        color: NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        },
        background: NativeColor::default(),
        max_distance: 100.0,
        layer: NativePresentationBillboardLayer::AlwaysOnTop,
        visible: true,
    };
    bridge.begin_call();
    bridge
        .presentation_create_billboard(&descriptor)
        .expect("initial billboard");
    bridge.settle_call();
    bridge.warn_missing_references();
    bridge.begin_call();
    bridge
        .presentation_create_billboard(&NativePresentationBillboardDescriptor {
            height_pixels: f32::NAN,
            ..descriptor
        })
        .expect_err("invalid replacement billboard");
    let facts = bridge.presentation_readout();
    assert_eq!(facts.billboard_diagnostics_len, 1);
    // Copy the borrowed diagnostic before the next call, as generated C# does.
    assert_eq!(unsafe { *facts.billboard_diagnostics }.logical_id, 7);
    bridge.settle_call();
    bridge.warn_missing_references();
    assert_eq!(bridge.presentation_readout().billboard_diagnostics_len, 1);
}
