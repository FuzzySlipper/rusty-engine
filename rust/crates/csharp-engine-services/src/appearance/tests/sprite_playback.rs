use super::*;
use crate::appearance::sprite_playback::sprite_playback_state_after_selection;

fn sprite_appearance_fact(appearance: NativeAppearanceHandle) -> NativeAppearanceFact {
    NativeAppearanceFact {
        object_id: 71,
        has_parent_object: false,
        parent_object_id: 0,
        transform: NativeTransform {
            translation: NativeVec3::default(),
            rotation: NativeQuat {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 1.0,
            },
            scale: NativeVec3 {
                x: 1.0,
                y: 1.0,
                z: 1.0,
            },
        },
        appearance,
        visible: true,
        layer: NativeRenderLayer::Scene,
        shadow_casting: Default::default(),
    }
}

#[test]
fn sprite_playback_advances_repeated_frames_once_and_controls_lifetime() {
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "atlas.png".to_owned(),
        crate::ContentBytes::from(tests::RGBA_PNG),
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        content_resources,
    );
    let atlas_frames = [
        NativeSpriteAtlasFrame {
            frame_id: 7,
            uv_min: NativeVec2::default(),
            uv_max: NativeVec2 { x: 0.5, y: 1.0 },
            has_size: false,
            size: NativeVec2::default(),
        },
        NativeSpriteAtlasFrame {
            frame_id: 9,
            uv_min: NativeVec2 { x: 0.5, y: 0.0 },
            uv_max: NativeVec2 { x: 1.0, y: 1.0 },
            has_size: false,
            size: NativeVec2::default(),
        },
    ];
    bridge.begin_call();
    let texture = bridge
        .open_resource(&tests::resource_request("atlas.png"))
        .expect("atlas texture")
        .handle;
    let atlas = unsafe {
        bridge
            .create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
                texture,
                frames: atlas_frames.as_ptr(),
                frames_len: atlas_frames.len(),
            })
            .expect("atlas")
    };
    let appearance = bridge
        .create_sprite_from_atlas(atlas_sprite_request(atlas, 7))
        .expect("sprite");
    let frames = [
        NativeSpritePlaybackFrame {
            frame_id: 7,
            duration_seconds: 0.25,
        },
        NativeSpritePlaybackFrame {
            frame_id: 7,
            duration_seconds: 0.25,
        },
        NativeSpritePlaybackFrame {
            frame_id: 9,
            duration_seconds: 0.25,
        },
    ];
    let markers = [
        NativeSpritePlaybackMarker {
            marker_id: 11,
            frame_index: 1,
        },
        NativeSpritePlaybackMarker {
            marker_id: 12,
            frame_index: 2,
        },
    ];
    let playback = unsafe {
        bridge
            .create_sprite_playback(&NativeSpritePlaybackCreateRequest {
                appearance,
                atlas,
                frames: frames.as_ptr(),
                frames_len: frames.len(),
                markers: markers.as_ptr(),
                markers_len: markers.len(),
                loop_mode: NativeSpritePlaybackLoopMode::OneShot,
                playback_rate: 1.0,
            })
            .expect("playback")
    };
    bridge
        .control_sprite_playback(NativeSpritePlaybackControlRequest {
            playback,
            control: NativeSpritePlaybackControl::Start,
        })
        .expect("start");
    let appearance_fact = sprite_appearance_fact(appearance);
    unsafe { bridge.stage_snapshot(&appearance_fact, 1) }.expect("initial retained snapshot");
    bridge.settle_call();
    bridge.warn_missing_references();
    bridge.begin_call();
    assert_eq!(
        bridge
            .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
            .expect_err("non-update callback cannot advance")
            .code(),
        "CSHARP_SPRITE_PLAYBACK_UPDATE"
    );
    bridge.end_call();
    bridge.begin_update_call(realtime_sprite_update(1, 0.25));
    let first = bridge
        .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
        .expect("exact first boundary");
    let first_crossings =
        unsafe { std::slice::from_raw_parts(first.crossings, first.crossings_len) };
    assert_eq!(first.readout.frame_index, 1);
    assert_eq!(first.readout.frame_id, 7);
    assert_eq!(first_crossings.len(), 1);
    assert_eq!(first_crossings[0].marker_id, 11);
    let duplicate = bridge
        .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
        .expect("duplicate is idempotent");
    assert!(!duplicate.advanced);
    assert_eq!(duplicate.crossings_len, 0);
    assert_eq!(duplicate.readout.revision, first.readout.revision);
    bridge.settle_call();
    bridge.warn_missing_references();
    bridge.begin_update_call(realtime_sprite_update(2, 0.25));
    let second = bridge
        .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
        .expect("second boundary");
    assert_eq!(second.readout.frame_id, 9);
    assert_eq!(
        bridge
            .read_sprite(appearance)
            .expect("renderer fact")
            .frame_id,
        9
    );
    bridge
        .set_sprite_emission(NativeSpriteEmissionUpdateRequest {
            appearance,
            intensity: 2.5,
        })
        .expect("retained emission");
    assert_eq!(
        bridge
            .set_sprite_emission(NativeSpriteEmissionUpdateRequest {
                appearance,
                intensity: f32::NAN,
            })
            .expect_err("NaN light")
            .code(),
        "CSHARP_SPRITE_EMISSION"
    );
    unsafe { bridge.stage_snapshot(&appearance_fact, 1) }.expect("updated retained snapshot");
    bridge.settle_call();
    let ops: Vec<_> = bridge
        .call
        .render_frames()
        .iter()
        .flat_map(|frame| frame.ops.iter())
        .collect();
    assert!(ops.iter().any(|operation| matches!(
        operation,
        render_model::RenderDiff::UpdateSprite {
            frame: Some(9),
            emission_intensity: Some(2.5),
            ..
        }
    )));
    // The frame and the emission change the retained sprite: it stays.
    assert!(!ops
        .iter()
        .any(|operation| matches!(operation, render_model::RenderDiff::CreateSprite { .. })));
    bridge.warn_missing_references();
    bridge.begin_update_call(realtime_sprite_update(3, 0.25));
    bridge
        .control_sprite_playback(NativeSpritePlaybackControlRequest {
            playback,
            control: NativeSpritePlaybackControl::Pause,
        })
        .expect("pause");
    let paused = bridge
        .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
        .expect("paused update");
    assert!(!paused.advanced);
    bridge
        .control_sprite_playback(NativeSpritePlaybackControlRequest {
            playback,
            control: NativeSpritePlaybackControl::Resume,
        })
        .expect("resume");
    bridge.settle_call();
    bridge.warn_missing_references();
    bridge.begin_update_call(realtime_sprite_update(4, 0.25));
    let completed = bridge
        .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
        .expect("one shot completion");
    assert!(completed.readout.completed);
    assert_eq!(
        completed.readout.state,
        NativeSpritePlaybackState::Completed
    );
    bridge
        .control_sprite_playback(NativeSpritePlaybackControlRequest {
            playback,
            control: NativeSpritePlaybackControl::Restart,
        })
        .expect("restart after completion");
    let after_restart = bridge
        .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
        .expect("restart preserves consumed update identity");
    assert!(!after_restart.advanced);
    assert_eq!(after_restart.crossings_len, 0);
    bridge
        .control_sprite_playback(NativeSpritePlaybackControlRequest {
            playback,
            control: NativeSpritePlaybackControl::Stop,
        })
        .expect("stop after restart");
    bridge
        .control_sprite_playback(NativeSpritePlaybackControlRequest {
            playback,
            control: NativeSpritePlaybackControl::Start,
        })
        .expect("start after stop");
    let after_stop_start = bridge
        .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
        .expect("stop and start preserve consumed update identity");
    assert!(!after_stop_start.advanced);
    assert_eq!(after_stop_start.crossings_len, 0);
    unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.expect("remove retained sprite");
    bridge.settle_call();
    bridge.warn_missing_references();
    bridge.begin_call();
    bridge
        .control_sprite_playback(NativeSpritePlaybackControlRequest {
            playback,
            control: NativeSpritePlaybackControl::Restart,
        })
        .expect("restart");
    // Released under its playback, whose frame selection then refuses.
    bridge
        .destroy_appearance(appearance)
        .expect("dispose the sprite in use");
    assert_eq!(
        bridge
            .select_sprite_playback_frame(NativeSpritePlaybackFrameSelectionRequest {
                playback,
                frame_index: 0,
            })
            .unwrap_err()
            .code(),
        "CSHARP_SPRITE_ATLAS_APPEARANCE"
    );
    // A playing playback stops advancing, quietly, every update.
    bridge.settle_call();
    bridge.warn_missing_references();
    for step in 5..7 {
        bridge.begin_update_call(realtime_sprite_update(step, 0.25));
        let held = bridge
            .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
            .expect("a playback of a released sprite advances nothing");
        assert!(!held.advanced);
        assert_eq!(held.readout.frame_index, 0);
        bridge.settle_call();
        bridge.warn_missing_references();
    }
    bridge.begin_call();
    bridge
        .destroy_sprite_playback(playback)
        .expect("dispose playback");
    bridge.destroy_sprite_atlas(atlas).expect("dispose atlas");
}

#[test]
fn sprite_playback_advances_again_after_a_product_pause_and_resume() {
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "atlas.png".to_owned(),
        crate::ContentBytes::from(tests::RGBA_PNG),
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        content_resources,
    );
    let atlas_frames = [7, 9].map(|frame_id| NativeSpriteAtlasFrame {
        frame_id,
        uv_min: NativeVec2::default(),
        uv_max: NativeVec2 { x: 1.0, y: 1.0 },
        has_size: false,
        size: NativeVec2::default(),
    });
    bridge.begin_call();
    let texture = bridge
        .open_resource(&tests::resource_request("atlas.png"))
        .expect("atlas texture")
        .handle;
    let atlas = unsafe {
        bridge
            .create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
                texture,
                frames: atlas_frames.as_ptr(),
                frames_len: atlas_frames.len(),
            })
            .expect("atlas")
    };
    let appearance = bridge
        .create_sprite_from_atlas(atlas_sprite_request(atlas, 7))
        .expect("sprite");
    let frames = [7, 9, 7].map(|frame_id| NativeSpritePlaybackFrame {
        frame_id,
        duration_seconds: 0.25,
    });
    // Markers may share an id; each crossing reports it.
    let markers = [1, 2].map(|frame_index| NativeSpritePlaybackMarker {
        marker_id: 5,
        frame_index,
    });
    let playback = unsafe {
        bridge
            .create_sprite_playback(&NativeSpritePlaybackCreateRequest {
                appearance,
                atlas,
                frames: frames.as_ptr(),
                frames_len: frames.len(),
                markers: markers.as_ptr(),
                markers_len: markers.len(),
                loop_mode: NativeSpritePlaybackLoopMode::Loop,
                playback_rate: 1.0,
            })
            .expect("markers sharing an id are accepted")
    };
    bridge
        .control_sprite_playback(NativeSpritePlaybackControlRequest {
            playback,
            control: NativeSpritePlaybackControl::Start,
        })
        .expect("start");
    bridge.end_call();

    let advance = |bridge: &mut RuntimeAppearanceBridge, facts| {
        bridge.begin_update_call(facts);
        let result = bridge
            .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
            .expect("advance");
        let crossings: Vec<u64> = if result.crossings_len == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(result.crossings, result.crossings_len) }
                .iter()
                .map(|crossing| crossing.marker_id)
                .collect()
        };
        bridge.end_call();
        (result.advanced, result.readout.frame_index, crossings)
    };
    assert_eq!(
        advance(&mut bridge, realtime_sprite_update(1, 0.25)),
        (true, 1, vec![5])
    );
    // The product pauses: its updates admit no steps and change nothing.
    let paused = NativeProductUpdateFacts {
        lifecycle_state: NativeProductLifecycleState::Paused,
        control_revision: 2,
        admitted_step_count: 0,
        ..realtime_sprite_update(1, 0.25)
    };
    assert_eq!(advance(&mut bridge, paused), (false, 1, vec![]));
    // Resumed, the next admitted step advances from where it stopped.
    let resumed = NativeProductUpdateFacts {
        control_revision: 3,
        ..realtime_sprite_update(2, 0.25)
    };
    assert_eq!(advance(&mut bridge, resumed), (true, 2, vec![5]));
}

#[test]
fn sprite_playback_loop_sampling_restart_and_creation_drawn_as_given() {
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "atlas.png".to_owned(),
        crate::ContentBytes::from(tests::RGBA_PNG),
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        content_resources,
    );
    let atlas_frames = [NativeSpriteAtlasFrame {
        frame_id: 4,
        uv_min: NativeVec2::default(),
        uv_max: NativeVec2 { x: 1.0, y: 1.0 },
        has_size: false,
        size: NativeVec2::default(),
    }];
    bridge.begin_call();
    let texture = bridge
        .open_resource(&tests::resource_request("atlas.png"))
        .expect("atlas texture")
        .handle;
    let atlas = unsafe {
        bridge
            .create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
                texture,
                frames: atlas_frames.as_ptr(),
                frames_len: atlas_frames.len(),
            })
            .expect("atlas")
    };
    let appearance = bridge
        .create_sprite_from_atlas(atlas_sprite_request(atlas, 4))
        .expect("sprite");
    let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
    bridge.bind_diagnostics_sink(sink.clone());
    let create = |bridge: &mut RuntimeAppearanceBridge,
                  frames: &[NativeSpritePlaybackFrame],
                  playback_rate: f64| unsafe {
        bridge.create_sprite_playback(&NativeSpritePlaybackCreateRequest {
            appearance,
            atlas,
            frames: frames.as_ptr(),
            frames_len: frames.len(),
            markers: std::ptr::null(),
            markers_len: 0,
            loop_mode: NativeSpritePlaybackLoopMode::Loop,
            playback_rate,
        })
    };
    // A frame the atlas lacks draws the whole texture, a frame of no time is
    // shown for the shortest (so an update crosses a bounded number of
    // frames), and a rate of 0 holds.
    let drawn = [
        NativeSpritePlaybackFrame {
            frame_id: 99,
            duration_seconds: 0.5,
        },
        NativeSpritePlaybackFrame {
            frame_id: 4,
            duration_seconds: 0.0,
        },
    ];
    let as_given = create(&mut bridge, &drawn, 0.0).expect("drawn as given");
    assert_eq!(
        bridge
            .sample_sprite_playback(NativeSpritePlaybackSampleRequest {
                playback: as_given,
                elapsed_seconds: -1.0,
            })
            .expect("a negative time samples the start")
            .frame_id,
        99
    );
    for code in [
        "CSHARP_SPRITE_PLAYBACK_FRAME",
        "CSHARP_SPRITE_PLAYBACK_DURATION",
        "CSHARP_SPRITE_PLAYBACK_RATE",
        "CSHARP_SPRITE_PLAYBACK_SAMPLE",
    ] {
        assert_eq!(warned(&sink, code), 1, "{code}");
    }
    // A value that is not finite is refused.
    assert_eq!(
        bridge
            .sample_sprite_playback(NativeSpritePlaybackSampleRequest {
                playback: as_given,
                elapsed_seconds: f64::NAN,
            })
            .expect_err("a NaN time")
            .code(),
        "CSHARP_SPRITE_PLAYBACK_SAMPLE"
    );
    bridge
        .destroy_sprite_playback(as_given)
        .expect("destroy the playback");
    for (frames, rate, code) in [
        (&drawn[..], f64::INFINITY, "CSHARP_SPRITE_PLAYBACK_RATE"),
        (
            &[NativeSpritePlaybackFrame {
                frame_id: 4,
                duration_seconds: f64::INFINITY,
            }][..],
            1.0,
            "CSHARP_SPRITE_PLAYBACK_DURATION",
        ),
    ] {
        assert_eq!(
            create(&mut bridge, frames, rate)
                .expect_err("not finite")
                .code(),
            code
        );
    }
    // An empty sequence has no frame to show: refused, nothing created.
    assert_eq!(
        create(&mut bridge, &[], 1.0)
            .expect_err("empty sequence")
            .code(),
        "CSHARP_SPRITE_PLAYBACK_FRAMES"
    );
    assert!(bridge.call.state.sprite_playbacks.is_empty());
    let frames = [NativeSpritePlaybackFrame {
        frame_id: 4,
        duration_seconds: 0.5,
    }];
    let playback = unsafe {
        bridge
            .create_sprite_playback(&NativeSpritePlaybackCreateRequest {
                appearance,
                atlas,
                frames: frames.as_ptr(),
                frames_len: frames.len(),
                markers: std::ptr::null(),
                markers_len: 0,
                loop_mode: NativeSpritePlaybackLoopMode::Loop,
                playback_rate: 2.0,
            })
            .expect("loop playback")
    };
    let sample = bridge
        .sample_sprite_playback(NativeSpritePlaybackSampleRequest {
            playback,
            elapsed_seconds: 1.25,
        })
        .expect("sample");
    assert_eq!(sample.cycle, 5);
    assert_eq!(sample.frame_id, 4);
    bridge
        .control_sprite_playback(NativeSpritePlaybackControlRequest {
            playback,
            control: NativeSpritePlaybackControl::Restart,
        })
        .expect("restart starts from zero");
    bridge.settle_call();
    bridge.warn_missing_references();
    bridge.begin_update_call(realtime_sprite_update(1, 0.5));
    let looped = bridge
        .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
        .expect("loop advance");
    assert_eq!(looped.readout.cycle, 2);
    bridge
        .control_sprite_playback(NativeSpritePlaybackControlRequest {
            playback,
            control: NativeSpritePlaybackControl::Stop,
        })
        .expect("stop");
    let stopped = bridge.read_sprite_playback(playback).expect("readback");
    assert_eq!(stopped.state, NativeSpritePlaybackState::Stopped);
    assert_eq!(stopped.frame_index, 0);
}

#[test]
fn sprite_playback_frame_selection_updates_cursor_and_renderer_atomically() {
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "atlas.png".to_owned(),
        crate::ContentBytes::from(tests::RGBA_PNG),
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        content_resources,
    );
    let atlas_frames = [
        NativeSpriteAtlasFrame {
            frame_id: 7,
            uv_min: NativeVec2::default(),
            uv_max: NativeVec2 { x: 0.5, y: 1.0 },
            has_size: false,
            size: NativeVec2::default(),
        },
        NativeSpriteAtlasFrame {
            frame_id: 9,
            uv_min: NativeVec2 { x: 0.5, y: 0.0 },
            uv_max: NativeVec2 { x: 1.0, y: 1.0 },
            has_size: false,
            size: NativeVec2::default(),
        },
    ];
    let frames = [
        NativeSpritePlaybackFrame {
            frame_id: 7,
            duration_seconds: 0.25,
        },
        NativeSpritePlaybackFrame {
            frame_id: 9,
            duration_seconds: 0.25,
        },
    ];
    let markers = [NativeSpritePlaybackMarker {
        marker_id: 11,
        frame_index: 0,
    }];

    bridge.begin_call();
    let texture = bridge
        .open_resource(&tests::resource_request("atlas.png"))
        .expect("atlas texture")
        .handle;
    let atlas = unsafe {
        bridge
            .create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
                texture,
                frames: atlas_frames.as_ptr(),
                frames_len: atlas_frames.len(),
            })
            .expect("atlas")
    };
    let appearance = bridge
        .create_sprite_from_atlas(atlas_sprite_request(atlas, 7))
        .expect("sprite");
    let playback = unsafe {
        bridge
            .create_sprite_playback(&NativeSpritePlaybackCreateRequest {
                appearance,
                atlas,
                frames: frames.as_ptr(),
                frames_len: frames.len(),
                markers: markers.as_ptr(),
                markers_len: markers.len(),
                loop_mode: NativeSpritePlaybackLoopMode::Loop,
                playback_rate: 1.0,
            })
            .expect("loop playback")
    };
    bridge
        .control_sprite_playback(NativeSpritePlaybackControlRequest {
            playback,
            control: NativeSpritePlaybackControl::Start,
        })
        .expect("start");
    bridge.settle_call();
    bridge.warn_missing_references();

    bridge.begin_update_call(realtime_sprite_update(1, 0.5));
    let looped = bridge
        .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
        .expect("loop once");
    assert_eq!(looped.readout.cycle, 1);
    assert_eq!(looped.readout.frame_index, 0);
    assert_eq!(looped.crossings_len, 1);
    let mut selected = std::mem::MaybeUninit::<NativeSpritePlaybackReadout>::uninit();
    assert_eq!(
        unsafe {
            select_sprite_playback_frame(
                (&mut bridge as *mut RuntimeAppearanceBridge).cast(),
                NativeSpritePlaybackFrameSelectionRequest {
                    playback,
                    frame_index: 1,
                },
                selected.as_mut_ptr(),
                std::ptr::null_mut(),
            )
        },
        ABI_OK,
        "generated ABI callback selects the sequence entry"
    );
    let selected = unsafe { selected.assume_init() };
    assert_eq!(selected.state, NativeSpritePlaybackState::Playing);
    assert_eq!(selected.frame_index, 1);
    assert_eq!(selected.frame_id, 9);
    assert_eq!(selected.elapsed_in_frame_seconds, 0.0);
    assert_eq!(
        selected.cycle, 1,
        "selection preserves the current loop cycle"
    );
    assert_eq!(selected.revision, looped.readout.revision + 1);
    assert_eq!(
        bridge
            .read_sprite(appearance)
            .expect("selected sprite")
            .frame_id,
        9
    );
    let duplicate = bridge
        .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
        .expect("same admitted update stays consumed");
    assert!(!duplicate.advanced);
    assert_eq!(duplicate.crossings_len, 0);
    assert_eq!(duplicate.readout.frame_index, 1);
    bridge.settle_call();
    bridge.warn_missing_references();

    bridge.begin_update_call(realtime_sprite_update(2, 0.25));
    let continued = bridge
        .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
        .expect("advance from selected cursor");
    assert!(continued.advanced);
    assert_eq!(continued.readout.frame_index, 0);
    assert_eq!(continued.readout.cycle, 2);
    let continued_crossings =
        unsafe { std::slice::from_raw_parts(continued.crossings, continued.crossings_len) };
    assert_eq!(continued_crossings.len(), 1);
    assert_eq!(continued_crossings[0].marker_id, 11);

    let before_invalid = bridge
        .read_sprite_playback(playback)
        .expect("before invalid");
    let before_invalid_sprite = bridge
        .read_sprite(appearance)
        .expect("before invalid sprite");
    assert_eq!(
        bridge
            .select_sprite_playback_frame(NativeSpritePlaybackFrameSelectionRequest {
                playback,
                frame_index: 2,
            })
            .expect_err("selection never wraps")
            .code(),
        "CSHARP_SPRITE_PLAYBACK_FRAME_INDEX"
    );
    assert_eq!(
        bridge
            .read_sprite_playback(playback)
            .expect("after invalid")
            .frame_index,
        before_invalid.frame_index
    );
    assert_eq!(
        bridge
            .read_sprite(appearance)
            .expect("after invalid sprite")
            .frame_id,
        before_invalid_sprite.frame_id
    );
    assert_eq!(
        sprite_playback_state_after_selection(NativeSpritePlaybackState::Stopped),
        NativeSpritePlaybackState::Stopped
    );
    assert_eq!(
        sprite_playback_state_after_selection(NativeSpritePlaybackState::Playing),
        NativeSpritePlaybackState::Playing
    );
    assert_eq!(
        sprite_playback_state_after_selection(NativeSpritePlaybackState::Paused),
        NativeSpritePlaybackState::Paused
    );
    assert_eq!(
        sprite_playback_state_after_selection(NativeSpritePlaybackState::Completed),
        NativeSpritePlaybackState::Paused
    );
}
