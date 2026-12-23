use super::*;
use crate::appearance::lights::native_light_readout;

fn point_light_request(logical_id: u64, parent_object_id: Option<u64>) -> NativeLightRequest {
    NativeLightRequest {
        logical_id,
        has_parent_object: parent_object_id.is_some(),
        parent_object_id: parent_object_id.unwrap_or_default(),
        descriptor: NativeLightDescriptor {
            kind: NativeLightKind::Point,
            color: NativeVec3 {
                x: 0.4,
                y: 0.5,
                z: 0.6,
            },
            intensity: 2.0,
            enabled: true,
            position: NativeVec3 {
                x: 2.0,
                y: 3.0,
                z: 4.0,
            },
            direction: NativeVec3::default(),
            has_range: true,
            range: 12.0,
            decay: 2.0,
            outer_angle_radians: 0.0,
            penumbra: 0.0,
            shadow_intent: NativeLightShadowIntent::Requested,
            shadow_resolution: 0,
            shadow_priority: 0,
            shadow_soft: false,
            ground_color: Default::default(),
        },
    }
}

#[test]
fn lights_are_owned_readable_and_compose_with_the_retained_appearance_frame() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.begin_call();
    let appearance = bridge.create_primitive(primitive_request()).unwrap();
    let fact = appearance_fact(appearance);
    unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
    let light = bridge
        .create_light(point_light_request(91, Some(7)))
        .unwrap();
    let readout = bridge.read_light(light).unwrap();
    assert_eq!(readout.logical_id, 91);
    assert!(readout.has_parent_object);
    assert_eq!(readout.parent_object_id, 7);
    assert_eq!(readout.descriptor.kind, NativeLightKind::Point);
    bridge.settle_call();
    assert_eq!(bridge.call.state.projector.retained_objects(), 1);
    assert_eq!(bridge.call.state.projector.retained_lights(), 1);
    assert!(matches!(
        bridge.call.render_ops().as_slice(),
        [
            render_model::RenderDiff::Create { .. },
            render_model::RenderDiff::CreateLight { .. }
        ]
    ));
    bridge.warn_missing_references();

    bridge.begin_call();
    let mut replacement = point_light_request(91, Some(7));
    replacement.descriptor.intensity = 3.0;
    bridge
        .update_light(NativeLightUpdateRequest { light, replacement })
        .unwrap();
    bridge.settle_call();
    assert!(matches!(
        bridge.call.render_ops().as_slice(),
        [render_model::RenderDiff::UpdateLight { .. }]
    ));
    bridge.warn_missing_references();
}

#[test]
fn a_parented_light_shows_while_its_parent_is_in_the_published_scene() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.begin_call();
    let appearance = bridge.create_primitive(primitive_request()).unwrap();
    // Created before the publish that first shows its parent: it waits.
    let light = bridge
        .create_light(point_light_request(91, Some(7)))
        .expect("a light may name a parent that is not published yet");
    assert_eq!(bridge.read_light(light).unwrap().parent_object_id, 7);
    let unparented = bridge
        .create_light(point_light_request(92, None))
        .expect("an unparented light shows at once");
    let mut invalid = point_light_request(93, Some(7));
    invalid.descriptor.intensity = f32::NAN;
    assert_eq!(
        bridge.create_light(invalid).unwrap_err().code(),
        "CSHARP_LIGHT_DESCRIPTOR",
        "a waiting light is still validated when created"
    );
    let fact = appearance_fact(appearance);
    unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
    bridge.settle_call();
    assert_eq!(bridge.call.state.projector.retained_lights(), 2);
    assert!(bridge.call.state.pending_lights.is_empty());
    bridge.warn_missing_references();

    // A snapshot without the parent takes its light out of the scene; a
    // later one with it shows the light again.
    bridge.begin_call();
    unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }
        .expect("removing a parent does not need its lights disposed first");
    bridge.settle_call();
    assert_eq!(bridge.call.state.projector.retained_lights(), 1);
    assert!(bridge.call.state.pending_lights.contains(&light.value));
    bridge.warn_missing_references();
    bridge.begin_call();
    unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
    bridge.settle_call();
    assert_eq!(bridge.call.state.projector.retained_lights(), 2);
    bridge.warn_missing_references();

    // Disposing a waiting light needs no projection.
    bridge.begin_call();
    unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.unwrap();
    bridge.destroy_light(light).unwrap();
    bridge.destroy_light(unparented).unwrap();
    bridge.settle_call();
    assert_eq!(bridge.call.state.projector.retained_lights(), 0);
    assert!(bridge.call.state.lights.is_empty() && bridge.call.state.pending_lights.is_empty());
}

/// A new object left out for naming a released appearance takes its
/// children and lights with it instead of refusing the snapshot; the
/// light waits and shows once the parent names a live appearance.
#[test]
fn a_left_out_parent_keeps_its_children_and_lights_waiting() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.begin_call();
    let released = bridge.create_primitive(primitive_request()).unwrap();
    let live = bridge.create_primitive(primitive_request()).unwrap();
    bridge.destroy_appearance(released).unwrap();
    let light = bridge
        .create_light(point_light_request(91, Some(7)))
        .unwrap();
    let parent = appearance_fact(released);
    let mut child = appearance_fact(live);
    child.object_id = 8;
    child.has_parent_object = true;
    child.parent_object_id = 7;
    unsafe { bridge.stage_snapshot([parent, child].as_ptr(), 2) }
        .expect("a left-out parent does not refuse the snapshot");
    bridge.settle_call();
    assert_eq!(bridge.call.state.projector.retained_objects(), 0);
    assert_eq!(bridge.call.state.projector.retained_lights(), 0);
    assert!(bridge.call.state.pending_lights.contains(&light.value));
    bridge.warn_missing_references();

    bridge.begin_call();
    let shown = NativeAppearanceFact {
        appearance: live,
        ..parent
    };
    unsafe { bridge.stage_snapshot([shown, child].as_ptr(), 2) }.unwrap();
    bridge.settle_call();
    assert_eq!(bridge.call.state.projector.retained_objects(), 2);
    assert_eq!(bridge.call.state.projector.retained_lights(), 1);
    assert!(bridge.call.state.pending_lights.is_empty());
    bridge.warn_missing_references();
}

#[test]
fn parented_lights_follow_the_parent_they_name_now() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.begin_call();
    let appearance = bridge.create_primitive(primitive_request()).unwrap();
    let fact = |object_id| NativeAppearanceFact {
        object_id,
        ..appearance_fact(appearance)
    };
    let none = BTreeMap::new();
    let shown = |bridge: &RuntimeAppearanceBridge| {
        let state = &bridge.call.state;
        (
            state.projector.retained_lights(),
            state.pending_lights.iter().copied().collect::<Vec<_>>(),
        )
    };
    bridge
        .stage_changes(&[fact(7), fact(8)], Some(&[]), &none)
        .unwrap();
    let light = bridge
        .create_light(point_light_request(91, Some(7)))
        .unwrap();
    let disposed = bridge
        .create_light(point_light_request(92, Some(7)))
        .unwrap();
    bridge
        .update_light(NativeLightUpdateRequest {
            light,
            replacement: point_light_request(91, Some(8)),
        })
        .unwrap();
    bridge.destroy_light(disposed).unwrap();
    assert_eq!(shown(&bridge), (1, vec![]));
    // Its old parent goes, and with it no live light.
    bridge.stage_changes(&[], Some(&[7]), &none).unwrap();
    assert_eq!(shown(&bridge), (1, vec![]));
    bridge.stage_changes(&[], Some(&[8]), &none).unwrap();
    assert_eq!(shown(&bridge), (0, vec![light.value]));

    // Replaced under a new handle and parent, it waits for that parent.
    let replaced = bridge
        .replace_light(NativeLightUpdateRequest {
            light,
            replacement: point_light_request(91, Some(9)),
        })
        .unwrap();
    bridge.stage_changes(&[fact(8)], Some(&[]), &none).unwrap();
    assert_eq!(shown(&bridge), (0, vec![replaced.value]));
    bridge.stage_changes(&[fact(9)], Some(&[]), &none).unwrap();
    assert_eq!(shown(&bridge), (1, vec![]));
    // A whole snapshot without the parent takes it out again.
    bridge.stage_changes(&[fact(8)], None, &none).unwrap();
    assert_eq!(shown(&bridge), (0, vec![replaced.value]));
}

#[test]
fn a_directional_light_range_is_its_shadow_distance_and_reads_back() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.begin_call();
    let mut sun = point_light_request(93, None);
    sun.descriptor.kind = NativeLightKind::Directional;
    sun.descriptor.direction = NativeVec3 {
        x: -1.0,
        y: -2.0,
        z: 0.5,
    };
    sun.descriptor.range = 150.0;
    let light = bridge.create_light(sun).unwrap();
    let readout = bridge.read_light(light).unwrap();
    assert_eq!(readout.descriptor.kind, NativeLightKind::Directional);
    assert!(readout.descriptor.has_range);
    assert_eq!(readout.descriptor.range, 150.0);
    bridge.settle_call();
    assert!(bridge.call.render_ops().iter().any(|op| matches!(
        op,
        render_model::RenderDiff::CreateLight {
            light: LightDescriptor::Directional {
                range: Some(150.0),
                ..
            },
            ..
        }
    )));
}

#[test]
fn invalid_light_replacement_preserves_the_committed_owner_and_requested_facts() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.begin_call();
    let light = bridge.create_light(point_light_request(91, None)).unwrap();
    bridge.settle_call();
    bridge.warn_missing_references();

    bridge.begin_call();
    let mut invalid = point_light_request(92, None);
    invalid.descriptor.kind = NativeLightKind::Directional;
    invalid.descriptor.direction = NativeVec3::default();
    let error = bridge
        .replace_light(NativeLightUpdateRequest {
            light,
            replacement: invalid,
        })
        .unwrap_err();
    assert_eq!(error.code(), "CSHARP_LIGHT_DESCRIPTOR");

    let retained = bridge.read_light(light).unwrap();
    assert_eq!(retained.logical_id, 91);
    assert_eq!(retained.descriptor.kind, NativeLightKind::Point);
    bridge.destroy_light(light).unwrap();
    bridge.settle_call();
    assert!(matches!(
        bridge.call.render_ops().as_slice(),
        [render_model::RenderDiff::Destroy { .. }]
    ));
    bridge.warn_missing_references();

    bridge.begin_call();
    bridge.destroy_light(light).unwrap();
    bridge.settle_call();
    assert!(bridge.call.render_frames().is_empty());
}

#[test]
fn a_released_logical_light_id_is_free_for_another_light() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.begin_call();
    let code = |error: CsharpEngineServicesError| error.code().to_owned();
    let first = bridge.create_light(point_light_request(5, None)).unwrap();
    assert_eq!(
        code(
            bridge
                .create_light(point_light_request(5, None))
                .unwrap_err()
        ),
        "CSHARP_LIGHT_LOGICAL_ID"
    );
    // Replacing under a new id frees the old one.
    let replaced = bridge
        .replace_light(NativeLightUpdateRequest {
            light: first,
            replacement: point_light_request(6, None),
        })
        .unwrap();
    let other = bridge.create_light(point_light_request(5, None)).unwrap();
    // An update keeps its own id and may move to a free one.
    bridge
        .update_light(NativeLightUpdateRequest {
            light: replaced,
            replacement: point_light_request(6, None),
        })
        .unwrap();
    assert_eq!(
        code(
            bridge
                .update_light(NativeLightUpdateRequest {
                    light: replaced,
                    replacement: point_light_request(5, None),
                })
                .unwrap_err()
        ),
        "CSHARP_LIGHT_LOGICAL_ID"
    );
    bridge
        .update_light(NativeLightUpdateRequest {
            light: replaced,
            replacement: point_light_request(7, None),
        })
        .unwrap();
    bridge.create_light(point_light_request(6, None)).unwrap();
    // Destroying frees its id.
    bridge.destroy_light(other).unwrap();
    bridge.create_light(point_light_request(5, None)).unwrap();
}

fn native(kind: NativeLightKind) -> NativeLightDescriptor {
    NativeLightDescriptor {
        kind,
        color: NativeVec3 {
            x: 0.3,
            y: 0.5,
            z: 0.9,
        },
        intensity: 1.5,
        enabled: true,
        position: NativeVec3::default(),
        direction: NativeVec3 {
            x: 0.0,
            y: 1.0,
            z: 0.0,
        },
        has_range: true,
        range: 80.0,
        decay: 0.0,
        outer_angle_radians: 0.0,
        penumbra: 0.0,
        shadow_intent: NativeLightShadowIntent::Requested,
        shadow_resolution: 0,
        shadow_priority: 0,
        shadow_soft: false,
        ground_color: NativeVec3 {
            x: 0.4,
            y: 0.3,
            z: 0.2,
        },
    }
}

#[test]
fn a_hemisphere_light_round_trips_its_sky_and_ground_colours() {
    let light = native_light_descriptor(native(NativeLightKind::Hemisphere))
        .unwrap()
        .0;
    assert_eq!(
        light,
        LightDescriptor::Hemisphere {
            color: [0.3, 0.5, 0.9],
            ground_color: [0.4, 0.3, 0.2],
            intensity: 1.5,
            enabled: true,
        }
    );
    let readout = native_light_readout(&RuntimeLightFact {
        light_id: 7,
        parent_object_id: None,
        light,
    });
    assert_eq!(readout.descriptor.kind, NativeLightKind::Hemisphere);
    assert_eq!(readout.descriptor.ground_color.x, 0.4);
    assert_eq!(readout.descriptor.color.z, 0.9);
    assert!(
        !readout.descriptor.has_range,
        "a hemisphere light has no range"
    );
    assert_eq!(
        readout.descriptor.shadow_intent,
        NativeLightShadowIntent::Disabled,
        "it casts no shadow"
    );

    let mut bright_ground = native(NativeLightKind::Hemisphere);
    bright_ground.ground_color.x = 1.5;
    assert_eq!(
        native_light_descriptor(bright_ground).unwrap().1,
        None,
        "an HDR ground colour is a look"
    );
    let mut negative_ground = native(NativeLightKind::Hemisphere);
    negative_ground.ground_color.x = -0.5;
    assert!(
        native_light_descriptor(negative_ground)
            .unwrap()
            .1
            .is_some(),
        "a negative ground colour is drawn as given, with a warning"
    );
    let mut nan_ground = native(NativeLightKind::Hemisphere);
    nan_ground.ground_color.x = f32::NAN;
    assert!(
        native_light_descriptor(nan_ground).is_err(),
        "the ground colour is finite like the sky's"
    );
}

#[test]
fn an_ambient_light_range_is_its_sky_square_and_reads_back() {
    let mut following = native(NativeLightKind::Ambient);
    following.position.x = 300.0;
    let light = native_light_descriptor(following).unwrap().0;
    assert!(matches!(
        light,
        LightDescriptor::Ambient {
            range: Some(range),
            shadow_intent: LightShadowIntent::Requested,
            ..
        } if range == 80.0
    ));
    let readout = native_light_readout(&RuntimeLightFact {
        light_id: 8,
        parent_object_id: None,
        light,
    });
    assert!(readout.descriptor.has_range);
    assert_eq!(readout.descriptor.range, 80.0);
    assert_eq!(readout.descriptor.position.x, 300.0);

    let mut unranged = native(NativeLightKind::Ambient);
    unranged.has_range = false;
    let light = native_light_descriptor(unranged).unwrap().0;
    assert!(matches!(
        light,
        LightDescriptor::Ambient { range: None, .. }
    ));
}
