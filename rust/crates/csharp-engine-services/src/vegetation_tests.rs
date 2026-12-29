use super::*;
use crate::composition::ABI_OK;
use crate::composition::{parse_runtime_appearance_catalog, EngineServiceSet};
use runtime_diagnostics::RuntimeDiagnosticsSink;
use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};
use runtime_ui::RuntimeUiRuntimeBinding;

const GRASS: u32 = 3;
const TREES: u32 = 4;

fn binding() -> RuntimeUiRuntimeBinding {
    RuntimeUiRuntimeBinding::new(
        RuntimeInstanceId::new(1),
        RuntimeGeneration::new(1),
        RuntimeControlRevision::new(1),
    )
}

fn services() -> EngineServiceSet {
    services_with(RuntimeDiagnosticsSink::new(Default::default()).unwrap())
}

fn services_with(sink: RuntimeDiagnosticsSink) -> EngineServiceSet {
    EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).expect("default catalog"),
        BTreeMap::new(),
        None,
        sink,
    )
    .expect("service set")
}

fn material(api: &NativeEngineApi) -> NativeMaterialHandle {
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
        texture: NativeRenderResourceReference::default(),
        roughness: 1.0,
        texture_tint: white,
        emission_color: NativeVec3::default(),
        emission_intensity: 0.0,
        double_sided: true,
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
        refraction: 0.0,
        shadow_transmission: Default::default(),
    };
    let mut handle = NativeMaterialHandle::default();
    let graphics = &api.graphics;
    assert_eq!(
        unsafe {
            (graphics.create_material)(graphics.context, request, &mut handle, std::ptr::null_mut())
        },
        ABI_OK
    );
    handle
}

/// A blade: one quad half a metre tall.
fn blade(api: &NativeEngineApi, material: NativeMaterialHandle) -> NativeAppearanceHandle {
    let vec = |x, y, z| NativeVec3 { x, y, z };
    let positions = [
        vec(-0.1, 0.0, 0.0),
        vec(0.1, 0.0, 0.0),
        vec(0.1, 0.5, 0.0),
        vec(-0.1, 0.5, 0.0),
    ];
    let normals = [vec(0.0, 0.0, 1.0); 4];
    let indices = [0u32, 1, 2, 0, 2, 3];
    let groups = [NativeMeshGroup {
        material_slot: 0,
        start: 0,
        count: 6,
    }];
    let bindings = [NativeMeshMaterialBinding {
        material_slot: 0,
        material,
    }];
    let request = NativeMeshResourceCreateRequest {
        positions: positions.as_ptr(),
        positions_len: positions.len(),
        normals: normals.as_ptr(),
        normals_len: normals.len(),
        uvs: std::ptr::null(),
        uvs_len: 0,
        colors: std::ptr::null(),
        colors_len: 0,
        indices: indices.as_ptr(),
        indices_len: indices.len(),
        groups: groups.as_ptr(),
        groups_len: groups.len(),
        bindings: bindings.as_ptr(),
        bindings_len: bindings.len(),
        layer_weights: std::ptr::null(),
        layer_weights_len: 0,
        layer_palette: std::ptr::null(),
        layer_palette_len: 0,
        billboard: false,
        deferred: false,
        product_data: std::ptr::null(),
        product_data_len: 0,
    };
    let graphics = &api.graphics;
    let mut resource = NativeMeshResourceHandle::default();
    assert_eq!(
        unsafe {
            (graphics.create_mesh_resource)(
                graphics.context,
                &request,
                &mut resource,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut appearance = NativeAppearanceHandle::default();
    assert_eq!(
        unsafe {
            (graphics.create_mesh_appearance)(
                graphics.context,
                resource,
                &mut appearance,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    appearance
}

fn create(api: &NativeEngineApi, x: f64, z: f64) -> NativeVegetationFieldHandle {
    let vegetation = &api.vegetation;
    let mut field = NativeVegetationFieldHandle::default();
    assert_eq!(
        unsafe {
            (vegetation.create)(
                vegetation.context,
                NativeVegetationFieldCreateRequest {
                    session: NativeOptionalSpatialSession::default(),
                    tile_size: 16.0,
                    tile_cells: 8,
                    placements_per_call: 64,
                    focus: NativeVegetationFocus {
                        camera: NativeOptionalCamera::default(),
                        x,
                        y: 2.0,
                        z,
                    },
                    scale: 1.0,
                    ..Default::default()
                },
                &mut field,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    field
}

fn layer(
    field: NativeVegetationFieldHandle,
    key: u32,
    appearance: NativeAppearanceHandle,
    material: NativeOptionalMaterial,
    density: f32,
) -> NativeVegetationLayerRequest {
    NativeVegetationLayerRequest {
        field,
        layer: key,
        appearance,
        material,
        density,
        grounds: 1,
        slope_limit_degrees: 40.0,
        align: 0.3,
        scale_min: 0.8,
        scale_max: 1.2,
        tint_low: NativeVec3 {
            x: 0.8,
            y: 0.8,
            z: 0.8,
        },
        tint_high: NativeVec3 {
            x: 1.0,
            y: 1.0,
            z: 1.0,
        },
        seed: 9,
        reach: 30.0,
        fade: 4.0,
        near: 0.0,
        near_fade: 0.0,
        maximum_instances: 100_000,
        casts_shadows: false,
        collider_radius: 0.0,
        collider_height: 0.0,
        collider_reach: 0.0,
    }
}

fn set_layer(
    api: &NativeEngineApi,
    request: NativeVegetationLayerRequest,
) -> NativeVegetationReadout {
    let vegetation = &api.vegetation;
    let mut readout = NativeVegetationReadout::default();
    assert_eq!(
        unsafe {
            (vegetation.set_layer)(
                vegetation.context,
                request,
                &mut readout,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    readout
}

fn requests(
    api: &NativeEngineApi,
    field: NativeVegetationFieldHandle,
) -> Vec<NativeVegetationTileRequest> {
    let vegetation = &api.vegetation;
    let mut result = NativeVegetationRequestsResult {
        requests: std::ptr::null(),
        requests_len: 0,
    };
    assert_eq!(
        unsafe {
            (vegetation.read_requests)(
                vegetation.context,
                NativeVegetationRequestsRequest {
                    field,
                    max_requests: 0,
                },
                &mut result,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    unsafe { std::slice::from_raw_parts(result.requests, result.requests_len) }.to_vec()
}

/// Flat ground 2 m up, class 0; the tile at the origin holds one tree.
fn commit(
    api: &NativeEngineApi,
    field: NativeVegetationFieldHandle,
    request: &NativeVegetationTileRequest,
    height: f32,
) -> bool {
    let heights = vec![height; ((request.tile_cells + 3) * (request.tile_cells + 3)) as usize];
    let grounds = vec![0u32; ((request.tile_cells + 1) * (request.tile_cells + 1)) as usize];
    let records: Vec<NativeVegetationRecord> = if (request.x, request.z) == (0, 0) {
        vec![NativeVegetationRecord {
            layer: TREES,
            position: NativeVec3 {
                x: 5.0,
                y: height,
                z: 6.0,
            },
            yaw: 0.5,
            scale: 3.0,
        }]
    } else {
        Vec::new()
    };
    let vegetation = &api.vegetation;
    let mut receipt = NativeVegetationCommitReceipt::default();
    assert_eq!(
        unsafe {
            (vegetation.commit_tile)(
                vegetation.context,
                &NativeVegetationTileCommit {
                    field,
                    x: request.x,
                    z: request.z,
                    revision: request.revision,
                    heights: heights.as_ptr(),
                    heights_len: heights.len(),
                    grounds: grounds.as_ptr(),
                    grounds_len: grounds.len(),
                    cover: std::ptr::null(),
                    cover_len: 0,
                    records: records.as_ptr(),
                    records_len: records.len(),
                },
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    receipt.accepted
}

fn read(api: &NativeEngineApi, field: NativeVegetationFieldHandle) -> NativeVegetationReadout {
    let vegetation = &api.vegetation;
    let mut readout = NativeVegetationReadout::default();
    assert_eq!(
        unsafe {
            (vegetation.read)(
                vegetation.context,
                field,
                &mut readout,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    readout
}

/// The call's renderer work in order: early removals and Graphics' frames,
/// then the services'.
fn ops(services: &mut EngineServiceSet) -> Vec<RenderDiff> {
    let mut call = services.finish_call().expect("call finishes");
    let output = call.take_output();
    output
        .appearance
        .into_iter()
        .filter_map(|output| match output {
            crate::composition::CsharpAppearanceCallOutput::Frame(frame) => Some(frame),
            crate::composition::CsharpAppearanceCallOutput::Presentation(_) => None,
        })
        .chain(output.frames)
        .flat_map(|frame| frame.ops)
        .collect()
}

/// The call's renderer work, then that of the calls taking in its
/// vegetation placements as workers finish them.
fn placed_ops(services: &mut EngineServiceSet) -> Vec<RenderDiff> {
    let mut operations = ops(services);
    while services.wait_for_vegetation_placement() {
        services.begin_call(binding());
        operations.extend(ops(services));
    }
    operations
}

#[test]
fn a_field_asks_for_tiles_places_its_layers_on_workers_and_redoes_only_edited_tiles() {
    let mut services = services();
    services.begin_call(binding());
    let api = services.api();
    let paint = material(&api);
    let look = blade(&api, paint);
    let field = create(&api, 8.0, 8.0);
    set_layer(
        &api,
        layer(
            field,
            GRASS,
            look,
            NativeOptionalMaterial { material: paint },
            1.0,
        ),
    );
    set_layer(
        &api,
        layer(
            field,
            TREES,
            look,
            NativeOptionalMaterial { material: paint },
            0.0,
        ),
    );
    // Tiles are asked for once the call settles the focus.
    assert!(requests(&api, field).is_empty());
    let first = ops(&mut services);
    assert!(first.iter().any(|operation| matches!(
        operation,
        RenderDiff::DefineMaterial { material } if material.id == "material/vegetation-1-3"
    )));

    services.begin_call(binding());
    let api = services.api();
    let waiting = requests(&api, field);
    assert!(!waiting.is_empty());
    assert_eq!((waiting[0].x, waiting[0].z), (0, 0));
    assert_eq!(waiting[0].cell_size, 2.0);
    for request in &waiting {
        assert!(commit(&api, field, request, 2.0));
    }
    let placed = placed_ops(&mut services);
    let patches: Vec<&render_model::ScatterPatchDescriptor> = placed
        .iter()
        .filter_map(|operation| match operation {
            RenderDiff::CreateScatterPatch { patch, .. } => Some(patch),
            _ => None,
        })
        .collect();
    assert!(patches.len() > waiting.len());
    let tree = patches
        .iter()
        .find(|patch| patch.instances.len() == 1)
        .expect("the tree's patch");
    assert_eq!(tree.instances[0].translation, [5.0, 2.0, 6.0]);
    assert_eq!(tree.instances[0].scale, 3.0);

    services.begin_call(binding());
    let api = services.api();
    let before = read(&api, field);
    assert!(before.instances > 0 && before.pending_tiles == 0 && before.deferred == 0);
    assert!(before.placement_microseconds > 0 || before.placed > 0);
    let vegetation = &api.vegetation;
    let mut readout = NativeVegetationReadout::default();
    assert_eq!(
        unsafe {
            (vegetation.invalidate)(
                vegetation.context,
                NativeVegetationInvalidateRequest {
                    field,
                    min_x: 20.0,
                    min_z: 4.0,
                    max_x: 21.0,
                    max_z: 5.0,
                },
                &mut readout,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let again = requests(&api, field);
    assert_eq!(again.len(), 1);
    assert!(commit(&api, field, &again[0], 3.0));
    let edited = placed_ops(&mut services);
    let destroyed = edited
        .iter()
        .filter(|operation| matches!(operation, RenderDiff::Destroy { .. }))
        .count();
    let created = edited
        .iter()
        .filter(|operation| matches!(operation, RenderDiff::CreateScatterPatch { .. }))
        .count();
    assert_eq!((destroyed, created), (1, 1));

    // Removing a layer removes its patches ahead of the call's Graphics work.
    services.begin_call(binding());
    let api = services.api();
    let vegetation = &api.vegetation;
    let mut readout = NativeVegetationReadout::default();
    assert_eq!(
        unsafe {
            (vegetation.remove_layer)(
                vegetation.context,
                NativeVegetationLayerRemoval {
                    field,
                    layer: GRASS,
                },
                &mut readout,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let removed = ops(&mut services);
    assert!(!removed.is_empty());
    assert!(removed
        .iter()
        .all(|operation| matches!(operation, RenderDiff::Destroy { .. })));
    services.begin_call(binding());
    let api = services.api();
    let after = read(&api, field);
    assert_eq!(after.instances, 1);
    let _ = ops(&mut services);
}

#[test]
fn refuses_a_runaway_layer_and_a_dead_field_and_takes_a_band_past_the_reach() {
    let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
    let mut services = services_with(sink.clone());
    services.begin_call(binding());
    let api = services.api();
    let paint = material(&api);
    let look = blade(&api, paint);
    let field = create(&api, 0.0, 0.0);
    let vegetation = &api.vegetation;
    let mut readout = NativeVegetationReadout::default();
    // A near band past the reach is taken as given (warned of); a density
    // past 64 a square metre would place without bound and is refused.
    let mut unfitting = layer(
        field,
        GRASS,
        look,
        NativeOptionalMaterial { material: paint },
        1.0,
    );
    unfitting.near = 28.0;
    let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
    for _ in 0..2 {
        assert_eq!(
            unsafe {
                (vegetation.set_layer)(vegetation.context, unfitting, &mut readout, &mut error)
            },
            ABI_OK
        );
    }
    let runaway = layer(
        field,
        GRASS,
        look,
        NativeOptionalMaterial { material: paint },
        100.0,
    );
    assert_ne!(
        unsafe { (vegetation.set_layer)(vegetation.context, runaway, &mut readout, &mut error) },
        ABI_OK
    );
    assert_ne!(
        unsafe {
            (vegetation.read)(
                vegetation.context,
                NativeVegetationFieldHandle { value: 99 },
                &mut readout,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let _ = ops(&mut services);
    // The band past the reach is warned of once, the refusal not at all.
    let warned = sink
        .snapshot()
        .events
        .iter()
        .filter(|event| event.code() == "CSHARP_VEGETATION")
        .count();
    assert_eq!(warned, 1);
}

#[test]
fn a_default_material_keeps_the_appearances_own_and_detail_adds_levels_and_thinning() {
    let mut services = services();
    services.begin_call(binding());
    let api = services.api();
    let paint = material(&api);
    let look = blade(&api, paint);
    let far_look = blade(&api, paint);
    // The far mesh draws with a material its appearance binds, not its own.
    let far_paint = NativeMeshMaterialBinding {
        material_slot: 0,
        material: material(&api),
    };
    let appearances = &api.graphics;
    assert_eq!(
        unsafe {
            (appearances.update_static_mesh_materials)(
                appearances.context,
                &NativeStaticMeshMaterialUpdateRequest {
                    appearance: far_look,
                    bindings: &far_paint,
                    bindings_len: 1,
                },
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let field = create(&api, 8.0, 8.0);
    set_layer(
        &api,
        layer(field, GRASS, look, NativeOptionalMaterial::default(), 1.0),
    );
    let levels = [NativeVegetationLod {
        appearance: far_look,
        material: NativeOptionalMaterial::default(),
        start: 12.0,
        size: 0.0,
        cards: Default::default(),
    }];
    // Its shadow at any size is the far mesh's, and a card's where small.
    let casters = [
        NativeVegetationCaster {
            appearance: far_look,
            material: NativeOptionalMaterial::default(),
            texels: 0.0,
            cards: Default::default(),
        },
        NativeVegetationCaster {
            appearance: far_look,
            material: NativeOptionalMaterial::default(),
            texels: 16.0,
            cards: NativeVegetationCards {
                views: 8,
                texels: 64,
                lowest_elevation: 0.0,
                blend: true,
                depth: false,
            },
        },
    ];
    let points = [
        NativeVegetationThinningPoint {
            distance: 10.0,
            share: 1.0,
        },
        NativeVegetationThinningPoint {
            distance: 25.0,
            share: 0.25,
        },
    ];
    let vegetation = &api.vegetation;
    let mut readout = NativeVegetationReadout::default();
    assert_eq!(
        unsafe {
            (vegetation.set_layer_detail)(
                vegetation.context,
                &NativeVegetationLayerDetailRequest {
                    field,
                    layer: GRASS,
                    lods: levels.as_ptr(),
                    lods_len: levels.len(),
                    lod_band: 3.0,
                    lod_size_band: 0.25,
                    casters: casters.as_ptr(),
                    casters_len: casters.len(),
                    thinning: points.as_ptr(),
                    thinning_len: points.len(),
                    max_scale: 2.0,
                },
                &mut readout,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    // The layer must exist before its detail.
    let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
    assert_ne!(
        unsafe {
            (vegetation.set_layer_detail)(
                vegetation.context,
                &NativeVegetationLayerDetailRequest {
                    field,
                    layer: 99,
                    lods: std::ptr::null(),
                    lods_len: 0,
                    lod_band: 0.0,
                    lod_size_band: 0.0,
                    casters: std::ptr::null(),
                    casters_len: 0,
                    thinning: std::ptr::null(),
                    thinning_len: 0,
                    max_scale: 1.0,
                },
                &mut readout,
                &mut error,
            )
        },
        ABI_OK
    );
    let first = ops(&mut services);
    assert!(!first.iter().any(|operation| matches!(
        operation,
        RenderDiff::DefineMaterial { material } if material.id.starts_with("material/vegetation")
    )));

    services.begin_call(binding());
    let api = services.api();
    for request in &requests(&api, field) {
        assert!(commit(&api, field, request, 2.0));
    }
    let placed = placed_ops(&mut services);
    let patch = placed
        .iter()
        .find_map(|operation| match operation {
            RenderDiff::CreateScatterPatch { patch, .. } => Some(patch),
            _ => None,
        })
        .expect("a grass patch");
    assert!(patch.material_overrides.is_empty());
    assert_eq!(patch.lods.len(), 1);
    assert_eq!((patch.lods[0].start, patch.lod_band), (12.0, 3.0));
    let bound = |slots: &[render_model::MeshMaterialSlot]| {
        assert_eq!(slots.len(), 1);
        slots[0].material.clone()
    };
    let far = bound(&patch.lods[0].material_overrides);
    assert!(first.iter().any(|operation| matches!(
        operation,
        RenderDiff::DefineMaterial { material } if material.id == far
    )));
    for caster in &patch.casters {
        assert_eq!(bound(&caster.material_overrides), far);
    }
    assert_eq!(patch.thinning.points, vec![[10.0, 1.0], [25.0, 0.25]]);
    assert_eq!(patch.thinning.max_scale, 2.0);
    assert!(patch
        .instances
        .iter()
        .all(|copy| (0.0..1.0).contains(&copy.rank)));
}

#[test]
fn a_backdrop_field_focuses_where_the_camera_stands_in_the_backdrop_and_draws_there() {
    let mut services = services();
    services.begin_call(binding());
    let api = services.api();
    let paint = material(&api);
    let look = blade(&api, paint);
    let descriptor = |z: f32| NativeCameraDescriptor {
        pose: NativeCameraPose {
            position: NativeVec3 { x: 0.0, y: 1.0, z },
            pitch_degrees: 0.0,
            yaw_degrees: 0.0,
        },
        basis_mode: NativeCameraBasisMode::Derived,
        basis: NativeCameraBasis::default(),
        projection: NativeCameraProjection {
            kind: NativeCameraProjectionKind::Perspective,
            fov_y_degrees: 60.0,
            vertical_size: 1.0,
            near: 0.1,
            far: 100.0,
        },
        viewport: NativeCameraViewport {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        },
        viewmodel_fov_y_degrees: 0.0,
    };
    let mut camera = NativeCameraHandle::default();
    let mut field = NativeVegetationFieldHandle::default();
    unsafe {
        let view = &api.camera_view;
        assert_eq!(
            (view.create_camera)(
                view.context,
                &descriptor(0.0),
                &mut camera,
                std::ptr::null_mut()
            ),
            ABI_OK
        );
        assert_eq!(
            (view.set_backdrop)(
                view.context,
                &NativeBackdropRequest {
                    camera: NativeOptionalCamera::default(),
                    session: NativeOptionalSpatialSession::default(),
                    anchor: NativeWorldOriginGlobalPosition::default(),
                    origin: NativeVec3::default(),
                    scale: 1000.0,
                },
                std::ptr::null_mut()
            ),
            ABI_OK
        );
        // Sampled in world metres, drawn at 1:1000 in the backdrop.
        let vegetation = &api.vegetation;
        assert_eq!(
            (vegetation.create)(
                vegetation.context,
                NativeVegetationFieldCreateRequest {
                    tile_size: 16.0,
                    tile_cells: 8,
                    placements_per_call: 64,
                    focus: NativeVegetationFocus {
                        camera: NativeOptionalCamera { camera },
                        ..Default::default()
                    },
                    layer: NativeRenderLayer::Backdrop,
                    scale: 0.001,
                    ..Default::default()
                },
                &mut field,
                std::ptr::null_mut()
            ),
            ABI_OK
        );
    }
    set_layer(
        &api,
        layer(
            field,
            GRASS,
            look,
            NativeOptionalMaterial { material: paint },
            1.0,
        ),
    );
    let first = ops(&mut services);
    let root = first
        .iter()
        .find_map(|operation| match operation {
            RenderDiff::Create {
                parent: None, node, ..
            } if node.layer == render_model::RenderLayer::Backdrop => Some(node),
            _ => None,
        })
        .expect("the field's root in the backdrop");
    assert_eq!(root.transform.scale, [0.001; 3]);

    // The camera walks 2.5 km north: 2.5 backdrop units, 2,500 field metres.
    services.begin_call(binding());
    let api = services.api();
    assert!(requests(&api, field)
        .iter()
        .all(|request| request.z.abs() <= 3));
    unsafe {
        let view = &api.camera_view;
        assert_eq!(
            (view.update_camera)(
                view.context,
                &NativeCameraUpdateRequest {
                    camera,
                    descriptor: descriptor(-2_500.0),
                },
                std::ptr::null_mut()
            ),
            ABI_OK
        );
    }
    services.finish_call().expect("walk call");
    services.begin_call(binding());
    let api = services.api();
    let waiting = requests(&api, field);
    // Nearest first: the tile under the camera, at z -2,500 m.
    assert!(
        waiting[0].z == -157 && (-1..=0).contains(&waiting[0].x),
        "{:?}",
        waiting[0]
    );
    for request in &waiting {
        assert!(commit(&api, field, request, 2.0));
    }
    let placed = placed_ops(&mut services);
    let patch = placed
        .iter()
        .find_map(|operation| match operation {
            RenderDiff::CreateScatterPatch { patch, .. } => Some(patch),
            _ => None,
        })
        .expect("copies grow there");
    // Reach 30 and fade 4 field metres, in backdrop units.
    assert!((patch.fade.start - 0.026).abs() < 1e-6 && (patch.fade.end - 0.03).abs() < 1e-6);
}

#[test]
fn a_field_hidden_and_removed_in_one_call_leaves_the_world_whole() {
    // Hiding a field, then removing it in the same call, names its root
    // after its early removal no more (#10674).
    let mut world = render_presentation::PresentationWorld::default();
    let mut apply = |operations: Vec<RenderDiff>| {
        world
            .apply(render_model::RenderFrameDiff::from_ops(operations))
            .expect("the presentation world takes the call's work");
    };
    let mut services = services();
    services.begin_call(binding());
    let api = services.api();
    let paint = material(&api);
    let look = blade(&api, paint);
    let field = create(&api, 8.0, 8.0);
    set_layer(
        &api,
        layer(
            field,
            GRASS,
            look,
            NativeOptionalMaterial { material: paint },
            1.0,
        ),
    );
    apply(ops(&mut services));
    services.begin_call(binding());
    let api = services.api();
    for request in &requests(&api, field) {
        assert!(commit(&api, field, request, 2.0));
    }
    apply(ops(&mut services));

    services.begin_call(binding());
    let api = services.api();
    let vegetation = &api.vegetation;
    let mut readout = NativeVegetationReadout::default();
    unsafe {
        assert_eq!(
            (vegetation.set_visible)(
                vegetation.context,
                NativeVegetationVisibilityRequest {
                    field,
                    visible: false,
                },
                &mut readout,
                std::ptr::null_mut(),
            ),
            ABI_OK
        );
        assert_eq!(
            (vegetation.destroy)(vegetation.context, field, std::ptr::null_mut()),
            ABI_OK
        );
    }
    let removed = ops(&mut services);
    assert!(removed
        .iter()
        .any(|operation| matches!(operation, RenderDiff::Destroy { .. })));
    apply(removed);
}

#[test]
fn a_colliding_layer_stands_its_copies_in_the_fields_session_until_the_field_goes() {
    let mut services = services();
    services.begin_call(binding());
    let api = services.api();
    let mut session = NativeSpatialSessionHandle::default();
    assert_eq!(
        unsafe {
            (api.spatial.create_session)(
                api.spatial.context,
                NativeSpatialSessionConfig {
                    collision_voxel_size: 1.0,
                    collision_chunk_size: 16,
                    voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                },
                &mut session,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let paint = material(&api);
    let look = blade(&api, paint);
    let vegetation = &api.vegetation;
    let mut field = NativeVegetationFieldHandle::default();
    assert_eq!(
        unsafe {
            (vegetation.create)(
                vegetation.context,
                NativeVegetationFieldCreateRequest {
                    session: NativeOptionalSpatialSession { session },
                    tile_size: 16.0,
                    tile_cells: 8,
                    placements_per_call: 64,
                    focus: NativeVegetationFocus {
                        camera: NativeOptionalCamera::default(),
                        x: 8.0,
                        y: 2.0,
                        z: 8.0,
                    },
                    scale: 1.0,
                    ..Default::default()
                },
                &mut field,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    // The tile at the origin holds one tree; grass grows everywhere and
    // collides nowhere.
    set_layer(
        &api,
        layer(
            field,
            GRASS,
            look,
            NativeOptionalMaterial { material: paint },
            1.0,
        ),
    );
    set_layer(
        &api,
        NativeVegetationLayerRequest {
            collider_radius: 0.2,
            collider_height: 2.0,
            collider_reach: 20.0,
            ..layer(
                field,
                TREES,
                look,
                NativeOptionalMaterial { material: paint },
                0.0,
            )
        },
    );
    ops(&mut services);
    services.begin_call(binding());
    let api = services.api();
    for request in &requests(&api, field) {
        assert!(commit(&api, field, request, 2.0));
    }
    placed_ops(&mut services);

    // The next call installs the batch the last handed over.
    let standing = |services: &mut EngineServiceSet| {
        for _ in 0..5_000 {
            services.begin_call(binding());
            ops(services);
            let bridge = services.spatial_bridge();
            let scene = &bridge.session_mut(session).unwrap().scene;
            let count = scene.static_mesh_projection().instance_count();
            if bridge
                .session_mut(session)
                .unwrap()
                .static_deferred_is_empty()
            {
                return count;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("the colliders never installed");
    };
    assert_eq!(standing(&mut services), 1);
    services.begin_call(binding());
    assert_eq!(read(&services.api(), field).colliders, 1);
    ops(&mut services);

    // Felled, it is given back and stands in nobody's way; restored, it
    // does again.
    let at_the_tree = NativeVegetationCopiesRequest {
        field,
        layer: TREES,
        x: 5.0,
        z: 6.0,
        radius: 0.05,
    };
    services.begin_call(binding());
    let vegetation = services.api().vegetation;
    let mut taken = NativeVegetationCopiesResult {
        copies: std::ptr::null(),
        copies_len: 0,
    };
    let status = unsafe {
        (vegetation.remove_copies)(
            vegetation.context,
            at_the_tree,
            &mut taken,
            std::ptr::null_mut(),
        )
    };
    assert_eq!(status, ABI_OK);
    let felled = unsafe { std::slice::from_raw_parts(taken.copies, taken.copies_len) };
    assert_eq!(felled.len(), 1);
    assert_eq!([felled[0].x, felled[0].y, felled[0].z], [5.0, 2.0, 6.0]);
    assert_eq!(felled[0].scale, 3.0);
    ops(&mut services);
    assert_eq!(standing(&mut services), 0);
    services.begin_call(binding());
    let vegetation = services.api().vegetation;
    let mut receipt = NativeVegetationRestoreReceipt::default();
    let status = unsafe {
        (vegetation.restore_copies)(
            vegetation.context,
            at_the_tree,
            &mut receipt,
            std::ptr::null_mut(),
        )
    };
    assert_eq!((status, receipt.restored), (ABI_OK, 1));
    ops(&mut services);
    assert_eq!(standing(&mut services), 1);

    services.begin_call(binding());
    let api = services.api();
    assert_eq!(
        unsafe { (api.vegetation.destroy)(api.vegetation.context, field, std::ptr::null_mut()) },
        ABI_OK
    );
    ops(&mut services);
    assert_eq!(standing(&mut services), 0);
}

#[test]
fn a_reach_past_the_tiles_a_field_stands_is_warned_of_once_when_set() {
    let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
    let mut services = services_with(sink.clone());
    services.begin_call(binding());
    let api = services.api();
    let paint = material(&api);
    let look = blade(&api, paint);
    let field = create(&api, 0.0, 0.0);
    let warned = |sink: &RuntimeDiagnosticsSink| {
        sink.snapshot()
            .events
            .iter()
            .filter(|event| event.code() == "CSHARP_VEGETATION")
            .count()
    };
    let near = layer(
        field,
        GRASS,
        look,
        NativeOptionalMaterial { material: paint },
        1.0,
    );
    set_layer(&api, near);
    let _ = ops(&mut services);
    assert_eq!(warned(&sink), 0, "within the bound");
    // 3 km over 16 m tiles is past `MAX_VEGETATION_TILE_REACH` (128 tiles):
    // tiles stand only that far, which the set warns of.
    services.begin_call(binding());
    let api = services.api();
    set_layer(
        &api,
        NativeVegetationLayerRequest {
            reach: 3_000.0,
            ..near
        },
    );
    let _ = ops(&mut services);
    assert_eq!(warned(&sink), 1);
    assert!(sink
        .snapshot()
        .events
        .iter()
        .any(|event| format!("{event:?}").contains("Distances")));
}

#[test]
fn a_tile_a_worker_places_joins_the_batch_of_the_call_that_takes_it_in() {
    let mut services = services();
    services.begin_call(binding());
    let api = services.api();
    let paint = material(&api);
    let look = blade(&api, paint);
    let field = create(&api, 8.0, 8.0);
    set_layer(
        &api,
        layer(
            field,
            GRASS,
            look,
            NativeOptionalMaterial { material: paint },
            1.0,
        ),
    );
    ops(&mut services);
    services.begin_call(binding());
    let api = services.api();
    for request in &requests(&api, field) {
        assert!(commit(&api, field, request, 2.0));
    }
    // Each call that stages a tile's patches is a batch of its own, and
    // one that stages none is not: a tile's pipelines belong to the call
    // that takes its placement in, whichever call asked for the tile.
    let mut batch = services.preparation_batch();
    let mut placed = 0;
    loop {
        let operations = ops(&mut services);
        let new = operations.iter().any(crate::appearance::draws_anew);
        assert_eq!(
            services.preparation_batch(),
            batch + u64::from(new),
            "{operations:?}"
        );
        batch = services.preparation_batch();
        placed += operations
            .iter()
            .filter(|op| matches!(op, RenderDiff::CreateScatterPatch { .. }))
            .count();
        if !services.wait_for_vegetation_placement() {
            break;
        }
        services.begin_call(binding());
    }
    assert!(placed > 0, "the workers placed the field's tiles");
}
