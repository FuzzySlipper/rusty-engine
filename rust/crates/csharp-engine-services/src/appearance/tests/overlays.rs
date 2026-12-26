use super::*;

#[test]
fn landmark_measures_read_back_as_the_renderer_reported_them() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    let read = |bridge: &mut RuntimeAppearanceBridge, set: &'static str| {
        let request = NativeLandmarkReadRequest {
            set: NativeUtf8Slice {
                bytes: set.as_ptr(),
                len: set.len(),
            },
        };
        let context = (bridge as *mut RuntimeAppearanceBridge).cast();
        let mut result = unsafe { std::mem::zeroed::<NativeLandmarkReadResult>() };
        let mut receipt = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        assert_eq!(
            unsafe { read_landmarks(context, &request, &mut result, &mut receipt) },
            ABI_OK
        );
        result
    };
    assert!(!read(&mut bridge, "grip").measured, "nothing reported yet");
    bridge.ingest_landmarks(
        42,
        vec![LandmarkSetReport {
            name: "grip".to_owned(),
            revision: 3,
            pairs: vec![
                LandmarkPairReport {
                    name: "trigger".to_owned(),
                    tolerance: 0.015,
                    aim: LandmarkAim::Line,
                    angle_tolerance: 65.0,
                    drawn: Some(LandmarkPairDrawn {
                        distance: 0.012,
                        angle: Some(30.0),
                        within: true,
                        from: [1.0, 2.0, 3.0],
                        to: [1.0, 2.0, 3.012],
                        offset: [0.0, -0.003, 0.012],
                    }),
                },
                LandmarkPairReport {
                    name: "butt".to_owned(),
                    tolerance: 0.03,
                    aim: LandmarkAim::None,
                    angle_tolerance: 0.0,
                    drawn: None,
                },
            ],
        }],
    );
    let result = read(&mut bridge, "grip");
    assert!(result.measured);
    assert_eq!((result.step, result.revision, result.pairs_len), (42, 3, 2));
    // SAFETY: the result borrows bridge storage until the next call.
    let pairs: Vec<NativeLandmarkMeasure> =
        unsafe { std::slice::from_raw_parts(result.pairs, result.pairs_len) }.to_vec();
    let name = |pair: &NativeLandmarkMeasure| {
        String::from_utf8(
            unsafe { std::slice::from_raw_parts(pair.name.bytes, pair.name.len) }.to_vec(),
        )
        .unwrap()
    };
    assert_eq!(name(&pairs[0]), "trigger");
    assert_eq!(name(&pairs[1]), "butt");
    let trigger = pairs[0];
    assert!(trigger.drawn && trigger.within && trigger.has_angle);
    assert_eq!((trigger.distance, trigger.angle), (0.012, 30.0));
    assert_eq!(trigger.aim, NativeLandmarkAim::Line);
    assert_eq!(
        (trigger.offset.y, trigger.offset.z, trigger.to.z),
        (-0.003, 0.012, 3.012)
    );
    assert!(!pairs[1].drawn && !pairs[1].within && !pairs[1].has_angle);
    assert!(!read(&mut bridge, "other").measured);
}

#[test]
fn an_overlay_set_reaches_the_call_as_one_set_overlay_op() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.begin_call();
    let text = |s: &'static str| NativeUtf8Slice {
        bytes: s.as_ptr(),
        len: s.len(),
    };
    let vec = |x, y, z| NativeVec3 { x, y, z };
    let item = |shape, space, text| NativeOverlayItem {
        shape,
        space,
        entity: 9,
        joint: 3,
        a: vec(1.0, 2.0, 3.0),
        b: vec(4.0, 5.0, 6.0),
        rotation: NativeQuat {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 1.0,
        },
        size: 0.5,
        lens: NativeVec4 {
            x: 60.0,
            y: 1.5,
            z: 0.1,
            w: 10.0,
        },
        color: NativeColor {
            r: 1.0,
            g: 0.0,
            b: 1.0,
            a: 1.0,
        },
        on_top: true,
        text,
    };
    let items = [
        item(
            NativeOverlayShape::Segment,
            NativeOverlaySpace::World,
            text(""),
        ),
        item(
            NativeOverlayShape::Label,
            NativeOverlaySpace::Joint,
            text("grip"),
        ),
        item(
            NativeOverlayShape::Frustum,
            NativeOverlaySpace::Model,
            text(""),
        ),
    ];
    let landmark = |kind| NativeLandmark {
        kind,
        space: NativeOverlaySpace::Model,
        entity: 9,
        joint: 1,
        joint_b: 2,
        joint_c: 3,
        joint_d: 4,
        point: NativeVec3 {
            x: 0.0,
            y: 0.5,
            z: 0.0,
        },
        rotation: NativeQuat {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 1.0,
        },
        axis: NativeVec3 {
            x: 1.0,
            y: 0.0,
            z: 0.0,
        },
        amount: 0.5,
        depth: 0.01,
        left: true,
    };
    let pairs = [NativeLandmarkPair {
        name: text("palm"),
        from: landmark(NativeLandmarkKind::Palm),
        to: landmark(NativeLandmarkKind::At),
        tolerance: 0.02,
        aim: NativeLandmarkAim::Line,
        angle_tolerance: 15.0,
    }];
    let request = NativeOverlaySetRequest {
        name: text("guide"),
        items: items.as_ptr(),
        items_len: items.len(),
        pairs: pairs.as_ptr(),
        pairs_len: pairs.len(),
    };
    let context = (&mut bridge as *mut RuntimeAppearanceBridge).cast();
    let mut receipt = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
    assert_eq!(
        unsafe { publish_overlay_set(context, &request, &mut receipt) },
        ABI_OK
    );
    let call = &bridge.call;
    let Some(RuntimeAppearanceCallOutput::Frame(frame)) = call.outputs.last() else {
        panic!("a frame output");
    };
    let [RenderDiff::SetOverlaySet { name, set }] = frame.ops.as_slice() else {
        panic!("one overlay op: {:?}", frame.ops);
    };
    assert_eq!(name, "guide");
    assert_eq!(
        set.items[0].shape,
        OverlayShape::Segment {
            from: [1.0, 2.0, 3.0],
            to: [4.0, 5.0, 6.0]
        }
    );
    assert_eq!(
        (&set.items[1].shape, set.items[1].space),
        (
            &OverlayShape::Label {
                at: [1.0, 2.0, 3.0],
                text: "grip".to_owned()
            },
            OverlaySpace::Joint {
                entity: 9,
                joint: 3
            }
        )
    );
    assert!(matches!(
        set.items[2].shape,
        OverlayShape::Frustum {
            fov_y_degrees: 60.0,
            far: 10.0,
            ..
        }
    ));
    assert!(set.items.iter().all(|item| item.on_top));
    assert_eq!(
        set.pairs,
        [LandmarkPair {
            name: "palm".to_owned(),
            from: Landmark::Palm {
                entity: 9,
                wrist: 1,
                index: 2,
                middle: 3,
                pinky: 4,
                along: 0.5,
                depth: 0.01,
                left: true,
            },
            to: Landmark::At {
                space: OverlaySpace::Model { entity: 9 },
                point: [0.0, 0.5, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                axis: [1.0, 0.0, 0.0],
            },
            tolerance: 0.02,
            aim: LandmarkAim::Line,
            angle_tolerance: 15.0,
        }]
    );
    bridge.end_call();
}

#[test]
fn showing_an_overlay_set_counts_up_and_carries_its_name() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    let context = (&mut bridge as *mut RuntimeAppearanceBridge).cast();
    let mut said = Vec::new();
    for shown in [true, false, false] {
        let name = b"ways";
        let request = NativeOverlaySetShowRequest {
            name: NativeUtf8Slice {
                bytes: name.as_ptr(),
                len: name.len(),
            },
            shown,
        };
        let mut receipt = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        assert_eq!(
            unsafe { show_overlay_set(context, &request, &mut receipt) },
            ABI_OK
        );
        let Some(RuntimeAppearanceCallOutput::Frame(frame)) = bridge.call.outputs.last() else {
            panic!("a frame output");
        };
        said.extend(frame.ops.clone());
    }
    let word = |shown, said| RenderDiff::ShowOverlaySet {
        name: "ways".to_owned(),
        shown,
        said,
    };
    assert_eq!(said, [word(true, 1), word(false, 2), word(false, 3)]);
}
