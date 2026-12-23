use std::collections::BTreeSet;

use render_model::{RenderDiff, RenderFrameDiff, RenderHandle, Transform};
use render_presentation::*;

fn descriptor(source: u64) -> GhostPlateDescriptor {
    GhostPlateDescriptor {
        captured_scene: None,
        source: RenderHandle::new(source),
        placement: GhostPlatePlacement {
            transform: Transform::IDENTITY,
            width: 2.0,
            height: 3.0,
        },
        capture: GhostPlateCaptureSettings {
            resolution: 128,
            azimuth_degrees: 0.0,
            elevation_degrees: 12.0,
            near: 0.1,
            far: 20.0,
            field_of_view_degrees: 35.0,
            lighting: GhostPlateCaptureLighting {
                mode: GhostPlateCaptureLightingMode::Isolated,
                ambient_color: [1.0, 1.0, 1.0],
                ambient_intensity: 1.0,
                key_direction: [1.0, 1.0, 1.0],
                key_color: [1.0, 0.9, 0.8],
                key_intensity: 2.0,
                fill_direction: [-1.0, 1.0, 1.0],
                fill_color: [0.5, 0.7, 1.0],
                fill_intensity: 1.0,
            },
        },
        config: GhostPlateConfig {
            depth_retention: 0.15,
            anchor_policy: GhostPlateAnchorPolicy::BoundsCenter,
            anchor_value: 0.5,
            plate_mapping: GhostPlateMapping::PlateLocked,
            shell_mode: GhostPlateShellMode::WholeMesh,
            shell_depth_epsilon: 0.12,
            sector_count: 8,
            sector_hysteresis_degrees: 3.0,
        },
    }
}

#[test]
fn a_ghost_plate_is_bound_to_its_source_and_a_refused_op_leaves_it_as_it_was() {
    let targets = BTreeSet::from([RenderHandle::new(7)]);
    let handle = GhostPlateHandle::new(3);
    let mut projector = GhostPlateProjector::default();
    let created = projector
        .project(
            &targets,
            PresentationOpMeta::new(0),
            GhostPlateProjectionOp::Create {
                handle,
                descriptor: descriptor(7),
            },
        )
        .unwrap();
    assert!(matches!(created, (PresentationOp::GhostPlate { .. }, None)));
    assert_eq!(projector.readout().active_plates, 1);

    let before = projector.descriptor(handle).cloned().unwrap();
    let update = GhostPlateProjectionOp::Update {
        handle,
        patch: GhostPlatePatch {
            placement: Some(GhostPlatePlacement {
                width: 100.0,
                ..before.placement.clone()
            }),
            config: None,
        },
    };
    let failure = projector.project(
        &targets,
        PresentationOpMeta::new(1),
        GhostPlateProjectionOp::Recapture {
            handle,
            capture: Some(GhostPlateCaptureSettings {
                near: 0.0,
                ..before.capture.clone()
            }),
            captured_scene: None,
        },
    );
    assert!(matches!(
        failure,
        Err(GhostPlateProjectionDiagnostic {
            code: GhostPlateProjectionDiagnosticCode::InvalidDescriptor,
            ..
        })
    ));
    assert_eq!(projector.descriptor(handle), Some(&before));
    // A placement past 64 is drawn as given.
    let (_, perceived) = projector
        .project(&targets, PresentationOpMeta::new(2), update)
        .unwrap();
    assert_eq!(
        perceived,
        Some("a placement width or height outside 0.05 to 64")
    );
    assert_eq!(projector.descriptor(handle).unwrap().placement.width, 100.0);
    // A sector count outside 1, 4, 8 and 16, or a resolution past 4096,
    // would allocate past any device: refused.
    for config in [
        GhostPlateConfig {
            sector_count: 2,
            ..before.config.clone()
        },
        before.config.clone(),
    ] {
        let resolution = if config.sector_count == 2 { 128 } else { 4097 };
        assert!(projector
            .project(
                &targets,
                PresentationOpMeta::new(3),
                GhostPlateProjectionOp::Create {
                    handle: GhostPlateHandle::new(5),
                    descriptor: GhostPlateDescriptor {
                        config,
                        capture: GhostPlateCaptureSettings {
                            resolution,
                            ..before.capture.clone()
                        },
                        ..descriptor(7)
                    },
                },
            )
            .is_err());
    }

    let unknown_source = projector.project(
        &targets,
        PresentationOpMeta::new(0),
        GhostPlateProjectionOp::Create {
            handle: GhostPlateHandle::new(4),
            descriptor: descriptor(8),
        },
    );
    assert!(matches!(
        unknown_source,
        Err(GhostPlateProjectionDiagnostic {
            code: GhostPlateProjectionDiagnosticCode::UnknownSource,
            ..
        })
    ));
    assert_eq!(projector.readout().active_plates, 1);
}

#[test]
fn canonical_capture_survives_source_changes_and_explicit_recapture_replaces_it() {
    use render_model::{Geometry, RenderDiff, RenderFrameDiff, RenderNode};
    let mut world = PresentationWorld::default();
    let source = RenderHandle::new(7);
    world
        .apply(RenderFrameDiff {
            ops: vec![RenderDiff::Create {
                handle: source,
                parent: None,
                node: RenderNode::new(Geometry::Cube),
            }],
        })
        .unwrap();
    let create = PresentationFrameDiff::from_ops(vec![PresentationOp::GhostPlate {
        meta: PresentationOpMeta::new(0),
        op: GhostPlateProjectionOp::Create {
            handle: GhostPlateHandle::new(3),
            descriptor: descriptor(7),
        },
    }]);
    let first = world.apply_presentation(create.clone()).unwrap();
    let capture = match &first.ops[0] {
        PresentationOp::GhostPlate {
            op: GhostPlateProjectionOp::Create { descriptor, .. },
            ..
        } => descriptor.captured_scene.clone().unwrap(),
        _ => unreachable!(),
    };
    world
        .apply(RenderFrameDiff {
            ops: vec![RenderDiff::Update {
                handle: source,
                transform: Some(Transform {
                    translation: [10.0, 0.0, 0.0],
                    ..Transform::IDENTITY
                }),
                material: None,
                visible: None,
                metadata: None,
            }],
        })
        .unwrap();
    let baseline = world.with_retained_captures(vec![create.clone()]);
    assert!(
        matches!(&baseline[0].ops[0], PresentationOp::GhostPlate { op: GhostPlateProjectionOp::Create { descriptor, .. }, .. } if descriptor.captured_scene.as_ref() == Some(&capture))
    );
    let recapture = world
        .apply_presentation(PresentationFrameDiff::from_ops(vec![
            PresentationOp::GhostPlate {
                meta: PresentationOpMeta::new(0),
                op: GhostPlateProjectionOp::Recapture {
                    handle: GhostPlateHandle::new(3),
                    capture: None,
                    captured_scene: None,
                },
            },
        ]))
        .unwrap();
    assert!(
        matches!(&recapture.ops[0], PresentationOp::GhostPlate { op: GhostPlateProjectionOp::Recapture { captured_scene: Some(next), .. }, .. } if next != &capture)
    );
}

/// A ghost plate's op is written under its names down to the scene it
/// captured, so nothing reads that scene through a buffer.
#[test]
fn a_captured_scene_is_written_under_the_names_of_its_ops() {
    let op = PresentationOp::GhostPlate {
        meta: PresentationOpMeta::new(4),
        op: GhostPlateProjectionOp::Recapture {
            handle: GhostPlateHandle::new(3),
            capture: None,
            captured_scene: Some(std::sync::Arc::new(RenderFrameDiff::from_ops(vec![
                RenderDiff::Destroy {
                    handle: RenderHandle::new(7),
                },
            ]))),
        },
    };
    let written = serde_json::to_value(&op).unwrap();
    assert_eq!(
        written,
        serde_json::json!({ "ghostPlate": {
            "meta": { "sequence": 4 },
            "op": { "recapture": {
                "handle": 3,
                "capture": null,
                "capturedScene": { "ops": [{ "destroy": { "handle": 7 } }] },
            } },
        } })
    );
    assert_eq!(
        serde_json::from_value::<PresentationOp>(written).unwrap(),
        op
    );
}
