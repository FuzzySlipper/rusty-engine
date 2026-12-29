use super::*;

#[test]
fn static_mesh_instances_take_per_slot_factors_over_one_material() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.begin_call();
    let positions = [
        NativeVec3::default(),
        NativeVec3 {
            x: 1.0,
            y: 0.0,
            z: 0.0,
        },
        NativeVec3 {
            x: 0.0,
            y: 1.0,
            z: 0.0,
        },
    ];
    let normals = [NativeVec3 {
        x: 0.0,
        y: 0.0,
        z: 1.0,
    }; 3];
    let indices = [0_u32, 1, 2];
    let groups = [NativeMeshGroup {
        material_slot: 0,
        start: 0,
        count: 3,
    }];
    let white = NativeColor {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };
    let material_request = NativeMaterialRequest {
        texture_scale: NativeVec2::default(),
        texture_offset: NativeVec2::default(),
        stochastic_tiling: 0.0,
        shader: Default::default(),
        triplanar_sharpness: 0.0,
        color: white,
        texture: NativeRenderResourceReference::default(),
        roughness: 0.7,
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
        shadow_transmission: Default::default(),
    };
    let material = bridge.create_material(material_request).unwrap();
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
    let resource =
        unsafe { crate::render_resources::create_generated_mesh(&mut bridge, &request) }.unwrap();
    let tinted = bridge.create_mesh_appearance(resource).unwrap();
    let plain = bridge.create_mesh_appearance(resource).unwrap();

    // A repeated slot takes its last binding, and only that material is
    // held by the appearance.
    let first = bridge.create_material(material_request).unwrap();
    let last = bridge.create_material(material_request).unwrap();
    let repeated = [first, last].map(|material| NativeMeshMaterialBinding {
        material_slot: 0,
        material,
    });
    unsafe {
        bridge.update_static_mesh_materials(&NativeStaticMeshMaterialUpdateRequest {
            appearance: plain,
            bindings: repeated.as_ptr(),
            bindings_len: repeated.len(),
        })
    }
    .expect("a repeated slot takes its last binding");
    let state = &bridge.call.state;
    let last_id = state.materials[&last.value].clone();
    assert!(matches!(
        state.projector.appearance(&state.appearances[&plain.value]),
        Some(Appearance::StaticMesh { material_overrides, .. })
            if *material_overrides == [MeshMaterialSlot { slot: 0, material: last_id }]
    ));
    bridge
        .destroy_material(first)
        .expect("the replaced binding is not held");
    assert_eq!(
        bridge.call.state.material_appearances.get(&last.value),
        Some(&1)
    );
    unsafe {
        bridge.update_static_mesh_materials(&NativeStaticMeshMaterialUpdateRequest {
            appearance: plain,
            bindings: std::ptr::null(),
            bindings_len: 0,
        })
    }
    .expect("clear the bindings");
    bridge.destroy_material(last).expect("released");

    let tint = |slot, r: f32| NativeMeshMaterialFactors {
        material_slot: slot,
        override_base_color: false,
        base_color: NativeColor::default(),
        override_emission: false,
        emissive_factor: NativeVec3::default(),
        emissive_strength: 0.0,
        override_texture_tint: true,
        texture_tint: NativeColor {
            r,
            g: 0.5,
            b: 0.5,
            a: 1.0,
        },
    };
    let update = |bridge: &mut RuntimeAppearanceBridge,
                  appearance,
                  factors: &[NativeMeshMaterialFactors]| unsafe {
        bridge.update_static_mesh_material_factors(&NativeStaticMeshMaterialFactorsRequest {
            appearance,
            factors: factors.as_ptr(),
            factors_len: factors.len(),
        })
    };
    // A repeated slot takes its last factors.
    update(&mut bridge, tinted, &[tint(0, 0.25), tint(0, 1.0)]).expect("slot 0 factors");
    for (factors, code) in [
        (vec![tint(0, f32::NAN)], "CSHARP_STATIC_MESH_FACTORS"),
        (vec![tint(70_000, 0.5)], "CSHARP_STATIC_MESH_SLOT"),
    ] {
        assert_eq!(
            update(&mut bridge, tinted, &factors)
                .expect_err("refused")
                .code(),
            code
        );
    }
    let state = &bridge.call.state;
    let parameters = |handle: NativeAppearanceHandle| match state
        .projector
        .appearance(&state.appearances[&handle.value])
    {
        Some(Appearance::StaticMesh {
            material_parameters,
            ..
        }) => material_parameters.clone(),
        _ => panic!("static mesh appearance"),
    };
    assert_eq!(parameters(tinted)[&0].texture_tint, [1.0, 0.5, 0.5, 1.0]);
    assert_eq!(
        parameters(tinted)[&0].base_color,
        None,
        "the material's colour stays"
    );
    assert!(
        parameters(plain).is_empty(),
        "appearances of one mesh each carry their own factors"
    );

    let facts = [appearance_fact(tinted), {
        let mut fact = appearance_fact(plain);
        fact.object_id = 8;
        fact
    }];
    unsafe { bridge.stage_snapshot(facts.as_ptr(), facts.len()) }.unwrap();
    bridge.settle_call();
    let ops = bridge.call.render_ops();
    let parameter_ops: Vec<_> = ops
        .iter()
        .filter(|op| {
            matches!(
                op,
                render_model::RenderDiff::SetMaterialInstanceParameters { .. }
            )
        })
        .collect();
    assert_eq!(
        parameter_ops.len(),
        1,
        "one instance carries factors: {ops:?}"
    );
    assert!(matches!(
        parameter_ops[0],
        render_model::RenderDiff::SetMaterialInstanceParameters {
            slot: 0,
            parameters: Some(parameters),
            ..
        } if parameters.texture_tint == [1.0, 0.5, 0.5, 1.0]
    ));
}

#[test]
fn mesh_partition_transfers_parts_and_retains_materials_independently() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.begin_call();
    let color = NativeColor {
        r: 1.0,
        g: 0.4,
        b: 0.1,
        a: 1.0,
    };
    let material = bridge
        .create_material(NativeMaterialRequest {
            texture_scale: NativeVec2::default(),
            texture_offset: NativeVec2::default(),
            stochastic_tiling: 0.0,
            shader: Default::default(),
            triplanar_sharpness: 0.0,
            color,
            texture: NativeRenderResourceReference { value: 0 },
            roughness: 0.7,
            texture_tint: color,
            emission_color: NativeVec3::default(),
            emission_intensity: 0.0,
            double_sided: true,
            alpha_mode: NativeMaterialAlphaMode::Mask,
            alpha_cutoff: 0.4,
            metalness: 0.0,
            normal_map: NativeRenderResourceReference::default(),
            normal_scale: 1.0,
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
            wind_bow: 0.0,
            water: Default::default(),
            translucent_shadow: false,
            screen_reflection: 0.0,
            foliage: Default::default(),
            refraction: 0.0,
            shadow_transmission: Default::default(),
        })
        .unwrap();
    let positions = [
        NativeVec3::default(),
        NativeVec3 {
            x: 1.0,
            y: 0.0,
            z: 0.0,
        },
        NativeVec3 {
            x: 0.0,
            y: 1.0,
            z: 0.0,
        },
    ];
    let normals = [NativeVec3 {
        x: 0.0,
        y: 0.0,
        z: 1.0,
    }; 3];
    let colors = [
        NativeColor {
            r: 1.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        },
        NativeColor {
            r: 0.0,
            g: 1.0,
            b: 0.0,
            a: 1.0,
        },
        NativeColor {
            r: 0.0,
            g: 0.0,
            b: 1.0,
            a: 1.0,
        },
    ];
    let indices = [0, 1, 2];
    let groups = [NativeMeshGroup {
        material_slot: 3,
        start: 0,
        count: 3,
    }];
    let bindings = [NativeMeshMaterialBinding {
        material_slot: 3,
        material,
    }];
    let request = NativeMeshResourceCreateRequest {
        positions: positions.as_ptr(),
        positions_len: positions.len(),
        normals: normals.as_ptr(),
        normals_len: normals.len(),
        uvs: std::ptr::null(),
        uvs_len: 0,
        colors: colors.as_ptr(),
        colors_len: colors.len(),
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
    let resource =
        unsafe { crate::render_resources::create_generated_mesh(&mut bridge, &request) }.unwrap();
    let context = (&mut bridge as *mut RuntimeAppearanceBridge).cast();
    let mut partition = NativeMeshPartitionHandle::default();
    assert_eq!(
        unsafe {
            crate::render_resources::partition_mesh(
                context,
                NativeMeshPartitionRequest {
                    source: resource,
                    origin: NativeVec3::default(),
                    cell_size: NativeVec3 {
                        x: 1.0,
                        y: 1.0,
                        z: 1.0,
                    },
                    deferred: false,
                },
                &mut partition,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut readout = NativeMeshPartitionReadout::default();
    assert_eq!(
        unsafe {
            crate::render_resources::read_mesh_partition(
                context,
                partition,
                &mut readout,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(readout.part_count, 1);
    bridge.destroy_mesh_resource(resource).unwrap();
    assert!(
        bridge
            .call
            .state
            .generated_meshes
            .uses_material(material.value),
        "prepared parts retain materials without the source"
    );
    let part_request = NativeMeshPartitionPartRequest {
        partition,
        index: 0,
    };
    let take_part = |part: &mut NativeMeshResourceHandle| unsafe {
        crate::render_resources::take_mesh_partition_part(
            context,
            part_request,
            part,
            std::ptr::null_mut(),
        )
    };
    let mut part = NativeMeshResourceHandle::default();
    assert_eq!(take_part(&mut part), ABI_OK);
    assert_eq!(
        take_part(&mut NativeMeshResourceHandle::default()),
        0,
        "ownership transfers exactly once"
    );
    assert_eq!(
        unsafe {
            crate::render_resources::destroy_mesh_partition(
                context,
                partition,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert!(
        bridge
            .call
            .state
            .generated_meshes
            .uses_material(material.value),
        "taken mesh retains its material independently"
    );
    let appearance = bridge.create_mesh_appearance(part).unwrap();
    // Shared by two appearances, the mesh stays until the last goes.
    let second = bridge.create_mesh_appearance(part).unwrap();
    let users =
        |bridge: &RuntimeAppearanceBridge| bridge.call.state.mesh_resource_appearances[&part.value];
    assert_eq!(users(&bridge), 2);
    bridge.destroy_appearance(second).unwrap();
    assert_eq!(users(&bridge), 1);
    let fact = appearance_fact(appearance);
    unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
    bridge.settle_call();
    let mut world = render_presentation::PresentationWorld::default();
    for output in &bridge.call.outputs {
        if let RuntimeAppearanceCallOutput::Frame(frame) = output {
            world.apply(frame.clone()).unwrap();
        }
    }
    bridge.warn_missing_references();
    bridge.begin_call();
    unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.unwrap();
    bridge.destroy_appearance(appearance).unwrap();
    bridge.destroy_mesh_resource(part).unwrap();
    bridge.destroy_material(material).unwrap();
    let state = &bridge.call.state;
    assert!(state.mesh_resource_appearances.is_empty());
    assert!(!state.generated_meshes.uses_material(material.value));
    let mut readout = NativeMeshPartitionReadout::default();
    assert_eq!(
        unsafe {
            crate::render_resources::read_mesh_partition(
                context,
                partition,
                &mut readout,
                std::ptr::null_mut(),
            )
        },
        0,
        "the destroyed partition is gone"
    );
}

/// Two triangles a cell apart along x, made `deferred` or not.
fn two_cell_mesh(
    bridge: &mut RuntimeAppearanceBridge,
    material: NativeMaterialHandle,
    deferred: bool,
) -> NativeMeshResourceHandle {
    let vec3 = |x, y| NativeVec3 { x, y, z: 0.0 };
    let positions = [
        vec3(0.1, 0.1),
        vec3(0.9, 0.1),
        vec3(0.1, 0.9),
        vec3(1.1, 0.1),
        vec3(1.9, 0.1),
        vec3(1.1, 0.9),
    ];
    let normals = [NativeVec3 {
        x: 0.0,
        y: 0.0,
        z: 1.0,
    }; 6];
    let indices = [0, 1, 2, 3, 4, 5];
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
        deferred,
        product_data: std::ptr::null(),
        product_data_len: 0,
    };
    unsafe { crate::render_resources::create_generated_mesh(bridge, &request) }.unwrap()
}

#[test]
fn a_lighter_foliage_mesh_binds_its_plants_materials_and_outlives_it() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.begin_call();
    let material = plain_material(&mut bridge);
    let plant = two_cell_mesh(&mut bridge, material, false);
    let slots = [0u32];
    let request = NativeFoliageMeshRequest {
        source: plant,
        leaf_slots: slots.as_ptr(),
        leaf_slots_len: slots.len(),
        leaves: 0.5,
        branches: 1.0,
        cover: 0.0,
        deferred: false,
    };
    let mut lighter = NativeMeshResourceHandle::default();
    let create = |bridge: &mut RuntimeAppearanceBridge, lighter: &mut NativeMeshResourceHandle| unsafe {
        crate::render_resources::create_foliage_mesh(
            (bridge as *mut RuntimeAppearanceBridge).cast(),
            &request,
            lighter,
            std::ptr::null_mut(),
        )
    };
    assert_eq!(create(&mut bridge, &mut lighter), ABI_OK);
    assert_ne!(lighter, plant);
    let meshes = &mut bridge.call.state.generated_meshes;
    assert!(meshes.asset(lighter.value).is_some());
    meshes.remove(plant.value);
    assert!(meshes.uses_material(material.value), "the lighter mesh's");
    assert_ne!(
        create(&mut bridge, &mut lighter),
        ABI_OK,
        "no plant to thin"
    );
}

/// The first half of the plant's cards, on a worker.
fn deferred_lighter(
    bridge: &mut RuntimeAppearanceBridge,
    source: NativeMeshResourceHandle,
    leaves: f32,
) -> NativeMeshResourceHandle {
    let slots = [0u32];
    let request = NativeFoliageMeshRequest {
        source,
        leaf_slots: slots.as_ptr(),
        leaf_slots_len: slots.len(),
        leaves,
        branches: 1.0,
        cover: 0.0,
        deferred: true,
    };
    let mut lighter = NativeMeshResourceHandle::default();
    let made = unsafe {
        crate::render_resources::create_foliage_mesh(
            (bridge as *mut RuntimeAppearanceBridge).cast(),
            &request,
            &mut lighter,
            std::ptr::null_mut(),
        )
    };
    assert_eq!(made, ABI_OK);
    lighter
}

fn wait_for_made_meshes(bridge: &RuntimeAppearanceBridge) {
    let started = std::time::Instant::now();
    while !bridge.mesh_makings.are_finished() {
        assert!(started.elapsed().as_secs() < 30, "a mesh was never made");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// The triangles the renderer catalog has of a mesh.
fn catalog_triangles(bridge: &RuntimeAppearanceBridge, mesh: NativeMeshResourceHandle) -> u32 {
    let state = &bridge.call.state;
    let asset = state.generated_meshes.asset(mesh.value).expect("live");
    let meshes = &state.projector.resources().static_meshes;
    meshes
        .get(asset)
        .expect("projected")
        .payload
        .layout
        .index_count
        / 3
}

#[test]
fn a_deferred_lighter_mesh_is_made_off_the_call_and_holds_its_batch_until_drawn() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    let drawn = |bridge: &mut RuntimeAppearanceBridge, completed_batch| {
        bridge.ingest_renderer_preparation(Some(crate::RendererPreparation {
            completed_batch,
            ..Default::default()
        }));
    };
    drawn(&mut bridge, 0);
    bridge.begin_call();
    let material = plain_material(&mut bridge);
    let plant = two_cell_mesh(&mut bridge, material, false);
    let whole = catalog_triangles(&bridge, plant);
    let lighter = deferred_lighter(&mut bridge, plant, 1.0);
    // One made of a mesh that is still being made, and one let go of.
    let lighter_still = deferred_lighter(&mut bridge, lighter, 1.0);
    let dropped = deferred_lighter(&mut bridge, plant, 1.0);
    bridge
        .create_mesh_appearance(lighter)
        .expect("an appearance at once");
    bridge.destroy_mesh_resource(plant).unwrap();
    bridge.destroy_mesh_resource(dropped).unwrap();
    assert_eq!(catalog_triangles(&bridge, lighter), 1, "its stand-in");
    let readout = bridge.resource_preparation();
    assert_eq!((readout.last_batch, readout.completed_batch), (1, 0));
    assert_eq!(readout.pending_resources, 3);
    // Whoever reads its triangles in a call waits for them.
    let geometry = crate::render_resources::copy_inline_mesh_geometry(&bridge, lighter_still);
    assert_eq!(geometry.unwrap().1.len() as u32, whole);
    bridge.end_call();

    wait_for_made_meshes(&bridge);
    drawn(&mut bridge, 1);
    bridge.begin_call();
    assert_eq!(catalog_triangles(&bridge, lighter), whole);
    assert_eq!(catalog_triangles(&bridge, lighter_still), whole);
    let readout = bridge.resource_preparation();
    assert_eq!(readout.pending_resources, 0);
    assert_eq!(
        (readout.last_batch, readout.completed_batch),
        (2, 0),
        "made, not yet uploaded"
    );
    bridge.end_call();

    drawn(&mut bridge, 2);
    bridge.begin_call();
    let readout = bridge.resource_preparation();
    assert_eq!((readout.last_batch, readout.completed_batch), (2, 2));
    assert_eq!(readout.failed_resources, 0);
    bridge.end_call();
}

/// Two cells of the first material with one of the second above them.
const CUBES: [u32; 4] = [1, 1, 2, 0];

fn cube_bindings(materials: [NativeMaterialHandle; 3]) -> [NativeVoxelSceneMaterialBinding; 3] {
    std::array::from_fn(|index| NativeVoxelSceneMaterialBinding {
        material_slot: index as u32 + 1,
        material: materials[index],
    })
}

/// [`CUBES`] as a mesh. The request borrows `bindings`.
fn cube_request(bindings: &[NativeVoxelSceneMaterialBinding]) -> NativeCubeMeshRequest {
    NativeCubeMeshRequest {
        size: NativeVoxelBodyCell { x: 2, y: 2, z: 1 },
        cell_size: 0.5,
        foot: NativeVoxelBodyCell { x: 1, y: 0, z: 0 },
        material_slots: CUBES.as_ptr(),
        material_slots_len: CUBES.len(),
        states: std::ptr::null(),
        states_len: 0,
        materials: bindings.as_ptr(),
        materials_len: bindings.len(),
        face_materials: std::ptr::null(),
        face_materials_len: 0,
        see_through_slots: std::ptr::null(),
        see_through_slots_len: 0,
        corner_occlusion: 0.5,
        texture_origin: NativeVoxelAddress::default(),
        step: 1,
        deferred: false,
        relief: false,
    }
}

fn create_cubes(
    bridge: &mut RuntimeAppearanceBridge,
    request: &NativeCubeMeshRequest,
) -> (i32, NativeMeshResourceHandle) {
    let mut mesh = NativeMeshResourceHandle::default();
    let status = unsafe {
        crate::render_resources::create_cube_mesh(
            (bridge as *mut RuntimeAppearanceBridge).cast(),
            request,
            &mut mesh,
            std::ptr::null_mut(),
        )
    };
    (status, mesh)
}

#[test]
fn a_mesh_of_cubes_holds_the_materials_it_shows_and_no_other() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.begin_call();
    let [bark, leaf, rock] = std::array::from_fn(|_| plain_material(&mut bridge));
    let bindings = cube_bindings([bark, leaf, rock]);
    let request = cube_request(&bindings);
    let (status, mesh) = create_cubes(&mut bridge, &request);
    assert_eq!(status, ABI_OK);
    // One material short, a cell short, and cubes three cells wide.
    for wrong in [
        NativeCubeMeshRequest {
            materials_len: 1,
            ..request
        },
        NativeCubeMeshRequest {
            material_slots_len: 3,
            ..request
        },
        NativeCubeMeshRequest { step: 3, ..request },
    ] {
        assert_ne!(create_cubes(&mut bridge, &wrong).0, ABI_OK);
    }
    let meshes = &bridge.call.state.generated_meshes;
    assert!(meshes.asset(mesh.value).is_some());
    assert!(meshes.uses_material(bark.value) && meshes.uses_material(leaf.value));
    assert!(!meshes.uses_material(rock.value));
    let shown = bridge.call.state.projector.resources_mut();
    let payload = &shown.static_meshes.iter().last().unwrap().payload;
    assert_eq!(payload.bounds.min, [-0.5, 0.0, 0.0]);
    assert_eq!(payload.bounds.max, [0.5, 1.0, 0.5]);
}

#[test]
fn a_deferred_mesh_of_cubes_is_the_one_made_in_the_call() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.begin_call();
    let bindings = cube_bindings(std::array::from_fn(|_| plain_material(&mut bridge)));
    let request = cube_request(&bindings);
    let (_, at_once) = create_cubes(&mut bridge, &request);
    let deferred = NativeCubeMeshRequest {
        deferred: true,
        ..request
    };
    let (status, later) = create_cubes(&mut bridge, &deferred);
    assert_eq!(status, ABI_OK);
    // One material short: known once its cells are read.
    let short = NativeCubeMeshRequest {
        materials_len: 1,
        ..deferred
    };
    assert_eq!(create_cubes(&mut bridge, &short).0, ABI_OK);
    bridge
        .create_mesh_appearance(later)
        .expect("an appearance at once");
    assert_eq!(catalog_triangles(&bridge, later), 1, "its stand-in");
    assert_eq!(bridge.resource_preparation().pending_resources, 2);
    bridge.end_call();

    wait_for_made_meshes(&bridge);
    bridge.begin_call();
    let readout = bridge.resource_preparation();
    assert_eq!(
        (readout.pending_resources, readout.failed_resources),
        (0, 1)
    );
    let [at_once, later] = [at_once, later].map(|mesh| {
        let state = &bridge.call.state;
        let asset = state.generated_meshes.asset(mesh.value).expect("live");
        let meshes = &state.projector.resources().static_meshes;
        meshes.get(asset).expect("projected").clone()
    });
    assert_eq!(later.payload, at_once.payload);
    assert_eq!(later.material_slots, at_once.material_slots);
    bridge.end_call();
}

fn partition_request(
    source: NativeMeshResourceHandle,
    cell: f32,
    deferred: bool,
) -> NativeMeshPartitionRequest {
    NativeMeshPartitionRequest {
        source,
        origin: NativeVec3::default(),
        cell_size: NativeVec3 {
            x: cell,
            y: cell,
            z: cell,
        },
        deferred,
    }
}

fn partition_of(
    bridge: &mut RuntimeAppearanceBridge,
    request: NativeMeshPartitionRequest,
) -> NativeMeshPartitionHandle {
    let context = (bridge as *mut RuntimeAppearanceBridge).cast();
    let mut partition = NativeMeshPartitionHandle::default();
    assert_eq!(
        unsafe {
            crate::render_resources::partition_mesh(
                context,
                request,
                &mut partition,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    partition
}

fn read_partition(
    bridge: &mut RuntimeAppearanceBridge,
    partition: NativeMeshPartitionHandle,
) -> Result<NativeMeshPartitionReadout, CsharpEngineServicesError> {
    bridge.call.state.generated_meshes.read_partition(partition)
}

fn take_part(
    bridge: &mut RuntimeAppearanceBridge,
    partition: NativeMeshPartitionHandle,
    index: u32,
) -> i32 {
    let context = (bridge as *mut RuntimeAppearanceBridge).cast();
    let mut part = NativeMeshResourceHandle::default();
    unsafe {
        crate::render_resources::take_mesh_partition_part(
            context,
            NativeMeshPartitionPartRequest { partition, index },
            &mut part,
            std::ptr::null_mut(),
        )
    }
}

/// Waits for every deferred partition's cut worker to end.
fn wait_for_cuts(bridge: &RuntimeAppearanceBridge) {
    let started = std::time::Instant::now();
    while !bridge.partition_cuts.iter().all(|cut| cut.is_finished()) {
        assert!(started.elapsed().as_secs() < 30, "a cut never finished");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[test]
fn a_deferred_partition_is_cut_off_the_call_and_holds_its_batch_until_taken_in() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.begin_call();
    let material = plain_material(&mut bridge);
    // Create, cut and destroy the source in one call: the source is
    // never published, and the cut keeps its own copy.
    let source = two_cell_mesh(&mut bridge, material, true);
    let source_asset = bridge
        .call
        .state
        .generated_meshes
        .asset(source.value)
        .unwrap()
        .to_owned();
    let partition = partition_of(&mut bridge, partition_request(source, 1.0, true));
    bridge.destroy_mesh_resource(source).unwrap();
    // A deferred mesh that is kept is published with the call.
    let kept = two_cell_mesh(&mut bridge, material, true);
    let kept_asset = bridge
        .call
        .state
        .generated_meshes
        .asset(kept.value)
        .unwrap()
        .to_owned();
    let readout = bridge.resource_preparation();
    assert_eq!((readout.last_batch, readout.completed_batch), (1, 0));
    assert_eq!(readout.pending_resources, 1);
    assert_eq!(
        read_partition(&mut bridge, partition).unwrap(),
        NativeMeshPartitionReadout::default(),
        "not ready in its own call"
    );
    assert_eq!(
        take_part(&mut bridge, partition, 0),
        0,
        "nothing to take yet"
    );
    bridge.settle_call();
    let published: String = bridge
        .call
        .outputs
        .iter()
        .filter_map(|output| match output {
            RuntimeAppearanceCallOutput::Frame(frame) => Some(format!("{:?}", frame.ops)),
            _ => None,
        })
        .collect();
    assert!(
        !published.contains(&format!("\"{source_asset}\"")),
        "the source never reaches the renderer"
    );
    assert!(
        published.contains(&format!("\"{kept_asset}\"")),
        "a kept deferred mesh is published: {published}"
    );
    bridge.warn_missing_references();

    wait_for_cuts(&bridge);
    bridge.begin_call();
    let readout = bridge.resource_preparation();
    assert_eq!((readout.last_batch, readout.completed_batch), (1, 1));
    assert_eq!(
        (readout.pending_resources, readout.failed_resources),
        (0, 0)
    );
    assert_eq!(
        read_partition(&mut bridge, partition).unwrap(),
        NativeMeshPartitionReadout {
            part_count: 2,
            ready: true
        }
    );
    // Parts of a deferred partition are uploaded off the update, in the
    // batch of the call that takes them.
    assert_eq!(take_part(&mut bridge, partition, 0), ABI_OK);
    assert_eq!(take_part(&mut bridge, partition, 1), ABI_OK);
    assert_eq!(bridge.resource_preparation().last_batch, 2);
    let state = &bridge.call.state;
    let parts = state
        .projector
        .resources()
        .static_meshes
        .iter()
        .filter(|mesh| mesh.deferred && mesh.asset != kept_asset)
        .count();
    assert_eq!(parts, 2);
    bridge.end_call();
}

#[test]
fn a_partition_destroyed_while_cut_and_a_failed_cut_hold_nothing() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.begin_call();
    let material = plain_material(&mut bridge);
    let source = two_cell_mesh(&mut bridge, material, false);
    let dropped = partition_of(&mut bridge, partition_request(source, 1.0, true));
    let context = (&mut bridge as *mut RuntimeAppearanceBridge).cast();
    assert_eq!(
        unsafe {
            crate::render_resources::destroy_mesh_partition(context, dropped, std::ptr::null_mut())
        },
        ABI_OK
    );
    // A zero cell cannot be cut; the call does not check it.
    let failing = partition_of(&mut bridge, partition_request(source, 0.0, true));
    bridge.destroy_mesh_resource(source).unwrap();
    bridge.end_call();

    wait_for_cuts(&bridge);
    bridge.begin_call();
    assert!(bridge.partition_cuts.is_empty(), "both cuts were taken in");
    let readout = bridge.resource_preparation();
    assert_eq!(readout.completed_batch, readout.last_batch);
    assert_eq!(
        (readout.pending_resources, readout.failed_resources),
        (0, 1)
    );
    assert!(read_partition(&mut bridge, dropped).is_err(), "gone");
    let failure = read_partition(&mut bridge, failing).unwrap_err();
    assert!(
        failure.detail().contains("could not be cut"),
        "{}",
        failure.detail()
    );
    assert_eq!(take_part(&mut bridge, failing, 0), 0);
    // The failed partition still holds its material until destroyed.
    assert!(bridge
        .call
        .state
        .generated_meshes
        .uses_material(material.value));
    let context = (&mut bridge as *mut RuntimeAppearanceBridge).cast();
    assert_eq!(
        unsafe {
            crate::render_resources::destroy_mesh_partition(context, failing, std::ptr::null_mut())
        },
        ABI_OK
    );
    bridge.destroy_material(material).unwrap();
    bridge.end_call();
}

#[test]
fn generated_mesh_appearance_projects_copied_streams_and_releases_exactly() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.begin_call();
    let color = NativeColor {
        r: 1.0,
        g: 0.4,
        b: 0.1,
        a: 1.0,
    };
    let material = bridge
        .create_material(NativeMaterialRequest {
            texture_scale: NativeVec2::default(),
            texture_offset: NativeVec2::default(),
            stochastic_tiling: 0.0,
            shader: Default::default(),
            triplanar_sharpness: 0.0,
            color,
            texture: NativeRenderResourceReference { value: 0 },
            roughness: 0.7,
            texture_tint: color,
            emission_color: NativeVec3::default(),
            emission_intensity: 0.0,
            double_sided: true,
            alpha_mode: NativeMaterialAlphaMode::Mask,
            alpha_cutoff: 0.4,
            metalness: 0.0,
            normal_map: NativeRenderResourceReference::default(),
            normal_scale: 1.0,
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
            wind_bow: 0.0,
            water: Default::default(),
            translucent_shadow: false,
            screen_reflection: 0.0,
            foliage: Default::default(),
            refraction: 0.0,
            shadow_transmission: Default::default(),
        })
        .unwrap();
    let mut positions = [
        NativeVec3::default(),
        NativeVec3 {
            x: 1.0,
            y: 0.0,
            z: 0.0,
        },
        NativeVec3 {
            x: 0.0,
            y: 1.0,
            z: 0.0,
        },
    ];
    let normals = [NativeVec3 {
        x: 0.0,
        y: 0.0,
        z: 1.0,
    }; 3];
    let mut colors = [
        NativeColor {
            r: 1.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        },
        NativeColor {
            r: 0.0,
            g: 1.0,
            b: 0.0,
            a: 1.0,
        },
        NativeColor {
            r: 0.0,
            g: 0.0,
            b: 1.0,
            a: 1.0,
        },
    ];
    let mut indices = [0, 1, 2];
    let groups = [NativeMeshGroup {
        material_slot: 3,
        start: 0,
        count: 3,
    }];
    let bindings = [NativeMeshMaterialBinding {
        material_slot: 3,
        material,
    }];
    let request = NativeMeshResourceCreateRequest {
        positions: positions.as_ptr(),
        positions_len: positions.len(),
        normals: normals.as_ptr(),
        normals_len: normals.len(),
        uvs: std::ptr::null(),
        uvs_len: 0,
        colors: colors.as_ptr(),
        colors_len: colors.len(),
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
    let resource =
        unsafe { crate::render_resources::create_generated_mesh(&mut bridge, &request) }.unwrap();
    positions[1].x = 99.0;
    colors[0].r = 0.25;
    indices[1] = 99;
    assert_eq!(positions[1].x, 99.0);
    assert_eq!(colors[0].r, 0.25);
    assert_eq!(indices[1], 99);
    let appearance = bridge.create_mesh_appearance(resource).unwrap();
    assert!(bridge
        .call
        .state
        .generated_meshes
        .uses_material(material.value));
    let fact = appearance_fact(appearance);
    unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
    bridge.settle_call();
    let mut world = render_presentation::PresentationWorld::default();
    for output in &bridge.call.outputs {
        if let RuntimeAppearanceCallOutput::Frame(frame) = output {
            world.apply(frame.clone()).unwrap();
        }
    }
    let baseline = world.snapshot();
    let encoded = serde_json::to_value(&baseline.frame).unwrap();
    assert!(encoded.to_string().contains("mesh/runtime-1"));
    assert!(encoded.to_string().contains("mask"));
    assert!(matches!(
        bridge.call.state.projector.clone().resources_mut().materials[0].alpha_mode,
        MaterialAlphaModeDescriptor::Mask { cutoff } if cutoff == 0.4
    ));
    let asset = &bridge
        .call
        .state
        .projector
        .clone()
        .resources_mut()
        .static_meshes[0]
        .clone();
    match &asset.payload.source {
        MeshPayloadSource::Inline {
            positions,
            colors,
            indices,
            ..
        } => {
            assert_eq!(positions[3], 1.0);
            assert_eq!(
                colors.as_deref(),
                Some(&[1.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0][..])
            );
            assert_eq!(indices, &[0, 1, 2]);
        }
        _ => panic!("generated stream must be retained and reconstructible"),
    }
    bridge.warn_missing_references();
    bridge.begin_call();
    unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.unwrap();
    bridge.destroy_appearance(appearance).unwrap();
    bridge.destroy_mesh_resource(resource).unwrap();
    bridge.destroy_mesh_resource(resource).unwrap();
    bridge.destroy_material(material).unwrap();
    assert!(bridge.create_mesh_appearance(resource).is_err());
    bridge.settle_call();
    let mut releases = 0;
    for output in &bridge.call.outputs {
        if let RuntimeAppearanceCallOutput::Frame(frame) = output {
            releases += frame
                .ops
                .iter()
                .filter(|op| matches!(op, RenderDiff::ReleaseStaticMesh { .. }))
                .count();
            world.apply(frame.clone()).unwrap();
        }
    }
    assert_eq!(releases, 1);
    assert_eq!(bridge.call.state.generated_meshes.len(), 0);
    assert!(!serde_json::to_string(&world.snapshot().frame)
        .unwrap()
        .contains("mesh/runtime-1"));
}

#[test]
fn line_primitive_uses_existing_retained_geometry_and_snapshot_lifecycle() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.begin_call();
    let line = bridge
        .create_primitive(NativePrimitiveAppearanceRequest {
            geometry: NativePrimitiveGeometry::Line,
            ..primitive_request()
        })
        .unwrap();
    let fact = appearance_fact(line);
    unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
    bridge.settle_call();
    assert!(matches!(
        bridge.call.render_ops().as_slice(),
        [render_model::RenderDiff::Create {
            node: render_model::RenderNode {
                geometry: Geometry::Line {
                    a: [0.0, 0.0, 0.0],
                    b: [0.0, 1.0, 0.0]
                },
                ..
            },
            ..
        }]
    ));
}

#[test]
fn packed_mesh_resource_index_outside_its_vertices_is_refused() {
    const MESH: &str = "meshes/triangle.rmesh";
    const BAD: &str = "meshes/outside.rmesh";
    let triangle = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../fixtures/csharp-static-mesh/triangle.static-mesh.json"),
    )
    .unwrap();
    let triangle = serde_json::from_slice::<StaticMeshAsset>(&triangle).unwrap();
    let packed = render_model::pack_mesh_resources(
        std::slice::from_ref(&triangle.payload),
        render_model::MAX_MESH_RESOURCE_BYTES,
    )
    .unwrap();
    let MeshPayloadSource::Resource {
        positions_byte_offset,
        normals_byte_offset,
        indices_byte_offset,
        ..
    } = packed.payloads[0].source
    else {
        panic!("packed payload names its resource");
    };
    let bytes = packed.resources[0].bytes.clone();
    // Index 2, the last stream value, becomes 3: one past the vertices.
    let mut outside = bytes.clone();
    let last = outside.len() - 4;
    outside[last..].copy_from_slice(&3_u32.to_le_bytes());
    let content = Box::new(crate::content::RuntimeContentBridge::new(BTreeMap::from([
        (MESH.to_owned(), crate::ContentBytes::from(bytes)),
        (BAD.to_owned(), crate::ContentBytes::from(outside)),
    ])));
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.bind_content(&content);
    bridge.begin_call();
    let group = NativeMeshGroup {
        material_slot: 0,
        start: 0,
        count: 3,
    };
    let request = |resource| NativeStaticMeshAppearanceRequest {
        resource,
        encoding: 1,
        vertex_count: 3,
        index_count: 3,
        positions_byte_offset,
        normals_byte_offset,
        uvs_byte_offset: 0,
        colors_byte_offset: 0,
        indices_byte_offset,
        bounds_min: NativeVec3::default(),
        bounds_max: NativeVec3 {
            x: 1.0,
            y: 1.0,
            z: 0.0,
        },
        color: NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        },
        groups: &group,
        groups_len: 1,
    };
    // The packed resource header holds, so the file opens as a mesh.
    let good = bridge.open_resource(&resource_request(MESH)).unwrap();
    let bad = bridge.open_resource(&resource_request(BAD)).unwrap();
    let meshes = |bridge: &RuntimeAppearanceBridge| {
        bridge
            .call
            .state
            .projector
            .resources()
            .static_meshes
            .iter()
            .count()
    };
    let before = meshes(&bridge);
    let error = unsafe { bridge.create_static_mesh(&request(bad.handle)) }.unwrap_err();
    assert_eq!(error.code(), "CSHARP_STATIC_MESH_LAYOUT");
    assert!(error.detail().contains("index 3"), "{}", error.detail());
    assert_eq!(meshes(&bridge), before, "a refused mesh is not retained");
    unsafe { bridge.create_static_mesh(&request(good.handle)) }.unwrap();
    assert_eq!(meshes(&bridge), before + 1);
}

#[test]
fn inline_static_mesh_content_packs_one_selected_resource_for_retained_appearances() {
    let document = triangle_mesh_document();
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "mesh.json".to_owned(),
        crate::ContentBytes::from(serde_json::to_vec(&document).expect("mesh JSON")),
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        content_resources,
    );
    let request = mesh_content_request();

    bridge.begin_call();
    let first = bridge
        .create_static_mesh_from_content(&request)
        .expect("first retained appearance");
    let imported_bytes = bridge.imports.cached("mesh.json").unwrap().shared_bytes();
    let second = bridge
        .create_static_mesh_from_content(&request)
        .expect("second retained appearance");
    assert!(imported_bytes.same(&bridge.imports.cached("mesh.json").unwrap().shared_bytes()));
    let fact = appearance_fact(first);
    unsafe { bridge.stage_snapshot(&fact, 1) }.expect("publish the first mesh");
    bridge.settle_call();
    bridge.warn_missing_references();

    assert_eq!(bridge.call.state.render_resources.len(), 1);
    let resources = bridge.call.state.projector.resources_mut();
    assert_eq!(resources.static_meshes.len(), 2);
    assert_eq!(resources.materials.len(), 2);

    bridge.begin_call();
    unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.expect("remove visible mesh");
    bridge
        .destroy_appearance(first)
        .expect("first static appearance release");
    assert_eq!(bridge.call.state.render_resources.len(), 1);
    bridge
        .destroy_appearance(second)
        .expect("last static appearance release");
    // Releases are published with the call's other resource changes.
    bridge.settle_call();
    assert!(bridge.call.state.render_resources.is_empty());
    assert!(bridge.call.render_frames().iter().any(|frame| frame.ops.iter().any(|op| {
        matches!(op, render_model::RenderDiff::ReleaseStaticMesh { asset } if asset == &format!("mesh/native-{}", first.value))
    })), "disposing the published appearance releases its GPU mesh definition");
    let resources = bridge.call.state.projector.resources_mut();
    assert!(resources.static_meshes.is_empty());
    assert!(resources.materials.is_empty());
}
