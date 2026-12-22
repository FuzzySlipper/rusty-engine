use super::*;

/// The clips `object`'s node plays as the open call starts, each with its
/// time and weight. `appearance` names the mesh it plays them on.
fn playing(
    bridge: &RuntimeAppearanceBridge,
    appearance: NativeAppearanceHandle,
    object: u64,
) -> Vec<ClipAction> {
    let call = &bridge.call;
    let mesh = call.state.animated_appearances[&appearance.value];
    let model = bridge.pose_model(mesh).expect("the mesh decodes");
    let Some(node) = call.state.projector.object_handle(object) else {
        return Vec::new();
    };
    call.state.poses.actions(node, &model, call.clock.0)
}

/// How far into its one clip the controller of `object` is.
fn clip_time(
    bridge: &RuntimeAppearanceBridge,
    appearance: NativeAppearanceHandle,
    object: u64,
) -> f32 {
    match playing(bridge, appearance, object)[..] {
        [(_, time, 1.0)] => time,
        ref other => panic!("not one clip: {other:?}"),
    }
}

#[test]
fn animation_controller_follows_its_target_when_the_target_is_recreated() {
    // #8737 review: a layer change recreates the object with a new
    // renderer handle, and the controller must follow it.
    let (mut bridge, appearance, _controller) = animated_controller_setup();
    let fact = appearance_fact(appearance);
    unsafe { bridge.stage_snapshot(&fact, 1) }.expect("controller target");
    bridge.end_call();

    bridge.begin_call();
    let old = bridge.call.state.projector.object_handle(7);
    let viewmodel = NativeAppearanceFact {
        layer: NativeRenderLayer::Viewmodel,
        ..fact
    };
    bridge
        .stage_changes(&[viewmodel], Some(&[]), &BTreeMap::new())
        .expect("a layer change keeps the controller");
    let new = bridge.call.state.projector.object_handle(7);
    assert_ne!(new, old);
    assert_eq!(clip_time(&bridge, appearance, 7), 0.0);
    bridge.end_call();

    // Recreating the parent recreates the animated child too.
    bridge.begin_call();
    let parent_appearance = bridge.create_primitive(primitive_request()).unwrap();
    let parent = NativeAppearanceFact {
        object_id: 3,
        appearance: parent_appearance,
        ..appearance_fact(parent_appearance)
    };
    let child = NativeAppearanceFact {
        has_parent_object: true,
        parent_object_id: 3,
        ..viewmodel
    };
    bridge
        .stage_changes(&[parent, child], Some(&[]), &BTreeMap::new())
        .expect("reparent under a new parent");
    bridge.end_call();
    bridge.begin_call();
    let before = bridge.call.state.projector.object_handle(7);
    let hidden_layer_parent = NativeAppearanceFact {
        layer: NativeRenderLayer::Viewmodel,
        ..parent
    };
    bridge
        .stage_changes(&[hidden_layer_parent], Some(&[]), &BTreeMap::new())
        .expect("recreating the parent keeps the child's controller");
    let after = bridge.call.state.projector.object_handle(7);
    assert_ne!(after, before);
    assert_eq!(clip_time(&bridge, appearance, 7), 0.0);
    bridge.end_call();
}

#[test]
fn a_controller_goes_on_from_its_clip_times_when_its_target_returns() {
    let (mut bridge, appearance, controller) = animated_controller_setup();
    let fact = appearance_fact(appearance);
    unsafe { bridge.stage_snapshot(&fact, 1) }.expect("controller target");
    for tick in 1..=3 {
        bridge
            .tick_animation(NativeAnimationTickRequest { controller, tick })
            .expect("tick");
    }
    let near = |time: f32, expected: f32| (time - expected).abs() < 1e-5;
    let before = clip_time(&bridge, appearance, 7);
    assert!(near(before, 0.048), "three ticks in: {before}");
    bridge.end_call();

    // It ticks while its target is away, and drives nothing.
    bridge.begin_call();
    unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.expect("the target may leave");
    bridge
        .tick_animation(NativeAnimationTickRequest {
            controller,
            tick: 4,
        })
        .expect("a controller without a target ticks");
    assert_eq!(playing(&bridge, appearance, 7), []);
    bridge.end_call();

    // The new node goes on from the old one's clip times, by the tick
    // between.
    bridge.begin_call();
    unsafe { bridge.stage_snapshot(&fact, 1) }.expect("the target returns");
    let after = clip_time(&bridge, appearance, 7);
    assert!(near(after, 0.064), "four ticks in: {after}");
    bridge.end_call();

    // A target that is away and back without a tick loses no time.
    bridge.begin_call();
    unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.expect("the target leaves");
    unsafe { bridge.stage_snapshot(&fact, 1) }.expect("and returns");
    assert_eq!(clip_time(&bridge, appearance, 7), after);
    bridge.end_call();
}

#[test]
fn a_controller_leaves_a_target_that_shows_another_appearance() {
    let (mut bridge, appearance, controller) = animated_controller_setup();
    let fact = appearance_fact(appearance);
    unsafe { bridge.stage_snapshot(&fact, 1) }.expect("controller target");
    bridge.end_call();

    // The object is recreated as a cube: the controller does not drive it.
    bridge.begin_call();
    let cube = bridge.create_primitive(primitive_request()).unwrap();
    let cube_fact = NativeAppearanceFact {
        appearance: cube,
        ..fact
    };
    unsafe { bridge.stage_snapshot(&cube_fact, 1) }.expect("the target may change");
    assert_eq!(playing(&bridge, appearance, 7), []);
    bridge
        .tick_animation(NativeAnimationTickRequest {
            controller,
            tick: 1,
        })
        .expect("tick");
    assert_eq!(playing(&bridge, appearance, 7), []);
    bridge.end_call();

    // Back to the instance's appearance, the controller drives it again.
    bridge.begin_call();
    unsafe { bridge.stage_snapshot(&fact, 1) }.expect("the target returns");
    assert!(clip_time(&bridge, appearance, 7) > 0.0);
    bridge.end_call();

    // Another appearance of the same mesh keeps the node, but it is not
    // the instance's appearance, so the controller leaves it too.
    bridge.begin_call();
    let resource = bridge.call.state.animated_appearances[&appearance.value];
    let other = bridge
        .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest {
            resource: NativeRenderResourceHandle { value: resource },
        })
        .unwrap();
    let node = bridge.call.state.projector.object_handle(7);
    let other_fact = NativeAppearanceFact {
        appearance: other,
        ..fact
    };
    unsafe { bridge.stage_snapshot(&other_fact, 1) }.expect("another appearance");
    assert_eq!(bridge.call.state.projector.object_handle(7), node);
    assert_eq!(playing(&bridge, appearance, 7), []);
    bridge.end_call();
}

#[test]
fn a_controller_may_be_destroyed_after_a_snapshot_in_the_same_call() {
    let driving = || {
        let (mut bridge, appearance, controller) = animated_controller_setup();
        let fact = appearance_fact(appearance);
        unsafe { bridge.stage_snapshot(&fact, 1) }.expect("controller target");
        bridge.end_call();
        (bridge, appearance, fact, controller)
    };

    // The snapshot keeps the target: destroying lets it go.
    let (mut bridge, appearance, fact, controller) = driving();
    bridge.begin_call();
    unsafe { bridge.stage_snapshot(&fact, 1) }.expect("snapshot");
    bridge
        .destroy_animation_controller(controller)
        .expect("destroy after a snapshot");
    assert_eq!(playing(&bridge, appearance, 7), []);
    bridge.end_call();

    let (mut bridge, _, _, controller) = driving();

    // The snapshot removes the target the controller drove.
    bridge.begin_call();
    unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.expect("removal");
    bridge
        .destroy_animation_controller(controller)
        .expect("destroy after the removal snapshot");
    assert!(bridge.call.state.animation_controllers.is_empty());
    bridge.end_call();
}

#[test]
fn two_controllers_each_drive_only_their_own_target() {
    let (mut bridge, appearance, first) = animated_controller_setup();
    let graph = NativeAnimationGraphHandle {
        value: bridge.call.state.animation_controllers[&first.value].graph,
    };
    let instance = bridge
        .create_animation_instance(NativeAnimationInstanceRequest {
            appearance,
            object_id: 8,
        })
        .expect("second instance");
    let second = bridge
        .create_animation_controller(NativeAnimationControllerCreateRequest {
            graph,
            instance,
            tick_duration_millis: 16,
        })
        .expect("second controller");
    let facts = [
        appearance_fact(appearance),
        NativeAppearanceFact {
            object_id: 8,
            ..appearance_fact(appearance)
        },
    ];
    unsafe { bridge.stage_snapshot(facts.as_ptr(), 2) }.expect("both targets");
    let times = |bridge: &RuntimeAppearanceBridge| {
        [7, 8].map(|object| {
            playing(bridge, appearance, object)
                .iter()
                .map(|(_, time, _)| *time)
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(times(&bridge), [vec![0.0], vec![0.0]]);
    bridge.end_call();

    // The first controller's updates reach only its target.
    bridge.begin_call();
    for tick in 1..=3 {
        bridge
            .tick_animation(NativeAnimationTickRequest {
                controller: first,
                tick,
            })
            .expect("tick");
    }
    let [moved, still] = times(&bridge);
    bridge.end_call();
    assert!(moved.len() == 1 && moved[0] > 0.0);
    assert_eq!(still, [0.0]);

    // The first target leaves and returns beside the second, which its
    // own controller drives throughout.
    bridge.begin_call();
    unsafe { bridge.stage_snapshot(&facts[1], 1) }.expect("first target leaves");
    assert_eq!(times(&bridge), [vec![], vec![0.0]]);
    bridge.end_call();
    bridge.begin_call();
    unsafe { bridge.stage_snapshot(facts.as_ptr(), 2) }.expect("first target returns");
    assert_eq!(times(&bridge), [moved, vec![0.0]]);
    bridge.end_call();

    // Destroying the first leaves the second playing.
    bridge.begin_call();
    bridge.destroy_animation_controller(first).expect("destroy");
    bridge
        .tick_animation(NativeAnimationTickRequest {
            controller: second,
            tick: 1,
        })
        .expect("the second still ticks");
    let [gone, playing] = times(&bridge);
    bridge.end_call();
    assert!(gone.is_empty());
    assert!(playing.len() == 1 && playing[0] > 0.0);
}
