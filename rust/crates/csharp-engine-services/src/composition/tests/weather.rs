use super::*;

#[test]
fn the_wind_publishes_as_retained_environment_and_zero_strength_stills_it() {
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
    let set = |x, y, strength, gust, refusal| unsafe {
        (api.camera_view.set_wind)(
            api.camera_view.context,
            &NativeWindRequest {
                direction: NativeVec2 { x, y },
                strength,
                gust,
            },
            refusal,
        )
    };
    assert_eq!(set(3.0, 4.0, 1.5, 0.4, std::ptr::null_mut()), ABI_OK);
    let mut call = services.finish_call().expect("wind call");
    let selected = render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetWind {
        wind: Some(render_model::WindDescriptor {
            direction: [3.0, 4.0],
            strength: 1.5,
            gust: 0.4,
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
    let set = |x, y, strength, gust, refusal| unsafe {
        (api.camera_view.set_wind)(
            api.camera_view.context,
            &NativeWindRequest {
                direction: NativeVec2 { x, y },
                strength,
                gust,
            },
            refusal,
        )
    };
    // The ray-traced scene's instances lean in the wind: a direction or
    // gust that is not finite and an infinite strength are refused. A
    // direction without length leans nothing and a negative strength is
    // no wind.
    for (x, y, strength, gust) in [
        (1.0, 0.0, 1.0, f32::NAN),
        (f32::NAN, 0.0, 1.0, 0.0),
        (1.0, 0.0, f32::INFINITY, 0.0),
    ] {
        let mut refusal = empty_receipt();
        assert_eq!(set(x, y, strength, gust, &mut refusal), 0);
        assert_eq!(receipt_codes(&refusal), ["CSHARP_WIND"]);
    }
    for (x, y, strength) in [(0.0, 0.0, 1.0), (1.0, 0.0, -1.0)] {
        assert_eq!(set(x, y, strength, 0.0, std::ptr::null_mut()), ABI_OK);
    }
    assert_eq!(set(1.0, 0.0, 0.0, 0.5, std::ptr::null_mut()), ABI_OK);
    let mut call = services.finish_call().expect("still");
    assert_eq!(
        last_of_each(&call.take_output().frames[0].ops),
        [render_model::RenderDiff::Environment(
            render_model::EnvironmentOp::SetWind { wind: None }
        )]
    );
}

#[test]
fn precipitation_publishes_as_retained_environment_and_no_drops_stops_it() {
    use crate::operation_diagnostics::{empty_receipt, receipt_codes};
    let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
    let mut services = services_warning_to(&sink);
    let request = |drops, fall: f32, size, radius| NativePrecipitationRequest {
        drops,
        shape: NativePrecipitationShape::Flake,
        velocity: NativeVec3 {
            x: 1.0,
            y: fall,
            z: 0.0,
        },
        size,
        streak_seconds: 0.0,
        color: NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 0.8,
        },
        additive: true,
        radius,
        height: 10.0,
        pixel_size: 3.0,
    };
    services.begin_call(binding());
    let api = services.api();
    let set = |request: NativePrecipitationRequest, refusal| unsafe {
        (api.camera_view.set_precipitation)(api.camera_view.context, &request, refusal)
    };
    assert_eq!(
        set(request(5_000, -1.5, 0.1, 20.0), std::ptr::null_mut()),
        ABI_OK
    );
    let mut call = services.finish_call().expect("precipitation call");
    let selected =
        render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetPrecipitation {
            precipitation: Some(render_model::PrecipitationDescriptor {
                drops: 5_000,
                shape: render_model::PrecipitationShape::Flake,
                velocity: [1.0, -1.5, 0.0],
                size: 0.1,
                streak_seconds: 0.0,
                color: [1.0, 1.0, 1.0, 0.8],
                additive: true,
                radius: 20.0,
                height: 10.0,
                pixel_size: 3.0,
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
    let set = |request: NativePrecipitationRequest, refusal| unsafe {
        (api.camera_view.set_precipitation)(api.camera_view.context, &request, refusal)
    };
    // More drops than the draw holds and a value that is not finite are
    // refused and warn of nothing; finite values that reach only each
    // frame's world pass are drawn as given and warned of once.
    for refused in [
        request(300_000, -1.5, 0.1, 20.0),
        request(5_000, f32::NAN, 0.1, 20.0),
    ] {
        let mut refusal = empty_receipt();
        assert_eq!(set(refused, &mut refusal), 0);
        assert_eq!(receipt_codes(&refusal), ["CSHARP_PRECIPITATION"]);
    }
    assert!(warned(&sink).is_empty());
    for drawn in [
        request(5_000, -1.5, 0.0, 20.0),
        request(5_000, -1.5, 0.1, 0.5),
        NativePrecipitationRequest {
            pixel_size: -1.0,
            ..request(5_000, -1.5, 0.1, 20.0)
        },
    ] {
        assert_eq!(set(drawn, std::ptr::null_mut()), ABI_OK);
    }
    assert_eq!(warned(&sink), ["CSHARP_PRECIPITATION"]);
    assert_eq!(
        set(request(0, -1.5, 0.1, 20.0), std::ptr::null_mut()),
        ABI_OK
    );
    let mut call = services.finish_call().expect("stop");
    assert_eq!(
        last_of_each(&call.take_output().frames[0].ops),
        [render_model::RenderDiff::Environment(
            render_model::EnvironmentOp::SetPrecipitation {
                precipitation: None
            }
        )]
    );
}

#[test]
fn wetness_publishes_as_retained_environment_reads_back_and_zero_dries() {
    let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
    let mut services = services_warning_to(&sink);
    let read = |api: &NativeEngineApi| unsafe {
        let mut readout = NativeWetnessReadout::default();
        assert_eq!(
            (api.camera_view.read_wetness)(
                api.camera_view.context,
                &mut readout,
                std::ptr::null_mut()
            ),
            ABI_OK
        );
        (readout.wetness, readout.puddles, readout.frozen)
    };
    services.begin_call(binding());
    let api = services.api();
    assert_eq!(read(&api), (0.0, 0.0, 0.0));
    let set = |wetness, puddles, frozen, refusal| unsafe {
        (api.camera_view.set_wetness)(
            api.camera_view.context,
            &NativeWetnessRequest {
                wetness,
                puddles,
                frozen,
            },
            refusal,
        )
    };
    assert_eq!(set(0.7, 0.4, 1.5, std::ptr::null_mut()), ABI_OK);
    assert_eq!(read(&api), (0.7, 0.4, 1.0), "frozen clamps");
    let mut call = services.finish_call().expect("wetness call");
    let selected = render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetWetness {
        wetness: Some(render_model::WetnessDescriptor {
            wetness: 0.7,
            puddles: 0.4,
            frozen: 1.0,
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
    assert_eq!(read(&api), (0.7, 0.4, 1.0), "the wetness stays in force");
    let set = |wetness, puddles, frozen, refusal| unsafe {
        (api.camera_view.set_wetness)(
            api.camera_view.context,
            &NativeWetnessRequest {
                wetness,
                puddles,
                frozen,
            },
            refusal,
        )
    };
    // A NaN is refused: the retained description keeps it. Values past
    // 0 to 1 are clamped into it, so nothing is warned of.
    for (wetness, puddles, frozen) in [
        (f32::NAN, 0.0, 0.0),
        (0.5, f32::NAN, 0.0),
        (0.5, 0.5, f32::NAN),
    ] {
        let mut refusal = crate::operation_diagnostics::empty_receipt();
        assert_eq!(set(wetness, puddles, frozen, &mut refusal), 0);
        assert_eq!(
            crate::operation_diagnostics::receipt_codes(&refusal),
            ["CSHARP_WETNESS"]
        );
    }
    assert_eq!(read(&api), (0.7, 0.4, 1.0), "a refusal changes nothing");
    assert!(warned(&sink).is_empty());
    assert_eq!(set(0.0, 1.0, 1.0, std::ptr::null_mut()), ABI_OK);
    assert_eq!(read(&api), (0.0, 0.0, 0.0));
    let mut call = services.finish_call().expect("dry");
    assert_eq!(
        call.take_output().frames[0].ops,
        [render_model::RenderDiff::Environment(
            render_model::EnvironmentOp::SetWetness { wetness: None }
        )]
    );
}

#[test]
fn snow_publishes_as_retained_environment_reads_back_and_zero_clears() {
    let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
    let mut services = services_warning_to(&sink);
    let vec3 = |x, y, z| NativeVec3 { x, y, z };
    let read = |api: &NativeEngineApi| unsafe {
        let mut readout = NativeSnowReadout::default();
        assert_eq!(
            (api.camera_view.read_snow)(
                api.camera_view.context,
                &mut readout,
                std::ptr::null_mut()
            ),
            ABI_OK
        );
        readout
    };
    services.begin_call(binding());
    let api = services.api();
    assert_eq!(read(&api).amount, 0.0);
    let set = |amount, color, texels_per_metre, refusal| unsafe {
        (api.camera_view.set_snow)(
            api.camera_view.context,
            &NativeSnowRequest {
                amount,
                color,
                texels_per_metre,
            },
            refusal,
        )
    };
    assert_eq!(
        set(1.5, vec3(0.9, 0.9, 1.0), 32.0, std::ptr::null_mut()),
        ABI_OK
    );
    let readout = read(&api);
    assert_eq!(
        (readout.amount, readout.color.z, readout.texels_per_metre),
        (1.0, 1.0, 32.0),
        "the amount clamps and the cover reads back within the call"
    );
    let mut call = services.finish_call().expect("snow call");
    let selected = render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetSnow {
        snow: Some(render_model::SnowDescriptor {
            amount: 1.0,
            color: [0.9, 0.9, 1.0],
            texels_per_metre: 32.0,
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
    assert_eq!(read(&api).amount, 1.0, "the cover stays in force");
    let set = |amount, color, texels_per_metre, refusal| unsafe {
        (api.camera_view.set_snow)(
            api.camera_view.context,
            &NativeSnowRequest {
                amount,
                color,
                texels_per_metre,
            },
            refusal,
        )
    };
    // A value that is not finite is refused: the retained description
    // keeps it. Snow reaches only each frame's world pass, so a negative
    // colour is drawn as given and warned of.
    for (amount, color, texels) in [
        (f32::NAN, vec3(1.0, 1.0, 1.0), 0.0),
        (0.5, vec3(1.0, 1.0, 1.0), f32::INFINITY),
    ] {
        let mut refusal = crate::operation_diagnostics::empty_receipt();
        assert_eq!(set(amount, color, texels, &mut refusal), 0);
        assert_eq!(
            crate::operation_diagnostics::receipt_codes(&refusal),
            ["CSHARP_SNOW"]
        );
    }
    assert_eq!(read(&api).amount, 1.0, "a refusal changes nothing");
    assert!(warned(&sink).is_empty());
    assert_eq!(
        set(0.5, vec3(-1.0, 1.0, 1.0), 0.0, std::ptr::null_mut()),
        ABI_OK
    );
    assert_eq!(warned(&sink), ["CSHARP_SNOW"]);
    // No colour takes the Engine's snow white.
    assert_eq!(
        set(0.25, vec3(0.0, 0.0, 0.0), 0.0, std::ptr::null_mut()),
        ABI_OK
    );
    let readout = read(&api);
    assert_eq!(
        [readout.color.x, readout.color.y, readout.color.z],
        crate::camera_view::SNOW_WHITE
    );
    assert_eq!(
        set(0.0, vec3(1.0, 1.0, 1.0), 0.0, std::ptr::null_mut()),
        ABI_OK
    );
    assert_eq!(read(&api).amount, 0.0);
    let mut call = services.finish_call().expect("thaw");
    assert_eq!(
        last_of_each(&call.take_output().frames[0].ops),
        [render_model::RenderDiff::Environment(
            render_model::EnvironmentOp::SetSnow { snow: None }
        )]
    );
}
