use super::*;
use render_presentation::{BillboardContent, BillboardDescriptor, BillboardFontRef};

#[test]
fn admitted_woff2_font_is_resolved_by_asset_billboard_without_raw_asset_strings() {
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "ui.woff2".to_owned(),
        crate::ContentBytes::from(&b"wOF2font-body"[..]),
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        content_resources,
    );
    let key = b"status";
    let text = b"Ready";
    let family = b"Ui Font";
    let empty = NativeUtf8Slice {
        bytes: std::ptr::null(),
        len: 0,
    };
    let slice = |value: &[u8]| NativeUtf8Slice {
        bytes: value.as_ptr(),
        len: value.len(),
    };
    bridge.begin_call();
    let font = bridge
        .open_resource(&resource_request("ui.woff2"))
        .expect("admitted font");
    assert_eq!(font.kind, NativeRenderResourceKind::Font);
    bridge
        .presentation_create_billboard(&NativePresentationBillboardDescriptor {
            logical_id: 11,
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
            font_kind: NativePresentationFontKind::Asset,
            font_asset: NativeRenderResourceReference {
                value: font.handle.value,
            },
            font_family: slice(family),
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
        })
        .expect("asset-font billboard");
    bridge.settle_call();
    assert!(matches!(
        &bridge.call.presentation()[0].ops[0],
        render_presentation::PresentationOp::Billboard { op: BillboardProjectionOp::Create { descriptor: BillboardDescriptor { font: BillboardFontRef::Asset { family: resolved_family, .. }, .. }, .. }, .. }
            if resolved_family == "Ui Font"
    ));
}

#[test]
fn structured_billboard_updates_atomically_and_keeps_projector_diagnostic() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    let key = b"shield";
    let fallback = b"Shield";
    let meter_id = b"armor";
    let cue_id = b"blessed";
    let cue_label = b"Blessed";
    let font = b"sans-serif";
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
    let meters = [NativePresentationBillboardMeter {
        id: slice(meter_id),
        accessible_label_key: slice(key),
        accessible_fallback_text: slice(fallback),
        current: 4.0,
        minimum: 0.0,
        maximum: 6.0,
        has_preview: true,
        preview: 5.0,
        fill_direction: NativePresentationBillboardMeterFillDirection::LeftToRight,
        segments: 2,
        fill: color,
        preview_fill: color,
        back: NativeColor::default(),
        border: color,
    }];
    let cues = [NativePresentationBillboardStatusCue {
        id: slice(cue_id),
        label_key: slice(cue_id),
        label_fallback_text: slice(cue_label),
        has_icon: false,
        icon: NativeRenderResourceReference::default(),
    }];
    let descriptor = || NativePresentationStructuredBillboardDescriptor {
        logical_id: 99,
        anchor: NativePresentationAnchor {
            kind: NativePresentationAnchorKind::World,
            position: NativeVec3::default(),
            entity: 0,
            offset: NativeVec3::default(),
        },
        has_label: true,
        label_key: slice(key),
        label_fallback_text: slice(fallback),
        has_icon: false,
        icon: NativeRenderResourceReference::default(),
        accessible_label_key: slice(key),
        accessible_fallback_text: slice(fallback),
        meters: meters.as_ptr(),
        meters_len: meters.len(),
        status_cues: cues.as_ptr(),
        status_cues_len: cues.len(),
        width_pixels: 120.0,
        spacing_pixels: 4.0,
        alignment: NativePresentationBillboardAlignment::Center,
        style: NativePresentationBillboardStyle {
            opacity: 1.0,
            backing: NativeColor::default(),
            border: color,
            radius_pixels: 3.0,
        },
        layout: NativePresentationBillboardLayout {
            priority: 2,
            sizing: NativePresentationBillboardLayoutSizing::DistanceScaled,
            reference_distance: 8.0,
            minimum_scale: 0.5,
            maximum_scale: 2.0,
            safe_area: NativePresentationBillboardSafeArea {
                top_pixels: 2.0,
                right_pixels: 2.0,
                bottom_pixels: 2.0,
                left_pixels: 2.0,
            },
            edge_behavior: NativePresentationBillboardEdgeBehavior::Clamp,
            overlap_behavior: NativePresentationBillboardOverlapBehavior::Stack,
        },
        font_kind: NativePresentationFontKind::System,
        font_asset: NativeRenderResourceReference::default(),
        font_family: slice(font),
        height_pixels: 16.0,
        color,
        background: NativeColor::default(),
        max_distance: 100.0,
        layer: NativePresentationBillboardLayer::AlwaysOnTop,
        visible: true,
    };
    bridge.begin_call();
    let owner = bridge
        .presentation_create_structured_billboard(&descriptor())
        .expect("structured create");
    bridge.settle_call();
    bridge.warn_missing_references();
    assert_eq!(
        bridge
            .call
            .state
            .billboard_projector
            .descriptor(BillboardHandle::new(99))
            .expect("retained indicator")
            .layout
            .as_ref()
            .expect("structured layout")
            .priority,
        2
    );

    bridge.begin_call();
    let mut invalid = descriptor();
    let invalid_meters = [NativePresentationBillboardMeter {
        segments: 0,
        ..meters[0]
    }];
    invalid.meters = invalid_meters.as_ptr();
    // A NaN width reaches the layout: the update is refused whole.
    invalid.width_pixels = f32::NAN;
    bridge
        .presentation_update_structured_billboard(owner, &invalid)
        .expect_err("invalid meter update");
    assert_eq!(bridge.presentation_readout().billboard_diagnostics_len, 1);
    bridge.settle_call();
    bridge.warn_missing_references();
    let retained = bridge
        .call
        .state
        .billboard_projector
        .descriptor(BillboardHandle::new(99))
        .expect("unchanged retained indicator");
    let BillboardContent::Structured { indicator } = &retained.content else {
        panic!("retained content remains structured");
    };
    assert_eq!(indicator.meters[0].segments, 2);
}
