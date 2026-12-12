use std::collections::BTreeMap;

use render_model::RenderAssetKind;
use render_presentation::*;

fn assets() -> BTreeMap<String, RenderAssetKind> {
    [
        ("font/ui", RenderAssetKind::Font),
        ("texture/indicator", RenderAssetKind::Texture),
        ("texture/ready", RenderAssetKind::Texture),
        ("texture/locked", RenderAssetKind::Texture),
        ("audio/pulse", RenderAssetKind::Audio),
    ]
    .into_iter()
    .map(|(id, kind)| (id.to_owned(), kind))
    .collect()
}

fn text(key: &str, fallback: &str) -> BillboardLocalizedText {
    BillboardLocalizedText {
        localization_key: key.into(),
        fallback_text: fallback.into(),
    }
}

fn meter(id: &str) -> BillboardMeter {
    BillboardMeter {
        id: id.into(),
        accessible_label: text("meter.value", "Value"),
        current: 40.0,
        min: 0.0,
        max: 100.0,
        preview: Some(70.0),
        fill_direction: BillboardMeterFillDirection::LeftToRight,
        segments: 8,
        fill: [0.2, 0.8, 0.3, 1.0],
        preview_fill: [0.9, 0.7, 0.1, 1.0],
        back: [0.05, 0.05, 0.05, 0.9],
        border: [0.0, 0.0, 0.0, 1.0],
    }
}

fn cue(id: &str, icon: Option<BillboardTextureRef>) -> BillboardStatusCue {
    BillboardStatusCue {
        id: id.into(),
        label: text("status.ready", "Ready"),
        icon,
    }
}

fn texture(asset: &str, identity: &str) -> BillboardTextureRef {
    BillboardTextureRef {
        asset: asset.into(),
        identity: identity.into(),
    }
}

fn layout() -> BillboardLayoutPolicy {
    BillboardLayoutPolicy {
        priority: -7,
        sizing: BillboardLayoutSizing::DistanceScaled {
            reference_distance: 20.0,
            min_scale: 0.75,
            max_scale: 1.25,
        },
        safe_area: BillboardSafeArea {
            top_pixels: 8.0,
            right_pixels: 12.0,
            bottom_pixels: 8.0,
            left_pixels: 12.0,
        },
        edge_behavior: BillboardEdgeBehavior::Clamp,
        overlap_behavior: BillboardOverlapBehavior::Suppress,
    }
}

fn indicator() -> BillboardIndicator {
    BillboardIndicator {
        label: Some(text("actor.name", "Sentinel")),
        icon: Some(texture("texture/indicator", "indicator-hash")),
        accessible_label: text("actor.indicator", "Sentinel indicator"),
        meters: vec![meter("primary")],
        status_cues: vec![cue("ready", Some(texture("texture/ready", "ready-hash")))],
        width_pixels: 220.0,
        spacing_pixels: 6.0,
        alignment: BillboardAlignment::Center,
        style: BillboardStyle {
            opacity: 0.95,
            backing: [0.0, 0.0, 0.0, 0.65],
            border: [0.2, 0.2, 0.2, 1.0],
            radius_pixels: 6.0,
        },
    }
}

fn descriptor(
    content: BillboardContent,
    layout: Option<BillboardLayoutPolicy>,
) -> BillboardDescriptor {
    BillboardDescriptor {
        anchor: BillboardAnchor::EntityAttached {
            entity: 42,
            offset: [0.0, 1.8, 0.0],
        },
        content,
        font: BillboardFontRef::Asset {
            asset: "font/ui".into(),
            identity: "font-hash".into(),
            family: "Rusty UI".into(),
        },
        height_pixels: 24.0,
        color: [1.0; 4],
        background: [0.0, 0.0, 0.0, 0.35],
        max_distance: 80.0,
        layer: BillboardLayer::Occluded,
        visible: true,
        layout,
    }
}

fn structured_descriptor() -> BillboardDescriptor {
    descriptor(
        BillboardContent::Structured {
            indicator: indicator(),
        },
        Some(layout()),
    )
}

fn project(
    projector: &mut BillboardProjector,
    handle: u64,
    descriptor: BillboardDescriptor,
) -> Result<Option<&'static str>, BillboardProjectionDiagnostic> {
    projector
        .project(
            &assets(),
            PresentationOpMeta::new(0),
            BillboardProjectionOp::Create {
                handle: BillboardHandle::new(handle),
                descriptor,
            },
        )
        .map(|(_, perceived)| perceived)
}

#[test]
fn structured_indicator_round_trips_and_derives_meter_fractions() {
    let descriptor = structured_descriptor();
    let meter = match &descriptor.content {
        BillboardContent::Structured { indicator } => &indicator.meters[0],
        _ => unreachable!("fixture is structured"),
    };
    assert_eq!(meter.current_fraction(), Some(0.4));
    assert_eq!(meter.preview_fraction(), Some(0.7));

    let encoded = serde_json::to_string(&descriptor).unwrap();
    let decoded: BillboardDescriptor = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, descriptor);
    assert!(encoded.contains("structured"));
    assert!(encoded.contains("distanceScaled"));
    assert!(encoded.contains("referenceDistance"));
    assert!(!encoded.contains("reference_distance"));
    assert!(!encoded.contains("normalized"));
}

#[test]
fn legacy_descriptor_omits_layout_and_remains_compatible() {
    let legacy = descriptor(
        BillboardContent::Text {
            localization_key: "actor.name".into(),
            fallback_text: "Sentinel".into(),
            arguments: Vec::new(),
        },
        None,
    );
    let encoded = serde_json::to_string(&legacy).unwrap();
    assert!(!encoded.contains("layout"));
    assert_eq!(
        serde_json::from_str::<BillboardDescriptor>(&encoded).unwrap(),
        legacy
    );

    let mut projector = BillboardProjector::default();
    project(&mut projector, 1, legacy).unwrap();
}

#[test]
fn structured_composition_accepts_any_counts_and_repeated_ids() {
    // Six meters, ten cues and 1 KiB of text: past the former 4, 8 and 256.
    let mut large = structured_descriptor();
    if let BillboardContent::Structured { indicator } = &mut large.content {
        indicator.meters = (0..6)
            .map(|index| meter(&format!("meter-{index}")))
            .collect();
        indicator.status_cues = (0..10)
            .map(|index| cue(&format!("cue-{index}"), None))
            .collect();
        indicator.accessible_label.fallback_text = "x".repeat(1024);
    }
    project(&mut BillboardProjector::default(), 1, large).unwrap();

    // The renderer does not read a meter's id: a repeated one draws twice.
    let mut duplicate_ids = structured_descriptor();
    if let BillboardContent::Structured { indicator } = &mut duplicate_ids.content {
        indicator.meters.push(meter("primary"));
    }
    assert_eq!(
        project(&mut BillboardProjector::default(), 3, duplicate_ids),
        Ok(None)
    );
}

#[test]
fn meters_out_of_order_or_range_are_drawn_clamped_and_named() {
    type MeterMutation = fn(&mut BillboardMeter);
    let cases: [(&str, MeterMutation); 6] = [
        ("reversed range", |meter: &mut BillboardMeter| {
            meter.min = 100.0;
            meter.max = 0.0;
        }),
        ("current below min", |meter: &mut BillboardMeter| {
            meter.current = -1.0;
        }),
        ("preview above max", |meter: &mut BillboardMeter| {
            meter.preview = Some(101.0);
        }),
        ("zero segments", |meter: &mut BillboardMeter| {
            meter.segments = 0;
        }),
        ("nonfinite current", |meter: &mut BillboardMeter| {
            meter.current = f32::NAN;
        }),
        ("nonfinite range", |meter: &mut BillboardMeter| {
            meter.max = f32::INFINITY;
        }),
    ];

    for (name, mutate) in cases {
        let mut invalid = structured_descriptor();
        if let BillboardContent::Structured { indicator } = &mut invalid.content {
            mutate(&mut indicator.meters[0]);
        }
        // A meter of no segments draws none; a value that is not finite is
        // refused; the rest are named.
        let result = project(&mut BillboardProjector::default(), 1, invalid);
        if name.starts_with("nonfinite") {
            assert_eq!(
                result.unwrap_err().code,
                BillboardProjectionDiagnosticCode::InvalidDescriptor,
                "case {name}"
            );
            continue;
        }
        let expected = (name != "zero segments")
            .then_some("a meter whose values are not ordered and within its range");
        assert_eq!(result, Ok(expected), "case {name}");
    }
}

#[test]
fn indicator_extents_and_layout_policy_refuse_only_what_breaks_placement() {
    let mut missing_layout = structured_descriptor();
    missing_layout.layout = None;
    assert_eq!(
        project(&mut BillboardProjector::default(), 1, missing_layout),
        Ok(Some(
            "a structured indicator without a layout, which is not placed"
        ))
    );

    let mut legacy_with_layout = descriptor(
        BillboardContent::Value {
            label_key: "actor.value".into(),
            fallback_label: "Value".into(),
            value: "1".into(),
            unit_key: None,
            fallback_unit: None,
        },
        Some(layout()),
    );
    // A layout on other content is not read.
    assert_eq!(
        project(
            &mut BillboardProjector::default(),
            2,
            legacy_with_layout.clone()
        ),
        Ok(None)
    );

    // Opacity is clamped when drawn; a narrow indicator is drawn as given.
    let mut invalid_style = structured_descriptor();
    if let BillboardContent::Structured { indicator } = &mut invalid_style.content {
        indicator.style.opacity = 1.1;
        indicator.width_pixels = 0.0;
    }
    assert_eq!(
        project(&mut BillboardProjector::default(), 3, invalid_style),
        Ok(Some(
            "an indicator narrower than 1 pixel or with negative spacing"
        ))
    );
    // Past the label budget an indicator draws what fits, perceived.
    for (width, spacing) in [(5000.0, 4.0), (120.0, 2100.0)] {
        let mut clipped = structured_descriptor();
        if let BillboardContent::Structured { indicator } = &mut clipped.content {
            indicator.width_pixels = width;
            indicator.spacing_pixels = spacing;
        }
        assert_eq!(
            project(&mut BillboardProjector::default(), 3, clipped),
            Ok(Some(
                "an indicator wider or spaced past the label budget, which draws what fits"
            ))
        );
    }
    let mut infinite_width = structured_descriptor();
    if let BillboardContent::Structured { indicator } = &mut infinite_width.content {
        indicator.width_pixels = f32::INFINITY;
    }
    assert_eq!(
        project(&mut BillboardProjector::default(), 3, infinite_width)
            .unwrap_err()
            .code,
        BillboardProjectionDiagnosticCode::InvalidDescriptor
    );

    legacy_with_layout.layout = None;
    let mut invalid_scale = structured_descriptor();
    invalid_scale.layout = Some(BillboardLayoutPolicy {
        sizing: BillboardLayoutSizing::DistanceScaled {
            reference_distance: 0.0,
            min_scale: 2.0,
            max_scale: 1.0,
        },
        ..layout()
    });
    assert_eq!(
        project(&mut BillboardProjector::default(), 4, invalid_scale),
        Ok(Some(
            "a distance scale whose reference or bounds are not above 0, or whose bounds are out of order"
        ))
    );
    // A zero scale bound and a NaN safe area are refused.
    let mut zero_scale = structured_descriptor();
    zero_scale.layout = Some(BillboardLayoutPolicy {
        sizing: BillboardLayoutSizing::DistanceScaled {
            reference_distance: 10.0,
            min_scale: 0.0,
            max_scale: 1.0,
        },
        ..layout()
    });
    assert_eq!(
        project(&mut BillboardProjector::default(), 5, zero_scale)
            .unwrap_err()
            .code,
        BillboardProjectionDiagnosticCode::InvalidDescriptor
    );
    let mut nan_safe_area = structured_descriptor();
    let mut policy = layout();
    policy.safe_area.top_pixels = f32::NAN;
    nan_safe_area.layout = Some(policy);
    assert_eq!(
        project(&mut BillboardProjector::default(), 6, nan_safe_area)
            .unwrap_err()
            .code,
        BillboardProjectionDiagnosticCode::InvalidDescriptor
    );
}

#[test]
fn structured_icons_require_exact_assets_and_are_accounted_once() {
    let mut projector = BillboardProjector::default();
    let mut descriptor = structured_descriptor();
    if let BillboardContent::Structured { indicator } = &mut descriptor.content {
        indicator.status_cues.push(cue(
            "locked",
            Some(texture("texture/locked", "locked-hash")),
        ));
    }
    project(&mut projector, 1, descriptor.clone()).unwrap();
    let readout = projector.readout();
    assert_eq!(readout.referenced_fonts, 1);
    assert_eq!(readout.referenced_icons, 3);

    let mut missing = descriptor.clone();
    if let BillboardContent::Structured { indicator } = &mut missing.content {
        indicator.icon = Some(texture("texture/missing", "missing-hash"));
    }
    assert_eq!(
        project(&mut BillboardProjector::default(), 2, missing)
            .unwrap_err()
            .code,
        BillboardProjectionDiagnosticCode::AssetMissing
    );
}

#[test]
fn structured_create_replace_update_destroy_unknown_and_refused_update_are_atomic() {
    let assets = assets();
    let handle = BillboardHandle::new(7);
    let mut projector = BillboardProjector::default();
    project(&mut projector, handle.raw(), structured_descriptor()).unwrap();
    let error = projector
        .project(
            &assets,
            PresentationOpMeta::new(1),
            BillboardProjectionOp::Update {
                handle,
                patch: BillboardPatch {
                    content: Some(BillboardContent::Structured {
                        indicator: BillboardIndicator {
                            width_pixels: f32::NAN,
                            ..indicator()
                        },
                    }),
                    ..BillboardPatch::default()
                },
            },
        )
        .unwrap_err();
    assert_eq!(
        error.code,
        BillboardProjectionDiagnosticCode::InvalidDescriptor
    );
    // The refused update leaves the retained entry exactly as it was.
    assert_eq!(projector.descriptor(handle), Some(&structured_descriptor()));
    projector
        .project(
            &assets,
            PresentationOpMeta::new(2),
            BillboardProjectionOp::Destroy { handle },
        )
        .unwrap();

    project(&mut projector, handle.raw(), structured_descriptor()).unwrap();
    // Created again, the live handle is replaced, not refused.
    project(&mut projector, handle.raw(), structured_descriptor()).unwrap();
    assert_eq!(projector.readout().active_billboards, 1);

    let updated_layout = BillboardLayoutPolicy {
        priority: 11,
        sizing: BillboardLayoutSizing::ConstantPixels,
        ..layout()
    };
    projector
        .project(
            &assets,
            PresentationOpMeta::new(2),
            BillboardProjectionOp::Update {
                handle,
                patch: BillboardPatch {
                    layout: Some(updated_layout.clone()),
                    ..BillboardPatch::default()
                },
            },
        )
        .unwrap();
    assert_eq!(
        projector.descriptor(handle).unwrap().layout,
        Some(updated_layout)
    );

    projector
        .project(
            &assets,
            PresentationOpMeta::new(3),
            BillboardProjectionOp::Update {
                handle,
                patch: BillboardPatch {
                    content: Some(BillboardContent::Text {
                        localization_key: "actor.name".into(),
                        fallback_text: "Sentinel".into(),
                        arguments: Vec::new(),
                    }),
                    ..BillboardPatch::default()
                },
            },
        )
        .unwrap();
    assert_eq!(projector.descriptor(handle).unwrap().layout, None);

    projector
        .project(
            &assets,
            PresentationOpMeta::new(4),
            BillboardProjectionOp::Destroy { handle },
        )
        .unwrap();
    assert_eq!(projector.readout().active_billboards, 0);
    assert_eq!(
        projector
            .project(
                &assets,
                PresentationOpMeta::new(5),
                BillboardProjectionOp::Destroy { handle },
            )
            .unwrap_err()
            .code,
        BillboardProjectionDiagnosticCode::UnknownHandle
    );
}
