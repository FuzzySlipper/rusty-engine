use super::*;

#[test]
fn a_body_warning_is_published_when_the_resource_is_first_staged_not_per_open() {
    let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).unwrap(),
        BTreeMap::from([(
            "broken.png".to_owned(),
            crate::ContentBytes::from(&b"not a png"[..]),
        )]),
        None,
        sink.clone(),
    )
    .unwrap();
    services.begin_call(binding());
    let api = services.api();
    let open = || {
        let mut texture = NativeRenderResourceInfo::default();
        assert_eq!(
            unsafe {
                (api.graphics.open_resource)(
                    api.graphics.context,
                    &crate::appearance::tests::resource_request("broken.png"),
                    &mut texture,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        texture
    };
    let (first, second) = (open(), open());
    assert_eq!(first.handle.value, second.handle.value);
    let warnings = sink
        .snapshot()
        .events
        .iter()
        .filter(|event| event.code() == "RENDER_RESOURCE_TEXTURE_HEADER")
        .count();
    assert_eq!(warnings, 1, "one warning for one staged body");
}

#[test]
fn settlement_builds_no_effect_or_media_baseline_until_a_snapshot_reads_it() {
    use crate::appearance::{
        GRAPHICS_SNAPSHOT_READS, MEDIA_SNAPSHOT_READS, RESOURCE_INVENTORY_READS,
    };
    let billboards = |services: &EngineServiceSet| {
        services
            .snapshot_outputs(binding())
            .presentation
            .iter()
            .flat_map(|frame| &frame.ops)
            .filter(|op| matches!(op, render_presentation::PresentationOp::Billboard { .. }))
            .count()
    };
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).unwrap(),
        BTreeMap::from([(
            "sky.png".to_owned(),
            crate::ContentBytes::from(crate::appearance::tests::RGBA_PNG),
        )]),
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .unwrap();
    GRAPHICS_SNAPSHOT_READS.with(|c| c.set(0));
    MEDIA_SNAPSHOT_READS.with(|c| c.set(0));
    services.begin_call(binding());
    let api = services.api();
    let mut texture = NativeRenderResourceInfo::default();
    assert_eq!(
        unsafe {
            (api.graphics.open_resource)(
                api.graphics.context,
                &crate::appearance::tests::resource_request("sky.png"),
                &mut texture,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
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
    let billboard = services
        .appearance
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
    services.finish_call().unwrap();
    // Creating a retained billboard changes appearance state, but
    // settlement no longer rebuilds the effect or media baselines.
    GRAPHICS_SNAPSHOT_READS.with(|c| assert_eq!(c.get(), 0));
    MEDIA_SNAPSHOT_READS.with(|c| assert_eq!(c.get(), 0));
    RESOURCE_INVENTORY_READS.with(|c| c.set(0));
    for _ in 0..3 {
        services.begin_update_call(
            binding(),
            NativeProductUpdateFacts {
                lifecycle_state: NativeProductLifecycleState::Running,
                generation: 1,
                control_revision: 1,
                observed_host_time_nanoseconds: 0,
                simulation_step: 1,
                fixed_step_hz: 60,
                admitted_step_count: 1,
                dropped_step_count: 0,
                fixed_delta_seconds: 1.0 / 60.0,
                gameplay_time_selected: false,
                gameplay_rate: 1.0,
                gameplay_advance_remaining_steps: 0,
                host_elapsed_seconds: 0.0,
            },
        );
        services.finish_call().unwrap();
    }
    GRAPHICS_SNAPSHOT_READS.with(|c| assert_eq!(c.get(), 0));
    MEDIA_SNAPSHOT_READS.with(|c| assert_eq!(c.get(), 0));
    RESOURCE_INVENTORY_READS.with(|c| assert_eq!(c.get(), 0));
    // A fresh attachment builds them once, from committed state.
    assert_eq!(billboards(&services), 1);
    GRAPHICS_SNAPSHOT_READS.with(|c| assert_eq!(c.get(), 1));
    MEDIA_SNAPSHOT_READS.with(|c| assert_eq!(c.get(), 2));
    services.begin_call(binding());
    services
        .appearance
        .presentation_destroy_billboard(billboard)
        .unwrap();
    services.finish_call().unwrap();
    GRAPHICS_SNAPSHOT_READS.with(|c| assert_eq!(c.get(), 1));
    assert_eq!(billboards(&services), 0);
}

#[test]
fn a_gameplay_time_request_survives_a_failed_call_settlement() {
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).unwrap(),
        BTreeMap::new(),
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .unwrap();
    services.set_gameplay_time(60, runtime_lifecycle::GameplayTime::default());
    services.begin_call(binding());
    let api = services.api();
    let mut readout = NativeGameplayTimeReadout::default();
    let mut error = crate::operation_diagnostics::empty_receipt();
    let status = unsafe {
        (api.gameplay_time.select_rate)(
            api.gameplay_time.context,
            &NativeGameplayTimeRateRequest { rate: 0.0 },
            &mut readout,
            &mut error,
        )
    };
    assert_eq!(status, ABI_OK, "the product sees its hold succeed");
    services.appearance.fail_settlement_for_test();
    assert!(services.finish_call().is_err());
    assert_eq!(
        services.take_gameplay_time_request(),
        Some(crate::GameplayTimeRequest::Rate(
            runtime_lifecycle::GameplayRate::HOLD
        ))
    );
    // Taken once; the next call starts with nothing staged.
    assert_eq!(services.take_gameplay_time_request(), None);
}

#[test]
fn world_presentation_time_advances_only_with_admitted_steps() {
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).unwrap(),
        BTreeMap::new(),
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .unwrap();
    let update = |services: &mut EngineServiceSet, step: u64, steps: u32| {
        services.begin_update_call(
            binding(),
            NativeProductUpdateFacts {
                lifecycle_state: NativeProductLifecycleState::Running,
                generation: 1,
                control_revision: 1,
                observed_host_time_nanoseconds: 0,
                simulation_step: step,
                fixed_step_hz: 60,
                admitted_step_count: steps,
                dropped_step_count: 0,
                fixed_delta_seconds: 1.0 / 60.0,
                gameplay_time_selected: true,
                gameplay_rate: 0.0,
                gameplay_advance_remaining_steps: 0,
                host_elapsed_seconds: 1.0 / 60.0,
            },
        );
        services.finish_call().unwrap();
    };
    // Held: updates without steps, however much host time passes, add
    // no world time (animation, particles, shader time, audio cursors).
    for _ in 0..600 {
        update(&mut services, 0, 0);
    }
    assert_eq!(services.presentation_elapsed_seconds(), 0.0);
    // A two-second advance, step by step and in catch-up batches,
    // counts every admitted step exactly once.
    for step in 0..60 {
        update(&mut services, step, 1);
    }
    for batch in 0..15 {
        update(&mut services, 60 + batch * 4, 4);
    }
    assert!((services.presentation_elapsed_seconds() - 2.0).abs() < 1e-9);
}

/// A portrait plays on unscaled host time: with gameplay time held, so
/// that updates admit no steps and world time stands still, it still
/// blinks and talks, as in paused dialogue.
#[test]
fn a_portrait_blinks_and_talks_while_gameplay_time_is_held() {
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).unwrap(),
        crate::appearance::characters_content_for_test(),
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .unwrap();
    let held = NativeProductUpdateFacts {
        lifecycle_state: NativeProductLifecycleState::Running,
        generation: 1,
        control_revision: 1,
        observed_host_time_nanoseconds: 0,
        simulation_step: 0,
        fixed_step_hz: 60,
        admitted_step_count: 0,
        dropped_step_count: 0,
        fixed_delta_seconds: 1.0 / 60.0,
        gameplay_time_selected: true,
        gameplay_rate: 0.0,
        gameplay_advance_remaining_steps: 0,
        host_elapsed_seconds: 0.05,
    };
    services.begin_update_call(binding(), held);
    crate::appearance::portrait_for_test(&mut services.appearance);
    services.finish_call().unwrap();
    let (blink, open) = (0, 2);
    let mut blinked = false;
    let (mut low, mut high) = (1.0f32, 0.0f32);
    for _ in 0..60 {
        services.begin_update_call(binding(), held);
        let mut call = services.finish_call().unwrap();
        let output = call.take_output();
        for op in output.frames.iter().flat_map(|frame| &frame.ops) {
            if let render_model::RenderDiff::SetEvaluatedPose { pose, .. } = op {
                blinked |= pose.morph_weights[blink] > 0.9;
                low = low.min(pose.morph_weights[open]);
                high = high.max(pose.morph_weights[open]);
            }
        }
    }
    assert_eq!(services.presentation_elapsed_seconds(), 0.0);
    assert!(blinked, "it blinks within three seconds held");
    assert!(high - low > 0.3, "its mouth moves held: {low}..{high}");
}

/// A ghost plate created in the call that publishes its animated source
/// captures the source in the pose that call evaluated, as the live
/// source draws it after the call, not at rest (R10222-2).
#[test]
fn a_ghost_plate_of_a_source_published_in_its_call_takes_the_calls_pose() {
    let mut content = BTreeMap::new();
    content.insert(
        "body.glb".to_owned(),
        crate::ContentBytes::from(
            &include_bytes!("../../../../../../fixtures/csharp-joint-attachments/content/body.glb")
                [..],
        ),
    );
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).unwrap(),
        content,
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .unwrap();
    services.begin_update_call(
        binding(),
        NativeProductUpdateFacts {
            lifecycle_state: NativeProductLifecycleState::Running,
            generation: 1,
            control_revision: 1,
            observed_host_time_nanoseconds: 0,
            simulation_step: 1,
            fixed_step_hz: 60,
            admitted_step_count: 6,
            dropped_step_count: 0,
            fixed_delta_seconds: 1.0 / 60.0,
            gameplay_time_selected: true,
            gameplay_rate: 1.0,
            gameplay_advance_remaining_steps: 0,
            host_elapsed_seconds: 0.1,
        },
    );
    let (instance, _) = crate::appearance::character_for_test(&mut services.appearance);
    let api = services.api();
    let clip = b"run";
    let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
    let status = unsafe {
        (api.animation.set_playback)(
            api.animation.context,
            &NativeAnimationPlaybackRequest {
                instance,
                kind: NativeAnimationPlaybackKind::Sample,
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
                normalized_time: 0.5,
            },
            &mut error,
        )
    };
    assert_eq!(status, ABI_OK);
    services
        .appearance
        .presentation_create_ghost_plate(crate::appearance::tests::ghost_plate_request(7))
        .expect("a ghost plate of the character");
    let mut call = services.finish_call().unwrap();
    let output = call.take_output();
    let posed = |ops: &[render_model::RenderDiff]| {
        ops.iter()
            .filter_map(|op| match op {
                render_model::RenderDiff::SetEvaluatedPose { handle, pose } => {
                    Some((*handle, pose.clone()))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let drawn = posed(output.frames.last().map_or(&[], |frame| &frame.ops));
    assert_eq!(drawn.len(), 1, "the character is posed");
    let captured_of =
        |frames: &mut dyn Iterator<Item = &render_presentation::PresentationFrameDiff>| {
            frames
                .flat_map(|frame| &frame.ops)
                .find_map(|op| match op {
                    render_presentation::PresentationOp::GhostPlate {
                        op: render_presentation::GhostPlateProjectionOp::Create { descriptor, .. },
                        ..
                    } => descriptor.captured_scene.clone(),
                    _ => None,
                })
                .expect("a captured scene")
        };
    let sent = captured_of(&mut output.appearance.iter().filter_map(|item| match item {
        CsharpAppearanceCallOutput::Presentation(frame) => Some(frame),
        CsharpAppearanceCallOutput::Frame(_) => None,
    }));
    assert_eq!(posed(&sent.ops), drawn, "the plate takes the call's pose");
    // A renderer built anew takes the same capture.
    let baseline = services.snapshot_outputs(binding());
    let retained = captured_of(&mut baseline.presentation.iter());
    assert_eq!(posed(&retained.ops), drawn);
}

/// A call's playback takes effect at the call's start, and its poses are
/// evaluated once at its end, retained with the world and handed to
/// realizers with the call's changes.
#[test]
fn playback_takes_effect_at_the_calls_start_and_is_posed_at_its_end() {
    let mut content = BTreeMap::new();
    content.insert(
        "body.glb".to_owned(),
        crate::ContentBytes::from(
            &include_bytes!("../../../../../../fixtures/csharp-joint-attachments/content/body.glb")
                [..],
        ),
    );
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).unwrap(),
        content,
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .unwrap();
    services.begin_update_call(
        binding(),
        NativeProductUpdateFacts {
            lifecycle_state: NativeProductLifecycleState::Running,
            generation: 1,
            control_revision: 1,
            observed_host_time_nanoseconds: 0,
            simulation_step: 1,
            fixed_step_hz: 60,
            admitted_step_count: 6,
            dropped_step_count: 0,
            fixed_delta_seconds: 1.0 / 60.0,
            gameplay_time_selected: true,
            gameplay_rate: 1.0,
            gameplay_advance_remaining_steps: 0,
            host_elapsed_seconds: 0.1,
        },
    );
    let (instance, _) = crate::appearance::character_for_test(&mut services.appearance);
    let api = services.api();
    let clip = b"idle";
    let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
    let status = unsafe {
        (api.animation.set_playback)(
            api.animation.context,
            &NativeAnimationPlaybackRequest {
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
            },
            &mut error,
        )
    };
    assert_eq!(status, ABI_OK);
    let mut call = services.finish_call().unwrap();
    assert!((services.presentation_elapsed_seconds() - 0.1).abs() < 1e-9);
    let evaluated = |ops: &[render_model::RenderDiff]| {
        ops.iter()
            .filter_map(|op| match op {
                render_model::RenderDiff::SetEvaluatedPose { pose, .. } => Some(pose.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let output = call.take_output();
    let sent = evaluated(output.frames.last().map_or(&[], |frame| &frame.ops));
    assert_eq!(sent.len(), 1, "the call's pose goes last");
    assert_eq!(sent[0].seconds, 0.1);
    let retained = evaluated(&services.presentation_world().snapshot().frame.ops);
    assert_eq!(retained, sent, "the world retains the pose");
    let node = services
        .presentation_world()
        .snapshot()
        .frame
        .ops
        .iter()
        .find_map(|op| match op {
            render_model::RenderDiff::SetEvaluatedPose { handle, .. } => Some(*handle),
            _ => None,
        })
        .expect("the retained instance is posed");
    assert!(
        matches!(
            services.animated_scene().playback(node),
            Some(render_model::AnimatedMeshPlaybackTimeline::Playing {
                anchor_seconds: 0.0,
                ..
            })
        ),
        "idle started at the call's start, so it is 0.1 s in"
    );
}

fn navigation_request(
    session: NativeSpatialSessionHandle,
    cells: &[NativePlanarNavCell],
    chunk_size: u32,
) -> NativeNavigationReplaceRequest {
    NativeNavigationReplaceRequest {
        session,
        config: NativePlanarNavConfig {
            grid_id: 1,
            cell_size: 1.0,
            chunk_size,
            max_step_cells: 1,
        },
        cells: cells.as_ptr(),
        cells_len: cells.len(),
    }
}

#[test]
fn renderer_settings_publish_as_a_retained_op_and_read_returns_the_renderer_report() {
    use csharp_engine_abi::{
        NativeAmbientOcclusionMode, NativeAntialiasing, NativeRendererSettingRefusal,
        NativeRendererSettingsReadout, NativeRendererSettingsRequest,
    };
    let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
    let mut services = services_warning_to(&sink);
    let request = NativeRendererSettingsRequest {
        shadows: true,
        backdrop_shadows: false,
        steady_sun_shadows: true,
        heightfield_shadows: true,
        shadow_budget: 3,
        ambient_occlusion: NativeAmbientOcclusionMode::DistanceField,
        ambient_occlusion_strength: 0.8,
        ambient_occlusion_radius: 1.5,
        antialiasing: NativeAntialiasing::Msaa2,
        render_scale: 0.75,
        vsync: false,
        window_mode: csharp_engine_abi::NativeWindowMode::Fullscreen,
        clustered_lighting: true,
        gpu_culling: true,
        occlusion_culling: true,
        volumetric_fog: csharp_engine_abi::NativeVolumetricFogQuality::Off,
        volumetric_clouds: csharp_engine_abi::NativeVolumetricCloudsQuality::Off,
        screen_reflections: csharp_engine_abi::NativeScreenReflectionsQuality::Off,
        ray_traced_shadows: false,
        global_illumination: csharp_engine_abi::NativeGlobalIllumination::Off,
        specular_antialiasing: false,
        splat_card_level_bias: -1.25,
        ray_traced_direct_light: true,
        ray_traced_reflections: true,
        voxel_volumes: false,
        smallest_cube: 3,
        garment_solving: true,
    };
    services.begin_call(binding());
    let api = services.api();
    let set = |request: NativeRendererSettingsRequest, refusal| unsafe {
        (api.renderer_settings.set)(api.renderer_settings.context, &request, refusal)
    };
    assert_eq!(set(request, std::ptr::null_mut()), ABI_OK);
    let mut call = services.finish_call().expect("settings call");
    let selected =
        render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetRendererSettings {
            settings: render_model::RendererSettingsDescriptor {
                shadows: true,
                backdrop_shadows: false,
                steady_sun_shadows: true,
                heightfield_shadows: true,
                shadow_budget: Some(3),
                ambient_occlusion: render_model::AmbientOcclusionMode::DistanceField,
                ambient_occlusion_strength: 0.8,
                ambient_occlusion_radius: 1.5,
                antialiasing: render_model::Antialiasing::Msaa2,
                render_scale: 0.75,
                vsync: false,
                window_mode: render_model::WindowMode::Fullscreen,
                clustered_lighting: true,
                gpu_culling: true,
                occlusion_culling: true,
                volumetric_fog: render_model::VolumetricFogQuality::Off,
                volumetric_clouds: render_model::VolumetricCloudsQuality::Off,
                screen_reflections: render_model::ScreenReflectionsQuality::Off,
                ray_traced_shadows: false,
                ray_traced_direct_light: true,
                ray_traced_reflections: true,
                global_illumination: render_model::GlobalIllumination::Off,
                specular_antialiasing: false,
                splat_card_level_bias: -1.25,
                voxel_volumes: false,
                smallest_cube: 3,
                garment_solving: true,
            },
        });
    assert_eq!(call.take_output().frames[0].ops, vec![selected.clone()]);
    let attachment = services.snapshot_outputs(binding());
    let CsharpAppearanceCallOutput::Frame(frame) = &attachment.appearance[0] else {
        panic!("baseline graphics frame");
    };
    assert!(
        frame.ops.contains(&selected),
        "a rebaseline keeps the selection"
    );

    // The runtime's report is what Read returns; an invalid request is
    // refused with a code and changes nothing.
    let mut readout = NativeRendererSettingsReadout {
        requested: request,
        effective: request,
        ambient_occlusion_refusal: NativeRendererSettingRefusal::NoComputeShaders,
        antialiasing_refusal: NativeRendererSettingRefusal::None,
        vsync_refusal: NativeRendererSettingRefusal::NoDisplay,
        window_mode_refusal: NativeRendererSettingRefusal::NoDisplay,
        clustered_lighting_refusal: NativeRendererSettingRefusal::None,
        gpu_culling_refusal: NativeRendererSettingRefusal::None,
        occlusion_culling_refusal: NativeRendererSettingRefusal::None,
        volumetric_fog_refusal: csharp_engine_abi::NativeRendererSettingRefusal::None,
        volumetric_clouds_refusal: csharp_engine_abi::NativeRendererSettingRefusal::None,
        screen_reflections_refusal: csharp_engine_abi::NativeRendererSettingRefusal::None,
        ray_traced_shadows_refusal: csharp_engine_abi::NativeRendererSettingRefusal::None,
        global_illumination_refusal: csharp_engine_abi::NativeRendererSettingRefusal::None,
        ray_traced_direct_light_refusal: csharp_engine_abi::NativeRendererSettingRefusal::None,
        ray_traced_reflections_refusal: csharp_engine_abi::NativeRendererSettingRefusal::None,
        voxel_volumes_refusal: csharp_engine_abi::NativeRendererSettingRefusal::None,
        voxel_volume_shaders_refusal: csharp_engine_abi::NativeRendererSettingRefusal::None,
        garment_solving_refusal: csharp_engine_abi::NativeRendererSettingRefusal::None,
    };
    readout.effective.ambient_occlusion = NativeAmbientOcclusionMode::ScreenSpace;
    services.ingest_renderer_settings(readout);
    services.begin_call(binding());
    let api = services.api();
    let mut read = NativeRendererSettingsReadout {
        ambient_occlusion_refusal: NativeRendererSettingRefusal::None,
        ..readout
    };
    assert_eq!(
        unsafe {
            (api.renderer_settings.read)(
                api.renderer_settings.context,
                &mut read,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(
        read.ambient_occlusion_refusal,
        NativeRendererSettingRefusal::NoComputeShaders
    );
    assert_eq!(
        read.effective.ambient_occlusion,
        NativeAmbientOcclusionMode::ScreenSpace
    );
    assert_eq!(read.vsync_refusal, NativeRendererSettingRefusal::NoDisplay);
    // Requests are trusted: a negative strength is no occlusion, and a
    // render scale past its range is published as given (the renderer
    // draws it clamped) with one warning. One that is not finite is
    // refused: the retained description keeps it.
    let mut refusal = crate::operation_diagnostics::empty_receipt();
    assert_eq!(
        unsafe {
            (api.renderer_settings.set)(
                api.renderer_settings.context,
                &NativeRendererSettingsRequest {
                    render_scale: f32::NAN,
                    ..request
                },
                &mut refusal,
            )
        },
        0
    );
    assert_eq!(
        crate::operation_diagnostics::receipt_codes(&refusal),
        ["CSHARP_RENDERER_SETTINGS"]
    );
    for render_scale in [0.75, 4.0, 0.1] {
        assert_eq!(
            unsafe {
                (api.renderer_settings.set)(
                    api.renderer_settings.context,
                    &NativeRendererSettingsRequest {
                        ambient_occlusion_strength: -1.0,
                        render_scale,
                        ..request
                    },
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            warned(&sink),
            if render_scale == 0.75 {
                Vec::<String>::new()
            } else {
                vec!["CSHARP_RENDERER_SETTINGS".to_owned()]
            }
        );
    }
    let mut call = services.finish_call().expect("trusted call");
    let render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetRendererSettings {
        settings,
    }) = call.take_output().frames[0].ops[0]
    else {
        panic!("renderer settings");
    };
    assert_eq!(settings.ambient_occlusion_strength, -1.0);
    assert_eq!(settings.render_scale, 0.1);
}

/// Services holding two moon textures opened in a call, and the moon a
/// slot draws with a texture.
/// A texture opened deferred is published in the call that opens it, so
/// the renderer prepares it with that call's batch before anything
/// samples it; a material made later defines nothing new.
#[test]
fn a_texture_opened_deferred_is_published_in_its_call_before_any_material_samples_it() {
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).unwrap(),
        BTreeMap::from([(
            "one.png".to_owned(),
            crate::ContentBytes::from(crate::appearance::tests::RGBA_PNG),
        )]),
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .unwrap();
    let ops = |call: &mut CsharpEngineCall| -> Vec<render_model::RenderDiff> {
        call.take_output()
            .appearance
            .into_iter()
            .filter_map(|output| match output {
                CsharpAppearanceCallOutput::Frame(frame) => Some(frame.ops),
                CsharpAppearanceCallOutput::Presentation(_) => None,
            })
            .flatten()
            .collect()
    };
    let read = |services: &mut EngineServiceSet| {
        let api = services.api();
        let mut readout = csharp_engine_abi::NativeResourcePreparationReadout::default();
        assert_eq!(
            unsafe {
                (api.graphics.read_resource_preparation)(
                    api.graphics.context,
                    &mut readout,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        readout
    };

    services.begin_call(binding());
    let content = services.appearance.content_path("one.png").unwrap();
    let info = services
        .appearance
        .admit_resource(
            content,
            NativeTextureFilter::Nearest,
            NativeTextureWrap::Repeat,
            NativeTextureColorSpace::Srgb,
            &[],
            true,
        )
        .unwrap();
    assert_eq!(read(&mut services).last_batch, 1);
    let mut call = services.finish_call().expect("the opening call");
    let published = ops(&mut call);
    let texture = published
        .iter()
        .find_map(|op| match op {
            render_model::RenderDiff::DefineTexture { texture } if texture.deferred => {
                Some(texture.id.clone())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("published deferred in its own call: {published:?}"));
    assert_eq!(services.preparation_batch(), 1);

    services.begin_call(binding());
    let api = services.api();
    let white = NativeColor {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };
    let request = NativeMaterialRequest {
        texture_scale: NativeVec2::default(),
        texture_offset: NativeVec2::default(),
        stochastic_tiling: 0.0,
        shader: Default::default(),
        triplanar_sharpness: 0.0,
        color: white,
        texture: NativeRenderResourceReference {
            value: info.handle.value,
        },
        roughness: 1.0,
        texture_tint: white,
        emission_color: NativeVec3::default(),
        emission_intensity: 0.0,
        double_sided: false,
        alpha_mode: NativeMaterialAlphaMode::Opaque,
        alpha_cutoff: 0.5,
        metalness: 0.0,
        normal_map: NativeRenderResourceReference::default(),
        normal_scale: 1.0,
        unlit: false,
        emission_map: NativeRenderResourceReference::default(),
        occlusion_map: NativeRenderResourceReference::default(),
        orm_map: Default::default(),
        occlusion_strength: 0.0,
        flat_shading: false,
        keep_dry: false,
        sinks_under_snow: false,
        billboard: Default::default(),
        wind_bend: 0.0,
        wind_flutter: 0.0,
        wind_bow: 0.0,
        water: Default::default(),
        translucent_shadow: false,
        screen_reflection: 0.0,
        foliage: Default::default(),
    };
    let mut material = NativeMaterialHandle::default();
    assert_eq!(
        unsafe {
            (api.graphics.create_material)(
                api.graphics.context,
                request,
                &mut material,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut call = services.finish_call().expect("the material's call");
    let published = ops(&mut call);
    let resources = services.appearance.call.state.projector.resources();
    assert!(
        resources
            .materials
            .iter()
            .any(|material| material.texture.as_ref() == Some(&texture)),
        "the material samples it"
    );
    assert_eq!(resources.textures.iter().count(), 1, "retained once");
    assert!(
        !published
            .iter()
            .any(|op| matches!(op, render_model::RenderDiff::DefineTexture { .. })),
        "nothing is prepared again: {published:?}"
    );
    assert_eq!(services.preparation_batch(), 1);
}

#[test]
fn a_renderer_rebuilt_from_the_world_does_not_reopen_a_finished_batch() {
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).unwrap(),
        BTreeMap::new(),
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .unwrap();
    let preparation = |completed_batch| {
        Some(crate::RendererPreparation {
            completed_batch,
            pending: 0,
            failed: 0,
        })
    };
    services.ingest_renderer_preparation(preparation(3));
    services.ingest_renderer_preparation(preparation(2));
    assert_eq!(
        services
            .appearance
            .renderer_preparation
            .map(|readout| readout.completed_batch),
        Some(3)
    );
}

#[test]
fn spatial_mutation_survives_later_call_failure_and_outer_discard() {
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).expect("default catalog"),
        BTreeMap::new(),
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .expect("service set");
    services.begin_call(binding());
    let api = services.api();
    let mut session = NativeSpatialSessionHandle::default();
    assert_eq!(
        unsafe {
            (api.spatial.create_session)(
                api.spatial.context,
                NativeSpatialSessionConfig {
                    collision_voxel_size: 1.0,
                    collision_chunk_size: 8,
                    voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                },
                &mut session,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let cells = [NativePlanarNavCell::default()];
    let mut first = NativeNavigationReplaceReceipt::default();
    assert_eq!(
        unsafe {
            (api.spatial.replace_navigation)(
                api.spatial.context,
                &navigation_request(session, &cells, 8),
                &mut first,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(first.navigation_revision, 1);

    let mut rejected = NativeNavigationReplaceReceipt::default();
    assert_eq!(
        unsafe {
            (api.spatial.replace_navigation)(
                api.spatial.context,
                &navigation_request(session, &cells, 0),
                &mut rejected,
                std::ptr::null_mut(),
            )
        },
        0,
        "the later generated call would throw and fail the product callback"
    );
    let _ = services.finish_call();

    let api = services.api();
    let mut after_discard = NativeNavigationProjectionReadout::default();
    assert_eq!(
        unsafe {
            (api.spatial.read_navigation_projection)(
                api.spatial.context,
                NativeNavigationProjectionReadRequest {
                    session,
                    grid_id: 0,
                },
                &mut after_discard,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert!(after_discard.present);
    assert_eq!(after_discard.navigation_revision, first.navigation_revision);
    assert_eq!(after_discard.projection_hash, first.projection_hash);

    services.begin_call(binding());
    let api = services.api();
    let mut retry = NativeNavigationReplaceReceipt::default();
    assert_eq!(
        unsafe {
            (api.spatial.replace_navigation)(
                api.spatial.context,
                &navigation_request(session, &cells, 8),
                &mut retry,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(retry.navigation_revision, 2);
    services.finish_call().expect("unrelated staged families");
}

/// Product shutdown retires the published scene and sky first, so a
/// product disposes an appearance and a texture still in use as it
/// leaves them, in any order. An ordinary call still refuses.
#[test]
fn shutdown_disposes_what_the_product_still_shows() {
    use crate::operation_diagnostics::{empty_receipt, receipt_codes};
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).expect("default catalog"),
        BTreeMap::from([(
            "sky.png".to_owned(),
            crate::ContentBytes::from(crate::appearance::tests::RGBA_PNG),
        )]),
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .expect("service set");
    services.begin_call(binding());
    let api = services.api();
    let mut texture = NativeRenderResourceInfo::default();
    let mut appearance = NativeAppearanceHandle::default();
    unsafe {
        assert_eq!(
            (api.graphics.open_resource)(
                api.graphics.context,
                &crate::appearance::tests::resource_request("sky.png"),
                &mut texture,
                std::ptr::null_mut(),
            ),
            ABI_OK
        );
        assert_eq!(
            (api.camera_view.set_sky_background)(
                api.camera_view.context,
                texture.handle,
                std::ptr::null_mut(),
            ),
            ABI_OK
        );
        assert_eq!(
            (api.graphics.create_primitive)(
                api.graphics.context,
                crate::appearance::tests::primitive_request(),
                &mut appearance,
                std::ptr::null_mut(),
            ),
            ABI_OK
        );
        let fact = crate::appearance::tests::appearance_fact(appearance);
        assert_eq!(
            (api.graphics.publish_snapshot)(api.graphics.context, &fact, 1, std::ptr::null_mut(),),
            ABI_OK
        );
    }
    let ghost = services
        .appearance
        .presentation_create_ghost_plate(crate::appearance::tests::ghost_plate_request(
            crate::appearance::tests::appearance_fact(appearance).object_id,
        ))
        .expect("a ghost plate of the shown object");
    services.finish_call().expect("published");
    // A refusal is borrowed until the next call, so each is read at once.
    let codes = |status, refusal: &NativeOperationErrorReceipt| {
        if status == ABI_OK {
            Vec::new()
        } else {
            receipt_codes(refusal)
        }
    };
    let dispose = |api: &NativeEngineApi| unsafe {
        let mut refusal = empty_receipt();
        let status =
            (api.graphics.destroy_appearance)(api.graphics.context, appearance, &mut refusal);
        codes(status, &refusal)
    };

    services.begin_call(binding());
    // The sky's texture releases under it, with a warning.
    let api = services.api();
    assert_eq!(
        unsafe {
            (api.graphics.destroy_resource)(
                api.graphics.context,
                texture.handle,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    services.finish_call().expect("released call");

    services.begin_shutdown_call(binding());
    services
        .appearance
        .presentation_destroy_ghost_plate(ghost)
        .expect("the retired ghost plate is still the product's to dispose");
    assert_eq!(dispose(&services.api()), Vec::<String>::new());
    services.finish_call().expect("shutdown call");
}
