use super::*;

#[test]
fn volumetric_fog_and_fog_volumes_publish_in_call_order_and_bad_values_are_refused() {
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
    let vec3 = |x, y, z| NativeVec3 { x, y, z };
    let medium = |density, distance| NativeVolumetricFogRequest {
        density,
        albedo: vec3(0.9, 0.9, 0.9),
        anisotropy: 0.5,
        base_height: 0.0,
        falloff_height: 20.0,
        distance,
        ambient: 1.0,
    };
    let volume = |id, density| NativeFogVolumeRequest {
        id,
        shape: NativeFogVolumeShape::Box,
        center: vec3(1.0, 2.0, 3.0),
        half_extents: vec3(4.0, 2.0, 4.0),
        yaw_degrees: 30.0,
        density,
        albedo: vec3(0.8, 0.8, 0.8),
        emission: vec3(0.0, 0.0, 0.0),
        edge: 0.3,
        noise_scale: 2.0,
        noise_strength: 0.5,
        noise_velocity: vec3(1.0, 0.0, 0.0),
    };
    unsafe {
        let view = &api.camera_view;
        assert_eq!(
            (view.set_volumetric_fog)(view.context, &medium(0.02, 96.0), std::ptr::null_mut()),
            ABI_OK
        );
        assert_eq!(
            (view.set_fog_volume)(view.context, &volume(3, 0.5), std::ptr::null_mut()),
            ABI_OK
        );
        assert_eq!(
            (view.remove_fog_volume)(
                view.context,
                &NativeFogVolumeRemoval { id: 3 },
                std::ptr::null_mut()
            ),
            ABI_OK
        );
        let mut refusal = empty_receipt();
        assert_eq!(
            (view.set_volumetric_fog)(view.context, &medium(0.02, 0.0), &mut refusal),
            0
        );
        assert_eq!(receipt_codes(&refusal), ["CSHARP_VOLUMETRIC_FOG"]);
        let mut refusal = empty_receipt();
        assert_eq!(
            (view.set_fog_volume)(view.context, &volume(4, f32::INFINITY), &mut refusal),
            0
        );
        assert_eq!(receipt_codes(&refusal), ["CSHARP_FOG_VOLUME"]);
    }
    let mut call = services.finish_call().expect("fog call");
    let ops = &call.take_output().frames[0].ops;
    assert!(
        matches!(
            ops.as_slice(),
            [
                render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetVolumetricFog { fog }),
                render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetFogVolume { id: 3, volume }),
                render_model::RenderDiff::Environment(render_model::EnvironmentOp::RemoveFogVolume { id: 3 }),
            ] if fog.density == 0.02 && fog.falloff_height == 20.0
                && volume.half_extents == [4.0, 2.0, 4.0]
                && volume.shape == render_model::FogVolumeShape::Box
        ),
        "{ops:?}"
    );
}

/// Fog regions and stirrers publish in call order; a region with too
/// many cells along an axis and a stirrer without a radius are refused.
#[test]
fn fog_regions_and_stirrers_publish_in_call_order_and_bad_values_are_refused() {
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
    let vec3 = |x, y, z| NativeVec3 { x, y, z };
    // A 30 x 6 x 4 m sump at quarter-metre cells: 120 x 24 x 16.
    let region = |id, cell_size| NativeFogRegionRequest {
        id,
        center: vec3(0.0, 3.0, 0.0),
        half_extents: vec3(15.0, 3.0, 2.0),
        yaw_degrees: 0.0,
        cell_size,
        density: 0.6,
        albedo: vec3(0.6, 0.6, 0.65),
        emission: vec3(0.0, 0.0, 0.0),
        edge: 2.0,
        noise_scale: 1.5,
        noise_strength: 0.5,
        current: vec3(0.3, 0.0, 0.0),
        settle_seconds: 3.0,
    };
    let stirrer = |id, radius| NativeFogStirrerRequest {
        id,
        position: vec3(-10.0, 1.0, 0.0),
        velocity: vec3(3.0, 0.0, 0.0),
        radius,
        push: 0.8,
        clear: 1.5,
        outward: 0.0,
    };
    unsafe {
        let view = &api.camera_view;
        assert_eq!(
            (view.set_fog_region)(view.context, &region(1, 0.25), std::ptr::null_mut()),
            ABI_OK
        );
        assert_eq!(
            (view.set_fog_stirrer)(view.context, &stirrer(7, 0.6), std::ptr::null_mut()),
            ABI_OK
        );
        assert_eq!(
            (view.remove_fog_stirrer)(
                view.context,
                &NativeFogStirrerRemoval { id: 7 },
                std::ptr::null_mut()
            ),
            ABI_OK
        );
        assert_eq!(
            (view.remove_fog_region)(
                view.context,
                &NativeFogRegionRemoval { id: 1 },
                std::ptr::null_mut()
            ),
            ABI_OK
        );
        let cells = [NativeFogCell {
            flow: vec3(0.1, 0.0, 0.0),
            density: 2.5,
        }; 8];
        let field = |cells_len| NativeFogFieldRequest {
            id: 1,
            cells_x: 2,
            cells_y: 2,
            cells_z: 2,
            ease_seconds: 0.25,
            cells: cells.as_ptr(),
            cells_len,
        };
        assert_eq!(
            (view.set_fog_field)(view.context, &field(8), std::ptr::null_mut()),
            ABI_OK
        );
        let mut refusal = empty_receipt();
        assert_eq!(
            (view.set_fog_field)(view.context, &field(7), &mut refusal),
            0
        );
        assert_eq!(receipt_codes(&refusal), ["CSHARP_FOG_FIELD"]);
        assert_eq!(
            (view.remove_fog_field)(
                view.context,
                &NativeFogFieldRemoval { id: 1 },
                std::ptr::null_mut()
            ),
            ABI_OK
        );
        // 30 m at 0.2 m is 150 cells along x.
        let mut refusal = empty_receipt();
        assert_eq!(
            (view.set_fog_region)(view.context, &region(2, 0.2), &mut refusal),
            0
        );
        assert_eq!(receipt_codes(&refusal), ["CSHARP_FOG_REGION"]);
        let mut refusal = empty_receipt();
        assert_eq!(
            (view.set_fog_stirrer)(view.context, &stirrer(8, f32::NAN), &mut refusal),
            0
        );
        assert_eq!(receipt_codes(&refusal), ["CSHARP_FOG_STIRRER"]);
    }
    let mut call = services.finish_call().expect("fog call");
    let ops = &call.take_output().frames[0].ops;
    assert!(
        matches!(
            ops.as_slice(),
            [
                render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetFogRegion { id: 1, region }),
                render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetFogStirrer { id: 7, stirrer }),
                render_model::RenderDiff::Environment(render_model::EnvironmentOp::RemoveFogStirrer { id: 7 }),
                render_model::RenderDiff::Environment(render_model::EnvironmentOp::RemoveFogRegion { id: 1 }),
                render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetFogField { id: 1, field }),
                render_model::RenderDiff::Environment(render_model::EnvironmentOp::RemoveFogField { id: 1 }),
            ] if field.rest.0 == [[0.1, 0.0, 0.0, 2.5]; 8] && region.cells() == [120, 24, 16] && region.edge == 1.0
                && stirrer.clear == 1.0 && stirrer.velocity == [3.0, 0.0, 0.0]
        ),
        "{ops:?}"
    );
}
