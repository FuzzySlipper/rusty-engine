//! Billboard label fixtures (#8827):
//! - text, value and icon labels, and structured indicators with meters and
//!   status cues;
//! - the depth layers against the scene's depth;
//! - structured layout policy: safe area, clamp and cull, stack and suppress;
//! - create, update and destroy, and fonts or icons that fail to load.
//!
//! `RENDER_WGPU_BLESS=1 cargo test -p render-wgpu --test labels` rewrites the
//! references.

mod support;

use render_host_contracts::RendererCompositionCamera;
use render_model::*;
use render_presentation::{
    BillboardAlignment, BillboardAnchor, BillboardContent, BillboardDescriptor,
    BillboardEdgeBehavior, BillboardFontRef, BillboardHandle, BillboardIndicator, BillboardLayer,
    BillboardLayoutPolicy, BillboardLayoutSizing, BillboardLocalizedText, BillboardMeter,
    BillboardMeterFillDirection, BillboardOverlapBehavior, BillboardPatch, BillboardProjectionOp,
    BillboardSafeArea, BillboardStatusCue, BillboardStyle, BillboardTemplateArgument,
    BillboardTextureRef, PresentationFrameDiff, PresentationOp, PresentationOpMeta,
};
use render_wgpu::{OffscreenTarget, RendererOptions};
use support::*;

const LABEL_WIDTH: u32 = 480;
const LABEL_HEIGHT: u32 = 270;
fn harness() -> Harness {
    let mut harness = Harness::new(RendererOptions::default());
    harness.target = OffscreenTarget::new(&harness.gpu, LABEL_WIDTH, LABEL_HEIGHT, 4);
    harness.apply(room());
    harness
}

fn eye() -> RendererCompositionCamera {
    named_camera("eye", [0.0, 0.6, 1.0], 0.0, -6.0)
}

fn frame(ops: Vec<BillboardProjectionOp>) -> PresentationFrameDiff {
    PresentationFrameDiff::from_ops(
        ops.into_iter()
            .enumerate()
            .map(|(sequence, op)| PresentationOp::Billboard {
                meta: PresentationOpMeta::new(sequence as u32),
                op,
            })
            .collect(),
    )
}

/// Apply billboard ops and return the issues.
fn apply(harness: &mut Harness, ops: Vec<BillboardProjectionOp>) -> Vec<String> {
    harness
        .renderer
        .apply_presentation(&frame(ops), &harness.resources, NO_ENTITIES)
        .into_iter()
        .map(|issue| issue.detail)
        .collect()
}

fn create(handle: u64, descriptor: BillboardDescriptor) -> BillboardProjectionOp {
    BillboardProjectionOp::Create {
        handle: BillboardHandle::new(handle),
        descriptor,
    }
}

fn text(fallback: &str) -> BillboardContent {
    BillboardContent::Text {
        localization_key: "fixture.text".to_owned(),
        fallback_text: fallback.to_owned(),
        arguments: Vec::new(),
    }
}

fn localized(text: &str) -> BillboardLocalizedText {
    BillboardLocalizedText {
        localization_key: format!("fixture.{text}"),
        fallback_text: text.to_owned(),
    }
}

fn label(
    position: [f32; 3],
    content: BillboardContent,
    layer: BillboardLayer,
) -> BillboardDescriptor {
    BillboardDescriptor {
        anchor: BillboardAnchor::World { position },
        content,
        font: BillboardFontRef::System {
            family: "sans-serif".to_owned(),
        },
        height_pixels: 16.0,
        color: [1.0, 1.0, 1.0, 1.0],
        background: [0.0, 0.0, 0.0, 0.6],
        max_distance: 50.0,
        layer,
        visible: true,
        layout: None,
    }
}

/// A 12×12 icon: an amber disc on transparency.
fn icon_texture(harness: &mut Harness) -> BillboardTextureRef {
    let mut rgba = Vec::with_capacity(12 * 12 * 4);
    for y in 0..12 {
        for x in 0..12 {
            let (dx, dy) = (x as f32 - 5.5, y as f32 - 5.5);
            let inside = dx * dx + dy * dy <= 30.0;
            rgba.extend_from_slice(if inside {
                &[250, 180, 30, 255]
            } else {
                &[0, 0, 0, 0]
            });
        }
    }
    let (define, hash) = harness.resources.define_texture(
        "texture/label-icon",
        12,
        12,
        &rgba,
        TextureFilter::Linear,
    );
    harness.apply(vec![define]);
    BillboardTextureRef {
        asset: "texture/label-icon".to_owned(),
        identity: hash,
    }
}

fn meter(id: &str, current: f32, direction: BillboardMeterFillDirection) -> BillboardMeter {
    BillboardMeter {
        id: id.to_owned(),
        accessible_label: localized(id),
        current,
        min: 0.0,
        max: 1.0,
        preview: None,
        fill_direction: direction,
        segments: 1,
        fill: [0.2, 0.85, 0.35, 1.0],
        preview_fill: [0.95, 0.85, 0.3, 1.0],
        back: [0.05, 0.05, 0.08, 0.9],
        border: [0.8, 0.8, 0.85, 1.0],
    }
}

fn policy(edge: BillboardEdgeBehavior, overlap: BillboardOverlapBehavior) -> BillboardLayoutPolicy {
    BillboardLayoutPolicy {
        priority: 0,
        sizing: BillboardLayoutSizing::ConstantPixels,
        safe_area: BillboardSafeArea {
            top_pixels: 8.0,
            right_pixels: 8.0,
            bottom_pixels: 8.0,
            left_pixels: 8.0,
        },
        edge_behavior: edge,
        overlap_behavior: overlap,
    }
}

fn indicator(meters: Vec<BillboardMeter>) -> BillboardIndicator {
    BillboardIndicator {
        label: Some(localized("Exit")),
        icon: None,
        accessible_label: localized("Exit indicator"),
        meters,
        status_cues: Vec::new(),
        width_pixels: 140.0,
        spacing_pixels: 5.0,
        alignment: BillboardAlignment::Center,
        style: BillboardStyle {
            opacity: 0.9,
            backing: [0.04, 0.05, 0.1, 0.85],
            border: [0.6, 0.7, 0.9, 1.0],
            radius_pixels: 4.0,
        },
    }
}

fn structured(
    position: [f32; 3],
    indicator: BillboardIndicator,
    policy: BillboardLayoutPolicy,
) -> BillboardDescriptor {
    BillboardDescriptor {
        layout: Some(policy),
        ..label(
            position,
            BillboardContent::Structured { indicator },
            BillboardLayer::AlwaysOnTop,
        )
    }
}

/// Count pixels in a region that differ from the same region of `base`.
fn changed(base: &[u8], frame: &[u8], region: [u32; 4]) -> usize {
    let [x0, y0, x1, y1] = region;
    let mut count = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            let (a, b) = (
                pixel(base, LABEL_WIDTH, x, y),
                pixel(frame, LABEL_WIDTH, x, y),
            );
            if a.iter().zip(b.iter()).any(|(a, b)| a.abs_diff(*b) > 24) {
                count += 1;
            }
        }
    }
    count
}

fn whole() -> [u32; 4] {
    [0, 0, LABEL_WIDTH, LABEL_HEIGHT]
}

#[test]
fn text_value_and_icon_labels_draw_above_their_anchors() {
    let mut harness = harness();
    let icon = icon_texture(&mut harness);
    let base = harness.render(&eye()).1;
    let issues = apply(
        &mut harness,
        vec![
            create(
                1,
                label(
                    [-1.3, 0.6, -4.0],
                    BillboardContent::Text {
                        localization_key: "fixture.crate".to_owned(),
                        fallback_text: "Crate {name}".to_owned(),
                        arguments: vec![BillboardTemplateArgument {
                            name: "name".to_owned(),
                            value: "A-7".to_owned(),
                        }],
                    },
                    BillboardLayer::AlwaysOnTop,
                ),
            ),
            create(
                2,
                BillboardDescriptor {
                    color: [0.4, 0.9, 1.0, 1.0],
                    background: [0.1, 0.0, 0.2, 0.8],
                    height_pixels: 20.0,
                    ..label(
                        [0.0, 1.1, -5.2],
                        BillboardContent::Value {
                            label_key: "fixture.mass".to_owned(),
                            fallback_label: "Mass".to_owned(),
                            value: "42".to_owned(),
                            unit_key: Some("fixture.kg".to_owned()),
                            fallback_unit: Some("kg".to_owned()),
                        },
                        BillboardLayer::AlwaysOnTop,
                    )
                },
            ),
            create(
                3,
                label(
                    [1.3, 0.6, -3.6],
                    BillboardContent::Icon {
                        texture: icon,
                        alt_key: "fixture.alert".to_owned(),
                        fallback_alt: "Alert".to_owned(),
                    },
                    BillboardLayer::AlwaysOnTop,
                ),
            ),
        ],
    );
    assert!(issues.is_empty(), "{issues:?}");
    let pixels = harness.render(&eye()).1;
    assert!(changed(&base, &pixels, whole()) > 500);
    assert_screenshot_within(
        "labels-content",
        LABEL_WIDTH,
        LABEL_HEIGHT,
        &pixels,
        DIFFERING_PIXEL_FRACTION,
    );
}

#[test]
fn structured_indicators_draw_meters_icons_and_cues() {
    let mut harness = harness();
    let icon = icon_texture(&mut harness);
    let mut health = meter("health", 0.65, BillboardMeterFillDirection::LeftToRight);
    health.preview = Some(0.8);
    let mut charge = meter("charge", 0.5, BillboardMeterFillDirection::RightToLeft);
    charge.segments = 4;
    charge.fill = [0.3, 0.55, 1.0, 1.0];
    let mut left = indicator(vec![health, charge]);
    left.icon = Some(icon.clone());
    left.status_cues = vec![BillboardStatusCue {
        id: "alert".to_owned(),
        label: localized("   Alerted"),
        icon: Some(icon),
    }];
    let mut right = indicator(vec![meter(
        "level",
        0.3,
        BillboardMeterFillDirection::BottomToTop,
    )]);
    right.label = Some(localized("Door"));
    right.alignment = BillboardAlignment::Start;
    right.width_pixels = 110.0;
    let issues = apply(
        &mut harness,
        vec![
            create(
                1,
                structured(
                    [-1.3, 0.6, -4.0],
                    left,
                    policy(
                        BillboardEdgeBehavior::Clamp,
                        BillboardOverlapBehavior::Stack,
                    ),
                ),
            ),
            create(
                2,
                structured(
                    [1.4, 0.6, -3.6],
                    right,
                    policy(
                        BillboardEdgeBehavior::Clamp,
                        BillboardOverlapBehavior::Stack,
                    ),
                ),
            ),
        ],
    );
    assert!(issues.is_empty(), "{issues:?}");
    let pixels = harness.render(&eye()).1;
    assert_screenshot_within(
        "labels-structured",
        LABEL_WIDTH,
        LABEL_HEIGHT,
        &pixels,
        DIFFERING_PIXEL_FRACTION,
    );
}

#[test]
fn layers_follow_the_scene_depth() {
    let mut harness = harness();
    // All three anchors sit behind the green box, as the camera sees it.
    let behind = [0.0, 0.25, -6.5];
    let base = harness.render(&eye()).1;
    let issues = apply(
        &mut harness,
        vec![create(
            1,
            label(behind, text("Hid"), BillboardLayer::Occluded),
        )],
    );
    assert!(issues.is_empty(), "{issues:?}");
    let occluded = harness.render(&eye()).1;
    assert_eq!(
        changed(&base, &occluded, whole()),
        0,
        "an occluded anchor hides its whole label"
    );

    apply(
        &mut harness,
        vec![BillboardProjectionOp::Update {
            handle: BillboardHandle::new(1),
            patch: BillboardPatch {
                layer: Some(BillboardLayer::DepthTested),
                ..BillboardPatch::default()
            },
        }],
    );
    let depth_tested = harness.render(&eye()).1;
    assert_eq!(
        changed(&base, &depth_tested, whole()),
        0,
        "a depth-tested label behind the box is hidden where the box covers it"
    );

    apply(
        &mut harness,
        vec![BillboardProjectionOp::Update {
            handle: BillboardHandle::new(1),
            patch: BillboardPatch {
                layer: Some(BillboardLayer::AlwaysOnTop),
                ..BillboardPatch::default()
            },
        }],
    );
    let on_top = harness.render(&eye()).1;
    assert!(changed(&base, &on_top, whole()) > 100);

    // A long depth-tested label whose anchor is visible beside the red box
    // but which runs behind it: only the uncovered part draws. An occluded
    // label with a visible anchor draws whole, over the box.
    apply(
        &mut harness,
        vec![
            BillboardProjectionOp::Destroy {
                handle: BillboardHandle::new(1),
            },
            create(
                2,
                label(
                    [-0.55, -0.1, -5.0],
                    text("Depth tested behind the red box"),
                    BillboardLayer::DepthTested,
                ),
            ),
            create(
                3,
                label(
                    [1.3, 0.75, -3.6],
                    text("Occluded, anchor visible"),
                    BillboardLayer::Occluded,
                ),
            ),
        ],
    );
    let pixels = harness.render(&eye()).1;
    assert_screenshot_within(
        "labels-layers",
        LABEL_WIDTH,
        LABEL_HEIGHT,
        &pixels,
        DIFFERING_PIXEL_FRACTION,
    );
}

/// Of two labels in one place the nearer covers the farther, whichever was
/// made first.
#[test]
fn a_nearer_label_covers_a_farther_one() {
    // On one line from the eye.
    let near = [0.0, 1.0, -2.0];
    let far = [0.0, 1.4, -5.0];
    let shown = |labels: &[([f32; 3], [f32; 4])]| {
        let mut harness = harness();
        let made = (1..).zip(labels).map(|(handle, &(position, background))| {
            let descriptor = BillboardDescriptor {
                background,
                ..label(position, text("Name"), BillboardLayer::AlwaysOnTop)
            };
            create(handle, descriptor)
        });
        let issues = apply(&mut harness, made.collect());
        assert!(issues.is_empty(), "{issues:?}");
        harness.render(&eye()).1
    };
    let (magenta, cyan) = ([1.0, 0.0, 1.0, 1.0], [0.0, 1.0, 1.0, 1.0]);
    let alone = shown(&[(near, magenta)]);
    let far_alone = shown(&[(far, cyan)]);
    let apart = changed(&alone, &far_alone, whole());
    assert!(apart > 500, "both are seen");
    for both in [
        [(near, magenta), (far, cyan)],
        [(far, cyan), (near, magenta)],
    ] {
        // The farther shows through the nearer's soft corners.
        let through = changed(&alone, &shown(&both), whole());
        assert!(through * 10 < apart, "{through} of {apart}");
    }
}

#[test]
fn structured_layout_clamps_culls_stacks_and_suppresses() {
    let mut harness = harness();
    let base = harness.render(&eye()).1;
    // Anchored far to the right of the view: clamped inside the safe area.
    let clamped = structured(
        [6.0, 0.6, -4.0],
        indicator(vec![meter(
            "a",
            0.7,
            BillboardMeterFillDirection::LeftToRight,
        )]),
        policy(
            BillboardEdgeBehavior::Clamp,
            BillboardOverlapBehavior::Stack,
        ),
    );
    let culled = structured(
        [-6.0, 0.6, -4.0],
        indicator(vec![meter(
            "b",
            0.7,
            BillboardMeterFillDirection::LeftToRight,
        )]),
        policy(BillboardEdgeBehavior::Cull, BillboardOverlapBehavior::Stack),
    );
    // Two at one anchor: the second (lower priority) stacks above the first.
    let mut first = structured(
        [-0.2, 0.3, -4.0],
        indicator(vec![meter(
            "c",
            0.9,
            BillboardMeterFillDirection::LeftToRight,
        )]),
        policy(
            BillboardEdgeBehavior::Clamp,
            BillboardOverlapBehavior::Stack,
        ),
    );
    first.layout.as_mut().unwrap().priority = 2;
    let stacked = structured(
        [-0.2, 0.3, -4.0],
        indicator(vec![meter(
            "d",
            0.4,
            BillboardMeterFillDirection::LeftToRight,
        )]),
        policy(
            BillboardEdgeBehavior::Clamp,
            BillboardOverlapBehavior::Stack,
        ),
    );
    // A third at the same anchor that suppresses instead.
    let suppressed = structured(
        [-0.2, 0.3, -4.0],
        indicator(vec![meter(
            "e",
            0.1,
            BillboardMeterFillDirection::LeftToRight,
        )]),
        policy(
            BillboardEdgeBehavior::Clamp,
            BillboardOverlapBehavior::Suppress,
        ),
    );
    let issues = apply(
        &mut harness,
        vec![
            create(1, clamped),
            create(2, culled),
            create(3, first),
            create(4, stacked),
            create(5, suppressed),
        ],
    );
    assert!(issues.is_empty(), "{issues:?}");
    let pixels = harness.render(&eye()).1;
    // Nothing of the culled label on the left half's edge band.
    assert_eq!(changed(&base, &pixels, [0, 0, 8, LABEL_HEIGHT]), 0);
    // The clamped one reaches the right safe area and no farther.
    let right = LABEL_WIDTH - 8;
    assert!(changed(&base, &pixels, [right - 20, 0, right, LABEL_HEIGHT]) > 50);
    assert_eq!(
        changed(&base, &pixels, [right, 0, LABEL_WIDTH, LABEL_HEIGHT]),
        0
    );
    assert_screenshot_within(
        "labels-layout",
        LABEL_WIDTH,
        LABEL_HEIGHT,
        &pixels,
        DIFFERING_PIXEL_FRACTION,
    );
}

#[test]
fn distance_scaled_indicators_shrink_with_distance() {
    let mut harness = harness();
    let base = harness.render(&eye()).1;
    let mut scaled = policy(
        BillboardEdgeBehavior::Clamp,
        BillboardOverlapBehavior::Stack,
    );
    scaled.sizing = BillboardLayoutSizing::DistanceScaled {
        reference_distance: 2.0,
        min_scale: 0.5,
        max_scale: 1.5,
    };
    let near = structured(
        [0.0, 0.6, -4.0],
        indicator(vec![meter(
            "a",
            0.7,
            BillboardMeterFillDirection::LeftToRight,
        )]),
        scaled.clone(),
    );
    apply(&mut harness, vec![create(1, near)]);
    let near_pixels = changed(&base, &harness.render(&eye()).1, whole());
    apply(
        &mut harness,
        vec![BillboardProjectionOp::Update {
            handle: BillboardHandle::new(1),
            patch: BillboardPatch {
                anchor: Some(BillboardAnchor::World {
                    position: [0.0, 0.6, -1.0],
                }),
                ..BillboardPatch::default()
            },
        }],
    );
    let nearer_pixels = changed(&base, &harness.render(&eye()).1, whole());
    assert!(
        nearer_pixels > near_pixels * 2,
        "{nearer_pixels} pixels at 2 m, {near_pixels} at 5 m"
    );
}

#[test]
fn visibility_distance_and_destroy_hide_labels() {
    let mut harness = harness();
    let base = harness.render(&eye()).1;
    apply(
        &mut harness,
        vec![create(
            1,
            label(
                [0.0, 0.6, -4.0],
                text("Hidden"),
                BillboardLayer::AlwaysOnTop,
            ),
        )],
    );
    let shown = harness.render(&eye()).1;
    assert!(changed(&base, &shown, whole()) > 100);
    for patch in [
        BillboardPatch {
            visible: Some(false),
            ..BillboardPatch::default()
        },
        BillboardPatch {
            visible: Some(true),
            max_distance: Some(3.0),
            ..BillboardPatch::default()
        },
    ] {
        apply(
            &mut harness,
            vec![BillboardProjectionOp::Update {
                handle: BillboardHandle::new(1),
                patch,
            }],
        );
        assert_eq!(harness.render(&eye()).1, base);
    }
    apply(
        &mut harness,
        vec![BillboardProjectionOp::Update {
            handle: BillboardHandle::new(1),
            patch: BillboardPatch {
                max_distance: Some(50.0),
                ..BillboardPatch::default()
            },
        }],
    );
    assert_eq!(harness.render(&eye()).1, shown);
    apply(
        &mut harness,
        vec![BillboardProjectionOp::Destroy {
            handle: BillboardHandle::new(1),
        }],
    );
    assert_eq!(harness.render(&eye()).1, base);
}

#[test]
fn entity_anchors_follow_their_entity() {
    let mut harness = harness();
    let base = harness.render(&eye()).1;
    let position = std::cell::Cell::new([-1.3_f32, 0.6, -4.0]);
    let entities = |entity: u64| (entity == 7).then(|| position.get());
    let descriptor = BillboardDescriptor {
        anchor: BillboardAnchor::EntityAttached {
            entity: 7,
            offset: [0.0, 0.2, 0.0],
        },
        ..label([0.0; 3], text("Follow"), BillboardLayer::AlwaysOnTop)
    };
    let issues = harness.renderer.apply_presentation(
        &frame(vec![create(1, descriptor)]),
        &harness.resources,
        &entities,
    );
    assert!(issues.is_empty(), "{issues:?}");
    let left = harness.render(&eye()).1;
    let half = LABEL_WIDTH / 2;
    assert!(changed(&base, &left, [0, 0, half, LABEL_HEIGHT]) > 100);
    assert_eq!(
        changed(&base, &left, [half, 0, LABEL_WIDTH, LABEL_HEIGHT]),
        0
    );
    position.set([1.3, 0.6, -4.0]);
    harness.renderer.advance_effects(0.0, &entities);
    let right = harness.render(&eye()).1;
    assert_eq!(changed(&base, &right, [0, 0, half, LABEL_HEIGHT]), 0);
    assert!(changed(&base, &right, [half, 0, LABEL_WIDTH, LABEL_HEIGHT]) > 100);
    // An entity the Engine no longer knows hides its label.
    harness.renderer.advance_effects(0.0, NO_ENTITIES);
    assert_eq!(harness.render(&eye()).1, base);
}

#[test]
fn asset_fonts_load_from_resources() {
    let mut harness = harness();
    let base = harness.render(&eye()).1;
    harness.resources.insert(
        "font/fixture",
        include_bytes!("../../../../fixtures/render/assets/noto-sans/NotoSans-Regular.woff2")
            .to_vec(),
    );
    let descriptor = BillboardDescriptor {
        font: BillboardFontRef::Asset {
            asset: "font/fixture".to_owned(),
            identity: "sha256:fixture".to_owned(),
            family: "Fixture".to_owned(),
        },
        ..label(
            [0.0, 0.6, -4.0],
            text("Asset font"),
            BillboardLayer::AlwaysOnTop,
        )
    };
    let issues = apply(&mut harness, vec![create(1, descriptor)]);
    assert!(issues.is_empty(), "{issues:?}");
    assert!(changed(&base, &harness.render(&eye()).1, whole()) > 100);
}

#[test]
fn a_label_whose_font_fails_to_load_is_realized_by_a_later_update() {
    let mut harness = harness();
    let base = harness.render(&eye()).1;
    let missing_font = BillboardDescriptor {
        font: BillboardFontRef::Asset {
            asset: "font/missing".to_owned(),
            identity: "sha256:missing".to_owned(),
            family: "Missing".to_owned(),
        },
        ..label([0.0, 0.6, -4.0], text("Later"), BillboardLayer::AlwaysOnTop)
    };
    let issues = apply(&mut harness, vec![create(1, missing_font)]);
    assert_eq!(issues.len(), 1);
    assert!(issues[0].starts_with("fontLoadFailed"), "{issues:?}");
    assert_eq!(harness.render(&eye()).1, base);
    let issues = apply(
        &mut harness,
        vec![BillboardProjectionOp::Update {
            handle: BillboardHandle::new(1),
            patch: BillboardPatch {
                font: Some(BillboardFontRef::System {
                    family: "sans-serif".to_owned(),
                }),
                ..BillboardPatch::default()
            },
        }],
    );
    assert!(issues.is_empty(), "{issues:?}");
    assert!(changed(&base, &harness.render(&eye()).1, whole()) > 100);
}

#[test]
fn a_content_patch_to_text_drops_the_structured_layout() {
    let mut harness = harness();
    let base = harness.render(&eye()).1;
    apply(
        &mut harness,
        vec![create(
            1,
            structured(
                [0.0, 0.6, -4.0],
                indicator(Vec::new()),
                policy(
                    BillboardEdgeBehavior::Clamp,
                    BillboardOverlapBehavior::Stack,
                ),
            ),
        )],
    );
    let issues = apply(
        &mut harness,
        vec![BillboardProjectionOp::Update {
            handle: BillboardHandle::new(1),
            patch: BillboardPatch {
                content: Some(text("Now text")),
                ..BillboardPatch::default()
            },
        }],
    );
    assert!(issues.is_empty(), "{issues:?}");
    assert!(changed(&base, &harness.render(&eye()).1, whole()) > 100);
}

/// Changed pixels' bounds (x0, y0, x1, y1) against `base`, in a `width` wide image.
fn changed_bounds(base: &[u8], frame: &[u8], width: u32, height: u32) -> [u32; 4] {
    let mut bounds = [u32::MAX, u32::MAX, 0, 0];
    for y in 0..height {
        for x in 0..width {
            let (a, b) = (pixel(base, width, x, y), pixel(frame, width, x, y));
            if a.iter().zip(b.iter()).any(|(a, b)| a.abs_diff(*b) > 24) {
                bounds = [
                    bounds[0].min(x),
                    bounds[1].min(y),
                    bounds[2].max(x + 1),
                    bounds[3].max(y + 1),
                ];
            }
        }
    }
    bounds
}

fn ratio_scene() -> Vec<BillboardProjectionOp> {
    let mut left = indicator(vec![meter(
        "health",
        0.65,
        BillboardMeterFillDirection::LeftToRight,
    )]);
    left.label = Some(localized("Guard"));
    vec![
        create(
            1,
            structured(
                [-1.3, 0.6, -4.0],
                left,
                policy(
                    BillboardEdgeBehavior::Clamp,
                    BillboardOverlapBehavior::Stack,
                ),
            ),
        ),
        create(
            2,
            label(
                [1.3, 0.6, -3.6],
                text("Crate A-7"),
                BillboardLayer::AlwaysOnTop,
            ),
        ),
    ]
}

/// A device pixel ratio of 2 (#8853): the same scene in a target twice the
/// size draws every label at twice the target pixels, rasterized at the ratio
/// rather than magnified, so it keeps its CSS size on the denser output.
#[test]
fn labels_keep_their_css_size_at_device_pixel_ratio_two() {
    let render = |ratio: u32, before_labels: bool| {
        let mut harness = harness();
        harness.target =
            OffscreenTarget::new(&harness.gpu, LABEL_WIDTH * ratio, LABEL_HEIGHT * ratio, 4);
        if before_labels {
            harness.renderer.set_pixel_ratio(ratio as f32);
        }
        let base = harness.render(&eye()).1;
        let issues = apply(&mut harness, ratio_scene());
        assert!(issues.is_empty(), "{issues:?}");
        if !before_labels {
            // Labels created at ratio 1 rasterize again at the new ratio.
            harness.renderer.set_pixel_ratio(ratio as f32);
        }
        (base, harness.render(&eye()).1)
    };
    let (base, one) = render(1, true);
    let (base_two, two) = render(2, true);
    let one_bounds = changed_bounds(&base, &one, LABEL_WIDTH, LABEL_HEIGHT);
    let two_bounds = changed_bounds(&base_two, &two, LABEL_WIDTH * 2, LABEL_HEIGHT * 2);
    for (single, double) in one_bounds.iter().zip(two_bounds) {
        assert!(
            (double as i64 - 2 * *single as i64).abs() <= 3,
            "ratio 2 bounds {two_bounds:?} are not twice ratio 1 bounds {one_bounds:?}"
        );
    }
    assert_screenshot_within(
        "labels-ratio-2",
        LABEL_WIDTH * 2,
        LABEL_HEIGHT * 2,
        &two,
        DIFFERING_PIXEL_FRACTION,
    );
    let (_, raised) = render(2, false);
    assert_eq!(
        raised, two,
        "raising the ratio after creation must rasterize again"
    );
}

/// How labels and an overlay line drew under a temporal stage against the
/// current frame alone: the label pixels in the current frame, those that
/// stayed near the label colour, those of the label colour away from any
/// label, the mean levels off in and around them, and the line's pixels
/// and those that stayed readable.
struct LabelsDrawn {
    labelled: usize,
    kept: usize,
    trail: usize,
    error: f64,
    line: usize,
    line_kept: usize,
}

/// Three labels in all three layers, a viewmodel in front and an overlay
/// line, under `antialiasing` (its stage at default render scale), seen from
/// a camera strafing right 6 cm a frame for 16 frames and then holding for
/// `held` more: how the last frame's labels drew against the current frame
/// alone, how far the last two frames' labels differ (flicker), and the
/// stage that drew.
fn labels_under(
    antialiasing: Antialiasing,
    held: u32,
) -> (LabelsDrawn, f64, Option<render_wgpu::UpscaleMethod>) {
    let mut harness = harness();
    let magenta = |layer, position, words| BillboardDescriptor {
        background: [1.0, 0.0, 1.0, 1.0],
        ..label(position, text(words), layer)
    };
    let issues = apply(
        &mut harness,
        vec![
            create(
                1,
                magenta(BillboardLayer::DepthTested, [-1.3, 0.7, -4.0], "Tested"),
            ),
            create(
                2,
                magenta(BillboardLayer::Occluded, [1.3, 0.7, -3.6], "Kept"),
            ),
            create(
                3,
                magenta(BillboardLayer::AlwaysOnTop, [0.0, 1.3, -5.2], "On top"),
            ),
        ],
    );
    assert!(issues.is_empty(), "{issues:?}");
    harness.apply(vec![
        RenderDiff::CreateStaticMeshInstance {
            handle: RenderHandle::new(20),
            parent: None,
            instance: StaticMeshInstanceDescriptor {
                asset: "mesh/blue".to_owned(),
                transform: transform([0.35, -0.3, -1.0], 20.0, [0.2; 3]),
                visible: true,
                material_overrides: Vec::new(),
                metadata: RenderMetadata::default(),
                layer: RenderLayer::Viewmodel,
                shadow_casting: Default::default(),
            },
        },
        RenderDiff::SetOverlaySet {
            name: "guide".to_owned(),
            set: OverlaySetDescriptor {
                items: vec![OverlayItem {
                    shape: OverlayShape::Segment {
                        from: [-3.0, 2.2, -6.0],
                        to: [3.0, 2.6, -6.0],
                    },
                    space: OverlaySpace::World,
                    color: [0.0, 1.0, 1.0, 1.0],
                    on_top: true,
                }],
                pairs: Vec::new(),
            },
        },
    ]);
    harness
        .renderer
        .set_overlay_shown(render_wgpu::OverlayShown {
            all_sets: true,
            ..Default::default()
        });
    let settings = |harness: &mut Harness, antialiasing| {
        harness.apply(vec![RenderDiff::Environment(
            EnvironmentOp::SetRendererSettings {
                settings: RendererSettingsDescriptor {
                    antialiasing,
                    ..RendererSettingsDescriptor::DEFAULT
                },
            },
        )]);
        let samples = harness.renderer.samples();
        harness.target = OffscreenTarget::new(&harness.gpu, LABEL_WIDTH, LABEL_HEIGHT, samples);
    };
    // Strafing right 6 cm a frame: the near labels cross the far world.
    // Overlay lines draw in a composition's primary views.
    let draw = |harness: &mut Harness, frame: u32| {
        let eye = named_camera("eye", [0.06 * f64::from(frame), 0.6, 1.0], 0.0, -6.0);
        let whole = viewport(0.0, 0.0, 1.0, 1.0);
        harness.renderer.set_view_composition(
            &composition(vec![eye], vec![primary_view("main", "eye", whole, 0)]),
            0.0,
        );
        harness.composition(0.0)
    };
    settings(&mut harness, antialiasing);
    let (mut stage, mut before, mut temporal) = (None, Vec::new(), Vec::new());
    for frame in 0..16 + held {
        let (stats, picture) = draw(&mut harness, frame.min(15));
        before = std::mem::replace(&mut temporal, picture);
        stage = stats.upscale;
    }
    settings(&mut harness, Antialiasing::Off);
    let current = draw(&mut harness, 15).1;
    let is_magenta = |rgba: &[u8], index: usize| {
        let pixel = &rgba[index * 4..index * 4 + 3];
        pixel[0] > 200 && pixel[1] < 60 && pixel[2] > 200
    };
    // The stage's reconstruction softens the text's edges a little.
    let is_pinkish = |rgba: &[u8], index: usize| {
        let pixel = &rgba[index * 4..index * 4 + 3];
        pixel[0] > 150 && pixel[1] < 110 && pixel[2] > 150
    };
    let is_cyan = |rgba: &[u8], index: usize| {
        let pixel = &rgba[index * 4..index * 4 + 3];
        pixel[0] < 90 && pixel[1] > 140 && pixel[2] > 140
    };
    let near = |rgba: &[u8], index: usize, test: &dyn Fn(&[u8], usize) -> bool| {
        let (x, y) = (
            (index as u32 % LABEL_WIDTH) as i32,
            (index as u32 / LABEL_WIDTH) as i32,
        );
        (-1..=1).any(|dy| {
            (-1..=1).any(|dx| {
                let (x, y) = (x + dx, y + dy);
                (0..LABEL_WIDTH as i32).contains(&x)
                    && (0..LABEL_HEIGHT as i32).contains(&y)
                    && test(rgba, (y as u32 * LABEL_WIDTH + x as u32) as usize)
            })
        })
    };
    let pixels = (LABEL_WIDTH * LABEL_HEIGHT) as usize;
    let labelled = (0..pixels).filter(|&i| is_magenta(&current, i)).count();
    // In and around the labels, the levels `picture` differs by from
    // `reference`'s: the stage's history blended in would show here.
    let off = |reference: &[u8], picture: &[u8]| {
        (0..pixels)
            .filter(|&i| near(&current, i, &is_magenta))
            .map(|i| {
                (0..3)
                    .map(|c| f64::from(reference[i * 4 + c].abs_diff(picture[i * 4 + c])))
                    .sum::<f64>()
                    / 3.0
            })
            .sum::<f64>()
            / labelled as f64
    };
    let drawn = LabelsDrawn {
        labelled,
        kept: (0..pixels)
            .filter(|&i| is_magenta(&current, i) && is_pinkish(&temporal, i))
            .count(),
        trail: (0..pixels)
            .filter(|&i| is_magenta(&temporal, i) && !near(&current, i, &is_magenta))
            .count(),
        error: off(&current, &temporal),
        line: (0..pixels).filter(|&i| is_cyan(&current, i)).count(),
        line_kept: (0..pixels)
            .filter(|&i| is_cyan(&current, i) && near(&temporal, i, &is_cyan))
            .count(),
    };
    (drawn, off(&before, &temporal), stage)
}

/// Under a temporal stage, a camera moving past labels in all three layers,
/// with a viewmodel in front, draws each label as the current frame alone
/// would: labels mark the reactive mask, so the stage keeps none of their
/// history and they leave no trail over the world moving behind them. Held
/// still after, they keep their colour and do not flicker. Overlay lines
/// stay as readable. Under TAAU, and under DLSS where it draws, which takes
/// the mask as its bias toward the current colour.
#[test]
#[ignore = "hardware-only temporal visual test; run with WGPU_ADAPTER_NAME=<adapter> cargo test -p render-wgpu --test labels -- --ignored"]
fn labels_and_overlay_lines_leave_no_trail_under_a_temporal_stage() {
    require_hardware_adapter(&gpu(), "temporal label and overlay-line history");
    for antialiasing in [Antialiasing::Temporal, Antialiasing::Dlss] {
        let (moving, _, stage) = labels_under(antialiasing, 0);
        if antialiasing == Antialiasing::Dlss && stage != Some(render_wgpu::UpscaleMethod::Dlss) {
            continue;
        }
        let (still, flicker, _) = labels_under(antialiasing, 8);
        eprintln!(
            "{antialiasing:?}: moving {:.1} levels off, held {:.1} off and {flicker:.2} frame to frame",
            moving.error, still.error
        );
        for (camera, drawn) in [("moving", &moving), ("held", &still)] {
            let LabelsDrawn {
                labelled,
                kept,
                trail,
                error,
                line,
                line_kept,
            } = *drawn;
            assert!(labelled > 600, "the three labels draw: {labelled}");
            assert!(
                kept * 100 >= labelled * 97,
                "{antialiasing:?}, {camera}: the labels draw as the current frame does: {kept} of {labelled}"
            );
            assert!(
                trail * 100 <= labelled,
                "{antialiasing:?}, {camera}: no trail: {trail} of {labelled}"
            );
            assert!(
                error < 10.0,
                "{antialiasing:?}, {camera}: the labels hold their colour: {error:.1} levels off"
            );
            assert!(line > 100, "the line draws: {line}");
            assert!(
                line_kept * 100 >= line * 90,
                "{antialiasing:?}, {camera}: the line stays readable: {line_kept} of {line}"
            );
        }
        assert!(
            flicker < 1.0,
            "{antialiasing:?}: held labels do not flicker: {flicker:.2} levels frame to frame"
        );
    }
}

/// An inspection capture draws its labels into its own target, apart from
/// the primary frame: they never mark the primary frame's motion target,
/// whose size need not match (R10271-1).
#[test]
fn an_inspection_capture_leaves_the_primary_motion_target_alone() {
    let mut harness = harness();
    let issues = apply(
        &mut harness,
        vec![create(
            91,
            label(
                [0.0, 0.9, -3.5],
                text("Capture"),
                BillboardLayer::AlwaysOnTop,
            ),
        )],
    );
    assert!(issues.is_empty(), "{issues:?}");
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetRendererSettings {
            settings: RendererSettingsDescriptor {
                antialiasing: Antialiasing::Temporal,
                ..RendererSettingsDescriptor::DEFAULT
            },
        },
    )]);
    // The motion view draws the same single-sample motion target where a
    // software adapter refuses the temporal stage.
    harness
        .renderer
        .set_overlay_shown(render_wgpu::OverlayShown {
            motion: true,
            ..Default::default()
        });
    harness.target = OffscreenTarget::new(
        &harness.gpu,
        LABEL_WIDTH,
        LABEL_HEIGHT,
        harness.renderer.samples(),
    );
    harness.renderer.render_offscreen(&eye(), &harness.target);
    let camera = eye();
    harness
        .renderer
        .set_inspection_views(vec![render_wgpu::InspectionView {
            id: "capture".to_owned(),
            pose: camera.pose,
            projection: camera.projection,
            anchor: None,
            focus: [0.0, 0.9, -3.5],
        }]);
    for (width, height) in [
        (LABEL_WIDTH / 2, LABEL_HEIGHT / 2),
        (LABEL_WIDTH, LABEL_HEIGHT),
    ] {
        let target = OffscreenTarget::new(&harness.gpu, width, height, 1);
        harness
            .renderer
            .render_inspection_view(&target, "capture", 0.0, false)
            .expect("the capture draws");
        let pixels = target.read_rgba(&harness.gpu);
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[..3] == [255, 255, 255]
                    || pixel[0] > 200 && pixel[1] > 200 && pixel[2] > 200),
            "the label shows in the {width}x{height} capture"
        );
    }
}

/// An anchored inspection view draws into the output frame's picture, so
/// under a temporal stage its labels mark the reactive mask as the primary
/// views' do: with the primary camera turning under the view's rect, they
/// draw as the current frame alone would (R10271-2).
#[test]
#[ignore = "hardware-only temporal visual test; run with WGPU_ADAPTER_NAME=<adapter> cargo test -p render-wgpu --test labels -- --ignored"]
fn an_anchored_inspection_views_labels_hold_under_a_temporal_stage() {
    let mut harness = harness();
    require_hardware_adapter(&harness.gpu, "anchored inspection-view label history");
    let magenta = |layer, position, words| BillboardDescriptor {
        background: [1.0, 0.0, 1.0, 1.0],
        ..label(position, text(words), layer)
    };
    let issues = apply(
        &mut harness,
        vec![
            create(
                1,
                magenta(BillboardLayer::DepthTested, [-1.3, 0.7, -4.0], "Tested"),
            ),
            create(
                2,
                magenta(BillboardLayer::AlwaysOnTop, [0.0, 1.3, -5.2], "On top"),
            ),
        ],
    );
    assert!(issues.is_empty(), "{issues:?}");
    // The view, still, over the upper right quarter of the output.
    let inset = eye();
    harness
        .renderer
        .set_inspection_views(vec![render_wgpu::InspectionView {
            id: "inset".to_owned(),
            pose: inset.pose,
            projection: inset.projection,
            anchor: Some("inset".to_owned()),
            focus: [0.0, 0.9, -4.0],
        }]);
    harness.renderer.set_viewport_anchors(
        [("inset".to_owned(), viewport(0.5, 0.5, 0.5, 0.5))]
            .into_iter()
            .collect(),
    );
    let settings = |harness: &mut Harness, antialiasing| {
        harness.apply(vec![RenderDiff::Environment(
            EnvironmentOp::SetRendererSettings {
                settings: RendererSettingsDescriptor {
                    antialiasing,
                    ..RendererSettingsDescriptor::DEFAULT
                },
            },
        )]);
        let samples = harness.renderer.samples();
        harness.target = OffscreenTarget::new(&harness.gpu, LABEL_WIDTH, LABEL_HEIGHT, samples);
    };
    // The primary camera turns 2° a frame over the room behind it.
    let draw = |harness: &mut Harness, frame: u32| {
        let eye = named_camera("eye", [0.0, 0.6, -2.0], 2.0 * f64::from(frame), -6.0);
        let whole = viewport(0.0, 0.0, 1.0, 1.0);
        harness.renderer.set_view_composition(
            &composition(vec![eye], vec![primary_view("main", "eye", whole, 0)]),
            0.0,
        );
        harness.composition(0.0).1
    };
    settings(&mut harness, Antialiasing::Temporal);
    let mut temporal = Vec::new();
    for frame in 0..16 {
        temporal = draw(&mut harness, frame);
    }
    settings(&mut harness, Antialiasing::Off);
    let current = draw(&mut harness, 15);
    let inset_pixel = |index: usize| {
        let (x, y) = (index as u32 % LABEL_WIDTH, index as u32 / LABEL_WIDTH);
        x >= LABEL_WIDTH / 2 && y < LABEL_HEIGHT / 2
    };
    let is_magenta = |rgba: &[u8], index: usize| {
        let pixel = &rgba[index * 4..index * 4 + 3];
        pixel[0] > 200 && pixel[1] < 60 && pixel[2] > 200
    };
    let labelled: Vec<usize> = (0..(LABEL_WIDTH * LABEL_HEIGHT) as usize)
        .filter(|&i| inset_pixel(i) && is_magenta(&current, i))
        .collect();
    assert!(
        labelled.len() > 150,
        "the labels draw in the view: {}",
        labelled.len()
    );
    let error = labelled
        .iter()
        .map(|&i| {
            (0..3)
                .map(|c| f64::from(current[i * 4 + c].abs_diff(temporal[i * 4 + c])))
                .sum::<f64>()
                / 3.0
        })
        .sum::<f64>()
        / labelled.len() as f64;
    assert!(
        error < 6.0,
        "the view's labels hold their colour: {error:.1} levels off"
    );
}
