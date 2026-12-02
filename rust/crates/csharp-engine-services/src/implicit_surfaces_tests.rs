use super::{api as implicit_api, RuntimeImplicitBridge};
use crate::{
    appearance::{self, RuntimeAppearanceBridge},
    composition::ABI_OK,
};
use csharp_engine_abi::*;
use render_projection::RuntimeAppearanceCatalog;
use std::collections::BTreeMap;

fn opaque_material() -> NativeMaterialRequest {
    NativeMaterialRequest {
        texture_scale: NativeVec2::default(),
        texture_offset: NativeVec2::default(),
        stochastic_tiling: 0.0,
        shader: Default::default(),
        triplanar_sharpness: 0.0,
        color: NativeColor {
            r: 0.35,
            g: 0.55,
            b: 0.2,
            a: 1.0,
        },
        texture: NativeRenderResourceReference::default(),
        roughness: 0.85,
        metalness: 0.0,
        normal_map: NativeRenderResourceReference::default(),
        normal_scale: 1.0,
        texture_tint: NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        },
        emission_color: NativeVec3::default(),
        emission_intensity: 0.0,
        double_sided: false,
        alpha_mode: NativeMaterialAlphaMode::Opaque,
        alpha_cutoff: 0.5,
        emission_map: Default::default(),
        occlusion_map: Default::default(),
        orm_map: Default::default(),
        occlusion_strength: 0.0,
        unlit: false,
        flat_shading: false,
        keep_dry: false,
        sinks_under_snow: false,
        billboard: Default::default(),
        wind_bend: 0.0,
        wind_flutter: 0.0,
        water: Default::default(),
        translucent_shadow: false,
        screen_reflection: 0.0,
    }
}

fn fact(object_id: u64, appearance: NativeAppearanceHandle) -> NativeAppearanceFact {
    NativeAppearanceFact {
        object_id,
        has_parent_object: false,
        parent_object_id: 0,
        transform: NativeTransform {
            translation: NativeVec3::default(),
            rotation: NativeQuat {
                w: 1.0,
                ..NativeQuat::default()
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
fn native_implicit_mesh_generation_keeps_renderer_owners_alive_until_released() {
    let mut appearance =
        RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    let mut implicit = RuntimeImplicitBridge::new();

    appearance.begin_call();
    implicit.begin_call();
    let api = implicit_api(&mut implicit, &mut appearance);
    let appearance_context = (&mut appearance as *mut RuntimeAppearanceBridge).cast();

    let mut material = NativeMaterialHandle::default();
    assert_eq!(
        unsafe {
            appearance::create_material(
                appearance_context,
                opaque_material(),
                &mut material,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );

    let mut field = NativeImplicitFieldHandle { value: 0 };
    assert_eq!(
        unsafe { (api.create_field)(api.context, &mut field, std::ptr::null_mut()) },
        ABI_OK
    );
    let mut sphere = NativeImplicitNode { value: 0 };
    assert_eq!(
        unsafe {
            (api.add_sphere)(
                api.context,
                NativeImplicitSphereRequest {
                    field,
                    center: NativeVec3::default(),
                    radius: 0.8,
                },
                &mut sphere,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut opening = NativeImplicitNode { value: 0 };
    assert_eq!(
        unsafe {
            (api.add_box)(
                api.context,
                NativeImplicitBoxRequest {
                    field,
                    minimum: NativeVec3 {
                        x: -0.2,
                        y: -1.0,
                        z: -1.0,
                    },
                    maximum: NativeVec3 {
                        x: 0.2,
                        y: 1.0,
                        z: 1.0,
                    },
                },
                &mut opening,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut carved = NativeImplicitNode { value: 0 };
    assert_eq!(
        unsafe {
            (api.difference)(
                api.context,
                NativeImplicitBinaryRequest {
                    field,
                    left: sphere,
                    right: opening,
                },
                &mut carved,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );

    // The region makes the opt-in spacing exercise the surface-material path,
    // rather than merely accepting an unused option.
    let material_regions = [NativeImplicitMaterialRegion {
        node: sphere,
        material,
    }];
    let mut mesh = NativeMeshResourceHandle::default();
    let mut generate_error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
    assert_eq!(
        unsafe {
            (api.generate)(
                api.context,
                &NativeImplicitGenerateRequest {
                    field,
                    source: carved,
                    minimum: NativeVec3 {
                        x: -1.0,
                        y: -1.0,
                        z: -1.0,
                    },
                    maximum: NativeVec3 {
                        x: 1.0,
                        y: 1.0,
                        z: 1.0,
                    },
                    cell_size: 0.16,
                    crease_angle_degrees: 35.0,
                    uv_scale: 1.0,
                    texture_mapping: NativeImplicitTextureMapping::default(),
                    default_material: material,
                    regions: material_regions.as_ptr(),
                    regions_len: material_regions.len(),
                    material_boundary_mode: NativeImplicitMaterialBoundaryMode::Interpolated,
                    material_sample_spacing: 0.001,
                    max_extraction_vertices: 0,
                    max_extraction_triangles: 0,
                },
                &mut mesh,
                &mut generate_error,
            )
        },
        0
    );
    assert_eq!(generate_error.diagnostics_len, 1);
    let diagnostic = unsafe { &*generate_error.diagnostics };
    let message =
        unsafe { std::slice::from_raw_parts(diagnostic.message.bytes, diagnostic.message.len) };
    assert!(std::str::from_utf8(message)
        .unwrap()
        .contains("budget exceeded"));
    assert_eq!(mesh.value, 0, "failed extraction never publishes a mesh");
    let mut bounded_request = NativeImplicitGenerateRequest {
        field,
        source: carved,
        minimum: NativeVec3 {
            x: -1.0,
            y: -1.0,
            z: -1.0,
        },
        maximum: NativeVec3 {
            x: 1.0,
            y: 1.0,
            z: 1.0,
        },
        cell_size: 0.16,
        crease_angle_degrees: 35.0,
        uv_scale: 1.0,
        texture_mapping: NativeImplicitTextureMapping::default(),
        default_material: material,
        regions: material_regions.as_ptr(),
        regions_len: material_regions.len(),
        material_boundary_mode: NativeImplicitMaterialBoundaryMode::Interpolated,
        material_sample_spacing: 0.08,
        max_extraction_vertices: 0,
        max_extraction_triangles: 1,
    };
    assert_ne!(
        unsafe {
            (api.generate)(
                api.context,
                &bounded_request,
                &mut mesh,
                &mut generate_error,
            )
        },
        ABI_OK
    );
    assert_eq!(mesh.value, 0);
    bounded_request.max_extraction_triangles = 10_000;
    // A caught budget rejection must allow successful generation and the
    // appearance/implicit callback commit below, without restarting the host.
    assert_eq!(
        unsafe {
            (api.generate)(
                api.context,
                &bounded_request,
                &mut mesh,
                &mut generate_error,
            )
        },
        ABI_OK
    );
    let mut generation = NativeImplicitGenerationReadout {
        node_count: 0,
        vertices: 0,
        triangles: 0,
        material_groups: 0,
        octree_depth: 0,
        sample_spacing: 0.0,
        generation_seconds: 0.0,
        reoriented_triangles: 0,
        degenerate_triangles: 0,
        boundary_edges: 0,
        non_manifold_edges: 0,
        inconsistent_winding_edges: 0,
        bounded_leaf_vertices: 0,
    };
    assert_eq!(
        unsafe { (api.read_generation)(api.context, field, &mut generation, std::ptr::null_mut()) },
        ABI_OK
    );
    assert!(generation.vertices > 0 && generation.triangles > 0);
    assert_eq!(generation.material_groups, 1);
    assert_eq!(generation.boundary_edges, 0);
    assert_eq!(generation.non_manifold_edges, 0);
    assert_eq!(generation.inconsistent_winding_edges, 0);
    assert_eq!(generate_error.diagnostics_len, 0);

    let mut first = NativeAppearanceHandle::default();
    let mut second = NativeAppearanceHandle::default();
    assert_eq!(
        unsafe {
            appearance::create_mesh_appearance(
                appearance_context,
                mesh,
                &mut first,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(
        unsafe {
            appearance::create_mesh_appearance(
                appearance_context,
                mesh,
                &mut second,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let facts = [fact(1, first), fact(2, second)];
    assert_eq!(
        unsafe {
            appearance::publish_appearance_snapshot(
                appearance_context,
                facts.as_ptr(),
                facts.len(),
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut presentation = NativePresentationReadout::default();
    assert_eq!(
        unsafe {
            appearance::read_presentation(
                appearance_context,
                &mut presentation,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(presentation.retained_object_count, 2);
    assert_eq!(presentation.appearance_count, 2);
    assert_eq!(presentation.material_count, 1);
    assert_eq!(presentation.resource_count, 1);

    let initial_appearance = appearance.take_staged_call();
    assert!(
        !initial_appearance.render_frames().is_empty(),
        "facts emit a retained frame"
    );
    let initial_implicit = implicit.take_call().expect("initial implicit call");
    appearance.commit(initial_appearance);
    implicit.commit_call(initial_implicit);

    // Removing the authoring field is independent from the copied, retained
    // mesh resource and its two consumer appearances.
    appearance.begin_call();
    implicit.begin_call();
    let api = implicit_api(&mut implicit, &mut appearance);
    assert_eq!(
        unsafe { (api.destroy_field)(api.context, field, std::ptr::null_mut()) },
        ABI_OK
    );
    let after_field_appearance = appearance.take_staged_call();
    let after_field_implicit = implicit.take_call().expect("field destruction commits");
    appearance.commit(after_field_appearance);
    implicit.commit_call(after_field_implicit);

    appearance.begin_call();
    implicit.begin_call();
    let appearance_context = (&mut appearance as *mut RuntimeAppearanceBridge).cast();
    assert_eq!(
        unsafe {
            appearance::destroy_mesh_resource(appearance_context, mesh, std::ptr::null_mut())
        },
        0,
        "a mesh cannot be released while either appearance still owns it"
    );
    // ABI failures mark the product call as failed. Start a clean staged call
    // before ordinary teardown so the expected rejection cannot poison it.
    appearance.end_call();
    implicit.end_call();

    appearance.begin_call();
    implicit.begin_call();
    let appearance_context = (&mut appearance as *mut RuntimeAppearanceBridge).cast();
    assert_eq!(
        unsafe {
            appearance::publish_appearance_snapshot(
                appearance_context,
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(
        unsafe { appearance::destroy_appearance(appearance_context, first, std::ptr::null_mut()) },
        ABI_OK
    );
    assert_eq!(
        unsafe { appearance::destroy_appearance(appearance_context, second, std::ptr::null_mut()) },
        ABI_OK
    );
    assert_eq!(
        unsafe {
            appearance::destroy_mesh_resource(appearance_context, mesh, std::ptr::null_mut())
        },
        ABI_OK
    );
    assert_eq!(
        unsafe { appearance::destroy_material(appearance_context, material, std::ptr::null_mut()) },
        ABI_OK
    );
    let cleanup_appearance = appearance.take_staged_call();
    let cleanup_implicit = implicit.take_call().expect("cleanup implicit call");
    appearance.commit(cleanup_appearance);
    implicit.commit_call(cleanup_implicit);
}

#[test]
fn generation_takes_any_region_count_and_samples_spacing_only_for_interpolated_boundaries() {
    const REGIONS: usize = 300;
    let mut appearance =
        RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    let mut implicit = RuntimeImplicitBridge::new();
    appearance.begin_call();
    implicit.begin_call();
    let api = implicit_api(&mut implicit, &mut appearance);
    let appearance_context = (&mut appearance as *mut RuntimeAppearanceBridge).cast();
    let mut field = NativeImplicitFieldHandle { value: 0 };
    assert_eq!(
        unsafe { (api.create_field)(api.context, &mut field, std::ptr::null_mut()) },
        ABI_OK
    );
    let mut sphere = NativeImplicitNode { value: 0 };
    assert_eq!(
        unsafe {
            (api.add_sphere)(
                api.context,
                NativeImplicitSphereRequest {
                    field,
                    center: NativeVec3::default(),
                    radius: 0.8,
                },
                &mut sphere,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut default_material = NativeMaterialHandle::default();
    assert_eq!(
        unsafe {
            appearance::create_material(
                appearance_context,
                opaque_material(),
                &mut default_material,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    // Slabs across the sphere, each with its own material, so material slots
    // run past 255.
    let width = 1.6 / REGIONS as f32;
    let regions: Vec<_> = (0..REGIONS)
        .map(|index| {
            let mut material = NativeMaterialHandle::default();
            assert_eq!(
                unsafe {
                    appearance::create_material(
                        appearance_context,
                        opaque_material(),
                        &mut material,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            let mut node = NativeImplicitNode { value: 0 };
            let low = -0.8 + width * index as f32;
            assert_eq!(
                unsafe {
                    (api.add_box)(
                        api.context,
                        NativeImplicitBoxRequest {
                            field,
                            minimum: NativeVec3 {
                                x: low,
                                y: -1.0,
                                z: -1.0,
                            },
                            maximum: NativeVec3 {
                                x: low + width,
                                y: 1.0,
                                z: 1.0,
                            },
                        },
                        &mut node,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            NativeImplicitMaterialRegion { node, material }
        })
        .collect();
    let request = |mode, spacing| NativeImplicitGenerateRequest {
        field,
        source: sphere,
        minimum: NativeVec3 {
            x: -1.0,
            y: -1.0,
            z: -1.0,
        },
        maximum: NativeVec3 {
            x: 1.0,
            y: 1.0,
            z: 1.0,
        },
        cell_size: 0.08,
        crease_angle_degrees: 35.0,
        uv_scale: 1.0,
        texture_mapping: NativeImplicitTextureMapping::default(),
        default_material,
        regions: regions.as_ptr(),
        regions_len: regions.len(),
        material_boundary_mode: mode,
        material_sample_spacing: spacing,
        max_extraction_vertices: 0,
        max_extraction_triangles: 0,
    };
    let generate = |api: &NativeImplicitSurfacesApi, request: &NativeImplicitGenerateRequest| {
        let mut mesh = NativeMeshResourceHandle::default();
        let mut receipt = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        let status = unsafe { (api.generate)(api.context, request, &mut mesh, &mut receipt) };
        let message = (receipt.diagnostics_len > 0).then(|| unsafe {
            let diagnostic = &*receipt.diagnostics;
            String::from_utf8_lossy(std::slice::from_raw_parts(
                diagnostic.message.bytes,
                diagnostic.message.len,
            ))
            .into_owned()
        });
        assert_eq!(status, ABI_OK, "{message:?}");
        assert_ne!(mesh.value, 0);
        let mut generation = unsafe { std::mem::zeroed::<NativeImplicitGenerationReadout>() };
        assert_eq!(
            unsafe {
                (api.read_generation)(api.context, field, &mut generation, std::ptr::null_mut())
            },
            ABI_OK
        );
        generation
    };

    // Centroid boundaries take no sampling, whatever the spacing, so the
    // spacing changes nothing.
    let centroid = generate(
        &api,
        &request(NativeImplicitMaterialBoundaryMode::Centroid, 0.0),
    );
    assert!(
        centroid.material_groups > 255,
        "{} groups",
        centroid.material_groups
    );
    let centroid_spaced = generate(
        &api,
        &request(NativeImplicitMaterialBoundaryMode::Centroid, 0.01),
    );
    assert_eq!(
        (
            centroid_spaced.vertices,
            centroid_spaced.triangles,
            centroid_spaced.material_groups
        ),
        (
            centroid.vertices,
            centroid.triangles,
            centroid.material_groups
        )
    );
    // Interpolated boundaries sample only a positive spacing.
    let interpolated = generate(
        &api,
        &request(NativeImplicitMaterialBoundaryMode::Interpolated, 0.0),
    );
    for spacing in [-1.0, f32::NAN] {
        let unsampled = generate(
            &api,
            &request(NativeImplicitMaterialBoundaryMode::Interpolated, spacing),
        );
        assert_eq!(
            (unsampled.vertices, unsampled.triangles),
            (interpolated.vertices, interpolated.triangles)
        );
    }
    appearance.end_call();
    implicit.end_call();
}

#[test]
fn native_sampled_volume_copies_snapshots_and_invalidates_stale_generation() {
    let mut appearance =
        RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    let mut implicit = RuntimeImplicitBridge::new();

    appearance.begin_call();
    implicit.begin_call();
    let api = implicit_api(&mut implicit, &mut appearance);
    let appearance_context = (&mut appearance as *mut RuntimeAppearanceBridge).cast();

    let mut material = NativeMaterialHandle::default();
    assert_eq!(
        unsafe {
            appearance::create_material(
                appearance_context,
                opaque_material(),
                &mut material,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut field = NativeImplicitFieldHandle { value: 0 };
    assert_eq!(
        unsafe { (api.create_field)(api.context, &mut field, std::ptr::null_mut()) },
        ABI_OK
    );
    let mut sphere = NativeImplicitNode { value: 0 };
    assert_eq!(
        unsafe {
            (api.add_sphere)(
                api.context,
                NativeImplicitSphereRequest {
                    field,
                    center: NativeVec3::default(),
                    radius: 0.65,
                },
                &mut sphere,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );

    let mut volume = NativeSampledVolumeHandle::default();
    let mut receipt = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
    assert_eq!(
        unsafe {
            (api.create_sampled_volume)(
                api.context,
                NativeSampledVolumeCreateRequest {
                    origin: NativeVec3 {
                        x: -1.0,
                        y: -1.0,
                        z: -1.0,
                    },
                    spacing: 0.5,
                    width: 5,
                    height: 5,
                    depth: 5,
                    initial_value: 1.0,
                    max_samples: 0,
                },
                &mut volume,
                &mut receipt,
            )
        },
        ABI_OK
    );
    assert_ne!(volume.value, 0);
    let mut descriptor = unsafe { std::mem::zeroed::<NativeSampledVolumeDescriptor>() };
    assert_eq!(
        unsafe {
            (api.describe_sampled_volume)(api.context, volume, &mut descriptor, &mut receipt)
        },
        ABI_OK
    );
    assert_eq!(
        [descriptor.width, descriptor.height, descriptor.depth],
        [5; 3]
    );
    assert_eq!(descriptor.revision, 0);

    let edited = [NativeDensitySample { value: -0.25 }];
    let write = NativeSampledVolumeWriteRequest {
        volume,
        start: 0,
        samples: edited.as_ptr(),
        samples_len: edited.len(),
    };
    assert_eq!(
        unsafe { (api.write_sampled_volume)(api.context, &write, &mut receipt) },
        ABI_OK
    );
    let mut snapshot = unsafe { std::mem::zeroed::<NativeDensitySnapshotResult>() };
    assert_eq!(
        unsafe {
            (api.read_sampled_volume)(
                api.context,
                NativeSampledVolumeReadRequest {
                    volume,
                    start: 0,
                    count: 1,
                },
                &mut snapshot,
                &mut receipt,
            )
        },
        ABI_OK
    );
    assert_eq!(snapshot.descriptor.revision, 1);
    assert_eq!(unsafe { (*snapshot.samples).value }, -0.25);

    assert_eq!(
        unsafe {
            (api.rasterize_sampled_volume)(
                api.context,
                NativeSampledVolumeRasterizeRequest {
                    volume,
                    field,
                    source: sphere,
                },
                &mut receipt,
            )
        },
        ABI_OK
    );
    let mut density = NativeDensitySample { value: 0.0 };
    assert_eq!(
        unsafe {
            (api.sample_sampled_volume)(
                api.context,
                NativeSampledVolumeSampleRequest {
                    volume,
                    position: NativeVec3::default(),
                },
                &mut density,
                &mut receipt,
            )
        },
        ABI_OK
    );
    assert!(density.value < 0.0);

    let generate = NativeSampledVolumeGenerateRequest {
        volume,
        field,
        isovalue: 0.0,
        crease_angle_degrees: 35.0,
        uv_scale: 1.0,
        default_material: material,
        regions: std::ptr::null(),
        regions_len: 0,
        material_boundary_mode: NativeImplicitMaterialBoundaryMode::Centroid,
        material_sample_spacing: 0.0,
        ..whole_volume_request(volume, field, material)
    };
    let mut mesh = NativeMeshResourceHandle::default();
    assert_eq!(
        unsafe { (api.generate_sampled_volume)(api.context, &generate, &mut mesh, &mut receipt) },
        ABI_OK
    );
    assert_ne!(mesh.value, 0);
    let mut generation = unsafe { std::mem::zeroed::<NativeImplicitGenerationReadout>() };
    assert_eq!(
        unsafe {
            (api.read_sampled_volume_generation)(api.context, volume, &mut generation, &mut receipt)
        },
        ABI_OK
    );
    assert!(generation.vertices > 0 && generation.triangles > 0);

    assert_eq!(
        unsafe { (api.write_sampled_volume)(api.context, &write, &mut receipt) },
        ABI_OK
    );
    assert_eq!(
        unsafe {
            (api.read_sampled_volume_generation)(api.context, volume, &mut generation, &mut receipt)
        },
        0
    );
    assert_ne!(receipt.diagnostics_len, 0);
    let retained = implicit
        .take_call()
        .expect("expected generation readout rejection leaves the call usable");
    implicit.commit_call(retained);
    appearance.end_call();
}

/// A whole-volume request with the default limits and no per-sample materials.
fn whole_volume_request(
    volume: NativeSampledVolumeHandle,
    field: NativeImplicitFieldHandle,
    material: NativeMaterialHandle,
) -> NativeSampledVolumeGenerateRequest {
    NativeSampledVolumeGenerateRequest {
        volume,
        field,
        isovalue: 0.0,
        crease_angle_degrees: 35.0,
        uv_scale: 1.0,
        default_material: material,
        regions: std::ptr::null(),
        regions_len: 0,
        material_boundary_mode: NativeImplicitMaterialBoundaryMode::Centroid,
        material_sample_spacing: 0.0,
        texture_mapping: NativeImplicitTextureMapping::default(),
        materials: std::ptr::null(),
        materials_len: 0,
        max_extraction_vertices: 0,
        max_extraction_triangles: 0,
        max_sampled_cells: 0,
        max_temporary_bytes: 0,
        block_samples: 0,
        block_x: 0,
        block_y: 0,
        block_z: 0,
    }
}

#[test]
fn native_sampled_volume_blocks_carry_sample_materials_and_regenerate_only_dirty_blocks() {
    let mut appearance =
        RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    let mut implicit = RuntimeImplicitBridge::new();
    appearance.begin_call();
    implicit.begin_call();
    let api = implicit_api(&mut implicit, &mut appearance);
    let appearance_context = (&mut appearance as *mut RuntimeAppearanceBridge).cast();
    let material = |appearance_context| {
        let mut material = NativeMaterialHandle::default();
        assert_eq!(
            unsafe {
                appearance::create_material(
                    appearance_context,
                    opaque_material(),
                    &mut material,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        material
    };
    let stone = material(appearance_context);
    let brick = material(appearance_context);
    let mut receipt = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
    let mut field = NativeImplicitFieldHandle { value: 0 };
    assert_eq!(
        unsafe { (api.create_field)(api.context, &mut field, std::ptr::null_mut()) },
        ABI_OK
    );
    let mut rock = NativeImplicitNode { value: 0 };
    assert_eq!(
        unsafe {
            (api.add_sphere)(
                api.context,
                NativeImplicitSphereRequest {
                    field,
                    center: NativeVec3 {
                        x: 12.0,
                        y: 10.0,
                        z: 11.0,
                    },
                    radius: 8.0,
                },
                &mut rock,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut block_node = NativeImplicitNode { value: 0 };
    assert_eq!(
        unsafe {
            (api.add_box)(
                api.context,
                NativeImplicitBoxRequest {
                    field,
                    minimum: NativeVec3 {
                        x: 14.0,
                        y: 7.0,
                        z: 8.0,
                    },
                    maximum: NativeVec3 {
                        x: 22.0,
                        y: 13.0,
                        z: 14.0,
                    },
                },
                &mut block_node,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut both = NativeImplicitNode { value: 0 };
    assert_eq!(
        unsafe {
            (api.union)(
                api.context,
                NativeImplicitBinaryRequest {
                    field,
                    left: rock,
                    right: block_node,
                },
                &mut both,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut volume = NativeSampledVolumeHandle::default();
    assert_eq!(
        unsafe {
            (api.create_sampled_volume)(
                api.context,
                NativeSampledVolumeCreateRequest {
                    origin: NativeVec3::default(),
                    spacing: 1.0,
                    width: 32,
                    height: 24,
                    depth: 24,
                    initial_value: 1.0,
                    max_samples: 32 * 24 * 24,
                },
                &mut volume,
                &mut receipt,
            )
        },
        ABI_OK
    );
    assert_eq!(
        unsafe {
            (api.rasterize_sampled_volume)(
                api.context,
                NativeSampledVolumeRasterizeRequest {
                    volume,
                    field,
                    source: both,
                },
                &mut receipt,
            )
        },
        ABI_OK
    );
    assert_eq!(
        unsafe {
            (api.paint_sampled_volume)(
                api.context,
                NativeSampledVolumePaintRequest {
                    volume,
                    field,
                    source: block_node,
                    index: 2,
                },
                &mut receipt,
            )
        },
        ABI_OK
    );
    let materials = [NativeSampledVolumeMaterial {
        index: 2,
        material: brick,
        character: NativeSurfaceCharacter {
            placement: NativeVertexPlacement::Blocky,
            crease_angle_degrees: 0.0,
            roughness: 0.0,
        },
        texture_mapping: NativeImplicitTextureMapping::default(),
    }];
    let whole = NativeSampledVolumeGenerateRequest {
        materials: materials.as_ptr(),
        materials_len: materials.len(),
        ..whole_volume_request(volume, field, stone)
    };
    let mut mesh = NativeMeshResourceHandle::default();
    assert_eq!(
        unsafe { (api.generate_sampled_volume)(api.context, &whole, &mut mesh, &mut receipt) },
        ABI_OK
    );
    let mut generation = unsafe { std::mem::zeroed::<NativeImplicitGenerationReadout>() };
    assert_eq!(
        unsafe {
            (api.read_sampled_volume_generation)(api.context, volume, &mut generation, &mut receipt)
        },
        ABI_OK
    );
    assert_eq!(generation.material_groups, 2);
    let whole_triangles = generation.triangles;

    // Every block of a fresh layout is dirty; their owned triangles add up to
    // the whole volume's.
    let layout = NativeSampledVolumeBlockLayout {
        volume,
        block_samples: 8,
    };
    let read_dirty = |receipt: &mut NativeOperationErrorReceipt| {
        let mut result = unsafe { std::mem::zeroed::<NativeSampledVolumeBlocksResult>() };
        assert_eq!(
            unsafe {
                (api.read_sampled_volume_dirty_blocks)(api.context, layout, &mut result, receipt)
            },
            ABI_OK
        );
        unsafe { std::slice::from_raw_parts(result.blocks, result.blocks_len) }.to_vec()
    };
    let blocks = read_dirty(&mut receipt);
    assert_eq!(blocks.len(), 4 * 3 * 3);
    let mut block_triangles = 0;
    let mut empty_blocks = 0;
    for block in &blocks {
        let request = NativeSampledVolumeGenerateRequest {
            block_samples: 8,
            block_x: block.x,
            block_y: block.y,
            block_z: block.z,
            ..whole
        };
        let mut result = unsafe { std::mem::zeroed::<NativeSampledVolumeBlockOptionalMesh>() };
        assert_eq!(
            unsafe {
                (api.generate_sampled_volume_block)(
                    api.context,
                    &request,
                    &mut result,
                    &mut receipt,
                )
            },
            ABI_OK
        );
        if result.mesh.value == 0 {
            empty_blocks += 1;
            assert_eq!(result.triangles, 0);
        }
        block_triangles += result.triangles;
    }
    assert!(empty_blocks > 0);
    // Without material cuts, a block's triangles are exactly the whole
    // volume's triangles that block owns.
    assert_eq!(block_triangles, whole_triangles);
    assert!(read_dirty(&mut receipt).is_empty());

    // One written sample dirties only the blocks its surface reaches.
    let center = [NativeDensitySample { value: 1.0 }];
    let write = NativeSampledVolumeWriteRequest {
        volume,
        start: (12 * 24 + 12) * 32 + 12,
        samples: center.as_ptr(),
        samples_len: 1,
    };
    assert_eq!(
        unsafe { (api.write_sampled_volume)(api.context, &write, &mut receipt) },
        ABI_OK
    );
    let dirty = read_dirty(&mut receipt);
    assert!(
        !dirty.is_empty() && dirty.len() <= 8,
        "{} blocks",
        dirty.len()
    );

    let mut indices = unsafe { std::mem::zeroed::<NativeSampledMaterialSnapshotResult>() };
    let inside_block = (10 * 24 + 10) * 32 + 18;
    assert_eq!(
        unsafe {
            (api.read_sampled_volume_materials)(
                api.context,
                NativeSampledVolumeReadRequest {
                    volume,
                    start: inside_block,
                    count: 1,
                },
                &mut indices,
                &mut receipt,
            )
        },
        ABI_OK
    );
    assert_eq!(unsafe { (*indices.materials).index }, 2);

    // A material index named twice takes its last surface: the list
    // generates what its last entry alone does.
    let generated = |materials: &[NativeSampledVolumeMaterial]| {
        let request = NativeSampledVolumeGenerateRequest {
            materials: materials.as_ptr(),
            materials_len: materials.len(),
            ..whole
        };
        let mut mesh = NativeMeshResourceHandle::default();
        let mut receipt = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        assert_eq!(
            unsafe {
                (api.generate_sampled_volume)(api.context, &request, &mut mesh, &mut receipt)
            },
            ABI_OK
        );
        let mut generation = unsafe { std::mem::zeroed::<NativeImplicitGenerationReadout>() };
        assert_eq!(
            unsafe {
                (api.read_sampled_volume_generation)(
                    api.context,
                    volume,
                    &mut generation,
                    &mut receipt,
                )
            },
            ABI_OK
        );
        let geometry = crate::render_resources::copy_inline_mesh_geometry(&appearance, mesh)
            .expect("the generated mesh is staged");
        (generation.vertices, generation.triangles, geometry)
    };
    let flat = materials[0];
    let smooth = NativeSampledVolumeMaterial {
        character: NativeSurfaceCharacter {
            placement: NativeVertexPlacement::Sharp,
            crease_angle_degrees: 180.0,
            roughness: 0.0,
        },
        ..flat
    };
    assert_ne!(generated(&[flat]), generated(&[smooth]));
    assert_eq!(generated(&[smooth, flat]), generated(&[flat]));
    assert_eq!(generated(&[flat, smooth]), generated(&[smooth]));

    // A finite crease angle or roughness outside its range generates what
    // its clamped value does, through extraction and final assembly alike.
    let sharp = |crease_angle_degrees, roughness| NativeSampledVolumeMaterial {
        character: NativeSurfaceCharacter {
            placement: NativeVertexPlacement::Sharp,
            crease_angle_degrees,
            roughness,
        },
        ..flat
    };
    assert_ne!(
        generated(&[sharp(0.0, 0.0)]),
        generated(&[sharp(180.0, 0.0)])
    );
    assert_ne!(generated(&[sharp(0.0, 0.0)]), generated(&[sharp(0.0, 0.5)]));
    assert_eq!(
        generated(&[sharp(190.0, 0.0)]),
        generated(&[sharp(180.0, 0.0)])
    );
    assert_eq!(
        generated(&[sharp(-5.0, 0.0)]),
        generated(&[sharp(0.0, 0.0)])
    );
    assert_eq!(generated(&[sharp(0.0, 0.9)]), generated(&[sharp(0.0, 0.5)]));
    assert_eq!(
        generated(&[sharp(0.0, -0.2)]),
        generated(&[sharp(0.0, 0.0)])
    );

    // A surface index without a material in the request is refused.
    let missing = NativeSampledVolumeGenerateRequest {
        materials: std::ptr::null(),
        materials_len: 0,
        ..whole
    };
    assert_eq!(
        unsafe { (api.generate_sampled_volume)(api.context, &missing, &mut mesh, &mut receipt) },
        0
    );
    // A non-finite crease angle or roughness is refused.
    for material in [sharp(f32::NAN, 0.0), sharp(0.0, f32::INFINITY)] {
        let request = NativeSampledVolumeGenerateRequest {
            materials: &material,
            materials_len: 1,
            ..whole
        };
        assert_eq!(
            unsafe {
                (api.generate_sampled_volume)(api.context, &request, &mut mesh, &mut receipt)
            },
            0
        );
    }
    let retained = implicit.take_call().expect("the call stays usable");
    implicit.commit_call(retained);
    appearance.end_call();
}

#[test]
fn native_implicit_nodes_reject_foreign_tokens() {
    let mut appearance =
        RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    let mut implicit = RuntimeImplicitBridge::new();

    appearance.begin_call();
    implicit.begin_call();
    let api = implicit_api(&mut implicit, &mut appearance);
    let mut first_field = NativeImplicitFieldHandle { value: 0 };
    let mut second_field = NativeImplicitFieldHandle { value: 0 };
    assert_eq!(
        unsafe { (api.create_field)(api.context, &mut first_field, std::ptr::null_mut()) },
        ABI_OK
    );
    assert_eq!(
        unsafe { (api.create_field)(api.context, &mut second_field, std::ptr::null_mut()) },
        ABI_OK
    );
    let mut first_node = NativeImplicitNode { value: 0 };
    let mut second_node = NativeImplicitNode { value: 0 };
    assert_eq!(
        unsafe {
            (api.add_sphere)(
                api.context,
                NativeImplicitSphereRequest {
                    field: first_field,
                    center: NativeVec3::default(),
                    radius: 0.5,
                },
                &mut first_node,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(
        unsafe {
            (api.add_box)(
                api.context,
                NativeImplicitBoxRequest {
                    field: second_field,
                    minimum: NativeVec3 {
                        x: -1.0,
                        y: -1.0,
                        z: -1.0,
                    },
                    maximum: NativeVec3 {
                        x: 1.0,
                        y: 1.0,
                        z: 1.0,
                    },
                },
                &mut second_node,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let setup_appearance = appearance.take_staged_call();
    let setup_implicit = implicit.take_call().expect("setup implicit call");
    appearance.commit(setup_appearance);
    implicit.commit_call(setup_implicit);

    appearance.begin_call();
    implicit.begin_call();
    let api = implicit_api(&mut implicit, &mut appearance);
    let mut sample = NativeImplicitSample { value: 0.0 };
    assert_eq!(
        unsafe {
            (api.sample)(
                api.context,
                NativeImplicitSampleRequest {
                    field: second_field,
                    source: first_node,
                    position: NativeVec3::default(),
                },
                &mut sample,
                std::ptr::null_mut(),
            )
        },
        0
    );
    appearance.end_call();
    implicit.end_call();

    appearance.begin_call();
    implicit.begin_call();
    let api = implicit_api(&mut implicit, &mut appearance);
    let mut combined = NativeImplicitNode { value: 0 };
    assert_eq!(
        unsafe {
            (api.union)(
                api.context,
                NativeImplicitBinaryRequest {
                    field: second_field,
                    left: first_node,
                    right: second_node,
                },
                &mut combined,
                std::ptr::null_mut(),
            )
        },
        0
    );
    appearance.end_call();
    implicit.end_call();

    let generate_request = |source, regions, regions_len| NativeImplicitGenerateRequest {
        field: second_field,
        source,
        minimum: NativeVec3 {
            x: -1.0,
            y: -1.0,
            z: -1.0,
        },
        maximum: NativeVec3 {
            x: 1.0,
            y: 1.0,
            z: 1.0,
        },
        cell_size: 0.5,
        crease_angle_degrees: 0.0,
        uv_scale: 1.0,
        texture_mapping: NativeImplicitTextureMapping::default(),
        default_material: NativeMaterialHandle::default(),
        regions,
        regions_len,
        material_boundary_mode: NativeImplicitMaterialBoundaryMode::Centroid,
        material_sample_spacing: 0.0,
        max_extraction_vertices: 0,
        max_extraction_triangles: 0,
    };
    appearance.begin_call();
    implicit.begin_call();
    let api = implicit_api(&mut implicit, &mut appearance);
    let malformed_request = generate_request(second_node, std::ptr::null(), 1);
    let mut malformed_error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
    let mut malformed_mesh = NativeMeshResourceHandle::default();
    assert_eq!(
        unsafe {
            (api.generate)(
                api.context,
                &malformed_request,
                &mut malformed_mesh,
                &mut malformed_error,
            )
        },
        0
    );
    assert_ne!(malformed_error.diagnostics_len, 0);
    assert_eq!(malformed_error.diagnostics_len, 1);
    let diagnostic = unsafe { *malformed_error.diagnostics };
    let code = unsafe {
        std::str::from_utf8(std::slice::from_raw_parts(
            diagnostic.code.bytes,
            diagnostic.code.len,
        ))
    }
    .unwrap();
    assert_eq!(code, "CSHARP_SPATIAL_POINTER");
    assert!(diagnostic.message.len > 0);
    appearance.end_call();
    implicit.end_call();

    appearance.begin_call();
    implicit.begin_call();
    let api = implicit_api(&mut implicit, &mut appearance);
    let mut mesh = NativeMeshResourceHandle::default();
    let mut foreign_node_error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
    assert_eq!(
        unsafe {
            (api.generate)(
                api.context,
                &generate_request(first_node, std::ptr::null(), 0),
                &mut mesh,
                &mut foreign_node_error,
            )
        },
        0
    );
    assert_ne!(foreign_node_error.diagnostics_len, 0);
    appearance.end_call();
    implicit.end_call();

    let regions = [NativeImplicitMaterialRegion {
        node: first_node,
        material: NativeMaterialHandle::default(),
    }];
    appearance.begin_call();
    implicit.begin_call();
    let api = implicit_api(&mut implicit, &mut appearance);
    let mut foreign_region_error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
    assert_eq!(
        unsafe {
            (api.generate)(
                api.context,
                &generate_request(second_node, regions.as_ptr(), regions.len()),
                &mut mesh,
                &mut foreign_region_error,
            )
        },
        0
    );
    assert_ne!(foreign_region_error.diagnostics_len, 0);
    appearance.end_call();
    implicit.end_call();
}

#[test]
fn native_implicit_frustum_samples_taper_with_start_to_end_orientation() {
    let mut appearance =
        RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    let mut implicit = RuntimeImplicitBridge::new();

    appearance.begin_call();
    implicit.begin_call();
    let api = implicit_api(&mut implicit, &mut appearance);

    let mut field = NativeImplicitFieldHandle { value: 0 };
    assert_eq!(
        unsafe { (api.create_field)(api.context, &mut field, std::ptr::null_mut()) },
        ABI_OK
    );
    let mut frustum = NativeImplicitNode { value: 0 };
    assert_eq!(
        unsafe {
            (api.add_frustum)(
                api.context,
                NativeImplicitFrustumRequest {
                    field,
                    start: NativeVec3 {
                        x: 0.0,
                        y: 0.0,
                        z: 0.0,
                    },
                    end: NativeVec3 {
                        x: 0.0,
                        y: 2.0,
                        z: 0.0,
                    },
                    // Zero start radius exercises the reusable cone form.
                    start_radius: 0.0,
                    end_radius: 1.0,
                },
                &mut frustum,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );

    let sample = |position| {
        let mut value = NativeImplicitSample { value: 0.0 };
        assert_eq!(
            unsafe {
                (api.sample)(
                    api.context,
                    NativeImplicitSampleRequest {
                        field,
                        source: frustum,
                        position,
                    },
                    &mut value,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        value.value
    };

    assert!(
        sample(NativeVec3 {
            x: 0.7,
            y: 0.25,
            z: 0.0,
        }) > 0.0,
        "the cone is outside near its tip at this radius"
    );
    assert!(
        sample(NativeVec3 {
            x: 0.7,
            y: 1.75,
            z: 0.0,
        }) < 0.0,
        "the cone is inside near its wide end at the same radius"
    );
    assert!(
        sample(NativeVec3 {
            x: 1.1,
            y: 1.75,
            z: 0.0,
        }) > 0.0,
        "a point beyond the end radius is outside"
    );
}

#[test]
fn implicit_backend_panics_return_their_diagnostic() {
    for operation_receipt in [false, true] {
        let mut bridge = RuntimeImplicitBridge::new();
        bridge.begin_call();
        let context = std::ptr::from_mut(&mut bridge).cast();
        let mut result = 0_u32;
        let mut receipt = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        let status = if operation_receipt {
            super::call_operation(context, &mut result, &mut receipt, |_| {
                panic!("controlled implicit backend failure")
            })
        } else {
            super::call(context, &mut result, &mut receipt, |_| {
                panic!("controlled implicit backend failure")
            })
        };
        assert_eq!(status, 0);
        assert_ne!(receipt.diagnostics_len, 0);
        assert_eq!(receipt.diagnostics_len, 1);
        let diagnostic = unsafe { *receipt.diagnostics };
        let code = unsafe {
            std::str::from_utf8(std::slice::from_raw_parts(
                diagnostic.code.bytes,
                diagnostic.code.len,
            ))
        }
        .unwrap();
        assert_eq!(code, "CSHARP_IMPLICIT_SURFACE");
        let message = unsafe {
            std::str::from_utf8(std::slice::from_raw_parts(
                diagnostic.message.bytes,
                diagnostic.message.len,
            ))
        }
        .unwrap();
        assert!(message.contains("panicked"));
        bridge.end_call();
    }
}

#[test]
fn capturing_an_audit_piece_id_again_replaces_the_earlier_capture() {
    let mut appearance =
        RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    let mut implicit = RuntimeImplicitBridge::new();
    appearance.begin_call();
    implicit.begin_call();
    let api = implicit_api(&mut implicit, &mut appearance);
    let appearance_context = (&mut appearance as *mut RuntimeAppearanceBridge).cast();
    let mut material = NativeMaterialHandle::default();
    assert_eq!(
        unsafe {
            appearance::create_material(
                appearance_context,
                opaque_material(),
                &mut material,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let vec3 = |x: f32, y: f32, z: f32| NativeVec3 { x, y, z };
    let mut audit = NativeImplicitAuditHandle { value: 0 };
    assert_eq!(
        unsafe { (api.create_audit)(api.context, &mut audit, std::ptr::null_mut()) },
        ABI_OK
    );
    // The fixture's column/capital pair: an exposed shared top, then the
    // column trimmed under the capital and captured again under its id.
    let capture = |piece_id: u64, minimum: NativeVec3, maximum: NativeVec3| {
        let mut field = NativeImplicitFieldHandle { value: 0 };
        assert_eq!(
            unsafe { (api.create_field)(api.context, &mut field, std::ptr::null_mut()) },
            ABI_OK
        );
        let mut node = NativeImplicitNode { value: 0 };
        assert_eq!(
            unsafe {
                (api.add_box)(
                    api.context,
                    NativeImplicitBoxRequest {
                        field,
                        minimum,
                        maximum,
                    },
                    &mut node,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut mesh = NativeMeshResourceHandle::default();
        let mut receipt = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        assert_eq!(
            unsafe {
                (api.generate)(
                    api.context,
                    &NativeImplicitGenerateRequest {
                        field,
                        source: node,
                        minimum: vec3(minimum.x - 0.5, minimum.y - 0.5, minimum.z - 0.5),
                        maximum: vec3(maximum.x + 0.5, maximum.y + 0.5, maximum.z + 0.5),
                        cell_size: 0.25,
                        crease_angle_degrees: 0.0,
                        uv_scale: 1.0,
                        texture_mapping: NativeImplicitTextureMapping::default(),
                        default_material: material,
                        regions: std::ptr::null(),
                        regions_len: 0,
                        material_boundary_mode: NativeImplicitMaterialBoundaryMode::Interpolated,
                        material_sample_spacing: 0.0,
                        max_extraction_vertices: 0,
                        max_extraction_triangles: 0,
                    },
                    &mut mesh,
                    &mut receipt,
                )
            },
            ABI_OK
        );
        assert_eq!(
            unsafe {
                (api.capture_audit_piece)(
                    api.context,
                    NativeImplicitAuditPieceRequest {
                        audit,
                        piece_id,
                        field,
                        source: node,
                        mesh,
                        placement: NativeTransform {
                            translation: NativeVec3::default(),
                            rotation: NativeQuat {
                                w: 1.0,
                                ..NativeQuat::default()
                            },
                            scale: vec3(1.0, 1.0, 1.0),
                        },
                        sample_spacing: 0.25,
                    },
                    &mut receipt,
                )
            },
            ABI_OK
        );
    };
    let classifications = || {
        let mut report = unsafe { std::mem::zeroed::<NativeImplicitAuditReportResult>() };
        let mut receipt = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        assert_eq!(
            unsafe {
                (api.read_audit)(
                    api.context,
                    NativeImplicitAuditRequest {
                        audit,
                        tolerance_cells: 0.1,
                    },
                    &mut report,
                    &mut receipt,
                )
            },
            ABI_OK
        );
        if report.diagnostics_len == 0 {
            return Vec::new();
        }
        unsafe { std::slice::from_raw_parts(report.diagnostics, report.diagnostics_len) }
            .iter()
            .map(|diagnostic| {
                (
                    diagnostic.piece_a,
                    diagnostic.piece_b,
                    diagnostic.classification,
                )
            })
            .collect::<Vec<_>>()
    };
    capture(101, vec3(-0.55, 0.0, -0.55), vec3(0.55, 5.0, 0.55));
    capture(102, vec3(-0.7, 4.5, -0.7), vec3(0.7, 5.0, 0.7));
    assert!(classifications().contains(&(
        101,
        102,
        NativeImplicitAuditClassification::CoincidentExposed
    )));

    capture(101, vec3(-0.55, 0.0, -0.55), vec3(0.55, 4.5, 0.55));
    let replaced = classifications();
    assert!(replaced.iter().all(|(_, _, classification)| *classification
        == NativeImplicitAuditClassification::BuriedSurface));
    assert!(replaced.iter().all(|(a, b, _)| (*a, *b) == (101, 102)));
}
