use super::*;

#[test]
fn cloud_regions_publish_in_call_order_and_bad_ones_are_refused() {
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
    let region = |id, radius| NativeCloudRegionRequest {
        id,
        center: NativeVec2 { x: 100.0, y: -40.0 },
        radius,
        coverage: 0.9,
        darkness: 0.5,
        drift: NativeVec2 { x: 3.0, y: 0.0 },
        thickness: 6000.0,
        kind: NativeCloudKind::Cumulonimbus,
        rain: 0.0,
        glow: NativeVec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        session: Default::default(),
    };
    unsafe {
        let view = &api.camera_view;
        assert_eq!(
            (view.set_cloud_region)(view.context, &region(7, 800.0), std::ptr::null_mut()),
            ABI_OK
        );
        assert_eq!(
            (view.remove_cloud_region)(
                view.context,
                &NativeCloudRegionRemoval { id: 7 },
                std::ptr::null_mut()
            ),
            ABI_OK
        );
        let mut refusal = empty_receipt();
        assert_eq!(
            (view.set_cloud_region)(view.context, &region(8, 0.0), &mut refusal),
            0
        );
        assert_eq!(receipt_codes(&refusal), ["CSHARP_CLOUD_REGION"]);
    }
    let mut call = services.finish_call().expect("cloud call");
    let ops = &call.take_output().frames[0].ops;
    assert!(
        matches!(
            ops.as_slice(),
            [
                render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetCloudRegion { id: 7, region }),
                render_model::RenderDiff::Environment(render_model::EnvironmentOp::RemoveCloudRegion { id: 7 }),
            ] if region.center == [100.0, -40.0]
                && region.drift == [3.0, 0.0]
                && region.kind == render_model::CloudKind::Cumulonimbus
                && region.thickness == 6000.0
        ),
        "{ops:?}"
    );
}

/// The renderer keeps every region and draws the first 32 by id; the
/// product hears of it once, when a call leaves more than that set. A
/// call that swaps one region for another at the limit leaves none over.
#[test]
fn one_cloud_region_past_what_draws_is_published_and_warned_of_once() {
    let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
    let mut services = services_warning_to(&sink);
    let limit = render_model::CloudRegionDescriptor::MAX_REGIONS as u32;
    // The frame's operations of a call that sets `ids` and then removes
    // `removed`.
    let mut call = |ids: std::ops::Range<u32>, removed: Option<u32>| {
        services.begin_call(binding());
        let api = services.api();
        let view = &api.camera_view;
        for id in ids {
            let region = NativeCloudRegionRequest {
                id,
                center: NativeVec2 { x: 0.0, y: 0.0 },
                radius: 100.0,
                coverage: 1.0,
                darkness: 0.0,
                drift: NativeVec2 { x: 0.0, y: 0.0 },
                thickness: 0.0,
                kind: NativeCloudKind::Cumulus,
                rain: 0.0,
                glow: NativeVec3 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                },
                session: Default::default(),
            };
            let status =
                unsafe { (view.set_cloud_region)(view.context, &region, std::ptr::null_mut()) };
            assert_eq!(status, ABI_OK);
        }
        if let Some(id) = removed {
            let status = unsafe {
                (view.remove_cloud_region)(
                    view.context,
                    &NativeCloudRegionRemoval { id },
                    std::ptr::null_mut(),
                )
            };
            assert_eq!(status, ABI_OK);
        }
        let mut call = services.finish_call().expect("cloud call");
        call.take_output().frames[0].ops.len()
    };
    call(0..limit, None);
    // Placing a live region again is not one more.
    call(0..1, None);
    call(limit..limit + 1, Some(0));
    assert!(warned(&sink).is_empty());
    assert_eq!(call(limit + 1..limit + 3, None), 2, "both are published");
    assert_eq!(warned(&sink), ["CSHARP_CLOUD_REGION_LIMIT"]);
    call(limit + 3..limit + 4, None);
    assert_eq!(warned(&sink).len(), 1, "it is warned of once");
}

/// Black lights are kept and none of the eight that draw.
#[test]
fn a_ninth_light_within_the_clouds_is_warned_of_and_a_black_one_is_not() {
    let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
    let mut services = services_warning_to(&sink);
    let mut set = |id: u32, bright: f32| {
        services.begin_call(binding());
        let view = &services.api().camera_view;
        let light = NativeCloudLightRequest {
            id,
            center: NativeVec2 { x: 0.0, y: 0.0 },
            reach: 2000.0,
            color: NativeVec3 {
                x: bright,
                y: bright,
                z: bright,
            },
            height: 0.0,
            session: Default::default(),
        };
        let status = unsafe { (view.set_cloud_light)(view.context, &light, std::ptr::null_mut()) };
        assert_eq!(status, ABI_OK);
        let mut call = services.finish_call().expect("cloud call");
        assert_eq!(call.take_output().frames[0].ops.len(), 1);
    };
    (0..8).for_each(|id| set(id, 1.0));
    set(8, 0.0);
    assert!(warned(&sink).is_empty());
    set(8, 1.0);
    assert_eq!(warned(&sink), ["CSHARP_CLOUD_LIGHT_LIMIT"]);
}

#[test]
fn clouds_publish_as_retained_environment_and_zero_coverage_keeps_the_layer_for_regions() {
    use crate::operation_diagnostics::{empty_receipt, receipt_codes};
    let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
    let mut services = services_warning_to(&sink);
    let request = |coverage, drift: f32, altitude, scale, red| NativeCloudsRequest {
        coverage,
        drift: NativeVec2 { x: drift, y: 2.0 },
        altitude,
        scale,
        color: NativeVec3 {
            x: red,
            y: 1.0,
            z: 1.0,
        },
        thickness: 0.0,
        kind: NativeCloudKind::Cumulus,
        twilight_degrees: 0.0,
        pixel_metres: 0.0,
        shade_steps: 0,
        edge_sharpness: 0.0,
        detail_erosion: 0.0,
        wisps: 0.0,
        session: Default::default(),
    };
    services.begin_call(binding());
    let api = services.api();
    let set = |request: NativeCloudsRequest, refusal| unsafe {
        (api.camera_view.set_clouds)(api.camera_view.context, &request, refusal)
    };
    assert_eq!(
        set(request(0.6, 8.0, 1500.0, 600.0, 1.0), std::ptr::null_mut()),
        ABI_OK
    );
    let mut call = services.finish_call().expect("clouds call");
    let selected = render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetClouds {
        clouds: Some(render_model::CloudsDescriptor {
            coverage: 0.6,
            drift: [8.0, 2.0],
            altitude: 1500.0,
            scale: 600.0,
            color: [1.0; 3],
            thickness: 0.0,
            kind: render_model::CloudKind::Cumulus,
            twilight_degrees: 0.0,
            pixel_metres: 0.0,
            shade_steps: 0,
            edge_sharpness: 0.0,
            detail_erosion: 0.0,
            ..Default::default()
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
    let set = |request: NativeCloudsRequest, refusal| unsafe {
        (api.camera_view.set_clouds)(api.camera_view.context, &request, refusal)
    };
    // What the cloud and fog histories would keep is refused, and warns
    // of nothing.
    for refused in [
        request(f32::NAN, 8.0, 1500.0, 600.0, 1.0),
        request(0.5, f32::NAN, 1500.0, 600.0, 1.0),
        request(0.5, 8.0, 1500.0, 0.0, 1.0),
        NativeCloudsRequest {
            twilight_degrees: f32::NAN,
            ..request(0.5, 8.0, 1500.0, 600.0, 1.0)
        },
        NativeCloudsRequest {
            edge_sharpness: f32::INFINITY,
            ..request(0.5, 8.0, 1500.0, 600.0, 1.0)
        },
        NativeCloudsRequest {
            detail_erosion: f32::NAN,
            ..request(0.5, 8.0, 1500.0, 600.0, 1.0)
        },
    ] {
        let mut refusal = empty_receipt();
        assert_eq!(set(refused, &mut refusal), 0);
        assert_eq!(receipt_codes(&refusal), ["CSHARP_CLOUDS"]);
    }
    assert!(warned(&sink).is_empty());
    // A finite altitude at 0, a negative scale or colour is drawn as given
    // and warned of once; a negative twilight, cell size or edge
    // sharpness is that part's none or default.
    for drawn in [
        request(0.5, 8.0, 0.0, 600.0, 1.0),
        request(0.5, 8.0, 1500.0, -1.0, 1.0),
        request(0.5, 8.0, 1500.0, 600.0, -1.0),
        NativeCloudsRequest {
            twilight_degrees: -1.0,
            ..request(0.5, 8.0, 1500.0, 600.0, 1.0)
        },
        NativeCloudsRequest {
            pixel_metres: -1.0,
            ..request(0.5, 8.0, 1500.0, 600.0, 1.0)
        },
        NativeCloudsRequest {
            edge_sharpness: -1.0,
            ..request(0.5, 8.0, 1500.0, 600.0, 1.0)
        },
    ] {
        assert_eq!(set(drawn, std::ptr::null_mut()), ABI_OK);
    }
    assert_eq!(warned(&sink), ["CSHARP_CLOUDS"]);
    assert_eq!(
        set(request(0.0, 8.0, 1500.0, 600.0, 1.0), std::ptr::null_mut()),
        ABI_OK
    );
    // Coverage 0 draws no layer; its settings and twilight still reach
    // the cloud regions under it.
    let mut call = services.finish_call().expect("clear");
    assert_eq!(
        last_of_each(&call.take_output().frames[0].ops),
        [render_model::RenderDiff::Environment(
            render_model::EnvironmentOp::SetClouds {
                clouds: Some(render_model::CloudsDescriptor {
                    coverage: 0.0,
                    drift: [8.0, 2.0],
                    altitude: 1500.0,
                    scale: 600.0,
                    color: [1.0; 3],
                    thickness: 0.0,
                    kind: render_model::CloudKind::Cumulus,
                    twilight_degrees: 0.0,
                    pixel_metres: 0.0,
                    shade_steps: 0,
                    edge_sharpness: 0.0,
                    detail_erosion: 0.0,
                    ..Default::default()
                }),
            }
        )]
    );
}
