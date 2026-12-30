use super::*;

impl RuntimeAppearanceState {
    /// Adds a generated mesh definition to the renderer catalog.
    pub(crate) fn project_static_mesh(&mut self, definition: Arc<StaticMeshAsset>) {
        self.projector
            .resources_mut()
            .static_meshes
            .push(definition);
    }
}

impl RuntimeAppearanceBridge {
    /// The static mesh a static-mesh appearance draws, its material slots,
    /// and the materials the appearance binds itself, for what grows copies
    /// of it.
    pub(crate) fn scatter_mesh(
        &mut self,
        appearance: NativeAppearanceHandle,
    ) -> Result<(String, BTreeSet<u16>, Vec<MeshMaterialSlot>), CsharpEngineServicesError> {
        let refusal = |message: &str| {
            CsharpEngineServicesError::new("CSHARP_VOXEL_SCATTER_APPEARANCE", message.to_owned())
        };
        let call = &mut self.call;
        let state = &call.state;
        let identity = state
            .appearances
            .get(&appearance.value)
            .ok_or_else(|| refusal("scatter appearance handle is not live"))?;
        let Some(render_projection::Appearance::StaticMesh {
            asset,
            material_overrides,
            ..
        }) = state.projector.appearance(identity)
        else {
            return Err(refusal("a scatter grows a static mesh appearance"));
        };
        let mesh = state
            .projector
            .resources()
            .static_meshes
            .get(asset)
            .ok_or_else(|| refusal("scatter appearance mesh is not retained"))?;
        let slots = mesh
            .material_slots
            .iter()
            .map(|slot| slot.slot)
            .chain(mesh.payload.groups.iter().map(|group| group.material_slot))
            .collect();
        Ok((asset.clone(), slots, material_overrides.clone()))
    }

    pub(super) unsafe fn update_static_mesh_materials(
        &mut self,
        request: &NativeStaticMeshMaterialUpdateRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let bindings = borrowed_slice(
            request.bindings,
            request.bindings_len,
            "static mesh material bindings",
        )?;
        let call = &mut self.call;
        let identity = call
            .state
            .appearances
            .get(&request.appearance.value)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_APPEARANCE_HANDLE",
                    "appearance handle is not live",
                )
            })?;
        // A repeated slot takes its last binding.
        let mut by_slot = BTreeMap::new();
        for binding in bindings {
            let slot = u16::try_from(binding.material_slot).map_err(|_| {
                CsharpEngineServicesError::new(
                    "CSHARP_STATIC_MESH_SLOT",
                    "mesh material slot exceeded u16",
                )
            })?;
            by_slot.insert(slot, binding.material);
        }
        let mut material_overrides = Vec::with_capacity(by_slot.len());
        let mut material_handles = BTreeSet::new();
        for (slot, handle) in by_slot {
            let material = call
                .state
                .materials
                .get(&handle.value)
                .cloned()
                .ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_MATERIAL_HANDLE",
                        "material handle is not live",
                    )
                })?;
            material_overrides.push(MeshMaterialSlot { slot, material });
            material_handles.insert(handle.value);
        }
        match call.state.projector.appearance_mut(&identity) {
            Some(Appearance::StaticMesh {
                material_overrides: current,
                ..
            }) => {
                *current = material_overrides;
            }
            _ => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_STATIC_MESH_APPEARANCE",
                    "material bindings require a live static mesh appearance",
                ));
            }
        }
        call.state
            .bind_appearance_materials(request.appearance.value, material_handles);
        if reap_retired_character_materials(&mut call.state) {
            release_unowned_internal_resources(&mut call.state);
            call.reconcile_resources = true;
        }
        Ok(())
    }

    /// Replaces the per-slot factors of a static mesh appearance: base
    /// colour, texture tint and emission over each slot's material, so
    /// instances of one mesh tint apart with one material.
    pub(super) unsafe fn update_static_mesh_material_factors(
        &mut self,
        request: &NativeStaticMeshMaterialFactorsRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let factors = borrowed_slice(
            request.factors,
            request.factors_len,
            "static mesh material factors",
        )?;
        let call = &mut self.call;
        let identity = call
            .state
            .appearances
            .get(&request.appearance.value)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_APPEARANCE_HANDLE",
                    "appearance handle is not live",
                )
            })?;
        let mut parameters = BTreeMap::new();
        let mut perceived = false;
        for factor in factors {
            let slot = u16::try_from(factor.material_slot).map_err(|_| {
                CsharpEngineServicesError::new(
                    "CSHARP_STATIC_MESH_SLOT",
                    "mesh material slot exceeded u16",
                )
            })?;
            let value =
                mesh_material_parameters(factor, "CSHARP_STATIC_MESH_FACTORS", &mut perceived)?;
            parameters.insert(slot, value);
        }
        match call.state.projector.appearance_mut(&identity) {
            Some(Appearance::StaticMesh {
                material_parameters: current,
                ..
            }) => *current = parameters,
            _ => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_STATIC_MESH_APPEARANCE",
                    "material factors require a live static mesh appearance",
                ))
            }
        }
        if perceived {
            self.request_warnings
                .warn("CSHARP_STATIC_MESH_FACTORS", || {
                    MESH_FACTORS_PERCEIVED.to_owned()
                });
        }
        Ok(())
    }

    pub(super) fn create_primitive(
        &mut self,
        request: NativePrimitiveAppearanceRequest,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        let geometry = match request.geometry {
            NativePrimitiveGeometry::Cube => Geometry::Cube,
            NativePrimitiveGeometry::Sphere => Geometry::Sphere,
            NativePrimitiveGeometry::Quad => Geometry::Quad,
            NativePrimitiveGeometry::Point => Geometry::Point,
            NativePrimitiveGeometry::Group => Geometry::Group,
            NativePrimitiveGeometry::Line => Geometry::Line {
                a: [0.0, 0.0, 0.0],
                b: [0.0, 1.0, 0.0],
            },
        };
        let (color, perceived) = product_color(request.color, "CSHARP_PRIMITIVE_COLOR")?;
        let appearance = self.allocate_appearance(Appearance::Primitive {
            geometry,
            material: Material {
                color,
                wireframe: request.wireframe,
            },
        })?;
        self.warn_product_color("CSHARP_PRIMITIVE_COLOR", color, perceived);
        Ok(appearance)
    }

    pub(super) fn create_mesh_appearance(
        &mut self,
        resource: NativeMeshResourceHandle,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        let asset = self
            .call
            .state
            .generated_meshes
            .asset(resource.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new("CSHARP_MESH_HANDLE", "mesh resource is not live")
            })?
            .to_owned();
        let appearance = self.allocate_appearance(Appearance::StaticMesh {
            asset,
            material_overrides: Vec::new(),
            material_parameters: Default::default(),
            deformed: None,
        })?;
        let state = &mut self.call.state;
        state
            .mesh_appearances
            .insert(appearance.value, resource.value);
        count_user(&mut state.mesh_resource_appearances, resource.value, true);
        Ok(appearance)
    }

    pub(super) fn destroy_mesh_resource(
        &mut self,
        resource: NativeMeshResourceHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let sink = self.diagnostics_sink.clone();
        let call = &mut self.call;
        let Some(asset) = call.state.generated_meshes.asset(resource.value) else {
            return Ok(());
        };
        let asset = asset.to_owned();
        // Its appearances draw nothing for the mesh from now on; nothing on
        // the services side resolves the resource through them again.
        if let Some(count) = call.state.mesh_resource_appearances.get(&resource.value) {
            warn_released_in_use(
                sink.as_ref(),
                "appearance",
                "CSHARP_MESH_IN_USE",
                format!("mesh `{asset}` is released while {count} appearance(s) still show it"),
            );
        }
        call.state
            .projector
            .resources_mut()
            .static_meshes
            .remove(&asset);
        call.state.generated_meshes.remove(resource.value);
        // The release is published with the call's other resource changes.
        call.reconcile_resources = true;
        Ok(())
    }

    pub(super) unsafe fn create_static_mesh(
        &mut self,
        request: &NativeStaticMeshAppearanceRequest,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        let resource = self.resource(request.resource.value)?.clone();
        if resource.kind() != CsharpRenderResourceKind::Mesh {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_STATIC_MESH_RESOURCE",
                "static mesh appearance requires a mesh resource",
            ));
        }
        let native_groups = borrowed_slice(request.groups, request.groups_len, "mesh groups")?;
        let mut groups = Vec::with_capacity(native_groups.len());
        let mut slots = BTreeMap::new();
        for group in native_groups {
            let material_slot = u16::try_from(group.material_slot).map_err(|_| {
                CsharpEngineServicesError::new(
                    "CSHARP_STATIC_MESH_SLOT",
                    "mesh material slot exceeded u16",
                )
            })?;
            groups.push(MeshGroupDescriptor {
                material_slot,
                start: group.start,
                count: group.count,
            });
            slots.insert(material_slot, ());
        }
        let (color, perceived) = product_color(request.color, "CSHARP_STATIC_MESH_COLOR")?;
        let handle = self.call.state.next_appearance;
        let mesh_id = format!("mesh/native-{handle}");
        let mut material_slots = Vec::with_capacity(slots.len());
        let mut materials = Vec::with_capacity(slots.len());
        for slot in slots.keys().copied() {
            let material = format!("material/native-{handle}-{slot}");
            material_slots.push(MeshMaterialSlot {
                slot,
                material: material.clone(),
            });
            materials.push(render_material(material, request.color));
        }
        let uvs = (request.uvs_byte_offset != 0).then_some(request.uvs_byte_offset);
        let colors = (request.colors_byte_offset != 0).then_some(request.colors_byte_offset);
        let mut attributes = vec![
            MeshAttribute {
                name: MeshAttributeName::Position,
                components: 3,
                kind: MeshAttributeKind::F32,
            },
            MeshAttribute {
                name: MeshAttributeName::Normal,
                components: 3,
                kind: MeshAttributeKind::F32,
            },
        ];
        if uvs.is_some() {
            attributes.push(MeshAttribute {
                name: MeshAttributeName::Uv,
                components: 2,
                kind: MeshAttributeKind::F32,
            });
        }
        if colors.is_some() {
            attributes.push(MeshAttribute {
                name: MeshAttributeName::Color,
                components: 4,
                kind: MeshAttributeKind::F32,
            });
        }
        let encoding = match request.encoding {
            1 => MeshResourceEncoding::PackedStreamsLeV1,
            2 => MeshResourceEncoding::PackedStreamsLeV2,
            3 => MeshResourceEncoding::PackedStreamsLeV3,
            _ => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_STATIC_MESH_ENCODING",
                    "unknown packed mesh encoding",
                ));
            }
        };
        let byte_length = u32::try_from(resource.bytes().len()).map_err(|_| {
            CsharpEngineServicesError::new(
                "CSHARP_STATIC_MESH_SIZE",
                "mesh resource byte length exceeded u32",
            )
        })?;
        let asset = StaticMeshAsset {
            asset: mesh_id.clone(),
            payload: MeshPayloadDescriptor {
                texture_space: None,
                distance_field: None,
                layout: MeshBufferLayout {
                    vertex_count: request.vertex_count,
                    index_count: request.index_count,
                    index_width: MeshIndexWidth::U32,
                    attributes,
                },
                groups,
                bounds: MeshBoundsDescriptor {
                    min: native_vec3_array(request.bounds_min),
                    max: native_vec3_array(request.bounds_max),
                },
                source: MeshPayloadSource::Resource {
                    resource: resource.resource().to_owned(),
                    identity: resource.identity().to_owned(),
                    byte_length,
                    encoding,
                    positions_byte_offset: request.positions_byte_offset,
                    normals_byte_offset: request.normals_byte_offset,
                    uvs_byte_offset: uvs,
                    colors_byte_offset: colors,
                    indices_byte_offset: request.indices_byte_offset,
                },
                provenance: MeshProvenance::StaticAsset,
                layer_weights: None,
                layer_palette: Vec::new(),
                billboard: false,
                vertex_occlusion: false,
                morph: None,
                product_data: None,
                water_bed: None,
                closed_solid: None,
            },
            material_slots: material_slots.clone(),
            collision: MeshCollisionPolicy::VisualOnly,
            deferred: false,
        };
        // Admission: the projection retains catalog meshes as they are.
        asset.validate().map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_STATIC_MESH_LAYOUT", format!("{error:?}"))
        })?;
        // The validated descriptor keeps the index stream inside the bytes.
        if let Some(index) = crate::render_resources::resource_index_outside_vertices(
            resource.bytes(),
            request.indices_byte_offset as usize,
            &asset.payload.layout,
        ) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_STATIC_MESH_LAYOUT",
                format!(
                    "static mesh index {index} is outside its {} vertices",
                    request.vertex_count
                ),
            ));
        }
        {
            let resources = self.call.state.projector.resources_mut();
            resources.materials.extend(materials);
            resources.static_meshes.push(Arc::new(asset));
        }
        let appearance = self.allocate_appearance(Appearance::StaticMesh {
            asset: mesh_id,
            material_overrides: Vec::new(),
            material_parameters: Default::default(),
            deformed: None,
        })?;
        self.set_appearance_resources(appearance.value, [request.resource.value])?;
        self.warn_product_color("CSHARP_STATIC_MESH_COLOR", color, perceived);
        Ok(appearance)
    }

    pub(super) fn create_static_mesh_from_content(
        &mut self,
        request: &NativeStaticMeshContentAppearanceRequest,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        // SAFETY: the borrowed path is copied before the direct callback returns.
        let requested_path = unsafe {
            borrowed_utf8(
                request.path.bytes,
                request.path.len,
                "static mesh content path",
            )?
            .to_owned()
        };
        let content = self.content_path(&requested_path)?;
        self.admit_static_mesh(content, request.color, false)
    }

    pub(super) fn admit_static_mesh(
        &mut self,
        content: crate::content::RetainedContent,
        color: NativeColor,
        deferred: bool,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        let (payload, source_material_slots, resource) = self.imports.static_mesh(content)?;
        // Admission, before anything is retained: the product's colour. The
        // payload is the packed resource's, read when the content was
        // imported; a group whose slot names no material draws with the lit
        // fallback.
        let (shown, perceived) = product_color(color, "CSHARP_STATIC_MESH_COLOR")?;
        let handle = self.call.state.next_appearance;
        let mesh_id = format!("mesh/native-{handle}");
        let mut material_slots = Vec::with_capacity(source_material_slots.len());
        let mut materials = Vec::with_capacity(source_material_slots.len());
        for source_slot in source_material_slots {
            let material = format!("material/native-{handle}-{}", source_slot.slot);
            material_slots.push(MeshMaterialSlot {
                slot: source_slot.slot,
                material: material.clone(),
            });
            materials.push(render_material(material, color));
        }
        let asset = StaticMeshAsset {
            asset: mesh_id.clone(),
            payload,
            material_slots,
            collision: MeshCollisionPolicy::VisualOnly,
            deferred,
        };
        if deferred {
            self.join_preparation_batch()?;
        }
        let call = &mut self.call;
        // A deferred mesh is published when this call ends, with its batch,
        // whether or not an object shows it yet.
        call.reconcile_resources |= deferred;
        let resource = call.state.render_resources.stage(resource)?;
        let resources = call.state.projector.resources_mut();
        resources.materials.extend(materials);
        resources.static_meshes.push(Arc::new(asset));
        let appearance = self.allocate_appearance(Appearance::StaticMesh {
            asset: mesh_id,
            material_overrides: Vec::new(),
            material_parameters: Default::default(),
            deformed: None,
        })?;
        self.set_appearance_resources(appearance.value, [resource])?;
        self.warn_product_color("CSHARP_STATIC_MESH_COLOR", shown, perceived);
        Ok(appearance)
    }
}

pub(crate) unsafe extern "C" fn create_primitive_appearance(
    context: *mut c_void,
    request: NativePrimitiveAppearanceRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.create_primitive(request),
    )
}

pub(crate) unsafe extern "C" fn create_mesh_appearance(
    context: *mut c_void,
    resource: NativeMeshResourceHandle,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.create_mesh_appearance(resource),
    )
}

pub(crate) unsafe extern "C" fn destroy_mesh_resource(
    context: *mut c_void,
    resource: NativeMeshResourceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.destroy_mesh_resource(resource),
    )
}

pub(crate) unsafe extern "C" fn create_static_mesh_appearance(
    context: *mut c_void,
    request: *const NativeStaticMeshAppearanceRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.create_static_mesh(&*request),
    )
}

pub(crate) unsafe extern "C" fn create_static_mesh_from_content_appearance(
    context: *mut c_void,
    request: *const NativeStaticMeshContentAppearanceRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.create_static_mesh_from_content(&*request),
    )
}

pub(crate) unsafe extern "C" fn update_static_mesh_materials(
    context: *mut c_void,
    request: *const NativeStaticMeshMaterialUpdateRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.update_static_mesh_materials(&*request),
    )
}

pub(crate) unsafe extern "C" fn update_static_mesh_material_factors(
    context: *mut c_void,
    request: *const NativeStaticMeshMaterialFactorsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            bridge.update_static_mesh_material_factors(&*request)
        },
    )
}

/// A product colour for a primitive or a mesh's own materials
/// (`render_model::valid_color`). Admitted here; the projection retains it
/// as it is.
/// A product colour: a non-finite channel is refused, as it persists in
/// temporal history and auto exposure; a negative channel or an alpha over
/// 1 is drawn as given, returned with whether to warn of it.
fn product_color(
    value: NativeColor,
    code: &'static str,
) -> Result<([f32; 4], bool), CsharpEngineServicesError> {
    let color = native_color(value);
    if !color.iter().all(|channel| channel.is_finite()) {
        return Err(CsharpEngineServicesError::new(
            code,
            "colour channels must be finite",
        ));
    }
    Ok((color, !render_model::valid_color(color)))
}

impl RuntimeAppearanceBridge {
    /// Warns, once a request that took it is applied, of a product colour
    /// drawn as given.
    fn warn_product_color(&mut self, code: &'static str, color: [f32; 4], perceived: bool) {
        if perceived {
            self.request_warnings.warn(code, || {
                format!("colour {color:?} is drawn as given: channels are not negative and alpha is 0 to 1")
            });
        }
    }
}

pub(crate) unsafe extern "C" fn create_static_mesh_from_content_reference(
    context: *mut c_void,
    request: *const NativeStaticMeshContentReferenceRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| {
            let request = *request;
            {
                let content = bridge.content_reference(request.content)?;
                bridge.admit_static_mesh(content, request.color, request.deferred)
            }
        },
    )
}
