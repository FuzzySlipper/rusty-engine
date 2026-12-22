use super::*;
use crate::appearance::animation_instances::animation_realization_receipt;

#[test]
fn direct_playback_starts_once_per_command() {
    const CHARACTER_GLB: &[u8] = include_bytes!(
        "../../../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
    );
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "character.glb".to_owned(),
        crate::ContentBytes::from(CHARACTER_GLB),
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        content_resources,
    );
    let resource_path = b"character.glb";
    let clip = b"idle";

    bridge.begin_call();
    let resource = bridge
        .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
            path: NativeUtf8Slice {
                bytes: resource_path.as_ptr(),
                len: resource_path.len(),
            },
            deferred: false,
        })
        .expect("admitted animated GLB");
    let appearance = bridge
        .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
        .expect("animated appearance");
    let instance = bridge
        .create_animation_instance(NativeAnimationInstanceRequest {
            appearance,
            object_id: 7,
        })
        .expect("retained animation instance");
    bridge
        .set_animation_playback(&NativeAnimationPlaybackRequest {
            instance,
            kind: NativeAnimationPlaybackKind::Play,
            clip: NativeUtf8Slice {
                bytes: clip.as_ptr(),
                len: clip.len(),
            },
            loop_mode: NativeAnimationLoopMode::Repeat,
            speed: 1.0,
            weight: 1.0,
            restart: true,
            fade_seconds: 0.0,
            has_fade: false,
            normalized_time: 0.0,
        })
        .expect("one-shot stop command");
    let fact = appearance_fact(appearance);
    unsafe { bridge.stage_snapshot(&fact, 1) }.expect("appearance snapshot");
    assert_eq!(started(&bridge, 7), Some(0.0));
    bridge.end_call();

    bridge.set_presentation_clock(1.0, 0.0);
    bridge.begin_call();
    unsafe { bridge.stage_snapshot(&fact, 1) }.expect("unchanged appearance snapshot");
    assert_eq!(started(&bridge, 7), Some(0.0), "it plays on");
    bridge
        .destroy_animation_instance(instance)
        .expect("teardown after an unchanged snapshot");
    assert_eq!(started(&bridge, 7), None);
    bridge.settle_call();
    bridge.warn_missing_references();
    bridge.begin_call();
    let replacement = bridge
        .create_animation_instance(NativeAnimationInstanceRequest {
            appearance,
            object_id: fact.object_id,
        })
        .unwrap();
    unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
    unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.unwrap();
    bridge
        .destroy_animation_instance(replacement)
        .expect("teardown after removal snapshot");
}

/// Direct playback starts again on every new renderer object of its
/// instance, including one recreated because an ancestor was, and to
/// nothing else.
#[test]
fn direct_playback_follows_a_recreated_descendant_only() {
    const CHARACTER_GLB: &[u8] = include_bytes!(
        "../../../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
    );
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "character.glb".to_owned(),
        crate::ContentBytes::from(CHARACTER_GLB),
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        content_resources,
    );
    let resource_path = b"character.glb";
    let clip = b"idle";
    bridge.begin_call();
    let resource = bridge
        .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
            path: NativeUtf8Slice {
                bytes: resource_path.as_ptr(),
                len: resource_path.len(),
            },
            deferred: false,
        })
        .expect("admitted animated GLB");
    let animated = bridge
        .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
        .expect("animated appearance");
    let primitive = bridge.create_primitive(primitive_request()).unwrap();
    let instance = bridge
        .create_animation_instance(NativeAnimationInstanceRequest {
            appearance: animated,
            object_id: 7,
        })
        .expect("retained animation instance");
    bridge
        .set_animation_playback(&NativeAnimationPlaybackRequest {
            instance,
            kind: NativeAnimationPlaybackKind::Play,
            clip: NativeUtf8Slice {
                bytes: clip.as_ptr(),
                len: clip.len(),
            },
            loop_mode: NativeAnimationLoopMode::Repeat,
            speed: 1.0,
            weight: 1.0,
            restart: true,
            fade_seconds: 0.0,
            has_fade: false,
            normalized_time: 0.0,
        })
        .expect("a command waiting for its object");
    let parent = NativeAppearanceFact {
        object_id: 3,
        ..appearance_fact(primitive)
    };
    let child = NativeAppearanceFact {
        has_parent_object: true,
        parent_object_id: 3,
        ..appearance_fact(animated)
    };
    let unrelated = NativeAppearanceFact {
        object_id: 9,
        ..appearance_fact(primitive)
    };
    let none = BTreeMap::new();
    // When the child's playback started, after a call at `now`.
    let after = |bridge: &mut RuntimeAppearanceBridge, facts: &[NativeAppearanceFact], now: f64| {
        bridge.stage_changes(facts, Some(&[]), &none).unwrap();
        let started = started(bridge, 7);
        bridge.end_call();
        bridge.set_presentation_clock(now + 1.0, 0.0);
        bridge.begin_call();
        started
    };
    assert_eq!(after(&mut bridge, &[parent, child], 0.0), Some(0.0));
    assert_eq!(after(&mut bridge, &[unrelated], 1.0), Some(0.0));
    // The parent stops casting shadows: it and its child are recreated.
    let recast = NativeAppearanceFact {
        shadow_casting: NativeShadowCasting::None,
        ..parent
    };
    assert_eq!(after(&mut bridge, &[recast], 2.0), Some(2.0));
    assert_eq!(after(&mut bridge, &[recast], 3.0), Some(2.0));
}

#[test]
fn animated_external_image_closure_is_packed_before_direct_playback() {
    const CHARACTER_GLB: &[u8] = include_bytes!(
        "../../../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
    );
    let external = external_image_glb(CHARACTER_GLB, "Textures/character.png");
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "actors/character.glb".to_owned(),
        crate::ContentBytes::from(external.as_slice()),
    );
    content_resources.insert(
        "actors/Textures/character.png".to_owned(),
        crate::ContentBytes::from(RGBA_PNG),
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        content_resources,
    );
    let resource_path = b"actors/character.glb";
    let clip = b"idle";

    bridge.begin_call();
    let resource = bridge
        .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
            path: NativeUtf8Slice {
                bytes: resource_path.as_ptr(),
                len: resource_path.len(),
            },
            deferred: false,
        })
        .expect("external image closure is admitted");
    let packed = bridge.call.state.render_resources.first().unwrap();
    assert!(asset_import::ParsedGlb::parse(packed.bytes())
        .unwrap()
        .relative_resource_uris(asset_import::ResourceUris::AsWritten)
        .unwrap()
        .is_empty());
    assert_ne!(packed.bytes(), external.as_slice());
    let appearance = bridge
        .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
        .expect("animated appearance");
    let instance = bridge
        .create_animation_instance(NativeAnimationInstanceRequest {
            appearance,
            object_id: 77,
        })
        .expect("animation instance");
    bridge
        .set_animation_playback(&NativeAnimationPlaybackRequest {
            instance,
            kind: NativeAnimationPlaybackKind::Play,
            clip: NativeUtf8Slice {
                bytes: clip.as_ptr(),
                len: clip.len(),
            },
            loop_mode: NativeAnimationLoopMode::Repeat,
            speed: 1.0,
            weight: 1.0,
            restart: true,
            fade_seconds: 0.0,
            has_fade: false,
            normalized_time: 0.0,
        })
        .expect("embedded clip playback");
}

#[test]
fn a_completion_names_its_object_and_as_much_of_its_clip_as_fits() {
    let completed = |clip: &str| {
        animation_realization_receipt(
            2,
            &AnimationRealizationFact::NaturalCompletion {
                object_id: 42,
                generation: 3,
                clip: clip.into(),
            },
        )
    };
    let walk = completed("walk");
    assert_eq!((walk.object_id, walk.generation), (42, 3));
    assert_eq!(&walk.clip.bytes[..walk.clip.len as usize], b"walk");
    // A two-byte character straddles the 96th byte.
    let long = completed(&format!("{}é and more", "a".repeat(95)));
    assert_eq!(&long.clip.bytes[..long.clip.len as usize], &[b'a'; 95]);
}

#[test]
fn loading_bay_button_external_texture_reaches_direct_playback() {
    const BUTTON_GLB: &[u8] = include_bytes!(
        "../../../../../../fixtures/render/assets/kenney-factory-kit/button-floor-square.glb"
    );
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "loading-bay/button-floor-square.glb".to_owned(),
        crate::ContentBytes::from(BUTTON_GLB),
    );
    content_resources.insert(
        "loading-bay/Textures/colormap.png".to_owned(),
        crate::ContentBytes::from(RGBA_PNG),
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        content_resources,
    );
    let resource_path = b"loading-bay/button-floor-square.glb";
    let clip = b"toggle-on";

    bridge.begin_call();
    let resource = bridge
        .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
            path: NativeUtf8Slice {
                bytes: resource_path.as_ptr(),
                len: resource_path.len(),
            },
            deferred: false,
        })
        .expect("Loading Bay GLB closure is admitted");
    let appearance = bridge
        .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
        .expect("Loading Bay animated appearance");
    let instance = bridge
        .create_animation_instance(NativeAnimationInstanceRequest {
            appearance,
            object_id: 91,
        })
        .expect("Loading Bay animation instance");
    bridge
        .set_animation_playback(&NativeAnimationPlaybackRequest {
            instance,
            kind: NativeAnimationPlaybackKind::Play,
            clip: NativeUtf8Slice {
                bytes: clip.as_ptr(),
                len: clip.len(),
            },
            loop_mode: NativeAnimationLoopMode::Repeat,
            speed: 1.0,
            weight: 1.0,
            restart: true,
            fade_seconds: 0.0,
            has_fade: false,
            normalized_time: 0.0,
        })
        .expect("Loading Bay embedded clip playback");
}

#[test]
fn animation_disposal_follows_the_users_each_handle_has() {
    let (mut bridge, appearance, controller) = animated_controller_setup();
    let (graph, instance, resource) = {
        let state = &bridge.call.state;
        let driving = &state.animation_controllers[&controller.value];
        (
            NativeAnimationGraphHandle {
                value: driving.graph,
            },
            NativeAnimationInstanceHandle {
                value: driving.instance,
            },
            state.animated_appearances[&appearance.value],
        )
    };
    let (transition_id, idle) = (b"settle", b"idle");
    let slice = |bytes: &[u8]| NativeUtf8Slice {
        bytes: bytes.as_ptr(),
        len: bytes.len(),
    };
    let transition = bridge
        .define_animation_transition(&NativeAnimationTransitionDefinitionRequest {
            graph,
            transition_id: slice(transition_id),
            from_state_id: slice(idle),
            to_state_id: slice(idle),
            priority: 0,
            duration_ticks: 1,
        })
        .expect("transition");
    let code = |error: CsharpEngineServicesError| error.code().to_owned();

    // The graph drives a controller; the appearance has an instance; both
    // hold the animated mesh, so clip packs no longer associate.
    assert!(bridge.call.state.render_resources.held(resource));
    // Each is released under its user, which keeps running on what it
    // holds: the controller on its own catalog copy, the instance until
    // its pose and playback calls next name the appearance.
    bridge.destroy_animation_graph(graph).unwrap();
    let state = &bridge.call.state;
    assert!(
        !state.animation_transitions.contains_key(&transition.value),
        "the graph's transitions go with it"
    );
    bridge.destroy_appearance(appearance).unwrap();
    bridge.destroy_animation_controller(controller).unwrap();
    bridge.destroy_animation_instance(instance).unwrap();
    let _ = code;
    let state = &bridge.call.state;
    assert!(state.appearance_animation_instances.is_empty());
    assert!(!state.render_resources.held(resource));
}
