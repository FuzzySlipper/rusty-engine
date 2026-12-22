use super::*;

/// Look values above the old ranges publish as they are, share values
/// clamp into 0 to 1, and an infinite fog density is still refused, as
/// the fog history would keep it.
#[test]
fn environment_look_values_publish_shares_clamp_and_an_infinite_density_is_refused() {
    use crate::operation_diagnostics::{empty_receipt, receipt_codes};
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).expect("default catalog"),
        BTreeMap::new(),
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .expect("service set");
    services.begin_call(binding());
    let api = services.api();
    let view = &api.camera_view;
    let fog = |density| NativeVolumetricFogRequest {
        density,
        albedo: NativeVec3 {
            x: 1.5,
            y: 1.5,
            z: 1.5,
        },
        anisotropy: 0.5,
        base_height: 0.0,
        falloff_height: 20.0,
        distance: 2_000.0,
        ambient: 6.0,
    };
    unsafe {
        assert_eq!(
            (view.set_bloom)(
                view.context,
                &NativeBloomRequest {
                    threshold: 1.0,
                    intensity: 20.0,
                },
                std::ptr::null_mut()
            ),
            ABI_OK
        );
        assert_eq!(
            (view.set_wind)(
                view.context,
                &NativeWindRequest {
                    direction: NativeVec2 { x: 1.0, y: 0.0 },
                    strength: 24.0,
                    gust: 1.5,
                },
                std::ptr::null_mut()
            ),
            ABI_OK
        );
        assert_eq!(
            (view.set_volumetric_fog)(view.context, &fog(3.0), std::ptr::null_mut()),
            ABI_OK
        );
        let mut refusal = empty_receipt();
        assert_eq!(
            (view.set_volumetric_fog)(view.context, &fog(f32::INFINITY), &mut refusal),
            0
        );
        assert_eq!(receipt_codes(&refusal), ["CSHARP_VOLUMETRIC_FOG"]);
    }
    let mut call = services.finish_call().expect("environment call");
    let ops = call.take_output().frames[0].ops.clone();
    assert_eq!(
        ops,
        [
            render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetBloom {
                bloom: Some(render_model::BloomDescriptor {
                    threshold: 1.0,
                    intensity: 20.0,
                }),
            }),
            render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetWind {
                wind: Some(render_model::WindDescriptor {
                    direction: [1.0, 0.0],
                    strength: 24.0,
                    gust: 1.0,
                }),
            }),
            render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetVolumetricFog {
                fog: render_model::VolumetricFogDescriptor {
                    density: 3.0,
                    albedo: [1.5; 3],
                    anisotropy: 0.5,
                    base_height: 0.0,
                    falloff_height: 20.0,
                    distance: 2_000.0,
                    ambient: 6.0,
                },
            }),
        ]
    );
}

#[test]
fn bloom_and_auto_exposure_publish_as_retained_environment_and_warn_of_values_out_of_range() {
    use crate::operation_diagnostics::{empty_receipt, receipt_codes};
    let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
    let mut services = services_warning_to(&sink);
    let auto = |enabled, speed, min_exposure, max_exposure| NativeAutoExposureRequest {
        enabled,
        speed,
        min_exposure,
        max_exposure,
        target_luminance: 0.05,
    };
    services.begin_call(binding());
    let api = services.api();
    let bloom = |request: NativeBloomRequest, refusal| unsafe {
        (api.camera_view.set_bloom)(api.camera_view.context, &request, refusal)
    };
    let exposure = |request: NativeAutoExposureRequest, refusal| unsafe {
        (api.camera_view.set_auto_exposure)(api.camera_view.context, &request, refusal)
    };
    let bright = NativeBloomRequest {
        threshold: 1.2,
        intensity: 0.6,
    };
    assert_eq!(bloom(bright, std::ptr::null_mut()), ABI_OK);
    assert_eq!(
        exposure(auto(true, 1.5, 0.25, 4.0), std::ptr::null_mut()),
        ABI_OK
    );
    let mut call = services.finish_call().expect("environment call");
    let selected = [
        render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetBloom {
            bloom: Some(render_model::BloomDescriptor {
                threshold: 1.2,
                intensity: 0.6,
            }),
        }),
        render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetAutoExposure {
            auto_exposure: Some(render_model::AutoExposureDescriptor {
                speed: 1.5,
                min_exposure: 0.25,
                max_exposure: 4.0,
                target_luminance: 0.05,
            }),
        }),
    ];
    assert_eq!(call.take_output().frames[0].ops, selected);
    let attachment = services.snapshot_outputs(binding());
    let CsharpAppearanceCallOutput::Frame(frame) = &attachment.appearance[0] else {
        panic!("baseline graphics frame");
    };
    assert!(selected.iter().all(|op| frame.ops.contains(op)));

    // A bloom threshold or exposure range out of range, a range ending at
    // 0 among them, is drawn as given and warned of once; a negative
    // speed, which drives the adapted exposure's history toward
    // infinity, and a value that is not finite are refused; zero
    // intensity and disabled turn them off.
    services.begin_call(binding());
    let api = services.api();
    let bloom = |request: NativeBloomRequest, refusal| unsafe {
        (api.camera_view.set_bloom)(api.camera_view.context, &request, refusal)
    };
    let exposure = |request: NativeAutoExposureRequest, refusal| unsafe {
        (api.camera_view.set_auto_exposure)(api.camera_view.context, &request, refusal)
    };
    let mut refusal = empty_receipt();
    assert_eq!(
        bloom(
            NativeBloomRequest {
                threshold: -1.0,
                intensity: 1.0,
            },
            &mut refusal
        ),
        ABI_OK
    );
    assert_eq!(
        exposure(auto(true, 1.0, 2.0, 1.0), std::ptr::null_mut()),
        ABI_OK
    );
    assert_eq!(
        exposure(auto(true, 1.0, 0.0, 1.0), std::ptr::null_mut()),
        ABI_OK
    );
    let mut refusal = empty_receipt();
    assert_eq!(
        bloom(
            NativeBloomRequest {
                threshold: f32::NAN,
                intensity: 1.0,
            },
            &mut refusal
        ),
        0
    );
    assert_eq!(receipt_codes(&refusal), ["CSHARP_BLOOM"]);
    for refused in [auto(true, -1.0, 0.5, 1.0), auto(true, f32::NAN, 0.5, 1.0)] {
        let mut refusal = empty_receipt();
        assert_eq!(exposure(refused, &mut refusal), 0);
        assert_eq!(receipt_codes(&refusal), ["CSHARP_AUTO_EXPOSURE"]);
    }
    assert_eq!(warned(&sink), ["CSHARP_BLOOM", "CSHARP_AUTO_EXPOSURE"]);
    assert_eq!(
        bloom(
            NativeBloomRequest {
                threshold: 1.0,
                intensity: 0.0,
            },
            std::ptr::null_mut()
        ),
        ABI_OK
    );
    assert_eq!(
        exposure(auto(false, 0.0, 0.0, 0.0), std::ptr::null_mut()),
        ABI_OK
    );
    let mut call = services.finish_call().expect("off");
    assert_eq!(
        last_of_each(&call.take_output().frames[0].ops),
        [
            render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetBloom {
                bloom: None
            }),
            render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetAutoExposure {
                auto_exposure: None
            }),
        ]
    );
}

#[test]
fn colour_grading_publishes_as_retained_environment_and_neutral_turns_it_off() {
    let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
    let mut services = services_warning_to(&sink);
    let request = |temperature, tint, contrast, saturation| NativeColorGradingRequest {
        temperature,
        tint,
        contrast,
        saturation,
    };
    services.begin_call(binding());
    let api = services.api();
    let grade = |request: NativeColorGradingRequest, refusal| unsafe {
        (api.camera_view.set_color_grading)(api.camera_view.context, &request, refusal)
    };
    assert_eq!(
        grade(request(-0.2, 0.05, 0.1, 0.15), std::ptr::null_mut()),
        ABI_OK
    );
    let mut call = services.finish_call().expect("grading call");
    let selected =
        render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetColorGrading {
            color_grading: Some(render_model::ColorGradingDescriptor {
                temperature: -0.2,
                tint: 0.05,
                contrast: 0.1,
                saturation: 0.15,
            }),
        });
    assert_eq!(
        call.take_output().frames[0].ops,
        std::slice::from_ref(&selected)
    );
    let attachment = services.snapshot_outputs(binding());
    let CsharpAppearanceCallOutput::Frame(frame) = &attachment.appearance[0] else {
        panic!("baseline graphics frame");
    };
    assert!(frame.ops.contains(&selected));

    services.begin_call(binding());
    let api = services.api();
    let grade = |request: NativeColorGradingRequest, refusal| unsafe {
        (api.camera_view.set_color_grading)(api.camera_view.context, &request, refusal)
    };
    // Grading reaches only each frame's finish: a control outside -1 to
    // 1 is drawn as given and warned of once. One that is not finite is
    // refused: the retained description keeps it.
    let mut refusal = crate::operation_diagnostics::empty_receipt();
    assert_eq!(grade(request(f32::NAN, 0.0, 0.0, 0.0), &mut refusal), 0);
    assert_eq!(
        crate::operation_diagnostics::receipt_codes(&refusal),
        ["CSHARP_COLOR_GRADING"]
    );
    assert_eq!(
        grade(request(0.0, 0.0, 1.5, 0.0), std::ptr::null_mut()),
        ABI_OK
    );
    assert_eq!(warned(&sink), ["CSHARP_COLOR_GRADING"]);
    assert_eq!(
        grade(request(0.0, 0.0, 0.0, 0.0), std::ptr::null_mut()),
        ABI_OK
    );
    let mut call = services.finish_call().expect("neutral");
    assert_eq!(
        last_of_each(&call.take_output().frames[0].ops),
        [render_model::RenderDiff::Environment(
            render_model::EnvironmentOp::SetColorGrading {
                color_grading: None
            }
        )]
    );
}

#[test]
fn fog_and_tone_mapping_publish_as_retained_environment_and_warn_of_values_out_of_range() {
    let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
    let mut services = services_warning_to(&sink);
    let fog = |mode, start, end, density| NativeFogRequest {
        mode,
        color: NativeColor {
            r: 0.3,
            g: 0.35,
            b: 0.4,
            a: 1.0,
        },
        start,
        end,
        density,
    };

    services.begin_call(binding());
    let api = services.api();
    assert_eq!(
        unsafe {
            (api.camera_view.set_fog)(
                api.camera_view.context,
                &fog(NativeFogMode::Linear, 3.0, 30.0, 0.0),
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(
        unsafe {
            (api.camera_view.set_tone_mapping)(
                api.camera_view.context,
                &NativeToneMappingRequest {
                    operator: NativeToneMappingOperator::AcesFilmic,
                    exposure: 0.8,
                },
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut call = services.finish_call().expect("environment call");
    let selected = [
        render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetFog {
            fog: Some(render_model::FogDescriptor::Linear {
                color: [0.3, 0.35, 0.4],
                start: 3.0,
                end: 30.0,
            }),
        }),
        render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetToneMapping {
            tone_mapping: render_model::ToneMappingDescriptor {
                operator: render_model::ToneMappingOperator::AcesFilmic,
                exposure: 0.8,
            },
        }),
    ];
    assert_eq!(call.take_output().frames[0].ops, selected);

    // A fresh attachment's baseline carries the retained selections.
    let attachment = services.snapshot_outputs(binding());
    let CsharpAppearanceCallOutput::Frame(frame) = &attachment.appearance[0] else {
        panic!("baseline graphics frame");
    };
    assert!(selected.iter().all(|op| frame.ops.contains(op)));

    // Fog and tone mapping reach only each frame's finish: finite values
    // out of range are drawn as given and warned of once per code, and
    // values that are not finite refused.
    services.begin_call(binding());
    let api = services.api();
    for request in [
        fog(NativeFogMode::Linear, 10.0, 5.0, 0.0),
        fog(NativeFogMode::Exponential, 0.0, 0.0, 0.0),
    ] {
        assert_eq!(
            unsafe {
                (api.camera_view.set_fog)(api.camera_view.context, &request, std::ptr::null_mut())
            },
            ABI_OK
        );
    }
    assert_eq!(
        unsafe {
            (api.camera_view.set_tone_mapping)(
                api.camera_view.context,
                &NativeToneMappingRequest {
                    operator: NativeToneMappingOperator::Neutral,
                    exposure: -1.0,
                },
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(warned(&sink), ["CSHARP_FOG", "CSHARP_TONE_MAPPING"]);
    for (fog_request, exposure) in [
        (fog(NativeFogMode::Exponential, 0.0, 0.0, f32::NAN), 1.0),
        (fog(NativeFogMode::Off, 0.0, 0.0, 0.0), f32::INFINITY),
    ] {
        let mut refusal = crate::operation_diagnostics::empty_receipt();
        let status = unsafe {
            if exposure.is_finite() {
                (api.camera_view.set_fog)(api.camera_view.context, &fog_request, &mut refusal)
            } else {
                (api.camera_view.set_tone_mapping)(
                    api.camera_view.context,
                    &NativeToneMappingRequest {
                        operator: NativeToneMappingOperator::Neutral,
                        exposure,
                    },
                    &mut refusal,
                )
            }
        };
        assert_eq!(status, 0);
        assert_eq!(
            crate::operation_diagnostics::receipt_codes(&refusal).len(),
            1
        );
    }
    assert_eq!(
        unsafe {
            (api.camera_view.set_fog)(
                api.camera_view.context,
                &fog(NativeFogMode::Off, 0.0, 0.0, 0.0),
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut call = services.finish_call().expect("fog off");
    let ops = last_of_each(&call.take_output().frames[0].ops);
    assert!(
        matches!(
            ops.as_slice(),
            [
                render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetToneMapping { tone_mapping }),
                render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetFog { fog: None }),
            ] if tone_mapping.exposure == -1.0
        ),
        "{ops:?}"
    );
}
