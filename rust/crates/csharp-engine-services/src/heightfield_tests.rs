use super::*;
use crate::composition::ABI_OK;
use crate::composition::{parse_runtime_appearance_catalog, EngineServiceSet};
use crate::operation_diagnostics::{empty_receipt, receipt_codes};
use render_model::{
    MeshPayloadDescriptor, RenderDiff, StaticMeshAsset, StaticMeshInstanceDescriptor,
};
use runtime_diagnostics::RuntimeDiagnosticsSink;
use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};
use runtime_ui::RuntimeUiRuntimeBinding;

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

fn material_in_use_warnings(sink: &RuntimeDiagnosticsSink) -> usize {
    sink.snapshot()
        .events
        .iter()
        .filter(|event| event.code() == "CSHARP_MATERIAL_IN_USE")
        .count()
}

fn ground(x: f64, z: f64) -> f32 {
    (2.0 * (x / 9.0).sin() + 1.5 * (z / 5.0).cos()) as f32
}

fn material(api: &NativeEngineApi) -> NativeMaterialHandle {
    material_from(api, |_| {})
}

/// A blended water material, as a channel draws with.
fn water_material(api: &NativeEngineApi) -> NativeMaterialHandle {
    material_from(api, |request| {
        request.alpha_mode = NativeMaterialAlphaMode::Blend;
        request.water.depth_scale = 1.5;
        request.water.shoreline_width = 0.3;
        request.water.wave_scale = 3.0;
    })
}

pub(crate) fn material_from(
    api: &NativeEngineApi,
    edit: impl FnOnce(&mut NativeMaterialRequest),
) -> NativeMaterialHandle {
    let white = NativeColor {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };
    let mut handle = NativeMaterialHandle::default();
    let mut request = NativeMaterialRequest {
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
        refraction: 0.0,
        shadow_transmission: NativeVec3::default(),
    };
    edit(&mut request);
    let graphics = &api.graphics;
    assert_eq!(
        unsafe {
            (graphics.create_material)(graphics.context, request, &mut handle, std::ptr::null_mut())
        },
        ABI_OK
    );
    handle
}

/// 8-cell tiles: 1 m cells within 10 m, 4 m within 100 m.
const RINGS: [NativeHeightfieldRing; 2] = [
    NativeHeightfieldRing {
        cell_size: 1.0,
        reach: 10.0,
    },
    NativeHeightfieldRing {
        cell_size: 4.0,
        reach: 100.0,
    },
];

fn create_request(
    materials: &[NativeHeightfieldMaterial],
    focus: NativeHeightfieldFocus,
) -> NativeHeightfieldCreateRequest {
    NativeHeightfieldCreateRequest {
        tile_cells: 8,
        rings: RINGS.as_ptr(),
        rings_len: RINGS.len(),
        materials: materials.as_ptr(),
        materials_len: materials.len(),
        layer: NativeRenderLayer::Scene,
        session: NativeOptionalSpatialSession::default(),
        anchor: NativeWorldOriginGlobalPosition::default(),
        origin: NativeVec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        scale: 1.0,
        focus,
        shadow_casting: NativeShadowCasting::Cast,
        water: NativeOptionalMaterial::default(),
    }
}

fn point(x: f64, z: f64) -> NativeHeightfieldFocus {
    NativeHeightfieldFocus {
        camera: NativeOptionalCamera::default(),
        x,
        z,
    }
}

fn requests(
    api: &NativeEngineApi,
    heightfield: NativeHeightfieldHandle,
) -> Vec<NativeHeightfieldTileRequest> {
    let mut result = NativeHeightfieldRequestsResult {
        requests: std::ptr::null(),
        requests_len: 0,
    };
    let terrain = &api.heightfield;
    assert_eq!(
        unsafe {
            (terrain.read_requests)(
                terrain.context,
                NativeHeightfieldRequestsRequest {
                    heightfield,
                    max_requests: 0,
                },
                &mut result,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    if result.requests_len == 0 {
        return Vec::new();
    }
    unsafe { std::slice::from_raw_parts(result.requests, result.requests_len) }.to_vec()
}

/// Sample and commit a requested tile from `ground`; whether it was taken.
fn commit(
    api: &NativeEngineApi,
    heightfield: NativeHeightfieldHandle,
    request: &NativeHeightfieldTileRequest,
) -> bool {
    let side = 8 + 3;
    let heights: Vec<f32> = (0..side * side)
        .map(|index| {
            let (i, j) = ((index % side) as f64 - 1.0, (index / side) as f64 - 1.0);
            ground(
                request.origin_x + i * request.cell_size,
                request.origin_z + j * request.cell_size,
            )
        })
        .collect();
    let mut receipt = NativeHeightfieldCommitReceipt::default();
    let terrain = &api.heightfield;
    assert_eq!(
        unsafe {
            (terrain.commit_tile)(
                terrain.context,
                &NativeHeightfieldTileCommit {
                    heightfield,
                    ring: request.ring,
                    x: request.x,
                    z: request.z,
                    revision: request.revision,
                    heights: heights.as_ptr(),
                    heights_len: heights.len(),
                    colors: std::ptr::null(),
                    colors_len: 0,
                    layer_weights: std::ptr::null(),
                    layer_weights_len: 0,
                    materials: std::ptr::null(),
                    materials_len: 0,
                    water_heights: std::ptr::null(),
                    water_heights_len: 0,
                    water_data: std::ptr::null(),
                    water_data_len: 0,
                },
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    receipt.accepted
}

fn read(api: &NativeEngineApi, heightfield: NativeHeightfieldHandle) -> NativeHeightfieldReadout {
    let mut readout = NativeHeightfieldReadout::default();
    let terrain = &api.heightfield;
    assert_eq!(
        unsafe {
            (terrain.read)(
                terrain.context,
                heightfield,
                &mut readout,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    readout
}

fn set_visible(
    api: &NativeEngineApi,
    heightfield: NativeHeightfieldHandle,
    visible: bool,
) -> NativeHeightfieldReadout {
    let mut readout = NativeHeightfieldReadout::default();
    let terrain = &api.heightfield;
    assert_eq!(
        unsafe {
            (terrain.set_visible)(
                terrain.context,
                NativeHeightfieldVisibilityRequest {
                    heightfield,
                    visible,
                },
                &mut readout,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    readout
}

/// The call's renderer work in order: Graphics' frames, then the services'.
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

#[test]
fn a_heightfield_asks_for_its_tiles_meshes_them_as_the_call_ends_and_draws_its_rings() {
    let mut services = services();
    services.begin_call(binding());
    let api = services.api();
    let ground_material = material(&api);
    let materials = [NativeHeightfieldMaterial {
        index: 0,
        material: ground_material,
    }];
    let mut heightfield = NativeHeightfieldHandle::default();
    let terrain = &api.heightfield;
    assert_eq!(
        unsafe {
            (terrain.create)(
                terrain.context,
                &create_request(&materials, point(3.0, -2.0)),
                &mut heightfield,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let waiting = requests(&api, heightfield);
    // 100 m in 32 m tiles: 4 each side, 9² coarse; 10 m in 32 m region
    // tiles: 1 each side, 3² region tiles of 4² fine tiles.
    assert_eq!(waiting.len(), 81 + 144);
    assert_eq!(waiting[0].ring, 1);
    for request in &waiting {
        assert!(commit(&api, heightfield, request));
    }
    let created = ops(&mut services);
    // The material the tiles name is defined first, with no snapshot published.
    let material_defined = created
        .iter()
        .position(|op| matches!(op, RenderDiff::DefineMaterial { .. }))
        .expect("the heightfield's material is defined");
    let first_tile = created
        .iter()
        .position(|op| matches!(op, RenderDiff::DefineStaticMesh { .. }))
        .unwrap();
    assert!(material_defined < first_tile);
    let defined = created
        .iter()
        .filter(|op| {
            matches!(op, RenderDiff::DefineStaticMesh { asset } if matches!(
                &asset.payload.source,
                render_model::MeshPayloadSource::Heightfield(page) if page.coarser.is_some()
            ))
        })
        .count();
    assert_eq!(defined, 144, "every fine tile morphs onto the coarse ring");
    let shown = created
        .iter()
        .filter(|op| {
            matches!(op, RenderDiff::CreateStaticMeshInstance { instance, .. } if instance.visible)
        })
        .count();
    assert_eq!(shown, 81 - 9 + 144);
    assert!(created.iter().any(|op| matches!(
        op,
        RenderDiff::SetMorphFocus { focus: Some([x, z]), .. } if *x == 3.0 && *z == -2.0
    )));
    let root = created
        .iter()
        .position(|op| matches!(op, RenderDiff::Create { .. }))
        .unwrap();
    let first_instance = created
        .iter()
        .position(|op| matches!(op, RenderDiff::CreateStaticMeshInstance { .. }))
        .unwrap();
    assert!(root < first_instance);

    // Walking into the next region tile asks only for new tiles.
    services.begin_call(binding());
    let api = services.api();
    let readout = read(&api, heightfield);
    assert!(readout.settled && readout.drawn_tiles == 81 - 9 + 144 && readout.pending_tiles == 0);
    assert!(readout.vertices > 0 && readout.sample_bytes == (81 + 144) * 121 * 4);
    let terrain = &api.heightfield;
    let mut readout = NativeHeightfieldReadout::default();
    assert_eq!(
        unsafe {
            (terrain.set_focus)(
                terrain.context,
                NativeHeightfieldFocusRequest {
                    heightfield,
                    focus: point(35.0, -2.0),
                },
                &mut readout,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(readout.pending_tiles, 9 + 3 * 16);
    let moved = ops(&mut services);
    assert!(moved.iter().any(
        |op| matches!(op, RenderDiff::SetMorphFocus { focus: Some([x, _]), .. } if *x == 35.0)
    ));
    assert!(!moved
        .iter()
        .any(|op| matches!(op, RenderDiff::Destroy { .. })));

    // A pick meets the drawn surface.
    services.begin_call(binding());
    let api = services.api();
    let mut hit = NativeHeightfieldPickResult::default();
    let terrain = &api.heightfield;
    assert_eq!(
        unsafe {
            (terrain.pick)(
                terrain.context,
                NativeHeightfieldPickRequest {
                    heightfield,
                    origin: NativeVec3 {
                        x: 40.25,
                        y: 50.0,
                        z: -5.5,
                    },
                    direction: NativeVec3 {
                        x: 0.0,
                        y: -2.0,
                        z: 0.0,
                    },
                    max_distance: 0.0,
                },
                &mut hit,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert!(hit.hit && (hit.x - 40.25).abs() < 1e-5 && (hit.z + 5.5).abs() < 1e-5);
    assert!((hit.height - f64::from(ground(40.25, -5.5))).abs() < 1.0);
    assert!((f64::from(hit.distance) - (50.0 - hit.height)).abs() < 1e-3);

    // The heightfield goes, then its material.
    let graphics = &api.graphics;
    let terrain = &api.heightfield;
    assert_eq!(
        unsafe { (terrain.destroy)(terrain.context, heightfield, std::ptr::null_mut()) },
        ABI_OK
    );
    assert_eq!(
        unsafe {
            (graphics.destroy_material)(graphics.context, ground_material, std::ptr::null_mut())
        },
        ABI_OK
    );
    let destroyed = ops(&mut services);
    assert!(
        destroyed
            .iter()
            .filter(|op| matches!(op, RenderDiff::ReleaseStaticMesh { .. }))
            .count()
            >= 81 - 9 + 144
    );
}

#[test]
fn a_camera_focus_measures_from_where_the_camera_stands_in_the_backdrop() {
    let mut services = services();
    services.begin_call(binding());
    let api = services.api();
    let ground_material = material(&api);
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
    let mut heightfield = NativeHeightfieldHandle::default();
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
            (view.set_active_camera)(view.context, camera, std::ptr::null_mut()),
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
        let materials = [NativeHeightfieldMaterial {
            index: 0,
            material: ground_material,
        }];
        let request = NativeHeightfieldCreateRequest {
            layer: NativeRenderLayer::Backdrop,
            scale: 0.001,
            ..create_request(
                &materials,
                NativeHeightfieldFocus {
                    camera: NativeOptionalCamera { camera },
                    x: 0.0,
                    z: 0.0,
                },
            )
        };
        let terrain = &api.heightfield;
        assert_eq!(
            (terrain.create)(
                terrain.context,
                &request,
                &mut heightfield,
                std::ptr::null_mut()
            ),
            ABI_OK
        );
        // Measured as the call finishes: no focus yet.
        assert!(!read(&api, heightfield).focused);
        assert!(requests(&api, heightfield).is_empty());
    }
    services.finish_call().expect("link call");
    services.begin_call(binding());
    let api = services.api();
    let readout = read(&api, heightfield);
    assert!(readout.focused && readout.focus_x == 0.0 && readout.focus_z.abs() < 1e-9);
    unsafe {
        let view = &api.camera_view;
        assert_eq!(
            (view.update_camera)(
                view.context,
                &NativeCameraUpdateRequest {
                    camera,
                    descriptor: descriptor(-250.0),
                },
                std::ptr::null_mut()
            ),
            ABI_OK
        );
    }
    services.finish_call().expect("walk call");
    services.begin_call(binding());
    let api = services.api();
    // 250 m north in the world: 0.25 backdrop units, 250 heightfield metres.
    let readout = read(&api, heightfield);
    assert!(
        (readout.focus_z + 250.0).abs() < 1e-3,
        "{}",
        readout.focus_z
    );
    assert!(!requests(&api, heightfield).is_empty());

    // Hidden, the focus holds where it was as the camera moves on.
    set_visible(&api, heightfield, false);
    let walk = |api: &NativeEngineApi, z: f32| unsafe {
        let view = &api.camera_view;
        assert_eq!(
            (view.update_camera)(
                view.context,
                &NativeCameraUpdateRequest {
                    camera,
                    descriptor: descriptor(z),
                },
                std::ptr::null_mut()
            ),
            ABI_OK
        );
    };
    walk(&api, -500.0);
    services.finish_call().expect("hidden call");
    services.begin_call(binding());
    let api = services.api();
    assert!((read(&api, heightfield).focus_z + 250.0).abs() < 1e-3);
    set_visible(&api, heightfield, true);
    services.finish_call().expect("shown call");
    services.begin_call(binding());
    let api = services.api();
    assert!((read(&api, heightfield).focus_z + 500.0).abs() < 1e-3);
    services.finish_call().unwrap();
}

#[test]
fn a_hidden_heightfield_hides_its_node_and_keeps_its_tiles() {
    let mut services = services();
    services.begin_call(binding());
    let api = services.api();
    let materials = [NativeHeightfieldMaterial {
        index: 0,
        material: material(&api),
    }];
    let mut heightfield = NativeHeightfieldHandle::default();
    let terrain = &api.heightfield;
    assert_eq!(
        unsafe {
            (terrain.create)(
                terrain.context,
                &create_request(&materials, point(3.0, -2.0)),
                &mut heightfield,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    for request in requests(&api, heightfield) {
        assert!(commit(&api, heightfield, &request));
    }
    let created = ops(&mut services);
    let root = created
        .iter()
        .find_map(|op| match op {
            RenderDiff::Create { handle, node, .. } => {
                assert!(node.visible);
                Some(*handle)
            }
            _ => None,
        })
        .unwrap();

    for visible in [false, true] {
        services.begin_call(binding());
        let api = services.api();
        let drawn = read(&api, heightfield).drawn_tiles;
        let readout = set_visible(&api, heightfield, visible);
        assert_eq!(readout.visible, visible);
        assert_eq!(readout.drawn_tiles, drawn);
        // Only the root's visibility changes: no tile is made, meshed or
        // removed.
        let changed = ops(&mut services);
        assert_eq!(changed.len(), 1, "{changed:?}");
        assert!(matches!(
            changed[0],
            RenderDiff::Update { handle, visible: Some(shown), .. } if handle == root && shown == visible
        ));
    }
}

#[test]
fn bad_layouts_unbound_materials_and_stale_samples_are_refused_or_ignored() {
    let mut services = services();
    services.begin_call(binding());
    let api = services.api();
    let ground_material = material(&api);
    let materials = [NativeHeightfieldMaterial {
        index: 0,
        material: ground_material,
    }];
    let terrain = &api.heightfield;
    let refusal = |request: &NativeHeightfieldCreateRequest| {
        let mut heightfield = NativeHeightfieldHandle::default();
        let mut receipt = empty_receipt();
        let status =
            unsafe { (terrain.create)(terrain.context, request, &mut heightfield, &mut receipt) };
        assert_eq!(status, 0);
        receipt_codes(&receipt)
    };
    let short = [
        RINGS[0],
        NativeHeightfieldRing {
            cell_size: 4.0,
            reach: 20.0,
        },
    ];
    assert_eq!(
        refusal(&NativeHeightfieldCreateRequest {
            rings: short.as_ptr(),
            ..create_request(&materials, point(0.0, 0.0))
        }),
        ["CSHARP_HEIGHTFIELD"]
    );
    assert_eq!(
        refusal(&NativeHeightfieldCreateRequest {
            layer: NativeRenderLayer::Ui,
            ..create_request(&materials, point(0.0, 0.0))
        }),
        ["CSHARP_HEIGHTFIELD"]
    );
    let mut heightfield = NativeHeightfieldHandle::default();
    assert_eq!(
        unsafe {
            (terrain.create)(
                terrain.context,
                &create_request(&materials, point(0.0, 0.0)),
                &mut heightfield,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let first = requests(&api, heightfield)[0];
    // A material index nothing binds.
    let side = 8 + 3;
    let heights = vec![0.0_f32; side * side];
    let water = vec![1_u32; 81];
    let mut receipt = empty_receipt();
    let mut taken = NativeHeightfieldCommitReceipt::default();
    let unbound = NativeHeightfieldTileCommit {
        heightfield,
        ring: first.ring,
        x: first.x,
        z: first.z,
        revision: first.revision,
        heights: heights.as_ptr(),
        heights_len: heights.len(),
        colors: std::ptr::null(),
        colors_len: 0,
        layer_weights: std::ptr::null(),
        layer_weights_len: 0,
        materials: water.as_ptr(),
        materials_len: water.len(),
        water_heights: std::ptr::null(),
        water_heights_len: 0,
        water_data: std::ptr::null(),
        water_data_len: 0,
    };
    assert_eq!(
        unsafe { (terrain.commit_tile)(terrain.context, &unbound, &mut taken, &mut receipt) },
        0
    );
    assert_eq!(receipt_codes(&receipt), ["CSHARP_HEIGHTFIELD"]);
    // Weights are 32 a vertex.
    let four_a_vertex = vec![0.25f32; 81 * 4];
    let refused = NativeHeightfieldTileCommit {
        materials: std::ptr::null(),
        materials_len: 0,
        layer_weights: four_a_vertex.as_ptr(),
        layer_weights_len: four_a_vertex.len(),
        ..unbound
    };
    let mut receipt = empty_receipt();
    assert_eq!(
        unsafe { (terrain.commit_tile)(terrain.context, &refused, &mut taken, &mut receipt) },
        0
    );
    assert_eq!(receipt_codes(&receipt), ["CSHARP_HEIGHTFIELD"]);
    // Invalidated before it lands: ignored, and asked for again.
    let mut readout = NativeHeightfieldReadout::default();
    assert_eq!(
        unsafe {
            (terrain.invalidate)(
                terrain.context,
                NativeHeightfieldInvalidateRequest {
                    heightfield,
                    min_x: -1000.0,
                    min_z: -1000.0,
                    max_x: 1000.0,
                    max_z: 1000.0,
                },
                &mut readout,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert!(!commit(&api, heightfield, &first));
    let renewed = requests(&api, heightfield)[0];
    assert_ne!(renewed.revision, first.revision);
    assert!(commit(&api, heightfield, &renewed));
    services.finish_call().unwrap();
}

/// Commit a requested tile from `ground` with water at `level(x, z)` (NaN:
/// dry) over each height sample and its place as water data: whether it
/// was taken, or the refusal's codes.
fn commit_water(
    api: &NativeEngineApi,
    heightfield: NativeHeightfieldHandle,
    request: &NativeHeightfieldTileRequest,
    level: impl Fn(f64, f64) -> f32,
    water_side: usize,
) -> Result<bool, Vec<String>> {
    let side = 8 + 3;
    let sample = |index: usize, side: usize, from: f64, height: &dyn Fn(f64, f64) -> f32| {
        let (i, j) = ((index % side) as f64 + from, (index / side) as f64 + from);
        height(
            request.origin_x + i * request.cell_size,
            request.origin_z + j * request.cell_size,
        )
    };
    let heights: Vec<f32> = (0..side * side)
        .map(|index| sample(index, side, -1.0, &ground))
        .collect();
    let water: Vec<f32> = (0..water_side * water_side)
        .map(|index| sample(index, water_side, -1.0, &level))
        .collect();
    let data: Vec<NativeVec4> = (0..81)
        .map(|index| NativeVec4 {
            x: request.origin_x as f32,
            y: request.origin_z as f32,
            z: index as f32,
            w: 1.0,
        })
        .collect();
    let mut taken = NativeHeightfieldCommitReceipt::default();
    let mut receipt = empty_receipt();
    let terrain = &api.heightfield;
    let status = unsafe {
        (terrain.commit_tile)(
            terrain.context,
            &NativeHeightfieldTileCommit {
                heightfield,
                ring: request.ring,
                x: request.x,
                z: request.z,
                revision: request.revision,
                heights: heights.as_ptr(),
                heights_len: heights.len(),
                colors: std::ptr::null(),
                colors_len: 0,
                layer_weights: std::ptr::null(),
                layer_weights_len: 0,
                materials: std::ptr::null(),
                materials_len: 0,
                water_heights: water.as_ptr(),
                water_heights_len: water.len(),
                water_data: data.as_ptr(),
                water_data_len: data.len(),
            },
            &mut taken,
            &mut receipt,
        )
    };
    if status == ABI_OK {
        Ok(taken.accepted)
    } else {
        Err(receipt_codes(&receipt))
    }
}

#[test]
fn a_water_channel_draws_beside_its_tiles_unshadowed_and_survives_packing() {
    let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
    let mut services = services_with(sink.clone());
    services.begin_call(binding());
    let api = services.api();
    let ground_material = material(&api);
    let water = water_material(&api);
    let materials = [NativeHeightfieldMaterial {
        index: 0,
        material: ground_material,
    }];
    let mut heightfield = NativeHeightfieldHandle::default();
    let terrain = &api.heightfield;
    assert_eq!(
        unsafe {
            (terrain.create)(
                terrain.context,
                &NativeHeightfieldCreateRequest {
                    water: NativeOptionalMaterial { material: water },
                    ..create_request(&materials, point(3.0, -2.0))
                },
                &mut heightfield,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    // A lake 1 m deep at most west of x = −20 m.
    let lake = |x: f64, _: f64| if x < -20.0 { 1.0 } else { f32::NAN };
    let waiting = requests(&api, heightfield);
    for request in &waiting {
        assert_eq!(commit_water(&api, heightfield, request, lake, 11), Ok(true));
    }
    let created = ops(&mut services);
    let water_meshes: Vec<&StaticMeshAsset> = created
        .iter()
        .filter_map(|op| match op {
            RenderDiff::DefineStaticMesh { asset } if asset.asset.contains("/water/") => {
                Some(asset)
            }
            _ => None,
        })
        .collect();
    assert!(!water_meshes.is_empty());
    for asset in &water_meshes {
        let payload = &asset.payload;
        let vertices = payload.layout.vertex_count as usize;
        let render_model::MeshPayloadSource::Heightfield(page) = &payload.source else {
            panic!("{} is its samples", asset.asset);
        };
        assert!(page.water);
        assert_eq!(
            page.water_heights.as_ref().unwrap().len(),
            page.heights.len()
        );
        assert_eq!(payload.product_data.as_ref().unwrap().len(), vertices * 4);
        // Fine tiles morph onto the coarse ring's water, coarse ones do not.
        assert_eq!(
            page.coarser
                .as_ref()
                .is_some_and(|coarser| coarser.water_heights.is_some()),
            asset.asset.contains("/water/0/"),
            "{}",
            asset.asset
        );
    }
    let water_instances: Vec<&StaticMeshInstanceDescriptor> = created
        .iter()
        .filter_map(|op| match op {
            RenderDiff::CreateStaticMeshInstance { instance, .. }
                if instance.asset.contains("/water/") =>
            {
                Some(instance)
            }
            _ => None,
        })
        .collect();
    assert_eq!(water_instances.len(), water_meshes.len());
    assert!(water_instances
        .iter()
        .all(|instance| instance.shadow_casting == ShadowCasting::None));
    let shown = water_instances
        .iter()
        .filter(|instance| instance.visible)
        .count();

    // As a snapshot carries it, a dry sample among them, it comes back.
    let carried: MeshPayloadDescriptor =
        serde_json::from_str(&serde_json::to_string(&water_meshes[0].payload).unwrap()).unwrap();
    assert_eq!(carried, water_meshes[0].payload);

    services.begin_call(binding());
    let api = services.api();
    let readout = read(&api, heightfield);
    assert_eq!(readout.water_tiles as usize, shown);
    // Water heights of the wrong count are refused.
    let terrain = &api.heightfield;
    let mut invalidated = NativeHeightfieldReadout::default();
    assert_eq!(
        unsafe {
            (terrain.invalidate)(
                terrain.context,
                NativeHeightfieldInvalidateRequest {
                    heightfield,
                    min_x: -1000.0,
                    min_z: -1000.0,
                    max_x: 1000.0,
                    max_z: 1000.0,
                },
                &mut invalidated,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let renewed = requests(&api, heightfield)[0];
    assert_eq!(
        commit_water(&api, heightfield, &renewed, lake, 9),
        Err(vec!["CSHARP_HEIGHTFIELD".to_owned()])
    );

    // The ground material released under the heightfield goes, with a
    // warning. Destroying the heightfield then lets go of every material it
    // held, the released one included, so the water material releases with
    // no warning; the water tiles go with the heightfield.
    let graphics = &api.graphics;
    assert_eq!(
        unsafe {
            (graphics.destroy_material)(graphics.context, ground_material, std::ptr::null_mut())
        },
        ABI_OK
    );
    assert_eq!(material_in_use_warnings(&sink), 1);
    assert_eq!(
        unsafe { (terrain.destroy)(terrain.context, heightfield, std::ptr::null_mut()) },
        ABI_OK
    );
    assert_eq!(
        unsafe { (graphics.destroy_material)(graphics.context, water, std::ptr::null_mut()) },
        ABI_OK
    );
    assert_eq!(
        material_in_use_warnings(&sink),
        1,
        "nothing holds the water material"
    );
    let destroyed = ops(&mut services);
    let released = destroyed
        .iter()
        .filter(
            |op| matches!(op, RenderDiff::ReleaseStaticMesh { asset } if asset.contains("/water/")),
        )
        .count();
    assert_eq!(released, water_meshes.len());

    // A heightfield made without water refuses water heights.
    services.begin_call(binding());
    let api = services.api();
    let materials = [NativeHeightfieldMaterial {
        index: 0,
        material: material(&api),
    }];
    let terrain = &api.heightfield;
    let mut dry = NativeHeightfieldHandle::default();
    assert_eq!(
        unsafe {
            (terrain.create)(
                terrain.context,
                &create_request(&materials, point(0.0, 0.0)),
                &mut dry,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let first = requests(&api, dry)[0];
    assert_eq!(
        commit_water(&api, dry, &first, lake, 11),
        Err(vec!["CSHARP_HEIGHTFIELD".to_owned()])
    );
    services.finish_call().unwrap();
}

/// What a call stages, and the preparation batch after it against the one
/// before the call began.
fn staged(services: &mut EngineServiceSet, before: u64) -> (Vec<RenderDiff>, u64) {
    let operations = ops(services);
    (operations, services.preparation_batch() - before)
}

#[test]
fn a_call_that_brings_terrain_something_new_to_draw_joins_a_preparation_batch() {
    let mut services = services();
    services.begin_call(binding());
    let api = services.api();
    let ground_material = material(&api);
    let materials = [NativeHeightfieldMaterial {
        index: 0,
        material: ground_material,
    }];
    let mut heightfield = NativeHeightfieldHandle::default();
    let terrain = &api.heightfield;
    assert_eq!(
        unsafe {
            (terrain.create)(
                terrain.context,
                &create_request(&materials, point(3.0, -2.0)),
                &mut heightfield,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    for request in &requests(&api, heightfield) {
        assert!(commit(&api, heightfield, request));
    }
    // The tiles are meshed and staged as the call settles: the batch is
    // the call's from then, not while the product is still in it.
    assert_eq!(services.preparation_batch(), 0);
    let (tiles, joined) = staged(&mut services, 0);
    assert!(tiles.iter().any(crate::appearance::draws_anew), "{tiles:?}");
    assert_eq!(joined, 1, "the tiles' pipelines are the call's batch");

    // A call that brings nothing new joins none.
    services.begin_call(binding());
    let (quiet, joined) = staged(&mut services, 1);
    assert!(
        !quiet.iter().any(crate::appearance::draws_anew),
        "{quiet:?}"
    );
    assert_eq!(joined, 0);

    // A voxel scene's chunks, staged by its own service.
    services.begin_call(binding());
    let api = services.api();
    let stone = material(&api);
    let mut session = NativeSpatialSessionHandle::default();
    let edits = [NativeVoxelEdit {
        state: 0,
        kind: NativeVoxelEditKind::Set,
        address: NativeVoxelAddress { x: 0, y: 0, z: 0 },
        material_slot: 1,
    }];
    let bindings = [NativeVoxelSceneMaterialBinding {
        material_slot: 1,
        material: stone,
    }];
    let mut presentation = NativeVoxelScenePresentationHandle::default();
    unsafe {
        assert_eq!(
            (api.spatial.create_session)(
                api.spatial.context,
                NativeSpatialSessionConfig {
                    collision_voxel_size: 1.0,
                    collision_chunk_size: 8,
                    voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                },
                &mut session,
                std::ptr::null_mut(),
            ),
            ABI_OK
        );
        let mut receipt = NativeVoxelEditReceipt::default();
        let mut error = std::mem::zeroed::<NativeOperationErrorReceipt>();
        assert_eq!(
            (api.voxel.apply_edits)(
                api.voxel.context,
                &NativeVoxelEditTransaction {
                    session,
                    edits: edits.as_ptr(),
                    edits_len: edits.len(),
                    ..Default::default()
                },
                &mut receipt,
                &mut error,
            ),
            ABI_OK
        );
        let scenes = &api.voxel_scene_presentation;
        assert_eq!(
            (scenes.project_scene)(
                scenes.context,
                &NativeProjectVoxelSceneRequest {
                    session,
                    materials: bindings.as_ptr(),
                    materials_len: bindings.len(),
                },
                &mut presentation,
                &mut error,
            ),
            ABI_OK
        );
    }
    let (chunks, joined) = staged(&mut services, 1);
    assert!(
        chunks
            .iter()
            .any(|op| matches!(op, RenderDiff::Create { .. })),
        "{chunks:?}"
    );
    assert_eq!(joined, 1, "the chunks' pipelines are the call's batch");
}
